//! The interface and code fonts the desktop is set to, and the font families installed.
//!
//! Sizes are in typographic points, as desktops give them; [`pt_to_px`] turns them into egui
//! points.

use std::sync::OnceLock;

/// A font of the desktop: the family to look up and the size, in points.
#[derive(Clone, Debug, PartialEq)]
pub struct SystemFont {
    /// The family to look up in the font database ("" = only the built-in path lists).
    pub family: String,
    /// The name shown for it in Options.
    pub label: String,
    pub size: f32,
}

impl SystemFont {
    fn new(family: &str, label: &str, size: f32) -> Self {
        SystemFont {
            family: family.to_string(),
            label: label.to_string(),
            size,
        }
    }

    fn named(family: &str, size: f32) -> Self {
        Self::new(family, family, size)
    }
}

/// The size the interface and code had before they followed the desktop, in egui points.
pub const CLASSIC_PX: f32 = 14.0;

/// Points to egui points: 96 pixels to 72 points on Linux and Windows, one to one on macOS.
pub fn pt_to_px(pt: f32) -> f32 {
    if cfg!(target_os = "macos") {
        pt
    } else {
        pt * 96.0 / 72.0
    }
}

/// egui points to points, the inverse of [`pt_to_px`].
pub fn px_to_pt(px: f32) -> f32 {
    if cfg!(target_os = "macos") {
        px
    } else {
        px * 72.0 / 96.0
    }
}

/// The desktop's interface font.
pub fn ui() -> &'static SystemFont {
    &detected().0
}

/// The desktop's fixed-width font.
pub fn code() -> &'static SystemFont {
    &detected().1
}

/// A value read once and read again when it may have changed, borrowed for as long as the
/// program runs: each value stored is leaked, as values change rarely (the desktop's fonts, the
/// fonts installed).
struct Latest<T: 'static> {
    now: std::sync::atomic::AtomicPtr<T>,
    first: OnceLock<&'static T>,
}

impl<T: 'static> Latest<T> {
    const fn new() -> Self {
        Latest {
            now: std::sync::atomic::AtomicPtr::new(std::ptr::null_mut()),
            first: OnceLock::new(),
        }
    }

    /// The value last stored, `None` before the first.
    fn peek(&self) -> Option<&'static T> {
        let now = self.now.load(std::sync::atomic::Ordering::Acquire);
        // SAFETY: every pointer stored is from `Box::leak`, so valid and never freed.
        (!now.is_null()).then(|| unsafe { &*now })
    }

    /// The value last stored, or the first read by `init`, which other callers wait for.
    fn get(&self, init: impl FnOnce() -> T) -> &'static T {
        use std::sync::atomic::Ordering;
        if let Some(now) = self.peek() {
            return now;
        }
        let first = *self.first.get_or_init(|| Box::leak(Box::new(init())));
        let _ = self.now.compare_exchange(
            std::ptr::null_mut(),
            std::ptr::from_ref(first).cast_mut(),
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        self.peek().unwrap_or(first)
    }

    #[cfg_attr(test, allow(dead_code))]
    fn set(&self, value: T) {
        self.now.store(
            Box::leak(Box::new(value)),
            std::sync::atomic::Ordering::Release,
        );
    }
}

/// The fonts last detected.
static CURRENT: Latest<(SystemFont, SystemFont)> = Latest::new();

fn detected() -> &'static (SystemFont, SystemFont) {
    CURRENT.get(detect)
}

/// Detects the desktop's fonts again; whether they changed since last time.
#[cfg_attr(test, allow(dead_code))]
fn refresh() -> bool {
    let now = detect();
    if *detected() == now {
        return false;
    }
    CURRENT.set(now);
    true
}

/// How many times the installed fonts have been read again since the program started: fonts
/// loaded before a change are loaded again after it.
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// See [`GENERATION`].
pub fn generation() -> u64 {
    GENERATION.load(std::sync::atomic::Ordering::Acquire)
}

