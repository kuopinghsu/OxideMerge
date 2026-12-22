//! Help & Shortcuts dialog, opened with F1, `?`, the Help menu, or the help button in the header.

use crate::i18n::{tr, trf};
use crate::ui::commands::{EXIT_KEY, REPLACE_KEY};
use crate::ui::{about, theme, widgets};
use egui::{FontId, Key, Margin, Modifiers, RichText, Vec2};
use std::path::Path;

/// Inputs that do the same thing, and the language key of what they do.
type Shortcut = (&'static [&'static str], &'static str);
/// Language key of a heading, and its rows.
type Section = (&'static str, &'static [Shortcut]);

const MAC: bool = cfg!(target_os = "macos");
/// The word keys of the text cursor: Option on macOS (written Alt, as elsewhere here), Ctrl
/// on other systems.
const WORD_MOVE: &str = if MAC { "Alt+← →" } else { "Ctrl+← →" };
const WORD_DELETE: &str = if MAC {
    "Alt+Backspace Delete"
} else {
    "Ctrl+Backspace Delete"
};

const KEYBOARD: &[Section] = &[
    (
        "help.general",
        &[
            (&["F1", "?"], "help.toggle"),
            (&["Ctrl+K", "Ctrl+Shift+P"], "palette.title"),
            (&["Ctrl+N"], "menu.new"),
            (&["Ctrl+O"], "help.open"),
            (&["Ctrl+S"], "menu.save"),
            (&["Ctrl+Shift+S"], "btn.save_all"),
            (&["Ctrl+Shift+E"], "menu.export_html"),
            (&["Ctrl+W", "Ctrl+F4", "Esc"], "help.close_tab"),
            (&["Control+Tab", "Control+Shift+Tab"], "help.next_prev_tab"),
            (&["Ctrl+Shift+A"], "cmd.switch_tabs"),
            (&["Alt+F"], "cmd.focus_diff"),
            (&["F5"], "cmd.refresh"),
            (&["Ctrl++", "Ctrl+−"], "help.zoom"),
            (&["Ctrl+0"], "cmd.zoom_reset"),
            (&["Esc"], "help.close_dialog"),
            (&[EXIT_KEY], "menu.exit"),
        ],
    ),
    (
        "help.differences",
        &[
            (&["Alt+↓", "Alt+↑"], "help.next_prev_diff"),
            (&["Alt+Home", "Alt+End"], "help.first_last_diff"),
            (&["Alt+PgDn", "Alt+PgUp"], "help.next_prev_conflict"),
            (&["Alt+→", "Alt+←"], "help.copy_right_left"),
            (&["Ctrl+Alt+→", "Ctrl+Alt+←"], "help.copy_all_right_left"),
            (&["Ctrl+Z"], "cmd.undo"),
            (&["Ctrl+Y", "Ctrl+Shift+Z"], "cmd.redo"),
        ],
    ),
    (
        "help.text_compare",
        &[
            (&["↑ ↓", "PgUp PgDn"], "help.move_line"),
            (&["Ctrl+Home", "Ctrl+End"], "help.first_last_line"),
            (&["← →"], "help.switch_pane"),
            (&["Shift+↑ ↓", "Shift+PgUp PgDn"], "help.select_lines"),
            (&[WORD_MOVE], "help.move_word"),
            (&[WORD_DELETE], "help.delete_word"),
            (&["Ctrl+C"], "help.copy_lines"),
            (&["Ctrl+V"], "help.paste"),
            (&["F2", "Enter"], "cmd.edit_line"),
            (&["Ctrl+F2"], "cmd.toggle_bookmark"),
            (&["F4", "Shift+F4"], "help.next_prev_bookmark"),
            (&["Alt+S"], "help.sync_point"),
            (
                &["Ctrl+]", "Ctrl+[", "Tab", "Shift+Tab"],
                "help.indent_outdent",
            ),
            (&["Ctrl+D"], "help.duplicate_lines"),
            (&["Alt+Shift+↑", "Alt+Shift+↓"], "help.move_lines"),
            (&["Ctrl+Alt+↑", "Ctrl+Alt+↓"], "help.add_caret_line"),
            (&["Ctrl+F"], "cmd.find"),
            (&[REPLACE_KEY], "cmd.replace"),
            (&["F3", "Shift+F3"], "help.find_next_prev"),
            (&["Ctrl+G"], "dlg.goto"),
            (&["Alt+C"], "cmd.collapse_unchanged"),
            (&["Alt+Z"], "cmd.word_wrap"),
            (&["Esc"], "help.close_find"),
        ],
    ),
    (
        "help.folder_compare",
        &[
            (&["↑ ↓", "PgUp PgDn", "Home End"], "help.move_selection"),
            (&["Shift+↑ ↓"], "help.extend_selection"),
            (&["Ctrl+A"], "help.select_all"),
            (&["Enter"], "help.open_item"),
            (&["Space"], "help.quick_preview"),
            (&["→", "←"], "help.expand_collapse"),
            (&["Alt+→", "Alt+←"], "help.copy_selection"),
            (&["Alt+P"], "view.folder_file_pane"),
        ],
    ),
    (
        "help.binary_compare",
        &[
            (&["← → ↑ ↓", "PgUp PgDn", "Home End"], "help.move_cursor"),
            (&["Ctrl+Home", "Ctrl+End"], "help.move_cursor"),
            (&["0–9 A–F"], "help.type_bytes"),
            (&["Insert"], "tip.insert_mode"),
            (&["Delete", "Backspace"], "help.delete_byte"),
            (&["Ctrl+F"], "cmd.find"),
            (&["F3", "Shift+F3"], "help.find_next_prev"),
            (&["Ctrl+G"], "cmd.goto_offset"),
        ],
    ),
];

