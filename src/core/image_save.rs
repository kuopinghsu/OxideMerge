//! Writes the pixels of a compared image back in the format its file has.
//!
//! The pixels are held with transparency whatever the file holds, so an image that the format
//! has no transparency for is laid on white first. [`Form`] is what a JPEG or a Netpbm file has
//! besides its pixels, read when the image is opened and kept when it is saved.

use image::codecs::jpeg::{JpegDecoder, JpegEncoder};
use image::codecs::pnm::{PnmDecoder, PnmEncoder, PnmSubtype, SampleEncoding};
use image::{
    DynamicImage, ExtendedColorType, ImageDecoder, ImageEncoder, ImageFormat, ImageResult, Rgb,
    RgbImage, RgbaImage,
};
use std::io::{BufReader, Cursor};
use std::path::Path;

/// The JPEG quality for an image that no JPEG file was read for.
const JPEG_QUALITY: u8 = 95;

/// A file of a lower quality is written with this one, as what is copied into it would suffer.
const LEAST_JPEG_QUALITY: u8 = 75;

/// What a file has besides its pixels, for [`encode`] to keep.
#[derive(Clone, Default)]
pub enum Form {
    Jpeg {
        gray: bool,
        quality: u8,
        /// The color profile.
        icc: Option<Vec<u8>>,
        /// Camera data, among it how the image is to be rotated.
        exif: Option<Vec<u8>>,
    },
    Netpbm {
        kind: PnmSubtype,
        color: bool,
        alpha: bool,
    },
    /// Of the other formats only the pixels are kept.
    #[default]
    Other,
}

impl Form {
    /// Reads what the image file at `path` has, by the format its extension names.
    pub fn of(path: &Path) -> ImageResult<Form> {
        match ImageFormat::from_path(path)? {
            ImageFormat::Jpeg => {
                let bytes = std::fs::read(path)?;
                let mut decoder = JpegDecoder::new(Cursor::new(&bytes))?;
                Ok(Form::Jpeg {
                    gray: !decoder.color_type().has_color(),
                    quality: jpeg_quality(&bytes),
                    icc: decoder.icc_profile()?,
                    exif: decoder.exif_metadata()?,
                })
            }
            ImageFormat::Pnm => {
                let decoder = PnmDecoder::new(BufReader::new(std::fs::File::open(path)?))?;
                Ok(Form::Netpbm {
                    kind: decoder.subtype(),
                    color: decoder.color_type().has_color(),
                    alpha: decoder.color_type().has_alpha(),
                })
            }
            _ => Ok(Form::Other),
        }
    }
}

/// `image` as a file in the format the extension of `path` names, with what `form` has of the
/// file the image was read from.
pub fn encode(image: &RgbaImage, path: &Path, form: &Form) -> ImageResult<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    match ImageFormat::from_path(path)? {
        ImageFormat::Jpeg => write_jpeg(&mut out, image, form)?,
        ImageFormat::Pnm => write_netpbm(&mut out, image, path, form)?,
        format => image.write_to(&mut out, format)?,
    }
    Ok(out.into_inner())
}

fn write_jpeg(out: &mut Cursor<Vec<u8>>, image: &RgbaImage, form: &Form) -> ImageResult<()> {
    let image = on_white(image);
    let Form::Jpeg {
        gray,
        quality,
        icc,
        exif,
    } = form
    else {
        return JpegEncoder::new_with_quality(out, JPEG_QUALITY).encode_image(&image);
    };
    let gray = *gray && image.pixels().all(is_gray);
    let quality = (*quality).max(LEAST_JPEG_QUALITY);
    let mut encoder = JpegEncoder::new_with_quality(out, quality);
    // A profile names the colors it is for. One for other colors than are written, such as those
    // of a CMYK file, which was read as RGB, would show the image wrong.
    let space: &[u8] = if gray { b"GRAY" } else { b"RGB " };
    if let Some(icc) = icc.as_ref().filter(|i| i.get(16..20) == Some(space)) {
        let _ = encoder.set_icc_profile(icc.clone());
    }
    if let Some(exif) = exif {
        let _ = encoder.set_exif_metadata(exif.clone());
    }
    if gray {
        encoder.encode_image(&DynamicImage::from(image).into_luma8())
    } else {
        encoder.encode_image(&image)
    }
}

