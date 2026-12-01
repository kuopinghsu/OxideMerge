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
    /// Bordered, for secondary dialog actions.
    Secondary,
    Toggle(bool),
    Segment(bool),
}

const ICON_SIZE: f32 = 16.0;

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

/// Accent outline around a widget that has keyboard focus (focus only moves with Tab).
pub fn focus_ring(ui: &Ui, resp: &Response, rect: Rect, radius: u8) {
    if resp.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(1.5),
            radius as f32 + 1.5,
            Stroke::new(2.0_f32, pal(ui).accent),
            StrokeKind::Outside,
        );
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
    let drawn_disabled = !enabled || (!ui_enabled && look == Look::Primary);
    let mut painter = ui.painter().clone();
    if !ui_enabled && look == Look::Primary {
        // `multiply_opacity` takes no factor above 1, so the opacity is set instead.
        let undone = painter.opacity() / ui.visuals().disabled_alpha().max(0.01);
        painter.set_opacity(undone.min(1.0));
    }
    let fg = match look {
        // On the gray of a disabled call to action, dimmed text that can still be read.
        Look::Primary if drawn_disabled => p.text_dim,
        _ if drawn_disabled => p.text_disabled,
        Look::Primary => p.on_accent,
        Look::Toggle(true) => p.accent,
        _ => p.text,
    };
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, fg);
    let text_w = if text.is_empty() {
        0.0
    } else {
        galley.size().x
    };
    let icon_w = match (icon.is_some(), text.is_empty()) {
        (false, _) => 0.0,
        (true, true) => ICON_SIZE,
        (true, false) => ICON_SIZE + 6.0,
    };
    let size = Vec2::new(
        (icon_w + text_w + 20.0).max(min.x),
        min.y.max(galley.size().y + 8.0),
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
        let (fill, stroke) = match look {
            Look::Primary => (
                // Gray rather than a faded accent, which left pale text on pale blue.
                if drawn_disabled {
                    p.control_active
                } else if pressed {
                    p.accent_pressed
                } else if hovered {
                    p.accent_hover
                } else {
                    p.accent
                },
                Stroke::NONE,
            ),
            Look::Secondary => (
                if pressed {
                    p.control_active
                } else if hovered {
                    p.control_hover
                } else {
                    p.surface
                },
                Stroke::new(1.0_f32, p.border_strong),
            ),
            Look::Toggle(true) => (
                p.accent_soft.lerp_to_gamma(
                    p.accent,
                    match (pressed, hovered) {
                        (true, _) => 0.3,
                        (_, true) => 0.15,
                        _ => 0.0,
                    },
                ),
                Stroke::NONE,
            ),
            Look::Segment(true) => (
                if ui.visuals().dark_mode {
                    p.control_active
                } else {
                    p.surface
                },
                Stroke::new(1.0_f32, p.border),
            ),
            _ if pressed => (p.control_active, Stroke::NONE),
            _ if hovered => (p.control_hover, Stroke::NONE),
            _ => (Color32::TRANSPARENT, Stroke::NONE),
        };
        painter.rect(
            rect,
            CornerRadius::same(theme::radius::MD),
            fill,
            stroke,
            StrokeKind::Inside,
        );
        let left = rect.center().x - (icon_w + text_w) / 2.0;
        if let Some(icon) = icon {
            let r = Rect::from_center_size(
                egui::pos2(left + ICON_SIZE / 2.0, rect.center().y),
                Vec2::splat(ICON_SIZE),
            );
            icons::paint(&painter, r, icon, fg);
        }
        if !text.is_empty() {
            let pos = egui::pos2(left + icon_w, rect.center().y - galley.size().y / 2.0);
            painter.galley(pos, galley, fg);
        }
        focus_ring(ui, &resp, rect, theme::radius::MD);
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

/// Runs `add` with checkboxes and radio buttons outlined by [`mark_outline`], darker on hover.
/// The style is changed and put back around `add`, rather than in a child `Ui`, which would lay
/// out differently in a grid's cell.
pub fn with_marks<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal(ui);
    let before = (
        ui.visuals().widgets.inactive.bg_stroke,
        ui.visuals().widgets.hovered.bg_stroke,
    );
    let w = &mut ui.visuals_mut().widgets;
    w.inactive.bg_stroke = Stroke::new(1.0_f32, mark_outline(&p));
    w.hovered.bg_stroke = Stroke::new(1.0_f32, p.text_dim);
    let out = add(ui);
    let w = &mut ui.visuals_mut().widgets;
    (w.inactive.bg_stroke, w.hovered.bg_stroke) = before;
    out
}