/// Gestures are language keys; a `Ctrl+` or `Shift+` prefix is kept as is.
const MOUSE: &[Section] = &[
    (
        "help.window",
        &[
            (&["gesture.drop"], "help.drop"),
            (&["gesture.middle_click"], "help.close_tab"),
            (&["gesture.right_click"], "help.tab_menu"),
        ],
    ),
    (
        "help.text_compare",
        &[
            (&["gesture.click"], "help.select_line"),
            (
                &["gesture.drag", "Shift+gesture.click"],
                "help.select_lines",
            ),
            (&["gesture.double_click"], "cmd.edit_line"),
            (&["Ctrl+gesture.click"], "help.add_caret"),
            (&["gesture.right_click"], "help.line_menu"),
            (&["gesture.click"], "help.expand_fold"),
            (&["gesture.wheel"], "help.scroll"),
            (&["gesture.click", "gesture.drag"], "help.location_pane"),
        ],
    ),
    (
        "help.folder_compare",
        &[
            (&["gesture.click"], "help.select_item"),
            (&["Ctrl+gesture.click"], "help.toggle_selection"),
            (&["Shift+gesture.click"], "help.select_range"),
            (&["gesture.double_click"], "help.open_item"),
            (&["gesture.right_click"], "help.item_menu"),
            (&["gesture.click"], "help.sort"),
        ],
    ),
    (
        "help.image_compare",
        &[
            (&["gesture.wheel", "gesture.pinch"], "help.zoom_pointer"),
            (&["gesture.drag", "gesture.two_finger"], "help.pan"),
            (&["gesture.click"], "help.select_region"),
            (&["gesture.drag"], "help.swipe"),
        ],
    ),
    (
        "help.binary_compare",
        &[
            (&["gesture.click"], "help.select_byte"),
            (&["gesture.wheel"], "help.scroll"),
            (&["gesture.click", "gesture.drag"], "help.location_pane"),
        ],
    ),
];

const KEYS: f32 = 196.0;
const ACTION: f32 = 196.0;
const GAP: f32 = theme::space::LG as f32;
/// Room kept between the dialog and the top and bottom of the window.
const SCREEN_MARGIN: f32 = 24.0;
/// Same padding as [`widgets::dialog_card`], so the panel width matches the card it is drawn in.
const PANEL_MARGIN: i8 = theme::space::LG;
/// Outer width of one panel, including its margin and outline.
const PANEL: f32 = KEYS + GAP + ACTION + 2.0 * PANEL_MARGIN as f32 + 2.0;

/// The kind of view the help was opened from; "This view" shows only what applies to it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HelpFocus {
    Text,
    Folder,
    Binary,
    Image,
    /// Formatted web compare: difference navigation, not the text editor.
    Web,
    /// All-differences list: stepping, copying and find, not line editing.
    Diffs,
}

