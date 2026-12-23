//! Shared change entries for All Differences / a future Change Explorer.
//!
//! Adapters map viewer-specific results into [`ChangeEntry`] without re-running compares.

use std::ops::Range;

use super::analysis;
use super::diff::{BlockKind, DiffResult};
use super::folder::CmpStatus;
use super::html_report;

/// Kind of a listed change, when the source can tell them apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChangeKind {
    Added,
    Removed,
    Modified,
    Moved,
    Conflict,
    /// Another pairing is as likely.
    Ambiguous,
}

impl ChangeKind {
    pub fn label_key(self) -> &'static str {
        match self {
            ChangeKind::Added => "change_explorer.kind_added",
            ChangeKind::Removed => "change_explorer.kind_removed",
            ChangeKind::Modified => "change_explorer.kind_modified",
            ChangeKind::Moved => "change_explorer.kind_moved",
            ChangeKind::Conflict => "change_explorer.kind_conflict",
            ChangeKind::Ambiguous => "change_explorer.kind_ambiguous",
        }
    }

    /// What one change of this kind is, in a word.
    pub fn word_key(self) -> &'static str {
        match self {
            ChangeKind::Added => "changes.added",
            ChangeKind::Removed => "changes.removed",
            ChangeKind::Modified => "changes.changed",
            ChangeKind::Moved => "analysis.moved",
            ChangeKind::Conflict => "changes.conflict",
            ChangeKind::Ambiguous => "analysis.tree_ambiguous",
        }
    }
}

/// Where to navigate for this entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangeLocation {
    /// A difference block inside a text file of All Differences / a text tab.
    TextHunk { file: String, block: usize },
    /// A byte range inside a binary compare.
    BinaryRange { file: String, start: u64, end: u64 },
    /// A table (CSV) match row; `key` is optional matching-key evidence when known.
    TableRecord {
        file: String,
        row: usize,
        key: Option<String>,
    },
    /// A structured / XML tree node path (side-agnostic path string from the tree engine).
    StructuredPath { file: String, path: String },
    /// A folder item that differs or exists on only some sides (no hunk yet).
    FolderFile { file: String },
}

/// Prefix of shareable location strings (`oxidemerge:v1:…`). Relative paths only.
pub const LOCATION_PREFIX: &str = "oxidemerge:v1:";

/// Encode a location for the clipboard. Paths stay relative; `:` and `%` are escaped.
pub fn encode_location(loc: &ChangeLocation) -> String {
    match loc {
        ChangeLocation::FolderFile { file } => {
            format!("{LOCATION_PREFIX}file:{}", escape_loc_path(file))
        }
        ChangeLocation::TextHunk { file, block } => {
            format!("{LOCATION_PREFIX}hunk:{}:{block}", escape_loc_path(file))
        }
        ChangeLocation::BinaryRange { file, start, end } => {
            format!(
                "{LOCATION_PREFIX}binary:{}:{start}:{end}",
                escape_loc_path(file)
            )
        }
        ChangeLocation::TableRecord { file, row, key } => match key {
            Some(k) if !k.is_empty() => format!(
                "{LOCATION_PREFIX}table:{}:{row}:{}",
                escape_loc_path(file),
                escape_loc_path(k)
            ),
            _ => format!("{LOCATION_PREFIX}table:{}:{row}", escape_loc_path(file)),
        },
        ChangeLocation::StructuredPath { file, path } => format!(
            "{LOCATION_PREFIX}tree:{}:{}",
            escape_loc_path(file),
            escape_loc_path(path)
        ),
    }
}