/// Writes the kind of Netpbm file that `form` has or the extension names, or, for an image with
/// more colors than that kind holds, the first of bitmap, graymap and pixmap that holds them.
fn write_netpbm(
    out: &mut Cursor<Vec<u8>>,
    image: &RgbaImage,
    path: &Path,
    form: &Form,
) -> ImageResult<()> {
    use SampleEncoding::Binary;
    let extension = path.extension().unwrap_or_default().to_ascii_lowercase();
    let (kind, color, alpha) = match form {
        Form::Netpbm { kind, color, alpha } => (*kind, *color, *alpha),
        _ => match extension.to_str() {
            Some("pbm") => (PnmSubtype::Bitmap(Binary), false, false),
            Some("pgm") => (PnmSubtype::Graymap(Binary), false, false),
            _ => (PnmSubtype::Pixmap(Binary), true, false),
        },
    };
    let (holds, encoding) = match kind {
        PnmSubtype::Bitmap(e) => (0, e),
        PnmSubtype::Graymap(e) => (1, e),
        PnmSubtype::Pixmap(e) => (2, e),
        // The one kind that holds transparency.
        PnmSubtype::ArbitraryMap => {
            let color = color || image.pixels().any(|p| p[0] != p[1] || p[1] != p[2]);
            let alpha = alpha || image.pixels().any(|p| p[3] != 255);
            let image = DynamicImage::from(image.clone());
            let image = match (color, alpha) {
                (true, true) => image,
                (true, false) => image.into_rgb8().into(),
                (false, true) => image.into_luma_alpha8().into(),
                (false, false) => image.into_luma8().into(),
            };
            return image.write_with_encoder(PnmEncoder::new(out));
        }
    };
    let image = on_white(image);
    let (width, height) = image.dimensions();
    let needs = if !image.pixels().all(is_gray) {
        2
    } else if !image.pixels().all(|p| p[0] == 0 || p[0] == 255) {
        1
    } else {
        0
    };
    let (kind, samples, color) = match needs.max(holds) {
        0 => {
            // The encoder takes 0 for black in the binary form, but writes the digits of the
            // plain one as they are, where 0 is white.
            let black = u8::from(encoding == SampleEncoding::Ascii);
            let bit = |p: &Rgb<u8>| if p[0] == 0 { black } else { 1 - black };
            (
                PnmSubtype::Bitmap(encoding),
                image.pixels().map(bit).collect(),
                ExtendedColorType::L8,
            )
        }
        1 => (
            PnmSubtype::Graymap(encoding),
            image.pixels().map(|p| p[0]).collect(),
            ExtendedColorType::L8,
        ),
        _ => (
            PnmSubtype::Pixmap(encoding),
            image.into_raw(),
            ExtendedColorType::Rgb8,
        ),
    };
    PnmEncoder::new(out)
        .with_subtype(kind)
        .write_image(&samples, width, height, color)
}

fn is_gray(p: &Rgb<u8>) -> bool {
    p[0] == p[1] && p[1] == p[2]
}

/// `image` laid on white, for a format without transparency.
fn on_white(image: &RgbaImage) -> RgbImage {
    RgbImage::from_fn(image.width(), image.height(), |x, y| {
        let [r, g, b, a] = image.get_pixel(x, y).0;
        let over =
            |c: u8| ((u32::from(c) * u32::from(a) + 255 * (255 - u32::from(a)) + 127) / 255) as u8;
        Rgb([over(r), over(g), over(b)])
    })
}

