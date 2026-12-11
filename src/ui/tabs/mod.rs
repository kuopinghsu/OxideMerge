//! Shared tab presentation: search, safe path labels, and layout math.
//!
//! Both tab orientations read the same open comparisons. This module does not
//! own that collection and does not open, close, or reload anything.

mod layout;

pub use layout::{
    layout_strip, overflow_edges, page_scroll_offset, page_scroll_offset_1d, readable_tab_width,
    reveal_scroll_offset, sidebar_frame, snap_scroll_offset, snap_scroll_offset_1d,
    strip_content_width, tab_chrome, MIN_COMPARE_WIDTH, TAB_GAP, TAB_MAX,
};

use std::path::Path;

/// Case-insensitive match. An empty query matches everything. Every
/// whitespace-separated word must appear somewhere in `haystack`.
pub fn tab_matches(query: &str, haystack: &str) -> bool {
    let query = query.trim();
    if query.is_empty() {
        return true;
    }
    let haystack = haystack.to_lowercase();
    query
        .split_whitespace()
        .all(|word| haystack.contains(&word.to_lowercase()))
}

/// A path or URL as a tab may show it. Remote URLs lose any password.
pub fn safe_tab_path(path: &Path) -> String {
    let text = path.display().to_string();
    if text.contains("://") {
        crate::core::remote_url::without_password(&text)
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn search_matches_case_insensitively_and_ignores_an_empty_query() {
        assert!(tab_matches("", "Config.rs"));
        assert!(tab_matches("   ", "Config.rs"));
        assert!(tab_matches("CONF", "src/ui/config.rs"));
        assert!(tab_matches("ui config", "src/ui/config.rs"));
        assert!(tab_matches("設定", "src/設定.rs"));
        assert!(!tab_matches("missing", "src/ui/config.rs"));
        assert!(!tab_matches("config zz", "src/ui/config.rs"));
    }

    #[test]
    fn remote_tab_paths_drop_passwords() {
        let path = Path::new("sftp://ann:secret@example.com/a.txt");
        assert_eq!(safe_tab_path(path), "sftp://ann@example.com/a.txt");
        assert_eq!(safe_tab_path(Path::new("src/main.rs")), "src/main.rs");
    }
}