/// Reads the installed fonts again, after fonts were installed or removed.
#[cfg_attr(test, allow(dead_code))]
fn reload_fonts() {
    DB.set(load_database());
    FAMILIES.set(list_families(database()));
    GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
}

/// Follows changes to the desktop's fonts, and to the fonts installed, while the program runs:
/// another thread looks every few seconds at when the files that hold them last changed, reads
/// them again only then, and repaints `ctx` when they changed, so that the fonts and sizes
/// that follow the desktop follow it. Tests keep theirs.
pub fn watch(ctx: egui::Context) {
    if cfg!(test) {
        return;
    }
    std::thread::Builder::new()
        .name("desktop fonts".into())
        .spawn(move || {
            let mut fonts = stamp(&font_folders(), None);
            let mut settings = stamp(&settings_files(), Some(1));
            let mut tick = 0_u64;
            loop {
                tick = tick.wrapping_add(1);
                std::thread::sleep(std::time::Duration::from_secs(5));
                let fonts_now = stamp(&font_folders(), None);
                let installed = fonts_now != fonts;
                if installed {
                    fonts = fonts_now;
                    reload_fonts();
                }
                let settings_now = stamp(&settings_files(), Some(1));
                // Where nothing on disk tells (Windows keeps it in memory, and some Linux
                // desktops elsewhere), and every few minutes anyway, the fonts are read again.
                let due = ALWAYS_DETECT || tick.is_multiple_of(60);
                if installed || due || settings_now != settings {
                    settings = settings_now;
                    if refresh() || installed {
                        ctx.request_repaint();
                    }
                }
            }
        })
        .ok();
}

/// Whether the desktop's fonts are read again at every look, as no file says they changed.
const ALWAYS_DETECT: bool = cfg!(windows);

/// Modification times of the paths and their entries, including files in nested folders.
/// Keeping each timestamp separately detects changes even when another entry is newer.
#[cfg_attr(test, allow(dead_code))]
fn stamp(
    paths: &[std::path::PathBuf],
    depth: Option<u32>,
) -> Vec<(std::path::PathBuf, Option<std::time::SystemTime>)> {
    fn collect(
        path: &std::path::Path,
        depth: Option<u32>,
        stamps: &mut Vec<(std::path::PathBuf, Option<std::time::SystemTime>)>,
        visited: &mut std::collections::HashSet<std::path::PathBuf>,
    ) {
        let meta = std::fs::metadata(path).ok();
        stamps.push((
            path.to_path_buf(),
            meta.as_ref().and_then(|m| m.modified().ok()),
        ));
        if depth != Some(0) && meta.is_some_and(|m| m.is_dir()) {
            // Following directory symlinks is useful for installed fonts, but cycles must stop.
            let Ok(canonical) = path.canonicalize() else {
                return;
            };
            if !visited.insert(canonical.clone()) {
                return;
            }
            if let Ok(entries) = std::fs::read_dir(path) {
                for entry in entries.flatten() {
                    collect(&entry.path(), depth.map(|d| d - 1), stamps, visited);
                }
            }
            visited.remove(&canonical);
        }
    }
    let mut stamps = Vec::new();
    let mut visited = std::collections::HashSet::new();
    for path in paths {
        collect(path, depth, &mut stamps, &mut visited);
    }
    stamps.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    stamps
}

fn home() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)
}

/// `$name` when set to an absolute path, else `fallback` under the home folder.
fn xdg(name: &str, fallback: &str) -> Option<std::path::PathBuf> {
    std::env::var_os(name)
        .map(std::path::PathBuf::from)
        .filter(|d| d.is_absolute())
        .or_else(|| home().map(|h| h.join(fallback)))
}

