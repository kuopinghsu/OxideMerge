//! Image comparison: per-pixel differences, block highlighting and diff regions.

use image::RgbaImage;

pub struct ImageDiff {
    pub width: u32,
    pub height: u32,
    /// Whether each pixel differs, row by row: what the blocks are worked out from, kept to
    /// mark the pixels themselves.
    pub mask: Vec<bool>,
    pub diff_pixels: u64,
    /// Bounding rectangles (x, y, w, h) of connected differing regions, in pixels.
    pub regions: Vec<[u32; 4]>,
    threshold: u8,
    /// The row of the second image that goes with each row of the first, where they were lined up.
    partner: Option<Vec<Option<u32>>>,
}

impl ImageDiff {
    /// Gives `each` the pixels `columns` of row `y` of a picture of how far the images that were
    /// compared are apart: gray where they are the same, red where they differ, magenta where one
    /// has no pixel.
    pub fn colors(
        &self,
        images: &[&RgbaImage],
        y: u32,
        columns: std::ops::Range<u32>,
        mut each: impl FnMut([u8; 4]),
    ) {
        for x in columns {
            each(match (&self.partner, images) {
                (Some(partner), [a, b]) => {
                    let row = partner.get(y as usize).copied().flatten();
                    let other = row.and_then(|row| pixel(b, x, row));
                    match (pixel(a, x, y), other) {
                        (Some(a), Some(b)) => diff_color(a, b, self.threshold),
                        _ => [255, 0, 255, 255],
                    }
                }
                _ => {
                    let at = |i: usize| images.get(i).and_then(|img| pixel(img, x, y));
                    let first = at(0);
                    let (d, v) = apart_from_first(images, first, x, y, self.threshold);
                    match (first, at(images.len().max(1) - 1)) {
                        (Some(a), Some(_)) => shade(a, d, v),
                        _ => [255, 0, 255, 255],
                    }
                }
            });
        }
    }
}

fn pixel(img: &RgbaImage, x: u32, y: u32) -> Option<[u8; 4]> {
    if x < img.width() && y < img.height() {
        Some(img.get_pixel(x, y).0)
    } else {
        None
    }
}

fn differs(a: Option<[u8; 4]>, b: Option<[u8; 4]>, threshold: u8) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a
            .iter()
            .zip(b.iter())
            .any(|(x, y)| x.abs_diff(*y) > threshold),
        (None, None) => false,
        _ => true,
    }
}

/// Magnitude only, using the same canvas and exact RGBA pixel comparison as the image view.
/// Avoid allocating the full mask, region map and diff image for a folder row.
pub fn exact_pixel_counts(
    a: &RgbaImage,
    b: &RgbaImage,
    cancel: &std::sync::atomic::AtomicBool,
) -> Option<(u64, u64)> {
    use std::sync::atomic::Ordering;
    let width = a.width().max(b.width());
    let height = a.height().max(b.height());
    let mut changed = 0;
    for y in 0..height {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        for x in 0..width {
            changed += u64::from(differs(pixel(a, x, y), pixel(b, x, y), 0));
        }
    }
    Some((changed, u64::from(width) * u64::from(height)))
}

/// The most a channel of two pixels differs; all of it where only one image has the pixel.
fn apart(a: Option<[u8; 4]>, b: Option<[u8; 4]>) -> u8 {
    match (a, b) {
        (Some(a), Some(b)) => (0..4).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0),
        (None, None) => 0,
        _ => 255,
    }
}

/// How red the difference image shows the least difference there can be, of 255.
const FAINTEST: u8 = 96;

pub fn compare(images: &[&RgbaImage], threshold: u8, block_size: u32) -> ImageDiff {
    let width = images.iter().map(|i| i.width()).max().unwrap_or(0);
    let height = images.iter().map(|i| i.height()).max().unwrap_or(0);
    let mut mask = Vec::with_capacity(width as usize * height as usize);
    let mut diff_pixels = 0u64;
    // Marked as the pixels are compared: going over the mask again for them takes as long as
    // a sixth of the comparison of two large images.
    let mut blocks = Blocks::new(width, height, finest_block(block_size));
    for y in 0..height {
        for x in 0..width {
            let (d, _) = apart_from_first(images, pixel(images[0], x, y), x, y, threshold);
            mask.push(d);
            if d {
                diff_pixels += 1;
                blocks.mark(x, y);
            }
        }
    }
    let regions = group_blocks(blocks, width, height, block_size);
    ImageDiff {
        width,
        height,
        mask,
        diff_pixels,
        regions,
        threshold,
        partner: None,
    }
}

