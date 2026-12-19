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
/// Sized for a brief basename (or `a ↔ b`); folder detail lives in the tooltip / Open tabs.
pub const TAB_MAX: f32 = 200.0;
/// Room kept for a two-pane comparison before the sidebar is narrowed or collapsed,
/// and before the right drawer overlays the comparison instead of pushing it.
pub const MIN_COMPARE_WIDTH: f32 = 480.0;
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

/// Smallest tab that still shows `title` pixels of its name, and never below [`TAB_MIN`].
///
/// Extra tabs scroll once every tab is this wide. Shrinking further would leave only the
/// icon and the close control. A non-finite input is treated as zero.
pub fn readable_tab_width(chrome: f32, title: f32) -> f32 {
    let chrome = if chrome.is_finite() {
        chrome.max(0.0)
    } else {
        0.0
    };
    let title = if title.is_finite() {
        title.max(0.0)
    } else {
        0.0
    };
    (chrome + title).max(TAB_MIN)
}

/// Widths for one strip, plus whether the minima do not fit and the strip scrolls.
#[derive(Clone, Debug, PartialEq)]
pub struct StripLayout {
    pub widths: Vec<f32>,
    pub scrolls: bool,
}

/// Next scroll offset for a page control.
///
/// Negative `direction` reveals earlier tabs; positive reveals later ones. The
/// offset moves about one page and lands on a stop where every tab that fits
/// in the viewport is wholly inside it. When the widths cannot fill the
/// viewport exactly, the stop keeps the edge being left behind whole (the
/// right edge when scrolling left, the left edge when scrolling right) and the
/// caller leaves the other partial tab undrawn. A tab wider than the viewport
/// is unchanged. The result stays within the scrollable range.
pub fn page_scroll_offset(
    widths: &[f32],
    gap: f32,
    viewport: f32,
    offset: f32,
    direction: f32,
) -> f32 {
    let gap = finite_nonneg(gap);
    let viewport = finite_nonneg(viewport);
    if widths.is_empty() || viewport <= 1.0 {
        return 0.0;
    }
    let bounds = tab_bounds(widths, gap);
    let content = bounds.last().map(|(_, right)| *right).unwrap_or(0.0);
    let max_off = (content - viewport).max(0.0);
    let offset = finite_nonneg(offset).min(max_off);
    if !direction.is_finite() || direction == 0.0 || max_off <= 0.5 {
        return offset;
    }
    let sign = direction.signum();
    let desired = (offset + sign * (viewport * 0.8).max(1.0)).clamp(0.0, max_off);
    let mut candidates = Vec::with_capacity(bounds.len() * 2 + 2);
    candidates.push(0.0);
    candidates.push(max_off);
    for &(left, right) in &bounds {
        if right - left > viewport + 0.5 {
            continue;
        }
        candidates.push(left.clamp(0.0, max_off));
        candidates.push((right - viewport).clamp(0.0, max_off));
    }
    let moves = |next: f32| {
        if sign < 0.0 {
            next < offset - 0.5
        } else {
            next > offset + 0.5
        }
    };
    let closest = |accept: fn((f32, f32), f32, f32, f32) -> bool| {
        candidates
            .iter()
            .copied()
            .filter(|next| {
                moves(*next)
                    && !bounds
                        .iter()
                        .any(|&span| accept(span, *next, viewport, sign))
            })
            .min_by(|a, b| {
                (*a - desired)
                    .abs()
                    .total_cmp(&(*b - desired).abs())
                    .then(a.total_cmp(b))
            })
    };
    // A stop that slices neither edge, then one that keeps the trailing edge
    // whole, then the nearest tab boundary even if a wide remainder remains.
    let next = closest(sliced_on_either_edge)
        .or_else(|| closest(sliced_on_trailing_edge))
        .or_else(|| closest(no_slice))
        .unwrap_or(desired);
    // Paging left must not settle past the first tab when the page aimed at the
    // start — that stop is often "cleaner" on the right edge but hides tab 0.
    if sign < 0.0 {
        let first_w = finite_nonneg(widths[0]);
        if first_w > 0.5 && next >= first_w - 0.5 && desired < first_w - 0.5 && moves(0.0) {
            return 0.0;
        }
    }
    next
}

