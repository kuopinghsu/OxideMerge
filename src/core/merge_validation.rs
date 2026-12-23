//! Mechanical merge verification, separate from semantic/heuristic advice.
//! Planning is read-only. Preview bytes are supplied by the existing merge implementation.
use super::{
    analysis,
    diff::{BlockKind, DiffOptions, DiffResult},
    text::{self, TextDoc},
};
use crate::i18n::{tr, tr_en, trf, trf_en};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ValidationSeverity {
    Info,
    Warning,
    Error,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ValidationStatus {
    NotRun,
    Passed,
    Warning,
    Failed,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ValidationFinding {
    pub id: String,
    pub hunk_id: Option<String>,
    pub row: Option<usize>,
    pub severity: ValidationSeverity,
    pub mechanical: bool,
    /// What was found, in English, as reports keep it; [`Self::shown_message`] translates it.
    pub message: String,
    /// The values the message names, such as a setting or a path, for its translation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<(String, String)>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MergeAction {
    pub id: String,
    pub path: String,
    pub operation: String,
    pub origin: String,
    pub ranges: Vec<std::ops::Range<usize>>,
    pub bytes_affected: u64,
    pub expected_digest: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MergePlan {
    pub version: u32,
    pub id: String,
    pub inputs: Vec<(String, String)>,
    pub rules: DiffOptions,
    pub policy: String,
    pub rollback: String,
    pub actions: Vec<MergeAction>,
    pub findings: Vec<ValidationFinding>,
    pub expected_digest: Option<String>,
    pub preview: Option<String>,
    #[serde(default)]
    pub source_fingerprints: Vec<std::collections::BTreeMap<String, Option<String>>>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MergeValidationReport {
    pub version: u32,
    pub plan_id: String,
    pub status: ValidationStatus,
    pub findings: Vec<ValidationFinding>,
    pub output_digest: Option<String>,
    pub limitations: Vec<String>,
}
impl ValidationSeverity {
    /// The severity's name in the interface language.
    pub fn label(&self) -> &'static str {
        tr(match self {
            Self::Info => "analysis.sev_info",
            Self::Warning => "analysis.sev_warning",
            Self::Error => "analysis.sev_error",
        })
    }
}
impl MergeAction {
    /// The operation's name in the interface language; an unknown one as it is written.
    pub fn operation_label(&self) -> &str {
        match self.operation.as_str() {
            "merge" => tr("analysis.op_merge"),
            "conflict" => tr("analysis.op_conflict"),
            "copy" => tr("analysis.op_copy"),
            "create_directory" => tr("analysis.op_create_directory"),
            "delete" => tr("analysis.op_delete"),
            "prune_if_empty" => tr("analysis.op_prune_if_empty"),
            "retain" => tr("analysis.op_retain"),
            other => other,
        }
    }
}
fn finding(
    id: FindingId,
    severity: ValidationSeverity,
    mechanical: bool,
    message: &str,
) -> ValidationFinding {
    ValidationFinding {
        id: id.as_str().into(),
        hunk_id: None,
        row: None,
        severity,
        mechanical,
        message: message.into(),
        args: Vec::new(),
    }
}

/// The values of a message, kept with its finding for its translation.
fn owned_args(args: &[(&str, String)]) -> Vec<(String, String)> {
    args.iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect()
}

/// What a finding is about. A new kind must say how its message is translated, as the match
/// in [`Self::message_key`] takes every one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FindingId {
    NearbyEdits,
    SharedSetting,
    MergedStructureInvalid,
    UnresolvedConflict,
    DeletionReview,
    EncodingLoss,
    ConflictMarker,
    OutputMismatch,
    OutputMatches,
    InputChanged,
    InputNotRechecked,
    InvalidSides,
    AnalysisLimit,
    InputNotFingerprinted,
    CopyNotFingerprinted,
    RetainedNotFingerprinted,
    InputsChangedDuringPreview,
    StaleInputs,
    SourceChanged,
    FolderOutputMismatch,
    SchemaNotMet,
    SchemaNotChecked,
}

impl FindingId {
    const ALL: [Self; 22] = [
        Self::NearbyEdits,
        Self::SharedSetting,
        Self::MergedStructureInvalid,
        Self::UnresolvedConflict,
        Self::DeletionReview,
        Self::EncodingLoss,
        Self::ConflictMarker,
        Self::OutputMismatch,
        Self::OutputMatches,
        Self::InputChanged,
        Self::InputNotRechecked,
        Self::InvalidSides,
        Self::AnalysisLimit,
        Self::InputNotFingerprinted,
        Self::CopyNotFingerprinted,
        Self::RetainedNotFingerprinted,
        Self::InputsChangedDuringPreview,
        Self::StaleInputs,
        Self::SourceChanged,
        Self::FolderOutputMismatch,
        Self::SchemaNotMet,
        Self::SchemaNotChecked,
    ];

    /// The id reports name it by.
    fn as_str(self) -> &'static str {
        match self {
            Self::NearbyEdits => "nearby_edits",
            Self::SharedSetting => "shared_setting",
            Self::MergedStructureInvalid => "merged_structure_invalid",
            Self::UnresolvedConflict => "unresolved_conflict",
            Self::DeletionReview => "deletion_review",
            Self::EncodingLoss => "encoding_loss",
            Self::ConflictMarker => "conflict_marker",
            Self::OutputMismatch => "output_mismatch",
            Self::OutputMatches => "output_matches",
            Self::InputChanged => "input_changed",
            Self::InputNotRechecked => "input_not_rechecked",
            Self::InvalidSides => "invalid_sides",
            Self::AnalysisLimit => "analysis_limit",
            Self::InputNotFingerprinted => "input_not_fingerprinted",
            Self::CopyNotFingerprinted => "copy_not_fingerprinted",
            Self::RetainedNotFingerprinted => "retained_not_fingerprinted",
            Self::InputsChangedDuringPreview => "inputs_changed_during_preview",
            Self::StaleInputs => "stale_inputs",
            Self::SourceChanged => "source_changed",
            Self::FolderOutputMismatch => "folder_output_mismatch",
            Self::SchemaNotMet => "schema_not_met",
            Self::SchemaNotChecked => "schema_not_checked",
        }
    }

    /// The text of its message, for its translation; `None` for an error of reading or
    /// checking a file, shown as the system words it.
    fn message_key(self) -> Option<&'static str> {
        match self {
            Self::NearbyEdits => Some("analysis.v_nearby_edits"),
            Self::SharedSetting => Some("analysis.v_shared_setting"),
            Self::MergedStructureInvalid => Some("analysis.v_structure_lost"),
            Self::UnresolvedConflict => Some("analysis.v_unresolved_conflict"),
            Self::DeletionReview => Some("analysis.v_deletion_review"),
            Self::EncodingLoss => Some("analysis.v_encoding_loss"),
            Self::ConflictMarker => Some("analysis.v_conflict_marker"),
            Self::OutputMismatch => Some("analysis.v_output_mismatch"),
            Self::OutputMatches => Some("analysis.v_output_matches"),
            Self::InputChanged => Some("analysis.v_input_changed"),
            Self::InputNotRechecked => Some("analysis.v_input_not_rechecked"),
            Self::InvalidSides => Some("analysis.v_invalid_sides"),
            Self::AnalysisLimit => Some("analysis.v_analysis_limit"),
            Self::InputNotFingerprinted => None,
            Self::CopyNotFingerprinted => Some("analysis.v_copy_not_fingerprinted"),
            Self::RetainedNotFingerprinted => Some("analysis.v_retained_not_fingerprinted"),
            Self::InputsChangedDuringPreview => Some("analysis.v_inputs_changed_during_preview"),
            Self::StaleInputs => Some("analysis.v_stale_inputs"),
            Self::SourceChanged => Some("analysis.v_source_changed"),
            Self::FolderOutputMismatch => None,
            Self::SchemaNotMet => Some("analysis.v_schema_not_met"),
            Self::SchemaNotChecked => Some("analysis.v_schema_not_checked"),
        }
    }
}