/// The folders fonts are installed in.
#[cfg_attr(test, allow(dead_code))]
fn font_folders() -> Vec<std::path::PathBuf> {
    use std::path::PathBuf;
    let mut dirs = Vec::new();
    if cfg!(target_os = "macos") {
        dirs.extend(home().map(|h| h.join("Library/Fonts")));
        dirs.push(PathBuf::from("/Library/Fonts"));
    } else if cfg!(windows) {
        dirs.extend(std::env::var_os("WINDIR").map(|w| PathBuf::from(w).join("Fonts")));
        dirs.extend(std::env::var_os("LOCALAPPDATA").map(|l| {
            PathBuf::from(l)
                .join("Microsoft")
                .join("Windows")
                .join("Fonts")
        }));
    } else {
        dirs.extend(xdg("XDG_DATA_HOME", ".local/share").map(|d| d.join("fonts")));
        dirs.extend(home().map(|h| h.join(".fonts")));
        dirs.push(PathBuf::from("/usr/share/fonts"));
        dirs.push(PathBuf::from("/usr/local/share/fonts"));
    }
    dirs
}

/// The files the desktop keeps its fonts in: Plasma's settings, GNOME's (in dconf) and
/// fontconfig's. None on macOS, whose fonts don't change, and Windows, which keeps them in
/// memory.
#[cfg_attr(test, allow(dead_code))]
fn settings_files() -> Vec<std::path::PathBuf> {
    use std::path::PathBuf;
    if cfg!(any(target_os = "macos", windows)) {
        return Vec::new();
    }
    let mut files = Vec::new();
    if let Some(config) = xdg("XDG_CONFIG_HOME", ".config") {
        for name in [
            "kdeglobals",
            "dconf/user",
            "fontconfig/fonts.conf",
            "fontconfig/conf.d",
        ] {
            files.push(config.join(name));
        }
    }
    for name in ["fonts.conf", "local.conf", "conf.d"] {
        files.push(PathBuf::from("/etc/fonts").join(name));
    }
    files
}

/// Tests keep the fonts and sizes of before, whatever desktop runs them.
#[cfg(test)]
fn detect() -> (SystemFont, SystemFont) {
    let classic = px_to_pt(CLASSIC_PX);
    (
        SystemFont::new("", "", classic),
        SystemFont::new("", "", classic),
    )
}

#[cfg(all(not(test), target_os = "macos"))]
fn detect() -> (SystemFont, SystemFont) {
    let code = if has_family(".SF NS Mono") {
        SystemFont::new(".SF NS Mono", "SF Mono", 12.0)
    } else {
        SystemFont::named("Menlo", 12.0)
    };
    (SystemFont::new("System Font", "San Francisco", 13.0), code)
}

/// Windows' message font size by default, in points: the size of classic Win32 dialogs.
#[cfg(any(test, windows))]
const WINDOWS_MESSAGE_PT: f32 = 9.0;

/// The interface size on Windows by default, in points: 13 egui points at 96 dpi, the size
/// macOS gives the interface, so that the layouts look the same on both.
#[cfg(any(test, windows))]
pub(crate) const WINDOWS_UI_PT: f32 = 9.75;

/// The code size on Windows, in points: 12 egui points at 96 dpi, the size macOS gives SF
/// Mono. Cascadia Mono is as large at that size; Consolas, smaller, is drawn larger to match
/// (see `fonts::CONSOLAS_SCALE`).
#[cfg(all(not(test), windows))]
const WINDOWS_CODE_PT: f32 = 9.0;

/// The interface size for a Windows message font of `message_pt`: [`WINDOWS_UI_PT`] at the
/// default, and larger or smaller in proportion when the message font was changed. Quarter
/// points keep the default whole in egui points.
#[cfg(any(test, windows))]
fn windows_ui_size(message_pt: f32) -> f32 {
    (message_pt * WINDOWS_UI_PT / WINDOWS_MESSAGE_PT * 4.0).round() / 4.0
}

#[cfg(all(not(test), windows))]
fn detect() -> (SystemFont, SystemFont) {
    let ui = windows_message_font()
        .map(|f| SystemFont::named(&f.family, windows_ui_size(f.size)))
        .unwrap_or_else(|| SystemFont::named("Segoe UI", WINDOWS_UI_PT));
    // Cascadia Mono first, drawn light (see `fonts::CASCADIA_WEIGHT`); Consolas where it is
    // missing.
    let code = ["Cascadia Mono", "Consolas"]
        .into_iter()
        .find(|f| has_family(f))
        .map_or_else(
            || SystemFont::new("", "Consolas", WINDOWS_CODE_PT),
            |f| SystemFont::named(f, WINDOWS_CODE_PT),
        );
    (ui, code)
}

