//! Drawing SVG files, for the image comparison. They are XML and open as text; here is what they
//! look like. Nothing in the file is run, and nothing is fetched from another computer.
use crate::ui::system_fonts;
use anyhow::{anyhow, ensure, Result};
use image::RgbaImage;
use resvg::{tiny_skia, usvg};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// A drawing whose longest side is shorter than this is enlarged by a whole number: an icon of
/// 16 pixels would hardly show what changed. Half a wide screen has fewer pixels than this, so
/// that a drawing fitted to it is made smaller, which keeps its edges smooth.
const MIN_SIDE: f32 = 2048.0;
/// The longest side a drawing is drawn at. An SVG can name any size in a few bytes.
const MAX_SIDE: f32 = 4096.0;
/// The most a drawing is enlarged.
const MAX_ENLARGED: f32 = 128.0;
/// A picture inside an SVG that takes more bytes than this is left out, as one opened by itself
/// would be refused.
const MAX_PICTURE: u64 = 512 << 20;
/// The type of a picture that is told by its first bytes.
const UNTOLD: &str = "text/plain";
/// The font for text that names none.
const USUAL_FONT: &str = "Times New Roman";

/// Whether `path` is named as an SVG file.
pub fn is_svg(path: &Path) -> bool {
    super::text::extension(path) == "svg"
}

/// An SVG file that has been read, to be drawn at any size.
pub struct Drawing {
    tree: usvg::Tree,
    /// The pictures it links to that are not drawn, as the file names them.
    pub left_out: Vec<String>,
}

/// How many times their own size the drawings of one comparison are drawn, the same for all of
/// them, so that one twice as large as another stays so. They are enlarged only when nothing but
/// drawings is compared: a picture beside them has a size of its own.
pub fn scale(drawings: &[&Drawing], alone: bool) -> f32 {
    let sides = drawings.iter().flat_map(|d| d.size());
    let longest = sides.fold(0.0_f32, f32::max);
    if longest > MAX_SIDE {
        MAX_SIDE / longest
    } else if alone && longest > 0.0 && longest < MIN_SIDE {
        (MIN_SIDE / longest).ceil().min(MAX_ENLARGED)
    } else {
        1.0
    }
}

impl Drawing {
    pub fn open(path: &Path) -> Result<Drawing> {
        let text = super::text::read_text(path)?;
        Self::read(&text, path.parent().unwrap_or(Path::new("")))
    }

    /// Reads the SVG in `text`. Pictures it links to are looked for in `folder`.
    fn read(text: &str, folder: &Path) -> Result<Drawing> {
        let left_out = Arc::new(Mutex::new(Vec::new()));
        let mut options = usvg::Options {
            image_href_resolver: pictures(folder.to_path_buf(), left_out.clone()),
            ..Default::default()
        };
        // Reading the fonts installed takes a while, and most drawings have no text.
        if text.contains("<text") || text.contains(":text") {
            options.fontdb = Arc::new(system_fonts::for_drawings());
            options.font_resolver = usvg::FontResolver {
                select_font: Box::new(|font, fonts| select_font(font, fonts)),
                select_fallback: fallback_selector(),
            };
        }
        let tree = usvg::Tree::from_str(text, &options)?;
        drop(options);
        let mut left_out = std::mem::take(&mut *left_out.lock().unwrap());
        left_out.sort();
        left_out.dedup();
        Ok(Drawing { tree, left_out })
    }

    /// Its own width and height.
    pub fn size(&self) -> [f32; 2] {
        [self.tree.size().width(), self.tree.size().height()]
    }