/// Whether any image differs from the first at a place, and by how much at most: of three images
/// the middle one may be the only one that does. Most pixels are the same in every image, and
/// those are passed over at once.
fn apart_from_first(
    images: &[&RgbaImage],
    first: Option<[u8; 4]>,
    x: u32,
    y: u32,
    threshold: u8,
) -> (bool, u8) {
    let (mut d, mut v) = (false, 0u8);
    for img in images.iter().skip(1) {
        let p = pixel(img, x, y);
        if p != first {
            d |= differs(first, p, threshold);
            v = v.max(apart(first, p));
        }
    }
    (d, v)
}

/// The comparison of two images whose rows were lined up first: see [`compare_aligned`].
pub struct AlignedDiff {
    /// As [`compare`] makes it, on the first image: its mask is that image's differing
    /// pixels; its regions are each region's box on the first image, or on the second where
    /// the region has no rows of the first; its difference image is of the first image and
    /// the rows of the second lined up with them.
    pub diff: ImageDiff,
    /// Each image's differing pixels, where they are in it, row by row.
    pub masks: [Vec<bool>; 2],
    /// Each region's box on each image, round its differing pixels there; `None` where the
    /// region has no rows of that image.
    pub panes: Vec<[Option<[u32; 4]>; 2]>,
    /// How many pixels of each region differ.
    pub pixels: Vec<u64>,
}

/// The fewest rows content may move up or down, beyond the difference in height, for it to
/// be lined up: see [`compare_aligned`]. Taller images may move a sixteenth of their height,
/// up to [`ALIGN_MAX_SLACK`].
const ALIGN_SLACK: usize = 64;

/// The most rows content may move up or down beyond the difference in height: more would
/// make lining up the rows of a tall image slow.
const ALIGN_MAX_SLACK: usize = 256;

/// The most columns of a row looked at to tell how alike two rows are.
const ALIGN_SAMPLES: usize = 128;

/// The most rows × moves weighed in lining up rows, each move costing up to
/// [`ALIGN_SAMPLES`] pixels compared; past it, rows are not lined up.
const ALIGN_MAX_CELLS: usize = 6_000_000;

