//! Safe merge: telling a draft from a finished merge, independent of the window.
//!
//! A 3-way merge result may be saved at any time. It is *finalized* only when it is saved with
//! no conflict left open, no conflict markers in it, and the files it was merged from unchanged
//! since they were opened. Anything else saved is a *draft*: it is written where asked, but it
//! is never reported to a version-control tool as a resolved merge.
//!
//! The record of which results were finalized is kept for the life of the program, by the
//! result file and the digest of what was written, so a result written to again afterwards (by
//! a draft, or by another program) no longer counts.

use super::fsutil::hex;
use super::semantic::profile::SchemaRule;
use super::semantic::schema::{self, SchemaReport, Status};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// A file as it was when the merge opened it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fingerprint {
    pub path: PathBuf,
    /// None when it was not there.
    pub digest: Option<[u8; 32]>,
    /// left, base, right, or input when that is not known.
    pub role: &'static str,
}

impl Fingerprint {
    pub fn with_role(path: &Path, role: &'static str) -> Fingerprint {
        Fingerprint {
            path: path.to_path_buf(),
            digest: super::vcs::file_digest(path),
            role,
        }
    }

    /// The same file as it is now.
    pub fn again(&self) -> Fingerprint {
        Fingerprint::with_role(&self.path, self.role)
    }

    /// Whether the file is no longer as it was.
    pub fn changed(&self) -> bool {
        super::vcs::file_digest(&self.path) != self.digest
    }
}

/// The inputs of a merge: left, base and right, as far as they are files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sources {
    pub inputs: Vec<Fingerprint>,
}

impl Sources {
    /// Left, base and right when there are three, in that order; otherwise unnamed inputs.
    pub fn capture<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Sources {
        let paths: Vec<&Path> = paths.into_iter().collect();
        const ROLES: [&str; 3] = ["left", "base", "right"];
        let three = paths.len() == 3;
        Sources {
            inputs: paths
                .iter()
                .enumerate()
                .map(|(i, p)| Fingerprint::with_role(p, if three { ROLES[i] } else { "input" }))
                .collect(),
        }
    }

    /// Each input with its role.
    pub fn capture_roles<'a>(
        inputs: impl IntoIterator<Item = (&'static str, &'a Path)>,
    ) -> Sources {
        Sources {
            inputs: inputs
                .into_iter()
                .map(|(role, p)| Fingerprint::with_role(p, role))
                .collect(),
        }
    }

    /// An intentional write to `path` is the new input, not a foreign change.
    pub fn refresh_input(&mut self, path: &Path) {
        for f in &mut self.inputs {
            if same_file(&f.path, path) {
                *f = f.again();
            }
        }
    }

    /// The inputs changed or removed since they were captured.
    pub fn stale(&self) -> Vec<PathBuf> {
        self.inputs
            .iter()
            .filter(|f| f.changed())
            .map(|f| f.path.clone())
            .collect()
    }

    /// Whether writing to `dest` would replace one of the inputs: the same file reached by
    /// another name, a link or another spelling of its case included.
    pub fn overwritten_by(&self, dest: &Path) -> Option<&Path> {
        self.inputs
            .iter()
            .find(|f| same_file(&f.path, dest))
            .map(|f| f.path.as_path())
    }
}

/// Whether `a` and `b` name the same existing file, also as two hard links do.
pub fn same_file(a: &Path, b: &Path) -> bool {
    super::fsutil::same_file(a, b)
}

/// What the merge session is, for the merge bar and the evidence report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Opened, nothing changed yet.
    #[default]
    Pristine,
    /// Saved while conflicts, markers or changed inputs remained.
    DraftSaved,
    /// Saved with every conflict resolved, from unchanged inputs.
    Finalized,
}

/// Why a result cannot be finalized.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Blocker {
    /// Conflicts not yet resolved.
    Unresolved(usize),
    /// Lines that look like conflict markers.
    Markers,
    /// Inputs changed since the merge opened them.
    StaleInputs(Vec<PathBuf>),
    /// The result does not parse as the format of its file.
    InvalidSyntax { format: &'static str, error: String },
    /// The result does not meet the schema it has to, or could not be checked against it.
    Schema { status: Status, error: String },
}

/// Whether `lines` hold a conflict marker block: a `<<<<<<<` line and a `>>>>>>>` line after
/// it, as Git, Subversion and Mercurial write them.
pub fn has_markers(lines: &[String]) -> bool {
    let start = lines.iter().position(|l| l.starts_with("<<<<<<<"));
    start.is_some_and(|s| lines[s + 1..].iter().any(|l| l.starts_with(">>>>>>>")))
}

/// What keeps a result written to `dest` from being finalized: [`blockers`], a result that
/// does not parse as the structured format `dest` names, and one that does not meet `schema`
/// when that is required.
pub fn blockers_for(
    conflicts: usize,
    lines: &[String],
    text: &str,
    dest: Option<&Path>,
    sources: &Sources,
    schema: Option<&SchemaRule>,
) -> Vec<Blocker> {
    // An advisory schema keeps nothing back: it is left to Verify result.
    let schema = schema.filter(|rule| rule.required);
    let mut out = blockers(conflicts, lines, sources);
    let path = syntax_path(dest, sources);
    content_blockers(
        &check_syntax(path, text),
        check_schema(schema, path, text).as_ref(),
        &mut out,
    );
    out
}

