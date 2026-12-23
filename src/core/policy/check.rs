//! What a policy says of a comparison. A check that could not look at all that it is about is
//! not evaluated, unless what it did see already breaks it: it never passes.
use super::paths::Scope;
use super::report::{CheckResult, Finding, What};
use super::{Check, Kind, Loaded};
use crate::core::{
    analysis,
    baseline::{self, Capture, CapturedFile, Category, ReleaseChange, ReleaseSummary},
    decimal::Decimal,
    diff::{self, DiffOptions},
    merge_validation::{MergeValidationReport, ValidationSeverity, ValidationStatus},
    review_state::{self, Decision, Standing},
    semantic::{self, schema::is_secret, Format, Node},
    text,
};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// The decisions of a folder review, and the compare options that its fingerprints are for.
pub struct Review {
    pub entries: BTreeMap<String, Decision>,
    pub options: DiffOptions,
    /// The SHA-256 of the file it is from.
    pub sha256: Option<String>,
}

impl Review {
    pub fn load(path: &Path) -> Result<Review> {
        let name = || path.display().to_string();
        let review = crate::core::review::load(path).with_context(name)?;
        let bytes = std::fs::read(path).with_context(name)?;
        Ok(Review {
            entries: review.manifest.workspace.entries.clone(),
            options: review.manifest.options.clone(),
            sha256: Some(analysis::digest(&bytes)),
        })
    }
}

/// All that a policy is checked on.
pub struct Evidence<'a> {
    pub left: &'a Capture,
    pub right: &'a Capture,
    pub summary: &'a ReleaseSummary,
    pub review: Option<&'a Review>,
    pub merge: Option<&'a MergeValidationReport>,
}

/// A path whose file is not the same on both sides.
struct Changed<'a> {
    path: &'a str,
    files: [Option<&'a CapturedFile>; 2],
    /// Where the file went, for the old path of a move.
    renamed_to: Option<&'a str>,
}

