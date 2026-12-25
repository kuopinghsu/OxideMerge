//! Loads system fonts so that CJK and other scripts render (egui's built-in fonts are Latin/Cyrillic/Greek only).

use egui::{FontData, FontDefinitions, FontFamily, FontTweak};
use std::sync::Arc;

const WIN_TW: &[&str] = &["msjh.ttc", "mingliub.ttc"];
const WIN_CN: &[&str] = &["msyh.ttc", "simsun.ttc"];
const WIN_JA: &[&str] = &["YuGothM.ttc", "meiryo.ttc", "msgothic.ttc"];
const WIN_KO: &[&str] = &["malgun.ttf", "gulim.ttc"];

const UNIX_HAN: &[&str] = &[
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
    "/usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc",
    "/System/Library/Fonts/PingFang.ttc",
    "/System/Library/Fonts/Hiragino Sans GB.ttc",
    "/Library/Fonts/Arial Unicode.ttf",
];
const UNIX_HANGUL: &[&str] = &[
    "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
    "/System/Library/Fonts/AppleSDGothicNeo.ttc",
];

/// Fonts for the scripts a PDF report may need beyond the fallbacks of [`fallbacks`]: Windows
/// files, Unix paths and a fontconfig language for Hebrew, Arabic (with its presentation forms)
/// and Thai.
const DOCUMENT_SCRIPTS: &[(&[&str], &[&str], &str)] = &[
    (
        &["segoeui.ttf", "tahoma.ttf"],
        &[
            "/usr/share/fonts/truetype/noto/NotoSansHebrew-Regular.ttf",
            "/usr/share/fonts/noto/NotoSansHebrew-Regular.ttf",
            "/System/Library/Fonts/SFHebrew.ttf",
            "/System/Library/Fonts/Supplemental/Arial.ttf",
        ],
        "he",
    ),
    (
        &["segoeui.ttf", "tahoma.ttf"],
        &[
            "/usr/share/fonts/truetype/noto/NotoSansArabic-Regular.ttf",
            "/usr/share/fonts/noto/NotoSansArabic-Regular.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/System/Library/Fonts/GeezaPro.ttc",
            "/System/Library/Fonts/Supplemental/Arial.ttf",
        ],
        "ar",
    ),
    (
        &["leelawui.ttf", "tahoma.ttf"],
        &[
            "/usr/share/fonts/truetype/noto/NotoSansThai-Regular.ttf",
            "/usr/share/fonts/noto/NotoSansThai-Regular.ttf",
            "/usr/share/fonts/truetype/tlwg/Garuda.ttf",
            "/System/Library/Fonts/Supplemental/Tahoma.ttf",
        ],
        "th",
    ),
];

const UI_FONTS: &[&str] = &[
    "C:\\Windows\\Fonts\\segoeui.ttf",
    "/System/Library/Fonts/SFNS.ttf",
    "/usr/share/fonts/truetype/inter/Inter-Regular.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
];
const UI_SEMIBOLD_FONTS: &[&str] = &[
    "C:\\Windows\\Fonts\\seguisb.ttf",
    "/usr/share/fonts/truetype/inter/Inter-SemiBold.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-SemiBold.ttf",
    "/usr/share/fonts/noto/NotoSans-SemiBold.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
];
const MONO_FONTS: &[&str] = &[
    "C:\\Windows\\Fonts\\CascadiaMono.ttf",
    "C:\\Windows\\Fonts\\consola.ttf",
    "/System/Library/Fonts/SFNSMono.ttf",
    "/System/Library/Fonts/Menlo.ttc",
    "/usr/share/fonts/truetype/jetbrains-mono/JetBrainsMono-Regular.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
];

/// Paths of Windows font files; under WSL they are reachable through the mounted C: drive.
fn windows_fonts(names: &[&str]) -> Vec<String> {
    let dir = if cfg!(windows) {
        "C:\\Windows\\Fonts\\"
    } else if cfg!(target_os = "linux") {
        "/mnt/c/Windows/Fonts/"
    } else {
        return Vec::new();
    };
    names.iter().map(|n| format!("{dir}{n}")).collect()
}

/// Asks fontconfig for the preferred sans-serif font that supports `lang` (e.g. "zh-tw").
fn fontconfig(lang: &str) -> Option<String> {
    if cfg!(windows) {
        return None;
    }
    let out = std::process::Command::new("fc-match")
        .args([
            "-s",
            "-f",
            "%{file}\t%{lang}\n",
            &format!("sans-serif:lang={lang}"),
        ])
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).lines().find_map(|l| {
        let (file, langs) = l.split_once('\t')?;
        langs
            .split('|')
            .any(|x| x == lang)
            .then(|| file.to_string())
    })
}

/// Native Windows fonts, then well-known Unix paths, then fontconfig (queried lazily), then the
/// Windows fonts of a WSL host as a last resort.
fn system_fonts(
    win: Vec<&'static str>,
    unix: Vec<String>,
    fc_langs: Vec<&'static str>,
) -> impl Iterator<Item = String> {
    let win = windows_fonts(&win);
    let (native_win, wsl_win) = if cfg!(windows) {
        (win, Vec::new())
    } else {
        (Vec::new(), win)
    };
    native_win
        .into_iter()
        .chain(unix)
        .chain(fc_langs.into_iter().filter_map(fontconfig))
        .chain(wsl_win)
}

/// Ascent and row height as a fraction of the em square (hhea metrics, same source egui uses).
#[derive(Clone, Copy)]
struct VMetrics {
    asc: f32,
    row: f32,
}

fn vertical_metrics(bytes: &[u8], index: u32) -> Option<VMetrics> {
    let face = ttf_parser::Face::parse(bytes, index).ok()?;
    let upem = f32::from(face.units_per_em());
    if upem <= 0.0 {
        return None;
    }
    let asc = f32::from(face.ascender()) / upem;
    let desc = f32::from(face.descender()) / upem;
    let gap = f32::from(face.line_gap()) / upem;
    Some(VMetrics {
        asc,
        row: asc - desc + gap,
    })
}

/// How much larger Windows draws Consolas, its code font where Cascadia Mono is missing, than
/// the size asked for.
/// Consolas's letters are smaller than macOS's SF Mono at the same size, so at 13/12 of it a
/// 12-point Consolas looks as large as 12-point SF Mono. Its rows keep the height of the size
/// asked for, so code lines are as far apart as on macOS. This holds wherever code text is
/// drawn, at the code size in the editors and at the interface's sizes in dialogs and lists.
const CONSOLAS_SCALE: f32 = 13.0 / 12.0;

/// `bytes` with face `index` drawn `scale` times larger at every size while its rows keep
/// their height: its em square is made `scale` times smaller, and the line metrics egui reads
/// a row's height from shrink with it (the ascender, descender and line gap of `hhea`, and the
/// typographic and Windows ones of `OS/2`). The line gap is moved above the text: egui puts it
/// all below, which draws a face with a gap high in its row, Consolas's letters a sixth of an
/// em above the middle where SF Mono's are at it. The glyphs keep their outlines and advances
/// in font units. Done in the file rather than with `FontTweak::scale`, which egui's
/// `glyph_width` leaves out: every measure of the face then agrees. `None` when the file has
/// no face `index`, or no `head` or `hhea` table.
fn enlarge_face(bytes: &[u8], index: u32, scale: f32) -> Option<Vec<u8>> {
    let be16 = |at: usize| Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
    let be32 = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let dir = if bytes.get(..4)? == b"ttcf" {
        if index >= be32(8)? {
            return None;
        }
        be32(12 + 4 * index as usize)? as usize
    } else if index == 0 {
        0
    } else {
        return None;
    };
    // Each table's tag, start and length.
    let tables: Vec<([u8; 4], usize, usize)> = (0..usize::from(be16(dir + 4)?))
        .map(|table| {
            let record = dir + 12 + 16 * table;
            Some((
                bytes.get(record..record + 4)?.try_into().ok()?,
                be32(record + 8)? as usize,
                be32(record + 12)? as usize,
            ))
        })
        .collect::<Option<_>>()?;
    // A table's start, when it is at least `len` bytes long, as the fields read here need.
    let start = |tag: &[u8; 4], len: usize| {
        tables
            .iter()
            .find(|(t, _, l)| t == tag && *l >= len)
            .map(|(_, s, _)| *s)
    };
    let head = start(b"head", 20)?;
    let hhea = start(b"hhea", 10)?;
    // The typographic and Windows metrics end at byte 78, past a short version 0 table.
    let os2 = start(b"OS/2", 78);
    let upem = be16(head + 18)?;
    let smaller = (f32::from(upem) / scale).round().clamp(16.0, 16384.0) as u16;
    let factor = f32::from(smaller) / f32::from(upem);
    let mut out = bytes.to_vec();
    out[head + 18..head + 20].copy_from_slice(&smaller.to_be_bytes());
    // Offsets in each table, and whether the value is signed.
    let mut fields: Vec<(usize, bool)> = [4, 6, 8].iter().map(|o| (hhea + o, true)).collect();
    if let Some(os2) = os2 {
        fields.extend(
            [(68, true), (70, true), (72, true), (74, false), (76, false)]
                .map(|(o, s)| (os2 + o, s)),
        );
    }
    for (at, signed) in fields {
        let raw = be16(at)?;
        let value = if signed {
            f32::from(raw as i16)
        } else {
            f32::from(raw)
        };
        let scaled = (value * factor).round();
        let raw = if signed {
            scaled as i16 as u16
        } else {
            scaled as u16
        };
        out[at..at + 2].copy_from_slice(&raw.to_be_bytes());
    }
    // The gap goes on top of the ascender: rows as tall, the text in their middle.
    let mut gap_on_top = |ascender: usize, gap: usize| -> Option<()> {
        let read = |at: usize| Some(i16::from_be_bytes(out.get(at..at + 2)?.try_into().ok()?));
        let (asc, line_gap) = (read(ascender)?, read(gap)?.max(0));
        out[ascender..ascender + 2].copy_from_slice(&asc.saturating_add(line_gap).to_be_bytes());
        out[gap..gap + 2].copy_from_slice(&0i16.to_be_bytes());
        Some(())
    };
    gap_on_top(hhea + 4, hhea + 8)?;
    if let Some(os2) = os2 {
        gap_on_top(os2 + 68, os2 + 72)?;
    }
    Some(out)
}