/// Parse a shareable location. Rejects absolute paths and unsupported versions.
pub fn parse_location(s: &str) -> Result<ChangeLocation, &'static str> {
    let s = s.trim();
    let rest = s
        .strip_prefix(LOCATION_PREFIX)
        .ok_or("unsupported location format")?;
    if let Some(path) = rest.strip_prefix("file:") {
        let file = unescape_loc_path(path)?;
        reject_absolute(&file)?;
        Ok(ChangeLocation::FolderFile { file })
    } else if let Some(rest) = rest.strip_prefix("hunk:") {
        let (path, block) = rest.rsplit_once(':').ok_or("invalid hunk location")?;
        let file = unescape_loc_path(path)?;
        reject_absolute(&file)?;
        let block: usize = block.parse().map_err(|_| "invalid hunk index")?;
        Ok(ChangeLocation::TextHunk { file, block })
    } else if let Some(rest) = rest.strip_prefix("binary:") {
        let (mid, end_s) = rest.rsplit_once(':').ok_or("invalid binary location")?;
        let (path, start_s) = mid.rsplit_once(':').ok_or("invalid binary location")?;
        let file = unescape_loc_path(path)?;
        reject_absolute(&file)?;
        let start: u64 = start_s.parse().map_err(|_| "invalid binary offset")?;
        let end: u64 = end_s.parse().map_err(|_| "invalid binary offset")?;
        Ok(ChangeLocation::BinaryRange { file, start, end })
    } else if let Some(rest) = rest.strip_prefix("table:") {
        // table:path:row or table:path:row:key (path/key escaped so raw ':' only separates).
        let parts: Vec<&str> = rest.splitn(3, ':').collect();
        match parts.as_slice() {
            [path, row_s] => {
                let file = unescape_loc_path(path)?;
                reject_absolute(&file)?;
                let row: usize = row_s.parse().map_err(|_| "invalid table row")?;
                Ok(ChangeLocation::TableRecord {
                    file,
                    row,
                    key: None,
                })
            }
            [path, row_s, key] => {
                let file = unescape_loc_path(path)?;
                reject_absolute(&file)?;
                let row: usize = row_s.parse().map_err(|_| "invalid table row")?;
                let key = unescape_loc_path(key)?;
                Ok(ChangeLocation::TableRecord {
                    file,
                    row,
                    key: (!key.is_empty()).then_some(key),
                })
            }
            _ => Err("invalid table location"),
        }
    } else if let Some(rest) = rest.strip_prefix("tree:") {
        let (path, node) = rest.rsplit_once(':').ok_or("invalid tree location")?;
        let file = unescape_loc_path(path)?;
        reject_absolute(&file)?;
        let path = unescape_loc_path(node)?;
        Ok(ChangeLocation::StructuredPath { file, path })
    } else {
        Err("unsupported location kind")
    }
}

fn escape_loc_path(path: &str) -> String {
    path.replace('%', "%25").replace(':', "%3A")
}

fn unescape_loc_path(path: &str) -> Result<String, &'static str> {
    let mut out = String::with_capacity(path.len());
    let mut chars = path.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' {
            let a = chars.next().ok_or("bad escape")?;
            let b = chars.next().ok_or("bad escape")?;
            let hex = format!("{a}{b}");
            let byte = u8::from_str_radix(&hex, 16).map_err(|_| "bad escape")?;
            out.push(char::from(byte));
        } else {
            out.push(c);
        }
    }
    Ok(out)
}

fn reject_absolute(path: &str) -> Result<(), &'static str> {
    if path.is_empty()
        || path.starts_with('/')
        || path.starts_with('\\')
        || (path.len() > 1 && path.as_bytes()[1] == b':')
    {
        return Err("absolute paths are not allowed");
    }
    if path.split(['/', '\\']).any(|p| p == "..") {
        return Err("parent path segments are not allowed");
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub navigate: bool,
    pub copy: bool,
    pub review: bool,
}

impl Capabilities {
    #[cfg_attr(not(test), allow(dead_code))]
    pub const NAVIGATE: Self = Self {
        navigate: true,
        copy: false,
        review: false,
    };
}

/// One change in a session-scoped explorer list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeEntry {
    pub id: String,
    pub kind: ChangeKind,
    pub file: String,
    pub location: ChangeLocation,
    pub summary: String,
    pub caps: Capabilities,
    pub stale: bool,
}

