//! PDF reports of text and folder compares, for printing and for attaching to change requests.
//!
//! A PDF report holds what the HTML report holds — the compared files, the rules, the counts and
//! every difference with the lines around it, changed words marked and line numbers — laid out
//! on pages with a running header and page numbers. The PDF is written directly, with no browser:
//! the fonts the program uses are embedded (only the glyphs used), so Chinese, Japanese and
//! Korean text prints as it shows. Colors are only one of the cues: each changed line also has a
//! sign in front of it (`-` `+` `~` `!`), changed words are underlined and lines missing on one
//! side are hatched, so a report printed in black and white still says what changed.

use super::diff::{DiffOptions, DiffResult};
use super::folder::DirItem;
use super::html_report::{
    block_extra, file_read, hunks_with, ignored_blocks, kind, line_range, row_cells, settings_rows,
    status_class, summary_reason, FileDiffs, FolderReportInfo, ReadAs, RecordLines, Redact,
    Setting, HUNK_MAX_ROWS, LINE_CHARS, MAX_BYTES, MAX_LINES,
};
use super::report::{fmt_size, fmt_time, side_name, status_text};
use super::text::TextDoc;
use crate::i18n::{current_language, tr, trf};
use krilla::action::LinkAction;
use krilla::annotation::{LinkAnnotation, Target};
use krilla::color::rgb;
use krilla::destination::XyzDestination;
use krilla::geom::{PathBuilder, Point, Rect, Size, Transform};
use krilla::image::Image;
use krilla::metadata::Metadata;
use krilla::outline::{Outline, OutlineNode};
use krilla::page::PageSettings;
use krilla::paint::{Fill, FillRule, LineJoin, Stroke};
use krilla::surface::Surface;
use krilla::text::{Font, GlyphId, KrillaGlyph};
use krilla::Document;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

/// The bytes of a font file, shared.
pub type Blob = Arc<dyn AsRef<[u8]> + Send + Sync>;

/// One face of a font file.
#[derive(Clone)]
pub struct FontFile {
    pub data: Blob,
    pub index: u32,
}

/// The fonts of a report, each list in the order its fonts are tried for a character: `mono` for
/// the compared lines, `sans` for everything else.
#[derive(Clone, Default)]
pub struct Fonts {
    pub mono: Vec<FontFile>,
    pub sans: Vec<FontFile>,
}

/// Makes a PDF report; it may run on another thread.
pub type PdfJob = Box<dyn FnOnce() -> Result<Vec<u8>, String> + Send>;

/// A part added at the end of a report, as the HTML report adds it: what matching by key
/// found, review notes, or the review summary.
#[derive(Clone, Debug, Default)]
pub struct Section {
    pub title: String,
    pub lines: Vec<String>,
    /// Lines in the code font, kept as they are (for JSON).
    pub mono: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PageSize {
    #[default]
    A4,
    Letter,
}

/// How the lines of a two-way compare are laid out; three-way compares are always side by side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layout {
    #[default]
    SideBySide,
    /// One column: the removed lines of each change above the added lines.
    Unified,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PdfOptions {
    pub page: PageSize,
    /// Pages are landscape unless this is set.
    pub portrait: bool,
    pub layout: Layout,
    /// Unchanged lines shown around each difference; `None` shows the whole file.
    pub context: Option<usize>,
    /// Light theme colors used for printed differences.
    pub theme: Option<crate::ui::theme_file::CustomTheme>,
}

impl Default for PdfOptions {
    fn default() -> Self {
        PdfOptions {
            page: PageSize::A4,
            portrait: false,
            layout: Layout::SideBySide,
            context: Some(3),
            theme: None,
        }
    }
}

/// Drawn lines of compared text in one report, all files together, a wrapped line counting
/// once for each line it takes; the differences after them are only counted. A page holds
/// about 50, so this is some 400 pages.
const REPORT_LINES: usize = 20_000;
/// Unchanged rows kept above a change when its difference is cut: the rows above them are
/// left out first, so the change itself is always drawn.
const LEAD_ROWS: usize = 100;

#[cfg(test)]
thread_local! {
    /// The lines of compared text the reports of a test may draw.
    static LINES: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

fn report_lines() -> usize {
    #[cfg(test)]
    if let Some(n) = LINES.with(|l| l.get()) {
        return n;
    }
    REPORT_LINES
}
const MARGIN: f32 = 36.0;
/// Where the footer's "OxideMerge" links to.
pub const HOME_URL: &str = env!("CARGO_PKG_REPOSITORY");

/// The app icon, decoded once and shrunk to a size that keeps every page
/// small: krilla embeds it once and every page refers to it.
fn icon_image() -> Option<&'static Image> {
    static ICON: std::sync::OnceLock<Option<Image>> = std::sync::OnceLock::new();
    ICON.get_or_init(|| {
        let img = super::html_report::icon_rgba(48)?;
        let (w, h) = img.dimensions();
        Some(Image::from_rgba8(img.into_raw(), w, h))
    })
    .as_ref()
}
const CODE_SIZE: f32 = 7.5;
const CODE_LEAD: f32 = 9.6;
const TEXT_SIZE: f32 = 9.0;
const TITLE_SIZE: f32 = 20.0;
/// The headings of the parts of a report, and the name of each file of a folder report.
const HEAD_SIZE: f32 = 11.5;
const SMALL_SIZE: f32 = 7.5;
/// The least width of a card of the counts, and the room between two cards.
const CARD_MIN: f32 = 88.0;
const CARD_GAP: f32 = 8.0;
/// How far a fill reaches into the row below it, so that no hairline shows between the rows
/// of one block where a viewer rounds their edges apart.
const SEAM: f32 = 0.3;
/// Spaces a tab stands for.
const TAB: usize = 4;

type Color = (u8, u8, u8);
const BLACK: Color = (0x1d, 0x23, 0x30);
const DIM: Color = (0x66, 0x70, 0x85);
/// Identical, different, unique and error files, without a theme.
const DEFAULT_STATUS: [Color; 4] = [
    (0x16, 0xa3, 0x4a),
    (0xd9, 0x77, 0x06),
    (0x7c, 0x3a, 0xed),
    (0xdc, 0x26, 0x26),
];
/// The report's accent, for the footer link.
const LINK: Color = (0x5b, 0x6c, 0xff);
const RULE: Color = (0xd9, 0xdd, 0xe4);
/// The background of panels: the compared sides, the settings and the column names.
const SURFACE: Color = (0xf5, 0xf6, 0xf9);
/// The background of the bar above a difference and of the header row of a table.
const BAND: Color = (0xea, 0xed, 0xf2);
/// The background of the line numbers of unchanged lines.
const GUTTER: Color = (0xf7, 0xf8, 0xfa);
const WHITE: Color = (0xff, 0xff, 0xff);

/// The colors of the kinds of lines: a background, the background of the changed words, and the
/// color of the sign in front.
struct Palette {
    add: (Color, Color, Color),
    del: (Color, Color, Color),
    chg: (Color, Color, Color),
    conf: (Color, Color, Color),
    ign: (Color, Color, Color),
    status: [Color; 4],
}

impl Palette {
    fn new(theme: Option<&crate::ui::theme_file::CustomTheme>) -> Palette {
        if let Some(theme) = theme.filter(|t| !t.is_default()) {
            let c = crate::ui::theme::custom_colors(false, theme);
            let rgb = |c: egui::Color32| (c.r(), c.g(), c.b());
            let background = |c: egui::Color32| {
                let alpha = f32::from(c.a()) / 255.0;
                let composite = |v: u8| {
                    (f32::from(v) + 255.0 * (1.0 - alpha))
                        .round()
                        .clamp(0.0, 255.0) as u8
                };
                let opaque =
                    egui::Color32::from_rgb(composite(c.r()), composite(c.g()), composite(c.b()));
                rgb(crate::ui::theme::readable(
                    opaque,
                    egui::Color32::from_rgb(BLACK.0, BLACK.1, BLACK.2),
                    egui::Color32::WHITE,
                    4.5,
                ))
            };
            return Palette {
                add: (
                    background(c.added_line),
                    background(c.added_text),
                    rgb(c.added_marker),
                ),
                del: (
                    background(c.removed_line),
                    background(c.removed_text),
                    rgb(c.removed_marker),
                ),
                chg: (
                    background(c.changed_line),
                    background(c.changed_text),
                    rgb(c.change_marker),
                ),
                conf: (
                    background(c.conflict_line),
                    background(c.conflict_line_current),
                    rgb(c.conflict_marker),
                ),
                ign: (background(c.ignored_line), background(c.ignored_line), DIM),
                status: Self::themed_status(&c.ui),
            };
        }
        let (add, del, chg, conf) = (
            ((0xe7, 0xf7, 0xed), (0xa9, 0xe5, 0xbf), (0x16, 0xa3, 0x4a)),
            ((0xfd, 0xec, 0xee), (0xf5, 0xb8, 0xc1), (0xdc, 0x26, 0x26)),
            ((0xff, 0xf5, 0xdc), (0xf6, 0xd9, 0x8a), (0xb4, 0x6a, 0x00)),
            ((0xff, 0xe0, 0xe0), (0xf5, 0xa0, 0xa0), (0xb9, 0x1c, 0x1c)),
        );
        Palette {
            add,
            del,
            chg,
            conf,
            ign: ((0xee, 0xf0, 0xfb), (0xd8, 0xdc, 0xf5), (0x5b, 0x6c, 0xff)),
            status: DEFAULT_STATUS,
        }
    }

    /// Identical, different, unique and error in the theme's colors, as the folder view shows
    /// them (success, warning, accent, danger), dark enough to read on the white page. A color
    /// the theme gives two statuses falls back to the default one of the later status.
    fn themed_status(ui: &crate::ui::theme::Palette) -> [Color; 4] {
        let on_page = |c: egui::Color32| {
            let c = crate::ui::theme::readable(
                egui::Color32::from_rgb(c.r(), c.g(), c.b()),
                egui::Color32::WHITE,
                egui::Color32::from_rgb(BLACK.0, BLACK.1, BLACK.2),
                3.0,
            );
            (c.r(), c.g(), c.b())
        };
        let mut status = [
            on_page(ui.success),
            on_page(ui.warning),
            on_page(ui.accent),
            on_page(ui.danger),
        ];
        for i in 1..status.len() {
            if status[..i].contains(&status[i]) {
                status[i] = DEFAULT_STATUS[i];
            }
        }
        status
    }

