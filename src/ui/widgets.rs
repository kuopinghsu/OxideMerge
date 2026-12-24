//! Shared widgets: buttons, toolbars, chips, segmented controls, scrollbars and the location pane.

use crate::ui::icons;
pub use crate::ui::icons::Icon;
use crate::ui::theme::{self, Palette};
use egui::{
    Align2, Color32, CornerRadius, FontId, Margin, Rect, Response, Role, Sense, Stroke, StrokeKind,
    Ui, Vec2, WidgetInfo,
};

pub fn pal(ui: &Ui) -> Palette {
    theme::palette(ui.visuals().dark_mode)
}

fn start_focus_id() -> egui::Id {
    egui::Id::unique("oxidemerge_start_focus")
}

/// Notes which control has the keyboard as a frame begins, before the widgets drawn in it
/// move it on, as they do on Tab.
pub fn note_start_focus(ctx: &egui::Context) {
    let focused = ctx.memory(|m| m.focused());
    ctx.data_mut(|d| d.insert_temp(start_focus_id(), focused));
}

/// The control that had the keyboard when this frame's keys were pressed.
pub fn start_focus(ctx: &egui::Context) -> Option<egui::Id> {
    ctx.data(|d| d.get_temp::<Option<egui::Id>>(start_focus_id()))
        .flatten()
}

fn modal_id() -> egui::Id {
    egui::Id::unique("oxidemerge_modal_open")
}

/// Marks whether an application dialog is open, so views ignore keys meant for the dialog.
pub fn set_modal_open(ctx: &egui::Context, open: bool) {
    ctx.data_mut(|d| d.insert_temp(modal_id(), open));
}

pub fn modal_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(modal_id()).unwrap_or(false))
}

#[derive(Clone, Copy, PartialEq)]
enum Look {
    Ghost,
    Primary,
    /// A call to action that deletes or overwrites: [`Look::Primary`] in the danger color.
    Danger,
    /// Bordered, for secondary dialog actions.
    Secondary,
    Toggle(bool),
    Segment(bool),
}

/// The size of an icon beside a button's text.
fn icon_size() -> f32 {
    theme::icon_px(16.0)
}

/// Tag of the area inside a button group's track, see [`outlined_group`].
const GROUP_TAG: &str = "oxidemerge.button_group";

/// Whether `ui` is inside the track of a button group.
fn in_group(ui: &Ui) -> bool {
    ui.stack().iter().any(|s| s.info.tags.contains(GROUP_TAG))
}

/// The fill of a button on a group's track: inset from the track's edge, as segments are,
/// since a tool group's track has no room above and below its buttons.
fn track_fill(rect: Rect) -> (Rect, u8) {
    let inset = Vec2::new(1.0, f32::from(theme::space::XXS));
    (rect.shrink2(inset), theme::radius::SM)
}

/// Formats a tooltip with the keyboard shortcut that does the same thing, written like the
/// Help & Shortcuts dialog writes it.
pub fn with_key(tip: &str, key: &str) -> String {
    format!("{tip}  ({})", key_text(key))
}

/// A shortcut written like "Ctrl+Shift+S", as this platform shows it. Ctrl stands for Command on
/// macOS, which writes modifiers as symbols in its own order: ⇧⌘S. "Control+" is the Control key
/// on every platform.
pub fn key_text(keys: &str) -> String {
    if cfg!(target_os = "macos") {
        mac_keys(keys)
    } else {
        keys.replace("Control+", "Ctrl+")
    }
}

fn mac_keys(keys: &str) -> String {
    let mut rest = keys;
    let mut held = [false; 4];
    'strip: loop {
        for (i, prefix) in ["Control+", "Alt+", "Shift+", "Ctrl+"]
            .into_iter()
            .enumerate()
        {
            if let Some(r) = rest.strip_prefix(prefix).filter(|r| !r.is_empty()) {
                held[i] = true;
                rest = r;
                continue 'strip;
            }
        }
        break;
    }
    let mut out: String = ['⌃', '⌥', '⇧', '⌘']
        .into_iter()
        .zip(held)
        .filter_map(|(symbol, on)| on.then_some(symbol))
        .collect();
    out.push_str(rest);
    out
}

/// Whether a text field has keyboard focus, so keys type rather than run commands.
pub fn typing(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.focused())
        .is_some_and(|id| egui::text_edit::TextEditState::load(ctx, id).is_some())
}

fn ring_drawn_id() -> egui::Id {
    egui::Id::unique("oxidemerge_focus_ring_drawn")
}

/// Focus-colored outline around a widget that has keyboard focus (focus only moves with Tab).
pub fn focus_ring(ui: &Ui, resp: &Response, rect: Rect, radius: u8) {
    if resp.has_focus() {
        // Drawn here, to this widget's shape: [`paint_focus`] leaves it be.
        let pass = ui.ctx().cumulative_pass_nr();
        ui.ctx()
            .data_mut(|d| d.insert_temp(ring_drawn_id(), (resp.id, pass)));
        ui.painter().rect_stroke(
            rect.expand(1.5),
            radius as f32 + 1.5,
            Stroke::new(2.0_f32, pal(ui).focus),
            StrokeKind::Outside,
        );
    }
}

/// Outlines the widget with the keyboard focus in the focus color, at the end of a frame, for
/// those that do not draw a [`focus_ring`] of their own: egui's buttons, menu titles and
/// check boxes show it only as they show the pointer over them. Text fields show it by their
/// cursor and border.
pub fn paint_focus(ctx: &egui::Context) {
    let Some(id) = ctx.memory(|m| m.focused()) else {
        return;
    };
    let drawn = ctx.data(|d| d.get_temp::<(egui::Id, u64)>(ring_drawn_id()));
    if drawn == Some((id, ctx.cumulative_pass_nr()))
        || egui::text_edit::TextEditState::load(ctx, id).is_some()
    {
        return;
    }
    let Some(r) = ctx.read_response(id) else {
        return;
    };
    // A popup that just closed keeps the focus for a frame, on a layer no longer shown.
    if !r.rect.is_positive() || !ctx.memory(|m| m.areas().is_visible(&r.layer_id)) {
        return;
    }
    let color = theme::palette(ctx.global_style().visuals.dark_mode).focus;
    // Cut off where the widget is, as a list scrolled under its edge cuts it.
    ctx.layer_painter(r.layer_id)
        .with_clip_rect(r.interact_rect.expand(4.0))
        .rect_stroke(
            r.rect.expand(1.5),
            theme::radius::SM as f32 + 1.5,
            Stroke::new(2.0_f32, color),
            StrokeKind::Outside,
        );
}

/// The fill of a raised control: rest, under the pointer or pressed.
fn raised_fill(p: &Palette, pressed: bool, hovered: bool) -> Color32 {
    if pressed {
        p.control_pressed
    } else if hovered {
        p.control_hover
    } else {
        p.control
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_button(
    ui: &mut Ui,
    icon: Option<Icon>,
    text: &str,
    a11y_label: &str,
    font: FontId,
    min: Vec2,
    look: Look,
    enabled: bool,
) -> Response {
    let p = pal(ui);
    let ui_enabled = ui.is_enabled();
    // Whether it can be used; in a disabled part of a dialog it can't.
    let usable = enabled && ui_enabled;
    // Whether it is drawn in the colors of a disabled button. Other buttons in a disabled part
    // of a dialog keep their colors, faded by egui with the rest; a call to action is drawn
    // gray at full strength instead, as a faded accent left pale text on pale blue. Only that
    // fade is undone, not one its parents apply, such as a toast's.
    let filled = matches!(look, Look::Primary | Look::Danger);
    let drawn_disabled = !enabled || (!ui_enabled && filled);
    let mut painter = ui.painter().clone();
    if !ui_enabled && filled {
        // `multiply_opacity` takes no factor above 1, so the opacity is set instead.
        let undone = painter.opacity() / ui.visuals().disabled_alpha().max(0.01);
        painter.set_opacity(undone.min(1.0));
    }
    let fg = match look {
        // On the gray of a disabled call to action, dimmed text that can still be read.
        Look::Primary | Look::Danger if drawn_disabled => p.text_dim,
        _ if drawn_disabled => p.text_disabled,
        Look::Primary | Look::Danger => p.accent_text,
        Look::Toggle(true) => p.accent,
        _ => p.text,
    };
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, fg);
    // An empty galley still has a line height. Icon-only buttons use their supplied size.
    let text_size = if text.is_empty() {
        Vec2::ZERO
    } else {
        galley.size()
    };
    let icon_w = match (icon.is_some(), text.is_empty()) {
        (false, _) => 0.0,
        (true, true) => icon_size(),
        (true, false) => icon_size() + 6.0,
    };
    let size = Vec2::new(
        (icon_w + text_size.x + 20.0).max(min.x),
        min.y.max(text_size.y + 8.0),
    );
    let (rect, resp) = ui.allocate_exact_size(
        size,
        if usable {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    resp.widget_info(|| match look {
        Look::Toggle(on) => WidgetInfo::selected(Role::CheckBox, usable, on, a11y_label),
        Look::Segment(on) => WidgetInfo::selected(Role::RadioButton, usable, on, a11y_label),
        _ => WidgetInfo::labeled(Role::Button, usable, a11y_label),
    });
    if ui.is_rect_visible(rect) {
        let hovered = usable && resp.hovered();
        let pressed = usable && resp.is_pointer_button_down_on();
        let grouped = in_group(ui);
        // Flat buttons tint like the surface below: a group's track, or the window and bars.
        let (flat_hover, flat_pressed) = if matches!(look, Look::Segment(_)) || grouped {
            (p.control_group_hover, p.control_group_pressed)
        } else {
            (p.item_hover, p.item_pressed)
        };
        // A tool group's track has no room above and below its buttons, so their fill keeps a
        // margin to its edge, as segments do; segments have it from their own track.
        let (fill_rect, radius) = if grouped && !matches!(look, Look::Segment(_)) {
            track_fill(rect)
        } else {
            (rect, theme::radius::MD)
        };
        let (fill, stroke) = match look {
            Look::Primary => (
                // Gray rather than a faded accent, which left pale text on pale blue.
                if drawn_disabled {
                    p.control_pressed
                } else if pressed {
                    p.accent_pressed
                } else if hovered {
                    p.accent_hover
                } else {
                    p.accent
                },
                Stroke::NONE,
            ),
            Look::Danger => (
                if drawn_disabled {
                    p.control_pressed
                } else {
                    p.danger.lerp_to_gamma(
                        p.text,
                        match (pressed, hovered) {
                            (true, _) => 0.3,
                            (_, true) => 0.15,
                            _ => 0.0,
                        },
                    )
                },
                Stroke::NONE,
            ),
            Look::Secondary => (
                raised_fill(&p, pressed, hovered),
                Stroke::new(1.0_f32, if hovered { p.accent } else { p.border_strong }),
            ),
            // An on toggle is raised like the selected segment, its icon in the accent.
            Look::Toggle(true) => (
                raised_fill(&p, pressed, hovered),
                Stroke::new(1.0_f32, if hovered { p.accent } else { p.border }),
            ),
            // The selected segment is a raised button on the group's track.
            Look::Segment(true) => (p.control, Stroke::new(1.0_f32, p.border)),
            _ if pressed => (flat_pressed, Stroke::NONE),
            _ if hovered => (flat_hover, Stroke::NONE),
            _ => (Color32::TRANSPARENT, Stroke::NONE),
        };
        painter.rect(
            fill_rect,
            CornerRadius::same(radius),
            fill,
            stroke,
            StrokeKind::Inside,
        );
        let left = rect.center().x - (icon_w + text_size.x) / 2.0;
        if let Some(icon) = icon {
            let r = Rect::from_center_size(
                egui::pos2(left + icon_size() / 2.0, rect.center().y),
                Vec2::splat(icon_size()),
            );
            icons::paint(&painter, r, icon, fg);
        }
        if !text.is_empty() {
            let pos = egui::pos2(left + icon_w, rect.center().y - galley.size().y / 2.0);
            painter.galley(pos, galley, fg);
        }
        focus_ring(ui, &resp, fill_rect, radius);
    }
    if usable {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// The outline of an unchecked checkbox or radio button: about 3:1 against its fill, as
/// boundaries of controls need, where the border of other controls is barely there.
pub fn mark_outline(p: &Palette) -> Color32 {
    p.border_strong.lerp_to_gamma(p.text_dim, 0.7)
}

/// Runs `add` with checkboxes and radio buttons outlined by [`mark_outline`], in the accent
/// color on hover like other raised controls. The style is changed and put back around `add`,
/// rather than in a child `Ui`, which would lay out differently in a grid's cell.
pub fn with_marks<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal(ui);
    let before = (
        ui.visuals().widgets.inactive.bg_stroke,
        ui.visuals().widgets.hovered.bg_stroke,
    );
    let w = &mut ui.visuals_mut().widgets;
    w.inactive.bg_stroke = Stroke::new(1.0_f32, mark_outline(&p));
    w.hovered.bg_stroke = Stroke::new(1.0_f32, p.accent);
    let out = add(ui);
    let w = &mut ui.visuals_mut().widgets;
    (w.inactive.bg_stroke, w.hovered.bg_stroke) = before;
    out
}

/// [`Ui::checkbox`] with a visible outline (see [`with_marks`]). One without a caption is a
/// [`bare_checkbox`].
pub fn checkbox(ui: &mut Ui, checked: &mut bool, text: impl Into<egui::WidgetText>) -> Response {
    let text = text.into();
    // Only in tests: a caption read from a file, such as a column's, may be empty.
    assert!(
        !cfg!(test) || !text.is_empty(),
        "a check box without a caption: use `bare_checkbox`"
    );
    with_marks(ui, |ui| ui.checkbox(checked, text))
}

/// A [`checkbox`] without a caption, as at the start of a row. A screen reader calls it `name`.
pub fn bare_checkbox(ui: &mut Ui, checked: &mut bool, name: impl Into<String>) -> Response {
    with_marks(ui, |ui| ui.checkbox(checked, "")).accessible_name(name)
}

/// [`Ui::radio`] with a visible outline (see [`with_marks`]).
pub fn radio(ui: &mut Ui, selected: bool, text: impl Into<egui::WidgetText>) -> Response {
    with_marks(ui, |ui| ui.radio(selected, text))
}

/// [`Ui::radio_value`] with a visible outline (see [`with_marks`]).
pub fn radio_value<V: PartialEq>(
    ui: &mut Ui,
    current: &mut V,
    alternative: V,
    text: impl Into<egui::WidgetText>,
) -> Response {
    with_marks(ui, |ui| ui.radio_value(current, alternative, text))
}

/// Non-interactive icon in the flow of a layout, for example before a label.
pub fn inline_icon(ui: &mut Ui, icon: Icon, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(icon_size()), Sense::hover());
    icons::paint(ui.painter(), rect, icon, color);
    resp
}

/// Icon at caption size in the flow of a layout, such as a sort or priority mark.
pub fn small_icon(ui: &mut Ui, icon: Icon, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(theme::icon_px(12.0)), Sense::hover());
    icons::paint(ui.painter(), rect, icon, color);
    resp
}

/// Frameless icon button the size of a row's text, such as a tree disclosure; `label` names it
/// for assistive technologies.
pub fn mini_icon_button(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(theme::icon_px(16.0)), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered();
        if hovered {
            ui.painter()
                .rect_filled(rect, theme::radius::XS, p.item_hover);
        }
        let fg = if hovered { p.text } else { p.text_dim };
        icons::paint(ui.painter(), rect.shrink(2.5), icon, fg);
        focus_ring(ui, &resp, rect, theme::radius::XS);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
}

/// Square toolbar button showing an icon; highlights on hover.
pub fn icon_button(ui: &mut Ui, icon: Icon, tip: &str) -> Response {
    icon_button_enabled(ui, true, icon, tip)
}

/// [`icon_button`] that stays raised while `on`.
#[allow(dead_code)]
pub fn icon_button_toggle(ui: &mut Ui, on: bool, icon: Icon, tip: &str) -> Response {
    paint_button(
        ui,
        Some(icon),
        "",
        tip,
        FontId::proportional(theme::size::control()),
        icon_button_size(ui),
        Look::Toggle(on),
        true,
    )
    .on_hover_text(tip)
}

/// [`icon_button_toggle`] as low as the status bar.
pub fn status_toggle(ui: &mut Ui, icon: Icon, on: bool, tip: &str) -> Response {
    let height = (theme::density::status_bar() - 4.0).max(18.0);
    paint_button(
        ui,
        Some(icon),
        "",
        tip,
        FontId::proportional(theme::size::small()),
        Vec2::new(height + 6.0, height),
        Look::Toggle(on),
        true,
    )
    .on_hover_text(tip)
}

/// Smallest width of an [`icon_button`] at the classic interface size.
const ICON_BUTTON_MIN_WIDTH: f32 = 30.0;

/// Size an [`icon_button`] takes at the interface font and density in use: a row that holds
/// them, or a field that leaves room for one after it, is measured with this rather than a
/// fixed number.
pub fn icon_button_size(ui: &Ui) -> Vec2 {
    let text_h = ui.fonts_mut(|f| f.row_height(&FontId::proportional(theme::size::control())));
    let height = theme::density::toolbar_button().max(text_h + 8.0);
    Vec2::new(
        ICON_BUTTON_MIN_WIDTH
            .max(icon_size() + 20.0)
            .max(height + 4.0),
        height,
    )
}

/// Width for a dialog's text field or combo box: `want` when there is room for it, otherwise
/// what is left on the row after `trailing` (the controls that follow it), so a field never
/// pushes a fixed-width dialog wider when the window is narrow, the interface font large or a
/// translated label long.
pub fn field_width(ui: &Ui, want: f32, trailing: f32) -> f32 {
    want.min(ui.available_width() - trailing).max(60.0)
}

pub fn icon_button_enabled(ui: &mut Ui, enabled: bool, icon: Icon, tip: &str) -> Response {
    icon_button_enabled_tips(ui, enabled, icon, tip, tip)
}

/// Like [`icon_button_enabled`], with a separate tooltip when the control cannot be used.
pub fn icon_button_enabled_tips(
    ui: &mut Ui,
    enabled: bool,
    icon: Icon,
    tip: &str,
    disabled_tip: &str,
) -> Response {
    paint_button(
        ui,
        Some(icon),
        "",
        tip,
        FontId::proportional(theme::size::control()),
        icon_button_size(ui),
        Look::Ghost,
        enabled,
    )
    .on_hover_text(tip)
    .on_disabled_hover_text(disabled_tip)
}

/// Height of an item on the title bar: a menu title as egui sizes it in this `ui`, so the bar's
/// other controls can share its line.
pub fn bar_item_height(ui: &Ui) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let text_h = ui.fonts_mut(|f| f.row_height(&font));
    let s = ui.spacing();
    s.interact_size.y.max(text_h + 2.0 * s.button_padding.y)
}

/// [`icon_button`] as tall as the title bar's menu titles ([`bar_item_height`]), so the icons
/// at the end of the bar sit on the same line as the menus.
pub fn bar_icon_button(ui: &mut Ui, icon: Icon, tip: &str) -> Response {
    let size = Vec2::new(icon_button_size(ui).x, bar_item_height(ui));
    paint_button(
        ui,
        Some(icon),
        "",
        tip,
        FontId::proportional(theme::size::control()),
        size,
        Look::Ghost,
        true,
    )
    .on_hover_text(tip)
}

/// [`icon_button`] whose tooltip adds `hint`, dimmed, below `tip`; it is named by `tip` alone.
pub fn icon_button_hint(ui: &mut Ui, icon: Icon, tip: &str, hint: &str) -> Response {
    paint_button(
        ui,
        Some(icon),
        "",
        tip,
        FontId::proportional(theme::size::control()),
        icon_button_size(ui),
        Look::Ghost,
        true,
    )
    .on_hover_ui(|ui| {
        ui.set_max_width(340.0);
        ui.label(tip);
        tip_hint(ui, hint);
    })
}

//------------------------------------------------------------------------------
// - Weak text gets its color when the label is built, so the tooltip recolor can't reach
//   it; the hint takes the tooltip colors directly.
//------------------------------------------------------------------------------
/// Adds `hint` below a tooltip's title, in the tooltip text color muted toward its background.
fn tip_hint(ui: &mut Ui, hint: &str) {
    let p = pal(ui);
    let muted = p.tooltip_text.lerp_to_gamma(p.tooltip_background, 0.3);
    ui.label(egui::RichText::new(hint).color(muted));
}

/// Frameless text button that highlights on hover.
pub fn ghost_button(ui: &mut Ui, label: &str) -> Response {
    ghost_button_named(ui, label, label)
}

/// [`ghost_button`] whose short label needs a fuller name for assistive technologies.
pub fn ghost_button_named(ui: &mut Ui, label: &str, name: &str) -> Response {
    paint_button(
        ui,
        None,
        label,
        name,
        FontId::proportional(theme::size::control()),
        Vec2::new(0.0, theme::density::toolbar_button()),
        Look::Ghost,
        true,
    )
}

/// Frameless button with an icon before its label.
pub fn ghost_icon_button(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    ghost_icon_button_enabled(ui, true, icon, label)
}

/// [`ghost_icon_button`], shown disabled when it cannot be used now.
pub fn ghost_icon_button_enabled(ui: &mut Ui, enabled: bool, icon: Icon, label: &str) -> Response {
    paint_button(
        ui,
        Some(icon),
        label,
        label,
        FontId::proportional(theme::size::control()),
        Vec2::new(0.0, theme::density::toolbar_button()),
        Look::Ghost,
        enabled,
    )
}

/// Compact button for a bar of actions; accent-filled when `primary`.
pub fn bar_button(
    ui: &mut Ui,
    enabled: bool,
    icon: Option<Icon>,
    label: &str,
    primary: bool,
) -> Response {
    let look = if primary { Look::Primary } else { Look::Ghost };
    let size = Vec2::new(0.0, 26.0);
    paint_button(
        ui,
        icon,
        label,
        label,
        FontId::proportional(theme::size::dense()),
        size,
        look,
        enabled,
    )
}

/// How wide a [`bar_button`] is, to tell what fits a bar before it is laid out.
pub fn bar_button_width(ui: &Ui, icon: bool, label: &str) -> f32 {
    button_width(ui, icon, label, theme::size::dense())
}

/// [`bar_button_width`] of a [`ghost_icon_button`].
pub fn ghost_icon_button_width(ui: &Ui, label: &str) -> f32 {
    button_width(ui, true, label, theme::size::control())
}

/// How wide [`paint_button`] draws a button with a label.
fn button_width(ui: &Ui, icon: bool, label: &str, size: f32) -> f32 {
    let font = FontId::proportional(size);
    let text = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER);
    let icon = if icon { icon_size() + 6.0 } else { 0.0 };
    icon + text.size().x + 20.0
}