/// The message font of the system, as dialogs use it, at its own size.
#[cfg(all(not(test), windows))]
fn windows_message_font() -> Option<SystemFont> {
    use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS,
    };
    // SAFETY: the structure is plain data the call fills in; its size is set as it requires.
    let metrics = unsafe {
        let mut m: NONCLIENTMETRICSW = std::mem::zeroed();
        m.cbSize = std::mem::size_of::<NONCLIENTMETRICSW>() as u32;
        let ok = SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            m.cbSize,
            (&mut m as *mut NONCLIENTMETRICSW).cast(),
            0,
        );
        (ok != 0).then_some(m)
    }?;
    let font = metrics.lfMessageFont;
    let len = font.lfFaceName.iter().position(|&c| c == 0).unwrap_or(32);
    let family = String::from_utf16_lossy(&font.lfFaceName[..len]);
    // A negative height is the em height in pixels; a positive one is the cell height, with the
    // internal leading, which only the font's metrics would tell: the default size then.
    if font.lfHeight >= 0 {
        return (!family.is_empty()).then(|| SystemFont::named(&family, WINDOWS_MESSAGE_PT));
    }
    // SAFETY: takes no arguments and only reads the system DPI.
    let dpi = unsafe { GetDpiForSystem() }.max(1) as f32;
    let size = (font.lfHeight.unsigned_abs() as f32 * 72.0 / dpi * 2.0).round() / 2.0;
    (!family.is_empty() && size > 0.0).then(|| SystemFont::named(&family, size))
}

#[cfg(all(not(test), not(target_os = "macos"), not(windows)))]
fn detect() -> (SystemFont, SystemFont) {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_ascii_uppercase();
    let kde = desktop.contains("KDE") || std::env::var_os("KDE_FULL_SESSION").is_some();
    if kde {
        return kde_fonts(&kdeglobals().unwrap_or_default());
    }
    let gnome_like = ["GNOME", "UNITY", "CINNAMON", "BUDGIE", "PANTHEON", "MATE"]
        .iter()
        .any(|d| desktop.contains(d));
    if gnome_like {
        let read = |key: &str| gsettings("org.gnome.desktop.interface", key);
        if let (Some(ui), Some(code)) = (read("font-name"), read("monospace-font-name")) {
            return (ui, code);
        }
    }
    (
        SystemFont::named(&fc_family("sans-serif").unwrap_or_default(), 10.0),
        SystemFont::named(&fc_family("monospace").unwrap_or_default(), 10.0),
    )
}

#[cfg(all(not(test), not(target_os = "macos"), not(windows)))]
fn kdeglobals() -> Option<String> {
    std::fs::read_to_string(xdg("XDG_CONFIG_HOME", ".config")?.join("kdeglobals")).ok()
}

/// The interface and fixed fonts of KDE Plasma's `kdeglobals`, or Plasma's defaults.
#[cfg_attr(any(test, target_os = "macos", windows), allow(dead_code))]
fn kde_fonts(kdeglobals: &str) -> (SystemFont, SystemFont) {
    let mut general = false;
    let (mut ui, mut code) = (None, None);
    for line in kdeglobals.lines().map(str::trim) {
        if line.starts_with('[') {
            general = line == "[General]";
        } else if general {
            if let Some((key, value)) = line.split_once('=') {
                match key.trim() {
                    "font" => ui = qt_font(value),
                    "fixed" => code = qt_font(value),
                    _ => {}
                }
            }
        }
    }
    (
        ui.unwrap_or_else(|| SystemFont::named("Noto Sans", 10.0)),
        code.unwrap_or_else(|| SystemFont::named("Hack", 10.0)),
    )
}

