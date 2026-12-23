//! Word documents, PowerPoint presentations, workbooks and PDF files as Markdown blocks, for
//! the formatted compare.
//!
//! A Word document is read as headings, paragraphs with
//! their bold, slanted and struck-through words, list items, links, images and tables. A table
//! keeps one cell for every column of every row: a cell that a merged cell covers is written as
//! [`COVERED_LEFT`] or [`COVERED_ABOVE`], so the cells of two tables still line up column by
//! column and the view can draw the merged cells across the cells they cover.
//!
//! A PowerPoint presentation is read as a heading per slide, then its paragraphs (with list
//! markers and depth), pictures as description-plus-fingerprint lines, and DrawingML tables as
//! Markdown pipe tables.
//!
//! Like the text reading, this is the document as it reads with its changes accepted, without
//! its headers, footers, notes and comments.
//!
//! A workbook is read as a heading and a table for each sheet, merged cells written the same
//! way, its numbers as their number formats show them, and the pictures placed on it.
//!
//! A tagged PDF file is read from the structure it is tagged with, which names its headings,
//! paragraphs, lists, tables and figures and the cells a table cell spans.

use super::{
    archive_part, cell_at, check, check_presentation_output, optional_archive_part, optional_part,
    package_xml, part, part_name, part_relationships_name, pdf, read_package_relationships,
    read_whole, reference, relationships, shared_strings, slide_namespace, slide_parts,
    SlideAlternatives, A as A_NS, MARKUP_COMPATIBILITY, MAX_OUTPUT, P, SHEET_NS, W,
};
use crate::core::web_markdown::{
    destination, escape_cell, escape_line_start, escapes, lay_out, Block, SpanCell, COVERED_ABOVE,
    COVERED_LEFT, MAX_TABLE_CELLS,
};
use anyhow::{bail, Context, Result};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock, Weak};

/// Digest and optional cached preview of a picture already read from a PowerPoint package.
type PrintCache = HashMap<String, (String, Option<(PathBuf, Arc<File>)>)>;

/// How deep elements are read; what is nested deeper is left out, so that a document cannot
/// make the reading recurse without end.
const MAX_DEPTH: usize = 200;

/// How many elements are read between looks at whether the read has been cancelled.
const CHECK_EVERY: usize = 4096;

/// The most styles a paragraph's style is followed through to the styles it is based on.
const MAX_BASED_ON: usize = 16;

/// The blocks of the Word document at `path`.
pub fn docx_blocks(path: &Path, cancel: Option<&AtomicBool>) -> Result<Vec<Block>> {
    let body = parse(&part(path, "word/document.xml")?, cancel)?;
    let styles = match optional_part(path, "word/styles.xml")? {
        Some(xml) => Styles::read(&parse(&xml, cancel)?),
        None => Styles::default(),
    };
    let numbering = match optional_part(path, "word/numbering.xml")? {
        Some(xml) => Numbering::read(&parse(&xml, cancel)?),
        None => Numbering::default(),
    };
    let links = optional_part(path, "word/_rels/document.xml.rels")?
        .map(|xml| relationships(&xml).into_iter().collect())
        .unwrap_or_default();
    let mut reader = Reader {
        path,
        cancel,
        styles,
        numbering,
        links,
        counters: HashMap::new(),
        images: HashMap::new(),
        prints: HashMap::new(),
        described: None,
        blocks: Vec::new(),
        size: 0,
        cut: false,
    };
    if let Some(body) = body.child(W, "body") {
        reader.blocks_of(body, 0)?;
    }
    Ok(with_cut_note(reader.blocks, reader.cut))
}

/// The blocks of the PowerPoint presentation at `path`: a heading per slide, then its
/// paragraphs and pictures (each as a description and fingerprint), without notes or masters.
#[derive(Debug)]
pub struct PresentationBlocks {
    pub blocks: Vec<Block>,
    pub pictures: Vec<(usize, PresentationPicture)>,
    /// The index in `blocks` of each slide's heading, in slide order.
    pub slides: Vec<usize>,
}

#[derive(Debug)]
pub struct PresentationPicture {
    pub digest: String,
    pub preview: Option<(std::path::PathBuf, Arc<File>)>,
}

pub fn pptx_blocks(path: &Path, cancel: Option<&AtomicBool>) -> Result<PresentationBlocks> {
    pptx_blocks_in(path, cancel, slide_media_cache_dir().as_deref())
}

fn pptx_blocks_in(
    path: &Path,
    cancel: Option<&AtomicBool>,
    cache_dir: Option<&Path>,
) -> Result<PresentationBlocks> {
    pptx_blocks_limited(path, cancel, cache_dir, super::MAX_PART)
}

fn pptx_blocks_limited(
    path: &Path,
    cancel: Option<&AtomicBool>,
    cache_dir: Option<&Path>,
    max_picture: u64,
) -> Result<PresentationBlocks> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(path)?)?;
    let slides = slide_parts(&mut archive, cancel)?;
    let mut blocks = Vec::new();
    let mut pictures = Vec::new();
    let mut starts = Vec::with_capacity(slides.len());
    let mut size = 0usize;
    let mut prints: PrintCache = HashMap::new();
    for (i, name) in slides.iter().enumerate() {
        check(cancel)?;
        let xml = archive_part(&mut archive, name)?;
        let tree =
            parse_part(&xml, cancel, true).with_context(|| format!("{name} cannot be read"))?;
        if !tree.is(P, "sld") {
            bail!("{name} is not a PowerPoint slide");
        }
        let (folder, file) = name.rsplit_once('/').unwrap_or(("", name));
        let rels = part_relationships_name(folder, file);
        let mut links = HashMap::new();
        if let Some(xml) = optional_archive_part(&mut archive, &rels)? {
            read_package_relationships(&xml, |element, id, target| {
                let external =
                    super::attribute(element, "TargetMode").as_deref() == Some("External");
                links.insert(id, SlideRelationship { target, external });
            })
            .with_context(|| format!("{rels} cannot be read"))?;
        }

        let heading = format!("## Slide {}", i + 1);
        size += heading.len();
        check_presentation_output(size)?;
        starts.push(blocks.len());
        blocks.push(Block {
            depth: 0,
            text: heading,
        });

        // Numbered list counters for this slide; a non-list paragraph resets them.
        let mut walk = SlideWalk {
            archive: &mut archive,
            folder,
            links: &links,
            prints: &mut prints,
            counters: [0; 9],
            blocks: &mut blocks,
            pictures: &mut pictures,
            cache_dir,
            max_picture,
            size: &mut size,
            cancel,
        };
        walk.content(&tree, 0)?;
    }
    Ok(PresentationBlocks {
        blocks,
        pictures,
        slides: starts,
    })
}

/// State carried while walking one slide's shapes into Markdown blocks.
struct SlideWalk<'a> {
    archive: &'a mut zip::ZipArchive<std::fs::File>,
    folder: &'a str,
    links: &'a HashMap<String, SlideRelationship>,
    /// Digests and previews of pictures already read from the package, by part name.
    prints: &'a mut PrintCache,
    counters: [u64; 9],
    blocks: &'a mut Vec<Block>,
    pictures: &'a mut Vec<(usize, PresentationPicture)>,
    cache_dir: Option<&'a Path>,
    /// Pictures larger than this are hashed instead of loaded.
    max_picture: u64,
    size: &'a mut usize,
    cancel: Option<&'a AtomicBool>,
}

struct SlideRelationship {
    target: String,
    external: bool,
}

impl SlideWalk<'_> {
    /// Walks shapes in document order: paragraphs, pictures and tables. Tables are emitted as
    /// Markdown pipe tables; their cell paragraphs are not also listed as body text.
    fn content(&mut self, e: &Element, depth: usize) -> Result<()> {
        check(self.cancel)?;
        if depth > MAX_DEPTH {
            bail!("PowerPoint slide exceeds the supported nesting depth");
        }
        // A picture on the slide.
        if e.is(P, "pic") || (e.name == "pic" && e.ns.as_ref().contains("drawingml")) {
            let (shown, picture) = self.slide_image(e)?;
            let index = self.blocks.len();
            self.push_block(0, shown)?;
            if let Some(picture) = picture {
                self.pictures.push((index, picture));
            }
            return Ok(());
        }
        // A DrawingML table: one Markdown table, not a paragraph per cell.
        if e.is(A_NS, "tbl") {
            let table = slide_table(e, self.cancel)?;
            if !table.is_empty() {
                self.push_block(0, table)?;
            }
            return Ok(());
        }
        // Text bodies carry `lstStyle`; resolve list markers from it before falling back on `lvl`.
        if e.name == "txBody" {
            let style = e.child(A_NS, "lstStyle");
            for child in e.elements() {
                if child.is(A_NS, "p") {
                    self.emit_paragraph(child, style)?;
                }
            }
            return Ok(());
        }
        for child in e.elements() {
            self.content(child, depth + 1)?;
        }
        Ok(())
    }

    /// Emits one paragraph of a text body, using that body's list style when the paragraph
    /// does not name its own bullet.
    fn emit_paragraph(&mut self, p: &Element, lst_style: Option<&Element>) -> Result<()> {
        let text = slide_paragraph_text(p);
        if text.trim().is_empty() {
            return Ok(());
        }
        let (list_depth, line) = match slide_list_of(p, lst_style) {
            Some((lvl, numbered)) => {
                let marker = slide_list_marker(&mut self.counters, lvl, numbered);
                (lvl, format!("{marker} {}", escape(&text)))
            }
            None => {
                self.counters = [0; 9];
                (0, escape_line_start(&escape(&text)))
            }
        };
        self.push_block(list_depth, line)
    }

    fn push_block(&mut self, depth: usize, text: String) -> Result<()> {
        *self.size += text.len();
        check_presentation_output(*self.size)?;
        self.blocks.push(Block { depth, text });
        Ok(())
    }

    /// The picture caption, plus its content digest and a preview when it fits in the cache.
    fn slide_image(&mut self, pic: &Element) -> Result<(String, Option<PresentationPicture>)> {
        check(self.cancel)?;
        let described = pic
            .descendants()
            .into_iter()
            .find(|e| e.name == "cNvPr")
            .and_then(|p| {
                p.attr("descr")
                    .filter(|d| !d.trim().is_empty())
                    .or_else(|| p.attr("name"))
            })
            .map(str::to_string);
        let blip = pic
            .descendants()
            .into_iter()
            .find(|e| e.is(A_NS, "blip") || e.name == "blip");
        let Some(blip) = blip else {
            return Ok((image_markdown(described.as_deref(), None), None));
        };
        // When both forms are present, compare the embedded copy.
        let embed = blip.attr("embed").filter(|s| !s.is_empty());
        let link = blip.attr("link").filter(|s| !s.is_empty());
        let id = embed
            .or(link)
            .or_else(|| blip.attr("id").filter(|s| !s.is_empty()));
        let Some(id) = id else {
            return Ok((image_markdown(described.as_deref(), None), None));
        };
        let Some(relationship) = self.links.get(id) else {
            if embed.is_some() || link.is_none() {
                bail!("embedded PowerPoint picture relationship {id} is missing");
            }
            return Ok((image_markdown(described.as_deref(), None), None));
        };
        let target = &relationship.target;
        let name = target
            .rsplit(['/', '\\'])
            .next()
            .filter(|n| !n.is_empty())
            .unwrap_or("image.bin");
        let external = relationship.external || target.contains("://");
        if embed.is_none() && (link.is_some() || external) {
            return Ok((image_markdown(described.as_deref(), Some(name)), None));
        }
        if external {
            bail!("embedded PowerPoint picture relationship {id} points outside the package");
        }
        let part = part_name(self.folder, target).with_context(|| {
            format!("embedded PowerPoint picture relationship {id} has an invalid target")
        })?;
        // A picture used on many slides is read once: decompressing it again for each reference
        // would take far longer than comparing the deck.
        if let Some((digest, preview)) = self.prints.get(&part) {
            return Ok((
                image_markdown(described.as_deref(), Some(&digest[..8])),
                Some(PresentationPicture {
                    digest: digest.clone(),
                    preview: preview.clone(),
                }),
            ));
        }
        let loaded = load_slide_picture(self.archive, &part, self.max_picture, self.cancel)?;
        let (digest, preview) = match loaded {
            Some(bytes) => {
                let digest = digest_hex(&bytes);
                let preview = self
                    .cache_dir
                    .and_then(|dir| cache_slide_media_in(dir, &bytes, name, &digest));
                (digest, preview)
            }
            // Too large to keep in memory. Hash the bytes: the file name is not the picture.
            None => (
                super::archive_part_digest(
                    self.archive,
                    &part,
                    self.cancel,
                    super::MAX_PICTURE_HASH,
                )?,
                None,
            ),
        };
        self.prints.insert(part, (digest.clone(), preview.clone()));
        Ok((
            image_markdown(described.as_deref(), Some(&digest[..8])),
            Some(PresentationPicture { digest, preview }),
        ))
    }
}

/// A DrawingML table as a Markdown pipe table; cell text on one line.
///
/// Slide tables keep one `a:tc` per grid column. A merge origin carries `gridSpan` /
/// `rowSpan`; covered cells stay in the row with `hMerge` / `vMerge` (unlike Word, which
/// omits covered cells and expands `gridSpan` itself).
fn slide_table(tbl: &Element, cancel: Option<&AtomicBool>) -> Result<String> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut width = 0usize;
    for tr in tbl.elements().filter(|e| e.is(A_NS, "tr")) {
        check(cancel)?;
        let mut row = Vec::new();
        for tc in tr.elements().filter(|e| e.is(A_NS, "tc")) {
            if row.len() >= MAX_SHEET_COLUMNS {
                bail!("PowerPoint comparison is incomplete because a slide table exceeds {MAX_SHEET_COLUMNS} columns");
            }
            let text = if slide_tc_flag(tc, "vMerge") && !rows.is_empty() {
                COVERED_ABOVE.to_string()
            } else if slide_tc_flag(tc, "hMerge") && !row.is_empty() {
                COVERED_LEFT.to_string()
            } else {
                // As a Word cell: a line break is a space and Markdown is escaped, so that
                // neither a break nor a `|` can split the row.
                let text = slide_cell_text(tc);
                escape_cell(&escape(
                    &text.split_whitespace().collect::<Vec<_>>().join(" "),
                ))
            };
            row.push(text);
        }
        width = width.max(row.len());
        if (rows.len() + 1) * width > MAX_TABLE_CELLS {
            bail!("PowerPoint comparison is incomplete because a slide table exceeds {MAX_TABLE_CELLS} cells");
        }
        rows.push(row);
    }
    Ok(pipe_table(&rows))
}

/// Whether a DrawingML table-cell boolean attribute (`hMerge`, `vMerge`) is on.
fn slide_tc_flag(tc: &Element, name: &str) -> bool {
    tc.attr(name)
        .is_some_and(|v| matches!(v, "1" | "true" | "on"))
}

/// The words of a table cell on one line.
fn slide_cell_text(tc: &Element) -> String {
    let mut parts = Vec::new();
    // Only the cell's own text bodies: nested paragraphs inside a run are already read with
    // their parent, and collecting every descendant `a:p` would copy the same words once per
    // nesting level until memory ran out.
    for body in tc
        .elements()
        .filter(|e| e.name == "txBody" || e.is(A_NS, "txBody"))
    {
        for p in body.elements().filter(|e| e.is(A_NS, "p")) {
            let text = slide_paragraph_text(p);
            if !text.trim().is_empty() {
                parts.push(text);
            }
        }
    }
    parts.join(" ")
}

/// The list level and whether it is numbered: paragraph `pPr` first, then the text body's
/// `lstStyle` level (`lvl1pPr`… / `defPPr`).
fn slide_list_of(p: &Element, lst_style: Option<&Element>) -> Option<(usize, bool)> {
    let ppr = p.child(A_NS, "pPr");
    if ppr.is_some_and(slide_ppr_bu_none) {
        return None;
    }
    let lvl = ppr
        .and_then(|ppr| ppr.attr("lvl"))
        .and_then(|v| v.parse::<usize>().ok())
        .map(|v| v.min(8));
    if let Some(kind) = ppr.and_then(slide_ppr_bullet_kind) {
        return Some((lvl.unwrap_or(0), kind));
    }
    let level = lvl.unwrap_or(0);
    if let Some(style_ppr) = lst_style.and_then(|s| lst_style_level(s, level)) {
        if slide_ppr_bu_none(style_ppr) {
            return None;
        }
        if let Some(kind) = slide_ppr_bullet_kind(style_ppr) {
            return Some((level, kind));
        }
    }
    // Body placeholders often inherit bullets from the slide layout and only set `lvl`.
    lvl.map(|lvl| (lvl, false))
}

fn slide_ppr_bu_none(ppr: &Element) -> bool {
    ppr.child(A_NS, "buNone").is_some()
}

/// `Some(true)` for numbered, `Some(false)` for a bullet, `None` when the properties do not
/// name a marker.
fn slide_ppr_bullet_kind(ppr: &Element) -> Option<bool> {
    if ppr.child(A_NS, "buAutoNum").is_some() {
        return Some(true);
    }
    if ppr.child(A_NS, "buChar").is_some()
        || ppr.child(A_NS, "buBlip").is_some()
        || ppr.child(A_NS, "buFont").is_some()
    {
        return Some(false);
    }
    None
}

/// The paragraph properties for list level `lvl` (0–8) in `lstStyle`: `lvl1pPr`…`lvl9pPr`,
/// then `defPPr`.
fn lst_style_level(style: &Element, lvl: usize) -> Option<&Element> {
    let name = format!("lvl{}pPr", lvl + 1);
    style
        .child(A_NS, &name)
        .or_else(|| style.child(A_NS, "defPPr"))
}

/// `-` for a bullet, or `1.` / `2.` … for a numbered item, counting on from the item before it
/// at the same level on this slide.
fn slide_list_marker(counters: &mut [u64; 9], lvl: usize, numbered: bool) -> String {
    for c in counters.iter_mut().skip(lvl + 1) {
        *c = 0;
    }
    if numbered {
        counters[lvl] += 1;
        format!("{}.", counters[lvl])
    } else {
        counters[lvl] = 0;
        "-".to_string()
    }
}