/// The lowest quality that rounds no value of the JPEG file `bytes` more than it is rounded
/// there already: the one it was written with, by a program that has the usual tables. Pixels
/// that were not changed then stay closest to what they were.
fn jpeg_quality(bytes: &[u8]) -> u8 {
    let rounding = jpeg_tables(bytes);
    if rounding.is_empty() {
        return JPEG_QUALITY;
    }
    (1..100)
        .find(|&quality| {
            let mut sample = Vec::new();
            let encoded = JpegEncoder::new_with_quality(&mut sample, quality)
                .encode_image(&RgbImage::new(1, 1));
            encoded.is_ok()
                && jpeg_tables(&sample).iter().all(|(id, table)| {
                    // A gray file has no table for color.
                    let of_file = rounding.iter().find(|(of_file, _)| of_file == id);
                    of_file
                        .is_none_or(|(_, of_file)| table.iter().zip(of_file).all(|(a, b)| a <= b))
                })
        })
        .unwrap_or(100)
}

/// The quantization tables of the JPEG file `bytes`, by their number: 0 for brightness, as a
/// rule, and 1 for color.
fn jpeg_tables(bytes: &[u8]) -> Vec<(u8, Vec<u16>)> {
    let mut tables = Vec::new();
    let mut at = 2;
    while let Some(&[0xff, marker, high, low]) = bytes.get(at..at + 4) {
        let length = usize::from(u16::from_be_bytes([high, low]));
        // The image itself follows the start of the scan.
        if marker == 0xda || length < 2 {
            break;
        }
        let mut segment = bytes.get(at + 4..at + 2 + length).unwrap_or_default();
        while let (0xdb, Some((&head, rest))) = (marker, segment.split_first()) {
            let wide = head >> 4 != 0;
            let Some((values, rest)) = rest.split_at_checked(if wide { 128 } else { 64 }) else {
                break;
            };
            let values = if wide {
                let (pairs, _) = values.as_chunks();
                pairs.iter().map(|&v| u16::from_be_bytes(v)).collect()
            } else {
                values.iter().map(|&v| u16::from(v)).collect()
            };
            tables.push((head & 15, values));
            segment = rest;
        }
        at += 2 + length;
    }
    tables
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    const BLACK: Rgba<u8> = Rgba([0, 0, 0, 255]);
    const WHITE: Rgba<u8> = Rgba([255, 255, 255, 255]);
    const GRAY: Rgba<u8> = Rgba([90, 90, 90, 255]);
    const BLUE: Rgba<u8> = Rgba([10, 40, 200, 255]);
    const HALF_RED: Rgba<u8> = Rgba([255, 0, 0, 128]);

    /// Writes `bytes` as `name`, reads its form, and saves it with the pixel at 3, 1 changed to
    /// `color`: what was written, and its pixels.
    fn edit(name: &str, bytes: &[u8], color: Option<Rgba<u8>>) -> (Vec<u8>, RgbaImage, RgbaImage) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        let mut image = image::open(&path).unwrap().to_rgba8();
        if let Some(color) = color {
            image.put_pixel(3, 1, color);
        }
        let saved = encode(&image, &path, &Form::of(&path).unwrap()).unwrap();
        std::fs::write(&path, &saved).unwrap();
        (saved, image, image::open(&path).unwrap().to_rgba8())
    }

    #[test]
    fn a_netpbm_file_keeps_its_kind_and_every_pixel() {
        let plain = |magic: &str, rest: &str| format!("{magic}\n5 2\n{rest}\n").into_bytes();
        let binary =
            |magic: &str, rest: &[u8]| [format!("{magic}\n5 2\n").as_bytes(), rest].concat();
        let color: Vec<u8> = (0..30).map(|v| v * 8).collect();
        let kinds = [
            ("P1", plain("P1", "1 0 1 1 0\n0 1 0 0 1"), "a.pbm"),
            ("P2", plain("P2", "255\n0 9 8 7 6\n5 4 3 2 255"), "a.pgm"),
            (
                "P3",
                plain("P3", &format!("255\n{}", "1 2 3 ".repeat(10))),
                "a.ppm",
            ),
            ("P4", binary("P4", &[0b1011_0000, 0b0100_1000]), "a.pbm"),
            (
                "P5",
                binary("P5", &[b"255\n".as_slice(), &color[..10]].concat()),
                "a.pgm",
            ),
            (
                "P6",
                binary("P6", &[b"255\n".as_slice(), &color].concat()),
                "a.ppm",
            ),
        ];
        for (at, (magic, bytes, name)) in kinds.iter().enumerate() {
            // The extension that any of them may have does not matter.
            for name in [*name, "a.pnm"] {
                let (saved, image, read) = edit(name, bytes, None);
                assert!(saved.starts_with(magic.as_bytes()), "{magic}");
                assert_eq!(read, image, "{magic}");
                // 1 is black in a bitmap, both as a digit and as a bit.
                if name == "a.pbm" {
                    assert_eq!(
                        [*image.get_pixel(0, 0), *image.get_pixel(1, 0)],
                        [BLACK, WHITE]
                    );
                }
            }
            // A color that the kind has not is not lost: the file becomes the next kind that
            // has it, written as plain text or not as it was.
            let of_group = |needs: usize| format!("P{}", at / 3 * 3 + needs.max(at % 3) + 1);
            for (color, needs) in [(BLACK, 0), (GRAY, 1), (BLUE, 2)] {
                let (saved, image, read) = edit(name, bytes, Some(color));
                assert!(
                    saved.starts_with(of_group(needs).as_bytes()),
                    "{magic} {color:?}"
                );
                assert_eq!(read, image, "{magic} {color:?}");
            }
            let (_, _, read) = edit(name, bytes, Some(HALF_RED));
            assert_eq!(*read.get_pixel(3, 1), Rgba([255, 127, 127, 255]), "{magic}");
        }
    }

    #[test]
    fn a_pam_file_keeps_its_transparency() {
        let pam = |depth: usize, kind: &str| {
            let header = format!(
                "P7\nWIDTH 5\nHEIGHT 2\nDEPTH {depth}\nMAXVAL 255\nTUPLTYPE {kind}\nENDHDR\n"
            );
            [header.as_bytes(), &vec![70; 10 * depth]].concat()
        };
        for (depth, kind, with_blue) in [
            (1, "GRAYSCALE", "RGB"),
            (2, "GRAYSCALE_ALPHA", "RGB_ALPHA"),
            (3, "RGB", "RGB"),
            (4, "RGB_ALPHA", "RGB_ALPHA"),
        ] {
            let bytes = pam(depth, kind);
            for (color, kind) in [
                (None, kind),
                (Some(BLUE), with_blue),
                (Some(HALF_RED), "RGB_ALPHA"),
            ] {
                let (saved, image, read) = edit("a.pnm", &bytes, color);
                let header = String::from_utf8_lossy(&saved);
                assert!(header.starts_with("P7\n"), "{header}");
                assert!(header.contains(&format!("TUPLTYPE {kind}\n")), "{header}");
                assert_eq!(read, image, "{kind}");
            }
        }
    }

    #[test]
    fn a_new_netpbm_file_is_of_the_kind_its_extension_names() {
        let gray = RgbaImage::from_pixel(4, 4, GRAY);
        let black = RgbaImage::from_pixel(4, 4, BLACK);
        for (image, name, magic) in [
            (&black, "a.pbm", "P4"),
            (&black, "a.PGM", "P5"),
            (&black, "a.ppm", "P6"),
            (&black, "a.pnm", "P6"),
            (&gray, "a.pbm", "P5"),
        ] {
            let saved = encode(image, Path::new(name), &Form::Other).unwrap();
            assert!(saved.starts_with(magic.as_bytes()), "{name}");
        }
    }

    /// A profile for colors of the kind `space`, as far as [`encode`] reads it.
    fn profile(space: &[u8; 4]) -> Vec<u8> {
        let mut icc = vec![7; 128];
        icc[16..20].copy_from_slice(space);
        icc
    }

    /// Camera data that only says the image is to be turned by 90 degrees.
    const TURNED: &[u8] = b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";

    fn jpeg(image: impl Into<DynamicImage>, quality: u8, space: &[u8; 4]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut bytes, quality);
        encoder.set_icc_profile(profile(space)).unwrap();
        encoder.set_exif_metadata(TURNED.to_vec()).unwrap();
        image.into().write_with_encoder(encoder).unwrap();
        bytes
    }

    /// Something for the quality to matter to.
    fn photo() -> RgbImage {
        RgbImage::from_fn(64, 48, |x, y| {
            let wave = ((x * x + 3 * y * y) / 90) as u8;
            Rgb([wave * 2, 255 - wave, (x * 4) as u8])
        })
    }

    fn form(bytes: &[u8]) -> (bool, u8, Option<Vec<u8>>, Option<Vec<u8>>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.jpg");
        std::fs::write(&path, bytes).unwrap();
        match Form::of(&path).unwrap() {
            Form::Jpeg {
                gray,
                quality,
                icc,
                exif,
            } => (gray, quality, icc, exif),
            _ => panic!("not a JPEG"),
        }
    }

    #[test]
    fn a_jpeg_file_keeps_its_quality_its_profile_and_its_rotation() {
        for (quality, kept) in [(40, 75), (75, 75), (88, 88), (100, 100)] {
            let bytes = jpeg(photo(), quality, b"RGB ");
            assert_eq!(form(&bytes).1, quality);
            let (saved, image, read) = edit("a.jpg", &bytes, None);
            let color = (false, kept, Some(profile(b"RGB ")), Some(TURNED.to_vec()));
            assert_eq!(form(&saved), color, "{quality}");
            let apart = |(a, b): (&u8, &u8)| a.abs_diff(*b);
            let most = image.iter().zip(read.iter()).map(apart).max();
            // At the quality it had, hardly a pixel changes.
            assert!(
                most <= Some(if kept == quality { 2 } else { 6 }),
                "{quality}: {most:?}"
            );
        }
        // A profile for other colors than are written is not kept.
        let (saved, ..) = edit("a.jpg", &jpeg(photo(), 90, b"CMYK"), None);
        assert_eq!(form(&saved).2, None);
    }

    #[test]
    fn the_tables_of_a_jpeg_file_are_read_in_both_sizes() {
        // Two tables in one segment, the second in 16 bits, after a segment of another kind.
        let mut bytes = b"\xff\xd8\xff\xe0\0\x04ab\xff\xdb\0\xc4\0".to_vec();
        bytes.extend([3; 64]);
        bytes.push(0x11);
        bytes.extend([1, 4].repeat(64));
        let tables = vec![(0, vec![3; 64]), (1, vec![260; 64])];
        assert_eq!(jpeg_tables(&bytes), tables);
        // A file cut off there is read as far as it goes.
        bytes.pop();
        assert_eq!(jpeg_tables(&bytes), []);
        assert_eq!(jpeg_quality(&bytes), JPEG_QUALITY);
    }

    #[test]
    fn a_gray_jpeg_file_stays_gray_until_a_color_is_copied_into_it() {
        let gray = DynamicImage::from(photo()).into_luma8();
        let bytes = jpeg(gray, 90, b"GRAY");
        let (saved, ..) = edit("a.jpeg", &bytes, None);
        assert!(form(&saved).0);
        assert_eq!(form(&saved).2, Some(profile(b"GRAY")));
        let (saved, ..) = edit("a.jpeg", &bytes, Some(BLUE));
        assert!(!form(&saved).0);
        assert_eq!(form(&saved).2, None);
    }

    #[test]
    fn what_is_transparent_is_white_in_a_jpeg_file() {
        let clear = RgbaImage::from_pixel(8, 8, Rgba([0, 0, 0, 0]));
        let saved = encode(&clear, Path::new("a.jpg"), &Form::Other).unwrap();
        let read = image::load_from_memory(&saved).unwrap().to_rgb8();
        assert!(read.pixels().all(|p| p.0 == [255; 3]));
        assert_eq!(form(&saved).1, JPEG_QUALITY);
    }

    #[test]
    fn an_image_the_format_cannot_hold_is_refused() {
        let wide = RgbaImage::new(65_536, 1);
        assert!(encode(&wide, Path::new("a.jpg"), &Form::Other).is_err());
        assert!(encode(&wide, Path::new("a.txt"), &Form::Other).is_err());
    }
}