/// Maps a folder item to an explorer kind when that is all that is known.
///
/// `Unique` uses `exists`: present only on later sides → Added; only on earlier sides →
/// Removed; otherwise Added (e.g. middle-only in a three-way).
pub fn kind_from_folder_item(status: CmpStatus, exists: &[bool]) -> Option<ChangeKind> {
    match status {
        CmpStatus::Different => Some(ChangeKind::Modified),
        CmpStatus::Unique => Some(unique_kind(exists)),
        CmpStatus::Identical | CmpStatus::Error | CmpStatus::NotCompared | CmpStatus::Pending => {
            None
        }
    }
}

/// Maps a text difference block to an explorer kind.
pub fn kind_from_block(result: &DiffResult, block: usize) -> ChangeKind {
    let blk = &result.blocks[block];
    if result.panes == 2 {
        return match (blk.ranges[0].is_empty(), blk.ranges[1].is_empty()) {
            (true, _) => ChangeKind::Added,
            (_, true) => ChangeKind::Removed,
            _ => ChangeKind::Modified,
        };
    }
    match blk.kind {
        BlockKind::Conflict => ChangeKind::Conflict,
        _ => ChangeKind::Modified,
    }
}

/// Fingerprint of a text block for remapping after recompute (same as HTML `data-cid`).
pub fn block_fingerprint(path: &str, result: &DiffResult, block: usize) -> String {
    let (kclass, _) = html_report::kind(result, block);
    let ranges: Vec<Range<usize>> = result.blocks[block].ranges.to_vec();
    html_report::change_fingerprint(path, kclass, &ranges)
}

/// Resolves a shareable text-hunk index against the current diff.
///
/// When `is_listed` says the stored index is no longer shown (for example a filtered hunk list),
/// remaps through [`block_fingerprint`] while the change at that index is still present. Returns
/// [`msg.change_location_stale`] when the index is out of range or the underlying change is gone.
pub fn resolve_text_hunk_block_filtered(
    path: &str,
    block: usize,
    result: &DiffResult,
    mut is_listed: impl FnMut(usize) -> bool,
) -> Result<usize, &'static str> {
    if is_listed(block) {
        return Ok(block);
    }
    if block < result.blocks.len() {
        let fp = block_fingerprint(path, result, block);
        if let Some(b) = remap_block_by_fingerprint(path, &fp, result) {
            if is_listed(b) {
                return Ok(b);
            }
        }
    }
    if block >= result.blocks.len() {
        Err("msg.change_location_stale")
    } else {
        Err("msg.change_location_not_found")
    }
}

/// Like [`resolve_text_hunk_block_filtered`], treating every in-range block as listed.
#[allow(dead_code)]
pub fn resolve_text_hunk_block(
    path: &str,
    block: usize,
    result: &DiffResult,
) -> Result<usize, &'static str> {
    resolve_text_hunk_block_filtered(path, block, result, |_| true)
}

/// Finds the block with `fingerprint` in a recomputed result, if it is still listed.
pub fn remap_block_by_fingerprint(
    path: &str,
    fingerprint: &str,
    result: &DiffResult,
) -> Option<usize> {
    (0..result.blocks.len()).find(|&b| block_fingerprint(path, result, b) == fingerprint)
}

/// Updates a cached hunk entry after recompute; marks it stale when no block matches.
///
/// `before` is the diff result the entry's `block` index referred to. Explorer lists in
/// DiffsView rebuild each frame; this helper is for panels that keep entries across edits.
#[cfg_attr(not(test), allow(dead_code))]
pub fn remap_text_hunk_entry(
    entry: &mut ChangeEntry,
    path: &str,
    before: &DiffResult,
    after: &DiffResult,
) {
    let ChangeLocation::TextHunk { block, .. } = entry.location else {
        return;
    };
    let fingerprint = block_fingerprint(path, before, block);
    if let Some(new) = remap_block_by_fingerprint(path, &fingerprint, after) {
        entry.location = ChangeLocation::TextHunk {
            file: entry.file.clone(),
            block: new,
        };
        entry.kind = kind_from_block(after, new);
        entry.stale = false;
    } else {
        entry.stale = true;
    }
}