/// The plain words of a DrawingML paragraph `p`.
fn slide_paragraph_text(p: &Element) -> String {
    let mut out = String::new();
    for node in &p.children {
        // Words live in `a:t`; ignore whitespace text nodes between elements.
        let Node::Element(e) = node else {
            continue;
        };
        if e.is(A_NS, "t") {
            out.push_str(&own_text(e));
        } else if e.is(A_NS, "br") || e.is(A_NS, "cr") {
            out.push('\n');
        } else if e.is(A_NS, "tab") {
            // A tab stop in `a:pPr` is not visited; this is a tab in the run.
            out.push(' ');
        } else if e.is(A_NS, "r") || e.is(A_NS, "fld") {
            out.push_str(&slide_paragraph_text(e));
        } else if e.is(A_NS, "p") {
            // A nested paragraph is its own block of words; not read again here.
        } else if e.is(A_NS, "pPr") || e.is(A_NS, "rPr") || e.is(A_NS, "endParaRPr") {
            // Properties, not words.
        } else {
            // Other containers can hold runs as well.
            out.push_str(&slide_paragraph_text(e));
        }
    }
    out
}

/// The picture bytes when they fit in `max_picture`, or `None` when they must be hashed instead.
fn load_slide_picture(
    archive: &mut zip::ZipArchive<std::fs::File>,
    name: &str,
    max_picture: u64,
    cancel: Option<&AtomicBool>,
) -> Result<Option<Vec<u8>>> {
    check(cancel)?;
    let declared = match archive.by_name(name) {
        Ok(entry) => entry.size(),
        Err(zip::result::ZipError::FileNotFound) => bail!("{name} is missing"),
        Err(e) => {
            return Err(e)
                .with_context(|| format!("embedded PowerPoint picture {name} cannot be read"))
        }
    };
    if declared > max_picture {
        return Ok(None);
    }
    match archive_part(archive, name) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if super::part_is_oversize(&e) => Ok(None),
        Err(e) => {
            Err(e).with_context(|| format!("embedded PowerPoint picture {name} cannot be read"))
        }
    }
}

/// Most bytes and files kept in the per-user slide-media cache.
const MAX_SLIDE_MEDIA_CACHE_BYTES: u64 = 64 << 20;
const MAX_SLIDE_MEDIA_CACHE_FILES: usize = 256;
/// Most previews one process keeps open at once: macOS often allows only 256 open files in
/// total, and the rest of the compare needs some of them.
const MAX_SLIDE_MEDIA_PINS: usize = 64;
const SLIDE_MEDIA_LOCK: &str = ".lock";
/// Keep recent unpinned previews for quick reopening.
const SLIDE_MEDIA_GRACE: std::time::Duration = std::time::Duration::from_secs(15 * 60);

fn slide_media_cache_dir() -> Option<std::path::PathBuf> {
    Some(dirs::cache_dir()?.join("OxideMerge").join("PowerPoint"))
}

/// Shares a lock among views of this picture. The path is the cache path used for publication,
/// before conversion to a file URL can change its spelling or strip a Windows path prefix.
fn pin_slide_media(path: &Path) -> Option<Arc<File>> {
    type Pins = Mutex<HashMap<std::path::PathBuf, Weak<File>>>;
    static PINS: OnceLock<Pins> = OnceLock::new();
    let mut pins = PINS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    pins.retain(|_, file| file.strong_count() != 0);
    if let Some(file) = pins.get(path).and_then(Weak::upgrade) {
        return Some(file);
    }
    if pins.len() >= MAX_SLIDE_MEDIA_PINS {
        return None;
    }
    let file = File::open(path).ok()?;
    file.try_lock_shared().ok()?;
    let file = Arc::new(file);
    pins.insert(path.to_path_buf(), Arc::downgrade(&file));
    Some(file)
}

/// Publishes a picture and takes its shared lock before letting another instance evict files.
fn cache_slide_media_in(
    dir: &Path,
    bytes: &[u8],
    name: &str,
    digest: &str,
) -> Option<(std::path::PathBuf, Arc<File>)> {
    use crate::core::fsutil::{long_path, long_path_for};
    use std::io::Write;

    // Large images still have a fingerprint but cannot be loaded by the preview decoder.
    if bytes.len() as u64 > crate::core::web::RESOURCE_LIMIT {
        return None;
    }
    let ext = std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("bin");
    let mut ext: String = ext
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    // A long extension would make the cache file name longer than the volume allows.
    if ext.len() > 10 {
        ext.truncate(10);
    }
    let ext = if ext.is_empty() { "bin" } else { &ext };
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(dir).ok()?;
    // All instances sharing this directory must reserve space and publish under the same lock.
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(SLIDE_MEDIA_LOCK))
        .ok()?;
    lock.lock().ok()?;
    let path = dir.join(format!("{digest}.{ext}"));
    if path.is_file() {
        if let Ok(file) = std::fs::OpenOptions::new().write(true).open(&path) {
            let _ = file.set_modified(std::time::SystemTime::now());
        }
    } else {
        if !reserve_slide_media_space(dir, bytes.len() as u64).ok()? {
            return None;
        }
        let mut staged = tempfile::NamedTempFile::new_in(long_path_for(dir, 16)).ok()?;
        staged.write_all(bytes).ok()?;
        staged.persist_noclobber(long_path(&path)).ok()?;
    }
    let pin = pin_slide_media(&path)?;
    Some((path, pin))
}

/// Makes room for one picture while keeping pinned and recently used files.
fn reserve_slide_media_space(dir: &Path, incoming: u64) -> std::io::Result<bool> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name() != SLIDE_MEDIA_LOCK {
            let meta = entry.metadata()?;
            if meta.is_file() {
                files.push((entry.path(), meta.modified()?, meta.len()));
            }
        }
    }
    let mut count = files.len();
    let mut total: u64 = files.iter().map(|(_, _, len)| *len).sum();
    let fits = |count, total| {
        count < MAX_SLIDE_MEDIA_CACHE_FILES && total <= MAX_SLIDE_MEDIA_CACHE_BYTES - incoming
    };
    if fits(count, total) {
        return Ok(true);
    }

    files.sort_by_key(|(_, mtime, _)| *mtime);
    let now = std::time::SystemTime::now();
    for (path, mtime, len) in files {
        if now
            .duration_since(mtime)
            .is_ok_and(|age| age > SLIDE_MEDIA_GRACE)
            && remove_unpinned_slide_media(&path)
        {
            count -= 1;
            total -= len;
            if fits(count, total) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn remove_unpinned_slide_media(path: &Path) -> bool {
    let Ok(file) = std::fs::OpenOptions::new().write(true).open(path) else {
        return false;
    };
    file.try_lock().is_ok() && std::fs::remove_file(path).is_ok()
}

/// `blocks` with a last one saying that the rest was left out, when it was.
fn with_cut_note(mut blocks: Vec<Block>, cut: bool) -> Vec<Block> {
    if cut {
        blocks.push(Block {
            depth: 0,
            text: format!(
                "*{}*",
                escape(crate::i18n::tr("msg.extract_truncated").trim())
            ),
        });
    }
    blocks
}

// ---------- the element tree ----------

/// The most elements of a part read into a tree; a part with more is too large to show
/// formatted.
const MAX_ELEMENTS: usize = 3_000_000;

/// An element of a part, with the namespace of its name and its attributes by local name.
#[derive(Default)]
struct Element {
    /// Shared by the elements of the same namespace.
    ns: std::rc::Rc<str>,
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<Node>,
}

enum Node {
    Element(Element),
    Text(String),
}

impl Element {
    fn is(&self, ns: &str, name: &str) -> bool {
        &*self.ns == ns && self.name == name
    }

    fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|n| match n {
            Node::Element(e) => Some(e),
            Node::Text(_) => None,
        })
    }

    fn child(&self, ns: &str, name: &str) -> Option<&Element> {
        self.elements().find(|e| e.is(ns, name))
    }

    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// The `w:val` of the child `name`, if it has that child.
    fn val(&self, name: &str) -> Option<&str> {
        self.child(W, name).map(|c| c.attr("val").unwrap_or(""))
    }

    /// Whether the on-off property `name` (such as `w:b`) is there and not turned off.
    fn on(&self, name: &str) -> bool {
        self.val(name)
            .is_some_and(|v| !matches!(v, "0" | "false" | "off" | "none"))
    }

    fn number(&self, name: &str) -> Option<usize> {
        self.val(name).and_then(|v| v.parse().ok())
    }

    /// Every descendant, depth first, as deep as the tree was read.
    fn descendants(&self) -> Vec<&Element> {
        let mut out = Vec::new();
        let mut stack: Vec<&Element> = self.elements().collect();
        stack.reverse();
        while let Some(e) = stack.pop() {
            out.push(e);
            let at = stack.len();
            stack.extend(e.elements());
            stack[at..].reverse();
        }
        out
    }
}

/// Reads a Word or spreadsheet part using the existing choice-first behavior.
fn parse(xml: &[u8], cancel: Option<&AtomicBool>) -> Result<Element> {
    parse_part(xml, cancel, false)
}

fn parse_part(xml: &[u8], cancel: Option<&AtomicBool>, powerpoint: bool) -> Result<Element> {
    use quick_xml::events::Event;
    let source = if powerpoint {
        package_xml(xml)?
    } else {
        String::from_utf8_lossy(xml)
    };
    let mut reader = quick_xml::NsReader::from_str(&source);
    reader.config_mut().trim_text(false);
    let mut stack = vec![Element::default()];
    // Elements left out, counted so that their ends are told from the ends of others.
    let mut skipping = 0usize;
    let mut buf = Vec::new();
    let mut spaces: Vec<std::rc::Rc<str>> = Vec::new();
    let mut elements = 0usize;
    let mut alternatives = SlideAlternatives::default();
    for read in 0.. {
        if read % CHECK_EVERY == 0 {
            check(cancel)?;
        }
        buf.clear();
        let event = match reader.read_event_into(&mut buf) {
            Ok(event) => event,
            Err(e) => bail!("{e}"),
        };
        match event {
            Event::Start(ref e) | Event::Empty(ref e) => {
                let empty = matches!(event, Event::Empty(_));
                if skipping > 0 {
                    skipping += usize::from(!empty);
                    continue;
                }
                let (ns, name) = reader.resolver().resolve_element(e.name());
                let ns: &str = match &ns {
                    quick_xml::name::ResolveResult::Bound(n) => n.as_ref(),
                    _ => "",
                };
                let ns = slide_namespace(ns);
                let name = name.as_ref().to_owned();
                if ns == MARKUP_COMPATIBILITY
                    && if powerpoint {
                        alternatives.skip_start(stack.len() - 1, &name, &reader, e)
                    } else {
                        name == "Fallback"
                    }
                {
                    skipping = usize::from(!empty);
                    continue;
                }
                if stack.len() > MAX_DEPTH {
                    if powerpoint {
                        bail!("PowerPoint slide exceeds the supported nesting depth");
                    }
                    skipping = usize::from(!empty);
                    continue;
                }
                elements += 1;
                if elements > MAX_ELEMENTS {
                    bail!("the part has more than {MAX_ELEMENTS} elements, too many to show");
                }
                let ns = match spaces.iter().find(|s| &***s == ns) {
                    Some(s) => s.clone(),
                    None => {
                        let s: std::rc::Rc<str> = ns.into();
                        spaces.push(s.clone());
                        s
                    }
                };
                let attrs = e
                    .attributes()
                    .flatten()
                    .map(|a| {
                        let key = a.key.local_name();
                        let value = a
                            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                            .map_or_else(|_| a.value.to_string(), |v| v.into_owned());
                        (key.as_ref().to_owned(), value)
                    })
                    .collect();
                let element = Element {
                    ns,
                    name,
                    attrs,
                    children: Vec::new(),
                };
                if empty {
                    alternatives.end(stack.len() - 1);
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(Node::Element(element));
                    }
                } else {
                    stack.push(element);
                }
            }
            Event::End(_) => {
                if skipping > 0 {
                    skipping -= 1;
                    continue;
                }
                if stack.len() > 1 {
                    let done = stack.pop().unwrap_or_default();
                    alternatives.end(stack.len() - 1);
                    if let Some(parent) = stack.last_mut() {
                        if powerpoint
                            && done.ns.as_ref() == MARKUP_COMPATIBILITY
                            && matches!(
                                done.name.as_str(),
                                "AlternateContent" | "Choice" | "Fallback"
                            )
                        {
                            parent.children.extend(done.children);
                        } else {
                            parent.children.push(Node::Element(done));
                        }
                    }
                }
            }
            Event::Text(ref e) if skipping == 0 => push_text(&mut stack, &e.xml10_content()),
            Event::CData(ref e) if skipping == 0 => push_text(&mut stack, e.as_ref()),
            Event::GeneralRef(ref e) if skipping == 0 => push_text(&mut stack, &reference(e)),
            Event::Eof => break,
            _ => {}
        }
    }
    if powerpoint && (stack.len() != 1 || skipping != 0) {
        bail!("slide XML ended before all elements closed");
    }
    // Other formatted readers can show the portion of an incomplete part that was read.
    while stack.len() > 1 {
        let done = stack.pop().unwrap_or_default();
        if let Some(parent) = stack.last_mut() {
            parent.children.push(Node::Element(done));
        }
    }
    // The part's top element, such as `w:document`.
    let root = stack.pop().unwrap_or_default();
    Ok(root
        .children
        .into_iter()
        .find_map(|n| match n {
            Node::Element(e) => Some(e),
            Node::Text(_) => None,
        })
        .unwrap_or_default())
}

fn push_text(stack: &mut [Element], text: &str) {
    if let Some(e) = stack.last_mut() {
        match e.children.last_mut() {
            Some(Node::Text(t)) => t.push_str(text),
            _ => e.children.push(Node::Text(text.to_string())),
        }
    }
}

/// The text an element holds directly.
fn own_text(e: &Element) -> String {
    e.children
        .iter()
        .filter_map(|n| match n {
            Node::Text(t) => Some(t.as_str()),
            Node::Element(_) => None,
        })
        .collect()
}

// ---------- styles and numbering ----------

/// What the paragraph styles of `word/styles.xml` say about headings and lists.
#[derive(Default)]
struct Styles {
    by_id: HashMap<String, Style>,
}

#[derive(Default)]
struct Style {
    based_on: Option<String>,
    /// The heading level its name or outline level gives, from 1.
    level: Option<usize>,
    /// The list it puts its paragraphs in, with the list level.
    numbering: Option<(String, usize)>,
}

impl Styles {
    fn read(root: &Element) -> Styles {
        let mut by_id = HashMap::new();
        for s in root.elements().filter(|e| e.is(W, "style")) {
            if s.attr("type").is_some_and(|t| t != "paragraph") {
                continue;
            }
            let Some(id) = s.attr("styleId") else {
                continue;
            };
            let name = s.val("name").unwrap_or("").to_ascii_lowercase();
            let level = if name == "title" {
                Some(1)
            } else if let Some(n) = name.strip_prefix("heading ") {
                n.trim().parse().ok().filter(|n| (1..=6).contains(n))
            } else {
                s.child(W, "pPr").and_then(outline_level)
            };
            let numbering = s.child(W, "pPr").and_then(list_of);
            by_id.insert(
                id.to_string(),
                Style {
                    based_on: s.val("basedOn").map(str::to_string),
                    level,
                    numbering,
                },
            );
        }
        Styles { by_id }
    }

    /// The first thing `get` finds in style `id` or the styles it is based on.
    fn find<T>(&self, id: &str, get: impl Fn(&Style) -> Option<T>) -> Option<T> {
        let mut id = id;
        for _ in 0..MAX_BASED_ON {
            let style = self.by_id.get(id)?;
            if let Some(found) = get(style) {
                return Some(found);
            }
            id = style.based_on.as_deref()?;
        }
        None
    }
}

/// The heading level an outline level in paragraph properties gives, from 1.
fn outline_level(ppr: &Element) -> Option<usize> {
    ppr.number("outlineLvl").filter(|&l| l < 6).map(|l| l + 1)
}

/// The list and list level of paragraph properties.
fn list_of(ppr: &Element) -> Option<(String, usize)> {
    let num = ppr.child(W, "numPr")?;
    let id = num.val("numId")?.to_string();
    // Number 0 takes a paragraph out of the list its style puts it in.
    (id != "0").then(|| (id, num.number("ilvl").unwrap_or(0).min(8)))
}

/// The lists of `word/numbering.xml`: for each list, whether each level is numbered and where
/// it starts.
#[derive(Default)]
struct Numbering {
    lists: HashMap<String, Vec<(bool, u64)>>,
}

impl Numbering {
    fn read(root: &Element) -> Numbering {
        let mut abstracts: HashMap<&str, Vec<(bool, u64)>> = HashMap::new();
        for a in root.elements().filter(|e| e.is(W, "abstractNum")) {
            let mut levels = vec![(false, 1); 9];
            for l in a.elements().filter(|e| e.is(W, "lvl")) {
                let Some(k) = l.attr("ilvl").and_then(|v| v.parse::<usize>().ok()) else {
                    continue;
                };
                if let Some(level) = levels.get_mut(k) {
                    let format = l.val("numFmt").unwrap_or("bullet");
                    let start = l.val("start").and_then(|v| v.parse().ok()).unwrap_or(1);
                    *level = (!matches!(format, "bullet" | "none" | ""), start);
                }
            }
            if let Some(id) = a.attr("abstractNumId") {
                abstracts.insert(id, levels);
            }
        }
        let mut lists = HashMap::new();
        for n in root.elements().filter(|e| e.is(W, "num")) {
            if let (Some(id), Some(levels)) = (
                n.attr("numId"),
                n.val("abstractNumId").and_then(|a| abstracts.get(a)),
            ) {
                lists.insert(id.to_string(), levels.clone());
            }
        }
        Numbering { lists }
    }
}

// ---------- the document ----------

/// How a run of text is shown.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct Format {
    bold: bool,
    italic: bool,
    strike: bool,
}

/// A piece of a paragraph: text in a format, or Markdown written as it is.
enum Piece {
    Text(Format, String),
    Markdown(String),
    Break,
}