/// [`Ui::checkbox`] with a visible outline (see [`with_marks`]).
pub fn checkbox(ui: &mut Ui, checked: &mut bool, text: impl Into<egui::WidgetText>) -> Response {
    with_marks(ui, |ui| ui.checkbox(checked, text))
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
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(ICON_SIZE), Sense::hover());
    icons::paint(ui.painter(), rect, icon, color);
    resp
}

/// Icon at caption size in the flow of a layout, such as a sort or priority mark.
pub fn small_icon(ui: &mut Ui, icon: Icon, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
    icons::paint(ui.painter(), rect, icon, color);
    resp
}

/// Frameless icon button the size of a row's text, such as a tree disclosure; `label` names it
/// for assistive technologies.
pub fn mini_icon_button(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    let p = pal(ui);
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered();
        if hovered {
            ui.painter()
                .rect_filled(rect, theme::radius::XS, p.control_hover);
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

pub fn icon_button_enabled(ui: &mut Ui, enabled: bool, icon: Icon, tip: &str) -> Response {
    paint_button(
        ui,
        Some(icon),
        "",
        tip,
        FontId::proportional(theme::size::control()),
        Vec2::new(30.0, 28.0),
        Look::Ghost,
        enabled,
    )
    .on_hover_text(tip)
    .on_disabled_hover_text(tip)
}

/// [`icon_button`] whose tooltip adds `hint`, dimmed, below `tip`; it is named by `tip` alone.
pub fn icon_button_hint(ui: &mut Ui, icon: Icon, tip: &str, hint: &str) -> Response {
    paint_button(
        ui,
        Some(icon),
        "",
        tip,
        FontId::proportional(theme::size::control()),
        Vec2::new(30.0, 28.0),
        Look::Ghost,
        true,
    )
    .on_hover_ui(|ui| {
        ui.set_max_width(340.0);
        ui.label(tip);
        ui.weak(hint);
    })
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
        Vec2::new(0.0, 28.0),
        Look::Ghost,
        true,
    )
}

/// Frameless button with an icon before its label.
pub fn ghost_icon_button(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    paint_button(
        ui,
        Some(icon),
        label,
        label,
        FontId::proportional(theme::size::control()),
        Vec2::new(0.0, 28.0),
        Look::Ghost,
        true,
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

/// [`secondary_button`] at the height of a bar's other controls ([`toggle_button`], a text
/// field), for a row of them rather than a dialog's footer.
pub fn bar_secondary_button(ui: &mut Ui, label: &str) -> Response {
    paint_button(
        ui,
        None,
        label,
        label,
        FontId::proportional(theme::size::control()),
        Vec2::new(0.0, 28.0),
        Look::Secondary,
        true,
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
    let r = paint_button(
        ui,
        icon,
        label,
        name,
        FontId::proportional(theme::size::control()),
        Vec2::new(30.0, 28.0),
        Look::Toggle(*on),
        true,
    )
    .on_hover_text(tip);
    if r.clicked() {
        *on = !*on;
    }
    r
}

/// The height of a [`segmented`] control, which fields beside one take too so their edges line up.
pub fn segmented_height() -> f32 {
    28.0 + crate::ui::theme::grow()
}

/// Pill-shaped group of mutually exclusive options.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let options: Vec<(T, &str, Option<&str>)> =
        options.iter().map(|&(v, label)| (v, label, None)).collect();
    segmented_tips(ui, value, &options)
}

/// [`segmented`] with a tooltip for each choice that has one.
pub fn segmented_tips<T: PartialEq + Copy>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, &str, Option<&str>)],
) -> bool {
    let p = pal(ui);
    let mut changed = false;
    egui::Frame::new()
        .fill(p.control)
        .corner_radius(theme::radius::LG)
        .inner_margin(Margin::same(theme::space::XXS))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (v, label, tip) in options {
                    let sel = *value == *v;
                    let mut r = paint_button(
                        ui,
                        None,
                        label,
                        label,
                        FontId::proportional(theme::size::dense()),
                        Vec2::new(0.0, segmented_height() - 2.0 * f32::from(theme::space::XXS)),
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

/// The Compact rows / Aligned rows choice of the comparison toolbars, as icons named in their
/// tooltips; true when it changed.
pub fn layout_choice(ui: &mut Ui, layout: &mut crate::config::TextLayout) -> bool {
    use crate::config::TextLayout;
    use crate::i18n::tr;
    let p = pal(ui);
    let mut changed = false;
    let pad = f32::from(theme::space::XXS);
    let n = TextLayout::ALL.len() as f32;
    let size = Vec2::new(
        n * (ICON_SIZE + 20.0) + (n - 1.0) * 2.0 + 2.0 * pad,
        24.0 + 2.0 * pad,
    );
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, theme::radius::LG, p.control);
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
                Vec2::new(0.0, 24.0),
                Look::Segment(sel),
                enabled,
            )
            .on_hover_ui(|ui| {
                ui.set_max_width(340.0);
                ui.label(name);
                ui.weak(tr("view.layout_help"));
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

/// A button drawn like a search field, for opening a search such as the command palette:
/// an icon, `hint`, and the shortcut `keys` at the right end. Named `label` for accessibility.
pub fn search_button(ui: &mut Ui, width: f32, hint: &str, keys: &str, label: &str) -> Response {
    let p = pal(ui);
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(width, 26.0 + theme::grow()), Sense::click());
    let hovered = resp.hovered();
    let painter = ui.painter();
    painter.rect(
        rect,
        theme::radius::MD,
        if resp.is_pointer_button_down_on() {
            p.control_active
        } else if hovered {
            p.control_hover
        } else {
            p.control
        },
        Stroke::new(1.0_f32, if hovered { p.border_strong } else { p.border }),
        egui::StrokeKind::Inside,
    );
    let icon = Rect::from_center_size(
        egui::pos2(rect.left() + 16.0, rect.center().y),
        Vec2::splat(13.0),
    );
    icons::paint(painter, icon, Icon::Search, p.text_dim);
    painter.text(
        egui::pos2(rect.left() + 30.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        hint,
        FontId::proportional(theme::size::small()),
        p.text_dim,
    );
    if !keys.is_empty() {
        let galley = painter.layout_no_wrap(
            key_text(keys),
            FontId::proportional(theme::size::caption()),
            p.text_dim,
        );
        let key = Rect::from_min_size(
            egui::pos2(rect.right() - galley.size().x - 16.0, rect.center().y - 9.0),
            Vec2::new(galley.size().x + 10.0, 18.0),
        );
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
    focus_ring(ui, &resp, rect, theme::radius::MD);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Full-width toolbar strip with a bottom border. Controls that do not fit continue on another
/// row, whole.
pub fn toolbar<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal(ui);
    let r = egui::Frame::new()
        .fill(p.surface_alt)
        .inner_margin(Margin::symmetric(theme::space::MD, theme::space::XS))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.data_mut(|d| d.insert_temp(ui.scope_id().with("tool_groups"), 0usize));
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                ui.spacing_mut().item_spacing.x = 2.0;
                add(ui)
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

/// Lays out `add` from the right end of a toolbar row; on a row of its own when less than
/// `width` is left on this one.
pub fn toolbar_end<R>(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    if ui.max_rect().right() - ui.cursor().min.x < width {
        ui.end_row();
    }
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add)
        .inner
}

/// Related toolbar buttons in a rounded outline, after an optional caption; only inside
/// [`toolbar`].
pub fn tool_group<R>(ui: &mut Ui, caption: Option<&str>, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal(ui);
    // A group starts a new toolbar row when it did not fit on this one last time. Groups are
    // told apart by their order in the toolbar, which counts them afresh each frame.
    let order = ui.data_mut(|d| {
        let id = ui.scope_id().with("tool_groups");
        debug_assert!(
            d.get_temp::<usize>(id).is_some(),
            "tool_group outside a toolbar"
        );
        let n = d.get_temp_mut_or_default::<usize>(id);
        *n += 1;
        *n
    });
    let width_id = ui.scope_id().with(("tool_group", order));
    let width: f32 = ui.data(|d| d.get_temp(width_id)).unwrap_or(0.0);
    if ui.max_rect().right() - ui.cursor().min.x < width
        && ui.cursor().min.x > ui.max_rect().min.x + 1.0
    {
        ui.end_row();
    }
    let start = ui.cursor().min.x;
    ui.add_space(4.0);
    if let Some(caption) = caption {
        ui.label(
            egui::RichText::new(caption)
                .size(theme::size::caption())
                .color(p.text_dim),
        );
    }
    let r = egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(theme::radius::MD)
        .inner_margin(Margin::symmetric(theme::space::XXS, 0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                add(ui)
            })
            .inner
        });
    ui.add_space(4.0);
    let used = r.response.rect.right() + 4.0 - start;
    if (used - width).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(width_id, used));
        ui.ctx().request_repaint();
    }
    r.inner
}

pub fn toolbar_sep(ui: &mut Ui) {
    let p = pal(ui);
    let (r, _) = ui.allocate_exact_size(Vec2::new(13.0, 20.0), Sense::hover());
    ui.painter().vline(
        r.center().x,
        r.y_range(),
        Stroke::new(1.0_f32, p.border_strong),
    );
}

/// Small rounded label.
pub fn chip(ui: &mut Ui, text: &str, fg: Color32, bg: Color32) -> Response {
    egui::Frame::new()
        .fill(bg)
        .corner_radius(theme::radius::LG)
        .inner_margin(Margin::symmetric(theme::space::MD, 1))
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(text)
                        .color(fg)
                        .font(theme::semibold(theme::size::small())),
                )
                .selectable(false),
            );
        })
        .response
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
    let p = pal(ui);
    let caption = if show_label {
        format!("{label}  ")
    } else {
        String::new()
    };
    let label_g = ui.painter().layout_no_wrap(
        caption,
        FontId::proportional(theme::size::small()),
        p.text_dim,
    );
    let value_g = ui.painter().layout_no_wrap(
        value.to_string(),
        theme::semibold(theme::size::small()),
        p.text,
    );
    let w = 8.0 + 14.0 + 5.0 + label_g.size().x + value_g.size().x.min(260.0) + 4.0 + 10.0 + 8.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 24.0 + theme::grow()), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, format!("{label} {value}")));
    if ui.is_rect_visible(rect) {
        let fill = if resp.is_pointer_button_down_on() {
            p.control_active
        } else if resp.hovered() || resp.has_focus() {
            p.control_hover
        } else {
            p.control
        };
        let painter = ui.painter();
        painter.rect_filled(rect, theme::radius::XL, fill);
        let mut x = rect.left() + 8.0;
        let icon_rect =
            Rect::from_min_size(egui::pos2(x, rect.center().y - 7.0), Vec2::splat(14.0));
        icons::paint(painter, icon_rect, icon, p.text_dim);
        x += 14.0 + 5.0;
        let y = rect.center().y;
        let label_w = label_g.size().x;
        painter.galley(
            egui::pos2(x, y - label_g.size().y / 2.0),
            label_g,
            p.text_dim,
        );
        x += label_w;
        let value_rect = Rect::from_min_max(
            egui::pos2(x, rect.top()),
            egui::pos2(rect.right() - 22.0, rect.bottom()),
        );
        painter.with_clip_rect(value_rect).galley(
            egui::pos2(x, y - value_g.size().y / 2.0),
            value_g,
            p.text,
        );
        let chevron = Rect::from_center_size(egui::pos2(rect.right() - 14.0, y), Vec2::splat(12.0));
        icons::paint(painter, chevron, Icon::Next, p.text_dim);
        focus_ring(ui, &resp, rect, theme::radius::XL);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Single-line text field with a search icon in front and a clear button once it has text.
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
    let margin = Margin {
        left: 28,
        right: 26,
        top: 5,
        bottom: 5,
    };
    let mut resp = ui.add(
        egui::TextEdit::singleline(text)
            .hint_text(hint)
            .desired_width(width)
            .margin(margin)
            .min_size(Vec2::new(0.0, height.unwrap_or(0.0)))
            .align(egui::Align2::LEFT_CENTER),
    );
    // The response covers the whole field, margin included: the icon goes in the left margin and
    // the clear button in the right one.
    let r = resp.rect;
    let icon_rect =
        Rect::from_center_size(egui::pos2(r.left() + 15.0, r.center().y), Vec2::splat(14.0));
    icons::paint(ui.painter(), icon_rect, Icon::Search, p.text_dim);
    if !text.is_empty() {
        let clear_rect = Rect::from_center_size(
            egui::pos2(r.right() - 14.0, r.center().y),
            Vec2::splat(18.0),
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
    /// The side last clicked: underlined in its color, its name in bold.
    pub active: bool,
    pub name: &'a str,
    /// The folder shown dimmed beside the name; empty for none.
    pub dir: &'a str,
    /// Changed and not saved: a dot after the name.
    pub modified: bool,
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
                side_chip(ui, h.side, h.panes);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    controls(ui);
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
                        if h.modified {
                            let font = FontId::proportional(theme::size::caption());
                            job.append("  ●", 0.0, format(font, p.warning));
                        }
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
    let c = side_color(ui, side, panes);
    chip(
        ui,
        crate::core::report::side_name(side, panes),
        c,
        tint(ui, c),
    )
}

/// Rounded, bordered container for grouped content.
pub fn card(ui: &Ui) -> egui::Frame {
    let p = pal(ui);
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(theme::radius::XL)
        .inner_margin(Margin::same(theme::space::XL))
}

/// Side drawer on the right of `ui`, for panels that work beside the main view (review,
/// verification, baselines). With more than one tab a segmented control picks one; `add`
/// draws the picked tab. The rest of `ui` stays for the main view.
pub fn drawer<T: PartialEq + Copy>(
    ui: &mut Ui,
    id: egui::Id,
    tab: &mut T,
    tabs: &[(T, &str)],
    add: impl FnOnce(&mut Ui, T),
) {
    let p = pal(ui);
    if !tabs.iter().any(|(t, _)| t == tab) {
        if let Some((t, _)) = tabs.first() {
            *tab = *t;
        }
    }
    egui::Panel::right(id)
        .resizable(true)
        .default_size(360.0)
        .size_range(280.0..=720.0)
        .frame(
            egui::Frame::new()
                .fill(p.surface)
                .stroke(Stroke::new(1.0_f32, p.border))
                .inner_margin(Margin::symmetric(theme::space::LG, theme::space::CONTROL)),
        )
        .show(ui, |ui| {
            match tabs {
                [] => return,
                [(_, title)] => {
                    ui.label(
                        egui::RichText::new(*title).font(theme::semibold(theme::size::body())),
                    );
                }
                _ => {
                    segmented(ui, tab, tabs);
                }
            }
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .id_salt(id.with("scroll"))
                .auto_shrink([false, false])
                .show(ui, |ui| add(ui, *tab));
        });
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
        painter.rect_filled(
            thumb,
            w / 2.0,
            if active { p.text_dim } else { p.border_strong },
        );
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
    painter.rect_filled(
        thumb,
        hgt / 2.0,
        if active { p.text_dim } else { p.border_strong },
    );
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
        p.accent_soft
    } else if resp.is_pointer_button_down_on() {
        p.control_active
    } else if resp.hovered() {
        p.control_hover
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, theme::radius::MD, fill);
    let fg = if selected { p.accent } else { p.text };
    icons::paint(
        ui.painter(),
        Rect::from_center_size(
            egui::pos2(rect.left() + 20.0, rect.center().y),
            Vec2::splat(ICON_SIZE),
        ),
        icon,
        fg,
    );
    let font = if selected {
        theme::semibold(theme::size::control())
    } else {
        FontId::proportional(theme::size::control())
    };
    ui.painter().text(
        egui::pos2(rect.left() + 38.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        fg,
    );
    focus_ring(ui, &resp, rect, theme::radius::MD);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The frame of every dialog: the same margin, corners, border and shadow as a window, so
/// modal dialogs and floating windows look alike (egui gives a modal the tighter frame of a
/// popup menu).
pub fn dialog_frame(ctx: &egui::Context) -> egui::Frame {
    egui::Frame::window(&ctx.global_style())
}

/// A modal dialog in [`dialog_frame`].
pub fn modal(ctx: &egui::Context, id: egui::Id) -> egui::Modal {
    egui::Modal::new(id).frame(dialog_frame(ctx))
}

/// A floating, non-modal dialog in [`dialog_frame`], without egui's own title bar: its content
/// starts with a [`dialog_title`] like a modal dialog's, and closes the window itself.
pub fn dialog_window<'a>(ctx: &egui::Context, title: &'a str) -> egui::Window<'a> {
    egui::Window::new(title)
        .title_bar(false)
        .collapsible(false)
        .frame(dialog_frame(ctx))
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
    let row = ui.horizontal(|ui| {
        ui.label(dialog_title_text(title));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            icon_button(
                ui,
                Icon::Close,
                &with_key(crate::i18n::tr("btn.cancel"), "Esc"),
            )
        })
        .inner
    });
    ui.add_space(6.0);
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
    ui.add_space(6.0);
}

