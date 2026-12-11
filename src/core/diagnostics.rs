//! Read-only comparison diagnostics: why a text compare reports identical or different.

use super::diff::{DiffOptions, DiffResult};
use super::text::{encode, TextDoc};

/// Whether reconstructed bytes match across panes (same source as the in-memory compare).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RawEquality {
    Equal,
    Different,
    /// Could not measure (for example a pane has no reconstructible text yet).
    Unavailable,
}

/// Overall comparison result after the active rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticResult {
    Identical,
    /// Raw or loaded text differs, but every difference block is ignored by the rules.
    IdenticalAfterIgnore,
    Different,
}

/// Structured diagnostics for a text comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComparisonDiagnostics {
    pub raw_bytes: RawEquality,
    /// Per-pane encoding names, left to right.
    pub encodings: Vec<String>,
    /// Per-pane EOL labels (with "mixed" when a side has mixed endings).
    pub line_endings: Vec<String>,
    pub ignored_blocks: usize,
    pub ignored_lines: usize,
    pub effective_differences: usize,
    pub result: DiagnosticResult,
    /// Non-fatal note keys under `diagnostics.note_*` (localized by the UI).
    pub notes: Vec<&'static str>,
}

#[cfg(test)]
impl ComparisonDiagnostics {
    /// English clipboard/report lines for unit tests (the UI builds localized rows itself).
    pub fn summary_text(&self, rules: &[String]) -> String {
        let raw = match self.raw_bytes {
            RawEquality::Equal => "equal",
            RawEquality::Different => "different",
            RawEquality::Unavailable => "unavailable",
        };
        let result = match self.result {
            DiagnosticResult::Identical => "identical",
            DiagnosticResult::IdenticalAfterIgnore => "identical after ignored changes",
            DiagnosticResult::Different => "different after normalization",
        };
        let rules = if rules.is_empty() {
            "defaults".to_string()
        } else {
            rules.join("; ")
        };
        let mut rows: Vec<(String, String)> = vec![
            ("Raw bytes".into(), raw.into()),
            ("Encodings".into(), self.encodings.join(" / ")),
            ("Line endings".into(), self.line_endings.join(" / ")),
            ("Effective rules".into(), rules),
            (
                "Ignored differences".into(),
                format!(
                    "{} blocks, {} lines",
                    self.ignored_blocks, self.ignored_lines
                ),
            ),
            (
                "Effective differences".into(),
                self.effective_differences.to_string(),
            ),
            ("Result".into(), result.into()),
        ];
        for note in &self.notes {
            rows.push(("Note".into(), (*note).into()));
        }
        rows.into_iter()
            .map(|(k, v)| format!("{k}\t{v}"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Builds diagnostics for the panes of a text comparison.
///
/// For three-way compares, counts come from the full `DiffResult` (left/base/right blocks).
/// Raw bytes and encoding/EOL rows list every pane.
pub fn for_text(
    docs: &[&TextDoc],
    result: &DiffResult,
    _opts: &DiffOptions,
) -> ComparisonDiagnostics {
    let encodings: Vec<String> = docs.iter().map(|d| d.encoding.name()).collect();
    let line_endings: Vec<String> = docs
        .iter()
        .map(|d| {
            if d.mixed_eol {
                format!("{} (mixed)", d.eol.label())
            } else {
                d.eol.label().to_string()
            }
        })
        .collect();

    let mut notes = Vec::new();
    let raw_bytes = raw_equality(docs);
    // Always reconstructed from the loaded documents so diagnostics match the shown DiffResult,
    // even when files change on disk after open.
    notes.push("diagnostics.note_from_loaded");
    if docs.len() > 2 {
        notes.push("diagnostics.note_three_way");
    }

    let ignored_blocks = result.blocks.iter().filter(|b| b.ignored).count();
    let stats = result.stats();
    let effective_differences = result.significant_blocks();
    let result_kind = if effective_differences == 0 {
        if ignored_blocks > 0 || matches!(raw_bytes, RawEquality::Different) {
            DiagnosticResult::IdenticalAfterIgnore
        } else {
            DiagnosticResult::Identical
        }
    } else {
        DiagnosticResult::Different
    };

    ComparisonDiagnostics {
        raw_bytes,
        encodings,
        line_endings,
        ignored_blocks,
        ignored_lines: stats.ignored,
        effective_differences,
        result: result_kind,
        notes,
    }
}

fn raw_equality(docs: &[&TextDoc]) -> RawEquality {
    if docs.len() < 2 {
        return RawEquality::Unavailable;
    }
    let bytes: Vec<Vec<u8>> = docs
        .iter()
        .map(|d| encode(&d.text(), d.encoding, d.bom))
        .collect();
    if bytes.windows(2).all(|w| w[0] == w[1]) {
        RawEquality::Equal
    } else {
        RawEquality::Different
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::diff::{self, DiffOptions};
    use crate::core::text::{Eol, TextDoc, TextEncoding};
    use std::path::PathBuf;

    fn docs(left: &str, right: &str) -> (TextDoc, TextDoc) {
        (
            TextDoc::from_text(None, left),
            TextDoc::from_text(None, right),
        )
    }

    #[test]
    fn raw_equal_identical_text() {
        let (a, b) = docs("one\ntwo\n", "one\ntwo\n");
        let r = diff::compute(&[&a.lines, &b.lines], &DiffOptions::default());
        let d = for_text(&[&a, &b], &r, &DiffOptions::default());
        assert_eq!(d.raw_bytes, RawEquality::Equal);
        assert_eq!(d.effective_differences, 0);
        assert_eq!(d.result, DiagnosticResult::Identical);
        assert!(d.notes.contains(&"diagnostics.note_from_loaded"));
    }

    #[test]
    fn disk_change_after_load_does_not_affect_raw_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "same\n").unwrap();
        let mut a = TextDoc::from_text(Some(PathBuf::from(&path)), "same\n");
        let b = TextDoc::from_text(None, "same\n");
        a.modified = false;
        let r = diff::compute(&[&a.lines, &b.lines], &DiffOptions::default());
        assert_eq!(
            for_text(&[&a, &b], &r, &DiffOptions::default()).raw_bytes,
            RawEquality::Equal
        );
        // File on disk diverges; diagnostics still use the loaded text.
        std::fs::write(&path, "changed on disk\n").unwrap();
        let d = for_text(&[&a, &b], &r, &DiffOptions::default());
        assert_eq!(d.raw_bytes, RawEquality::Equal);
        assert_eq!(d.result, DiagnosticResult::Identical);
    }

    #[test]
    fn eol_only_difference_ignored_when_ignore_eol() {
        let mut a = TextDoc::from_text(None, "one\ntwo\n");
        let mut b = TextDoc::from_text(None, "one\r\ntwo\r\n");
        a.eol = Eol::Lf;
        b.eol = Eol::CrLf;
        let opts = DiffOptions {
            ignore_eol: true,
            ..Default::default()
        };
        let r = diff::compute(&[&a.lines, &b.lines], &opts);
        let d = for_text(&[&a, &b], &r, &opts);
        assert_eq!(d.raw_bytes, RawEquality::Different);
        assert_eq!(d.line_endings, vec!["LF".to_string(), "CRLF".to_string()]);
        assert_eq!(d.effective_differences, 0);
        assert_eq!(d.result, DiagnosticResult::IdenticalAfterIgnore);
    }

    #[test]
    fn real_change_is_different() {
        let (a, b) = docs("one\nold\n", "one\nnew\n");
        let r = diff::compute(&[&a.lines, &b.lines], &DiffOptions::default());
        let d = for_text(&[&a, &b], &r, &DiffOptions::default());
        assert_eq!(d.raw_bytes, RawEquality::Different);
        assert!(d.effective_differences >= 1);
        assert_eq!(d.result, DiagnosticResult::Different);
        assert!(d.summary_text(&[]).contains("Effective differences"));
    }

    #[test]
    fn whitespace_normalized_equal_is_identical_after_ignore() {
        let (a, b) = docs("value 1\n", "value  1\n");
        let opts = DiffOptions {
            whitespace: diff::WhitespaceMode::IgnoreChange,
            ..Default::default()
        };
        let r = diff::compute(&[&a.lines, &b.lines], &opts);
        let d = for_text(&[&a, &b], &r, &opts);
        assert_eq!(d.raw_bytes, RawEquality::Different);
        assert_eq!(d.effective_differences, 0);
        assert_eq!(d.result, DiagnosticResult::IdenticalAfterIgnore);
    }

    #[test]
    fn encodings_are_listed_per_pane() {
        let mut a = TextDoc::from_text(None, "x\n");
        let mut b = TextDoc::from_text(None, "x\n");
        a.encoding = TextEncoding::Utf8;
        b.encoding = TextEncoding::Utf16Le;
        let r = diff::compute(&[&a.lines, &b.lines], &DiffOptions::default());
        let d = for_text(&[&a, &b], &r, &DiffOptions::default());
        assert_eq!(
            d.encodings,
            vec!["UTF-8".to_string(), "UTF-16LE".to_string()]
        );
    }

    #[test]
    fn mixed_eol_preserve_follows_doc_text_after_insert() {
        let mut a = TextDoc::from_text(None, "one\r\ntwo\n");
        a.preserve_eols = true;
        a.mixed_eol = true;
        // Keep original_eols aligned with lines the way TextDoc::text() expects.
        assert_eq!(a.original_eols.len(), a.lines.len());
        a.lines.insert(1, "mid".into());
        // After insert without updating original_eols, text() falls back (len mismatch guard).
        let encoded = encode(&a.text(), a.encoding, a.bom);
        let b = TextDoc::from_text(None, &a.text());
        let r = diff::compute(&[&a.lines, &b.lines], &DiffOptions::default());
        let d = for_text(&[&a, &b], &r, &DiffOptions::default());
        assert_eq!(
            encode(&a.text(), a.encoding, a.bom),
            encoded,
            "diagnostics must use TextDoc::text()"
        );
        assert_eq!(d.raw_bytes, RawEquality::Equal);
    }
}