/// The text of the finding `id`, for its translation; `None` for one shown as written, as
/// one a later version wrote.
fn message_key(id: &str) -> Option<&'static str> {
    FindingId::ALL
        .into_iter()
        .find(|f| f.as_str() == id)
        .and_then(FindingId::message_key)
}

/// What is said of a file that a merge of folders has no result for.
const PLANNED_CONFLICT: &str = "Unresolved planned conflict requires explicit manual review";

impl ValidationFinding {
    /// Whether it says that a conflict is still open.
    pub fn is_open_conflict(&self) -> bool {
        let of_folders = self.id == FindingId::FolderOutputMismatch.as_str();
        self.id == FindingId::UnresolvedConflict.as_str()
            || of_folders && self.message.ends_with(PLANNED_CONFLICT)
    }

    /// Whether it says that something was not checked, rather than what a check found.
    pub fn is_unchecked(&self) -> bool {
        [
            FindingId::AnalysisLimit,
            FindingId::InputNotRechecked,
            FindingId::InputNotFingerprinted,
            FindingId::CopyNotFingerprinted,
            FindingId::RetainedNotFingerprinted,
            FindingId::SchemaNotChecked,
        ]
        .iter()
        .any(|id| id.as_str() == self.id)
    }

    /// What was found, in the interface language; as the report says it when the finding is
    /// not one the app knows.
    pub fn shown_message(&self) -> String {
        match message_key(&self.id) {
            Some(key) => {
                let args: Vec<(&str, String)> = self
                    .args
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.clone()))
                    .collect();
                // A finding kept without the values its text names, as one written before
                // they were kept, reads better in English than with gaps.
                if self.args.is_empty() && tr(key).contains('{') {
                    self.message.clone()
                } else {
                    trf(key, &args)
                }
            }
            None => self.message.clone(),
        }
    }
}
/// Unchanged base lines between edits of the two sides below which they count as close.
const NEARBY: usize = 2;

/// The name a line sets, as in `name = value`, `name: value` or `"name": value`; a line with
/// nothing after the separator, such as `else:` or `server:`, sets nothing.
fn setting_key(line: &str) -> Option<&str> {
    let t = line.trim_start();
    let at = t.find(['=', ':'])?;
    if t[at..].starts_with("://") || t[at..].starts_with("==") || t[at + 1..].trim().is_empty() {
        return None;
    }
    let key = t[..at].trim().trim_matches(['"', '\'']);
    (key.len() >= 2
        && key.len() <= 64
        && key
            .chars()
            .all(|c| c.is_alphanumeric() || "_-.".contains(c)))
    .then_some(key)
}

/// A one-sided edit: origin, base range, hunk, row and the settings it touches.
type Edit<'a> = (&'a str, std::ops::Range<usize>, String, usize, Vec<String>);

/// Heuristic warnings over the one-sided edits, in base order: edits of the two sides close
/// together, and a setting each side changes in a different place.
fn nearby_and_shared_settings(edits: &[Edit], findings: &mut Vec<ValidationFinding>) {
    let mut warn =
        |id: FindingId, message: String, args: Vec<(String, String)>, hunk: &str, row: usize| {
            let mut f = finding(id, ValidationSeverity::Warning, false, &message);
            f.args = args;
            f.hunk_id = Some(hunk.to_owned());
            f.row = Some(row);
            findings.push(f);
        };
    for pair in edits.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if a.0 != b.0 && b.1.start.saturating_sub(a.1.end) <= NEARBY {
            warn(
                FindingId::NearbyEdits,
                tr_en("analysis.v_nearby_edits").into(),
                Vec::new(),
                &b.2,
                b.3,
            );
        }
    }
    let left: std::collections::BTreeSet<&String> = edits
        .iter()
        .filter(|e| e.0 == "left")
        .flat_map(|e| &e.4)
        .collect();
    let mut seen = std::collections::BTreeSet::new();
    for right in edits.iter().filter(|e| e.0 == "right") {
        for key in &right.4 {
            if left.contains(key) && seen.insert(key) {
                warn(
                    FindingId::SharedSetting,
                    trf_en("analysis.v_shared_setting", &[("key", key.to_string())]),
                    vec![("key".into(), key.to_string())],
                    &right.2,
                    right.3,
                );
            }
        }
    }
}

/// A warning when the inputs are JSON, XML, TOML or YAML that reads but the merged preview
/// does not, as when both sides add the same table or key in different places.
fn structure_lost(docs: &[TextDoc], preview: &TextDoc) -> Option<ValidationFinding> {
    let format = docs.iter().find_map(|d| {
        let name = d
            .path
            .as_ref()
            .map_or_else(|| d.title(), |p| p.to_string_lossy().into_owned());
        let extension = Path::new(&name).extension()?.to_str()?.to_owned();
        super::semantic::Format::of_extension(&extension)
    })?;
    let texts: Vec<String> = docs.iter().map(TextDoc::text).collect();
    if texts
        .iter()
        .any(|t| t.len() > super::semantic::MAX_CONFIG_BYTES)
        || texts
            .iter()
            .any(|t| super::semantic::parse(t, format).is_err())
    {
        return None;
    }
    let error = super::semantic::parse(&preview.text(), format).err()?;
    let args = [
        ("format", format.label().to_string()),
        ("error", format!("{error:#}")),
    ];
    let mut f = finding(
        FindingId::MergedStructureInvalid,
        ValidationSeverity::Warning,
        false,
        &trf_en("analysis.v_structure_lost", &args),
    );
    f.args = owned_args(&args);
    Some(f)
}