/// A font as Qt writes it: "Noto Sans,10,-1,5,400,…", with the size in points, or -1 and the
/// size in pixels next.
#[cfg_attr(any(test, target_os = "macos", windows), allow(dead_code))]
fn qt_font(value: &str) -> Option<SystemFont> {
    let mut fields = value.split(',').map(str::trim);
    let family = fields.next().filter(|f| !f.is_empty())?;
    let points: f32 = fields.next()?.parse().ok()?;
    let size = if points > 0.0 {
        points
    } else {
        px_to_pt(fields.next()?.parse::<f32>().ok().filter(|p| *p > 0.0)?)
    };
    Some(SystemFont::named(family, size))
}

#[cfg(all(not(test), not(target_os = "macos"), not(windows)))]
fn gsettings(schema: &str, key: &str) -> Option<SystemFont> {
    let out = std::process::Command::new("gsettings")
        .args(["get", schema, key])
        .output()
        .ok()?;
    let mut font = pango_font(String::from_utf8_lossy(&out.stdout).trim(), has_family)?;
    // Pango's names ignore case, the font database's don't.
    if let Some(name) = installed_name(&font.family) {
        font = SystemFont::named(&name, font.size);
    }
    Some(font)
}

/// A font as GNOME stores it: "'Cantarell 11'", the family and then the size in points.
/// Style words after the family are dropped only while the name with them is not a family
/// `installed` knows: "Fira Sans Condensed" is a family of its own.
#[cfg_attr(any(test, target_os = "macos", windows), allow(dead_code))]
fn pango_font(value: &str, installed: impl Fn(&str) -> bool) -> Option<SystemFont> {
    let value = value.trim().trim_matches(|c| c == '\'' || c == '"').trim();
    let (family, size) = value.rsplit_once(' ')?;
    let size: f32 = size.parse().ok().filter(|s: &f32| *s > 0.0)?;
    let mut family = family.trim().trim_end_matches(',').trim();
    // Pango names the style after the family ("Cantarell Bold 11"); the family is looked up
    // without it.
    const STYLES: &[&str] = &[
        "Thin",
        "Ultra-Light",
        "Extra-Light",
        "Light",
        "Semi-Light",
        "Book",
        "Regular",
        "Normal",
        "Medium",
        "Semi-Bold",
        "Demi-Bold",
        "Bold",
        "Ultra-Bold",
        "Extra-Bold",
        "Heavy",
        "Black",
        "Italic",
        "Oblique",
        "Condensed",
        "Semi-Condensed",
        "Expanded",
        "Small-Caps",
    ];
    while let Some((rest, last)) = family.rsplit_once(' ') {
        if installed(family) || !STYLES.iter().any(|s| s.eq_ignore_ascii_case(last)) {
            break;
        }
        family = rest.trim_end();
    }
    (!family.is_empty()).then(|| SystemFont::named(family, size))
}

#[cfg(all(not(test), not(target_os = "macos"), not(windows)))]
fn fc_family(pattern: &str) -> Option<String> {
    let out = std::process::Command::new("fc-match")
        .args(["-f", "%{family[0]}", pattern])
        .output()
        .ok()?;
    let family = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!family.is_empty()).then_some(family)
}

/// The fonts installed, in the system and the user's font folders: read once, and again by
/// [`watch`] when fonts are installed or removed.
static DB: Latest<fontdb::Database> = Latest::new();

fn database() -> &'static fontdb::Database {
    DB.get(load_database)
}

fn load_database() -> fontdb::Database {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    db
}

/// The fonts the text of a drawing can be in: those installed, and one of the interface's own for
/// a computer without any.
pub fn for_drawings() -> fontdb::Database {
    let mut db = database().clone();
    // The strokes of this font are put in their places by its instructions for small sizes on
    // the screen, which are not run for a drawing: characters come out in pieces.
    let of_pieces = |f: &&fontdb::FaceInfo| f.families.iter().any(|(n, _)| n.starts_with("DFKai"));
    let unfit: Vec<_> = db.faces().filter(of_pieces).map(|f| f.id).collect();
    unfit.into_iter().for_each(|id| db.remove_face(id));
    let bundled = egui::FontDefinitions::default();
    if let Some(name) = bundled.families[&egui::FontFamily::Proportional].first() {
        db.load_font_source(fontdb::Source::Binary(bundled.font_data[name].font.clone()));
    }
    db
}

