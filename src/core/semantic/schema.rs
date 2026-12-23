//! Checks a JSON, YAML or TOML file against a JSON Schema. Nothing is fetched and no code is run.
//! What this cannot evaluate is never taken as met: the result then is *incomplete*, not valid.
use super::{node_fingerprint, profile::SchemaRule, segments, Format, Node};
use crate::core::decimal::Decimal;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

const MAX_SCHEMA: u64 = 4 << 20;
/// Findings listed at most; all are counted.
const MAX_FINDINGS: usize = 1000;
/// Schemas applied to values at most, for one file. What takes longer counts for more.
const MAX_STEPS: usize = 2_000_000;
/// Schemas inside schemas and values inside values, together.
const MAX_DEPTH: usize = 400;
/// Bytes that a compiled pattern may take.
const MAX_PATTERN: usize = 1 << 20;

/// Keywords that hold one schema.
const ONE: [&str; 9] = [
    "additionalProperties",
    "additionalItems",
    "propertyNames",
    "contains",
    "not",
    "if",
    "then",
    "else",
    "items",
];
/// Keywords that hold a list of schemas.
const LIST: [&str; 5] = ["allOf", "anyOf", "oneOf", "prefixItems", "items"];
/// Keywords that hold schemas by name.
const NAMED: [&str; 6] = [
    "properties",
    "patternProperties",
    "$defs",
    "definitions",
    "dependentSchemas",
    "dependencies",
];
/// The other keywords that are checked.
const CHECKED: [&str; 24] = [
    "$ref",
    "type",
    "enum",
    "const",
    "required",
    "minProperties",
    "maxProperties",
    "dependentRequired",
    "minItems",
    "maxItems",
    "uniqueItems",
    "minContains",
    "maxContains",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "multipleOf",
    "minLength",
    "maxLength",
    "pattern",
    "$anchor",
    "$id",
    "id",
];
/// Keywords that say something of a value and never make it invalid.
const NOTED: [&str; 14] = [
    "$schema",
    "$comment",
    "title",
    "description",
    "default",
    "examples",
    "deprecated",
    "readOnly",
    "writeOnly",
    "contentEncoding",
    "contentMediaType",
    "contentSchema",
    "$vocabulary",
    "format",
];
/// Keywords that can make a value invalid and are not evaluated here.
const UNSUPPORTED: [&str; 6] = [
    "unevaluatedProperties",
    "unevaluatedItems",
    "$dynamicRef",
    "$dynamicAnchor",
    "$recursiveRef",
    "$recursiveAnchor",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Valid,
    Invalid,
    /// Nothing invalid was found, but part of the schema or the file could not be checked.
    Incomplete,
    /// The schema could not be read, or is not one.
    NoSchema,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// Where in the file, as in a semantic comparison.
    pub path: String,
    pub line: usize,
    /// The keyword that is not met, as a JSON Pointer into the schema.
    pub schema_path: String,
    pub message: String,
}

impl Finding {
    /// Whether this is about what changed at `path`: it is there or below, or right above and
    /// names the member that changed, as one that is missing.
    pub fn is_about(&self, path: &str) -> bool {
        let below = |above: &str, path: &str| {
            let rest = path.strip_prefix(above);
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(['[', '/']))
        };
        if below(path, &self.path) {
            return true;
        }
        let missing = self.message.rsplit_once("missing ").map(|(_, names)| names);
        let last = segments(path).pop();
        let name = last.and_then(|last| last.strip_prefix('[')?.strip_suffix(']'));
        let name = name.and_then(|name| serde_json::from_str::<String>(name).ok());
        let above = last.and_then(|last| path.strip_suffix(last));
        above == Some(&*self.path)
            && missing
                .zip(name)
                .is_some_and(|(names, name)| names.split(", ").any(|n| n == name))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Validation {
    pub status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<Finding>,
    pub finding_count: usize,
    /// What could not be checked, and why.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_checked: Vec<String>,
    /// Keywords that were passed over, as the specification asks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl Validation {
    fn not_checked(status: Status, why: String) -> Validation {
        Validation {
            status,
            schema_sha256: None,
            findings: Vec::new(),
            finding_count: 0,
            not_checked: vec![why],
            notes: Vec::new(),
        }
    }

    /// The first thing that is wrong, or that could not be checked; nothing for a valid file.
    pub fn first(&self) -> Option<String> {
        match (self.status, self.findings.first()) {
            (Status::Valid, _) => None,
            // This goes into reports for others: not with a password in it.
            (_, Some(f)) if is_secret(&f.path) => Some(format!(
                "{} ({}): does not meet {}",
                f.path, f.line, f.schema_path
            )),
            (_, Some(f)) if f.line > 0 => Some(format!("{} ({}): {}", f.path, f.line, f.message)),
            (_, Some(f)) => Some(format!("{}: {}", f.path, f.message)),
            (_, None) => self.not_checked.first().cloned(),
        }
    }
}

/// One checked file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileCheck {
    /// Its side, `result`, or its path.
    pub name: String,
    #[serde(flatten)]
    pub validation: Validation,
}