fn no_slice(_span: (f32, f32), _offset: f32, _viewport: f32, _sign: f32) -> bool {
    false
}

/// Nearest scroll offset that rests on a tab boundary.
///
/// A trackpad flick follows the finger and then settles here, so the strip does
/// not stop with a tab cut off against the arrow. Prefers the **nearest** stop
/// so two-finger scrolling stays smooth; a left-flush edge only breaks ties
/// (forcing left-align first used to yank the strip while scrolling right).
pub fn snap_scroll_offset(widths: &[f32], gap: f32, viewport: f32, offset: f32) -> f32 {
    let gap = finite_nonneg(gap);
    let viewport = finite_nonneg(viewport);
    if widths.is_empty() || viewport <= 1.0 {
        return 0.0;
    }
    let bounds = tab_bounds(widths, gap);
    let content = bounds.last().map(|(_, right)| *right).unwrap_or(0.0);
    let max_off = (content - viewport).max(0.0);
    let offset = finite_nonneg(offset).min(max_off);
    if max_off <= 0.5 {
        return 0.0;
    }
    // Stay at either end. Snapping away from the end would re-enable a dimmed
    // arrow and leave a blank stub after revealing the last tab.
    if offset < 0.5 {
        return 0.0;
    }
    if (offset - max_off).abs() < 0.5 {
        return max_off;
    }
    // A partially visible first tab must snap back to the start. The next tab's
    // left edge is often nearer, and snapping there would hide the first tab
    // with the left arrow still lit — paging then feels like it skipped it.
    let first_w = finite_nonneg(widths[0]);
    if first_w > 0.5 && offset < first_w - 0.5 {
        return 0.0;
    }
    let mut candidates = Vec::with_capacity(bounds.len() * 2 + 2);
    candidates.push(0.0);
    candidates.push(max_off);
    for &(left, right) in &bounds {
        if right - left > viewport + 0.5 {
            continue;
        }
        candidates.push(left.clamp(0.0, max_off));
        candidates.push((right - viewport).clamp(0.0, max_off));
    }
    let clean = |next: f32| {
        !bounds
            .iter()
            .any(|&span| sliced_on_either_edge(span, next, viewport, 0.0))
    };
    // A flush left edge (a tab starts at the arrow) avoids a blank stub where a
    // tab is only a few pixels wide against the chevron — used only as a tie-break.
    let left_flush =
        |next: f32| next < 0.5 || bounds.iter().any(|&(left, _)| (next - left).abs() < 0.5);
    let nearest = |pred: &dyn Fn(f32) -> bool| {
        candidates
            .iter()
            .copied()
            .filter(|next| pred(*next))
            .min_by(|a, b| {
                (*a - offset)
                    .abs()
                    .total_cmp(&(*b - offset).abs())
                    .then_with(|| left_flush(*b).cmp(&left_flush(*a)))
                    .then(a.total_cmp(b))
            })
    };
    // Only nudge to a nearby stop. When tabs do not tile the viewport, the nearest
    // *clean* boundary can be a full page away — leaping there undoes paging and
    // trackpad flicks. Prefer a local clean stop, else a local any-stop, else stay.
    let local = |t: f32| (t - offset).abs() <= viewport * 0.55;
    nearest(&|n| clean(n) && local(n))
        .or_else(|| nearest(&|n| local(n)))
        .unwrap_or(offset)
}

