//! Developer UI regression harness (R1): named scenarios over sample fixtures.
//!
//! Maps `--ui-test --scenario …` onto the existing window + `OXIDEMERGE_SCREENSHOT*` path
//! without a separate test binary.

use std::path::{Path, PathBuf};

/// Built-in scenarios that open known sample fixtures (or the start page).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    Start,
    Text,
    ThreeWay,
    Folder,
    Identical,
    Table,
    Binary,
    Xml,
    Image,
}

impl Scenario {
    pub fn parse(name: &str) -> Result<Self, String> {
        let key = name.trim().to_ascii_lowercase().replace('_', "-");
        Ok(match key.as_str() {
            "start" | "start-page" => Self::Start,
            "text" | "text-compare" => Self::Text,
            "three-way" | "3-way" | "merge" => Self::ThreeWay,
            "folder" | "folder-compare" => Self::Folder,
            "identical" => Self::Identical,
            "table" | "csv" => Self::Table,
            "binary" => Self::Binary,
            "xml" | "tree" => Self::Xml,
            "image" => Self::Image,
            _ => {
                return Err(format!(
                    "unknown --scenario {name:?}; expected one of: start, text-compare, \
                     three-way, folder, identical, table, binary, xml, image"
                ));
            }
        })
    }

    /// Paths relative to the repository root (empty = start page).
    pub fn relative_paths(self) -> &'static [&'static str] {
        match self {
            Self::Start => &[],
            Self::Text => &[
                "samples/left/text/encoding.txt",
                "samples/right/text/encoding.txt",
            ],
            Self::ThreeWay => &[
                "samples/three/left.txt",
                "samples/three/base.txt",
                "samples/three/right.txt",
            ],
            Self::Folder => &["samples/left", "samples/right"],
            Self::Identical => &["samples/left/same.txt", "samples/right/same.txt"],
            Self::Table => &[
                "samples/tables/orders-left.csv",
                "samples/tables/orders-right.csv",
            ],
            Self::Binary => &["samples/left/blob.bin", "samples/right/blob.bin"],
            Self::Xml => &[
                "samples/xml/catalog-left.xml",
                "samples/xml/catalog-right.xml",
            ],
            Self::Image => &["samples/left/picture.png", "samples/right/picture.png"],
        }
    }

    pub fn resolve_paths(self, repo: &Path) -> Result<Vec<PathBuf>, String> {
        let mut out = Vec::new();
        for rel in self.relative_paths() {
            let path = repo.join(rel);
            if !path.exists() {
                return Err(format!(
                    "scenario fixture missing: {} ({})",
                    path.display(),
                    rel
                ));
            }
            out.push(path);
        }
        Ok(out)
    }
}

/// Parse `1280x800` / `1280×800` into logical inner size.
pub fn parse_window_size(s: &str) -> Result<[f32; 2], String> {
    let s = s.trim().replace('×', "x");
    let (w, h) = s
        .split_once(['x', 'X', ','])
        .ok_or_else(|| format!("--window-size expects WIDTHxHEIGHT, got {s:?}"))?;
    let width: f32 = w
        .trim()
        .parse()
        .map_err(|_| format!("invalid window width in {s:?}"))?;
    let height: f32 = h
        .trim()
        .parse()
        .map_err(|_| format!("invalid window height in {s:?}"))?;
    if !(width >= 200.0 && height >= 200.0 && width.is_finite() && height.is_finite()) {
        return Err(format!("--window-size out of range: {s:?}"));
    }
    Ok([width, height])
}

/// Repository root containing `samples/` (walks up from `cwd` and the executable).
pub fn find_repo_root() -> Result<PathBuf, String> {
    let mut candidates = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.to_path_buf());
            // target/release or target/debug
            if let Some(parent) = dir.parent() {
                candidates.push(parent.to_path_buf());
                if let Some(root) = parent.parent() {
                    candidates.push(root.to_path_buf());
                }
            }
        }
    }
    for start in candidates {
        let mut dir = start;
        for _ in 0..8 {
            if dir.join("samples").is_dir() && dir.join("Cargo.toml").is_file() {
                return Ok(dir);
            }
            if !dir.pop() {
                break;
            }
        }
    }
    Err("could not find the OxideMerge repository root (looked for samples/ + Cargo.toml)".into())
}

