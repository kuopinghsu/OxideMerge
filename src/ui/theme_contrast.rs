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
    ];
    let on_lines = |min: f32| {
        let mut v = vec![((Diff, "text_background"), TEXT)];
        v.extend(lines.iter().map(|k| ((Diff, *k), min)));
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
            ui(&["background", "frame_background", "view_background"], TEXT),
        ),
        ((Ui, "tooltip_text"), ui(&["tooltip_background"], TEXT)),
        ((Ui, "text_selected"), ui(&["item_selected"], TEXT)),
        ((Ui, "accent_text"), ui(&["accent"], TEXT)),
        ((Diff, "text"), on_lines(TEXT)),
        (
            (Diff, "gutter_text"),
            vec![((Diff, "gutter_background"), MARK)],
        ),
    ];
    for key in [
        "success",
        "warning",
        "danger",
        "accent",
        "focus",
        "side_left",
        "side_middle",
        "side_right",
    ] {
        v.push(((Ui, key), ui(&["background", "view_background"], MARK)));
    }
    for key in SYNTAX_KEYS {
        v.push(((Syntax, key), on_lines(MARK)));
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
}