/// The names that drawings use most, and the fonts for them where they are not installed, as on
/// Linux: first those whose letters have the same widths.
const STAND_INS: [(&[&str], &[&str]); 3] = [
    (
        &["Arial", "Helvetica", "Helvetica Neue", "Sans"],
        &[
            "Arial",
            "Helvetica",
            "Liberation Sans",
            "Arimo",
            "Nimbus Sans",
            "DejaVu Sans",
            "Noto Sans",
        ],
    ),
    (
        &["Times New Roman", "Times", "Serif"],
        &[
            "Times New Roman",
            "Times",
            "Liberation Serif",
            "Tinos",
            "Nimbus Roman",
            "DejaVu Serif",
            "Noto Serif",
        ],
    ),
    (
        &["Courier New", "Courier", "Monospace"],
        &[
            "Courier New",
            "Courier",
            "Liberation Mono",
            "Cousine",
            "Nimbus Mono PS",
            "DejaVu Sans Mono",
            "Noto Sans Mono",
        ],
    ),
];

/// The family in `db` for text in a drawing that names the font `name`, in letters of any case:
/// that font, or for a usual one what stands in for it, which is found on every computer when
/// `db` is that of [`for_drawings`].
pub fn drawing_family(db: &fontdb::Database, name: &str) -> Option<String> {
    let installed = |name: &str| {
        let mut names = db.faces().flat_map(|f| &f.families);
        let found = names.find(|(n, _)| n.eq_ignore_ascii_case(name));
        found.map(|(n, _)| n.clone())
    };
    installed(name).or_else(|| {
        let usual = |(names, _): &&(&[&str], _)| names.iter().any(|n| n.eq_ignore_ascii_case(name));
        let (names, stand_ins) = STAND_INS.iter().find(usual)?;
        let desktops = if names.contains(&"Courier") {
            code()
        } else {
            ui()
        };
        let found = stand_ins.iter().find_map(|n| installed(n));
        found.or_else(|| installed(&desktops.family)).or_else(|| {
            let built_in = |f: &&fontdb::FaceInfo| matches!(f.source, fontdb::Source::Binary(_));
            Some(db.faces().find(built_in)?.families.first()?.0.clone())
        })
    })
}

/// Starts reading the installed fonts on another thread, for the first font lookup not to wait;
/// only once, however often called.
pub fn warm() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        std::thread::spawn(|| {
            database();
            families();
        });
    });
}

/// [`families`] once they have been read, without waiting for them: `None` while [`warm`]
/// still reads them, which this starts if it hasn't.
pub fn families_if_ready() -> Option<&'static [Family]> {
    let ready = FAMILIES.peek().map(Vec::as_slice);
    if ready.is_none() {
        warm();
    }
    ready
}

/// Whether `family` is installed, whatever the case of its letters.
#[cfg_attr(test, allow(dead_code))]
fn has_family(family: &str) -> bool {
    installed_name(family).is_some()
}

/// The name of the installed family `family`, as the font database spells it: names are told
/// apart without their case, as Pango and fontconfig do.
#[cfg_attr(test, allow(dead_code))]
fn installed_name(family: &str) -> Option<String> {
    database().faces().find_map(|f| {
        f.families
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(family))
            .map(|(n, _)| n.clone())
    })
}

static FAMILIES: Latest<Vec<Family>> = Latest::new();

/// An installed font family.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Family {
    pub name: String,
    /// Whether its faces are fixed-width.
    pub mono: bool,
}

/// The font families installed, by name, without the hidden ones (named with a leading dot).
pub fn families() -> &'static [Family] {
    FAMILIES.get(|| list_families(database()))
}

