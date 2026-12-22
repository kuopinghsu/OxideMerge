//! Title renderer using ab_glyph.
//!
//! Requires no dynamically linked dependencies.
//!
//! Can fallback to a embedded Cantarell-Regular.ttf font (SIL Open Font Licence v1.1)
//! if the system font doesn't work.
//!
//! Changed in OxideMerge's copy: characters the title font lacks are drawn with other system fonts
//! (see README.md).
use crate::title::{config, font_preference::FontPreference};
use ab_glyph::{point, Font, FontRef, Glyph, PxScale, PxScaleFont, ScaleFont, VariableFont};
use std::{fs::File, process::Command};
use tiny_skia::{Color, Pixmap, PremultipliedColorU8};

const CANTARELL: &[u8] = include_bytes!("Cantarell-Regular.ttf");

#[derive(Debug)]
pub struct AbGlyphTitleText {
    title: String,
    font: Option<(memmap2::Mmap, FontPreference)>,
    /// Fonts for characters the title font lacks, found as the titles need them.
    fallbacks: Vec<Fallback>,
    /// Characters no font was found for.
    missing: Vec<char>,
    original_px_size: f32,
    size: PxScale,
    color: Color,
    pixmap: Option<Pixmap>,
}

/// A font file, and the face in it.
#[derive(Debug)]
struct Fallback {
    data: memmap2::Mmap,
    index: u32,
}

impl Fallback {
    fn font(&self) -> Option<FontRef<'_>> {
        FontRef::try_from_slice_and_index(&self.data, self.index).ok()
    }
}

/// Fonts looked up for one title at most: each runs `fc-match`.
const MAX_LOOKUPS: usize = 8;

impl AbGlyphTitleText {
    pub fn new(color: Color) -> Self {
        let font_pref = config::titlebar_font().unwrap_or_default();
        let font_pref_pt_size = font_pref.pt_size;
        let font = font_file_matching(&font_pref)
            .and_then(|f| mmap(&f))
            .map(|mmap| (mmap, font_pref));

        let size = parse_font(&font)
            .pt_to_px_scale(font_pref_pt_size)
            .unwrap_or_else(|| {
                log::error!("invalid font units_per_em");
                PxScale { x: 17.6, y: 17.6 }
            });

        Self {
            title: <_>::default(),
            font,
            fallbacks: Vec::new(),
            missing: Vec::new(),
            original_px_size: size.x,
            size,
            color,
            pixmap: None,
        }
    }

    pub fn update_scale(&mut self, scale: u32) {
        let new_scale = PxScale::from(self.original_px_size * scale as f32);
        if (self.size.x - new_scale.x).abs() > f32::EPSILON {
            self.size = new_scale;
            self.pixmap = self.render();
        }
    }

    pub fn update_title(&mut self, title: impl Into<String>) {
        let new_title = title.into();
        if new_title != self.title {
            self.title = new_title;
            self.find_fallbacks();
            self.pixmap = self.render();
        }
    }

    pub fn update_color(&mut self, color: Color) {
        if color != self.color {
            self.color = color;
            self.pixmap = self.render();
        }
    }

    pub fn pixmap(&self) -> Option<&Pixmap> {
        self.pixmap.as_ref()
    }

    /// Finds a font for each character of the title that neither the title font nor a fallback
    /// found before has.
    fn find_fallbacks(&mut self) {
        let title_font = parse_font(&self.font);
        let mut lookups = 0;
        for c in self.title.chars() {
            if c.is_control()
                || has_glyph(&title_font, c)
                || self.missing.contains(&c)
                || self.fallbacks.iter().any(|f| f.font().is_some_and(|f| has_glyph(&f, c)))
            {
                continue;
            }
            if lookups == MAX_LOOKUPS {
                break;
            }
            lookups += 1;
            let pref = self.font.as_ref().map(|(_, pref)| pref);
            match fallback_for(pref, c) {
                Some(found) => self.fallbacks.push(found),
                None => self.missing.push(c),
            }
        }
    }