    /// Background, word background, sign color and sign of a cell of `class` (see
    /// [`row_cells`]), or `None` for an unchanged line.
    fn of(&self, class: &str) -> Option<(Color, Color, Color, &'static str)> {
        let ((bg, mark, sign), s) = match class {
            "add" => (self.add, "+"),
            "del" => (self.del, "-"),
            "chg" => (self.chg, "~"),
            "conf" => (self.conf, "!"),
            "ign" => (self.ign, "="),
            _ => return None,
        };
        Some((bg, mark, sign, s))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Family {
    Mono = 0,
    Sans = 1,
}

/// The font drawing a character, its advance in ems, the character drawn and its glyph in
/// that font.
type Glyph = (usize, f32, char, u16);

/// The fonts of a report, parsed, with the width of each character found once.
struct Faces<'a> {
    parsed: [Vec<ttf_parser::Face<'a>>; 2],
    fonts: [Vec<Font>; 2],
    /// For each family and character: the font drawing it, its advance in ems, the character
    /// drawn (`?` for one no font has) and its glyph.
    cache: RefCell<HashMap<(Family, char), Glyph>>,
    /// The characters no font has, drawn as `?`.
    missing: RefCell<std::collections::BTreeSet<char>>,
}

impl<'a> Faces<'a> {
    fn new(fonts: &'a Fonts) -> Result<Faces<'a>, String> {
        let load = |files: &'a [FontFile]| {
            let mut parsed = Vec::new();
            let mut made = Vec::new();
            for f in files {
                let bytes: &'a [u8] = (*f.data).as_ref();
                let Ok(face) = ttf_parser::Face::parse(bytes, f.index) else {
                    continue;
                };
                let Some(font) = Font::new(f.data.clone().into(), f.index) else {
                    continue;
                };
                parsed.push(face);
                made.push(font);
            }
            (parsed, made)
        };
        let (mono, mono_fonts) = load(&fonts.mono);
        let (sans, sans_fonts) = load(&fonts.sans);
        if mono.is_empty() || sans.is_empty() {
            return Err(tr("report.err_no_font").to_string());
        }
        Ok(Faces {
            parsed: [mono, sans],
            fonts: [mono_fonts, sans_fonts],
            cache: RefCell::new(HashMap::new()),
            missing: RefCell::default(),
        })
    }

    /// The font that draws `c` in `family` and its advance in ems; a character no font has is
    /// drawn as `?`.
    fn glyph(&self, family: Family, c: char) -> Glyph {
        if let Some(&found) = self.cache.borrow().get(&(family, c)) {
            return found;
        }
        let faces = &self.parsed[family as usize];
        let find = |c: char| {
            faces.iter().enumerate().find_map(|(i, f)| {
                let g = f.glyph_index(c)?;
                let adv = f.glyph_hor_advance(g)? as f32 / f.units_per_em() as f32;
                Some((i, adv, c, g.0))
            })
        };
        let found = find(c).or_else(|| {
            self.missing.borrow_mut().insert(c);
            find('?')
        });
        let found = found.unwrap_or((0, 0.5, '?', 0));
        self.cache.borrow_mut().insert((family, c), found);
        found
    }

    fn width(&self, family: Family, size: f32, text: &str) -> f32 {
        let chars: Vec<char> = text.chars().collect();
        self.forms(family, &chars)
            .into_iter()
            .map(|c| self.advance(family, c))
            .sum::<f32>()
            * size
    }

    /// How far `form`, a character of [`Faces::forms`], moves the pen at size 1: not at all for
    /// an alef drawn as part of a ligature.
    fn advance(&self, family: Family, form: Option<char>) -> f32 {
        form.map_or(0.0, |c| self.glyph(family, c).1)
    }

    /// `chars` as they are drawn, in reading order: Arabic letters in their joined forms
    /// where a font has them, so they are measured as drawn (see [`arabic_forms`]).
    fn forms(&self, family: Family, chars: &[char]) -> Vec<Option<char>> {
        if needs_bidi(chars) {
            arabic_forms(chars, |c| self.has(family, c))
        } else {
            chars.iter().copied().map(Some).collect()
        }
    }

    /// Whether a font of `family` draws `c`.
    fn has(&self, family: Family, c: char) -> bool {
        self.parsed[family as usize]
            .iter()
            .any(|f| f.glyph_index(c).is_some())
    }

    /// `chars` in the order they are drawn from left to right, Arabic letters in their joined
    /// forms where a font has them, each with the characters of `chars` it stands for: one, or
    /// a lam through the alef of their ligature.
    fn shown(&self, family: Family, chars: &[char]) -> Vec<(Range<usize>, char)> {
        if !needs_bidi(chars) {
            return chars
                .iter()
                .enumerate()
                .map(|(k, &c)| (k..k + 1, c))
                .collect();
        }
        let forms = arabic_forms(chars, |c| self.has(family, c));
        visual_order(chars)
            .into_iter()
            .filter_map(|(k, mirrored)| {
                let c = forms[k]?;
                Some((
                    ligature_span(&forms, k),
                    if mirrored { mirror(c) } else { c },
                ))
            })
            .collect()
    }
}

// ---------- right-to-left text ----------

/// Whether `c` is written right to left: Hebrew, Arabic, Syriac, Thaana and N'Ko letters and
/// marks and their presentation forms, but not the digits and number separators among them.
fn is_rtl(c: char) -> bool {
    matches!(c, '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFC}')
        && !is_number(c)
        && !matches!(c, '\u{060C}' | '\u{066A}'..='\u{066C}')
}

/// Whether a line holds text read right to left: letters, or Arabic numbers.
fn needs_bidi(chars: &[char]) -> bool {
    chars.iter().any(|&c| is_rtl(c) || is_arabic_number(c))
}

/// Whether `c` is an Arabic letter, after which digits read as Arabic numbers: separators and
/// signs like `-` and `%` then stay apart from them.
fn is_arabic(c: char) -> bool {
    matches!(c, '\u{0600}'..='\u{07BF}' | '\u{0860}'..='\u{08FF}' | '\u{FB50}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFC}')
        && is_rtl(c)
}

fn is_number(c: char) -> bool {
    c.is_ascii_digit() || matches!(c, '\u{0660}'..='\u{0669}' | '\u{06F0}'..='\u{06F9}')
}

/// An Arabic-Indic digit: always an Arabic number, which reads right to left among others
/// like it and keeps `%`, `+` and `-` apart, wherever it stands.
fn is_arabic_number(c: char) -> bool {
    matches!(c, '\u{0660}'..='\u{0669}')
}

fn is_ltr(c: char) -> bool {
    c.is_alphabetic() && !is_rtl(c)
}

/// A separator kept inside a number when it stands alone between two digits.
fn is_number_separator(c: char) -> bool {
    matches!(
        c,
        '.' | ',' | ':' | '/' | '\u{060C}' | '\u{066B}' | '\u{066C}'
    )
}

/// A sign kept with the digits it stands next to, unless they follow Arabic letters: `%`,
/// `#`, `°`, currency signs and the like.
fn is_number_terminator(c: char) -> bool {
    matches!(
        c,
        '#' | '$'
            | '%'
            | '°'
            | '±'
            | '¢'
            | '£'
            | '¤'
            | '¥'
            | '‰'
            | '‱'
            | '′'
            | '″'
            | '‴'
            | '\u{066A}'
    ) || ('\u{20A0}'..='\u{20CF}').contains(&c)
}

/// Which characters of `chars` are drawn as part of a number, left to right even inside
/// right-to-left text: digits, a separator standing alone between two of the same kind and,
/// unless the digits are Arabic numbers (Arabic-Indic digits, or any after Arabic letters), a
/// `+` or `-` between two of them and the signs like `%` next to them (the Unicode
/// bidirectional algorithm's rules W2, W4 and W5).
fn number_parts(chars: &[char]) -> Vec<bool> {
    let mut num: Vec<bool> = chars.iter().map(|&c| is_number(c)).collect();
    let mut arabic = vec![false; chars.len()];
    let mut last = false;
    for (k, &c) in chars.iter().enumerate() {
        if is_rtl(c) || is_ltr(c) {
            last = is_arabic(c);
        }
        arabic[k] = last;
    }
    let digit = |k: usize| is_number(chars[k]);
    let an = |k: usize| arabic[k] || is_arabic_number(chars[k]);
    for k in 1..chars.len().saturating_sub(1) {
        let c = chars[k];
        let european = !an(k - 1) && !an(k + 1) && matches!(c, '+' | '-');
        let separator = is_number_separator(c) && an(k - 1) == an(k + 1);
        if (separator || european) && digit(k - 1) && digit(k + 1) {
            num[k] = true;
        }
    }
    for k in 0..chars.len() {
        if !digit(k) || an(k) {
            continue;
        }
        let mut b = k;
        while b > 0 && is_number_terminator(chars[b - 1]) {
            b -= 1;
            num[b] = true;
        }
        let mut a = k + 1;
        while a < chars.len() && is_number_terminator(chars[a]) {
            num[a] = true;
            a += 1;
        }
    }
    num
}

fn mirror(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        '«' => '»',
        '»' => '«',
        _ => c,
    }
}

/// For each character of `chars`, the bracket that pairs with it, if any: the first of
/// `( [ {` that is closed later on the line, each closing bracket matching the nearest one
/// still open of its kind.
fn bracket_pairs(chars: &[char]) -> Vec<Option<usize>> {
    let mut pairs = vec![None; chars.len()];
    let mut open: Vec<usize> = Vec::new();
    for (k, &c) in chars.iter().enumerate() {
        match c {
            '(' | '[' | '{' => {
                if open.len() == 63 {
                    break;
                }
                open.push(k);
            }
            ')' | ']' | '}' => {
                if let Some(at) = open.iter().rposition(|&o| mirror(chars[o]) == c) {
                    let o = open[at];
                    open.truncate(at);
                    pairs[o] = Some(k);
                    pairs[k] = Some(o);
                }
            }
            _ => {}
        }
    }
    pairs
}

/// For each character, whether it reads right to left (`Some(true)`), left to right
/// (`Some(false)`) or as the text around it (`None`). Letters read their own way, Arabic
/// numbers right to left, other numbers the way of the letter before them (rule W7). Paired
/// brackets read as rule N0 gives it: left to right when the pair holds a left-to-right letter
/// (or a number after one); right to left when it holds right-to-left text or a number after
/// it, and the text before the pair is right to left too; left to right when only the inside
/// is; and as the text around them when the pair holds neither.
fn directions(chars: &[char], pairs: &[Option<usize>], num: &[bool]) -> Vec<Option<bool>> {
    // Whether each character with a direction reads right to left: letters, Arabic numbers,
    // and other numbers taking that of the letter before them (rule W7).
    let mut strong = vec![None; chars.len()];
    let mut last = false;
    for (k, &c) in chars.iter().enumerate() {
        if is_rtl(c) || is_ltr(c) {
            last = is_rtl(c);
            strong[k] = Some(last);
        } else if is_arabic_number(c) {
            strong[k] = Some(true);
        } else if num[k] {
            strong[k] = Some(last);
        }
    }
    for o in 0..chars.len() {
        let Some(close) = pairs[o].filter(|&p| p > o) else {
            continue;
        };
        let inside = &strong[o + 1..close];
        let d = if inside.contains(&Some(false)) {
            false
        } else if inside.contains(&Some(true)) {
            strong[..o].iter().rev().find_map(|&s| s).unwrap_or(false)
        } else {
            continue;
        };
        // A pair resolved counts as the text before the pairs after it.
        strong[o] = Some(d);
        strong[close] = Some(d);
    }
    strong
}

/// The order in which the characters of a left-to-right line are drawn, each with whether it
/// is mirrored: a simplified Unicode bidirectional algorithm. A run from a right-to-left
/// character or Arabic number to the last right-to-left character or number before the next
/// left-to-right one is reversed, its brackets mirrored, and the numbers in it still read
/// left to right. Characters read in the direction [`directions`] gives them.
fn visual_order(chars: &[char]) -> Vec<(usize, bool)> {
    let mut order: Vec<(usize, bool)> = (0..chars.len()).map(|k| (k, false)).collect();
    let num = number_parts(chars);
    let pairs = bracket_pairs(chars);
    let dir = directions(chars, &pairs, &num);
    let mut i = 0;
    while i < chars.len() {
        if dir[i] != Some(true) {
            i += 1;
            continue;
        }
        let mut end = i + 1;
        let mut k = end;
        while k < chars.len() && dir[k] != Some(false) {
            if dir[k] == Some(true) {
                end = k + 1;
            }
            k += 1;
        }
        order[i..end].reverse();
        let mut j = i;
        while j < end {
            let at = order[j].0;
            if !num[at] {
                let c = chars[at];
                order[j].1 = c != mirror(c);
                j += 1;
                continue;
            }
            // Reversed, a number runs from its end back; it goes back in reading order.
            let mut e = j + 1;
            while e < end && num[order[e].0] && order[e].0 + 1 == order[e - 1].0 {
                e += 1;
            }
            order[j..e].reverse();
            j = e;
        }
        i = end;
    }
    order
}

/// How an Arabic letter joins: `None` for one that is not in the Arabic presentation forms,
/// else whether it joins the letter after it too, with its isolated presentation form; the
/// final, initial and medial forms follow that one.
fn arabic_joining(c: char) -> Option<(bool, u32)> {
    // Letters Persian and Urdu add, with their forms in the U+FB50 block: peh, tcheh, jeh,
    // keheh, gaf and farsi yeh.
    match c {
        '\u{067E}' => return Some((true, 0xFB56)),
        '\u{0686}' => return Some((true, 0xFB7A)),
        '\u{0698}' => return Some((false, 0xFB8A)),
        '\u{06A9}' => return Some((true, 0xFB8E)),
        '\u{06AF}' => return Some((true, 0xFB92)),
        '\u{06CC}' => return Some((true, 0xFBFC)),
        _ => {}
    }
    // From U+0621: U for hamza (no joining), R for a letter joining only the one before it,
    // D for one joining both sides, and x for one not in the presentation forms.
    const TYPES: &[u8] = b"URRRRDRDRDDDDDRRRRDDDDDDDDxxxxxxDDDDDDDRRD";
    let i = (c as u32).checked_sub(0x0621)? as usize;
    let mut form = 0xFE80;
    for (k, &t) in TYPES.iter().enumerate() {
        let forms = match t {
            b'U' => 1,
            b'R' => 2,
            b'D' => 4,
            _ => 0,
        };
        if k == i {
            return (forms > 1).then_some((t == b'D', form));
        }
        form += forms;
    }
    None
}

/// An Arabic mark, passed over when letters join.
fn transparent(c: char) -> bool {
    matches!(
        c,
        '\u{0610}'..='\u{061A}'
            | '\u{064B}'..='\u{065F}'
            | '\u{0670}'
            | '\u{06D6}'..='\u{06DC}'
            | '\u{06DF}'..='\u{06E4}'
            | '\u{06E7}'
            | '\u{06E8}'
            | '\u{06EA}'..='\u{06ED}'
    )
}

/// The characters the form at `k` of [`arabic_forms`] stands for: `k` alone, or a lam through
/// the alef drawn with it, the first `None` past the marks after it.
fn ligature_span(forms: &[Option<char>], k: usize) -> Range<usize> {
    if !matches!(forms[k], Some('\u{FEF5}'..='\u{FEFC}')) {
        return k..k + 1;
    }
    let mut n = k + 1;
    while let Some(Some(c)) = forms.get(n) {
        if !transparent(*c) {
            return k..k + 1;
        }
        n += 1;
    }
    if n < forms.len() {
        k..n + 1
    } else {
        k..k + 1
    }
}

/// `chars` with each Arabic letter in its isolated, final, initial or medial presentation
/// form, as it joins its neighbors, where `has` the form; marks between letters are passed
/// over. A lam and the alef after it become the two letters' ligature, where `has` it: the
/// lam's place holds it, and the alef's is `None`.
fn arabic_forms(chars: &[char], has: impl Fn(char) -> bool) -> Vec<Option<char>> {
    // Tatweel and the zero width joiner join both sides.
    let causes = |c: char| matches!(c, '\u{0640}' | '\u{200D}');
    let joins_after = |c: char| causes(c) || arabic_joining(c).is_some_and(|j| j.0);
    let joins_before = |c: char| causes(c) || arabic_joining(c).is_some();
    let mut out = chars.to_vec();
    for (k, &c) in chars.iter().enumerate() {
        let Some((dual, isolated)) = arabic_joining(c) else {
            continue;
        };
        let before = chars[..k].iter().rev().find(|&&p| !transparent(p));
        let after = chars[k + 1..].iter().find(|&&n| !transparent(n));
        let prev = before.is_some_and(|&p| joins_after(p));
        let next = dual && after.is_some_and(|&n| joins_before(n));
        let offset = match (prev, next) {
            (false, false) => 0,
            (true, false) => 1,
            (false, true) => 2,
            (true, true) => 3,
        };
        if let Some(form) = char::from_u32(isolated + offset).filter(|&f| has(f)) {
            out[k] = form;
        }
    }
    let mut out: Vec<Option<char>> = out.into_iter().map(Some).collect();
    for (k, &c) in chars.iter().enumerate() {
        if c != '\u{0644}' {
            continue;
        }
        let Some(a) = (k + 1..chars.len()).find(|&n| !transparent(chars[n])) else {
            continue;
        };
        let isolated = match chars[a] {
            '\u{0622}' => 0xFEF5,
            '\u{0623}' => 0xFEF7,
            '\u{0625}' => 0xFEF9,
            '\u{0627}' => 0xFEFB,
            _ => continue,
        };
        let before = chars[..k].iter().rev().find(|&&p| !transparent(p));
        let prev = before.is_some_and(|&p| joins_after(p));
        if let Some(form) = char::from_u32(isolated + u32::from(prev)).filter(|&f| has(f)) {
            out[k] = Some(form);
            out[a] = None;
        }
    }
    out
}

/// A character of a compared line and whether it is part of a change.
#[derive(Clone, Copy)]
struct Cell {
    c: char,
    marked: bool,
}

/// The characters of `line` as they are drawn: tabs as spaces to the next stop, control
/// characters as their pictures, and at most [`LINE_CHARS`] characters, with `…` after a cut.
fn cells(line: &str, marks: &[Range<usize>]) -> Vec<Cell> {
    let mut out = Vec::new();
    let mut m = 0;
    for (count, (i, c)) in line.char_indices().enumerate() {
        if count == LINE_CHARS {
            let marked = marks.iter().any(|r| r.end > i);
            out.push(Cell { c: '…', marked });
            break;
        }
        while m < marks.len() && marks[m].end <= i {
            m += 1;
        }
        let marked = m < marks.len() && marks[m].start <= i;
        match c {
            '\t' => {
                let n = TAB - out.len() % TAB;
                out.extend(std::iter::repeat_n(Cell { c: ' ', marked }, n));
            }
            c if (c as u32) < 0x20 => out.push(Cell {
                c: char::from_u32(0x2400 + c as u32).unwrap_or('?'),
                marked,
            }),
            '\u{7f}' => out.push(Cell {
                c: '\u{2421}',
                marked,
            }),
            c => out.push(Cell { c, marked }),
        }
    }
    out
}

enum Op {
    Fill(Rect, Color),
    Hatch(Rect),
    Line(f32, f32, f32, f32, f32, Color),
    /// A rectangle with round corners: its radius, fill and outline.
    Round(Rect, f32, Option<Color>, Option<Color>),
    Text {
        x: f32,
        y: f32,
        size: f32,
        family: Family,
        text: String,
        color: Color,
        /// Drawn heavier, for titles and headings: the fonts of a report have one weight, so
        /// the outlines are filled and stroked, which works for every script alike.
        bold: bool,
    },
}

/// A labeled value of a panel: a compared side, or a setting with one value or a list.
struct Pair {
    label: String,
    items: Vec<String>,
    /// The items in the code font.
    code: bool,
    /// Each item on a line of its own with a bullet, rather than all on one line.
    list: bool,
}

impl Pair {
    fn new(label: &str, value: String) -> Pair {
        Pair {
            label: label.to_owned(),
            items: vec![value],
            code: false,
            list: false,
        }
    }
}

/// The path of `rect` with corners of radius `r`.
fn round_path(rect: Rect, r: f32) -> Option<krilla::geom::Path> {
    let r = r.min(rect.width() / 2.0).min(rect.height() / 2.0);
    let (x0, y0, x1, y1) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    // How far the control points of a quarter circle are from its ends.
    let k = r * 0.447_715;
    let mut pb = PathBuilder::new();
    pb.move_to(x0 + r, y0);
    pb.line_to(x1 - r, y0);
    pb.cubic_to(x1 - k, y0, x1, y0 + k, x1, y0 + r);
    pb.line_to(x1, y1 - r);
    pb.cubic_to(x1, y1 - k, x1 - k, y1, x1 - r, y1);
    pb.line_to(x0 + r, y1);
    pb.cubic_to(x0 + k, y1, x0, y1 - k, x0, y1 - r);
    pb.line_to(x0, y0 + r);
    pb.cubic_to(x0, y0 + k, x0 + k, y0, x0 + r, y0);
    pb.close();
    pb.finish()
}

/// A bookmark: its title, page, height on the page, and nesting level (0 or 1).
struct Mark {
    title: String,
    page: usize,
    y: f32,
    level: u8,
}

/// Lays the report out on pages, then draws them.
struct Writer<'a> {
    faces: Faces<'a>,
    w: f32,
    h: f32,
    pages: Vec<Vec<Op>>,
    y: f32,
    marks: Vec<Mark>,
    palette: Palette,
    /// The title in the header of each page.
    title: String,
    /// When the report was made, under its title.
    date: String,
    /// The compared sides, in the header of each page; empty when their paths are hidden.
    subject: Vec<String>,
    /// How far the content keeps from the left and right margins, for parts set side by side.
    inset: (f32, f32),
    /// The backgrounds of line numbers that the next unchanged line may extend: the page and
    /// place of the fill among its drawings, its left edge and its bottom.
    gutters: Vec<(usize, usize, f32, f32)>,
    /// The bookmark level of a difference: 0 in a text report, 1 under its file in a folder
    /// report.
    diff_level: u8,
    /// Lines of compared text still to draw; see [`REPORT_LINES`].
    lines_left: usize,
    /// Whether the differences are drawn in one column.
    unified: bool,
    /// The page the column names of the difference being drawn were last drawn on.
    labeled: usize,
    links: Vec<Link>,
}

/// A link from an area of a page to a place in the report.
struct Link {
    page: usize,
    rect: Rect,
    to: (usize, f32),
}

impl<'a> Writer<'a> {
    fn new(fonts: &'a Fonts, opts: &PdfOptions, title: &str) -> Result<Writer<'a>, String> {
        let (short, long) = match opts.page {
            PageSize::A4 => (595.28, 841.89),
            PageSize::Letter => (612.0, 792.0),
        };
        let (w, h) = if opts.portrait {
            (short, long)
        } else {
            (long, short)
        };
        let mut wr = Writer {
            faces: Faces::new(fonts)?,
            w,
            h,
            pages: Vec::new(),
            y: 0.0,
            marks: Vec::new(),
            palette: Palette::new(opts.theme.as_ref()),
            title: title.to_owned(),
            date: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            subject: Vec::new(),
            inset: (0.0, 0.0),
            gutters: Vec::new(),
            diff_level: 0,
            lines_left: report_lines(),
            unified: false,
            labeled: 0,
            links: Vec::new(),
        };
        wr.new_page();
        Ok(wr)
    }

    fn left(&self) -> f32 {
        MARGIN + self.inset.0
    }
    fn right(&self) -> f32 {
        self.w - MARGIN - self.inset.1
    }
    fn content_w(&self) -> f32 {
        self.right() - self.left()
    }
    fn top(&self) -> f32 {
        MARGIN + 16.0
    }
    fn bottom(&self) -> f32 {
        self.h - MARGIN - 12.0
    }

    fn new_page(&mut self) {
        self.pages.push(Vec::new());
        self.y = self.top();
    }

    /// Starts a new page unless `height` still fits on this one.
    fn need(&mut self, height: f32) {
        if self.y + height > self.bottom() && self.y > self.top() {
            self.new_page();
        }
    }

    fn op(&mut self, op: Op) {
        self.pages.last_mut().expect("a page").push(op);
    }

    fn page(&self) -> usize {
        self.pages.len() - 1
    }

    fn mark(&mut self, title: String, level: u8) {
        self.marks.push(Mark {
            title,
            page: self.page(),
            y: self.y,
            level,
        });
    }

    fn text(&mut self, x: f32, y: f32, size: f32, family: Family, text: &str, color: Color) {
        let text = self.shown_text(family, text);
        self.put_text(x, y, size, family, text, color);
    }

    /// `text` drawn heavier, in the font of everything but the compared lines.
    fn bold(&mut self, x: f32, y: f32, size: f32, text: &str, color: Color) {
        let text = self.shown_text(Family::Sans, text);
        if !text.is_empty() {
            self.op(Op::Text {
                x,
                y,
                size,
                family: Family::Sans,
                text,
                color,
                bold: true,
            });
        }
    }

    /// `text` in the order its characters are drawn.
    fn shown_text(&self, family: Family, text: &str) -> String {
        let chars: Vec<char> = text.chars().collect();
        self.faces
            .shown(family, &chars)
            .into_iter()
            .map(|(_, c)| c)
            .collect()
    }

    /// `text`, already in the order it is drawn.
    fn put_text(&mut self, x: f32, y: f32, size: f32, family: Family, text: String, color: Color) {
        if !text.is_empty() {
            self.op(Op::Text {
                x,
                y,
                size,
                family,
                text,
                color,
                bold: false,
            });
        }
    }

    /// A filled circle of radius `r` around `x`, `y`.
    fn dot(&mut self, x: f32, y: f32, r: f32, color: Color) {
        if let Some(square) = Rect::from_xywh(x - r, y - r, 2.0 * r, 2.0 * r) {
            self.op(Op::Round(square, r, Some(color), None));
        }
    }

    /// The background of the line numbers of an unchanged line. The lines under one another
    /// share one fill, so a long run of them is one rectangle and not one for each line.
    fn gutter(&mut self, x: f32, y: f32, w: f32, h: f32) {
        let page = self.page();
        let above = self
            .gutters
            .iter()
            .position(|g| g.0 == page && g.2 == x && (g.3 - y).abs() < 0.01);
        if let Some(k) = above {
            let at = self.gutters[k].1;
            if let Some(Op::Fill(rect, _)) = self.pages[page].get_mut(at) {
                let taller =
                    Rect::from_xywh(rect.left(), rect.top(), rect.width(), y + h - rect.top());
                if let Some(taller) = taller {
                    *rect = taller;
                    self.gutters[k].3 = y + h;
                    return;
                }
            }
        }
        self.gutters.retain(|g| g.0 == page && g.2 != x);
        let at = self.pages[page].len();
        self.fill(x, y, w, h, GUTTER);
        self.gutters.push((page, at, x, y + h));
    }

    /// The color of a file status, for its dot and count.
    fn class_color(&self, class: &str) -> Color {
        match class {
            "identical" => self.palette.status[0],
            "different" => self.palette.status[1],
            "unique" => self.palette.status[2],
            "error" => self.palette.status[3],
            _ => DIM,
        }
    }

    fn status_color(&self, it: &DirItem) -> Color {
        self.class_color(status_class(it.status))
    }

    fn fill(&mut self, x: f32, y: f32, w: f32, h: f32, color: Color) {
        if let Some(r) = Rect::from_xywh(x, y, w, h) {
            self.op(Op::Fill(r, color));
        }
    }

    /// Breaks `text` into lines no wider than `width`, at spaces where it can.
    fn wrap(&self, family: Family, size: f32, text: &str, width: f32) -> Vec<String> {
        let mut lines = Vec::new();
        for para in text.split('\n') {
            let mut line = String::new();
            let mut w = 0.0;
            let mut last_space: Option<usize> = None;
            let chars: Vec<char> = para.chars().collect();
            let forms = self.faces.forms(family, &chars);
            for (&c, &form) in chars.iter().zip(&forms) {
                let cw = self.faces.advance(family, form) * size;
                if w + cw > width && !line.is_empty() {
                    match last_space.filter(|&s| s > 0) {
                        Some(s) => {
                            let rest = line.split_off(s);
                            lines.push(line.trim_end().to_owned());
                            line = rest.trim_start().to_owned();
                        }
                        None => lines.push(std::mem::take(&mut line)),
                    }
                    w = self.faces.width(family, size, &line);
                    last_space = None;
                }
                if c == ' ' {
                    last_space = Some(line.len());
                }
                line.push(c);
                w += cw;
            }
            lines.push(line);
        }
        lines
    }

    /// A paragraph of `text`, wrapped to the page.
    fn para(&mut self, size: f32, family: Family, text: &str, color: Color) {
        self.para_in(0.0, size, family, text, color);
    }

    /// A paragraph of `text` starting `indent` from the left margin, wrapped to the page.
    fn para_in(&mut self, indent: f32, size: f32, family: Family, text: &str, color: Color) {
        let lead = match family {
            Family::Mono => size * 1.35,
            Family::Sans => size * 1.4,
        };
        for line in self.wrap(family, size, text, self.content_w() - indent) {
            self.need(lead);
            let (x, y) = (self.left() + indent, self.y + size);
            self.text(x, y, size, family, &line, color);
            self.y += lead;
        }
    }

    /// An item of a list: a bullet, and `text` wrapped beside it.
    fn bullet(&mut self, size: f32, family: Family, text: &str, color: Color) {
        let lead = size * 1.4;
        let indent = size * 1.4;
        let lines = self.wrap(family, size, text, self.content_w() - indent - 2.0);
        for (k, line) in lines.iter().enumerate() {
            self.need(lead);
            let (x, y) = (self.left() + 2.0, self.y + size);
            if k == 0 {
                self.text(x, y, size, Family::Sans, "•", DIM);
            }
            self.text(x + indent, y, size, family, line, color);
            self.y += lead;
        }
    }

    /// The heading of a part of the report, with a line under it, and with `mark` a bookmark
    /// at it. It stays on the page of what follows it.
    fn part(&mut self, text: &str, mark: bool) {
        if self.y > self.top() {
            self.gap(8.0);
        }
        self.need(HEAD_SIZE * 6.0);
        if mark {
            self.mark(text.to_owned(), 0);
        }
        let lead = HEAD_SIZE * 1.3;
        for line in self.wrap(Family::Sans, HEAD_SIZE, text, self.content_w()) {
            self.need(lead);
            let (x, y) = (self.left(), self.y + HEAD_SIZE);
            self.bold(x, y, HEAD_SIZE, &line, BLACK);
            self.y += lead;
        }
        let y = self.y + 2.0;
        self.op(Op::Line(self.left(), y, self.right(), y, 0.6, RULE));
        self.y += 7.0;
    }

    /// A panel of labeled values, the labels in a column of their own. A value too long for
    /// its line wraps, and one too long for the page goes on onto the next.
    fn pairs(&mut self, rows: &[Pair]) {
        const PAD: f32 = 8.0;
        let lead = TEXT_SIZE * 1.4;
        let widest = rows
            .iter()
            .map(|r| self.faces.width(Family::Sans, TEXT_SIZE, &r.label))
            .fold(0.0, f32::max);
        let label_w = widest.min(self.content_w() * 0.3);
        let value_x = self.left() + PAD + label_w + 16.0;
        let value_w = self.right() - PAD - value_x;
        for row in rows {
            let labels = self.wrap(Family::Sans, TEXT_SIZE, &row.label, label_w);
            let (family, size) = match row.code {
                true => (Family::Mono, SMALL_SIZE),
                false => (Family::Sans, TEXT_SIZE),
            };
            let indent = if row.list { TEXT_SIZE * 1.4 } else { 0.0 };
            // Each line of the value, and whether it starts an item of a list.
            let mut values: Vec<(String, bool)> = Vec::new();
            let joined;
            let items: &[String] = if row.list {
                &row.items
            } else {
                joined = [row.items.join(" ")];
                &joined
            };
            for item in items {
                let lines = self.wrap(family, size, item, value_w - indent);
                values.extend(lines.into_iter().enumerate().map(|(k, l)| (l, k == 0)));
            }
            let n = labels.len().max(values.len()).max(1);
            for k in 0..n {
                let above = if k == 0 { 3.0 } else { 0.0 };
                let below = if k + 1 == n { 3.5 } else { 0.0 };
                let h = above + lead + below;
                self.need(h);
                let (x, y, w) = (self.left(), self.y, self.content_w());
                let seam = if k + 1 == n { 0.0 } else { SEAM };
                self.fill(x, y, w, h + seam, SURFACE);
                let base = y + above + TEXT_SIZE;
                if let Some(label) = labels.get(k) {
                    self.text(x + PAD, base, TEXT_SIZE, Family::Sans, label, DIM);
                }
                if let Some((line, first)) = values.get(k) {
                    if row.list && *first {
                        self.text(value_x, base, TEXT_SIZE, Family::Sans, "•", DIM);
                    }
                    self.text(value_x + indent, base, size, family, line, BLACK);
                }
                self.y += h;
            }
            // A white line between the rows.
            self.y += 1.5;
        }
        self.gap(6.5);
    }

    fn gap(&mut self, h: f32) {
        self.y += h;
    }

    /// `text`, its start cut with `…` when it is wider than `width`.
    fn fit(&self, family: Family, size: f32, text: &str, width: f32) -> String {
        if self.faces.width(family, size, text) <= width {
            return text.to_owned();
        }
        let room = width - self.faces.width(family, size, "…");
        let chars: Vec<char> = text.chars().collect();
        let forms = self.faces.forms(family, &chars);
        let mut w = 0.0;
        let mut tail: Vec<char> = Vec::new();
        let mut part_of_ligature = false;
        for (&c, &form) in chars.iter().zip(&forms).rev() {
            w += self.faces.advance(family, form) * size;
            if w > room {
                // An alef without the lam it was drawn with would be drawn on its own, wider.
                if part_of_ligature {
                    tail.pop();
                }
                break;
            }
            tail.push(c);
            part_of_ligature = form.is_none();
        }
        std::iter::once('…').chain(tail.into_iter().rev()).collect()
    }

    /// Makes room for a line of compared text; on a new page the column names come first.
    fn code_need(&mut self, doc: &Doc) {
        self.need(CODE_LEAD);
        if self.page() != self.labeled {
            self.columns(doc, true);
        }
    }

    /// The names of the sides over their columns, and on a page a difference continues on,
    /// the name of its file.
    fn columns(&mut self, doc: &Doc, continued: bool) {
        let n = doc.panes.len();
        let labels = !self.unified && n > 1;
        let name = if continued { doc.name } else { "" };
        if labels || !name.is_empty() {
            let h = CODE_LEAD + 2.0;
            self.need(h + CODE_LEAD);
            let (x0, top, w) = (self.left(), self.y, self.content_w());
            self.fill(x0, top, w, h, SURFACE);
            let y = top + h * 0.72;
            if labels {
                let col_w = w / n as f32;
                for p in 0..n {
                    let x = x0 + p as f32 * col_w;
                    self.bold(x + 6.0, y, SMALL_SIZE, side_name(p, n), DIM);
                    if p > 0 {
                        self.op(Op::Line(x, top, x, top + h, 0.5, RULE));
                    }
                }
            }
            if !name.is_empty() {
                // Beside the name of the last side, or the whole line when no side is named.
                let label = match labels {
                    true => {
                        self.faces
                            .width(Family::Sans, SMALL_SIZE, side_name(n - 1, n))
                            + 24.0
                    }
                    false => 0.0,
                };
                let room = if labels {
                    w / n as f32 - label
                } else {
                    w - 12.0
                };
                let name = self.fit(Family::Sans, SMALL_SIZE, name, room);
                let nw = self.faces.width(Family::Sans, SMALL_SIZE, &name);
                self.text(
                    self.right() - nw - 6.0,
                    y,
                    SMALL_SIZE,
                    Family::Sans,
                    &name,
                    DIM,
                );
            }
            self.y += h;
        }
        self.labeled = self.page();
    }

    /// The title of the report with the time it was made, beside a bar in the accent color.
    fn heading(&mut self, text: &str) {
        let (x, top) = (self.left(), self.y + 2.0);
        let lines = self.wrap(Family::Sans, TITLE_SIZE, text, self.content_w() - 12.0);
        let lead = TITLE_SIZE * 1.2;
        let h = TITLE_SIZE + lead * (lines.len().max(1) - 1) as f32 + SMALL_SIZE + 11.0;
        if let Some(bar) = Rect::from_xywh(x, top, 3.0, h) {
            self.op(Op::Round(bar, 1.5, Some(LINK), None));
        }
        for (k, line) in lines.iter().enumerate() {
            let base = top + TITLE_SIZE - 1.0 + lead * k as f32;
            self.bold(x + 12.0, base, TITLE_SIZE, line, BLACK);
        }
        let date = self.date.clone();
        self.text(
            x + 12.0,
            top + h - 2.0,
            SMALL_SIZE,
            Family::Sans,
            &date,
            DIM,
        );
        self.y = top + h + 12.0;
    }

    /// The compared sides, each with its name, and the rules file when there is one.
    fn sides(&mut self, names: &[String], rules: &str) {
        let n = names.len();
        let mut rows: Vec<Pair> = names
            .iter()
            .enumerate()
            .map(|(p, name)| Pair::new(side_name(p, n), name.clone()))
            .collect();
        if !rules.is_empty() {
            rows.push(Pair::new(
                tr("report.rules"),
                super::rules::display_name(rules).to_string(),
            ));
        }
        self.subject = names.to_vec();
        self.pairs(&rows);
    }

    /// The compared sides and the counts of the report. On a page wide enough for both, the
    /// counts stand in one row beside the sides; otherwise under them.
    fn summary(&mut self, names: &[String], rules: &str, cards: &[(&str, String, Color)]) {
        let full = self.content_w();
        let cards_w = cards.len() as f32 * (CARD_MIN + CARD_GAP) - CARD_GAP;
        if cards.is_empty() || cards.len() > 5 || full - cards_w - 12.0 < 280.0 {
            self.sides(names, rules);
            self.counts(cards);
            return;
        }
        let top = self.y;
        self.inset = (0.0, cards_w + 12.0);
        self.sides(names, rules);
        let below_sides = self.y;
        self.y = top;
        self.inset = (full - cards_w, 0.0);
        self.counts(cards);
        self.inset = (0.0, 0.0);
        self.y = self.y.max(below_sides + 4.0);
    }

    /// What the signs and backgrounds of the compared lines mean, on one line: a sample of
    /// each of `classes` (see [`Palette::of`]) with its name, and of a line missing on one
    /// side.
    fn legend(&mut self, classes: &[(&str, &str)]) {
        const SWATCH: (f32, f32) = (13.0, 9.0);
        let lead = SWATCH.1 + 4.0;
        self.need(lead);
        let mut x = self.left();
        let missing = [("gap", tr("peek.missing"))];
        for (class, label) in classes.iter().chain(&missing) {
            let lw = self.faces.width(Family::Sans, SMALL_SIZE, label);
            let item = SWATCH.0 + 4.0 + lw;
            if x + item > self.right() && x > self.left() {
                self.y += lead;
                self.need(lead);
                x = self.left();
            }
            let y = self.y;
            match self.palette.of(class) {
                Some((bg, _, sign_color, sign)) => {
                    self.fill(x, y, SWATCH.0, SWATCH.1, bg);
                    let sw = self.faces.width(Family::Mono, CODE_SIZE, sign);
                    let sx = x + (SWATCH.0 - sw) / 2.0;
                    self.text(sx, y + 7.0, CODE_SIZE, Family::Mono, sign, sign_color);
                }
                None => {
                    if let Some(r) = Rect::from_xywh(x, y, SWATCH.0, SWATCH.1) {
                        self.op(Op::Hatch(r));
                    }
                }
            }
            let base = y + 7.2;
            self.text(
                x + SWATCH.0 + 4.0,
                base,
                SMALL_SIZE,
                Family::Sans,
                label,
                DIM,
            );
            x += item + 16.0;
        }
        self.y += lead + 6.0;
    }

    /// The counts of the report as a row of cards, each a number over its label beside a bar
    /// of its color; the cards that do not fit go on the next row.
    fn counts(&mut self, cards: &[(&str, String, Color)]) {
        const GAP: f32 = CARD_GAP;
        const VALUE: f32 = 15.0;
        if cards.is_empty() {
            return;
        }
        let total = self.content_w();
        let per_row = (((total + GAP + 0.01) / (CARD_MIN + GAP)) as usize).clamp(1, cards.len());
        let w = ((total - GAP * (per_row - 1) as f32) / per_row as f32).min(136.0);
        let lead = SMALL_SIZE * 1.3;
        for row in cards.chunks(per_row) {
            let labels: Vec<Vec<String>> = row
                .iter()
                .map(|(label, ..)| self.wrap(Family::Sans, SMALL_SIZE, label, w - 20.0))
                .collect();
            let lines = labels.iter().map(Vec::len).max().unwrap_or(1);
            let h = 6.0 + VALUE + 3.0 + lines as f32 * lead + 5.0;
            self.need(h);
            let y = self.y;
            for (k, ((_, value, color), label)) in row.iter().zip(&labels).enumerate() {
                let x = self.left() + k as f32 * (w + GAP);
                if let Some(card) = Rect::from_xywh(x, y, w, h) {
                    self.op(Op::Round(card, 4.0, Some(WHITE), Some(RULE)));
                }
                if let Some(bar) = Rect::from_xywh(x + 6.0, y + 6.0, 2.5, h - 12.0) {
                    self.op(Op::Round(bar, 1.25, Some(*color), None));
                }
                self.bold(x + 14.0, y + 6.0 + VALUE * 0.86, VALUE, value, BLACK);
                for (i, line) in label.iter().enumerate() {
                    let base = y + 6.0 + VALUE + 3.0 + lead * i as f32 + SMALL_SIZE * 0.85;
                    self.text(x + 14.0, base, SMALL_SIZE, Family::Sans, line, DIM);
                }
            }
            self.y += h + GAP;
        }
        self.gap(2.0);
    }

    /// The bar above a difference: its kind, where it is on each side and in the file, and its
    /// number.
    fn hunk_bar(
        &mut self,
        result: &DiffResult,
        b: usize,
        n: usize,
        (i, total): (usize, usize),
        location: Option<&str>,
        notes: f32,
    ) {
        let h = TEXT_SIZE * 1.9;
        // The bar stays on the page of the notes under it and of its first lines.
        self.need(h + notes + 5.0 * CODE_LEAD);
        let (class, label) = kind(result, b);
        let blk = &result.blocks[b];
        let mut pos = (0..n)
            .map(|p| format!("{} {}", side_name(p, n), line_range(&blk.ranges[p])))
            .collect::<Vec<_>>()
            .join("    ");
        if let Some(at) = location {
            pos = format!("{pos}    ·  {at}");
        }
        self.mark(format!("{}. {label}  {pos}", i + 1), self.diff_level);
        let (x, y, w) = (self.left(), self.y, self.content_w());
        self.fill(x, y, w, h, BAND);
        let sign_color = self.palette.of(class).map_or(DIM, |c| c.2);
        self.fill(x, y, 3.0, h, sign_color);
        let base = y + h * 0.68;
        // The stripe has the color of the kind; its name is darker, to read well on the bar
        // and on a printer without colors.
        let (r, g, b) = sign_color;
        let dark = |c: u8| (c as f32 * 0.62) as u8;
        self.bold(
            x + 10.0,
            base,
            TEXT_SIZE,
            label,
            (dark(r), dark(g), dark(b)),
        );
        let lw = self.faces.width(Family::Sans, TEXT_SIZE, label) + 5.0;
        let num = trf(
            "report.diff_n",
            &[("i", (i + 1).to_string()), ("n", total.to_string())],
        );
        let nw = self.faces.width(Family::Sans, SMALL_SIZE, &num);
        let pos = self.fit(Family::Sans, TEXT_SIZE, &pos, w - lw - nw - 36.0);
        self.text(x + 14.0 + lw, base, TEXT_SIZE, Family::Sans, &pos, DIM);
        self.text(x + w - nw - 8.0, base, SMALL_SIZE, Family::Sans, &num, DIM);
        self.y += h;
    }

    /// One drawn line of compared text in a column starting at `x`: its background, sign, line
    /// number and characters, with the changed ones marked.
    #[allow(clippy::too_many_arguments)]
    fn code_line(
        &mut self,
        x: f32,
        w: f32,
        num_w: f32,
        nums: &[Option<usize>],
        class: &str,
        chars: &[Cell],
        first: bool,
    ) {
        let y = self.y;
        let colors = self.palette.of(class);
        match (class, colors) {
            ("gap", _) => {
                if let Some(r) = Rect::from_xywh(x, y, w, CODE_LEAD + SEAM) {
                    self.op(Op::Hatch(r));
                }
            }
            (_, Some((bg, ..))) => self.fill(x, y, w, CODE_LEAD + SEAM, bg),
            // An unchanged line: only its line numbers have a background, which starts
            // where the fill of a changed line above it ends.
            _ => {
                let gutter = 2.0 + nums.len() as f32 * num_w;
                self.gutter(x, y + SEAM, gutter, CODE_LEAD);
            }
        }
        let base = y + CODE_LEAD * 0.78;
        let mut tx = x + 2.0;
        for num in nums {
            if let (true, Some(l)) = (first, num) {
                let s = (l + 1).to_string();
                let sw = self.faces.width(Family::Mono, CODE_SIZE, &s);
                self.text(
                    tx + num_w - sw - 3.0,
                    base,
                    CODE_SIZE,
                    Family::Mono,
                    &s,
                    DIM,
                );
            }
            tx += num_w;
        }
        if let (true, Some((_, _, sign_color, sign))) = (first, colors) {
            self.text(tx, base, CODE_SIZE, Family::Mono, sign, sign_color);
        }
        tx += self.faces.width(Family::Mono, CODE_SIZE, "+ ");
        let logical: Vec<char> = chars.iter().map(|cell| cell.c).collect();
        let chars: Vec<Cell> = self
            .faces
            .shown(Family::Mono, &logical)
            .into_iter()
            .map(|(span, c)| Cell {
                c,
                marked: chars[span].iter().any(|cell| cell.marked),
            })
            .collect();
        // The changed words: a darker background and a line under them.
        let mark = colors.map(|c| c.1);
        let mut run_start: Option<f32> = None;
        let mut cx = tx;
        let mut text = String::new();
        let mut ends = Vec::new();
        for (k, cell) in chars.iter().enumerate() {
            let (_, adv, c, _) = self.faces.glyph(Family::Mono, cell.c);
            let cw = adv * CODE_SIZE;
            match (cell.marked, run_start) {
                (true, None) => run_start = Some(cx),
                (false, Some(s)) => {
                    ends.push((s, cx));
                    run_start = None;
                }
                _ => {}
            }
            text.push(c);
            cx += cw;
            if k + 1 == chars.len() {
                if let Some(s) = run_start.take() {
                    ends.push((s, cx));
                }
            }
        }
        if let Some(mark) = mark {
            for &(s, e) in &ends {
                self.fill(s, y + 0.6, e - s, CODE_LEAD - 1.2, mark);
                self.op(Op::Line(
                    s,
                    base + 1.3,
                    e,
                    base + 1.3,
                    0.6,
                    (0x30, 0x35, 0x3f),
                ));
            }
        }
        self.put_text(tx, base, CODE_SIZE, Family::Mono, text, BLACK);
    }

    /// Splits `chars` into lines that fit `width`.
    fn wrap_cells(&self, chars: &[Cell], width: f32) -> Vec<Range<usize>> {
        let mut out = Vec::new();
        let (mut start, mut w) = (0, 0.0);
        let plain: Vec<char> = chars.iter().map(|cell| cell.c).collect();
        let forms = self.faces.forms(Family::Mono, &plain);
        for (i, &form) in forms.iter().enumerate() {
            let cw = self.faces.advance(Family::Mono, form) * CODE_SIZE;
            if w + cw > width && i > start {
                out.push(start..i);
                start = i;
                w = 0.0;
            }
            w += cw;
        }
        out.push(start..chars.len());
        out
    }

    /// The width of the line numbers of `panes`.
    fn num_width(&self, panes: &[&[String]]) -> f32 {
        let digits = panes
            .iter()
            .map(|p| p.len().max(1).to_string().len())
            .max()
            .unwrap_or(1)
            .max(3);
        self.faces
            .width(Family::Mono, CODE_SIZE, &"0".repeat(digits + 1))
    }

    /// The rows of one difference side by side, a column for each side, until the lines left
    /// run out. Returns the number of rows drawn.
    fn rows_side_by_side(&mut self, doc: &Doc, rows: Range<usize>) -> usize {
        let n = doc.panes.len();
        let col_w = self.content_w() / n as f32;
        let num_w = self.num_width(doc.panes);
        let sign_w = self.faces.width(Family::Mono, CODE_SIZE, "+ ");
        let text_w = col_w - num_w - sign_w - 6.0;
        for r in rows.clone() {
            if self.lines_left == 0 {
                return r - rows.start;
            }
            let row = &doc.result.rows[r];
            let cellv = row_cells(doc.result, doc.panes, doc.opts, r);
            let laid: Vec<(Vec<Cell>, Vec<Range<usize>>)> = (0..n)
                .map(|p| {
                    let chars = match row.line(p) {
                        Some(l) => cells(&doc.panes[p][l], &cellv[p].1),
                        None => Vec::new(),
                    };
                    let wrapped = self.wrap_cells(&chars, text_w);
                    (chars, wrapped)
                })
                .collect();
            let lines = laid.iter().map(|(_, w)| w.len()).max().unwrap_or(1);
            for k in 0..lines {
                self.code_need(doc);
                self.lines_left = self.lines_left.saturating_sub(1);
                for (p, (chars, wrapped)) in laid.iter().enumerate() {
                    let x = self.left() + p as f32 * col_w;
                    let part = wrapped.get(k).map_or(&[][..], |r| &chars[r.clone()]);
                    let line = row.line(p);
                    let class = cellv[p].0;
                    self.code_line(x, col_w, num_w, &[line], class, part, k == 0);
                }
                if n > 1 {
                    for p in 1..n {
                        let x = self.left() + p as f32 * col_w;
                        self.op(Op::Line(x, self.y, x, self.y + CODE_LEAD, 0.5, RULE));
                    }
                }
                self.y += CODE_LEAD;
            }
            self.notes(doc, r);
        }
        rows.len()
    }

    /// The rows of one difference of two sides in one column: unchanged lines once, and the
    /// lines of each change with the left side's above the right side's, until the lines left
    /// run out. Returns the number of rows drawn.
    fn rows_unified(&mut self, doc: &Doc, rows: Range<usize>) -> usize {
        let num_w = self.num_width(doc.panes);
        let sign_w = self.faces.width(Family::Mono, CODE_SIZE, "+ ");
        let w = self.content_w();
        let text_w = w - 2.0 * num_w - sign_w - 6.0;
        let mut r = rows.start;
        while r < rows.end {
            if self.lines_left == 0 {
                return r - rows.start;
            }
            let cellv = row_cells(doc.result, doc.panes, doc.opts, r);
            if cellv.iter().all(|c| c.0 == "ctx") {
                let row = &doc.result.rows[r];
                let p = if row.line(0).is_some() { 0 } else { 1 };
                let chars = row
                    .line(p)
                    .map_or_else(Vec::new, |l| cells(&doc.panes[p][l], &[]));
                let nums = [row.line(0), row.line(1)];
                self.unified_line(doc, &chars, text_w, num_w, nums, "ctx");
                self.notes(doc, r);
                r += 1;
                continue;
            }
            // A run of changed rows of one block, each drawing up to two lines.
            let block = doc.result.rows[r].block();
            let mut end = r;
            let mut all = Vec::new();
            while end < rows.end && (end - r) * 2 < self.lines_left.max(2) {
                let c = row_cells(doc.result, doc.panes, doc.opts, end);
                if doc.result.rows[end].block() != block || c.iter().all(|c| c.0 == "ctx") {
                    break;
                }
                all.push(c);
                end += 1;
            }
            for p in 0..2 {
                for (k, row_r) in (r..end).enumerate() {
                    let row = &doc.result.rows[row_r];
                    let Some(l) = row.line(p) else { continue };
                    let (class, marks) = &all[k][p];
                    let chars = cells(&doc.panes[p][l], marks);
                    let mut nums = [None, None];
                    nums[p] = Some(l);
                    self.unified_line(doc, &chars, text_w, num_w, nums, class);
                }
            }
            for row_r in r..end {
                self.notes(doc, row_r);
            }
            r = end;
        }
        rows.len()
    }

    fn unified_line(
        &mut self,
        doc: &Doc,
        chars: &[Cell],
        text_w: f32,
        num_w: f32,
        nums: [Option<usize>; 2],
        class: &str,
    ) {
        let w = self.content_w();
        for (k, part) in self.wrap_cells(chars, text_w).into_iter().enumerate() {
            self.code_need(doc);
            self.lines_left = self.lines_left.saturating_sub(1);
            let x = self.left();
            self.code_line(x, w, num_w, &nums, class, &chars[part], k == 0);
            self.y += CODE_LEAD;
        }
    }

    /// The bookmark comments on the lines of row `r`.
    fn notes(&mut self, doc: &Doc, r: usize) {
        let n = doc.panes.len();
        for (p, marks) in doc.notes.iter().enumerate().take(n) {
            let Some(l) = doc.result.rows[r].line(p) else {
                continue;
            };
            let Some(text) = marks.get(&l).filter(|t| !t.trim().is_empty()) else {
                continue;
            };
            let line = format!("{} {}: {text}", side_name(p, n), l + 1);
            for part in self.wrap(Family::Sans, SMALL_SIZE, &line, self.content_w() - 16.0) {
                self.need(CODE_LEAD);
                let (x, y) = (self.left(), self.y);
                self.fill(x, y, self.content_w(), CODE_LEAD + SEAM, (0xfb, 0xf6, 0xe4));
                self.fill(x, y, 3.0, CODE_LEAD + SEAM, (0xd9, 0xa4, 0x06));
                self.text(
                    x + 12.0,
                    y + CODE_LEAD * 0.78,
                    SMALL_SIZE,
                    Family::Sans,
                    &part,
                    BLACK,
                );
                self.y += CODE_LEAD;
            }
        }
    }

    /// Every difference of one compared text, while lines are left to draw: each is cut to
    /// [`HUNK_MAX_ROWS`] rows (unless the whole file is shown) and to the lines left, with the
    /// rows above its change left out first. Returns the differences drawn and all of them,
    /// and of those drawn the ones cut to [`HUNK_MAX_ROWS`] rows and the ones cut where the
    /// lines left ran out.
    fn diffs(&mut self, doc: &Doc, opts: &PdfOptions) -> (usize, usize, usize, usize) {
        let list = match opts.context {
            Some(c) => hunks_with(doc.result, c),
            None => whole_file(doc.result),
        };
        let total = list.len();
        self.unified = opts.layout == Layout::Unified && doc.panes.len() == 2;
        let (mut shown, mut cut, mut cut_short) = (0, 0, 0);
        let records = RecordLines::new(doc.read.map_or(0, |(_, docs)| docs.len()));
        for (k, (b, rows)) in list.into_iter().enumerate() {
            if self.lines_left == 0 {
                break;
            }
            shown += 1;
            let extra = doc
                .read
                .map(|(reads, docs)| block_extra(reads, docs, doc.result, b, &records))
                .unwrap_or_default();
            let cap = match opts.context {
                Some(_) => HUNK_MAX_ROWS.min(self.lines_left),
                None => self.lines_left,
            };
            let start = if rows.len() > cap {
                let change = doc.result.blocks[b].first_row.clamp(rows.start, rows.end);
                change - (change - rows.start).min(LEAD_ROWS.min(cap / 4))
            } else {
                rows.start
            };
            // What is drawn between the bar and its lines, as far as it can be kept with it.
            let more_above = if rows.len() > cap { 1 } else { 0 };
            let notes = (extra.fields.len() + more_above).min(12) as f32 * SMALL_SIZE * 1.4;
            self.hunk_bar(
                doc.result,
                b,
                doc.panes.len(),
                (k, total),
                extra.location.as_deref(),
                notes,
            );
            for field in &extra.fields {
                self.bullet(SMALL_SIZE, Family::Sans, field, BLACK);
            }
            let more = |n: usize| trf("report.more_lines", &[("n", n.to_string())]);
            if start > rows.start {
                self.para(SMALL_SIZE, Family::Sans, &more(start - rows.start), DIM);
            }
            self.columns(doc, false);
            let drawn = start..rows.end.min(start + cap);
            let done = if self.unified {
                self.rows_unified(doc, drawn)
            } else {
                self.rows_side_by_side(doc, drawn)
            };
            // The line that closes the difference.
            let (x0, x1, y) = (self.left(), self.right(), self.y + SEAM);
            self.op(Op::Line(x0, y, x1, y, 0.5, RULE));
            self.gap(1.0);
            let hidden = rows.end - (start + done);
            if hidden > 0 {
                self.para(SMALL_SIZE, Family::Sans, &more(hidden), DIM);
            }
            if start > rows.start || hidden > 0 {
                if opts.context.is_some() && rows.len() > HUNK_MAX_ROWS {
                    cut += 1;
                } else {
                    cut_short += 1;
                }
            }
            self.gap(9.0);
        }
        if shown < total {
            let more = trf("report.more_diffs", &[("n", (total - shown).to_string())]);
            self.para(TEXT_SIZE, Family::Sans, &more, DIM);
        }
        (shown, total, cut, cut_short)
    }

    /// A note naming the characters no font has, which are drawn as `?`; also written to
    /// standard error.
    fn missing_note(&mut self) {
        let missing = self.faces.missing.borrow().clone();
        if missing.is_empty() {
            return;
        }
        let mut chars: Vec<String> = missing
            .iter()
            .take(20)
            .map(|c| format!("U+{:04X}", *c as u32))
            .collect();
        if missing.len() > 20 {
            chars.push("…".into());
        }
        let note = trf(
            "report.missing_glyphs",
            &[("n", missing.len().to_string()), ("chars", chars.join(" "))],
        );
        eprintln!("{note}");
        self.gap(8.0);
        self.para(TEXT_SIZE, Family::Sans, &note, DIM);
    }

    /// The parts added at the end, each with a bookmark.
    fn sections(&mut self, sections: &[Section]) {
        for sec in sections {
            self.gap(4.0);
            self.part(&sec.title, true);
            for line in &sec.lines {
                if sec.mono {
                    self.para(SMALL_SIZE, Family::Mono, line, BLACK);
                } else {
                    self.bullet(TEXT_SIZE, Family::Sans, line, BLACK);
                }
            }
        }
    }

    /// A titled list, as the omissions of a folder report.
    fn list(&mut self, title: &str, items: &[String]) {
        self.part(title, false);
        for item in items {
            self.bullet(TEXT_SIZE, Family::Sans, item, BLACK);
        }
        self.gap(4.0);
    }

    /// The settings of a folder report, each with its label.
    fn settings(&mut self, rows: &[(&str, Setting)]) {
        self.part(tr("report.settings"), false);
        let rows: Vec<Pair> = rows
            .iter()
            .map(|(term, value)| Pair {
                label: term.to_string(),
                items: value.items.clone(),
                code: value.list && value.code,
                list: value.list,
            })
            .collect();
        self.pairs(&rows);
    }

    /// The name of a file of a folder report at the start of its part, under a line, with a
    /// dot in the color of its status.
    fn file_heading(&mut self, name: &str, color: Color) {
        // The line parts the file from the one above it, so the first of a page has none.
        if self.y > self.top() {
            let y = self.y;
            self.op(Op::Line(self.left(), y, self.right(), y, 0.9, BLACK));
            self.gap(7.0);
        }
        let lead = HEAD_SIZE * 1.3;
        let lines = self.wrap(Family::Sans, HEAD_SIZE, name, self.content_w() - 12.0);
        for (k, line) in lines.iter().enumerate() {
            self.need(lead);
            let (x, y) = (self.left(), self.y + HEAD_SIZE);
            if k == 0 {
                self.dot(x + 4.0, y - HEAD_SIZE * 0.34, 3.0, color);
            }
            self.bold(x + 12.0, y, HEAD_SIZE, line, BLACK);
            self.y += lead;
        }
        self.gap(1.0);
    }

    /// Draws the pages laid out, with a header and page numbers on each, and the bookmarks.
    fn finish(self) -> Result<Vec<u8>, String> {
        let mut document = Document::new();
        let count = self.pages.len();
        for (i, ops) in self.pages.iter().enumerate() {
            let settings = PageSettings::from_wh(self.w, self.h)
                .ok_or_else(|| tr("report.err_page_size").to_string())?;
            let mut page = document.start_page_with(settings);
            let mut s = page.surface();
            for op in ops {
                self.draw(&mut s, op);
            }
            // Header and footer.
            // The app icon sits just left of the title, inside the margin.
            let icon = SMALL_SIZE + 3.0;
            if let (Some(img), Some(size)) = (icon_image(), Size::from_wh(icon, icon)) {
                s.push_transform(&Transform::from_translate(MARGIN, MARGIN - icon + 2.0));
                s.draw_image(img.clone(), size);
                s.pop();
            }
            // The compared sides at the other end of the line, each cut to its share of half
            // the line; the title keeps clear of them.
            let line = self.w - 2.0 * MARGIN;
            let joiner = if self.faces.has(Family::Sans, '↔') {
                "  ↔  "
            } else {
                "  |  "
            };
            let share = line / 2.0 / self.subject.len().max(1) as f32;
            let subject = self
                .subject
                .iter()
                .map(|name| self.fit(Family::Sans, SMALL_SIZE, name, share))
                .collect::<Vec<_>>()
                .join(joiner);
            let dw = self.faces.width(Family::Sans, SMALL_SIZE, &subject);
            let room = line - icon - 4.0 - dw - 16.0;
            let title = self.fit(Family::Sans, SMALL_SIZE, &self.title, room);
            let header = Op::Text {
                x: MARGIN + icon + 4.0,
                y: MARGIN,
                size: SMALL_SIZE,
                family: Family::Sans,
                text: self.shown_text(Family::Sans, &title),
                color: DIM,
                bold: true,
            };
            self.draw(&mut s, &header);
            let date = Op::Text {
                x: self.w - MARGIN - dw,
                y: MARGIN,
                size: SMALL_SIZE,
                family: Family::Sans,
                text: self.shown_text(Family::Sans, &subject),
                color: DIM,
                bold: false,
            };
            self.draw(&mut s, &date);
            self.draw(
                &mut s,
                &Op::Line(
                    MARGIN,
                    MARGIN + 4.0,
                    self.w - MARGIN,
                    MARGIN + 4.0,
                    0.5,
                    RULE,
                ),
            );
            let num = trf(
                "report.page_n",
                &[("i", (i + 1).to_string()), ("n", count.to_string())],
            );
            let nw = self.faces.width(Family::Sans, SMALL_SIZE, &num);
            let footer = Op::Text {
                x: self.w - MARGIN - nw,
                y: self.h - MARGIN + 4.0,
                size: SMALL_SIZE,
                family: Family::Sans,
                text: num,
                color: DIM,
                bold: false,
            };
            self.draw(&mut s, &footer);
            let rule = self.h - MARGIN - 6.5;
            self.draw(
                &mut s,
                &Op::Line(MARGIN, rule, self.w - MARGIN, rule, 0.5, RULE),
            );
            let brand = Op::Text {
                x: MARGIN,
                y: self.h - MARGIN + 4.0,
                size: SMALL_SIZE,
                family: Family::Sans,
                text: "OxideMerge".into(),
                color: LINK,
                bold: true,
            };
            self.draw(&mut s, &brand);
            s.finish();
            let bw = self.faces.width(Family::Sans, SMALL_SIZE, "OxideMerge");
            let at = self.h - MARGIN + 4.0 - SMALL_SIZE;
            if let Some(rect) = Rect::from_xywh(MARGIN, at, bw, SMALL_SIZE + 2.0) {
                page.add_annotation(
                    LinkAnnotation::new(
                        rect,
                        Target::Action(LinkAction::new(HOME_URL.into()).into()),
                    )
                    .into(),
                );
            }
            for link in self.links.iter().filter(|l| l.page == i && l.to.0 < count) {
                let to = XyzDestination::new(link.to.0, Point::from_xy(0.0, link.to.1));
                page.add_annotation(
                    LinkAnnotation::new(link.rect, Target::Destination(to.into())).into(),
                );
            }
            page.finish();
        }
        let mut outline = Outline::new();
        let mut parent: Option<OutlineNode> = None;
        for m in &self.marks {
            let node = OutlineNode::new(
                m.title.clone(),
                XyzDestination::new(m.page, Point::from_xy(0.0, m.y)),
            );
            if m.level == 0 {
                if let Some(p) = parent.take() {
                    outline.push_child(p);
                }
                parent = Some(node);
            } else {
                match parent.as_mut() {
                    Some(p) => p.push_child(node),
                    None => outline.push_child(node),
                }
            }
        }
        if let Some(p) = parent {
            outline.push_child(p);
        }
        document.set_outline(outline);
        document.set_metadata(
            Metadata::new()
                .title(self.title.clone())
                .language(current_language().to_string())
                .creator(format!("OxideMerge {}", env!("CARGO_PKG_VERSION"))),
        );
        document.finish().map_err(|e| format!("{e:?}"))
    }

    fn draw(&self, s: &mut Surface, op: &Op) {
        let color = |(r, g, b): Color| rgb::Color::new(r, g, b);
        match op {
            Op::Fill(rect, c) => {
                let mut pb = PathBuilder::new();
                pb.push_rect(*rect);
                if let Some(path) = pb.finish() {
                    s.set_stroke(None);
                    s.set_fill(Some(Fill {
                        paint: color(*c).into(),
                        ..Default::default()
                    }));
                    s.draw_path(&path);
                }
            }
            Op::Hatch(rect) => {
                let mut pb = PathBuilder::new();
                pb.push_rect(*rect);
                let Some(clip) = pb.finish() else { return };
                s.set_stroke(None);
                s.set_fill(Some(Fill {
                    paint: color((0xf4, 0xf5, 0xf7)).into(),
                    ..Default::default()
                }));
                s.draw_path(&clip);
                s.push_clip_path(&clip, &FillRule::NonZero);
                let mut lines = PathBuilder::new();
                let h = rect.height();
                let mut x = rect.left() - h;
                while x < rect.right() {
                    lines.move_to(x, rect.bottom());
                    lines.line_to(x + h, rect.top());
                    x += 3.5;
                }
                if let Some(p) = lines.finish() {
                    s.set_fill(None);
                    s.set_stroke(Some(Stroke {
                        paint: color((0xb8, 0xbd, 0xc6)).into(),
                        width: 0.4,
                        ..Default::default()
                    }));
                    s.draw_path(&p);
                }
                s.pop();
            }
            Op::Round(rect, r, fill, outline) => {
                if let Some(path) = round_path(*rect, *r) {
                    s.set_fill(fill.map(|c| Fill {
                        paint: color(c).into(),
                        ..Default::default()
                    }));
                    s.set_stroke(outline.map(|c| Stroke {
                        paint: color(c).into(),
                        width: 0.6,
                        ..Default::default()
                    }));
                    s.draw_path(&path);
                }
            }
            Op::Line(x1, y1, x2, y2, width, c) => {
                let mut pb = PathBuilder::new();
                pb.move_to(*x1, *y1);
                pb.line_to(*x2, *y2);
                if let Some(p) = pb.finish() {
                    s.set_fill(None);
                    s.set_stroke(Some(Stroke {
                        paint: color(*c).into(),
                        width: *width,
                        ..Default::default()
                    }));
                    s.draw_path(&p);
                }
            }
            Op::Text {
                x,
                y,
                size,
                family,
                text,
                color: c,
                bold,
            } => {
                s.set_stroke(bold.then(|| Stroke {
                    paint: color(*c).into(),
                    width: *size * 0.035,
                    // Round, so that the sharp corners of letters grow no spikes.
                    line_join: LineJoin::Round,
                    ..Default::default()
                }));
                s.set_fill(Some(Fill {
                    paint: color(*c).into(),
                    ..Default::default()
                }));
                // Runs of the characters each font draws, placed one after another. The
                // glyphs are placed as they are, not shaped: shaping would turn `!=` or `->`
                // into ligatures in some code fonts and move glyphs off their marks.
                let fonts = &self.faces.fonts[*family as usize];
                let mut cx = *x;
                let mut run = String::new();
                let mut glyphs: Vec<KrillaGlyph> = Vec::new();
                let mut run_font = usize::MAX;
                let mut run_x = cx;
                let flush = |s: &mut Surface,
                             run: &mut String,
                             glyphs: &mut Vec<KrillaGlyph>,
                             f: usize,
                             at: f32| {
                    if !run.trim().is_empty() {
                        s.draw_glyphs(
                            Point::from_xy(at, *y),
                            glyphs.as_slice(),
                            fonts[f].clone(),
                            run,
                            *size,
                            false,
                        );
                    }
                    run.clear();
                    glyphs.clear();
                };
                for ch in text.chars() {
                    let (f, adv, ch, id) = self.faces.glyph(*family, ch);
                    if f != run_font && !run.is_empty() {
                        flush(s, &mut run, &mut glyphs, run_font, run_x);
                    }
                    if run.is_empty() {
                        run_font = f;
                        run_x = cx;
                    }
                    let start = run.len();
                    run.push(ch);
                    glyphs.push(KrillaGlyph {
                        glyph_id: GlyphId::new(id.into()),
                        text_range: start..run.len(),
                        x_advance: adv,
                        x_offset: 0.0,
                        y_offset: 0.0,
                        y_advance: 0.0,
                        location: None,
                    });
                    cx += adv * size;
                }
                if !run.is_empty() {
                    flush(s, &mut run, &mut glyphs, run_font, run_x);
                }
            }
        }
    }
}

/// The differences of a file and the rows of each when the whole file is shown: each runs from
/// its own first row to the next one's, the first from the top of the file.
fn whole_file(result: &DiffResult) -> Vec<(usize, Range<usize>)> {
    let listed: Vec<usize> = (0..result.blocks.len())
        .filter(|&b| !result.blocks[b].ignored)
        .collect();
    listed
        .iter()
        .enumerate()
        .map(|(k, &b)| {
            let from = if k == 0 {
                0
            } else {
                result.blocks[b].first_row
            };
            let to = listed
                .get(k + 1)
                .map_or(result.rows.len(), |&j| result.blocks[j].first_row);
            (b, from..to)
        })
        .collect()
}

/// A compared text: the lines of each side, their differences, the options they were found
/// with, and bookmark comments.
struct Doc<'a> {
    /// The file in a folder report, empty in a text report.
    name: &'a str,
    panes: &'a [&'a [String]],
    result: &'a DiffResult,
    opts: &'a DiffOptions,
    notes: &'a [BTreeMap<usize, String>],
    /// In a folder report, how each side was read and its text, for the location and the
    /// field changes of each difference.
    read: Option<(&'a [ReadAs], &'a [TextDoc])>,
}