impl HelpFocus {
    /// Whether the section with this heading key applies to the view.
    fn includes_heading(self, heading: &str) -> bool {
        match self {
            HelpFocus::Text => matches!(
                heading,
                "help.general" | "help.window" | "help.differences" | "help.text_compare"
            ),
            HelpFocus::Folder => matches!(
                heading,
                "help.general" | "help.window" | "help.differences" | "help.folder_compare"
            ),
            HelpFocus::Binary => matches!(
                heading,
                "help.general" | "help.window" | "help.differences" | "help.binary_compare"
            ),
            HelpFocus::Image => matches!(
                heading,
                "help.general" | "help.window" | "help.differences" | "help.image_compare"
            ),
            HelpFocus::Web => {
                matches!(heading, "help.general" | "help.window" | "help.differences")
            }
            HelpFocus::Diffs => matches!(
                heading,
                "help.general" | "help.window" | "help.differences" | "help.text_compare"
            ),
        }
    }

    /// Whether this row's action is available in the view. Whole sections are already filtered
    /// by [`Self::includes_heading`]; this drops shortcuts a shared section still lists.
    fn includes_action(self, heading: &str, action: &str) -> bool {
        if heading == "help.differences" {
            return match self {
                HelpFocus::Text => true,
                HelpFocus::Folder => matches!(
                    action,
                    "help.next_prev_diff"
                        | "help.first_last_diff"
                        | "help.next_prev_conflict"
                        | "help.copy_right_left"
                ),
                HelpFocus::Binary => matches!(
                    action,
                    "help.next_prev_diff"
                        | "help.first_last_diff"
                        | "help.copy_right_left"
                        | "help.copy_all_right_left"
                        | "cmd.undo"
                        | "cmd.redo"
                ),
                HelpFocus::Image => matches!(
                    action,
                    "help.next_prev_diff"
                        | "help.first_last_diff"
                        | "help.copy_right_left"
                        | "cmd.undo"
                ),
                HelpFocus::Web => {
                    matches!(action, "help.next_prev_diff" | "help.first_last_diff")
                }
                HelpFocus::Diffs => matches!(
                    action,
                    "help.next_prev_diff"
                        | "help.first_last_diff"
                        | "help.copy_right_left"
                        | "cmd.undo"
                ),
            };
        }
        if heading == "help.text_compare" && self == HelpFocus::Diffs {
            return matches!(action, "cmd.find" | "help.find_next_prev");
        }
        true
    }
}

/// What the dialog remembers while it is open.
#[derive(Clone, Default)]
struct HelpState {
    search: String,
    /// `None` until chosen: then "This view" when the dialog was opened from a view.
    this_view: Option<bool>,
}

/// Sections and rows to show: those of the focus, and of those the rows that match `query`
/// (in the action, the heading or the inputs).
fn visible(
    sections: &'static [Section],
    mouse: bool,
    focus: Option<HelpFocus>,
    query: &str,
) -> Vec<(&'static str, Vec<&'static Shortcut>)> {
    let query = query.trim().to_lowercase();
    sections
        .iter()
        .filter(|(heading, _)| focus.is_none_or(|f| f.includes_heading(heading)))
        .filter_map(|(heading, rows)| {
            let heading_hit = !query.is_empty() && tr(heading).to_lowercase().contains(&query);
            let rows: Vec<&'static Shortcut> = rows
                .iter()
                .filter(|(inputs, action)| {
                    focus.is_none_or(|f| f.includes_action(heading, action))
                        && (query.is_empty()
                            || heading_hit
                            || tr(action).to_lowercase().contains(&query)
                            || input_text(inputs, mouse).to_lowercase().contains(&query))
                })
                .collect();
            (!rows.is_empty()).then_some((*heading, rows))
        })
        .collect()
}