fn unique_kind(exists: &[bool]) -> ChangeKind {
    let n = exists.len();
    let has_left = exists.first().copied().unwrap_or(false);
    let has_right = n
        .checked_sub(1)
        .and_then(|i| exists.get(i).copied())
        .unwrap_or(false);
    // Left-only (missing on the right) → Removed; otherwise Added (right-only or mixed).
    if has_left && !has_right {
        ChangeKind::Removed
    } else {
        ChangeKind::Added
    }
}

/// A file-level entry for All Differences (before or without a loaded hunk).
#[cfg_attr(not(test), allow(dead_code))]
pub fn folder_file_entry(
    rel: &str,
    status: CmpStatus,
    exists: &[bool],
    index: usize,
) -> Option<ChangeEntry> {
    let kind = kind_from_folder_item(status, exists)?;
    let file = rel.to_string();
    let id = analysis::identity(&(index, &file, kind as u8));
    let summary = match kind {
        ChangeKind::Added => "only on some sides".into(),
        ChangeKind::Removed => "missing on some sides".into(),
        ChangeKind::Modified => "contents differ".into(),
        _ => kind.label_key().into(),
    };
    Some(ChangeEntry {
        id,
        kind,
        file: file.clone(),
        location: ChangeLocation::FolderFile { file },
        summary,
        caps: Capabilities::NAVIGATE,
        stale: false,
    })
}

