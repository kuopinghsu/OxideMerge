//! Named compare-option presets for common comparison kinds.

use crate::core::diff::{DiffOptions, WhitespaceMode};

/// Built-in compare profiles for the toolbar chip menu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ComparePreset {
    SourceCode,
    Config,
    Measurement,
    Release,
    Backup,
}

impl ComparePreset {
    pub const ALL: [ComparePreset; 5] = [
        ComparePreset::SourceCode,
        ComparePreset::Config,
        ComparePreset::Measurement,
        ComparePreset::Release,
        ComparePreset::Backup,
    ];

    pub fn label_key(self) -> &'static str {
        match self {
            ComparePreset::SourceCode => "compare.preset_source_code",
            ComparePreset::Config => "compare.preset_config",
            ComparePreset::Measurement => "compare.preset_measurement",
            ComparePreset::Release => "compare.preset_release",
            ComparePreset::Backup => "compare.preset_backup",
        }
    }

    pub fn tip_key(self) -> &'static str {
        match self {
            ComparePreset::SourceCode => "compare.preset_source_code_tip",
            ComparePreset::Config => "compare.preset_config_tip",
            ComparePreset::Measurement => "compare.preset_measurement_tip",
            ComparePreset::Release => "compare.preset_release_tip",
            ComparePreset::Backup => "compare.preset_backup_tip",
        }
    }

    /// Optional rules-file hint for the preset tip (not applied automatically).
    pub fn default_rules_note(self) -> Option<&'static str> {
        match self {
            ComparePreset::SourceCode => None,
            ComparePreset::Config => Some("compare.preset_rules_config"),
            ComparePreset::Measurement => Some("compare.preset_rules_measurement"),
            ComparePreset::Release => Some("compare.preset_rules_release"),
            ComparePreset::Backup => None,
        }
    }

    pub fn diff_options(self) -> DiffOptions {
        let def = DiffOptions::default();
        match self {
            ComparePreset::SourceCode => def,
            ComparePreset::Config => DiffOptions {
                ignore_blank_lines: true,
                ignore_eol: true,
                prettify: true,
                ..def
            },
            ComparePreset::Measurement => DiffOptions {
                numeric_tolerance_enabled: true,
                numeric_tolerance: 0.001,
                ..def
            },
            ComparePreset::Release => DiffOptions {
                detect_moved: true,
                ..def
            },
            ComparePreset::Backup => DiffOptions {
                ignore_eol: true,
                ..def
            },
        }
    }

    /// Sets chip-menu fields to this preset and clears other profile fields to factory defaults.
    pub fn apply(self, opts: &mut DiffOptions) {
        let preset = self.diff_options();
        *opts = DiffOptions {
            unpackers: opts.unpackers.clone(),
            extract_documents: opts.extract_documents,
            line_filters_enabled: opts.line_filters_enabled,
            line_filters: opts.line_filters.clone(),
            substitutions_enabled: opts.substitutions_enabled,
            substitutions: opts.substitutions.clone(),
            block_filters_enabled: opts.block_filters_enabled,
            block_filters: opts.block_filters.clone(),
            algorithm: opts.algorithm,
            inline: opts.inline,
            ..preset
        };
    }

    /// Whether `opts` matches this preset on every chip profile field.
    pub fn matches(self, opts: &DiffOptions) -> bool {
        Self::active(opts) == Some(self)
    }

    /// The preset selected in the chip menu, if any profile matches a built-in preset.
    pub fn active(opts: &DiffOptions) -> Option<ComparePreset> {
        // Measurement and Config change fields away from factory defaults; check them first.
        for preset in [
            ComparePreset::Measurement,
            ComparePreset::Config,
            ComparePreset::SourceCode,
            ComparePreset::Release,
            ComparePreset::Backup,
        ] {
            let mut expected = DiffOptions::default();
            preset.apply(&mut expected);
            if profile_slice(opts) == profile_slice(&expected) {
                return Some(preset);
            }
        }
        None
    }
}

/// Fields the chip menu and presets share (runtime unpackers and rule arrays are excluded).
pub fn profile_slice(opts: &DiffOptions) -> ProfileSlice {
    ProfileSlice {
        whitespace: opts.whitespace,
        ignore_blank_lines: opts.ignore_blank_lines,
        ignore_case: opts.ignore_case,
        ignore_eol: opts.ignore_eol,
        ignore_numbers: opts.ignore_numbers,
        ignore_comments: opts.ignore_comments,
        prettify: opts.prettify,
        ignore_codepage: opts.ignore_codepage,
        detect_moved: opts.detect_moved,
        numeric_tolerance_enabled: opts.numeric_tolerance_enabled,
        numeric_tolerance: opts.numeric_tolerance,
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct ProfileSlice {
    pub whitespace: WhitespaceMode,
    pub ignore_blank_lines: bool,
    pub ignore_case: bool,
    pub ignore_eol: bool,
    pub ignore_numbers: bool,
    pub ignore_comments: bool,
    pub prettify: bool,
    pub ignore_codepage: bool,
    pub detect_moved: bool,
    pub numeric_tolerance_enabled: bool,
    pub numeric_tolerance: f64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::diff::DiffOptions;

    #[test]
    fn presets_map_to_expected_options() {
        let cfg = ComparePreset::Config.diff_options();
        assert!(cfg.ignore_blank_lines && cfg.ignore_eol && cfg.prettify);
        let meas = ComparePreset::Measurement.diff_options();
        assert!(meas.numeric_tolerance_enabled);
        assert!((meas.numeric_tolerance - 0.001).abs() < f64::EPSILON);
        assert!(ComparePreset::Release.diff_options().detect_moved);
        assert!(ComparePreset::Backup.diff_options().ignore_eol);
        assert_eq!(
            profile_slice(&ComparePreset::SourceCode.diff_options()),
            profile_slice(&DiffOptions::default())
        );
    }

    #[test]
    fn preset_matching_and_apply() {
        assert!(ComparePreset::Config.matches(&ComparePreset::Config.diff_options()));
        assert!(!ComparePreset::Config.matches(&ComparePreset::Measurement.diff_options()));
        let mut opts = DiffOptions {
            ignore_case: true,
            ..DiffOptions::default()
        };
        ComparePreset::Config.apply(&mut opts);
        assert!(ComparePreset::Config.matches(&opts));
        assert!(!opts.ignore_case);
        assert_eq!(
            ComparePreset::active(&DiffOptions::default()),
            Some(ComparePreset::SourceCode)
        );
        let ws = DiffOptions {
            whitespace: WhitespaceMode::IgnoreAll,
            ..DiffOptions::default()
        };
        assert!(ComparePreset::active(&ws).is_none());
    }
}