/// The PDF report of a two- or three-way text compare, with the same content as its HTML report.
#[allow(clippy::too_many_arguments)]
pub fn text_pdf(
    titles: &[String],
    panes: &[&[String]],
    result: &DiffResult,
    opts: &DiffOptions,
    notes: &[BTreeMap<usize, String>],
    rules: &str,
    sections: &[Section],
    fonts: &Fonts,
    pdf: &PdfOptions,
) -> Result<Vec<u8>, String> {
    let n = panes.len();
    let title = tr("report.text_title");
    let mut w = Writer::new(fonts, pdf, title)?;
    w.heading(title);
    let list = hunks_with(result, 0);
    let s = result.stats();
    let (add, del, chg) = (w.palette.add.2, w.palette.del.2, w.palette.chg.2);
    let (conf, ign) = (w.palette.conf.2, w.palette.ign.2);
    let mut cards = vec![(tr("report.differences"), list.len().to_string(), LINK)];
    if n == 2 {
        cards.push((tr("report.added"), s.added.to_string(), add));
        cards.push((tr("report.removed"), s.removed.to_string(), del));
        cards.push((tr("report.changed"), s.changed.to_string(), chg));
    } else {
        let conflicts = result.conflicts().to_string();
        cards.push((tr("report.kind_conflict"), conflicts, conf));
    }
    let ignored = ignored_blocks(result);
    if ignored > 0 {
        cards.push((tr("report.ignored"), ignored.to_string(), ign));
    }
    w.summary(titles, rules, &cards);
    let comments: Vec<String> = notes
        .iter()
        .enumerate()
        .take(n)
        .flat_map(|(p, m)| {
            m.iter()
                .filter(|(_, t)| !t.trim().is_empty())
                .map(move |(l, t)| format!("{} {}: {t}", side_name(p, n), l + 1))
        })
        .collect();
    if !comments.is_empty() {
        w.part(tr("report.comments"), false);
        for c in comments {
            w.bullet(SMALL_SIZE, Family::Sans, &c, BLACK);
        }
        w.gap(8.0);
    }
    if list.is_empty() {
        w.para(TEXT_SIZE, Family::Sans, tr("report.no_diffs"), BLACK);
    } else {
        let mut classes = match n {
            2 => vec![
                ("del", tr("report.kind_removed")),
                ("add", tr("report.kind_added")),
                ("chg", tr("report.kind_changed")),
            ],
            _ => vec![
                ("chg", tr("report.kind_changed")),
                ("conf", tr("report.kind_conflict")),
            ],
        };
        if ignored > 0 {
            classes.push(("ign", tr("report.ignored")));
        }
        w.legend(&classes);
        let doc = Doc {
            name: "",
            panes,
            result,
            opts,
            notes,
            read: None,
        };
        w.diffs(&doc, pdf);
    }
    w.sections(sections);
    w.missing_note();
    w.finish()
}