/// Draws the dialog with the settings file at the bottom. Returns true once it should close.
/// `focus` is the kind of view it was opened from, if any.
pub fn show(ctx: &egui::Context, settings: Option<&Path>, focus: Option<HelpFocus>) -> bool {
    let state_id = egui::Id::NULL.with("help_dialog_state");
    let mut state: HelpState = ctx.data_mut(|d| d.get_temp(state_id)).unwrap_or_default();
    let mut close = !crate::ui::widgets::typing(ctx)
        && ctx.input_mut(|i| {
            i.consume_key(Modifiers::NONE, Key::F1)
                || i.consume_key(Modifiers::NONE, Key::Questionmark)
        });
    let screen = ctx.content_rect();
    let side_by_side = screen.width() >= 2.0 * PANEL + GAP + 120.0;
    // Width follows the lists as they were at the start of the frame (the title is laid out
    // before the search field can change them). A search that drops a column repaints once.
    let preview_view = state.this_view.unwrap_or(focus.is_some());
    let preview_scope = focus.filter(|_| preview_view);
    let preview_keyboard = visible(KEYBOARD, false, preview_scope, &state.search);
    let preview_mouse = visible(MOUSE, true, preview_scope, &state.search);
    let paired = side_by_side && !preview_keyboard.is_empty() && !preview_mouse.is_empty();
    let content = if paired { 2.0 * PANEL + GAP } else { PANEL };
    // The list gets the height the window has left once the rest of the dialog (its title,
    // search row, settings line, buttons and margins) and a margin above and below are taken
    // off. The rest is measured as it was last frame, as it grows with the interface font: a
    // fixed allowance left the title and the Close button off the window.
    let chrome_id = state_id.with("chrome");
    let chrome = ctx
        .data(|d| d.get_temp::<f32>(chrome_id))
        .unwrap_or(260.0 * theme::ui_scale());
    let max_height = (screen.height() - 2.0 * SCREEN_MARGIN - chrome).max(160.0);
    let mut list_height = max_height;
    let response = widgets::modal(ctx, egui::Id::unique("help_dialog")).show(ctx, |ui| {
        // The scroll bar takes room of its own beside the panels; the title bar, laid out
        // first, is only as wide as this, so the panels must not be any wider.
        let bar = ui.spacing().scroll.allocated_width();
        ui.set_width(content + bar);
        about::title_bar(ui, tr("help.title"), &mut close);
        let mut this_view = state.this_view.unwrap_or(focus.is_some());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            if focus.is_some()
                && widgets::segmented(
                    ui,
                    &mut this_view,
                    &[
                        (false, tr("help.context_all")),
                        (true, tr("help.context_current")),
                    ],
                )
            {
                state.this_view = Some(this_view);
            }
            widgets::search_edit_at(
                ui,
                &mut state.search,
                tr("help.search"),
                (ui.available_width() - 8.0).max(120.0),
                Some(widgets::segmented_height()),
            );
        });
        ui.add_space(widgets::SECTION_GAP);
        let scope = focus.filter(|_| this_view);
        let keyboard = visible(KEYBOARD, false, scope, &state.search);
        let mouse = visible(MOUSE, true, scope, &state.search);
        let paired_now = side_by_side && !keyboard.is_empty() && !mouse.is_empty();
        if paired_now != paired {
            ui.ctx().request_repaint();
        }
        egui::Frame::new().show(ui, |ui| {
            // A modal is laid out in the size it had the frame before, so without a
            // minimum it would grow a little each frame instead of opening at full size.
            list_height = egui::ScrollArea::vertical()
                .max_height(max_height)
                .min_scrolled_height(max_height)
                .show(ui, |ui| {
                    if keyboard.is_empty() && mouse.is_empty() {
                        ui.add_space(widgets::SECTION_GAP);
                        ui.label(
                            RichText::new(tr("palette.no_results"))
                                .color(widgets::pal(ui).text_dim),
                        );
                        return;
                    }
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::splat(GAP);
                        if side_by_side {
                            if !keyboard.is_empty() {
                                panel(ui, tr("help.keyboard"), &keyboard, false);
                            }
                            if !mouse.is_empty() {
                                panel(ui, tr("help.mouse"), &mouse, true);
                            }
                        } else {
                            ui.vertical(|ui| {
                                if !keyboard.is_empty() {
                                    panel(ui, tr("help.keyboard"), &keyboard, false);
                                }
                                if !mouse.is_empty() {
                                    panel(ui, tr("help.mouse"), &mouse, true);
                                }
                            });
                        }
                    });
                })
                .inner_rect
                .height();
            if let Some(path) = settings {
                ui.add_space(widgets::SECTION_GAP);
                ui.label(
                    RichText::new(trf(
                        "help.settings_file",
                        &[("path", path.display().to_string())],
                    ))
                    .size(theme::size::caption())
                    .color(widgets::pal(ui).text_dim),
                );
            }
        });
        widgets::dialog_footer(ui, |ui| {
            if widgets::secondary_button(ui, tr("btn.close")).clicked()
                || ui.input(|i| i.key_pressed(Key::Escape))
            {
                close = true;
            }
        });
    });
    let close = close || response.should_close();
    let measured = response.response.rect.height() - list_height;
    if (measured - chrome).abs() > 0.5 {
        ctx.data_mut(|d| d.insert_temp(chrome_id, measured));
        ctx.request_repaint();
    }
    ctx.data_mut(|d| {
        if close {
            d.remove::<HelpState>(state_id);
        } else {
            d.insert_temp(state_id, state);
        }
    });
    close
}