/// The weight Windows draws Cascadia Mono at, its code font by default: lighter than regular
/// (400), as SF Mono's default instance on macOS is (about 295). At 300 code text draws within
/// a twentieth of the ink SF Mono does; at 400 it drew two thirds more.
const CASCADIA_WEIGHT: f32 = 300.0;

/// On Windows, makes the desktop's code font `name` look as macOS's SF Mono does (see
/// [`fit_code_face`]). `desktop` says the font is the desktop's: one chosen in Options is drawn
/// as it is, unless it is missing and the built-in list stood in for it.
fn fit_desktop_code_font(fonts: &mut FontDefinitions, name: &str, desktop: bool) {
    if !cfg!(windows) || !desktop {
        return;
    }
    if let Some(fitted) = fonts
        .font_data
        .get(name)
        .and_then(|data| fit_code_face(data))
    {
        fonts.font_data.insert(name.to_owned(), Arc::new(fitted));
    }
}

/// `data` drawn as SF Mono is on macOS, when it is Windows' code font: Cascadia Mono at
/// [`CASCADIA_WEIGHT`] (within its weight axis; a static face is left as it is), or Consolas
/// [`CONSOLAS_SCALE`] larger with the rows of its size. `None` for any other face.
fn fit_code_face(data: &FontData) -> Option<FontData> {
    let bytes: &[u8] = (*data.font).as_ref();
    let ps = ttf_parser::Face::parse(bytes, data.index)
        .ok()
        .and_then(|face| postscript_name(&face))?;
    if ps.starts_with("CascadiaMono") {
        let axis = data
            .variation_axes()
            .into_iter()
            .find(|axis| axis.tag.to_be_bytes() == *b"wght")?;
        let mut lighter = data.clone();
        lighter.tweak.coords = egui::epaint::text::VariationCoords::new([(
            b"wght",
            axis.range.clamp(CASCADIA_WEIGHT),
        )]);
        Some(lighter)
    } else if ps == "Consolas" {
        let enlarged = enlarge_face(bytes, data.index, CONSOLAS_SCALE)?;
        let mut larger = FontData::from_owned(enlarged).tweak(data.tweak.clone());
        larger.index = data.index;
        Some(larger)
    } else {
        None
    }
}

/// `FontTweak::y_offset_factor` that puts `fallback` on `primary`'s baseline.
///
/// egui centers a fallback font's em box on the primary font
/// (`ascent + 0.5 * (primary_row - fallback_row)`). San Francisco and the macOS CJK fonts
/// do not share an ascent or line gap — Hiragino's line gap is half an em — so Chinese and
/// Latin glyphs on one line sit at different heights. This cancels that shift.
fn baseline_offset_factor(primary: VMetrics, fallback: VMetrics) -> f32 {
    primary.asc - fallback.asc - 0.5 * (primary.row - fallback.row)
}

fn postscript_name(face: &ttf_parser::Face<'_>) -> Option<String> {
    face.names().into_iter().find_map(|n| {
        if n.name_id != ttf_parser::name_id::POST_SCRIPT_NAME {
            return None;
        }
        // Some fonts (Apple SD Gothic Neo) keep their names only in Macintosh records, which
        // `to_string` does not decode. PostScript names are printable ASCII, the same in Mac
        // Roman.
        n.to_string().or_else(|| {
            (n.platform_id == ttf_parser::PlatformId::Macintosh
                && n.name.iter().all(|b| b.is_ascii_graphic()))
            .then(|| n.name.iter().map(|&b| char::from(b)).collect())
        })
    })
}

/// Face whose PostScript name is one of `prefs`, or face 0 when none match.
fn face_index(bytes: &[u8], prefs: &[&str]) -> u32 {
    for pref in prefs {
        let mut index = 0u32;
        while let Ok(face) = ttf_parser::Face::parse(bytes, index) {
            if postscript_name(&face).as_deref() == Some(*pref) {
                return index;
            }
            index += 1;
            if index >= 64 {
                break;
            }
        }
    }
    0
}

/// The faces of a Han font collection to draw `lang` with, best first: PingFang's on macOS, Noto
/// Sans CJK's on Linux. The faces of one file differ in regional shapes, so `，` and `。` are in
/// the middle of their square in Taiwan and at its lower left in Japan and mainland China.
fn han_face_prefs(lang: &str) -> &'static [&'static str] {
    match lang {
        "zh-TW" => &[
            "PingFangTC-Regular",
            "PingFangSC-Regular",
            "PingFangHK-Regular",
            "NotoSansCJKtc-Regular",
        ],
        "zh-HK" => &[
            "PingFangHK-Regular",
            "PingFangTC-Regular",
            "PingFangSC-Regular",
            "NotoSansCJKhk-Regular",
            "NotoSansCJKtc-Regular",
        ],
        "ja" => &[
            "PingFangSC-Regular",
            "PingFangTC-Regular",
            "PingFangHK-Regular",
            "NotoSansCJKjp-Regular",
        ],
        "ko" => &[
            "PingFangSC-Regular",
            "PingFangTC-Regular",
            "PingFangHK-Regular",
            "NotoSansCJKkr-Regular",
        ],
        _ => &[
            "PingFangSC-Regular",
            "PingFangTC-Regular",
            "PingFangHK-Regular",
            "NotoSansCJKsc-Regular",
        ],
    }
}

/// PingFang.ttc shipped inside a MobileAsset download. Newer macOS releases no longer keep a copy at
/// `/System/Library/Fonts/PingFang.ttc`, and the next hardcoded face (Hiragino Sans GB) does not
/// share San Francisco's vertical metrics.
fn asset_fonts(file_name: &str) -> Vec<String> {
    let mut found = Vec::new();
    let Ok(root) = std::fs::read_dir("/System/Library/AssetsV2") else {
        return found;
    };
    for dir in root.flatten() {
        if !dir
            .file_name()
            .to_string_lossy()
            .starts_with("com_apple_MobileAsset_Font")
        {
            continue;
        }
        let Ok(assets) = std::fs::read_dir(dir.path()) else {
            continue;
        };
        for asset in assets.flatten() {
            let path = asset.path().join("AssetData").join(file_name);
            if path.is_file() {
                found.push(path.to_string_lossy().into_owned());
            }
        }
    }
    found.sort_by_key(|p| std::cmp::Reverse(std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)));
    found
}

fn unix_han_paths(lang: &str) -> Vec<String> {
    let mut paths = Vec::new();
    // Japanese keeps Hiragino (the next face in `UNIX_HAN` once PingFang's old path is absent).
    // Every other UI language prefers the system Chinese font, which is metric-compatible with San Francisco.
    if cfg!(target_os = "macos") && lang != "ja" {
        paths.extend(asset_fonts("PingFang.ttc"));
    }
    paths.extend(UNIX_HAN.iter().copied().map(str::to_string));
    paths
}