/// The room a [`tool_extra`] takes on its row besides its content.
pub fn tool_extra_gap(ui: &Ui) -> f32 {
    let gap = if theme::look().compact { 2.0 } else { 4.0 };
    2.0 * gap + ui.spacing().item_spacing.x
}

/// A [`bar_button`] without an icon or stress whose short label needs a fuller name for
/// assistive technologies.
pub fn bar_button_named(ui: &mut Ui, label: &str, name: &str) -> Response {
    paint_button(
        ui,
        None,
        label,
        name,
        FontId::proportional(theme::size::dense()),
        Vec2::new(0.0, 26.0),
        Look::Ghost,
        true,
    )
}

/// Accent-filled call-to-action button.
pub fn primary_button(ui: &mut Ui, label: &str) -> Response {
    paint_button(
        ui,
        None,
        label,
        label,
        theme::semibold(theme::size::body()),
        Vec2::new(96.0, 32.0),
        Look::Primary,
        true,
    )
}

/// [`primary_button`] in the danger color, for a call to action that deletes or overwrites.
pub fn danger_button(ui: &mut Ui, label: &str) -> Response {
    paint_button(
        ui,
        None,
        label,
        label,
        theme::semibold(theme::size::body()),
        Vec2::new(96.0, 32.0),
        Look::Danger,
        true,
    )
}

/// Neutral bordered button for secondary dialog actions.
pub fn secondary_button(ui: &mut Ui, label: &str) -> Response {
    paint_button(
        ui,
        None,
        label,
        label,
        FontId::proportional(theme::size::body()),
        Vec2::new(88.0, 32.0),
        Look::Secondary,
        true,
    )
}

/// A small secondary button, 24 tall in the small font, for actions inside a list of
/// results (go to source, copy a value across) where bar-sized buttons would crowd the rows.
pub fn compact_button(ui: &mut Ui, label: &str) -> Response {
    paint_button(
        ui,
        None,
        label,
        label,
        FontId::proportional(theme::size::small()),
        Vec2::new(0.0, 24.0),
        Look::Secondary,
        true,
    )
}

/// [`compact_button`] that stays highlighted while `on`, as the row being edited; framed like
/// the compact buttons beside it while off.
pub fn compact_toggle_button(ui: &mut Ui, on: bool, label: &str) -> Response {
    paint_button(
        ui,
        None,
        label,
        label,
        FontId::proportional(theme::size::small()),
        Vec2::new(0.0, 24.0),
        if on {
            Look::Toggle(true)
        } else {
            Look::Secondary
        },
        true,
    )
}

/// [`compact_button`] led by an icon.
pub fn compact_icon_button(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    paint_button(
        ui,
        Some(icon),
        label,
        label,
        FontId::proportional(theme::size::small()),
        Vec2::new(0.0, 24.0),
        Look::Secondary,
        true,
    )
}

/// [`secondary_button`] at the height of a bar's other controls ([`toggle_button`], a text
/// field), for a row of them rather than a dialog's footer.
pub fn bar_secondary_button(ui: &mut Ui, label: &str) -> Response {
    bar_secondary_button_enabled(ui, true, label)
}

/// [`bar_secondary_button`] that can't be used unless `enabled`: drawn disabled in place,
/// without the nested layout of `add_enabled_ui`, which a wrapped row squeezes into a column.
pub fn bar_secondary_button_enabled(ui: &mut Ui, enabled: bool, label: &str) -> Response {
    paint_button(
        ui,
        None,
        label,
        label,
        FontId::proportional(theme::size::control()),
        Vec2::new(0.0, theme::density::toolbar_button()),
        Look::Secondary,
        enabled,
    )
}

/// Button that stays highlighted while `on` is true.
pub fn toggle_button(ui: &mut Ui, on: &mut bool, label: &str, tip: &str) -> Response {
    toggle_icon_button(ui, on, None, label, tip)
}

/// Toggle showing an icon, optionally followed by a label.
pub fn toggle_icon_button(
    ui: &mut Ui,
    on: &mut bool,
    icon: Option<Icon>,
    label: &str,
    tip: &str,
) -> Response {
    // named by the tip without the key `with_key` adds to it
    let name = if label.is_empty() {
        tip.rsplit_once("  (").map_or(tip, |(name, _)| name)
    } else {
        label
    };
    toggle_button_named(ui, on, icon, label, name, tip)
}

/// [`toggle_icon_button`] named `name` for a screen reader, with `tip` for its tooltip: a
/// tooltip that tells what a click does from the state it is in.
pub fn toggle_button_named(
    ui: &mut Ui,
    on: &mut bool,
    icon: Option<Icon>,
    label: &str,
    name: &str,
    tip: &str,
) -> Response {
    let r = paint_button(
        ui,
        icon,
        label,
        name,
        FontId::proportional(theme::size::control()),
        icon_button_size(ui),
        Look::Toggle(*on),
        true,
    )
    .on_hover_text(tip);
    if r.clicked() {
        *on = !*on;
    }
    r
}

/// Most height of a scrolled list in a dialog drawn `classic` points tall for the size the type
/// scale was made for: taller with bigger text, so it shows as many rows, but never more than
/// half the window, nor less than `classic`.
pub fn list_height(ctx: &egui::Context, classic: f32) -> f32 {
    let grown = classic * theme::ui_scale().max(1.0);
    grown.min(classic.max(ctx.content_rect().height() * 0.5))
}

/// Room kept between a dialog and the top and bottom of the window.
pub const DIALOG_SCREEN_MARGIN: f32 = 24.0;

/// [`list_height`] for the scrolled list of `dialog`, also kept short enough that the whole
/// dialog fits the window: the rest of the dialog (its title, controls, footer) is measured as
/// it was last frame by [`fit_dialog`], as it grows with the interface font. Call
/// [`list_shown`] with the height the list took.
pub fn fitted_list_height(ctx: &egui::Context, dialog: egui::Id, classic: f32) -> f32 {
    let rest = ctx
        .data(|d| d.get_temp::<f32>(dialog.with("fit_rest")))
        .unwrap_or(0.0);
    let room = ctx.content_rect().height() - 2.0 * DIALOG_SCREEN_MARGIN - rest;
    list_height(ctx, classic).min(room).max(classic.min(80.0))
}

/// The list [`fitted_list_height`] sized was `height` tall this frame.
pub fn list_shown(ctx: &egui::Context, dialog: egui::Id, height: f32) {
    ctx.data_mut(|d| d.insert_temp(dialog.with("fit_list"), height));
}

/// The part of `dialog` between its title and its footer, which scrolls when the window is too
/// short for the whole dialog, so that the title and the footer's buttons stay in the window.
/// A list in it sized by [`fitted_list_height`] gives way first. Needs [`fit_dialog`] after the
/// dialog.
pub fn dialog_body<R>(ui: &mut Ui, dialog: egui::Id, add: impl FnOnce(&mut Ui) -> R) -> R {
    let around = ui
        .ctx()
        .data(|d| d.get_temp::<f32>(dialog.with("fit_around")))
        .unwrap_or(0.0);
    let room = ui.ctx().content_rect().height() - 2.0 * DIALOG_SCREEN_MARGIN - around;
    let body = egui::ScrollArea::vertical()
        .id_salt("dialog_body")
        .max_height(room.max(80.0))
        .auto_shrink([false, true])
        .show(ui, add);
    let shown = body.inner_rect.height();
    let hidden = (body.content_size.y - shown).max(0.0);
    ui.ctx()
        .data_mut(|d| d.insert_temp(dialog.with("fit_body"), (shown, hidden)));
    body.inner
}

/// After `dialog` is laid out `height` tall: what it has besides its body and its list, for
/// [`dialog_body`] and [`fitted_list_height`] next frame. Does nothing on a frame it showed
/// neither.
pub fn fit_dialog(ctx: &egui::Context, dialog: egui::Id, height: f32) {
    let (body, list) = ctx.data_mut(|d| {
        (
            d.remove_temp::<(f32, f32)>(dialog.with("fit_body")),
            d.remove_temp::<f32>(dialog.with("fit_list")),
        )
    });
    // The part of the body scrolled out of sight counts, or the list would never give way.
    let hidden = body.map_or(0.0, |(_, hidden)| hidden);
    for (key, rest) in [
        ("fit_around", body.map(|(shown, _)| height - shown)),
        ("fit_rest", list.map(|list| height + hidden - list)),
    ] {
        let Some(rest) = rest else { continue };
        let before = ctx.data(|d| d.get_temp::<f32>(dialog.with(key)));
        if before.is_none_or(|b| (b - rest).abs() > 0.5) {
            ctx.data_mut(|d| d.insert_temp(dialog.with(key), rest));
            ctx.request_repaint();
        }
    }
}

/// Width of a combo box that shows the widest of `texts` without clipping, and never narrower
/// than egui's default: for combo boxes stacked in a column, which then share one width.
pub fn combo_width_for(ui: &Ui, texts: &[&str]) -> f32 {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let widest = texts
        .iter()
        .map(|t| {
            ui.fonts_mut(|f| {
                f.layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE)
                    .size()
                    .x
            })
        })
        .fold(0.0, f32::max);
    let s = ui.spacing();
    s.combo_width
        .max(widest + s.icon_width + s.icon_spacing + 2.0 * s.button_padding.x)
}

/// The height of a [`segmented`] control, which fields beside one take too so their edges line up.
pub fn segmented_height() -> f32 {
    crate::ui::theme::density::segmented()
}

/// Pill-shaped group of mutually exclusive options.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let options: Vec<(T, &str, Option<&str>)> =
        options.iter().map(|&(v, label)| (v, label, None)).collect();
    segmented_tips(ui, value, &options)
}

/// How wide [`segmented`] is away from a toolbar.
fn segmented_width<T>(ui: &Ui, options: &[(T, &str)]) -> f32 {
    let font = FontId::proportional(theme::size::dense());
    let label = |label: &str| {
        let galley =
            (ui.painter()).layout_no_wrap(label.to_owned(), font.clone(), Color32::PLACEHOLDER);
        galley.size().x + 20.0
    };
    let labels: f32 = options.iter().map(|(_, text)| label(text)).sum();
    labels + 2.0 * options.len().saturating_sub(1) as f32 + 2.0 * f32::from(theme::space::XXS)
}

/// [`segmented`] with a tooltip for each choice that has one.
pub fn segmented_tips<T: PartialEq + Copy>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, &str, Option<&str>)],
) -> bool {
    let p = pal(ui);
    let mut changed = false;
    // On a toolbar it is drawn as a tool group is, outlined and as tall, its chosen segment the
    // size of a button pressed in a group; elsewhere the height of fields beside it.
    let (height, stroke, size) = if in_toolbar(ui) {
        (
            toolbar_row_height(ui),
            Stroke::new(1.0_f32, p.border),
            theme::size::control(),
        )
    } else {
        (segmented_height(), Stroke::NONE, theme::size::dense())
    };
    // The track's padding gives way, down to none, to a segment as tall as its label needs,
    // as on a compact toolbar: a taller segment would stand out of the toolbar's row.
    let need = ui.fonts_mut(|f| f.row_height(&FontId::proportional(size))) + 8.0;
    let pad = ((height - 2.0 * stroke.width - need) / 2.0)
        .floor()
        .clamp(0.0, f32::from(theme::space::XXS));
    let segment_h = height - 2.0 * (pad + stroke.width);
    // Size the track to its segments. `row_of` would stretch to the full available width and
    // leave an empty pill background beside short labels such as Dark / Light.
    egui::Frame::new()
        .fill(p.control_group)
        .stroke(stroke)
        // Match [`paint_button`]'s MD so the track and the selected segment share one shape.
        .corner_radius(theme::radius::MD)
        .inner_margin(Margin::symmetric(theme::space::XXS, pad as i8))
        .show(ui, |ui| {
            ui.set_height(segment_h);
            // Seed the horizontal row with the segment height so its default control
            // height cannot shift compact toolbar segments below the row's center.
            ui.spacing_mut().interact_size.y = segment_h;
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal(|ui| {
                ui.set_height(segment_h);
                for (v, label, tip) in options {
                    let sel = *value == *v;
                    let mut r = paint_button(
                        ui,
                        None,
                        label,
                        label,
                        FontId::proportional(size),
                        Vec2::new(0.0, segment_h),
                        Look::Segment(sel),
                        true,
                    );
                    if let Some(tip) = tip {
                        r = r.on_hover_text(*tip);
                    }
                    if r.clicked() && !sel {
                        *value = *v;
                        changed = true;
                    }
                }
            });
        });
    changed
}

/// Width of a find bar's fields.
pub const FIND_FIELD_WIDTH: f32 = 280.0;

/// A one-line field in a bar of buttons, such as the find bar's: as tall as the
/// [`bar_secondary_button`]s and toggles beside it, its text centered in that height. A screen
/// reader calls it by its `hint`.
pub fn bar_field(ui: &mut Ui, text: &mut String, hint: &str) -> Response {
    ui.add(
        egui::TextEdit::singleline(text)
            .hint_text(hint)
            .margin(Vec2::new(
                f32::from(theme::space::MD),
                f32::from(theme::space::XS),
            ))
            .min_size(Vec2::new(0.0, theme::density::toolbar_button()))
            .align(Align2::LEFT_CENTER)
            .desired_width(FIND_FIELD_WIDTH),
    )
    .accessible_name(hint)
}

/// The room the search icon of a find bar takes with the gaps around it, for the row under it
/// (the replace field) to start where the find field does.
pub fn find_icon_room(ui: &Ui) -> f32 {
    2.0 * f32::from(theme::space::XS) + icon_size() + ui.spacing().item_spacing.x
}

/// One choice of a strip that [`segmented`] cannot draw, such as one whose choices can be
/// disabled one by one or that wraps: the same segment as [`segmented`]'s, for a track of
/// `control_group` with [`theme::space::XXS`] padding and radius MD around it. At least
/// `min_width` wide, for strips laid out in even columns.
pub fn segment_button(
    ui: &mut Ui,
    enabled: bool,
    selected: bool,
    label: &str,
    min_width: f32,
) -> Response {
    let height = segmented_height() - 2.0 * f32::from(theme::space::XXS);
    paint_button(
        ui,
        None,
        label,
        label,
        FontId::proportional(theme::size::dense()),
        Vec2::new(min_width, height),
        Look::Segment(selected),
        enabled,
    )
}

/// How wide [`segment_button`] draws `label`.
pub fn segment_button_width(ui: &Ui, label: &str) -> f32 {
    let font = FontId::proportional(theme::size::dense());
    ui.fonts_mut(|f| {
        f.layout_no_wrap(label.to_string(), font, Color32::PLACEHOLDER)
            .size()
            .x
    }) + 20.0
}

/// The Compact rows / Aligned rows choice of the comparison toolbars, as icons named in their
/// tooltips; true when it changed.
pub fn layout_choice(ui: &mut Ui, layout: &mut crate::config::TextLayout) -> bool {
    use crate::config::TextLayout;
    use crate::i18n::tr;
    let p = pal(ui);
    let mut changed = false;
    let pad = f32::from(theme::space::XXS);
    let n = TextLayout::ALL.len() as f32;
    // No taller than the buttons beside it, as in compact density, with its track.
    let seg_h = (24.0 + theme::grow()).min(icon_button_size(ui).y - 2.0 * pad);
    let size = Vec2::new(
        n * (icon_size() + 20.0) + (n - 1.0) * 2.0 + 2.0 * pad,
        seg_h + 2.0 * pad,
    );
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    // Same radius as the segment buttons inside (MD), not a rounder LG track.
    ui.painter()
        .rect_filled(rect, theme::radius::MD, p.control_group);
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink(pad))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    {
        let ui = &mut row;
        ui.spacing_mut().item_spacing.x = 2.0;
        for v in TextLayout::ALL {
            let sel = *layout == v;
            let icon = match v {
                TextLayout::Compact => Icon::RowsCompact,
                TextLayout::Aligned => Icon::RowsAligned,
            };
            let name = tr(v.key());
            let enabled = ui.is_enabled();
            if paint_button(
                ui,
                Some(icon),
                "",
                name,
                FontId::proportional(theme::size::dense()),
                Vec2::new(0.0, seg_h),
                Look::Segment(sel),
                enabled,
            )
            .on_hover_ui(|ui| {
                ui.set_max_width(340.0);
                ui.label(name);
                tip_hint(ui, tr("view.layout_help"));
            })
            .clicked()
                && !sel
            {
                *layout = v;
                changed = true;
            }
        }
    }
    changed
}

/// Width of the magnifier in search fields, and in buttons drawn like one.
const SEARCH_ICON: f32 = 14.0;

