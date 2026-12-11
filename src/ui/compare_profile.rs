//! Short label of the active compare options, for the toolbar chip.

use crate::core::compare_presets::ComparePreset;
use crate::core::diff::{DiffAlgorithm, DiffOptions, InlineMode, WhitespaceMode};
use crate::i18n::{tr, trf};
use crate::ui::widgets;
use egui::Ui;

/// All chip strings for one frame, built from a single [`parts`] pass.
pub struct ChipCopy {
    pub summary: String,
    pub tip: String,
    pub a11y: String,
    /// Dim the summary (factory defaults).
    pub quiet: bool,
}

/// Chip label, tooltip, and a11y name for `opts`, naming the active compare-rules file when one
/// is selected.
///
/// The rules name stays visible in the summary even when other option deltas would otherwise
/// collapse to `Custom (N)`.
pub fn chip_copy_with_rules(
    opts: &DiffOptions,
    frozen: bool,
    rules: Option<&str>,
) -> ChipCopy {
    let opt_parts = parts(opts);
    let rules_label = rules
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(|name| trf("compare.profile_rules", &[("name", name.to_string())]));
    let quiet = opt_parts.is_empty() && rules_label.is_none();
    let summary = match (&rules_label, opt_parts.len()) {
        (None, _) => summary_from(&opt_parts),
        (Some(rules), 0) => rules.clone(),
        (Some(rules), 1) => format!("{rules} · {}", opt_parts[0]),
        (Some(rules), n) => {
            format!(
                "{rules} · {}",
                trf("compare.profile_custom", &[("n", n.to_string())])
            )
        }
    };
    let mut tip_parts = opt_parts.clone();
    if let Some(rules) = &rules_label {
        tip_parts.insert(0, rules.clone());
    }
    ChipCopy {
        summary,
        tip: tip_from(&tip_parts, frozen),
        a11y: a11y_from(&tip_parts, frozen),
        quiet,
    }
}

/// Short chip label: "Defaults", one change by name, or "Custom (N)".
#[cfg(test)]
pub fn summary(opts: &DiffOptions) -> String {
    summary_from(&parts(opts))
}

fn summary_from(parts: &[String]) -> String {
    match parts.len() {
        0 => tr("compare.profile_default").to_string(),
        1 => parts[0].clone(),
        // "Custom (N)" — not "N changes", which reads as file diffs in this toolbar.
        n => trf("compare.profile_custom", &[("n", n.to_string())]),
    }
}

/// Copy only the fields the pulldown edits, so filters / substitutions / blocks stay intact.
pub fn apply_menu_fields(dst: &mut DiffOptions, src: &DiffOptions) {
    dst.whitespace = src.whitespace;
    dst.ignore_blank_lines = src.ignore_blank_lines;
    dst.ignore_case = src.ignore_case;
    dst.ignore_eol = src.ignore_eol;
    dst.ignore_numbers = src.ignore_numbers;
    dst.ignore_comments = src.ignore_comments;
    dst.prettify = src.prettify;
    dst.ignore_codepage = src.ignore_codepage;
    dst.detect_moved = src.detect_moved;
}

/// Chip menu fields, including numeric tolerance used by presets.
pub fn apply_profile_fields(dst: &mut DiffOptions, src: &DiffOptions) {
    apply_menu_fields(dst, src);
    dst.numeric_tolerance_enabled = src.numeric_tolerance_enabled;
    dst.numeric_tolerance = src.numeric_tolerance;
}

/// Restore pulldown fields to factory defaults without touching filters / extras.
pub fn reset_menu_fields(opts: &mut DiffOptions) {
    apply_profile_fields(opts, &DiffOptions::default());
}

/// True when the chip would show the quiet "Defaults" label (no deltas from factory defaults).
/// Runtime-only fields such as unpackers are ignored.
#[cfg(test)]
pub fn is_default(opts: &DiffOptions) -> bool {
    parts(opts).is_empty()
}