struct LoadedFont {
    path: String,
    bytes: Vec<u8>,
    index: u32,
}

fn first_font(paths: impl IntoIterator<Item = String>) -> Option<(String, Vec<u8>)> {
    paths
        .into_iter()
        .find_map(|p| std::fs::read(&p).ok().map(|bytes| (p, bytes)))
}

fn first_face(paths: impl IntoIterator<Item = String>, prefs: &[&str]) -> Option<LoadedFont> {
    paths.into_iter().find_map(|path| {
        let bytes = std::fs::read(&path).ok()?;
        let index = face_index(&bytes, prefs);
        Some(LoadedFont { path, bytes, index })
    })
}

fn insert(
    fonts: &mut FontDefinitions,
    path: &str,
    bytes: Vec<u8>,
    index: u32,
    tweak: FontTweak,
) -> String {
    let name = if index == 0 {
        format!("sys:{path}")
    } else {
        format!("sys:{path}#{index}")
    };
    let mut data = FontData::from_owned(bytes).tweak(tweak);
    data.index = index;
    fonts.font_data.insert(name.clone(), Arc::new(data));
    name
}

fn load_first(fonts: &mut FontDefinitions, paths: &[&str]) -> Option<(String, Option<VMetrics>)> {
    let (path, bytes) = first_font(paths.iter().map(|s| s.to_string()))?;
    let metrics = vertical_metrics(&bytes, 0);
    Some((
        insert(fonts, &path, bytes, 0, FontTweak::default()),
        metrics,
    ))
}

fn fallback_tweak(primary: Option<VMetrics>, bytes: &[u8], index: u32) -> FontTweak {
    let Some(primary) = primary else {
        return FontTweak::default();
    };
    let Some(fallback) = vertical_metrics(bytes, index) else {
        return FontTweak::default();
    };
    FontTweak {
        y_offset_factor: baseline_offset_factor(primary, fallback),
        ..Default::default()
    }
}

/// The fallback fonts for scripts the UI and code fonts lack, in the order they are tried: a
/// Han/kana font (preferring the script variant of `lang`), a Hangul font and a symbol font,
/// each when installed.
fn fallbacks(lang: &str) -> Vec<LoadedFont> {
    let (win_han, fc_han): (Vec<&str>, Vec<&str>) = match lang {
        "zh-TW" => (
            [WIN_TW, WIN_CN, WIN_JA].concat(),
            vec!["zh-tw", "zh-cn", "ja"],
        ),
        "ja" => (
            [WIN_JA, WIN_TW, WIN_CN].concat(),
            vec!["ja", "zh-tw", "zh-cn"],
        ),
        _ => (
            [WIN_CN, WIN_TW, WIN_JA].concat(),
            vec!["zh-cn", "zh-tw", "ja"],
        ),
    };
    let han = first_face(
        system_fonts(win_han, unix_han_paths(lang), fc_han),
        han_face_prefs(lang),
    );
    let hangul = first_face(
        system_fonts(
            WIN_KO.to_vec(),
            UNIX_HANGUL.iter().copied().map(str::to_string).collect(),
            vec!["ko"],
        ),
        &[],
    )
    .filter(|f| han.as_ref().is_none_or(|h| h.path != f.path));
    let symbols = first_font(windows_fonts(&["seguisym.ttf"])).map(|(path, bytes)| LoadedFont {
        path,
        bytes,
        index: 0,
    });
    let ordered = if lang == "ko" {
        [hangul, han, symbols]
    } else {
        [han, hangul, symbols]
    };
    ordered.into_iter().flatten().collect()
}

/// The files of the fonts of [`fallbacks`] for the language of the interface, and the face in each.
pub fn fallback_faces() -> Vec<(String, u32)> {
    let fonts = fallbacks(crate::i18n::current_language()).into_iter();
    fonts.map(|f| (f.path, f.index)).collect()
}

/// The first of `paths` with a face of `prefs` (or face 0) that is at least semibold.
fn first_bold_face(paths: impl IntoIterator<Item = String>, prefs: &[&str]) -> Option<LoadedFont> {
    paths.into_iter().find_map(|path| {
        let bytes = std::fs::read(&path).ok()?;
        let index = face_index(&bytes, prefs);
        let face = ttf_parser::Face::parse(&bytes, index).ok()?;
        (face.weight().to_number() >= 600).then_some(LoadedFont { path, bytes, index })
    })
}

/// Bold faces for the title font in languages whose script the semibold UI font lacks: without
/// them headings fall back to the regular Han or Hangul face. Other languages load none, as each
/// CJK face costs several megabytes.
fn bold_fallbacks(lang: &str) -> Vec<LoadedFont> {
    let noto = |file: &str| {
        ["opentype/noto", "noto-cjk", "google-noto-cjk"]
            .map(|dir| format!("/usr/share/fonts/{dir}/{file}"))
    };
    match lang {
        "zh-TW" | "zh-CN" | "ja" => {
            let (win, prefs): (&[&str], &[&str]) = match lang {
                "zh-TW" => (
                    &["msjhbd.ttc", "msyhbd.ttc", "YuGothB.ttc"],
                    &[
                        "PingFangTC-Semibold",
                        "PingFangSC-Semibold",
                        "NotoSansCJKtc-Bold",
                    ],
                ),
                "zh-CN" => (
                    &["msyhbd.ttc", "msjhbd.ttc", "YuGothB.ttc"],
                    &[
                        "PingFangSC-Semibold",
                        "PingFangTC-Semibold",
                        "NotoSansCJKsc-Bold",
                    ],
                ),
                _ => (
                    &["YuGothB.ttc", "meiryob.ttc", "msjhbd.ttc"],
                    &["HiraginoSans-W6", "NotoSansCJKjp-Bold"],
                ),
            };
            let mut unix = Vec::new();
            if cfg!(target_os = "macos") {
                if lang == "ja" {
                    unix.push("/System/Library/Fonts/ヒラギノ角ゴシック W6.ttc".to_string());
                } else {
                    unix.extend(asset_fonts("PingFang.ttc"));
                    unix.push("/System/Library/Fonts/PingFang.ttc".to_string());
                }
            }
            unix.extend(noto("NotoSansCJK-Bold.ttc"));
            first_bold_face(system_fonts(win.to_vec(), unix, Vec::new()), prefs)
                .into_iter()
                .collect()
        }
        "ko" => {
            let unix = [
                "/usr/share/fonts/truetype/nanum/NanumGothicBold.ttf",
                "/System/Library/Fonts/AppleSDGothicNeo.ttc",
            ]
            .map(str::to_string)
            .into_iter()
            .chain(noto("NotoSansCJK-Bold.ttc"))
            .collect();
            first_bold_face(
                system_fonts(vec!["malgunbd.ttf"], unix, Vec::new()),
                &[
                    "AppleSDGothicNeo-SemiBold",
                    "AppleSDGothicNeo-Bold",
                    "NotoSansCJKkr-Bold",
                ],
            )
            .into_iter()
            .collect()
        }
        _ => Vec::new(),
    }
}

/// The title font: the semibold UI font, the `bold` CJK faces, then the `regular` family.
/// Without a semibold UI font the first regular one takes its place ahead of the CJK faces, as
/// the first font sets the row height and the CJK faces carry a baseline shift.
fn semibold_family(
    semibold: Option<String>,
    bold: Vec<String>,
    mut regular: Vec<String>,
) -> Vec<String> {
    let head = semibold.or_else(|| (!regular.is_empty()).then(|| regular.remove(0)));
    head.into_iter().chain(bold).chain(regular).collect()
}

/// The families of the interface and code fonts to install, each "" for the built-in path
/// lists alone.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Families {
    pub ui: String,
    pub code: String,
    /// `code` is the desktop's code font, not one chosen in Options.
    pub code_is_desktops: bool,
}

impl Families {
    /// Whether the code font is the desktop's: named so, or left to the built-in path lists.
    fn code_from_desktop(&self) -> bool {
        self.code_is_desktops || self.code.is_empty()
    }
}

/// Light hinting, like the "slight" hinting desktops use by default: stems snap to the pixel
/// grid vertically while the letters keep their shapes and widths.
const LIGHT_HINTING: egui::epaint::text::HintingTarget =
    egui::epaint::text::HintingTarget::Smooth(egui::epaint::text::SmoothHinting {
        light: true,
        symmetric_rendering: true,
        preserve_linear_metrics: true,
    });

