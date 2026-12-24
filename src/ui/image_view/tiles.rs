//! Pictures of any size on the screen. A small one is one texture. A larger one, which the graphics
//! card may not take whole, is cut into tiles that are made when they come into view, no finer than
//! they are drawn, and dropped when others need the room.
use super::IMAGE_TEXTURE;
use egui::emath::GuiRounding;
use egui::{pos2, Color32, ColorImage, Mesh, Rect, Shape, TextureHandle};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;

/// The longest side of a picture that is one texture.
const WHOLE: usize = 4096;
/// The side of a tile, in pixels of the texture.
const TILE: usize = 1024;
/// Pixels of the tiles beside it that a tile has around it, so that no seam shows where they meet.
const EDGE: usize = 2;
/// The bytes of tiles kept for a picture that are not in view.
const KEPT: usize = 128 << 20;

/// Where the pixels of a picture come from.
pub trait Pixels: Sync {
    fn size(&self) -> [usize; 2];
    /// Adds the pixels `columns` of row `y` to `out`.
    fn row(&self, y: usize, columns: Range<usize>, out: &mut Vec<Color32>);
}

impl Pixels for image::RgbaImage {
    fn size(&self) -> [usize; 2] {
        [self.width() as usize, self.height() as usize]
    }

    fn row(&self, y: usize, columns: Range<usize>, out: &mut Vec<Color32>) {
        let row = y * self.width() as usize;
        let bytes = &self.as_raw()[(row + columns.start) * 4..(row + columns.end) * 4];
        let pixels = bytes.as_chunks::<4>().0.iter();
        out.extend(pixels.map(|&[r, g, b, a]| Color32::from_rgba_unmultiplied(r, g, b, a)));
    }
}

/// White where a pixel is marked and nothing elsewhere.
pub struct Mask<'a> {
    pub marked: &'a [bool],
    pub size: [usize; 2],
}

impl Pixels for Mask<'_> {
    fn size(&self) -> [usize; 2] {
        self.size
    }

    fn row(&self, y: usize, columns: Range<usize>, out: &mut Vec<Color32>) {
        let row = y * self.size[0];
        let marked = self.marked[row + columns.start..row + columns.end].iter();
        out.extend(marked.map(|&marked| match marked {
            true => Color32::WHITE,
            false => Color32::TRANSPARENT,
        }));
    }
}

/// Which part of a picture a tile is: one of its pixels is a square of `1 << level` pixels of the
/// picture a side.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Place {
    level: u32,
    column: usize,
    row: usize,
}

struct Tile {
    texture: TextureHandle,
    /// The pass it was last drawn in.
    used: Cell<u64>,
}

/// The textures of one picture made so far.
pub struct Picture {
    name: String,
    tiles: RefCell<HashMap<Place, Tile>>,
}

impl Picture {
    pub fn new(name: String) -> Picture {
        Picture {
            name,
            tiles: RefCell::default(),
        }
    }

    /// Forgets the textures, as when the picture is another one.
    pub fn clear(&mut self) {
        self.tiles.get_mut().clear();
    }

