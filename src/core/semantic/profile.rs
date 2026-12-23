//! Rules for one kind of structured file: paths that do not count, how the elements of an array
//! are paired, and how far apart two numbers may be. A profile changes what a comparison
//! reports, never the files, and whatever it leaves out is listed apart from what is equal.
use super::{segments, Format, Node, SourceSpan};
use crate::core::decimal::{Decimal, Tolerance};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The profile version this build reads and writes.
pub const VERSION: u32 = 1;
const MAX_FILE: u64 = 1 << 20;
const MAX_RULES: usize = 1000;
/// Steps of a path: the places reached in it are the bits of a `u64`.
const MAX_STEPS: usize = 63;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub version: u32,
    /// What it is for, shown in reports.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Paths whose values do not count, with all that is below them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignore: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arrays: Vec<ArrayRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tolerances: Vec<ToleranceRule>,
    /// The JSON Schema of the files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<SchemaRule>,
    /// The namespace of each prefix used in the XPath expressions above.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub namespaces: BTreeMap<String, String>,
}

impl Default for Profile {
    fn default() -> Self {
        Profile {
            version: VERSION,
            description: String::new(),
            ignore: Vec::new(),
            arrays: Vec::new(),
            tolerances: Vec::new(),
            schema: None,
            namespaces: BTreeMap::new(),
        }
    }
}

/// How the elements of the arrays at `path` are paired.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArrayRule {
    pub path: String,
    /// Pairs objects by the value of this member, in place of the key given for the whole file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default)]
    pub order: Order,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    /// An element in another place is reported as moved.
    #[default]
    Moves,
    /// Elements are compared by their position alone.
    Strict,
    /// The elements are a set: their order does not count, their number does.
    Ignore,
}

/// Numbers at `path` that are close enough count as equal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToleranceRule {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absolute: Option<serde_json::Number>,
    /// Of the larger of the two numbers without their signs: `0.01` is one percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative: Option<serde_json::Number>,
}

/// The JSON Schema that the files, and what a merge makes of them, are checked against.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchemaRule {
    /// A relative path starts at the folder of the file that this is written in.
    pub file: std::path::PathBuf,
    /// Whether a merge result has to meet it to be finalized. Otherwise it is only said.
    #[serde(default)]
    pub required: bool,
    /// What a merge result is read as, whatever its name: `--format`.
    #[serde(skip)]
    pub format: Option<super::Format>,
}

impl Profile {
    /// The same profile, with the path of its schema starting at `dir`.
    pub fn located(mut self, dir: Option<&std::path::Path>) -> Profile {
        if let (Some(schema), Some(dir)) = (&mut self.schema, dir) {
            schema.file = dir.join(&schema.file);
        }
        self
    }