/// Loads the face of `family` nearest to `weight`; for a semibold or bold one, only a face at
/// least semibold.
fn load_family(
    fonts: &mut FontDefinitions,
    family: &str,
    weight: u16,
) -> Option<(String, Option<VMetrics>)> {
    let face = crate::ui::system_fonts::face(family, weight)?;
    if weight >= 600 && face.weight < 600 {
        return None;
    }
    let metrics = vertical_metrics(&face.bytes, face.index);
    Some((
        insert(
            fonts,
            &face.path,
            face.bytes,
            face.index,
            FontTweak::default(),
        ),
        metrics,
    ))
}

/// The weight of the title font.
const SEMIBOLD_WEIGHT: f32 = 600.0;

/// The installed font `name` at `weight` on its `wght` axis, installed under a name of its own,
/// when it is a variable font whose weight axis reaches that far; `None` for a static font.
fn variable_instance(fonts: &mut FontDefinitions, name: &str, weight: f32) -> Option<String> {
    let data = fonts.font_data.get(name)?;
    let axis = data
        .variation_axes()
        .into_iter()
        .find(|axis| axis.tag.to_be_bytes() == *b"wght")?;
    if !axis.range.contains(weight) || axis.default >= weight {
        return None;
    }
    let mut data = (**data).clone();
    data.tweak.coords = egui::epaint::text::VariationCoords::new([(b"wght", weight)]);
    let instance = format!("{name}@wght{weight}");
    fonts.font_data.insert(instance.clone(), Arc::new(data));
    Some(instance)
}

/// A letter each of Cyrillic, of Greek, and of Latin as Polish and Vietnamese write it. An
/// interface font made for one script may lack them: Microsoft JhengHei UI, that of Windows in
/// Traditional Chinese, has no Cyrillic.
const LETTERS: [char; 4] = ['ж', 'λ', 'ł', 'ạ'];

/// Whether the font `name` of `fonts` has all [`LETTERS`].
fn has_letters(fonts: &FontDefinitions, name: &str) -> bool {
    fonts.font_data.get(name).is_some_and(|data| {
        ttf_parser::Face::parse((*data.font).as_ref(), data.index)
            .is_ok_and(|face| LETTERS.iter().all(|&c| face.glyph_index(c).is_some()))
    })
}

/// The height of a capital, as a fraction of the em square: that of the letter H, or what the
/// font says where its outline can't be read, as San Francisco's can't.
fn cap_height(bytes: &[u8], index: u32) -> Option<f32> {
    let face = ttf_parser::Face::parse(bytes, index).ok()?;
    let top = face
        .glyph_bounding_box(face.glyph_index('H')?)
        .map(|b| b.y_max)
        .or_else(|| face.capital_height())?;
    let height = f32::from(top) / f32::from(face.units_per_em());
    (height > 0.0).then_some(height)
}

/// Loads the first of `paths` to draw what the font `primary` lacks, on its baseline and with
/// capitals as tall as its own: Segoe UI's are a thirteenth shorter than those of Microsoft
/// JhengHei UI. `None` when `primary` is that font. It has a name of its own, as the same file
/// may be the code font too, at its own size.
fn load_beside(fonts: &mut FontDefinitions, primary: &str, paths: &[&str]) -> Option<String> {
    let (path, mut bytes) = first_font(paths.iter().map(|s| s.to_string()))?;
    let data = fonts.font_data.get(primary)?;
    if primary == format!("sys:{path}") {
        return None;
    }
    let beside: &[u8] = (*data.font).as_ref();
    let scale = cap_height(beside, data.index)
        .zip(cap_height(&bytes, 0))
        .map_or(1.0, |(wanted, own)| (wanted / own).clamp(0.8, 1.25));
    if (scale - 1.0).abs() > 0.01 {
        bytes = enlarge_face(&bytes, 0, scale).unwrap_or(bytes);
    }
    let tweak = fallback_tweak(vertical_metrics(beside, data.index), &bytes, 0);
    let name = format!("beside:{path}");
    let font = FontData::from_owned(bytes).tweak(tweak);
    fonts.font_data.insert(name.clone(), Arc::new(font));
    Some(name)
}

/// [`setup_with`] the built-in path lists alone, as tests use them.
#[cfg(test)]
pub fn setup(ctx: &egui::Context, lang: &str) {
    setup_with(ctx, lang, &Families::default());
}

/// Installs the UI, title and code fonts, then fallback fonts: a Han/kana font (preferring the
/// UI language's script variant), a Hangul font and a symbol font when available. The UI and
/// code fonts are those of `families` where installed, else the first of the path lists that
/// is, else egui's own; the title font is the UI family's semibold, bold or regular face. A UI
/// font of `families` that lacks some of [`LETTERS`] has the path lists' font after it.
pub fn setup_with(ctx: &egui::Context, lang: &str, families: &Families) {
    ctx.set_fonts(definitions(lang, families));
}

/// The fonts [`setup_with`] installs.
fn definitions(lang: &str, families: &Families) -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let chosen_ui = load_family(&mut fonts, &families.ui, 400);
    let ui_found = chosen_ui.is_some();
    let proportional = chosen_ui.or_else(|| load_first(&mut fonts, UI_FONTS));
    if let Some((name, _)) = &proportional {
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, name.clone());
    }
    // Letters the interface font lacks are drawn in the usual one, which matches it better than
    // egui's own light font.
    let letters = proportional
        .as_ref()
        .filter(|(name, _)| ui_found && !has_letters(&fonts, name))
        .and_then(|(name, _)| load_beside(&mut fonts, name, UI_FONTS));
    if let Some(name) = &letters {
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(1, name.clone());
    }
    let chosen_code = load_family(&mut fonts, &families.code, 400);
    // The built-in list stands in for a code font that is not installed: the desktop's then.
    let desktop_code = families.code_from_desktop() || chosen_code.is_none();
    let mono = chosen_code.or_else(|| load_first(&mut fonts, MONO_FONTS));
    if let Some((name, _)) = mono {
        // The code font has an entry of its own when the interface uses the same face, so
        // that it can be tweaked apart from it (see `code_only_fonts`).
        let shared = fonts
            .families
            .iter()
            .any(|(family, names)| *family != FontFamily::Monospace && names.contains(&name));
        let name = match fonts.font_data.get(&name).filter(|_| shared).cloned() {
            Some(data) => {
                let own = format!("code:{name}");
                fonts.font_data.insert(own.clone(), data);
                own
            }
            None => name,
        };
        fit_desktop_code_font(&mut fonts, &name, desktop_code);
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, name);
    }
    let semibold = if ui_found {
        load_family(&mut fonts, &families.ui, 600)
            .or_else(|| load_family(&mut fonts, &families.ui, 700))
    } else {
        load_first(&mut fonts, UI_SEMIBOLD_FONTS)
    }
    .map(|(name, _)| name)
    // A variable UI font with no static semibold face (San Francisco on macOS is one file,
    // SFNS.ttf): its own semibold instance, so titles keep their weight.
    .or_else(|| {
        let (name, _) = proportional.as_ref()?;
        variable_instance(&mut fonts, name, SEMIBOLD_WEIGHT)
    });
    let semibold_letters = letters.and_then(|regular| {
        let head = semibold
            .as_ref()
            .or(proportional.as_ref().map(|(n, _)| n))?;
        load_beside(&mut fonts, head, UI_SEMIBOLD_FONTS)
            .or_else(|| variable_instance(&mut fonts, &regular, SEMIBOLD_WEIGHT))
    });
    // San Francisco and SF Mono share vertical metrics, so one shift fits both families.
    // Windows and Linux UI fonts already share a baseline with their CJK fallbacks.
    let primary_metrics = if cfg!(target_os = "macos") {
        proportional.and_then(|(_, metrics)| metrics)
    } else {
        None
    };

    for loaded in fallbacks(lang) {
        let tweak = fallback_tweak(primary_metrics, &loaded.bytes, loaded.index);
        let name = insert(&mut fonts, &loaded.path, loaded.bytes, loaded.index, tweak);
        for fam in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts.families.entry(fam).or_default().push(name.clone());
        }
    }

    let mut bold: Vec<String> = semibold_letters.into_iter().collect();
    for loaded in bold_fallbacks(lang) {
        let tweak = fallback_tweak(primary_metrics, &loaded.bytes, loaded.index);
        bold.push(insert(
            &mut fonts,
            &loaded.path,
            loaded.bytes,
            loaded.index,
            tweak,
        ));
    }
    let regular = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let family = semibold_family(semibold, bold, regular);
    fonts
        .families
        .insert(FontFamily::Name(crate::ui::theme::SEMIBOLD.into()), family);
    let code_only = code_only_fonts(&fonts);
    for (name, data) in fonts.font_data.iter_mut() {
        let tweak = &mut Arc::make_mut(data).tweak;
        tweak.hinting_target = LIGHT_HINTING;
        tweak.subpixel_binning = Some(!code_only.contains(name));
    }
    fonts
}