/// Isolated config directory for a UI-test run when `OXIDEMERGE_CONFIG_DIR` is unset.
pub fn ensure_isolated_config_dir() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("OXIDEMERGE_CONFIG_DIR") {
        return Ok(PathBuf::from(dir));
    }
    let dir = std::env::temp_dir().join(format!(
        "oxidemerge-ui-test-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).map_err(|e| format!("ui-test config dir: {e}"))?;
    // SAFETY: single-threaded startup before Config::load; parent owns the process env.
    unsafe {
        std::env::set_var("OXIDEMERGE_CONFIG_DIR", &dir);
    }
    Ok(dir)
}

/// Result of comparing two RGBA screenshots.
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenshotDiff {
    pub width_a: u32,
    pub height_a: u32,
    pub width_b: u32,
    pub height_b: u32,
    pub mismatched_pixels: u64,
    pub total_pixels: u64,
    pub max_channel_delta: u8,
    pub mean_abs_delta: f64,
}

impl ScreenshotDiff {
    pub fn mismatch_ratio(&self) -> f64 {
        if self.total_pixels == 0 {
            0.0
        } else {
            self.mismatched_pixels as f64 / self.total_pixels as f64
        }
    }

    /// Tight default: sizes must match; at most 0.2% of pixels may differ, and mean |Δ| ≤ 3.
    pub fn within_default_tolerance(&self) -> bool {
        self.within_tolerance(0.002, 3.0)
    }

    pub fn within_tolerance(&self, max_mismatch_ratio: f64, max_mean_abs: f64) -> bool {
        self.width_a == self.width_b
            && self.height_a == self.height_b
            && self.mismatch_ratio() <= max_mismatch_ratio
            && self.mean_abs_delta <= max_mean_abs
    }
}

/// Compare two PNG files as 8-bit RGBA. Dimensions may differ (reported, not resized).
pub fn diff_screenshot_files(actual: &Path, baseline: &Path) -> Result<ScreenshotDiff, String> {
    let a = std::fs::read(actual).map_err(|e| format!("{}: {e}", actual.display()))?;
    let b = std::fs::read(baseline).map_err(|e| format!("{}: {e}", baseline.display()))?;
    diff_screenshot_pngs(&a, &b)
}

pub fn diff_screenshot_pngs(actual_png: &[u8], baseline_png: &[u8]) -> Result<ScreenshotDiff, String> {
    let a = image::load_from_memory(actual_png)
        .map_err(|e| format!("actual PNG: {e}"))?
        .to_rgba8();
    let b = image::load_from_memory(baseline_png)
        .map_err(|e| format!("baseline PNG: {e}"))?
        .to_rgba8();
    let (wa, ha) = a.dimensions();
    let (wb, hb) = b.dimensions();
    if (wa, ha) != (wb, hb) {
        return Ok(ScreenshotDiff {
            width_a: wa,
            height_a: ha,
            width_b: wb,
            height_b: hb,
            mismatched_pixels: (wa as u64) * (ha as u64).max(1),
            total_pixels: (wa as u64) * (ha as u64).max(1),
            max_channel_delta: 255,
            mean_abs_delta: 255.0,
        });
    }
    let mut mismatched = 0u64;
    let mut sum = 0u64;
    let mut max_delta = 0u8;
    let pixels = wa as u64 * ha as u64;
    for (pa, pb) in a.pixels().zip(b.pixels()) {
        let mut pixel_delta = 0u8;
        for i in 0..4 {
            let d = pa.0[i].abs_diff(pb.0[i]);
            pixel_delta = pixel_delta.max(d);
            sum += u64::from(d);
        }
        max_delta = max_delta.max(pixel_delta);
        if pixel_delta > 0 {
            mismatched += 1;
        }
    }
    let mean = if pixels == 0 {
        0.0
    } else {
        sum as f64 / (pixels as f64 * 4.0)
    };
    Ok(ScreenshotDiff {
        width_a: wa,
        height_a: ha,
        width_b: wb,
        height_b: hb,
        mismatched_pixels: mismatched,
        total_pixels: pixels,
        max_channel_delta: max_delta,
        mean_abs_delta: mean,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgba, RgbaImage};

    fn png_bytes(img: &RgbaImage) -> Vec<u8> {
        let mut buf = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut buf);
        img.write_with_encoder(encoder).unwrap();
        buf
    }

    #[test]
    fn scenarios_parse_and_list_fixtures() {
        assert_eq!(Scenario::parse("text-compare").unwrap(), Scenario::Text);
        assert_eq!(Scenario::parse("3-way").unwrap(), Scenario::ThreeWay);
        assert!(Scenario::Start.relative_paths().is_empty());
        assert_eq!(Scenario::Text.relative_paths().len(), 2);
        assert!(Scenario::parse("nope").is_err());
    }

    #[test]
    fn window_size_parses() {
        assert_eq!(parse_window_size("1280x800").unwrap(), [1280.0, 800.0]);
        assert_eq!(parse_window_size("900×600").unwrap(), [900.0, 600.0]);
        assert!(parse_window_size("10x10").is_err());
        assert!(parse_window_size("wide").is_err());
    }

    #[test]
    fn sample_fixtures_exist_in_this_checkout() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        for scenario in [
            Scenario::Text,
            Scenario::ThreeWay,
            Scenario::Folder,
            Scenario::Identical,
            Scenario::Table,
            Scenario::Binary,
            Scenario::Xml,
            Scenario::Image,
        ] {
            scenario
                .resolve_paths(&root)
                .unwrap_or_else(|e| panic!("{scenario:?}: {e}"));
        }
    }

    #[test]
    fn identical_pngs_pass_tolerance() {
        let img: RgbaImage = ImageBuffer::from_pixel(4, 4, Rgba([10, 20, 30, 255]));
        let bytes = png_bytes(&img);
        let diff = diff_screenshot_pngs(&bytes, &bytes).unwrap();
        assert_eq!(diff.mismatched_pixels, 0);
        assert!(diff.within_default_tolerance());
    }

    #[test]
    fn small_pixel_change_is_measured() {
        let a: RgbaImage = ImageBuffer::from_pixel(2, 2, Rgba([0, 0, 0, 255]));
        let mut b = a.clone();
        b.put_pixel(0, 0, Rgba([10, 0, 0, 255]));
        let diff = diff_screenshot_pngs(&png_bytes(&a), &png_bytes(&b)).unwrap();
        assert_eq!(diff.mismatched_pixels, 1);
        assert_eq!(diff.max_channel_delta, 10);
        // 1/4 pixels differ → over the default 0.2% ratio.
        assert!(!diff.within_default_tolerance());
        assert!(diff.within_tolerance(0.3, 3.0));
    }

    #[test]
    fn sparse_noise_within_default_tolerance() {
        let a: RgbaImage = ImageBuffer::from_pixel(100, 100, Rgba([0, 0, 0, 255]));
        let mut b = a.clone();
        b.put_pixel(50, 50, Rgba([2, 0, 0, 255]));
        let diff = diff_screenshot_pngs(&png_bytes(&a), &png_bytes(&b)).unwrap();
        assert_eq!(diff.mismatched_pixels, 1);
        assert!(diff.within_default_tolerance());
    }

    #[test]
    fn size_mismatch_fails_tolerance() {
        let a: RgbaImage = ImageBuffer::from_pixel(2, 2, Rgba([0, 0, 0, 255]));
        let b: RgbaImage = ImageBuffer::from_pixel(3, 2, Rgba([0, 0, 0, 255]));
        let diff = diff_screenshot_pngs(&png_bytes(&a), &png_bytes(&b)).unwrap();
        assert!(!diff.within_default_tolerance());
    }
}