fn content_blockers(syntax: &Syntax, schema: Option<&SchemaReport>, out: &mut Vec<Blocker>) {
    if let Syntax::Invalid { format, error } = syntax {
        // The schema cannot be checked either then, for the same reason.
        out.push(Blocker::InvalidSyntax {
            format,
            error: error.clone(),
        });
        return;
    }
    let Some(report) = schema.filter(|report| report.schema.required) else {
        return;
    };
    let failed = report.files.iter().find_map(|f| f.validation.first());
    if let Some(error) = failed {
        out.push(Blocker::Schema {
            status: report.status(),
            error,
        });
    }
}

/// What `schema` says of a result: nothing when there is none, or for a file that is not JSON,
/// YAML or TOML. `path` names the format, if the rule does not.
pub fn check_schema(
    schema: Option<&SchemaRule>,
    path: Option<&Path>,
    text: &str,
) -> Option<SchemaReport> {
    use super::semantic::Format;
    let rule = schema?;
    let named = || match path.and_then(format_of)? {
        "json" => Some(Format::Json),
        "toml" => Some(Format::Toml),
        "yaml" => Some(Format::Yaml),
        _ => None,
    };
    let format = rule.format.or_else(named)?;
    let text = text.trim_start_matches('\u{feff}');
    // Comments are allowed as in the check of the syntax; what is left stays on its line.
    let plain = (format == Format::Json
        && serde_json::from_str::<serde::de::IgnoredAny>(text).is_err())
    .then(|| without_json_comments(text));
    let text = plain.as_deref().unwrap_or(text);
    Some(schema::check(rule, &[("result", text)], format))
}

/// What keeps a result from being finalized: none when it may be.
pub fn blockers(conflicts: usize, lines: &[String], sources: &Sources) -> Vec<Blocker> {
    let mut out = Vec::new();
    if conflicts > 0 {
        out.push(Blocker::Unresolved(conflicts));
    }
    if has_markers(lines) {
        out.push(Blocker::Markers);
    }
    let stale = sources.stale();
    if !stale.is_empty() {
        out.push(Blocker::StaleInputs(stale));
    }
    out
}

/// Where a merge session stands, as the merge bar names it: worked out from what was last
/// saved, whether the result changed since, what still blocks it and the last verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Opened, nothing changed yet.
    Pristine,
    /// Changed, with no conflict open.
    Modified,
    /// Conflicts still open.
    Unresolved,
    /// Every conflict resolved, not saved yet.
    Resolved,
    /// The last verification of the result as it is found it invalid.
    ValidationFailed,
    /// An input changed since the merge opened it.
    StaleInputs,
    /// Saved as a draft, unchanged since.
    DraftSaved,
    /// Saved as a finished merge, unchanged since.
    Finalized,
}

impl Phase {
    /// The phase, from: what the last save made of the result, whether it changed since,
    /// its conflicts, whether an input changed, and whether the result as it is now failed
    /// its last verification.
    pub fn of(saved: State, modified: bool, p: Progress, stale: bool, failed: bool) -> Phase {
        if stale {
            Phase::StaleInputs
        } else if failed {
            Phase::ValidationFailed
        } else if !modified && saved == State::Finalized {
            Phase::Finalized
        } else if !modified && saved == State::DraftSaved {
            Phase::DraftSaved
        } else if p.unresolved > 0 {
            Phase::Unresolved
        } else if p.conflicts > 0 {
            // Marking a conflict resolved (or taking a side that was already in the result)
            // can leave the text unchanged. The bar still names that "all conflicts resolved".
            Phase::Resolved
        } else if modified {
            Phase::Modified
        } else {
            Phase::Pristine
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Phase::Pristine => "merge.phase_pristine",
            Phase::Modified => "merge.phase_modified",
            Phase::Unresolved => "merge.phase_unresolved",
            Phase::Resolved => "merge.phase_resolved",
            Phase::ValidationFailed => "merge.phase_validation_failed",
            Phase::StaleInputs => "merge.phase_stale",
            Phase::DraftSaved => "merge.phase_draft",
            Phase::Finalized => "merge.phase_finalized",
        }
    }
}

/// How the conflicts of a merge were dealt with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Progress {
    /// Conflicts the merge had: those found when it opened, or more if edits made some.
    pub conflicts: usize,
    /// Still open.
    pub unresolved: usize,
    /// Resolved by hand: taking a side or both, editing, or marking resolved.
    pub manual: usize,
    /// Changes of one side only, applied by *Auto-merge* without a decision.
    pub automatic: usize,
}