/// The PDF report of a folder compare, with the content of its HTML report: a summary, what the
/// report leaves out, the settings, the files listed with their status, sizes and dates, and
/// when `diffs` is given an index of the changed files and the differences of each, read from
/// `roots`, or why it shows none. `display` names the compared folders; `info` says how the
/// report was made and whether their paths are hidden.
#[allow(clippy::too_many_arguments)]
pub fn folder_pdf(
    items: &[&DirItem],
    roots: &[PathBuf],
    display: &[PathBuf],
    diffs: Option<&DiffOptions>,
    rules: &str,
    info: &FolderReportInfo,
    sections: &[Section],
    fonts: &Fonts,
    pdf: &PdfOptions,
) -> Result<Vec<u8>, String> {
    let n = display.len();
    let mut listed: Vec<&DirItem> = items
        .iter()
        .copied()
        .filter(|it| !it.is_dir || it.status == super::folder::CmpStatus::Unique)
        .collect();
    if diffs.is_some() {
        listed.sort_by_key(|it| status_class(it.status) == "identical");
    }
    let count = |st: &str| {
        listed
            .iter()
            .filter(|it| status_class(it.status) == st)
            .count()
    };
    let redact = Redact::new(info.hide_paths, roots, display);
    let title = tr("report.title");
    let mut w = Writer::new(fonts, pdf, title)?;

    // The part of each changed file is laid out first, so that the summary above it can count
    // what it shows; the summary's pages then go in front of it.
    w.diff_level = 1;
    let mut index: Vec<IndexRow> = Vec::new();
    let (mut shown_blocks, mut left_out, mut cut_blocks, mut cut_short) = (0, 0, 0, 0);
    let (mut summary_only, mut total_ignored) = (0, 0);
    // The changed files whose differences are not shown: the place of each in `index`, its
    // name, the color of its status, what is known about it and why it shows no differences.
    let mut summaries: Vec<(usize, String, Color, String, String)> = Vec::new();
    let mut reused_summaries = HashMap::new();
    for it in &listed {
        if !matches!(status_class(it.status), "different" | "unique" | "error") {
            continue;
        }
        let Some(dopts) = diffs else {
            summary_only += 1;
            continue;
        };
        let (found, reused) = super::html_report::file_diffs_with_statistics(
            it,
            roots,
            dopts,
            info.change_statistics
                && info.reuse_statistics
                && info.method == Some(super::folder::CompareMethod::FullContents),
        );
        let reads: Vec<ReadAs> = match &found {
            FileDiffs::Diffs(docs, _) => docs.iter().map(|d| ReadAs::of(d, dopts)).collect(),
            _ => Vec::new(),
        };
        let read = file_read(it, &found, &reads);
        let rel = it.rel_path();
        let mut meta = vec![redact.apply(&status_text(it, n))];
        if let Some(summary) = info
            .method
            .filter(|_| info.change_statistics)
            .and_then(|method| {
                super::folder_statistics::report_summary_with_reused(it, method, n, reused.as_ref())
            })
        {
            if reused.is_some() {
                reused_summaries.insert(it.rel_path(), summary.clone());
            }
            meta.push(summary);
        }
        if let Some(r) = &read {
            meta.push(format!("{}: {}", tr("report.read_as"), r.label()));
        }
        let differs = match &found {
            FileDiffs::Diffs(_, result) => !hunks_with(result, 0).is_empty(),
            _ => false,
        };
        if !differs {
            // No difference to draw: the file is a row of the table after the parts.
            summary_only += 1;
            if let FileDiffs::Diffs(_, result) = &found {
                let ignored = ignored_blocks(result);
                total_ignored += ignored;
                if ignored > 0 {
                    meta.push(trf("report.n_ignored", &[("n", ignored.to_string())]));
                }
            }
            let why = summary_reason(it, n, &found, true, &redact).unwrap_or_default();
            let mut blocks = vec![tr("report.summary_only").to_string()];
            if !why.is_empty() {
                blocks.push(why.clone());
            }
            let color = w.status_color(it);
            summaries.push((index.len(), rel, color, meta.join("   ·   "), why));
            index.push(IndexRow {
                item: it,
                at: (0, 0.0),
                blocks: blocks.join("\n"),
                read: read.map(|r| r.label()).unwrap_or_default(),
            });
            continue;
        }
        if w.y > w.top() {
            w.gap(8.0);
        }
        // The name stays on the page of the first lines of its first difference: it needs
        // its name, two lines about it, and what the bar of a difference asks for.
        w.need(HEAD_SIZE * 2.0 + SMALL_SIZE * 4.0 + TEXT_SIZE * 1.9 + 5.0 * CODE_LEAD + 8.0);
        let at = (w.page(), w.y);
        w.mark(rel.clone(), 0);
        let color = w.status_color(it);
        w.file_heading(&rel, color);
        let (mut shown, mut total, mut cut, mut short) = (0, 0, 0, 0);
        if let FileDiffs::Diffs(docs, result) = &found {
            let ignored = ignored_blocks(result);
            total_ignored += ignored;
            if ignored > 0 {
                meta.push(trf("report.n_ignored", &[("n", ignored.to_string())]));
            }
            w.para_in(12.0, SMALL_SIZE, Family::Sans, &meta.join("   ·   "), DIM);
            w.gap(4.0);
            if read.as_ref().is_some_and(ReadAs::extracted) {
                w.para_in(
                    12.0,
                    SMALL_SIZE,
                    Family::Sans,
                    tr("report.extracted_lines"),
                    DIM,
                );
                w.gap(4.0);
            }
            let refs: Vec<&[String]> = docs.iter().map(|d| d.lines.as_slice()).collect();
            let doc = Doc {
                name: &rel,
                panes: &refs,
                result,
                opts: dopts,
                notes: &[],
                read: Some((&reads, docs)),
            };
            (shown, total, cut, short) = if w.lines_left == 0 {
                let total = hunks_with(result, 0).len();
                let more = trf("report.more_diffs", &[("n", total.to_string())]);
                w.para_in(12.0, TEXT_SIZE, Family::Sans, &more, DIM);
                (0, total, 0, 0)
            } else {
                w.diffs(&doc, pdf)
            };
        }
        shown_blocks += shown;
        left_out += total - shown;
        cut_blocks += cut;
        cut_short += short;
        let mut blocks = vec![shown.to_string()];
        if shown < total {
            blocks.push(trf(
                "report.n_left_out",
                &[("n", (total - shown).to_string())],
            ));
        }
        if cut + short > 0 {
            blocks.push(tr("report.shortened").to_string());
        }
        index.push(IndexRow {
            item: it,
            at,
            blocks: blocks.join("\n"),
            read: read.map(|r| r.label()).unwrap_or_default(),
        });
    }
    if !summaries.is_empty() {
        let heading = format!("{} ({})", tr("report.summary_only"), summaries.len());
        w.part(&heading, true);
        let total = w.content_w() - 12.0;
        let widths = [total * 0.34, total * 0.33, total * 0.33];
        let header: Vec<String> = vec![
            tr("col.name").into(),
            tr("col.result").into(),
            tr("report.summary_only").into(),
        ];
        table_row(&mut w, &header, &widths, &[], None, None);
        for (k, name, color, about, why) in summaries {
            let cells = vec![name.clone(), about, why];
            let (page, y, _) = table_row(&mut w, &cells, &widths, &[], Some(color), Some(&header));
            index[k].at = (page, y);
            w.marks.push(Mark {
                title: name,
                page,
                y,
                level: 1,
            });
        }
    }
    w.gutters.clear();
    let body_pages = std::mem::take(&mut w.pages);
    let body_marks = std::mem::take(&mut w.marks);
    let body_y = w.y;
    w.diff_level = 0;
    w.new_page();

    w.heading(title);
    let names: Vec<String> = if info.hide_paths {
        (0..n).map(|s| side_name(s, n).to_string()).collect()
    } else {
        display.iter().map(|d| d.display().to_string()).collect()
    };
    let colors = ["identical", "different", "unique", "error", "other"].map(|c| w.class_color(c));
    let card = |label: &'static str, k: usize| {
        let class = ["identical", "different", "unique", "error", "other"][k];
        (label, count(class).to_string(), colors[k])
    };
    let mut cards = vec![
        (tr("report.files"), listed.len().to_string(), LINK),
        card(tr("report.identical"), 0),
        card(tr("report.files_different"), 1),
        card(tr("report.files_unique"), 2),
    ];
    if count("error") > 0 {
        cards.push(card(tr("report.errors"), 3));
    }
    if count("other") > 0 {
        cards.push(card(tr("report.not_compared"), 4));
    }
    if diffs.is_some() {
        let n = shown_blocks.to_string();
        cards.push((tr("report.blocks_exported"), n, LINK));
    }
    if left_out > 0 {
        let n = left_out.to_string();
        cards.push((tr("report.blocks_left_out"), n, colors[3]));
    }
    if total_ignored > 0 {
        let n = total_ignored.to_string();
        cards.push((tr("report.ignored"), n, w.palette.ign.2));
    }
    if let Some(method) = info.method.filter(|_| info.change_statistics) {
        let (changed, measured) =
            super::folder_statistics::report_counts(&listed, method, n, |it| {
                reused_summaries.contains_key(&it.rel_path())
            });
        if changed > 0 {
            cards.push((
                tr("report.stats_measured"),
                format!("{measured}/{changed}"),
                LINK,
            ));
        }
    }
    w.summary(&names, rules, &cards);
    if info.hide_paths {
        w.subject.clear();
        w.para(SMALL_SIZE, Family::Sans, tr("report.paths_hidden"), DIM);
        w.gap(6.0);
    }
    if shown_blocks > 0 {
        let mut classes = vec![
            ("del", tr("report.kind_removed")),
            ("add", tr("report.kind_added")),
            ("chg", tr("report.kind_changed")),
        ];
        if n == 3 {
            classes.push(("conf", tr("report.kind_conflict")));
        }
        if total_ignored > 0 {
            classes.push(("ign", tr("report.ignored")));
        }
        w.legend(&classes);
    }

    let mut omissions = Vec::new();
    if summary_only > 0 {
        omissions.push(if diffs.is_some() {
            trf("report.omit_summary", &[("n", summary_only.to_string())])
        } else {
            tr("report.why_scope").to_string()
        });
    }
    if left_out > 0 {
        omissions.push(trf(
            "report.omit_limit_pdf",
            &[
                ("n", left_out.to_string()),
                ("rows", fmt_size(Some(report_lines() as u64))),
            ],
        ));
    }
    if cut_blocks > 0 {
        omissions.push(trf(
            "report.omit_cut",
            &[
                ("n", cut_blocks.to_string()),
                ("rows", HUNK_MAX_ROWS.to_string()),
                ("chars", fmt_size(Some(LINE_CHARS as u64))),
            ],
        ));
    }
    // Drawing stops at the limit, so only the difference it reached is cut short.
    if cut_short > 0 {
        omissions.push(trf(
            "report.omit_cut_short_pdf",
            &[("rows", fmt_size(Some(report_lines() as u64)))],
        ));
    }
    if !omissions.is_empty() {
        w.list(tr("report.omissions"), &omissions);
    }
    let context = match pdf.context {
        Some(c) => c.to_string(),
        None => tr("report.whole_file").to_string(),
    };
    let mut limits = trf(
        "report.pdf_limits",
        &[
            ("rows", fmt_size(Some(report_lines() as u64))),
            ("size", format!("{} MiB", MAX_BYTES >> 20)),
            ("lines", fmt_size(Some(MAX_LINES as u64))),
        ],
    );
    if pdf.context.is_some() {
        let cut = trf(
            "report.cut_note",
            &[
                ("rows", HUNK_MAX_ROWS.to_string()),
                ("chars", fmt_size(Some(LINE_CHARS as u64))),
            ],
        );
        limits = format!("{limits} {cut}");
    }
    w.settings(&settings_rows(diffs, info, &redact, context, limits));

    // Links to the parts laid out above, once the pages in front of them are known.
    let mut to_body = Vec::new();
    if !index.is_empty() {
        let heading = format!("{} ({})", tr("report.file_diffs"), index.len());
        w.part(&heading, true);
        to_body = index_table(&mut w, &index, &redact);
        w.gap(6.0);
    }
    let heading = format!("{} ({})", tr("report.files"), listed.len());
    w.part(&heading, true);
    file_table(&mut w, &listed, n, &redact, info, &reused_summaries);

    if !index.is_empty() {
        let front = w.pages.len();
        w.pages.extend(body_pages);
        w.marks.extend(body_marks.into_iter().map(|mut m| {
            m.page += front;
            m
        }));
        w.links
            .extend(to_body.into_iter().map(|(page, rect, (to, y))| Link {
                page,
                rect,
                to: (to + front, y),
            }));
        w.y = body_y;
    }
    w.sections(sections);
    w.missing_note();
    w.finish()
}