/// Right-aligned dialog button row.
pub fn dialog_footer(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            add(ui);
        });
    });
}

/// Width of a slider's value box: three digits, so the labels after a column of sliders line
/// up whatever their values.
const SLIDER_VALUE_WIDTH: f32 = 40.0;

/// Adds `slider` with a value box of [`SLIDER_VALUE_WIDTH`].
pub fn slider(ui: &mut Ui, slider: egui::Slider) -> Response {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.x = SLIDER_VALUE_WIDTH;
        ui.add(slider)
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

/// Styles the contents of a menu: the shared width and row padding. Called first in every menu.
pub fn menu_setup(ui: &mut Ui) {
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
const PICK_GUTTER: f32 = 28.0;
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
    (longest + PICK_GUTTER + PICK_SWITCH).clamp(min, max)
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
            p.accent_soft
        } else if resp.is_pointer_button_down_on() {
            p.control_active
        } else if resp.hovered() || resp.has_focus() {
            p.control_hover
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, theme::radius::SM, fill);
        let mark = Rect::from_center_size(
            egui::pos2(rect.left() + 14.0, rect.center().y),
            Vec2::splat(14.0),
        );
        if on {
            icons::paint(ui.painter(), mark, Icon::Check, p.accent);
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
        (rect.width() - PICK_GUTTER - right).max(24.0),
        font,
    );
    ui.painter().galley(
        egui::pos2(
            rect.left() + PICK_GUTTER,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        color,
    );
}

/// One choice of a pick list: tinted and checked when it is the one chosen (`on`), with
/// `icon` in the check mark's place otherwise. `mono` shows a pattern or a path as typed.
pub fn pick_row(ui: &mut Ui, on: bool, icon: Option<Icon>, label: &str, mono: bool) -> Response {
    let p = pal(ui);
    let info = |enabled| WidgetInfo::selected(Role::CheckBox, enabled, on, label);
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
/// its right.
pub fn pick_switch(ui: &mut Ui, on: bool, icon: Icon, label: &str) -> Response {
    let p = pal(ui);
    // Its state is the switch's, not a check mark at its left.
    let info = |enabled| WidgetInfo::selected(Role::CheckBox, enabled, on, label);
    let (rect, resp) = pick_row_base(ui, false, Some(icon), info);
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
        let fill = if on { p.accent } else { p.border_strong };
        ui.painter().rect_filled(track, 7, fill);
        let x = if on {
            track.right() - 7.0
        } else {
            track.left() + 7.0
        };
        ui.painter()
            .circle_filled(egui::pos2(x, track.center().y), 5.0, p.on_accent);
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