fn list_families(db: &fontdb::Database) -> Vec<Family> {
    let mut by_name = std::collections::BTreeMap::<String, bool>::new();
    for face in db.faces() {
        let Some((name, _)) = face.families.first() else {
            continue;
        };
        if name.is_empty() || name.starts_with('.') {
            continue;
        }
        *by_name.entry(name.clone()).or_default() |= face.monospaced;
    }
    let mut list: Vec<Family> = by_name
        .into_iter()
        .map(|(name, mono)| Family { name, mono })
        .collect();
    list.sort_by_cached_key(|f| f.name.to_lowercase());
    list
}

/// A face read from a font file.
pub struct Face {
    /// The file, or a name for it, unique to the face's data.
    pub path: String,
    pub bytes: Vec<u8>,
    pub index: u32,
    pub weight: u16,
}

/// The upright face of `family` nearest to `weight` (400 regular, 600 semibold, 700 bold).
pub fn face(family: &str, weight: u16) -> Option<Face> {
    if family.is_empty() {
        return None;
    }
    let db = database();
    let id = db.query(&fontdb::Query {
        families: &[fontdb::Family::Name(family)],
        weight: fontdb::Weight(weight),
        stretch: fontdb::Stretch::Normal,
        style: fontdb::Style::Normal,
    })?;
    let info = db.face(id)?;
    let path = match &info.source {
        fontdb::Source::File(p) | fontdb::Source::SharedFile(p, _) => p.display().to_string(),
        fontdb::Source::Binary(_) => format!("{family}:{weight}"),
    };
    let weight_found = info.weight.0;
    let (bytes, index) = db.with_face_data(id, |data, index| (data.to_vec(), index))?;
    Some(Face {
        path,
        bytes,
        index,
        weight: weight_found,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawings_get_a_stand_in_for_a_usual_font() {
        let mut db = for_drawings();
        let others = db
            .faces()
            .filter(|f| !matches!(f.source, fontdb::Source::Binary(_)));
        let others: Vec<_> = others.map(|f| f.id).collect();
        others.into_iter().for_each(|id| db.remove_face(id));
        let own = db.faces().next().unwrap().clone();
        let own_name = own.families[0].0.clone();
        // Without any font, the one of the program; none for a name that is not a usual one.
        for name in ["Arial", "times", "Courier"] {
            assert_eq!(drawing_family(&db, name).as_ref(), Some(&own_name));
        }
        assert_eq!(drawing_family(&db, "No Such Font"), None);
        for name in ["Noto Sans", "Liberation Sans", "Liberation Mono"] {
            db.push_face_info(fontdb::FaceInfo {
                families: vec![(name.to_string(), fontdb::Language::English_UnitedStates)],
                source: fontdb::Source::File("installed.ttf".into()),
                ..own.clone()
            });
        }
        let family = |name| drawing_family(&db, name).unwrap();
        assert_eq!(family("helvetica"), "Liberation Sans");
        assert_eq!(family("Courier New"), "Liberation Mono");
        assert_eq!(family("noto sans"), "Noto Sans");
        assert_eq!(family("Times"), own_name);
        // The font whose characters would come out in pieces is never used.
        let db = for_drawings();
        assert_eq!(drawing_family(&db, "DFKai-SB"), None);
    }

    #[test]
    fn plasma_fonts_are_read_from_kdeglobals() {
        let (ui, code) = kde_fonts(
            "[Colors:View]\nfont=Wrong,9\n[General]\nfont=Inter,11,-1,5,400,0,0,0,0,0\n\
             fixed=JetBrains Mono,-1,16,5,400,0\n",
        );
        assert_eq!((ui.family.as_str(), ui.size), ("Inter", 11.0));
        assert_eq!(code.family, "JetBrains Mono");
        assert_eq!(code.size, px_to_pt(16.0));
        // Plasma's own defaults when the file says nothing.
        let (ui, code) = kde_fonts("[General]\nColorScheme=BreezeDark\n");
        assert_eq!((ui.family.as_str(), ui.size), ("Noto Sans", 10.0));
        assert_eq!((code.family.as_str(), code.size), ("Hack", 10.0));
    }

    #[test]
    fn gnome_fonts_name_the_family_then_the_size() {
        let none = |_: &str| false;
        let f = pango_font("'Cantarell 11'", none).unwrap();
        assert_eq!((f.family.as_str(), f.size), ("Cantarell", 11.0));
        let f = pango_font("'Source Code Pro 10.5'", none).unwrap();
        assert_eq!((f.family.as_str(), f.size), ("Source Code Pro", 10.5));
        let f = pango_font("'Noto Sans Bold Italic 10'", none).unwrap();
        assert_eq!((f.family.as_str(), f.size), ("Noto Sans", 10.0));
        let f = pango_font("'Ubuntu Medium 11'", none).unwrap();
        assert_eq!(f.family, "Ubuntu");
        // A family whose own name ends in a style word keeps its first word.
        assert_eq!(pango_font("'Bold 9'", none).unwrap().family, "Bold");
        // An installed family keeps the style words of its own name.
        let fira = |f: &str| f == "Fira Sans Condensed";
        let f = pango_font("'Fira Sans Condensed 10'", fira).unwrap();
        assert_eq!(f.family, "Fira Sans Condensed");
        let f = pango_font("'Fira Sans Condensed Bold 10'", fira).unwrap();
        assert_eq!(f.family, "Fira Sans Condensed");
        assert!(pango_font("''", none).is_none());
        assert!(pango_font("'Cantarell'", none).is_none());
    }

    #[test]
    fn windows_interface_text_matches_macos_size() {
        // The default 9pt message font gives the default interface size, 13 egui points as
        // on macOS.
        assert_eq!(windows_ui_size(WINDOWS_MESSAGE_PT), WINDOWS_UI_PT);
        assert_eq!(WINDOWS_UI_PT * 96.0 / 72.0, 13.0);
        // A larger message font grows the interface in proportion, by quarter points.
        assert_eq!(windows_ui_size(12.0), 13.0);
        assert_eq!(windows_ui_size(18.0), 19.5);
    }

    #[test]
    fn points_become_egui_points() {
        let px = pt_to_px(10.0);
        if cfg!(target_os = "macos") {
            assert_eq!(px, 10.0);
        } else {
            assert!((px - 13.333).abs() < 0.01);
        }
        assert!((px_to_pt(px) - 10.0).abs() < 1e-4);
    }

    #[test]
    fn installed_families_are_listed_once_without_hidden_ones() {
        let list = families();
        let mut names: Vec<&str> = list.iter().map(|f| f.name.as_str()).collect();
        assert!(names.iter().all(|n| !n.starts_with('.')));
        let before = names.len();
        names.dedup();
        assert_eq!(names.len(), before);
        if let Some(first) = list.first() {
            let face = face(&first.name, 400).expect("a listed family has a face");
            assert!(!face.bytes.is_empty());
        }
        assert!(face("", 400).is_none());
        assert!(face("No Such Family Anywhere", 400).is_none());
    }

    #[test]
    fn the_family_list_is_ready_once_read() {
        families();
        assert_eq!(
            families_if_ready().map(<[Family]>::len),
            Some(families().len())
        );
    }

    #[test]
    fn stamp_detects_an_in_place_font_update() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("vendor/family/styles");
        std::fs::create_dir_all(&nested).unwrap();
        let font = nested.join("font.ttf");
        std::fs::write(&font, b"font").unwrap();
        let paths = vec![dir.path().to_path_buf()];
        let before = stamp(&paths, None);
        let file = std::fs::OpenOptions::new().write(true).open(&font).unwrap();
        file.set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1))
            .unwrap();
        assert_ne!(before, stamp(&paths, None));
    }

    #[test]
    fn the_fonts_detected_stay_until_they_change() {
        let first = std::ptr::from_ref(detected());
        // The test detection never changes, so the same fonts stay in use.
        assert!(!refresh());
        assert_eq!(std::ptr::from_ref(detected()), first);
    }
}