/// A button drawn like a search field, for opening a search such as the command palette from the
/// title bar: an icon, `hint`, and the shortcut `keys` at the right end. Named `label` for
/// accessibility.
pub fn search_button(ui: &mut Ui, width: f32, hint: &str, keys: &str, label: &str) -> Response {
    let p = pal(ui);
    // On the title bar, as tall as the menu titles beside it.
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(width, bar_item_height(ui)), Sense::click());
    let hovered = resp.hovered();
    let painter = ui.painter();
    painter.rect(
        rect,
        theme::radius::MD,
        raised_fill(&p, resp.is_pointer_button_down_on(), hovered),
        Stroke::new(1.0_f32, if hovered { p.accent } else { p.border }),
        egui::StrokeKind::Inside,
    );
    // The icon and hint sit where a [`search_edit`]'s do, at the same size.
    let icon_w = theme::icon_px(SEARCH_ICON);
    let icon = Rect::from_center_size(
        egui::pos2(rect.left() + 8.0 + icon_w / 2.0, rect.center().y),
        Vec2::splat(icon_w),
    );
    icons::paint(painter, icon, Icon::Search, p.text_dim);
    // The shortcut first, at the right end, in a box as tall as its text; the hint gets the
    // room left before it, cut short with an ellipsis where the font is large or the
    // shortcut long (Ctrl+K takes more than ⌘K).
    let hint_left = rect.left() + 14.0 + icon_w;
    let mut hint_right = rect.right() - 8.0;
    if !keys.is_empty() {
        let galley = painter.layout_no_wrap(
            key_text(keys),
            FontId::proportional(theme::size::caption()),
            p.text_dim,
        );
        let key_h = (galley.size().y + 4.0).max(18.0).min(rect.height() - 4.0);
        let key = Rect::from_min_size(
            egui::pos2(
                rect.right() - galley.size().x - 16.0,
                rect.center().y - key_h / 2.0,
            ),
            Vec2::new(galley.size().x + 10.0, key_h),
        );
        hint_right = key.left() - 6.0;
        painter.rect_stroke(
            key,
            theme::radius::XS,
            Stroke::new(1.0_f32, p.border),
            egui::StrokeKind::Inside,
        );
        painter.galley(
            egui::pos2(key.left() + 5.0, key.center().y - galley.size().y / 2.0),
            galley,
            p.text_dim,
        );
    }
    let mut job = egui::text::LayoutJob::simple_singleline(
        hint.to_owned(),
        FontId::proportional(theme::size::small()),
        p.text_dim,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width((hint_right - hint_left).max(0.0));
    let galley = painter.layout_job(job);
    painter.galley(
        egui::pos2(hint_left, rect.center().y - galley.size().y / 2.0),
        galley,
        p.text_dim,
    );
    focus_ring(ui, &resp, rect, theme::radius::MD);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The overflow of a [`toolbar`] being laid out: the [`tool_group`]s after the last that fits
/// its row go in a menu behind a More button at the end of it, rather than on more rows.
struct Overflow {
    /// What the toolbar remembers is kept under this.
    id: egui::Id,
    /// The layer the toolbar is on: a popup opened from it is on another.
    layer: egui::LayerId,
    /// The width of what [`toolbar_end`] lays out at the right of the row, as last laid out,
    /// or what [`toolbar_reserve`] leaves.
    end: f32,
    /// Whether [`toolbar_end`] was laid out this frame, so that a width it no longer needs is
    /// let go of.
    end_seen: bool,
    /// Set by [`toolbar_reserve`]: the first group goes in the menu too when the end needs its
    /// room.
    first_too: bool,
    /// The groups the toolbar had last frame.
    groups: usize,
    enabled: bool,
    /// Once a group doesn't fit: the More button, and the menu the groups that don't fit are
    /// laid out in, unseen while it is closed so that their widths and state stay current,
    /// with the place of its background.
    menu: Option<(Response, Ui, egui::layers::ShapeIdx)>,
}

#[cfg(test)]
thread_local! {
    /// The toolbars that took more than one row, by the place of their first row, for tests
    /// to find.
    pub static WRAPPED_TOOLBARS: std::cell::RefCell<Vec<Rect>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

thread_local! {
    /// The overflows of the toolbars being laid out, the innermost last.
    static OVERFLOWS: std::cell::RefCell<Vec<Overflow>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Full-width toolbar strip with a bottom border. The [`tool_group`]s that do not fit its row
/// are in a menu behind a More button at its end; other controls that do not fit continue on
/// another row, whole.
pub fn toolbar<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal(ui);
    // Toolbars side by side share the scope of the panel they are in: each is told apart by
    // its order in it, counted afresh each pass.
    let scope = ui.scope_id();
    let pass = ui.ctx().cumulative_pass_nr();
    let count_id = scope.with("toolbars");
    let nth = ui.data_mut(|d| {
        let (at, n) = d.get_temp_mut_or_insert_with(count_id, || (pass, 0usize));
        if *at != pass {
            (*at, *n) = (pass, 0);
        }
        *n += 1;
        *n
    });
    let id = scope.with(("toolbar", nth));
    let r = egui::Frame::new()
        .fill(p.background)
        .inner_margin(Margin::symmetric(theme::space::MD, theme::space::XS))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let counter = id.with("tool_groups");
                ui.data_mut(|d| d.insert_temp(counter, 0usize));
                let (end, groups) = ui.data(|d| {
                    (
                        d.get_temp::<f32>(id.with("end")).unwrap_or(0.0),
                        d.get_temp::<usize>(id.with("groups")).unwrap_or(0),
                    )
                });
                OVERFLOWS.with_borrow_mut(|o| {
                    o.push(Overflow {
                        id,
                        layer: ui.layer_id(),
                        end,
                        end_seen: false,
                        first_too: false,
                        groups,
                        enabled: ui.is_enabled(),
                        menu: None,
                    })
                });
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                ui.spacing_mut().item_spacing.x = 2.0;
                // A wrapping row centers each control in the height the row has reached so
                // far, which grows as taller ones are added: each group would sit lower than
                // the last. Every control is centered in a row the height of a group instead.
                let row = toolbar_row_height(ui);
                // The space left below the row's top is the row too, or a control would be
                // centered in less than the row.
                ui.set_min_height(row);
                ui.set_row_height(row);
                #[cfg(test)]
                let top = ui.cursor().min.y;
                let r = add(ui);
                #[cfg(test)]
                if ui.cursor().min.y > top + 0.5 {
                    let row = ui.min_rect();
                    WRAPPED_TOOLBARS.with_borrow_mut(|w| w.push(row));
                }
                let overflow = OVERFLOWS.with_borrow_mut(Vec::pop);
                let groups = ui.data(|d| d.get_temp::<usize>(counter)).unwrap_or(0);
                ui.data_mut(|d| d.insert_temp(id.with("groups"), groups));
                if let Some(overflow) = overflow {
                    if !overflow.end_seen {
                        ui.data_mut(|d| d.remove::<f32>(id.with("end")));
                    }
                    finish_overflow(ui, overflow);
                }
                r
            })
            .inner
        });
    let rect = r.response.rect;
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0_f32, p.border),
    );
    r.inner
}

/// The height of a [`toolbar`]'s row: that of a [`tool_group`]'s outline, its buttons and
/// its border, the tallest control on it.
pub fn toolbar_row_height(ui: &Ui) -> f32 {
    icon_button_size(ui).y + 2.0
}

/// Leaves `width` at the right end of the [`toolbar`] being laid out, for what its caller lays
/// out there itself: the groups that would reach into it go in the More menu, the first
/// too. False when even the More button leaves it too little room.
pub fn toolbar_reserve(ui: &Ui, width: f32) -> bool {
    let more = icon_button_size(ui).x + 8.0;
    let fits = ui.available_width() >= more + width;
    // Where it doesn't, the caller puts its end on a row of its own and the groups keep theirs.
    if fits {
        OVERFLOWS.with_borrow_mut(|o| {
            if let Some(o) = o.last_mut() {
                o.end = width;
                o.first_too = true;
            }
        });
    }
    fits
}

/// Lays out `add` at the right end of a `horizontal_wrapped` row, or on a row of its own when
/// what is already on the row leaves it too little room, rather than over it. Its width is
/// remembered under `id` from the frame before.
pub fn row_end<R>(ui: &mut Ui, id: egui::Id, add: impl FnOnce(&mut Ui) -> R) -> R {
    let width: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
    let on_row = ui.cursor().min.x > ui.max_rect().min.x + 1.0;
    // In a wrapped row, what is left of it is what lies right of the cursor.
    let left = ui.max_rect().right() - ui.cursor().min.x;
    if on_row && left < width + ui.spacing().item_spacing.x {
        ui.end_row();
    }
    let r = ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let r = add(ui);
        (r, ui.min_rect().width())
    });
    let (r, used) = r.inner;
    ui.data_mut(|d| d.insert_temp(id, used));
    r
}

/// Whether `ui` is on the row of a [`toolbar`] being laid out, rather than in a popup opened
/// from it.
fn in_toolbar(ui: &Ui) -> bool {
    OVERFLOWS.with_borrow(|o| o.last().is_some_and(|o| o.layer == ui.layer_id()))
}

/// Whether some groups of the [`toolbar`] being laid out are in its More menu.
pub fn toolbar_overflowing() -> bool {
    OVERFLOWS.with_borrow(|o| o.last().is_some_and(|o| o.menu.is_some()))
}

/// Lays out `add` from the right end of a toolbar row; on a row of its own when less than
/// `width` is left on this one. The groups before it leave it that width.
pub fn toolbar_end<R>(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    OVERFLOWS.with_borrow_mut(|o| {
        if let Some(o) = o.last_mut() {
            o.end_seen = true;
            let id = o.id.with("end");
            if ui.data(|d| d.get_temp::<f32>(id)) != Some(width) {
                ui.data_mut(|d| d.insert_temp(id, width));
                ui.ctx().request_repaint();
            }
        }
    });
    if ui.max_rect().right() - ui.cursor().min.x < width {
        ui.end_row();
    }
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add)
        .inner
}

/// A [`tool_group`] shown only when `shown`: a view leaves out the tools it has no use for,
/// rather than show them disabled.
pub fn tool_group_if<R>(
    ui: &mut Ui,
    shown: bool,
    caption: Option<&str>,
    add: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    if shown {
        Some(tool_group(ui, caption, add))
    } else {
        // Counted all the same, so the groups after it keep the widths remembered for them;
        // it takes no room until shown again.
        let order = next_group_order(ui);
        ui.data_mut(|d| d.insert_temp(toolbar_id(ui).with(("tool_group", order)), 0.0_f32));
        None
    }
}

/// What the [`toolbar`] being laid out remembers is kept under this.
fn toolbar_id(ui: &Ui) -> egui::Id {
    OVERFLOWS
        .with_borrow(|o| o.last().map(|o| o.id))
        .unwrap_or_else(|| ui.scope_id())
}

/// The order of the next [`tool_group`] in its toolbar, counted afresh each frame.
fn next_group_order(ui: &Ui) -> usize {
    ui.data_mut(|d| {
        let id = toolbar_id(ui).with("tool_groups");
        debug_assert!(
            d.get_temp::<usize>(id).is_some(),
            "tool_group outside a toolbar"
        );
        let n = d.get_temp_mut_or_default::<usize>(id);
        *n += 1;
        *n
    })
}

/// A letter as tall as those of `text` are, in its script and so in the font that draws it: a
/// capital letter without a descender, or a full square.
fn typical_letter(text: &str) -> &'static str {
    let any = |from: char, to: char| text.chars().any(|c| (from..=to).contains(&c));
    if any('\u{ac00}', '\u{d7a3}') {
        "한"
    } else if any('\u{3040}', '\u{9fff}') {
        "中"
    } else {
        "H"
    }
}

/// Related toolbar buttons in a rounded outline, after an optional caption; only inside
/// [`toolbar`].
pub fn tool_group<R>(ui: &mut Ui, caption: Option<&str>, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal(ui);
    // A group starts a new toolbar row when it did not fit on this one last time. Groups are
    // told apart by their order in the toolbar, which counts them afresh each frame.
    let order = next_group_order(ui);
    let width_id = toolbar_id(ui).with(("tool_group", order));
    let width: f32 = ui.data(|d| d.get_temp(width_id)).unwrap_or(0.0);
    // Compact density tightens the gap between groups.
    let gap = if theme::look().compact { 2.0 } else { 4.0 };
    let first_on_row = ui.cursor().min.x <= ui.max_rect().min.x + 1.0;
    let add = match overflowed(
        ui,
        width_id,
        order,
        width,
        gap,
        first_on_row,
        caption,
        true,
        add,
    ) {
        Ok(r) => return r,
        Err(add) => add,
    };
    ui.add_space(gap);
    let caption = caption.map(|caption| {
        // Laid out the height of the outline beside it, as last drawn (it grows with the font):
        // the row's height is not known yet when the first caption of a row is laid out, which
        // would set it higher. It is painted once the outline is placed, centered on it.
        let lay_out = |text: &str| {
            egui::WidgetText::from(egui::RichText::new(text).size(theme::size::caption()))
                .into_galley(
                    ui,
                    Some(egui::TextWrapMode::Extend),
                    f32::INFINITY,
                    egui::TextStyle::Body,
                )
        };
        let galley = lay_out(caption);
        let letter = lay_out(typical_letter(caption)).mesh_bounds;
        let outline = ui
            .data(|d| d.get_temp::<f32>(width_id.with("height")))
            .unwrap_or(30.0);
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(galley.size().x, outline), Sense::hover());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, galley.text()));
        (rect, galley, letter)
    });
    let r = outlined_group(ui, add);
    let spacing = ui.spacing().item_spacing.x;
    let mut used = r.response.rect.width() + 2.0 * gap + spacing;
    if let Some((caption_rect, galley, letter)) = caption {
        // Sum the widths even when the caption or outline wrapped during this measurement.
        used += caption_rect.width() + spacing;
        // A letter is centered rather than the line: the line of a CJK UI font such as
        // Microsoft JhengHei UI has a deep descent, which would leave the caption a pixel or
        // two above the buttons beside it. It is the same letter for every caption, not the
        // caption's own: those with a "p" or a "g", such as Compare and Merge, would sit higher
        // than the others on the row.
        let ink_mid = if letter.is_finite() && letter.height() > 0.0 {
            letter.center().y
        } else {
            galley.size().y / 2.0
        };
        // On the outline's row: when the outline wrapped onto the next row, as it can before
        // the group's width is known, the caption stays centered on its own place instead.
        let outline = r.response.rect;
        let middle = if caption_rect.y_range().contains(outline.center().y) {
            outline.center().y
        } else {
            caption_rect.center().y
        };
        let ppp = ui.pixels_per_point();
        let y = ((middle - ink_mid) * ppp).round() / ppp;
        // A disabled toolbar's painter already fades it, as it would a label.
        ui.painter()
            .galley(egui::pos2(caption_rect.left(), y), galley, p.text_dim);
    }
    let height = r.response.rect.height();
    let height_id = width_id.with("height");
    let stored = ui.data(|d| d.get_temp::<f32>(height_id));
    if stored.is_none_or(|h| (h - height).abs() > 0.5) {
        ui.data_mut(|d| d.insert_temp(height_id, height));
        ui.ctx().request_repaint();
    }
    ui.add_space(gap);
    if (used - width).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(width_id, used));
        ui.ctx().request_repaint();
    }
    r.inner
}

/// Tools on a [`toolbar`]'s row without the outline of a [`tool_group`], such as a button on
/// its own, which go in its overflow menu as a group does when they don't fit.
pub fn tool_extra<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let order = next_group_order(ui);
    let width_id = toolbar_id(ui).with(("tool_group", order));
    let width: f32 = ui.data(|d| d.get_temp(width_id)).unwrap_or(0.0);
    let gap = if theme::look().compact { 2.0 } else { 4.0 };
    let first_on_row = ui.cursor().min.x <= ui.max_rect().min.x + 1.0;
    let add = match overflowed(
        ui,
        width_id,
        order,
        width,
        gap,
        first_on_row,
        None,
        false,
        add,
    ) {
        Ok(r) => return r,
        Err(add) => add,
    };
    ui.add_space(gap);
    let r = button_row(ui, add);
    ui.add_space(gap);
    let used = r.response.rect.width() + 2.0 * gap + ui.spacing().item_spacing.x;
    if (used - width).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(width_id, used));
        ui.ctx().request_repaint();
    }
    r.inner
}

/// The inner margin of a toolbar's overflow menu.
const OVERFLOW_MARGIN: f32 = 6.0;

/// Lays out group `order` of the toolbar being laid out in its overflow menu, and gives what
/// `add` returns, when it is the first group that doesn't fit the toolbar's row, leaving room
/// for the More button, or comes after one: the groups are measured as last laid out. `Err`
/// gives `add` back for the toolbar's row.
#[allow(clippy::too_many_arguments)]
fn overflowed<R, F: FnOnce(&mut Ui) -> R>(
    ui: &mut Ui,
    width_id: egui::Id,
    order: usize,
    width: f32,
    gap: f32,
    first_on_row: bool,
    caption: Option<&str>,
    outlined: bool,
    add: F,
) -> Result<R, F> {
    let Some((id, end, groups, enabled, spilled, first_too)) = OVERFLOWS.with_borrow(|o| {
        o.last().map(|o| {
            (
                o.id,
                o.end,
                o.groups,
                o.enabled,
                o.menu.is_some(),
                o.first_too,
            )
        })
    }) else {
        return Err(add);
    };
    if !spilled {
        // The first group stays, unless what the toolbar's caller lays out at the end needs
        // its room, as does every group when all that are left fit.
        if first_on_row && !first_too {
            return Err(add);
        }
        let left = ui.max_rect().right() - ui.cursor().min.x - end;
        let scope = id;
        let rest: f32 = width
            + ((order + 1)..=groups)
                .map(|k| {
                    ui.data(|d| d.get_temp::<f32>(scope.with(("tool_group", k))))
                        .unwrap_or(0.0)
                })
                .sum::<f32>();
        let more = icon_button_size(ui).x + 2.0 * gap;
        if rest <= left || width + more <= left {
            return Err(add);
        }
        let open_id = id.with("open");
        let mut open = menu_open(ui.ctx(), open_id);
        ui.add_space(gap);
        let button = toggle_icon_button(
            ui,
            &mut open,
            Some(Icon::More),
            "",
            crate::i18n::tr("toolbar.more"),
        );
        set_menu_open(ui.ctx(), open_id, open);
        let menu = overflow_menu(ui, id, &button, open, enabled);
        let bg = menu.painter().add(egui::Shape::Noop);
        OVERFLOWS.with_borrow_mut(|o| {
            if let Some(o) = o.last_mut() {
                o.menu = Some((button, menu, bg));
            }
        });
    }
    let Some((button, mut menu, bg)) =
        OVERFLOWS.with_borrow_mut(|o| o.last_mut().and_then(|o| o.menu.take()))
    else {
        return Err(add);
    };
    let row = menu.horizontal(|ui| {
        if let Some(caption) = caption {
            ui.label(
                egui::RichText::new(caption)
                    .size(theme::size::caption())
                    .color(pal(ui).text_dim),
            );
        }
        if outlined {
            outlined_group(ui, add).inner
        } else {
            add(ui)
        }
    });
    // Its width on the toolbar's row, as near as is known here.
    let used = row.response.rect.width() + 2.0 * gap + ui.spacing().item_spacing.x;
    if ui
        .data(|d| d.get_temp::<f32>(width_id))
        .is_none_or(|w| (w - used).abs() > 0.5)
    {
        ui.data_mut(|d| d.insert_temp(width_id, used));
        ui.ctx().request_repaint();
    }
    OVERFLOWS.with_borrow_mut(|o| {
        if let Some(o) = o.last_mut() {
            o.menu = Some((button, menu, bg));
        }
    });
    Ok(row.inner)
}

/// The overflow menu of toolbar `id`, below its More button `button` and its right end under
/// the button's while the window has room. Unseen, disabled and out of the window while it is
/// closed.
fn overflow_menu(ui: &Ui, id: egui::Id, button: &Response, open: bool, enabled: bool) -> Ui {
    let screen = ui.ctx().content_rect();
    let width: f32 = ui
        .data(|d| d.get_temp(id.with("menu_width")))
        .unwrap_or(0.0);
    let left = (button.rect.right() - width)
        .min(screen.right() - width)
        .max(screen.left());
    let top = button.rect.bottom() + 4.0;
    let mut inner = Rect::from_min_max(
        egui::pos2(left, top),
        egui::pos2(screen.right(), screen.bottom().max(top + 1.0)),
    )
    .shrink(OVERFLOW_MARGIN);
    if !open {
        // Laid out well away from the window, where its unseen controls are in nothing's way.
        inner = inner.translate(Vec2::new(0.0, -10.0 * screen.height().max(1000.0)));
    }
    let mut builder = egui::UiBuilder::new()
        .layer_id(egui::LayerId::new(egui::Order::Foreground, id.with("menu")))
        .max_rect(inner)
        .layout(egui::Layout::top_down(egui::Align::Min));
    if !open {
        builder = builder.invisible();
    }
    let mut menu = Ui::new(ui.ctx().clone(), id.with("menu_ui"), builder);
    menu.set_style(ui.style().clone());
    // A gap between the groups, one under another.
    menu.spacing_mut().item_spacing.y = theme::space::XS as f32;
    if !enabled {
        menu.disable();
    }
    menu
}

/// Draws a toolbar's overflow menu, when it is open, and closes it on Escape or a click
/// outside it and its button.
fn finish_overflow(ui: &mut Ui, overflow: Overflow) {
    let open_id = overflow.id.with("open");
    let Some((button, menu, bg)) = overflow.menu else {
        // All fit: the menu opens closed when some don't again.
        set_menu_open(ui.ctx(), open_id, false);
        return;
    };
    let rect = menu.min_rect().expand(OVERFLOW_MARGIN);
    let width_id = overflow.id.with("menu_width");
    if ui
        .data(|d| d.get_temp::<f32>(width_id))
        .is_none_or(|w| (w - rect.width()).abs() > 0.5)
    {
        ui.data_mut(|d| d.insert_temp(width_id, rect.width()));
        ui.ctx().request_repaint();
    }
    if !menu_open(ui.ctx(), open_id) {
        return;
    }
    // Esc is the menu's while it is open, as it is a pop-up's, rather than closing the tab.
    let pass = ui.ctx().cumulative_pass_nr();
    ui.data_mut(|d| d.insert_temp(egui::Id::unique(OVERFLOW_OPEN), pass));
    menu.painter().set(
        bg,
        pick_frame(ui)
            .inner_margin(Margin::same(OVERFLOW_MARGIN as i8))
            .paint(menu.min_rect()),
    );
    // Found by the pointer as an area is, so that what it holds can be clicked.
    ui.ctx().memory_mut(|m| {
        m.areas_mut().set_state(
            menu.layer_id(),
            egui::AreaState {
                pivot_pos: Some(rect.min),
                pivot: Align2::LEFT_TOP,
                size: Some(rect.size()),
                interactable: true,
                ..Default::default()
            },
        )
    });
    // Whether the keyboard is in the menu, as last frame: Esc takes it away before it is read.
    let inside_id = overflow.id.with("focus_inside");
    let was_inside = ui.data(|d| d.get_temp::<bool>(inside_id)).unwrap_or(false);
    let inside = ui
        .ctx()
        .memory(|m| m.focused())
        .and_then(|f| ui.ctx().read_response(f))
        .is_some_and(|r| r.layer_id == menu.layer_id());
    ui.data_mut(|d| d.insert_temp(inside_id, inside));
    let escape = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    let outside = ui.input(|i| {
        i.pointer.any_click()
            && i.pointer
                .interact_pos()
                .is_some_and(|p| !rect.contains(p) && !button.rect.contains(p))
    }) && !egui::Popup::is_any_open(ui.ctx());
    if escape || outside {
        set_menu_open(ui.ctx(), open_id, false);
        // Closed with Esc, the keyboard comes back to the button rather than stay on a hidden
        // control; a click outside leaves it to what was clicked.
        if escape && (inside || was_inside) {
            button.request_focus();
        }
        ui.data_mut(|d| d.remove::<bool>(inside_id));
        ui.ctx().request_repaint();
    }
}