/// What a schema says of some files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaReport {
    pub schema: SchemaRule,
    pub files: Vec<FileCheck>,
}

impl SchemaReport {
    /// The worst that was found: a schema that is not there, an invalid file, one not checked.
    pub fn status(&self) -> Status {
        let has = |status| self.files.iter().any(|f| f.validation.status == status);
        [Status::NoSchema, Status::Invalid, Status::Incomplete]
            .into_iter()
            .find(|&status| has(status))
            .unwrap_or(Status::Valid)
    }
}

/// Checks `files`, each a name and its text, against the schema of `rule`. Whatever keeps one
/// from being checked is told in its place.
pub fn check(rule: &SchemaRule, files: &[(&str, &str)], format: Format) -> SchemaReport {
    let schema = Schema::load(&rule.file);
    let check = |text: &str| match &schema {
        Err(e) => Validation::not_checked(Status::NoSchema, format!("{e:#}")),
        Ok(schema) => schema.validate(text, format).unwrap_or_else(|e| {
            let why = format!("the file could not be read: {e:#}");
            Validation::not_checked(Status::Incomplete, why)
        }),
    };
    let files = files.iter().map(|(name, text)| FileCheck {
        name: (*name).to_owned(),
        validation: check(text),
    });
    SchemaReport {
        schema: rule.clone(),
        files: files.collect(),
    }
}

pub struct Schema {
    root: Arc<Value>,
    sha256: String,
    /// `$ref` hides the keywords beside it, as up to draft 7.
    lone_refs: bool,
    /// Where each `$anchor` is, as a JSON Pointer.
    anchors: HashMap<String, String>,
    /// The schemas (their addresses in memory) inside one with an address of its own, which a
    /// `$ref` in them goes by. That is not supported.
    apart: HashSet<usize>,
    not_checked: Vec<String>,
    notes: Vec<String>,
}

/// What is found on the way through a schema.
#[derive(Default)]
struct Survey {
    unknown: BTreeSet<String>,
    /// The schemas looked at, by their addresses in memory.
    seen: HashSet<usize>,
    references: BTreeSet<String>,
}

fn address(schema: &Value) -> usize {
    schema as *const Value as usize
}

impl Schema {
    pub fn load(path: &std::path::Path) -> Result<Schema> {
        let about = std::fs::metadata(path).context("the schema could not be read")?;
        ensure!(about.is_file(), "the schema is not a file");
        ensure!(about.len() <= MAX_SCHEMA, "a schema is at most 4 MiB");
        let text = std::fs::read_to_string(path).context("the schema could not be read")?;
        Self::parse(&text).context("the schema cannot be used")
    }

    pub fn parse(text: &str) -> Result<Schema> {
        let sha256 = crate::core::fsutil::hex(&Sha256::digest(text.as_bytes()));
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        // The strict reader first: of two members with one name, only one would be checked.
        super::json::parse(text)?;
        let root: Value = serde_json::from_str(text)?;
        ensure!(
            root.is_object() || root.is_boolean(),
            "a schema is an object, true or false"
        );
        let draft = root.get("$schema").and_then(Value::as_str).unwrap_or("");
        let mut schema = Schema {
            lone_refs: ["draft-03", "draft-04", "draft-06", "draft-07"]
                .iter()
                .any(|d| draft.contains(d)),
            sha256,
            anchors: HashMap::new(),
            apart: HashSet::new(),
            not_checked: Vec::new(),
            notes: Vec::new(),
            root: Arc::new(root),
        };
        let root = schema.root.clone();
        let mut survey = Survey::default();
        schema.survey(&root, "", false, &mut survey)?;
        schema.follow(&root, &mut survey)?;
        let mut unknown = survey.unknown;
        if unknown.remove("format") {
            schema
                .notes
                .push("\"format\" describes a value here and is not checked.".into());
        }
        if !unknown.is_empty() {
            let names: Vec<_> = unknown.iter().take(20).map(String::as_str).collect();
            schema.notes.push(format!(
                "Unknown keywords were passed over: {}.",
                names.join(", ")
            ));
        }
        Ok(schema)
    }

    /// Looks at what each `$ref` leads to as well: it may be in a part of the file that holds
    /// no schemas by itself, such as the `components` of an OpenAPI file.
    fn follow(&mut self, root: &Value, survey: &mut Survey) -> Result<()> {
        let mut nowhere = BTreeSet::new();
        // An anchor may only be found on the way, by a reference that comes later.
        for _ in 0..100 {
            let anchors = self.anchors.len();
            while let Some(reference) = survey.references.pop_first() {
                let pointer = self.target(&reference).map(|(pointer, _)| pointer);
                match pointer.ok().and_then(|p| Some((root.pointer(&p)?, p))) {
                    Some((schema, at)) => self.survey(schema, &at, false, survey)?,
                    None => {
                        nowhere.insert(reference);
                    }
                }
            }
            if self.anchors.len() == anchors {
                break;
            }
            survey.references = std::mem::take(&mut nowhere);
        }
        nowhere.append(&mut survey.references);
        for reference in nowhere {
            if let Err(why) = self.target(&reference) {
                self.cannot(why);
            }
        }
        Ok(())
    }

