//! Policy files: what a comparison, its review and a merge have to meet, for a check that runs
//! again and again, by hand or on a CI machine. A policy says all that decides its outcome: the
//! compare rules are its own, and nothing of the user's settings is read. It names no command,
//! and checking one changes no file.
use super::{
    analysis,
    baseline::{self, BaselineSpec, Capture, ReleaseSummary},
    decimal::Decimal,
    diff::DiffOptions,
    filter,
    merge_validation::MergeValidationReport,
    rules::RuleSet,
    semantic,
};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize};

pub mod check;
pub mod paths;
pub mod report;
#[cfg(test)]
mod tests;

/// The version of the policy format; a newer one is refused.
pub const VERSION: u32 = 1;
const MAX_CHECKS: usize = 200;
const MAX_LIST: usize = 1000;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub version: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub compare: Compare,
    pub checks: Vec<Check>,
    #[serde(default)]
    pub report: Redaction,
}

/// How the two sides are compared.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Compare {
    /// The files that are compared, as in the filter box. Named filters are the user's own, so
    /// a policy cannot ask for one.
    pub filter: String,
    /// An `.oxrules` file. A relative path starts at the folder of the policy.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rules: Option<PathBuf>,
}

impl Default for Compare {
    fn default() -> Self {
        Compare {
            filter: "*.*".into(),
            rules: None,
        }
    }
}

/// What a report leaves out. Paths of the machine it was made on are never in one.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Redaction {
    /// Files whose names are not told: each is given a number instead.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hide_paths: Vec<String>,
    /// Leaves out what the files hold: the values that a finding is about.
    pub hide_values: bool,
}

/// What it means when a check is not met.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    #[default]
    Fail,
    Warn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// No conflict of a merge is open, and no file of the right side has conflict markers.
    NoConflicts,
    /// Nothing was paired where another pairing is as likely.
    NoAmbiguousMatches,
    /// Every file in scope was read, and every structured one that changed was understood.
    Complete,
    /// Every changed file was accepted in a folder review, as it is now.
    Reviewed,
    /// No file is gone from the right side, by deleting, moving or renaming it.
    NoDeletions,
    MaxChangedFiles,
    /// Numbers in structured files keep to their limits.
    FieldLimits,
    /// Tables are the same but for what a table profile allows.
    TableLimits,
    /// Structured files of the right side meet a JSON Schema.
    Schema,
    /// The verification of a merge found nothing.
    MergeVerified,
}

impl Kind {
    #[cfg(test)]
    pub const ALL: [Kind; 10] = [
        Kind::NoConflicts,
        Kind::NoAmbiguousMatches,
        Kind::Complete,
        Kind::Reviewed,
        Kind::NoDeletions,
        Kind::MaxChangedFiles,
        Kind::FieldLimits,
        Kind::TableLimits,
        Kind::Schema,
        Kind::MergeVerified,
    ];
    /// As a policy file has it.
    pub fn name(self) -> &'static str {
        match self {
            Kind::NoConflicts => "no_conflicts",
            Kind::NoAmbiguousMatches => "no_ambiguous_matches",
            Kind::Complete => "complete",
            Kind::Reviewed => "reviewed",
            Kind::NoDeletions => "no_deletions",
            Kind::MaxChangedFiles => "max_changed_files",
            Kind::FieldLimits => "field_limits",
            Kind::TableLimits => "table_limits",
            Kind::Schema => "schema",
            Kind::MergeVerified => "merge_verified",
        }
    }
    /// The text for people, in the language files.
    pub fn key(self) -> &'static str {
        match self {
            Kind::NoConflicts => "policy.no_conflicts",
            Kind::NoAmbiguousMatches => "policy.no_ambiguous_matches",
            Kind::Complete => "policy.complete",
            Kind::Reviewed => "policy.reviewed",
            Kind::NoDeletions => "policy.no_deletions",
            Kind::MaxChangedFiles => "policy.max_changed_files",
            Kind::FieldLimits => "policy.field_limits",
            Kind::TableLimits => "policy.table_limits",
            Kind::Schema => "policy.schema",
            Kind::MergeVerified => "policy.merge_verified",
        }
    }
}