/// Set to the pass in which a toolbar's overflow menu was last drawn open.
const OVERFLOW_OPEN: &str = "toolbar_overflow_open";
/// What the open overflow menus belong to: one opened for another owner is closed.
const OVERFLOW_OWNER: &str = "toolbar_overflow_owner";

/// Whether a toolbar's More menu was open the pass before, so that Esc is left to it.
pub fn overflow_menu_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<u64>(egui::Id::unique(OVERFLOW_OPEN)))
        .is_some_and(|pass| pass + 1 >= ctx.cumulative_pass_nr())
}

/// Says what the toolbars drawn from now on belong to, such as the tab shown: the More menus
/// opened for another are shown closed, as toolbars in the same place share what they remember.
pub fn set_overflow_owner(ctx: &egui::Context, owner: u64) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique(OVERFLOW_OWNER), owner));
}

fn overflow_owner(ctx: &egui::Context) -> u64 {
    ctx.data(|d| d.get_temp(egui::Id::unique(OVERFLOW_OWNER)))
        .unwrap_or(0)
}

fn menu_open(ctx: &egui::Context, open_id: egui::Id) -> bool {
    let owner = overflow_owner(ctx);
    ctx.data(|d| d.get_temp::<(bool, u64)>(open_id))
        .is_some_and(|(open, of)| open && of == owner)
}

fn set_menu_open(ctx: &egui::Context, open_id: egui::Id, open: bool) {
    let owner = overflow_owner(ctx);
    ctx.data_mut(|d| d.insert_temp(open_id, (open, owner)));
}

/// Buttons side by side in the rounded outline of a [`tool_group`], for a row of tools
/// outside a [`toolbar`].
pub fn outlined_group<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    let p = pal(ui);
    egui::Frame::new()
        .fill(p.control_group)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(theme::radius::MD)
        .inner_margin(Margin::symmetric(
            if theme::look().compact {
                (theme::space::XXS - 1).max(0)
            } else {
                theme::space::XXS
            },
            0,
        ))
        .show(ui, |ui| {
            button_row(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                // Marks the track, so the buttons in it hover in the group's colors.
                let track = egui::UiStackInfo::new(egui::UiKind::GenericArea).with_tag(GROUP_TAG);
                ui.scope_builder(egui::UiBuilder::new().ui_stack_info(track), add)
                    .inner
            })
            .inner
        })
}

/// A row of toolbar buttons, centered on one another. [`Ui::horizontal`] starts a row at
/// egui's control height, which is less than theirs, and lets a taller control grow only
/// downward: each button would sit below the middle of the row.
pub fn button_row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    let height = icon_button_size(ui).y;
    row_of(ui, height, add)
}

/// A row `height` tall whose controls are centered in it, see [`button_row`].
fn row_of<R>(ui: &mut Ui, height: f32, add: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    let size = Vec2::new(ui.available_size_before_wrap().x, height);
    ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), add)
}

/// How wide a [`toolbar_sep`] is.
pub const TOOLBAR_SEP: f32 = 13.0;

pub fn toolbar_sep(ui: &mut Ui) {
    let p = pal(ui);
    let (r, _) = ui.allocate_exact_size(Vec2::new(TOOLBAR_SEP, 20.0), Sense::hover());
    ui.painter().vline(
        r.center().x,
        r.y_range(),
        Stroke::new(1.0_f32, p.border_strong),
    );
}

/// The arrow of an [`egui::ComboBox`]: the small chevron of [`chip_button`], in place of
/// egui's large filled triangle, so every chooser in the app points the same way.
pub fn combo_chevron(ui: &Ui, rect: Rect, visuals: &egui::style::WidgetVisuals, _open: bool) {
    let r = Rect::from_center_size(rect.center(), Vec2::splat(theme::icon_px(12.0)));
    icons::paint(ui.painter(), r, Icon::Next, visuals.fg_stroke.color);
}

/// The arrow of an [`egui::CollapsingHeader`]: the thin chevron the folder tree's rows have,
/// turning from right to down as the section opens, in place of egui's filled triangle.
pub fn collapse_chevron(ui: &mut Ui, openness: f32, response: &Response) {
    // dim until pointed at, so a deep tree's chevrons do not outweigh its labels
    let color = if response.hovered() || response.has_focus() {
        ui.style().interact(response).fg_stroke.color
    } else {
        pal(ui).text_dim
    };
    let c = response.rect.center();
    let turn = egui::emath::Rot2::from_angle(openness * std::f32::consts::FRAC_PI_2);
    let points = [
        Vec2::new(-2.0, -4.0),
        Vec2::new(2.0, 0.0),
        Vec2::new(-2.0, 4.0),
    ]
    .map(|v| c + turn * v)
    .to_vec();
    ui.painter()
        .add(egui::Shape::line(points, Stroke::new(1.5_f32, color)));
}

/// Small rounded label, as tall as its text and a little more wherever it is: a framed label
/// would grow to the height of the row it is in.
pub fn chip(ui: &mut Ui, text: &str, fg: Color32, bg: Color32) -> Response {
    let galley = chip_galley(ui, text, fg);
    let (rect, resp) = ui.allocate_exact_size(chip_size(&galley), Sense::hover());
    resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    if ui.is_rect_visible(rect) {
        paint_chip(ui.painter(), rect, galley, fg, bg);
    }
    resp
}

/// The text of a chip, laid out in the chip font. Every tag-like label (side names,
/// status badges, counts painted over rows) goes through this, `chip_size` and
/// `paint_chip`, so they all share one shape.
pub fn chip_galley(ui: &Ui, text: &str, fg: Color32) -> std::sync::Arc<egui::Galley> {
    ui.painter()
        .layout_no_wrap(text.to_owned(), theme::semibold(theme::size::small()), fg)
}

/// Size of a chip around `galley`: a touch shorter than a 24 px control, so a chip next
/// to buttons reads as a tag, not as another button.
pub fn chip_size(galley: &egui::Galley) -> Vec2 {
    Vec2::new(
        galley.size().x + 2.0 * theme::space::MD as f32,
        (galley.size().y + 2.0 * theme::space::XS as f32).max(CHIP_HEIGHT + theme::grow()),
    )
}

/// Draws this ui's combo boxes and menu buttons as the bar's secondary buttons are: the
/// surface fill with a strong border, and the control fills on hover and press.
pub fn secondary_controls(ui: &mut Ui) {
    let p = pal(ui);
    let w = &mut ui.visuals_mut().widgets;
    for (v, fill) in [
        (&mut w.inactive, p.control),
        (&mut w.hovered, p.control_hover),
        (&mut w.active, p.control_pressed),
        (&mut w.open, p.control_hover),
    ] {
        v.weak_bg_fill = fill;
        v.bg_fill = fill;
        v.bg_stroke = egui::Stroke::new(1.0, p.border_strong);
    }
    w.hovered.bg_stroke = egui::Stroke::new(1.0, p.accent);
}

/// A filter in a strip of filters: a [`chip`] that can be clicked, with an optional count
/// after its label and an optional color dot before it. On, it is tinted in the accent;
/// off, it sits on the control fill like a side chip sits on its tint, so both read as one
/// family.
pub fn filter_chip(
    ui: &mut Ui,
    selected: bool,
    label: &str,
    count: Option<usize>,
    dot: Option<Color32>,
) -> Response {
    let p = pal(ui);
    let fg = if selected { p.accent } else { p.text };
    let galley = chip_galley(ui, label, fg);
    let count_g = count.map(|n| {
        chip_galley(
            ui,
            &n.to_string(),
            if selected { p.accent } else { p.text_dim },
        )
    });
    const DOT: f32 = 7.0;
    let gap = theme::space::SM as f32;
    let extra = dot.map_or(0.0, |_| DOT + gap) + count_g.as_ref().map_or(0.0, |g| gap + g.size().x);
    let size = chip_size(&galley) + Vec2::new(extra, 0.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| {
        let name = count.map_or_else(|| label.to_owned(), |n| format!("{label}  ({n})"));
        WidgetInfo::selected(Role::Button, true, selected, name)
    });
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let bg = if selected {
            tint(ui, p.accent)
        } else if resp.hovered() {
            p.control_hover
        } else {
            p.control
        };
        painter.rect_filled(rect, theme::radius::LG, bg);
        let mut x = rect.left() + theme::space::MD as f32;
        let y = rect.center().y;
        if let Some(dot) = dot {
            painter.circle_filled(egui::pos2(x + DOT / 2.0, y), DOT / 2.0, dot);
            x += DOT + gap;
        }
        let w = galley.size().x;
        painter.galley(egui::pos2(x, y - galley.size().y / 2.0), galley, fg);
        if let Some(g) = count_g {
            x += w + gap;
            painter.galley(egui::pos2(x, y - g.size().y / 2.0), g, fg);
        }
        if resp.has_focus() {
            focus_ring(ui, &resp, rect, theme::radius::LG);
        }
    }
    resp
}

/// A slider that stops only at labelled ticks. `at` places the handle, in stops (1.5 is halfway
/// between the second and third); `selected` is the stop in use, whose label is shown in the
/// accent. Clicking, dragging, or the arrow keys with focus, picks a stop: returned when it
/// differs from `selected`. `name` is what a screen reader calls it; `values` (scale and size
/// in points) is what it reads for the current stop, or `labels` when `values` is empty.
pub fn stop_slider(
    ui: &mut Ui,
    name: &str,
    labels: &[String],
    values: &[String],
    at: f32,
    selected: Option<usize>,
    width: f32,
) -> Option<usize> {
    let p = pal(ui);
    let last = labels.len().saturating_sub(1);
    let font = theme::size::caption();
    let galleys: Vec<_> = labels
        .iter()
        .map(|l| {
            ui.painter()
                // Colored when painted: the stop in use in the accent.
                .layout_no_wrap(l.clone(), FontId::proportional(font), Color32::PLACEHOLDER)
        })
        .collect();
    let handle = slider_handle();
    let dot = (3.0 * theme::ui_scale().max(1.0)).round().max(3.0);
    let label_h = galleys.first().map_or(0.0, |g| g.size().y);
    let track_h = 2.0 * handle + 4.0;
    // Room at the ends for half of the first and last labels.
    let inset = galleys
        .iter()
        .map(|g| g.size().x / 2.0)
        .fold(handle, f32::max);
    // Enough span that neighbouring labels keep a gap, even when the interface font is large.
    const LABEL_GAP: f32 = 4.0;
    let mut min_span = 40.0_f32;
    if last > 0 {
        for i in 0..last {
            let need = galleys[i].size().x / 2.0 + galleys[i + 1].size().x / 2.0 + LABEL_GAP;
            min_span = min_span.max(need * last as f32);
        }
    }
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(width.max(inset * 2.0 + min_span), track_h + label_h + 2.0),
        Sense::click_and_drag(),
    );
    let left = rect.left() + inset;
    let span = (rect.width() - 2.0 * inset).max(1.0);
    let x_of = |stop: f32| left + span * stop / last.max(1) as f32;
    let mut picked = None;
    if resp.clicked() || resp.drag_started() {
        resp.request_focus();
    }
    if let Some(pos) = resp.interact_pointer_pos() {
        if resp.clicked() || resp.dragged() {
            let stop = ((pos.x - left) / span * last as f32)
                .round()
                .clamp(0.0, last as f32);
            picked = Some(stop as usize);
        }
    }
    if resp.has_focus() {
        // The arrow keys move the slider, not the focus.
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                resp.id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                },
            );
        });
        let (back, on) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowLeft) || i.key_pressed(egui::Key::ArrowDown),
                i.key_pressed(egui::Key::ArrowRight) || i.key_pressed(egui::Key::ArrowUp),
            )
        });
        // The next stop that way: from between two stops, or past the end ones, the next
        // stop in that direction rather than the one the value is already drawn at.
        let at = selected.map_or(at, |s| s as f32);
        let lower = (at - 0.001).floor();
        let upper = (at + 0.001).ceil();
        if back && lower >= 0.0 {
            picked = Some((lower as usize).min(last));
        } else if on && upper <= last as f32 {
            picked = Some(upper as usize);
        }
    }
    let picked = picked.filter(|&s| Some(s) != selected);
    let value = picked
        .or(selected)
        .and_then(|s| values.get(s).or_else(|| labels.get(s)))
        .cloned()
        .unwrap_or_default();
    resp.widget_info(|| {
        let mut info = WidgetInfo::labeled(Role::Slider, true, name);
        info.current_text_value = Some(value.clone());
        info
    });
    if !value.is_empty() {
        resp.clone().on_hover_text(&value);
    }
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let y = rect.top() + track_h / 2.0;
        // A value past an end stop is drawn past it, within the slider, so that it isn't taken
        // for that stop: its dot and label stay unmarked.
        let at = picked.map_or(at, |s| s as f32);
        let hx = x_of(at).clamp(rect.left() + handle, rect.right() - handle);
        let track = |a: f32, b: f32, color: Color32| {
            painter.rect_filled(
                Rect::from_min_max(egui::pos2(a, y - 2.0), egui::pos2(b, y + 2.0)),
                2.0,
                color,
            );
        };
        track(
            x_of(0.0),
            x_of(last as f32),
            p.text.gamma_multiply(theme::SCROLL_THUMB),
        );
        track(x_of(0.0), hx.clamp(x_of(0.0), x_of(last as f32)), p.accent);
        for (i, g) in galleys.into_iter().enumerate() {
            let x = x_of(i as f32);
            let reached = i as f32 <= at + 0.001;
            painter.circle_filled(
                egui::pos2(x, y),
                dot,
                if reached { p.accent } else { p.text_dim },
            );
            let on = picked.or(selected) == Some(i);
            let color = if on { p.accent } else { p.text_dim };
            painter.galley(
                egui::pos2(x - g.size().x / 2.0, rect.top() + track_h + 2.0),
                g,
                color,
            );
        }
        // One circle only: focus thickens the stroke instead of drawing a second ring around it.
        let hovered = resp.hovered() || resp.dragged();
        let focused = resp.has_focus();
        let handle_r = if hovered || focused {
            handle + 1.0
        } else {
            handle
        };
        painter.circle(
            egui::pos2(hx, y),
            handle_r,
            p.control,
            Stroke::new(if focused { 3.0 } else { 2.0 }, p.accent),
        );
    }
    if picked.is_some() {
        ui.ctx().request_repaint();
    }
    picked
}

/// Height of a chip at the classic text size.
pub const CHIP_HEIGHT: f32 = 22.0;

/// Paints a chip into `rect` with its text centered.
pub fn paint_chip(
    painter: &egui::Painter,
    rect: Rect,
    galley: std::sync::Arc<egui::Galley>,
    fg: Color32,
    bg: Color32,
) {
    painter.rect_filled(rect, theme::radius::LG, bg);
    painter.galley(rect.center() - galley.size() / 2.0, galley, fg);
}

/// How a [`chip_button_named`] looks and behaves.
#[derive(Clone, Copy)]
pub struct ChipOpts<'a> {
    pub a11y: Option<&'a str>,
    /// When false: read-only — no chevron, hover/focus only.
    pub openable: bool,
    /// When false: transparent rest fill for use inside [`outlined_group`]; also uses toolbar
    /// icon-button height and icon size.
    pub filled: bool,
    /// Dim the value (neutral states such as "Defaults").
    pub quiet: bool,
    /// The widest the value is shown, cut short beyond: for a row short of room.
    pub value_max: Option<f32>,
}

impl Default for ChipOpts<'_> {
    fn default() -> Self {
        Self {
            a11y: None,
            openable: true,
            filled: true,
            quiet: false,
            value_max: None,
        }
    }
}

/// Chip showing a setting and its value, with a chevron; clicking it opens an editor.
/// `show_label` leaves out the caption where space is short.
pub fn chip_button(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    value: &str,
    show_label: bool,
) -> Response {
    chip_button_named(ui, icon, label, value, show_label, ChipOpts::default())
}

