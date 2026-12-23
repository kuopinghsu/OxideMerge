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

/// An extra diagnostic row (CSV/tree/…) with a localizable label key and a ready value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticRow {
    /// i18n key for the label (e.g. `diagnostics.matching_strategy`).
    pub label: &'static str,
    pub value: String,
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
    /// Optional CSV/tree rows appended after the core text diagnostics.
    pub extras: Vec<DiagnosticRow>,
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
        extras: Vec::new(),
    }
}

/// CSV/table matching evidence from an existing [`super::table_match::TableDiff`].
pub fn table_extras(
    diff: &super::table_match::TableDiff,
    matching: &super::table_match::TableMatch,
) -> Vec<DiagnosticRow> {
    use super::table_match::{ColumnPolicy, KeyColumn, Warning};
    use crate::i18n::{tr, trf};
    let mut extras = Vec::new();
    let strategy = if matching.keys.is_empty() {
        tr("diagnostics.match_by_position").to_string()
    } else {
        let keys: Vec<String> = matching
            .keys
            .iter()
            .map(|k| match k {
                KeyColumn::Name(n) => n.clone(),
                KeyColumn::Index(i) => format!("#{i}"),
            })
            .collect();
        trf("diagnostics.match_by_key", &[("keys", keys.join(", "))])
    };
    extras.push(DiagnosticRow {
        label: "diagnostics.matching_strategy",
        value: strategy,
    });
    extras.push(DiagnosticRow {
        label: "diagnostics.column_pairing",
        value: tr(match matching.columns {
            ColumnPolicy::Name => "diagnostics.columns_by_name",
            ColumnPolicy::Position => "diagnostics.columns_by_position",
        })
        .to_string(),
    });
    let c = &diff.counts;
    extras.push(DiagnosticRow {
        label: "diagnostics.table_counts",
        value: trf(
            "diagnostics.table_counts_value",
            &[
                ("identical", c.identical.to_string()),
                ("modified", c.modified.to_string()),
                ("added", c.added.to_string()),
                ("removed", c.removed.to_string()),
                ("moved", c.moved.to_string()),
                ("ambiguous", c.ambiguous.to_string()),
            ],
        ),
    });
    if c.ambiguous > 0 {
        extras.push(DiagnosticRow {
            label: "diagnostics.ambiguous_entries",
            value: c.ambiguous.to_string(),
        });
    }
    if c.moved > 0 {
        extras.push(DiagnosticRow {
            label: "diagnostics.moved_entries",
            value: c.moved.to_string(),
        });
    }
    for w in &diff.warnings {
        let value = match w {
            Warning::DuplicateHeader { side, column } => trf(
                "diagnostics.warn_dup_header",
                &[("side", (side + 1).to_string()), ("column", column.clone())],
            ),
            Warning::UnknownColumn { side, column } => trf(
                "table.warn_unknown_column",
                &[("side", (side + 1).to_string()), ("column", column.clone())],
            ),
            Warning::UnpairedColumns { side, columns } => trf(
                "diagnostics.warn_unpaired",
                &[
                    ("side", (side + 1).to_string()),
                    ("columns", columns.join(", ")),
                ],
            ),
            Warning::DuplicateKeys { side, records } => trf(
                "diagnostics.warn_dup_keys",
                &[("side", (side + 1).to_string()), ("n", records.to_string())],
            ),
            Warning::EmptyKeys { side, records } => trf(
                "diagnostics.warn_empty_keys",
                &[("side", (side + 1).to_string()), ("n", records.to_string())],
            ),
        };
        extras.push(DiagnosticRow {
            label: "diagnostics.table_warning",
            value,
        });
    }
    extras
}

/// How each pane's text was produced (plain file vs extracted / converted).
pub fn source_extras(docs: &[&TextDoc], opts: &DiffOptions) -> Vec<DiagnosticRow> {
    use crate::core::html_report::ReadAs;
    use crate::i18n::tr;
    if !docs.iter().any(|d| d.compare_only) {
        return Vec::new();
    }
    let labels: Vec<String> = docs.iter().map(|d| ReadAs::of(d, opts).label()).collect();
    let mut extras = vec![DiagnosticRow {
        label: "diagnostics.read_as",
        value: labels.join(" / "),
    }];
    if docs
        .iter()
        .any(|d| matches!(ReadAs::of(d, opts), ReadAs::Elf))
    {
        extras.push(DiagnosticRow {
            label: "diagnostics.note",
            value: tr("diagnostics.note_elf_compare").to_string(),
        });
    }
    if docs.iter().any(|d| {
        matches!(ReadAs::of(d, opts), ReadAs::Converted(_))
            || (d.compare_only && ReadAs::of(d, opts).extracted())
    }) {
        extras.push(DiagnosticRow {
            label: "diagnostics.note",
            value: tr("diagnostics.note_extracted_fidelity").to_string(),
        });
    }
    extras
}