struct Reader<'a> {
    path: &'a Path,
    cancel: Option<&'a AtomicBool>,
    styles: Styles,
    numbering: Numbering,
    /// What each relationship of the document leads to.
    links: HashMap<String, String>,
    /// The number each list level got last, by list.
    counters: HashMap<String, Vec<u64>>,
    /// How each image is shown, by relationship and description.
    images: HashMap<(String, Option<String>), String>,
    /// The fingerprint of each picture read, by part.
    prints: HashMap<String, Option<String>>,
    /// The description of the drawing being read.
    described: Option<String>,
    blocks: Vec<Block>,
    /// The length of the blocks so far, kept within what a text reading would read.
    size: usize,
    /// Whether some of the document was left out to keep within that.
    cut: bool,
}

impl Reader<'_> {
    fn emit(&mut self, depth: usize, text: String) {
        if text.trim().is_empty() {
            return;
        }
        if self.size > MAX_OUTPUT {
            self.cut = true;
            return;
        }
        self.size += text.len();
        self.blocks.push(Block { depth, text });
    }

    /// The paragraphs and tables of `e`, such as the body, a content control or a text box.
    fn blocks_of(&mut self, e: &Element, depth: usize) -> Result<()> {
        if depth > MAX_DEPTH {
            return Ok(());
        }
        for child in e.elements() {
            check(self.cancel)?;
            match (&*child.ns, child.name.as_str()) {
                (W, "p") => self.paragraph(child)?,
                (W, "tbl") => {
                    let text = self.table(child)?;
                    self.emit(0, text);
                }
                (W, "sectPr" | "del" | "moveFrom") => {}
                _ => self.blocks_of(child, depth + 1)?,
            }
        }
        Ok(())
    }

    fn paragraph(&mut self, p: &Element) -> Result<()> {
        let ppr = p.child(W, "pPr");
        let style = ppr.and_then(|ppr| ppr.val("pStyle")).unwrap_or("Normal");
        let level = ppr
            .and_then(outline_level)
            .or_else(|| self.styles.find(style, |s| s.level));
        let list = ppr
            .and_then(list_of)
            .or_else(|| self.styles.find(style, |s| s.numbering.clone()));
        let mut pieces = Vec::new();
        let mut boxes = Vec::new();
        self.inline(p, Format::default(), &mut pieces, &mut boxes, 0);
        let breaks = level.is_none() && list.is_none();
        let text = markdown(&pieces, breaks);
        if let Some(level) = level {
            if !text.is_empty() {
                self.emit(0, format!("{} {}", "#".repeat(level), text));
            }
        } else if let Some((id, ilvl)) = list.filter(|_| !text.is_empty()) {
            let marker = self.list_marker(&id, ilvl);
            self.emit(ilvl, format!("{marker} {text}"));
        } else {
            let text: Vec<String> = text.split('\n').map(escape_line_start).collect();
            self.emit(0, text.join("\n"));
        }
        // A text box's paragraphs follow the paragraph it is drawn in.
        for b in boxes {
            self.blocks_of(b, 1)?;
        }
        Ok(())
    }

    /// `- ` for a bulleted list item, its number for a numbered one, counting on from the
    /// item before it in the same list and level.
    fn list_marker(&mut self, id: &str, ilvl: usize) -> String {
        let levels = self.numbering.lists.get(id);
        let (numbered, start) = levels
            .and_then(|l| l.get(ilvl).copied())
            .unwrap_or((false, 1));
        let counters = self
            .counters
            .entry(id.to_string())
            .or_insert_with(|| vec![0; 9]);
        // A deeper level starts again under each item above it.
        for (k, c) in counters.iter_mut().enumerate().skip(ilvl + 1) {
            *c = levels
                .and_then(|l| l.get(k))
                .map_or(0, |&(_, s)| s.saturating_sub(1));
        }
        if counters[ilvl] == 0 {
            counters[ilvl] = start.saturating_sub(1);
        }
        counters[ilvl] += 1;
        if numbered {
            format!("{}.", counters[ilvl])
        } else {
            "-".to_string()
        }
    }

    /// The pieces of text within `e`: runs and what holds runs, such as links, inserted text
    /// and fields. Deleted text and field codes are left out. Text boxes are put in `boxes`.
    fn inline<'e>(
        &mut self,
        e: &'e Element,
        format: Format,
        out: &mut Vec<Piece>,
        boxes: &mut Vec<&'e Element>,
        depth: usize,
    ) {
        if depth > MAX_DEPTH {
            return;
        }
        for child in e.elements() {
            if &*child.ns != W {
                if child.name == "docPr" {
                    // The description of the drawing whose picture follows.
                    self.described = child
                        .attr("descr")
                        .filter(|d| !d.trim().is_empty())
                        .or_else(|| child.attr("title"))
                        .map(str::to_string);
                    continue;
                }
                if child.name == "blip" || child.name == "imagedata" {
                    if let Some(image) = self.image(child) {
                        out.push(Piece::Markdown(image));
                    }
                    continue;
                }
                self.inline(child, format, out, boxes, depth + 1);
                continue;
            }
            match child.name.as_str() {
                "r" => {
                    let mut f = format;
                    if let Some(rpr) = child.child(W, "rPr") {
                        f.bold |= rpr.on("b");
                        f.italic |= rpr.on("i");
                        f.strike |= rpr.on("strike") || rpr.on("dstrike");
                    }
                    self.run(child, f, out, boxes, depth + 1);
                }
                "hyperlink" => {
                    let mut inner = Vec::new();
                    self.inline(child, format, &mut inner, boxes, depth + 1);
                    let text = markdown(&inner, false);
                    let url = child
                        .attr("id")
                        .and_then(|id| self.links.get(id))
                        .filter(|url| url.contains(':'));
                    match url {
                        Some(url) if !text.is_empty() => {
                            out.push(Piece::Markdown(format!("[{text}]({})", destination(url))))
                        }
                        _ => out.push(Piece::Markdown(text)),
                    }
                }
                "pPr" | "rPr" | "del" | "moveFrom" | "instrText" | "delText"
                | "commentReference" | "footnoteReference" | "endnoteReference" => {}
                "txbxContent" => boxes.push(child),
                _ => self.inline(child, format, out, boxes, depth + 1),
            }
        }
    }

    fn run<'e>(
        &mut self,
        r: &'e Element,
        format: Format,
        out: &mut Vec<Piece>,
        boxes: &mut Vec<&'e Element>,
        depth: usize,
    ) {
        for child in r.elements() {
            if &*child.ns != W {
                self.inline(child, format, out, boxes, depth + 1);
                continue;
            }
            match child.name.as_str() {
                "t" => out.push(Piece::Text(format, own_text(child))),
                "tab" | "ptab" => out.push(Piece::Text(format, " ".into())),
                "br" | "cr" => out.push(Piece::Break),
                "noBreakHyphen" => out.push(Piece::Text(format, "-".into())),
                "sym" => {
                    let c = child
                        .attr("char")
                        .and_then(|c| u32::from_str_radix(c, 16).ok())
                        .and_then(char::from_u32);
                    if let Some(c) = c {
                        out.push(Piece::Text(format, c.to_string()));
                    }
                }
                "drawing" | "pict" | "object" => self.inline(child, format, out, boxes, depth + 1),
                _ => {}
            }
        }
    }

    /// An image as its description and a short fingerprint of its picture, so that a changed
    /// picture shows as a change even where its description is the same. The description is
    /// on the drawing the picture reference `blip` is in, or, drawn the older way, on the
    /// image data itself.
    fn image(&mut self, blip: &Element) -> Option<String> {
        let described = self
            .described
            .take()
            .or_else(|| blip.attr("title").map(str::to_string));
        let id = blip.attr("embed").or_else(|| blip.attr("id"))?.to_string();
        let key = (id.clone(), described.clone());
        if let Some(found) = self.images.get(&key) {
            return Some(found.clone());
        }
        let target = self.links.get(&id)?.clone();
        let name = target.rsplit('/').next().unwrap_or(&target).to_string();
        let print = if target.contains("://") {
            None
        } else {
            part_name("word", &target).and_then(|p| {
                let path = self.path;
                self.prints
                    .entry(p)
                    .or_insert_with_key(|p| {
                        optional_part(path, p)
                            .ok()
                            .flatten()
                            .map(|bytes| fingerprint(&bytes))
                    })
                    .clone()
            })
        };
        let label = described.filter(|d| !d.trim().is_empty());
        let shown = image_markdown(label.as_deref(), print.as_deref().or(Some(&name)));
        self.images.insert(key, shown.clone());
        Some(shown)
    }

    /// A table as a Markdown pipe table with a cell for every column of every row; see the
    /// module notes for how merged cells are written. Text in a cell is on one line.
    fn table(&mut self, tbl: &Element) -> Result<String> {
        let mut rows: Vec<Vec<String>> = Vec::new();
        let (mut cells, mut size) = (0usize, 0usize);
        let room = MAX_OUTPUT.saturating_sub(self.size);
        for tr in rows_of(tbl) {
            check(self.cancel)?;
            if cells >= MAX_TABLE_CELLS || size > room {
                self.cut = true;
                break;
            }
            let mut row = Vec::new();
            let trpr = tr.child(W, "trPr");
            for _ in 0..trpr
                .and_then(|p| p.number("gridBefore"))
                .unwrap_or(0)
                .min(64)
            {
                row.push(String::new());
            }
            for tc in cells_of(tr) {
                if row.len() >= MAX_SHEET_COLUMNS {
                    break;
                }
                let tcpr = tc.child(W, "tcPr");
                let span = tcpr
                    .and_then(|p| p.number("gridSpan"))
                    .unwrap_or(1)
                    .clamp(1, 64);
                let continues = |name: &str| {
                    tcpr.and_then(|p| p.child(W, name))
                        .is_some_and(|m| m.attr("val").is_none_or(|v| v == "continue"))
                };
                let text = if continues("vMerge") && !rows.is_empty() {
                    COVERED_ABOVE.to_string()
                } else if continues("hMerge") && !row.is_empty() {
                    COVERED_LEFT.to_string()
                } else {
                    escape_cell(&self.cell_text(tc))
                };
                row.push(text);
                for _ in 1..span {
                    row.push(COVERED_LEFT.to_string());
                }
            }
            for _ in 0..trpr
                .and_then(|p| p.number("gridAfter"))
                .unwrap_or(0)
                .min(64)
            {
                row.push(String::new());
            }
            row.truncate(MAX_SHEET_COLUMNS);
            cells += row.len();
            size += row.iter().map(String::len).sum::<usize>();
            rows.push(row);
        }
        Ok(pipe_table(&rows))
    }

    /// The text of a cell on one line: its paragraphs, list items and tables one after another.
    fn cell_text(&mut self, tc: &Element) -> String {
        let mut parts = Vec::new();
        // Every paragraph under the cell, those of tables and text boxes in it included; the
        // paragraph a text box is drawn in leaves the box's words to its own paragraphs.
        for e in tc.descendants() {
            if e.is(W, "p") {
                let mut pieces = Vec::new();
                let mut boxes = Vec::new();
                self.inline(e, Format::default(), &mut pieces, &mut boxes, 0);
                let text = markdown(&pieces, false);
                if !text.is_empty() {
                    parts.push(text);
                }
            }
        }
        parts.join(" ")
    }
}

/// The rows of a table, also those inside content controls; never those of a table in a cell.
fn rows_of(tbl: &Element) -> Vec<&Element> {
    let mut out = Vec::new();
    rows_into(tbl, &mut out, 0);
    out
}

fn rows_into<'e>(e: &'e Element, out: &mut Vec<&'e Element>, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    for c in e.elements() {
        if c.is(W, "tr") {
            out.push(c);
        } else if c.is(W, "sdt") || c.is(W, "sdtContent") || c.is(W, "customXml") {
            rows_into(c, out, depth + 1);
        }
    }
}

/// The cells of a row, also those inside content controls.
fn cells_of(tr: &Element) -> Vec<&Element> {
    let mut out = Vec::new();
    for e in tr.elements() {
        if e.is(W, "tc") {
            out.push(e);
        } else if e.is(W, "sdt") || e.is(W, "customXml") {
            for d in e.elements() {
                if d.is(W, "sdtContent") {
                    out.extend(d.elements().filter(|c| c.is(W, "tc")));
                } else if d.is(W, "tc") {
                    out.push(d);
                }
            }
        }
    }
    out
}

/// The first 8 hexadecimal digits of the SHA-256 of `bytes`.
pub(super) fn fingerprint(bytes: &[u8]) -> String {
    digest_hex(bytes).chars().take(8).collect()
}

/// The SHA-256 of `bytes` as lowercase hex, for naming cached slide pictures uniquely.
fn digest_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    crate::core::fsutil::hex(&sha2::Sha256::digest(bytes))
}

/// How an image is shown: slanted, with its description and what tells its picture apart,
/// such as its fingerprint. A Word document's image gives its file name only when its picture
/// cannot be read, since Word renames the pictures of a document whenever it saves it.
fn image_markdown(description: Option<&str>, print: Option<&str>) -> String {
    let mut text = String::from("Image");
    if let Some(d) = description {
        text.push_str(": ");
        text.push_str(&d.split_whitespace().collect::<Vec<_>>().join(" "));
    }
    if let Some(print) = print {
        text.push_str(" (");
        text.push_str(print);
        text.push(')');
    }
    format!("*{}*", escape(&text))
}

/// Text with the characters Markdown would read as formatting escaped.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if escapes(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The Markdown of a paragraph's pieces: neighbouring text in the same format joined, so that
/// its marks are written once, with the spaces at its ends outside them. Line breaks are
/// written as Markdown line breaks when `breaks` is set, otherwise as spaces.
fn markdown(pieces: &[Piece], breaks: bool) -> String {
    let mut out = String::new();
    let mut run: Option<(Format, String)> = None;
    let flush = |out: &mut String, run: &mut Option<(Format, String)>| {
        if let Some((f, text)) = run.take() {
            out.push_str(&formatted(f, &text));
        }
    };
    for piece in pieces {
        match piece {
            Piece::Text(f, t) => match &mut run {
                Some((rf, text)) if rf == f => text.push_str(t),
                _ => {
                    flush(&mut out, &mut run);
                    run = Some((*f, t.clone()));
                }
            },
            Piece::Markdown(m) => {
                flush(&mut out, &mut run);
                out.push_str(m);
            }
            Piece::Break => {
                flush(&mut out, &mut run);
                if breaks {
                    let end = out.trim_end_matches(' ').len();
                    out.truncate(end);
                    if !out.is_empty() && !out.ends_with("\\\n") {
                        out.push_str("\\\n");
                    }
                } else {
                    out.push(' ');
                }
            }
        }
    }
    flush(&mut out, &mut run);
    // A line break inside a piece of text, as some files keep in their words, is a space too
    // where breaks are not kept, so that it cannot split a table row or a heading.
    let mut text = out
        .split('\n')
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join(if breaks { "\n" } else { " " });
    // A break at the end: the `\` of a hard break, not one of an escaped `\\`.
    loop {
        let backslashes = text.len() - text.trim_end_matches('\\').len();
        if text.ends_with('\n') || backslashes % 2 == 1 {
            text.pop();
        } else {
            break;
        }
    }
    text.truncate(text.trim_end().len());
    text
}

/// `text` in format `f`, with its marks inside the spaces at its ends.
fn formatted(f: Format, text: &str) -> String {
    let core = text.trim();
    if core.is_empty() {
        return text.to_string();
    }
    let lead = &text[..text.len() - text.trim_start().len()];
    let trail = &text[text.trim_end().len()..];
    let mut marks = String::new();
    if f.strike {
        marks.push_str("~~");
    }
    if f.bold {
        marks.push_str("**");
    }
    if f.italic {
        marks.push('*');
    }
    let closing: String = marks.chars().rev().collect();
    format!("{lead}{marks}{}{closing}{trail}", escape(core))
}

/// Rows of Markdown cells as a pipe table, every row as wide as the widest, the first row the
/// header; the rows past [`MAX_TABLE_CELLS`] cells are left out.
fn pipe_table(rows: &[Vec<String>]) -> String {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if cols == 0 {
        return String::new();
    }
    let rows = &rows[..rows.len().min(MAX_TABLE_CELLS / cols).max(1)];
    let line = |cells: &mut dyn Iterator<Item = &str>| {
        let mut s = String::from("|");
        for c in cells {
            s.push(' ');
            s.push_str(c);
            s.push_str(" |");
        }
        s
    };
    let mut out = Vec::with_capacity(rows.len() + 1);
    for (i, r) in rows.iter().enumerate() {
        out.push(line(
            &mut (0..cols).map(|k| r.get(k).map_or("", String::as_str)),
        ));
        if i == 0 {
            out.push(line(&mut (0..cols).map(|_| "---")));
        }
    }
    out.join("\n")
}

// ---------- workbooks ----------

const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const DRAWINGML: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";

/// The most rows and columns of a sheet shown as a table; a sheet larger than this is cut off.
const MAX_SHEET_ROWS: usize = 100_000;
const MAX_SHEET_COLUMNS: usize = 1_024;
/// The most decimals a number format shows; a spreadsheet shows at most 30.
const MAX_DECIMALS: usize = 30;