    fn cannot(&mut self, why: String) {
        if self.not_checked.len() < 100 && !self.not_checked.contains(&why) {
            self.not_checked.push(why);
        }
    }

    /// Finds the anchors, the references and the keywords that are not checked in `schema` at
    /// `at`, which is `apart` below a schema with an address of its own.
    fn survey(&mut self, schema: &Value, at: &str, apart: bool, survey: &mut Survey) -> Result<()> {
        ensure!(
            schema.is_object() || schema.is_boolean(),
            "#{at} is not a schema"
        );
        let Value::Object(members) = schema else {
            return Ok(());
        };
        if !survey.seen.insert(address(schema)) {
            return Ok(());
        }
        let own = members.get("$id").and_then(Value::as_str);
        let apart = apart || !at.is_empty() && own.is_some_and(|id| !id.starts_with('#'));
        if apart {
            self.apart.insert(address(schema));
        } else if let Some(reference) = members.get("$ref").and_then(Value::as_str) {
            survey.references.insert(reference.to_owned());
        }
        let place = |key: &str| format!("{at}/{}", key.replace('~', "~0").replace('/', "~1"));
        for (key, value) in members {
            let here = place(key);
            if UNSUPPORTED.contains(&key.as_str()) {
                self.cannot(format!("#{here}: {key} is not supported"));
                continue;
            }
            if matches!(key.as_str(), "$id" | "id" | "$anchor") {
                let Some(name) = value.as_str() else {
                    continue;
                };
                match (key.as_str(), name.strip_prefix('#')) {
                    ("$anchor", _) => {
                        self.anchors.insert(name.to_owned(), at.to_owned());
                    }
                    (_, Some(name)) if !name.is_empty() => {
                        self.anchors.insert(name.to_owned(), at.to_owned());
                    }
                    ("$id", _) if !at.is_empty() => {
                        self.cannot(format!("#{here}: a schema with an address of its own inside another is not supported"));
                    }
                    _ => {}
                }
                continue;
            }
            if NAMED.contains(&key.as_str()) {
                let Value::Object(named) = value else {
                    anyhow::bail!("#{here} is not an object");
                };
                for (name, inner) in named {
                    // A list of names under "dependencies" is no schema.
                    if key != "dependencies" || !inner.is_array() {
                        let name = name.replace('~', "~0").replace('/', "~1");
                        self.survey(inner, &format!("{here}/{name}"), apart, survey)?;
                    }
                }
            } else if LIST.contains(&key.as_str()) && value.is_array() {
                for (n, inner) in value.as_array().into_iter().flatten().enumerate() {
                    self.survey(inner, &format!("{here}/{n}"), apart, survey)?;
                }
            } else if ONE.contains(&key.as_str()) {
                self.survey(value, &here, apart, survey)?;
            } else if !CHECKED.contains(&key.as_str())
                && (key == "format" || !NOTED.contains(&key.as_str()))
            {
                survey.unknown.insert(key.clone());
            }
            if let Some(wanted) = misshapen(key, value) {
                anyhow::bail!("#{here} is not {wanted}");
            }
            match key.as_str() {
                "exclusiveMinimum" | "exclusiveMaximum" if value.is_boolean() => {
                    self.cannot(format!(
                        "#{here}: true and false, as in draft 4, are not supported"
                    ));
                }
                "pattern" => {
                    if let Err(why) = value.as_str().map_or(Err("not a text".into()), pattern) {
                        self.cannot(format!("#{here}: {why}"));
                    }
                }
                "patternProperties" => {
                    for name in value.as_object().into_iter().flat_map(|m| m.keys()) {
                        if let Err(why) = pattern(name) {
                            self.cannot(format!("#{here}: {why}"));
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The schema that a `$ref` leads to, with its JSON Pointer.
    fn target(&self, reference: &str) -> std::result::Result<(String, &Value), String> {
        let (address, fragment) = reference.split_once('#').unwrap_or((reference, ""));
        let own = self.root.get("$id").and_then(Value::as_str);
        let own = own.map(|id| id.trim_end_matches('#'));
        if !address.is_empty() && own != Some(address) {
            return Err(format!(
                "$ref {reference:?} leads out of the schema file, and nothing is fetched"
            ));
        }
        let fragment = percent_decoded(fragment);
        let pointer = if fragment.is_empty() || fragment.starts_with('/') {
            Some(fragment)
        } else {
            self.anchors.get(&fragment).cloned()
        };
        let found = pointer.and_then(|p| self.root.pointer(&p).map(|schema| (p, schema)));
        match found {
            Some((p, schema)) if schema.is_object() || schema.is_boolean() => Ok((p, schema)),
            Some(_) => Err(format!("$ref {reference:?} does not lead to a schema")),
            None => Err(format!("$ref {reference:?} leads to nothing")),
        }
    }

    pub fn validate(&self, source: &str, format: Format) -> Result<Validation> {
        let mut out = Validation {
            status: Status::Incomplete,
            schema_sha256: Some(self.sha256.clone()),
            findings: Vec::new(),
            finding_count: 0,
            not_checked: self.not_checked.clone(),
            notes: self.notes.clone(),
        };
        if format == Format::Xml {
            out.not_checked
                .push("JSON Schema does not apply to XML".into());
            return Ok(out);
        }
        let node = super::parse(source, format)?;
        let mut check = Check {
            schema: self,
            source,
            steps: MAX_STEPS,
            polled: 0,
            stopped: None,
            unknown: 0,
            patterns: HashMap::new(),
            values: HashMap::new(),
            following: Vec::new(),
        };
        let mut found = Found::default();
        check.apply(&self.root, "", &node, "$", 0, &mut found);
        out.not_checked.extend(check.stopped);
        if check.unknown > 0 && out.not_checked.is_empty() {
            let why = "a part of the schema could not be evaluated";
            out.not_checked.push(why.into());
        }
        out.findings = found.list;
        out.finding_count = found.count;
        out.status = if out.finding_count > 0 {
            Status::Invalid
        } else if out.not_checked.is_empty() {
            Status::Valid
        } else {
            Status::Incomplete
        };
        Ok(out)
    }
}

/// What the value of a keyword has to be, when it is not.
fn misshapen(key: &str, value: &Value) -> Option<&'static str> {
    const TYPES: [&str; 7] = [
        "null", "boolean", "object", "array", "number", "integer", "string",
    ];
    let texts = |value: &Value| {
        let all = |items: &Vec<Value>| items.iter().all(Value::is_string);
        value.as_array().is_some_and(all)
    };
    // One too large to be calculated with would otherwise count as met by any value.
    let number = |value: &Value| Decimal::parse(&value.as_number()?.to_string());
    let positive = |value: &Value| number(value).is_some_and(|n| !n.is_negative() && !n.is_zero());
    let (met, wanted) = match key {
        "type" => {
            let known = |v: &Value| v.as_str().is_some_and(|name| TYPES.contains(&name));
            let met = match value {
                Value::Array(names) => !names.is_empty() && names.iter().all(known),
                name => known(name),
            };
            (met, "one of the seven JSON types, or a list of them")
        }
        "enum" => (value.is_array(), "a list"),
        "required" => (texts(value), "a list of names"),
        "dependentRequired" => {
            let met = |named: &serde_json::Map<String, Value>| named.values().all(texts);
            (value.as_object().is_some_and(met), "lists of names by name")
        }
        "minimum" | "maximum" => (number(value).is_some(), "a number"),
        "exclusiveMinimum" | "exclusiveMaximum" => {
            (number(value).is_some() || value.is_boolean(), "a number")
        }
        "multipleOf" => (positive(value), "a number above 0"),
        "minLength" | "maxLength" | "minItems" | "maxItems" | "minProperties" | "maxProperties"
        | "minContains" | "maxContains" => (whole(value).is_some(), "a whole number from 0"),
        "uniqueItems" => (value.is_boolean(), "true or false"),
        "$ref" | "pattern" => (value.is_string(), "a text"),
        "allOf" | "anyOf" | "oneOf" => {
            let some = |list: &Vec<Value>| !list.is_empty();
            (value.as_array().is_some_and(some), "a list with a schema")
        }
        "prefixItems" => (value.is_array(), "a list"),
        _ => return None,
    };
    (!met).then_some(wanted)
}

fn percent_decoded(text: &str) -> String {
    let mut out = Vec::new();
    let mut rest = text.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        let code = (first == b'%')
            .then(|| after.get(..2))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match code {
            Some(byte) => {
                out.push(byte);
                rest = &after[2..];
            }
            None => {
                out.push(first);
                rest = after;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Compiles a pattern of JavaScript's kind, as JSON Schema has them. `\d` and `\w` are ASCII
/// there, and `[`, `&&`, `--` and `~~` mean nothing special between brackets.
fn pattern(text: &str) -> std::result::Result<regex::Regex, String> {
    let mut out = String::new();
    let mut class = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let Some(next) = chars.next() else {
                    return Err(format!("pattern {text:?} ends with \\"));
                };
                match (next, class) {
                    ('d', false) => out.push_str("[0-9]"),
                    ('d', true) => out.push_str("0-9"),
                    ('D', _) => out.push_str("[^0-9]"),
                    ('w', false) => out.push_str("[0-9A-Za-z_]"),
                    ('w', true) => out.push_str("0-9A-Za-z_"),
                    ('W', _) => out.push_str("[^0-9A-Za-z_]"),
                    _ => out.extend(['\\', next]),
                }
            }
            '[' if class => out.push_str("\\["),
            '[' => {
                class = true;
                out.push('[');
                if chars.next_if_eq(&'^').is_some() {
                    out.push('^');
                }
            }
            ']' if class => {
                class = false;
                out.push(']');
            }
            '&' | '~' if class => out.extend(['\\', c]),
            '-' if class && chars.peek() == Some(&'-') => out.push_str("\\-"),
            c => out.push(c),
        }
    }
    regex::RegexBuilder::new(&out)
        .size_limit(MAX_PATTERN)
        .build()
        .map_err(|_| format!("pattern {text:?} is not supported"))
}

#[derive(Default)]
struct Found {
    list: Vec<Finding>,
    count: usize,
}

struct Check<'a> {
    schema: &'a Schema,
    source: &'a str,
    steps: usize,
    /// The steps since it was last seen whether the job is to stop.
    polled: usize,
    /// Why the check ended early, if it did.
    stopped: Option<String>,
    /// The places so far where what is asked of a value could not be told.
    unknown: usize,
    patterns: HashMap<&'a str, Option<regex::Regex>>,
    /// The fingerprints of the values of each `enum` and `const`.
    values: HashMap<*const Value, HashSet<String>>,
    /// The references being followed, with the value each is applied to.
    following: Vec<(*const Value, *const Node)>,
}

impl<'a> Check<'a> {
    /// Counts `cost` steps more at `path`; false when that is more than the check may take.
    fn spend(&mut self, cost: usize, path: &str) -> bool {
        if self.stopped.is_some() {
            return false;
        }
        self.polled += cost;
        if self.polled >= 1 << 12 {
            self.polled = 0;
            crate::core::cancel::check();
        }
        self.steps = self.steps.saturating_sub(cost);
        if self.steps == 0 {
            self.stop(path, "long");
        }
        self.steps > 0
    }

    fn stop(&mut self, path: &str, what: &str) {
        self.stopped = Some(format!(
            "the check stopped at {path}: the schema takes too {what} to evaluate"
        ));
    }

    /// Applies `schema`, at the pointer `at`, to `node` at `path`; what is not met goes into
    /// `found`, and [`Self::unknown`] counts what could not be told.
    fn apply(
        &mut self,
        schema: &'a Value,
        at: &str,
        node: &Node,
        path: &str,
        depth: usize,
        found: &mut Found,
    ) {
        let long = (at.len() + path.len()) / 64;
        if !self.spend(
            1 + long + schema.as_object().map_or(0, |m| m.len() / 8),
            path,
        ) {
            return;
        }
        if depth > MAX_DEPTH {
            self.stop(path, "deep");
            return;
        }
        let members = match schema {
            Value::Object(members) => members,
            Value::Bool(false) => {
                self.report(found, node, path, at, "nothing is allowed here".into());
                return;
            }
            _ => return,
        };
        if let Some(reference) = members.get("$ref").and_then(Value::as_str) {
            let apart = self.schema.apart.contains(&address(schema));
            match self.schema.target(reference) {
                Ok((pointer, target)) if !apart => {
                    let step = (target as *const Value, node as *const Node);
                    if self.following.contains(&step) {
                        self.stopped = Some(format!("$ref {reference:?} leads back to itself"));
                        return;
                    }
                    self.following.push(step);
                    self.apply(target, &pointer, node, path, depth + 1, found);
                    self.following.pop();
                }
                _ => self.unknown += 1,
            }
            if self.schema.lone_refs {
                return;
            }
        }
        for (key, value) in members {
            if UNSUPPORTED.contains(&key.as_str()) {
                self.unknown += 1;
                continue;
            }
            let here = format!("{at}/{key}");
            if let Some(message) = self.simple(key, value, node, path) {
                self.report(found, node, path, &here, message);
            }
            self.combined(key, value, members, node, (&here, path, depth), found);
        }
        match node.kind.as_str() {
            "object" => self.object(members, node, (at, path, depth), found),
            "array" => self.array(members, node, (at, path, depth), found),
            _ => {}
        }
    }

    fn report(&self, found: &mut Found, node: &Node, path: &str, at: &str, message: String) {
        found.count += 1;
        if found.list.len() < MAX_FINDINGS {
            found.list.push(Finding {
                path: path.to_owned(),
                line: node.span.line,
                schema_path: format!("#{at}"),
                message,
            });
        }
    }

    /// Whether `schema` is met, without listing why not; nothing when that cannot be told. What
    /// is left open then may not matter to the keyword that asks, so it is for that to count.
    fn meets(&mut self, schema: &'a Value, node: &Node, depth: usize) -> Option<bool> {
        let (mut found, before) = (Found::default(), self.unknown);
        self.apply(schema, "", node, "", depth + 1, &mut found);
        let open = self.unknown > before || self.stopped.is_some();
        self.unknown = before;
        match found.count {
            0 if open => None,
            count => Some(count == 0),
        }
    }

    /// How many of `items` meet a schema: at least the first number and at most the second,
    /// which are the same when each of them could be told.
    fn tally(met: impl Iterator<Item = Option<bool>>) -> (usize, usize) {
        met.fold((0, 0), |(least, most), met| match met {
            Some(true) => (least + 1, most + 1),
            Some(false) => (least, most),
            None => (least, most + 1),
        })
    }

    fn pattern(&mut self, text: &'a str) -> Option<regex::Regex> {
        self.patterns
            .entry(text)
            .or_insert_with(|| pattern(text).ok())
            .clone()
    }

    /// The text of a string. A TOML date-time is taken as the text it is written as.
    fn text(&self, node: &Node) -> Option<String> {
        match node.kind.as_str() {
            "string" => serde_json::from_str(node.value.as_deref()?).ok(),
            "datetime" => self
                .source
                .get(node.span.bytes.clone())
                .map(|s| s.trim().to_owned()),
            _ => None,
        }
    }

    fn values(&mut self, holder: &'a Value, values: &'a [Value]) -> &HashSet<String> {
        self.values
            .entry(holder as *const Value)
            .or_insert_with(|| {
                values
                    .iter()
                    .filter_map(|v| super::json::parse(&v.to_string()).ok())
                    .map(|node| node_fingerprint(&node))
                    .collect()
            })
    }

    /// The fingerprint of `node`, which a date-time shares with the text it is written as.
    fn print(&self, node: &Node) -> String {
        match self.text(node) {
            Some(text) if node.kind == "datetime" => node_fingerprint(&Node {
                kind: "string".into(),
                value: serde_json::to_string(&text).ok(),
                children: Default::default(),
                span: node.span.clone(),
            }),
            _ => node_fingerprint(node),
        }
    }

    /// The keywords that look at one value alone: what is wrong, if anything.
    fn simple(&mut self, key: &str, value: &'a Value, node: &Node, path: &str) -> Option<String> {
        // What takes time by the size of the value, or of a list in the schema.
        let cost = match key {
            "enum" | "const" => weight(node),
            "uniqueItems" if node.kind == "array" => weight(node),
            "pattern" | "minLength" | "maxLength" => {
                node.value.as_ref().map_or(0, |v| v.len()) / 64
            }
            "type" | "required" => value.as_array().map_or(0, Vec::len) / 8,
            "dependentRequired" | "dependencies" | "dependentSchemas" => {
                value.as_object().map_or(0, serde_json::Map::len) / 8
            }
            _ => 0,
        };
        if !self.spend(cost, path) {
            return None;
        }
        match key {
            "type" => {
                let names: Vec<&str> = match value {
                    Value::Array(names) => names.iter().filter_map(Value::as_str).collect(),
                    _ => value.as_str().into_iter().collect(),
                };
                let is = names.iter().any(|name| self.is_of_type(name, node));
                (!is).then(|| format!("expected {}, found {}", names.join(" or "), type_of(node)))
            }
            "enum" => {
                let Value::Array(list) = value else {
                    return None;
                };
                let print = self.print(node);
                let listed = self.values(value, list).contains(&print);
                let shown = || {
                    let all: Vec<_> = list.iter().take(8).map(|v| short(&v.to_string())).collect();
                    let more = if list.len() > 8 { ", …" } else { "" };
                    format!("{} is none of {}{more}", shown(node), all.join(", "))
                };
                (!listed).then(shown)
            }
            "const" => {
                let print = self.print(node);
                let same = self
                    .values(value, std::slice::from_ref(value))
                    .contains(&print);
                (!same).then(|| format!("{} is not {}", shown(node), short(&value.to_string())))
            }
            "minimum" | "maximum" | "exclusiveMinimum" | "exclusiveMaximum" | "multipleOf" => {
                if node.kind != "number" {
                    return None;
                }
                // Draft 4 has true and false for the exclusive ones.
                if !value.is_number() {
                    self.unknown += 1;
                    return None;
                }
                let limit = Decimal::parse(&value.to_string())?;
                let Some(number) = node.value.as_deref().and_then(Decimal::parse) else {
                    return Some(format!("{} is not a JSON number", shown(node)));
                };
                let order = number.compare(&limit);
                let (met, says) = match key {
                    "minimum" => (order != Ordering::Less, "is less than"),
                    "maximum" => (order != Ordering::Greater, "is more than"),
                    "exclusiveMinimum" => (order == Ordering::Greater, "is not more than"),
                    "exclusiveMaximum" => (order == Ordering::Less, "is not less than"),
                    _ => match number.is_multiple_of(&limit) {
                        Some(is) => (is, "is not a multiple of"),
                        None => {
                            self.stopped = Some(format!(
                                "whether {number} is a multiple of {limit} takes too long to tell"
                            ));
                            (true, "")
                        }
                    },
                };
                (!met).then(|| format!("{number} {says} {limit}"))
            }
            "minLength" | "maxLength" => {
                let length = self.text(node)?.chars().count();
                limited(key, length, value, "characters")
            }
            "pattern" => {
                let text = self.text(node)?;
                let wanted = value.as_str()?;
                let Some(pattern) = self.pattern(wanted) else {
                    self.unknown += 1;
                    return None;
                };
                let matched = pattern.is_match(&text);
                (!matched).then(|| format!("{} does not match {wanted}", shown(node)))
            }
            "minProperties" | "maxProperties" if node.kind == "object" => {
                limited(key, node.children.len(), value, "members")
            }
            "minItems" | "maxItems" if node.kind == "array" => {
                limited(key, node.children.len(), value, "items")
            }
            "uniqueItems" if node.kind == "array" && *value == Value::Bool(true) => {
                let mut seen = HashMap::new();
                for (n, item) in super::elements(node).into_iter().enumerate() {
                    if let Some(first) = seen.insert(node_fingerprint(item), n) {
                        return Some(format!("items {first} and {n} are the same"));
                    }
                }
                None
            }
            "required" if node.kind == "object" => {
                let missing: Vec<_> = value
                    .as_array()?
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|name| !node.children.contains_key(&step(name)))
                    .collect();
                (!missing.is_empty()).then(|| format!("missing {}", missing.join(", ")))
            }
            "dependentRequired" | "dependencies" if node.kind == "object" => {
                for (name, needs) in value.as_object()? {
                    if !node.children.contains_key(&step(name)) {
                        continue;
                    }
                    if !self.spend(needs.as_array().map_or(0, Vec::len) / 8, path) {
                        return None;
                    }
                    let missing: Vec<_> = needs
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .filter(|need| !node.children.contains_key(&step(need)))
                        .collect();
                    if !missing.is_empty() {
                        return Some(format!("with {name}, missing {}", missing.join(", ")));
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn is_of_type(&self, name: &str, node: &Node) -> bool {
        match (name, node.kind.as_str()) {
            ("boolean", "bool") | ("string", "datetime") => true,
            ("integer", "number") => node
                .value
                .as_deref()
                .and_then(Decimal::parse)
                .is_some_and(|n| n.is_integer()),
            ("number", "number") => node.value.as_deref().and_then(Decimal::parse).is_some(),
            (name, kind) => name == kind,
        }
    }

    /// The keywords that apply other schemas to the same value.
    fn combined(
        &mut self,
        key: &str,
        value: &'a Value,
        members: &'a serde_json::Map<String, Value>,
        node: &Node,
        (here, path, depth): (&str, &str, usize),
        found: &mut Found,
    ) {
        let list = value.as_array().map(Vec::as_slice).unwrap_or_default();
        match key {
            "allOf" => {
                for (n, schema) in list.iter().enumerate() {
                    self.apply(schema, &format!("{here}/{n}"), node, path, depth + 1, found);
                }
            }
            "anyOf" | "oneOf" => {
                let (least, most) = Self::tally(list.iter().map(|s| self.meets(s, node, depth)));
                let all = list.len();
                let message = match (key, least, most) {
                    (_, _, 0) => format!("{} meets none of {all} schemas", shown(node)),
                    ("oneOf", 2.., _) => format!("{} meets {least} schemas, not one", shown(node)),
                    ("anyOf", 1.., _) | ("oneOf", 1, 1) => return,
                    _ => {
                        self.unknown += 1;
                        return;
                    }
                };
                self.report(found, node, path, here, message);
            }
            "not" => match self.meets(value, node, depth) {
                Some(true) => {
                    let message = format!("{} meets a schema it must not", shown(node));
                    self.report(found, node, path, here, message);
                }
                Some(false) => {}
                None => self.unknown += 1,
            },
            "if" => {
                let branch = match self.meets(value, node, depth) {
                    Some(true) => "then",
                    Some(false) => "else",
                    None => {
                        self.unknown += 1;
                        return;
                    }
                };
                if let Some(schema) = members.get(branch) {
                    let at = format!("{}/{branch}", here.trim_end_matches("/if"));
                    self.apply(schema, &at, node, path, depth + 1, found);
                }
            }
            "dependentSchemas" | "dependencies" if node.kind == "object" => {
                for (name, schema) in value.as_object().into_iter().flatten() {
                    if !schema.is_array() && node.children.contains_key(&step(name)) {
                        let at = format!("{here}/{}", pointer_step(name));
                        self.apply(schema, &at, node, path, depth + 1, found);
                    }
                }
            }
            _ => {}
        }
    }

    fn object(
        &mut self,
        members: &'a serde_json::Map<String, Value>,
        node: &Node,
        (at, path, depth): (&str, &str, usize),
        found: &mut Found,
    ) {
        let named = |key: &str| members.get(key).and_then(Value::as_object);
        let (properties, patterns) = (named("properties"), named("patternProperties"));
        let (others, names) = (
            members.get("additionalProperties"),
            members.get("propertyNames"),
        );
        if properties.is_none() && patterns.is_none() && others.is_none() && names.is_none() {
            return;
        }
        for (key, child) in &node.children {
            let cost = path.len() / 64 + patterns.map_or(0, serde_json::Map::len);
            if !self.spend(cost, path) {
                return;
            }
            let Ok(name) = serde_json::from_str::<String>(&key[1..key.len() - 1]) else {
                continue;
            };
            let below = format!("{path}{key}");
            let mut known = false;
            if let Some(schema) = properties.and_then(|p| p.get(&name)) {
                known = true;
                let at = format!("{at}/properties/{}", pointer_step(&name));
                self.apply(schema, &at, child, &below, depth + 1, found);
            }
            let mut unsure = false;
            for (wanted, schema) in patterns.into_iter().flatten() {
                let Some(pattern) = self.pattern(wanted) else {
                    self.unknown += 1;
                    unsure = true;
                    continue;
                };
                if pattern.is_match(&name) {
                    known = true;
                    let at = format!("{at}/patternProperties/{}", pointer_step(wanted));
                    self.apply(schema, &at, child, &below, depth + 1, found);
                }
            }
            if let (false, Some(schema)) = (known || unsure, others) {
                let at = format!("{at}/additionalProperties");
                if *schema == Value::Bool(false) {
                    self.report(
                        found,
                        child,
                        &below,
                        &at,
                        format!("{name} is not allowed here"),
                    );
                } else {
                    self.apply(schema, &at, child, &below, depth + 1, found);
                }
            }
            if let Some(schema) = names {
                let text = Node {
                    kind: "string".into(),
                    value: serde_json::to_string(&name).ok(),
                    children: Default::default(),
                    span: child.span.clone(),
                };
                let at = format!("{at}/propertyNames");
                self.apply(schema, &at, &text, &below, depth + 1, found);
            }
        }
    }

    fn array(
        &mut self,
        members: &'a serde_json::Map<String, Value>,
        node: &Node,
        (at, path, depth): (&str, &str, usize),
        found: &mut Found,
    ) {
        // The first items have schemas of their own: "prefixItems", or "items" as a list.
        let (first, first_at, rest, rest_at) =
            match (members.get("items"), members.get("prefixItems")) {
                (Some(Value::Array(first)), _) => (
                    first.as_slice(),
                    "items",
                    members.get("additionalItems"),
                    "additionalItems",
                ),
                (rest, Some(Value::Array(first))) => {
                    (first.as_slice(), "prefixItems", rest, "items")
                }
                (rest, _) => (&[][..], "", rest, "items"),
            };
        let items = super::elements(node);
        for (n, item) in items.iter().enumerate() {
            if !self.spend(path.len() / 64, path) {
                return;
            }
            let below = format!("{path}[{n}]");
            if let Some(schema) = first.get(n) {
                let at = format!("{at}/{first_at}/{n}");
                self.apply(schema, &at, item, &below, depth + 1, found);
            } else if let Some(schema) = rest {
                self.apply(
                    schema,
                    &format!("{at}/{rest_at}"),
                    item,
                    &below,
                    depth + 1,
                    found,
                );
            }
        }
        if let Some(schema) = members.get("contains") {
            let (met, may) = Self::tally(items.iter().map(|i| self.meets(schema, i, depth)));
            let count = |key: &str| members.get(key).and_then(whole);
            let least = count("minContains").unwrap_or(1);
            let most = count("maxContains");
            // Between `met` and `may` of them do: is every such number wrong, or none?
            let (few, many) = (met as u64, may as u64);
            let wrong = many < least || most.is_some_and(|most| few > most);
            if !wrong && (few < least || most.is_some_and(|most| many > most)) {
                self.unknown += 1;
            } else if wrong {
                let wanted = match most {
                    Some(most) => format!("{least} to {most}"),
                    None => format!("at least {least}"),
                };
                let message = format!("{met} items meet the schema, expected {wanted}");
                self.report(found, node, path, &format!("{at}/contains"), message);
            }
        }
    }
}

/// The steps that going through all of `node` counts for.
fn weight(node: &Node) -> usize {
    let below: usize = node.children.values().map(weight).sum();
    1 + node.value.as_ref().map_or(0, |v| v.len()) / 64 + below
}

/// Whether what is at `field` is most likely not for others to read, by its name.
pub fn is_secret(field: &str) -> bool {
    let name = field.to_lowercase();
    [
        "password",
        "passwd",
        "passphrase",
        "secret",
        "token",
        "credential",
        "api_key",
        "apikey",
    ]
    .iter()
    .any(|word| name.contains(word))
}

/// How a member called `name` is written in a path.
fn step(name: &str) -> String {
    format!("[{}]", Value::from(name))
}

fn pointer_step(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

/// A count in a schema, which may be written as `2.0`.
fn whole(value: &Value) -> Option<u64> {
    let number = Decimal::parse(&value.as_number()?.to_string())?;
    number
        .is_integer()
        .then(|| number.to_string().parse().ok())?
}

fn limited(key: &str, count: usize, limit: &Value, what: &str) -> Option<String> {
    let limit = whole(limit)?;
    let (met, says) = if key.starts_with("min") {
        (count as u64 >= limit, "fewer")
    } else {
        (count as u64 <= limit, "more")
    };
    (!met).then(|| format!("{count} {what}, {says} than {limit}"))
}

fn type_of(node: &Node) -> &str {
    match node.kind.as_str() {
        "bool" => "boolean",
        "datetime" => "a date-time",
        "number" if node.value.as_deref().and_then(Decimal::parse).is_none() => {
            "a number that JSON does not have"
        }
        kind => kind,
    }
}

fn shown(node: &Node) -> String {
    match &node.value {
        Some(value) => short(value),
        None => format!("the {}", type_of(node)),
    }
}

fn short(text: &str) -> String {
    match text.char_indices().nth(80) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}