/// Outlined box with an upper-case `title` and one block per (already filtered) section.
fn panel(
    ui: &mut egui::Ui,
    title: &str,
    sections: &[(&'static str, Vec<&'static Shortcut>)],
    mouse: bool,
) {
    let p = widgets::pal(ui);
    widgets::dialog_card(ui).show(ui, |ui| {
        ui.vertical(|ui| {
            ui.set_width(KEYS + GAP + ACTION);
            ui.spacing_mut().item_spacing = Vec2::new(GAP, theme::space::SM as f32);
            ui.spacing_mut().interact_size.y = 18.0 + crate::ui::theme::grow();
            ui.label(
                RichText::new(title.to_uppercase())
                    .font(theme::semibold(theme::size::small()))
                    .color(p.text_dim),
            );
            for (heading, rows) in sections {
                ui.add_space(widgets::SECTION_GAP);
                ui.label(
                    RichText::new(tr(heading))
                        .font(theme::semibold(theme::size::dense()))
                        .color(p.text),
                );
                for (inputs, action) in rows.iter().copied() {
                    row(ui, &input_text(inputs, mouse), tr(action));
                }
            }
        });
    });
}

fn row(ui: &mut egui::Ui, inputs: &str, action: &str) {
    let text = widgets::pal(ui).text;
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(KEYS, 0.0),
            egui::Layout::left_to_right(egui::Align::Min),
            |ui| {
                ui.set_width(KEYS);
                keycap(ui, inputs);
            },
        );
        ui.allocate_ui_with_layout(
            Vec2::new(ACTION, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(ACTION);
                ui.add_space(1.0);
                ui.add(
                    egui::Label::new(RichText::new(action).size(theme::size::dense()).color(text))
                        .wrap(),
                );
            },
        );
    });
}

/// Inputs joined with " / ", as this platform writes shortcuts.
fn input_text(inputs: &[&'static str], mouse: bool) -> String {
    inputs
        .iter()
        .map(|&input| match input.rfind('+') {
            Some(at) if mouse => {
                let (modifiers, gesture) = input.split_at(at + 1);
                widgets::key_text(&format!("{modifiers}{}", tr(gesture)))
            }
            _ if mouse => tr(input).to_string(),
            _ => widgets::key_text(input),
        })
        .collect::<Vec<_>>()
        .join(" / ")
}

/// Key cap in the accent color. Latin text uses the monospace font, which has no CJK glyphs,
/// so translated gestures in those scripts stay proportional. Text too long for the key column
/// wraps, between inputs where it can, instead of widening the panel.
fn keycap(ui: &mut egui::Ui, text: &str) {
    let latin = text.chars().all(|c| (c as u32) < 0x2E80);
    let font = if latin {
        FontId::monospace(theme::size::caption())
    } else {
        FontId::proportional(theme::size::small())
    };
    let p = widgets::pal(ui);
    egui::Frame::new()
        .fill(p.control)
        .corner_radius(theme::radius::XS)
        .inner_margin(Margin::symmetric(theme::space::SM, theme::space::XXS))
        .show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(text).font(font).color(p.accent)).wrap())
        });
}