/// The blocks of the workbook at `path`: for each sheet a heading, its cells as a table, with
/// merged cells written as markers and numbers shown in their number formats, and the pictures
/// placed on it, each with the cell it is placed at.
pub fn xlsx_blocks(path: &Path, cancel: Option<&AtomicBool>) -> Result<Vec<Block>> {
    let workbook = parse(&part(path, "xl/workbook.xml")?, cancel)?;
    let (formats, date1904) = number_formats(path, cancel)?;
    let targets: HashMap<String, String> =
        relationships(&optional_part(path, "xl/_rels/workbook.xml.rels")?.unwrap_or_default())
            .into_iter()
            .collect();
    let shared = match optional_part(path, "xl/sharedStrings.xml")? {
        Some(xml) => shared_strings(&xml)?,
        None => Vec::new(),
    };
    let book = Book {
        path,
        cancel,
        shared,
        formats,
        date1904,
        prints: RefCell::default(),
    };
    let mut blocks = Vec::new();
    let mut size = 0;
    let mut cut = false;
    let sheets = workbook
        .child(SHEET_NS, "sheets")
        .map(|s| s.elements().filter(|e| e.is(SHEET_NS, "sheet")).collect())
        .unwrap_or_else(Vec::new);
    if sheets.is_empty() {
        bail!("the workbook lists no sheets");
    }
    for sheet in sheets {
        check(cancel)?;
        if size > MAX_OUTPUT {
            cut = true;
            break;
        }
        let name = sheet.attr("name").unwrap_or("");
        let Some(target) = sheet
            .attr("id")
            .and_then(|id| targets.get(id))
            .and_then(|t| part_name("xl", t))
        else {
            continue;
        };
        let Some(xml) = optional_part(path, &target)? else {
            continue;
        };
        let heading = crate::i18n::trf("label.sheet", &[("name", name.to_string())]);
        let root = parse(&xml, cancel)?;
        let (table, table_cut) = book.table(&root, MAX_OUTPUT.saturating_sub(size))?;
        cut |= table_cut;
        let mut add = |text: String| {
            size += text.len();
            blocks.push(Block { depth: 0, text });
        };
        add(format!("## {}", escape(heading.trim())));
        if !table.is_empty() {
            add(table);
        }
        for picture in book.pictures(&root, &target)? {
            add(picture);
        }
    }
    Ok(with_cut_note(blocks, cut))
}

/// What the cells of every sheet of a workbook are read with.
struct Book<'a> {
    path: &'a Path,
    cancel: Option<&'a AtomicBool>,
    shared: Vec<String>,
    formats: NumberFormats,
    date1904: bool,
    /// The fingerprint of each picture read, by part.
    prints: RefCell<HashMap<String, Option<String>>>,
}

/// A cell's reference, such as `B12`, from its row and column counting from zero.
fn cell_name(row: usize, col: usize) -> String {
    let mut letters = String::new();
    let mut n = col + 1;
    while n > 0 {
        let r = (n - 1) % 26;
        letters.insert(0, (b'A' + r as u8) as char);
        n = (n - 1) / 26;
    }
    format!("{letters}{}", row + 1)
}