/// Result of the compare-options pulldown.
#[derive(Clone, Copy, Default)]
pub struct MenuOutcome {
    pub changed: bool,
    pub open_full: bool,
}

fn toggle_row(ui: &mut Ui, on: &mut bool, label: &str, tip: &str) -> bool {
    let r = widgets::pick_switch(ui, *on, None, label);
    let r = if tip.is_empty() {
        r
    } else {
        r.on_hover_text(tip)
    };
    if r.clicked() {
        *on = !*on;
        true
    } else {
        false
    }
}

/// Pulldown of the common compare toggles. `More…` asks for the full Options dialog.
pub fn menu(ui: &mut Ui, opts: &mut DiffOptions) -> MenuOutcome {
    let mut out = MenuOutcome::default();
    let extras = extra_parts(opts);
    let more_label = if extras.is_empty() {
        tr("view.more_compare").to_string()
    } else {
        trf("compare.menu_more_n", &[("n", extras.len().to_string())])
    };
    let labels = [
        tr("opt.ws_compare"),
        tr("opt.ws_change"),
        tr("opt.ws_all"),
        tr("opt.ignore_blank"),
        tr("opt.ignore_case"),
        tr("opt.ignore_numbers"),
        tr("compare.profile_comments"),
        tr("compare.menu_ignore_eol"),
        tr("compare.menu_ignore_codepage"),
        tr("compare.profile_prettify"),
        tr("opt.detect_moved"),
        tr("compare.menu_reset"),
        more_label.as_str(),
    ];
    let width = widgets::pick_width(ui, labels, 220.0, 360.0);
    let can_reset =
        !menu_parts(opts).is_empty() || ComparePreset::active(opts) != Some(ComparePreset::SourceCode);
    widgets::pick_list(ui, width, |ui| {
        widgets::submenu(ui, tr("compare.menu_presets"), |ui| {
            for preset in ComparePreset::ALL {
                let on = preset.matches(opts);
                let tip = tr(preset.tip_key()).to_string();
                let tip = if let Some(rules) = preset.default_rules_note() {
                    format!("{tip}\n{}", tr(rules))
                } else {
                    tip
                };
                if widgets::pick_radio(ui, on, tr(preset.label_key()))
                    .on_hover_text(tip)
                    .clicked()
                    && !on
                {
                    preset.apply(opts);
                    out.changed = true;
                }
            }
        });
        widgets::pick_sep(ui);
        widgets::pick_caption(ui, tr("opt.whitespace"));
        for (mode, key) in [
            (WhitespaceMode::Compare, "opt.ws_compare"),
            (WhitespaceMode::IgnoreChange, "opt.ws_change"),
            (WhitespaceMode::IgnoreAll, "opt.ws_all"),
        ] {
            let on = opts.whitespace == mode;
            if widgets::pick_radio(ui, on, tr(key)).clicked() && !on {
                opts.whitespace = mode;
                out.changed = true;
            }
        }
        widgets::pick_sep(ui);
        widgets::pick_caption(ui, tr("compare.menu_ignore"));
        out.changed |= toggle_row(ui, &mut opts.ignore_blank_lines, tr("opt.ignore_blank"), "");
        out.changed |= toggle_row(ui, &mut opts.ignore_case, tr("opt.ignore_case"), "");
        out.changed |= toggle_row(ui, &mut opts.ignore_numbers, tr("opt.ignore_numbers"), "");
        out.changed |= toggle_row(
            ui,
            &mut opts.ignore_comments,
            tr("compare.profile_comments"),
            tr("opt.ignore_comments"),
        );
        out.changed |= toggle_row(
            ui,
            &mut opts.ignore_eol,
            tr("compare.menu_ignore_eol"),
            tr("opt.ignore_eol"),
        );
        out.changed |= toggle_row(
            ui,
            &mut opts.ignore_codepage,
            tr("compare.menu_ignore_codepage"),
            tr("opt.ignore_codepage"),
        );
        widgets::pick_sep(ui);
        widgets::pick_caption(ui, tr("compare.menu_other"));
        out.changed |= toggle_row(
            ui,
            &mut opts.prettify,
            tr("compare.profile_prettify"),
            tr("opt.prettify"),
        );
        out.changed |= toggle_row(ui, &mut opts.detect_moved, tr("opt.detect_moved"), "");
        widgets::pick_sep(ui);
        ui.add_enabled_ui(can_reset, |ui| {
            if widgets::pick_action(ui, widgets::Icon::Undo, tr("compare.menu_reset"))
                .on_hover_text(tr("compare.menu_reset_tip"))
                .clicked()
            {
                reset_menu_fields(opts);
                out.changed = true;
            }
        });
        let more = widgets::pick_action(ui, widgets::Icon::Settings, &more_label);
        let more = if extras.is_empty() {
            more
        } else {
            more.on_hover_text(extras.join("\n"))
        };
        if more.clicked() {
            out.open_full = true;
            ui.close();
        }
    });
    out
}

