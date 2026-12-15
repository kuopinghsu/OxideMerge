//! Which colors of a theme are hard to read on the colors they are drawn on: text on its
//! backgrounds, and marks such as the status colors on theirs, by the WCAG contrast ratio.
use crate::ui::theme_file::{Section, DIFF_KEYS, SYNTAX_KEYS, UI_KEYS};
use egui::Color32;
use std::collections::HashMap;

/// Text reads well from this contrast on (WCAG AA for body text).
pub const TEXT: f32 = 4.5;
/// Marks, icons and the like are told apart from this contrast on (WCAG AA for graphics).
pub const MARK: f32 = 3.0;

/// A color of a theme, by its section and key.
pub type Slot = (Section, &'static str);

/// A color too close to one it is drawn on: the contrast it has with it, and the least it
/// should have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Issue {
    pub ratio: f32,
    pub min: f32,
    pub against: Slot,
}

/// What is drawn on what: each color, and the colors it is drawn on with the contrast it needs
/// on each. The text of a comparison is drawn on every line color. Code is held to the text's
/// contrast on the plain background, and to that of marks on the line colors, which are tinted
/// to show a change rather than to be read on: no ready-made theme reaches more there.
fn pairs() -> Vec<(Slot, Vec<(Slot, f32)>)> {
    use Section::{Diff, Syntax, Ui};
    let ui =
        |keys: &[&'static str], min: f32| keys.iter().map(|k| ((Ui, *k), min)).collect::<Vec<_>>();
    let lines = [
        "changed_line",
        "changed_line_current",
        "added_line",
        "added_line_current",
        "removed_line",
        "removed_line_current",
        "conflict_line",
        "conflict_line_current",
        "moved_line",
        "missing_line",
        "missing_line_current",
    ];
    // Inline highlights and find/selection fills the text also sits on.
    let text_fills = [
        "changed_text",
        "changed_text_current",
        "added_text",
        "removed_text",
        "search_match",
        "text_selection",
        "text_occurrence",
    ];
    let on_lines = |min: f32| {
        let mut v = vec![((Diff, "text_background"), TEXT)];
        v.extend(lines.iter().map(|k| ((Diff, *k), min)));
        v
    };
    // Body text needs AA on line fills; inline/search/selection tints are marks to show a
    // change, so text is held only to mark contrast there (as for syntax on those fills).
    let on_text_surfaces = |line_min: f32, fill_min: f32| {
        let mut v = on_lines(line_min);
        v.extend(text_fills.iter().map(|k| ((Diff, *k), fill_min)));
        v
    };
    let mut v = vec![
        (
            (Ui, "text"),
            ui(
                &[
                    "bar_background",
                    "background",
                    "frame_background",
                    "menu_background",
                    "view_background",
                    "view_background_alt",
                ],
                TEXT,
            ),
        ),
        (
            (Ui, "text_dim"),
            // Selected rows keep their secondary lines in this color.
            ui(
                &[
                    "background",
                    "frame_background",
                    "view_background",
                    "item_selected",
                ],
                TEXT,
            ),
        ),
        ((Ui, "tooltip_text"), ui(&["tooltip_background"], TEXT)),
        ((Ui, "text_selected"), ui(&["item_selected"], TEXT)),
        ((Ui, "accent_text"), ui(&["accent"], TEXT)),
        ((Diff, "text"), on_text_surfaces(TEXT, MARK)),
        (
            (Diff, "gutter_text"),
            // Line numbers and signs sit on the gutter. Ignored file content reuses this color
            // on ignored_line (side-by-side) and on text_background when unified folds an
            // ignored block as unchanged (see text_view), so those uses need text contrast.
            vec![
                ((Diff, "gutter_background"), MARK),
                ((Diff, "ignored_line"), TEXT),
                ((Diff, "text_background"), TEXT),
            ],
        ),
    ];
    // Status chips and errors draw these as text on the page; marks on chrome use MARK.
    for key in ["success", "warning", "danger"] {
        let mut backs = ui(&["background", "view_background"], TEXT);
        backs.extend(ui(&["frame_background"], MARK));
        v.push(((Ui, key), backs));
    }
    for key in ["accent", "focus"] {
        v.push(((Ui, key), ui(&["background", "view_background"], MARK)));
    }
    for key in ["side_left", "side_middle", "side_right"] {
        v.push((
            (Ui, key),
            ui(&["background", "view_background", "frame_background"], MARK),
        ));
    }
    for key in [
        "change_marker",
        "conflict_marker",
        "added_marker",
        "removed_marker",
        "overview_viewport",
    ] {
        v.push((
            (Diff, key),
            vec![
                ((Diff, "gutter_background"), MARK),
                ((Diff, "overview_background"), MARK),
                ((Diff, "text_background"), MARK),
            ],
        ));
    }
    // Semantic / tree status labels (modified, moved, identical) are body text on the
    // compare surface, not gutter marks: they need AA text contrast.
    for key in ["modified", "moved", "unchanged"] {
        v.push((
            (Diff, key),
            vec![
                ((Diff, "text_background"), TEXT),
                ((Ui, "view_background"), TEXT),
                ((Ui, "background"), TEXT),
            ],
        ));
    }
    for key in SYNTAX_KEYS {
        v.push(((Syntax, key), on_text_surfaces(MARK, MARK)));
    }
    v
}

/// The colors of a theme's appearance, as the editor shows them, by section and key.
pub struct Shown {
    pub ui: Vec<Color32>,
    pub diff: Vec<Color32>,
    pub syntax: Vec<Color32>,
}

impl Shown {
    fn get(&self, (section, key): Slot) -> Color32 {
        let (keys, colors): (&[&str], &[Color32]) = match section {
            Section::Ui => (&UI_KEYS, &self.ui),
            Section::Diff => (&DIFF_KEYS, &self.diff),
            Section::Syntax => (&SYNTAX_KEYS, &self.syntax),
        };
        keys.iter()
            .position(|k| *k == key)
            .and_then(|i| colors.get(i).copied())
            .unwrap_or(Color32::TRANSPARENT)
    }

    /// The color as it shows: one that lets what is under it through is laid on what it is
    /// drawn on, a line color on the text background and a color of the interface on the
    /// window's.
    fn solid(&self, slot: Slot, under: Option<Color32>) -> Color32 {
        let c = self.get(slot);
        let base = under.unwrap_or_else(|| match slot.0 {
            Section::Ui => self.get((Section::Ui, "background")),
            _ => self.get((Section::Diff, "text_background")),
        });
        over(c, over(base, Color32::WHITE))
    }
}

/// `top` laid over `bottom`.
fn over(top: Color32, bottom: Color32) -> Color32 {
    let [r, g, b, a] = top.to_srgba_unmultiplied();
    let [br, bg, bb, _] = bottom.to_srgba_unmultiplied();
    let a = f32::from(a) / 255.0;
    let mix = |t: u8, u: u8| (f32::from(t) * a + f32::from(u) * (1.0 - a)).round() as u8;
    Color32::from_rgb(mix(r, br), mix(g, bg), mix(b, bb))
}

/// The WCAG relative luminance of `c`.
fn luminance(c: Color32) -> f32 {
    let lin = |v: u8| {
        let v = f32::from(v) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

/// The WCAG contrast ratio of `a` and `b`, from 1 to 21.
pub fn ratio(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Backgrounds a syntax color must read on, with the contrast [`issues`] asks of it, from the
/// compare colors in `diff` (in the order of [`DIFF_KEYS`]).
pub(crate) fn syntax_backs(diff: &[Color32]) -> Vec<(Color32, f32)> {
    let backs = pairs()
        .into_iter()
        .find(|(fg, _)| fg.0 == Section::Syntax)
        .map(|(_, backs)| backs)
        .unwrap_or_default();
    let shown = Shown {
        ui: Vec::new(),
        diff: diff.to_vec(),
        syntax: Vec::new(),
    };
    backs
        .into_iter()
        .map(|(back, min)| (shown.solid(back, None), min))
        .collect()
}

/// `code`, a color code is highlighted in, made as readable as [`issues`] asks on the text
/// background and line colors of `diff` (in the order of `DIFF_KEYS`): darkened on a light
/// appearance and lightened on a dark one, no further than needed, so it keeps its hue.
/// One-shot helper for a single scope color; prefer [`syntax_backs`] + [`legible_on`] when many
/// scopes share the same backgrounds.
#[allow(dead_code)]
pub fn legible_code(code: Color32, diff: &[Color32], dark: bool) -> Color32 {
    legible_on(code, &syntax_backs(diff), dark)
}

/// `code` mixed toward white (dark appearance) or black (light) until it meets every `(back,
/// min)` contrast, or that end color if none of the steps do.
pub(crate) fn legible_on(code: Color32, backs: &[(Color32, f32)], dark: bool) -> Color32 {
    let toward = if dark { Color32::WHITE } else { Color32::BLACK };
    let [r, g, b, a] = code.to_srgba_unmultiplied();
    let step = |k: u8| {
        let t = f32::from(k) / 50.0;
        let mix = |v: u8, w: u8| (f32::from(v) * (1.0 - t) + f32::from(w) * t).round() as u8;
        Color32::from_rgba_unmultiplied(
            mix(r, toward.r()),
            mix(g, toward.g()),
            mix(b, toward.b()),
            a,
        )
    };
    (0..=50)
        .map(step)
        .find(|c| {
            backs
                .iter()
                .all(|&(back, min)| ratio(over(*c, back), back) >= min)
        })
        .unwrap_or(toward)
}

/// The colors of `shown` too close to one they are drawn on, each with the one it is closest
/// to.
pub fn issues(shown: &Shown) -> HashMap<Slot, Issue> {
    let mut found = HashMap::new();
    for (fg, backs) in pairs() {
        // The back it falls shortest on, by how far below its least it is.
        let worst = backs
            .into_iter()
            .map(|(back, min)| {
                let b = shown.solid(back, None);
                let ratio = ratio(shown.solid(fg, Some(b)), b);
                Issue {
                    ratio,
                    min,
                    against: back,
                }
            })
            .filter(|i| i.ratio < i.min)
            .min_by(|a, b| (a.ratio / a.min).total_cmp(&(b.ratio / b.min)));
        if let Some(issue) = worst {
            found.insert(fg, issue);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_color_checked_and_checked_against_is_a_color_of_a_theme() {
        let known = |(section, key): Slot| match section {
            Section::Ui => UI_KEYS.contains(&key),
            Section::Diff => DIFF_KEYS.contains(&key),
            Section::Syntax => SYNTAX_KEYS.contains(&key),
        };
        for (fg, backs) in pairs() {
            assert!(known(fg), "{fg:?}");
            for (back, _) in backs {
                assert!(known(back), "{back:?} under {fg:?}");
            }
        }
    }

    #[test]
    fn black_on_white_is_the_highest_contrast_and_a_color_on_itself_the_lowest() {
        assert!((ratio(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 0.01);
        assert!((ratio(Color32::RED, Color32::RED) - 1.0).abs() < 0.001);
        // a translucent color is seen on what is under it
        let half = Color32::from_rgba_unmultiplied(0, 0, 0, 128);
        assert_eq!(over(half, Color32::WHITE), Color32::from_rgb(127, 127, 127));
    }

    #[test]
    fn legible_code_leaves_a_clear_color_and_moves_a_dim_one_only_as_far_as_needed() {
        let white = Color32::WHITE;
        let black = Color32::BLACK;
        let light_gray = Color32::from_gray(180); // ~2.1:1 on white, fine on black
        let dark_gray = Color32::from_gray(60); // ~2.4:1 on black, fine on white
                                                // Plain white/black text backgrounds only, so the mix target is clear.
        let light_backs = [(white, TEXT)];
        let dark_backs = [(black, TEXT)];
        assert_eq!(legible_on(black, &light_backs, false), black);
        assert_eq!(legible_on(white, &dark_backs, true), white);
        // Already clear: unchanged.
        assert_eq!(legible_on(dark_gray, &light_backs, false), dark_gray);
        assert_eq!(legible_on(light_gray, &dark_backs, true), light_gray);
        let darkened = legible_on(light_gray, &light_backs, false);
        assert!(
            ratio(over(darkened, white), white) >= TEXT && darkened.r() < light_gray.r(),
            "{light_gray:?} -> {darkened:?}"
        );
        let lightened = legible_on(dark_gray, &dark_backs, true);
        assert!(
            ratio(over(lightened, black), black) >= TEXT && lightened.r() > dark_gray.r(),
            "{dark_gray:?} -> {lightened:?}"
        );
        // Through the public helper, with a real diff slot list of one background.
        let mut light_diff = vec![Color32::TRANSPARENT; DIFF_KEYS.len()];
        light_diff[DIFF_KEYS
            .iter()
            .position(|k| *k == "text_background")
            .unwrap()] = white;
        assert_eq!(legible_code(black, &light_diff, false), black);
        // A translucent color that never reaches the floor becomes opaque black/white.
        let faint = Color32::from_rgba_unmultiplied(128, 128, 128, 8);
        assert_eq!(legible_on(faint, &light_backs, false), black);
        assert_eq!(legible_on(faint, &dark_backs, true), white);
    }
}
