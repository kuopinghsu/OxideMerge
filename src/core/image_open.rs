//! Reading an image file as RGBA pixels. No decoder used here but the one for BMP can read a part
//! of an image, so all of it is decoded, into the memory that it is kept in.
use image::{ColorType, DynamicImage, ImageDecoder, ImageReader, ImageResult, Limits, RgbaImage};
use std::path::Path;

/// The image in `path`, whose format is told by the name. A file whose image takes more than
/// 512 MB is refused.
pub fn open(path: &Path) -> ImageResult<RgbaImage> {
    let mut decoder = ImageReader::open(path)?.into_decoder()?;
    let mut limits = Limits::default();
    limits.reserve(decoder.total_bytes())?;
    decoder.set_limits(limits)?;
    let (width, height) = decoder.dimensions();
    let bytes = match decoder.color_type() {
        ColorType::L8 => 1,
        ColorType::La8 => 2,
        ColorType::Rgb8 => 3,
        _ => return Ok(DynamicImage::from_decoder(decoder)?.into_rgba8()),
    };
    // Decoded to the end of the buffer and spread out from its start: a pixel is written where the
    // ones before it were read.
    let count = width as usize * height as usize;
    let mut buffer = vec![0; count * 4];
    let from = count * (4 - bytes);
    decoder.read_image(&mut buffer[from..])?;
    for i in 0..count {
        let at = from + i * bytes;
        let pixel = match bytes {
            1 => [buffer[at], buffer[at], buffer[at], 255],
            2 => [buffer[at], buffer[at], buffer[at], buffer[at + 1]],
            _ => [buffer[at], buffer[at + 1], buffer[at + 2], 255],
        };
        buffer[i * 4..i * 4 + 4].copy_from_slice(&pixel);
    }
    let image = RgbaImage::from_raw(width, height, buffer);
    Ok(image.expect("four bytes for each pixel"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, GrayAlphaImage, GrayImage, RgbImage};

    #[test]
    fn images_are_read_as_the_decoder_converts_them() {
        let dir = tempfile::tempdir().unwrap();
        let shade = |x: u32, y: u32, n: u32| ((x * 7 + y * 31) * n % 256) as u8;
        for (w, h) in [(1, 1), (5, 3), (64, 33)] {
            let gray = GrayImage::from_fn(w, h, |x, y| [shade(x, y, 1)].into());
            let gray_alpha =
                GrayAlphaImage::from_fn(w, h, |x, y| [shade(x, y, 1), shade(x, y, 3)].into());
            let color = RgbImage::from_fn(w, h, |x, y| [1, 3, 5].map(|n| shade(x, y, n)).into());
            let clear =
                RgbaImage::from_fn(w, h, |x, y| [1, 3, 5, 7].map(|n| shade(x, y, n)).into());
            let deep = DynamicImage::from(color.clone()).into_rgb16();
            let images: [(&str, DynamicImage); 9] = [
                ("gray.png", gray.clone().into()),
                ("gray.jpg", gray.clone().into()),
                ("gray.tiff", gray.into()),
                ("gray-alpha.png", gray_alpha.into()),
                ("color.png", color.clone().into()),
                ("color.bmp", color.clone().into()),
                ("color.jpg", color.into()),
                ("clear.png", clear.into()),
                ("deep.png", deep.into()),
            ];
            for (name, image) in images {
                let path = dir.path().join(name);
                image.save(&path).unwrap();
                let whole = image::open(&path).unwrap().into_rgba8();
                assert_eq!(open(&path).unwrap(), whole, "{name} {w}x{h}");
            }
        }
        std::fs::write(dir.path().join("broken.png"), b"\x89PNG\r\n\x1a\nno").unwrap();
        assert!(open(&dir.path().join("broken.png")).is_err());
    }
}