impl Progress {
    /// From the conflicts found when the merge opened (`opened`), those open now and the
    /// changes applied automatically.
    pub fn of(opened: usize, unresolved: usize, automatic: usize) -> Progress {
        let conflicts = opened.max(unresolved);
        Progress {
            conflicts,
            unresolved,
            manual: conflicts - unresolved,
            automatic,
        }
    }
}

/// What the syntax of a result was found to be.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Syntax {
    /// Not a format checked here.
    NotChecked,
    /// It parses as `format`. That says nothing of whether it does what it should.
    Valid { format: &'static str },
    /// It does not parse as `format`.
    Invalid { format: &'static str, error: String },
}

/// The structured format a file is checked as, by its extension.
pub fn format_of(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "json" | "jsonc" | "geojson" | "har" | "ipynb" => "json",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "xml" | "svg" | "xaml" | "xsd" | "xsl" | "xslt" | "plist" | "csproj" | "vbproj"
        | "fsproj" | "props" | "targets" | "resx" | "config" | "wsdl" | "pom" => "xml",
        _ => return None,
    })
}

/// Path whose extension names the format to check: the destination when it has one, otherwise
/// an input (Perforce writes the result as `tmp.…` / `t…t…t….tmp`).
fn syntax_path<'a>(dest: Option<&'a Path>, sources: &'a Sources) -> Option<&'a Path> {
    let inputs = sources.inputs.iter().map(|f| f.path.as_path());
    naming_format(dest.into_iter().chain(inputs)).or(dest)
}

/// The first of `paths` whose extension names a structured format.
pub fn naming_format<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Option<&'a Path> {
    paths.into_iter().find(|path| format_of(path).is_some())
}

/// Whether `text` parses as the format its file's extension names: a check of syntax only.
pub fn check_syntax(path: Option<&Path>, text: &str) -> Syntax {
    let Some(format) = path.and_then(format_of) else {
        return Syntax::NotChecked;
    };
    let text = text.trim_start_matches('\u{feff}');
    let error = match format {
        // Comments and trailing commas are allowed, as in tsconfig.json or VS Code's
        // settings.json: plain JSON readers of those files accept them too.
        "json" => serde_json::from_str::<serde::de::IgnoredAny>(text)
            .err()
            .filter(|_| {
                serde_json::from_str::<serde::de::IgnoredAny>(&without_json_comments(text)).is_err()
            })
            .map(|e| e.to_string()),
        "toml" => toml::de::DeTable::parse(text).err().map(|e| e.to_string()),
        "yaml" => yaml_rust::YamlLoader::load_from_str(text)
            .err()
            .map(|e| e.to_string()),
        _ => xml_error(text),
    };
    match error {
        None => Syntax::Valid { format },
        Some(error) => Syntax::Invalid {
            format,
            error: error.lines().next().unwrap_or_default().to_string(),
        },
    }
}

/// `text` with its `//` and `/* */` comments and its trailing commas blanked out, strings
/// left as they are, so a JSON with comments parses as JSON. Positions are kept: what is taken
/// out becomes spaces.
fn without_json_comments(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = b.to_vec();
    // Each byte outside a string, as `f` takes it: `out` is changed only there.
    let outside = |bytes: &[u8], mut f: Box<dyn FnMut(usize) -> usize + '_>| {
        let (mut i, mut in_str) = (0, false);
        while i < bytes.len() {
            if in_str {
                match bytes[i] {
                    b'\\' => i += 1,
                    b'"' => in_str = false,
                    _ => {}
                }
                i += 1;
            } else if bytes[i] == b'"' {
                in_str = true;
                i += 1;
            } else {
                i = f(i);
            }
        }
    };
    // Comments, first: blanked, line ends kept.
    let mut blanked = Vec::new();
    outside(
        b,
        Box::new(|i| match (b[i], b.get(i + 1)) {
            (b'/', Some(b'/')) => {
                // Classic Mac and some Windows editors end a line with `\r` only.
                let end = b[i..]
                    .iter()
                    .position(|&c| c == b'\n' || c == b'\r')
                    .map_or(b.len(), |n| i + n);
                blanked.push(i..end);
                end
            }
            (b'/', Some(b'*')) => {
                let end = b[i + 2..]
                    .windows(2)
                    .position(|w| w == b"*/")
                    .map_or(b.len(), |n| i + 2 + n + 2);
                blanked.push(i..end);
                end
            }
            _ => i + 1,
        }),
    );
    for range in blanked {
        for c in &mut out[range] {
            if *c != b'\n' && *c != b'\r' {
                *c = b' ';
            }
        }
    }
    // Then a comma with only blanks between it and `}` or `]`.
    let plain = out.clone();
    let mut commas = Vec::new();
    outside(
        &plain,
        Box::new(|i| {
            if plain[i] == b',' {
                let next = plain[i + 1..].iter().find(|c| !c.is_ascii_whitespace());
                if matches!(next, Some(b'}' | b']')) {
                    commas.push(i);
                }
            }
            i + 1
        }),
    );
    for i in commas {
        out[i] = b' ';
    }
    String::from_utf8(out).unwrap_or_default()
}