/// The fonts only the code font's family uses. The others, those of the interface, are placed
/// at quarter pixels: light hinting keeps their linear advances, and snapping each glyph to a
/// whole pixel instead leaves uneven gaps between letters, as in "sample s". Code text keeps
/// whole pixels, as its columns are even anyway; egui never bins CJK glyphs, whatever the font.
fn code_only_fonts(fonts: &FontDefinitions) -> std::collections::HashSet<String> {
    let mono = FontFamily::Monospace;
    let others: std::collections::HashSet<&String> = fonts
        .families
        .iter()
        .filter(|(family, _)| **family != mono)
        .flat_map(|(_, names)| names)
        .collect();
    fonts
        .families
        .get(&mono)
        .into_iter()
        .flatten()
        .filter(|name| !others.contains(name))
        .cloned()
        .collect()
}

/// Whether the font's licence lets a PDF embed it as a report does: a subset of its outlines,
/// in a document that can at least be viewed and printed. A font that doesn't say is left out.
fn embeddable(bytes: &[u8], index: u32) -> bool {
    use ttf_parser::Permissions::{Editable, Installable, PreviewAndPrint};
    ttf_parser::Face::parse(bytes, index).is_ok_and(|face| {
        matches!(
            face.permissions(),
            Some(Installable | Editable | PreviewAndPrint)
        ) && face.is_subsetting_allowed()
            && face.is_outline_embedding_allowed()
    })
}

/// The fonts a PDF report embeds: the code and UI fonts, then the fallbacks of [`fallbacks`] and
/// fonts for Hebrew, Arabic and Thai, each only if it allows embedding, and last the fonts built
/// into the program, so that every report has a font for Latin text even where none is
/// installed. The code and UI fonts are those of [`set_document_families`] where installed,
/// else the first of the path lists. Read once per language and families.
pub fn document_fonts(lang: &str) -> crate::core::pdf_report::Fonts {
    use crate::core::pdf_report::Fonts;
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    // Fonts installed or removed while running give another generation, read again.
    type Key = (String, Families, u64);
    static CACHE: OnceLock<Mutex<HashMap<Key, Fonts>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Mutex::default);
    let key = (
        lang.to_string(),
        document_families(),
        crate::ui::system_fonts::generation(),
    );
    if let Some(fonts) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return fonts.clone();
    }
    let fonts = load_document_fonts(lang, &key.1);
    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, fonts.clone());
    fonts
}

/// The families reports use, set by [`set_document_families`].
static DOCUMENT_FAMILIES: std::sync::RwLock<Option<Families>> = std::sync::RwLock::new(None);

/// Reports embed the code and UI fonts of `families` from now on, each "" for the desktop's.
pub fn set_document_families(families: &Families) {
    if let Ok(mut f) = DOCUMENT_FAMILIES.write() {
        *f = Some(families.clone());
    }
}

/// The families of [`set_document_families`], the desktop's where they are "" or unset.
fn document_families() -> Families {
    let chosen = DOCUMENT_FAMILIES
        .read()
        .ok()
        .and_then(|f| f.clone())
        .unwrap_or_default();
    let or = |name: String, system: &crate::ui::system_fonts::SystemFont| {
        if name.is_empty() {
            system.family.clone()
        } else {
            name
        }
    };
    Families {
        code_is_desktops: chosen.code.is_empty(),
        ui: or(chosen.ui, crate::ui::system_fonts::ui()),
        code: or(chosen.code, crate::ui::system_fonts::code()),
    }
}

fn load_document_fonts(lang: &str, families: &Families) -> crate::core::pdf_report::Fonts {
    use crate::core::pdf_report::FontFile;
    let file = |bytes: Vec<u8>, index: u32| FontFile {
        data: Arc::new(bytes),
        index,
    };
    let read = |path: &str| {
        let bytes = std::fs::read(path).ok()?;
        embeddable(&bytes, 0).then(|| file(bytes, 0))
    };
    let first = |paths: &[&str]| {
        paths
            .iter()
            .find_map(|&path| Some((path.to_string(), read(path)?)))
    };
    // The face of a family, keyed like a fallback face so that the same face is shared.
    let family = |name: &str| {
        let face = crate::ui::system_fonts::face(name, 400)?;
        embeddable(&face.bytes, face.index).then(|| {
            (
                face_key(&face.path, face.index),
                file(face.bytes, face.index),
            )
        })
    };
    let mono = family(&families.code).or_else(|| first(MONO_FONTS));
    let sans = family(&families.ui).or_else(|| first(UI_FONTS));
    let primaries: Vec<(String, FontFile)> = mono.iter().chain(&sans).cloned().collect();
    let mut seen = std::collections::HashSet::new();
    let mut rest: Vec<FontFile> = Vec::new();
    for f in fallbacks(lang) {
        if embeddable(&f.bytes, f.index) {
            let (bytes, index) = (f.bytes, f.index);
            let key = face_key(&f.path, f.index);
            add_first(vec![key], &primaries, &mut seen, &mut rest, |_| {
                Some(file(bytes.clone(), index))
            });
        }
    }
    for &(win, unix, fc) in DOCUMENT_SCRIPTS {
        let paths = system_fonts(
            win.to_vec(),
            unix.iter().copied().map(str::to_string).collect(),
            vec![fc],
        );
        add_first(paths, &primaries, &mut seen, &mut rest, read);
    }
    let built_in = FontDefinitions::default();
    let builtin = |names: &[&str]| -> Vec<FontFile> {
        names
            .iter()
            .filter_map(|name| {
                built_in.font_data.get(*name).map(|d| FontFile {
                    data: d.font.clone(),
                    index: d.index,
                })
            })
            .collect()
    };
    crate::core::pdf_report::Fonts {
        mono: chain(
            mono.map(|(_, f)| f),
            &rest,
            builtin(&["Hack", "Ubuntu-Light", "NotoEmoji-Regular"]),
        ),
        sans: chain(
            sans.map(|(_, f)| f),
            &rest,
            // The code font last: it has the arrows, which the others lack.
            builtin(&["Ubuntu-Light", "NotoEmoji-Regular", "Hack"]),
        ),
    }
}

/// A face of a font file, told apart from the file's other faces: the path, and the index of
/// any face but the first.
fn face_key(path: &str, index: u32) -> String {
    if index == 0 {
        path.to_string()
    } else {
        format!("{path}#{index}")
    }
}

/// Adds to `rest` the first of `paths` there is a font for, unless an earlier one of them is
/// there already. A path that is one of the `primaries` (the code or UI font) is added too,
/// sharing its bytes: the other primary may lack the script it was looked up for.
fn add_first(
    paths: impl IntoIterator<Item = String>,
    primaries: &[(String, crate::core::pdf_report::FontFile)],
    seen: &mut std::collections::HashSet<String>,
    rest: &mut Vec<crate::core::pdf_report::FontFile>,
    read: impl Fn(&str) -> Option<crate::core::pdf_report::FontFile>,
) {
    for path in paths {
        if seen.contains(&path) {
            return;
        }
        let shared = primaries.iter().find(|(p, _)| *p == path);
        if let Some(font) = shared.map(|(_, f)| f.clone()).or_else(|| read(&path)) {
            seen.insert(path);
            rest.push(font);
            return;
        }
    }
}

