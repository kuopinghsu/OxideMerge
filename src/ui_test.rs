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

    /// Stable directory name for materialized fixtures (shown in the window chrome).
    pub fn slug(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Text => "text-compare",
            Self::ThreeWay => "three-way",
            Self::Folder => "folder",
            Self::Identical => "identical",
            Self::Table => "table",
            Self::Binary => "binary",
            Self::Xml => "xml",
            Self::Image => "image",
        }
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

    /// Copies this scenario's fixtures into a private tree with fixed modification times.
    ///
    /// Screenshots must not depend on checkout mtimes (git does not preserve them) or on
    /// accidental edits under `samples/`. The repo samples are never written.
    pub fn materialize_paths(self, repo: &Path) -> Result<Vec<PathBuf>, String> {
        let sources = self.resolve_paths(repo)?;
        if sources.is_empty() {
            return Ok(Vec::new());
        }
        // Path must be identical across runs: it appears in the tab title / path bar.
        // No process id — that alone made consecutive captures of folder differ.
        let root = std::env::temp_dir()
            .join("oxidemerge-ui-fixtures")
            .join(self.slug());
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).map_err(|e| format!("ui-test fixtures: {e}"))?;
        let mut out = Vec::with_capacity(sources.len());
        for (rel, src) in self.relative_paths().iter().zip(sources) {
            let dest = root.join(rel);
            copy_fixture(&src, &dest)?;
            out.push(dest);
        }
        // Stamp the whole tree after every copy. Parent dirs (e.g. `samples/`) are created by
        // `create_dir_all` and get a wall-clock mtime when children are written; stamping only
        // each dest would leave those intermediates wrong. Deepest paths first so a child's
        // stamp does not bump a parent we already fixed.
        stamp_fixture(&root)?;
        Ok(out)
    }
}

/// Stable mtime for every copied ui-test fixture (`2023-11-14 22:13:20 UTC`).
fn fixture_mtime() -> std::time::SystemTime {
    std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000)
}

fn copy_fixture(src: &Path, dest: &Path) -> Result<(), String> {
    if src.is_dir() {
        copy_dir_all(src, dest)
    } else {
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::copy(src, dest).map_err(|e| format!("copy {} → {}: {e}", src.display(), dest.display()))?;
        Ok(())
    }
}

fn copy_dir_all(src: &Path, dest: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    for entry in std::fs::read_dir(src).map_err(|e| format!("{}: {e}", src.display()))? {
        let entry = entry.map_err(|e| format!("{}: {e}", src.display()))?;
        let path = entry.path();
        let to = dest.join(entry.file_name());
        let ty = entry.file_type().map_err(|e| format!("{}: {e}", path.display()))?;
        if ty.is_dir() {
            copy_dir_all(&path, &to)?;
        } else if ty.is_file() {
            std::fs::copy(&path, &to)
                .map_err(|e| format!("copy {} → {}: {e}", path.display(), to.display()))?;
        }
        // Symlinks and specials are skipped: samples are plain files and folders.
    }
    Ok(())
}

fn stamp_fixture(path: &Path) -> Result<(), String> {
    let mut entries = if path.is_dir() {
        walkdir_entries(path)?
    } else {
        Vec::new()
    };
    entries.push(path.to_path_buf());
    entries.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    for entry in entries {
        set_mtime(&entry)?;
    }
    Ok(())
}

fn walkdir_entries(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))? {
            let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
            let path = entry.path();
            let ty = entry.file_type().map_err(|e| format!("{}: {e}", path.display()))?;
            if ty.is_dir() {
                stack.push(path.clone());
                out.push(path);
            } else if ty.is_file() {
                out.push(path);
            }
        }
    }
    Ok(out)
}

fn set_mtime(path: &Path) -> Result<(), String> {
    let file = open_to_stamp(path).map_err(|e| format!("{}: {e}", path.display()))?;
    file.set_modified(fixture_mtime())
        .map_err(|e| format!("mtime {}: {e}", path.display()))?;
    Ok(())
}