/// [`chip_button`] with an explicit accessible name and chrome options.
pub fn chip_button_named(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    value: &str,
    show_label: bool,
    opts: ChipOpts<'_>,
) -> Response {
    let p = pal(ui);
    let caption = if show_label && !value.is_empty() {
        format!("{label}  ")
    } else if show_label {
        label.to_string()
    } else {
        String::new()
    };
    let value_font = if opts.quiet {
        FontId::proportional(theme::size::small())
    } else {
        theme::semibold(theme::size::small())
    };
    let value_color = if opts.quiet { p.text_dim } else { p.text };
    let label_g = ui.painter().layout_no_wrap(
        caption,
        FontId::proportional(theme::size::small()),
        p.text_dim,
    );
    const VALUE_MAX: f32 = 260.0;
    let value_max = opts.value_max.unwrap_or(VALUE_MAX).min(VALUE_MAX);
    let value_g = elided_galley(ui, value, value_font, value_max, value_color);
    // Match neighbouring toolbar icon buttons when this chip sits in an outlined group.
    let icon_w = if opts.filled {
        theme::icon_px(14.0)
    } else {
        icon_size()
    };
    let chevron_w = if opts.openable {
        theme::icon_px(12.0)
    } else {
        0.0
    };
    let chevron_pad = if opts.openable {
        4.0 + chevron_w + 6.0
    } else {
        8.0
    };
    let w = 8.0 + icon_w + 5.0 + label_g.size().x + value_g.size().x + chevron_pad;
    let text_h = value_g.size().y.max(label_g.size().y);
    let h = if opts.filled {
        (24.0 + theme::grow()).max(text_h + 8.0)
    } else if in_group(ui) {
        // No taller than the group's buttons, as in compact density, or it would stand out of
        // the group's row and push the groups after it down.
        28.0_f32.min(icon_button_size(ui).y).max(text_h + 8.0)
    } else {
        28.0_f32.max(text_h + 8.0)
    };
    let sense = if opts.openable {
        Sense::click()
    } else {
        Sense::focusable_noninteractive()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), sense);
    let name = opts.a11y.map(str::to_string).unwrap_or_else(|| {
        if value.is_empty() {
            label.to_string()
        } else {
            format!("{label}: {value}")
        }
    });
    if opts.openable {
        // Opens a dialog or menu, not an in-place list.
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
    } else {
        resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, &name));
    }
    if ui.is_rect_visible(rect) {
        let pressed = opts.openable && resp.is_pointer_button_down_on();
        let hovered = opts.openable && (resp.hovered() || resp.has_focus());
        let on_track = !opts.filled && in_group(ui);
        // A filled chip is a raised control; an unfilled one is a flat button on its surface.
        let (fill, stroke) = if opts.filled {
            let border = if opts.openable && resp.hovered() {
                Stroke::new(1.0_f32, p.accent)
            } else {
                Stroke::NONE
            };
            (raised_fill(&p, pressed, hovered), border)
        } else {
            let (hover, press) = if on_track {
                (p.control_group_hover, p.control_group_pressed)
            } else {
                (p.item_hover, p.item_pressed)
            };
            let fill = if pressed {
                press
            } else if hovered {
                hover
            } else {
                Color32::TRANSPARENT
            };
            (fill, Stroke::NONE)
        };
        let painter = ui.painter();
        // Same radius as [`outlined_group`] / toolbar buttons so a chip in a tool outline
        // shares one shape instead of a pill inside a squarer frame; on a track, inset.
        let (fill_rect, radius) = if on_track {
            track_fill(rect)
        } else {
            (rect, theme::radius::MD)
        };
        painter.rect(fill_rect, radius, fill, stroke, StrokeKind::Inside);
        let mut x = rect.left() + 8.0;
        let icon_rect = Rect::from_min_size(
            egui::pos2(x, rect.center().y - icon_w / 2.0),
            Vec2::splat(icon_w),
        );
        icons::paint(painter, icon_rect, icon, p.text_dim);
        x += icon_w + 5.0;
        let y = rect.center().y;
        let label_w = label_g.size().x;
        painter.galley(
            egui::pos2(x, y - label_g.size().y / 2.0),
            label_g,
            p.text_dim,
        );
        x += label_w;
        painter.galley(
            egui::pos2(x, y - value_g.size().y / 2.0),
            value_g,
            value_color,
        );
        if opts.openable {
            let chevron = Rect::from_center_size(
                egui::pos2(rect.right() - 8.0 - chevron_w / 2.0, y),
                Vec2::splat(chevron_w),
            );
            icons::paint(painter, chevron, Icon::Next, p.text_dim);
        }
        if resp.has_focus() {
            focus_ring(ui, &resp, fill_rect, radius);
        }
    }
    if opts.openable {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// `text` laid out in `font`, shortened with an ellipsis when wider than `max_w`.
pub fn elided_galley(
    ui: &Ui,
    text: &str,
    font: FontId,
    max_w: f32,
    color: Color32,
) -> std::sync::Arc<egui::Galley> {
    let full = ui
        .painter()
        .layout_no_wrap(text.to_string(), font.clone(), color);
    if text.is_empty() || full.size().x <= max_w {
        return full;
    }
    let ellipsis = "…";
    let mut lo = 0usize;
    let mut hi = text.chars().count();
    let mut best = ellipsis.to_string();
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let candidate: String = text.chars().take(mid).collect::<String>() + ellipsis;
        let g = ui
            .painter()
            .layout_no_wrap(candidate.clone(), font.clone(), color);
        if g.size().x <= max_w {
            best = candidate;
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    ui.painter().layout_no_wrap(best, font, color)
}

/// The chip of a choice on its own, named `name` for screen readers: its `value` and a chevron,
/// at least `min_width` wide, as compact as a [`chip_button`] and in its shape, for rows of
/// small text such as a pane's footer; clicking it opens the choices, as in [`chip_popup`].
///
/// It is as wide as its value needs within `widths`; a value too long for that is cut.
pub fn chip_select(
    ui: &mut Ui,
    name: &str,
    value: &str,
    widths: std::ops::RangeInclusive<f32>,
) -> Response {
    let p = pal(ui);
    let value_g = ui.painter().layout_no_wrap(
        value.to_string(),
        FontId::proportional(theme::size::small()),
        p.text,
    );
    let chevron_w = theme::icon_px(12.0);
    let w = (10.0 + value_g.size().x.min(260.0) + 4.0 + chevron_w + 6.0)
        .max(*widths.start())
        .min(*widths.end());
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 24.0 + theme::grow()), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, format!("{name} {value}")));
    if ui.is_rect_visible(rect) {
        let fill = raised_fill(
            &p,
            resp.is_pointer_button_down_on(),
            resp.hovered() || resp.has_focus(),
        );
        let painter = ui.painter();
        // Under the pointer, the accent border of the other raised controls.
        let stroke = if resp.hovered() {
            Stroke::new(1.0_f32, p.accent)
        } else {
            Stroke::NONE
        };
        painter.rect(rect, theme::radius::MD, fill, stroke, StrokeKind::Inside);
        let y = rect.center().y;
        let value_rect = Rect::from_min_max(
            egui::pos2(rect.left(), rect.top()),
            egui::pos2(rect.right() - 10.0 - chevron_w, rect.bottom()),
        );
        painter.with_clip_rect(value_rect).galley(
            egui::pos2(rect.left() + 10.0, y - value_g.size().y / 2.0),
            value_g,
            p.text,
        );
        let chevron = Rect::from_center_size(
            egui::pos2(rect.right() - 8.0 - chevron_w / 2.0, y),
            Vec2::splat(chevron_w),
        );
        icons::paint(painter, chevron, Icon::Next, p.text_dim);
        focus_ring(ui, &resp, rect, theme::radius::MD);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Keeps a chip's accent border while its menu is open: once the pointer is in the menu, egui no
/// longer reports the chip as hovered.
pub fn chip_open(ui: &Ui, chip: &Response, open: bool) {
    if open && ui.is_rect_visible(chip.rect) {
        ui.painter().rect_stroke(
            chip.rect,
            theme::radius::MD,
            Stroke::new(1.0_f32, pal(ui).accent),
            StrokeKind::Inside,
        );
    }
}

/// The pick list a [`chip_select`] opens: one row per choice of `choices`, the one `on` checked;
/// the index of the row clicked, which closes it.
pub fn chip_popup(
    ui: &Ui,
    chip: &Response,
    choices: &[&str],
    on: impl Fn(usize) -> bool,
    mono: bool,
) -> Option<usize> {
    let mut picked = None;
    let shown = egui::Popup::from_toggle_button_response(chip)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .frame(pick_frame(ui))
        .show(|ui| {
            let width = pick_width(ui, choices.iter().copied(), chip.rect.width(), 360.0);
            pick_list(ui, width, |ui| {
                for (i, choice) in choices.iter().enumerate() {
                    if pick_row(ui, on(i), None, choice, mono).clicked() {
                        picked = Some(i);
                        ui.close();
                    }
                }
            });
        });
    chip_open(ui, chip, shown.is_some());
    picked
}

/// Single-line text field with a search icon in front and a clear button once it has text. A
/// screen reader calls it by its `hint`.
pub fn search_edit(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> Response {
    search_edit_at(ui, text, hint, width, None)
}

/// [`search_edit`] at least `height` tall, as beside a [`segmented`] control.
pub fn search_edit_at(
    ui: &mut Ui,
    text: &mut String,
    hint: &str,
    width: f32,
    height: Option<f32>,
) -> Response {
    let p = pal(ui);
    let icon_w = theme::icon_px(SEARCH_ICON);
    let clear_w = theme::icon_px(18.0);
    // The height of the density's other fields, from the same vertical padding; taller only
    // when asked, as beside a segmented control or in a toolbar.
    let pad_y = ui.spacing().button_padding.y.round() as i8;
    let margin = Margin {
        left: (14.0 + icon_w) as i8,
        right: (8.0 + clear_w) as i8,
        top: pad_y,
        bottom: pad_y,
    };
    let mut resp = ui
        .add(
            egui::TextEdit::singleline(text)
                .hint_text(hint)
                .desired_width(width)
                .margin(margin)
                .min_size(Vec2::new(
                    0.0,
                    height.unwrap_or(0.0).max(ui.spacing().interact_size.y),
                ))
                .align(egui::Align2::LEFT_CENTER),
        )
        .accessible_name(hint);
    // The response covers the whole field, margin included: the icon goes in the left margin and
    // the clear button in the right one.
    let r = resp.rect;
    let icon_rect = Rect::from_center_size(
        egui::pos2(r.left() + 8.0 + icon_w / 2.0, r.center().y),
        Vec2::splat(icon_w),
    );
    icons::paint(ui.painter(), icon_rect, Icon::Search, p.text_dim);
    if !text.is_empty() {
        let clear_rect = Rect::from_center_size(
            egui::pos2(r.right() - 5.0 - clear_w / 2.0, r.center().y),
            Vec2::splat(clear_w),
        );
        let clear = ui
            .interact(clear_rect, resp.id.with("clear"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(crate::i18n::tr("btn.clear_search"));
        clear.widget_info(|| {
            WidgetInfo::labeled(Role::Button, true, crate::i18n::tr("btn.clear_search"))
        });
        let color = if clear.hovered() { p.text } else { p.text_dim };
        icons::paint(ui.painter(), clear_rect.shrink(3.0), Icon::Close, color);
        if clear.clicked() {
            text.clear();
            resp.request_focus();
            resp.mark_changed();
        }
    }
    resp
}

/// Selects all of `text` in the text field `id`, so that what is typed next replaces it.
pub fn select_all(ctx: &egui::Context, id: egui::Id, text: &str) {
    use egui::text::{CCursor, CCursorRange};
    let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
    let end = CCursor::new(text.chars().count());
    state
        .cursor
        .set_char_range(Some(CCursorRange::two(CCursor::new(0), end)));
    state.store(ctx, id);
}

/// How an empty, loading or error panel marks itself above the title.
#[derive(Clone, Copy)]
pub enum StateMark {
    Icon(Icon),
    Spinner,
}

/// Centered empty / loading / notice panel: icon tile or spinner, title, optional detail, then
/// `actions` (buttons, for example). Used wherever a view has nothing else to show.
pub fn empty_state(
    ui: &mut Ui,
    mark: StateMark,
    title: &str,
    detail: Option<&str>,
    title_color: Color32,
    actions: impl FnOnce(&mut Ui),
) {
    let p = pal(ui);
    ui.vertical_centered(|ui| {
        // Modest top inset so Retry / fallback actions stay in view in short panels
        // (tree, semantic, formatted). Tall views still sit the block away from the top.
        let room = ui.available_height();
        let top = if room > 280.0 {
            (room * 0.22).clamp(24.0, 96.0)
        } else {
            (room * 0.06).clamp(4.0, 20.0)
        };
        ui.add_space(top);
        match mark {
            StateMark::Icon(icon) => {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
                ui.painter().rect_filled(rect, theme::radius::XL, p.control);
                icons::paint(ui.painter(), rect.shrink(10.0), icon, p.text_dim);
            }
            StateMark::Spinner => {
                ui.add(egui::Spinner::new().size(theme::icon_px(24.0)));
            }
        }
        ui.add_space(f32::from(theme::space::CONTROL));
        ui.add(
            egui::Label::new(
                egui::RichText::new(title)
                    .font(theme::semibold(theme::size::subtitle()))
                    .color(title_color),
            )
            .wrap(),
        );
        if let Some(detail) = detail.filter(|d| !d.is_empty()) {
            ui.add_space(f32::from(theme::space::XXS));
            ui.add(egui::Label::new(egui::RichText::new(detail).color(p.text_dim)).wrap());
        }
        ui.add_space(f32::from(theme::space::LG));
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            actions(ui);
        });
    });
}

/// [`empty_state`] in the danger color with a warning icon.
pub fn error_state(ui: &mut Ui, title: &str, detail: Option<&str>, actions: impl FnOnce(&mut Ui)) {
    empty_state(
        ui,
        StateMark::Icon(Icon::Warning),
        title,
        detail,
        pal(ui).danger,
        actions,
    )
}

/// Modal with a spinner and `message`. Returns true when Cancel or Escape was pressed (only if
/// `cancellable`).
pub fn progress_modal(
    ctx: &egui::Context,
    id: egui::Id,
    title: &str,
    message: &str,
    cancellable: bool,
) -> bool {
    use crate::i18n::tr;
    let mut stop = false;
    modal(ctx, id).show(ctx, |ui| {
        fixed_dialog(ui, dialog_size::FORM);
        dialog_heading(ui, title);
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(message);
        });
        if cancellable {
            dialog_footer(ui, |ui| {
                if secondary_button(ui, tr("btn.cancel")).clicked()
                    || ui.input(|i| i.key_pressed(egui::Key::Escape))
                {
                    stop = true;
                }
            });
        }
    });
    stop
}

/// Tinted strip under a toolbar announcing the state of the compare, e.g. that files are identical.
pub fn info_bar(ui: &mut Ui, icon: Icon, text: &str, color: Color32) {
    let p = pal(ui);
    let r = egui::Frame::new()
        .fill(color.gamma_multiply(if ui.visuals().dark_mode { 0.16 } else { 0.10 }))
        .inner_margin(Margin::symmetric(theme::space::LG, theme::space::SM))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                inline_icon(ui, icon, color);
                ui.add(egui::Label::new(egui::RichText::new(text).color(p.text)).selectable(false));
            });
        });
    let rect = r.response.rect;
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0_f32, p.border),
    );
}

/// Result of the compare shown in a tab, for the status indicator.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Busy,
    Identical,
    Different,
    Error,
}

impl Outcome {
    pub fn color(self, p: &Palette) -> Color32 {
        match self {
            Outcome::Busy => p.accent,
            Outcome::Identical => p.success,
            Outcome::Different => p.warning,
            Outcome::Error => p.danger,
        }
    }
}

/// Identity color of a compare side (left / middle / right).
/// What the header of one side of a comparison names.
pub struct PaneHeader<'a> {
    pub side: usize,
    pub panes: usize,
    /// What the side's chip says: Left, Middle (or Base) or Right.
    pub label: &'a str,
    /// The side last clicked: underlined in its color, its name in bold.
    pub active: bool,
    pub name: &'a str,
    /// The folder shown dimmed beside the name; empty for none.
    pub dir: &'a str,
    /// Shown when the name is pointed at.
    pub hover: &'a str,
}

/// The header of one side of a text or Formatted comparison, in `rect`: the side's chip, the
/// name and folder, and `controls` (such as the lock) at the right end.
pub fn pane_header(ui: &mut Ui, rect: Rect, h: &PaneHeader, controls: impl FnOnce(&mut Ui)) {
    use egui::text::{LayoutJob, TextFormat};
    let p = pal(ui);
    if h.active {
        ui.painter().hline(
            rect.left() + 1.0..=rect.right() - 2.0,
            rect.bottom() - 1.0,
            Stroke::new(2.0_f32, side_color(ui, h.side, h.panes)),
        );
    }
    ui.scope_builder(
        egui::UiBuilder::new()
            .id_salt(("pane_header", h.side))
            .max_rect(rect.shrink2(Vec2::new(8.0, 3.0))),
        |ui| {
            ui.horizontal_centered(|ui| {
                let chip = side_chip_named(ui, h.side, h.panes, h.label);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    controls(ui);
                    // A name cut to nothing would lie over the chip, which tells it instead.
                    if ui.available_width() < NAME_LEAST {
                        chip.on_hover_text(h.hover);
                        return;
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let mut job = LayoutJob::default();
                        let name_font = if h.active {
                            theme::semibold(theme::size::control())
                        } else {
                            FontId::proportional(theme::size::control())
                        };
                        let format = |font_id, color| TextFormat {
                            font_id,
                            color,
                            ..Default::default()
                        };
                        job.append(h.name, 0.0, format(name_font, p.text));
                        if !h.dir.is_empty() {
                            let font = FontId::proportional(theme::size::small());
                            job.append(&format!("   {}", h.dir), 0.0, format(font, p.text_dim));
                        }
                        ui.add(egui::Label::new(job).truncate().selectable(false))
                            .on_hover_text(h.hover);
                    });
                });
            });
        },
    );
}

/// The least room for the name in a pane header.
const NAME_LEAST: f32 = 20.0;

/// Whether a pane header has room for [`pane_state`] beside the lock, which says as much of
/// whether the side can be edited.
pub fn pane_state_fits(ui: &Ui) -> bool {
    ui.available_width() >= NAME_LEAST + theme::icon_px(12.0) + ui.spacing().item_spacing.x
}

/// A dot, as an unsaved tab shows.
pub fn modified_dot(ui: &mut Ui) {
    use crate::i18n::tr;
    let (rect, r) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), Sense::hover());
    let accent = pal(ui).accent;
    ui.painter().circle_filled(rect.center(), 3.5, accent);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, tr("label.modified")));
    r.on_hover_text(format!("{}: {}", tr("label.modified"), tr("tip.modified")));
}

/// Editability and unsaved changes in a pane header, with icons when the labels would crowd
/// out the file name.
pub fn pane_state(ui: &mut Ui, access_key: &'static str, modified: bool, hover: Option<&str>) {
    use crate::i18n::tr;
    let pal = pal(ui);
    let read_only = access_key != "label.writable";
    let color = if read_only { pal.warning } else { pal.text_dim };
    let tip = hover.unwrap_or_else(|| match access_key {
        "label.read_only" => tr("msg.readonly"),
        "label.compare_only" => tr("tip.compare_only"),
        "label.read_only_disk" => tr("tip.read_only_disk"),
        _ => tr("tip.writable"),
    });
    let access = egui::RichText::new(tr(access_key)).small().color(color);
    let width = |ui: &Ui, text: &str| {
        ui.painter()
            .layout_no_wrap(
                text.to_string(),
                egui::TextStyle::Small.resolve(ui.style()),
                color,
            )
            .size()
            .x
    };
    let mut words = width(ui, tr(access_key));
    if modified {
        words += width(ui, tr("label.modified")) + ui.spacing().item_spacing.x;
    }
    // In a narrow pane, words longer than the room left beside the side's name, as some
    // translations are, give way to icons saying the same, by their tips and to a screen
    // reader.
    const NAME_ROOM: f32 = 40.0;
    let narrow = words > ui.available_width() - NAME_ROOM;
    if narrow {
        let icon = if read_only { Icon::Lock } else { Icon::Unlock };
        let r = small_icon(ui, icon, color);
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, tr(access_key)));
        r.on_hover_text(format!("{}: {tip}", tr(access_key)));
    } else {
        ui.add(egui::Label::new(access)).on_hover_text(tip);
    }
    if modified && narrow {
        modified_dot(ui);
    } else if modified {
        ui.add(egui::Label::new(
            egui::RichText::new(tr("label.modified"))
                .small()
                .color(pal.accent),
        ))
        .on_hover_text(tr("tip.modified"));
    }
}

pub fn side_color(ui: &Ui, side: usize, panes: usize) -> Color32 {
    let idx = if panes == 2 && side == 1 { 2 } else { side };
    pal(ui).sides[idx.min(2)]
}

/// `color` as the background of a chip, a badge or a note whose text or icon is in it.
pub fn tint(ui: &Ui, color: Color32) -> Color32 {
    color.gamma_multiply(if ui.visuals().dark_mode { 0.22 } else { 0.13 })
}

/// Chip naming a compare side in its identity color.
pub fn side_chip(ui: &mut Ui, side: usize, panes: usize) -> Response {
    side_chip_named(ui, side, panes, crate::core::report::side_name(side, panes))
}

/// [`side_chip`] that says `label`, such as Base for a middle side that is the common ancestor.
pub fn side_chip_named(ui: &mut Ui, side: usize, panes: usize, label: &str) -> Response {
    let c = side_color(ui, side, panes);
    chip(ui, label, c, tint(ui, c))
}

/// The compared paths in a dialog, each after the chip of its side, in a [`dialog_list`]: the
/// chips in one column so the paths start at one edge however wide each side's name is.
/// `paths` are (side, path) of a comparison of `panes` sides.
pub fn side_paths(ui: &mut Ui, id: &str, panes: usize, paths: &[(usize, &str)]) {
    let dim = pal(ui).text_dim;
    dialog_list(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::Grid::new((id, "side_paths"))
            .num_columns(2)
            .spacing([f32::from(theme::space::MD), f32::from(theme::space::XS)])
            .show(ui, |ui| {
                for &(side, path) in paths {
                    side_chip(ui, side, panes);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(path)
                                .monospace()
                                .size(theme::size::small())
                                .color(dim),
                        )
                        .truncate(),
                    )
                    .on_hover_text(path);
                    ui.end_row();
                }
            });
    });
}

/// The label of a form row whose control is taller than one line (a column of choices, a field
/// with a hint under it): at the top of the row, level with the first line of the control,
/// rather than centered beside the whole of it.
pub fn form_label_top(ui: &mut Ui, text: &str) -> Response {
    let line = ui.fonts_mut(|f| f.row_height(&FontId::proportional(theme::size::body())));
    let offset = ((ui.spacing().interact_size.y - line) / 2.0).max(0.0);
    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.add_space(offset);
        // On one line, as the labels of the other rows: a top-down cell would wrap it.
        ui.add(egui::Label::new(text).extend())
    })
    .inner
}

/// Rounded, bordered container for grouped content.
pub fn card(ui: &Ui) -> egui::Frame {
    let p = pal(ui);
    egui::Frame::new()
        .fill(p.frame_background)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(theme::radius::XL)
        .inner_margin(Margin::same(theme::space::XL))
}

/// Narrowest / widest / default width of a side drawer, matching the push panel range. One whose
/// tabs need more than the widest is as wide as they are.
pub const DRAWER_MIN: f32 = 280.0;
pub const DRAWER_MAX: f32 = 720.0;
pub const DRAWER_DEFAULT: f32 = 360.0;

/// Whether the side drawer should float over the comparison instead of shrinking it.
///
/// Same room budget as the vertical tab list: keep about [`crate::ui::tabs::MIN_COMPARE_WIDTH`]
/// for the panes; below that, overlay so left/right reading width is preserved.
///
/// `least` is what the drawer needs itself.
pub fn drawer_overlays(available_width: f32, least: f32) -> bool {
    available_width.is_finite() && available_width < crate::ui::tabs::MIN_COMPARE_WIDTH + least
}

/// Side drawer on the right of `ui`, for panels that work beside the main view (changes,
/// review, verification, baselines). With more than one tab a segmented control picks one;
/// `add` draws the picked tab.
///
/// When there is room, it pushes the main view aside. When the window is too narrow to keep
/// a readable two-pane compare beside it, it overlays the comparison instead (click the
/// dimmed area to close). Returns `true` when an overlay drawer was dismissed that way.
///
/// Its width is the one dragged to last in any view's drawer named `memory`, in this run or
/// one before; `id` is the view's own, for what it scrolls to.
pub fn drawer<T: PartialEq + Copy>(
    ui: &mut Ui,
    id: egui::Id,
    memory: &str,
    tab: &mut T,
    tabs: &[(T, &str)],
    add: impl FnOnce(&mut Ui, T),
) -> bool {
    let p = pal(ui);
    if !tabs.iter().any(|(t, _)| t == tab) {
        if let Some((t, _)) = tabs.first() {
            *tab = *t;
        }
    }
    let panel_id = remembered(memory);
    let frame = egui::Frame::new()
        .fill(p.frame_background)
        .stroke(Stroke::new(1.0_f32, p.border))
        .inner_margin(Margin::symmetric(theme::space::LG, theme::space::CONTROL));
    let room = ui.available_width();
    // The tabs are not cut, whatever the language and the font make of them. If they were wider
    // than the panel, egui would put the edge that is dragged on top of what is in it. It also
    // draws a line beside the frame.
    let line = ui.visuals().widgets.noninteractive.bg_stroke.width.round();
    let picker = segmented_width(ui, tabs) + frame.total_margin().sum().x + line;
    let least = picker.max(DRAWER_MIN);
    if drawer_overlays(room, least) {
        return drawer_overlay(ui, id, panel_id, frame, least, tab, tabs, add);
    }
    // However wide it was made in a wider window, the comparison keeps its room.
    let most = (room - crate::ui::tabs::MIN_COMPARE_WIDTH).min(DRAWER_MAX);
    egui::Panel::right(panel_id)
        .resizable(true)
        .default_size(DRAWER_DEFAULT)
        .size_range(least..=most.max(least))
        .frame(frame)
        .show(ui, |ui| {
            drawer_body(ui, id, tab, tabs, add);
        });
    false
}