    /// Draws it `scale` times its own size, on nothing.
    pub fn draw(&self, scale: f32) -> Result<RgbaImage> {
        // A little less than the exact size, for one that rounding put just above a whole pixel.
        let [width, height] = self
            .size()
            .map(|s| (s * scale - 0.01).ceil().max(1.0) as u32);
        ensure!(
            width as f32 <= MAX_SIDE && height as f32 <= MAX_SIDE,
            "{width}×{height} is too large"
        );
        let mut pixels = tiny_skia::Pixmap::new(width, height)
            .ok_or_else(|| anyhow!("no memory for {width}×{height} pixels"))?;
        let transform = tiny_skia::Transform::from_scale(scale, scale);
        resvg::render(&self.tree, transform, &mut pixels.as_mut());
        let image = RgbaImage::from_raw(width, height, pixels.take_demultiplied());
        Ok(image.expect("four bytes for each pixel"))
    }
}

/// The font for a text: the first it names that is installed or has a stand-in, else a usual one.
fn select_font(font: &usvg::Font, fonts: &fontdb::Database) -> Option<fontdb::ID> {
    let named = font.families().iter().map(|family| match family {
        usvg::FontFamily::Named(name) => name.as_str(),
        usvg::FontFamily::Serif => USUAL_FONT,
        usvg::FontFamily::SansSerif => "Arial",
        usvg::FontFamily::Monospace => "Courier New",
        usvg::FontFamily::Cursive => "Comic Sans MS",
        usvg::FontFamily::Fantasy => "Impact",
    });
    let mut names = named.chain([USUAL_FONT]);
    let family = names.find_map(|name| system_fonts::drawing_family(fonts, name))?;
    fonts.query(&fontdb::Query {
        families: &[fontdb::Family::Name(&family)],
        weight: fontdb::Weight(font.weight()),
        stretch: font.stretch().into(),
        style: font.style().into(),
    })
}

/// The font for a character that the font of a text lacks: one that the interface has for such
/// characters, as heavy as that of the text, else any that has it.
fn fallback_selector() -> usvg::FallbackSelectionFn<'static> {
    let any = usvg::FontResolver::default_fallback_selector();
    let families = OnceLock::<Vec<String>>::new();
    Box::new(move |c, used, fonts| {
        let families = families.get_or_init(|| {
            let faces = crate::ui::fonts::fallback_faces();
            let family = |(path, index): &(String, u32)| face_family(fonts, path, *index);
            faces.iter().filter_map(family).collect()
        });
        let weight = fonts.face(*used.first()?)?.weight;
        let fitting = families.iter().find_map(|family| {
            let id = fonts.query(&fontdb::Query {
                families: &[fontdb::Family::Name(family)],
                weight,
                ..Default::default()
            })?;
            (!used.contains(&id) && has_char(fonts, id, c)).then_some(id)
        });
        fitting.or_else(|| any(c, used, fonts))
    })
}

/// The family of face `index` of the font file `path`, which `fonts` may know by another path.
fn face_family(fonts: &fontdb::Database, path: &str, index: u32) -> Option<String> {
    let name = Path::new(path).file_name()?;
    let is_it = |face: &&fontdb::FaceInfo| match &face.source {
        fontdb::Source::File(file) | fontdb::Source::SharedFile(file, _) => {
            let same = |n: &std::ffi::OsStr| n.eq_ignore_ascii_case(name);
            face.index == index && file.file_name().is_some_and(same)
        }
        fontdb::Source::Binary(_) => false,
    };
    let face = fonts.faces().find(is_it)?;
    Some(face.families.first()?.0.clone())
}

fn has_char(fonts: &fontdb::Database, id: fontdb::ID, c: char) -> bool {
    let has = fonts.with_face_data(id, |data, index| {
        ttf_parser::Face::parse(data, index).is_ok_and(|face| face.glyph_index(c).is_some())
    });
    has == Some(true)
}