impl Evidence<'_> {
    /// The changed paths, a move as one file gone and one new. With `bytes`, also those of files
    /// that only differ in what the rules of the policy ignore.
    fn changed(&self, bytes: bool) -> Vec<Changed<'_>> {
        let mut out = Vec::new();
        let about = |c: &&ReleaseChange| counts(c) || bytes && c.ignored_by_text_rules;
        for change in self.summary.changes.iter().filter(about) {
            let left = |path: &str| self.left.files.get(path);
            let right = self.right.files.get(&change.path);
            match &change.old_path {
                Some(old) => {
                    out.push(Changed {
                        path: old,
                        files: [left(old), None],
                        renamed_to: Some(&change.path),
                    });
                    out.push(Changed {
                        path: &change.path,
                        files: [None, right],
                        renamed_to: None,
                    });
                }
                None => out.push(Changed {
                    path: &change.path,
                    files: [left(&change.path), right],
                    renamed_to: None,
                }),
            }
        }
        out.sort_by_key(|c| c.path);
        out
    }

    /// What the check is about and nothing is known of: files and folders that were not read,
    /// and those that the filter of the policy leaves out though the check names them.
    fn unseen(&self, check: &Check, scope: &Scope) -> Vec<Finding> {
        let mut out: Vec<Finding> = Vec::new();
        for (side, path, reason) in &self.summary.excluded {
            // Never compared, and not a file of the project. What is below something is told of
            // further down.
            if baseline::is_git(path) || reason == baseline::BELOW {
                continue;
            }
            let out_of_scope = baseline::is_scope_exclusion(reason);
            // What is a file on the one side may be a folder on the other.
            let side = if side == "left" {
                self.left
            } else {
                self.right
            };
            let about = match side.unread.contains(path) {
                _ if out_of_scope && check.paths.is_empty() => false,
                true => scope.has(path),
                false => scope.may_have(path, side.directories.contains(path)),
            };
            if about && out.last().is_none_or(|last| last.path != *path) {
                out.push(if out_of_scope {
                    Finding::new(What::OutOfScope).at(path)
                } else {
                    Finding::new(What::NotRead)
                        .at(path)
                        .detail(&why_not_read(reason))
                });
            }
        }
        let told: BTreeSet<String> = out.iter().map(|finding| finding.path.clone()).collect();
        for file in baseline::hidden([self.left, self.right]) {
            if scope.has(file.path) && !told.contains(file.below) {
                let why = "the other side was not read there";
                out.push(Finding::new(What::NotRead).at(file.path).detail(why));
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out.dedup_by(|a, b| a.path == b.path);
        out
    }

    /// The paths of the check that no file has: most likely misspelled ones.
    fn nowhere(&self, check: &Check, scope: &Scope) -> Vec<Finding> {
        if check.optional {
            return Vec::new();
        }
        let found = |pattern: &super::paths::Pattern| {
            let mut files = self.left.files.keys().chain(self.right.files.keys());
            files.any(|path| pattern.matches(path))
                || self
                    .summary
                    .excluded
                    .iter()
                    .any(|(_, path, _)| pattern.matches(path))
        };
        let missing = scope.paths.iter().filter(|pattern| !found(pattern));
        missing
            .map(|pattern| Finding::new(What::NoSuchFile).at(&pattern.text))
            .collect()
    }
}

/// Why a file was not read, without its place on this machine and in the same words on every
/// system.
fn why_not_read(reason: &str) -> String {
    let code = reason
        .rsplit_once("(os error ")
        .and_then(|(_, code)| code.split(')').next()?.parse().ok());
    if let Some(code) = code {
        return std::io::Error::from_raw_os_error(code).kind().to_string();
    }
    if reason.starts_with("Link or special file") {
        "a link or a special file"
    } else if reason == baseline::NOT_COPIED {
        "a submodule, a link that leads out of the folder, or a name not valid here"
    } else if reason.starts_with("Not a regular file or exceeds") {
        "larger than 16 MiB, or not a regular file"
    } else if reason.contains("changed") || reason.contains("replaced") {
        "it changed while it was read"
    } else {
        "it could not be read"
    }
    .to_owned()
}

/// Why the structured file `change` is about cannot be read, where the comparison did not try: a
/// file that is new, or that is binary on a side.
fn not_understood(change: &ReleaseChange, evidence: &Evidence) -> Option<String> {
    let format = Format::of_extension(&text::extension(Path::new(&change.path)))?;
    if let Some(report) = &change.semantic {
        return report.errors.first().cloned();
    }
    let file = evidence.right.files.get(&change.path)?;
    if text::looks_binary(&file.bytes) {
        return Some("it has binary data".into());
    }
    let read = semantic::parse(&text::decode(&file.bytes, None).0, format);
    read.err().map(|e| format!("{e:#}"))
}

/// Whether a file differs, as the rules of the policy have it.
fn counts(change: &ReleaseChange) -> bool {
    // A file under another name is one that is gone, whatever else in it is ignored.
    !matches!(change.category, Category::Unchanged)
        && (!change.ignored_by_text_rules || change.old_path.is_some())
}

/// What a check found, and what it could not look at.
#[derive(Default)]
struct Found {
    findings: Vec<Finding>,
    missing: Vec<Finding>,
    /// How many files or other things it looked at.
    examined: usize,
    /// The findings only ask for a look, whatever the level of the check.
    only_warns: bool,
}

/// Every check of the policy, in its order.
pub fn all(loaded: &Loaded, evidence: &Evidence, cancel: &AtomicBool) -> Result<Vec<CheckResult>> {
    let checks = loaded.policy.checks.iter();
    checks
        .map(|check| {
            analysis::check_cancel(cancel)?;
            let scope = Scope::new(&check.paths, &check.except)?;
            let mut found = one(check, &scope, evidence, loaded, cancel)?;
            if check.check != Kind::Complete && check.check != Kind::MergeVerified {
                found.missing.extend(evidence.unseen(check, &scope));
            }
            found.missing.extend(evidence.nowhere(check, &scope));
            Ok(CheckResult::new(
                check,
                found.examined,
                found.findings,
                found.missing,
                found.only_warns,
            ))
        })
        .collect()
}

fn one(
    check: &Check,
    scope: &Scope,
    evidence: &Evidence,
    loaded: &Loaded,
    cancel: &AtomicBool,
) -> Result<Found> {
    Ok(match check.check {
        Kind::NoConflicts => no_conflicts(scope, evidence),
        Kind::NoAmbiguousMatches => no_ambiguous_matches(scope, evidence),
        Kind::Complete => complete(check, scope, evidence),
        Kind::Reviewed => reviewed(check, scope, evidence, cancel)?,
        Kind::NoDeletions => no_deletions(scope, evidence),
        Kind::MaxChangedFiles => max_changed_files(check.max.unwrap_or(0), scope, evidence),
        Kind::FieldLimits => field_limits(check, scope, evidence, cancel)?,
        Kind::TableLimits => table_limits(check, scope, evidence, &loaded.options, cancel)?,
        Kind::Schema => schema(check, scope, evidence, cancel)?,
        Kind::MergeVerified => merge_verified(evidence),
    })
}

fn no_conflicts(scope: &Scope, evidence: &Evidence) -> Found {
    let mut found = Found::default();
    for (path, file) in evidence.right.files.iter().filter(|(p, _)| scope.has(p)) {
        found.examined += 1;
        if text::looks_binary(&file.bytes) {
            continue;
        }
        let text = text::decode(&file.bytes, None).0;
        if let Some(line) = text::conflict_marker(&text) {
            let finding = Finding::new(What::ConflictMarkers).at(path).line(line + 1);
            found.findings.push(finding);
        }
    }
    for finding in evidence.merge.iter().flat_map(|m| &m.findings) {
        if finding.is_open_conflict() {
            let open = Finding::new(What::ConflictOpen).detail(&finding.message);
            found.findings.push(open);
        }
    }
    found
}

fn no_ambiguous_matches(scope: &Scope, evidence: &Evidence) -> Found {
    let mut found = Found::default();
    for change in evidence.summary.changes.iter().filter(|c| counts(c)) {
        if !scope.has(&change.path) {
            continue;
        }
        // Of a file that is new, or gone, nothing is paired.
        let old = change.old_path.as_ref().unwrap_or(&change.path);
        if evidence.left.files.contains_key(old) {
            if let Some(error) = not_understood(change, evidence) {
                let missing = Finding::new(What::NotUnderstood).at(&change.path);
                found.missing.push(missing.detail(&error));
            }
        }
        let Some(report) = &change.semantic else {
            continue;
        };
        found.examined += 1;
        for unsure in report.changes.iter().filter(|c| c.ambiguous) {
            let finding = Finding::new(What::Ambiguous).at(&change.path);
            found.findings.push(finding.field(&unsure.path));
        }
    }
    found
}

fn complete(check: &Check, scope: &Scope, evidence: &Evidence) -> Found {
    let files = evidence.summary.changes.iter();
    let mut found = Found {
        examined: files.filter(|c| scope.has(&c.path)).count(),
        ..Found::default()
    };
    // What the filter leaves out is not incomplete, but a path the check names is.
    for unseen in evidence.unseen(check, scope) {
        match unseen.what {
            What::OutOfScope => found.missing.push(unseen),
            _ => found.findings.push(unseen),
        }
    }
    for change in evidence.summary.changes.iter().filter(|c| counts(c)) {
        if !scope.has(&change.path) {
            continue;
        }
        if let Some(error) = not_understood(change, evidence) {
            let finding = Finding::new(What::NotUnderstood).at(&change.path);
            found.findings.push(finding.detail(&error));
        }
    }
    found
}

fn reviewed(
    check: &Check,
    scope: &Scope,
    evidence: &Evidence,
    cancel: &AtomicBool,
) -> Result<Found> {
    let mut found = Found::default();
    let Some(review) = evidence.review else {
        found.missing.push(Finding::new(What::NoReview));
        return Ok(found);
    };
    for change in evidence.changed(true) {
        if !scope.has(change.path) {
            continue;
        }
        analysis::check_cancel(cancel)?;
        found.examined += 1;
        let say = |what| Finding::new(what).at(change.path);
        let Some(decision) = review.entries.get(change.path) else {
            found.findings.push(say(What::NotReviewed));
            continue;
        };
        // A decision is for the bytes that were reviewed, whatever the review file says of it.
        let digests = change.files.map(|file| file.map(|f| f.digest.clone()));
        let now = review_state::fingerprint_digests(change.path, &digests, &review.options);
        if decision.stale || decision.fingerprint != now {
            found.findings.push(say(What::ReviewOutdated));
            continue;
        }
        match decision.standing() {
            Standing::Accepted => {}
            Standing::NeedsAction => {
                found.findings.push(say(What::NeedsAction));
                continue;
            }
            Standing::Remaining => {
                found.findings.push(say(What::NotReviewed));
                continue;
            }
        }
        if let ([Some(left), Some(right)], true) = (change.files, check.each_change) {
            if let Some((open, all)) = open_changes(change.path, [left, right], decision, review) {
                if open > 0 {
                    let counts = [("open", open.to_string()), ("all", all.to_string())];
                    found.findings.push(say(What::ChangesOpen).args(&counts));
                }
            }
        }
    }
    Ok(found)
}

/// How many changes of a text file have no accepted decision of their own, of how many; nothing
/// for a file that has no lines to decide on.
fn open_changes(
    path: &str,
    files: [&CapturedFile; 2],
    decision: &Decision,
    review: &Review,
) -> Option<(usize, usize)> {
    if files.iter().any(|file| text::looks_binary(&file.bytes)) {
        return None;
    }
    let docs = files.map(|f| text::doc_from_bytes(Some(path.into()), &f.bytes, None));
    let panes = [&docs[0].lines[..], &docs[1].lines[..]];
    let blocks = diff::compute(&panes, &review.options).blocks;
    let open = blocks.iter().filter(|block| {
        let id = review_state::hunk_id(&panes, block, &review.options);
        let own = decision.hunks.get(&id);
        !block.ignored && own.is_none_or(|own| own.standing() != Standing::Accepted)
    });
    Some((open.count(), blocks.iter().filter(|b| !b.ignored).count()))
}

fn no_deletions(scope: &Scope, evidence: &Evidence) -> Found {
    let left = evidence.left.files.keys();
    let mut found = Found {
        examined: left.filter(|path| scope.has(path)).count(),
        ..Found::default()
    };
    for change in evidence.changed(false) {
        if let ([Some(_), None], true) = (change.files, scope.has(change.path)) {
            let finding = match change.renamed_to {
                Some(to) => Finding::new(What::Renamed).renamed_to(to),
                None => Finding::new(What::Deleted),
            };
            found.findings.push(finding.at(change.path));
        }
    }
    found
}

fn max_changed_files(max: usize, scope: &Scope, evidence: &Evidence) -> Found {
    let changes = evidence.summary.changes.iter();
    let about = |c: &&ReleaseChange| {
        scope.has(&c.path) || c.old_path.as_ref().is_some_and(|old| scope.has(old))
    };
    let examined = changes.filter(|c| counts(c)).filter(about).count();
    let mut found = Found {
        examined,
        ..Found::default()
    };
    if examined > max {
        let counts = [("n", examined.to_string()), ("max", max.to_string())];
        let finding = Finding::new(What::TooManyChanged).args(&counts);
        found.findings.push(finding);
    }
    found
}

/// The files a check looks into: each as it is on the right, with the one it was on the left.
fn files<'a>(
    scope: &'a Scope,
    evidence: &'a Evidence,
) -> impl Iterator<Item = (&'a ReleaseChange, [Option<&'a CapturedFile>; 2])> {
    let changes = evidence.summary.changes.iter();
    let changes = changes
        .filter(|c| scope.has(&c.path) || c.old_path.as_ref().is_some_and(|old| scope.has(old)));
    changes.map(|c| {
        let left = evidence
            .left
            .files
            .get(c.old_path.as_ref().unwrap_or(&c.path));
        (c, [left, evidence.right.files.get(&c.path)])
    })
}

