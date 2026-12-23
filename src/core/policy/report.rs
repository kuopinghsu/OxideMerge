//! The outcome of a policy check, and how it is written: JSON, a Markdown summary, JUnit XML or
//! a page. The same files and the same policy give the same report on every system: it has no
//! time, no path of the machine and no error text of the operating system.
use super::check::Evidence;
use super::paths::Scope;
use super::{Check, Kind, Level, Loaded, Redaction};
use crate::core::{
    analysis,
    baseline::{self, BaselineSpec, Capture},
    semantic::schema::is_secret,
    text,
    xml_report::esc,
};
use crate::i18n::{trf, trf_en};
use anyhow::Result;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::{Path, PathBuf};

pub const VERSION: u32 = 1;
/// Findings of one check that a report lists; the count has them all.
const MAX_FINDINGS: usize = 200;
const MAX_TEXT: usize = 500;

/// What a finding says. The first ones break a check, the last ones say why it could not be
/// evaluated; some do either, depending on what the check is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    ConflictMarkers,
    ConflictOpen,
    Ambiguous,
    NotRead,
    NotUnderstood,
    NotReviewed,
    ReviewOutdated,
    NeedsAction,
    ChangesOpen,
    Deleted,
    Renamed,
    TooManyChanged,
    NotANumber,
    BelowMin,
    AboveMax,
    ChangedTooMuch,
    ChangedTooMuchPercent,
    FieldGone,
    TableDiffers,
    ColumnOutside,
    SheetOnOneSide,
    ColumnOnOneSide,
    SchemaNotMet,
    MergeFinding,
    NoReview,
    NoMerge,
    NoSuchFile,
    NoSuchField,
    OutOfScope,
    NotStructured,
    NotFullyChecked,
    NothingToCompare,
}