/// A hunk-level entry once a text file's differences are loaded.
#[cfg_attr(not(test), allow(dead_code))]
pub fn text_hunk_entry(
    rel: &str,
    block: usize,
    kind: ChangeKind,
    summary: impl Into<String>,
) -> ChangeEntry {
    let file = rel.to_string();
    let id = analysis::identity(&(&file, block, kind as u8));
    ChangeEntry {
        id,
        kind,
        file: file.clone(),
        location: ChangeLocation::TextHunk { file, block },
        summary: summary.into(),
        caps: Capabilities {
            navigate: true,
            copy: true,
            review: true,
        },
        stale: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_status_maps_to_kind() {
        assert_eq!(
            kind_from_folder_item(CmpStatus::Different, &[true, true]),
            Some(ChangeKind::Modified)
        );
        assert_eq!(
            kind_from_folder_item(CmpStatus::Unique, &[false, true]),
            Some(ChangeKind::Added)
        );
        assert_eq!(
            kind_from_folder_item(CmpStatus::Unique, &[true, false]),
            Some(ChangeKind::Removed)
        );
        assert_eq!(
            kind_from_folder_item(CmpStatus::Identical, &[true, true]),
            None
        );
    }

    #[test]
    fn folder_file_entry_is_stable_for_same_inputs() {
        let a = folder_file_entry("src/a.txt", CmpStatus::Different, &[true, true], 0).unwrap();
        let b = folder_file_entry("src/a.txt", CmpStatus::Different, &[true, true], 0).unwrap();
        assert_eq!(a.id, b.id);
        assert_eq!(a.kind, ChangeKind::Modified);
        assert!(a.caps.navigate);
        assert!(!a.stale);
    }

    #[test]
    fn kind_from_block_two_way() {
        use crate::core::diff::{self, DiffOptions};
        let opts = DiffOptions::default();
        let result = diff::compute(
            &[
                &["base\n".to_string(), "line\n".to_string()],
                &["base\n".to_string(), "diff\n".to_string()],
            ],
            &opts,
        );
        assert_eq!(kind_from_block(&result, 0), ChangeKind::Modified);
        let added = diff::compute(&[&[] as &[String], &["x\n".to_string()]], &opts);
        assert_eq!(kind_from_block(&added, 0), ChangeKind::Added);
        let removed = diff::compute(&[&["x\n".to_string()], &[] as &[String]], &opts);
        assert_eq!(kind_from_block(&removed, 0), ChangeKind::Removed);
    }

    #[test]
    fn block_fingerprint_and_remap_round_trip() {
        use crate::core::diff::{self, DiffOptions};
        let opts = DiffOptions::default();
        let left = vec!["a\n".into(), "b\n".into()];
        let right = vec!["a\n".into(), "B\n".into()];
        let result = diff::compute(&[&left, &right], &opts);
        let fp = block_fingerprint("x.txt", &result, 0);
        assert_eq!(remap_block_by_fingerprint("x.txt", &fp, &result), Some(0));
        let mut entry = text_hunk_entry("x.txt", 0, ChangeKind::Modified, "hunk");
        remap_text_hunk_entry(&mut entry, "x.txt", &result, &result);
        assert!(!entry.stale);
        let gone = diff::compute(&[&left, &left], &opts);
        remap_text_hunk_entry(&mut entry, "x.txt", &result, &gone);
        assert!(entry.stale);
    }

    #[test]
    fn binary_location_round_trips() {
        let loc = ChangeLocation::BinaryRange {
            file: "bin.dat".into(),
            start: 16,
            end: 32,
        };
        assert_eq!(parse_location(&encode_location(&loc)).unwrap(), loc);
    }

    #[test]
    fn table_and_tree_location_round_trips() {
        let table = ChangeLocation::TableRecord {
            file: "data/a:b.csv".into(),
            row: 4,
            key: Some("id:7".into()),
        };
        assert_eq!(parse_location(&encode_location(&table)).unwrap(), table);
        let plain = ChangeLocation::TableRecord {
            file: "rows.csv".into(),
            row: 0,
            key: None,
        };
        assert_eq!(parse_location(&encode_location(&plain)).unwrap(), plain);
        let tree = ChangeLocation::StructuredPath {
            file: "cfg.xml".into(),
            path: "/root/item[2]/attr".into(),
        };
        assert_eq!(parse_location(&encode_location(&tree)).unwrap(), tree);
    }

    #[test]
    fn text_hunk_entry_carries_block() {
        let e = text_hunk_entry("main.rs", 3, ChangeKind::Conflict, "conflict");
        assert_eq!(
            e.location,
            ChangeLocation::TextHunk {
                file: "main.rs".into(),
                block: 3
            }
        );
        assert!(e.caps.copy && e.caps.review);
    }

    #[test]
    fn resolve_text_hunk_respects_listed_blocks() {
        use crate::core::diff::{self, DiffOptions};
        let opts = DiffOptions::default();
        let left = vec!["a\n".into(), "b\n".into(), "c\n".into(), "d\n".into()];
        let right = vec!["A\n".into(), "b\n".into(), "C\n".into(), "d\n".into()];
        let result = diff::compute(&[&left, &right], &opts);
        assert!(result.blocks.len() > 1, "fixture needs multiple blocks");
        let listed = |b: usize| b == 0;
        assert_eq!(
            resolve_text_hunk_block_filtered("p.txt", 0, &result, listed),
            Ok(0)
        );
        let other = (1..result.blocks.len()).find(|&b| !listed(b)).unwrap();
        assert_eq!(
            resolve_text_hunk_block_filtered("p.txt", other, &result, listed),
            Err("msg.change_location_not_found")
        );
        assert_eq!(
            resolve_text_hunk_block_filtered("p.txt", result.blocks.len(), &result, |_| false),
            Err("msg.change_location_stale")
        );
    }

    #[test]
    fn location_round_trips_and_rejects_absolute_paths() {
        let hunk = ChangeLocation::TextHunk {
            file: "src/a:b.rs".into(),
            block: 2,
        };
        let s = encode_location(&hunk);
        assert!(s.starts_with(LOCATION_PREFIX));
        assert_eq!(parse_location(&s).unwrap(), hunk);
        assert_eq!(
            parse_location(&encode_location(&ChangeLocation::FolderFile {
                file: "cfg/app.toml".into(),
            }))
            .unwrap(),
            ChangeLocation::FolderFile {
                file: "cfg/app.toml".into(),
            }
        );
        assert!(parse_location("oxidemerge:v1:file:/etc/passwd").is_err());
        assert!(parse_location("oxidemerge:v1:file:../secret").is_err());
        assert!(parse_location("oxidemerge:v2:file:a.txt").is_err());
    }
}