/// A number of a structured file, or what is in its place.
struct Number {
    value: Option<Decimal>,
    text: String,
    line: usize,
    start: usize,
    /// It is, by a name on the way to it, not to be told.
    secret: bool,
    /// What tells the elements of lists that it is in from others, from the innermost: all that
    /// is in them but the numbers sought.
    within: Vec<u64>,
}

/// `parts` as one number.
fn hash_of(parts: impl std::hash::Hash) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
    BuildHasherDefault::<DefaultHasher>::default().hash_one(parts)
}

/// All that is in a node, in no order.
fn content(node: &Node) -> u64 {
    let below = node
        .children
        .iter()
        .map(|(step, child)| part(step, child, content(child)));
    hash_of((&node.kind, &node.value, below.fold(0, u64::wrapping_add)))
}

/// What a child adds to the content of its node. The place of one in XML is only its number.
fn part(step: &str, child: &Node, content: u64) -> u64 {
    let blank = child
        .value
        .as_deref()
        .is_none_or(|text| text.trim().is_empty());
    match step.starts_with("/node()") {
        true if child.kind == "text" && blank => 0,
        true => hash_of(content),
        false => hash_of((step, content)),
    }
}

/// Whether an element of a list has gone in, out or elsewhere, so that the values of one place
/// are those of two elements: what is in the place on one side came from, or went to, another.
fn shifted(before: &BTreeMap<String, Number>, after: &BTreeMap<String, Number>) -> bool {
    type Numbers = BTreeMap<String, Number>;
    // The elements that are not in the same place on the other side.
    let elsewhere = |side: &Numbers, other: &Numbers| {
        let mut out = std::collections::BTreeSet::new();
        for (at, number) in side {
            let there = other.get(at).map_or(&[][..], |n| &n.within);
            let levels = number.within.iter().copied().enumerate();
            out.extend(levels.filter(|(level, id)| there.get(*level) != Some(id)));
        }
        out
    };
    let [gone, new] = [elsewhere(before, after), elsewhere(after, before)];
    // One that has no place on the other side alone is an addition at the end, or a removal.
    let paired = |side: &Numbers, other: &Numbers, moved: &std::collections::BTreeSet<_>| {
        side.iter()
            .filter(|(at, _)| other.contains_key(*at))
            .flat_map(|(_, number)| number.within.iter().copied().enumerate())
            .any(|element| moved.contains(&element))
    };
    let both = gone.intersection(&new).copied().collect();
    paired(before, after, &both) || paired(after, before, &both)
}