/// Opens `path` so its modification time can be changed.
///
/// Windows opens a folder only with `FILE_FLAG_BACKUP_SEMANTICS`, and `SetFileTime` only
/// when the handle is writable. A plain read open returns access denied (os error 5).
fn open_to_stamp(path: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let mut options = std::fs::OpenOptions::new();
        options.write(true);
        if path.is_dir() {
            // FILE_FLAG_BACKUP_SEMANTICS: a folder handle cannot be opened without it.
            options.custom_flags(0x0200_0000);
        }
        options.open(path)
    }
    #[cfg(not(windows))]
    {
        if path.is_dir() {
            std::fs::File::open(path)
        } else {
            std::fs::File::options().write(true).open(path)
        }
    }
}

/// Inner size and outer corner from an X11-style geometry string.
///
/// `1280x800` sets the size, `+100+100` sets the outer corner, and
/// `1280x800+100+100` sets both. Offsets are from the top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowGeometry {
    pub size: Option<[f32; 2]>,
    pub position: Option<egui::Pos2>,
}

/// Parse `1280x800+100+100`, `1280x800`, or `+100+100`.
pub fn parse_geometry(spec: &str) -> Result<WindowGeometry, String> {
    let raw = spec.trim().strip_prefix('=').unwrap_or(spec.trim()).trim();
    let spec = raw.replace('×', "x");
    if spec.is_empty() {
        return Err(geometry_error(raw));
    }
    let (size_src, pos_src) = match spec.as_bytes().first() {
        Some(b'+' | b'-') => (None, Some(spec.as_str())),
        _ => {
            let x_at = spec
                .find(['x', 'X'])
                .ok_or_else(|| geometry_error(&spec))?;
            let width = spec[..x_at].trim();
            let after = spec[x_at + 1..].trim_start();
            let height_len = leading_number(after).ok_or_else(|| geometry_error(&spec))?;
            let (height, rest) = after.split_at(height_len);
            let size = format!("{width}x{height}");
            let rest = rest.trim();
            if rest.is_empty() {
                (Some(size), None)
            } else {
                (Some(size), Some(rest))
            }
        }
    };
    let size = size_src
        .map(|s| {
            parse_window_size(&s).map_err(|e| {
                let e = e.replace("--window-size", "--geometry");
                if e.starts_with("--geometry") {
                    e
                } else {
                    format!("--geometry: {e}")
                }
            })
        })
        .transpose()?;
    let position = pos_src.map(parse_corner).transpose()?;
    if size.is_none() && position.is_none() {
        return Err(geometry_error(&spec));
    }
    Ok(WindowGeometry { size, position })
}

fn geometry_error(spec: &str) -> String {
    format!(
        "--geometry expects WIDTHxHEIGHT+X+Y, for example 1280x800+100+100, got {spec:?}"
    )
}

fn leading_number(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i < b.len() && b[i] == b'.' {
        let dot = i;
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == dot + 1 {
            return None;
        }
    }
    (i > 0).then_some(i)
}

fn parse_corner(s: &str) -> Result<egui::Pos2, String> {
    let s = s.trim();
    // A minus offset in X11 is measured from the far edge. That needs the
    // screen size, so only +X+Y, from the top left, is accepted.
    if s.contains('-') {
        return Err(
            "--geometry position is +X+Y, the outer corner from the top left".to_string(),
        );
    }
    let (x, rest) = signed_number(s).ok_or_else(|| geometry_error(s))?;
    let (y, rest) = signed_number(rest).ok_or_else(|| geometry_error(s))?;
    if !rest.trim().is_empty() || !x.is_finite() || !y.is_finite() {
        return Err(
            "--geometry position is +X+Y, the outer corner from the top left".to_string(),
        );
    }
    Ok(egui::pos2(x, y))
}