fn drawer_body<T: PartialEq + Copy>(
    ui: &mut Ui,
    id: egui::Id,
    tab: &mut T,
    tabs: &[(T, &str)],
    add: impl FnOnce(&mut Ui, T),
) {
    match tabs {
        [] => return,
        [(_, title)] => {
            ui.label(egui::RichText::new(*title).font(theme::semibold(theme::size::body())));
        }
        _ => {
            segmented(ui, tab, tabs);
        }
    }
    ui.add_space(f32::from(theme::space::SM));
    egui::ScrollArea::vertical()
        .id_salt(id.with("scroll"))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Room between the panels' rows.
            ui.spacing_mut().item_spacing =
                Vec2::new(theme::space::MD as f32, theme::space::SM as f32);
            // A row too wide for the panel is cut at the window's edge: one that made the panel
            // wider would move it under the comparison, which egui lays out beside it.
            let room = ui.available_rect_before_wrap();
            let mut content = ui.new_child(egui::UiBuilder::new().max_rect(room));
            add(&mut content, *tab);
            let mut taken = content.min_rect();
            taken.max.x = room.right();
            ui.advance_cursor_after_rect(taken);
        });
}

/// Floating drawer over the comparison: keeps pane width, dismisses on a click outside.
#[allow(clippy::too_many_arguments)]
fn drawer_overlay<T: PartialEq + Copy>(
    ui: &mut Ui,
    id: egui::Id,
    panel_id: egui::Id,
    frame: egui::Frame,
    least: f32,
    tab: &mut T,
    tabs: &[(T, &str)],
    add: impl FnOnce(&mut Ui, T),
) -> bool {
    let p = pal(ui);
    // Below the toolbar, whose button closes it too.
    let full = ui.available_rect_before_wrap();
    // The id under which egui keeps the size of the panel beside the comparison.
    let panel_id = ui.scope_id().with(panel_id);
    let stored = egui::containers::panel::PanelState::load(ui.ctx(), panel_id)
        .map(|s| s.size().x)
        .unwrap_or(DRAWER_DEFAULT);
    let width = stored
        .clamp(least, DRAWER_MAX.max(least))
        .min(full.width().max(1.0) * 0.92);
    // Dim the comparison; a click here closes the overlay drawer. The drawer Area sits on
    // a higher layer, so clicks on it do not reach this dim.
    let dim = ui.interact(full, id.with("drawer_dim"), Sense::click());
    ui.painter()
        .rect_filled(full, 0.0, Color32::from_black_alpha(48));

    let drawer_rect = Rect::from_min_max(egui::pos2(full.right() - width, full.top()), full.max);
    // Same id as Panel::right so a later push panel keeps this width.
    ui.ctx().data_mut(|d| {
        d.insert_persisted(
            panel_id,
            egui::containers::panel::PanelState {
                outer_rect: drawer_rect,
            },
        );
    });

    let margin_y = frame.total_margin().top + frame.total_margin().bottom;
    egui::Area::new(id.with("drawer_overlay"))
        .order(egui::Order::Foreground)
        .fixed_pos(drawer_rect.min)
        .default_size(drawer_rect.size())
        .sense(Sense::click())
        .show(ui.ctx(), |ui| {
            ui.set_min_size(drawer_rect.size());
            ui.set_max_size(drawer_rect.size());
            frame.show(ui, |ui| {
                ui.set_min_height((drawer_rect.height() - margin_y).max(1.0));
                drawer_body(ui, id, tab, tabs, add);
            });
        });
    // Left edge so the floating panel reads as covering, not part of the panes.
    ui.painter().vline(
        drawer_rect.left(),
        drawer_rect.y_range(),
        Stroke::new(1.0_f32, p.border),
    );
    dim.clicked()
}

/// The id of an optional panel that every view of a kind shares, so that its size, which egui
/// keeps under it, is remembered for the next view of that kind and the next run rather
/// than for one view: views' own ids are new each time.
pub fn remembered(memory: &str) -> egui::Id {
    egui::Id::unique(("panel", memory))
}

/// Keeps a view's optional panel open or closed as a view of its kind was last set, in this
/// run or one before: the first time the view is drawn it takes what is remembered under
/// `memory`; after that, what it is changed to is remembered. `seen` is the view's own,
/// `None` until it is first drawn.
pub fn remember_open(ui: &Ui, memory: &str, open: &mut bool, seen: &mut Option<bool>) {
    let id = remembered(memory).with("open");
    match *seen {
        None => {
            if let Some(kept) = ui.data_mut(|d| d.get_persisted::<bool>(id)) {
                *open = kept;
            }
        }
        Some(before) if before != *open => {
            ui.data_mut(|d| d.insert_persisted(id, *open));
        }
        Some(_) => {}
    }
    *seen = Some(*open);
}

/// Toolbar toggle that opens and closes the side drawer.
pub fn drawer_toggle(ui: &mut Ui, open: &mut bool) -> Response {
    toggle_icon_button(
        ui,
        open,
        Some(Icon::Sidebar),
        "",
        crate::i18n::tr("drawer.toggle"),
    )
}

/// The color of a scroll bar thumb, the same as egui's scroll areas draw it.
fn thumb_color(p: &Palette, active: bool) -> Color32 {
    let opacity = if active {
        theme::SCROLL_THUMB_HOVER
    } else {
        theme::SCROLL_THUMB
    };
    p.text.gamma_multiply(opacity)
}

/// Draws a vertical scrollbar in `rect`. `scroll` is the first visible row.
pub fn vscrollbar(
    ui: &mut Ui,
    id: egui::Id,
    rect: Rect,
    scroll: &mut f32,
    total: usize,
    visible: f32,
) {
    let p = pal(ui);
    let painter = ui.painter_at(rect);
    let total_f = total.max(1) as f32;
    let max_scroll = (total_f - visible).max(0.0);
    let h = rect.height() - 4.0;
    let thumb_h = (visible / total_f * h).max(24.0).min(h.max(0.0));
    let frac = if max_scroll > 0.0 {
        *scroll / max_scroll
    } else {
        0.0
    };
    let thumb_top = rect.top() + 2.0 + frac * (h - thumb_h);
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    resp.widget_info(|| WidgetInfo::labeled(Role::ScrollBar, true, crate::i18n::tr("help.scroll")));
    let active = resp.dragged() || resp.hovered();
    let w = if active { 8.0 } else { 5.0 };
    let thumb = Rect::from_min_size(
        egui::pos2(rect.center().x - w / 2.0, thumb_top),
        egui::vec2(w, thumb_h),
    );
    if max_scroll > 0.0 {
        painter.rect_filled(thumb, w / 2.0, thumb_color(&p, active));
    }
    if resp.dragged() || resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let usable = (h - thumb_h).max(1.0);
            let f = ((pos.y - rect.top() - thumb_h / 2.0) / usable).clamp(0.0, 1.0);
            *scroll = (f * max_scroll).round();
        }
    }
}

/// Horizontal scrollbar; `scroll` is in pixels.
pub fn hscrollbar(
    ui: &mut Ui,
    id: egui::Id,
    rect: Rect,
    scroll: &mut f32,
    content: f32,
    visible: f32,
) {
    let p = pal(ui);
    let painter = ui.painter_at(rect);
    let max_scroll = (content - visible).max(0.0);
    if max_scroll <= 0.0 {
        *scroll = 0.0;
        return;
    }
    let w = rect.width() - 4.0;
    let thumb_w = (visible / content * w).max(24.0).min(w.max(0.0));
    let thumb_left = rect.left() + 2.0 + (*scroll / max_scroll) * (w - thumb_w);
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    resp.widget_info(|| WidgetInfo::labeled(Role::ScrollBar, true, crate::i18n::tr("help.scroll")));
    let active = resp.dragged() || resp.hovered();
    let hgt = if active { 8.0 } else { 5.0 };
    let thumb = Rect::from_min_size(
        egui::pos2(thumb_left, rect.center().y - hgt / 2.0),
        egui::vec2(thumb_w, hgt),
    );
    painter.rect_filled(thumb, hgt / 2.0, thumb_color(&p, active));
    if resp.dragged() || resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let f =
                ((pos.x - rect.left() - thumb_w / 2.0) / (w - thumb_w).max(1.0)).clamp(0.0, 1.0);
            *scroll = f * max_scroll;
        }
    }
}

pub struct Mark {
    pub start: usize,
    pub len: usize,
    /// Color of each column of the location bar (one per pane); `None` leaves it empty.
    pub columns: [Option<Color32>; 3],
}

/// Location pane: overview of all differences with the visible region outlined.
/// The marks of each color must be sorted by `start`; later marks are painted over earlier
/// ones. Returns the row the user clicked/dragged to (to be centered).
#[allow(clippy::too_many_arguments)]
pub fn location_pane(
    ui: &mut Ui,
    id: egui::Id,
    rect: Rect,
    total: usize,
    columns: usize,
    marks: &[Mark],
    first_visible: f32,
    visible: f32,
    bg: Color32,
    viewport: Color32,
) -> Option<f32> {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, bg);
    let total_f = total.max(1) as f32;
    let inner = rect.shrink2(egui::vec2(3.0, 2.0));
    let h = inner.height();
    let scale = h / total_f;
    let n = columns.clamp(1, 3);
    let col_w = inner.width() / n as f32;
    let paint = |c: usize, (y0, y1, color): (f32, f32, Color32)| {
        let r = Rect::from_min_max(
            egui::pos2(inner.left() + c as f32 * col_w, y0),
            egui::pos2(inner.left() + (c + 1) as f32 * col_w - 1.5, y1),
        );
        painter.rect_filled(r, 1.5, color);
    };
    // Marks closer than a pixel are merged, so large diffs paint at most one rect per pixel row.
    let mut pending: [Option<(f32, f32, Color32)>; 3] = [None; 3];
    for m in marks {
        let y0 = inner.top() + m.start as f32 * scale;
        let y1 = y0 + (m.len as f32 * scale).max(3.0);
        for (c, color) in m.columns.iter().take(n).enumerate() {
            let Some(color) = *color else { continue };
            match &mut pending[c] {
                Some(p) if p.2 == color && y0 <= p.1 + 1.0 => p.1 = p.1.max(y1),
                slot => {
                    if let Some(p) = slot.replace((y0, y1, color)) {
                        paint(c, p);
                    }
                }
            }
        }
    }
    for (c, p) in pending.into_iter().enumerate() {
        if let Some(p) = p {
            paint(c, p);
        }
    }
    let vr = Rect::from_min_max(
        egui::pos2(rect.left() + 1.0, inner.top() + first_visible * scale),
        egui::pos2(
            rect.right() - 1.0,
            inner.top() + ((first_visible + visible) * scale).min(h),
        ),
    );
    painter.rect(
        vr,
        theme::radius::XS,
        viewport.gamma_multiply(0.12),
        Stroke::new(1.0_f32, viewport.gamma_multiply(0.7)),
        StrokeKind::Inside,
    );
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    resp.widget_info(|| {
        WidgetInfo::labeled(Role::ScrollBar, true, crate::i18n::tr("view.location_pane"))
    });
    if resp.dragged() || resp.clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            return Some(((p.y - inner.top()) / scale).max(0.0));
        }
    }
    None
}

/// App mark: two side-by-side pages on an accent tile.
pub const LOGO_PNG: &[u8] = include_bytes!("../../assets/oxidemerge.png");

/// The application logo as a square RGBA image.
pub fn logo_image() -> Option<image::RgbaImage> {
    image::load_from_memory_with_format(LOGO_PNG, image::ImageFormat::Png)
        .ok()
        .map(|i| i.to_rgba8())
}

pub fn logo(ui: &mut Ui, size: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let id = egui::Id::unique("oxidemerge-logo");
    let tex = match ui
        .ctx()
        .data(|d| d.get_temp::<Option<egui::TextureHandle>>(id))
    {
        Some(t) => t,
        None => {
            let t = logo_image().map(|img| {
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [img.width() as usize, img.height() as usize],
                    img.as_raw(),
                );
                // Mipmaps keep the logo smooth when drawn far below its native size.
                let options = egui::TextureOptions::LINEAR
                    .with_mipmap_mode(Some(egui::TextureFilter::Linear));
                ui.ctx().load_texture("oxidemerge-logo", image, options)
            });
            ui.ctx().data_mut(|d| d.insert_temp(id, t.clone()));
            t
        }
    };
    match tex {
        Some(t) => {
            ui.painter().image(
                t.id(),
                rect,
                Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        None => {
            ui.painter().rect_filled(rect, size * 0.22, pal(ui).accent);
        }
    }
    resp
}

/// Full-width sidebar navigation entry.
pub fn nav_item(ui: &mut Ui, selected: bool, icon: Icon, label: &str) -> Response {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 34.0 + theme::grow()),
        Sense::click(),
    );
    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, label));
    let fill = if selected {
        p.item_selected
    } else if resp.is_pointer_button_down_on() {
        p.item_pressed
    } else if resp.hovered() {
        p.item_hover
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, theme::radius::MD, fill);
    let fg = if selected { p.text_selected } else { p.text };
    icons::paint(
        ui.painter(),
        Rect::from_center_size(
            egui::pos2(rect.left() + 12.0 + icon_size() / 2.0, rect.center().y),
            Vec2::splat(icon_size()),
        ),
        icon,
        fg,
    );
    let font = if selected {
        theme::semibold(theme::size::control())
    } else {
        FontId::proportional(theme::size::control())
    };
    // A long name in a wide font would run over what is beside the list.
    let left = rect.left() + 22.0 + icon_size();
    let text = elided_galley(ui, label, font, rect.right() - 6.0 - left, fg);
    let cut = text.text() != label;
    let at = egui::pos2(left, rect.center().y - text.size().y / 2.0);
    ui.painter().galley(at, text, fg);
    focus_ring(ui, &resp, rect, theme::radius::MD);
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if cut {
        resp.on_hover_text(label)
    } else {
        resp
    }
}

/// The frame of every dialog: the same margin, corners, border and shadow as a window, so
/// modal dialogs and floating windows look alike (egui gives a modal the tighter frame of a
/// popup menu). Dialogs take the window's background; egui's own window fill is the menus'.
pub fn dialog_frame(ctx: &egui::Context) -> egui::Frame {
    let style = ctx.global_style();
    egui::Frame::window(&style).fill(style.visuals.panel_fill)
}

/// Fixed content widths for dialogs. Call sites pick a tier so Settings, Filters, workspace
/// prompts and the rest share one look; they are not user-resizable.
pub mod dialog_size {
    /// Go-to line/offset and other one-field prompts.
    pub const COMPACT: f32 = 360.0;
    /// Short confirms, pattern pickers, unsaved prompts.
    pub const SMALL: f32 = 420.0;
    /// Standard forms (host, patch, save job, manage workspaces, …).
    pub const FORM: f32 = 520.0;
    /// Wider forms (About, rules, git, remote connect, Filters).
    pub const LARGE: f32 = 600.0;
    /// Open-compare and similar multi-path rows.
    pub const WIDE: f32 = 660.0;
    /// Options and the theme editor.
    pub const PANEL: f32 = 780.0;
    /// Folder peek / file preview.
    pub const PEEK: f32 = 720.0;
    pub const PEEK_HEIGHT: f32 = 460.0;
}

/// Largest content width that still fits in the viewport with dialog chrome and a margin.
pub fn dialog_fit_width(ctx: &egui::Context, width: f32) -> f32 {
    let frame = dialog_chrome(ctx);
    let room = (ctx.content_rect().width() - 36.0 - frame.x).max(240.0);
    width.min(room)
}

/// Pins a modal's content to a fixed width (shrunk only when the window is too narrow).
pub fn fixed_dialog(ui: &mut Ui, width: f32) {
    ui.set_width(dialog_fit_width(ui.ctx(), width));
}

/// A modal dialog in [`dialog_frame`].
pub fn modal(ctx: &egui::Context, id: egui::Id) -> egui::Modal {
    egui::Modal::new(id).frame(dialog_frame(ctx))
}

/// A floating, non-modal dialog in [`dialog_frame`], without egui's own title bar: its content
/// starts with a [`dialog_title`] like a modal dialog's, and closes the window itself.
/// Not resizable — dialogs use a fixed size via [`fixed_dialog_window`] or `.fixed_size`.
pub fn dialog_window<'a>(ctx: &egui::Context, title: &'a str) -> egui::Window<'a> {
    egui::Window::new(title)
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .frame(dialog_frame(ctx))
}

/// Centered floating dialog at a fixed content width (height follows content).
pub fn fixed_dialog_window<'a>(
    ctx: &egui::Context,
    title: &'a str,
    width: f32,
) -> egui::Window<'a> {
    let w = dialog_fit_width(ctx, width);
    dialog_window(ctx, title)
        .fixed_size(Vec2::new(w, 0.0))
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
}

/// Room [`dialog_frame`]'s margins take around a dialog's content, across and down.
pub fn dialog_chrome(ctx: &egui::Context) -> Vec2 {
    ctx.global_style().spacing.window_margin.sum()
}

/// Dialog title row with a close button; returns true when the close button was clicked.
pub fn dialog_title(ui: &mut Ui, title: &str) -> bool {
    dialog_title_close(ui, title).clicked()
}

/// [`dialog_title`] returning its close button, for [`DialogKeys`].
pub fn dialog_title_close(ui: &mut Ui, title: &str) -> Response {
    dialog_title_close_tip(ui, title, &with_key(crate::i18n::tr("btn.cancel"), "Esc"))
}

/// Title row like [`dialog_title`], with a custom tip on the close button (About / Help use
/// *Close* rather than *Cancel*).
pub fn dialog_title_close_tip(ui: &mut Ui, title: &str, tip: &str) -> Response {
    dialog_title_row(ui, title, tip, |_| ())
}

/// [`dialog_title`] with more controls, which `add` lays out right to left before the close
/// button.
pub fn dialog_title_with(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) -> bool {
    let tip = with_key(crate::i18n::tr("btn.cancel"), "Esc");
    dialog_title_row(ui, title, &tip, add).clicked()
}

fn dialog_title_row(ui: &mut Ui, title: &str, tip: &str, add: impl FnOnce(&mut Ui)) -> Response {
    let row = ui.horizontal(|ui| {
        ui.label(dialog_title_text(title));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let close = icon_button(ui, Icon::Close, tip);
            add(ui);
            close
        })
        .inner
    });
    ui.add_space(theme::space::SM as f32);
    row.inner
}

/// What [`DialogKeys`] knows of a dialog from the frame before.
#[derive(Clone)]
struct DialogControls {
    /// The pass it was drawn in.
    pass: u64,
    ids: Vec<egui::Id>,
    /// Which of them had the focus.
    at: usize,
}

/// The keyboard in an open dialog: Tab and Shift+Tab go round its controls, and the first of
/// them, its field, has the focus when it opens and after the pointer is used outside it.
/// [`Self::begin`] it before the controls are drawn, and [`Self::end`] it after them.
pub struct DialogKeys {
    store: egui::Id,
    /// Whether the dialog was not drawn in the frame before.
    opening: bool,
    moved: bool,
}

impl DialogKeys {
    /// Moves the focus as this frame's keys and pointer ask, ahead of the controls, so that
    /// what is pressed after Tab in the same frame goes to the control Tab went to.
    pub fn begin(ui: &Ui) -> Self {
        let ctx = ui.ctx();
        let store = ui.layer_id().id.with("dialog_keys");
        let pass = ctx.cumulative_pass_nr();
        let last = ctx
            .data(|d| d.get_temp::<DialogControls>(store))
            .filter(|last| last.pass + 1 >= pass);
        // egui moves the focus itself on Tab and the arrow keys, in the order widgets are
        // drawn and out of the dialog: it is told not to.
        ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        let mut keys = Self {
            store,
            opening: last.is_none(),
            moved: false,
        };
        let Some(last) = last else { return keys };
        // Asked of the memory: a control keeps the focus while another window has the keys.
        let at = ctx
            .memory(|m| last.ids.iter().position(|&id| m.has_focus(id)))
            .unwrap_or(last.at);
        let steps = tab_steps(ctx);
        if steps != 0 {
            let to = step_round(at, steps, last.ids.len());
            ctx.memory_mut(|m| m.request_focus(last.ids[to]));
            keys.moved = true;
        } else if used_outside(ctx, ui.layer_id()) {
            ctx.memory_mut(|m| m.request_focus(last.ids[0]));
        }
        keys
    }

    /// Whether Tab moved the focus in this frame: an Enter of the same frame is then for the
    /// control it went to, not for the field it left.
    pub fn moved(&self) -> bool {
        self.moved
    }

    /// Takes the dialog's `controls` in the order Tab goes through them, the field first.
    pub fn end(self, ctx: &egui::Context, controls: &[&Response]) {
        if controls.is_empty() {
            return;
        }
        let focused = ctx.memory(|m| controls.iter().position(|r| m.has_focus(r.id)));
        let at = focused.unwrap_or_else(|| {
            // Tab pressed as the dialog opened counts from the field.
            let steps = if self.opening { tab_steps(ctx) } else { 0 };
            let to = step_round(0, steps, controls.len());
            controls[to].request_focus();
            to
        });
        let drawn = DialogControls {
            pass: ctx.cumulative_pass_nr(),
            ids: controls.iter().map(|r| r.id).collect(),
            at,
        };
        ctx.data_mut(|d| d.insert_temp(self.store, drawn));
    }
}