/// A changed file in the index of a folder report: where its part starts, its differences
/// drawn or why it has none, and how it was read.
struct IndexRow<'a> {
    item: &'a DirItem,
    at: (usize, f32),
    blocks: String,
    read: String,
}

/// The index of the changed files of a folder report. Returns the area of each row with the
/// place its link goes to in the pages of the files' parts.
fn index_table(
    w: &mut Writer,
    index: &[IndexRow],
    redact: &Redact,
) -> Vec<(usize, Rect, (usize, f32))> {
    let total = w.content_w() - 12.0;
    let widths = [total * 0.30, total * 0.22, total * 0.30, total * 0.18];
    let header: Vec<String> = vec![
        tr("col.name").into(),
        tr("col.folder").into(),
        tr("report.blocks_exported").into(),
        tr("report.read_as").into(),
    ];
    table_row(w, &header, &widths, &[], None, None);
    let mut links = Vec::new();
    for row in index {
        let it = row.item;
        let cells = vec![
            it.name.clone(),
            it.rel_dir.clone(),
            redact.apply(&row.blocks),
            row.read.clone(),
        ];
        let color = w.status_color(it);
        let (page, y, h) = table_row(w, &cells, &widths, &[], Some(color), Some(&header));
        if let Some(rect) = Rect::from_xywh(w.left(), y, w.content_w(), h) {
            links.push((page, rect, row.at));
        }
    }
    links
}

