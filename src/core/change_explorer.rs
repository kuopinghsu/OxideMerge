//! Shared change entries for All Differences / a future Change Explorer.
//!
//! Adapters map viewer-specific results into [`ChangeEntry`] without re-running compares.

use super::analysis;
use super::folder::CmpStatus;

/// Kind of a listed change, when the source can tell them apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(dead_code)] // Moved/Ambiguous/Conflict reserved for later viewer adapters.
pub enum ChangeKind {
    Added,
    Removed,
    Modified,
    Moved,
    Conflict,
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
}

/// Where to navigate for this entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangeLocation {
    /// A difference block inside a text file of All Differences / a text tab.
    #[allow(dead_code)] // Built by hunk adapters / tests until wired into DiffsView rows.
    TextHunk { file: String, block: usize },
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
        CmpStatus::Identical
        | CmpStatus::Error
        | CmpStatus::NotCompared
        | CmpStatus::Pending => None,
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
#[cfg(test)]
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