/// One check. Only the fields of its kind may be given.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub check: Kind,
    /// What reports call it, in place of the text for its kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub level: Level,
    /// The files it is about; every file when there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub except: Vec<String>,
    /// A path of `paths` that no file has is no reason not to pass.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    /// `reviewed`: every single change of a text file has to be accepted, not only the file.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub each_change: bool,
    /// `max_changed_files`: how many.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<usize>,
    /// `field_limits`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<Field>,
    /// `table_limits`: a table profile. A relative path starts at the folder of the policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<PathBuf>,
    /// `schema`: a JSON Schema. A relative path starts at the folder of the policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<PathBuf>,
}

/// The limits of the numbers at `path` in a structured file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    /// JSONPath (`$…`), or XPath (`/…`) for XML, as in a semantic profile.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<serde_json::Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<serde_json::Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_change: Option<serde_json::Number>,
    /// Of the number on the left side, without its sign.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_change_percent: Option<serde_json::Number>,
}

/// The limits of a [`Field`] as numbers.
#[derive(Default)]
pub(super) struct Limits {
    pub min: Option<Decimal>,
    pub max: Option<Decimal>,
    pub change: Option<Decimal>,
    pub percent: Option<Decimal>,
}

impl Field {
    pub(super) fn limits(&self) -> Result<Limits> {
        let read = |name: &str, number: &Option<serde_json::Number>, signed: bool| {
            let Some(number) = number else {
                return Ok(None);
            };
            Decimal::parse(&number.to_string())
                .filter(|d| signed || !d.is_negative())
                .map(Some)
                .with_context(|| {
                    let from = if signed { "" } else { " from 0" };
                    format!("field {:?}: \"{name}\" has to be a number{from}", self.path)
                })
        };
        let limits = Limits {
            min: read("min", &self.min, true)?,
            max: read("max", &self.max, true)?,
            change: read("max_change", &self.max_change, false)?,
            percent: read("max_change_percent", &self.max_change_percent, false)?,
        };
        ensure!(
            [&limits.min, &limits.max, &limits.change, &limits.percent]
                .iter()
                .any(|limit| limit.is_some()),
            "field {:?} has no limit",
            self.path
        );
        if let (Some(min), Some(max)) = (&limits.min, &limits.max) {
            ensure!(
                min.compare(max).is_le(),
                "field {:?}: \"min\" is above \"max\"",
                self.path
            );
        }
        Ok(limits)
    }

    /// The rules that find the places of the field in a file of `format`.
    pub(super) fn places(&self, format: semantic::Format) -> Result<semantic::profile::Rules> {
        use semantic::profile::{Profile, Rules, ToleranceRule};
        let profile = Profile {
            tolerances: vec![ToleranceRule {
                path: self.path.clone(),
                absolute: Some(0.into()),
                relative: None,
            }],
            ..Profile::default()
        };
        Rules::new(&profile, format)
    }
}

impl Check {
    fn validate(&self) -> Result<()> {
        use Kind::*;
        let kind = self.check;
        let not_for = |given: bool, field: &str, kinds: &[Kind]| {
            ensure!(
                !given || kinds.contains(&kind),
                "{field:?} is not for this check"
            );
            Ok(())
        };
        let whole = kind == MergeVerified;
        ensure!(
            !(whole && !(self.paths.is_empty() && self.except.is_empty())),
            "\"paths\" and \"except\" are not for this check"
        );
        ensure!(
            !self.optional || !self.paths.is_empty(),
            "\"optional\" needs \"paths\""
        );
        not_for(self.each_change, "each_change", &[Reviewed])?;
        not_for(self.max.is_some(), "max", &[MaxChangedFiles])?;
        not_for(!self.fields.is_empty(), "fields", &[FieldLimits])?;
        not_for(self.profile.is_some(), "profile", &[TableLimits])?;
        not_for(self.schema.is_some(), "schema", &[Schema])?;
        let missing = match kind {
            MaxChangedFiles => self.max.is_none().then_some("max"),
            FieldLimits => self.fields.is_empty().then_some("fields"),
            TableLimits => self.profile.is_none().then_some("profile"),
            Schema => self.schema.is_none().then_some("schema"),
            _ => None,
        };
        if let Some(field) = missing {
            bail!("it needs {field:?}");
        }
        ensure!(
            !matches!(kind, FieldLimits | TableLimits | Schema) || !self.paths.is_empty(),
            "it needs \"paths\""
        );
        ensure!(
            self.name.as_ref().is_none_or(|n| !n.trim().is_empty()),
            "\"name\" is empty"
        );
        paths::Scope::new(&self.paths, &self.except)?;
        for field in &self.fields {
            field.limits()?;
            field.places(semantic::Format::Json)?;
            field.places(semantic::Format::Xml)?;
        }
        Ok(())
    }