/// The numbers of an XML file by their order: the place of a node counts what is between the
/// elements too, so a line put in before it would make it another one.
fn in_order(found: BTreeMap<String, Number>) -> BTreeMap<String, Number> {
    let mut list: Vec<Number> = found.into_values().collect();
    list.sort_by_key(|number| number.start);
    let numbered = list.into_iter().enumerate();
    numbered
        .map(|(n, number)| (format!("{n:09}"), number))
        .collect()
}

/// Where the paths of `rules` lead to in `node`, which is `secret` when a name above it says so.
/// Returns what is in the node but for the numbers found.
fn numbers(
    rules: &mut semantic::profile::Rules,
    node: &Node,
    (at, secret): (&str, bool),
    reached: &semantic::profile::Reached,
    out: &mut Vec<(String, Number)>,
) -> u64 {
    let sought = rules.tolerance(&[reached]).is_some();
    // The place of an XML element has its number and not its name.
    let name = node.value.as_deref().filter(|_| node.kind == "element");
    let name = name.map(|name| name.rsplit_once('}').map_or(name, |(_, local)| local));
    let secret = secret || name.is_some_and(is_secret);
    if sought {
        // An XML element is as good as the text in it, whatever attributes it has.
        let beside = |child: &&Node| !matches!(child.kind.as_str(), "attribute" | "comment");
        let mut texts = node.children.values().filter(beside);
        let holder = match (node.kind.as_str(), texts.next(), texts.next()) {
            ("element", Some(text), None) if text.kind == "text" => text,
            _ => node,
        };
        let written = holder.value.as_deref();
        let value = written
            .filter(|_| matches!(holder.kind.as_str(), "number" | "text" | "attribute"))
            .and_then(|text| Decimal::parse(text.trim()));
        out.push((
            at.to_owned(),
            Number {
                value,
                text: written.unwrap_or(&node.kind).to_owned(),
                line: holder.span.line,
                start: holder.span.bytes.start,
                secret: secret || is_secret(at),
                within: Vec::new(),
            },
        ));
    }
    let mut inside = 0u64;
    for (step, child) in &node.children {
        let below = rules.below(reached, step, child);
        // The text of an element is the number found, not something beside it.
        if sought && child.kind == "text" && rules.tolerance(&[&below]).is_none() {
            continue;
        }
        let start = out.len();
        let found = match below.iter().any(|&bits| bits != 0) {
            true => numbers(rules, child, (&format!("{at}{step}"), secret), &below, out),
            false => content(child),
        };
        if node.kind == "array" || child.kind == "element" {
            out[start..]
                .iter_mut()
                .for_each(|(_, n)| n.within.push(found));
        }
        inside = inside.wrapping_add(part(step, child, found));
    }
    let value = node
        .value
        .as_ref()
        .filter(|_| !sought || node.kind == "element");
    hash_of((!sought).then_some(&node.kind)).wrapping_add(hash_of((value, inside)))
}