/// Why `text` is not well-formed XML: one root element, every element closed in order.
fn xml_error(text: &str) -> Option<String> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(text);
    let (mut depth, mut roots) = (0usize, 0usize);
    loop {
        match reader.read_event() {
            Ok(Event::Start(_)) => {
                if depth == 0 {
                    roots += 1;
                }
                depth += 1;
            }
            Ok(Event::Empty(_)) if depth == 0 => roots += 1,
            Ok(Event::End(_)) => depth = depth.saturating_sub(1),
            Ok(Event::Text(t)) if depth == 0 && !t.as_ref().trim().is_empty() => {
                return Some(format!(
                    "text outside the root element at byte {}",
                    reader.buffer_position()
                ));
            }
            // CDATA and entity references are character data, not Misc (comment / PI / S).
            Ok(Event::CData(_)) if depth == 0 => {
                return Some(format!(
                    "text outside the root element at byte {}",
                    reader.buffer_position()
                ));
            }
            Ok(Event::GeneralRef(_)) if depth == 0 => {
                return Some(format!(
                    "text outside the root element at byte {}",
                    reader.buffer_position()
                ));
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => {
                return Some(format!("{e} at byte {}", reader.error_position()));
            }
        }
    }
    match (depth, roots) {
        (0, 1) => None,
        (0, 0) => Some("no root element".into()),
        (0, _) => Some("more than one root element".into()),
        _ => Some("an element is not closed".into()),
    }
}

/// What *Verify result* found of the result as it is, unsaved edits included.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Verification {
    /// What keeps it from being finalized; none when nothing does.
    #[serde(serialize_with = "blocker_names")]
    pub blockers: Vec<Blocker>,
    pub syntax: Syntax,
    /// What the schema of the compare rules says of it, when they name one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema: Option<SchemaReport>,
    /// Changes of one side, or the same on both, that the result lacks. They do not keep it
    /// from being finalized: leaving them out can be meant.
    pub missing_changes: usize,
    /// SHA-256 of the result as verified, encoded as it would be saved.
    pub digest: String,
}

fn blocker_names<S: serde::Serializer>(b: &[Blocker], s: S) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeSeq;
    let mut seq = s.serialize_seq(Some(b.len()))?;
    for b in b {
        seq.serialize_element(&match b {
            Blocker::Unresolved(n) => format!("unresolved_conflicts:{n}"),
            Blocker::Markers => "conflict_markers".to_string(),
            Blocker::StaleInputs(p) => format!("stale_inputs:{}", p.len()),
            Blocker::InvalidSyntax { format, .. } => format!("invalid_syntax:{format}"),
            Blocker::Schema { status, .. } => match status {
                Status::NoSchema => "schema_unavailable".to_string(),
                Status::Incomplete => "schema_check_incomplete".to_string(),
                _ => "schema_not_met".to_string(),
            },
        })?;
    }
    seq.end()
}

impl Verification {
    /// Whether the result failed: an invalid syntax, or a blocker other than open conflicts,
    /// which a draft may well have.
    pub fn failed(&self) -> bool {
        matches!(self.syntax, Syntax::Invalid { .. })
            || self
                .blockers
                .iter()
                .any(|b| !matches!(b, Blocker::Unresolved(_)))
    }

    pub fn passed(&self) -> bool {
        self.blockers.is_empty()
            && self.missing_changes == 0
            && self
                .schema
                .as_ref()
                .is_none_or(|s| s.status() == Status::Valid)
            && !matches!(self.syntax, Syntax::Invalid { .. })
    }
}

/// Verifies a result: `bytes` is it encoded as it would be saved, `lines` its lines.
pub fn verify(
    conflicts: usize,
    lines: &[String],
    bytes: &[u8],
    text: &str,
    destination: Option<&Path>,
    sources: &Sources,
    schema: Option<&SchemaRule>,
) -> Verification {
    let path = syntax_path(destination, sources);
    let syntax = check_syntax(path, text);
    let schema = check_schema(schema, path, text);
    let mut blockers = blockers(conflicts, lines, sources);
    content_blockers(&syntax, schema.as_ref(), &mut blockers);
    Verification {
        blockers,
        syntax,
        schema,
        missing_changes: 0,
        digest: hex(&sha256(bytes)),
    }
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).into()
}

/// One input of a merge in the evidence report.
#[derive(Clone, Debug, serde::Serialize)]
pub struct EvidenceInput {
    /// left, base or right.
    pub role: &'static str,
    pub path: String,
    /// SHA-256 when the merge opened it; none when it was not there.
    pub sha256_opened: Option<String>,
    /// SHA-256 now; none when it is gone.
    pub sha256_now: Option<String>,
}