    /// What reports call it.
    pub fn title(&self) -> String {
        match &self.name {
            Some(name) => name.clone(),
            None => crate::i18n::tr_en(self.check.key()).to_owned(),
        }
    }
}

/// A policy as read from its file, with all that it names.
pub struct Loaded {
    pub policy: Policy,
    /// The compare options that its rules file gives, and nothing else.
    pub options: DiffOptions,
    /// The SHA-256 of each file that decides the outcome: the policy, then the others by the
    /// name the policy has for them.
    pub files: Vec<(String, String)>,
    /// Where those files are, for a report not to be written over one.
    pub inputs: Vec<PathBuf>,
}

impl Policy {
    pub fn parse(text: &str) -> Result<Policy> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        // The version first: a newer policy has fields that this build does not know.
        let value: serde_json::Value = serde_json::from_str(text)?;
        let version = value
            .get("version")
            .and_then(serde_json::Value::as_u64)
            .context("\"version\" is missing")?;
        ensure!(version >= 1, "\"version\" has to be {VERSION}");
        ensure!(
            version <= u64::from(VERSION),
            "version {version} is newer than this OxideMerge reads ({VERSION})"
        );
        let mut policy: Policy = serde_json::from_str(text)?;
        ensure!(!policy.checks.is_empty(), "it has no checks");
        ensure!(
            policy.checks.len() <= MAX_CHECKS,
            "it has more than {MAX_CHECKS} checks"
        );
        ensure!(
            policy.name.len() <= 1024 && policy.description.len() <= 16_384,
            "its name or description is too long"
        );
        let filter = &mut policy.compare.filter;
        if filter.trim().is_empty() {
            *filter = Compare::default().filter;
        }
        ensure!(
            !filter.starts_with(filter::FLT_PREFIX),
            "\"filter\": a named filter is one of your settings; write its patterns here"
        );
        for (i, check) in policy.checks.iter().enumerate() {
            let lists = [check.paths.len(), check.except.len(), check.fields.len()];
            let name = check.check.name();
            ensure!(
                lists.iter().all(|&n| n <= MAX_LIST),
                "check {} ({name}): a list has more than {MAX_LIST} entries",
                i + 1
            );
            check
                .validate()
                .with_context(|| format!("check {} ({name})", i + 1))?;
        }
        ensure!(
            policy.report.hide_paths.len() <= MAX_LIST,
            "\"hide_paths\" has more than {MAX_LIST} entries"
        );
        paths::Scope::new(&policy.report.hide_paths, &[]).context("\"hide_paths\"")?;
        Ok(policy)
    }

    pub fn load(path: &Path) -> Result<Loaded> {
        Self::load_from(path).with_context(|| format!("Policy {}", path.display()))
    }

    fn load_from(path: &Path) -> Result<Loaded> {
        let bytes = analysis::read(path)?;
        let mut policy = Self::parse(std::str::from_utf8(&bytes)?)?;
        let mut files = vec![("policy".to_owned(), analysis::digest(&bytes))];
        let mut inputs = vec![path.to_path_buf()];
        let dir = path.parent().unwrap_or(Path::new(""));
        type Files = Vec<(String, String)>;
        let take = |file: &mut PathBuf, files: &mut Files, inputs: &mut Vec<PathBuf>| {
            let name = file.to_string_lossy().replace('\\', "/");
            *file = dir.join(&*file);
            let bytes = analysis::read(file).with_context(|| name.clone())?;
            let entry = (name, analysis::digest(&bytes));
            if !files.contains(&entry) {
                files.push(entry);
                inputs.push(file.clone());
            }
            anyhow::Ok(())
        };
        let mut options = DiffOptions::default();
        if let Some(file) = &mut policy.compare.rules {
            take(file, &mut files, &mut inputs)?;
            let set = RuleSet::load(file).with_context(|| {
                format!("{}: not a rules file that can be read", file.display())
            })?;
            options = super::rules::options_with(&options, Some(&set));
            // A comparison goes on without a pattern that is wrong; a check would then not be
            // the one that was written.
            check_patterns(&options).with_context(|| file.display().to_string())?;
        }
        // This one is found from the rules file already. The report calls it as a file named in
        // the policy itself would be, and never by a place on this machine.
        let schema = options.semantic.as_ref().and_then(|p| p.schema.as_ref());
        if let Some(schema) = schema.map(|rule| &rule.file) {
            let below = schema.strip_prefix(dir).ok().filter(|p| p.is_relative());
            let name = below
                .or(schema.file_name().map(Path::new))
                .unwrap_or(schema);
            let name = name.to_string_lossy().replace('\\', "/");
            let bytes = analysis::read(schema).with_context(|| name.clone())?;
            files.push((name, analysis::digest(&bytes)));
            inputs.push(schema.clone());
        }
        let mut named = |file: &mut PathBuf| take(file, &mut files, &mut inputs);
        for check in &mut policy.checks {
            for file in [&mut check.profile, &mut check.schema]
                .into_iter()
                .flatten()
            {
                named(file)?;
            }
            if let Some(profile) = &check.profile {
                super::table_report::TableProfile::load(profile)?;
            }
            if let Some(schema) = &check.schema {
                semantic::schema::Schema::load(schema)
                    .with_context(|| schema.display().to_string())?;
            }
        }
        Ok(Loaded {
            policy,
            options,
            files,
            inputs,
        })
    }
}