/// Scroll offset that shows `active` in full, with the strip's left edge on a tab.
///
/// Switching to a tab on the right must not leave a sliced stub beside the left
/// arrow — that reads as a blank gap. Prefers a stop where a tab begins at the
/// left edge and the current tab is wholly on screen.
pub fn reveal_scroll_offset(
    widths: &[f32],
    gap: f32,
    viewport: f32,
    offset: f32,
    active: usize,
) -> f32 {
    let gap = finite_nonneg(gap);
    let viewport = finite_nonneg(viewport);
    if widths.is_empty() || viewport <= 1.0 {
        return 0.0;
    }
    let bounds = tab_bounds(widths, gap);
    let content = bounds.last().map(|(_, right)| *right).unwrap_or(0.0);
    let max_off = (content - viewport).max(0.0);
    let offset = finite_nonneg(offset).min(max_off);
    let Some(&(a_left, a_right)) = bounds.get(active) else {
        return offset;
    };
    let visible = |next: f32| {
        let view_right = next + viewport;
        if a_right - a_left > viewport + 0.5 {
            a_left >= next - 0.5 && a_left < view_right - 0.5
        } else {
            a_left >= next - 0.5 && a_right <= view_right + 0.5
        }
    };
    let left_flush =
        |next: f32| next < 0.5 || bounds.iter().any(|&(left, _)| (next - left).abs() < 0.5);
    let clean = |next: f32| {
        !bounds
            .iter()
            .any(|&span| sliced_on_either_edge(span, next, viewport, 0.0))
    };
    if visible(offset) && clean(offset) && left_flush(offset) {
        return offset;
    }
    // The last tab, or a tab already in the end window, keeps the end stop so
    // the forward arrow stays dimmed instead of left-aligning and opening a gap
    // you can scroll into.
    if visible(max_off)
        && (active + 1 == widths.len() || offset >= max_off - 0.5 || a_left >= max_off - 0.5)
    {
        return max_off;
    }
    let mut candidates = Vec::with_capacity(bounds.len() * 2 + 3);
    candidates.push(0.0);
    candidates.push(max_off);
    if a_right - a_left <= viewport + 0.5 {
        candidates.push(a_left.clamp(0.0, max_off));
    }
    for &(left, right) in &bounds {
        if right - left > viewport + 0.5 {
            continue;
        }
        candidates.push(left.clamp(0.0, max_off));
        candidates.push((right - viewport).clamp(0.0, max_off));
    }
    let pick = |pred: &dyn Fn(f32) -> bool| {
        candidates
            .iter()
            .copied()
            .filter(|next| visible(*next) && pred(*next))
            .min_by(|a, b| {
                (*a - offset)
                    .abs()
                    .total_cmp(&(*b - offset).abs())
                    .then(a.total_cmp(b))
            })
    };
    pick(&|n| clean(n) && left_flush(n))
        .or_else(|| pick(&|n| left_flush(n)))
        .or_else(|| pick(&|n| clean(n)))
        .or_else(|| pick(&|_| true))
        .unwrap_or(offset)
}

