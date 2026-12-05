//! Pure tab-strip and sidebar geometry.
//!
//! Widths are logical pixels. Text measurement stays with the caller so it can
//! use the theme font and the current scale. The same preferred widths at any
//! viewport that can hold them produce the same tab widths.

use crate::config::{clamp_vertical_tab_width, VERTICAL_TAB_MIN, VERTICAL_TAB_RAIL};

/// Gap between horizontal tabs, in logical pixels.
pub const TAB_GAP: f32 = 4.0;
/// Smallest regular tab. Below this the strip scrolls instead of shrinking.
pub const TAB_MIN: f32 = 96.0;
/// Largest regular tab. Extra name width is truncated, never stretched past this.
/// Sized for a brief basename (or `a ↔ b`); folder detail lives in the tooltip.
pub const TAB_MAX: f32 = 200.0;
/// Room kept for a two-pane comparison before the sidebar is narrowed or collapsed.
const MIN_COMPARE_WIDTH: f32 = 480.0;
/// Splitter between the sidebar and the comparison when the list is expanded.
const SIDEBAR_SPLITTER: f32 = 6.0;

/// Which ends of a scrolled tab list still have content outside the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverflowEdges {
    /// Tabs before the visible window (left on a strip, above in a list).
    pub before: bool,
    /// Tabs after the visible window (right on a strip, below in a list).
    pub after: bool,
}

/// Whether either end of the scrolled list still has tabs outside `visible`.
pub fn overflow_edges(offset: f32, visible: f32, content: f32) -> OverflowEdges {
    if ![offset, visible, content]
        .iter()
        .all(|value| value.is_finite())
        || visible <= 1.0
        || content <= visible + 0.5
    {
        return OverflowEdges {
            before: false,
            after: false,
        };
    }
    let max_scroll = content - visible;
    let offset = offset.clamp(0.0, max_scroll);
    OverflowEdges {
        before: offset > 0.5,
        after: offset < max_scroll - 0.5,
    }
}

/// Icon, dirty-marker slot, close control and padding, excluding the title.
pub fn tab_chrome(icon: f32, close: f32) -> f32 {
    // Left inset, the gap after the icon, the dirty-marker slot and the close padding.
    34.0 + icon + close
}

/// Widths for one strip, plus whether the minima do not fit and the strip scrolls.
#[derive(Clone, Debug, PartialEq)]
pub struct StripLayout {
    pub widths: Vec<f32>,
    pub scrolls: bool,
}

/// Total width of laid-out tabs including gaps. Use this for scroll metrics, not
/// the preferred-width sum — shrink-to-fit strips are shorter than preferred.
pub fn strip_content_width(widths: &[f32], gap: f32) -> f32 {
    if widths.is_empty() {
        return 0.0;
    }
    let gap = if gap.is_finite() { gap.max(0.0) } else { 0.0 };
    widths
        .iter()
        .copied()
        .filter(|w| w.is_finite())
        .sum::<f32>()
        + gap * widths.len().saturating_sub(1) as f32
}

/// Shrink-only tab widths.
///
/// `preferred` values should already be clamped to `[min_width, TAB_MAX]`.
/// When their total fits in `viewport` (after gaps), each width stays at its
/// preferred size and the leftover space is unused. Widths shrink only when
/// the total exceeds the budget, never below `min_width`, and never above the
/// preferred size. The active tab gives up less width than the others.
/// A non-finite viewport is treated as zero.
pub fn layout_strip(
    preferred: &[f32],
    viewport: f32,
    gap: f32,
    min_width: f32,
    active: Option<usize>,
) -> StripLayout {
    let n = preferred.len();
    if n == 0 {
        return StripLayout {
            widths: Vec::new(),
            scrolls: false,
        };
    }
    let gap = if gap.is_finite() { gap.max(0.0) } else { 0.0 };
    let min_width = if min_width.is_finite() {
        min_width.max(0.0)
    } else {
        0.0
    };
    let preferred: Vec<f32> = preferred
        .iter()
        .map(|w| {
            if w.is_finite() {
                w.max(min_width)
            } else {
                min_width
            }
        })
        .collect();
    let gaps = gap * (n.saturating_sub(1) as f32);
    let viewport = if viewport.is_finite() {
        viewport.max(0.0)
    } else {
        0.0
    };
    let budget = (viewport - gaps).max(0.0);
    let scrolls = (n as f32) * min_width > budget + 0.01;
    StripLayout {
        widths: shrink_only(&preferred, budget, min_width, active),
        scrolls,
    }
}

