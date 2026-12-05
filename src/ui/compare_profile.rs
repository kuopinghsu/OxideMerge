//! Short label of the active compare options, for the toolbar chip.

use crate::core::diff::{DiffOptions, WhitespaceMode};
use crate::i18n::tr;

/// One-line summary of non-default compare options, or a "defaults" label.
pub fn summary(opts: &DiffOptions) -> String {
    let parts = parts(opts);
    if parts.is_empty() {
        tr("compare.profile_default").to_string()
    } else {
        parts.join(" · ")
    }
}

/// Individual active compare options for a tooltip.
pub fn parts(opts: &DiffOptions) -> Vec<String> {
    let mut out = Vec::new();
    match opts.whitespace {
        WhitespaceMode::Compare => {}
        WhitespaceMode::IgnoreChange => out.push(tr("opt.ws_change").to_string()),
        WhitespaceMode::IgnoreAll => out.push(tr("opt.ws_all").to_string()),
    }
    if opts.ignore_case {
        out.push(tr("opt.ignore_case").to_string());
    }
    if opts.ignore_blank_lines {
        out.push(tr("opt.ignore_blank").to_string());
    }
    if opts.ignore_eol {
        out.push(short(tr("opt.ignore_eol")));
    }
    if opts.ignore_numbers {
        out.push(tr("opt.ignore_numbers").to_string());
    }
    if opts.ignore_comments {
        out.push(tr("opt.ignore_comments").to_string());
    }
    if opts.prettify {
        out.push(tr("opt.prettify").to_string());
    }
    if opts.line_filters_enabled && !opts.line_filters.is_empty() {
        out.push(tr("rules.lines").to_string());
    }
    if opts.substitutions_enabled && !opts.substitutions.is_empty() {
        out.push(tr("rules.substitutions").to_string());
    }
    if opts.block_filters_enabled && !opts.block_filters.is_empty() {
        out.push(tr("rules.blocks").to_string());
    }
    if opts.numeric_tolerance_enabled {
        out.push(tr("opt.numeric_tolerance").to_string());
    }
    out
}

fn short(s: &str) -> String {
    // Drop the parenthetical explanation so the chip stays short.
    s.split('(').next().unwrap_or(s).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::diff::DiffOptions;

    #[test]
    fn defaults_summarize_as_default_label() {
        let opts = DiffOptions::default();
        // ignore_eol is on by default, so the summary is not empty.
        assert!(!summary(&opts).is_empty());
        let mut plain = DiffOptions::default();
        plain.ignore_eol = false;
        plain.detect_moved = true;
        assert_eq!(summary(&plain), tr("compare.profile_default"));
    }

    #[test]
    fn ignore_case_appears_in_the_summary() {
        let mut opts = DiffOptions::default();
        opts.ignore_eol = false;
        opts.ignore_case = true;
        assert!(summary(&opts).contains(tr("opt.ignore_case")));
    }
}