    pub fn load(path: &std::path::Path) -> Result<Profile> {
        let read = || -> Result<Profile> {
            let size = std::fs::metadata(path)?.len();
            ensure!(size <= MAX_FILE, "a profile is at most 1 MiB");
            let text = std::fs::read_to_string(path)?;
            Ok(Self::parse(&text)?.located(path.parent()))
        };
        read().with_context(|| format!("Semantic profile {}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Profile> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        // The version first: a newer profile has fields that this build does not know.
        #[derive(Deserialize)]
        struct Version {
            version: u32,
        }
        let Version { version } = serde_json::from_str(text)?;
        ensure!(
            version <= VERSION,
            "version {version} is newer than this OxideMerge reads ({VERSION})"
        );
        ensure!(version > 0, "version 0 does not exist");
        let profile: Profile = serde_json::from_str(text)?;
        profile.check()?;
        Ok(profile)
    }

    /// The rules in use at the path of a change in JSON, TOML or YAML: the one for the array it
    /// is in, and the tolerance there. The path of a change in XML gives the places of elements
    /// and not their names, which its rules go by, so nothing is known of those.
    pub fn at(&self, change: &str, format: Format) -> (Option<&ArrayRule>, Option<&ToleranceRule>) {
        let rules = Rules::new(self, format).ok();
        let Some(mut rules) = rules.filter(|_| format != Format::Xml) else {
            return (None, None);
        };
        // Only the tests of XML paths look at the node.
        let node = Node {
            kind: String::new(),
            value: None,
            children: BTreeMap::new(),
            span: SourceSpan {
                bytes: 0..0,
                line: 0,
            },
        };
        let mut reached = rules.start();
        let mut array = None;
        for step in segments(change) {
            if step[1..].starts_with(|c: char| c.is_ascii_digit()) {
                array = rules.array(&[&reached]).map(|f| f.path.to_owned());
            }
            reached = rules.below(&reached, step, &node);
        }
        let tolerance = rules.tolerance(&[&reached]).map(|f| f.path.to_owned());
        // The last rule of a path is the one in use.
        let array = |r: &&ArrayRule| array.as_ref() == Some(&r.path);
        let near = |r: &&ToleranceRule| tolerance.as_ref() == Some(&r.path);
        (
            self.arrays.iter().rev().find(array),
            self.tolerances.iter().rev().find(near),
        )
    }

    /// Whether every path and number in it can be used.
    pub fn check(&self) -> Result<()> {
        Rules::new(self, Format::Json)?;
        Rules::new(self, Format::Xml)?;
        let named = |s: &SchemaRule| !s.file.as_os_str().is_empty();
        ensure!(
            self.schema.as_ref().is_none_or(named),
            "the schema has no file"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Test {
    /// An object member, as its step of a path is written.
    Member(String),
    Index(usize),
    /// Any member or element.
    Child,
    Element(Option<String>),
    Attribute(Option<String>),
    Text,
    Comment,
}

impl Test {
    fn holds(&self, step: &str, node: &Node) -> bool {
        match self {
            Test::Member(member) => step == member,
            Test::Index(index) => {
                step.strip_prefix('[')
                    .and_then(|s| s.strip_suffix(']'))
                    .and_then(|s| s.parse().ok())
                    == Some(*index)
            }
            Test::Child => true,
            Test::Element(name) => {
                node.kind == "element" && (name.is_none() || *name == node.value)
            }
            Test::Attribute(name) => step
                .strip_prefix("/@")
                .is_some_and(|step| name.as_deref().is_none_or(|name| name == step)),
            Test::Text => node.kind == "text",
            Test::Comment => node.kind == "comment",
        }
    }
}

/// A path expression: each step, and whether it may be any number of levels down.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Path {
    text: String,
    steps: Vec<(bool, Test)>,
}

/// Reads an expression a character at a time, to name the place of what it cannot use.
struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }
    fn eat(&mut self, token: &str) -> bool {
        let found = self.rest().starts_with(token);
        if found {
            self.at += token.len();
        }
        found
    }
    fn take_while(&mut self, wanted: impl Fn(char) -> bool) -> &'a str {
        let rest = self.rest();
        let end = rest.find(|c| !wanted(c)).unwrap_or(rest.len());
        self.at += end;
        &rest[..end]
    }
    fn fail<T>(&self, message: &str) -> Result<T> {
        let place = self.text[..self.at].chars().count() + 1;
        bail!("path {:?}, character {place}: {message}", self.text)
    }
}

impl Path {
    /// Reads JSONPath (`$…`) or XPath (`/…`), or gives nothing for the kind that `format` does
    /// not use: a profile can serve both.
    fn compile(
        text: &str,
        format: Format,
        namespaces: &BTreeMap<String, String>,
    ) -> Result<Option<Path>> {
        let mut reader = Reader { text, at: 0 };
        let steps = match text.as_bytes().first() {
            Some(b'$') => json_path(&mut reader)?,
            Some(b'/') => x_path(&mut reader, namespaces)?,
            _ => return reader.fail("a path starts with $ (JSON, TOML, YAML) or / (XML)"),
        };
        if steps.len() > MAX_STEPS {
            return reader.fail("more than 63 steps");
        }
        Ok(
            (text.starts_with('/') == (format == Format::Xml)).then(|| Path {
                text: text.to_owned(),
                steps,
            }),
        )
    }
}

fn json_path(r: &mut Reader) -> Result<Vec<(bool, Test)>> {
    r.eat("$");
    let mut steps = Vec::new();
    while !r.rest().is_empty() {
        let deep = r.eat("..");
        if r.rest().starts_with('[') {
            steps.push((deep, bracket(r)?));
            continue;
        }
        if !deep && !r.eat(".") {
            return r.fail("expected . or [");
        }
        if r.eat("*") {
            steps.push((deep, Test::Child));
            continue;
        }
        let name = r.take_while(|c| c == '_' || c.is_ascii_alphanumeric() || !c.is_ascii());
        if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) {
            return r.fail("expected a name, * or a quoted name such as ['a-b']");
        }
        steps.push((deep, member(name)?));
        if !r.rest().is_empty() && !r.rest().starts_with(['.', '[']) {
            return r.fail("a name with other characters is quoted, such as ['a-b']");
        }
    }
    Ok(steps)
}