fn field_limits(
    check: &Check,
    scope: &Scope,
    evidence: &Evidence,
    cancel: &AtomicBool,
) -> Result<Found> {
    let mut found = Found::default();
    for (change, sides) in files(scope, evidence) {
        analysis::check_cancel(cancel)?;
        found.examined += 1;
        let say = |what| Finding::new(what).at(&change.path);
        let [left, Some(right)] = sides else {
            found.findings.push(say(What::Deleted));
            continue;
        };
        let Some(format) = Format::of_extension(&text::extension(Path::new(&change.path))) else {
            found.missing.push(say(What::NotStructured));
            continue;
        };
        let read =
            |file: &CapturedFile| semantic::parse(&text::decode(&file.bytes, None).0, format);
        let nodes = match (left.map(read).transpose(), read(right)) {
            (Ok(left), Ok(right)) => [left, Some(right)],
            (Err(e), _) | (_, Err(e)) => {
                let missing = say(What::NotUnderstood).detail(&format!("{e:#}"));
                found.missing.push(missing);
                continue;
            }
        };
        for field in &check.fields {
            let limits = field.limits()?;
            let mut rules = field.places(format)?;
            let start = rules.start();
            let [before, after] = nodes.each_ref().map(|node| {
                let mut out = Vec::new();
                if let Some(node) = node {
                    numbers(&mut rules, node, ("$", false), &start, &mut out);
                }
                let out: BTreeMap<String, Number> = out.into_iter().collect();
                match format {
                    Format::Xml => in_order(out),
                    _ => out,
                }
            });
            // What reports call a place. Those of XML are told apart by their lines.
            let named = |at: &str| match format {
                Format::Xml => field.path.clone(),
                _ => at.to_owned(),
            };
            if before.is_empty() && after.is_empty() {
                let missing = say(What::NoSuchField).field(&field.path);
                found.missing.push(missing);
            }
            // With elements in other places, which number was which is not known.
            let changes = limits.change.is_some() || limits.percent.is_some();
            let shifted = changes && shifted(&before, &after);
            if shifted {
                let why = "elements were added, removed or moved, so changes are not known";
                let missing = say(What::NotFullyChecked).field(&field.path).detail(why);
                found.missing.push(missing);
            }
            for (at, old) in before.iter().filter(|(at, _)| !after.contains_key(*at)) {
                let gone = say(What::FieldGone).field(&named(at)).secret(old.secret);
                found.findings.push(gone.values(Some(&old.text), None));
            }
            for (at, new) in &after {
                let old = before.get(at);
                let mut tell = |what, limit: Option<&Decimal>| {
                    let limit = limit.map(|limit| ("limit", limit.to_string()));
                    let finding = say(what)
                        .field(&named(at))
                        .secret(new.secret || old.is_some_and(|old| old.secret))
                        .line(new.line)
                        .args(limit.as_slice())
                        .values(old.map(|old| old.text.as_str()), Some(&new.text));
                    found.findings.push(finding);
                };
                let Some(value) = &new.value else {
                    tell(What::NotANumber, None);
                    continue;
                };
                if let Some(min) = limits.min.as_ref().filter(|min| value.compare(min).is_lt()) {
                    tell(What::BelowMin, Some(min));
                }
                if let Some(max) = limits.max.as_ref().filter(|max| value.compare(max).is_gt()) {
                    tell(What::AboveMax, Some(max));
                }
                let Some(old) = old.filter(|_| changes && !shifted) else {
                    continue;
                };
                let Some(old) = &old.value else {
                    tell(What::NotANumber, None);
                    continue;
                };
                // What is too long to subtract is far apart.
                let apart = value.minus(old).map(|d| d.abs());
                let over = |limit: Option<Decimal>| match (&apart, limit) {
                    (Some(apart), Some(limit)) => apart.compare(&limit).is_gt(),
                    _ => value != old,
                };
                if let Some(limit) = &limits.change {
                    if over(Some(limit.clone())) {
                        tell(What::ChangedTooMuch, Some(limit));
                    }
                }
                if let Some(percent) = &limits.percent {
                    let part = Decimal::parse("0.01").and_then(|n| percent.times(&n));
                    if over(part.and_then(|part| part.times(&old.abs()))) {
                        tell(What::ChangedTooMuchPercent, Some(percent));
                    }
                }
            }
        }
    }
    Ok(found)
}