/// What the schema of the compare rules says of `output`, when they name one and it is not met:
/// an error when it is required, otherwise a warning. The first of `names`, those of the result
/// and of what is merged, that tells what kind of file it is decides how it is read.
fn schema_finding<'a>(
    options: &DiffOptions,
    names: impl IntoIterator<Item = &'a Path>,
    output: &TextDoc,
) -> Option<ValidationFinding> {
    use super::{merge_session, semantic::schema};
    let rule = options.semantic.as_ref()?.schema.as_ref();
    let name = merge_session::naming_format(names);
    let report = merge_session::check_schema(rule, name, &output.text())?;
    let rule = rule?;
    let error = report.files.first()?.validation.first()?;
    let (id, key) = match report.status() {
        schema::Status::Invalid => (FindingId::SchemaNotMet, "analysis.v_schema_not_met"),
        _ => (FindingId::SchemaNotChecked, "analysis.v_schema_not_checked"),
    };
    let severity = if rule.required {
        ValidationSeverity::Error
    } else {
        ValidationSeverity::Warning
    };
    let args = [("error", error)];
    let mut f = finding(id, severity, true, &trf_en(key, &args));
    f.args = owned_args(&args);
    Some(f)
}

pub fn doc_fingerprint(doc: &TextDoc) -> String {
    let mut exact = doc.clone();
    exact.preserve_eols = true;
    analysis::digest(&text::encode(&exact.text(), exact.encoding, exact.bom))
}
pub fn text_plan(
    docs: &[TextDoc],
    options: &DiffOptions,
    preview: &TextDoc,
    diff: &DiffResult,
) -> MergePlan {
    let inputs: Vec<_> = docs
        .iter()
        .map(|d| (d.title(), doc_fingerprint(d)))
        .collect();
    let mut actions = Vec::new();
    let mut findings = Vec::new();
    let mut occurrences = std::collections::BTreeMap::new();
    let mut edits: Vec<Edit> = Vec::new();
    for block in &diff.blocks {
        if block.ignored {
            continue;
        }
        let origin = match block.kind {
            BlockKind::LeftOnly => "left",
            BlockKind::RightOnly => "right",
            BlockKind::BothSame | BlockKind::Compatible => "both",
            _ => "manual_review",
        };
        let chunks: Vec<_> = docs
            .iter()
            .zip(&block.ranges)
            .map(|(d, r)| &d.lines[r.clone()])
            .collect();
        let context: Vec<_> = docs
            .iter()
            .zip(&block.ranges)
            .map(|(doc, range)| {
                &doc.lines[range.start.saturating_sub(2)..(range.end + 2).min(doc.lines.len())]
            })
            .collect();
        let context_id = analysis::identity(&(
            inputs.iter().map(|i| &i.0).collect::<Vec<_>>(),
            &chunks,
            context,
        ));
        let occurrence = occurrences.entry(context_id.clone()).or_insert(0usize);
        let id = analysis::identity(&(&context_id, *occurrence));
        *occurrence += 1;
        let action = MergeAction {
            id: id.clone(),
            path: docs[1].title(),
            operation: if origin == "manual_review" {
                "conflict"
            } else {
                "merge"
            }
            .into(),
            origin: origin.into(),
            ranges: block.ranges.to_vec(),
            bytes_affected: chunks
                .iter()
                .flat_map(|c| c.iter())
                .map(|s| s.len() as u64)
                .sum(),
            expected_digest: None,
        };
        if origin == "manual_review" {
            let mut f = finding(
                FindingId::UnresolvedConflict,
                ValidationSeverity::Error,
                true,
                tr_en("analysis.v_unresolved_conflict"),
            );
            f.hunk_id = Some(id.clone());
            f.row = Some(block.first_row);
            findings.push(f);
        } else if !block.ranges[1].is_empty()
            && match origin {
                "left" => block.ranges[0].is_empty(),
                "right" => block.ranges[2].is_empty(),
                _ => block.ranges[0].is_empty() && block.ranges[2].is_empty(),
            }
        {
            let mut f = finding(
                FindingId::DeletionReview,
                ValidationSeverity::Warning,
                false,
                tr_en("analysis.v_deletion_review"),
            );
            f.hunk_id = Some(id.clone());
            f.row = Some(block.first_row);
            findings.push(f);
        }
        if let Some(side) = match origin {
            "left" => Some(0),
            "right" => Some(2),
            _ => None,
        } {
            let mut keys: Vec<String> = [side, 1]
                .iter()
                .flat_map(|&s| chunks[s].iter())
                .filter_map(|line| setting_key(line))
                .map(str::to_owned)
                .collect();
            keys.sort();
            keys.dedup();
            edits.push((origin, block.ranges[1].clone(), id, block.first_row, keys));
        }
        actions.push(action);
    }
    nearby_and_shared_settings(&edits, &mut findings);
    findings.extend(structure_lost(docs, preview));
    let names = docs.iter().filter_map(|d| d.path.as_deref());
    findings.extend(schema_finding(options, names, preview));
    let bytes = text::encode(&preview.text(), preview.encoding, preview.bom);
    if text::decode(&bytes, Some(preview.encoding)).0 != preview.text() {
        findings.push(finding(
            FindingId::EncodingLoss,
            ValidationSeverity::Error,
            true,
            tr_en("analysis.v_encoding_loss"),
        ));
    }
    let mut plan = MergePlan { version: 1, id: String::new(), inputs, rules: options.clone(), policy: "Existing three-way merge; conflicting blocks retain base; ignored edits follow active rules".into(), rollback: "Preview writes nothing. Existing Save and folder merge confirmation/backup policy applies.".into(), actions, findings, expected_digest: Some(analysis::digest(&bytes)), preview: Some(preview.text()), source_fingerprints: Vec::new() };
    plan.id = analysis::identity(&plan);
    plan
}
pub fn validate(plan: &MergePlan, output: &TextDoc, actual: &[u8]) -> MergeValidationReport {
    let mut findings = plan.findings.clone();
    // What the schema says of the preview is no more of interest: the result is checked itself.
    let of_schema = [FindingId::SchemaNotMet, FindingId::SchemaNotChecked].map(FindingId::as_str);
    findings.retain(|f| !of_schema.contains(&f.id.as_str()));
    if output
        .lines
        .iter()
        .any(|l| l.starts_with("<<<<<<<") || l.starts_with("=======") || l.starts_with(">>>>>>>"))
    {
        findings.push(finding(
            FindingId::ConflictMarker,
            ValidationSeverity::Error,
            true,
            tr_en("analysis.v_conflict_marker"),
        ));
    }
    let inputs = plan.inputs.iter().map(|(name, _)| Path::new(name));
    let names = output.path.as_deref().into_iter().chain(inputs);
    findings.extend(schema_finding(&plan.rules, names, output));
    let digest = analysis::digest(actual);
    if plan.expected_digest.as_deref() != Some(&digest) {
        findings.push(finding(
            FindingId::OutputMismatch,
            ValidationSeverity::Error,
            true,
            tr_en("analysis.v_output_mismatch"),
        ));
    } else {
        findings.push(finding(
            FindingId::OutputMatches,
            ValidationSeverity::Info,
            true,
            tr_en("analysis.v_output_matches"),
        ));
    }
    let status = if findings
        .iter()
        .any(|f| f.severity == ValidationSeverity::Error)
    {
        ValidationStatus::Failed
    } else if findings
        .iter()
        .any(|f| f.severity == ValidationSeverity::Warning)
    {
        ValidationStatus::Warning
    } else {
        ValidationStatus::Passed
    };
    MergeValidationReport { version: 1, plan_id: plan.id.clone(), status, findings, output_digest: Some(digest), limitations: vec!["Mechanical checks do not establish semantic correctness or build/test success.".into(), "Conflicts and independent user edits require manual review; they are never auto-accepted.".into()] }
}
pub fn validate_file(plan: &MergePlan, path: &Path) -> anyhow::Result<MergeValidationReport> {
    let bytes = analysis::read(path)?;
    let doc = text::doc_from_bytes(Some(path.to_owned()), &bytes, None);
    let mut report = validate(plan, &doc, &bytes);
    for (side, (source, expected)) in plan.inputs.iter().enumerate() {
        if side == 1
            && std::path::absolute(Path::new(source)).ok() == std::path::absolute(path).ok()
        {
            continue;
        }
        match analysis::read(Path::new(source)) {
            Ok(bytes) if analysis::digest(&bytes) != *expected => {
                report.findings.push(finding(
                    FindingId::InputChanged,
                    ValidationSeverity::Error,
                    true,
                    tr_en("analysis.v_input_changed"),
                ));
                report.status = ValidationStatus::Failed;
            }
            Err(_) => {
                report.findings.push(finding(
                    FindingId::InputNotRechecked,
                    ValidationSeverity::Warning,
                    true,
                    tr_en("analysis.v_input_not_rechecked"),
                ));
                if report.status == ValidationStatus::Passed {
                    report.status = ValidationStatus::Warning;
                }
            }
            _ => {}
        }
    }
    Ok(report)
}
pub fn folder_plan(
    items: &[super::folder::DirItem],
    roots: &[PathBuf],
    options: &DiffOptions,
) -> MergePlan {
    folder_plan_control(
        items,
        roots,
        options,
        &std::sync::atomic::AtomicBool::new(false),
        &std::sync::atomic::AtomicUsize::new(0),
    )
}
pub fn folder_plan_control(
    items: &[super::folder::DirItem],
    roots: &[PathBuf],
    options: &DiffOptions,
    cancel: &std::sync::atomic::AtomicBool,
    progress: &std::sync::atomic::AtomicUsize,
) -> MergePlan {
    let mut plan = MergePlan { version: 1, id: String::new(), inputs: roots.iter().map(|p| (p.display().to_string(), String::new())).collect(), rules: options.clone(), policy: "Existing byte-exact folder merge; middle is destination; no files are written by this plan".into(), rollback: "Existing per-file atomic replacement and configured backups; multi-file operations are not transactional.".into(), actions: Vec::new(), findings: Vec::new(), expected_digest: None, preview: None, source_fingerprints: Vec::new() };
    if roots.len() != 3 {
        plan.findings.push(finding(
            FindingId::InvalidSides,
            ValidationSeverity::Error,
            true,
            tr_en("analysis.v_invalid_sides"),
        ));
        plan.id = analysis::identity(&plan);
        return plan;
    }
    if items.len() > analysis::MAX_FILES
        || items
            .iter()
            .filter(|i| !i.is_dir)
            .flat_map(|i| i.size)
            .flatten()
            .any(|size| size > analysis::MAX_FILE)
        || items.iter().flat_map(|i| i.size).flatten().sum::<u64>() > analysis::MAX_TOTAL * 3
    {
        plan.findings.push(finding(
            FindingId::AnalysisLimit,
            ValidationSeverity::Error,
            true,
            tr_en("analysis.v_analysis_limit"),
        ));
        plan.id = analysis::identity(&plan);
        return plan;
    }
    let fingerprints = folder_fingerprints(items, roots, cancel, progress);
    match &fingerprints {
        Ok(f) => plan.source_fingerprints = f.clone(),
        Err(e) => {
            plan.findings.push(finding(
                FindingId::InputNotFingerprinted,
                ValidationSeverity::Error,
                true,
                &e.to_string(),
            ));
            plan.id = analysis::identity(&plan);
            return plan;
        }
    }
    let raw = super::folder_merge::plan(items, roots);
    let mut planned = std::collections::BTreeSet::new();
    for (i, step) in raw.steps {
        planned.insert(i);

        use super::folder_merge::Step;
        let item = &items[i];
        let (operation, origin, bytes) = match step {
            Step::Copy(side) => (
                if item.is_dir {
                    "create_directory"
                } else {
                    "copy"
                },
                side.to_string(),
                analysis::read(&item.path(&roots[side])).ok(),
            ),
            Step::Merge(doc) => (
                "merge",
                "both".into(),
                Some(text::encode(&doc.text(), doc.encoding, doc.bom)),
            ),
            Step::Delete => ("delete", "both".into(), None),
            Step::Prune => ("prune_if_empty", "both".into(), None),
            Step::Conflict => ("conflict", "manual_review".into(), None),
        };
        let path = item.rel_path();
        if operation == "copy" && !item.is_dir && bytes.is_none() {
            plan.findings.push(finding(
                FindingId::CopyNotFingerprinted,
                ValidationSeverity::Warning,
                true,
                tr_en("analysis.v_copy_not_fingerprinted"),
            ));
        }
        plan.actions.push(MergeAction {
            id: analysis::identity(&(&path, &origin, &bytes)),
            path,
            operation: operation.into(),
            origin,
            ranges: Vec::new(),
            bytes_affected: bytes.as_ref().map_or(0, |b| b.len() as u64),
            expected_digest: bytes.as_ref().map(|b| analysis::digest(b)),
        });
    }
    for (i, item) in items
        .iter()
        .enumerate()
        .filter(|(i, item)| !planned.contains(i) && !item.is_dir && item.exists[1])
    {
        let _ = i;
        let path = item.rel_path();
        let digest = analysis::read_in_root(
            &item.path(&roots[1]),
            &roots[1].canonicalize().unwrap_or_else(|_| roots[1].clone()),
        )
        .ok()
        .map(|bytes| analysis::digest(&bytes));
        if digest.is_none() {
            plan.findings.push(finding(
                FindingId::RetainedNotFingerprinted,
                ValidationSeverity::Warning,
                true,
                tr_en("analysis.v_retained_not_fingerprinted"),
            ));
        }
        plan.actions.push(MergeAction {
            id: analysis::identity(&(&path, &digest)),
            path,
            operation: "retain".into(),
            origin: "base".into(),
            ranges: Vec::new(),
            bytes_affected: item.size[1].unwrap_or(0),
            expected_digest: digest,
        });
    }
    if folder_fingerprints(items, roots, cancel, progress)
        .ok()
        .as_ref()
        != Some(&plan.source_fingerprints)
    {
        plan.findings.push(finding(
            FindingId::InputsChangedDuringPreview,
            ValidationSeverity::Error,
            true,
            tr_en("analysis.v_inputs_changed_during_preview"),
        ));
    }
    plan.actions
        .sort_by(|a, b| (&a.path, &a.operation).cmp(&(&b.path, &b.operation)));
    if !raw.stale.is_empty() {
        plan.findings.push(finding(
            FindingId::StaleInputs,
            ValidationSeverity::Error,
            true,
            tr_en("analysis.v_stale_inputs"),
        ));
    }
    plan.id = analysis::identity(&plan);
    plan
}