fn member(name: &str) -> Result<Test> {
    Ok(Test::Member(format!("[{}]", serde_json::to_string(name)?)))
}

fn bracket(r: &mut Reader) -> Result<Test> {
    r.eat("[");
    let test = if r.eat("*") {
        Test::Child
    } else if let Some(quote) = ['\'', '"'].into_iter().find(|&q| r.rest().starts_with(q)) {
        r.at += 1;
        let mut name = String::new();
        loop {
            let Some(c) = r.rest().chars().next() else {
                return r.fail("the quoted name does not end");
            };
            r.at += c.len_utf8();
            match c {
                c if c == quote => break,
                '\\' => {
                    let Some(c) = r.rest().chars().next() else {
                        return r.fail("the quoted name does not end");
                    };
                    match c {
                        '\\' | '\'' | '"' | '/' => name.push(c),
                        'n' => name.push('\n'),
                        't' => name.push('\t'),
                        'r' => name.push('\r'),
                        'u' => {
                            let code = r.rest().get(1..5).and_then(|h| {
                                h.bytes().all(|b| b.is_ascii_hexdigit()).then_some(h)
                            });
                            let code = code.and_then(|h| u32::from_str_radix(h, 16).ok());
                            let Some(c) = code.and_then(char::from_u32) else {
                                return r.fail("\\u takes the four hexadecimal digits of a character; write characters past U+FFFF as they are");
                            };
                            name.push(c);
                            r.at += 4;
                        }
                        _ => return r.fail("unknown escape in a quoted name"),
                    }
                    r.at += c.len_utf8();
                }
                c => name.push(c),
            }
        }
        member(&name)?
    } else {
        let digits = r.take_while(|c| c.is_ascii_digit());
        match digits.parse() {
            Ok(index) if digits == "0" || !digits.starts_with('0') => Test::Index(index),
            _ => {
                return r.fail(
                    "expected a position from 0, * or a quoted name; filters, slices and \
                     positions from the end are not supported",
                )
            }
        }
    };
    if !r.eat("]") {
        return r.fail("expected ]; lists, slices and filters are not supported");
    }
    Ok(test)
}

