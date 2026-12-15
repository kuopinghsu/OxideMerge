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

/// `want`, raised to [`min_window_on`] and kept on `monitor`.
///
/// A requested size below the font's minimum, or larger than the screen, is one the
/// window will not take. Asking for it again fights the size the window actually has.
/// Until the monitor is known, only [`MIN_WINDOW`] applies, so the request is not grown
/// past a screen that has not been measured.
pub fn clamp_window_size(want: egui::Vec2, monitor: Option<egui::Vec2>) -> egui::Vec2 {
    let Some(monitor) = monitor.filter(|m| m.x > 0.0 && m.y > 0.0) else {
        return want.max(MIN_WINDOW);
    };
    let min = min_window_on(Some(monitor));
    let room = (monitor - egui::vec2(MIN_WINDOW_MARGIN, 2.0 * MIN_WINDOW_MARGIN)).max(min);
    want.max(min).min(room)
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

/// Heights of the parts of a workspace for the density in use (see [`Look::compact`]), in
/// logical points: compact, as for a comparison worked through, or comfortable. Each grows with
/// the interface font, as [`grow`] says.
pub mod density {
    use super::{grow, look};

    fn pick(compact: f32, comfortable: f32) -> f32 {
        (if look().compact { compact } else { comfortable }) + grow()
    }
    /// A toolbar's buttons.
    pub fn toolbar_button() -> f32 {
        pick(26.0, 32.0)
    }
    /// The tab bar's tabs.
    pub fn tab() -> f32 {
        pick(30.0, 36.0)
    }
    /// A row of a folder comparison.
    pub fn folder_row() -> f32 {
        pick(24.0, 30.0)
    }
    /// A one-line row of a table comparison, at the default code font.
    pub fn table_row() -> f32 {
        pick(24.0, 32.0)
    }
    /// A row of a tree, from one to the next.
    pub fn tree_row() -> f32 {
        pick(22.0, 28.0)
    }
    /// The status bar.
    pub fn status_bar() -> f32 {
        pick(22.0, 28.0)
    }
    /// A segmented control outside a toolbar, and the fields beside one: a step taller than a
    /// form field (`interact_size`), as fields and buttons are.
    pub fn segmented() -> f32 {
        pick(24.0, 28.0)
    }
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

/// `hex` at `alpha` (0–255): a tint over whatever it is drawn on.
fn tint(hex: u32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied((hex >> 16) as u8, (hex >> 8) as u8, hex as u8, alpha)
}

/// Colors of the application chrome (panels, controls, accents).
#[derive(Clone, Copy)]
pub struct Palette {
    /// Title bar, menu bar and tab strip.
    pub bar_background: Color32,
    /// Window content, side panels, dialogs, toolbars and the status bar.
    pub background: Color32,
    /// Grouped settings, pane and column headers, cards and drawers.
    pub frame_background: Color32,
    /// Menus, context menus, drop-down lists, the command palette and toasts.
    pub menu_background: Color32,
    pub tooltip_background: Color32,
    pub tooltip_text: Color32,
    /// Text fields, lists and tables.
    pub view_background: Color32,
    /// Striped rows of lists and tables.
    pub view_background_alt: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    /// Raised controls: buttons, combo boxes, checkboxes, the selected segment, toggle buttons
    /// that are on and the active tab.
    pub control: Color32,
    /// A raised control under the pointer; its border turns `accent`.
    pub control_hover: Color32,
    /// A raised control while pressed.
    pub control_pressed: Color32,
    /// The track behind grouped buttons: tool groups and segmented controls.
    pub control_group: Color32,
    /// Flat buttons under the pointer: in groups, standalone icon buttons and inactive tabs.
    /// Usually a tint, so it shows on the track and on the bar alike.
    pub control_group_hover: Color32,
    /// Flat buttons while pressed.
    pub control_group_pressed: Color32,
    /// Menu items, list rows and the menu bar's titles under the pointer. Usually a tint, so it
    /// shows on menus, lists and the bar alike.
    pub item_hover: Color32,
    /// Menu items and list rows while pressed.
    pub item_pressed: Color32,
    /// Selected rows and selected text in text fields.
    pub item_selected: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    /// Labels of controls that cannot be used.
    pub text_disabled: Color32,
    /// Text on `item_selected`: selected rows and the selected entry of a list.
    pub text_selected: Color32,
    pub accent: Color32,
    /// The ring around the control that has the keyboard focus: the accent unless a theme sets
    /// its own.
    pub focus: Color32,
    pub accent_hover: Color32,
    pub accent_pressed: Color32,
    pub accent_text: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub danger: Color32,
    /// Identity colors of the left, middle and right sides.
    pub sides: [Color32; 3],
    /// Folder icons in lists.
    pub folder_icon: Color32,
    /// Checkerboard behind transparent images.
    pub transparency_checker: [Color32; 2],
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

#[cfg(not(test))]
static LOOK: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

// Tests run in parallel; one choosing a density must not change the sizes others measure.
#[cfg(test)]
thread_local! {
    static LOOK: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// The look in use, set by [`apply`].
pub fn look() -> Look {
    #[cfg(not(test))]
    let bits = LOOK.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    let bits = LOOK.get();
    Look::from_bits(bits)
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
    if !custom.sets_ui("text_selected") {
        p.text_selected = p.text;
    }
    let own_focus = custom.sets_ui("focus");
    if !own_focus {
        p.focus = p.accent;
    }
    if look.high_contrast {
        if dark {
            p.bar_background = rgb(0x000000);
            p.background = rgb(0x0B0B0D);
            p.frame_background = rgb(0x111215);
            p.menu_background = rgb(0x0B0B0D);
            p.tooltip_background = rgb(0x0B0B0D);
            p.tooltip_text = rgb(0xFFFFFF);
            p.view_background_alt = rgb(0x111215);
            p.border = rgb(0x6A6F7A);
            p.border_strong = rgb(0x9AA0AB);
            p.text = rgb(0xFFFFFF);
            p.text_dim = rgb(0xD0D4DB);
            p.text_disabled = rgb(0x8A909C);
            p.accent = rgb(0x9DB0FF);
            p.accent_hover = rgb(0xB8C6FF);
            p.accent_pressed = rgb(0xD2DBFF);
        } else {
            p.bar_background = rgb(0xFFFFFF);
            p.frame_background = rgb(0xFFFFFF);
            p.menu_background = rgb(0xFFFFFF);
            p.tooltip_background = rgb(0xFFFFFF);
            p.tooltip_text = rgb(0x000000);
            p.view_background_alt = rgb(0xF4F5F7);
            p.border = rgb(0x8A909C);
            p.border_strong = rgb(0x505662);
            p.text = rgb(0x000000);
            p.text_dim = rgb(0x30353F);
            p.text_disabled = rgb(0x6A707C);
            p.accent = rgb(0x2B3AB8);
            p.accent_hover = rgb(0x212D93);
            p.accent_pressed = rgb(0x18216E);
        }
        p.text_selected = p.text;
        if !own_focus {
            p.focus = p.accent;
        }
    }
    p
}

fn base_palette(dark: bool) -> Palette {
    if dark {
        Palette {
            bar_background: rgb(0x17181B),
            background: rgb(0x1E1F23),
            frame_background: rgb(0x232429),
            menu_background: rgb(0x1E1F23),
            tooltip_background: rgb(0x1E1F23),
            tooltip_text: rgb(0xE4E6EA),
            view_background: rgb(0x16171A),
            view_background_alt: rgb(0x1B1C20),
            border: rgb(0x2F3137),
            border_strong: rgb(0x43464E),
            control: rgb(0x2A2C31),
            control_hover: rgb(0x34363C),
            control_pressed: rgb(0x3D4047),
            control_group: rgb(0x17181B),
            control_group_hover: tint(0xE4E6EA, 33),
            control_group_pressed: tint(0xE4E6EA, 51),
            item_hover: tint(0xE4E6EA, 28),
            item_pressed: tint(0xE4E6EA, 41),
            // Dark enough for dim and accent text on a selected row to keep 4.5:1.
            item_selected: rgb(0x232E5A),
            text: rgb(0xE4E6EA),
            text_dim: rgb(0x949AA4),
            text_disabled: rgb(0x5C616B),
            text_selected: rgb(0xE4E6EA),
            accent: rgb(0x7B93FF),
            focus: rgb(0x7B93FF),
            accent_hover: rgb(0x93A6FF),
            accent_pressed: rgb(0xAEBCFF),
            accent_text: rgb(0x10131F),
            success: rgb(0x4CC38A),
            warning: rgb(0xE8B04B),
            danger: rgb(0xF2706A),
            sides: [rgb(0x8C9EFF), rgb(0xC08CF0), rgb(0x4FD1BC)],
            folder_icon: rgb(0xE0A42E),
            transparency_checker: [rgb(0x26272C), rgb(0x2E3035)],
        }
    } else {
        Palette {
            bar_background: rgb(0xF1F2F5),
            background: rgb(0xFFFFFF),
            frame_background: rgb(0xF8F9FB),
            menu_background: rgb(0xFFFFFF),
            tooltip_background: rgb(0xFFFFFF),
            tooltip_text: rgb(0x1D2128),
            view_background: rgb(0xFFFFFF),
            view_background_alt: rgb(0xF8F9FB),
            border: rgb(0xE1E4E9),
            border_strong: rgb(0xC9CED6),
            control: rgb(0xFFFFFF),
            control_hover: rgb(0xE6E8EC),
            control_pressed: rgb(0xDADDE3),
            control_group: rgb(0xF0F1F4),
            control_group_hover: tint(0x1D2128, 33),
            control_group_pressed: tint(0x1D2128, 51),
            item_hover: tint(0x1D2128, 28),
            item_pressed: tint(0x1D2128, 41),
            item_selected: rgb(0xE5E9FD),
            text: rgb(0x1D2128),
            // Both dark enough to keep 4.5:1 on a selected row as well as on the page.
            text_dim: rgb(0x616978),
            text_disabled: rgb(0xAEB3BC),
            text_selected: rgb(0x1D2128),
            accent: rgb(0x455ADE),
            focus: rgb(0x4E62E0),
            accent_hover: rgb(0x3F52CC),
            accent_pressed: rgb(0x3343AE),
            accent_text: rgb(0xFFFFFF),
            success: rgb(0x1D874E),
            warning: rgb(0xA26B1C),
            danger: rgb(0xD63B3B),
            sides: [rgb(0x4E62E0), rgb(0x8E4EC6), rgb(0x0E8F7E)],
            folder_icon: rgb(0xE0A42E),
            transparency_checker: [rgb(0xF4F5F7), rgb(0xE8EAEE)],
        }
    }
}

/// Colors used by the compare views.
#[derive(Clone, Copy)]
pub struct Colors {
    pub changed_line: Color32,
    pub changed_line_current: Color32,
    pub added_line: Color32,
    pub added_line_current: Color32,
    pub changed_text: Color32,
    pub changed_text_current: Color32,
    pub missing_line: Color32,
    pub missing_line_current: Color32,
    pub moved_line: Color32,
    pub ignored_line: Color32,
    pub conflict_line: Color32,
    pub conflict_line_current: Color32,
    /// Removed and added lines of the inline view, and the changed text within them.
    pub removed_line: Color32,
    pub removed_line_current: Color32,
    pub removed_text: Color32,
    pub added_text: Color32,
    /// Change markers in the gutter and the location pane.
    pub change_marker: Color32,
    pub conflict_marker: Color32,
    /// Bars of added and of removed lines.
    pub added_marker: Color32,
    pub removed_marker: Color32,
    /// Status colors for semantic / tree / folder meaning: modified (~), moved (↕), unchanged (=).
    pub modified: Color32,
    pub moved: Color32,
    pub unchanged: Color32,
    pub gutter_background: Color32,
    pub gutter_text: Color32,
    pub text: Color32,
    pub text_background: Color32,
    pub current_line: Color32,
    /// Behind selected text, columns and rows of a text compare, drawn translucent so that
    /// the line colors show through.
    pub text_selection: Color32,
    pub search_match: Color32,
    /// Other places holding the selected text, or the word the text caret is in.
    pub text_occurrence: Color32,
    pub folder_error_row: Color32,
    pub overview_background: Color32,
    pub overview_viewport: Color32,
    pub table_grid_line: Color32,
    pub ui: Palette,
    /// Whether these are the colors of the dark appearance.
    pub dark: bool,
}

pub fn colors(dark: bool) -> Colors {
    colors_for(dark, look())
}

pub fn colors_for(dark: bool, look: Look) -> Colors {
    with_custom(dark, |t| cached_colors(dark, look, t))
}

/// [`colors_with`], kept for the last look and theme of each appearance on this thread: the
/// colors are asked for several times a frame, and making a selection and a highlight for a
/// theme takes microseconds each time.
fn cached_colors(dark: bool, look: Look, custom: &Overrides) -> Colors {
    type Last = [Option<(Look, Overrides, Colors)>; 2];
    thread_local! {
        static LAST: std::cell::RefCell<Last> = const { std::cell::RefCell::new([None, None]) };
    }
    LAST.with_borrow_mut(|last| {
        let slot = &mut last[dark as usize];
        match slot {
            Some((l, o, c)) if *l == look && o == custom => *c,
            _ => {
                let c = colors_with(dark, look, custom);
                *slot = Some((look, *custom, c));
                c
            }
        }
    })
}

/// The compare-view colors: built-in, then custom, then those of the accessibility choices.
fn colors_with(dark: bool, look: Look, custom: &Overrides) -> Colors {
    let mut c = base_colors(dark, palette_with(dark, look, custom));
    let built_in = (c.text, c.text_background);
    let built_in = if *custom == Overrides::NONE {
        built_in
    } else {
        let plain = base_colors(dark, palette_with(dark, look, &Overrides::NONE));
        (plain.text, plain.text_background)
    };
    custom.apply_diff(&mut c);
    // Status tokens added after older themes: a custom theme that omits them keeps the colors
    // those views used before. The built-in theme keeps its own defaults.
    if *custom != Overrides::NONE {
        if !custom.sets_diff("modified") {
            c.modified = c.change_marker;
        }
        if !custom.sets_diff("moved") {
            // Distinct from modified: purple tint of the change marker. Not sides[1] — that
            // chrome token is only held to mark contrast, while moved labels are body text.
            c.moved = c.change_marker.lerp_to_gamma(rgb(0x7A4BB8), 0.55);
        }
        if !custom.sets_diff("unchanged") {
            c.unchanged = c.ui.text_dim;
        }
    }
    // A theme that colors the text or its background but not this highlight gets one made
    // for it, as the built-in one was not chosen to go with them.
    let sets_text_occurrence = custom.sets_diff("text_occurrence");
    let new_colors = (c.text, c.text_background) != built_in;
    // So does the selection: the built-in one, made for the built-in text colors, can leave
    // light text on a pale fill, and one whose line colors come close to it.
    let selection_clear = nearest_other(c.text_selection, &c, true) > CLEARLY_APART;
    if (new_colors || !selection_clear) && !custom.sets_diff("text_selection") {
        c.text_selection = text_selection_for(&c);
    }
    if look.high_contrast {
        let more = |a: Color32, b: Color32| a.lerp_to_gamma(b, 0.35);
        let toward = if dark { rgb(0xFFFFFF) } else { rgb(0x000000) };
        for col in [
            &mut c.changed_text,
            &mut c.changed_text_current,
            &mut c.added_text,
            &mut c.removed_text,
            &mut c.change_marker,
            &mut c.conflict_marker,
            &mut c.added_marker,
            &mut c.removed_marker,
            &mut c.modified,
            &mut c.moved,
            &mut c.unchanged,
        ] {
            *col = more(*col, toward);
        }
        // Row colors further from the background they are drawn on.
        let bg = c.text_background;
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
            &mut c.changed_line,
            &mut c.changed_line_current,
            &mut c.added_line,
            &mut c.added_line_current,
            &mut c.removed_line,
            &mut c.removed_line_current,
            &mut c.missing_line,
            &mut c.missing_line_current,
            &mut c.moved_line,
            &mut c.conflict_line,
            &mut c.conflict_line_current,
        ] {
            *col = away(*col);
        }
        c.text = c.ui.text;
        c.gutter_text = c.ui.text_dim;
        // Brighter highlights must not cost the text on them its contrast: WCAG AA for text.
        let (text, bg) = (c.text, c.text_background);
        for col in [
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
            &mut c.text_occurrence,
            &mut c.text_selection,
        ] {
            *col = readable(*col, text, bg, 4.5);
        }
    }
    // High contrast moves the line colors: a selection that has come close to one of them is
    // made again, as readable as the rest.
    if look.high_contrast && nearest_other(c.text_selection, &c, true) <= CLEARLY_APART {
        c.text_selection = text_selection_for(&c);
    }
    // Last, to keep it apart from the line colors as they are drawn: one is made as well
    // where those come too close to the built-in one, or in high contrast, which moves the
    // line colors, to the one a theme sets.
    let apart = stands_apart(c.text_occurrence, &c);
    let clear = nearest_other(c.text_occurrence, &c, false) > CLEARLY_APART;
    if (!sets_text_occurrence && (new_colors || !clear)) || (look.high_contrast && !apart) {
        c.text_occurrence = text_occurrence_for(&c, if look.high_contrast { 4.5 } else { 3.0 });
    }
    // Status labels (modified / moved / identical) are body text on the compare surfaces:
    // ensure AA text contrast even when a ready-made or imported theme only met mark contrast.
    {
        use crate::ui::theme_contrast::TEXT;
        let surfaces = [c.text_background, c.ui.view_background, c.ui.background];
        for ink in [&mut c.modified, &mut c.moved, &mut c.unchanged] {
            for &bg in &surfaces {
                *ink = ink_on(*ink, bg, TEXT);
            }
        }
    }
    c
}

/// `ink` moved away from `bg` until it reads on `bg` at `min` (WCAG contrast).
fn ink_on(ink: Color32, bg: Color32, min: f32) -> Color32 {
    if contrast_ratio(ink, bg) >= min {
        return ink;
    }
    let black = Color32::from_rgb(0x10, 0x12, 0x16);
    let white = Color32::WHITE;
    let toward = if contrast_ratio(black, bg) >= contrast_ratio(white, bg) {
        black
    } else {
        white
    };
    for i in 1..=20 {
        let c = ink.lerp_to_gamma(toward, i as f32 * 0.05);
        if contrast_ratio(c, bg) >= min {
            return c;
        }
    }
    toward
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
/// [`Colors::text_occurrence`]: those of the lines, current ones included, the highlights and the
/// selection, so that a selected word stands out from the other places it is pointed out.
fn text_backgrounds(c: &Colors) -> [Color32; 19] {
    [
        c.text_background,
        c.text_selection,
        c.search_match,
        c.changed_line,
        c.changed_line_current,
        c.added_line,
        c.added_line_current,
        c.removed_line,
        c.removed_line_current,
        c.conflict_line,
        c.conflict_line_current,
        c.moved_line,
        c.missing_line,
        c.missing_line_current,
        c.ignored_line,
        c.changed_text,
        c.changed_text_current,
        c.added_text,
        c.removed_text,
    ]
}

/// How near `shade` comes to the nearest of the [`text_backgrounds`] of `c`, leaving out the
/// selection's own place when `shade` is to be the selection: by its place, not its color, so
/// a selection the same color as another of them is not taken for itself.
fn nearest_other(shade: Color32, c: &Colors, as_selection: bool) -> i32 {
    text_backgrounds(c)
        .into_iter()
        .enumerate()
        .filter(|&(i, _)| !(as_selection && i == SELECTION_PLACE))
        .map(|(_, o)| color_distance(shade, o))
        .min()
        .unwrap_or(i32::MAX)
}

/// Where [`Colors::text_selection`] is among the [`text_backgrounds`].
const SELECTION_PLACE: usize = 1;

/// Whether `shade` looks like none of the [`text_backgrounds`] of `c`.
fn stands_apart(shade: Color32, c: &Colors) -> bool {
    text_backgrounds(c)
        .into_iter()
        .all(|o| color_distance(shade, o) > 24)
}

/// The warm color the highlight of [`Colors::text_occurrence`] is a tint of, which none of the line
/// colors (blue, green, red, grey) nor the search's blue is.
fn text_occurrence_hue(dark: bool) -> Color32 {
    if dark {
        rgb(0xD9A32B)
    } else {
        rgb(0xF2B92E)
    }
}

/// A highlight for [`Colors::text_occurrence`] in the colors of `c`: a warm tint of the background
/// that keeps a contrast of `min` with the text, the first plainly another color than all of
/// [`text_backgrounds`] (the lines, the changed words, the selection and the matches of a
/// search); else a shade toward the text, as for a theme whose own colors are warm; else the
/// first that looks like none of them, or the one least like them.
fn text_occurrence_for(c: &Colors, min: f32) -> Color32 {
    let others = text_backgrounds(c);
    let nearest = |shade: Color32| others.map(|o| color_distance(shade, o)).into_iter().min();
    let hue = text_occurrence_hue(c.dark);
    let warm = [0.45, 0.38, 0.52, 0.32, 0.60].map(|t| c.text_background.lerp_to_gamma(hue, t));
    let grey = [
        0.22, 0.18, 0.26, 0.15, 0.30, 0.34, 0.12, 0.38, 0.42, 0.10, 0.46,
    ]
    .map(|t| c.text_background.lerp_to_gamma(c.text, t));
    let shades: Vec<Color32> = warm
        .into_iter()
        .chain(grey)
        .map(|shade| readable(shade, c.text, c.text_background, min))
        .collect();
    shades
        .iter()
        .copied()
        .find(|&shade| nearest_other(shade, c, false) > CLEARLY_APART)
        .or_else(|| shades.iter().copied().find(|&shade| stands_apart(shade, c)))
        .or_else(|| shades.iter().copied().max_by_key(|&shade| nearest(shade)))
        .unwrap_or(c.text_occurrence)
}

/// A selection for the compare views in the colors of `c`: a tint of the accent over the
/// background, or else of violet or magenta, that keeps the text on it readable (as far as the
/// theme's own text on its background is) and is plainly another color than all of
/// [`text_backgrounds`]: the background, the lines and changed words of a compare, and the
/// other matches of a search. Else the one least like them.
fn text_selection_for(c: &Colors) -> Color32 {
    let violet = if c.dark { rgb(0x8C6CF0) } else { rgb(0x9B7CF5) };
    let magenta = if c.dark { rgb(0xC25BB8) } else { rgb(0xD77BD0) };
    let tints: Vec<Color32> = [c.ui.accent, violet, magenta]
        .into_iter()
        .flat_map(|hue| {
            [0.55, 0.65, 0.45, 0.75, 0.35, 0.85].map(|t| c.text_background.lerp_to_gamma(hue, t))
        })
        .collect();
    let apart = |s: Color32| nearest_other(s, c, true);
    // Readable as far as the theme's own text is; where no such tint stands apart, a little
    // less so, but never asked for under 3:1.
    let min = selection_contrast(c);
    let mut least_like = Vec::new();
    for min in [min, (min * 0.85).max(3.0)] {
        let shades: Vec<Color32> = tints
            .iter()
            .map(|&shade| readable(shade, c.text, c.text_background, min))
            .collect();
        if let Some(clear) = shades.iter().copied().find(|&s| apart(s) > CLEARLY_APART) {
            return clear;
        }
        least_like.extend(shades);
    }
    least_like
        .into_iter()
        .max_by_key(|&s| apart(s))
        .unwrap_or(c.text_selection)
}

/// The contrast the text on a selection made for `c` has at least, unless the theme's own text
/// is fainter still: 4.5:1, or less for a theme whose text is faint on its background, never
/// under 3:1.
fn selection_contrast(c: &Colors) -> f32 {
    (contrast_ratio(c.text, c.text_background) * 0.7).clamp(3.0, 4.5)
}

/// How far, over red, green and blue, the selection and the highlight of the same text are
/// from the other colors of the compare views (the background, the lines and changed words of
/// a compare, the matches of a search and each other), to be told apart at a glance.
const CLEARLY_APART: i32 = 48;

/// The built-in color behind selected text in the compare views: a deeper violet than the
/// fields' selection, to tell the match find is on from the other matches, and the selection
/// from the blue of changed lines and words.
fn text_selection_fill(dark: bool) -> Color32 {
    if dark {
        rgb(0x5A48B0)
    } else {
        rgb(0xA99BF2)
    }
}

fn base_colors(dark: bool, ui: Palette) -> Colors {
    if dark {
        Colors {
            dark,
            changed_line: rgb(0x223449),
            changed_line_current: rgb(0x2D4966),
            added_line: rgb(0x233C2B),
            added_line_current: rgb(0x2A5135),
            changed_text: rgb(0x315D85),
            changed_text_current: rgb(0x4075A4),
            missing_line: rgb(0x26272C),
            missing_line_current: rgb(0x31333A),
            moved_line: rgb(0x23304A),
            ignored_line: rgb(0x232428),
            conflict_line: rgb(0x47272A),
            conflict_line_current: rgb(0x5C2C30),
            removed_line: rgb(0x40262A),
            removed_line_current: rgb(0x542D32),
            removed_text: rgb(0x7C3A40),
            added_text: rgb(0x2F6E40),
            change_marker: rgb(0x6AA8E8),
            conflict_marker: rgb(0xF2706A),
            added_marker: ui.success,
            removed_marker: ui.danger,
            modified: rgb(0x6AA8E8),
            moved: rgb(0xB48AE0),
            unchanged: rgb(0x87909E),
            gutter_background: rgb(0x1B1C20),
            // Also paints ignored file content on ignored_line; needs text contrast there.
            gutter_text: rgb(0x888C94),
            text: rgb(0xDCDFE4),
            text_background: ui.background,
            current_line: ui.accent,
            text_selection: text_selection_fill(true),
            search_match: rgb(0x2E5F96),
            text_occurrence: rgb(0x5C4B1C),
            folder_error_row: rgb(0x3D2427),
            overview_background: rgb(0x1B1C20),
            overview_viewport: rgb(0xA9B6FF),
            table_grid_line: rgb(0x34363C),
            ui,
        }
    } else {
        Colors {
            dark,
            changed_line: rgb(0xE1EFFF),
            changed_line_current: rgb(0xC4DEFF),
            added_line: rgb(0xE6F5D4),
            added_line_current: rgb(0xD1EDAD),
            changed_text: rgb(0xA5CCFF),
            changed_text_current: rgb(0x85B8F4),
            missing_line: rgb(0xF2F3F6),
            missing_line_current: rgb(0xE7E9EE),
            moved_line: rgb(0xE5EDFF),
            ignored_line: rgb(0xF7F8FA),
            conflict_line: rgb(0xFFE4E4),
            conflict_line_current: rgb(0xFFCACA),
            removed_line: rgb(0xFDECEC),
            removed_line_current: rgb(0xFBD9D9),
            removed_text: rgb(0xF5B8B8),
            added_text: rgb(0xB5E3A0),
            change_marker: rgb(0x5A8FCF),
            conflict_marker: rgb(0xE05252),
            added_marker: ui.success,
            removed_marker: ui.danger,
            // Body/header text in semantic and tree views: keep AA (≥ 4.5:1) on white.
            modified: rgb(0x2F6BB5),
            moved: rgb(0x7A4BB8),
            unchanged: rgb(0x6B7380),
            gutter_background: rgb(0xF8F9FB),
            // Also paints ignored file content on ignored_line; needs text contrast there.
            gutter_text: rgb(0x6B717A),
            text: rgb(0x1D2128),
            text_background: ui.background,
            current_line: ui.accent,
            text_selection: text_selection_fill(false),
            search_match: rgb(0xBBD6FF),
            text_occurrence: rgb(0xF6DA85),
            folder_error_row: rgb(0xFFEDED),
            overview_background: rgb(0xF4F5F7),
            overview_viewport: rgb(0x4E62E0),
            table_grid_line: rgb(0xE6E8EC),
            ui,
        }
    }
}

//------------------------------------------------------------------------------
// - egui fills tooltips like menus, with `window_fill`, and has no tooltip color of its own.
// - Runs after the frame is laid out: a tooltip layer is one with a rectangle in the menu
//   color, and only its default-colored text changes, so colored text keeps its color.
// - egui groups a frame with a shadow into one `Shape::Vec`, so shapes are searched within.
// - While a tooltip fades in, egui multiplies its colors by the opacity: colors match when
//   they are the menu colors faded, and the tooltip colors are faded the same way.
// - Other layers drawn above everything, such as the drop overlay, are left alone.
//------------------------------------------------------------------------------
/// Repaints this frame's tooltips in the tooltip colors of the palette in use.
pub fn recolor_tooltips(ctx: &egui::Context) {
    let style = ctx.global_style();
    let p = palette(style.visuals.dark_mode);
    let (menu, text) = (style.visuals.window_fill, style.visuals.text_color());
    if (menu, text) == (p.tooltip_background, p.tooltip_text) {
        return;
    }
    let layers: Vec<egui::LayerId> = ctx.memory(|m| {
        m.areas()
            .visible_layer_ids()
            .into_iter()
            .filter(|l| l.order == egui::Order::Tooltip)
            .collect()
    });
    let is_frame =
        |s: &egui::Shape| matches!(s, egui::Shape::Rect(r) if fade_of(r.fill, menu).is_some());
    ctx.graphics_mut(|g| {
        for layer in layers {
            let Some(list) = g.get_mut(layer) else {
                continue;
            };
            if !list.all_entries().any(|c| any_shape(&c.shape, &is_frame)) {
                continue;
            }
            for i in 0..list.next_idx().0 {
                list.mutate_shape(egui::layers::ShapeIdx(i), |c| {
                    swap_colors(
                        &mut c.shape,
                        (menu, text),
                        (p.tooltip_background, p.tooltip_text),
                    );
                });
            }
        }
    });
}

/// Whether `shape`, or a shape grouped within it, passes `test`.
fn any_shape(shape: &egui::Shape, test: &dyn Fn(&egui::Shape) -> bool) -> bool {
    match shape {
        egui::Shape::Vec(v) => v.iter().any(|s| any_shape(s, test)),
        s => test(s),
    }
}

/// The opacity `c` is drawn at when it is `base` faded, as egui fades a tooltip in.
fn fade_of(c: Color32, base: Color32) -> Option<f32> {
    if c.a() == 0 || base.a() == 0 {
        return None;
    }
    let opacity = c.a() as f32 / base.a() as f32;
    let faded = base.gamma_multiply(opacity);
    let near = |x: u8, y: u8| x.abs_diff(y) <= 2;
    let same = near(faded.r(), c.r()) && near(faded.g(), c.g()) && near(faded.b(), c.b());
    same.then_some(opacity)
}

/// Gives rectangles filled with `from.0` the fill `to.0`, and default text in `from.1` the
/// color `to.1`, at the same opacity, in `shape` and the shapes grouped within it.
fn swap_colors(shape: &mut egui::Shape, from: (Color32, Color32), to: (Color32, Color32)) {
    match shape {
        egui::Shape::Rect(r) => {
            if let Some(opacity) = fade_of(r.fill, from.0) {
                r.fill = to.0.gamma_multiply(opacity);
            }
        }
        egui::Shape::Text(t) => {
            if let Some(opacity) = fade_of(t.fallback_color, from.1) {
                t.fallback_color = to.1.gamma_multiply(opacity);
            }
        }
        egui::Shape::Vec(v) => v.iter_mut().for_each(|s| swap_colors(s, from, to)),
        _ => {}
    }
}

/// Opacity of the text color for scroll bar thumbs.
pub const SCROLL_THUMB: f32 = 0.4;
/// Opacity of the text color for a scroll bar thumb under the pointer or being dragged.
pub const SCROLL_THUMB_HOVER: f32 = 0.6;

/// Installs the visual style (colors, spacing, rounding, typography) for the given mode and
/// look; the look also applies to [`palette`] and [`colors`] from now on.
pub fn apply(ctx: &egui::Context, dark: bool, look: Look) {
    #[cfg(not(test))]
    LOOK.store(look.bits(), std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    LOOK.set(look.bits());
    // Pin egui's own theme so it never swaps in its stock style behind ours.
    ctx.set_theme(if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });
    let p = palette(dark);
    let mut style = (*ctx.global_style()).clone();

    style.text_styles = [
        // `.small()` is the detail size, the same step as chips and the status bar.
        // Captions keep [`size::caption`]. Menu rows use the control size so they match
        // pick lists; dialog buttons paint body text themselves.
        (TextStyle::Small, FontId::proportional(size::small())),
        (TextStyle::Body, FontId::proportional(size::body())),
        (TextStyle::Button, FontId::proportional(size::control())),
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
    // Scroll bars like the text views' (`widgets::vscrollbar`): no track, thin until hovered,
    // the thumb in the text color at `SCROLL_THUMB`, stronger on hover.
    s.scroll = egui::style::ScrollStyle {
        floating: true,
        bar_width: 8.0,
        floating_width: 5.0,
        floating_allocated_width: 8.0,
        handle_min_length: 24.0,
        foreground_color: true,
        dormant_background_opacity: 0.0,
        active_background_opacity: 0.0,
        interact_background_opacity: 0.0,
        dormant_handle_opacity: SCROLL_THUMB,
        active_handle_opacity: SCROLL_THUMB,
        interact_handle_opacity: SCROLL_THUMB_HOVER,
        ..egui::style::ScrollStyle::thin()
    };
    // No fade at the ends of scroll areas: egui fades into the panel color, a pale haze over a
    // differently colored view; border lines and scroll bars already show the edges.
    s.scroll.fade.strength = 0.0;

    if look.compact {
        s.item_spacing = egui::vec2(step(space::SM), step(space::XS));
        s.button_padding = egui::vec2(step(space::MD), step(space::XXS));
        s.interact_size = egui::vec2(24.0, 22.0 + grow());
        s.window_margin = Margin::same(space::XL);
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
    v.panel_fill = p.background;
    v.window_fill = p.menu_background;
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
    v.faint_bg_color = p.view_background_alt;
    v.extreme_bg_color = p.view_background;
    v.code_bg_color = p.control_group;
    v.hyperlink_color = p.accent;
    v.warn_fg_color = p.warning;
    v.error_fg_color = p.danger;
    // Selected rows and selected text in fields.
    v.selection.bg_fill = p.item_selected;
    v.selection.stroke = Stroke::new(1.0_f32, p.text_selected);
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
    w.noninteractive.bg_fill = p.background;
    w.noninteractive.weak_bg_fill = p.background;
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
    // A raised control under the pointer shows it on its border, as Plasma does.
    w.hovered.bg_stroke = Stroke::new(1.0_f32, p.accent);
    w.hovered.fg_stroke = Stroke::new(1.5_f32, p.text);
    w.hovered.corner_radius = control;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = p.control_pressed;
    w.active.weak_bg_fill = p.control_pressed;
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

/// Gives egui's flat buttons in `v` the item colors on hover and press: for menus, whose items
/// sit on the menu color, not on raised controls.
pub fn item_states(v: &mut egui::Visuals, p: &Palette) {
    let w = &mut v.widgets;
    for (state, fill) in [
        (&mut w.hovered, p.item_hover),
        (&mut w.active, p.item_pressed),
        (&mut w.open, p.item_hover),
    ] {
        state.weak_bg_fill = fill;
    }
}

/// Gives the rows of egui tables in `v` the item color under the pointer: tables are lists.
pub fn list_states(v: &mut egui::Visuals, p: &Palette) {
    v.widgets.hovered.bg_fill = p.item_hover;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_window_size_keeps_a_request_the_window_can_take() {
        let small = egui::vec2(100.0, 100.0);
        assert_eq!(clamp_window_size(small, None), MIN_WINDOW);
        let asked = egui::vec2(1280.0, 820.0);
        assert_eq!(clamp_window_size(asked, None), asked);
        let monitor = Some(egui::vec2(1920.0, 1080.0));
        assert_eq!(clamp_window_size(small, monitor), MIN_WINDOW);
        assert_eq!(clamp_window_size(asked, monitor), asked);
        assert_eq!(
            clamp_window_size(egui::vec2(4000.0, 3000.0), monitor),
            egui::vec2(1872.0, 984.0)
        );
    }

    #[test]
    fn tooltips_take_the_tooltip_colors_inside_their_shadowed_frame() {
        let mut light = CustomTheme::default();
        light
            .ui
            .insert("tooltip_background".into(), "#232627".into());
        light.ui.insert("tooltip_text".into(), "#FCFCFC".into());
        set_custom(&light, &CustomTheme::default());
        let ctx = egui::Context::default();
        let mut shapes = Vec::new();
        // The first pass only measures the tooltip; later ones paint it, faded in.
        for pass in 0..3 {
            let input = egui::RawInput {
                time: Some(pass as f64),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                apply(ui.ctx(), false, Look::default());
                let (layer, at) = (ui.layer_id(), egui::pos2(50.0, 50.0));
                egui::Tooltip::always_open(ui.ctx().clone(), layer, egui::Id::unique("tip"), at)
                    .show(|ui| ui.label("Tip"));
                recolor_tooltips(ui.ctx());
            });
            out.textures_delta.clear();
            shapes = out.shapes;
        }
        set_custom(&CustomTheme::default(), &CustomTheme::default());
        let painted =
            |test: &dyn Fn(&egui::Shape) -> bool| shapes.iter().any(|c| any_shape(&c.shape, test));
        let (fill, ink) = (rgb(0x232627), rgb(0xFCFCFC));
        assert!(painted(
            &|s| matches!(s, egui::Shape::Rect(r) if r.fill == fill)
        ));
        assert!(painted(
            &|s| matches!(s, egui::Shape::Text(t) if t.fallback_color == ink)
        ));
    }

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
    fn the_focus_ring_follows_the_accent_unless_a_theme_sets_its_own() {
        for dark in [false, true] {
            for high_contrast in [false, true] {
                let look = Look {
                    high_contrast,
                    ..Look::default()
                };
                let mut theme = CustomTheme::default();
                theme.ui.insert("accent".into(), "#AA5500".into());
                let p = palette_with(dark, look, &Overrides::of(&theme));
                assert_eq!(p.focus, p.accent);
                theme.ui.insert("focus".into(), "#00AA55".into());
                let p = palette_with(dark, look, &Overrides::of(&theme));
                assert_eq!(p.focus, rgb(0x00AA55));
                assert_ne!(p.focus, p.accent);
            }
        }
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
                    ("text", c.text_background),
                    ("changed_line", c.changed_line),
                    ("changed_line_current", c.changed_line_current),
                    ("added_line", c.added_line),
                    ("added_line_current", c.added_line_current),
                    ("changed_text", c.changed_text),
                    ("changed_text_current", c.changed_text_current),
                    ("missing_line", c.missing_line),
                    ("missing_line_current", c.missing_line_current),
                    ("moved_line", c.moved_line),
                    ("ignored_line", c.ignored_line),
                    ("conflict_line", c.conflict_line),
                    ("conflict_line_current", c.conflict_line_current),
                    ("removed_line", c.removed_line),
                    ("removed_line_current", c.removed_line_current),
                    ("removed_text", c.removed_text),
                    ("added_text", c.added_text),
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
                    (c.changed_text, c.changed_line),
                    (c.changed_text_current, c.changed_line_current),
                    (c.added_text, c.added_line),
                    (c.removed_text, c.removed_line),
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
            let contrast = |p: &Palette| (p.text.r() as i32 - p.background.r() as i32).abs();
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
                d(col.r(), c.text_background.r())
                    + d(col.g(), c.text_background.g())
                    + d(col.b(), c.text_background.b())
            };
            for (a, b) in [
                (hc_colors.changed_line, plain.changed_line),
                (hc_colors.added_line, plain.added_line),
            ] {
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
    fn the_text_occurrence_highlight_is_told_apart_in_every_look() {
        for bits in 0..8 {
            let look = Look::from_bits(bits);
            for dark in [false, true] {
                let c = colors_for(dark, look);
                for hl in text_backgrounds(&c) {
                    assert!(
                        color_distance(c.text_occurrence, hl) > 24,
                        "dark {dark}, {look:?}: same text vanishes on {hl:?}"
                    );
                }
                assert!(contrast_ratio(c.text, c.text_occurrence) >= 4.5);
            }
        }
    }

    /// The match find is on is selected: its color, and that of the other places of the same
    /// text, are at a glance another than the background's, the lines' and changed words' of a
    /// compare and the other matches', with the text on them readable.
    /// `SELECTION_PLACE` names the selection's place among the backgrounds, and only that one.
    #[test]
    fn the_selection_place_is_where_the_selection_is() {
        for dark in [false, true] {
            let mut c = colors_with(dark, Look::default(), &Overrides::NONE);
            let marked = Color32::from_rgb(1, 2, 3);
            c.text_selection = marked;
            let all = text_backgrounds(&c);
            assert_eq!(all[SELECTION_PLACE], marked);
            assert_eq!(all.iter().filter(|&&o| o == marked).count(), 1);
        }
    }

    #[test]
    fn the_selection_stands_out_from_the_other_matches_in_every_theme() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/themes");
        let mut themes = vec![("built-in".to_string(), false, CustomTheme::default())];
        themes.push(("built-in".to_string(), true, CustomTheme::default()));
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let file = path.file_stem().unwrap().to_string_lossy().into_owned();
            let read = crate::ui::theme_file::read_file(&path).unwrap();
            for (dark, theme) in read.themes() {
                themes.push((file.clone(), dark, theme.clone()));
            }
        }
        let mut lost = Vec::new();
        for (file, dark, theme) in &themes {
            for bits in 0..8 {
                let look = Look::from_bits(bits);
                let c = colors_with(*dark, look, &Overrides::of(theme));
                let apart = nearest_other(c.text_selection, &c, true);
                // As asked for, or by the theme's own text where that is fainter.
                let min = (selection_contrast(&c) * 0.85)
                    .max(3.0)
                    .min(contrast_ratio(c.text, c.text_background));
                let readable = contrast_ratio(c.text, c.text_selection);
                if apart <= CLEARLY_APART || readable < min - 0.05 {
                    lost.push(format!(
                        "{file} dark={dark} {look:?}: selection {apart}, text {readable:.2}:1"
                    ));
                }
                // The other places of the same text are another color than the lines, the
                // changed words, the selection and the matches of a search.
                let apart = nearest_other(c.text_occurrence, &c, false);
                if apart <= CLEARLY_APART {
                    lost.push(format!("{file} dark={dark} {look:?}: same text {apart}"));
                }
            }
        }
        assert!(lost.is_empty(), "{} lost:\n{}", lost.len(), lost.join("\n"));
    }

    #[test]
    fn shipped_themes_show_the_text_occurrence_highlight_in_every_look() {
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
                    let readable = contrast_ratio(c.text, c.text_occurrence);
                    if readable < min {
                        lost.push(format!("{file} dark={dark} {look:?}: text {readable:.2}:1"));
                    }
                    let nearest = text_backgrounds(&c)
                        .map(|o| color_distance(c.text_occurrence, o))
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
    fn a_theme_without_a_text_occurrence_color_gets_one_made_of_its_text_colors() {
        let theme = |colors: &[(&str, &str)]| CustomTheme {
            diff: colors
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            ..Default::default()
        };
        let built_in = custom_colors(true, &theme(&[])).text_occurrence;
        // Other colors leave the built-in one.
        let c = custom_colors(true, &theme(&[("search_match", "#102030")]));
        assert_eq!(c.text_occurrence, built_in);
        // New text colors bring a highlight between them.
        let own = [("text", "#002B36"), ("text_background", "#FDF6E3")];
        let c = custom_colors(true, &theme(&own));
        assert_ne!(c.text_occurrence, built_in);
        assert!(color_distance(c.text_occurrence, c.text_background) > 24);
        assert!(contrast_ratio(c.text, c.text_occurrence) >= 3.0);
        // So does a new application background, which the compare views take.
        let surface = CustomTheme {
            ui: [("background".to_string(), "#301030".to_string())].into(),
            ..Default::default()
        };
        let c = custom_colors(true, &surface);
        assert_ne!(c.text_occurrence, built_in);
        assert!(color_distance(c.text_occurrence, c.text_background) > 24);
        // A color the theme sets is taken as it is.
        let set = [own[0], own[1], ("text_occurrence", "#123456")];
        let c = custom_colors(true, &theme(&set));
        assert_eq!(c.text_occurrence, rgb(0x123456));
    }

    #[test]
    fn selected_text_stays_readable_whatever_the_theme_colors() {
        // Light text on a dark background in a light theme, which leaves the selection unset.
        let theme = CustomTheme {
            diff: [("text", "#E0E0E0"), ("text_background", "#202020")]
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            ..Default::default()
        };
        let built_in = text_selection_fill(false);
        let c = custom_colors(false, &theme);
        assert!(
            contrast_ratio(c.text, built_in) < 3.0,
            "the case this is for"
        );
        assert_ne!(c.text_selection, built_in);
        assert!(contrast_ratio(c.text, c.text_selection) >= 4.5);
        // A selection color the theme sets is its own, outside high contrast.
        let mut set = theme.clone();
        set.diff.insert("text_selection".into(), "#FFFFFF".into());
        assert_eq!(custom_colors(false, &set).text_selection, rgb(0xFFFFFF));
        // In high contrast, every look keeps the text on it readable. High contrast takes the
        // application's text color, so a dark background is looked at in the dark mode only.
        for bits in 0..8 {
            let look = Look::from_bits(bits);
            if !look.high_contrast {
                continue;
            }
            for dark in [false, true] {
                let plain = CustomTheme::default();
                let customs: &[&CustomTheme] = if dark {
                    &[&theme, &set, &plain]
                } else {
                    &[&plain]
                };
                for &custom in customs {
                    let c = colors_with(dark, look, &Overrides::of(custom));
                    assert!(
                        contrast_ratio(c.text, c.text_selection) >= 4.5,
                        "{dark} {look:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn dim_and_accent_text_stay_readable_on_a_selected_row() {
        // Selected rows show their secondary lines and links in these colors.
        for dark in [false, true] {
            let p = base_palette(dark);
            for (name, fg) in [("text_dim", p.text_dim), ("accent", p.accent)] {
                let ratio = contrast_ratio(fg, p.item_selected);
                assert!(
                    ratio >= 4.5,
                    "dark={dark} {name} on item_selected: {ratio:.2}"
                );
            }
            // Still apart from the window, so a selection shows.
            assert!(
                contrast_ratio(p.item_selected, p.background) >= 1.2,
                "dark={dark}"
            );
        }
    }

    #[test]
    fn a_theme_can_set_the_selection_color_of_the_compare_views() {
        for (dark, built_in, fields) in [(false, 0xA99BF2, 0xE5E9FD), (true, 0x5A48B0, 0x232E5A)] {
            let plain = custom_colors(dark, &CustomTheme::default());
            assert_eq!(plain.text_selection, rgb(built_in));
            // The fields of the application take the selected item color.
            assert_eq!(base_palette(dark).item_selected, rgb(fields));
            let theme = CustomTheme {
                diff: [("text_selection".to_string(), "#80A040".to_string())].into(),
                ..Default::default()
            };
            let c = custom_colors(dark, &theme);
            assert_eq!(c.text_selection, rgb(0x80A040));
            assert_eq!(c.text_occurrence, plain.text_occurrence);
        }
    }

    #[test]
    fn status_label_inks_meet_text_contrast_when_omitted_or_too_faint() {
        use crate::ui::theme_contrast::TEXT;
        // Omit moved: fallback is not sides[1]; the painted ink still meets AA text contrast.
        let omit_moved = CustomTheme {
            diff: [
                ("change_marker".to_string(), "#808080".to_string()),
                ("text_background".to_string(), "#FFFFFF".to_string()),
            ]
            .into(),
            ..Default::default()
        };
        let c = custom_colors(false, &omit_moved);
        assert_ne!(c.moved, c.ui.sides[1]);
        assert!(contrast_ratio(c.moved, c.text_background) >= TEXT);
        // A ready-made mid gray only meets mark contrast until ensured for status labels.
        let faint = CustomTheme {
            diff: [
                ("modified".to_string(), "#808080".to_string()),
                ("moved".to_string(), "#8C71AB".to_string()),
                ("unchanged".to_string(), "#8C8C8C".to_string()),
                ("text_background".to_string(), "#FFFFFF".to_string()),
            ]
            .into(),
            ..Default::default()
        };
        let c = custom_colors(false, &faint);
        for (name, ink) in [
            ("modified", c.modified),
            ("moved", c.moved),
            ("unchanged", c.unchanged),
        ] {
            let r = contrast_ratio(ink, c.text_background);
            assert!(r >= TEXT, "{name} {ink:?}: {r:.2}:1");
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
                assert!(dist(p.control_hover, p.control_pressed) > 10);
                // Flat items and grouped buttons show hover and press on each surface below.
                for (below, hover, press) in [
                    (p.menu_background, p.item_hover, p.item_pressed),
                    (p.view_background, p.item_hover, p.item_pressed),
                    (p.bar_background, p.item_hover, p.item_pressed),
                    (
                        p.control_group,
                        p.control_group_hover,
                        p.control_group_pressed,
                    ),
                    (
                        p.bar_background,
                        p.control_group_hover,
                        p.control_group_pressed,
                    ),
                ] {
                    assert!(dist(below, below.blend(hover)) > 10);
                    assert!(dist(below.blend(hover), below.blend(press)) > 10);
                }
                assert!(dist(p.accent, p.accent_hover) > 20);
                assert!(dist(p.accent_hover, p.accent_pressed) > 20);
                // Disabled labels are dimmer than secondary text but still readable.
                assert!(dist(p.text_disabled, p.background) < dist(p.text_dim, p.background));
                assert!(dist(p.text_disabled, p.background) > 120);
                // Sides keep distinct identity colors.
                assert!(dist(p.sides[0], p.sides[1]) > 60 && dist(p.sides[1], p.sides[2]) > 60);
            }
        }
    }
}