/// How many controls on this frame's Tab and Shift+Tab presses go, taking the keys.
fn tab_steps(ctx: &egui::Context) -> isize {
    ctx.input_mut(|i| {
        // Shift+Tab first: a pattern without Shift matches it too.
        let back = i.count_and_consume_key(egui::Modifiers::SHIFT, egui::Key::Tab);
        let on = i.count_and_consume_key(egui::Modifiers::NONE, egui::Key::Tab);
        on as isize - back as isize
    })
}

/// The place `steps` on from `at` among `n`, going round.
fn step_round(at: usize, steps: isize, n: usize) -> usize {
    (at as isize + steps).rem_euclid(n as isize) as usize
}

/// Whether the pointer is pressed or scrolls somewhere else than on `layer`.
fn used_outside(ctx: &egui::Context, layer: egui::LayerId) -> bool {
    let (used, at) = ctx.input(|i| {
        let scrolled = i
            .events
            .iter()
            .any(|e| matches!(e, egui::Event::MouseWheel { .. }));
        (i.pointer.any_pressed() || scrolled, i.pointer.latest_pos())
    });
    used && at.is_some_and(|at| ctx.layer_id_at(at) != Some(layer))
}

/// A dialog's title, without the ellipsis of the menu item that opened it.
fn dialog_title_text(title: &str) -> egui::RichText {
    let title = title.trim_end_matches(['.', '…']);
    egui::RichText::new(title).font(theme::semibold(theme::size::title()))
}

/// Title of a dialog that is answered by its buttons alone, with no close button: the same
/// size and spacing as [`dialog_title`].
pub fn dialog_heading(ui: &mut Ui, title: &str) {
    ui.label(dialog_title_text(title));
    ui.add_space(theme::space::SM as f32);
}

/// Heading of a group of controls inside a dialog's page: body size in the title's semibold
/// face, so it reads as a heading under the dialog title without competing with it.
pub fn dialog_subheading(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).font(theme::semibold(theme::size::body())));
}

/// Short hint under a dialog title: small and dim, so it never competes with the heading.
pub fn dialog_hint(ui: &mut Ui, text: &str) {
    let dim = pal(ui).text_dim;
    dialog_hint_colored(ui, text, dim);
}

/// [`dialog_hint`] in `color`, for a hint that turns into a warning.
pub fn dialog_hint_colored(ui: &mut Ui, text: &str, color: Color32) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(text)
                .size(theme::size::small())
                .color(color),
        )
        .wrap(),
    );
}

/// Title row for information dialogs: close tip says *Close*, matching a secondary footer Close.
pub fn dialog_title_info(ui: &mut Ui, title: &str) -> bool {
    dialog_title_close_tip(ui, title, &with_key(crate::i18n::tr("btn.close"), "Esc")).clicked()
}

/// What a dialog's list says when it has nothing in it: dim and centered, with room above and
/// below, in the space the list would take.
pub fn dialog_empty(ui: &mut Ui, text: &str) {
    let dim = pal(ui).text_dim;
    ui.vertical_centered(|ui| {
        ui.add_space(theme::space::XL as f32);
        ui.add(egui::Label::new(egui::RichText::new(text).color(dim)).wrap());
        ui.add_space(theme::space::XL as f32);
    });
}

/// Commit button that turns danger-colored when the action deletes or overwrites.
pub fn commit_button(ui: &mut Ui, label: &str, destructive: bool) -> Response {
    if destructive {
        danger_button(ui, label)
    } else {
        primary_button(ui, label)
    }
}

/// Gaps between the columns and rows of a dialog's form: a grid of labels and their fields.
pub const FORM_SPACING: [f32; 2] = [theme::space::LG as f32, theme::space::MD as f32];

/// Extra space before a new block in a dialog (after a hint, between a summary and a card,
/// between a caption strip and the form). On top of the usual item spacing, so blocks sit
/// further apart than lines in one block. A title's own trailing space is smaller
/// ([`dialog_title`]); the footer leaves more room ([`dialog_footer`]).
pub const SECTION_GAP: f32 = theme::space::MD as f32;

/// Grouped block in a dialog: card corners and padding, with the standard border.
pub fn dialog_card(ui: &Ui) -> egui::Frame {
    let p = pal(ui);
    egui::Frame::new()
        .fill(p.frame_background)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(theme::radius::LG)
        .inner_margin(Margin::same(theme::space::LG))
}

/// Short list in a dialog (paths, operations): the input corner, a border, and control padding.
pub fn dialog_list(ui: &Ui) -> egui::Frame {
    let p = pal(ui);
    egui::Frame::new()
        .fill(p.frame_background)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(theme::radius::MD)
        .inner_margin(Margin::same(theme::space::CONTROL))
}

/// Tinted note in a dialog. `fill` is the caller's tint; the corner and padding are shared,
/// and tighter than [`dialog_card`] so a note reads as a banner on a card, not as another card.
pub fn dialog_note(fill: Color32) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .corner_radius(theme::radius::SM)
        .inner_margin(Margin::symmetric(theme::space::LG, theme::space::SM))
}

/// A [`dialog_note`] across the dialog, tinted with [`tint`] of `color`, with `icon` in that
/// color before what `add` draws: the one look of a warning, error or success note.
pub fn dialog_note_row(ui: &mut Ui, icon: Icon, color: Color32, add: impl FnOnce(&mut Ui)) {
    dialog_note(tint(ui, color)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            inline_icon(ui, icon, color);
            ui.vertical(add);
        });
    });
}

/// Right-aligned dialog button row, with room above the buttons. In a bottom-up layout that
/// room is added after the row, so it stays above the buttons instead of under them.
/// Long translations wrap to another line instead of running past the dialog's left edge.
/// The footer only grows with its rows: it must not take the rest of a bottom-up dialog
/// (that would leave the buttons floating mid-panel and starve the list above).
pub fn dialog_footer(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let bottom_up = ui.layout().main_dir() == egui::Direction::BottomUp;
    if !bottom_up {
        ui.add_space(theme::space::CONTROL as f32);
    }
    let width = ui.available_width();
    let row = ui.spacing().interact_size.y;
    ui.allocate_ui_with_layout(
        Vec2::new(width, row),
        egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true),
        |ui| {
            ui.spacing_mut().item_spacing.x = theme::space::MD as f32;
            ui.spacing_mut().item_spacing.y = theme::space::SM as f32;
            add(ui);
        },
    );
    if bottom_up {
        ui.add_space(theme::space::CONTROL as f32);
    }
}

/// Where the pointer is, if it is over `ui`'s layer: not when a menu, popup or window open over
/// it there takes the pointer, so what is under that isn't drawn hovered.
pub fn pointer_on_layer(ui: &Ui) -> Option<egui::Pos2> {
    ui.ctx()
        .pointer_hover_pos()
        .filter(|&p| ui.ctx().layer_id_at(p) == Some(ui.layer_id()))
}

/// Width of a slider's value box: three digits, so the labels after a column of sliders line
/// up whatever their values.
const SLIDER_VALUE_WIDTH: f32 = 40.0;

/// Radius of a slider's handle at the classic interface size, in [`slider`] and [`stop_slider`].
const SLIDER_HANDLE: f32 = 6.0;

/// [`SLIDER_HANDLE`], grown with the interface font so it keeps pace with the labels beside it.
fn slider_handle() -> f32 {
    theme::icon_px(SLIDER_HANDLE)
}

/// A slider over `range`, drawn like [`stop_slider`] (an accent track up to a ringed handle),
/// then a value box of [`SLIDER_VALUE_WIDTH`] to type or drag the value in, then `text` when it
/// isn't empty; both are read out by `text`. Integer values move in whole steps; with focus, the arrow keys step by one.
/// The returned response is changed when the value is.
pub fn slider<N: egui::emath::Numeric>(
    ui: &mut Ui,
    value: &mut N,
    range: std::ops::RangeInclusive<N>,
    text: &str,
) -> Response {
    slider_named(ui, value, range, text, true)
}

/// [`slider`] without its text after it, for a slider captioned beside it (a grid's label
/// column): `name` is what a screen reader calls it.
pub fn unlabeled_slider<N: egui::emath::Numeric>(
    ui: &mut Ui,
    name: &str,
    value: &mut N,
    range: std::ops::RangeInclusive<N>,
) -> Response {
    slider_named(ui, value, range, name, false)
}

fn slider_named<N: egui::emath::Numeric>(
    ui: &mut Ui,
    value: &mut N,
    range: std::ops::RangeInclusive<N>,
    name: &str,
    show_name: bool,
) -> Response {
    let p = pal(ui);
    let (lo, hi) = (range.start().to_f64(), range.end().to_f64());
    let integral = N::INTEGRAL;
    let set = |v: f64| {
        let v = v.clamp(lo.min(hi), hi.max(lo));
        N::from_f64(if integral { v.round() } else { v })
    };
    ui.horizontal(|ui| {
        let handle = slider_handle();
        let h = ui.spacing().interact_size.y.max(2.0 * handle + 4.0);
        let (rect, mut resp) = ui.allocate_exact_size(
            Vec2::new(ui.spacing().slider_width, h),
            Sense::click_and_drag(),
        );
        let left = rect.left() + handle;
        let span = (rect.width() - 2.0 * handle).max(1.0);
        let before = value.to_f64();
        if resp.clicked() || resp.drag_started() {
            resp.request_focus();
        }
        if let Some(pos) = resp.interact_pointer_pos() {
            if resp.clicked() || resp.dragged() {
                let t = ((pos.x - left) / span).clamp(0.0, 1.0) as f64;
                *value = set(lo + t * (hi - lo));
            }
        }
        if resp.has_focus() {
            // The arrow keys move the slider, not the focus.
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    resp.id,
                    egui::EventFilter {
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        ..Default::default()
                    },
                );
            });
            let step = if integral { 1.0 } else { (hi - lo) / 100.0 };
            let dir = ui.input(|i| {
                let back =
                    i.key_pressed(egui::Key::ArrowLeft) || i.key_pressed(egui::Key::ArrowDown);
                let on = i.key_pressed(egui::Key::ArrowRight) || i.key_pressed(egui::Key::ArrowUp);
                f64::from(i8::from(on) - i8::from(back))
            });
            if dir != 0.0 {
                *value = set(value.to_f64() + dir * step * (hi - lo).signum());
            }
        }
        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            let y = rect.center().y;
            let t = if hi == lo {
                0.0
            } else {
                ((value.to_f64() - lo) / (hi - lo)).clamp(0.0, 1.0) as f32
            };
            let hx = left + span * t;
            let track = |a: f32, b: f32, color: Color32| {
                painter.rect_filled(
                    Rect::from_min_max(egui::pos2(a, y - 2.0), egui::pos2(b, y + 2.0)),
                    2.0,
                    color,
                );
            };
            track(
                left,
                left + span,
                p.text.gamma_multiply(theme::SCROLL_THUMB),
            );
            track(left, hx, p.accent);
            // One circle only: focus thickens the stroke instead of drawing a second ring around it.
            let hovered = resp.hovered() || resp.dragged();
            let focused = resp.has_focus();
            painter.circle(
                egui::pos2(hx, y),
                if hovered || focused {
                    handle + 1.0
                } else {
                    handle
                },
                p.control,
                Stroke::new(if focused { 3.0 } else { 2.0 }, p.accent),
            );
        }
        let boxed = ui
            .scope(|ui| {
                ui.spacing_mut().interact_size.x = SLIDER_VALUE_WIDTH;
                ui.add(egui::DragValue::new(value).range(range))
            })
            .inner
            // Read out as the setting it edits, not just as a number.
            .labelled_by(resp.id);
        // After the value box, which may have changed the value this frame.
        let (shown, enabled) = (value.to_f64(), ui.is_enabled());
        resp.widget_info(|| {
            let mut info = WidgetInfo::labeled(Role::Slider, enabled, name);
            info.value = Some(shown);
            info
        });
        if show_name && !name.is_empty() {
            ui.add(egui::Label::new(name).wrap());
        }
        if value.to_f64() != before {
            resp.mark_changed();
        }
        resp | boxed
    })
    .inner
}

/// Small dimmed section caption.
pub fn caption(ui: &mut Ui, text: &str) {
    let p = pal(ui);
    ui.label(
        egui::RichText::new(text)
            .font(theme::semibold(theme::size::small()))
            .color(p.text_dim),
    );
}

// ---------- menus ----------
//
// Every pull-down menu (the menu bar's menus and their submenus, context menus and the toolbar's
// drop-downs) opens equally wide, with the same roomy rows, shortcuts kept clear of their labels
// and check marks in a gutter of their own.

/// Narrowest a menu opens.
pub const MENU_MIN_WIDTH: f32 = 220.0;
/// Padding of menu items: rows of about 28 points instead of egui's dense 22.
pub const MENU_ITEM_PADDING: Vec2 = Vec2::new(8.0, 4.0);

fn menu_width_id() -> egui::Id {
    egui::Id::unique("oxidemerge_menu_width")
}

/// Sets the width all menus open with: that of the widest menu of the menu bar, measured with
/// its submenus, and at least [`MENU_MIN_WIDTH`].
pub fn set_menu_width(ctx: &egui::Context, width: f32) {
    let width = width.max(MENU_MIN_WIDTH).ceil();
    ctx.data_mut(|d| d.insert_temp(menu_width_id(), width));
}

/// The width all menus open with (see [`set_menu_width`]).
pub fn menu_width(ctx: &egui::Context) -> f32 {
    ctx.data(|d| d.get_temp(menu_width_id()))
        .unwrap_or(MENU_MIN_WIDTH)
}

/// Styles the contents of a menu: the item colors, the shared width and row padding. Called
/// first in every menu.
pub fn menu_setup(ui: &mut Ui) {
    let p = pal(ui);
    theme::item_states(ui.visuals_mut(), &p);
    ui.spacing_mut().button_padding = MENU_ITEM_PADDING;
    ui.set_min_width(menu_width(ui.ctx()));
}

/// Room kept between a menu and the edges of the window.
const MENU_EDGE: f32 = 4.0;
/// Shortest a menu scrolls in, however short the window: a few rows.
const MENU_MIN_HEIGHT: f32 = 80.0;

/// The contents of a menu, styled by [`menu_setup`], scrolling when the window is too short to
/// show them whole. Menus that open anywhere (submenus, context menus, drop-downs) move up to
/// fit, so they may be as tall as the window.
pub fn menu<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    menu_scroll(ui, |ui| {
        menu_setup(ui);
        add(ui)
    })
}

// ---------- pick lists ----------
//
// The drop-down of a chip button, and any other short list to pick one thing from: a rounded
// panel of rows as wide as the list, the one chosen tinted and checked, with small captions
// over its groups.

/// Height of one row of a pick list.
pub fn pick_row_height() -> f32 {
    28.0 + crate::ui::theme::grow()
}
/// Room at the left of a pick list's rows for a check mark or an icon.
fn pick_gutter() -> f32 {
    14.0 + theme::icon_px(14.0)
}
/// Room at the right of a row for a switch.
const PICK_SWITCH: f32 = 40.0;

/// The frame of a pick list's popup.
pub fn pick_frame(ui: &Ui) -> egui::Frame {
    egui::Frame::popup(ui.style())
        .corner_radius(theme::radius::LG)
        .inner_margin(Margin::same(6))
}

/// How wide a pick list is to show `labels` in full, within `min` and `max`.
pub fn pick_width<'a>(
    ui: &Ui,
    labels: impl IntoIterator<Item = &'a str>,
    min: f32,
    max: f32,
) -> f32 {
    let font = FontId::proportional(theme::size::control());
    let longest = labels
        .into_iter()
        .map(|l| {
            ui.painter()
                .layout_no_wrap(l.to_owned(), font.clone(), Color32::PLACEHOLDER)
                .size()
                .x
        })
        .fold(0.0, f32::max);
    (longest + pick_gutter() + PICK_SWITCH).clamp(min, max)
}

/// The contents of a pick list `width` wide, scrolling like those of a [`menu`].
pub fn pick_list<R>(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    menu_scroll(ui, |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 1.0;
        add(ui)
    })
}

/// A small caption over a group of a pick list's rows.
pub fn pick_caption(ui: &mut Ui, text: &str) {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 22.0 + theme::grow()),
        Sense::hover(),
    );
    ui.painter().text(
        egui::pos2(rect.left() + 10.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        FontId::proportional(theme::size::caption()),
        p.text_dim,
    );
}

/// A line between two groups of a pick list.
pub fn pick_sep(ui: &mut Ui) {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 9.0), Sense::hover());
    ui.painter().hline(
        rect.x_range().shrink(4.0),
        rect.center().y,
        Stroke::new(1.0_f32, p.border),
    );
}

/// The background and the left mark of one row of a pick list; where its label starts, and
/// the response to its clicks. `info` describes the row to assistive technologies, given
/// whether it can be used.
fn pick_row_base(
    ui: &mut Ui,
    on: bool,
    icon: Option<Icon>,
    info: impl Fn(bool) -> WidgetInfo,
) -> (Rect, Response) {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), pick_row_height()),
        Sense::click(),
    );
    resp.widget_info(|| info(ui.is_enabled()));
    if ui.is_rect_visible(rect) {
        let fill = if on {
            p.item_selected
        } else if resp.is_pointer_button_down_on() {
            p.item_pressed
        } else if resp.hovered() || resp.has_focus() {
            p.item_hover
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, theme::radius::SM, fill);
        let mark_w = theme::icon_px(14.0);
        let mark = Rect::from_center_size(
            egui::pos2(rect.left() + 7.0 + mark_w / 2.0, rect.center().y),
            Vec2::splat(mark_w),
        );
        if on {
            icons::paint(ui.painter(), mark, Icon::Check, p.text);
        } else if let Some(icon) = icon {
            icons::paint(ui.painter(), mark, icon, p.text_dim);
        }
    }
    (rect, resp.on_hover_cursor(egui::CursorIcon::PointingHand))
}

/// The label of a pick list's row at `rect`, cut short if it is too long, `right` short of
/// the row's end.
fn pick_label(ui: &Ui, rect: Rect, label: &str, font: FontId, color: Color32, right: f32) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let galley = egui::WidgetText::from(label).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        (rect.width() - pick_gutter() - right).max(24.0),
        font,
    );
    ui.painter().galley(
        egui::pos2(
            rect.left() + pick_gutter(),
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        color,
    );
}

/// How wide the list of an [`egui::ComboBox`] is to show its [`combo_option`]s labelled
/// `labels` whole.
pub fn combo_width<'a>(ui: &Ui, labels: impl IntoIterator<Item = &'a str>) -> f32 {
    let font = FontId::proportional(theme::size::control());
    let longest = labels
        .into_iter()
        .map(|l| {
            ui.painter()
                .layout_no_wrap(l.to_owned(), font.clone(), Color32::PLACEHOLDER)
                .size()
                .x
        })
        .fold(0.0, f32::max);
    pick_gutter() + longest + 16.0
}

/// One choice in the list of an [`egui::ComboBox`] (called in its `show_ui`), drawn as a
/// [`pick_row`] so a form's drop-downs list their choices as the chips' pick lists do, and read
/// out as an option of a list. Rows follow each other 1 point apart, as a pick list's do; the
/// list's own spacing is kept for whatever comes after. The list isn't widened for `label`:
/// see [`combo_row`].
pub fn combo_option(ui: &mut Ui, on: bool, label: &str) -> Response {
    let p = pal(ui);
    let spacing = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = 1.0;
    let (rect, resp) = pick_row_base(ui, on, None, |enabled| {
        WidgetInfo::selected(Role::ListBoxOption, enabled, on, label)
    });
    ui.spacing_mut().item_spacing.y = spacing;
    pick_label(
        ui,
        rect,
        label,
        FontId::proportional(theme::size::control()),
        p.text,
        10.0,
    );
    resp
}

/// [`combo_option`] in a list widened to show `label` whole: for short lists. A long one
/// measures its labels once, with [`combo_width`].
pub fn combo_row(ui: &mut Ui, on: bool, label: &str) -> Response {
    ui.set_min_width(combo_width(ui, [label]));
    combo_option(ui, on, label)
}

/// [`combo_row`] that sets `current` to `alternative` when clicked, as
/// [`Ui::selectable_value`] does.
pub fn combo_value<V: PartialEq>(
    ui: &mut Ui,
    current: &mut V,
    alternative: V,
    label: &str,
) -> Response {
    let mut r = combo_row(ui, *current == alternative, label);
    if r.clicked() && *current != alternative {
        *current = alternative;
        r.mark_changed();
    }
    r
}

/// One choice of a pick list: tinted and checked when it is the one chosen (`on`), with
/// `icon` in the check mark's place otherwise. `mono` shows a pattern or a path as typed.
pub fn pick_row(ui: &mut Ui, on: bool, icon: Option<Icon>, label: &str, mono: bool) -> Response {
    pick_choice(ui, on, icon, label, mono, Role::CheckBox)
}