/// The keys of the *Help & Shortcuts* window, one by one: `Ctrl+← →` is Ctrl+← and Ctrl+→.
#[cfg(test)]
pub(crate) fn keys() -> Vec<String> {
    let mut out = Vec::new();
    for inputs in KEYBOARD.iter().flat_map(|(_, rows)| *rows).map(|(i, _)| i) {
        for written in *inputs {
            let mut held = "";
            for (n, key) in written.split(' ').enumerate() {
                if n == 0 {
                    held = key.rfind('+').map_or("", |i| &key[..=i]);
                    out.push(key.to_string());
                } else {
                    out.push(format!("{held}{key}"));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No row is wider than its panel, with the shortcuts as every platform writes them: a
    /// wider one would widen the dialog past its title bar.
    #[test]
    fn rows_fit_their_panel_on_every_platform() {
        let ctx = egui::Context::default();
        crate::ui::fonts::setup(&ctx, "en");
        crate::ui::theme::apply(&ctx, false, Default::default());
        let windows = |inputs: &[&str]| -> String {
            inputs
                .iter()
                .map(|k| k.replace("Control+", "Ctrl+"))
                .collect::<Vec<_>>()
                .join(" / ")
        };
        let mut texts: Vec<(String, &str)> = Vec::new();
        for (_, rows) in KEYBOARD {
            for (inputs, action) in *rows {
                texts.push((windows(inputs), tr(action)));
                texts.push((input_text(inputs, false), tr(action)));
            }
        }
        for (_, rows) in MOUSE {
            for (inputs, action) in *rows {
                texts.push((input_text(inputs, true), tr(action)));
            }
        }
        let mut wide = Vec::new();
        for _ in 0..2 {
            wide.clear();
            ctx.run_ui(egui::RawInput::default(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    for (inputs, action) in &texts {
                        let r = ui.scope(|ui| row(ui, inputs, action)).response;
                        if r.rect.width() > KEYS + GAP + ACTION + 0.5 {
                            wide.push((inputs.clone(), r.rect.width()));
                        }
                    }
                });
            })
            .textures_delta
            .clear();
        }
        assert!(wide.is_empty(), "{wide:?}");
    }

    #[test]
    fn this_view_omits_shortcuts_the_view_cannot_run() {
        let actions = |focus, mouse| {
            visible(if mouse { MOUSE } else { KEYBOARD }, mouse, Some(focus), "")
                .into_iter()
                .flat_map(|(_, rows)| rows.into_iter().map(|(_, action)| *action))
                .collect::<Vec<_>>()
        };
        let image = actions(HelpFocus::Image, false);
        assert!(image.contains(&"help.next_prev_diff"));
        assert!(image.contains(&"cmd.undo"));
        assert!(!image.contains(&"help.next_prev_conflict"));
        assert!(!image.contains(&"cmd.redo"));
        assert!(!image.contains(&"help.type_bytes"));
        let web = actions(HelpFocus::Web, false);
        assert!(web.contains(&"help.next_prev_diff"));
        assert!(!web.contains(&"help.copy_right_left"));
        assert!(!web.contains(&"cmd.edit_line"));
        assert!(!web.iter().any(|a| a.starts_with("help.type")));
        let diffs = actions(HelpFocus::Diffs, false);
        assert!(diffs.contains(&"cmd.find"));
        assert!(!diffs.contains(&"cmd.edit_line"));
        assert!(!diffs.contains(&"cmd.redo"));
        let folder = actions(HelpFocus::Folder, false);
        assert!(folder.contains(&"help.next_prev_conflict"));
        assert!(!folder.contains(&"help.copy_all_right_left"));
        assert!(!folder.contains(&"cmd.undo"));
    }

    #[test]
    fn every_entry_is_translated() {
        let keys = KEYBOARD
            .iter()
            .chain(MOUSE)
            .flat_map(|(heading, rows)| {
                let gestures = MOUSE
                    .iter()
                    .flat_map(|(_, rows)| rows.iter().flat_map(|(inputs, _)| inputs.iter()))
                    .map(|g| g.rsplit('+').next().unwrap());
                std::iter::once(*heading)
                    .chain(rows.iter().map(|(_, action)| *action))
                    .chain(gestures)
            })
            .collect::<Vec<_>>();
        let en: serde_json::Value =
            serde_json::from_str(include_str!("../../lang/en.json")).unwrap();
        for k in keys.into_iter().chain([
            "help.title",
            "help.keyboard",
            "help.mouse",
            "help.settings_file",
            "help.context_all",
            "help.context_current",
            "cmd.switch_tabs",
            "cmd.focus_diff",
        ]) {
            assert!(en.get(k).is_some(), "missing translation key {k}");
        }
    }
}