/// What a merge did and how far it can be trusted, for review or an audit trail.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Evidence {
    pub version: u32,
    pub tool: String,
    pub phase: Phase,
    pub destination: Option<String>,
    /// The result is to be written over this input.
    pub destination_is_input: bool,
    pub inputs: Vec<EvidenceInput>,
    pub progress: Progress,
    pub verification: Verification,
    /// SHA-256 of the destination file as it is on disk; none when it is not there.
    pub destination_sha256: Option<String>,
    /// Whether the result in the window is what the destination holds.
    pub saved: bool,
    pub paths_redacted: bool,
    pub limitations: Vec<&'static str>,
}

/// What [`evidence`] reports.
pub struct EvidenceOf<'a> {
    pub phase: Phase,
    pub sources: &'a Sources,
    pub destination: Option<&'a Path>,
    pub progress: Progress,
    pub verification: Verification,
    pub redact: bool,
}

/// The evidence report of a merge. With `redact`, every path is reduced to its file name, and
/// what a schema says of a value, which may quote it, is left out.
pub fn evidence(mut of: EvidenceOf) -> Evidence {
    if let (true, Some(report)) = (of.redact, &mut of.verification.schema) {
        report.schema.file = report.schema.file.file_name().unwrap_or_default().into();
        for file in &mut report.files {
            for finding in &mut file.validation.findings {
                finding.message = "(hidden)".into();
            }
            for why in &mut file.validation.not_checked {
                *why = "(hidden)".into();
            }
        }
    }
    let show = |p: &Path| {
        if of.redact {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        } else {
            p.display().to_string()
        }
    };
    let inputs = of
        .sources
        .inputs
        .iter()
        .map(|f| EvidenceInput {
            role: f.role,
            path: show(&f.path),
            sha256_opened: f.digest.map(|d| hex(&d)),
            sha256_now: super::vcs::file_digest(&f.path).map(|d| hex(&d)),
        })
        .collect();
    let destination_sha256 = of
        .destination
        .and_then(super::vcs::file_digest)
        .map(|d| hex(&d));
    Evidence {
        version: 1,
        tool: format!("OxideMerge {}", env!("CARGO_PKG_VERSION")),
        phase: of.phase,
        destination: of.destination.map(show),
        destination_is_input: of
            .destination
            .is_some_and(|d| of.sources.overwritten_by(d).is_some()),
        inputs,
        progress: of.progress,
        saved: destination_sha256.as_deref() == Some(of.verification.digest.as_str()),
        verification: of.verification,
        destination_sha256,
        paths_redacted: of.redact,
        limitations: vec![
            "A syntax check shows the result parses; it does not show that it builds, runs or means what was intended.",
            "Conflicts resolved by hand are counted, not judged: review them.",
            "Input digests are of the files on disk; content supplied otherwise (a pipe, a revision) is not rechecked.",
        ],
    }
}

/// The results finalized in this run of the program, with the digest of what was written.
static FINALIZED: Mutex<Option<HashMap<PathBuf, [u8; 32]>>> = Mutex::new(None);

fn key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Records what saving the result at `path` made of it: finalized, or a draft.
pub fn record_save(path: &Path, finalized: bool) {
    let mut map = FINALIZED.lock().unwrap_or_else(|e| e.into_inner());
    let map = map.get_or_insert_with(HashMap::new);
    match (finalized, super::vcs::file_digest(path)) {
        (true, Some(digest)) => {
            map.insert(key(path), digest);
        }
        _ => {
            map.remove(&key(path));
        }
    }
}

/// Whether the result at `path` was finalized in this run and still holds what was written.
pub fn is_finalized(path: &Path) -> bool {
    let map = FINALIZED.lock().unwrap_or_else(|e| e.into_inner());
    map.as_ref()
        .and_then(|m| m.get(&key(path)))
        .is_some_and(|d| super::vcs::file_digest(path).as_ref() == Some(d))
}