/// `primary`, then the fonts of `rest` other than `primary` itself, then `last`. Without a
/// `primary`, the first of `last` takes its place: a font found for another script would
/// otherwise draw the digits and spaces it also has, between letters in the built-in font.
fn chain(
    primary: Option<crate::core::pdf_report::FontFile>,
    rest: &[crate::core::pdf_report::FontFile],
    mut last: Vec<crate::core::pdf_report::FontFile>,
) -> Vec<crate::core::pdf_report::FontFile> {
    let primary = primary.or_else(|| (!last.is_empty()).then(|| last.remove(0)));
    let others = rest
        .iter()
        .filter(|f| {
            !primary
                .as_ref()
                .is_some_and(|p| Arc::ptr_eq(&p.data, &f.data) && p.index == f.index)
        })
        .cloned()
        .collect::<Vec<_>>();
    primary.into_iter().chain(others).chain(last).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `font` with the embedding flags of its OS/2 table set to `fs_type`.
    fn with_fs_type(font: &[u8], fs_type: u16) -> Vec<u8> {
        let mut out = font.to_vec();
        let tables = u16::from_be_bytes([font[4], font[5]]) as usize;
        for t in 0..tables {
            let rec = 12 + 16 * t;
            if &font[rec..rec + 4] == b"OS/2" {
                let at = u32::from_be_bytes(font[rec + 8..rec + 12].try_into().unwrap()) as usize;
                out[at + 8..at + 10].copy_from_slice(&fs_type.to_be_bytes());
                return out;
            }
        }
        panic!("no OS/2 table");
    }

    /// Apple SD Gothic Neo names its faces only in Macintosh records: they are still found by
    /// name, so Korean headings get its semibold face.
    #[test]
    fn faces_named_only_in_macintosh_records_are_found_by_name() {
        let Ok(bytes) = std::fs::read("/System/Library/Fonts/AppleSDGothicNeo.ttc") else {
            return; // Not macOS.
        };
        let index = face_index(&bytes, &["AppleSDGothicNeo-SemiBold"]);
        assert_ne!(index, 0);
        let face = ttf_parser::Face::parse(&bytes, index).unwrap();
        assert_eq!(face.weight().to_number(), 600);
        assert_eq!(bold_fallbacks("ko").len(), 1);
    }

    /// A font for Hebrew or Arabic that is also the UI font (Segoe UI on Windows) is still a
    /// fallback for the code font, which lacks those scripts, and appears once in each list.
    #[test]
    fn a_ui_font_that_covers_a_script_is_a_fallback_for_the_code_font() {
        use crate::core::pdf_report::FontFile;
        let font = |byte: u8| FontFile {
            data: Arc::new(vec![byte]),
            index: 0,
        };
        let bytes = |list: &[FontFile]| {
            list.iter()
                .map(|f| (*f.data).as_ref()[0])
                .collect::<Vec<_>>()
        };
        let (mono, sans) = (font(1), font(2));
        let primaries = vec![
            ("mono".to_string(), mono.clone()),
            ("ui".to_string(), sans.clone()),
        ];
        let mut seen = std::collections::HashSet::new();
        let mut rest = Vec::new();
        let read = |path: &str| (path == "thai").then(|| font(3));
        for paths in [
            vec!["ui".to_string()],
            vec!["missing".to_string(), "ui".to_string()],
            vec!["missing".to_string(), "thai".to_string()],
        ] {
            add_first(paths, &primaries, &mut seen, &mut rest, read);
        }
        assert_eq!(bytes(&rest), [2, 3]);
        assert_eq!(
            bytes(&chain(Some(mono), &rest, vec![font(9)])),
            [1, 2, 3, 9]
        );
        assert_eq!(bytes(&chain(Some(sans), &rest, vec![font(9)])), [2, 3, 9]);
        assert_eq!(bytes(&chain(None, &rest, Vec::new())), [2, 3]);
        // With no code font installed, the built-in one comes before the fonts for other
        // scripts.
        assert_eq!(
            bytes(&chain(None, &rest, vec![font(8), font(9)])),
            [8, 2, 3, 9]
        );
    }

    /// The interface fonts, regular and semibold, are placed at quarter pixels, as letters on
    /// whole pixels are unevenly spaced; the code font keeps whole pixels.
    fn assert_binning(defs: &FontDefinitions) {
        let binning = |family: &FontFamily| {
            let name = &defs.families[family][0];
            defs.font_data[name].tweak.subpixel_binning
        };
        let semibold = FontFamily::Name(crate::ui::theme::SEMIBOLD.into());
        assert_eq!(binning(&FontFamily::Proportional), Some(true));
        assert_eq!(binning(&semibold), Some(true));
        assert_eq!(binning(&FontFamily::Monospace), Some(false));
    }

    #[test]
    fn interface_fonts_are_binned_and_the_code_font_is_not() {
        assert_binning(&definitions("en", &Families::default()));
        assert_binning(&definitions("zh-TW", &Families::default()));
    }

    /// An installed family named for the UI and code fonts comes first in both, ahead of the
    /// path lists, and reports embed it too where its licence allows.
    #[test]
    fn chosen_families_come_first() {
        let Some(family) = crate::ui::system_fonts::families().first().cloned() else {
            return;
        };
        let face = crate::ui::system_fonts::face(&family.name, 400).expect("face");
        let families = Families {
            ui: family.name.clone(),
            code: family.name.clone(),
            code_is_desktops: false,
        };
        let defs = definitions("en", &families);
        for fam in [FontFamily::Proportional, FontFamily::Monospace] {
            let first = &defs.families[&fam][0];
            assert!(
                first.contains(&face.path),
                "{fam:?}: {first} is not {}",
                face.path
            );
        }
        // Every font is hinted lightly.
        assert!(defs
            .font_data
            .values()
            .all(|d| d.tweak.hinting_target == LIGHT_HINTING));
        // The one face in both roles is two fonts: code text keeps whole pixels while the
        // interface's letters are placed at quarter pixels.
        assert_ne!(
            defs.families[&FontFamily::Proportional][0],
            defs.families[&FontFamily::Monospace][0]
        );
        assert_binning(&defs);
        // A family that isn't installed leaves the path lists in charge.
        let none = Families {
            ui: "No Such Family Anywhere".into(),
            code: "No Such Family Anywhere".into(),
            code_is_desktops: false,
        };
        assert_eq!(
            definitions("en", &none).families[&FontFamily::Proportional],
            definitions("en", &Families::default()).families[&FontFamily::Proportional]
        );
        let report = load_document_fonts("en", &families);
        if embeddable(&face.bytes, face.index) {
            assert_eq!((*report.mono[0].data).as_ref(), face.bytes.as_slice());
            assert_eq!((*report.sans[0].data).as_ref(), face.bytes.as_slice());
        }
    }

    /// An interface font without Cyrillic, Greek or other Latin letters, such as Microsoft
    /// JhengHei UI, takes them from the usual interface font, in titles from a semibold one, and
    /// not from egui's own light font. One that has them loads no other.
    #[test]
    fn letters_the_interface_font_lacks_come_from_the_usual_one() {
        let has = |face: &crate::ui::system_fonts::Face, c: char| {
            ttf_parser::Face::parse(&face.bytes, face.index)
                .is_ok_and(|f| f.glyph_index(c).is_some())
        };
        let usual = first_font(UI_FONTS.iter().map(|p| p.to_string()));
        let (mut lacking, mut complete) = (None, None);
        for family in crate::ui::system_fonts::families() {
            let Some(face) = crate::ui::system_fonts::face(&family.name, 400) else {
                continue;
            };
            if !has(&face, 'a') || usual.as_ref().is_some_and(|(path, _)| *path == face.path) {
                continue;
            }
            if LETTERS.iter().all(|&c| has(&face, c)) {
                complete.get_or_insert(family.name.clone());
            } else {
                lacking.get_or_insert(family.name.clone());
            }
            if lacking.is_some() && complete.is_some() {
                break;
            }
        }
        let built_in = FontDefinitions::default().families[&FontFamily::Proportional].clone();
        let title = FontFamily::Name(crate::ui::theme::SEMIBOLD.into());
        let with = |ui: String| {
            let families = Families {
                ui,
                ..Families::default()
            };
            definitions("en", &families)
        };
        if let Some(name) = complete {
            let defs = with(name.clone());
            let second = &defs.families[&FontFamily::Proportional][1];
            assert_eq!(*second, built_in[0], "{name} needs no other font");
        }
        let (Some(name), Some((path, _))) = (lacking, usual) else {
            return;
        };
        let defs = with(name.clone());
        let regular = &defs.families[&FontFamily::Proportional];
        assert_eq!(regular[1], format!("beside:{path}"), "{name}: {regular:?}");
        assert!(has_letters(&defs, &regular[1]));
        assert_eq!(regular[2], built_in[0]);
        let titles = &defs.families[&title];
        let first = titles.iter().find(|n| has_letters(&defs, n)).unwrap();
        assert!(
            !built_in.contains(first) && *first != regular[1],
            "{name}: titles take them from {first}: {titles:?}"
        );
    }

    /// Where Latin H and the Cyrillic letter that looks like it are drawn, with the fonts `defs`:
    /// the top and the bottom of each.
    fn drawn_capitals(defs: FontDefinitions, family: FontFamily, size: f32) -> [(f32, f32); 2] {
        let ctx = egui::Context::default();
        ctx.set_fonts(defs);
        let mut out = [(0.0, 0.0); 2];
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let font = egui::FontId::new(size, family.clone());
            let galley = ui
                .fonts_mut(|f| f.layout_no_wrap("H\u{41d}".to_owned(), font, egui::Color32::BLACK));
            for (out, glyph) in out.iter_mut().zip(&galley.rows[0].glyphs) {
                let top = glyph.pos.y + glyph.uv_rect.offset.y;
                *out = (top, top + glyph.uv_rect.size.y);
            }
        });
        output.textures_delta.clear();
        out
    }

    /// The letters an interface font lacks are as tall as its own, and stand on its baseline.
    #[test]
    fn letters_from_another_font_match_the_interface_fonts_size() {
        let title = FontFamily::Name(crate::ui::theme::SEMIBOLD.into());
        let Some(usual) = first_font(UI_FONTS.iter().map(|p| p.to_string()))
            .and_then(|(_, bytes)| cap_height(&bytes, 0))
        else {
            return;
        };
        let lacking = crate::ui::system_fonts::families().iter().filter(|family| {
            let Some(face) = crate::ui::system_fonts::face(&family.name, 400) else {
                return false;
            };
            let on_baseline = ttf_parser::Face::parse(&face.bytes, face.index).is_ok_and(|f| {
                f.glyph_index('\u{41d}').is_none()
                    && f.glyph_index('H')
                        .and_then(|g| f.glyph_bounding_box(g))
                        .is_some_and(|b| b.y_min == 0)
            });
            on_baseline
                && cap_height(&face.bytes, face.index)
                    .is_some_and(|cap| (0.85..1.2).contains(&(cap / usual)))
        });
        for family in lacking.take(4) {
            let families = Families {
                ui: family.name.clone(),
                ..Families::default()
            };
            let defs = definitions("en", &families);
            for font in [FontFamily::Proportional, title.clone()] {
                let [own, other] = drawn_capitals(defs.clone(), font.clone(), 100.0);
                assert!(
                    (own.0 - other.0).abs() < 3.0 && (own.1 - other.1).abs() < 3.0,
                    "{} {font:?}: {own:?} and {other:?}",
                    family.name
                );
            }
        }
    }

    /// The same with fonts every system has, by the heights in the files. The font beside does
    /// not replace the one loaded from the same file for another use.
    #[test]
    fn a_font_beside_another_is_scaled_to_its_capitals() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("light.ttf").to_string_lossy().into_owned();
        let mut fonts = FontDefinitions::default();
        let bytes = |fonts: &FontDefinitions, name: &str| -> Vec<u8> {
            (*fonts.font_data[name].font).as_ref().to_vec()
        };
        let light = bytes(&fonts, "Ubuntu-Light");
        std::fs::write(&path, &light).unwrap();
        let hack = cap_height(&bytes(&fonts, "Hack"), 0).unwrap();
        assert!((cap_height(&light, 0).unwrap() - hack).abs() > 0.02);
        let own = insert(&mut fonts, &path, light.clone(), 0, FontTweak::default());
        let beside = load_beside(&mut fonts, "Hack", &[path.as_str()]).unwrap();
        assert!((cap_height(&bytes(&fonts, &beside), 0).unwrap() - hack).abs() < 0.002);
        assert_eq!(bytes(&fonts, &own), light);
        assert!(load_beside(&mut fonts, &own, &[path.as_str()]).is_none());
    }

    /// Two faces of one collection are two fonts: a fallback is not taken for the code or UI
    /// font just because it sits in the same file.
    #[test]
    fn faces_of_one_collection_are_told_apart() {
        use crate::core::pdf_report::FontFile;
        let font = |byte: u8| FontFile {
            data: Arc::new(vec![byte]),
            index: 0,
        };
        let primaries = vec![(face_key("cjk.ttc", 0), font(1))];
        let mut seen = std::collections::HashSet::new();
        let mut rest = Vec::new();
        add_first(
            vec![face_key("cjk.ttc", 2)],
            &primaries,
            &mut seen,
            &mut rest,
            |_| Some(font(2)),
        );
        assert_eq!((*rest[0].data).as_ref(), [2]);
        assert_eq!(face_key("a.ttc", 0), "a.ttc");
        assert_eq!(face_key("a.ttc", 3), "a.ttc#3");
    }

    #[test]
    fn only_fonts_that_allow_embedding_a_subset_of_outlines_are_embedded() {
        let defs = FontDefinitions::default();
        let hack = (*defs.font_data["Hack"].font).as_ref().to_vec();
        for (fs_type, ok) in [
            (0x0000, true),  // installable
            (0x0004, true),  // preview and print
            (0x0008, true),  // editable
            (0x0002, false), // restricted
            (0x0100, false), // no subsetting
            (0x0200, false), // bitmaps only
            (0x0104, false),
        ] {
            assert_eq!(
                embeddable(&with_fs_type(&hack, fs_type), 0),
                ok,
                "fsType {fs_type:#06x}"
            );
        }
        assert!(!embeddable(b"not a font", 0));
    }

    #[test]
    fn report_fonts_are_read_once_and_not_twice() {
        let a = document_fonts("en");
        let b = document_fonts("en");
        assert!(a
            .sans
            .iter()
            .zip(&b.sans)
            .all(|(x, y)| Arc::ptr_eq(&x.data, &y.data)));
        let mut seen = std::collections::HashSet::new();
        for f in &a.sans {
            assert!(
                seen.insert((Arc::as_ptr(&f.data) as *const () as usize, f.index)),
                "a font is listed twice"
            );
            let same_bytes = a
                .sans
                .iter()
                .filter(|g| g.index == f.index && (*g.data).as_ref() == (*f.data).as_ref())
                .count();
            assert_eq!(same_bytes, 1, "a font file is embedded twice");
        }
    }

    /// Where no font is installed, the built-in ones draw the arrows and other signs that
    /// reports write themselves, in the text as well as in the code.
    #[test]
    fn built_in_fonts_draw_the_signs_of_reports() {
        let built_in = FontDefinitions::default();
        let is_built_in = |f: &&crate::core::pdf_report::FontFile| {
            let bytes = (*f.data).as_ref();
            let mut own = built_in.font_data.values();
            own.any(|d| (*d.font).as_ref() == bytes)
        };
        let fonts = document_fonts("en");
        for (list, name) in [(&fonts.mono, "code"), (&fonts.sans, "text")] {
            for c in "→↔•…–—·×≠‱″".chars() {
                let mut own = list.iter().filter(is_built_in);
                let drawn = own.any(|f| {
                    let face = ttf_parser::Face::parse((*f.data).as_ref(), f.index);
                    face.is_ok_and(|face| face.glyph_index(c).is_some())
                });
                assert!(drawn, "{c} in the {name}");
            }
        }
    }

    #[test]
    fn headings_in_cjk_languages_use_bold_faces() {
        assert!(bold_fallbacks("en").is_empty());
        for lang in ["zh-TW", "zh-CN", "ja", "ko"] {
            for f in bold_fallbacks(lang) {
                let face = ttf_parser::Face::parse(&f.bytes, f.index).expect("bold face");
                assert!(
                    face.weight().to_number() >= 600,
                    "{lang}: {} is not bold",
                    f.path
                );
            }
        }
        if cfg!(windows) && std::path::Path::new("C:\\Windows\\Fonts\\msjhbd.ttc").is_file() {
            assert!(bold_fallbacks("zh-TW")[0].path.ends_with("msjhbd.ttc"));
        }
    }

    /// Latin text in headings keeps a Latin font where no semibold one is installed (macOS).
    #[test]
    fn bold_cjk_faces_come_after_a_latin_font() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            semibold_family(Some("sb".into()), s(&["cjk"]), s(&["ui", "han"])),
            s(&["sb", "cjk", "ui", "han"])
        );
        assert_eq!(
            semibold_family(None, s(&["cjk"]), s(&["ui", "han"])),
            s(&["ui", "cjk", "han"])
        );
        assert_eq!(semibold_family(None, s(&["cjk"]), Vec::new()), s(&["cjk"]));
    }

    #[test]
    fn only_the_desktops_code_font_counts_as_the_desktops() {
        assert!(Families::default().code_from_desktop());
        let desktop = Families {
            code: "Consolas".into(),
            code_is_desktops: true,
            ..Families::default()
        };
        assert!(desktop.code_from_desktop());
        let chosen = Families {
            code: "Consolas".into(),
            ..Families::default()
        };
        assert!(!chosen.code_from_desktop());
    }

    #[test]
    fn an_enlarged_face_draws_larger_and_keeps_its_rows() {
        let defaults = FontDefinitions::default();
        let data = defaults
            .font_data
            .values()
            .next()
            .expect("egui has built-in fonts");
        let bytes: &[u8] = (*data.font).as_ref();
        let enlarged = enlarge_face(bytes, 0, CONSOLAS_SCALE).expect("a font file");
        let (old, new) = (
            ttf_parser::Face::parse(bytes, 0).unwrap(),
            ttf_parser::Face::parse(&enlarged, 0).unwrap(),
        );
        // A smaller em square: every glyph is drawn larger at the same size.
        let ratio = f32::from(old.units_per_em()) / f32::from(new.units_per_em());
        assert!((ratio - CONSOLAS_SCALE).abs() < 0.002, "{ratio}");
        // The glyphs are the same in font units, so their advances grow with them.
        let glyph = old.glyph_index('M').unwrap();
        assert_eq!(old.glyph_bounding_box(glyph), new.glyph_bounding_box(glyph));
        assert_eq!(old.glyph_hor_advance(glyph), new.glyph_hor_advance(glyph));
        // A row is as tall as before at the same size: its height per em stays, the line gap
        // moved above the text.
        let before = vertical_metrics(bytes, 0).unwrap();
        let after = vertical_metrics(&enlarged, 0).unwrap();
        assert!((after.row - before.row).abs() < 0.003);
        let gap = f32::from(old.line_gap()) / f32::from(old.units_per_em());
        assert!((after.asc - (before.asc + gap)).abs() < 0.003);
        assert_eq!(new.line_gap(), 0);
        // Only the em square and the 8 line metrics change.
        let changed = bytes.iter().zip(&enlarged).filter(|(a, b)| a != b).count();
        assert!(changed <= 18, "{changed} bytes changed");
        // A face a single font file does not have is refused.
        assert!(enlarge_face(bytes, 1, CONSOLAS_SCALE).is_none());
        // In a collection of one face, that face is enlarged and one past the end refused.
        let mut ttc = b"ttcf\0\x01\0\0\0\0\0\x01\0\0\0\x10".to_vec();
        ttc.extend_from_slice(bytes);
        let tables = usize::from(u16::from_be_bytes([ttc[20], ttc[21]]));
        for record in (28..28 + 16 * tables).step_by(16) {
            let at = u32::from_be_bytes(ttc[record + 8..record + 12].try_into().unwrap());
            ttc[record + 8..record + 12].copy_from_slice(&(at + 16).to_be_bytes());
        }
        let in_ttc = enlarge_face(&ttc, 0, CONSOLAS_SCALE).expect("a collection");
        let face = ttf_parser::Face::parse(&in_ttc, 0).unwrap();
        assert_eq!(face.units_per_em(), new.units_per_em());
        assert_eq!(face.line_gap(), 0);
        assert!(enlarge_face(&ttc, 1, CONSOLAS_SCALE).is_none());
        // An OS/2 table too short for its metrics is left alone, and the tables after it.
        let mut short = bytes.to_vec();
        let tables = usize::from(u16::from_be_bytes([short[4], short[5]]));
        let mut os2 = false;
        for record in (12..12 + 16 * tables).step_by(16) {
            if &short[record..record + 4] == b"OS/2" {
                short[record + 12..record + 16].copy_from_slice(&68u32.to_be_bytes());
                os2 = true;
            }
        }
        if os2 {
            let enlarged = enlarge_face(&short, 0, CONSOLAS_SCALE).expect("a font file");
            let changed = short.iter().zip(&enlarged).filter(|(a, b)| a != b).count();
            assert!(changed <= 8, "{changed} bytes changed");
        }
    }

    #[test]
    fn only_windows_code_faces_are_fitted() {
        // egui's own fonts are neither Cascadia Mono nor Consolas: left as they are.
        for data in FontDefinitions::default().font_data.values() {
            assert!(fit_code_face(data).is_none());
        }
    }

    #[cfg(windows)]
    #[test]
    fn cascadia_mono_is_drawn_light_unless_chosen() {
        let Ok(bytes) = std::fs::read("C:\\Windows\\Fonts\\CascadiaMono.ttf") else {
            return;
        };
        let fitted = |desktop: bool| {
            let mut fonts = FontDefinitions::default();
            fonts
                .font_data
                .insert("code".into(), Arc::new(FontData::from_owned(bytes.clone())));
            fit_desktop_code_font(&mut fonts, "code", desktop);
            fonts.font_data["code"].tweak.coords.clone()
        };
        assert_eq!(
            fitted(true),
            egui::epaint::text::VariationCoords::new([(b"wght", CASCADIA_WEIGHT)])
        );
        assert_eq!(fitted(false), Default::default());
        // A chosen code font that is not installed gives way to the desktop's, drawn as such.
        let missing = Families {
            code: "No Such Family Anywhere".into(),
            ..Families::default()
        };
        let fonts = definitions("en", &missing);
        let code = &fonts.families[&FontFamily::Monospace][0];
        let face = &fonts.font_data[code];
        if ttf_parser::Face::parse((*face.font).as_ref(), face.index)
            .ok()
            .and_then(|f| postscript_name(&f))
            .is_some_and(|ps| ps.starts_with("CascadiaMono"))
        {
            assert_eq!(
                face.tweak.coords,
                egui::epaint::text::VariationCoords::new([(b"wght", CASCADIA_WEIGHT)])
            );
        }
    }

    #[test]
    fn baseline_offset_shares_primary_baseline() {
        // San Francisco (hhea 1980 / -432) vs Hiragino Sans GB (880 / -120, line gap 500).
        let primary = VMetrics {
            asc: 1980.0 / 2048.0,
            row: (1980.0 + 432.0) / 2048.0,
        };
        let hiragino = VMetrics {
            asc: 880.0 / 1000.0,
            row: (880.0 + 120.0 + 500.0) / 1000.0,
        };
        let factor = baseline_offset_factor(primary, hiragino);
        let y_fallback = hiragino.asc + factor + 0.5 * (primary.row - hiragino.row);
        assert!((primary.asc - y_fallback).abs() < 1e-5);
        assert!(
            factor > 0.2,
            "Hiragino has to move down onto the San Francisco baseline, factor={factor}"
        );
    }

    /// Noto Sans CJK holds the faces of every region in one file, the Japanese one first.
    #[test]
    fn noto_draws_each_language_with_the_shapes_of_its_region() {
        for (lang, face) in [
            ("zh-TW", "NotoSansCJKtc"),
            ("zh-CN", "NotoSansCJKsc"),
            ("ja", "NotoSansCJKjp"),
            ("ko", "NotoSansCJKkr"),
            ("en", "NotoSansCJKsc"),
        ] {
            let regular = format!("{face}-Regular");
            let named = han_face_prefs(lang)
                .iter()
                .find(|name| name.starts_with("NotoSansCJK"));
            assert_eq!(named.copied(), Some(regular.as_str()), "{lang}");
            // Where it is installed, that face is the one loaded, and the titles' bold one is
            // of the same region.
            let loaded = fallbacks(lang).into_iter().chain(bold_fallbacks(lang));
            for font in loaded.filter(|font| font.path.contains("NotoSansCJK-")) {
                let name = ttf_parser::Face::parse(&font.bytes, font.index)
                    .ok()
                    .and_then(|face| postscript_name(&face));
                assert!(
                    name.as_deref().is_some_and(|name| name.starts_with(face)),
                    "{lang}: {name:?} of {}",
                    font.path
                );
            }
        }
    }

    #[test]
    fn macos_chinese_uses_pingfang_matching_sf() {
        if !cfg!(target_os = "macos") {
            return;
        }
        let Some(sf) = std::fs::read("/System/Library/Fonts/SFNS.ttf").ok() else {
            return;
        };
        let Some(primary) = vertical_metrics(&sf, 0) else {
            return;
        };
        let paths = unix_han_paths("zh-TW");
        let pingfang_installed = paths
            .iter()
            .any(|p| p.contains("PingFang") && std::path::Path::new(p).is_file());
        let Some(han) = first_face(paths, han_face_prefs("zh-TW")) else {
            return;
        };
        if !pingfang_installed {
            return;
        }
        assert!(
            han.path.contains("PingFang"),
            "expected PingFang, got {}",
            han.path
        );
        let face = ttf_parser::Face::parse(&han.bytes, han.index).expect("pingfang face");
        assert_eq!(
            postscript_name(&face).as_deref(),
            Some("PingFangTC-Regular")
        );
        let fallback = vertical_metrics(&han.bytes, han.index).expect("metrics");
        let factor = baseline_offset_factor(primary, fallback);
        assert!(
            factor.abs() < 0.05,
            "PingFang should already sit near the SF baseline, factor={factor}"
        );
    }
}