impl Book<'_> {
    /// A sheet's cells as a pipe table: every row from the first to the last that holds a value
    /// or a merged cell, and every column likewise, within [`MAX_TABLE_CELLS`] cells and
    /// `room` bytes of text. Also says whether some of the sheet was left out to keep within
    /// them.
    fn table(&self, root: &Element, room: usize) -> Result<(String, bool)> {
        let mut cells: Vec<(usize, usize, String)> = Vec::new();
        let (mut used, mut cut) = (0usize, false);
        if let Some(data) = root.child(SHEET_NS, "sheetData") {
            let mut next_row = 0usize;
            for row in data.elements().filter(|e| e.is(SHEET_NS, "row")) {
                check(self.cancel)?;
                if used > room {
                    cut = true;
                    break;
                }
                let r = row
                    .attr("r")
                    .and_then(|r| r.trim().parse::<usize>().ok())
                    .and_then(|r| r.checked_sub(1))
                    .unwrap_or(next_row);
                next_row = r + 1;
                if r >= MAX_SHEET_ROWS {
                    break;
                }
                let mut next_col = 0usize;
                for c in row.elements().filter(|e| e.is(SHEET_NS, "c")) {
                    let k = c.attr("r").and_then(cell_at).map_or(next_col, |(_, k)| k);
                    next_col = k + 1;
                    if k >= MAX_SHEET_COLUMNS {
                        continue;
                    }
                    let text = self.value(c);
                    if !text.is_empty() {
                        used += text.len() + 4;
                        cells.push((r, k, text));
                    }
                }
            }
        }
        let merges: Vec<((usize, usize), (usize, usize))> = root
            .child(SHEET_NS, "mergeCells")
            .map(|m| {
                m.elements()
                    .filter(|e| e.is(SHEET_NS, "mergeCell"))
                    .filter_map(|e| {
                        let range = super::MergeRange::parse(e.attr("ref")?)?;
                        let top = range.first;
                        let end = (
                            range.last.0.min(MAX_SHEET_ROWS - 1),
                            range.last.1.min(MAX_SHEET_COLUMNS - 1),
                        );
                        (top.0 <= end.0 && top.1 <= end.1).then_some((top, end))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let rows = cells
            .iter()
            .map(|c| c.0)
            .chain(merges.iter().map(|m| m.1 .0))
            .max();
        let cols = cells
            .iter()
            .map(|c| c.1)
            .chain(merges.iter().map(|m| m.1 .1))
            .max();
        let (Some(mut rows), Some(cols)) = (rows, cols) else {
            return Ok((String::new(), cut));
        };
        // The rows past the most cells a table may have are left out, merged areas too.
        let most = (MAX_TABLE_CELLS / (cols + 1)).saturating_sub(1);
        if rows > most {
            rows = most;
            cut = true;
        }
        let mut grid = vec![vec![String::new(); cols + 1]; rows + 1];
        for (r, k, text) in cells {
            if r <= rows {
                grid[r][k] = escape_cell(&escape(&text).replace('\n', " "));
            }
        }
        // Overlapping merges could mark the grid many times over; past twice its cells, the
        // rest are left unmarked.
        let mut marked = 0usize;
        for ((r0, c0), (r1, c1)) in merges {
            check(self.cancel)?;
            if r0 > rows {
                continue;
            }
            let r1 = r1.min(rows);
            marked += (r1 - r0 + 1) * (c1 - c0 + 1);
            if marked > 2 * MAX_TABLE_CELLS {
                cut = true;
                break;
            }
            for (r, row) in grid.iter_mut().enumerate().take(r1 + 1).skip(r0) {
                for (k, cell) in row.iter_mut().enumerate().take(c1 + 1).skip(c0) {
                    if (r, k) == (r0, c0) {
                        continue;
                    }
                    *cell = if k == c0 { COVERED_ABOVE } else { COVERED_LEFT }.to_string();
                }
            }
        }
        Ok((pipe_table(&collapse_blank_rows(grid)), cut))
    }

    /// What a cell shows: its value, a shared or inline string, a truth value, an error, or a
    /// number in the cell's number format. A formula shows the result it was saved with.
    fn value(&self, c: &Element) -> String {
        let v = c.child(SHEET_NS, "v").map(own_text).unwrap_or_default();
        match c.attr("t").unwrap_or("n") {
            "s" => v
                .trim()
                .parse::<usize>()
                .ok()
                .and_then(|i| self.shared.get(i).cloned())
                .unwrap_or_default(),
            "inlineStr" => c
                .child(SHEET_NS, "is")
                .map(inline_string)
                .unwrap_or_default(),
            "b" => if v.trim() == "1" { "TRUE" } else { "FALSE" }.to_string(),
            "n" => {
                let style = c.attr("s").and_then(|s| s.parse().ok()).unwrap_or(0);
                self.formats.show(&v, style, self.date1904)
            }
            _ => v,
        }
    }

    /// The pictures placed on the sheet `root` of the part `target`, each as its description,
    /// the cell its top left corner is in and a fingerprint of the picture.
    fn pictures(&self, root: &Element, target: &str) -> Result<Vec<String>> {
        let Some(id) = root.child(SHEET_NS, "drawing").and_then(|d| d.attr("id")) else {
            return Ok(Vec::new());
        };
        let (folder, file) = target.rsplit_once('/').unwrap_or(("", target));
        let rels = |folder: &str, file: &str| -> HashMap<String, String> {
            optional_part(self.path, &format!("{folder}/_rels/{file}.rels"))
                .ok()
                .flatten()
                .map(|xml| relationships(&xml).into_iter().collect())
                .unwrap_or_default()
        };
        let Some(drawing) = rels(folder, file)
            .get(id)
            .and_then(|t| part_name(folder, t))
        else {
            return Ok(Vec::new());
        };
        let Some(xml) = optional_part(self.path, &drawing).ok().flatten() else {
            return Ok(Vec::new());
        };
        check(self.cancel)?;
        let Ok(tree) = parse(&xml, self.cancel) else {
            check(self.cancel)?;
            return Ok(Vec::new());
        };
        let (dfolder, dfile) = drawing.rsplit_once('/').unwrap_or(("", &drawing));
        let media = rels(dfolder, dfile);
        let mut out = Vec::new();
        for anchor in tree.elements() {
            if !matches!(
                anchor.name.as_str(),
                "twoCellAnchor" | "oneCellAnchor" | "absoluteAnchor"
            ) || &*anchor.ns != DRAWING
            {
                continue;
            }
            let at = anchor.child(DRAWING, "from").and_then(|f| {
                let n = |name: &str| {
                    f.child(DRAWING, name)
                        .and_then(|e| own_text(e).trim().parse::<usize>().ok())
                };
                Some(cell_name(n("row")?, n("col")?))
            });
            for pic in anchor
                .descendants()
                .into_iter()
                .filter(|e| e.is(DRAWING, "pic"))
            {
                check(self.cancel)?;
                let described = pic
                    .descendants()
                    .into_iter()
                    .find(|e| e.is(DRAWING, "cNvPr"))
                    .and_then(|p| {
                        p.attr("descr")
                            .filter(|d| !d.trim().is_empty())
                            .or_else(|| p.attr("name"))
                    })
                    .map(str::to_string);
                let print = pic
                    .descendants()
                    .into_iter()
                    .find(|e| e.is(DRAWINGML, "blip"))
                    .and_then(|b| b.attr("embed"))
                    .and_then(|id| media.get(id))
                    .and_then(|t| part_name(dfolder, t))
                    .and_then(|p| {
                        self.prints
                            .borrow_mut()
                            .entry(p)
                            .or_insert_with_key(|p| {
                                optional_part(self.path, p)
                                    .ok()
                                    .flatten()
                                    .map(|bytes| fingerprint(&bytes))
                            })
                            .clone()
                    });
                let mut text = String::from("Image");
                if let Some(d) = described {
                    text.push_str(": ");
                    text.push_str(&d.split_whitespace().collect::<Vec<_>>().join(" "));
                }
                if let Some(at) = &at {
                    text.push_str(" at ");
                    text.push_str(at);
                }
                if let Some(p) = print {
                    text.push_str(&format!(" ({p})"));
                }
                out.push(format!("*{}*", escape(&text)));
            }
        }
        Ok(out)
    }
}

/// The fewest blank rows in a row that are shown as one row saying how many there are.
const BLANK_RUN: usize = 3;

/// `grid` with each run of [`BLANK_RUN`] or more rows without a value or a merged cell shown as
/// one row saying how many rows it stands for, so that a sheet with values far apart is not
/// shown as a long empty table, while a value that moved a row still shows as a change.
fn collapse_blank_rows(grid: Vec<Vec<String>>) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::with_capacity(grid.len());
    let mut blank: Vec<Vec<String>> = Vec::new();
    let flush = |out: &mut Vec<Vec<String>>, blank: &mut Vec<Vec<String>>| {
        if blank.len() >= BLANK_RUN {
            let mut row = vec![String::new(); blank[0].len()];
            let count = crate::i18n::trf("label.empty_rows", &[("count", blank.len().to_string())]);
            row[0] = format!("*{}*", escape(&format!("\u{22ef} {count}")));
            out.push(row);
            blank.clear();
        } else {
            out.append(blank);
        }
    };
    for row in grid {
        // The first row stays, since it is the table's header.
        if !out.is_empty() && row.iter().all(String::is_empty) {
            blank.push(row);
            continue;
        }
        flush(&mut out, &mut blank);
        out.push(row);
    }
    flush(&mut out, &mut blank);
    out
}

/// The words of an inline string `is`: its own text and that of its runs, not the readings of
/// its words (`rPh`).
fn inline_string(is: &Element) -> String {
    let mut out = String::new();
    for e in is.elements() {
        if e.is(SHEET_NS, "t") {
            out.push_str(&own_text(e));
        } else if e.is(SHEET_NS, "r") {
            for t in e.elements().filter(|t| t.is(SHEET_NS, "t")) {
                out.push_str(&own_text(t));
            }
        }
    }
    out
}

/// The number formats of the workbook at `path`, and whether it counts dates from 1904.
pub(super) fn number_formats(
    path: &Path,
    cancel: Option<&AtomicBool>,
) -> Result<(NumberFormats, bool)> {
    let workbook = parse(&part(path, "xl/workbook.xml")?, cancel)?;
    let date1904 = workbook
        .child(SHEET_NS, "workbookPr")
        .and_then(|p| p.attr("date1904"))
        .is_some_and(|v| v == "1" || v == "true");
    let formats = match optional_part(path, "xl/styles.xml")? {
        Some(xml) => NumberFormats::read(&parse(&xml, cancel)?),
        None => NumberFormats::default(),
    };
    Ok((formats, date1904))
}

/// Whether `xl/workbook.xml` has formulas calculated only when asked for, and whether it has them
/// all calculated when it is opened.
pub(super) fn calculation(xml: &[u8], cancel: Option<&AtomicBool>) -> Result<(bool, bool)> {
    let workbook = parse(xml, cancel)?;
    let settings = workbook.child(SHEET_NS, "calcPr");
    let setting = |name: &str| settings.and_then(|p| p.attr(name)).unwrap_or("");
    Ok((
        setting("calcMode") == "manual",
        matches!(setting("fullCalcOnLoad"), "1" | "true"),
    ))
}

/// The number formats of `xl/styles.xml`, by cell style.
#[derive(Default)]
pub(super) struct NumberFormats {
    /// The number format of each cell style.
    styles: Vec<u32>,
    /// The formats the workbook defines itself, by number.
    codes: HashMap<u32, String>,
}

impl NumberFormats {
    fn read(root: &Element) -> NumberFormats {
        let codes = root
            .child(SHEET_NS, "numFmts")
            .map(|n| {
                n.elements()
                    .filter(|e| e.is(SHEET_NS, "numFmt"))
                    .filter_map(|e| {
                        Some((
                            e.attr("numFmtId")?.parse().ok()?,
                            e.attr("formatCode")?.to_string(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let styles = root
            .child(SHEET_NS, "cellXfs")
            .map(|x| {
                x.elements()
                    .filter(|e| e.is(SHEET_NS, "xf"))
                    .map(|e| e.attr("numFmtId").and_then(|n| n.parse().ok()).unwrap_or(0))
                    .collect()
            })
            .unwrap_or_default();
        NumberFormats { styles, codes }
    }

    /// The number format of cell style `style`, or nothing for a cell without one.
    pub(super) fn code(&self, style: usize) -> Option<&str> {
        let id = self.styles.get(style).copied().unwrap_or(0);
        let own = self.codes.get(&id).map(String::as_str);
        own.or_else(|| builtin_format(id))
            .filter(|code| !code.eq_ignore_ascii_case("general"))
    }

    /// Whether cell style `style` shows numbers as dates or times.
    pub(super) fn is_date(&self, style: usize) -> bool {
        self.code(style).is_some_and(|code| {
            let first = split_sections(code).first().copied().unwrap_or("");
            is_date_pattern(&pattern_of(first).1.to_ascii_lowercase())
        })
    }

    /// The number `value` as a cell of style `style` shows it.
    pub(super) fn show(&self, value: &str, style: usize, date1904: bool) -> String {
        match (self.code(style), value.trim().parse::<f64>()) {
            (Some(code), Ok(n)) if n.is_finite() => {
                number_format(n, code, date1904, false).unwrap_or_else(|| value.trim().to_string())
            }
            _ => value.trim().to_string(),
        }
    }

    /// A date or time as [`Self::show`] has it, with what its format leaves out where there is
    /// any: a time of day, seconds, or parts of one.
    pub(super) fn stored_date(&self, value: &str, style: usize, date1904: bool) -> String {
        let number = value.trim().parse::<f64>().ok().filter(|n| n.is_finite());
        self.code(style)
            .zip(number)
            .and_then(|(code, n)| number_format(n, code, date1904, true))
            .unwrap_or_else(|| value.trim().to_string())
    }
}

/// The formats a workbook can use without defining them.
fn builtin_format(id: u32) -> Option<&'static str> {
    Some(match id {
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        9 => "0%",
        10 => "0.00%",
        11 | 48 => "0.00E+00",
        14 => "yyyy-mm-dd",
        15..=17 => "d-mmm-yy",
        18 | 20 => "h:mm",
        19 | 21 | 45..=47 => "h:mm:ss",
        22 => "yyyy-mm-dd h:mm",
        37 | 38 => "#,##0;(#,##0)",
        39 | 40 => "#,##0.00;(#,##0.00)",
        49 => "@",
        _ => return None,
    })
}

/// `n` shown in the number format `code`: dates and times in ISO form whatever order the code
/// puts their parts in, so that they read the same in every locale, and numbers with their
/// decimals, thousands separators, percent sign and the text around them. `None` for a format
/// that shows the number as it is. With `whole`, a date or time has all that is stored.
fn number_format(n: f64, code: &str, date1904: bool, whole: bool) -> Option<String> {
    let sections: Vec<&str> = split_sections(code);
    let (section, n) = match sections.get(1) {
        Some(negative) if n < 0.0 => (*negative, -n),
        _ => (sections.first().copied().unwrap_or(""), n),
    };
    let (literal_before, pattern, literal_after) = pattern_of(section);
    let lower = pattern.to_ascii_lowercase();
    if lower.trim().is_empty() || lower.contains("general") || lower.contains('@') {
        return None;
    }
    if is_date_pattern(&lower) {
        return date_time(n, &lower, date1904, whole);
    }
    let (body, percent) = match pattern.find('%') {
        Some(_) => (pattern.replace('%', ""), true),
        None => (pattern.clone(), false),
    };
    let value = if percent { n * 100.0 } else { n };
    let shown = if let Some(e) = body.to_ascii_uppercase().find('E') {
        let decimals = body[..e].split_once('.').map_or(0, |(_, d)| {
            d.chars().filter(|c| matches!(c, '0' | '#')).count()
        });
        let decimals = decimals.min(MAX_DECIMALS);
        let s = format!("{value:.decimals$E}");
        let (mantissa, exponent) = s.split_once('E').unwrap_or((&s, "0"));
        let exponent: i32 = exponent.parse().unwrap_or(0);
        format!(
            "{mantissa}E{}{:02}",
            if exponent < 0 { '-' } else { '+' },
            exponent.abs()
        )
    } else {
        let decimals = body.split_once('.').map_or(0, |(_, d)| {
            d.chars().filter(|c| matches!(c, '0' | '#' | '?')).count()
        });
        let decimals = decimals.min(MAX_DECIMALS);
        let grouped = body.split('.').next().unwrap_or("").contains(',');
        // Halves are rounded away from zero, as a spreadsheet rounds them.
        let scale = 10f64.powi(decimals.min(15) as i32);
        let s = format!("{:.decimals$}", (value * scale).round() / scale);
        if grouped {
            group_thousands(&s)
        } else {
            s
        }
    };
    let mut out = literal_before;
    out.push_str(&shown);
    if percent {
        out.push('%');
    }
    out.push_str(&literal_after);
    Some(out.trim().to_string())
}

/// The text that a section of a number format writes before the number, the section without any
/// text, and what it writes after.
fn pattern_of(section: &str) -> (String, String, String) {
    let mut literal_before = String::new();
    let mut literal_after = String::new();
    let mut pattern = String::new();
    let mut chars = section.chars().peekable();
    while let Some(c) = chars.next() {
        let literal = match c {
            '"' => {
                let mut s = String::new();
                for q in chars.by_ref() {
                    if q == '"' {
                        break;
                    }
                    s.push(q);
                }
                Some(s)
            }
            '\\' => chars.next().map(String::from),
            // Room as wide as the next character, and filling with it.
            '_' | '*' => {
                chars.next();
                None
            }
            '[' => {
                let mut s = String::new();
                for q in chars.by_ref() {
                    if q == ']' {
                        break;
                    }
                    s.push(q);
                }
                // An elapsed time, unlike a colour or locale, is part of the pattern.
                if matches!(
                    s.to_ascii_lowercase().as_str(),
                    "h" | "hh" | "m" | "mm" | "s" | "ss"
                ) {
                    pattern.push_str(&s);
                }
                None
            }
            // The sign of an exponent is part of the pattern.
            '-' | '+' if pattern.ends_with(['E', 'e']) => {
                pattern.push(c);
                None
            }
            '$' | '-' | '+' | '(' | ')' | ' ' | ':' | '/' => Some(c.to_string()),
            _ => {
                pattern.push(c);
                None
            }
        };
        if let Some(l) = literal {
            if pattern
                .chars()
                .any(|p| p.is_ascii_alphanumeric() || p == '#')
            {
                literal_after.push_str(&l);
            } else {
                literal_before.push_str(&l);
            }
        }
    }
    (literal_before, pattern, literal_after)
}

/// Whether the pattern of a section, in lower case, shows a date or a time.
fn is_date_pattern(lower: &str) -> bool {
    !lower.contains("general")
        && !lower.contains('@')
        && (lower.contains(['y', 'd', 'h', 's'])
            || (lower.contains('m') && !lower.contains(['0', '#'])))
}

/// The sections of a number format, split at the `;` outside quotes.
fn split_sections(code: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut start, mut quoted, mut escaped) = (0, false, false);
    for (i, c) in code.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => quoted = !quoted,
            ';' if !quoted => {
                out.push(&code[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&code[start..]);
    out
}

/// `12345.6` as `12,345.6`.
fn group_thousands(s: &str) -> String {
    let (sign, rest) = s.strip_prefix('-').map_or(("", s), |r| ("-", r));
    let (int, frac) = rest
        .split_once('.')
        .map_or((rest, None), |(i, f)| (i, Some(f)));
    let mut grouped = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    match frac {
        Some(f) => format!("{sign}{grouped}.{f}"),
        None => format!("{sign}{grouped}"),
    }
}

/// The date and time serial number `n` stands for, in ISO form: the date when the format shows
/// one, the time when it shows one. With `whole`, also what the format does not show and is not
/// zero, down to the thousandths of a second that spreadsheet programs keep.
fn date_time(n: f64, pattern: &str, date1904: bool, whole: bool) -> Option<String> {
    if !(0.0..2_958_466.0).contains(&n) {
        return None;
    }
    let days = n.floor() as i64;
    // Thousandths of a second, of which only those of whole seconds are shown.
    let unit = if whole { 1 } else { 1000 };
    let parts = 86_400_000 / unit;
    let time = ((n - n.floor()) * parts as f64).round() as i64;
    let (days, time) = if time >= parts {
        (days + 1, 0)
    } else {
        (days, time * unit)
    };
    let (seconds, thousandths) = (time / 1000, time % 1000);
    // Serial 1 is 1900-01-01, and 60 the 29 February 1900 that never was.
    let base = if date1904 {
        chrono::NaiveDate::from_ymd_opt(1904, 1, 1)?
    } else if days < 60 {
        chrono::NaiveDate::from_ymd_opt(1899, 12, 31)?
    } else {
        chrono::NaiveDate::from_ymd_opt(1899, 12, 30)?
    };
    let date = base.checked_add_signed(chrono::Duration::days(days))?;
    let has_date =
        pattern.contains(['y', 'd']) || (pattern.contains('m') && !pattern.contains(['h', 's']));
    let has_time = pattern.contains(['h', 's']) || whole && time != 0;
    let mut out = String::new();
    if has_date {
        out.push_str(&date.format("%Y-%m-%d").to_string());
    }
    if has_time {
        if !out.is_empty() {
            out.push(' ');
        }
        let (h, m, s) = (
            seconds / 3600 + if has_date { 0 } else { days * 24 },
            seconds / 60 % 60,
            seconds % 60,
        );
        out.push_str(&format!("{h:02}:{m:02}"));
        if pattern.contains('s') || whole && time % 60_000 != 0 {
            out.push_str(&format!(":{s:02}"));
        }
        if thousandths != 0 {
            out.push_str(&format!(".{thousandths:03}"));
        }
    }
    Some(out)
}

// ---------- tagged PDF files ----------

/// The blocks of the tagged PDF file at `path`, read from the structure it is tagged with:
/// its headings, paragraphs, list items, tables with their merged cells, and figures with
/// their descriptions. Text drawn in a bold or slanted font keeps that format. A file that is
/// not tagged is read using its text positions. Returns whether the layout was inferred.
pub fn pdf_blocks(path: &Path, cancel: Option<&AtomicBool>) -> Result<(Vec<Block>, bool)> {
    let bytes = read_whole(path)?;
    let (tree, inferred) = pdf::structure(&bytes, cancel)?;
    let mut writer = Tagged {
        cancel,
        blocks: Vec::new(),
        size: 0,
        cut: false,
        sections: 0,
    };
    writer.block(&tree, 0, 0)?;
    if inferred && (writer.cut || writer.size > MAX_OUTPUT) {
        bail!("the PDF has too much formatted text to compare completely");
    }
    if writer.blocks.is_empty() {
        if inferred {
            let why = "the PDF has no extractable text for the formatted view";
            return Err(pdf::NoTextLayer(why.into()).into());
        }
        bail!("the PDF file is tagged, but its structure holds no text");
    }
    Ok((with_cut_note(writer.blocks, writer.cut), inferred))
}

/// What an element of a tagged file is read as.
#[derive(PartialEq, Eq)]
enum Role {
    /// Holds other blocks, such as the document or a section.
    Group,
    Heading(usize),
    List,
    Table,
    Figure,
    /// Text inside a block, such as a span, a link or a word in bold.
    Inline,
    /// A block of text.
    Paragraph,
    /// A type this does not know, which the file's role map does not say the standard type
    /// of: a group when it holds blocks, otherwise a paragraph.
    Unknown,
    /// Left out, as an artifact is.
    Hidden,
}

fn role_of(role: &str) -> Role {
    match role {
        "Document" | "DocumentFragment" | "Part" | "Art" | "Sect" | "Div" | "BlockQuote"
        | "NonStruct" | "Private" | "TOC" | "Index" | "Aside" | "Form" | "THead" | "TBody"
        | "TFoot" => Role::Group,
        "Title" => Role::Heading(1),
        // A heading whose level is how many sections it is in.
        "H" => Role::Heading(0),
        "H1" | "H2" | "H3" | "H4" | "H5" | "H6" => {
            Role::Heading((role.as_bytes()[1] - b'0') as usize)
        }
        "L" => Role::List,
        "Table" => Role::Table,
        "Figure" => Role::Figure,
        "Span" | "Link" | "Quote" | "Reference" | "Em" | "Strong" | "Lbl" | "Annot" | "Ruby"
        | "RB" | "RT" | "RP" | "Warichu" | "WT" | "WP" | "Sub" => Role::Inline,
        "Artifact" => Role::Hidden,
        "P" | "Caption" | "Note" | "Code" | "Formula" | "TOCI" | "BibEntry" | "FENote" | "LI"
        | "LBody" | "TR" | "TH" | "TD" => Role::Paragraph,
        _ => Role::Unknown,
    }
}

/// Whether `e` holds blocks, such as paragraphs, headings or tables, rather than only text.
fn holds_blocks(e: &pdf::Element) -> bool {
    e.kids.iter().any(|k| match k {
        pdf::Kid::Element(k) => !matches!(role_of(&k.role), Role::Inline | Role::Hidden),
        pdf::Kid::Text(_) => false,
    })
}

/// What an element is read as where blocks are written: a type this does not know is a group
/// when it holds blocks.
fn block_role_of(e: &pdf::Element) -> Role {
    match role_of(&e.role) {
        Role::Unknown if holds_blocks(e) => Role::Group,
        Role::Unknown => Role::Paragraph,
        role => role,
    }
}

/// Writing a tagged file's structure as blocks.
struct Tagged<'a> {
    cancel: Option<&'a AtomicBool>,
    blocks: Vec<Block>,
    size: usize,
    /// Whether some of the file was left out to keep within [`MAX_OUTPUT`].
    cut: bool,
    /// How many sections the element being written is in.
    sections: usize,
}

/// The pieces of text of a block being read, with the lists found in it.
#[derive(Default)]
struct Gathered<'e> {
    pieces: Vec<Piece>,
    lists: Vec<&'e pdf::Element>,
    /// Where the last text was drawn, so that a run on another line, or far along the same
    /// one, is written after a space.
    last: Option<Place>,
}

/// Where a run of text was drawn: its page, line, where it ends, how large it is and the
/// character it ends with.
#[derive(Clone, Copy)]
struct Place {
    page: usize,
    y: f64,
    end: f64,
    size: f64,
    last: Option<char>,
}

impl Place {
    fn of(run: &pdf::Run) -> Place {
        Place {
            page: run.page,
            y: run.y,
            end: run.end,
            size: run.size,
            last: run.text.chars().last(),
        }
    }

    /// Whether `next`, drawn after this, is set apart from it by a space. Chinese and Japanese
    /// are written without spaces, so text in them that goes on to the next line or page is
    /// not, nor is text in them spread apart along a justified line (see [`pdf::spaced`]).
    fn apart_from(&self, next: &pdf::Run) -> bool {
        let first = next.text.chars().next();
        if self.page != next.page || (self.y - next.y).abs() >= 1.0 {
            let unspaced = |c: Option<char>| c.is_some_and(pdf::is_unspaced);
            return !(unspaced(self.last) && unspaced(first));
        }
        pdf::spaced(
            self.last,
            first,
            next.x - self.end,
            self.size.max(next.size),
        )
    }
}

impl<'e> Gathered<'e> {
    fn text(&mut self, format: Format, runs: &[pdf::Run]) {
        for run in runs {
            if self.last.is_some_and(|last| last.apart_from(run)) {
                self.pieces.push(Piece::Text(format, " ".to_string()));
            }
            let f = Format {
                bold: format.bold || run.bold,
                italic: format.italic || run.italic,
                strike: false,
            };
            self.pieces.push(Piece::Text(f, run.text.clone()));
            self.last = Some(Place::of(run));
        }
    }

    /// Adds the text of `kids`, in `format`.
    fn kids(&mut self, kids: &'e [pdf::Kid], format: Format, depth: usize) {
        for kid in kids {
            match kid {
                pdf::Kid::Text(runs) => self.text(format, runs),
                pdf::Kid::Element(e) => self.element(e, format, depth + 1),
            }
        }
    }

    /// Adds the text of `e` and what is inside it.
    fn element(&mut self, e: &'e pdf::Element, format: Format, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        let role = role_of(&e.role);
        if role == Role::Hidden {
            return;
        }
        if role == Role::List {
            self.lists.push(e);
            return;
        }
        if role == Role::Figure {
            self.pieces.push(Piece::Text(format, " ".to_string()));
            self.pieces.push(Piece::Markdown(figure(e)));
            self.pieces.push(Piece::Text(format, " ".to_string()));
            return;
        }
        // Blocks inside the text, such as the paragraphs of a cell, are set apart by spaces.
        let apart = role != Role::Inline;
        if apart {
            self.pieces.push(Piece::Text(format, " ".to_string()));
        }
        let format = Format {
            bold: format.bold || e.role == "Strong",
            italic: format.italic || e.role == "Em",
            strike: false,
        };
        if let Some(actual) = &e.actual {
            self.pieces.push(Piece::Text(format, actual.clone()));
        } else if let Some(url) = e.link.as_deref().filter(|u| u.contains(':')) {
            let mut inner = Gathered {
                last: self.last,
                ..Default::default()
            };
            inner.kids(&e.kids, Format::default(), depth);
            self.lists.extend(inner.lists);
            self.last = inner.last;
            let text = markdown(&inner.pieces, false);
            if text.is_empty() {
                self.pieces.push(Piece::Text(format, url.to_string()));
            } else {
                self.pieces
                    .push(Piece::Markdown(format!("[{text}]({})", destination(url))));
            }
        } else {
            self.kids(&e.kids, format, depth);
        }
        if apart {
            self.pieces.push(Piece::Text(format, " ".to_string()));
        }
    }
}

/// A figure: slanted, with its description and the fingerprint of the picture drawn for it.
fn figure(e: &pdf::Element) -> String {
    let mut prints = Vec::new();
    images_of(e, &mut prints, 0);
    let prints = Some(prints.join(", ")).filter(|p| !p.is_empty());
    image_markdown(e.alt.as_deref().or(e.actual.as_deref()), prints.as_deref())
}

fn images_of(e: &pdf::Element, out: &mut Vec<String>, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    for print in &e.images {
        if !out.contains(print) {
            out.push(print.clone());
        }
    }
    for kid in &e.kids {
        if let pdf::Kid::Element(k) = kid {
            images_of(k, out, depth + 1);
        }
    }
}

impl Tagged<'_> {
    fn emit(&mut self, depth: usize, text: String) {
        if text.trim().is_empty() {
            return;
        }
        if self.size > MAX_OUTPUT {
            self.cut = true;
            return;
        }
        self.size += text.len();
        self.blocks.push(Block { depth, text });
    }

    /// Writes `e` as blocks; `list` is how many list items it is in.
    fn block(&mut self, e: &pdf::Element, list: usize, depth: usize) -> Result<()> {
        check(self.cancel)?;
        if depth > MAX_DEPTH {
            return Ok(());
        }
        match block_role_of(e) {
            Role::Hidden => {}
            Role::Group => {
                let section = e.role == "Sect";
                self.sections += usize::from(section);
                // Text directly in a group, and its inline elements, are read as paragraphs,
                // as many neighbours as there are together.
                let mut start = 0;
                for (i, kid) in e.kids.iter().enumerate() {
                    let block = match kid {
                        pdf::Kid::Element(k) => role_of(&k.role) != Role::Inline,
                        pdf::Kid::Text(_) => false,
                    };
                    if block {
                        self.paragraph(&e.kids[start..i], list, depth)?;
                        if let pdf::Kid::Element(k) = kid {
                            self.block(k, list, depth + 1)?;
                        }
                        start = i + 1;
                    }
                }
                self.paragraph(&e.kids[start..], list, depth)?;
                self.sections -= usize::from(section);
            }
            Role::Heading(level) => {
                let level = if level == 0 {
                    self.sections.clamp(1, 6)
                } else {
                    level
                };
                let mut gathered = Gathered::default();
                gathered.element(e, Format::default(), depth);
                let text = markdown(&plain_if_whole(gathered.pieces), false);
                if !text.is_empty() {
                    self.emit(0, format!("{} {}", "#".repeat(level), text));
                }
            }
            Role::List => self.list(e, list, depth)?,
            Role::Table => self.table(e, depth),
            Role::Figure => self.emit(0, figure(e)),
            Role::Inline | Role::Paragraph | Role::Unknown => {
                let mut gathered = Gathered::default();
                gathered.element(e, Format::default(), depth);
                self.write(gathered, list, depth)?;
            }
        }
        Ok(())
    }

    /// Writes `kids` as a paragraph, then the lists inside them.
    fn paragraph(&mut self, kids: &[pdf::Kid], list: usize, depth: usize) -> Result<()> {
        let mut gathered = Gathered::default();
        gathered.kids(kids, Format::default(), depth);
        self.write(gathered, list, depth)
    }

    /// Writes what was gathered as a paragraph, then the lists found in it.
    fn write(&mut self, gathered: Gathered, list: usize, depth: usize) -> Result<()> {
        let text = markdown(&plain_if_whole(gathered.pieces), false);
        self.emit(0, escape_line_start(&text));
        for l in gathered.lists {
            self.list(l, list, depth + 1)?;
        }
        Ok(())
    }

    /// Writes the items of the list `l`, `depth` lists deep.
    fn list(&mut self, l: &pdf::Element, level: usize, depth: usize) -> Result<()> {
        check(self.cancel)?;
        if depth > MAX_DEPTH {
            return Ok(());
        }
        let mut number = 0;
        for kid in &l.kids {
            let item = match kid {
                pdf::Kid::Element(e) if e.role == "L" => {
                    self.list(e, level + 1, depth + 1)?;
                    continue;
                }
                pdf::Kid::Element(e) => e,
                pdf::Kid::Text(runs) => {
                    let mut gathered = Gathered::default();
                    gathered.text(Format::default(), runs);
                    let text = markdown(&gathered.pieces, false);
                    self.emit(level, format!("- {text}"));
                    continue;
                }
            };
            number += 1;
            // The label, such as a bullet or a number, and the body, read apart.
            let mut label = Gathered::default();
            let mut body = Gathered::default();
            for k in &item.kids {
                match k {
                    pdf::Kid::Element(e) if e.role == "Lbl" => {
                        label.element(e, Format::default(), depth)
                    }
                    pdf::Kid::Element(e) => body.element(e, Format::default(), depth),
                    pdf::Kid::Text(runs) => body.text(Format::default(), runs),
                }
            }
            let label = markdown(&label.pieces, false);
            let text = markdown(&plain_if_whole(body.pieces), false);
            let marker = list_label(&label, number);
            if !text.is_empty() {
                self.emit(level, format!("{marker} {text}"));
            }
            for nested in body.lists {
                self.list(nested, level + 1, depth + 1)?;
            }
        }
        Ok(())
    }

    /// Writes the table `t` as a pipe table, a cell for every column of every row, the cells
    /// a cell spans written as markers, then its caption.
    fn table(&mut self, t: &pdf::Element, depth: usize) {
        let mut rows = Vec::new();
        let mut captions = Vec::new();
        rows_and_captions(t, &mut rows, &mut captions, depth);
        let mut cells = Vec::with_capacity(rows.len());
        for row in &rows {
            let mut line = Vec::with_capacity(row.len());
            for cell in row {
                let mut gathered = Gathered::default();
                gathered.kids(&cell.kids, Format::default(), depth);
                // A list in a cell is read as the words of its items.
                for _ in 0..MAX_DEPTH {
                    let Some(l) = gathered.lists.pop() else { break };
                    gathered.kids(&l.kids, Format::default(), depth + 1);
                }
                let text = escape_cell(&markdown(&gathered.pieces, false).replace("\\\n", " "));
                line.push(SpanCell {
                    text,
                    rows: cell.rows,
                    cols: cell.cols,
                });
            }
            cells.push(line);
        }
        let text = pipe_table(&lay_out(cells));
        self.emit(0, text);
        for caption in captions {
            let mut gathered = Gathered::default();
            gathered.element(caption, Format::default(), depth);
            let text = markdown(&plain_if_whole(gathered.pieces), false);
            self.emit(0, escape_line_start(&text));
        }
    }
}

/// The rows of a table, each its cells, and its captions; rows are found in the table's head,
/// body and foot as well.
fn rows_and_captions<'e>(
    t: &'e pdf::Element,
    rows: &mut Vec<Vec<&'e pdf::Element>>,
    captions: &mut Vec<&'e pdf::Element>,
    depth: usize,
) {
    if depth > MAX_DEPTH || rows.len() >= MAX_SHEET_ROWS {
        return;
    }
    for kid in &t.kids {
        let pdf::Kid::Element(e) = kid else { continue };
        match e.role.as_str() {
            "TR" => rows.push(
                e.kids
                    .iter()
                    .filter_map(|k| match k {
                        pdf::Kid::Element(c) if role_of(&c.role) != Role::Hidden => Some(c),
                        _ => None,
                    })
                    .collect(),
            ),
            "Caption" => captions.push(e),
            _ => rows_and_captions(e, rows, captions, depth + 1),
        }
    }
}

/// The pieces of a block with their format dropped when all of its words are in the same one:
/// a heading's bold, or a caption's slant, is how its style looks, as with a Word document's
/// styles, not words set apart from the rest.
fn plain_if_whole(mut pieces: Vec<Piece>) -> Vec<Piece> {
    let mut formats = pieces.iter().filter_map(|p| match p {
        Piece::Text(f, t) if !t.trim().is_empty() => Some(*f),
        _ => None,
    });
    let Some(first) = formats.next() else {
        return pieces;
    };
    if first != Format::default() && formats.all(|f| f == first) {
        for p in &mut pieces {
            if let Piece::Text(f, _) = p {
                *f = Format::default();
            }
        }
    }
    pieces
}

/// `- ` for a bulleted item, its number for a numbered one; a label that is not a number
/// counts as a bullet.
fn list_label(label: &str, number: usize) -> String {
    let label = label.trim().replace('\\', "");
    let digits = label.trim_end_matches(['.', ')']);
    if !digits.is_empty()
        && digits.len() < label.len()
        && digits.chars().all(|c| c.is_ascii_digit())
    {
        return format!("{}.", digits.parse::<u64>().unwrap_or(number as u64));
    }
    "-".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#;

    fn docx(body: &str, parts: &[(&str, &[u8])]) -> tempfile::NamedTempFile {
        let file = tempfile::Builder::new().suffix(".docx").tempfile().unwrap();
        let mut zip = zip::ZipWriter::new(file.reopen().unwrap());
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("word/document.xml", options).unwrap();
        write!(
            zip,
            r#"<w:document {NS}><w:body>{body}</w:body></w:document>"#
        )
        .unwrap();
        for (name, bytes) in parts {
            zip.start_file(*name, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
        file
    }

    fn blocks(body: &str, parts: &[(&str, &[u8])]) -> Vec<(usize, String)> {
        let file = docx(body, parts);
        docx_blocks(file.path(), None)
            .unwrap()
            .into_iter()
            .map(|b| (b.depth, b.text))
            .collect()
    }

    fn p(text: &str) -> String {
        format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
    }

    fn cell(props: &str, text: &str) -> String {
        format!("<w:tc><w:tcPr>{props}</w:tcPr>{}</w:tc>", p(text))
    }

    #[test]
    fn headings_formatting_and_breaks() {
        let styles =
            br#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
            <w:style w:type="paragraph" w:styleId="H"><w:name w:val="heading 2"/></w:style>
            <w:style w:type="paragraph" w:styleId="Mine"><w:basedOn w:val="H"/></w:style>
            </w:styles>"#;
        let body = concat!(
            r#"<w:p><w:pPr><w:pStyle w:val="Mine"/></w:pPr><w:r><w:t>Plan</w:t></w:r></w:p>"#,
            r#"<w:p><w:r><w:t xml:space="preserve">Some </w:t></w:r>"#,
            r#"<w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">bold </w:t></w:r>"#,
            r#"<w:r><w:rPr><w:b/></w:rPr><w:t>words</w:t></w:r>"#,
            r#"<w:r><w:rPr><w:i w:val="0"/></w:rPr><w:t xml:space="preserve">, a * star</w:t></w:r>"#,
            r#"<w:del><w:r><w:delText>gone</w:delText></w:r></w:del>"#,
            r#"<w:r><w:br/><w:t>second line</w:t></w:r></w:p>"#,
            r#"<w:p><w:r><w:t>1. Not a list</w:t></w:r></w:p>"#,
            r#"<w:p/>"#,
        );
        assert_eq!(
            blocks(body, &[("word/styles.xml", styles)]),
            [
                (0, "## Plan".to_string()),
                (
                    0,
                    "Some **bold words**, a \\* star\\\nsecond line".to_string()
                ),
                (0, "1\\. Not a list".to_string()),
            ]
        );
    }

    #[test]
    fn list_items_are_numbered_and_nested() {
        let numbering = br#"<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
            <w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="3"/><w:numFmt w:val="decimal"/></w:lvl>
            <w:lvl w:ilvl="1"><w:numFmt w:val="bullet"/></w:lvl></w:abstractNum>
            <w:num w:numId="7"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#;
        let item = |level: usize, text: &str| {
            format!(
                r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="7"/></w:numPr></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#
            )
        };
        let body = [item(0, "One"), item(1, "Sub"), item(0, "Two")].concat();
        assert_eq!(
            blocks(&body, &[("word/numbering.xml", numbering)]),
            [
                (0, "3. One".to_string()),
                (1, "- Sub".to_string()),
                (0, "4. Two".to_string()),
            ]
        );
    }

    #[test]
    fn merged_cells_are_written_as_markers() {
        let rows = [
            [
                cell(r#"<w:vMerge w:val="restart"/>"#, "Area"),
                cell(r#"<w:gridSpan w:val="2"/>"#, "Revenue"),
            ]
            .concat(),
            [cell("<w:vMerge/>", ""), cell("", "Q2"), cell("", "^")].concat(),
            [
                r#"<w:trPr><w:gridBefore w:val="1"/></w:trPr>"#.to_string(),
                cell(r#"<w:gridSpan w:val="2"/>"#, "a | b"),
            ]
            .concat(),
        ];
        let body = format!(
            "<w:tbl>{}</w:tbl>",
            rows.map(|r| format!("<w:tr>{r}</w:tr>")).concat()
        );
        let got = blocks(&body, &[]);
        assert_eq!(
            got,
            [(
                0,
                "| Area | Revenue | < |\n| --- | --- | --- |\n| ^ | Q2 | \\^ |\n|  | a \\| b | < |"
                    .to_string()
            )]
        );
        let cells = crate::core::web_markdown::table_cells(&got[0].1).unwrap();
        use crate::core::web_markdown::{spans, Slot};
        let slots = spans(&cells);
        assert_eq!(slots[0][0], Slot::Anchor { cols: 1, rows: 2 });
        assert_eq!(slots[0][1], Slot::Anchor { cols: 2, rows: 1 });
        assert_eq!(slots[1][0], Slot::Covered { row: 0, col: 0 });
        assert_eq!(slots[1][2], Slot::Anchor { cols: 1, rows: 1 });
        assert_eq!(slots[2][2], Slot::Covered { row: 2, col: 1 });
    }

    #[test]
    fn images_links_and_text_boxes() {
        let rels = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="rId1" Type="image" Target="media/chart.png"/>
            <Relationship Id="rId2" Type="hyperlink" Target="https://example.com/a b" TargetMode="External"/>
            </Relationships>"#;
        let body = concat!(
            r#"<w:p><w:r><w:drawing><wp:inline><wp:docPr id="1" name="Chart" descr="Sales chart"/>"#,
            r#"<a:graphic><a:graphicData><a:blip r:embed="rId1"/></a:graphicData></a:graphic>"#,
            r#"</wp:inline></w:drawing></w:r></w:p>"#,
            r#"<w:p><w:r><w:t xml:space="preserve">See </w:t></w:r><w:hyperlink r:id="rId2"><w:r><w:t>the site</w:t></w:r></w:hyperlink></w:p>"#,
            r#"<w:p><w:r><w:t>Boxed:</w:t></w:r><w:r><w:drawing><w:txbxContent><w:p><w:r><w:t>inside</w:t></w:r></w:p></w:txbxContent></w:drawing></w:r></w:p>"#,
        );
        let got = blocks(
            body,
            &[
                ("word/_rels/document.xml.rels", rels),
                ("word/media/chart.png", b"picture"),
            ],
        );
        let print = fingerprint(b"picture");
        assert_eq!(
            got,
            [
                (0, format!("*Image: Sales chart ({print})*")),
                (0, "See [the site](<https://example.com/a b>)".to_string()),
                (0, "Boxed:".to_string()),
                (0, "inside".to_string()),
            ]
        );
    }

    /// What is compared of a date does not depend on what its format shows.
    #[test]
    fn a_stored_date_has_the_time_that_its_format_leaves_out() {
        let whole = |n: f64, code: &str| number_format(n, code, false, true).unwrap();
        for (n, code, text) in [
            (45000.0, "yyyy-mm-dd", "2023-03-15"),
            (45000.0, "yyyy-mm-dd hh:mm", "2023-03-15 00:00"),
            (45000.25, "yyyy-mm-dd", "2023-03-15 06:00"),
            (45000.25, "yyyy-mm-dd hh:mm", "2023-03-15 06:00"),
            (45000.2503, "yyyy-mm-dd hh:mm", "2023-03-15 06:00:25.920"),
            (45000.2503125, "d-mmm-yy", "2023-03-15 06:00:27"),
            (45000.430555555555, "yyyy-mm-dd hh:mm", "2023-03-15 10:20"),
            (45000.999999999, "yyyy-mm-dd", "2023-03-16"),
            (1.5, "[h]:mm", "36:00"),
            (0.25001, "h:mm", "06:00:00.864"),
        ] {
            assert_eq!(whole(n, code), text, "{n} {code}");
        }
        let shown = |code: &str| number_format(45000.2503, code, false, false).unwrap();
        assert_eq!(shown("yyyy-mm-dd"), "2023-03-15");
        assert_eq!(shown("yyyy-mm-dd hh:mm:ss.000"), "2023-03-15 06:00:26");
    }

    #[test]
    fn number_formats_show_dates_money_and_percentages() {
        let f = |n: f64, code: &str| number_format(n, code, false, false);
        assert_eq!(f(46295.0, "yyyy-mm-dd").as_deref(), Some("2026-09-30"));
        assert_eq!(f(46295.0, "d-mmm-yy").as_deref(), Some("2026-09-30"));
        assert_eq!(
            f(46295.75, "m/d/yyyy h:mm").as_deref(),
            Some("2026-09-30 18:00")
        );
        assert_eq!(f(0.5, "h:mm:ss").as_deref(), Some("12:00:00"));
        assert_eq!(f(1.5, "[h]:mm").as_deref(), Some("36:00"));
        assert_eq!(f(1234567.891, "#,##0.00").as_deref(), Some("1,234,567.89"));
        assert_eq!(f(741700.0, "\"$\"#,##0").as_deref(), Some("$741,700"));
        assert_eq!(f(-5.0, "#,##0;(#,##0)").as_deref(), Some("(5)"));
        assert_eq!(f(0.824111, "0.0%").as_deref(), Some("82.4%"));
        assert_eq!(f(12.0, "0 \"pcs\"").as_deref(), Some("12 pcs"));
        assert_eq!(f(12345.0, "0.00E+00").as_deref(), Some("1.23E+04"));
        assert_eq!(f(3.0, "[Red]0"), Some("3".to_string()));
        assert_eq!(f(3.0, "General"), None);
        assert_eq!(f(3.0, "@"), None);
        // 1904 dates count from 1904, and the leap day 1900 never had is passed over.
        assert_eq!(
            number_format(0.0, "yyyy-mm-dd", true, false).as_deref(),
            Some("1904-01-01")
        );
        assert_eq!(f(59.0, "yyyy-mm-dd").as_deref(), Some("1900-02-28"));
        assert_eq!(f(61.0, "yyyy-mm-dd").as_deref(), Some("1900-03-01"));
    }

    fn xlsx(sheet: &str, extra: &[(&str, &[u8])]) -> tempfile::NamedTempFile {
        let file = tempfile::Builder::new().suffix(".xlsx").tempfile().unwrap();
        let mut zip = zip::ZipWriter::new(file.reopen().unwrap());
        let options = zip::write::SimpleFileOptions::default();
        let ns = r#"xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
        let parts: Vec<(String, Vec<u8>)> = vec![
            (
                "xl/workbook.xml".into(),
                format!(r#"<workbook {ns}><sheets><sheet name="One" sheetId="1" r:id="rId1"/><sheet name="Two" sheetId="2" state="hidden" r:id="rId2"/></sheets></workbook>"#).into_bytes(),
            ),
            (
                "xl/_rels/workbook.xml.rels".into(),
                br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="worksheet" Target="/xl/worksheets/sheet2.xml"/></Relationships>"#.to_vec(),
            ),
            (
                "xl/styles.xml".into(),
                format!(r#"<styleSheet {ns}><numFmts><numFmt numFmtId="164" formatCode="yyyy-mm-dd"/></numFmts><cellXfs><xf numFmtId="0"/><xf numFmtId="164"/><xf numFmtId="3"/></cellXfs></styleSheet>"#).into_bytes(),
            ),
            (
                "xl/sharedStrings.xml".into(),
                format!(r#"<sst {ns}><si><t>Title</t></si><si><r><t>a|b</t></r><r><t>*c*</t></r></si></sst>"#).into_bytes(),
            ),
            ("xl/worksheets/sheet1.xml".into(), format!(r#"<worksheet {ns}>{sheet}</worksheet>"#).into_bytes()),
            ("xl/worksheets/sheet2.xml".into(), format!(r#"<worksheet {ns}><sheetData><row r="1"><c r="A1"><v>7</v></c></row></sheetData></worksheet>"#).into_bytes()),
        ];
        for (name, bytes) in parts {
            zip.start_file(name, options).unwrap();
            zip.write_all(&bytes).unwrap();
        }
        for (name, bytes) in extra {
            zip.start_file(*name, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
        file
    }

    #[test]
    fn a_workbook_read_the_other_way_has_its_numbers_formatted_line_for_line() {
        let sheet = concat!(
            r#"<sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>0</v></c></row>"#,
            r#"<row r="2"><c r="A2" s="1"><v>46295</v></c><c r="B2" s="2"><v>1234.5</v></c></row>"#,
            r#"<row r="4"><c r="A4"><v>9</v></c></row></sheetData>"#,
        );
        let file = xlsx(sheet, &[]);
        let text = crate::core::extract::Kind::Spreadsheet
            .read(file.path(), None)
            .unwrap();
        let other = crate::core::extract::other_cells(file.path(), None).unwrap();
        assert!(other.shown);
        let (a, b): (Vec<&str>, Vec<&str>) = (text.lines().collect(), other.text.lines().collect());
        assert_eq!(a.len(), b.len(), "{text}\n{}", other.text);
        let row = a.iter().position(|l| l.starts_with("46295")).unwrap();
        assert_eq!(a[row], "46295,1234.5");
        assert_eq!(b[row], "2026-09-30,\"1,235\"");
        assert_eq!(a[row + 2], b[row + 2]);
    }

    #[test]
    fn sheets_are_tables_with_merged_cells_and_formatted_values() {
        let sheet = concat!(
            r#"<sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1"/><c r="C1"/></row>"#,
            r#"<row r="2"><c r="A2" s="1"><v>46295</v></c><c r="B2" s="2"><v>1234.5</v></c><c r="C2" t="b"><v>1</v></c></row>"#,
            r#"<row r="3"><c r="A3" t="s"><v>1</v></c><c r="B3" t="e"><f>1/0</f><v>#DIV/0!</v></c>"#,
            r#"<c r="C3" t="inlineStr"><is><t>^</t></is></c></row>"#,
            r#"<row r="4"><c r="B4" t="str"><f>"x"</f><v>On track</v></c></row>"#,
            r#"<row r="9"><c r="A9"><v>9</v></c></row></sheetData>"#,
            r#"<mergeCells><mergeCell ref="A1:C1"/><mergeCell ref="B4:C5"/></mergeCells>"#,
        );
        let file = xlsx(sheet, &[]);
        let blocks: Vec<String> = xlsx_blocks(file.path(), None)
            .unwrap()
            .into_iter()
            .map(|b| b.text)
            .collect();
        let heading = |name: &str| {
            format!(
                "## {}",
                crate::i18n::trf("label.sheet", &[("name", name.to_string())]).trim()
            )
        };
        let blank = crate::i18n::trf("label.empty_rows", &[("count", "3".to_string())]);
        assert_eq!(blocks[0], heading("One"));
        assert_eq!(
            blocks[1],
            [
                "| Title | < | < |",
                "| --- | --- | --- |",
                "| 2026-09-30 | 1,235 | TRUE |",
                "| a\\|b\\*c\\* | #DIV/0! | \\^ |",
                "|  | On track | < |",
                "|  | ^ | < |",
                &format!("| *\u{22ef} {blank}* |  |  |"),
                "| 9 |  |  |",
            ]
            .join("\n")
        );
        // A hidden sheet is read too.
        assert_eq!(blocks[2], heading("Two"));
        assert_eq!(blocks[3], "| 7 |\n| --- |");
        let cells = crate::core::web_markdown::table_cells(&blocks[1]).unwrap();
        use crate::core::web_markdown::{spans, Slot};
        let slots = spans(&cells);
        assert_eq!(slots[0][0], Slot::Anchor { cols: 3, rows: 1 });
        assert_eq!(slots[3][1], Slot::Anchor { cols: 2, rows: 2 });
        assert_eq!(slots[4][2], Slot::Covered { row: 3, col: 1 });
    }

    #[test]
    fn pictures_are_listed_with_their_cells() {
        let sheet = r#"<sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><drawing r:id="rId1"/>"#;
        let drawing = br#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
            <xdr:twoCellAnchor><xdr:from><xdr:col>7</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>2</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from>
            <xdr:pic><xdr:nvPicPr><xdr:cNvPr id="2" name="Picture 1" descr="A photo"/></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="rId1"/></xdr:blipFill></xdr:pic></xdr:twoCellAnchor>
            </xdr:wsDr>"#;
        let file = xlsx(
            sheet,
            &[
                (
                    "xl/worksheets/_rels/sheet1.xml.rels",
                    br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="drawing" Target="../drawings/drawing1.xml"/></Relationships>"#,
                ),
                ("xl/drawings/drawing1.xml", drawing),
                (
                    "xl/drawings/_rels/drawing1.xml.rels",
                    br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="image" Target="../media/image1.png"/></Relationships>"#,
                ),
                ("xl/media/image1.png", b"pixels"),
            ],
        );
        let blocks = xlsx_blocks(file.path(), None).unwrap();
        assert_eq!(
            blocks[2].text,
            format!("*Image: A photo at H3 ({})*", fingerprint(b"pixels"))
        );
    }

    #[test]
    fn a_merge_over_a_whole_sheet_or_a_wide_word_row_stays_within_the_cell_limit() {
        let sheet = r#"<sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><mergeCells><mergeCell ref="A1:AMJ100000"/><mergeCell ref="A1:AMJ100000"/></mergeCells>"#;
        let blocks = xlsx_blocks(xlsx(sheet, &[]).path(), None).unwrap();
        let rows = blocks[1].text.lines().count();
        let cols = blocks[1].text.lines().next().unwrap().matches(" |").count();
        assert!(rows * cols <= MAX_TABLE_CELLS + 2 * cols, "{rows} x {cols}");
        let note = escape(crate::i18n::tr("msg.extract_truncated").trim());
        assert!(blocks.iter().any(|b| b.text.contains(note.as_str())));

        let wide = "<w:tc><w:p/></w:tc>".repeat(5_000);
        let narrow = format!("<w:tr><w:tc>{}</w:tc></w:tr>", p("x"));
        let body = format!("<w:tbl><w:tr>{wide}</w:tr>{}</w:tbl>", narrow.repeat(3_000));
        let table = &blocks_of_doc(&body)[0];
        let cols = table.lines().next().unwrap().matches(" |").count();
        assert_eq!(cols, MAX_SHEET_COLUMNS);
        assert!(table.lines().count() * cols <= MAX_TABLE_CELLS + 2 * cols);
    }

    fn blocks_of_doc(body: &str) -> Vec<String> {
        blocks(body, &[]).into_iter().map(|(_, t)| t).collect()
    }

    #[test]
    fn rows_of_a_table_in_a_content_controlled_row_are_not_its_own() {
        let inner = format!("<w:tbl><w:tr><w:tc>{}</w:tc></w:tr></w:tbl>", p("inner"));
        let body = format!(
            "<w:tbl><w:sdt><w:sdtContent><w:tr><w:tc>{}{inner}</w:tc></w:tr></w:sdtContent></w:sdt></w:tbl>",
            p("outer")
        );
        let table = &blocks_of_doc(&body)[0];
        assert_eq!(table.lines().count(), 2, "{table}");
        assert!(table.contains("outer inner"), "{table}");
    }

    #[test]
    fn line_breaks_in_words_and_escaped_backslashes_at_the_end_are_kept_apart() {
        let cell = |t: &str| format!("<w:tc><w:p><w:r><w:t>{t}</w:t></w:r></w:p></w:tc>");
        let body = format!(
            "<w:tbl><w:tr>{}{}</w:tr><w:tr>{}{}</w:tr></w:tbl>{}",
            cell("a"),
            cell("b"),
            cell("one\ntwo"),
            cell(r"C:\temp\"),
            p(r"ends in C:\temp\"),
        );
        let got = blocks_of_doc(&body);
        let cells = crate::core::web_markdown::table_cells(&got[0]).expect("still a table");
        assert_eq!(cells[1][0], "one two");
        assert!(cells[1][1].ends_with(r"temp\\"), "{:?}", cells[1][1]);
        assert!(got[1].ends_with(r"temp\\"), "{}", got[1]);
    }

    #[test]
    fn text_moved_elsewhere_is_read_once_where_it_went() {
        let body = format!(
            "<w:moveFrom w:id=\"1\">{}</w:moveFrom>{}<w:moveTo w:id=\"2\">{}</w:moveTo>",
            p("moved"),
            p("stays"),
            p("moved")
        );
        let xml = format!(r#"<w:document {NS}><w:body>{body}</w:body></w:document>"#);
        let text = super::super::docx(xml.as_bytes(), None).unwrap();
        assert_eq!(text.matches("moved").count(), 1, "{text}");
        assert!(text.contains("stays"));
    }

    #[test]
    fn a_powerpoint_formatted_view_has_slide_headings_and_image_fingerprints() {
        let file = tempfile::Builder::new().suffix(".pptx").tempfile().unwrap();
        let mut zip = zip::ZipWriter::new(file.reopen().unwrap());
        let options = zip::write::SimpleFileOptions::default();
        let p = "http://schemas.openxmlformats.org/presentationml/2006/main";
        let a = "http://schemas.openxmlformats.org/drawingml/2006/main";
        let r = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let rels = "http://schemas.openxmlformats.org/package/2006/relationships";
        let parts: Vec<(&str, Vec<u8>)> = vec![
            (
                "ppt/presentation.xml",
                format!(
                    r#"<p:presentation xmlns:p="{p}" xmlns:r="{r}"><p:sldIdLst>
                    <p:sldId id="256" r:id="rId1"/></p:sldIdLst></p:presentation>"#
                )
                .into_bytes(),
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                format!(
                    r#"<Relationships xmlns="{rels}">
                    <Relationship Id="rId1" Type="{r}/slide" Target="slides/slide1.xml"/>
                    </Relationships>"#
                )
                .into_bytes(),
            ),
            (
                "ppt/slides/slide1.xml",
                format!(
                    r#"<p:sld xmlns:p="{p}" xmlns:a="{a}" xmlns:r="{r}">
                    <p:cSld><p:spTree>
                      <p:sp><p:txBody><a:p><a:r><a:t>Title</a:t></a:r></a:p></p:txBody></p:sp>
                      <p:pic>
                        <p:nvPicPr><p:cNvPr id="2" name="Photo" descr="A photo"/></p:nvPicPr>
                        <p:blipFill><a:blip r:embed="rId1"/></p:blipFill>
                      </p:pic>
                      <p:graphicFrame>
                        <a:graphic><a:graphicData>
                          <a:tbl>
                            <a:tr>
                              <a:tc><a:txBody><a:p><a:r><a:t>Region</a:t></a:r></a:p></a:txBody></a:tc>
                              <a:tc><a:txBody><a:p><a:r><a:t>Q4</a:t></a:r></a:p></a:txBody></a:tc>
                            </a:tr>
                            <a:tr>
                              <a:tc><a:txBody><a:p><a:r><a:t>North</a:t></a:r></a:p></a:txBody></a:tc>
                              <a:tc><a:txBody><a:p><a:r><a:t>140</a:t></a:r></a:p></a:txBody></a:tc>
                            </a:tr>
                          </a:tbl>
                        </a:graphicData></a:graphic>
                      </p:graphicFrame>
                    </p:spTree></p:cSld></p:sld>"#
                )
                .into_bytes(),
            ),
            (
                "ppt/slides/_rels/slide1.xml.rels",
                format!(
                    r#"<Relationships xmlns="{rels}">
                    <Relationship Id="rId1" Type="image" Target="../media/image1.png"/>
                    </Relationships>"#
                )
                .into_bytes(),
            ),
            ("ppt/media/image1.png", b"pixels".to_vec()),
        ];
        for (name, body) in &parts {
            zip.start_file(*name, options).unwrap();
            zip.write_all(body).unwrap();
        }
        zip.finish().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let formatted = pptx_blocks_in(file.path(), None, Some(cache.path())).unwrap();
        let uncached = pptx_blocks_in(file.path(), None, None).unwrap();
        let [(index, picture)] = formatted.pictures.as_slice() else {
            panic!("expected one picture: {:?}", formatted.pictures);
        };
        let digest = digest_hex(b"pixels");
        let texts: Vec<_> = formatted.blocks.iter().map(|b| b.text.as_str()).collect();
        assert_eq!(texts[0], "## Slide 1");
        assert!(texts.contains(&"Title"), "{texts:?}");
        assert_eq!(
            texts[*index],
            format!("*Image: A photo ({})*", &digest[..8])
        );
        assert_eq!(picture.digest, digest);
        let (path, _) = picture.preview.as_ref().unwrap();
        assert_eq!(path, &cache.path().join(format!("{digest}.png")));
        assert_eq!(formatted.blocks, uncached.blocks);
        assert_eq!(uncached.pictures[0].1.digest, digest);
        assert!(uncached.pictures[0].1.preview.is_none());
        let table = texts
            .iter()
            .find(|t| t.contains("| Region |"))
            .unwrap_or_else(|| panic!("{texts:?}"));
        assert!(table.contains("| North |"), "{table}");
        assert!(table.contains("| 140 |"), "{table}");
        // Cell paragraphs must not also appear as body lines.
        assert!(
            !texts.contains(&"Region") && !texts.contains(&"North"),
            "table cells leaked as paragraphs: {texts:?}"
        );

        let broken = cache.path().join("corrupt.pptx");
        let mut zip = zip::ZipArchive::new(file.reopen().unwrap()).unwrap();
        let image = zip.by_name("ppt/media/image1.png").unwrap();
        let mut bytes = std::fs::read(file.path()).unwrap();
        bytes[image.data_start().unwrap() as usize] ^= 1;
        std::fs::write(&broken, bytes).unwrap();
        let error = pptx_blocks_in(&broken, None, None).unwrap_err();
        assert!(
            format!("{error:#}")
                .contains("embedded PowerPoint picture ppt/media/image1.png cannot be read"),
            "{error:#}"
        );
    }

    /// Markup Compatibility Choice text remains after Fallback is stripped, matching Text mode.
    #[test]
    fn a_powerpoint_formatted_view_keeps_markup_compatibility_choice_text() {
        let file = tempfile::Builder::new().suffix(".pptx").tempfile().unwrap();
        let mut zip = zip::ZipWriter::new(file.reopen().unwrap());
        let options = zip::write::SimpleFileOptions::default();
        let p = "http://schemas.openxmlformats.org/presentationml/2006/main";
        let a = "http://schemas.openxmlformats.org/drawingml/2006/main";
        let r = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let mc = "http://schemas.openxmlformats.org/markup-compatibility/2006";
        let rels = "http://schemas.openxmlformats.org/package/2006/relationships";
        let slide = format!(
            r#"<p:sld xmlns:p="{p}" xmlns:a="{a}" xmlns:mc="{mc}">
            <p:cSld><p:spTree><p:sp><p:txBody>
              <a:p><a:r><mc:AlternateContent>
                <mc:Choice Requires="a14"><a:t>once</a:t></mc:Choice>
                <mc:Fallback><a:t>once</a:t></mc:Fallback>
              </mc:AlternateContent></a:r></a:p>
            </p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#
        );
        for (name, body) in [
            (
                "ppt/presentation.xml",
                format!(
                    r#"<p:presentation xmlns:p="{p}" xmlns:r="{r}"><p:sldIdLst>
                    <p:sldId id="256" r:id="rId1"/></p:sldIdLst></p:presentation>"#
                ),
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                format!(
                    r#"<Relationships xmlns="{rels}">
                    <Relationship Id="rId1" Type="{r}/slide" Target="slides/slide1.xml"/>
                    </Relationships>"#
                ),
            ),
            ("ppt/slides/slide1.xml", slide),
        ] {
            zip.start_file(name, options).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let deck = pptx_blocks(file.path(), None).unwrap();
        // The slide's heading is where its page starts in the Formatted view.
        assert_eq!(deck.slides, vec![0]);
        assert_eq!(deck.blocks[0].text, "## Slide 1");
        let joined = deck
            .blocks
            .iter()
            .map(|b| b.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(joined.matches("once").count(), 1, "{joined}");
    }

    /// External `r:link` targets are not read from disk; the basename still distinguishes them.
    #[test]
    fn a_powerpoint_formatted_view_does_not_follow_external_linked_pictures() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("secret.png");
        std::fs::write(&image, b"should-not-be-read").unwrap();
        let file = tempfile::Builder::new()
            .suffix(".pptx")
            .tempfile_in(dir.path())
            .unwrap();
        let mut zip = zip::ZipWriter::new(file.reopen().unwrap());
        let options = zip::write::SimpleFileOptions::default();
        let p = "http://schemas.openxmlformats.org/presentationml/2006/main";
        let a = "http://schemas.openxmlformats.org/drawingml/2006/main";
        let r = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let rels = "http://schemas.openxmlformats.org/package/2006/relationships";
        let target = url::Url::from_file_path(&image).unwrap().to_string();
        for (name, body) in [
            (
                "ppt/presentation.xml",
                format!(
                    r#"<p:presentation xmlns:p="{p}" xmlns:r="{r}"><p:sldIdLst>
                    <p:sldId id="256" r:id="rId1"/></p:sldIdLst></p:presentation>"#
                ),
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                format!(
                    r#"<Relationships xmlns="{rels}">
                    <Relationship Id="rId1" Type="{r}/slide" Target="slides/slide1.xml"/>
                    </Relationships>"#
                ),
            ),
            (
                "ppt/slides/slide1.xml",
                format!(
                    r#"<p:sld xmlns:p="{p}" xmlns:a="{a}" xmlns:r="{r}">
                    <p:cSld><p:spTree>
                      <p:pic>
                        <p:nvPicPr><p:cNvPr id="2" name="Photo" descr="Linked"/></p:nvPicPr>
                        <p:blipFill><a:blip r:link="rId1"/></p:blipFill>
                      </p:pic>
                    </p:spTree></p:cSld></p:sld>"#
                ),
            ),
            (
                "ppt/slides/_rels/slide1.xml.rels",
                format!(
                    r#"<Relationships xmlns="{rels}">
                    <Relationship Id="rId1" Type="image" Target="{target}" TargetMode="External"/>
                    </Relationships>"#
                ),
            ),
        ] {
            zip.start_file(name, options).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let blocks = pptx_blocks(file.path(), None).unwrap().blocks;
        let image_line = blocks
            .iter()
            .map(|b| b.text.as_str())
            .find(|t| t.contains("Linked"))
            .unwrap_or_else(|| panic!("{blocks:?}"));
        assert!(
            image_line.contains("secret.png") && !image_line.contains("!["),
            "external links must not load file bytes, got {image_line}"
        );
        assert!(
            !image_line.contains(&fingerprint(b"should-not-be-read")),
            "must not fingerprint the external file: {image_line}"
        );
    }

    /// A `|` or a line break in a slide table cell stays in its cell, as in a Word table.
    #[test]
    fn a_slide_table_cell_keeps_its_bars_and_breaks_inside_it() {
        let a = "http://schemas.openxmlformats.org/drawingml/2006/main";
        let xml = format!(
            r#"<a:tbl xmlns:a="{a}"><a:tr>
              <a:tc><a:txBody><a:p><a:r><a:t>A | B</a:t></a:r></a:p></a:txBody></a:tc>
              <a:tc><a:txBody><a:p><a:r><a:t>Total</a:t></a:r><a:br/><a:r><a:t>42</a:t></a:r></a:p></a:txBody></a:tc>
            </a:tr></a:tbl>"#
        );
        let tbl = parse(xml.as_bytes(), None).unwrap();
        let table = slide_table(&tbl, None).unwrap();
        assert_eq!(table, "| A \\| B | Total 42 |\n| --- | --- |");
    }

    /// DrawingML keeps one cell per grid column; hMerge/vMerge mark covered cells without
    /// inventing extra columns from gridSpan.
    #[test]
    fn a_powerpoint_formatted_view_marks_drawingml_merged_cells() {
        let file = tempfile::Builder::new().suffix(".pptx").tempfile().unwrap();
        let mut zip = zip::ZipWriter::new(file.reopen().unwrap());
        let options = zip::write::SimpleFileOptions::default();
        let p = "http://schemas.openxmlformats.org/presentationml/2006/main";
        let a = "http://schemas.openxmlformats.org/drawingml/2006/main";
        let r = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let rels = "http://schemas.openxmlformats.org/package/2006/relationships";
        let slide = format!(
            r#"<p:sld xmlns:p="{p}" xmlns:a="{a}">
            <p:cSld><p:spTree><p:graphicFrame><a:graphic><a:graphicData>
              <a:tbl>
                <a:tr>
                  <a:tc gridSpan="2"><a:txBody><a:p><a:r><a:t>Wide</a:t></a:r></a:p></a:txBody></a:tc>
                  <a:tc hMerge="1"><a:txBody><a:p/></a:txBody></a:tc>
                  <a:tc><a:txBody><a:p><a:r><a:t>C</a:t></a:r></a:p></a:txBody></a:tc>
                </a:tr>
                <a:tr>
                  <a:tc vMerge="1"><a:txBody><a:p/></a:txBody></a:tc>
                  <a:tc hMerge="1" vMerge="1"><a:txBody><a:p/></a:txBody></a:tc>
                  <a:tc><a:txBody><a:p><a:r><a:t>F</a:t></a:r></a:p></a:txBody></a:tc>
                </a:tr>
              </a:tbl>
            </a:graphicData></a:graphic></p:graphicFrame></p:spTree></p:cSld></p:sld>"#
        );
        for (name, body) in [
            (
                "ppt/presentation.xml",
                format!(
                    r#"<p:presentation xmlns:p="{p}" xmlns:r="{r}"><p:sldIdLst>
                    <p:sldId id="256" r:id="rId1"/></p:sldIdLst></p:presentation>"#
                ),
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                format!(
                    r#"<Relationships xmlns="{rels}">
                    <Relationship Id="rId1" Type="{r}/slide" Target="slides/slide1.xml"/>
                    </Relationships>"#
                ),
            ),
            ("ppt/slides/slide1.xml", slide),
        ] {
            zip.start_file(name, options).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let blocks = pptx_blocks(file.path(), None).unwrap().blocks;
        let table = blocks
            .iter()
            .map(|b| b.text.as_str())
            .find(|t| t.contains("| Wide |"))
            .unwrap_or_else(|| panic!("{blocks:?}"));
        let lines: Vec<_> = table.lines().collect();
        // Three grid columns: origin, hMerge covered, and C — not four from expanding gridSpan.
        assert_eq!(lines[0].matches('|').count(), 4, "{table}");
        assert!(lines[0].contains(COVERED_LEFT), "{table}");
        assert!(lines[0].contains("| C |"), "{table}");
        // Second data row (after header separator): vMerge covered above.
        assert!(lines[2].contains(COVERED_ABOVE), "{table}");
        assert!(lines[2].contains("| F |"), "{table}");
    }

    #[test]
    fn slide_media_cache_reserves_a_file_slot_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..MAX_SLIDE_MEDIA_CACHE_FILES {
            std::fs::write(dir.path().join(format!("{i}.bin")), [i as u8]).unwrap();
        }
        let bytes = b"fresh-slide-picture";
        let digest = digest_hex(bytes);
        let new_path = dir.path().join(format!("{digest}.png"));
        assert!(cache_slide_media_in(dir.path(), bytes, "slide.png", &digest).is_none());
        assert!(!new_path.exists());

        let old = dir.path().join("0.bin");
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - 2 * SLIDE_MEDIA_GRACE)
            .unwrap();
        assert_eq!(
            cache_slide_media_in(dir.path(), bytes, "slide.png", &digest).map(|(path, _)| path),
            Some(new_path.clone())
        );
        assert!(!old.exists());
        assert_eq!(std::fs::read(&new_path).unwrap(), bytes);
        assert_eq!(
            cache_slide_media_in(dir.path(), bytes, "same.PNG", &digest).map(|(path, _)| path),
            Some(new_path)
        );
    }

    #[cfg(unix)]
    #[test]
    fn slide_media_cache_creates_a_private_directory() {
        use std::os::unix::fs::PermissionsExt;

        let parent = tempfile::tempdir().unwrap();
        let dir = parent.path().join("OxideMerge").join("PowerPoint");
        let bytes = b"private preview";
        assert!(cache_slide_media_in(&dir, bytes, "slide.png", &digest_hex(bytes)).is_some());
        assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o077, 0);
    }

    #[test]
    fn slide_media_cache_leaves_oversized_previews_off_disk() {
        let parent = tempfile::tempdir().unwrap();
        let dir = parent.path().join("previews");
        let bytes = vec![0; crate::core::web::RESOURCE_LIMIT as usize + 1];
        assert!(cache_slide_media_in(&dir, &bytes, "slide.png", &digest_hex(&bytes)).is_none());
        assert!(!dir.exists());
    }

    #[test]
    fn slide_media_cache_respects_the_byte_limit_and_pins() {
        use std::io::{BufRead, Write};
        use std::process::{Command, Stdio};

        const TEST_PIN: &str = "OXIDEMERGE_TEST_SLIDE_MEDIA_PIN";
        const READY: &str = "slide media pinned";
        if let Some(path) = std::env::var_os(TEST_PIN) {
            let pin = File::open(path).unwrap();
            pin.lock_shared().unwrap();
            println!("{READY}");
            std::io::stdout().flush().unwrap();
            std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink()).unwrap();
            return;
        }

        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old.png");
        let file = std::fs::File::create(&old).unwrap();
        file.set_len(MAX_SLIDE_MEDIA_CACHE_BYTES).unwrap();
        file.set_modified(std::time::SystemTime::now() - 2 * SLIDE_MEDIA_GRACE)
            .unwrap();
        drop(file);

        let mut other = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "core::extract::markdown::tests::slide_media_cache_respects_the_byte_limit_and_pins",
                "--nocapture",
            ])
            .env(TEST_PIN, &old)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut output = std::io::BufReader::new(other.stdout.take().unwrap());
        assert!((&mut output)
            .lines()
            .map_while(std::result::Result::ok)
            .any(|line| line.contains(READY)));
        let digest = digest_hex(b"new");
        let rejected = cache_slide_media_in(dir.path(), b"new", "new.png", &digest);
        assert!(rejected.is_none());
        assert!(old.is_file());

        drop(other.stdin.take());
        assert!(other.wait().unwrap().success());
        assert!(cache_slide_media_in(dir.path(), b"new", "new.png", &digest).is_some());
        assert!(!old.exists());
    }

    #[cfg(windows)]
    #[test]
    fn slide_media_cache_publishes_and_pins_previews_on_long_windows_paths() {
        let temp = tempfile::tempdir().unwrap();
        let dir = (0..5).fold(temp.path().to_path_buf(), |parent, i| {
            parent.join(format!("{i}-{}", "x".repeat(55)))
        });
        let bytes = b"slide on a long path";
        let (path, pin) =
            cache_slide_media_in(&dir, bytes, "slide.png", &digest_hex(bytes)).unwrap();
        let url = url::Url::from_file_path(crate::core::fsutil::long_path(&path)).unwrap();
        let decoded = url.to_file_path().unwrap();
        assert_eq!(std::fs::read(decoded).unwrap(), bytes);
        assert!(!remove_unpinned_slide_media(&path));
        drop(pin);
        assert!(remove_unpinned_slide_media(&path));
    }

    /// Numbered and nested bulleted paragraphs keep their markers and list depth; tabs stay
    /// spaces so runs do not stick together.
    #[test]
    fn a_powerpoint_formatted_view_keeps_list_markers_depth_and_tabs() {
        let file = tempfile::Builder::new().suffix(".pptx").tempfile().unwrap();
        let mut zip = zip::ZipWriter::new(file.reopen().unwrap());
        let options = zip::write::SimpleFileOptions::default();
        let p = "http://schemas.openxmlformats.org/presentationml/2006/main";
        let a = "http://schemas.openxmlformats.org/drawingml/2006/main";
        let r = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let rels = "http://schemas.openxmlformats.org/package/2006/relationships";
        let slide = format!(
            r#"<p:sld xmlns:p="{p}" xmlns:a="{a}">
            <p:cSld><p:spTree><p:sp><p:txBody>
              <a:p><a:pPr><a:buAutoNum type="arabicPeriod"/></a:pPr>
                <a:r><a:t>One</a:t></a:r></a:p>
              <a:p><a:pPr><a:buAutoNum type="arabicPeriod"/></a:pPr>
                <a:r><a:t>Two</a:t></a:r></a:p>
              <a:p><a:pPr lvl="0"><a:buChar char="•"/></a:pPr>
                <a:r><a:t>Top</a:t></a:r></a:p>
              <a:p><a:pPr lvl="1"><a:buChar char="•"/></a:pPr>
                <a:r><a:t>Nested</a:t></a:r></a:p>
              <a:p><a:pPr lvl="0"/><a:r><a:t>Inherited</a:t></a:r></a:p>
              <a:p><a:pPr lvl="2"/><a:r><a:t>Deep</a:t></a:r></a:p>
              <a:p><a:r><a:t>Name</a:t></a:r><a:r><a:tab/></a:r><a:r><a:t>Value</a:t></a:r></a:p>
            </p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#
        );
        let parts: Vec<(&str, Vec<u8>)> = vec![
            (
                "ppt/presentation.xml",
                format!(
                    r#"<p:presentation xmlns:p="{p}" xmlns:r="{r}"><p:sldIdLst>
                    <p:sldId id="256" r:id="rId1"/></p:sldIdLst></p:presentation>"#
                )
                .into_bytes(),
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                format!(
                    r#"<Relationships xmlns="{rels}">
                    <Relationship Id="rId1" Type="{r}/slide" Target="slides/slide1.xml"/>
                    </Relationships>"#
                )
                .into_bytes(),
            ),
            ("ppt/slides/slide1.xml", slide.into_bytes()),
        ];
        for (name, body) in &parts {
            zip.start_file(*name, options).unwrap();
            zip.write_all(body).unwrap();
        }
        zip.finish().unwrap();
        let blocks = pptx_blocks(file.path(), None).unwrap().blocks;
        assert_eq!(blocks[0].text, "## Slide 1");
        assert_eq!(blocks[1].text, "1. One");
        assert_eq!(blocks[1].depth, 0);
        assert_eq!(blocks[2].text, "2. Two");
        assert_eq!(blocks[3].text, "- Top");
        assert_eq!(blocks[3].depth, 0);
        assert_eq!(blocks[4].text, "- Nested");
        assert_eq!(blocks[4].depth, 1);
        // `lvl` alone inherits bullets from the layout.
        assert_eq!(blocks[5].text, "- Inherited");
        assert_eq!(blocks[5].depth, 0);
        assert_eq!(blocks[6].text, "- Deep");
        assert_eq!(blocks[6].depth, 2);
        assert_eq!(blocks[7].text, "Name Value");
    }

    /// `lstStyle` supplies markers (and `buNone`) when the paragraph only sets `lvl`.
    #[test]
    fn a_powerpoint_formatted_view_honours_text_body_list_style() {
        let file = tempfile::Builder::new().suffix(".pptx").tempfile().unwrap();
        let mut zip = zip::ZipWriter::new(file.reopen().unwrap());
        let options = zip::write::SimpleFileOptions::default();
        let p = "http://schemas.openxmlformats.org/presentationml/2006/main";
        let a = "http://schemas.openxmlformats.org/drawingml/2006/main";
        let r = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let rels = "http://schemas.openxmlformats.org/package/2006/relationships";
        let slide = format!(
            r#"<p:sld xmlns:p="{p}" xmlns:a="{a}">
            <p:cSld><p:spTree><p:sp><p:txBody>
              <a:lstStyle>
                <a:lvl1pPr><a:buNone/></a:lvl1pPr>
                <a:lvl2pPr><a:buAutoNum type="arabicPeriod"/></a:lvl2pPr>
              </a:lstStyle>
              <a:p><a:pPr lvl="0"/><a:r><a:t>Plain</a:t></a:r></a:p>
              <a:p><a:pPr lvl="1"/><a:r><a:t>First</a:t></a:r></a:p>
              <a:p><a:pPr lvl="1"/><a:r><a:t>Second</a:t></a:r></a:p>
            </p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#
        );
        for (name, body) in [
            (
                "ppt/presentation.xml",
                format!(
                    r#"<p:presentation xmlns:p="{p}" xmlns:r="{r}"><p:sldIdLst>
                    <p:sldId id="256" r:id="rId1"/></p:sldIdLst></p:presentation>"#
                ),
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                format!(
                    r#"<Relationships xmlns="{rels}">
                    <Relationship Id="rId1" Type="{r}/slide" Target="slides/slide1.xml"/>
                    </Relationships>"#
                ),
            ),
            ("ppt/slides/slide1.xml", slide),
        ] {
            zip.start_file(name, options).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let blocks = pptx_blocks(file.path(), None).unwrap().blocks;
        assert_eq!(blocks[1].text, "Plain");
        assert_eq!(blocks[1].depth, 0);
        assert_eq!(blocks[2].text, "1. First");
        assert_eq!(blocks[2].depth, 1);
        assert_eq!(blocks[3].text, "2. Second");
        assert_eq!(blocks[3].depth, 1);
    }

    /// When picture bytes cannot be read, the relationship target basename still distinguishes
    /// images, as Word does with the media part name.
    #[test]
    fn a_powerpoint_formatted_view_reports_missing_embedded_pictures() {
        let file = tempfile::Builder::new().suffix(".pptx").tempfile().unwrap();
        let mut zip = zip::ZipWriter::new(file.reopen().unwrap());
        let options = zip::write::SimpleFileOptions::default();
        let p = "http://schemas.openxmlformats.org/presentationml/2006/main";
        let a = "http://schemas.openxmlformats.org/drawingml/2006/main";
        let r = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let rels = "http://schemas.openxmlformats.org/package/2006/relationships";
        for (name, body) in [
            (
                "ppt/presentation.xml",
                format!(
                    r#"<p:presentation xmlns:p="{p}" xmlns:r="{r}"><p:sldIdLst>
                    <p:sldId id="256" r:id="rId1"/></p:sldIdLst></p:presentation>"#
                ),
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                format!(
                    r#"<Relationships xmlns="{rels}">
                    <Relationship Id="rId1" Type="{r}/slide" Target="slides/slide1.xml"/>
                    </Relationships>"#
                ),
            ),
            (
                "ppt/slides/slide1.xml",
                format!(
                    r#"<p:sld xmlns:p="{p}" xmlns:a="{a}" xmlns:r="{r}">
                    <p:cSld><p:spTree>
                      <p:pic>
                        <p:nvPicPr><p:cNvPr id="2" name="Photo" descr="Chart"/></p:nvPicPr>
                        <p:blipFill><a:blip r:embed="rId1"/></p:blipFill>
                      </p:pic>
                    </p:spTree></p:cSld></p:sld>"#
                ),
            ),
            (
                "ppt/slides/_rels/slide1.xml.rels",
                format!(
                    r#"<Relationships xmlns="{rels}">
                    <Relationship Id="rId1" Type="image" Target="../media/chart-a.png"/>
                    </Relationships>"#
                ),
            ),
        ] {
            zip.start_file(name, options).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        // Relationship points at a part that is not in the package.
        zip.finish().unwrap();
        let error = pptx_blocks(file.path(), None).unwrap_err();
        assert!(
            format!("{error:#}").contains("ppt/media/chart-a.png is missing"),
            "{error:#}"
        );
    }

    /// Two pictures past the in-memory limit still compare by their bytes, not by the shared name.
    #[test]
    fn oversized_slide_pictures_compare_by_digest() {
        let picture = |bytes: &[u8]| {
            let file = tempfile::Builder::new().suffix(".pptx").tempfile().unwrap();
            let mut zip = zip::ZipWriter::new(file.reopen().unwrap());
            let options = zip::write::SimpleFileOptions::default();
            let p = "http://schemas.openxmlformats.org/presentationml/2006/main";
            let a = "http://schemas.openxmlformats.org/drawingml/2006/main";
            let r = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
            let rels = "http://schemas.openxmlformats.org/package/2006/relationships";
            for (name, body) in [
                (
                    "ppt/presentation.xml",
                    format!(
                        r#"<p:presentation xmlns:p="{p}" xmlns:r="{r}"><p:sldIdLst>
                        <p:sldId id="256" r:id="rId1"/></p:sldIdLst></p:presentation>"#
                    ),
                ),
                (
                    "ppt/_rels/presentation.xml.rels",
                    format!(
                        r#"<Relationships xmlns="{rels}">
                        <Relationship Id="rId1" Type="{r}/slide" Target="slides/slide1.xml"/>
                        </Relationships>"#
                    ),
                ),
                (
                    "ppt/slides/slide1.xml",
                    format!(
                        r#"<p:sld xmlns:p="{p}" xmlns:a="{a}" xmlns:r="{r}">
                        <p:cSld><p:spTree>
                          <p:pic>
                            <p:nvPicPr><p:cNvPr id="2" name="Photo" descr="Chart"/></p:nvPicPr>
                            <p:blipFill><a:blip r:embed="rId1"/></p:blipFill>
                          </p:pic>
                        </p:spTree></p:cSld></p:sld>"#
                    ),
                ),
                (
                    "ppt/slides/_rels/slide1.xml.rels",
                    format!(
                        r#"<Relationships xmlns="{rels}">
                        <Relationship Id="rId1" Type="image" Target="../media/chart.png"/>
                        </Relationships>"#
                    ),
                ),
            ] {
                zip.start_file(name, options).unwrap();
                zip.write_all(body.as_bytes()).unwrap();
            }
            zip.start_file("ppt/media/chart.png", options).unwrap();
            zip.write_all(bytes).unwrap();
            zip.finish().unwrap();
            let doc = pptx_blocks_limited(file.path(), None, None, 8).unwrap();
            let line = doc
                .blocks
                .iter()
                .map(|b| b.text.as_str())
                .find(|t| t.contains("Image:"))
                .unwrap()
                .to_string();
            (line, doc.pictures[0].1.digest.clone())
        };
        let left = picture(b"left-chart-bytes");
        let right = picture(b"right-chart-bytes");
        assert_eq!(left.1, digest_hex(b"left-chart-bytes"));
        assert_eq!(right.1, digest_hex(b"right-chart-bytes"));
        assert_ne!(left.0, right.0);
        assert!(left.0.contains(&left.1[..8]), "{}", left.0);
        assert!(!left.0.contains("chart.png"), "{}", left.0);
        assert!(left.1.len() == 64 && right.1.len() == 64);
    }
}