/// Mutually exclusive choice in a pick list (whitespace mode, and the like).
pub fn pick_radio(ui: &mut Ui, on: bool, label: &str) -> Response {
    pick_choice(ui, on, None, label, false, Role::RadioButton)
}

fn pick_choice(
    ui: &mut Ui,
    on: bool,
    icon: Option<Icon>,
    label: &str,
    mono: bool,
    role: Role,
) -> Response {
    let p = pal(ui);
    let info = |enabled| WidgetInfo::selected(role, enabled, on, label);
    let (rect, resp) = pick_row_base(ui, on, icon, info);
    let font = if mono {
        FontId::monospace(theme::size::small())
    } else {
        FontId::proportional(theme::size::control())
    };
    pick_label(ui, rect, label, font, p.text, 10.0);
    resp
}

/// A setting of a pick list that is on or off apart from its choices: a row with a switch at
/// its right. `icon` is drawn in the left gutter when set.
pub fn pick_switch(ui: &mut Ui, on: bool, icon: Option<Icon>, label: &str) -> Response {
    let p = pal(ui);
    // Its state is the switch's, not a check mark at its left.
    let info = |enabled| WidgetInfo::selected(Role::CheckBox, enabled, on, label);
    let (rect, resp) = pick_row_base(ui, false, icon, info);
    pick_label(
        ui,
        rect,
        label,
        FontId::proportional(theme::size::control()),
        p.text,
        PICK_SWITCH,
    );
    if ui.is_rect_visible(rect) {
        let track = Rect::from_center_size(
            egui::pos2(rect.right() - 22.0, rect.center().y),
            Vec2::new(26.0, 14.0),
        );
        // Off, the track is a checkbox's outline color, which stands out from the list as a
        // control's boundary must, and the knob is the list's own color: a dark knob on a
        // dark track was hard to make out in dark mode.
        let (fill, knob) = if on {
            (p.accent, p.accent_text)
        } else {
            (mark_outline(&p), p.menu_background)
        };
        ui.painter().rect_filled(track, 7, fill);
        let x = if on {
            track.right() - 7.0
        } else {
            track.left() + 7.0
        };
        ui.painter()
            .circle_filled(egui::pos2(x, track.center().y), 5.0, knob);
    }
    resp
}

/// Something a pick list does rather than a choice of it, below its choices.
pub fn pick_action(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    let p = pal(ui);
    let info = |enabled| WidgetInfo::labeled(Role::Button, enabled, label);
    let (rect, resp) = pick_row_base(ui, false, Some(icon), info);
    pick_label(
        ui,
        rect,
        label,
        FontId::proportional(theme::size::control()),
        p.text,
        10.0,
    );
    resp
}

/// The contents of a popup list styled its own way, scrolling like those of a [`menu`].
pub fn menu_scroll<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let window = ui.ctx().content_rect();
    let room = window.height() - ui.spacing().menu_margin.sum().y - 2.0 * MENU_EDGE;
    scrolling(ui, room, add)
}

/// [`menu`] for a menu of the menu bar, which stays under its button: it scrolls in the room
/// left below the menu bar, whose bottom is at `bar_bottom`. The menu cannot tell where it is
/// itself, as the frame it opens in is laid out elsewhere.
pub fn bar_menu<R>(ui: &mut Ui, bar_bottom: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let window = ui.ctx().content_rect();
    let room = window.bottom() - bar_bottom - ui.spacing().menu_margin.sum().y - 2.0 * MENU_EDGE;
    scrolling(ui, room, |ui| {
        menu_setup(ui);
        add(ui)
    })
}

/// Height of the arrows at the ends of a menu too tall for its room.
const MENU_ARROW_HEIGHT: f32 = 18.0;
/// How far a menu scrolls in a second while the pointer rests on one of its arrows.
const MENU_ARROW_SPEED: f32 = 360.0;

/// What the open menus keep from one frame to the next. Kept for as long as they are shown, so
/// the context menus of rows, each a menu of its own, leave nothing behind.
#[derive(Clone, Default)]
struct MenuMemory {
    /// Scrolling menus, by their [`scrolling`] key.
    scrolls: std::collections::HashMap<egui::Id, MenuScroll>,
}

#[derive(Clone)]
struct MenuScroll {
    /// The pass it was last shown in.
    pass: u64,
    layer: egui::LayerId,
    /// Where its arrows scroll it to next.
    to: Option<f32>,
    /// Whether the pointer has moved since it opened.
    moved: bool,
    /// The pointer as it was before its buttons last went down, to take back a click on an arrow.
    idle: Option<egui::PointerState>,
    /// The item the arrow keys moved to, once it is scrolled into view.
    seen: Option<Option<egui::Id>>,
    /// Its arrows, which hide the rows under them.
    arrows: [Option<Rect>; 2],
}

fn menu_memory_id() -> egui::Id {
    egui::Id::unique("oxidemerge_menu_memory")
}

/// [`MenuMemory`], without what the menus not shown the pass before left.
fn menu_memory<T>(ctx: &egui::Context, f: impl FnOnce(&mut MenuMemory, u64) -> T) -> T {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| {
        let m = d.get_temp_mut_or_default::<MenuMemory>(menu_memory_id());
        m.scrolls.retain(|_, s| s.pass + 1 >= pass);
        f(m, pass)
    })
}

fn scrolling<R>(ui: &mut Ui, room: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let room = room.max(MENU_MIN_HEIGHT);
    // A menu too tall for its room scrolls under arrows at its ends, as the system's menus do,
    // rather than by a scroll bar: any click in a menu closes it, a click on its scroll bar too.
    // A popup's room is the size it had the frame before, so a scroll area held to that would
    // never grow: the minimum lets it take all of `room` when the contents need it.
    let mut area = egui::ScrollArea::vertical()
        .id_salt("menu")
        .min_scrolled_height(room)
        .max_height(room)
        .auto_shrink([true; 2])
        .animated(false)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    let key = ui.scope_id().with("menu_scroll");
    let layer = ui.layer_id();
    let (kept, pass) = menu_memory(ui.ctx(), |m, pass| (m.scrolls.get(&key).cloned(), pass));
    let mut kept = match kept {
        Some(mut kept) => {
            if let Some(y) = kept.to.take() {
                area = area.vertical_scroll_offset(y);
            }
            kept.pass = pass;
            kept
        }
        None => {
            // Just opened: at the top, as egui keeps (and saves) where a scroll area was scrolled.
            area = area.vertical_scroll_offset(0.0);
            MenuScroll {
                pass,
                layer,
                to: None,
                moved: false,
                idle: None,
                seen: None,
                arrows: [None; 2],
            }
        }
    };
    kept.moved |= ui.input(|i| i.pointer.delta() != Vec2::ZERO);
    let pointer = ui.input(|i| i.pointer.clone());
    if !pointer.any_down() && !pointer.any_released() {
        kept.idle = Some(pointer);
    }
    let out = area.show(ui, |ui| {
        let inner = add(ui);
        // The item the arrow keys move to is scrolled into view, clear of the arrows.
        let focused = ui.memory(|m| m.focused());
        if kept.seen != Some(focused) {
            kept.seen = Some(focused);
            let item = focused.and_then(|id| ui.ctx().read_response(id));
            if let Some(item) = item.filter(|r| r.layer_id == ui.layer_id()) {
                let clear = item.rect.expand2(egui::vec2(0.0, MENU_ARROW_HEIGHT));
                ui.scroll_to_rect(clear, None);
            }
        }
        inner
    });
    let view = out.inner_rect;
    let end = (out.content_size.y - view.height()).max(0.0);
    let offset = out.state.clamped_offset().y;
    let mut to = offset;
    kept.arrows = [None; 2];
    for (i, up) in [true, false].into_iter().enumerate() {
        if (up && offset <= 0.5) || (!up && offset >= end - 0.5) {
            continue;
        }
        let strip = if up {
            Rect::from_min_size(view.min, egui::vec2(view.width(), MENU_ARROW_HEIGHT))
        } else {
            Rect::from_min_max(
                egui::pos2(view.left(), view.bottom() - MENU_ARROW_HEIGHT),
                view.max,
            )
        };
        kept.arrows[i] = Some(strip);
        // Clicks on an arrow do not reach the item under it, and the arrow keys pass it by.
        let r = ui.interact(strip, out.id.with(up), Sense::CLICK);
        menu_arrow(ui, strip, up, r.hovered());
        // A menu, and the menus it opened from, close on any click in them, read from the
        // pointer after their contents: the pointer from before the click on an arrow takes it
        // back, as if it never happened.
        if r.hovered() && ui.input(|i| i.pointer.any_click()) {
            if let Some(before) = kept.idle.clone() {
                ui.ctx().input_mut(|i| i.pointer = before);
            }
        }
        // A menu that opens with the pointer on an arrow, such as a context menu moved up to
        // fit, waits for the pointer to move before it scrolls.
        if r.hovered() && kept.moved {
            let step = MENU_ARROW_SPEED * ui.input(|i| i.stable_dt).min(0.1);
            to = if up { offset - step } else { offset + step }.clamp(0.0, end);
        }
    }
    if to != offset {
        kept.to = Some(to);
        ui.ctx().request_repaint();
    }
    menu_memory(ui.ctx(), |m, _| m.scrolls.insert(key, kept));
    out.inner
}

/// An arrow at the top (`up`) or bottom of a scrolling menu, over the rows it covers. The
/// triangle is drawn, so it needs no symbol in the fonts.
fn menu_arrow(ui: &Ui, strip: Rect, up: bool, hovered: bool) {
    let visuals = ui.visuals();
    let painter = ui.painter();
    painter.rect_filled(strip, 0.0, visuals.window_fill);
    let state = if hovered {
        painter.rect_filled(
            strip,
            visuals.menu_corner_radius,
            visuals.widgets.hovered.weak_bg_fill,
        );
        &visuals.widgets.hovered
    } else {
        &visuals.widgets.inactive
    };
    let c = strip.center();
    let (w, h) = (5.0, 3.0);
    let (tip, base) = if up { (-h, h) } else { (h, -h) };
    let points = vec![
        c + egui::vec2(0.0, tip),
        c + egui::vec2(w, base),
        c + egui::vec2(-w, base),
    ];
    painter.add(egui::Shape::convex_polygon(
        points,
        state.text_color(),
        Stroke::NONE,
    ));
}

/// Room between a menu item's label and its shortcut.
const MENU_SHORTCUT_GAP: f32 = 24.0;
/// Room before a check item's label, where its check mark goes.
const MENU_CHECK_GUTTER: f32 = 20.0;

/// Shortcut text of a menu item, kept clear of its label.
fn menu_shortcut(ui: &Ui, keys: &str) -> egui::WidgetText {
    if keys.is_empty() {
        return egui::WidgetText::default();
    }
    let mut job = egui::text::LayoutJob::default();
    job.append(
        keys,
        MENU_SHORTCUT_GAP,
        egui::TextFormat {
            font_id: egui::TextStyle::Button.resolve(ui.style()),
            // Takes the color the button gives its shortcut.
            color: Color32::PLACEHOLDER,
            ..Default::default()
        },
    );
    job.into()
}

/// A menu item with the shortcut `keys` at its right end, named `label` alone for accessibility.
pub fn menu_item(ui: &mut Ui, enabled: bool, label: &str, keys: &str) -> Response {
    let button = egui::Button::new(label).shortcut_text(menu_shortcut(ui, keys));
    let r = ui.add_enabled(enabled, button);
    r.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    r
}

/// A submenu of a context menu or drop-down, styled like the menu it opens from.
pub fn submenu<R>(
    ui: &mut Ui,
    title: &str,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    use egui::containers::menu::{MenuState, SubMenu, SubMenuButton};
    if !egui::containers::menu::is_in_menu(ui) {
        return ui.menu_button(title, |ui| menu(ui, add));
    }
    // As egui 0.37's `SubMenuButton::ui` does, but for what egui takes for the pointer over the
    // button: to be checked against egui's own on each upgrade.
    let id = SubMenu::id_from_widget_id(ui.next_auto_id());
    let open = MenuState::from_ui(ui, |state, _| state.open_item == Some(id));
    let inactive = ui.visuals().widgets.inactive;
    if open {
        ui.visuals_mut().widgets.inactive = ui.visuals().widgets.open;
    }
    let button = egui::Button::new(title).right_text(SubMenuButton::arrow_atom(None));
    let response = ui.add(button);
    ui.visuals_mut().widgets.inactive = inactive;
    // egui opens a submenu wherever the pointer is over its button, seen or not: scrolled out
    // of its menu's sight or under one of its arrows too. There it is kept from opening.
    let mut hover = response.clone();
    let at = ui.ctx().pointer_hover_pos();
    let over = response.rect.expand2(ui.spacing().item_spacing / 2.0);
    if let Some(at) = at.filter(|&at| !open && over.contains(at)) {
        let layer = ui.layer_id();
        let arrow = menu_memory(ui.ctx(), |m, _| {
            m.scrolls
                .values()
                .filter(|s| s.layer == layer)
                .flat_map(|s| s.arrows.iter().flatten())
                .any(|r| r.contains(at))
        });
        if arrow || !ui.clip_rect().contains(at) {
            hover.rect = Rect::NOTHING;
        }
    }
    let inner = SubMenu::new().show(ui, &hover, |ui| menu(ui, add));
    egui::InnerResponse::new(inner.map(|i| i.inner), response)
}

/// A menu item that turns something on or off, or picks one of a few options: a check mark in a
/// gutter before the label when `on`, the same room left empty when not, so labels line up.
/// `keys` is its shortcut, if any. The mark is drawn, so it needs no symbol in the fonts.
pub fn menu_check(ui: &mut Ui, on: bool, label: &str, keys: &str) -> Response {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        label,
        MENU_CHECK_GUTTER,
        egui::TextFormat {
            font_id: egui::TextStyle::Button.resolve(ui.style()),
            // Takes the button's own text color: dimmed when disabled, strong when hovered.
            color: Color32::PLACEHOLDER,
            ..Default::default()
        },
    );
    let mut button = egui::Button::new(job);
    if !keys.is_empty() {
        button = button.shortcut_text(menu_shortcut(ui, keys));
    }
    let r = ui.add(button);
    if on && ui.is_rect_visible(r.rect) {
        // In the accent color, as the mark of what is chosen in a pick list.
        let color = if ui.is_enabled() {
            pal(ui).accent
        } else {
            ui.style().interact(&r).text_color()
        };
        let x = r.rect.left() + ui.spacing().button_padding.x;
        let c = egui::pos2(x + MENU_CHECK_GUTTER * 0.4, r.rect.center().y);
        let s = MENU_CHECK_GUTTER * 0.22;
        ui.painter().add(egui::Shape::line(
            vec![
                c + egui::vec2(-s, 0.0),
                c + egui::vec2(-s * 0.3, s * 0.75),
                c + egui::vec2(s * 1.1, -s * 0.8),
            ],
            Stroke::new(1.6_f32, color),
        ));
    }
    r.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), on, label));
    r
}

/// Makes what `response` shows a live region: a screen reader reads it out when it changes,
/// after what it is reading (`assertive`: at once, for errors).
pub fn announce(ui: &egui::Ui, response: &egui::Response, assertive: bool) {
    use egui::accesskit::Live;
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_live(if assertive {
            Live::Assertive
        } else {
            Live::Polite
        });
    });
}

/// Like [`announce`], read out as `spoken` instead of what is shown: "Difference 2 of 5" for a
/// counter that shows "2 / 5".
pub fn announce_as(ui: &egui::Ui, response: &egui::Response, spoken: &str, assertive: bool) {
    use egui::accesskit::Live;
    // A plain frame has no node of its own until it says what it is.
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, spoken));
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_label(spoken);
        node.set_live(if assertive {
            Live::Assertive
        } else {
            Live::Polite
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_more_menu_opened_for_one_tab_is_closed_for_another() {
        let ctx = egui::Context::default();
        let id = egui::Id::unique("more");
        set_overflow_owner(&ctx, 1);
        set_menu_open(&ctx, id, true);
        assert!(menu_open(&ctx, id));
        set_overflow_owner(&ctx, 2);
        assert!(!menu_open(&ctx, id), "another tab shows it closed");
        set_menu_open(&ctx, id, false);
        set_overflow_owner(&ctx, 1);
        assert!(!menu_open(&ctx, id), "and it stays closed");
    }

    #[test]
    fn the_side_drawer_overlays_only_when_the_compare_would_lose_its_room() {
        for least in [DRAWER_MIN, 400.0] {
            let room = crate::ui::tabs::MIN_COMPARE_WIDTH + least;
            assert!(!drawer_overlays(room, least));
            assert!(!drawer_overlays(room + 40.0, least));
            assert!(drawer_overlays(room - 1.0, least));
            assert!(drawer_overlays(640.0, least));
            assert!(!drawer_overlays(f32::INFINITY, least));
        }
    }

    /// Runs a frame of a 400 × 300 window, showing a list of 30 items scrolling like a menu at
    /// the top left when `shown`, and says where its first item is.
    fn menu_frame(ctx: &egui::Context, shown: bool, events: Vec<egui::Event>) -> Option<Rect> {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 300.0),
            )),
            events,
            ..Default::default()
        };
        let mut first = None;
        let mut out = ctx.run_ui(raw, |ui| {
            if shown {
                egui::Area::new(egui::Id::unique("menu"))
                    .fixed_pos(egui::pos2(10.0, 10.0))
                    .show(ui.ctx(), |ui| {
                        menu_scroll(ui, |ui| {
                            for i in 0..30 {
                                let r = ui.button(format!("item {i}"));
                                first = first.or(Some(r.rect));
                            }
                        })
                    });
            }
        });
        out.textures_delta.clear();
        first
    }

    /// A drop-down's rows are a point apart, and leave the list's spacing for what follows.
    #[test]
    fn combo_options_keep_the_lists_spacing() {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 300.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            let before = ui.spacing().item_spacing.y;
            let a = combo_option(ui, true, "one");
            let b = combo_option(ui, false, "two");
            assert_eq!(b.rect.top() - a.rect.bottom(), 1.0);
            assert_eq!(ui.spacing().item_spacing.y, before);
        });
        out.textures_delta.clear();
    }

    /// The pointer over a popup open above a view is not over the view.
    #[test]
    fn the_pointer_under_a_popup_is_not_on_the_layer_below() {
        let ctx = egui::Context::default();
        let frame = |at: egui::Pos2| {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 300.0),
                )),
                events: vec![egui::Event::PointerMoved(at)],
                ..Default::default()
            };
            let mut seen = None;
            let mut out = ctx.run_ui(raw, |ui| {
                seen = pointer_on_layer(ui);
                egui::Area::new(egui::Id::unique("popup"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(egui::pos2(10.0, 10.0))
                    .show(ui.ctx(), |ui| {
                        ui.allocate_space(egui::vec2(100.0, 100.0));
                    });
            });
            out.textures_delta.clear();
            seen
        };
        // A few frames each: a new area is sized, unseen, before it is shown.
        let popup = egui::pos2(50.0, 50.0);
        let mut seen = None;
        for _ in 0..3 {
            seen = frame(popup);
        }
        assert_eq!(seen, None);
        let beside = egui::pos2(300.0, 200.0);
        let mut seen = None;
        for _ in 0..3 {
            seen = frame(beside);
        }
        assert_eq!(seen, Some(beside));
    }

    #[test]
    fn a_menu_opened_with_the_pointer_on_its_arrow_scrolls_once_the_pointer_moves() {
        let ctx = egui::Context::default();
        // Where the bottom arrow will be: the menu scrolls in all the window's height but its
        // margins, from 10 points down.
        let room = 300.0 - ctx.global_style().spacing.menu_margin.sum().y - 2.0 * MENU_EDGE;
        let on_arrow = egui::pos2(20.0, 10.0 + room - MENU_ARROW_HEIGHT / 2.0);
        menu_frame(&ctx, false, vec![egui::Event::PointerMoved(on_arrow)]);
        menu_frame(&ctx, false, vec![]);
        menu_frame(&ctx, true, vec![]);
        let top = menu_frame(&ctx, true, vec![]).unwrap().top();
        for _ in 0..30 {
            menu_frame(&ctx, true, vec![]);
        }
        assert_eq!(menu_frame(&ctx, true, vec![]).unwrap().top(), top);
        let nudged = on_arrow + egui::vec2(1.0, 0.0);
        menu_frame(&ctx, true, vec![egui::Event::PointerMoved(nudged)]);
        for _ in 0..30 {
            menu_frame(&ctx, true, vec![]);
        }
        let now = menu_frame(&ctx, true, vec![]).unwrap().top();
        assert!(now < top - 40.0, "{now} from {top}");
    }

    #[test]
    fn mac_shortcuts_use_symbols_in_mac_order() {
        assert_eq!(mac_keys("Ctrl+Shift+S"), "⇧⌘S");
        assert_eq!(mac_keys("Ctrl+Alt+→"), "⌥⌘→");
        assert_eq!(mac_keys("Ctrl++"), "⌘+");
        assert_eq!(mac_keys("Shift+F3"), "⇧F3");
        assert_eq!(mac_keys("F5"), "F5");
        assert_eq!(mac_keys("Shift+↑ ↓"), "⇧↑ ↓");
        assert_eq!(mac_keys("Control+Shift+Tab"), "⌃⇧Tab");
    }
}