impl What {
    fn key(self) -> &'static str {
        match self {
            What::ConflictMarkers => "policy.f_conflict_markers",
            What::ConflictOpen => "policy.f_conflict_open",
            What::Ambiguous => "policy.f_ambiguous",
            What::NotRead => "policy.f_not_read",
            What::NotUnderstood => "policy.f_not_understood",
            What::NotReviewed => "policy.f_not_reviewed",
            What::ReviewOutdated => "policy.f_review_outdated",
            What::NeedsAction => "policy.f_needs_action",
            What::ChangesOpen => "policy.f_changes_open",
            What::Deleted => "policy.f_deleted",
            What::Renamed => "policy.f_renamed",
            What::TooManyChanged => "policy.f_too_many_changed",
            What::NotANumber => "policy.f_not_a_number",
            What::BelowMin => "policy.f_below_min",
            What::AboveMax => "policy.f_above_max",
            What::ChangedTooMuch => "policy.f_changed_too_much",
            What::ChangedTooMuchPercent => "policy.f_changed_too_much_percent",
            What::FieldGone => "policy.f_field_gone",
            What::TableDiffers => "policy.f_table_differs",
            What::ColumnOutside => "policy.f_column_outside",
            What::SheetOnOneSide => "policy.f_sheet_on_one_side",
            What::ColumnOnOneSide => "policy.f_column_on_one_side",
            What::SchemaNotMet => "policy.f_schema_not_met",
            What::MergeFinding => "policy.f_merge_finding",
            What::NoReview => "policy.f_no_review",
            What::NoMerge => "policy.f_no_merge",
            What::NoSuchFile => "policy.f_no_such_file",
            What::NoSuchField => "policy.f_no_such_field",
            What::OutOfScope => "policy.f_out_of_scope",
            What::NotStructured => "policy.f_not_structured",
            What::NotFullyChecked => "policy.f_not_fully_checked",
            What::NothingToCompare => "policy.f_nothing_to_compare",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub what: What,
    /// The file it is about, from the top of the compared folders; a pattern of the policy for
    /// one that no file has.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub renamed_to: Option<String>,
    /// Of the file on the right side, from 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    /// The place in a structured file, the column of a table or the sheet of a workbook.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// In English; [`Self::text`] has it in the language of the window.
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right: Option<String>,
    #[serde(skip)]
    args: Vec<(&'static str, String)>,
    /// What the field holds is not to be told, nor quoted.
    #[serde(skip)]
    secret: bool,
    /// `detail` in the language of the window, where there is one.
    #[serde(skip)]
    shown_detail: Option<String>,
}

/// `text` on one line, not too long, and without the sign-in of an address in it.
fn tidy(text: &str) -> String {
    use std::sync::LazyLock;
    // Up to the last `@`: a password can have one in it, and after a user name also a `/`.
    // Rather too much is hidden than a part of one shown.
    static SIGN_IN: LazyLock<regex::Regex> = LazyLock::new(|| {
        let after = r#"(?:[^/?\#\s@:]*:[^\s"]*@|[^/?\#\s]*@)"#;
        regex::Regex::new(&format!(r"(?i)\b([a-z][a-z0-9+.-]*://){after}")).unwrap()
    });
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let hidden = SIGN_IN.replace_all(&one_line, "$1***@");
    match hidden.char_indices().nth(MAX_TEXT) {
        Some((end, _)) => format!("{}…", &hidden[..end]),
        None => hidden.into_owned(),
    }
}

impl Finding {
    pub fn new(what: What) -> Finding {
        Finding {
            what,
            path: String::new(),
            renamed_to: None,
            line: None,
            field: None,
            message: trf_en(what.key(), &[]),
            detail: None,
            left: None,
            right: None,
            args: Vec::new(),
            secret: false,
            shown_detail: None,
        }
    }
    pub fn at(mut self, path: &str) -> Finding {
        self.path = path.to_owned();
        self
    }
    pub fn renamed_to(mut self, path: &str) -> Finding {
        self.renamed_to = Some(path.to_owned());
        self
    }
    pub fn line(mut self, line: usize) -> Finding {
        self.line = (line > 0).then_some(line);
        self
    }
    pub fn field(mut self, field: &str) -> Finding {
        // By all of it: what tells may be in the part that is cut off.
        self.secret |= is_secret(field);
        self.field = Some(tidy(field));
        self
    }
    /// Says that the field holds a secret, where its name in the report does not tell.
    pub fn secret(mut self, secret: bool) -> Finding {
        self.secret |= secret;
        self
    }
    pub fn detail(mut self, detail: &str) -> Finding {
        self.detail = (!detail.is_empty()).then(|| tidy(detail));
        self
    }
    pub fn shown_detail(mut self, detail: &str) -> Finding {
        self.shown_detail = Some(tidy(detail));
        self
    }
    pub fn args(mut self, args: &[(&'static str, String)]) -> Finding {
        self.args = args.to_vec();
        self.message = trf_en(self.what.key(), &self.args);
        self
    }
    /// What the field given before holds on each side.
    pub fn values(mut self, left: Option<&str>, right: Option<&str>) -> Finding {
        let secret = self.secret;
        let shown = |text: &str| if secret { "***".into() } else { tidy(text) };
        self.left = left.map(shown);
        self.right = right.map(shown);
        self
    }
    /// What it says, in the language of the window.
    fn shown(&self) -> String {
        trf(self.what.key(), &self.args)
    }

    /// All of it on one line, as the window shows it.
    pub fn text(&self) -> String {
        self.told(&self.shown(), self.shown_detail.as_ref(), str::to_owned)
    }

    /// The finding on one line, `message` being the text of what it says.
    fn told(
        &self,
        message: &str,
        detail: Option<&String>,
        quote: impl Fn(&str) -> String,
    ) -> String {
        let mut out = String::new();
        if !self.path.is_empty() {
            out = quote(&self.path);
            if let Some(line) = self.line {
                let _ = write!(out, ":{line}");
            }
            out.push_str(": ");
        }
        if let Some(field) = &self.field {
            let _ = write!(out, "{}: ", quote(field));
        }
        out.push_str(message);
        if let Some(to) = &self.renamed_to {
            let _ = write!(out, ": {}", quote(to));
        }
        match (&self.left, &self.right) {
            (Some(left), Some(right)) => {
                let _ = write!(out, " ({} → {})", quote(left), quote(right));
            }
            (Some(only), None) | (None, Some(only)) => {
                let _ = write!(out, " ({})", quote(only));
            }
            (None, None) => {}
        }
        // Not without the one that reports have, which may have been left out.
        if let Some(own) = &self.detail {
            let _ = write!(out, " ({})", quote(detail.unwrap_or(own)));
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pass,
    Warn,
    Fail,
    /// It could not look at all that it is about: neither met nor broken.
    NotEvaluated,
}

impl Status {
    pub fn key(self) -> &'static str {
        match self {
            Status::Pass => "policy.pass",
            Status::Warn => "policy.warn",
            Status::Fail => "policy.fail",
            Status::NotEvaluated => "policy.not_evaluated",
        }
    }
    fn english(self) -> &'static str {
        crate::i18n::tr_en(self.key())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CheckResult {
    pub check: Kind,
    pub name: String,
    pub level: Level,
    pub status: Status,
    /// How many files, or other things, the check looked at.
    pub examined: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<Finding>,
    pub finding_count: usize,
    /// What it could not look at.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub not_evaluated: Vec<Finding>,
    pub not_evaluated_count: usize,
    /// Whether the policy gave it the name.
    #[serde(skip)]
    pub named: bool,
}

impl CheckResult {
    pub(super) fn new(
        check: &Check,
        examined: usize,
        mut findings: Vec<Finding>,
        mut missing: Vec<Finding>,
        only_warns: bool,
    ) -> CheckResult {
        let status = match (findings.is_empty(), missing.is_empty(), check.level) {
            (true, true, _) => Status::Pass,
            (false, _, Level::Fail) if !only_warns => Status::Fail,
            (_, false, _) => Status::NotEvaluated,
            _ => Status::Warn,
        };
        let counts = [findings.len(), missing.len()];
        findings.truncate(MAX_FINDINGS);
        missing.truncate(MAX_FINDINGS);
        CheckResult {
            check: check.check,
            name: check.title(),
            level: check.level,
            status,
            examined,
            findings,
            finding_count: counts[0],
            not_evaluated: missing,
            not_evaluated_count: counts[1],
            named: check.name.is_some(),
        }
    }

    /// What the window calls it.
    pub fn shown_name(&self) -> String {
        match self.named {
            true => self.name.clone(),
            false => crate::i18n::tr(self.check.key()).to_owned(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Comparison {
    Identical,
    Different,
    /// Some files could not be read: whether they differ is not known.
    Incomplete,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Side {
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub files: usize,
    /// Of the names and contents of its files.
    pub fingerprint: String,
}

impl Side {
    fn of(capture: &Capture) -> Side {
        let files: Vec<_> = capture.files.iter().map(|(p, f)| (p, &f.digest)).collect();
        let excluded: Vec<_> = capture.excluded.keys().collect();
        Side {
            kind: match &capture.metadata.spec {
                BaselineSpec::Folder { path } if path.is_file() => "file",
                BaselineSpec::Folder { .. } => "folder",
                BaselineSpec::GitRef { .. } => "git",
                BaselineSpec::Revision { vcs, .. } => vcs.name(),
                BaselineSpec::ReviewSnapshot { .. } => "review",
            },
            commit: capture.metadata.resolved_commit.clone(),
            files: files.len(),
            fingerprint: analysis::identity(&(files, excluded)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Compared {
    pub outcome: Comparison,
    pub left: Side,
    pub right: Side,
    /// How many files are changed in which way.
    pub counts: BTreeMap<String, usize>,
    pub filter: String,
    /// Files and folders that the filter leaves out.
    pub out_of_scope: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FileUsed {
    pub name: String,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    pub version: u32,
    /// The program and its version.
    pub tool: String,
    pub policy: String,
    pub outcome: Status,
    pub comparison: Compared,
    pub checks: Vec<CheckResult>,
    /// The policy and every file that it or the command line names for it.
    pub files: Vec<FileUsed>,
    /// How things were compared, for a report to be read next to one of another version.
    pub algorithms: BTreeMap<&'static str, String>,
    pub notes: Vec<String>,
}

/// Refuses a report whose name does not say what it is to be written as.
pub fn check_name(path: &Path) -> Result<()> {
    let known = ["json", "md", "markdown", "xml", "html", "htm"];
    anyhow::ensure!(
        known.contains(&text::extension(path).as_str()),
        "{}: a policy report is a .json, .md, .xml (JUnit) or .html file",
        path.display()
    );
    Ok(())
}

impl Report {
    pub fn new(loaded: &Loaded, evidence: &Evidence, checks: Vec<CheckResult>) -> Report {
        let summary = evidence.summary;
        let (out_of_scope, unread): (Vec<_>, Vec<_>) = summary
            .excluded
            .iter()
            .partition(|(_, _, reason)| baseline::is_scope_exclusion(reason));
        let unchanged = |name: &str| {
            ["unchanged", "conflict_marker_candidates", "high_priority"].contains(&name)
        };
        let outcome = if !unread.is_empty() {
            Comparison::Incomplete
        } else if summary
            .counts
            .iter()
            .any(|(name, &n)| n > 0 && !unchanged(name))
        {
            Comparison::Different
        } else {
            Comparison::Identical
        };
        let files = loaded.files.iter().map(|(name, sha256)| FileUsed {
            name: name.clone(),
            sha256: sha256.clone(),
        });
        let review = evidence.review.and_then(|review| review.sha256.clone());
        let review = review.map(|sha256| FileUsed {
            name: "review".into(),
            sha256,
        });
        let mut notes = Vec::new();
        if loaded
            .policy
            .checks
            .iter()
            .any(|c| c.check == Kind::Reviewed)
        {
            notes.push("The names in a review are not verified: whoever has the review file can change its decisions.".to_owned());
        }
        if !out_of_scope.is_empty() {
            notes.push("Files that the filter of the policy leaves out were not compared.".into());
        }
        let algorithm = serde_json::to_value(loaded.options.algorithm).unwrap_or_default();
        let name = &loaded.policy.name;
        let mut report = Report {
            version: VERSION,
            tool: format!("OxideMerge {}", env!("CARGO_PKG_VERSION")),
            policy: if name.trim().is_empty() {
                "policy"
            } else {
                name
            }
            .to_owned(),
            outcome: overall(&checks),
            comparison: Compared {
                outcome,
                left: Side::of(evidence.left),
                right: Side::of(evidence.right),
                counts: summary
                    .counts
                    .iter()
                    .filter(|(name, _)| *name != "high_priority")
                    .map(|(name, &n)| (name.clone(), n))
                    .collect(),
                filter: loaded.policy.compare.filter.clone(),
                out_of_scope: out_of_scope.len(),
            },
            checks,
            files: files.chain(review).collect(),
            algorithms: BTreeMap::from([
                ("digest", "sha256".to_owned()),
                ("text", algorithm.as_str().unwrap_or_default().to_owned()),
                ("policy", super::VERSION.to_string()),
            ]),
            notes,
        };
        report.redact(&loaded.policy.report);
        report
    }

    /// The code that the program ends with. A policy that is broken is not an error, and one
    /// that could not be evaluated is neither: each has a code of its own.
    pub fn exit_code(&self) -> u8 {
        match self.outcome {
            Status::Pass | Status::Warn => 0,
            Status::Fail => 1,
            Status::NotEvaluated => 3,
        }
    }

    /// How many checks ended in `status`.
    pub fn count(&self, status: Status) -> usize {
        self.checks.iter().filter(|c| c.status == status).count()
    }

    fn redact(&mut self, redaction: &Redaction) {
        let hidden = Scope::new(&redaction.hide_paths, &[]).unwrap_or_default();
        let hides = |path: &str| {
            !hidden.paths.is_empty()
                && (hidden.has(path)
                    || hidden.covers(path)
                    || redaction.hide_paths.iter().any(|p| p == path))
        };
        let mut findings: Vec<&mut Finding> = self
            .checks
            .iter_mut()
            .flat_map(|c| c.findings.iter_mut().chain(&mut c.not_evaluated))
            .collect();
        let mut names = BTreeSet::new();
        for finding in &findings {
            let paths = [Some(&finding.path), finding.renamed_to.as_ref()];
            names.extend(paths.into_iter().flatten().filter(|p| hides(p)).cloned());
        }
        let number: BTreeMap<String, String> = names
            .into_iter()
            .enumerate()
            .map(|(n, path)| (path, format!("hidden-{}", n + 1)))
            .collect();
        for finding in &mut findings {
            let known = number.get(&finding.path);
            if known.is_some() || redaction.hide_values {
                finding.left = None;
                finding.right = None;
                // Why a file was not read tells nothing of what is in it.
                if finding.what != What::NotRead {
                    finding.detail = None;
                }
            }
            // What is wrong with a value may quote it, and what is wrong with a merge of
            // folders names its files.
            let quotes = finding.secret;
            let names = finding.path.is_empty() && !hidden.paths.is_empty();
            if quotes || names {
                finding.detail = None;
            }
            if let Some(name) = known {
                finding.path = name.clone();
                finding.field = None;
                if finding.what == What::SchemaNotMet {
                    // The place in the schema has the names of the fields in it.
                    finding.args = vec![("rule", "#".into())];
                    finding.message = trf_en(finding.what.key(), &finding.args);
                }
            }
            if let Some(to) = &mut finding.renamed_to {
                if let Some(name) = number.get(to) {
                    *to = name.clone();
                }
            }
        }
    }

    /// Writes the report as the extension of `path` says: `.md`, `.xml` (JUnit), `.html`, or
    /// JSON for any other.
    pub fn write(&self, path: &Path, inputs: &[PathBuf]) -> Result<()> {
        check_name(path)?;
        let text = match text::extension(path).as_str() {
            "md" | "markdown" => self.markdown(),
            "xml" => self.junit(),
            "html" | "htm" => self.html(),
            _ => analysis::json(self)?,
        };
        analysis::write_report_text(path, &text, inputs)
    }

    fn headline(&self) -> String {
        let count = |status, what| match self.count(status) {
            0 => None,
            n => Some(format!("{n} {what}")),
        };
        let parts = [
            count(Status::Fail, "failed"),
            count(Status::NotEvaluated, "not evaluated"),
            count(Status::Warn, "with a warning"),
            count(Status::Pass, "passed"),
        ];
        let parts: Vec<_> = parts.into_iter().flatten().collect();
        format!("{}: {}", self.outcome.english(), parts.join(", "))
    }

    fn compared(&self) -> String {
        let what = match self.comparison.outcome {
            Comparison::Identical => "The files are the same.",
            Comparison::Different => "The files differ.",
            Comparison::Incomplete => "Some files could not be read.",
        };
        let counts = self.comparison.counts.iter().filter(|(_, &n)| n > 0);
        let counts: Vec<_> = counts
            .map(|(name, n)| format!("{n} {}", name.replace('_', " ")))
            .collect();
        format!("{what} {}", counts.join(", "))
            .trim_end()
            .to_owned()
    }

    /// A summary for people. What comes from the files is put as code, so that nothing in it
    /// is a link, a picture or a mention where the summary is posted.
    pub fn markdown(&self) -> String {
        let mut out = format!(
            "# Policy check: {}\n\n**{}**\n\n{}\n\n| Check | Result | Looked at | Findings |\n|---|---|--:|--:|\n",
            plain(&self.policy),
            self.headline(),
            self.compared()
        );
        for check in &self.checks {
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} |",
                plain(&check.name),
                check.status.english(),
                check.examined,
                check.finding_count
            );
        }
        for check in self.checks.iter().filter(|c| c.status != Status::Pass) {
            let _ = write!(
                out,
                "\n## {}: {}\n\n",
                plain(&check.name),
                check.status.english().to_lowercase()
            );
            for finding in &check.findings {
                let _ = writeln!(out, "- {}", finding.told(&finding.message, None, code));
            }
            if check.finding_count > check.findings.len() {
                let more = check.finding_count - check.findings.len();
                let _ = writeln!(out, "- {more} more are not listed.");
            }
            if !check.not_evaluated.is_empty() {
                let gap = if check.findings.is_empty() { "" } else { "\n" };
                let _ = write!(out, "{gap}Not evaluated:\n\n");
                for finding in &check.not_evaluated {
                    let _ = writeln!(out, "- {}", finding.told(&finding.message, None, code));
                }
                if check.not_evaluated_count > check.not_evaluated.len() {
                    let more = check.not_evaluated_count - check.not_evaluated.len();
                    let _ = writeln!(out, "- {more} more are not listed.");
                }
            }
        }
        if !self.notes.is_empty() {
            out.push('\n');
            for note in &self.notes {
                let _ = writeln!(out, "{note}");
            }
        }
        let _ = write!(out, "\n{}, policy SHA-256 ", self.tool);
        let _ = writeln!(out, "`{}`", self.files.first().map_or("", |f| &f.sha256));
        out
    }

    /// Lines of text for the findings of `check`.
    fn lines(check: &CheckResult) -> String {
        let quote = |text: &str| text.to_owned();
        let mut out: Vec<String> = Vec::new();
        for finding in &check.findings {
            out.push(finding.told(&finding.message, None, quote));
        }
        if check.finding_count > check.findings.len() {
            let more = check.finding_count - check.findings.len();
            out.push(format!("{more} more are not listed."));
        }
        for finding in &check.not_evaluated {
            let told = finding.told(&finding.message, None, quote);
            out.push(format!("not evaluated: {told}"));
        }
        if check.not_evaluated_count > check.not_evaluated.len() {
            let more = check.not_evaluated_count - check.not_evaluated.len();
            out.push(format!("not evaluated: {more} more are not listed."));
        }
        out.join("\n")
    }

    /// A test for each check. One that is not met is a failure, one that could not be evaluated
    /// an error, and one that only warns a test that passed with its findings as its output.
    pub fn junit(&self) -> String {
        let of_level = |c: &&CheckResult| c.level == Level::Fail;
        let count = |status| {
            let checks = self.checks.iter().filter(of_level);
            checks.filter(|c| c.status == status).count()
        };
        let totals = format!(
            "tests=\"{}\" failures=\"{}\" errors=\"{}\"",
            self.checks.len(),
            count(Status::Fail),
            count(Status::NotEvaluated)
        );
        let mut out = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites name=\"OxideMerge\" {totals}>\n  <testsuite name=\"{}\" {totals} skipped=\"0\">\n    <properties>\n",
            esc(&self.policy)
        );
        let mut properties = vec![("tool".to_owned(), self.tool.clone())];
        properties.push(("comparison".into(), self.compared()));
        let sides = [
            ("left", &self.comparison.left),
            ("right", &self.comparison.right),
        ];
        for (name, side) in sides {
            properties.push((format!("{name}.fingerprint"), side.fingerprint.clone()));
        }
        for file in &self.files {
            properties.push((format!("sha256.{}", file.name), file.sha256.clone()));
        }
        for (name, value) in properties {
            let (name, value) = (esc(&name), esc(&value));
            let _ = writeln!(out, "      <property name=\"{name}\" value=\"{value}\"/>");
        }
        out.push_str("    </properties>\n");
        for check in &self.checks {
            let _ = write!(
                out,
                "    <testcase classname=\"policy.{}\" name=\"{}\"",
                check.check.name(),
                esc(&check.name)
            );
            let tag = match (check.status, check.level) {
                (Status::Pass, _) => {
                    out.push_str("/>\n");
                    continue;
                }
                (Status::Fail, _) => "failure",
                (Status::NotEvaluated, Level::Fail) => "error",
                _ => "system-out",
            };
            let lines = Self::lines(check);
            let message = lines.lines().next().unwrap_or_default();
            let _ = match tag {
                "system-out" if check.findings.is_empty() => write!(out, ">\n      <system-out>"),
                "system-out" => write!(out, ">\n      <system-out>warning: "),
                _ => write!(
                    out,
                    ">\n      <{tag} type=\"policy.{}\" message=\"{}\">",
                    check.check.name(),
                    esc(message)
                ),
            };
            let _ = writeln!(out, "{}</{tag}>\n    </testcase>", esc(&lines));
        }
        out.push_str("  </testsuite>\n</testsuites>\n");
        out
    }

    pub fn html(&self) -> String {
        let mut page = crate::core::html_page::Page::new("Policy check");
        page.heading(&self.policy);
        page.outcome(&self.headline());
        page.list(&[self.compared()]);
        let checks = self.checks.iter().map(|c| {
            vec![
                c.name.clone(),
                c.status.english().to_owned(),
                c.examined.to_string(),
                c.finding_count.to_string(),
            ]
        });
        let heads = ["Check", "Result", "Looked at", "Findings"];
        page.table("Checks", &heads, checks.collect(), 0);
        let opt = |v: &Option<String>| v.clone().unwrap_or_default();
        let row = |f: &Finding| {
            let line = f.line.map(|n| format!(":{n}")).unwrap_or_default();
            let to = f.renamed_to.as_ref().map(|to| format!(": {to}"));
            vec![
                format!("{}{line}", f.path),
                opt(&f.field),
                format!("{}{}", f.message, to.unwrap_or_default()),
                opt(&f.left),
                opt(&f.right),
                opt(&f.detail),
            ]
        };
        let heads = ["File", "Place", "Finding", "Left", "Right", "Detail"];
        for check in &self.checks {
            let rows = check.findings.iter().map(row).collect();
            let more = check.finding_count - check.findings.len();
            page.table(&check.name, &heads, rows, more);
            let rows = check.not_evaluated.iter().map(row).collect();
            let more = check.not_evaluated_count - check.not_evaluated.len();
            page.table(
                &format!("{}: not evaluated", check.name),
                &heads,
                rows,
                more,
            );
        }
        page.list(&self.notes);
        let files = self.files.iter();
        let files = files.map(|f| vec![f.name.clone(), f.sha256.clone()]);
        page.table("Files used", &["File", "SHA-256"], files.collect(), 0);
        page.list(std::slice::from_ref(&self.tool));
        page.finish()
    }
}

/// The outcome of a policy from those of its checks. A check that only warns never does more.
fn overall(checks: &[CheckResult]) -> Status {
    let has = |status| {
        let mut checks = checks.iter().filter(|c| c.level == Level::Fail);
        checks.any(|c| c.status == status)
    };
    if has(Status::Fail) {
        Status::Fail
    } else if has(Status::NotEvaluated) {
        Status::NotEvaluated
    } else if checks.iter().any(|c| c.status != Status::Pass) {
        Status::Warn
    } else {
        Status::Pass
    }
}

/// `text` as code in Markdown: fenced by more backticks than it has in a row.
fn code(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let fence = "`".repeat(longest + 1);
    match longest {
        0 => format!("{fence}{text}{fence}"),
        _ => format!("{fence} {text} {fence}"),
    }
}

/// `text` as itself in Markdown, without what would make it anything else.
fn plain(text: &str) -> String {
    let mut out = String::new();
    for c in text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
    {
        if c.is_ascii_punctuation() && !matches!(c, '.' | ',' | ':' | ';' | '\'' | '"' | '/' | '%')
        {
            out.push('\\');
        }
        out.push(c);
        // A name after it would be told of the post.
        if c == '@' {
            out.push('\u{200b}');
        }
    }
    out
}