    /// Render returning the new `Pixmap`.
    fn render(&self) -> Option<Pixmap> {
        // A `PxScale` is the height of a font's line, which differs between fonts at one point
        // size, so each fallback has its own.
        let pt_size = self.font.as_ref().map_or(10.0, |(_, pref)| pref.pt_size);
        let zoom = self.size.x / self.original_px_size;
        let fallbacks = self.fallbacks.iter().filter_map(Fallback::font).map(|f| {
            let size = f.pt_to_px_scale(pt_size).map_or(self.size, |s| PxScale::from(s.x * zoom));
            f.into_scaled(size)
        });
        let fonts: Vec<_> = std::iter::once(parse_font(&self.font).into_scaled(self.size))
            .chain(fallbacks)
            .collect();
        let font = &fonts[0];

        let glyphs = self.layout(&fonts);
        let (last_font, last_glyph) = glyphs.last()?;
        // + 2 because ab_glyph likes to draw outside of its area,
        // so we add 1px border around the pixmap
        let width = (last_glyph.position.x + fonts[*last_font].h_advance(last_glyph.id)).ceil() as u32 + 2;
        let height = font.height().ceil() as u32 + 2;

        let mut pixmap = Pixmap::new(width, height)?;

        let pixels = pixmap.pixels_mut();

        for (font, glyph) in glyphs {
            if let Some(outline) = fonts[font].outline_glyph(glyph) {
                let bounds = outline.px_bounds();
                let left = bounds.min.x as u32;
                let top = bounds.min.y as u32;
                outline.draw(|x, y, c| {
                    // `ab_glyph` may return values greater than 1.0, but they are defined to be
                    // same as 1.0. For our purposes, we need to constrain this value.
                    let c = c.min(1.0);

                    // offset the index by 1, so it is in the center of the pixmap
                    let p_idx = (top + y + 1) * width + (left + x + 1);
                    let Some(pixel) = pixels.get_mut(p_idx as usize) else {
                        log::warn!("Ignoring out of range pixel (pixel id: {p_idx}");
                        return;
                    };

                    let old_alpha_u8 = pixel.alpha();

                    let new_alpha = c + (old_alpha_u8 as f32 / 255.0);
                    if let Some(px) = PremultipliedColorU8::from_rgba(
                        (self.color.red() * new_alpha * 255.0) as _,
                        (self.color.green() * new_alpha * 255.0) as _,
                        (self.color.blue() * new_alpha * 255.0) as _,
                        (new_alpha * 255.0) as _,
                    ) {
                        *pixel = px;
                    }
                })
            }
        }

        Some(pixmap)
    }

    /// Simple single-line glyph layout: each glyph with the font it is from, the first that has it.
    fn layout(&self, fonts: &[PxScaleFont<impl Font>]) -> Vec<(usize, Glyph)> {
        let mut caret = point(0.0, fonts[0].ascent());
        let mut last_glyph: Option<(usize, Glyph)> = None;
        let mut target = Vec::new();
        for c in self.title.chars() {
            if c.is_control() {
                continue;
            }
            let index = fonts.iter().position(|f| f.glyph_id(c).0 != 0).unwrap_or(0);
            let font = &fonts[index];
            let mut glyph = font.scaled_glyph(c);
            if let Some((previous_index, previous)) = last_glyph.take() {
                if previous_index == index {
                    caret.x += font.kern(previous.id, glyph.id);
                }
            }
            glyph.position = caret;

            last_glyph = Some((index, glyph.clone()));
            caret.x += font.h_advance(glyph.id);

            target.push((index, glyph));
        }
        target
    }
}

/// Parse the memmapped system font or fallback to built-in cantarell.
fn parse_font(sys_font: &Option<(memmap2::Mmap, FontPreference)>) -> FontRef<'_> {
    match sys_font {
        Some((mmap, font_pref)) => {
            FontRef::try_from_slice(mmap)
                .map(|mut f| {
                    // basic "bold" handling for variable fonts
                    if font_pref
                        .style
                        .as_deref()
                        .map_or(false, |s| s.eq_ignore_ascii_case("bold"))
                    {
                        f.set_variation(b"wght", 700.0);
                    }
                    f
                })
                .unwrap_or_else(|_| {
                    // We control the default font, so I guess it's fine to unwrap it
                    #[allow(clippy::unwrap_used)]
                    FontRef::try_from_slice(CANTARELL).unwrap()
                })
        }
        // We control the default font, so I guess it's fine to unwrap it
        #[allow(clippy::unwrap_used)]
        _ => FontRef::try_from_slice(CANTARELL).unwrap(),
    }
}

/// Font-config without dynamically linked dependencies
fn font_file_matching(pref: &FontPreference) -> Option<File> {
    let mut pattern = pref.name.clone();
    if let Some(style) = &pref.style {
        pattern.push(':');
        pattern.push_str(style);
    }
    Command::new("fc-match")
        .arg("-f")
        .arg("%{file}")
        .arg(&pattern)
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .and_then(|path| File::open(path.trim()).ok())
}

/// The font Fontconfig picks for one character, in the style of the title font.
fn fallback_for(pref: Option<&FontPreference>, c: char) -> Option<Fallback> {
    let name = pref.map_or("sans-serif", |p| p.name.as_str());
    let style = pref.and_then(|p| p.style.as_deref()).unwrap_or("Regular");
    let out = Command::new("fc-match")
        .arg("-f")
        .arg("%{index} %{file}")
        .arg(format!("{name}:{style}:charset={:x}", c as u32))
        .output()
        .ok()?;
    let out = String::from_utf8(out.stdout).ok()?;
    let (index, path) = out.trim().split_once(' ')?;
    let found = Fallback {
        data: mmap(&File::open(path).ok()?)?,
        // The upper half names an instance of a variable font.
        index: index.parse::<u32>().ok()? & 0xffff,
    };
    // Fontconfig answers with some font even where none has the character.
    let has = found.font().is_some_and(|f| has_glyph(&f, c));
    has.then_some(found)
}

fn has_glyph(font: &impl Font, c: char) -> bool {
    font.glyph_id(c).0 != 0
}

fn mmap(file: &File) -> Option<memmap2::Mmap> {
    // Safety: System font files are not expected to be mutated during use
    unsafe { memmap2::Mmap::map(file).ok() }
}