/// Compares two images of the same width with their rows lined up first, as a text compare
/// lines up lines, so content that only moved up or down is not a difference. Rows need not
/// be the same to be lined up, only alike: text drawn again, a shade off, still pairs with
/// its row. Of the ways to pair the rows, the one taken leaves the fewest pixels differing,
/// a row left without a partner counting as half its pixels. Paired rows are compared pixel
/// by pixel; of a row only one image has, what stands out from its background differs, or
/// the whole row where it is all one color.
/// `None` for images of different widths, whose rows cannot be the same, or too tall to
/// line up.
pub fn compare_aligned(
    a: &RgbaImage,
    b: &RgbaImage,
    threshold: u8,
    block_size: u32,
) -> Option<AlignedDiff> {
    if a.width() != b.width() {
        return None;
    }
    let w = a.width();
    let pairs = line_up_rows(a, b, threshold)?;
    // The rows side by side: a row of each image, or of one where the other has none; rows
    // with every pixel the same need no compare.
    let rows: Vec<(Option<u32>, Option<u32>, bool)> = pairs
        .into_iter()
        .map(|(ya, yb)| {
            let same = match (ya, yb) {
                (Some(ya), Some(yb)) => row_bytes(a, ya) == row_bytes(b, yb),
                _ => false,
            };
            (ya, yb, same)
        })
        .collect();
    let n = rows.len() as u32;
    let mut aligned = vec![false; w as usize * rows.len()];
    for (r, &(ya, yb, same)) in rows.iter().enumerate() {
        let line = &mut aligned[r * w as usize..(r + 1) * w as usize];
        match (ya, yb) {
            _ if same => {}
            (Some(ya), Some(yb)) => {
                for (x, d) in (0..w).zip(line.iter_mut()) {
                    *d = differs(
                        Some(a.get_pixel(x, ya).0),
                        Some(b.get_pixel(x, yb).0),
                        threshold,
                    );
                }
            }
            // A row only one image has: what is on it, set off from its background, as a
            // line only one text has. A row of one color, a gap that was added or taken out,
            // is all of it.
            (Some(y), None) => one_sided(a, y, threshold, line),
            (None, Some(y)) => one_sided(b, y, threshold, line),
            (None, None) => {}
        }
    }
    let mut masks = [a, b].map(|img| vec![false; w as usize * img.height() as usize]);
    let mut panes = Vec::new();
    let mut pixels = Vec::new();
    let mut boxes = Vec::new();
    for [rx, ry, rw, rh] in group(&aligned, w, n, block_size) {
        let mut pane: [Option<[u32; 4]>; 2] = [None, None];
        let mut count = 0u64;
        for r in ry..ry + rh {
            let (ya, yb, _) = rows[r as usize];
            for x in rx..rx + rw {
                if !aligned[(r * w + x) as usize] {
                    continue;
                }
                count += 1;
                for (p, y) in [ya, yb].into_iter().enumerate() {
                    let Some(y) = y else { continue };
                    masks[p][(y * w + x) as usize] = true;
                    pane[p] = Some(match pane[p] {
                        None => [x, y, x, y],
                        Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
                    });
                }
            }
        }
        let pane = pane.map(|b| b.map(|[x0, y0, x1, y1]| [x0, y0, x1 - x0 + 1, y1 - y0 + 1]));
        let Some(shared) = pane[0].or(pane[1]) else {
            continue;
        };
        boxes.push(shared);
        panes.push(pane);
        pixels.push(count);
    }
    // The difference image is of the first image, with the second's rows lined up with its.
    let mut partner = vec![None; a.height() as usize];
    for &(ya, yb, _) in &rows {
        if let Some(ya) = ya {
            partner[ya as usize] = yb;
        }
    }
    let diff_pixels = aligned.iter().filter(|d| **d).count() as u64;
    Some(AlignedDiff {
        diff: ImageDiff {
            width: w,
            height: a.height(),
            mask: masks[0].clone(),
            diff_pixels,
            regions: boxes,
            threshold,
            partner: Some(partner),
        },
        masks,
        panes,
        pixels,
    })
}

/// Marks in `line` the pixels of row `y` of `img`, a row the other image has not, that stand
/// out from the row's most common color; all of them for a row of one color.
fn one_sided(img: &RgbaImage, y: u32, threshold: u8, line: &mut [bool]) {
    let mut counts: std::collections::HashMap<[u8; 4], u32> = std::collections::HashMap::new();
    for x in 0..img.width() {
        *counts.entry(img.get_pixel(x, y).0).or_default() += 1;
    }
    let background = counts.into_iter().max_by_key(|&(_, n)| n).map(|(p, _)| p);
    let mut any = false;
    for (x, d) in (0..img.width()).zip(line.iter_mut()) {
        *d = differs(Some(img.get_pixel(x, y).0), background, threshold);
        any |= *d;
    }
    if !any {
        line.fill(true);
    }
}

/// The color of the picture of the difference where the first image is `a` and another is `b`.
fn diff_color(a: [u8; 4], b: [u8; 4], threshold: u8) -> [u8; 4] {
    let (a, b) = (Some(a), Some(b));
    shade(a.unwrap_or_default(), differs(a, b, threshold), apart(a, b))
}

/// The color for a pixel `a` that differs or not, by `v` at most.
fn shade(a: [u8; 4], differs: bool, v: u8) -> [u8; 4] {
    if differs {
        // From a clear red for the least difference to a full one for the most: one shade off is
        // as much a difference as any, and in proportion alone it would be lost in the white.
        let rest = 255 - FAINTEST - (v as u32 * (255 - FAINTEST as u32) / 255) as u8;
        [255, rest, rest, 255]
    } else {
        let g = ((a[0] as u32 + a[1] as u32 + a[2] as u32) / 3) as u8;
        let g = 128 + g / 2;
        [g, g, g, 255]
    }
}