/// The table of the files of a folder report: for each side the size of the file, the sizes
/// under one another with their ends in line, and when it was changed.
fn file_table(
    w: &mut Writer,
    listed: &[&DirItem],
    n: usize,
    redact: &Redact,
    info: &FolderReportInfo,
    reused_summaries: &HashMap<String, String>,
) {
    let total = w.content_w() - 12.0;
    let side_w = total * 0.44 / n as f32;
    let size_w = (side_w * 0.34).max(44.0).min(side_w * 0.5);
    let mut widths = vec![total * 0.24, total * 0.16, total * 0.16];
    let mut header: Vec<String> = vec![
        tr("col.name").into(),
        tr("col.folder").into(),
        tr("col.result").into(),
    ];
    let mut right = Vec::new();
    for s in 0..n {
        right.push(header.len());
        header.push(side_name(s, n).to_string());
        header.push(tr("col.modified").into());
        widths.extend([size_w, side_w - size_w]);
    }
    table_row(w, &header, &widths, &right, None, None);
    for it in listed {
        let mut cells = vec![
            it.name.clone(),
            it.rel_dir.clone(),
            redact.apply(&status_text(it, n)),
        ];
        if let Some(summary) = info
            .method
            .filter(|_| info.change_statistics)
            .and_then(|method| super::folder_statistics::report_summary(it, method, n))
            .or_else(|| reused_summaries.get(&it.rel_path()).cloned())
        {
            cells[2].push_str(&format!("\n{summary}"));
        }
        for s in 0..n {
            cells.push(match it.size[s] {
                Some(_) => fmt_size(it.size[s]),
                None => "—".to_owned(),
            });
            cells.push(match it.is_dir {
                true => String::new(),
                false => fmt_time(it.mtime[s]),
            });
        }
        let color = w.status_color(it);
        table_row(w, &cells, &widths, &right, Some(color), Some(&header));
    }
    if listed.is_empty() {
        w.para(TEXT_SIZE, Family::Sans, tr("report.no_match"), DIM);
    }
}