fn table_limits(
    check: &Check,
    scope: &Scope,
    evidence: &Evidence,
    options: &DiffOptions,
    cancel: &AtomicBool,
) -> Result<Found> {
    use crate::core::table_report::{self, Outcome, Presence, TableProfile};
    let mut found = Found::default();
    let Some(profile) = &check.profile else {
        return Ok(found);
    };
    let profile = TableProfile::load(profile)?;
    for (change, sides) in files(scope, evidence) {
        analysis::check_cancel(cancel)?;
        found.examined += 1;
        let say = |what| Finding::new(what).at(&change.path);
        let [left, right] = match sides {
            [Some(left), Some(right)] if left.digest == right.digest => continue,
            [Some(left), Some(right)] => [left, right],
            [_, None] => {
                found.findings.push(say(What::Deleted));
                continue;
            }
            [None, _] => {
                found.missing.push(say(What::NothingToCompare));
                continue;
            }
        };
        let dir = tempfile::tempdir()?;
        let extension = text::extension(Path::new(&change.path));
        let copy = |name: &str, file: &CapturedFile| -> std::io::Result<std::path::PathBuf> {
            let path = dir.path().join(format!("{name}.{extension}"));
            std::fs::write(&path, &file.bytes)?;
            Ok(path)
        };
        let paths = [copy("left", left)?, copy("right", right)?];
        let report = match table_report::compare([&paths[0], &paths[1]], &profile, options) {
            Ok(report) => report,
            Err(e) => {
                // Without the name of the copy.
                let why = e.chain().skip(1).last().unwrap_or(e.as_ref());
                let missing = say(What::NotUnderstood).detail(&why.to_string());
                found.missing.push(missing);
                continue;
            }
        };
        if report.outcome == Outcome::Identical {
            continue;
        }
        // Each problem of a sheet is told of below.
        let told = report.sheets.iter().any(|sheet| sheet.problem.is_some());
        if report.outcome == Outcome::Incomplete && !told {
            let missing = say(What::NotFullyChecked).detail(&report.notes.join("; "));
            found.missing.push(missing);
        }
        for sheet in &report.sheets {
            let place = |name: &str| match (sheet.name.as_str(), name) {
                ("", name) => name.to_owned(),
                (sheet, "") => sheet.to_owned(),
                (sheet, name) => format!("{sheet}: {name}"),
            };
            let tell = |what| match place("").as_str() {
                "" => say(what),
                sheet => say(what).field(sheet),
            };
            if let Some(problem) = &sheet.problem {
                let missing = tell(What::NotUnderstood).detail(problem);
                found.missing.push(missing);
                continue;
            }
            if sheet.presence != Presence::Both {
                found.findings.push(tell(What::SheetOnOneSide));
                continue;
            }
            if !sheet.differs() {
                continue;
            }
            let values = sheet.values.as_ref();
            let count = |of: fn(&table_report::Values) -> usize| values.map_or(0, of).to_string();
            found.findings.push(tell(What::TableDiffers).args(&[
                ("modified", count(|v| v.modified)),
                ("added", count(|v| v.added)),
                ("removed", count(|v| v.removed)),
                ("ambiguous", count(|v| v.ambiguous)),
            ]));
            for column in values
                .iter()
                .flat_map(|v| v.unpaired_columns.iter().flatten())
            {
                let finding = say(What::ColumnOnOneSide).field(&place(column));
                found.findings.push(finding);
            }
            for column in values.iter().flat_map(|v| &v.columns) {
                if column.stats.outside == 0 {
                    continue;
                }
                let finding = say(What::ColumnOutside).field(&place(&column.name));
                let finding = finding.args(&[("n", column.stats.outside.to_string())]);
                found.findings.push(match &column.stats.absolute {
                    Some(spread) => finding.detail(&format!("largest difference {}", spread.max)),
                    None => finding,
                });
            }
        }
    }
    Ok(found)
}