/// Individual compare options that differ from the factory defaults, in short chip wording.
///
/// Runtime converters (`unpackers`) are omitted: they come from app settings, not the compare
/// profile the chip edits.
pub fn parts(opts: &DiffOptions) -> Vec<String> {
    let mut out = menu_parts(opts);
    out.extend(extra_parts(opts));
    out
}

/// Deltas the pulldown can edit.
fn menu_parts(opts: &DiffOptions) -> Vec<String> {
    let def = DiffOptions::default();
    let mut out = Vec::new();
    match opts.whitespace {
        WhitespaceMode::Compare => {}
        WhitespaceMode::IgnoreChange => out.push(tr("compare.profile_ws_change").to_string()),
        WhitespaceMode::IgnoreAll => out.push(tr("compare.profile_ws_all").to_string()),
    }
    if opts.ignore_case {
        out.push(tr("compare.profile_case").to_string());
    }
    if opts.ignore_blank_lines {
        out.push(tr("compare.profile_blank").to_string());
    }
    if opts.ignore_eol != def.ignore_eol {
        out.push(tr("compare.profile_eol_off").to_string());
    }
    if opts.ignore_numbers {
        out.push(tr("compare.profile_numbers_on").to_string());
    }
    if opts.ignore_comments {
        out.push(tr("compare.profile_comments").to_string());
    }
    if opts.ignore_codepage != def.ignore_codepage {
        out.push(tr("compare.profile_codepage_off").to_string());
    }
    if opts.detect_moved != def.detect_moved {
        out.push(tr("compare.profile_moved_off").to_string());
    }
    if opts.prettify {
        out.push(tr("compare.profile_prettify").to_string());
    }
    out
}

/// Deltas only the full Options dialog can edit (shown as a hint above More…).
fn extra_parts(opts: &DiffOptions) -> Vec<String> {
    let def = DiffOptions::default();
    let mut out = Vec::new();
    if opts.extract_documents != def.extract_documents {
        out.push(tr("compare.profile_extract_off").to_string());
    }
    if opts.algorithm != def.algorithm {
        out.push(trf(
            "compare.profile_algorithm",
            &[(
                "name",
                match opts.algorithm {
                    DiffAlgorithm::Myers => "Myers",
                    DiffAlgorithm::Patience => "Patience",
                    DiffAlgorithm::Lcs => "LCS",
                }
                .into(),
            )],
        ));
    }
    if opts.inline != def.inline {
        out.push(
            match opts.inline {
                InlineMode::Off => tr("compare.profile_inline_off"),
                InlineMode::Word => tr("compare.profile_inline_word"),
                InlineMode::Char => tr("compare.profile_inline_char"),
            }
            .to_string(),
        );
    }
    if opts.line_filters_enabled && !opts.line_filters.is_empty() {
        out.push(trf(
            "compare.profile_lines",
            &[("n", opts.line_filters.len().to_string())],
        ));
    }
    if opts.substitutions_enabled && !opts.substitutions.is_empty() {
        out.push(trf(
            "compare.profile_subs",
            &[("n", opts.substitutions.len().to_string())],
        ));
    }
    if opts.block_filters_enabled && !opts.block_filters.is_empty() {
        out.push(trf(
            "compare.profile_blocks",
            &[("n", opts.block_filters.len().to_string())],
        ));
    }
    if opts.numeric_tolerance_enabled {
        let tol = trim_float(opts.numeric_tolerance);
        out.push(trf("compare.profile_numbers", &[("tol", tol)]));
    }
    out
}