/// One row of a table, each cell wrapped to its column and cut with `…` where it would not
/// fit on a page; the cells of the columns in `right` end at the right edge of their column.
/// `header` is the table's header row, drawn again first when this row starts a new page;
/// `None` for the header row itself. Returns the page, top and height of the row.
fn table_row(
    w: &mut Writer,
    cells: &[String],
    widths: &[f32],
    right: &[usize],
    color: Option<Color>,
    header: Option<&[String]>,
) -> (usize, f32, f32) {
    let max_lines = (((w.bottom() - w.top()) / CODE_LEAD) as usize)
        .saturating_sub(4)
        .max(1);
    let wrapped: Vec<Vec<String>> = cells
        .iter()
        .zip(widths)
        .map(|(c, &cw)| {
            let mut lines = w.wrap(Family::Sans, SMALL_SIZE, c, cw - 8.0);
            if lines.len() > max_lines {
                lines.truncate(max_lines);
                lines[max_lines - 1].push('…');
            }
            lines
        })
        .collect();
    let lines = wrapped.iter().map(Vec::len).max().unwrap_or(1);
    let h = lines as f32 * CODE_LEAD + 5.0;
    let page = w.page();
    w.need(h);
    if let (true, Some(head)) = (w.page() != page, header) {
        table_row(w, head, widths, right, None, None);
    }
    let (x0, y) = (w.left(), w.y);
    // The header row is a band; the rows under it are parted by lines.
    let head = header.is_none();
    if head {
        w.fill(x0, y, w.content_w(), h, BAND);
    }
    if let Some(c) = color {
        w.dot(x0 + 5.0, y + 2.5 + CODE_LEAD * 0.5, 2.2, c);
    }
    let mut x = x0 + 12.0;
    for (col, (lines, cw)) in wrapped.iter().zip(widths).enumerate() {
        for (k, l) in lines.iter().enumerate() {
            let base = y + 2.5 + CODE_LEAD * (k as f32 + 0.78);
            let at = match right.contains(&col) {
                true => x + cw - 8.0 - w.faces.width(Family::Sans, SMALL_SIZE, l),
                false => x,
            };
            if head {
                w.bold(at, base, SMALL_SIZE, l, DIM);
            } else {
                w.text(at, base, SMALL_SIZE, Family::Sans, l, BLACK);
            }
        }
        x += cw;
    }
    w.y += h;
    if !head {
        w.op(Op::Line(x0, w.y, w.right(), w.y, 0.4, RULE));
    }
    (w.page(), y, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_palette_uses_the_light_colors_of_accessible_themes() {
        for text in [
            include_str!("../../assets/themes/colorblind-blue-orange.json"),
            include_str!("../../assets/themes/colorblind-teal-rose.json"),
        ] {
            let imported = crate::ui::theme_file::import(text).unwrap();
            let theme = imported.light.as_ref().unwrap();
            let colors = crate::ui::theme::custom_colors(false, theme);
            let palette = Palette::new(Some(theme));
            assert_eq!(
                palette.add.0,
                (
                    colors.added_line.r(),
                    colors.added_line.g(),
                    colors.added_line.b()
                )
            );
            assert_eq!(
                palette.del.0,
                (
                    colors.removed_line.r(),
                    colors.removed_line.g(),
                    colors.removed_line.b()
                )
            );
        }
    }

    #[test]
    fn pdf_statuses_follow_the_theme_and_stay_default_without_one() {
        // A theme that changes only the surface keeps the program's green for identical files.
        let mut theme = crate::ui::theme_file::CustomTheme::default();
        theme.ui.insert("background".into(), "#FAFAFA".into());
        let green = crate::ui::theme::custom_colors(false, &theme).ui.success;
        assert_eq!(
            Palette::new(Some(&theme)).status[0],
            (green.r(), green.g(), green.b())
        );
        assert_eq!(Palette::new(None).status, DEFAULT_STATUS);
        // A theme's own success and danger colors mark identical and error files.
        theme.ui.insert("success".into(), "#0072B2".into());
        theme.ui.insert("danger".into(), "#D55E00".into());
        let status = Palette::new(Some(&theme)).status;
        assert_eq!(status[0], (0x00, 0x72, 0xb2));
        assert_eq!(status[3], (0xd5, 0x5e, 0x00));
        // Each is readable as a dot and a count on the white page.
        for c in status {
            let ratio = crate::ui::theme::contrast_ratio(
                egui::Color32::WHITE,
                egui::Color32::from_rgb(c.0, c.1, c.2),
            );
            assert!(ratio >= 3.0, "{c:?}: {ratio:.2}:1");
        }
    }

    #[test]
    fn pdf_theme_backgrounds_remain_readable_and_statuses_distinct() {
        let mut theme = crate::ui::theme_file::CustomTheme::default();
        for key in [
            "added_line",
            "removed_line",
            "changed_line",
            "changed_text",
            "added_text",
            "removed_text",
            "conflict_line",
            "conflict_line_current",
            "ignored_line",
        ] {
            theme.diff.insert(key.into(), "#000000".into());
        }
        let palette = Palette::new(Some(&theme));
        let text = egui::Color32::from_rgb(BLACK.0, BLACK.1, BLACK.2);
        for (bg, mark, _) in [
            palette.add,
            palette.del,
            palette.chg,
            palette.conf,
            palette.ign,
        ] {
            for color in [bg, mark] {
                assert!(
                    crate::ui::theme::contrast_ratio(
                        text,
                        egui::Color32::from_rgb(color.0, color.1, color.2)
                    ) >= 4.5
                );
            }
        }
        for palette in [palette, Palette::new(None)] {
            for (i, color) in palette.status.iter().enumerate() {
                assert!(!palette.status[i + 1..].contains(color));
            }
        }
    }
    use crate::core::diff::compute;

    fn v(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|s| s.to_string()).collect()
    }

    fn fonts() -> Fonts {
        crate::ui::fonts::document_fonts("en")
    }

    /// The text of a PDF as the program's own reader finds it.
    fn read(pdf: &[u8]) -> String {
        assert!(pdf.starts_with(b"%PDF-"));
        crate::core::extract::pdf::text_as_drawn(pdf).expect("the report reads back")
    }

    fn report(a: &[String], b: &[String], pdf: &PdfOptions) -> Vec<u8> {
        let panes: Vec<&[String]> = vec![a, b];
        let opts = DiffOptions::default();
        let result = compute(&panes, &opts);
        let titles = v(&["left.txt", "right.txt"]);
        text_pdf(&titles, &panes, &result, &opts, &[], "", &[], &fonts(), pdf).unwrap()
    }

    #[test]
    fn a_text_report_reads_back_with_its_lines_and_page_numbers() {
        let a = v(&["alpha", "beta one", "gamma"]);
        let b = v(&["alpha", "beta two", "gamma", "delta"]);
        let text = read(&report(&a, &b, &PdfOptions::default()));
        for want in ["left.txt", "right.txt", "beta", "one", "two", "delta"] {
            assert!(text.contains(want), "{want} missing in {text}");
        }
        assert!(text.contains(tr("report.text_title")));
        let page = trf("report.page_n", &[("i", "1".into()), ("n", "1".into())]);
        let first_word = page.split_whitespace().next().unwrap().to_owned();
        assert!(text.contains(&first_word), "{page}: {text}");
    }

    #[test]
    fn every_page_carries_the_icon_and_a_link_home() {
        let a: Vec<String> = (0..400).map(|i| format!("line {i}")).collect();
        let b: Vec<String> = (0..400).map(|i| format!("row {i}")).collect();
        let pdf = report(&a, &b, &PdfOptions::default());
        let raw = String::from_utf8_lossy(&pdf);
        let pages = raw.matches("/Type/Page/").count();
        assert!(pages > 1, "a long report spans pages: {pages}");
        // One colour image plus its alpha mask, shared by every page.
        assert_eq!(raw.matches("/Subtype/Image").count(), 2);
        let link = format!("/S/URI/URI({HOME_URL})");
        assert_eq!(raw.matches(&link).count(), pages, "each page links home");
        assert_eq!(HOME_URL, "https://github.com/kuopinghsu/OxideMerge");
    }

    #[test]
    fn chinese_japanese_and_korean_text_is_embedded_when_a_font_has_it() {
        let f = fonts();
        let has = |c: char| {
            f.mono.iter().any(|ff| {
                ttf_parser::Face::parse((*ff.data).as_ref(), ff.index)
                    .is_ok_and(|face| face.glyph_index(c).is_some())
            })
        };
        let a = v(&["// 註解", "x"]);
        let b = v(&["// 註解：中文測試", "y テスト 한국어"]);
        let text = read(&report(&a, &b, &PdfOptions::default()));
        for (c, word) in [('測', "中文測試"), ('テ', "テスト"), ('한', "한국어")] {
            if has(c) {
                assert!(text.contains(word), "{word} missing in {text}");
            }
        }
    }

    #[test]
    fn the_whole_file_shows_lines_far_from_any_difference() {
        let a: Vec<String> = (0..40).map(|i| format!("line {i}")).collect();
        let mut b = a.clone();
        b[39] = "changed".into();
        let near = read(&report(&a, &b, &PdfOptions::default()));
        assert!(!near.contains("line 5"), "{near}");
        let whole = PdfOptions {
            context: None,
            ..Default::default()
        };
        let all = read(&report(&a, &b, &whole));
        assert!(all.contains("line 5") && all.contains("changed"), "{all}");
    }

    #[test]
    fn a_unified_portrait_letter_report_has_both_sides_of_a_change() {
        let opts = PdfOptions {
            page: PageSize::Letter,
            portrait: true,
            layout: Layout::Unified,
            ..Default::default()
        };
        let pdf = report(&v(&["a", "old"]), &v(&["a", "new"]), &opts);
        let text = read(&pdf);
        assert!(text.contains("old") && text.contains("new"), "{text}");
        let raw = String::from_utf8_lossy(&pdf);
        assert!(raw.contains("612") && raw.contains("792"), "a Letter page");
    }

    #[test]
    fn a_folder_report_lists_the_files_and_shows_their_differences_and_sections() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::{FolderOptions, Progress, Scanner};
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(a.path().join("changed.txt"), "one\ntwo\n").unwrap();
        std::fs::write(b.path().join("changed.txt"), "one\nzwei\n").unwrap();
        std::fs::write(a.path().join("same.txt"), "same\n").unwrap();
        std::fs::write(b.path().join("same.txt"), "same\n").unwrap();
        std::fs::write(b.path().join("fresh.txt"), "new file\n").unwrap();
        let roots = vec![a.path().to_path_buf(), b.path().to_path_buf()];
        let opts = DiffOptions::default();
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &FolderOptions::default(),
            dopts: &opts,
            progress: &Progress::default(),
        }
        .run();
        let refs: Vec<&DirItem> = items.iter().collect();
        let sections = [Section {
            title: "Notes".into(),
            lines: v(&["changed.txt: checked"]),
            mono: false,
        }];
        let list = folder_pdf(
            &refs,
            &roots,
            &roots,
            None,
            "",
            &FolderReportInfo::default(),
            &[],
            &fonts(),
            &Default::default(),
        );
        let listed = read(&list.unwrap());
        assert!(listed.contains("changed.txt") && listed.contains("fresh.txt"));
        assert!(!listed.contains("zwei"), "no differences without asking");
        let full = folder_pdf(
            &refs,
            &roots,
            &roots,
            Some(&opts),
            "",
            &FolderReportInfo::default(),
            &sections,
            &fonts(),
            &Default::default(),
        );
        let text = read(&full.unwrap());
        for want in ["zwei", "new file", "checked", "same.txt"] {
            assert!(text.contains(want), "{want} missing in {text}");
        }
    }

    #[test]
    fn folder_statistics_pdf_reuses_full_report_alignment_but_not_summary() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::{CompareMethod, FolderOptions, Progress, Scanner};
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("left"), dir.path().join("right")];
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        std::fs::write(roots[0].join("a.txt"), "same\nold\n").unwrap();
        std::fs::write(roots[1].join("a.txt"), "same\nnew\n").unwrap();
        let opts = DiffOptions::default();
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &FolderOptions::default(),
            dopts: &opts,
            progress: &Progress::default(),
        }
        .run();
        let refs: Vec<_> = items.iter().collect();
        assert!(refs[0].change_stats.is_none());
        let info = FolderReportInfo {
            method: Some(CompareMethod::FullContents),
            change_statistics: true,
            reuse_statistics: true,
            ..Default::default()
        };
        let pdf = |diffs| {
            folder_pdf(
                &refs,
                &roots,
                &roots,
                diffs,
                "",
                &info,
                &[],
                &fonts(),
                &Default::default(),
            )
            .unwrap()
        };
        assert!(!read(&pdf(None)).contains("50% (1/2"));
        assert!(read(&pdf(Some(&opts))).contains("50% (1/2"));
    }

    #[test]
    fn a_folder_report_has_the_summary_index_settings_and_omissions_of_the_html_report() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::{CompareMethod, FolderOptions, Progress, Scanner};
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(a.path().join("prices.csv"), "item,price\napple,1\n").unwrap();
        std::fs::write(b.path().join("prices.csv"), "item,price\napple,2\n").unwrap();
        std::fs::write(a.path().join("blob.bin"), [0u8, 1, 2, 3, 0, 9]).unwrap();
        std::fs::write(b.path().join("blob.bin"), [0u8, 1, 2, 4, 0, 9]).unwrap();
        let many =
            |c: &str| -> String { (0..60).map(|i| format!("{c}{i}\n\n\n\n\n\n\n\n")).collect() };
        std::fs::write(a.path().join("rows.txt"), many("a")).unwrap();
        std::fs::write(b.path().join("rows.txt"), many("b")).unwrap();
        let roots = vec![a.path().to_path_buf(), b.path().to_path_buf()];
        let opts = DiffOptions::default();
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &FolderOptions::default(),
            dopts: &opts,
            progress: &Progress::default(),
        }
        .run();
        let refs: Vec<&DirItem> = items.iter().filter(|i| !i.is_dir).collect();
        let info = FolderReportInfo {
            change_statistics: false,
            reuse_statistics: false,
            method: Some(CompareMethod::FullContents),
            filter: "*.csv;*.bin;*.txt".into(),
            scope: None,
            hide_paths: true,
            detail: Default::default(),
        };
        LINES.with(|l| l.set(Some(40)));
        let pdf = folder_pdf(
            &refs,
            &roots,
            &roots,
            Some(&opts),
            "",
            &info,
            &[],
            &fonts(),
            &Default::default(),
        )
        .unwrap();
        LINES.with(|l| l.set(None));
        let text = read(&pdf);
        let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
        for want in [
            tr("report.files_different"),
            tr("report.blocks_exported"),
            tr("report.blocks_left_out"),
            tr("report.omissions"),
            tr("report.settings"),
            tr("report.set_filter"),
            tr("report.file_diffs"),
            tr("report.summary_only"),
            tr("report.read_as"),
            tr("report.paths_hidden"),
            "apple · price · 1 → 2",
        ] {
            let want = want.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(flat.contains(&want), "{want} missing in {flat}");
        }
        for root in &roots {
            let path = root.display().to_string();
            assert!(!text.contains(&path), "{path} shows in {text}");
        }
        assert!(
            String::from_utf8_lossy(&pdf).contains("/Lang"),
            "no language"
        );
        assert!(
            String::from_utf8_lossy(&pdf).contains("/Dest"),
            "the index links to the files"
        );
    }

    #[test]
    fn a_whole_file_folder_report_says_blocks_are_cut_at_the_report_limit() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::{FolderOptions, Progress, Scanner};
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let file = |c: &str| -> String {
            (0..100)
                .map(|i| match i {
                    50 => format!("{c}\n"),
                    _ => format!("row {i}\n"),
                })
                .collect()
        };
        std::fs::write(a.path().join("rows.txt"), file("left")).unwrap();
        std::fs::write(b.path().join("rows.txt"), file("right")).unwrap();
        let roots = vec![a.path().to_path_buf(), b.path().to_path_buf()];
        let opts = DiffOptions::default();
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &FolderOptions::default(),
            dopts: &opts,
            progress: &Progress::default(),
        }
        .run();
        let refs: Vec<&DirItem> = items.iter().filter(|i| !i.is_dir).collect();
        LINES.with(|l| l.set(Some(20)));
        let pdf = folder_pdf(
            &refs,
            &roots,
            &roots,
            Some(&opts),
            "",
            &FolderReportInfo::default(),
            &[],
            &fonts(),
            &PdfOptions {
                context: None,
                ..Default::default()
            },
        )
        .unwrap();
        LINES.with(|l| l.set(None));
        let flat = read(&pdf).split_whitespace().collect::<Vec<_>>().join(" ");
        let short = trf("report.omit_cut_short_pdf", &[("rows", "20".into())]);
        let short = short.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(flat.contains(&short), "{short} missing in {flat}");
        let block = trf(
            "report.omit_cut",
            &[
                ("n", "1".into()),
                ("rows", HUNK_MAX_ROWS.to_string()),
                ("chars", fmt_size(Some(LINE_CHARS as u64))),
            ],
        );
        let block = block.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(!flat.contains(&block), "{block} shows in {flat}");
    }

    #[test]
    fn a_ten_thousand_line_compare_stays_within_budget() {
        let a: Vec<String> = (0..10_000)
            .map(|i| format!("row {i} of the file"))
            .collect();
        let b: Vec<String> = a
            .iter()
            .enumerate()
            .map(|(i, l)| {
                if i % 10 == 0 {
                    format!("{l} changed")
                } else {
                    l.clone()
                }
            })
            .collect();
        let start = std::time::Instant::now();
        let pdf = report(&a, &b, &PdfOptions::default());
        let took = start.elapsed();
        assert!(took.as_secs() < 30, "took {took:?}");
        assert!(pdf.len() < 40 << 20, "{} bytes", pdf.len());
        assert!(read(&pdf).contains("row 9990 of the file changed"));
    }

    fn pages(pdf: &[u8]) -> usize {
        String::from_utf8_lossy(pdf).matches("/Type/Page/").count()
    }

    #[test]
    fn a_whole_file_or_wide_context_report_is_cut_but_still_shows_the_change() {
        LINES.with(|l| l.set(Some(300)));
        let a: Vec<String> = (0..6000).map(|i| format!("line {i}")).collect();
        let mut b = a.clone();
        b[5000] = "the change".into();
        for context in [None, Some(500)] {
            let opts = PdfOptions {
                context,
                ..Default::default()
            };
            let pdf = report(&a, &b, &opts);
            let text = read(&pdf);
            assert!(text.contains("the change"), "{context:?}");
            assert!(text.contains("line 4999") && !text.contains("line 4500"));
            assert!(pages(&pdf) <= 10, "{context:?}: {} pages", pages(&pdf));
            let skipped = trf("report.more_lines", &[("n", "".into())]);
            let word = skipped.split_whitespace().nth(1).unwrap().to_owned();
            assert!(text.contains(&word), "the rows left out are noted: {text}");
        }
        LINES.with(|l| l.set(None));
    }

    #[test]
    fn wrapped_lines_count_against_the_lines_a_report_draws() {
        LINES.with(|l| l.set(Some(200)));
        let a: Vec<String> = (0..300)
            .map(|i| format!("{i} {}", "x ".repeat(900)))
            .collect();
        let b: Vec<String> = (0..300)
            .map(|i| format!("{i} {}", "y ".repeat(900)))
            .collect();
        let pdf = report(&a, &b, &PdfOptions::default());
        assert!(pages(&pdf) <= 8, "{} pages", pages(&pdf));
        LINES.with(|l| l.set(None));
    }

    #[test]
    fn characters_no_font_has_are_noted_and_code_is_not_made_into_ligatures() {
        let built_in = egui::FontDefinitions::default();
        let hack = built_in.font_data.get("Hack").unwrap();
        let only_hack = Fonts {
            mono: vec![FontFile {
                data: hack.font.clone(),
                index: hack.index,
            }],
            sans: vec![FontFile {
                data: hack.font.clone(),
                index: hack.index,
            }],
        };
        let panes: Vec<Vec<String>> = vec![v(&["a != b -> c", "x"]), v(&["a != b -> c", "測"])];
        let refs: Vec<&[String]> = panes.iter().map(Vec::as_slice).collect();
        let opts = DiffOptions::default();
        let result = compute(&refs, &opts);
        let titles = v(&["l", "r"]);
        let pdf = text_pdf(
            &titles,
            &refs,
            &result,
            &opts,
            &[],
            "",
            &[],
            &only_hack,
            &PdfOptions {
                context: None,
                ..Default::default()
            },
        )
        .unwrap();
        let text = read(&pdf);
        assert!(text.contains("U+6E2C"), "{text}");
        assert!(text.contains("!=") && text.contains("->"), "{text}");
    }

    #[test]
    fn right_to_left_text_is_drawn_in_reading_order_with_numbers_and_brackets() {
        let shown = |s: &str| -> String {
            let chars: Vec<char> = s.chars().collect();
            visual_order(&chars)
                .into_iter()
                .map(|(k, m)| if m { mirror(chars[k]) } else { chars[k] })
                .collect()
        };
        assert_eq!(shown("abc שלום 123 def"), "abc 123 םולש def");
        assert_eq!(shown("x = \"אב 1,000.5\";"), "x = \"1,000.5 בא\";");
        assert_eq!(shown("(שלום)"), "(םולש)");
        assert_eq!(shown("א(ב)ג"), "ג(ב)א");
        assert_eq!(shown("\"שלום (1)\";"), "\"(1) םולש\";");
        assert_eq!(shown("א () b"), "א () b");
        assert_eq!(shown("plain (text) 12"), "plain (text) 12");
        // Dates, phone numbers, percentages and prices stay whole after Hebrew...
        assert_eq!(shown("תאריך 2024-01-15"), "2024-01-15 ךיראת");
        assert_eq!(shown("טל 050-1234567"), "050-1234567 לט");
        assert_eq!(shown("הנחה 50%"), "50% החנה");
        assert_eq!(shown("מחיר $5"), "$5 ריחמ");
        // ...but after Arabic letters, digits are Arabic numbers the signs keep apart.
        assert_eq!(shown("تاريخ 2024-01-15"), "15-01-2024 خيرات");
        assert_eq!(shown("ع ٣٫١٤"), "٣٫١٤ ع");
        // A bracket pair holding English reads left to right, around reversed Hebrew.
        assert_eq!(shown("שלום (עולם foo)"), "םולש (םלוע foo)");
        assert_eq!(shown("א [ב (ג) ד] e"), "[ד (ג) ב] א e");
        // A pair holding only Hebrew, after English or nothing, reads left to right.
        assert_eq!(shown("(ב) ג"), "(ב) ג");
        assert_eq!(shown("x (אב) יד"), "x (בא) די");
        assert_eq!(shown("א (1)"), "(1) א");
        // Arabic-Indic digits are Arabic numbers wherever they stand: two after English read
        // right to left, and `%` keeps apart from them.
        assert_eq!(shown("a ١٢ ٣٤"), "a ٣٤ ١٢");
        assert_eq!(shown("ב 12%"), "12% ב");
        assert_eq!(shown("ב ١٢%"), "١٢ ב%");
        // A number after English reads left to right, even after an Arabic number.
        assert_eq!(
            shown("\"ar\": [\"٠\", 0, \"صفر\"]"),
            "\"ar\": [\"٠\", 0, \"رفص\"]"
        );
        assert_eq!(shown("a ١٢ 34"), "a ١٢ 34");
        // As drawn, too, on a line with no right-to-left letter.
        let drawn_fonts = fonts();
        let faces = Faces::new(&drawn_fonts).unwrap();
        let drawn = |s: &str| -> String {
            let chars: Vec<char> = s.chars().collect();
            faces
                .shown(Family::Mono, &chars)
                .into_iter()
                .map(|(_, c)| c)
                .collect()
        };
        assert_eq!(drawn("a ١٢ ٣٤"), "a ٣٤ ١٢");
        assert_eq!(drawn("x \u{FFFF} y"), "x \u{FFFF} y");
        // A name cut to fit keeps a lam with its alef, so it is no wider than it was cut to.
        let writer = Writer::new(&drawn_fonts, &PdfOptions::default(), "").unwrap();
        let name = "سلام سلام سلام.txt";
        for room in (10..120).step_by(3) {
            let room = room as f32;
            let cut = writer.fit(Family::Sans, 9.0, name, room);
            assert!(
                writer.faces.width(Family::Sans, 9.0, &cut) <= room + 0.01,
                "{cut}"
            );
        }

        let forms = |s: &str| -> Vec<Option<char>> {
            arabic_forms(&s.chars().collect::<Vec<_>>(), |_| true)
        };
        let joined = |s: &str| -> Vec<char> { forms(s).into_iter().flatten().collect() };
        // Persian letters join, and so does a letter before a zero width joiner.
        assert_eq!(joined("یک"), ['\u{FBFE}', '\u{FB8F}']);
        assert_eq!(joined("ب\u{200D}")[0], '\u{FE91}');
        // Quranic signs that are not marks don't let the letters around them join.
        assert_eq!(joined("ب\u{06DE}ب")[0], '\u{FE8F}');

        assert_eq!(
            forms("سلام"),
            [Some('\u{FEB3}'), Some('\u{FEFC}'), None, Some('\u{FEE1}')],
            "initial, lam-alef final, isolated"
        );
        assert_eq!(
            forms("لا لأ"),
            [Some('\u{FEFB}'), None, Some(' '), Some('\u{FEF7}'), None]
        );
        // A mark between lam and alef is drawn after their ligature.
        assert_eq!(forms("لَا"), [Some('\u{FEFB}'), Some('\u{064E}'), None]);
        assert_eq!(ligature_span(&forms("لَا x"), 0), 0..3);
        assert_eq!(ligature_span(&forms("لَا x"), 1), 1..2);
        assert_eq!(joined("سل"), ['\u{FEB3}', '\u{FEDE}'], "initial and final");
        let salam: Vec<char> = "سلام".chars().collect();
        assert_eq!(
            arabic_forms(&salam, |_| false),
            salam.iter().copied().map(Some).collect::<Vec<_>>(),
            "kept without the forms"
        );
        assert_eq!(
            joined("بَب")[..2],
            ['\u{FE91}', '\u{064E}'],
            "a mark is passed over"
        );

        let panes: Vec<Vec<String>> =
            vec![v(&["שלום עולם (1)", "سلام"]), v(&["שלום עולם (2)", "سلام x"])];
        let refs: Vec<&[String]> = panes.iter().map(Vec::as_slice).collect();
        let opts = DiffOptions::default();
        let result = compute(&refs, &opts);
        let titles = v(&["ימין", "שמאל"]);
        let pdf = text_pdf(
            &titles,
            &refs,
            &result,
            &opts,
            &[],
            "",
            &[],
            &fonts(),
            &PdfOptions::default(),
        )
        .unwrap();
        assert!(pdf.starts_with(b"%PDF"));
    }

    #[test]
    fn the_file_table_header_is_repeated_on_each_page() {
        use crate::core::folder::CmpStatus;
        let items: Vec<DirItem> = (0..400)
            .map(|i| DirItem {
                rel_dir: String::new(),
                name: format!("file{i}.txt"),
                is_dir: false,
                exists: [true, true, false],
                size: [Some(1), Some(2), None],
                mtime: [None; 3],
                ctime: [None; 3],
                status: CmpStatus::Different,
                diff_side: None,
                binary: false,
                error: None,
                depth: 0,
                parent: None,
                children: Vec::new(),
                byte_sha256: [None, None, None],
                change_stats: None,
            })
            .collect();
        let refs: Vec<&DirItem> = items.iter().collect();
        let roots = vec![PathBuf::from("a"), PathBuf::from("b")];
        let pdf = folder_pdf(
            &refs,
            &roots,
            &roots,
            None,
            "",
            &FolderReportInfo::default(),
            &[],
            &fonts(),
            &Default::default(),
        )
        .unwrap();
        let text = read(&pdf);
        let header = tr("col.result");
        assert!(pages(&pdf) > 2);
        assert!(text.matches(header).count() >= pages(&pdf) - 1, "{text}");
    }

    #[test]
    fn a_three_way_report_has_every_side() {
        let base = v(&["one", "two", "three"]);
        let ours = v(&["one", "deux", "three"]);
        let theirs = v(&["one", "zwei", "three"]);
        let panes: Vec<&[String]> = vec![&base, &ours, &theirs];
        let opts = DiffOptions::default();
        let result = compute(&panes, &opts);
        let titles = v(&["base.txt", "ours.txt", "theirs.txt"]);
        let pdf = text_pdf(
            &titles,
            &panes,
            &result,
            &opts,
            &[],
            "",
            &[],
            &fonts(),
            &Default::default(),
        )
        .unwrap();
        let text = read(&pdf);
        for want in ["base.txt", "theirs.txt", "deux", "zwei"] {
            assert!(text.contains(want), "{want} missing in {text}");
        }
    }

    /// The texts drawn on a page of `w`, with where each starts.
    fn texts<'w>(w: &'w Writer, page: usize) -> Vec<(&'w str, f32, f32)> {
        w.pages[page]
            .iter()
            .filter_map(|op| match op {
                Op::Text { text, x, y, .. } => Some((text.as_str(), *x, *y)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_heading_at_the_foot_of_a_page_moves_on_with_its_bookmark() {
        let f = fonts();
        let mut w = Writer::new(&f, &PdfOptions::default(), "").unwrap();
        w.y = w.bottom() - 40.0;
        w.part("Review notes", true);
        assert_eq!(w.page(), 1, "no room for the heading and what follows it");
        assert_eq!(w.marks[0].page, 1, "the bookmark is where the heading is");
        assert!(texts(&w, 1).iter().any(|t| t.0 == "Review notes"));
        assert!(texts(&w, 0).is_empty());
    }

    #[test]
    fn the_counts_stand_beside_the_sides_only_where_both_fit() {
        let f = fonts();
        let cards: Vec<(&str, String, Color)> =
            (0..9).map(|i| ("count", i.to_string(), LINK)).collect();
        let names = v(&["left.txt", "right.txt"]);
        let place = |w: &Writer, text: &str| {
            let found = texts(w, 0).into_iter().find(|t| t.0 == text);
            found.map(|t| (t.1, t.2)).expect("drawn")
        };
        // Landscape, four counts: one row, to the right of the sides and level with them.
        let mut wide = Writer::new(&f, &PdfOptions::default(), "").unwrap();
        wide.summary(&names, "", &cards[..4]);
        let (side, first, last) = (
            place(&wide, "left.txt"),
            place(&wide, "0"),
            place(&wide, "3"),
        );
        assert!(
            first.0 > side.0 && first.1 == last.1,
            "{side:?} {first:?} {last:?}"
        );
        assert!((first.1 - side.1).abs() < 20.0, "level with the sides");
        assert!(last.0 < wide.right());
        assert_eq!(wide.inset, (0.0, 0.0));
        // Portrait, nine counts: under the sides, on more than one row, within the margins.
        let portrait = PdfOptions {
            portrait: true,
            ..Default::default()
        };
        let mut narrow = Writer::new(&f, &portrait, "").unwrap();
        narrow.summary(&names, "", &cards);
        let (side, first, last) = (
            place(&narrow, "left.txt"),
            place(&narrow, "0"),
            place(&narrow, "8"),
        );
        assert!(first.1 > side.1 + 20.0, "under the sides");
        assert!(last.1 > first.1, "the counts wrap");
        for op in &narrow.pages[0] {
            if let Op::Round(rect, ..) = op {
                assert!(rect.right() <= narrow.right() + 0.01, "{rect:?}");
            }
        }
    }

    #[test]
    fn unchanged_lines_under_one_another_share_one_line_number_background() {
        let a: Vec<String> = (0..30).map(|i| format!("line {i}")).collect();
        let mut b = a.clone();
        b[29] = "changed".into();
        let panes: Vec<&[String]> = vec![&a, &b];
        let opts = DiffOptions::default();
        let result = compute(&panes, &opts);
        let f = fonts();
        let whole = PdfOptions {
            context: None,
            ..Default::default()
        };
        let mut w = Writer::new(&f, &whole, "").unwrap();
        let doc = Doc {
            name: "",
            panes: &panes,
            result: &result,
            opts: &opts,
            notes: &[],
            read: None,
        };
        w.diffs(&doc, &whole);
        let gutters = w.pages[0]
            .iter()
            .filter(|op| matches!(op, Op::Fill(_, GUTTER)))
            .count();
        assert_eq!(
            gutters, 2,
            "one for each side, not one for each of the 29 lines"
        );
    }

    #[test]
    fn a_report_explains_its_signs_and_names_the_sides_on_each_page() {
        let a: Vec<String> = (0..400).map(|i| format!("line {i}")).collect();
        let b: Vec<String> = (0..400).map(|i| format!("row {i}")).collect();
        let pdf = report(&a, &b, &PdfOptions::default());
        let text = read(&pdf);
        for want in [
            tr("report.kind_removed"),
            tr("report.kind_added"),
            tr("peek.missing"),
        ] {
            assert!(text.contains(want), "{want} missing in the legend");
        }
        assert!(pages(&pdf) > 1);
        assert!(
            text.matches("right.txt").count() > pages(&pdf),
            "in each header"
        );
    }

    #[test]
    fn files_without_differences_to_show_are_listed_in_one_table() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::{FolderOptions, Progress, Scanner};
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for name in ["one.bin", "two.bin"] {
            std::fs::write(a.path().join(name), [0u8, 1, 2, 3, 0, 9]).unwrap();
            std::fs::write(b.path().join(name), [0u8, 1, 2, 4, 0, 9]).unwrap();
        }
        std::fs::write(a.path().join("text.txt"), "one\n").unwrap();
        std::fs::write(b.path().join("text.txt"), "two\n").unwrap();
        let roots = vec![a.path().to_path_buf(), b.path().to_path_buf()];
        let opts = DiffOptions::default();
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &FolderOptions::default(),
            dopts: &opts,
            progress: &Progress::default(),
        }
        .run();
        let refs: Vec<&DirItem> = items.iter().filter(|i| !i.is_dir).collect();
        let pdf = folder_pdf(
            &refs,
            &roots,
            &roots,
            Some(&opts),
            "",
            &FolderReportInfo::default(),
            &[],
            &fonts(),
            &Default::default(),
        )
        .unwrap();
        let flat = read(&pdf).split_whitespace().collect::<Vec<_>>().join(" ");
        let heading = format!("{} (2)", tr("report.summary_only"));
        assert!(flat.contains(&heading), "{heading} missing in {flat}");
        // Each file is in the index, in the table of its kind or its own part, and in the
        // list of all files.
        for name in ["one.bin", "two.bin", "text.txt"] {
            assert!(flat.matches(name).count() >= 3, "{name} in {flat}");
        }
        let raw = String::from_utf8_lossy(&pdf);
        assert!(
            raw.matches("/Dest").count() >= 3,
            "each index row links to its file"
        );
    }

    #[test]
    fn cells_expand_tabs_and_keep_marks() {
        let line = "a\tbc\u{1}";
        let marks: Vec<Range<usize>> = std::iter::once(2..4).collect();
        let c = cells(line, &marks);
        let s: String = c.iter().map(|c| c.c).collect();
        assert_eq!(s, "a   bc\u{2401}");
        let marked: Vec<bool> = c.iter().map(|c| c.marked).collect();
        assert_eq!(
            marked,
            [false, false, false, false, true, true, false],
            "the marks follow the characters, not the bytes"
        );
        let long = "x".repeat(LINE_CHARS + 10);
        assert_eq!(cells(&long, &[]).len(), LINE_CHARS + 1);
    }
}