/// Structured-tree matching evidence from an existing [`super::semantic::xml_tree::TreeDiff`].
pub fn tree_extras(diff: &super::semantic::xml_tree::TreeDiff) -> Vec<DiagnosticRow> {
    use crate::i18n::{tr, trf};
    let mut extras = Vec::new();
    let c = &diff.counts;
    let partial = c.ambiguous > 0 || !diff.warnings.is_empty();
    extras.push(DiagnosticRow {
        label: "diagnostics.completeness",
        value: tr(if partial {
            "diagnostics.completeness_partial"
        } else {
            "diagnostics.completeness_full"
        })
        .to_string(),
    });
    extras.push(DiagnosticRow {
        label: "diagnostics.tree_counts",
        value: trf(
            "diagnostics.tree_counts_value",
            &[
                ("modified", c.modified.to_string()),
                ("added", c.added.to_string()),
                ("removed", c.removed.to_string()),
                ("moved", c.moved.to_string()),
                ("ambiguous", c.ambiguous.to_string()),
            ],
        ),
    });
    if diff.keyed > 0 {
        extras.push(DiagnosticRow {
            label: "diagnostics.matching_strategy",
            value: tr("diagnostics.match_by_key_rules").to_string(),
        });
        extras.push(DiagnosticRow {
            label: "diagnostics.tree_keyed",
            value: diff.keyed.to_string(),
        });
    }
    for (name, n) in &diff.identified {
        extras.push(DiagnosticRow {
            label: "diagnostics.tree_identified",
            value: trf(
                "diagnostics.tree_identified_value",
                &[("member", (*name).to_string()), ("n", n.to_string())],
            ),
        });
    }
    if c.ambiguous > 0 {
        extras.push(DiagnosticRow {
            label: "diagnostics.ambiguous_entries",
            value: c.ambiguous.to_string(),
        });
    }
    if c.moved > 0 {
        extras.push(DiagnosticRow {
            label: "diagnostics.moved_entries",
            value: c.moved.to_string(),
        });
    }
    for w in &diff.warnings {
        extras.push(DiagnosticRow {
            label: "diagnostics.tree_key_warning",
            value: trf(
                "diagnostics.tree_key_warning_value",
                &[
                    ("rule", w.rule.clone()),
                    ("duplicates", w.duplicates.to_string()),
                    ("missing", w.missing.to_string()),
                ],
            ),
        });
    }
    if !extras
        .iter()
        .any(|r| r.label == "diagnostics.matching_strategy")
    {
        extras.insert(
            1,
            DiagnosticRow {
                label: "diagnostics.matching_strategy",
                value: tr("diagnostics.match_by_position").to_string(),
            },
        );
    }
    extras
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
    fn source_extras_disclose_extracted_read_mode() {
        let mut a = TextDoc::from_text(Some(PathBuf::from("a.docx")), "plain\n");
        let b = TextDoc::from_text(None, "plain\n");
        a.compare_only = true;
        a.read_only = true;
        let extras = source_extras(&[&a, &b], &DiffOptions::default());
        assert!(
            extras.iter().any(|r| r.label == "diagnostics.read_as"),
            "{extras:?}"
        );
        assert!(
            extras
                .iter()
                .any(|r| r.value.contains("comparison only") || r.label == "diagnostics.note"),
            "{extras:?}"
        );
    }

    #[test]
    fn tree_extras_report_counts_and_key_warnings() {
        use crate::core::semantic::xml_tree::{Counts, KeyWarning, TreeDiff};
        let mut diff = TreeDiff {
            docs: Default::default(),
            rows: Vec::new(),
            top: Vec::new(),
            targets: Vec::new(),
            counts: Counts {
                added: 1,
                removed: 2,
                modified: 3,
                moved: 1,
                ambiguous: 2,
            },
            warnings: vec![KeyWarning {
                rule: "item@id".into(),
                duplicates: 1,
                missing: 2,
            }],
            keyed: 4,
            identified: Default::default(),
            serial: 0,
        };
        // XmlDoc default may not exist — construct via compare if needed.
        let stop = std::sync::atomic::AtomicBool::new(false);
        if let Ok(real) = TreeDiff::compare("<a/>", "<a/>", &Default::default(), &stop) {
            diff.docs = real.docs;
        }
        let extras = tree_extras(&diff);
        let labels: Vec<_> = extras.iter().map(|r| r.label).collect();
        assert!(labels.contains(&"diagnostics.completeness"), "{extras:?}");
        assert!(labels.contains(&"diagnostics.tree_counts"), "{extras:?}");
        assert!(labels.contains(&"diagnostics.tree_keyed"), "{extras:?}");
        assert!(
            labels.contains(&"diagnostics.matching_strategy"),
            "{extras:?}"
        );
        assert!(
            labels.contains(&"diagnostics.tree_key_warning"),
            "{extras:?}"
        );
        let completeness = extras
            .iter()
            .find(|r| r.label == "diagnostics.completeness")
            .unwrap();
        assert_eq!(
            completeness.value,
            crate::i18n::tr("diagnostics.completeness_partial")
        );
    }

    #[test]
    fn table_extras_report_keys_counts_and_warnings() {
        use crate::core::table_match::{Counts, KeyColumn, TableDiff, TableMatch, Warning};
        let matching = TableMatch {
            keys: vec![KeyColumn::Name("id".into())],
            ..Default::default()
        };
        let diff = TableDiff {
            counts: Counts {
                identical: 1,
                modified: 2,
                added: 0,
                removed: 1,
                moved: 1,
                ambiguous: 3,
            },
            warnings: vec![Warning::DuplicateKeys {
                side: 0,
                records: 2,
            }],
            ..Default::default()
        };
        let extras = table_extras(&diff, &matching);
        let by_label: std::collections::HashMap<_, _> =
            extras.iter().map(|r| (r.label, r.value.as_str())).collect();
        assert!(by_label["diagnostics.matching_strategy"].contains("id"));
        assert_eq!(by_label["diagnostics.ambiguous_entries"], "3");
        assert_eq!(by_label["diagnostics.moved_entries"], "1");
        assert!(by_label["diagnostics.table_warning"].contains("2"));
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