/// What a policy was checked on, and what came of it.
pub struct Checked {
    pub left: Capture,
    pub right: Capture,
    pub summary: ReleaseSummary,
    pub report: report::Report,
}

impl Checked {
    /// The files or folders that were read.
    pub fn sides(&self) -> impl Iterator<Item = &Path> {
        [&self.left, &self.right]
            .into_iter()
            .map(|c| c.metadata.spec.path())
    }

    /// The file on both sides that `finding` is about.
    pub fn change_of(&self, finding: &report::Finding) -> Option<&baseline::ReleaseChange> {
        let path = &finding.path;
        let mut changes = self.summary.changes.iter();
        changes.find(|c| c.path == *path || c.old_path.as_ref() == Some(path))
    }
}

/// Checks the policy on two sides, each read afresh as the policy has it.
pub fn run(
    loaded: &Loaded,
    specs: [&BaselineSpec; 2],
    review: Option<&check::Review>,
    merge: Option<&MergeValidationReport>,
    cancel: &AtomicBool,
    progress: &AtomicUsize,
) -> Result<Checked> {
    let sides = match specs {
        // Two files are compared under the name of the right one.
        [BaselineSpec::Folder { path: left }, BaselineSpec::Folder { path: right }]
            if left.is_file() && right.is_file() =>
        {
            let name = right.file_name().context("The right file has no name")?;
            let name = name.to_string_lossy();
            [left, right].map(|path| baseline::capture_file(path, &name, &loaded.options))
        }
        specs => specs.map(|spec| {
            let filter = &loaded.policy.compare.filter;
            baseline::capture(spec, &loaded.options, filter, cancel, progress)
        }),
    };
    let [left, right] = sides;
    evaluate(loaded, [left?, right?], review, merge, cancel)
}

/// Checks the policy on two sides that were read before, with the options of the policy.
pub fn evaluate(
    loaded: &Loaded,
    [left, right]: [Capture; 2],
    review: Option<&check::Review>,
    merge: Option<&MergeValidationReport>,
    cancel: &AtomicBool,
) -> Result<Checked> {
    let summary = baseline::compare_with(&left, &right, &[], &Default::default(), cancel)?;
    let evidence = check::Evidence {
        left: &left,
        right: &right,
        summary: &summary,
        review,
        merge,
    };
    let checks = check::all(loaded, &evidence, cancel)?;
    let report = report::Report::new(loaded, &evidence, checks);
    Ok(Checked {
        left,
        right,
        summary,
        report,
    })
}

/// Refuses options with a pattern that is not a regular expression.
fn check_patterns(options: &DiffOptions) -> Result<()> {
    let lines = options.line_filters.iter();
    let find = options.substitutions.iter().map(|(find, _)| find);
    let blocks = options.block_filters.iter().flat_map(|(a, b)| [a, b]);
    for pattern in lines.chain(find).chain(blocks) {
        regex::Regex::new(pattern).with_context(|| format!("pattern {pattern:?}"))?;
    }
    Ok(())
}