/// The exit code a version-control tool that started this merge is given: 0 when the result
/// was finalized, 1 otherwise (left unresolved, saved as a draft, or written to since).
pub fn external_exit_code(result: &Path) -> u8 {
    u8::from(!is_finalized(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_string).collect()
    }

    #[test]
    fn markers_need_both_ends_in_order() {
        assert!(has_markers(&lines(
            "a\n<<<<<<< ours\nx\n=======\ny\n>>>>>>> theirs\n"
        )));
        assert!(!has_markers(&lines(">>>>>>> theirs\n<<<<<<< ours\n")));
        assert!(!has_markers(&lines("a\n======= heading underline\nb\n")));
        assert!(!has_markers(&lines("<<<<<<< only the start\n")));
    }

    #[test]
    fn hard_links_and_other_spellings_are_the_same_file() {
        let dir = tempfile::tempdir().unwrap();
        let [one, two, other] = ["one.txt", "two.txt", "other.txt"].map(|n| dir.path().join(n));
        std::fs::write(&one, "a\n").unwrap();
        std::fs::write(&other, "a\n").unwrap();
        std::fs::hard_link(&one, &two).unwrap();
        assert!(same_file(&one, &two));
        assert!(same_file(&one, &dir.path().join(".").join("one.txt")));
        assert!(!same_file(&one, &other));
        assert!(!same_file(&one, &dir.path().join("gone.txt")));
    }

    /// A result can go to a pipe, and opening one to look at it would wait for a writer.
    #[cfg(unix)]
    #[test]
    fn a_pipe_as_the_result_is_told_from_the_inputs_without_waiting() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let (input, pipe) = (dir.path().join("in.txt"), dir.path().join("pipe"));
        std::fs::write(&input, "a\n").unwrap();
        let name = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
        // SAFETY: `name` is NUL-terminated.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let (done, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let sources = Sources::capture([input.as_path()]);
            let _ = done.send((
                sources.overwritten_by(&pipe).is_some(),
                same_file(&pipe, &pipe),
            ));
        });
        let told = told.recv_timeout(std::time::Duration::from_secs(20));
        assert_eq!(told, Ok((false, true)));
    }

    #[test]
    fn a_result_is_blocked_by_conflicts_markers_and_changed_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("left.txt");
        std::fs::write(&input, "a\n").unwrap();
        let sources = Sources::capture([input.as_path()]);
        assert!(blockers(0, &lines("ok\n"), &sources).is_empty());
        assert_eq!(
            blockers(2, &lines("ok\n"), &sources),
            [Blocker::Unresolved(2)]
        );
        assert_eq!(
            blockers(0, &lines("<<<<<<< a\n>>>>>>> b\n"), &sources),
            [Blocker::Markers]
        );
        std::fs::write(&input, "changed\n").unwrap();
        assert_eq!(
            blockers(0, &lines("ok\n"), &sources),
            [Blocker::StaleInputs(vec![input.clone()])]
        );
        std::fs::remove_file(&input).unwrap();
        assert_eq!(sources.stale(), [input]);
    }

    #[test]
    fn writing_over_an_input_is_noticed_through_another_name() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("base.txt");
        std::fs::write(&base, "a\n").unwrap();
        let sources = Sources::capture([base.as_path()]);
        let other = dir.path().join("sub").join("..").join("base.txt");
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        assert!(sources.overwritten_by(&other).is_some());
        assert!(sources
            .overwritten_by(&dir.path().join("out.txt"))
            .is_none());
    }

    #[test]
    fn the_phase_follows_saves_edits_conflicts_inputs_and_verification() {
        use Phase::*;
        let open = |n| Progress::of(2, n, 0);
        let none = Progress::of(0, 0, 0);
        assert_eq!(
            Phase::of(State::Pristine, false, open(2), false, false),
            Unresolved
        );
        assert_eq!(
            Phase::of(State::Pristine, false, none, false, false),
            Pristine
        );
        assert_eq!(
            Phase::of(State::Pristine, true, open(0), false, false),
            Resolved
        );
        // marking resolved without changing the result still leaves every conflict closed
        assert_eq!(
            Phase::of(State::Pristine, false, open(0), false, false),
            Resolved
        );
        assert_eq!(
            Phase::of(State::Pristine, true, none, false, false),
            Modified
        );
        assert_eq!(
            Phase::of(State::DraftSaved, false, open(1), false, false),
            DraftSaved
        );
        assert_eq!(
            Phase::of(State::DraftSaved, true, open(1), false, false),
            Unresolved
        );
        assert_eq!(
            Phase::of(State::Finalized, false, open(0), false, false),
            Finalized
        );
        // an edit after finalizing makes it a result to save again
        assert_eq!(
            Phase::of(State::Finalized, true, open(0), false, false),
            Resolved
        );
        assert_eq!(
            Phase::of(State::Finalized, false, open(0), true, false),
            StaleInputs
        );
        assert_eq!(
            Phase::of(State::Pristine, true, open(0), false, true),
            ValidationFailed
        );
    }

    #[test]
    fn progress_counts_conflicts_resolved_by_hand_and_reopened() {
        let p = Progress::of(3, 1, 5);
        assert_eq!(
            (p.conflicts, p.unresolved, p.manual, p.automatic),
            (3, 1, 2, 5)
        );
        // undoing a resolution opens it again
        assert_eq!(Progress::of(3, 3, 5).manual, 0);
        // edits that make a new conflict count it
        assert_eq!(Progress::of(3, 4, 0).conflicts, 4);
    }

    #[test]
    fn json_with_comments_and_trailing_commas_is_valid_but_broken_json_is_not() {
        let tsconfig = Path::new("tsconfig.json");
        let text =
            "{\n  // options\n  \"a\": \"http://x/*y*/\", /* more */\n  \"b\": [1, 2,],\n}\n";
        assert!(matches!(
            check_syntax(Some(tsconfig), text),
            Syntax::Valid { .. }
        ));
        // a string keeps its slashes and commas
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&without_json_comments(text)).unwrap()["a"],
            "http://x/*y*/"
        );
        for bad in ["{\"a\": }", "{\"a\": 1 // open\n", "[1,,2]", "{\"a\" 1}"] {
            assert!(
                matches!(check_syntax(Some(tsconfig), bad), Syntax::Invalid { .. }),
                "{bad}"
            );
        }
        // a line comment ends at `\r` too, so a CR-only file is not swallowed
        let cr = "{\r  // options\r  \"a\": 1\r}\r";
        assert!(matches!(
            check_syntax(Some(tsconfig), cr),
            Syntax::Valid { .. }
        ));
    }

    #[test]
    fn syntax_is_checked_by_extension_only_for_structured_formats() {
        let p = |n: &str| Some(std::path::PathBuf::from(n));
        let check = |n: &str, t: &str| check_syntax(p(n).as_deref(), t);
        assert_eq!(
            check("a.json", "{\"a\": [1, 2]}"),
            Syntax::Valid { format: "json" }
        );
        assert!(matches!(
            check("a.json", "{\"a\": [1, 2}"),
            Syntax::Invalid { format: "json", .. }
        ));
        assert_eq!(
            check("Cargo.toml", "[a]\nb = 1\n"),
            Syntax::Valid { format: "toml" }
        );
        assert!(matches!(check("a.toml", "[a\n"), Syntax::Invalid { .. }));
        assert_eq!(
            check("a.yml", "a:\n  - 1\n"),
            Syntax::Valid { format: "yaml" }
        );
        assert!(matches!(
            check("a.yaml", "a: [1, 2\n"),
            Syntax::Invalid { .. }
        ));
        assert_eq!(
            check("a.xml", "<?xml version=\"1.0\"?><a><b/></a>"),
            Syntax::Valid { format: "xml" }
        );
        assert!(matches!(
            check("a.xml", "<a><b></a>"),
            Syntax::Invalid { .. }
        ));
        assert!(matches!(
            check("a.xml", "<a></a><b/>"),
            Syntax::Invalid { .. }
        ));
        assert!(matches!(
            check("a.xml", "<![CDATA[x]]><a/>"),
            Syntax::Invalid { .. }
        ));
        assert!(matches!(
            check("a.xml", "&amp;<a/>"),
            Syntax::Invalid { .. }
        ));
        assert!(matches!(check("a.svg", "<a>"), Syntax::Invalid { .. }));
        assert_eq!(check("a.rs", "fn {"), Syntax::NotChecked);
        assert_eq!(check_syntax(None, "{"), Syntax::NotChecked);
    }

    #[test]
    fn a_result_that_does_not_parse_cannot_be_finalized() {
        let sources = Sources::default();
        let dest = std::path::PathBuf::from("settings.json");
        let ok = "{\"a\": 1}";
        assert!(blockers_for(0, &lines(ok), ok, Some(&dest), &sources, None).is_empty());
        let bad = "{\"a\": 1,, }";
        assert!(matches!(
            blockers_for(0, &lines(bad), bad, Some(&dest), &sources, None)[..],
            [Blocker::InvalidSyntax { format: "json", .. }]
        ));
        // a format not checked here is not held back
        let other = std::path::PathBuf::from("notes.txt");
        assert!(blockers_for(0, &lines(bad), bad, Some(&other), &sources, None).is_empty());
        // Perforce writes the result as a temp name: the workspace file's extension is used
        let yours = std::path::PathBuf::from("depot/settings.json");
        let p4_out = std::path::PathBuf::from("tmp.1234.0xabc.90");
        let sources = Sources::capture([
            yours.as_path(),
            Path::new("t1t2t3.tmp"),
            Path::new("t4t5t6.tmp"),
        ]);
        assert!(matches!(
            blockers_for(0, &lines(bad), bad, Some(&p4_out), &sources, None)[..],
            [Blocker::InvalidSyntax { format: "json", .. }]
        ));
    }

    #[test]
    fn evidence_reports_digests_counts_and_hides_paths_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        let [l, b, r] = ["left.json", "base.json", "right.json"].map(|n| dir.path().join(n));
        for p in [&l, &b, &r] {
            std::fs::write(p, "{}").unwrap();
        }
        let sources = Sources::capture([l.as_path(), b.as_path(), r.as_path()]);
        let text = "{\"merged\": true}";
        let lines = vec![text.to_string()];
        let v = verify(0, &lines, text.as_bytes(), text, Some(&b), &sources, None);
        assert!(v.passed());
        let e = evidence(EvidenceOf {
            phase: Phase::Resolved,
            sources: &sources,
            destination: Some(&b),
            progress: Progress::of(2, 0, 3),
            verification: v.clone(),
            redact: true,
        });
        assert!(e.destination_is_input);
        assert!(!e.saved, "the result is not on disk yet");
        assert_eq!(e.inputs[1].role, "base");
        assert_eq!(e.inputs[1].path, "base.json");
        assert_eq!(e.inputs[1].sha256_opened, e.inputs[1].sha256_now);
        let json = serde_json::to_string(&e).unwrap();
        assert!(!json.contains(&dir.path().display().to_string()), "{json}");
        assert!(
            json.contains("\"manual\":2") && json.contains("\"automatic\":3"),
            "{json}"
        );
        std::fs::write(&b, text).unwrap();
        let e = evidence(EvidenceOf {
            phase: Phase::Finalized,
            sources: &sources,
            destination: Some(&b),
            progress: Progress::of(2, 0, 3),
            verification: v,
            redact: false,
        });
        assert!(e.saved);
        assert_ne!(e.inputs[1].sha256_opened, e.inputs[1].sha256_now);
        assert!(serde_json::to_string(&e)
            .unwrap()
            .contains(&dir.path().display().to_string().replace('\\', "\\\\")));
    }

    #[test]
    fn only_a_finalized_result_still_as_written_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("merged.txt");
        assert_eq!(external_exit_code(&out), 1);
        std::fs::write(&out, "merged\n").unwrap();
        record_save(&out, true);
        assert_eq!(external_exit_code(&out), 0);
        // written to again by another program
        std::fs::write(&out, "edited\n").unwrap();
        assert_eq!(external_exit_code(&out), 1);
        // finalized again, then saved as a draft
        record_save(&out, true);
        assert_eq!(external_exit_code(&out), 0);
        std::fs::write(&out, "<<<<<<<\n>>>>>>>\n").unwrap();
        record_save(&out, false);
        assert_eq!(external_exit_code(&out), 1);
    }

    /// A result that parses may still not be what its schema asks for.
    #[test]
    fn a_required_schema_keeps_a_result_from_being_finalized() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.json");
        std::fs::write(&file, r#"{"required":["port"]}"#).unwrap();
        let sources = Sources::default();
        let dest = dir.path().join("out.json");
        let rule = |required| SchemaRule {
            format: None,
            file: file.clone(),
            required,
        };
        let check = |text: &str, dest: &Path, required| {
            let lines: Vec<String> = text.lines().map(String::from).collect();
            let rule = rule(required);
            let blockers = blockers_for(0, &lines, text, Some(dest), &sources, Some(&rule));
            let bytes = text.as_bytes();
            let v = verify(0, &lines, bytes, text, Some(dest), &sources, Some(&rule));
            assert_eq!(blockers, v.blockers);
            v
        };
        // Comments are allowed, as in the check of the syntax.
        let good = check("{\n// a\n\"port\": 1,}\n", &dest, true);
        assert!(good.passed() && !good.failed(), "{good:?}");
        let bad = check("{}", &dest, true);
        assert!(
            matches!(&bad.blockers[..], [Blocker::Schema { status: Status::Invalid, error }] if error.contains("missing port"))
        );
        assert!(bad.failed() && !bad.passed());
        let json = serde_json::to_string(&bad).unwrap();
        assert!(json.contains("schema_not_met"), "{json}");
        // An advisory one is told of and keeps nothing back.
        let told = check("{}", &dest, false);
        assert!(told.blockers.is_empty() && !told.failed() && !told.passed());
        // The syntax alone is named where that is what is wrong.
        let broken = check("{", &dest, true);
        assert!(matches!(
            broken.blockers[..],
            [Blocker::InvalidSyntax { .. }]
        ));
        // Other files have no schema.
        let text = check("{}", &dir.path().join("out.txt"), true);
        assert!(text.passed() && text.schema.is_none());
        let xml = check("<a/>", &dir.path().join("out.xml"), true);
        assert!(xml.passed() && xml.schema.is_none());
        // What cannot be checked is not taken as met.
        std::fs::write(&file, r#"{"$ref":"https://example.com/s"}"#).unwrap();
        let part = check("{}", &dest, true);
        let json = serde_json::to_string(&part).unwrap();
        assert!(json.contains("schema_check_incomplete"), "{json}");
        std::fs::remove_file(&file).unwrap();
        let gone = check("{}", &dest, true);
        let json = serde_json::to_string(&gone).unwrap();
        assert!(json.contains("schema_unavailable"), "{json}");
    }

    /// A report without paths names no folder, and none of the values that a schema refused.
    #[test]
    fn redacted_evidence_hides_what_a_schema_says_of_values() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.json");
        let schema = SchemaRule {
            format: None,
            file,
            required: false,
        };
        let sources = Sources::default();
        let text = r#"{"key":"hunter2-secret","other":1}"#;
        std::fs::write(&schema.file, r#"{"properties":{"key":{"const":"x"}}}"#).unwrap();
        let dest = dir.path().join("out.json");
        let report = |redact| {
            let lines = [text.to_owned()];
            let v = verify(
                0,
                &lines,
                text.as_bytes(),
                text,
                Some(&dest),
                &sources,
                Some(&schema),
            );
            serde_json::to_string(&evidence(EvidenceOf {
                phase: Phase::Resolved,
                sources: &sources,
                destination: Some(&dest),
                progress: Progress::default(),
                verification: v,
                redact,
            }))
            .unwrap()
        };
        assert!(report(false).contains("hunter2"));
        let hidden = report(true);
        let folder = dir.path().file_name().unwrap().to_str().unwrap();
        assert!(!hidden.contains("hunter2") && !hidden.contains(folder));
        assert!(hidden.contains("s.json") && hidden.contains("(hidden)"));
    }
}