/// The block size that picks one for each comparison: see [`group`].
pub const AUTO_BLOCK: u32 = 0;

/// The block sizes [`AUTO_BLOCK`] tries, smallest first.
const AUTO_BLOCKS: [u32; 4] = [4, 8, 16, 32];

/// The most regions [`AUTO_BLOCK`] settles for: past it, a larger block is tried.
const AUTO_MAX_REGIONS: usize = 150;

/// The regions of the pixels set in `mask`, a `w` × `h` image's: blocks of `block_size`
/// pixels with one set join those beside them. [`AUTO_BLOCK`] takes the smallest of
/// [`AUTO_BLOCKS`] that makes no more than [`AUTO_MAX_REGIONS`]: small blocks keep apart
/// changes that lie close together, as controls on a screenshot, but where changes are
/// everywhere, as text drawn again, they make too many regions to tell apart.
fn group(mask: &[bool], w: u32, h: u32, block_size: u32) -> Vec<[u32; 4]> {
    let mut blocks = Blocks::new(w, h, finest_block(block_size));
    for (y, row) in mask.chunks(w.max(1) as usize).enumerate() {
        for (x, _) in row.iter().enumerate().filter(|(_, d)| **d) {
            blocks.mark(x as u32, y as u32);
        }
    }
    group_blocks(blocks, w, h, block_size)
}

/// The size of the blocks marked first: `block_size`, or the smallest [`AUTO_BLOCK`] tries.
fn finest_block(block_size: u32) -> u32 {
    if block_size == AUTO_BLOCK {
        AUTO_BLOCKS[0]
    } else {
        block_size.max(1)
    }
}

// Each size [`AUTO_BLOCK`] tries is made of blocks of the one before, two by two.
const _: () = {
    let mut i = 1;
    while i < AUTO_BLOCKS.len() {
        assert!(AUTO_BLOCKS[i] == 2 * AUTO_BLOCKS[i - 1]);
        i += 1;
    }
};

/// [`group`] of blocks already marked at [`finest_block`]: each larger size [`AUTO_BLOCK`]
/// tries is made from the one before, without going over the pixels again.
fn group_blocks(mut blocks: Blocks, w: u32, h: u32, block_size: u32) -> Vec<[u32; 4]> {
    let mut found = regions(&blocks.set, blocks.bx, blocks.by, blocks.bs, w, h);
    if block_size == AUTO_BLOCK {
        for _ in &AUTO_BLOCKS[1..] {
            if found.len() <= AUTO_MAX_REGIONS {
                break;
            }
            blocks = blocks.doubled(w, h);
            found = regions(&blocks.set, blocks.bx, blocks.by, blocks.bs, w, h);
        }
    }
    found
}

/// Which blocks of `bs` × `bs` pixels of a `w` × `h` image hold a pixel set: `bx` × `by` of
/// them, row by row.
struct Blocks {
    bs: u32,
    bx: u32,
    by: u32,
    set: Vec<bool>,
}

impl Blocks {
    fn new(w: u32, h: u32, bs: u32) -> Self {
        let (bx, by) = (w.div_ceil(bs).max(1), h.div_ceil(bs).max(1));
        Blocks {
            bs,
            bx,
            by,
            set: vec![false; (bx * by) as usize],
        }
    }

    /// Marks the block of pixel (`x`, `y`).
    fn mark(&mut self, x: u32, y: u32) {
        self.set[((y / self.bs) * self.bx + x / self.bs) as usize] = true;
    }

    /// The same pixels in blocks twice as wide and as tall, each of four of these.
    fn doubled(&self, w: u32, h: u32) -> Self {
        let mut out = Blocks::new(w, h, self.bs * 2);
        for (i, _) in self.set.iter().enumerate().filter(|(_, s)| **s) {
            let (x, y) = (i as u32 % self.bx, i as u32 / self.bx);
            out.set[((y / 2) * out.bx + x / 2) as usize] = true;
        }
        out
    }
}