fn x_path(r: &mut Reader, namespaces: &BTreeMap<String, String>) -> Result<Vec<(bool, Test)>> {
    let mut steps: Vec<(bool, Test)> = Vec::new();
    while !r.rest().is_empty() {
        let deep = r.eat("//");
        if !deep && !r.eat("/") {
            return r.fail(
                "expected /; predicates such as [1] or [@id='a'], functions and axes are not \
                 supported",
            );
        }
        if !matches!(steps.last(), None | Some((_, Test::Element(_)))) {
            return r.fail("only an element has anything below it");
        }
        let test = if r.eat("text()") {
            Test::Text
        } else if r.eat("comment()") {
            Test::Comment
        } else {
            let attribute = r.eat("@");
            let name = if r.eat("*") {
                None
            } else {
                let start = r.at;
                let word = |r: &mut Reader| {
                    let name = |c: char| c.is_alphanumeric() || "_-.".contains(c);
                    r.take_while(name).to_owned()
                };
                let mut local = word(r);
                let mut space = None;
                if r.eat(":") {
                    let Some(uri) = namespaces.get(&local) else {
                        r.at = start;
                        return r.fail("the prefix has no entry in \"namespaces\"");
                    };
                    space = Some(uri);
                    local = word(r);
                }
                if local.is_empty() {
                    return r.fail("expected a name, *, @name, text() or comment()");
                }
                // A name without a prefix is one in no namespace, as in XPath 1.0.
                let uri = space.map_or("", String::as_str);
                Some(format!("{{{uri}}}{local}"))
            };
            if attribute {
                Test::Attribute(name)
            } else {
                Test::Element(name)
            }
        };
        steps.push((deep, test));
    }
    ensure!(!steps.is_empty(), "path \"/\" names nothing");
    Ok(steps)
}

/// For each path of a profile, the steps that a place in a document has matched so far: bit
/// *n* is set when *n* steps lead there.
pub type Reached = Vec<u64>;

/// What a rule says of the node in hand, and its path as the profile has it.
pub struct Found<'r, T> {
    pub rule: &'r T,
    pub path: &'r str,
}

/// A profile made ready for one format.
#[derive(Default)]
pub struct Rules {
    paths: Vec<Path>,
    /// Paths of `paths` that are ignored; the arrays follow, then the tolerances.
    ignores: usize,
    arrays: Vec<ArrayRule>,
    tolerances: Vec<Tolerance>,
    /// Whether each path led to anything.
    used: Vec<bool>,
}

impl Rules {
    pub fn new(profile: &Profile, format: Format) -> Result<Rules> {
        let count = profile.ignore.len() + profile.arrays.len() + profile.tolerances.len();
        ensure!(
            count <= MAX_RULES,
            "a profile has at most {MAX_RULES} rules"
        );
        let mut out = Rules::default();
        let compile = |text: &str| Path::compile(text, format, &profile.namespaces);
        for text in &profile.ignore {
            let path = compile(text)?;
            out.paths.extend(path);
        }
        if out.paths.iter().any(|p| p.steps.is_empty()) {
            bail!("path \"$\" ignores the whole file");
        }
        out.ignores = out.paths.len();
        for rule in &profile.arrays {
            let path = compile(&rule.path)?;
            if rule.path.starts_with('/') {
                bail!(
                    "path {:?}: XML has no arrays; pair elements by a key in the Tree view",
                    rule.path
                );
            }
            ensure!(
                rule.key.as_deref() != Some(""),
                "path {:?}: \"key\" is empty",
                rule.path
            );
            ensure!(
                rule.key.is_none() || rule.order != Order::Strict,
                "path {:?}: elements are paired by a key or by a strict order, not both",
                rule.path
            );
            if let Some(path) = path {
                out.paths.push(path);
                out.arrays.push(rule.clone());
            }
        }
        for rule in &profile.tolerances {
            let path = compile(&rule.path)?;
            let limit = |number: &Option<serde_json::Number>| -> Result<Option<Decimal>> {
                let Some(number) = number else {
                    return Ok(None);
                };
                Decimal::parse(&number.to_string())
                    .filter(|d| !d.is_negative())
                    .map(Some)
                    .with_context(|| {
                        format!("path {:?}: a tolerance is a number from 0", rule.path)
                    })
            };
            let tolerance = Tolerance {
                absolute: limit(&rule.absolute)?,
                relative: limit(&rule.relative)?,
            };
            ensure!(
                tolerance.absolute.is_some() || tolerance.relative.is_some(),
                "path {:?}: give \"absolute\", \"relative\" or both",
                rule.path
            );
            if let Some(path) = path {
                out.paths.push(path);
                out.tolerances.push(tolerance);
            }
        }
        out.used = vec![false; out.paths.len()];
        Ok(out)
    }

    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    pub fn has_ignores(&self) -> bool {
        self.ignores > 0
    }