fn signed_number(s: &str) -> Option<(f32, &str)> {
    let s = s.trim_start();
    let sign = *s.as_bytes().first()?;
    if sign != b'+' && sign != b'-' {
        return None;
    }
    let digits = s[1..].trim_start();
    let n = leading_number(digits)?;
    let value: f32 = digits[..n].parse().ok()?;
    let value = if sign == b'-' { -value } else { value };
    Some((value, &digits[n..]))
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
    if !width.is_finite() || !height.is_finite() {
        return Err(format!("--window-size out of range: {s:?}"));
    }
    let min = crate::ui::theme::MIN_WINDOW;
    if width < min.x || height < min.y {
        return Err(format!(
            "--window-size is smaller than the minimum {:.0}x{:.0}: {s:?}",
            min.x, min.y
        ));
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
        assert!(parse_window_size("400x300").is_err());
        assert!(parse_window_size("wide").is_err());
    }

    #[test]
    fn geometry_parses_size_and_corner() {
        let both = parse_geometry("1280x800+100+100").unwrap();
        assert_eq!(both.size, Some([1280.0, 800.0]));
        assert_eq!(both.position, Some(egui::pos2(100.0, 100.0)));
        let sized = parse_geometry("=900×600").unwrap();
        assert_eq!(sized.size, Some([900.0, 600.0]));
        assert_eq!(sized.position, None);
        let placed = parse_geometry("+0+100").unwrap();
        assert_eq!(placed.size, None);
        assert_eq!(placed.position, Some(egui::pos2(0.0, 100.0)));
        let spaced = parse_geometry("1280X800 +0+0").unwrap();
        assert_eq!(spaced.size, Some([1280.0, 800.0]));
        assert_eq!(spaced.position, Some(egui::pos2(0.0, 0.0)));
        let gaps = parse_geometry("1280 x 800 + 10 + 20").unwrap();
        assert_eq!(gaps.size, Some([1280.0, 800.0]));
        assert_eq!(gaps.position, Some(egui::pos2(10.0, 20.0)));
        assert!(parse_geometry("1280x800+100").is_err());
        assert_eq!(
            parse_geometry("+10 +20").unwrap().position,
            Some(egui::pos2(10.0, 20.0))
        );
        assert!(parse_geometry("10x10+100+100").is_err());
        assert!(parse_geometry("400x300+100+100").is_err());
        assert!(parse_geometry("-10+100").is_err());
        assert!(parse_geometry("+100-0").is_err());
        assert!(parse_geometry("wide").is_err());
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
    fn materialized_fixtures_are_copies_with_fixed_mtime() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let paths = Scenario::Folder
            .materialize_paths(&root)
            .expect("materialize folder samples");
        assert_eq!(paths.len(), 2);
        let fixture_root = std::env::temp_dir()
            .join("oxidemerge-ui-fixtures")
            .join(Scenario::Folder.slug());
        assert!(
            paths.iter().all(|p| p.starts_with(&fixture_root)),
            "expected paths under {}",
            fixture_root.display()
        );
        for p in &paths {
            assert!(p.exists(), "{}", p.display());
            assert!(
                !p.starts_with(root.join("samples")),
                "must not open the repo samples in place: {}",
                p.display()
            );
        }
        // Every file and directory under the private tree, including parents created by
        // create_dir_all (e.g. `samples/`), must carry the fixed mtime.
        let mut stack = vec![fixture_root];
        let mut checked = 0usize;
        while let Some(dir) = stack.pop() {
            assert_eq!(
                std::fs::metadata(&dir).unwrap().modified().unwrap(),
                fixture_mtime(),
                "{}",
                dir.display()
            );
            checked += 1;
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.is_file() {
                    assert_eq!(
                        std::fs::metadata(&path).unwrap().modified().unwrap(),
                        fixture_mtime(),
                        "{}",
                        path.display()
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked > 2, "expected a full tree, checked {checked}");
        // Repo samples stay untouched (still present).
        assert!(root.join("samples/left").is_dir());
        assert!(root.join("samples/right").is_dir());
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