/// Reads the pictures of a drawing: those inside the file, and those it links to in its own folder
/// or below. A link to anywhere else is not followed: on Windows, the name of a file on a server
/// would be enough to sign in there. What is not drawn goes to `left_out`.
fn pictures(
    folder: PathBuf,
    left_out: Arc<Mutex<Vec<String>>>,
) -> usvg::ImageHrefResolver<'static> {
    let inside = usvg::ImageHrefResolver::default_data_resolver();
    let linked = usvg::ImageHrefResolver::default_data_resolver();
    let missing = left_out.clone();
    usvg::ImageHrefResolver {
        resolve_data: Box::new(move |mime, data, options| {
            let picture = drawable(mime, &data).then(|| inside(mime, data, options));
            let picture = picture.flatten();
            if picture.is_none() {
                missing.lock().unwrap().push(format!("data:{mime}"));
            }
            picture
        }),
        resolve_string: Box::new(move |href, options| {
            let picture = read_linked(&folder, href)
                .filter(|data| drawable(UNTOLD, data))
                .and_then(|data| linked(UNTOLD, Arc::new(data), options));
            if picture.is_none() {
                left_out.lock().unwrap().push(href.to_string());
            }
            picture
        }),
    }
}

/// The file that `href` names in `folder` or below it.
fn read_linked(folder: &Path, href: &str) -> Option<Vec<u8>> {
    let name = super::web::percent_decode(href);
    let name = Path::new(&name);
    let below = |c| matches!(c, Component::Normal(_) | Component::CurDir);
    if !name.components().all(below) {
        return None;
    }
    let path = folder.join(name);
    let found = std::fs::metadata(&path).ok()?;
    (found.is_file() && found.len() <= MAX_PICTURE).then(|| std::fs::read(&path).ok())?
}