fn finite_nonneg(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

/// Leading edge and trailing edge of each tab, including the gaps between them.
fn tab_bounds(widths: &[f32], gap: f32) -> Vec<(f32, f32)> {
    let mut x = 0.0;
    let mut bounds = Vec::with_capacity(widths.len());
    for (i, width) in widths.iter().enumerate() {
        let width = finite_nonneg(*width);
        bounds.push((x, x + width));
        x += width;
        if i + 1 != widths.len() {
            x += gap;
        }
    }
    bounds
}

/// A tab that fits in the viewport and is cut by either edge of the window.
fn sliced_on_either_edge(span: (f32, f32), offset: f32, viewport: f32, _sign: f32) -> bool {
    let (left, right) = span;
    if right - left > viewport + 0.5 {
        return false;
    }
    let view_right = offset + viewport;
    let overlaps = right > offset + 0.5 && left < view_right - 0.5;
    overlaps && (left < offset - 0.5 || right > view_right + 0.5)
}

/// A tab cut by the edge the page is leaving: the right edge when scrolling
/// left, the left edge when scrolling right.
fn sliced_on_trailing_edge(span: (f32, f32), offset: f32, viewport: f32, sign: f32) -> bool {
    let (left, right) = span;
    if right - left > viewport + 0.5 {
        return false;
    }
    let view_right = offset + viewport;
    let starts_inside = left >= offset - 0.5 && left < view_right - 0.5;
    let ends_inside = right > offset + 0.5 && right <= view_right + 0.5;
    if sign < 0.0 {
        starts_inside && right > view_right + 0.5
    } else {
        ends_inside && left < offset - 0.5
    }
}

/// Equal-height row list for vertical tabs: `count` rows of `row` with `gap`
/// between them. Reuses the horizontal page/snap stops.
pub fn equal_row_heights(count: usize, row: f32) -> Vec<f32> {
    let row = finite_nonneg(row);
    vec![row; count]
}

/// Page a vertical list of equal rows by about one viewport, landing on a row.
pub fn page_scroll_offset_1d(
    count: usize,
    row: f32,
    gap: f32,
    viewport: f32,
    offset: f32,
    direction: f32,
) -> f32 {
    page_scroll_offset(
        &equal_row_heights(count, row),
        gap,
        viewport,
        offset,
        direction,
    )
}

/// Snap a vertical list of equal rows to a whole-row boundary.
pub fn snap_scroll_offset_1d(count: usize, row: f32, gap: f32, viewport: f32, offset: f32) -> f32 {
    snap_scroll_offset(&equal_row_heights(count, row), gap, viewport, offset)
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
/// `preferred[i]` should already be at least `min_widths[i]` (and typically at
/// most [`TAB_MAX`]). When their total fits in `viewport` (after gaps), each
/// width stays at its preferred size and the leftover space is unused. Widths
/// shrink only when the total exceeds the budget, never below that tab's own
/// minimum, and never above its preferred size. The active tab gives up less
/// width than the others. A non-finite viewport is treated as zero.
///
/// Missing or short `min_widths` entries fall back to [`TAB_MIN`].
pub fn layout_strip(
    preferred: &[f32],
    viewport: f32,
    gap: f32,
    min_widths: &[f32],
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
    let mins: Vec<f32> = (0..n)
        .map(|i| {
            let m = min_widths.get(i).copied().unwrap_or(TAB_MIN);
            if m.is_finite() {
                m.max(0.0)
            } else {
                0.0
            }
        })
        .collect();
    let preferred: Vec<f32> = preferred
        .iter()
        .enumerate()
        .map(|(i, w)| {
            if w.is_finite() {
                w.max(mins[i])
            } else {
                mins[i]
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
    let min_sum: f32 = mins.iter().sum();
    let scrolls = min_sum > budget + 0.01;
    StripLayout {
        widths: shrink_only(&preferred, budget, &mins, active),
        scrolls,
    }
}

/// Remove only the deficit, keeping every width in `[mins[i], preferred[i]]`.
fn shrink_only(preferred: &[f32], budget: f32, mins: &[f32], active: Option<usize>) -> Vec<f32> {
    let n = preferred.len();
    let sum: f32 = preferred.iter().sum();
    if sum <= budget + 0.01 {
        return preferred.to_vec();
    }
    let min_sum: f32 = mins.iter().sum();
    if min_sum >= budget - 0.01 {
        return mins.to_vec();
    }
    // Inactive tabs shrink three times as readily as the active one.
    let weight = |i: usize| if Some(i) == active { 1.0 } else { 3.0 };
    let mut lo = 0.0_f32;
    let mut hi = preferred
        .iter()
        .enumerate()
        .map(|(i, w)| (w - mins[i]) / weight(i))
        .fold(0.0_f32, f32::max);
    let deficit = sum - budget;
    for _ in 0..48 {
        let mid = (lo + hi) * 0.5;
        let removed: f32 = (0..n)
            .map(|i| (preferred[i] - mins[i]).min(mid * weight(i)))
            .sum();
        if removed < deficit {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let mut widths: Vec<f32> = (0..n)
        .map(|i| preferred[i] - (preferred[i] - mins[i]).min(hi * weight(i)))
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
            let cut = (widths[i] - mins[i]).clamp(0.0, drift);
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

    #[test]
    fn snap_must_not_jump_back_over_a_page() {
        let widths = [
            257.8125, 248.5625, 256.875, 257.1875, 258.59375, 269.71875, 259.15625, 250.78125,
            257.71875, 258.71875,
        ];
        let gap = 4.0;
        let viewport = 534.0;
        let at = 498.4;
        let snapped = snap_scroll_offset(&widths, gap, viewport, at);
        assert!(
            (snapped - at).abs() < viewport * 0.55,
            "snap {at} -> {snapped} jumped too far (viewport={viewport})"
        );
    }
    use super::*;

    fn uniform_mins(n: usize) -> Vec<f32> {
        vec![TAB_MIN; n]
    }

    fn widths(preferred: &[f32], strip: f32, active: Option<usize>) -> Vec<f32> {
        layout_strip(
            preferred,
            strip,
            TAB_GAP,
            &uniform_mins(preferred.len()),
            active,
        )
        .widths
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
    fn paging_left_keeps_the_right_edge_whole() {
        // A short scroll used to shove the current tab under the right arrow and
        // cut off its close control.
        let widths = vec![100.0; 10];
        let viewport = 500.0;
        let next = page_scroll_offset(&widths, TAB_GAP, viewport, 40.0, -1.0);
        assert!(next < 39.0, "{next}");
        let bounds = tab_bounds(&widths, TAB_GAP);
        assert!(
            bounds
                .iter()
                .all(|&span| !sliced_on_trailing_edge(span, next, viewport, -1.0)),
            "right edge sliced at {next}"
        );
    }

    #[test]
    fn paging_right_keeps_the_left_edge_whole() {
        let widths = vec![100.0; 10];
        let viewport = 500.0;
        let next = page_scroll_offset(&widths, TAB_GAP, viewport, 0.0, 1.0);
        assert!(next > 0.5, "{next}");
        let bounds = tab_bounds(&widths, TAB_GAP);
        assert!(
            bounds
                .iter()
                .all(|&span| !sliced_on_trailing_edge(span, next, viewport, 1.0)),
            "left edge sliced at {next}"
        );
    }

    #[test]
    fn paging_right_can_land_on_a_page_that_slices_neither_edge() {
        // Two tabs plus the gap between them fill this viewport exactly, so a
        // page can move without cutting either edge.
        let widths = vec![100.0; 6];
        let viewport = 204.0;
        let next = page_scroll_offset(&widths, TAB_GAP, viewport, 0.0, 1.0);
        assert!(next > 0.5, "{next}");
        let bounds = tab_bounds(&widths, TAB_GAP);
        assert!(
            bounds
                .iter()
                .all(|&span| !sliced_on_either_edge(span, next, viewport, 1.0)),
            "an edge is sliced at {next}"
        );
    }

    #[test]
    fn paging_left_can_land_on_a_page_that_slices_neither_edge() {
        let widths = vec![100.0; 6];
        let viewport = 204.0;
        let start = 208.0;
        let next = page_scroll_offset(&widths, TAB_GAP, viewport, start, -1.0);
        assert!(next < start - 0.5, "{next}");
        let bounds = tab_bounds(&widths, TAB_GAP);
        assert!(
            bounds
                .iter()
                .all(|&span| !sliced_on_either_edge(span, next, viewport, -1.0)),
            "an edge is sliced at {next}"
        );
    }

    #[test]
    fn snap_rests_on_a_tab_boundary() {
        let widths = vec![100.0; 10];
        let viewport = 500.0;
        let next = snap_scroll_offset(&widths, TAB_GAP, viewport, 40.0);
        let bounds = tab_bounds(&widths, TAB_GAP);
        let aligned = next.abs() < 0.5
            || bounds.iter().any(|&(left, right)| {
                (next - left).abs() < 0.5 || (next - (right - viewport)).abs() < 0.5
            });
        assert!(aligned, "offset {next} is not on a tab boundary");
        assert!(
            (next - 40.0).abs() > 0.5,
            "a sliced offset should move, got {next}"
        );
        // Nearest-boundary snap may rest on a right-edge align; left-flush is only
        // a tie-break so two-finger scrolling is not yanked while moving.
        assert!(
            (next - 40.0).abs() <= 104.0,
            "snap should stay near the finger, got {next}"
        );
    }

    #[test]
    fn snap_near_start_keeps_a_partial_first_tab() {
        // Wider first tab (folder compare) + narrower neighbors. Settling while the
        // first tab is only partly on-screen used to snap to the second tab's left
        // edge and hide the first permanently from a left-flush preference.
        let widths = [180.0, 140.0, 140.0, 140.0, 140.0, 140.0, 140.0];
        let viewport = 400.0;
        let tab1_left = 180.0 + TAB_GAP;
        for offset in [40.0, 120.0, 150.0, tab1_left - 10.0] {
            let next = snap_scroll_offset(&widths, TAB_GAP, viewport, offset);
            assert!(
                next.abs() < 0.5,
                "partial first tab at {offset} must snap to start, got {next} (tab1_left={tab1_left})"
            );
        }
        // Once the first tab is fully off, settle on the nearest boundary (left or
        // right edge align) — not a distant left-flush yank.
        let past = tab1_left + 30.0;
        let next = snap_scroll_offset(&widths, TAB_GAP, viewport, past);
        let bounds = tab_bounds(&widths, TAB_GAP);
        let on_boundary = next.abs() < 0.5
            || bounds.iter().any(|&(left, right)| {
                (next - left).abs() < 0.5 || (next - (right - viewport).max(0.0)).abs() < 0.5
            });
        assert!(
            on_boundary && (next - past).abs() <= (past - tab1_left).abs() + 1.0,
            "past the first tab, snap should stay near the finger, got {next} from {past}"
        );
        let back = page_scroll_offset(&widths, TAB_GAP, viewport, tab1_left, -1.0);
        assert!(
            back < widths[0] - 0.5,
            "paging left from the second tab must not stay past the first, got {back}"
        );
        // A following settle snaps a partial first tab to the start.
        let settled = snap_scroll_offset(&widths, TAB_GAP, viewport, back.max(1.0));
        assert!(
            settled.abs() < 0.5,
            "settle after paging left must restore the first tab, got {settled} from {back}"
        );
    }

    #[test]
    fn revealing_a_right_hand_tab_keeps_the_left_edge_flush() {
        let widths = vec![100.0; 12];
        let viewport = 400.0;
        let bounds = tab_bounds(&widths, TAB_GAP);
        let active = 8;
        let next = reveal_scroll_offset(&widths, TAB_GAP, viewport, 0.0, active);
        let (a_left, a_right) = bounds[active];
        assert!(
            a_left >= next - 0.5 && a_right <= next + viewport + 0.5,
            "active tab not fully visible at {next}"
        );
        let left_flush =
            next.abs() < 0.5 || bounds.iter().any(|&(left, _)| (next - left).abs() < 0.5);
        assert!(
            left_flush,
            "reveal left a blank stub at the left edge, offset {next}"
        );
    }

    #[test]
    fn revealing_the_last_tab_keeps_the_end_stop() {
        let widths = vec![100.0; 12];
        let viewport = 400.0;
        let content = strip_content_width(&widths, TAB_GAP);
        let max_off = content - viewport;
        let next = reveal_scroll_offset(&widths, TAB_GAP, viewport, 0.0, widths.len() - 1);
        assert!(
            (next - max_off).abs() < 0.5,
            "last tab should sit at the end, got {next} want {max_off}"
        );
    }

    #[test]
    fn a_settled_flick_rests_on_a_tab_boundary() {
        let widths = vec![100.0; 6];
        let viewport = 250.0;
        let next = snap_scroll_offset(&widths, TAB_GAP, viewport, 40.0);
        assert!((next - 40.0).abs() > 0.5 || next == 0.0, "{next}");
        let bounds = tab_bounds(&widths, TAB_GAP);
        let on_boundary = bounds.iter().any(|&(left, right)| {
            (next - left).abs() < 0.5 || (next - (right - viewport)).abs() < 0.5
        }) || next < 0.5
            || (next - (strip_content_width(&widths, TAB_GAP) - viewport)).abs() < 0.5;
        assert!(on_boundary, "settled offset {next} is mid-tab");
    }

    #[test]
    fn snap_prefers_the_nearest_boundary_over_a_distant_left_flush() {
        // From 170, right-edge align of tab 3 is at 162 (dist 8); next left-flush
        // is at 208 (dist 38). Prefer the short settle so right-scroll does not yank.
        let widths = vec![100.0; 10];
        let viewport = 250.0;
        let offset = 170.0;
        let next = snap_scroll_offset(&widths, TAB_GAP, viewport, offset);
        let right_align = 3.0 * (100.0 + TAB_GAP) + 100.0 - viewport; // 162
        assert!(
            (next - right_align).abs() < 0.5,
            "nearest right-edge align expected {right_align}, got {next} from {offset}"
        );
    }

    #[test]
    fn paging_does_not_move_past_either_end() {
        let widths = vec![100.0; 4];
        assert_eq!(page_scroll_offset(&widths, TAB_GAP, 800.0, 12.0, -1.0), 0.0);
        let wide = vec![100.0; 10];
        let content = strip_content_width(&wide, TAB_GAP);
        let end = page_scroll_offset(&wide, TAB_GAP, 200.0, content, 1.0);
        assert!(
            (end - (content - 200.0)).abs() < 0.5,
            "{end} content {content}"
        );
        assert_eq!(page_scroll_offset(&wide, TAB_GAP, 200.0, 80.0, 0.0), 80.0);
    }

    #[test]
    fn readable_width_keeps_a_title_and_never_drops_below_the_minimum() {
        assert_eq!(readable_tab_width(68.0, 20.0), TAB_MIN);
        assert!((readable_tab_width(68.0, 80.0) - 148.0).abs() < 0.01);
        assert_eq!(readable_tab_width(f32::NAN, 40.0), TAB_MIN);
        assert_eq!(readable_tab_width(80.0, f32::NAN), TAB_MIN);
        let floor = readable_tab_width(90.0, 120.0);
        let mins = [floor, floor, floor];
        let laid = layout_strip(&[200.0, 200.0, 200.0], 400.0, TAB_GAP, &mins, None);
        assert!(laid.scrolls);
        assert!(laid.widths.iter().all(|w| (*w - floor).abs() < 0.01));
    }

    #[test]
    fn empty_and_zero_viewport_are_safe() {
        assert!(layout_strip(&[], 1200.0, TAB_GAP, &[], None)
            .widths
            .is_empty());
        let laid = layout_strip(&[140.0], 0.0, TAB_GAP, &uniform_mins(1), None);
        assert_eq!(laid.widths, vec![TAB_MIN]);
        assert!(laid.scrolls);
        let laid = layout_strip(&[140.0], f32::NAN, TAB_GAP, &uniform_mins(1), Some(0));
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

        let overflow = layout_strip(&preferred, 260.0, TAB_GAP, &uniform_mins(3), None);
        assert_eq!(overflow.widths, vec![TAB_MIN; 3]);
        assert!(overflow.scrolls);
    }

    #[test]
    fn per_tab_floors_survive_overflow_instead_of_the_narrowest() {
        // A two-sided compare floor must not collapse to a single-file neighbor's min.
        let preferred = [200.0, 120.0, 200.0];
        let mins = [160.0, TAB_MIN, 160.0];
        let laid = layout_strip(&preferred, 280.0, TAB_GAP, &mins, Some(0));
        assert!(laid.scrolls, "{laid:?}");
        assert!((laid.widths[0] - 160.0).abs() < 0.5, "{:?}", laid.widths);
        assert!((laid.widths[1] - TAB_MIN).abs() < 0.5, "{:?}", laid.widths);
        assert!((laid.widths[2] - 160.0).abs() < 0.5, "{:?}", laid.widths);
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
            let laid = layout_strip(&preferred, 800.0, TAB_GAP, &uniform_mins(200), Some(10));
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
        let laid = layout_strip(&preferred, 400.0, TAB_GAP, &uniform_mins(3), Some(1));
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
    fn vertical_paging_moves_about_one_page_of_rows() {
        let next = page_scroll_offset_1d(20, 32.0, 3.0, 200.0, 0.0, 1.0);
        assert!(next > 50.0, "{next}");
        assert!(next < 200.0, "{next}");
        let back = page_scroll_offset_1d(20, 32.0, 3.0, 200.0, next, -1.0);
        assert!(back < next - 0.5, "{back} from {next}");
    }

    #[test]
    fn vertical_snap_rests_on_a_row_boundary() {
        let row = 30.0;
        let gap = 2.0;
        let next = snap_scroll_offset_1d(12, row, gap, 160.0, 25.0);
        let stride = row + gap;
        let on_row = (next / stride).fract().abs() < 0.02
            || ((next + 160.0) / stride).fract().abs() < 0.02
            || next < 0.5;
        assert!(
            on_row || (next - 25.0).abs() > 0.5,
            "snap should leave a mid-row offset, got {next}"
        );
        let aligned = (0..12).any(|i| {
            let top = i as f32 * stride;
            (next - top).abs() < 0.5 || (next - (top + row - 160.0)).abs() < 0.5
        }) || next < 0.5;
        assert!(aligned, "offset {next} is not on a row stop");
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