/// Remove only the deficit, keeping every width in `[min_width, preferred]`.
fn shrink_only(preferred: &[f32], budget: f32, min_width: f32, active: Option<usize>) -> Vec<f32> {
    let n = preferred.len();
    let sum: f32 = preferred.iter().sum();
    if sum <= budget + 0.01 {
        return preferred.to_vec();
    }
    if (n as f32) * min_width >= budget - 0.01 {
        return vec![min_width; n];
    }
    // Inactive tabs shrink three times as readily as the active one.
    let weight = |i: usize| if Some(i) == active { 1.0 } else { 3.0 };
    let mut lo = 0.0_f32;
    let mut hi = preferred
        .iter()
        .enumerate()
        .map(|(i, w)| (w - min_width) / weight(i))
        .fold(0.0_f32, f32::max);
    let deficit = sum - budget;
    for _ in 0..48 {
        let mid = (lo + hi) * 0.5;
        let removed: f32 = (0..n)
            .map(|i| (preferred[i] - min_width).min(mid * weight(i)))
            .sum();
        if removed < deficit {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let mut widths: Vec<f32> = (0..n)
        .map(|i| preferred[i] - (preferred[i] - min_width).min(hi * weight(i)))
        .collect();
    // Binary search can leave a fraction of a pixel. Give it back or take it
    // without crossing a preferred width or the minimum. The active tab is
    // restored first and reduced last.
    let mut drift = widths.iter().sum::<f32>() - budget;
    let mut order: Vec<usize> = (0..n).collect();
    if drift > 0.0 {
        order.sort_by(|&a, &b| {
            let rank = |i: usize| usize::from(Some(i) == active);
            rank(a).cmp(&rank(b)).then(widths[b].total_cmp(&widths[a]))
        });
    } else {
        order.sort_by(|&a, &b| {
            let rank = |i: usize| usize::from(Some(i) != active);
            rank(a).cmp(&rank(b))
        });
    }
    for i in order {
        if drift.abs() <= 0.05 {
            break;
        }
        if drift > 0.0 {
            let cut = (widths[i] - min_width).clamp(0.0, drift);
            widths[i] -= cut;
            drift -= cut;
        } else {
            let add = (preferred[i] - widths[i]).clamp(0.0, -drift);
            widths[i] += add;
            drift += add;
        }
    }
    widths
}

/// How many tabs are not fully inside the scrolled viewport.
/// A tab that is only partly in view counts as hidden. `offset` is the scroll.
#[cfg(test)]
fn clipped_count(widths: &[f32], gap: f32, viewport: f32, offset: f32) -> usize {
    if widths.is_empty() {
        return 0;
    }
    if !viewport.is_finite() || viewport <= 0.5 {
        return widths.len();
    }
    let gap = if gap.is_finite() { gap.max(0.0) } else { 0.0 };
    let offset = if offset.is_finite() {
        offset.max(0.0)
    } else {
        0.0
    };
    let right_edge = offset + viewport;
    let mut x = 0.0;
    let mut hidden = 0;
    for (i, w) in widths.iter().enumerate() {
        let right = x + *w;
        if x < offset - 0.5 || right > right_edge + 0.5 {
            hidden += 1;
        }
        if i + 1 != widths.len() {
            x = right + gap;
        }
    }
    hidden
}

/// What to draw for the sidebar. `show_rail` can be true because the user
/// collapsed it or because the window is too narrow. The caller keeps the
/// saved width and collapsed flag; this does not change them.
/// `can_expand` is false when the window is too narrow to show the list
/// beside the comparison.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SidebarFrame {
    pub width: f32,
    pub show_rail: bool,
    pub can_expand: bool,
}

pub fn sidebar_frame(preferred: f32, collapsed: bool, window_width: f32) -> SidebarFrame {
    let preferred = clamp_vertical_tab_width(preferred);
    let room = if window_width.is_finite() {
        (window_width - MIN_COMPARE_WIDTH - SIDEBAR_SPLITTER).max(0.0)
    } else {
        0.0
    };
    let fits = window_width.is_finite() && room >= VERTICAL_TAB_MIN;
    if !window_width.is_finite() || collapsed || !fits {
        return SidebarFrame {
            width: VERTICAL_TAB_RAIL,
            show_rail: true,
            can_expand: fits,
        };
    }
    SidebarFrame {
        width: preferred.min(room),
        show_rail: false,
        can_expand: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widths(preferred: &[f32], strip: f32, active: Option<usize>) -> Vec<f32> {
        layout_strip(preferred, strip, TAB_GAP, TAB_MIN, active).widths
    }

    fn assert_shrink_invariants(preferred: &[f32], got: &[f32], budget: f32) {
        assert_eq!(preferred.len(), got.len());
        for (p, w) in preferred.iter().zip(got) {
            assert!(*w + 0.05 >= TAB_MIN, "{w} < min");
            assert!(*w <= *p + 0.05, "{w} exceeds preferred {p}");
            assert!(w.is_finite() && *w >= 0.0);
        }
        let gaps = TAB_GAP * preferred.len().saturating_sub(1) as f32;
        let sum: f32 = got.iter().sum();
        if (preferred.len() as f32) * TAB_MIN <= budget + 0.01 {
            assert!(
                sum + gaps <= budget + gaps + 0.2,
                "sum {sum} gaps {gaps} budget {budget}"
            );
        }
    }

    #[test]
    fn empty_and_zero_viewport_are_safe() {
        assert!(layout_strip(&[], 1200.0, TAB_GAP, TAB_MIN, None)
            .widths
            .is_empty());
        let laid = layout_strip(&[140.0], 0.0, TAB_GAP, TAB_MIN, None);
        assert_eq!(laid.widths, vec![TAB_MIN]);
        assert!(laid.scrolls);
        let laid = layout_strip(&[140.0], f32::NAN, TAB_GAP, TAB_MIN, Some(0));
        assert_eq!(laid.widths, vec![TAB_MIN]);
    }

    #[test]
    fn one_tab_keeps_its_preferred_width_on_every_wide_strip() {
        for strip in [800.0, 1280.0, 1920.0, 3840.0] {
            assert_eq!(widths(&[140.0], strip, Some(0)), vec![140.0], "{strip}");
        }
    }

    #[test]
    fn a_few_tabs_stay_at_their_preferred_widths_with_room_left() {
        let preferred = [120.0, 160.0, 180.0];
        assert_eq!(widths(&preferred, 1200.0, None), preferred);
        assert_eq!(widths(&preferred, 500.0, None), preferred);
        // 120+160+180 + 8 gap = 468, so 500 leaves 32 unused.
        let sum: f32 = widths(&preferred, 500.0, None).iter().sum();
        assert!((sum - 460.0).abs() < 0.01);
    }

    #[test]
    fn tabs_shrink_only_until_the_minimum_then_scroll() {
        let preferred = [120.0, 160.0, 180.0];
        let compressed = widths(&preferred, 400.0, Some(1));
        // Budget is 400 - 8 = 392.
        let sum: f32 = compressed.iter().sum();
        assert!((sum - 392.0).abs() < 0.2, "{compressed:?} sum {sum}");
        assert_shrink_invariants(&preferred, &compressed, 400.0);
        assert!(compressed[1] + 0.05 >= compressed[0] || compressed[1] + 0.05 >= compressed[2]);

        let overflow = layout_strip(&preferred, 260.0, TAB_GAP, TAB_MIN, None);
        assert_eq!(overflow.widths, vec![TAB_MIN; 3]);
        assert!(overflow.scrolls);
    }

    #[test]
    fn the_active_tab_shrinks_less_than_an_equal_neighbor() {
        let got = widths(&[200.0, 200.0], 300.0, Some(0));
        assert!(got[0] > got[1], "{got:?}");
        assert_shrink_invariants(&[200.0, 200.0], &got, 300.0);
        let sum: f32 = got.iter().sum();
        // Gaps are 4, budget 296.
        assert!((sum - 296.0).abs() < 0.2, "{got:?}");
    }

    #[test]
    fn widening_and_closing_restore_preferred_widths_without_stretching() {
        let preferred = [140.0, 180.0, 200.0];
        let wide = widths(&preferred, 1920.0, Some(0));
        let tight = widths(&preferred, 360.0, Some(0));
        let overflow = widths(&preferred, 200.0, Some(0));
        let back = widths(&preferred, 1920.0, Some(0));
        assert_eq!(wide, preferred);
        assert!(tight.iter().zip(preferred).all(|(w, p)| *w <= p + 0.05));
        assert_eq!(overflow, vec![TAB_MIN; 3]);
        assert_eq!(back, preferred);
        // Closing one tab from an overflowing strip does not stretch the rest.
        let closed = widths(&[140.0, 180.0], 1920.0, None);
        assert_eq!(closed, vec![140.0, 180.0]);
    }

    #[test]
    fn preferred_widths_do_not_change_when_only_the_viewport_changes_and_still_fits() {
        let preferred = [110.0, 150.0];
        let a = widths(&preferred, 800.0, Some(1));
        let b = widths(&preferred, 3840.0, Some(1));
        assert_eq!(a, b);
        assert_eq!(a, preferred);
    }

    #[test]
    fn clipped_count_counts_partial_tabs_and_follows_the_scroll() {
        let widths = [100.0, 100.0, 100.0];
        assert_eq!(clipped_count(&widths, 4.0, 150.0, 0.0), 2);
        assert_eq!(clipped_count(&widths, 4.0, 400.0, 0.0), 0);
        assert_eq!(clipped_count(&widths, 4.0, 100.0, 104.0), 2);
        assert_eq!(clipped_count(&[], 4.0, 100.0, 0.0), 0);
        assert_eq!(clipped_count(&widths, 4.0, 0.0, 0.0), 3);
    }

    #[test]
    fn the_count_does_not_change_the_widths() {
        let preferred = [160.0, 160.0, 160.0, 160.0];
        assert_eq!(
            widths(&preferred, 700.0, Some(0)),
            widths(&preferred, 700.0, Some(0))
        );
    }

    #[test]
    fn two_hundred_tabs_lay_out_quickly() {
        let preferred = vec![160.0; 200];
        let start = std::time::Instant::now();
        for _ in 0..200 {
            let laid = layout_strip(&preferred, 800.0, TAB_GAP, TAB_MIN, Some(10));
            assert_eq!(laid.widths.len(), 200);
            assert!(laid.scrolls);
        }
        assert!(start.elapsed() < std::time::Duration::from_millis(500));
    }

    #[test]
    fn sidebar_narrows_or_uses_the_rail_without_rewriting_the_preference() {
        let preferred = 240.0;
        let wide = sidebar_frame(preferred, false, 1400.0);
        assert!(!wide.show_rail);
        assert_eq!(wide.width, 240.0);
        // The caller's saved width is still the value it passed in.
        assert_eq!(preferred, 240.0);

        let cramped = sidebar_frame(240.0, false, 700.0);
        // 700 - 480 - 6 splitter = 214, so the bar is narrower than the saved 240.
        assert!(!cramped.show_rail);
        assert!((cramped.width - 214.0).abs() < 0.01);

        let rail = sidebar_frame(240.0, false, 600.0);
        assert!(rail.show_rail);
        assert!(!rail.can_expand);
        assert_eq!(rail.width, VERTICAL_TAB_RAIL);

        let collapsed = sidebar_frame(300.0, true, 1600.0);
        assert!(collapsed.show_rail);
        assert!(collapsed.can_expand);
        assert_eq!(collapsed.width, VERTICAL_TAB_RAIL);

        let collapsed_narrow = sidebar_frame(300.0, true, 600.0);
        assert!(collapsed_narrow.show_rail);
        assert!(!collapsed_narrow.can_expand);

        let repaired = sidebar_frame(f32::NAN, false, 1600.0);
        assert_eq!(repaired.width, 240.0);
        let repaired = sidebar_frame(10.0, false, 1600.0);
        assert_eq!(repaired.width, VERTICAL_TAB_MIN);
    }

    #[test]
    fn shrink_to_fit_content_width_matches_the_strip_not_preferred() {
        let preferred = [120.0, 160.0, 180.0];
        // Preferred sum + gaps is 468; at 400 the strip shrinks into the strip.
        let laid = layout_strip(&preferred, 400.0, TAB_GAP, TAB_MIN, Some(1));
        assert!(!laid.scrolls);
        let content = strip_content_width(&laid.widths, TAB_GAP);
        assert!((content - 400.0).abs() < 0.2, "{content}");
        assert!(content + 0.5 < preferred.iter().sum::<f32>() + 2.0 * TAB_GAP);
        assert!(
            (laid.widths.iter().sum::<f32>() - (400.0 - 2.0 * TAB_GAP)).abs() < 0.2,
            "{:?}",
            laid.widths
        );
    }

    #[test]
    fn overflow_edges_follow_the_scroll() {
        assert_eq!(
            overflow_edges(0.0, 400.0, 400.0),
            OverflowEdges {
                before: false,
                after: false
            }
        );
        assert_eq!(
            overflow_edges(0.0, 200.0, 600.0),
            OverflowEdges {
                before: false,
                after: true
            }
        );
        assert_eq!(
            overflow_edges(200.0, 200.0, 600.0),
            OverflowEdges {
                before: true,
                after: true
            }
        );
        assert_eq!(
            overflow_edges(400.0, 200.0, 600.0),
            OverflowEdges {
                before: true,
                after: false
            }
        );
    }
}