/// Tooltip for the chip: whether it can be edited, then every change from the factory defaults.
#[cfg(test)]
pub fn tip(opts: &DiffOptions, frozen: bool) -> String {
    tip_from(&parts(opts), frozen)
}

fn tip_from(parts: &[String], frozen: bool) -> String {
    if frozen {
        let mut lines = vec![tr("compare.profile_frozen_tip").to_string()];
        if !parts.is_empty() {
            lines.push(tr("compare.profile_changes").to_string());
            lines.extend(parts.iter().cloned());
        }
        lines.join("\n")
    } else if parts.is_empty() {
        tr("compare.profile_tip").to_string()
    } else {
        // Scope of the edit, then the named deltas (chevron already implies a menu).
        let mut lines = vec![
            tr("compare.profile_tip").to_string(),
            tr("compare.profile_changes").to_string(),
        ];
        lines.extend(parts.iter().cloned());
        lines.join("\n")
    }
}

/// Short display for a numeric tolerance (avoid long `format!("{}", f64)` tails).
fn trim_float(v: f64) -> String {
    let s = format!("{v:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-" {
        "0".into()
    } else {
        s.into()
    }
}

/// Accessible name for the chip.
#[cfg(test)]
pub fn a11y_name(opts: &DiffOptions, frozen: bool) -> String {
    a11y_from(&parts(opts), frozen)
}

fn a11y_from(parts: &[String], frozen: bool) -> String {
    let value = if parts.is_empty() {
        tr("compare.profile_default").to_string()
    } else {
        parts.join(", ")
    };
    let label = if frozen {
        tr("compare.profile_frozen")
    } else {
        tr("compare.profile")
    };
    format!("{label}: {value}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::diff::DiffOptions;

    #[test]
    fn factory_defaults_summarize_as_default_label() {
        let opts = DiffOptions::default();
        assert!(parts(&opts).is_empty(), "{:?}", parts(&opts));
        assert!(is_default(&opts));
        assert_eq!(summary(&opts), tr("compare.profile_default"));
        let copy = chip_copy_with_rules(&opts, false, None);
        assert!(copy.quiet);
        assert_eq!(copy.summary, tr("compare.profile_default"));
        let with_rules = chip_copy_with_rules(&opts, false, Some("Build logs"));
        assert!(!with_rules.quiet);
        assert!(
            with_rules.summary.contains("Build logs"),
            "rules name stays in summary: {}",
            with_rules.summary
        );
        let custom = DiffOptions {
            ignore_case: true,
            ignore_blank_lines: true,
            ..Default::default()
        };
        let both = chip_copy_with_rules(&custom, false, Some("Build logs"));
        assert!(
            both.summary.contains("Build logs") && both.summary.contains("Custom"),
            "rules prefix kept with Custom (N): {}",
            both.summary
        );
    }

    #[test]
    fn turning_off_default_eol_ignore_is_listed() {
        let opts = DiffOptions {
            ignore_eol: false,
            ..DiffOptions::default()
        };
        assert_eq!(
            parts(&opts),
            vec![tr("compare.profile_eol_off").to_string()]
        );
    }

    #[test]
    fn ignore_case_appears_in_the_parts_and_tip() {
        let opts = DiffOptions {
            ignore_case: true,
            ..DiffOptions::default()
        };
        assert!(parts(&opts).iter().any(|p| p == tr("compare.profile_case")));
        assert!(tip(&opts, false).contains(tr("compare.profile_case")));
        assert_eq!(summary(&opts), tr("compare.profile_case"));
    }

    #[test]
    fn whitespace_modes_keep_their_meaning_in_the_tip() {
        let mut opts = DiffOptions {
            whitespace: WhitespaceMode::IgnoreAll,
            ..DiffOptions::default()
        };
        assert_eq!(parts(&opts), vec![tr("compare.profile_ws_all").to_string()]);
        opts.whitespace = WhitespaceMode::IgnoreChange;
        assert_eq!(
            parts(&opts),
            vec![tr("compare.profile_ws_change").to_string()]
        );
    }

    #[test]
    fn many_parts_use_a_short_count() {
        let opts = DiffOptions {
            ignore_case: true,
            ignore_blank_lines: true,
            ignore_numbers: true,
            prettify: true,
            ..DiffOptions::default()
        };
        assert_eq!(
            summary(&opts),
            trf("compare.profile_custom", &[("n", "4".into())])
        );
        assert!(tip(&opts, false).contains(tr("compare.profile_prettify")));
        assert!(a11y_name(&opts, false).contains(tr("compare.profile_numbers_on")));
    }

    #[test]
    fn apply_menu_fields_preserves_filters() {
        let mut dst = DiffOptions {
            line_filters: vec!["foo".into()],
            line_filters_enabled: true,
            ..DiffOptions::default()
        };
        let src = DiffOptions {
            ignore_case: true,
            line_filters: vec!["should-not-copy".into()],
            ..DiffOptions::default()
        };
        apply_menu_fields(&mut dst, &src);
        assert!(dst.ignore_case);
        assert_eq!(dst.line_filters, vec!["foo".to_string()]);
    }

    #[test]
    fn reset_menu_fields_clears_menu_deltas_only() {
        let mut opts = DiffOptions {
            ignore_case: true,
            prettify: true,
            line_filters: vec!["keep".into()],
            line_filters_enabled: true,
            ..DiffOptions::default()
        };
        reset_menu_fields(&mut opts);
        assert!(!opts.ignore_case && !opts.prettify);
        assert_eq!(opts.line_filters, vec!["keep".to_string()]);
        assert!(menu_parts(&opts).is_empty());
    }

    #[test]
    fn a_single_change_shows_that_option_by_name() {
        let opts = DiffOptions {
            ignore_case: true,
            ..DiffOptions::default()
        };
        assert_eq!(summary(&opts), tr("compare.profile_case"));
        assert!(!is_default(&opts));
        assert!(!chip_copy_with_rules(&opts, false, None).quiet);
    }

    #[test]
    fn default_on_checkboxes_do_not_inflate_the_summary() {
        let opts = DiffOptions::default();
        assert!(opts.ignore_eol && opts.ignore_codepage && opts.detect_moved);
        assert_eq!(summary(&opts), tr("compare.profile_default"));
        let mut custom = opts.clone();
        custom.whitespace = WhitespaceMode::IgnoreAll;
        assert_eq!(summary(&custom), tr("compare.profile_ws_all"));
    }

    #[test]
    fn tip_does_not_repeat_the_defaults_chip_label() {
        assert_eq!(
            tip(&DiffOptions::default(), true),
            tr("compare.profile_frozen_tip")
        );
        assert_eq!(
            tip(&DiffOptions::default(), false),
            tr("compare.profile_tip")
        );
    }

    #[test]
    fn unpackers_alone_do_not_leave_defaults() {
        let opts = DiffOptions::default();
        // Even if unpackers were non-empty, the chip still shows Defaults: converters are
        // app settings, not profile deltas. Empty unpackers is the factory case.
        assert!(opts.unpackers.is_empty());
        assert!(is_default(&opts));
    }
}