    /// The state at the top of a document.
    pub fn start(&self) -> Reached {
        vec![1; self.paths.len()]
    }

    /// The state at the child `node`, one `step` below `above`.
    pub fn below(&self, above: &Reached, step: &str, node: &Node) -> Reached {
        let next = |(path, &reached): (&Path, &u64)| {
            let mut out = 0;
            let mut left = reached;
            while left != 0 {
                let at = left.trailing_zeros() as usize;
                left &= left - 1;
                if let Some((deep, test)) = path.steps.get(at) {
                    if *deep {
                        out |= 1 << at;
                    }
                    if test.holds(step, node) {
                        out |= 1 << (at + 1);
                    }
                }
            }
            out
        };
        self.paths.iter().zip(above).map(next).collect()
    }

    fn matches(&self, rule: usize, reached: &Reached) -> bool {
        reached
            .get(rule)
            .is_some_and(|bits| (bits >> self.paths[rule].steps.len()) & 1 == 1)
    }

    /// The last of the rules in `among` that holds on every side there is. Later rules win, as
    /// in a list of file filters.
    fn last(&mut self, among: std::ops::Range<usize>, sides: &[&Reached]) -> Option<usize> {
        let found = among
            .rev()
            .find(|&rule| sides.iter().all(|r| self.matches(rule, r)))?;
        self.used[found] = true;
        Some(found)
    }

    /// The path that leaves out the node in hand, if one does.
    pub fn ignored(&mut self, sides: &[&Reached]) -> Option<&str> {
        let found = self.last(0..self.ignores, sides)?;
        Some(&self.paths[found].text)
    }

    /// As [`Self::ignored`] for one side, without noting that the rule was of use.
    pub fn leaves_out(&self, side: &Reached) -> bool {
        (0..self.ignores).any(|rule| self.matches(rule, side))
    }

    pub fn array(&mut self, sides: &[&Reached]) -> Option<Found<'_, ArrayRule>> {
        let first = self.ignores;
        let found = self.last(first..first + self.arrays.len(), sides)?;
        Some(Found {
            rule: &self.arrays[found - first],
            path: &self.paths[found].text,
        })
    }

    pub fn tolerance(&mut self, sides: &[&Reached]) -> Option<Found<'_, Tolerance>> {
        let first = self.ignores + self.arrays.len();
        let found = self.last(first..self.paths.len(), sides)?;
        Some(Found {
            rule: &self.tolerances[found - first],
            path: &self.paths[found].text,
        })
    }

    /// The paths that led to nothing in either file, or only to places where a later rule won.
    pub fn unused(&self) -> impl Iterator<Item = &str> {
        self.paths
            .iter()
            .zip(&self.used)
            .filter(|(_, used)| !**used)
            .map(|(path, _)| path.text.as_str())
    }

    /// Notes the ignore rules that hold anywhere in `node`, where both files are equal too.
    pub fn visit(&mut self, node: &Node, reached: &Reached) {
        if self.used.iter().all(|used| *used) || reached.iter().all(|bits| *bits == 0) {
            return;
        }
        for rule in 0..self.paths.len() {
            if self.matches(rule, reached) {
                self.used[rule] = true;
            }
        }
        for (step, child) in &node.children {
            let below = self.below(reached, step, child);
            self.visit(child, &below);
        }
    }
}