    /// Draws the part `uv` of the picture, in fractions of its size, over `area`.
    pub fn draw(
        &self,
        painter: &egui::Painter,
        area: Rect,
        uv: Rect,
        tint: Color32,
        pixels: &dyn Pixels,
    ) {
        let [width, height] = pixels.size();
        let ctx = painter.ctx();
        let side = ctx.input(|i| i.max_texture_side).min(WHOLE);
        if width == 0 || height == 0 || !area.is_positive() {
            return;
        }
        let now = ctx.cumulative_pass_nr();
        let mut tiles = self.tiles.borrow_mut();
        let one = |level: u32, texture: egui::ImageData, place: Place| Tile {
            texture: ctx.load_texture(
                format!("{}-{level}-{}-{}", self.name, place.column, place.row),
                texture,
                IMAGE_TEXTURE,
            ),
            used: Cell::new(now),
        };
        if width.max(height) <= side {
            let place = Place {
                level: 0,
                column: 0,
                row: 0,
            };
            let tile = tiles
                .entry(place)
                .or_insert_with(|| one(0, whole(pixels).into(), place));
            painter.image(tile.texture.id(), area, uv, tint);
            return;
        }

        // On whole pixels of the screen, as a picture that is one texture is drawn: between them
        // its edges would be blurred.
        let area = area.round_to_pixels(ctx.pixels_per_point());
        // Points of the screen for a pixel of the picture, each way.
        let scale = egui::vec2(
            area.width() / (uv.width() * width as f32),
            area.height() / (uv.height() * height as f32),
        );
        let step = TILE.min(side - 2 * EDGE);
        let level = level_for(scale.max_elem() * ctx.pixels_per_point());
        let span = step << level;
        // The pixels of the picture that can be seen.
        let start = pos2(uv.min.x * width as f32, uv.min.y * height as f32);
        let seen = area.intersect(painter.clip_rect());
        if !seen.is_positive() {
            return;
        }
        let first = start + (seen.min - area.min) / scale;
        let last = start + (seen.max - area.min) / scale;
        let across = |from: f32, to: f32, size: usize| {
            let end = (to.ceil().max(0.0) as usize).min(size);
            (from.floor().max(0.0) as usize / span)..end.div_ceil(span)
        };
        let columns = across(first.x, last.x, width);
        let places: Vec<Place> = across(first.y, last.y, height)
            .flat_map(|row| columns.clone().map(move |column| (column, row)))
            .map(|(column, row)| Place { level, column, row })
            .collect();
        for place in places {
            let tile = tiles.entry(place).or_insert_with(|| {
                let image = tile(pixels, place, step);
                one(level, image.into(), place)
            });
            tile.used.set(now);
            let part = Part::of(place, step, [width, height]);
            // No more than the part asked for, which need not end where a tile does.
            let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            let limits = Rect::from_min_max(
                start,
                pos2(uv.max.x * width as f32, uv.max.y * height as f32),
            );
            let shown = part.inner.intersect(limits);
            if !shown.is_positive() {
                continue;
            }
            let on_screen = |p: egui::Pos2| area.min + (p - start) * scale;
            let in_tile = |p: egui::Pos2| {
                let at = (p - part.outer.min) / part.outer.size();
                (whole.min + at).clamp(whole.min, whole.max)
            };
            let mut mesh = Mesh::with_texture(tile.texture.id());
            mesh.add_rect_with_uv(
                Rect::from_min_max(on_screen(shown.min), on_screen(shown.max)),
                Rect::from_min_max(in_tile(shown.min), in_tile(shown.max)),
                tint,
            );
            painter.add(Shape::mesh(mesh));
        }
        drop_old(&mut tiles, now);
    }
}

/// Drops the tiles that were not drawn for the longest time until the others are few enough.
fn drop_old(tiles: &mut HashMap<Place, Tile>, now: u64) {
    let mut bytes: usize = tiles.values().map(|t| t.texture.byte_size()).sum();
    if bytes <= KEPT {
        return;
    }
    // What was drawn in the last pass may be drawn again in this one, by another pane.
    let old = tiles.iter().filter(|(_, tile)| tile.used.get() + 1 < now);
    let mut old: Vec<(u64, Place)> = old.map(|(place, tile)| (tile.used.get(), *place)).collect();
    old.sort_unstable_by_key(|(used, _)| *used);
    for (_, place) in old {
        if bytes <= KEPT {
            break;
        }
        if let Some(tile) = tiles.remove(&place) {
            bytes -= tile.texture.byte_size();
        }
    }
}

/// How many times a picture is halved when a pixel of it is `size` pixels of the screen.
fn level_for(size: f32) -> u32 {
    let level = (1.0 / size.max(f32::MIN_POSITIVE)).log2().floor();
    // Never coarser than one pixel for a picture of the largest size there can be.
    level.clamp(0.0, 31.0) as u32
}

/// The part of a picture that a tile shows, and the one its texture has.
struct Part {
    inner: Rect,
    outer: Rect,
    columns: Range<usize>,
    rows: Range<usize>,
}

impl Part {
    fn of(place: Place, step: usize, [width, height]: [usize; 2]) -> Part {
        let square = 1 << place.level;
        let span = step * square;
        let range = |at: usize, size: usize| {
            let (from, to) = (at * span, ((at + 1) * span).min(size));
            let edge = EDGE * square;
            (from..to, from.saturating_sub(edge)..(to + edge).min(size))
        };
        let (across, columns) = range(place.column, width);
        let (down, rows) = range(place.row, height);
        let rect = |x: &Range<usize>, y: &Range<usize>, end: [usize; 2]| {
            Rect::from_min_max(
                pos2(x.start as f32, y.start as f32),
                pos2(end[0] as f32, end[1] as f32),
            )
        };
        // The last square may stick out of the picture, and the texture has all of it.
        let whole = |r: &Range<usize>| r.start + (r.end - r.start).div_ceil(square) * square;
        Part {
            inner: rect(&across, &down, [across.end, down.end]),
            outer: rect(&columns, &rows, [whole(&columns), whole(&rows)]),
            columns,
            rows,
        }
    }
}