fn folder_fingerprints(
    items: &[super::folder::DirItem],
    roots: &[PathBuf],
    cancel: &std::sync::atomic::AtomicBool,
    progress: &std::sync::atomic::AtomicUsize,
) -> anyhow::Result<Vec<std::collections::BTreeMap<String, Option<String>>>> {
    roots
        .iter()
        .enumerate()
        .map(|(side, root)| {
            let canonical = root.canonicalize()?;
            items
                .iter()
                .filter(|item| !item.is_dir)
                .map(|item| {
                    analysis::check_cancel(cancel)?;
                    progress.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let digest = if item.exists[side] {
                        Some(analysis::digest(&analysis::read_in_root(
                            &item.path(root),
                            &canonical,
                        )?))
                    } else {
                        anyhow::ensure!(matches!(std::fs::symlink_metadata(item.path(root)), Err(ref e) if e.kind() == std::io::ErrorKind::NotFound), "A previously missing source appeared or changed type");
                        None
                    };
                    Ok((item.rel_path(), digest))
                })
                .collect()
        })
        .collect()
}
/// Re-read every scoped planned/retained output. Extra excluded paths are not certified.
pub fn validate_folder(
    plan: &MergePlan,
    destination: &Path,
) -> anyhow::Result<MergeValidationReport> {
    validate_folder_control(
        plan,
        destination,
        &std::sync::atomic::AtomicBool::new(false),
        &std::sync::atomic::AtomicUsize::new(0),
    )
}
pub fn validate_folder_control(
    plan: &MergePlan,
    destination: &Path,
    cancel: &std::sync::atomic::AtomicBool,
    progress: &std::sync::atomic::AtomicUsize,
) -> anyhow::Result<MergeValidationReport> {
    let root = destination.canonicalize()?;
    anyhow::ensure!(root.is_dir(), "Folder merge result must be a directory");
    let mut findings = plan.findings.clone();
    let mut output = std::collections::BTreeMap::new();
    for (side, fingerprints) in plan.source_fingerprints.iter().enumerate() {
        let Some((input, _)) = plan.inputs.get(side) else {
            continue;
        };
        let input = Path::new(input);
        if side == 1 && input.canonicalize().ok().as_ref() == Some(&root) {
            continue;
        }
        let source_root = input.canonicalize()?;
        for (rel, expected) in fingerprints {
            analysis::check_cancel(cancel)?;
            progress.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            anyhow::ensure!(
                super::review::safe_path(rel),
                "Unsafe folder fingerprint path"
            );
            let path = source_root.join(rel);
            let matched = match expected {
                Some(expected) => analysis::read_in_root(&path, &source_root)
                    .is_ok_and(|bytes| analysis::digest(&bytes) == *expected),
                None => {
                    matches!(std::fs::symlink_metadata(&path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
                }
            };
            if !matched {
                let args = [("side", (side + 1).to_string()), ("path", rel.to_string())];
                let mut f = finding(
                    FindingId::SourceChanged,
                    ValidationSeverity::Error,
                    true,
                    &trf_en("analysis.v_source_changed", &args),
                );
                f.args = owned_args(&args);
                findings.push(f);
            }
        }
    }

    for action in &plan.actions {
        analysis::check_cancel(cancel)?;
        progress.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if !super::review::safe_path(&action.path) {
            anyhow::bail!("Non-portable/unsafe merge validation path");
        }
        let path = root.join(&action.path);
        let result: anyhow::Result<Option<String>> = (|| {
            let metadata = std::fs::symlink_metadata(&path);
            match action.operation.as_str() {
                "conflict" => {
                    anyhow::bail!(PLANNED_CONFLICT)
                }
                "delete" => {
                    anyhow::ensure!(
                        matches!(metadata, Err(ref e) if e.kind() == std::io::ErrorKind::NotFound),
                        "Planned deletion is still present"
                    );
                    Ok(None)
                }
                "create_directory" => {
                    let m = metadata?;
                    anyhow::ensure!(
                        m.is_dir()
                            && !m.file_type().is_symlink()
                            && path.canonicalize()?.starts_with(&root),
                        "Planned directory is missing or unsafe"
                    );
                    Ok(None)
                }
                "prune_if_empty" => {
                    match metadata {
                        Ok(m) => {
                            anyhow::ensure!(
                                m.is_dir()
                                    && !m.file_type().is_symlink()
                                    && path.canonicalize()?.starts_with(&root)
                                    && std::fs::read_dir(&path)?.next().is_some(),
                                "An empty directory should have been pruned"
                            );
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                        Err(e) => return Err(e.into()),
                    };
                    Ok(None)
                }
                _ => {
                    let bytes = analysis::read_in_root(&path, &root)?;
                    let digest = analysis::digest(&bytes);
                    anyhow::ensure!(
                        action.expected_digest.as_deref() == Some(&digest),
                        "Saved output bytes differ from preview or could not be fingerprinted"
                    );
                    Ok(Some(digest))
                }
            }
        })();
        match result {
            Ok(digest) => {
                output.insert(action.path.clone(), digest);
            }
            Err(error) => {
                let mut f = finding(
                    FindingId::FolderOutputMismatch,
                    ValidationSeverity::Error,
                    true,
                    &format!("{}: {error:#}", action.path),
                );
                f.hunk_id = Some(action.id.clone());
                findings.push(f);
            }
        }
    }
    let status = if findings
        .iter()
        .any(|f| f.severity == ValidationSeverity::Error)
    {
        ValidationStatus::Failed
    } else if findings
        .iter()
        .any(|f| f.severity == ValidationSeverity::Warning)
    {
        ValidationStatus::Warning
    } else {
        ValidationStatus::Passed
    };
    Ok(MergeValidationReport { version: 1, plan_id: plan.id.clone(), status, findings, output_digest: Some(analysis::identity(&output)), limitations: vec!["Only captured/scoped planned and retained paths were checked; excluded or additional paths are not certified.".into(), "No claim about semantic correctness, build/test success, or multi-file transactional writes.".into()] })
}

#[cfg(test)]
mod tests {
    #[test]
    fn findings_keep_english_and_are_shown_through_their_translation() {
        // Every kind of finding with a translated message has its text, read back by its id.
        for id in super::FindingId::ALL {
            if let Some(key) = id.message_key() {
                assert_ne!(crate::i18n::tr_en(key), key, "{id:?} has no English text");
                assert_eq!(super::message_key(id.as_str()), Some(key));
            }
        }
        // The report keeps English; the values it names come back in the translation.
        let args = [("side", "2".to_string()), ("path", "a/b.txt".to_string())];
        let mut f = super::finding(
            super::FindingId::SourceChanged,
            ValidationSeverity::Error,
            true,
            &crate::i18n::trf_en("analysis.v_source_changed", &args),
        );
        f.args = super::owned_args(&args);
        assert!(f.message.contains("a/b.txt"));
        assert_eq!(
            f.shown_message(),
            crate::i18n::trf("analysis.v_source_changed", &args)
        );
        // Kept without its values, as one written before they were kept: as written.
        f.args.clear();
        assert_eq!(f.shown_message(), f.message);
        // One the app does not know shows as written.
        f.id = "from_a_later_version".into();
        assert_eq!(f.shown_message(), f.message);
    }

    use super::*;
    #[test]
    fn folder_plan_verifies_retained_deleted_created_and_merged_outputs_and_source_drift() {
        use crate::core::{
            filter::FileFilter,
            folder::{FolderOptions, Progress, Scanner},
        };
        let temp = tempfile::tempdir().unwrap();
        let roots: Vec<_> = ["left", "base", "right"]
            .iter()
            .map(|p| temp.path().join(p))
            .collect();
        for root in &roots {
            std::fs::create_dir(root).unwrap();
            std::fs::write(root.join("keep.txt"), "keep\n").unwrap();
        }
        for (side, body) in [
            "LEFT\ntwo\nthree\n",
            "one\ntwo\nthree\n",
            "one\ntwo\nRIGHT\n",
        ]
        .iter()
        .enumerate()
        {
            std::fs::write(roots[side].join("a.txt"), body).unwrap();
        }
        std::fs::write(roots[1].join("deleted.txt"), "delete\n").unwrap();
        std::fs::write(roots[2].join("new.txt"), "new\n").unwrap();
        let options = DiffOptions::default();
        let folder = FolderOptions {
            recursive: true,
            ..Default::default()
        };
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &folder,
            dopts: &options,
            progress: &Progress::default(),
        }
        .run();
        let destination = temp.path().join("result");
        let plan = folder_plan(&items, &roots, &options);
        assert!(
            !destination.exists(),
            "planning must create no output directory"
        );
        assert!(plan.actions.iter().any(|a| a.operation == "retain"));
        assert_eq!(
            std::fs::read_to_string(roots[1].join("deleted.txt")).unwrap(),
            "delete\n"
        );
        std::fs::create_dir(&destination).unwrap();
        for (name, body) in [
            ("a.txt", "LEFT\ntwo\nRIGHT\n"),
            ("keep.txt", "keep\n"),
            ("new.txt", "new\n"),
        ] {
            std::fs::write(destination.join(name), body).unwrap();
        }
        assert_eq!(
            validate_folder(&plan, &destination).unwrap().status,
            ValidationStatus::Passed
        );
        std::fs::write(destination.join("keep.txt"), "CORRUPTED\n").unwrap();
        assert_eq!(
            validate_folder(&plan, &destination).unwrap().status,
            ValidationStatus::Failed
        );
        std::fs::write(destination.join("keep.txt"), "keep\n").unwrap();
        let stamp = std::fs::metadata(roots[2].join("new.txt"))
            .unwrap()
            .modified()
            .unwrap();
        std::fs::write(roots[2].join("new.txt"), "BAD\n").unwrap();
        std::fs::File::options()
            .write(true)
            .open(roots[2].join("new.txt"))
            .unwrap()
            .set_modified(stamp)
            .unwrap();
        let report = validate_folder(&plan, &destination).unwrap();
        assert_eq!(report.status, ValidationStatus::Failed);
        assert!(report.findings.iter().any(|f| f.id == "source_changed"));
        assert!(validate_folder_control(
            &plan,
            &destination,
            &std::sync::atomic::AtomicBool::new(true),
            &std::sync::atomic::AtomicUsize::new(0)
        )
        .is_err());
    }

    #[test]
    fn preview_preserves_bom_crlf_legacy_encoding_and_no_final_newline() {
        for encoding in [
            text::TextEncoding::Utf8,
            text::TextEncoding::Other(encoding_rs::WINDOWS_1252),
        ] {
            let bom = encoding == text::TextEncoding::Utf8;
            let strings = [
                "café LEFT\r\ncommon\r\none\r\ntwo\r\nlast",
                "café base\r\ncommon\r\none\r\ntwo\r\nlast",
                "café base\r\ncommon\r\none\r\ntwo\r\nRIGHT",
            ];
            let docs: Vec<_> = strings
                .into_iter()
                .map(|s| {
                    let bytes = text::encode(s, encoding, bom);
                    text::doc_from_bytes(None, &bytes, Some(encoding))
                })
                .collect();
            let cfg = crate::config::Config::default();
            let view = crate::ui::text_view::TextView::new(docs, &cfg);
            let plan = view.preview_merge(&cfg).unwrap();
            let expected = "café LEFT\r\ncommon\r\none\r\ntwo\r\nRIGHT";
            let bytes = text::encode(expected, encoding, bom);
            assert_eq!(plan.expected_digest, Some(analysis::digest(&bytes)));
            let output = text::doc_from_bytes(None, &bytes, Some(encoding));
            assert_eq!(
                validate(&plan, &output, &bytes).status,
                ValidationStatus::Passed
            );
        }
    }
    #[test]
    fn fixed_seed_independent_merge_edits_are_not_lost() {
        let mut seed = 0x5eed_u64;
        let cfg = crate::config::Config::default();
        for _ in 0..64 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let at = (seed as usize % 5) + 1;
            let base: Vec<String> = (0..16).map(|i| format!("line {i}")).collect();
            let mut left = base.clone();
            let mut right = base.clone();
            left[at] = format!("left {seed}");
            right[at + 8] = format!("right {seed}");
            let docs = [&left, &base, &right]
                .map(|l| TextDoc::from_text(None, &l.join("\n")))
                .to_vec();
            let view = crate::ui::text_view::TextView::new(docs, &cfg);
            let plan = view.preview_merge(&cfg).unwrap();
            let mut expected = base;
            expected[at] = left[at].clone();
            expected[at + 8] = right[at + 8].clone();
            assert_eq!(plan.preview, Some(expected.join("\n")));
            assert!(plan
                .findings
                .iter()
                .all(|f| f.severity != ValidationSeverity::Error));
        }
    }

    /// The schema of the compare rules is checked for the preview, and for the result by itself.
    #[test]
    fn a_result_is_checked_against_the_schema_of_the_rules() {
        use crate::core::semantic::profile::{Profile, SchemaRule};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.json");
        std::fs::write(&file, r#"{"properties":{"a":{"type":"integer"}}}"#).unwrap();
        let path = dir.path().join("out.json");
        let doc = |text: &str| text::doc_from_bytes(Some(path.clone()), text.as_bytes(), None);
        let status = |text: &str, required| {
            let schema = Some(SchemaRule {
                format: None,
                file: file.clone(),
                required,
            });
            let options = DiffOptions {
                semantic: Some(Box::new(Profile {
                    schema,
                    ..Profile::default()
                })),
                ..DiffOptions::default()
            };
            let output = doc(text);
            let docs = [doc(text), doc(text), doc(text)];
            let lines: Vec<&[String]> = docs.iter().map(|d| &d.lines[..]).collect();
            let diff = crate::core::diff::compute(&lines, &options);
            let plan = text_plan(&docs, &options, &output, &diff);
            // The plan is of a preview that has the same text.
            let expected = validate(&plan, &output, text.as_bytes()).findings.len() - 1;
            assert_eq!(plan.findings.len(), expected);
            let report = validate(&plan, &output, text.as_bytes());
            let about = |f: &&ValidationFinding| f.id.starts_with("schema_");
            let said = report.findings.iter().find(about);
            (report.status.clone(), said.map(|f| f.shown_message()))
        };
        assert_eq!(status("{\"a\":1}", true), (ValidationStatus::Passed, None));
        for (required, wanted) in [
            (true, ValidationStatus::Failed),
            (false, ValidationStatus::Warning),
        ] {
            let (found, said) = status("{\"a\":\"x\"}", required);
            assert_eq!(found, wanted);
            assert!(said.unwrap().contains("expected integer"));
        }
        std::fs::remove_file(&file).unwrap();
        assert_eq!(status("{\"a\":1}", true).0, ValidationStatus::Failed);
    }

    #[test]
    fn plans_are_deterministic_and_validate_saved_bytes_not_only_lines() {
        let cfg = crate::config::Config::default();
        let docs = [
            "a\nLEFT\nc\nd\ne\nf\n",
            "a\nb\nc\nd\ne\nf\n",
            "a\nb\nc\nd\ne\nRIGHT\n",
        ]
        .map(|t| TextDoc::from_text(None, t));
        let view = crate::ui::text_view::TextView::new(docs.to_vec(), &cfg);
        let a = view.preview_merge(&cfg).unwrap();
        let b = view.preview_merge(&cfg).unwrap();
        assert_eq!(
            serde_json::to_value(&a).unwrap(),
            serde_json::to_value(&b).unwrap()
        );
        assert_eq!(a.preview.as_deref(), Some("a\nLEFT\nc\nd\ne\nRIGHT\n"));
        let output = TextDoc::from_text(None, a.preview.as_ref().unwrap());
        assert_eq!(
            validate(&a, &output, output.text().as_bytes()).status,
            ValidationStatus::Passed
        );
        let corrupted = output.text().replace('\n', "\r\n");
        assert_eq!(
            validate(&a, &output, corrupted.as_bytes()).status,
            ValidationStatus::Failed
        );
    }
    #[test]
    fn setting_keys_need_a_name_and_a_value() {
        assert_eq!(setting_key("timeout = 30"), Some("timeout"));
        assert_eq!(setting_key("  \"db.port\": 5432,"), Some("db.port"));
        assert_eq!(setting_key("name: x"), Some("name"));
        for line in [
            "else:",
            "try:",
            "server:",
            "default: ",
            "x = 1",
            "a == b",
            "https://example.com",
        ] {
            assert_eq!(setting_key(line), None, "{line}");
        }
    }
    #[test]
    fn merge_fixtures_plan_exact_actions_findings_and_hunks() {
        let cfg = crate::config::Config::default();
        // (case, left, base, right, preview, (operation, origin) per action, finding ids)
        type Case<'a> = (
            &'a str,
            &'a str,
            &'a str,
            &'a str,
            &'a str,
            &'a [(&'a str, &'a str)],
            &'a [&'a str],
        );
        let cases: &[Case] = &[
            (
                "both sides delete",
                "a\nc\n",
                "a\nb\nc\n",
                "a\nc\n",
                "a\nc\n",
                &[("merge", "both")],
                &["deletion_review"],
            ),
            (
                "insert at end of file",
                "a\nb\nc\n",
                "a\nb\n",
                "a\nb\n",
                "a\nb\nc\n",
                &[("merge", "left")],
                &[],
            ),
            (
                "one side deletes",
                "a\nb\nc\n",
                "a\nb\nc\n",
                "a\nc\n",
                "a\nc\n",
                &[("merge", "right")],
                &["deletion_review"],
            ),
            (
                "duplicate lines",
                "L\ndup\ndup\ndup\n",
                "dup\ndup\ndup\ndup\n",
                "dup\ndup\ndup\nR\n",
                "L\ndup\ndup\nR\n",
                &[("merge", "left"), ("merge", "right")],
                &["nearby_edits"],
            ),
            (
                "CSV record with a quoted line break",
                "id,note\n1,\"first\nLEFT\"\n2,two\n3,three\n",
                "id,note\n1,\"first\nline\"\n2,two\n3,three\n",
                "id,note\n1,\"first\nline\"\n2,two\n3,RIGHT\n",
                "id,note\n1,\"first\nLEFT\"\n2,two\n3,RIGHT\n",
                &[("merge", "left"), ("merge", "right")],
                &["nearby_edits"],
            ),
            (
                "edits far apart",
                "a\nLEFT\nc\nd\ne\nf\ng\n",
                "a\nb\nc\nd\ne\nf\ng\n",
                "a\nb\nc\nd\ne\nRIGHT\ng\n",
                "a\nLEFT\nc\nd\ne\nRIGHT\ng\n",
                &[("merge", "left"), ("merge", "right")],
                &[],
            ),
            (
                "a setting changed by both sides",
                "timeout = 60\nretries = 3\nname: x\n\n[other]\nport: 1\ntimeout = 5\n",
                "timeout = 30\nretries = 3\nname: x\n\n[other]\nport: 1\ntimeout = 5\n",
                "timeout = 30\nretries = 3\nname: x\n\n[other]\nport: 1\ntimeout = 10\n",
                "timeout = 60\nretries = 3\nname: x\n\n[other]\nport: 1\ntimeout = 10\n",
                &[("merge", "left"), ("merge", "right")],
                &["shared_setting"],
            ),
            (
                "same line",
                "a\nLEFT\nc\n",
                "a\nb\nc\n",
                "a\nRIGHT\nc\n",
                "a\nb\nc\n",
                &[("conflict", "manual_review")],
                &["unresolved_conflict"],
            ),
        ];
        for (case, left, base, right, preview, actions, findings) in cases {
            let docs = [left, base, right].map(|t| TextDoc::from_text(None, t));
            let view = crate::ui::text_view::TextView::new(docs.to_vec(), &cfg);
            let plan = view.preview_merge(&cfg).unwrap();
            assert_eq!(plan.preview.as_deref(), Some(*preview), "{case}");
            let got: Vec<_> = plan
                .actions
                .iter()
                .map(|a| (a.operation.as_str(), a.origin.as_str()))
                .collect();
            assert_eq!(got, *actions, "{case}");
            let ids: Vec<_> = plan.findings.iter().map(|f| f.id.as_str()).collect();
            assert_eq!(ids, *findings, "{case}");
            for f in &plan.findings {
                assert!(
                    plan.actions
                        .iter()
                        .any(|a| Some(&a.id) == f.hunk_id.as_ref()),
                    "{case}: finding {} names no planned hunk",
                    f.id
                );
                assert!(f.row.is_some(), "{case}");
            }
            let mut unique: Vec<_> = plan.actions.iter().map(|a| &a.id).collect();
            unique.dedup();
            assert_eq!(unique.len(), plan.actions.len(), "{case}: hunk ids repeat");

            let json = serde_json::to_value(&plan).unwrap();
            let back: MergePlan = serde_json::from_value(json.clone()).unwrap();
            assert_eq!(serde_json::to_value(&back).unwrap(), json, "{case}");

            let output = TextDoc::from_text(None, preview);
            let first = validate(&plan, &output, preview.as_bytes());
            let again = validate(&plan, &output, preview.as_bytes());
            assert_eq!(
                serde_json::to_value(&first).unwrap(),
                serde_json::to_value(&again).unwrap(),
                "{case}: validation is not repeatable"
            );
            assert!(first.findings.iter().any(|f| f.id == "output_matches"));
            let corrupted = format!("{preview}extra\n");
            let report = validate(&plan, &output, corrupted.as_bytes());
            assert_eq!(report.status, ValidationStatus::Failed, "{case}");
            let mismatches: Vec<_> = report
                .findings
                .iter()
                .filter(|f| f.id == "output_mismatch")
                .collect();
            assert_eq!(mismatches.len(), 1, "{case}");
            assert!(mismatches[0].mechanical);
        }
    }

    #[test]
    fn conflicts_and_marker_candidates_can_never_pass_verification() {
        let cfg = crate::config::Config::default();
        let docs = ["left\n", "base\n", "right\n"].map(|t| TextDoc::from_text(None, t));
        let view = crate::ui::text_view::TextView::new(docs.to_vec(), &cfg);
        let plan = view.preview_merge(&cfg).unwrap();
        assert!(plan.actions.iter().any(|a| a.operation == "conflict"));
        let output = TextDoc::from_text(None, plan.preview.as_ref().unwrap());
        assert_eq!(
            validate(&plan, &output, output.text().as_bytes()).status,
            ValidationStatus::Failed
        );
        assert!(plan.findings.iter().any(|f| f.hunk_id.is_some()));
    }

    #[test]
    fn a_merge_that_breaks_the_structure_of_its_inputs_is_flagged() {
        let cfg = crate::config::Config::default();
        let findings = |name: &str, texts: [&str; 3]| {
            let docs = texts.map(|t| {
                let mut doc = TextDoc::from_text(None, t);
                doc.path = Some(PathBuf::from(name));
                doc
            });
            let view = crate::ui::text_view::TextView::new(docs.to_vec(), &cfg);
            let plan = view.preview_merge(&cfg).unwrap();
            plan.findings
                .iter()
                .map(|f| f.id.clone())
                .collect::<Vec<_>>()
        };
        let base = "[server]\nport = 1\n\n[db]\nhost = \"a\"\nuser = \"b\"\npool = 3\n";
        let left = format!("{base}\n[metrics]\nendpoint = \"/m\"\n");
        let right = base.replace("[server]", "[metrics]\nport = 9\n\n[server]");
        assert!(findings("c.toml", [&left, base, &right])
            .contains(&"merged_structure_invalid".to_owned()));
        let base = "server:\n  port: 1\ndb:\n  host: a\n  user: b\n  pool: 3\n";
        let left = format!("{base}metrics:\n  endpoint: /m\n");
        let right = format!("metrics:\n  port: 9\n{base}");
        assert!(findings("c.yaml", [&left, base, &right])
            .contains(&"merged_structure_invalid".to_owned()));
        let fine = format!("{base}extra: 1\n");
        assert!(!findings("c.yaml", [&fine, base, base])
            .contains(&"merged_structure_invalid".to_owned()));
    }

    #[test]
    fn settings_samples_merge_alike_in_ini_toml_and_yaml() {
        let cfg = crate::config::Config::default();
        let samples = [
            [
                include_str!("../../samples/three/settings/left.ini"),
                include_str!("../../samples/three/settings/base.ini"),
                include_str!("../../samples/three/settings/right.ini"),
            ],
            [
                include_str!("../../samples/three/settings/left.toml"),
                include_str!("../../samples/three/settings/base.toml"),
                include_str!("../../samples/three/settings/right.toml"),
            ],
            [
                include_str!("../../samples/three/settings/left.yaml"),
                include_str!("../../samples/three/settings/base.yaml"),
                include_str!("../../samples/three/settings/right.yaml"),
            ],
        ];
        let plans: Vec<_> = samples
            .iter()
            .map(|texts| {
                let docs = texts.map(|t| TextDoc::from_text(None, t));
                let view = crate::ui::text_view::TextView::new(docs.to_vec(), &cfg);
                let plan = view.preview_merge(&cfg).unwrap();
                let actions: Vec<_> = plan
                    .actions
                    .iter()
                    .map(|a| (a.operation.clone(), a.origin.clone()))
                    .collect();
                let findings: Vec<_> = plan.findings.iter().map(|f| f.id.clone()).collect();
                (actions, findings)
            })
            .collect();
        assert_eq!(
            plans[0].1,
            ["unresolved_conflict", "unresolved_conflict", "nearby_edits"]
        );
        assert_eq!(plans[1], plans[0], "TOML");
        assert_eq!(plans[2], plans[0], "YAML");
    }
}