fn regions(blocks: &[bool], bx: u32, by: u32, bs: u32, w: u32, h: u32) -> Vec<[u32; 4]> {
    let mut seen = vec![false; blocks.len()];
    let mut out = Vec::new();
    for start in 0..blocks.len() {
        if !blocks[start] || seen[start] {
            continue;
        }
        let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
        let mut stack = vec![start];
        seen[start] = true;
        while let Some(i) = stack.pop() {
            let (x, y) = (i as u32 % bx, i as u32 / bx);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
            let mut visit = |nx: i64, ny: i64| {
                if nx >= 0 && ny >= 0 && (nx as u32) < bx && (ny as u32) < by {
                    let j = (ny as u32 * bx + nx as u32) as usize;
                    if blocks[j] && !seen[j] {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            };
            for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                visit(x as i64 + dx, y as i64 + dy);
            }
        }
        let px = x0 * bs;
        let py = y0 * bs;
        let pw = ((x1 + 1) * bs).min(w) - px;
        let ph = ((y1 + 1) * bs).min(h) - py;
        out.push([px, py, pw, ph]);
    }
    out.sort_by_key(|r| (r[1], r[0]));
    out
}

/// The bytes of row `y` of `img`.
fn row_bytes(img: &RgbaImage, y: u32) -> &[u8] {
    let row = img.width() as usize * 4;
    &img.as_raw()[y as usize * row..(y as usize + 1) * row]
}

/// The rows of `a` and `b` paired, top to bottom: a row of each, or of one where the other
/// has none. Weighs every way of pairing them with content moved at most [`ALIGN_SLACK`]
/// rows (or a sixteenth of the height, up to [`ALIGN_MAX_SLACK`]) beyond the difference in
/// height, and takes the one
/// with the fewest sampled pixels differing, a row without a partner costing half a row.
/// `None` when that is too much to weigh.
fn line_up_rows(
    a: &RgbaImage,
    b: &RgbaImage,
    threshold: u8,
) -> Option<Vec<(Option<u32>, Option<u32>)>> {
    let (na, nb) = (a.height() as usize, b.height() as usize);
    let w = a.width() as usize;
    let step = w.div_ceil(ALIGN_SAMPLES).max(1);
    let columns: Vec<usize> = (0..w).step_by(step).collect();
    let sample = |img: &RgbaImage| -> Vec<u32> {
        (0..img.height())
            .flat_map(|y| {
                columns
                    .iter()
                    .map(move |&x| u32::from_ne_bytes(img.get_pixel(x as u32, y).0))
            })
            .collect()
    };
    let (sa, sb) = (sample(a), sample(b));
    let k = columns.len();
    let slack = ALIGN_SLACK.max(na.max(nb) / 16).min(ALIGN_MAX_SLACK);
    // Moves j - i from `lo` to `hi` are weighed.
    let lo = -(slack as isize) + (nb as isize - na as isize).min(0);
    let hi = slack as isize + (nb as isize - na as isize).max(0);
    let band = (hi - lo + 1) as usize;
    if (na + 1).saturating_mul(band) > ALIGN_MAX_CELLS {
        return None;
    }
    let gap = (k as u32).div_ceil(2).max(1);
    let differ = |i: usize, j: usize| -> u32 {
        let (ra, rb) = (&sa[i * k..(i + 1) * k], &sb[j * k..(j + 1) * k]);
        let pairs = ra.iter().zip(rb);
        // At no threshold a pixel differs when any byte does: one compare of the four.
        if threshold == 0 {
            return pairs.filter(|(p, q)| p != q).count() as u32;
        }
        pairs
            .filter(|(p, q)| differs(Some(p.to_ne_bytes()), Some(q.to_ne_bytes()), threshold))
            .count() as u32
    };
    // cost[i][d]: least cost of pairing the first i rows of `a` with the first i + lo + d of
    // `b`; how[i][d] the last step: 0 paired, 1 a row of `a` alone, 2 a row of `b` alone.
    const NONE: u32 = u32::MAX;
    let mut cost = vec![NONE; (na + 1) * band];
    let mut how = vec![0u8; (na + 1) * band];
    for i in 0..=na {
        for d in 0..band {
            let j = i as isize + lo + d as isize;
            if j < 0 || j > nb as isize {
                continue;
            }
            let j = j as usize;
            let at = i * band + d;
            if i == 0 && j == 0 {
                cost[at] = 0;
                continue;
            }
            let mut best = (NONE, 0u8);
            // Paired: from (i - 1, j - 1), the same move.
            if i > 0 && j > 0 {
                let c = cost[(i - 1) * band + d];
                if c != NONE {
                    best = (c + differ(i - 1, j - 1), 0);
                }
            }
            // A row of `a` alone: from (i - 1, j), one move more.
            if i > 0 && d + 1 < band {
                let c = cost[(i - 1) * band + d + 1];
                if c != NONE && c + gap < best.0 {
                    best = (c + gap, 1);
                }
            }
            // A row of `b` alone: from (i, j - 1), one move less.
            if j > 0 && d > 0 {
                let c = cost[at - 1];
                if c != NONE && c + gap < best.0 {
                    best = (c + gap, 2);
                }
            }
            (cost[at], how[at]) = best;
        }
    }
    let end = (nb as isize - na as isize - lo) as usize;
    if cost[na * band + end] == NONE {
        return None;
    }
    let mut pairs = Vec::with_capacity(na.max(nb));
    let (mut i, mut d) = (na, end);
    loop {
        let j = (i as isize + lo + d as isize) as usize;
        if i == 0 && j == 0 {
            break;
        }
        match how[i * band + d] {
            0 => {
                pairs.push((Some(i as u32 - 1), Some(j as u32 - 1)));
                i -= 1;
            }
            1 => {
                pairs.push((Some(i as u32 - 1), None));
                i -= 1;
                d += 1;
            }
            _ => {
                pairs.push((None, Some(j as u32 - 1)));
                d -= 1;
            }
        }
    }
    pairs.reverse();
    Some(pairs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first_color(d: &ImageDiff, images: &[&RgbaImage]) -> [u8; 4] {
        let mut out = Vec::new();
        d.colors(images, 0, 0..1, |color| out.push(color));
        out[0]
    }

    /// The difference image shows one shade of difference in a red that can be seen, and
    /// the difference of the middle of three images as well as that of the last.
    #[test]
    fn the_least_difference_shows_and_the_middle_image_counts() {
        let px = |v: u8| RgbaImage::from_pixel(8, 8, image::Rgba([v, v, v, 255]));
        let (a, shade, far) = (px(100), px(101), px(255));
        let d = compare(&[&a, &shade], 0, 8);
        assert_eq!(first_color(&d, &[&a, &shade]), [255, 159, 159, 255]);
        // The middle image alone differs, and much: a full red.
        let d = compare(&[&a, &far, &a], 0, 8);
        assert_eq!(d.diff_pixels, 64);
        assert_eq!(first_color(&d, &[&a, &far, &a]), [255, 63, 63, 255]);
        // One pixel that differs is the only one marked, though its whole block is the area.
        let mut one = a.clone();
        one.put_pixel(3, 2, image::Rgba([0, 0, 0, 255]));
        let d = compare(&[&a, &one], 0, 8);
        let marked: Vec<usize> = (0..d.mask.len()).filter(|&i| d.mask[i]).collect();
        assert_eq!((marked, d.regions), (vec![2 * 8 + 3], vec![[0, 0, 8, 8]]));
        // Images that are the same have no difference at all.
        let d = compare(&[&a, &a], 0, 8);
        assert_eq!((d.diff_pixels, d.regions), (0, vec![]));
    }

    /// [`group`] as it was, going over the mask again for each block size: what it must match.
    fn group_by_rescanning(mask: &[bool], w: u32, h: u32, block_size: u32) -> Vec<[u32; 4]> {
        let by_size = |bs: u32| {
            let (bx, by) = (w.div_ceil(bs).max(1), h.div_ceil(bs).max(1));
            let mut blocks = vec![false; (bx * by) as usize];
            for (i, _) in mask.iter().enumerate().filter(|(_, d)| **d) {
                let (x, y) = (i as u32 % w.max(1), i as u32 / w.max(1));
                blocks[((y / bs) * bx + x / bs) as usize] = true;
            }
            regions(&blocks, bx, by, bs, w, h)
        };
        if block_size != AUTO_BLOCK {
            return by_size(block_size);
        }
        let mut found = Vec::new();
        for bs in AUTO_BLOCKS {
            found = by_size(bs);
            if found.len() <= AUTO_MAX_REGIONS {
                break;
            }
        }
        found
    }

    /// The blocks marked as the pixels are compared, and those made larger from them for
    /// [`AUTO_BLOCK`], make the same regions as going over the mask again for each size, at
    /// any size of image, block and density of changes.
    #[test]
    fn blocks_marked_while_comparing_make_the_regions_of_the_mask() {
        let mut seed = 7u64;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as u32
        };
        // Cases where the automatic size had to go past 4 and past 8 pixels.
        let mut stepped = [0; 2];
        for (w, h) in [
            (1, 1),
            (7, 5),
            (33, 17),
            (100, 64),
            (257, 129),
            (513, 40),
            (1200, 800),
        ] {
            // Out of 1000: none, a few, some, many, all; then a cluster and the far edges.
            for density in [0, 2, 10, 300, 1000, 1001, 1002] {
                // A large image only sparsely changed, which goes past 8-pixel blocks.
                if w > 600 && density != 2 {
                    continue;
                }
                let a = RgbaImage::from_pixel(w, h, image::Rgba([10, 20, 30, 255]));
                let mut b = a.clone();
                for y in 0..h {
                    for x in 0..w {
                        let set = match density {
                            1001 => {
                                (w / 3..w / 3 + 5).contains(&x) && (h / 2..h / 2 + 3).contains(&y)
                            }
                            1002 => x == w - 1 || y == h - 1,
                            d => next() % 1000 < d,
                        };
                        if set {
                            b.put_pixel(x, y, image::Rgba([200, 20, 30, 255]));
                        }
                    }
                }
                for bs in [1, 3, 4, 8, 16, 32, AUTO_BLOCK] {
                    let d = compare(&[&a, &b], 0, bs);
                    let want = group_by_rescanning(&d.mask, w, h, bs);
                    assert_eq!(d.regions, want, "{w}x{h}, {density}/1000, blocks {bs}");
                    assert_eq!(
                        group(&d.mask, w, h, bs),
                        want,
                        "{w}x{h}, {density}/1000, {bs}"
                    );
                    if bs == AUTO_BLOCK {
                        for (i, small) in [4, 8].into_iter().enumerate() {
                            let n = group_by_rescanning(&d.mask, w, h, small).len();
                            stepped[i] += usize::from(n > AUTO_MAX_REGIONS);
                        }
                    }
                }
            }
        }
        assert!(stepped.iter().all(|&n| n > 0), "{stepped:?}");
    }

    /// A striped image, each row its own shade with a white mark at its own place, so that
    /// every row can be told apart.
    fn stripes(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            if x == y % w {
                image::Rgba([255, 255, 255, 255])
            } else {
                image::Rgba([(y * 3) as u8, 0, 0, 255])
            }
        })
    }

    /// Rows taken out near the top move everything below them up: lined up, only those rows
    /// and a pixel that really changed differ, each in its own place on each image.
    #[test]
    fn lined_up_rows_leave_out_what_only_moved() {
        let a = stripes(32, 64);
        // `b` is `a` without rows 2 to 7, and one pixel changed far below them.
        let mut b = RgbaImage::new(32, 58);
        for y in 0..58 {
            let from = if y < 2 { y } else { y + 6 };
            for x in 0..32 {
                b.put_pixel(x, y, *a.get_pixel(x, from));
            }
        }
        b.put_pixel(20, 40, image::Rgba([1, 2, 3, 255]));
        // Compared where they are, nearly everything below row 2 differs.
        assert!(compare(&[&a, &b], 0, 8).diff_pixels > 32 * 50);
        let d = compare_aligned(&a, &b, 0, 8).unwrap();
        // Of the rows only `a` has, their marks, not their background, differ.
        assert_eq!(d.diff.diff_pixels, 6 + 1);
        assert_eq!(
            d.panes,
            vec![
                // The rows only `a` has: none of them are in `b`.
                [Some([2, 2, 6, 6]), None],
                // The changed pixel, at row 46 of `a` and row 40 of `b`.
                [Some([20, 46, 1, 1]), Some([20, 40, 1, 1])],
            ]
        );
        assert_eq!(d.pixels, vec![6, 1]);
        assert!(d.masks[0][46 * 32 + 20] && d.masks[1][40 * 32 + 20]);
        assert_eq!(d.masks[1].iter().filter(|m| **m).count(), 1);
        // A row of one color taken out, a gap, differs whole.
        let gap = RgbaImage::from_pixel(32, 10, image::Rgba([9, 9, 9, 255]));
        let shorter = RgbaImage::from_pixel(32, 9, image::Rgba([9, 9, 9, 255]));
        let d = compare_aligned(&gap, &shorter, 0, 8).unwrap();
        assert_eq!((d.diff.diff_pixels, d.panes.len()), (32, 1));
        // Images of different widths have no rows in common.
        assert!(compare_aligned(&a, &stripes(31, 64), 0, 8).is_none());
    }

    /// Rows that moved and were drawn again a little differently, as text in a screenshot
    /// taken again, are lined up by how alike they are, not only when they are the same.
    #[test]
    fn rows_alike_but_not_the_same_are_lined_up() {
        let a = stripes(32, 64);
        // `b`: three rows added at the top, and one pixel of every row a shade off.
        let mut b = RgbaImage::from_pixel(32, 67, image::Rgba([0, 90, 0, 255]));
        for y in 0..64 {
            for x in 0..32 {
                let mut p = *a.get_pixel(x, y);
                if x == 31 {
                    p.0[1] = 7;
                }
                b.put_pixel(x, y + 3, p);
            }
        }
        let d = compare_aligned(&a, &b, 0, 8).unwrap();
        // The added rows, and the pixel a shade off on each row: not every pixel below.
        assert_eq!(d.diff.diff_pixels, 3 * 32 + 64);
        assert!(compare(&[&a, &b], 0, 8).diff_pixels > 32 * 60);
    }

    /// The automatic block size keeps close changes apart where there are few, and joins
    /// them where there are too many to tell apart.
    #[test]
    fn auto_block_size_takes_the_smallest_that_makes_few_regions() {
        let bg = image::Rgba([255, 255, 255, 255]);
        let a = RgbaImage::from_pixel(64, 64, bg);
        // Two marks 6 pixels apart: blocks of 4 keep them apart, blocks of 8 join them.
        let mut few = a.clone();
        few.put_pixel(1, 1, image::Rgba([0, 0, 0, 255]));
        few.put_pixel(9, 1, image::Rgba([0, 0, 0, 255]));
        assert_eq!(compare(&[&a, &few], 0, AUTO_BLOCK).regions.len(), 2);
        assert_eq!(compare(&[&a, &few], 0, 8).regions.len(), 1);
        // A mark every 8 pixels of a wider image: too many regions apart, so larger blocks.
        let wide = RgbaImage::from_pixel(256, 64, bg);
        let mut many = wide.clone();
        for y in (0..64).step_by(8) {
            for x in (0..256).step_by(8) {
                many.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
            }
        }
        assert_eq!(compare(&[&wide, &many], 0, 4).regions.len(), 256);
        assert!(compare(&[&wide, &many], 0, AUTO_BLOCK).regions.len() <= AUTO_MAX_REGIONS);
    }

    #[test]
    fn image_diff() {
        let a = RgbaImage::from_pixel(32, 32, image::Rgba([0, 0, 0, 255]));
        let mut b = a.clone();
        b.put_pixel(5, 5, image::Rgba([255, 0, 0, 255]));
        b.put_pixel(30, 30, image::Rgba([255, 0, 0, 255]));
        let d = compare(&[&a, &b], 0, 8);
        assert_eq!(d.diff_pixels, 2);
        assert_eq!(d.regions.len(), 2);
    }
}