fn schema(check: &Check, scope: &Scope, evidence: &Evidence, cancel: &AtomicBool) -> Result<Found> {
    use semantic::schema::{Schema, Status};
    let mut found = Found::default();
    let Some(schema) = &check.schema else {
        return Ok(found);
    };
    let schema = Schema::load(schema)?;
    // Where the check names files that all are gone, it has nothing to look at any more.
    let has = |files: &BTreeMap<String, CapturedFile>, pattern: &super::paths::Pattern| {
        let named = |path: &&String| pattern.matches(path) && scope.has(path);
        files.keys().find(named).cloned()
    };
    for pattern in scope.paths.iter().filter(|_| !check.optional) {
        if let (Some(gone), None) = (
            has(&evidence.left.files, pattern),
            has(&evidence.right.files, pattern),
        ) {
            found.findings.push(Finding::new(What::Deleted).at(&gone));
        }
    }
    for (path, file) in evidence.right.files.iter().filter(|(p, _)| scope.has(p)) {
        analysis::check_cancel(cancel)?;
        found.examined += 1;
        let say = |what| Finding::new(what).at(path);
        let Some(format) = Format::of_extension(&text::extension(Path::new(path))) else {
            found.missing.push(say(What::NotStructured));
            continue;
        };
        let checked = match schema.validate(&text::decode(&file.bytes, None).0, format) {
            Ok(checked) => checked,
            Err(e) => {
                let missing = say(What::NotUnderstood).detail(&format!("{e:#}"));
                found.missing.push(missing);
                continue;
            }
        };
        for unmet in &checked.findings {
            let rule = [("rule", unmet.schema_path.clone())];
            let finding = say(What::SchemaNotMet).field(&unmet.path).line(unmet.line);
            let finding = finding.args(&rule).detail(&unmet.message);
            found.findings.push(finding);
        }
        if checked.status != Status::Valid && checked.status != Status::Invalid {
            let why = checked.first().unwrap_or_default();
            found.missing.push(say(What::NotFullyChecked).detail(&why));
        }
    }
    Ok(found)
}

fn merge_verified(evidence: &Evidence) -> Found {
    let mut found = Found::default();
    let Some(merge) = evidence.merge else {
        found.missing.push(Finding::new(What::NoMerge));
        return found;
    };
    found.examined = 1;
    found.only_warns = true;
    if merge.status == ValidationStatus::NotRun {
        found.missing.push(Finding::new(What::NoMerge));
    }
    for finding in &merge.findings {
        let shown = finding.shown_message();
        let say = |what| {
            let said = Finding::new(what).detail(&finding.message);
            said.shown_detail(&shown)
        };
        if finding.severity == ValidationSeverity::Info {
            continue;
        }
        // What was not looked at is more than worth a look.
        if finding.severity == ValidationSeverity::Warning && finding.is_unchecked() {
            found.missing.push(say(What::NotFullyChecked));
            continue;
        }
        found.only_warns &= finding.severity == ValidationSeverity::Warning;
        found.findings.push(say(What::MergeFinding));
    }
    found
}