fn whole(pixels: &dyn Pixels) -> ColorImage {
    let size = pixels.size();
    let mut out = Vec::with_capacity(size[0] * size[1]);
    for y in 0..size[1] {
        pixels.row(y, 0..size[0], &mut out);
    }
    ColorImage::new(size, out)
}

/// The image of a tile: each pixel is the mean of a square of the picture. A coarse one is made of
/// very many pixels, so its rows are shared out among threads.
fn tile(pixels: &dyn Pixels, place: Place, step: usize) -> ColorImage {
    let part = Part::of(place, step, pixels.size());
    let square = 1 << place.level;
    let (columns, rows) = (part.columns, part.rows);
    let size = [columns.len().div_ceil(square), rows.len().div_ceil(square)];
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let share = size[1].div_ceil(threads).max(1) * square;
    let out = std::thread::scope(|scope| {
        let starts = rows.clone().step_by(share);
        let work = starts.map(|from| {
            let (columns, rows) = (columns.clone(), from..(from + share).min(rows.end));
            scope.spawn(move || means(pixels, columns, rows, square))
        });
        let work: Vec<_> = work.collect();
        let mut out = Vec::with_capacity(size[0] * size[1]);
        for part in work {
            match part.join() {
                Ok(part) => out.extend(part),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        out
    });
    ColorImage::new(size, out)
}

/// The means of the squares of `square` pixels a side in a part of a picture, row by row.
fn means(
    pixels: &dyn Pixels,
    columns: Range<usize>,
    rows: Range<usize>,
    square: usize,
) -> Vec<Color32> {
    let mut out = Vec::new();
    if square == 1 {
        for y in rows {
            pixels.row(y, columns.clone(), &mut out);
        }
        return out;
    }
    let mut line = Vec::with_capacity(columns.len());
    let mut sums = vec![[0u64; 4]; columns.len().div_ceil(square)];
    for top in rows.clone().step_by(square) {
        sums.fill([0; 4]);
        let down = top..(top + square).min(rows.end);
        for y in down.clone() {
            line.clear();
            pixels.row(y, columns.clone(), &mut line);
            for (sum, part) in sums.iter_mut().zip(line.chunks(square)) {
                for pixel in part {
                    for (sum, value) in sum.iter_mut().zip(pixel.to_array()) {
                        *sum += u64::from(value);
                    }
                }
            }
        }
        for (at, sum) in sums.iter().enumerate() {
            let across = square.min(columns.len() - at * square);
            let count = (across * down.len()) as u64;
            let [r, g, b, a] = sum.map(|sum| ((sum + count / 2) / count) as u8);
            out.push(Color32::from_rgba_premultiplied(r, g, b, a));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{vec2, Pos2};

    /// A picture that tells the place of a pixel by its color, in steps of 16 pixels.
    struct Places([usize; 2]);

    fn color(x: usize, y: usize) -> Color32 {
        let (x, y) = (x / 16, y / 16);
        Color32::from_rgb(x as u8, y as u8, (x / 256 * 16 + y / 256) as u8)
    }

    impl Pixels for Places {
        fn size(&self) -> [usize; 2] {
            self.0
        }

        fn row(&self, y: usize, columns: Range<usize>, out: &mut Vec<Color32>) {
            out.extend(columns.map(|x| color(x, y)));
        }
    }

    /// The textures there are after drawing `picture`, and what was drawn of them.
    fn drawn(
        ctx: &egui::Context,
        picture: &Picture,
        pixels: &dyn Pixels,
        (area, uv): (Rect, Rect),
        textures: &mut HashMap<egui::TextureId, ColorImage>,
    ) -> Vec<Mesh> {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 700.0))),
            max_texture_side: Some(2048),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let painter = ui.painter_at(ui.max_rect());
            picture.draw(&painter, area, uv, Color32::WHITE, pixels);
        });
        for (id, deltas) in &out.textures_delta.set {
            for delta in deltas.iter().filter(|delta| delta.pos.is_none()) {
                let egui::ImageData::Color(image) = &delta.image;
                assert!(image.width() <= 2048 && image.height() <= 2048);
                textures.insert(*id, image.as_ref().clone());
            }
        }
        for id in &out.textures_delta.free {
            textures.remove(id);
        }
        out.textures_delta.clear();
        let meshes = out.shapes.iter().filter_map(|shape| match &shape.shape {
            Shape::Mesh(mesh) => Some((**mesh).clone()),
            _ => None,
        });
        meshes.collect()
    }

    #[test]
    fn a_picture_in_tiles_shows_each_pixel_where_it_belongs() {
        let ctx = egui::Context::default();
        let mut textures = HashMap::new();
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        for size in [[20_000, 130], [70, 30_001], [4_403, 2_099]] {
            let pixels = Places(size);
            let picture = Picture::new(format!("{size:?}"));
            let full = vec2(size[0] as f32, size[1] as f32);
            for zoom in [0.02, 0.1, 0.3, 0.77, 1.0, 1.6] {
                for (offset, uv) in [
                    (vec2(0.0, 0.0), whole),
                    (vec2(-0.6, -0.55), whole),
                    (
                        vec2(-0.2, -0.1),
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(0.7, 0.9)),
                    ),
                ] {
                    let shown = full * uv.size() * zoom;
                    let area = Rect::from_min_size((shown * offset).to_pos2(), shown);
                    let view = (area, uv);
                    let meshes = drawn(&ctx, &picture, &pixels, view, &mut textures);
                    for at in 0..200 {
                        let point = pos2((at * 37 % 100) as f32 * 9.9, (at % 20) as f32 * 34.9);
                        let over = |mesh: &&Mesh| mesh.calc_bounds().contains(point);
                        let hit: Vec<&Mesh> = meshes.iter().filter(over).collect();
                        if !area.shrink(0.5).contains(point) {
                            continue;
                        }
                        assert!(!hit.is_empty(), "{size:?} {zoom} {point:?}");
                        let [a, .., d] = hit[0].vertices[..] else {
                            unreachable!()
                        };
                        let t = (point - a.pos) / (d.pos - a.pos);
                        let texture = &textures[&hit[0].texture_id];
                        let texel = (a.uv + (d.uv - a.uv) * t).to_vec2();
                        let texel = texel * vec2(texture.width() as f32, texture.height() as f32);
                        let last = texture.size.map(|side| side - 1);
                        let there = texture[(
                            (texel.x as usize).min(last[0]),
                            (texel.y as usize).min(last[1]),
                        )];
                        let from = (point - area.min) / zoom;
                        // A step of the picture, or what a pixel of the tile is the mean of.
                        let near = 1.0 / zoom / 16.0 + 1.01;
                        let want = |v: f32| v / 16.0;
                        let high = |n: u8| (f32::from(n / 16), f32::from(n % 16));
                        let (x, y) = high(there.b());
                        // Means of steps of two bytes are only looked at where they do not wrap.
                        let (x, y) = (
                            x * 256.0 + f32::from(there.r()),
                            y * 256.0 + f32::from(there.g()),
                        );
                        let wraps = |v: f32| (want(v) % 256.0) < 6.0 || (want(v) % 256.0) > 250.0;
                        if wraps(from.x) || wraps(from.y) {
                            continue;
                        }
                        assert!(
                            (x - want(from.x)).abs() <= near && (y - want(from.y)).abs() <= near,
                            "{size:?} at {zoom}: {from:?} is {x},{y}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_small_picture_is_one_texture_and_a_large_one_keeps_only_so_many_tiles() {
        let ctx = egui::Context::default();
        let mut textures = HashMap::new();
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let small = Picture::new("small".into());
        let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(500.0, 400.0));
        drawn(
            &ctx,
            &small,
            &Places([2_000, 1_600]),
            (area, whole),
            &mut textures,
        );
        assert_eq!(small.tiles.borrow().len(), 1);

        // Gone over at full size, far more than is kept: a tile takes 4 MB.
        let large = Picture::new("large".into());
        let pixels = Places([20_480, 20_480]);
        for step in 0..50 {
            let at = vec2(step as f32, (step % 7) as f32) * -400.0;
            let area = Rect::from_min_size(at.to_pos2(), vec2(20_480.0, 20_480.0));
            drawn(&ctx, &large, &pixels, (area, whole), &mut textures);
            let tiles = large.tiles.borrow();
            let bytes: usize = tiles.values().map(|t| t.texture.byte_size()).sum();
            assert!(bytes <= KEPT + (16 << 20), "{bytes}");
        }
        assert!(large.tiles.borrow().len() < 40);
    }

    #[test]
    fn a_coarse_tile_has_the_means_of_its_pixels() {
        let image = image::RgbaImage::from_fn(5, 3, |x, y| {
            let shade = (x * 10 + y * 50) as u8;
            [shade, 255 - shade, 7, if x == 4 { 0 } else { 255 }].into()
        });
        let place = Place {
            level: 1,
            column: 0,
            row: 0,
        };
        let made = tile(&image, place, 1024);
        assert_eq!(made.size, [3, 2]);
        assert_eq!(made[(0, 0)], Color32::from_rgb(30, 225, 7));
        assert_eq!(made[(1, 1)], Color32::from_rgb(125, 130, 7));
        // One column of nothing is left at the right.
        assert_eq!(made[(2, 0)], Color32::TRANSPARENT);
    }
}