/// Whether a picture of the type `mime` can be read and is small enough to be drawn.
fn drawable(mime: &str, data: &[u8]) -> bool {
    let reader = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format();
    let Some(reader) = reader.ok().filter(|r| r.format().is_some()) else {
        // It may be an SVG itself, which is read next.
        return matches!(mime, UNTOLD | "image/svg+xml");
    };
    let size = reader.into_dimensions();
    size.is_ok_and(|(w, h)| u64::from(w) * u64::from(h) * 4 <= MAX_PICTURE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawing(body: &str) -> Drawing {
        let text = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" {body}</svg>"#);
        Drawing::read(&text, Path::new("")).unwrap()
    }

    /// How many pixels have something drawn on them.
    fn drawn(image: &RgbaImage) -> usize {
        image.pixels().filter(|p| p.0[3] > 0).count()
    }

    fn png(color: [u8; 4]) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        let image = RgbaImage::from_pixel(4, 4, color.into());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    #[test]
    fn a_drawing_has_the_colors_and_the_transparency_of_the_file() {
        let square = drawing(
            r##"width="4" height="2"><rect width="2" height="2" fill="#c83c32" opacity="0.5"/>"##,
        );
        assert_eq!(square.size(), [4.0, 2.0]);
        for (scale, w, h) in [(1.0, 4, 2), (3.0, 12, 6), (0.5, 2, 1)] {
            let image = square.draw(scale).unwrap();
            assert_eq!(image.dimensions(), (w, h));
            let [r, g, b, a] = image.get_pixel(0, 0).0;
            let near = |a: u8, b: u8| a.abs_diff(b) <= 1;
            assert!(near(r, 0xc8) && near(g, 0x3c) && near(b, 0x32) && near(a, 128));
            assert_eq!(image.get_pixel(w - 1, h - 1).0[3], 0);
        }
    }

    #[test]
    fn drawings_of_one_comparison_share_a_scale() {
        let of = |w: f32, h: f32| drawing(&format!(r#"width="{w}" height="{h}">"#));
        let (icon, twice, page) = (of(16.0, 16.0), of(32.0, 32.0), of(2500.0, 900.0));
        assert_eq!(scale(&[&icon], true), 128.0);
        assert_eq!(scale(&[&icon, &twice], true), 64.0);
        assert_eq!(scale(&[&of(1.0, 1.0)], true), MAX_ENLARGED);
        // Beside a picture, or large enough, they keep their size.
        assert_eq!(scale(&[&icon], false), 1.0);
        assert_eq!(scale(&[&icon, &page], true), 1.0);
        // One that names a size no memory would hold is drawn smaller.
        let vast = of(3_000_000.0, 1_500_000.0);
        let image = vast.draw(scale(&[&vast, &icon], true)).unwrap();
        assert_eq!(image.dimensions(), (4096, 2048));
        assert!(vast.draw(1.0).is_err());
    }

    #[test]
    fn text_is_drawn_whatever_font_it_names() {
        let text = |attributes: &str| {
            let body =
                format!(r#"width="200" height="40"><text x="5" y="30" {attributes}>Boiler</text>"#);
            drawn(&drawing(&body).draw(1.0).unwrap())
        };
        assert!(text(r#"font-size="24""#) > 100);
        assert!(text(r#"font-size="24" font-family="No Such Font""#) > 100);
        // A change to bold is seen, whether or not the font it names is installed.
        let fonts = system_fonts::for_drawings();
        for name in ["arial", "Helvetica", "Times", "Courier New"] {
            let family = system_fonts::drawing_family(&fonts, name).unwrap();
            let bold = |f: &fontdb::FaceInfo| f.weight.0 >= 700 && f.families[0].0 == family;
            if fonts.faces().any(bold) {
                let of = |more| text(&format!(r#"font-size="24" font-family="{name}" {more}"#));
                assert!(of("") < of(r#"font-weight="bold""#), "{name}");
            }
        }
        // With no font installed, the one that comes with the program is used.
        let mut alone = system_fonts::for_drawings();
        let installed = |f: &&fontdb::FaceInfo| !matches!(f.source, fontdb::Source::Binary(_));
        let others: Vec<_> = alone.faces().filter(installed).map(|f| f.id).collect();
        others.into_iter().for_each(|id| alone.remove_face(id));
        assert_eq!(alone.len(), 1);
        let options = usvg::Options {
            fontdb: Arc::new(alone),
            font_resolver: usvg::FontResolver {
                select_font: Box::new(|font, fonts| select_font(font, fonts)),
                ..Default::default()
            },
            ..Default::default()
        };
        let source = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="40">
            <text x="5" y="30" font-size="24">Boiler</text></svg>"#;
        let tree = usvg::Tree::from_str(source, &options).unwrap();
        let drawing = Drawing {
            tree,
            left_out: Vec::new(),
        };
        assert!(drawn(&drawing.draw(1.0).unwrap()) > 100);
    }

    #[test]
    fn characters_a_font_lacks_are_in_the_interfaces_font_for_them() {
        let mut fonts = Arc::new(system_fonts::for_drawings());
        let faces = crate::ui::fonts::fallback_faces();
        let family = |(path, index): &(String, u32)| face_family(&fonts, path, *index);
        let families: Vec<_> = faces.iter().filter_map(family).collect();
        let base = fonts.query(&fontdb::Query {
            families: &[fontdb::Family::Name(
                &system_fonts::drawing_family(&fonts, "Arial").unwrap(),
            )],
            weight: fontdb::Weight::BOLD,
            ..Default::default()
        });
        let weight = fonts.face(base.unwrap()).unwrap().weight.0;
        let choose = fallback_selector();
        for c in ['力', '한', 'あ'] {
            // Computers without a font for the character have none to choose.
            let known = |name: &String| {
                let of = |f: &&fontdb::FaceInfo| f.families[0].0 == *name;
                fonts.faces().filter(of).all(|f| has_char(&fonts, f.id, c))
            };
            let Some(expected) = families.iter().find(|n| known(n)).cloned() else {
                continue;
            };
            let id = choose(c, &[base.unwrap()], &mut fonts).unwrap();
            let face = fonts.face(id).unwrap();
            assert_eq!(face.families[0].0, expected, "{c}");
            let name = |f: &&fontdb::FaceInfo| f.families[0].0 == expected;
            let heaviest = fonts.faces().filter(name).map(|f| f.weight.0).max();
            // The font of the text is bold only where such a face is installed.
            let as_heavy = heaviest.unwrap().min(weight).min(600);
            assert!(face.weight.0 >= as_heavy, "{c}");
        }
    }

    #[test]
    fn linked_pictures_are_read_from_the_folder_of_the_file_only() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("drawings");
        std::fs::create_dir_all(folder.join("parts")).unwrap();
        std::fs::write(folder.join("parts/red one.png"), png([200, 0, 0, 255])).unwrap();
        std::fs::write(folder.join("notes.txt"), "no picture").unwrap();
        let outside = dir.path().join("outside.png");
        std::fs::write(&outside, png([0, 0, 200, 255])).unwrap();
        let open = |href: &str| {
            let path = folder.join("a.svg");
            let text = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4">
                <image width="4" height="4" href="{href}"/></svg>"#
            );
            std::fs::write(&path, text).unwrap();
            let drawing = Drawing::open(&path).unwrap();
            let pixels = drawn(&drawing.draw(1.0).unwrap());
            (pixels, drawing.left_out)
        };
        assert_eq!(open("parts/red%20one.png"), (16, vec![]));
        let outside = outside.to_string_lossy().into_owned();
        for href in [
            outside.as_str(),
            "../outside.png",
            "parts/../../outside.png",
            r"\\server\share\a.png",
            "https://example.com/a.png",
            "parts/missing.png",
            "parts",
            "notes.txt",
        ] {
            assert_eq!(open(href), (0, vec![href.to_string()]), "{href}");
        }
    }

    #[test]
    fn a_picture_inside_the_file_is_drawn_unless_it_is_huge() {
        use std::fmt::Write;
        let inside = |bytes: &[u8]| {
            let hex = bytes.iter().fold(String::new(), |mut s, b| {
                write!(s, "%{b:02X}").unwrap();
                s
            });
            let drawing = drawing(&format!(
                r#"width="4" height="4"><image width="4" height="4" href="data:image/png,{hex}"/>"#
            ));
            let pixels = drawn(&drawing.draw(1.0).unwrap());
            (pixels, drawing.left_out)
        };
        let small = png([200, 0, 0, 255]);
        assert_eq!(inside(&small), (16, vec![]));
        // The same file saying that it is 60,000 pixels wide and high: 14 GB.
        let mut huge = small.clone();
        huge[16..24].copy_from_slice(&[0, 0, 0xea, 0x60, 0, 0, 0xea, 0x60]);
        let mut check = flate2::Crc::new();
        check.update(&huge[12..29]);
        huge[29..33].copy_from_slice(&check.sum().to_be_bytes());
        let size =
            image::ImageReader::with_format(std::io::Cursor::new(&huge), image::ImageFormat::Png);
        assert_eq!(size.into_dimensions().unwrap(), (60_000, 60_000));
        for left_out in [&huge[..], &small[..20], b"no picture"] {
            assert_eq!(inside(left_out), (0, vec!["data:image/png".to_string()]));
        }
    }

    #[test]
    fn a_file_that_is_no_svg_is_refused_and_a_hostile_one_ends() {
        let read = |text: &str| Drawing::read(text, Path::new(""));
        for text in [
            "",
            "no",
            "<svg",
            "<html/>",
            r#"<svg width="0" height="0"/>"#,
        ] {
            assert!(read(text).is_err(), "{text:?}");
        }
        // Each level draws the one below ten times: ten thousand million squares in all.
        let mut nested = String::from(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9">
            <g id="g0"><rect width="1" height="1"/></g>"#,
        );
        for level in 1..=10 {
            let below = format!(r##"<use href="#g{}"/>"##, level - 1).repeat(10);
            nested += &format!(r#"<g id="g{level}">{below}</g>"#);
        }
        nested += "</svg>";
        assert!(read(&nested).is_err());
        let deep = 100_000;
        let deep = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9">{}{}</svg>"#,
            "<g>".repeat(deep),
            "</g>".repeat(deep)
        );
        assert!(read(&deep).is_err());
    }
}
