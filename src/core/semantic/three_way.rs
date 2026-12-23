//! Three-way structured comparison: the changes of the left and right files from the base,
//! grouped by where they are in the base. Changes of both sides at one path, or one inside a
//! value the other changed, conflict unless both made the same change.
use super::{compare_with, parse, segments, write, Change, ChangeKind, Format, Ignored, Options};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeState {
    /// Only the left side changed it.
    Left,
    /// Only the right side changed it.
    Right,
    /// Both sides made the same change.
    Both,
    /// The sides changed it differently.
    Conflict,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MergeEntry {
    /// Where the outermost change is in the base.
    pub path: String,
    pub state: MergeState,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left: Vec<Change>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub right: Vec<Change>,
}

impl MergeEntry {
    /// The path on the left (0) or right (1) side of the node at [`Self::path`] in the base,
    /// when that side changed it.
    pub fn side_path(&self, side: usize) -> Option<String> {
        let changes = if side == 0 { &self.left } else { &self.right };
        if let Some(change) = changes.iter().find(|c| c.at[0] == self.path) {
            return Some(change.at[1].clone());
        }
        // each step of a path is one level, so the outer steps of a change inside it lead there
        let depth = segments(&self.path).len();
        let steps = segments(&changes.first()?.at[1]);
        Some(format!("${}", steps.get(..depth)?.concat()))
    }

    /// The paths on `side` of what it changed at [`Self::path`], and whether the base and that side
    /// hold the node there: an element that is gone or new has another one, or none, in its place.
    fn nodes(&self, side: usize) -> BTreeSet<(String, [bool; 2])> {
        let depth = segments(&self.path).len();
        let node = |change: &Change| {
            if change.at[0] == self.path {
                return Some((change.at[1].clone(), write::held(&change.kind)));
            }
            let steps = segments(&change.at[1]);
            let outer = steps.get(..depth)?.concat();
            Some((format!("${outer}"), [true; 2]))
        };
        let changes = if side == 0 { &self.left } else { &self.right };
        changes.iter().filter_map(node).collect()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ThreeWayReport {
    pub version: u32,
    pub format: Format,
    pub entries: Vec<MergeEntry>,
    pub errors: Vec<String>,
    pub policies: Vec<String>,
    #[serde(default)]
    pub options: Options,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// Changes of the left and right files that the profile leaves out, as in a two-way report.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_ignored: Vec<Ignored>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub right_ignored: Vec<Ignored>,
    #[serde(default, skip_serializing_if = "super::is_zero")]
    pub ignored_count: usize,
    /// What the schema of the profile says of the files, when they were checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<super::schema::SchemaReport>,
}

impl MergeEntry {
    /// Whether it is of new elements that go in at its path, where another entry may be of the
    /// element there.
    pub fn inserts(&self) -> bool {
        self.left.iter().chain(&self.right).any(inserts)
    }
}

impl ThreeWayReport {
    pub fn identical(&self) -> bool {
        self.errors.is_empty() && self.entries.is_empty()
    }

    pub fn conflicts(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.state == MergeState::Conflict)
            .count()
    }
}

/// How a step of a path sorts: positions by number, so `[10]` comes after `[9]`.
fn step_order(step: &str) -> (u8, usize, &str) {
    let open = step.rfind('[').unwrap_or(0);
    match step[open..]
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .and_then(|s| s.parse().ok())
    {
        Some(index) if !step[open..].starts_with("[\"") => (0, index, &step[..open]),
        _ => (1, 0, step),
    }
}

/// What makes two changes the same change: what it is, where it was and what it made.
fn sameness(change: &Change) -> (String, &str, &Option<String>, &str) {
    let to = if change.kind == ChangeKind::Moved {
        change.at[1].as_str()
    } else {
        ""
    };
    (
        format!("{:?}", change.kind),
        &change.at[0],
        &change.prints[1],
        to,
    )
}

pub fn compare_three(
    left: &str,
    base: &str,
    right: &str,
    format: Format,
    options: &Options,
) -> ThreeWayReport {
    let mut report = ThreeWayReport {
        version: 1,
        format,
        entries: Vec::new(),
        errors: Vec::new(),
        policies: vec![
            "Changes of the left and right files from the base, grouped by where they are in the base. A path both sides changed, or a change on one side inside a value the other side changed, is a conflict unless both made the same change. Values compare as in a two-way semantic comparison.".into(),
        ],
        options: options.clone(),
        notes: Vec::new(),
        left_ignored: Vec::new(),
        right_ignored: Vec::new(),
        ignored_count: 0,
        schema: None,
    };
    for (name, source) in [("Left", left), ("Base", base), ("Right", right)] {
        if let Err(e) = parse(source, format) {
            report.errors.push(format!("{name}: {e:#}; use Text view"));
        }
    }
    if !report.errors.is_empty() {
        return report;
    }
    let sides = [
        compare_with(base, left, format, options),
        compare_with(base, right, format, options),
    ];
    let mut changes = Vec::new();
    for (side, r) in sides.into_iter().enumerate() {
        report.errors.extend(r.errors);
        for note in r.notes {
            if !report.notes.contains(&note) {
                report.notes.push(note);
            }
        }
        report.ignored_count += r.ignored_count;
        if side == 0 {
            report.left_ignored = r.ignored;
        } else {
            report.right_ignored = r.ignored;
        }
        changes.extend(r.changes.into_iter().map(|c| (side, c)));
    }
    if !report.errors.is_empty() {
        return report;
    }
    changes.sort_by_cached_key(|(side, c)| {
        let order: Vec<(u8, usize, String)> = segments(&c.at[0])
            .into_iter()
            .map(|s| {
                let (a, b, c) = step_order(s);
                (a, b, c.to_owned())
            })
            .collect();
        (order, !inserts(c), *side)
    });
    // Where the last entry is, and whether it is of elements that go in there.
    let mut outer: (Vec<String>, bool) = Default::default();
    for (side, change) in changes {
        let steps: Vec<String> = segments(&change.at[0])
            .into_iter()
            .map(str::to_owned)
            .collect();
        let new = inserts(&change);
        let joins = match (outer.1, new) {
            (false, false) => steps.starts_with(&outer.0),
            (true, true) => steps == outer.0,
            // What goes in before an element is no change of that element.
            (true, false) => false,
            (false, true) => steps.len() > outer.0.len() && steps.starts_with(&outer.0),
        };
        if report.entries.is_empty() || !joins {
            report.entries.push(MergeEntry {
                path: change.at[0].clone(),
                state: MergeState::Left,
                left: Vec::new(),
                right: Vec::new(),
            });
            outer = (steps, new);
        }
        let entry = report.entries.last_mut().expect("an entry");
        if side == 0 {
            entry.left.push(change);
        } else {
            entry.right.push(change);
        }
    }
    report.entries = join_ambiguous(std::mem::take(&mut report.entries));
    for entry in &mut report.entries {
        entry.state = match (entry.left.is_empty(), entry.right.is_empty()) {
            (false, true) => MergeState::Left,
            (true, false) => MergeState::Right,
            _ => {
                let mut a: Vec<_> = entry.left.iter().map(sameness).collect();
                let mut b: Vec<_> = entry.right.iter().map(sameness).collect();
                a.sort();
                b.sort();
                if a == b {
                    MergeState::Both
                } else {
                    MergeState::Conflict
                }
            }
        };
    }
    report
}

/// Whether `change` puts a new element into an array whose elements have a key. Its path in the
/// base is where it goes, and that of the element that is there.
fn inserts(change: &Change) -> bool {
    change.kind == ChangeKind::Added && change.confidence == "array_key" && {
        let last = segments(&change.at[0]).pop();
        last.is_some_and(|step| write::position(step).is_some())
    }
}

/// Whether what `change` does to an array can be read in more than one way. With a key, only
/// which of two elements moved is unclear, and not the order that they are in now.
fn unclear(change: &Change) -> bool {
    change.ambiguous && !(change.kind == ChangeKind::Moved && change.confidence == "array_key")
}

/// The path of the outermost array holding the node at `path`, when it is in one.
fn outer_array(path: &str) -> Option<String> {
    let steps = segments(path);
    let at = steps.iter().position(|s| write::position(s).is_some())?;
    Some(format!("${}", steps[..at].concat()))
}

/// For each side, the XML elements of the base that have more or fewer nodes in them there. What
/// they hold is compared by position, so one node more at the start makes a change of each that
/// follows, and only all of them together are what that side did.
fn resized(entries: &[MergeEntry]) -> [BTreeSet<String>; 2] {
    let of = |changes: fn(&MergeEntry) -> &Vec<Change>| {
        let changes = entries.iter().flat_map(changes);
        let resizing =
            changes.filter(|c| matches!(c.kind, ChangeKind::Added | ChangeKind::Removed));
        let parent = |c: &Change| {
            let mut steps = segments(&c.at[0]);
            let last = steps.pop()?;
            write::position(last).map(|_| format!("${}", steps.concat()))
        };
        resizing.filter_map(parent).collect()
    };
    [of(|entry| &entry.left), of(|entry| &entry.right)]
}

/// What an element of an array is known by, as numbers: the names in it, and its values with the
/// names that lead to them. How many there are of each. `true`, `null` and an empty text are much
/// the same everywhere and tell nothing.
#[derive(Default)]
struct Marks {
    names: BTreeMap<u64, usize>,
    values: BTreeMap<u64, usize>,
    /// The value that a name leads to, when it leads to one only.
    single: BTreeMap<u64, Option<u64>>,
    /// Which of these names say what the element is, as `id` and `name` do.
    naming: BTreeSet<u64>,
    /// Which of the values are the names of XML elements, which many have.
    elements: BTreeSet<u64>,
}

/// Names of members that say which element it is, whatever else changed.
const NAMING: [&str; 5] = ["id", "name", "key", "uuid", "guid"];

impl Marks {
    /// With `deep`, what the XML elements inside it have is told from what it has itself.
    fn of(node: &super::Node, deep: bool) -> Marks {
        let mut marks = Marks::default();
        marks.collect(node, 0, deep);
        marks
    }

    fn collect(&mut self, node: &super::Node, path: u64, deep: bool) {
        use std::hash::{Hash, Hasher};
        let hash = |of: &dyn Fn(&mut std::hash::DefaultHasher)| {
            let mut hasher = std::hash::DefaultHasher::new();
            path.hash(&mut hasher);
            of(&mut hasher);
            hasher.finish()
        };
        let value = node.value.as_deref().unwrap_or_default();
        if !value.is_empty() && !matches!(&node.kind[..], "bool" | "null") {
            let mark = hash(&|h| (&node.kind, value).hash(h));
            *self.values.entry(mark).or_default() += 1;
            if node.kind == "element" {
                self.elements.insert(mark);
            }
            let first = !self.single.contains_key(&path);
            self.single.insert(path, first.then_some(mark));
        }
        for (step, child) in &node.children {
            // Where something is in a list inside the element tells nothing of the element.
            let path = match write::position(step) {
                Some(_) if deep && child.kind == "element" => hash(&|h| "/".hash(h)),
                Some(_) => path,
                None => {
                    let outer = path;
                    let path = hash(&|h| step.hash(h));
                    *self.names.entry(path).or_default() += 1;
                    let name = step.trim_matches(|c: char| !c.is_alphanumeric());
                    if outer == 0 && NAMING.iter().any(|n| name.eq_ignore_ascii_case(n)) {
                        self.naming.insert(path);
                    }
                    path
                }
            };
            self.collect(child, path, deep);
        }
    }

    fn all(&self) -> impl Iterator<Item = (u64, usize)> + '_ {
        self.names
            .iter()
            .chain(&self.values)
            .map(|(mark, n)| (*mark, *n))
    }
}

/// What a side did to the elements of an array that are compared by their place.
#[derive(Default)]
struct Rearranged {
    /// Whether an element, or a value in one, is at another place now. The changes there, which go
    /// by place, are then not each a change of its own.
    moved: bool,
    /// The steps to elements that gave way to another one: their changes belong together.
    replaced: BTreeSet<String>,
}

/// A mark that is in more elements than this tells one from another too little to look for it.
const COMMON: usize = 32;

impl Rearranged {
    fn new(base: &super::Node, side: &super::Node) -> Rearranged {
        let elements = |node| {
            let node: &super::Node = node;
            let children = node.children.iter();
            children.filter(|(step, _)| write::position(step).is_some())
        };
        let marks = |node| -> BTreeMap<&String, (String, Marks)> {
            let marked =
                |(step, node)| (step, (super::node_fingerprint(node), Marks::of(node, true)));
            elements(node).map(marked).collect()
        };
        let [before, after] = [marks(base), marks(side)];
        let same = |step: &String| {
            let print = |of: &BTreeMap<&String, (String, Marks)>| of.get(step).map(|e| e.0.clone());
            print(&before) == print(&after)
        };
        let changed: Vec<&String> = before.keys().chain(after.keys()).copied().collect();
        let changed: BTreeSet<&String> = changed.into_iter().filter(|step| !same(step)).collect();

        // How many elements of the base have a mark, and which of those that changed.
        let mut having: BTreeMap<u64, usize> = BTreeMap::new();
        let mut places: BTreeMap<u64, Vec<&String>> = BTreeMap::new();
        for (step, (_, marks)) in &before {
            for (mark, _) in marks.all() {
                *having.entry(mark).or_default() += 1;
                if changed.contains(step) {
                    places.entry(mark).or_default().push(step);
                }
            }
        }
        let having = |mark: u64| having.get(&mark).copied().unwrap_or(0);
        // The rarer a mark, the more it says that two elements are the same one.
        let likeness = |a: &Marks, b: &Marks, mark: u64| {
            let n = |of: &Marks| of.names.get(&mark).or(of.values.get(&mark)).copied();
            let both = n(a).unwrap_or(0).min(n(b).unwrap_or(0));
            both as u64 * (1 << 20) / having(mark).max(1) as u64
        };
        let elsewhere = |step: &String, is: &Marks| {
            let mut like: BTreeMap<&String, (u64, bool)> = BTreeMap::new();
            for (mark, _) in is.all().filter(|(mark, _)| having(*mark) <= COMMON) {
                // The names of XML elements alone say nothing: one that was put around another can
                // have the name of its neighbours.
                let tells = is.elements.is_empty()
                    || is.values.contains_key(&mark) && !is.elements.contains(&mark);
                for place in places.get(&mark).into_iter().flatten() {
                    let like = like.entry(place).or_default();
                    like.0 += likeness(&before[*place].1, is, mark);
                    like.1 |= tells;
                }
            }
            let (own, _) = like.remove(step).unwrap_or_default();
            like.into_values()
                .any(|(other, tells)| tells && other > own)
        };

        // The value that only one element of `of` has, and where that is.
        let only = |of: &BTreeMap<&String, (String, Marks)>| {
            let mut found: BTreeMap<u64, Option<String>> = BTreeMap::new();
            for (step, (_, marks)) in of {
                for (mark, n) in &marks.values {
                    let first = !found.contains_key(mark) && *n == 1;
                    found.insert(*mark, first.then(|| (*step).clone()));
                }
            }
            found
        };
        let [was_only, is_only] = [only(&before), only(&after)];

        // Whole elements, then those that are more like another one, then those that have a value
        // of another one and none left that only they had.
        let lost: BTreeSet<&String> = changed
            .iter()
            .filter_map(|step| before.get(*step).map(|(print, _)| print))
            .collect();
        let mut moved = changed.iter().any(|step| {
            let is = after.get(*step);
            is.is_some_and(|(print, marks)| lost.contains(print) || elsewhere(step, marks))
        });
        if !moved {
            let itself = |step: &String| {
                let is = after.get(step).map(|(_, marks)| &marks.values);
                let own = |mark| was_only.get(mark).and_then(Option::as_ref) == Some(step);
                is.is_some_and(|values| values.keys().any(own))
            };
            moved = was_only.iter().any(|(mark, was)| {
                let is = is_only.get(mark).and_then(Option::as_ref);
                let places = was.as_ref().zip(is);
                places.is_some_and(|(was, is)| was != is && !itself(is))
            });
        }

        // An XML element is still the same one when another was put around what it has, or taken away
        // from around that.
        let xml = before.values().any(|(_, marks)| !marks.elements.is_empty());
        let flat = [base, side].map(|node| -> BTreeMap<&String, Marks> {
            let marked = |(step, node)| (step, Marks::of(node, false));
            elements(node).filter(|_| xml).map(marked).collect()
        });
        let mut flat_having: BTreeMap<u64, usize> = BTreeMap::new();
        for (mark, _) in flat[0].values().flat_map(Marks::all) {
            *flat_having.entry(mark).or_default() += 1;
        }
        // Whether the element kept its own name: one inside it can have an `id` as well.
        let named = |step: &String| {
            let (Some((_, was)), Some((_, is))) = (before.get(step), after.get(step)) else {
                return false;
            };
            let names = was.naming.iter();
            let mut names = names.filter_map(|name| was.single.get(name)?.as_ref());
            names.any(|mark| having(*mark) == 1 && is.values.contains_key(mark))
        };
        let having = |mark: u64| match xml {
            true => flat_having.get(&mark).copied().unwrap_or(0),
            false => having(mark),
        };
        let count = before.len();
        let gave_way = |step: &&&String| {
            if named(step) {
                return false;
            }
            let (was, is) = match xml {
                true => (flat[0].get(**step), flat[1].get(**step)),
                false => (
                    before.get(**step).map(|e| &e.1),
                    after.get(**step).map(|e| &e.1),
                ),
            };
            let (Some(was), Some(is)) = (was, is) else {
                return false;
            };
            // What tells the element from the others: whether its name is left, or else half of it.
            let known = |mark: &&u64| having(**mark) == 1 || 2 * having(**mark) <= count;
            let telling: Vec<&u64> = was.values.keys().filter(known).collect();
            let kept = telling.iter().filter(|mark| is.values.contains_key(**mark));
            let kept: BTreeSet<&u64> = kept.copied().collect();
            let more =
                |a: &Marks, b: &Marks| a.names.keys().any(|name| !b.names.contains_key(name));
            2 * kept.len() < telling.len() || kept.is_empty() && more(was, is) && more(is, was)
        };
        let replaced = changed
            .iter()
            .filter(gave_way)
            .map(|step| (*step).clone())
            .collect();
        Rearranged { moved, replaced }
    }
}

/// The changes of a side that are taken together or not at all, by where they are in the base.
struct HeldBack<'a> {
    base: &'a super::Node,
    sides: [super::Node; 2],
    options: &'a Options,
    format: Format,
    /// The arrays and XML elements in which a side moved what they hold.
    places: [BTreeSet<String>; 2],
    /// The elements of arrays that a side put another one in place of.
    elements: [BTreeSet<String>; 2],
    /// What each side did to the arrays looked at already.
    known: [BTreeMap<String, Rearranged>; 2],
    /// The elements that belong with an element, as a side moved one of them from one list to
    /// another. With `*` after a list, all that belong with its elements; also without it for a
    /// list with more or fewer elements now.
    linked: [BTreeMap<String, BTreeSet<String>>; 2],
    /// The arrays whose elements a key pairs, which are merged as a whole: what both sides added to
    /// one, took from it and moved in it. In `linked` that is the array with [`WHOLE`] after it.
    keyed: BTreeSet<String>,
    /// Those of `keyed` that are left to the user.
    kept: BTreeSet<String>,
}

/// Behind the path of an array that a key pairs, for its elements as a whole.
const WHOLE: char = '#';

/// The array that `entry` adds an element to, takes one from or moves one in.
fn array_of(entry: &MergeEntry) -> Option<String> {
    let steps = segments(&entry.path);
    let (last, array) = steps.split_last()?;
    write::position(last)?;
    let shape = |c: &Change| {
        c.at[0] == entry.path
            && matches!(
                c.kind,
                ChangeKind::Added | ChangeKind::Removed | ChangeKind::Moved
            )
    };
    let mut changes = entry.left.iter().chain(&entry.right);
    changes.any(shape).then(|| format!("${}", array.concat()))
}

/// The elements of a list that a side changed: what each is in the base and on that side, by its
/// step. Or those of all lists in what one entry is of, by the steps from there.
struct ListPair {
    /// The path of the list, or of the entry.
    list: String,
    /// Whether it is of an entry, all of which is taken or left.
    whole: bool,
    /// Whether a key pairs the elements of the list. Then only those that one of the two does not
    /// have are here: the others are the same ones, wherever they are.
    keyed: bool,
    was: BTreeMap<String, String>,
    is: BTreeMap<String, String>,
    /// The texts in these elements, with the names that lead to them, and the steps to the elements
    /// that have them: in the base and on that side.
    texts: [Texts; 2],
}

type Texts = BTreeMap<String, BTreeSet<String>>;

/// What is between the names that lead to a text and the text.
const TEXT: char = '\0';

/// Puts the texts and numbers in `node`, which `path` leads to, into `out` for the element at `step`.
/// Where they are in a list tells nothing of the element.
fn texts_in(node: &super::Node, path: &str, step: &str, out: &mut Texts) {
    let value = node.value.as_deref().unwrap_or_default();
    let path = match &node.kind[..] {
        "element" => format!("{path}/{value}"),
        "string" | "text" | "attribute" | "number" => {
            let text = format!("{path}{TEXT}{value}");
            out.entry(text).or_default().insert(step.to_owned());
            return;
        }
        _ => path.to_owned(),
    };
    for (name, child) in &node.children {
        match write::position(name) {
            Some(_) => texts_in(child, &path, step, out),
            None => texts_in(child, &format!("{path}{name}"), step, out),
        }
    }
}

/// The name that `element` has itself, and not something in a list in it: where that is, and what it
/// is. The outermost one, and of several there the first of [`NAMING`].
fn own_name(element: &super::Node) -> Option<(String, &str)> {
    let mut level = vec![(String::new(), element)];
    while !level.is_empty() {
        let mut inner = Vec::new();
        let mut names = Vec::new();
        for (path, node) in &level {
            for (step, child) in &node.children {
                let mut text = child;
                let name = match write::position(step) {
                    None => step.trim_matches(|c: char| !c.is_alphanumeric()),
                    // `<name>x</name>` in XML.
                    Some(_) if child.kind == "element" => {
                        match child.children.values().next() {
                            Some(only) if child.children.len() == 1 => text = only,
                            _ => continue,
                        }
                        child.value.as_deref().unwrap_or_default()
                    }
                    Some(_) => continue,
                };
                let at = NAMING.iter().position(|n| name.eq_ignore_ascii_case(n));
                let value = text.value.as_deref().filter(|_| text.children.is_empty());
                if let (Some(at), Some(value)) = (at, value) {
                    names.push((at, format!("{path}/{name}"), value));
                } else if write::position(step).is_none() {
                    inner.push((format!("{path}/{name}"), child));
                }
            }
        }
        if let Some((_, path, name)) = names.into_iter().min() {
            return Some((path, name));
        }
        level = inner;
    }
    None
}

/// Takes out of `texts` those of elements that are still the same one at their place: another text
/// in it is an edit, and did not come from elsewhere. Such an element has the name that it had, by
/// `names`, or without a name most of its texts. And takes out the numbers, which tell too little.
fn only_of_others(texts: &mut [Texts; 2], names: &[BTreeMap<String, String>; 2]) {
    let mut kept: BTreeMap<&String, [usize; 2]> = BTreeMap::new();
    for (text, steps) in &texts[0] {
        for step in steps {
            let still = texts[1].get(text).is_some_and(|there| there.contains(step));
            let count = kept.entry(step).or_default();
            count[0] += 1;
            count[1] += usize::from(still);
        }
    }
    let same: BTreeSet<String> = kept
        .into_iter()
        .filter(|(step, [all, still])| match names[0].get(*step) {
            Some(name) => names[1].get(*step) == Some(name),
            None => 2 * still > *all,
        })
        .map(|(step, _)| step.clone())
        .collect();
    for texts in texts {
        texts.retain(|text, steps| {
            steps.retain(|step| !same.contains(step));
            let value = text.split(TEXT).nth(1).unwrap_or_default().trim();
            // A text in JSON, YAML and TOML is in quotes here.
            let number = value.trim_matches('"').parse::<f64>().is_ok();
            !steps.is_empty() && !number && !matches!(value, "" | "\"\"")
        });
    }
}

/// Whether an element of a list is a number, or an XML element with nothing but one in it.
fn is_number(element: &super::Node) -> bool {
    let mut inside = element.children.values();
    match (&element.kind[..], inside.next(), inside.next()) {
        ("number", ..) => true,
        ("element", Some(text), None) if text.kind == "text" => {
            let text = text.value.as_deref().unwrap_or_default();
            text.trim().parse::<f64>().is_ok()
        }
        _ => false,
    }
}

/// Puts what the lists of `node`, and with `deep` those further in, hold into `out` by the steps to
/// it, which start with `path`. `true`, `null` and an empty text are in many lists by chance, and
/// are left out. So is the text in an XML element: that is its value, and it counts with the element.
fn list_elements(
    node: &super::Node,
    deep: bool,
    path: &str,
    out: &mut BTreeMap<String, (String, bool)>,
    (texts, names): (&mut Texts, &mut BTreeMap<String, String>),
) {
    for (step, element) in &node.children {
        let empty = element.value.as_deref().unwrap_or_default().is_empty()
            || matches!(&element.kind[..], "bool" | "null" | "text");
        let path = format!("{path}{step}");
        if write::position(step).is_some() && !(empty && element.children.is_empty()) {
            let number = is_number(element);
            let print = super::node_fingerprint(element);
            out.insert(path.clone(), (print, number));
            // The elements of a list in a list are here themselves.
            if !element.children.is_empty() && !(deep && element.kind == "array") {
                texts_in(element, "", &path, texts);
                if let Some((at, name)) = own_name(element) {
                    names.insert(path.clone(), format!("{at}{TEXT}{name}"));
                }
            }
        }
        if deep {
            list_elements(element, deep, &path, out, (&mut *texts, &mut *names));
        }
    }
}

/// Puts the values of the members `keys` of the elements in the lists of `node` into `out`: an
/// element that was edited on its way is known by them.
fn keys_in(
    node: &super::Node,
    path: &str,
    keys: &[String],
    out: &mut BTreeMap<String, (String, bool)>,
) {
    for (step, child) in &node.children {
        let path = format!("{path}{step}");
        if write::position(step).is_some() {
            for key in keys {
                let value = child.children.get(key).and_then(|key| key.value.as_ref());
                if let Some(value) = value {
                    out.insert(format!("{path}{key}"), (format!("{TEXT}{value}"), false));
                }
            }
        }
        keys_in(child, &path, keys, out);
    }
}

impl ListPair {
    fn new(
        list: String,
        whole: bool,
        nodes: [Option<&super::Node>; 2],
        apart: Option<[BTreeMap<usize, String>; 2]>,
        keys: &[String],
    ) -> ListPair {
        let mut elements = [BTreeMap::new(), BTreeMap::new()];
        let mut texts = [Texts::new(), Texts::new()];
        let mut names = [BTreeMap::new(), BTreeMap::new()];
        for (n, node) in nodes.into_iter().enumerate() {
            if let Some(node) = node {
                let told = (&mut texts[n], &mut names[n]);
                list_elements(node, whole, "", &mut elements[n], told);
                if whole {
                    keys_in(node, "", keys, &mut elements[n]);
                }
            }
        }
        if let Some(apart) = &apart {
            for (n, apart) in apart.iter().enumerate() {
                let alone = |step: &String| {
                    write::position(step).is_some_and(|(_, at)| apart.contains_key(&at))
                };
                elements[n].retain(|step, _| alone(step));
                names[n].retain(|step, _| alone(step));
                texts[n].retain(|_, steps| {
                    steps.retain(alone);
                    !steps.is_empty()
                });
            }
            // One that was edited on its way is known by its key.
            for (n, apart) in apart.iter().enumerate() {
                let known = |(at, key)| (format!("key[{at}]"), (format!("{TEXT}{key}"), false));
                elements[n].extend(apart.iter().map(known));
            }
            // One that went and one that came are two elements, also at the same place.
            let there = |step: &String| format!("+{step}");
            let is = std::mem::take(&mut elements[1]).into_iter();
            elements[1] = is.map(|(step, print)| (there(&step), print)).collect();
            let is = std::mem::take(&mut names[1]).into_iter();
            names[1] = is.map(|(step, name)| (there(&step), name)).collect();
            for steps in texts[1].values_mut() {
                *steps = steps.iter().map(there).collect();
            }
        }
        only_of_others(&mut texts, &names);
        // A number that gave way to another one was edited: the same number in another list, such as
        // the port of another service, does not tell that it is from there.
        let [was, is] = &elements;
        let edited: BTreeSet<String> = match was.len() == is.len() {
            true => was
                .iter()
                .filter(|(step, (_, number))| *number && is.get(*step).is_some_and(|is| is.1))
                .map(|(step, _)| step.clone())
                .collect(),
            false => BTreeSet::new(),
        };
        let [was, is] = elements.map(|mut elements| {
            elements.retain(|step, _| !edited.contains(step));
            let print = |(step, (print, _))| (step, print);
            elements.into_iter().map(print).collect()
        });
        ListPair {
            list,
            whole,
            keyed: apart.is_some(),
            was,
            is,
            texts,
        }
    }

    /// What the change of the element at `step` is known by.
    fn place(&self, step: &str) -> String {
        match (self.whole, self.keyed) {
            (true, _) => self.list.clone(),
            (_, true) => format!("{}{WHOLE}", self.list),
            _ => format!("{}{step}", self.list),
        }
    }

    /// Calls `found` with what is in `a` more often than in `b`, and the places in `a` that it is
    /// not at in `b`.
    fn more<'a>(
        &self,
        [a, b]: [&'a BTreeMap<String, String>; 2],
        found: &mut BTreeMap<&'a String, BTreeSet<String>>,
    ) {
        let count = |of: &'a BTreeMap<String, String>| {
            let mut n: BTreeMap<&String, usize> = BTreeMap::new();
            for print in of.values() {
                *n.entry(print).or_default() += 1;
            }
            n
        };
        let [in_a, in_b] = [count(a), count(b)];
        for (step, print) in a {
            if in_a[print] > in_b.get(print).copied().unwrap_or(0) && b.get(step) != Some(print) {
                found.entry(print).or_default().insert(self.place(step));
            }
        }
    }
}

/// A place in a list that a side changed: the list in the base and on that side, and the steps to
/// the element from there.
struct ListPlace<'a> {
    list: String,
    there: String,
    step: &'a str,
}

/// The lists that lead to `entry`, outermost first, as `side` has them when it changed something.
fn lists(entry: &MergeEntry, side: usize) -> Vec<ListPlace<'_>> {
    let steps = segments(&entry.path);
    let there = entry.side_path(side).unwrap_or_default();
    let there = segments(&there);
    let positions =
        (0..steps.len().min(there.len())).filter(|&n| write::position(steps[n]).is_some());
    let place = |n: usize| ListPlace {
        list: format!("${}", steps[..n].concat()),
        there: format!("${}", there[..n].concat()),
        step: steps[n],
    };
    positions.map(place).collect()
}

impl HeldBack<'_> {
    /// What `side` did to the list at `place`: nothing that matters when its elements are paired
    /// by a key.
    fn rearranged(&mut self, side: usize, place: &ListPlace) -> &Rearranged {
        if !self.known[side].contains_key(&place.list) {
            let paths = [&place.list[..], &place.there];
            let found = [
                write::find(self.base, paths[0]),
                write::find(&self.sides[side], paths[1]),
            ];
            let did = match found {
                [Some(a), Some(b)] if self.apart(side, paths).is_none() => Rearranged::new(a, b),
                _ => Rearranged::default(),
            };
            self.known[side].insert(place.list.clone(), did);
        }
        &self.known[side][&place.list]
    }

    /// Holds the changes of `side` back that belong with the one at `place`. Whether there are new
    /// ones.
    fn hold(&mut self, side: usize, place: &ListPlace) -> bool {
        let did = self.rearranged(side, place);
        let (moved, replaced) = (did.moved, did.replaced.contains(place.step));
        let element = format!("{}{}", place.list, place.step);
        moved && self.places[side].insert(place.list.clone())
            || replaced && self.elements[side].insert(element)
    }

    /// Finds the elements that a side took out of one list and put into another: what it did at both
    /// places belongs together.
    fn link(&mut self, entries: &[MergeEntry]) {
        type Places<'a> = BTreeMap<&'a String, BTreeSet<String>>;
        let rules = self.options.profile.iter().flat_map(|p| &p.arrays);
        let keys: BTreeSet<&String> = rules
            .filter_map(|rule| rule.key.as_ref())
            .chain(&self.options.array_key)
            .collect();
        let step = |key| serde_json::to_string(key).map(|key| format!("[{key}]"));
        let keys: Vec<String> = keys.into_iter().flat_map(step).collect();
        let sides = [0, 1].map(|side| {
            // Those that lead to an entry, and all there is in what an entry is of: also a list that
            // is gone or new, and one in an element of another.
            let mut found: BTreeSet<(String, String, bool, [bool; 2])> = BTreeSet::new();
            for entry in entries {
                for (there, held) in entry.nodes(side) {
                    // It can be of an array as a whole.
                    if held == [true; 2] && self.apart(side, [&entry.path, &there]).is_some() {
                        found.insert((entry.path.clone(), there.clone(), false, held));
                    }
                    found.insert((entry.path.clone(), there, true, held));
                }
                let lists = lists(entry, side).into_iter();
                found.extend(lists.map(|at| (at.list, at.there, false, [true; 2])));
            }
            let pair = |(list, there, whole, held): (String, String, bool, [bool; 2])| {
                let was = write::find(self.base, &list).filter(|_| held[0]);
                let is = write::find(&self.sides[side], &there).filter(|_| held[1]);
                (whole || was.is_some() && is.is_some()).then(|| {
                    let paths = [&list[..], &there];
                    let apart = (!whole).then(|| self.apart(side, paths)).flatten();
                    ListPair::new(list, whole, [was, is], apart, &keys)
                })
            };
            let pairs: Vec<ListPair> = found.into_iter().filter_map(pair).collect();
            pairs
        });
        let keyed = sides.iter().flatten().filter(|pair| pair.keyed);
        self.keyed = keyed.map(|pair| pair.list.clone()).collect();
        for (linked, pairs) in self.linked.iter_mut().zip(&sides) {
            let [mut from, mut to] = [Places::new(), Places::new()];
            for pair in pairs {
                pair.more([&pair.was, &pair.is], &mut from);
                pair.more([&pair.is, &pair.was], &mut to);
            }
            // An element can have changed on the way: then by a text that one had, and one has now.
            let mut texts = [Places::new(), Places::new()];
            for pair in pairs {
                for (n, found) in texts.iter_mut().enumerate() {
                    for (text, steps) in &pair.texts[n] {
                        if steps.len() == 1 && !pair.texts[1 - n].contains_key(text) {
                            let places = steps.iter().map(|step| pair.place(step));
                            found.entry(text).or_default().extend(places);
                        }
                    }
                }
            }
            let [from_text, to_text] = texts;
            from.extend(from_text);
            to.extend(to_text);
            for (print, from) in &from {
                let Some(to) = to.get(print) else { continue };
                let places: BTreeSet<&String> = from.iter().chain(to).collect();
                if places.len() <= COMMON {
                    for place in &places {
                        let with = linked.entry((*place).clone()).or_default();
                        with.extend(places.iter().map(|other| (*other).clone()));
                    }
                }
            }
            // An entry can be for a list as a whole. With more or fewer elements, each entry in it is.
            for pair in pairs {
                let steps: BTreeSet<_> = pair.was.keys().chain(pair.is.keys()).collect();
                let places = steps.iter().map(|step| pair.place(step));
                let tied: BTreeSet<String> = places
                    .filter_map(|place| linked.get(&place))
                    .flatten()
                    .cloned()
                    .collect();
                if !tied.is_empty() {
                    if !pair.whole && !pair.keyed && pair.was.len() != pair.is.len() {
                        let with = linked.entry(pair.list.clone()).or_default();
                        with.extend(tied.iter().cloned());
                    }
                    let with = linked.entry(format!("{}*", pair.list)).or_default();
                    with.extend(tied);
                }
            }
        }

        // What there is once, and both took from its place and put each into another: it would be
        // there twice.
        let mut places = Places::new();
        for pair in sides.iter().flatten() {
            for (step, print) in &pair.was {
                places.entry(print).or_default().insert(pair.place(step));
            }
        }
        let moved = sides.each_ref().map(|pairs| {
            let [mut from, mut to] = [Places::new(), Places::new()];
            for pair in pairs {
                let moves = |a: &BTreeMap<String, String>, step, print| a.get(step) != Some(print);
                let place = |step: &String| pair.place(step);
                for (step, print) in &pair.was {
                    if moves(&pair.is, step, print) {
                        from.entry(print).or_default().insert(place(step));
                    }
                }
                for (step, print) in &pair.is {
                    if moves(&pair.was, step, print) {
                        to.entry(print).or_default().insert(place(step));
                    }
                }
            }
            [from, to]
        });
        let [[left_from, left_to], [right_from, right_to]] = &moved;
        for (print, from) in left_from {
            let only = places.get(print).is_some_and(|places| places.len() == 1);
            let to = [left_to.get(print), right_to.get(print)];
            if let (true, true, [Some(left), Some(right)]) =
                (only, right_from.contains_key(print), to)
            {
                if left != right {
                    self.hold_places(0, from.iter().chain(left).cloned());
                    self.hold_places(1, from.iter().chain(right).cloned());
                }
            }
        }
    }

    /// Holds back what `side` did to the elements that belong with the one at `place`.
    fn hold_linked(&mut self, side: usize, place: &str) -> bool {
        // Once is enough: nothing is taken out of the elements again.
        let with = self.linked[side].remove(place).unwrap_or_default();
        self.hold_places(side, with)
    }

    /// Holds back what `side` did at `places`. Whether there is something new.
    fn hold_places(&mut self, side: usize, places: impl IntoIterator<Item = String>) -> bool {
        let mut more = false;
        for place in places {
            more |= match place.strip_suffix(WHOLE) {
                Some(array) => self.kept.insert(array.to_owned()),
                None => self.elements[side].insert(place),
            };
        }
        more
    }

    /// Notes what belongs with `entry`, which is left to the user: with it left out, the other
    /// changes there would be a part of what a side did, and lose one element and double another.
    /// Whether there is something new.
    fn leave(&mut self, entry: &MergeEntry) -> bool {
        let mut more = false;
        for side in 0..2 {
            for place in lists(entry, side) {
                more |= self.hold(side, &place);
                more |= self.hold_linked(side, &format!("{}{}", place.list, place.step));
                more |= self.hold_linked(side, &place.list);
            }
            more |= self.hold_linked(side, &format!("{}*", entry.path));
        }
        if let Some(array) = array_of(entry).filter(|array| self.keyed.contains(array)) {
            for side in 0..2 {
                more |= self.hold_linked(side, &format!("{array}{WHOLE}"));
            }
            more |= self.kept.insert(array);
        }
        more
    }

    /// Whether `entry` is left to the user, by what is known so far.
    fn holds_entry(&self, entry: &MergeEntry) -> bool {
        let array = array_of(entry).unwrap_or_else(|| entry.path.clone());
        if self.kept.contains(&array) {
            return true;
        }
        let sides = match entry.state {
            MergeState::Left => 0..1,
            MergeState::Right => 1..2,
            // What both did is taken with the rest of either side.
            MergeState::Both => 0..2,
            MergeState::Conflict => return true,
        };
        sides.into_iter().all(|side| self.holds(side, &entry.path))
    }

    /// Follows what belongs with the entries that are left to the user, one after the other, to the
    /// end: to do that with each merge would take one for every step.
    fn settle(
        &mut self,
        entries: &[MergeEntry],
        check_cancel: &impl Fn() -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let mut more = true;
        while more {
            more = false;
            // Both ways, as one may lead to the next or to the one before.
            for (n, entry) in entries.iter().chain(entries.iter().rev()).enumerate() {
                if n % 256 == 0 {
                    check_cancel()?;
                }
                if self.holds_entry(entry) {
                    more |= self.leave(entry);
                }
            }
        }
        Ok(())
    }

    /// Holds back what one side moved or replaced where the other side changed the same element:
    /// what the paths tell is then of two elements, and not of one that both changed.
    fn hold_overlaps(&mut self, entries: &[MergeEntry]) {
        /// The first place there of each side, and whether both did the same.
        type Element<'a> = ([Option<ListPlace<'a>>; 2], bool);
        let mut touched: BTreeMap<String, BTreeMap<&str, Element>> = BTreeMap::new();
        for entry in entries {
            for side in 0..2 {
                for place in lists(entry, side) {
                    let list = touched.entry(place.list.clone()).or_default();
                    let element = list.entry(place.step).or_insert(([None, None], true));
                    element.1 &= entry.state == MergeState::Both;
                    element.0[side].get_or_insert(place);
                }
            }
        }
        for list in touched.values() {
            let mut alone = [None, None];
            let mut same = false;
            for (places, both) in list.values() {
                match places {
                    [Some(left), Some(right)] => {
                        same |= *both;
                        if !both {
                            self.hold(0, left);
                            self.hold(1, right);
                        }
                    }
                    [Some(left), None] => alone[0] = Some(left),
                    [None, Some(right)] => alone[1] = Some(right),
                    [None, None] => {}
                }
            }
            // Something that both moved away from one place, and each to another.
            if let ([Some(left), Some(right)], true) = (alone, same) {
                if self.rearranged(0, left).moved && self.rearranged(1, right).moved {
                    self.hold(0, left);
                    self.hold(1, right);
                }
            }
        }
    }

    /// The elements of an array that only the base has, and those that only `side` has, with their
    /// keys, when a key pairs them, whatever their places.
    fn apart(
        &self,
        side: usize,
        [place, there]: [&str; 2],
    ) -> Option<[BTreeMap<usize, String>; 2]> {
        let array = |root, path| write::find(root, path).filter(|node| node.kind == "array");
        let arrays = [array(self.base, place)?, array(&self.sides[side], there)?];
        let key = super::array_key(self.base, place, self.options, self.format)?;
        let keys = arrays.map(|array| super::element_keys(&super::elements(array), &key));
        let [Some(was), Some(is)] = keys else {
            return None;
        };
        let without = |these: &[String], others: &[String]| {
            let others: BTreeSet<&String> = others.iter().collect();
            let alone = these.iter().enumerate();
            let alone = alone.filter(|(_, key)| !others.contains(key));
            alone.map(|(at, key)| (at, key.clone())).collect()
        };
        Some([without(&was, &is), without(&is, &was)])
    }

    /// Whether the change of `side` at `path` is one of those held back.
    fn holds(&self, side: usize, path: &str) -> bool {
        if self.places[side].is_empty() && self.elements[side].is_empty() {
            return false;
        }
        let steps = segments(path);
        (0..steps.len()).any(|n| {
            let list = write::position(steps[n]).is_some();
            list && self.places[side].contains(&format!("${}", steps[..n].concat()))
                || self.elements[side].contains(&format!("${}", steps[..=n].concat()))
        })
    }
}

/// `entries` with those inside an array that both sides changed, when a change in it pairs
/// elements ambiguously, as one entry for the whole array: taking the changes of each side
/// one by one could mix two readings of the array.
fn join_ambiguous(entries: Vec<MergeEntry>) -> Vec<MergeEntry> {
    let arrays: BTreeSet<String> = entries
        .iter()
        .flat_map(|e| e.left.iter().chain(&e.right))
        .filter(|c| unclear(c))
        .filter_map(|c| outer_array(&c.at[0]))
        .collect();
    if arrays.is_empty() {
        return entries;
    }
    let inside = |entry: &MergeEntry| {
        let steps = segments(&entry.path);
        arrays
            .iter()
            .map(|a| (segments(a), a))
            .filter(|(a, _)| steps.len() > a.len() && steps.starts_with(a))
            .min_by_key(|(a, _)| a.len())
            .map(|(_, a)| a.clone())
    };
    let flush = |group: Option<(String, Vec<MergeEntry>)>, out: &mut Vec<MergeEntry>| {
        let Some((path, group)) = group else { return };
        let both =
            group.iter().any(|e| !e.left.is_empty()) && group.iter().any(|e| !e.right.is_empty());
        if !both {
            out.extend(group);
            return;
        }
        let mut joined = MergeEntry {
            path,
            state: MergeState::Conflict,
            left: Vec::new(),
            right: Vec::new(),
        };
        for e in group {
            joined.left.extend(e.left);
            joined.right.extend(e.right);
        }
        out.push(joined);
    };
    let mut out = Vec::new();
    let mut group: Option<(String, Vec<MergeEntry>)> = None;
    for entry in entries {
        let array = inside(&entry);
        if group.as_ref().map(|(a, _)| a) != array.as_ref() {
            flush(group.take(), &mut out);
        }
        match array {
            Some(a) => group.get_or_insert_with(|| (a, Vec::new())).1.push(entry),
            None => out.push(entry),
        }
    }
    flush(group, &mut out);
    out
}

/// The base text with the node of `entry` taken from the left (0) or right (1) side.
pub fn take(
    entry: &MergeEntry,
    side: usize,
    [left, base, right]: [&str; 3],
    format: Format,
) -> Result<String, write::Refusal> {
    let (path, held) = source(entry, side)?;
    let text = if side == 0 { left } else { right };
    write::copy_value((text, &path), (base, &entry.path), format, held)
}

/// Where the node of `entry` is on the left (0) or right (1) side, and whether that side and the
/// base hold it.
fn source(entry: &MergeEntry, side: usize) -> Result<(String, [bool; 2]), write::Refusal> {
    let changes = if side == 0 { &entry.left } else { &entry.right };
    if !changes.is_empty() && changes.iter().all(|c| c.kind == ChangeKind::Moved) {
        return Err(write::Refusal::Moved);
    }
    let path = entry.side_path(side).ok_or(write::Refusal::Stale)?;
    // a change compares the base (0) with the side (1)
    let [base, there] = changes
        .iter()
        .find(|c| c.at[0] == entry.path)
        .map_or([true, true], |c| write::held(&c.kind));
    Ok((path, [there, base]))
}

pub struct Batch {
    pub text: String,
    pub applied: usize,
    pub skipped: usize,
}

/// Plan edits against the original base. A previously edited value is left alone, and
/// position-dependent changes are skipped when their original container has changed. Elements
/// added to, removed from or moved in an array are taken only where a key names them all.
pub fn merge_non_conflicting(
    [left, base, right, middle]: [&str; 4],
    format: Format,
    options: &Options,
    check_cancel: impl Fn() -> anyhow::Result<()>,
) -> anyhow::Result<Batch> {
    let report = compare_three(left, base, right, format, options);
    anyhow::ensure!(report.errors.is_empty(), "{}", report.errors.join("\n"));
    let base_node = parse(base, format)?;
    let middle_node = parse(middle, format)?;
    let mut held = HeldBack {
        base: &base_node,
        sides: [parse(left, format)?, parse(right, format)?],
        options,
        format,
        places: match format {
            Format::Xml => resized(&report.entries),
            _ => Default::default(),
        },
        elements: Default::default(),
        known: Default::default(),
        linked: Default::default(),
        keyed: Default::default(),
        kept: Default::default(),
    };
    held.link(&report.entries);
    held.hold_overlaps(&report.entries);
    held.settle(&report.entries, &check_cancel)?;
    // What is left out can hold changes back that were taken before it: then all over again.
    loop {
        let texts = [left, base, right, middle];
        let nodes = [&base_node, &middle_node];
        let (batch, left_out) = merge_pass(&report, texts, nodes, &held, &check_cancel)?;
        let mut more = false;
        for entry in left_out {
            more |= held.leave(entry);
        }
        if !more {
            return Ok(batch);
        }
        held.settle(&report.entries, &check_cancel)?;
    }
}

/// [`merge_non_conflicting`] with what is in the places of `held` left out, and the entries that
/// were left out.
fn merge_pass<'a>(
    report: &'a ThreeWayReport,
    [left, base, right, middle]: [&str; 4],
    [base_node, middle_node]: [&super::Node; 2],
    held: &HeldBack,
    check_cancel: &impl Fn() -> anyhow::Result<()>,
) -> anyhow::Result<(Batch, Vec<&'a MergeEntry>)> {
    let format = held.format;
    let mut left_out = Vec::new();
    let mut batch = Batch {
        text: middle.to_owned(),
        applied: 0,
        skipped: 0,
    };
    let fingerprint =
        |root: &super::Node, path: &str| write::find(root, path).map(super::node_fingerprint);
    // Whether what is at a path of the base is still the same in the middle.
    let mut same: BTreeMap<String, bool> = Default::default();
    // What to take: the entries, with their side and where they are there. The values that change
    // are apart from what is added or removed.
    let mut values = Vec::new();
    let mut others = Vec::new();
    // The arrays with other elements, or in another order, and the entries that say so: those to
    // take, and how many there are.
    let mut arrays: BTreeMap<String, Vec<&MergeEntry>> = Default::default();
    let mut shapes: BTreeMap<String, usize> = Default::default();
    for entry in &report.entries {
        check_cancel()?;
        let array = array_of(entry);
        if let Some(array) = &array {
            *shapes.entry(array.clone()).or_default() += 1;
        }
        let (side, changes) = match entry.state {
            MergeState::Left | MergeState::Both => (0, &entry.left),
            MergeState::Right => (1, &entry.right),
            MergeState::Conflict => {
                left_out.push(entry);
                continue;
            }
        };
        if held.holds_entry(entry) {
            left_out.push(entry);
            continue;
        }
        let check_path = outer_array(&entry.path).unwrap_or_else(|| entry.path.clone());
        let positional_resize = check_path != entry.path
            && changes.iter().any(|c| {
                // A member more or less in an element moves none of the elements.
                let place = segments(&c.at[0]).pop().and_then(write::position);
                matches!(c.kind, ChangeKind::Added | ChangeKind::Removed) && place.is_some()
            });
        let moved = changes.iter().any(|c| c.kind == ChangeKind::Moved);
        let ambiguous = changes.iter().any(unclear);
        let untouched = *same.entry(check_path.clone()).or_insert_with(|| {
            fingerprint(base_node, &check_path) == fingerprint(middle_node, &check_path)
        });
        // Not what is done to an array inside its elements, nor to one that was edited too: with
        // its place alone the edit would be lost.
        let edited = |c: &Change| c.at[0] != entry.path;
        let whole = array.as_ref() == Some(&check_path)
            && !entry.left.iter().chain(&entry.right).any(edited);
        if whole && !ambiguous && untouched {
            // Once the values are taken: until then each element is where it is in the base.
            arrays.entry(check_path).or_default().push(entry);
            continue;
        }
        if positional_resize || moved || ambiguous || !untouched {
            left_out.push(entry);
            continue;
        }
        match source(entry, side) {
            Ok((path, [true, true])) => values.push((entry, side, path)),
            Ok((path, held)) => others.push((entry, side, path, held)),
            Err(_) => left_out.push(entry),
        }
    }
    let texts = [left, right];
    let mut node = middle_node.clone();
    // All values at once; when that does not give what it should, half of them, down to one.
    let mut parts = vec![&values[..]];
    while let Some(part) = parts.pop() {
        check_cancel()?;
        if part.is_empty() {
            continue;
        }
        let new = part.iter().map(|(entry, side, path)| {
            Some(write::Replacement {
                text: texts[*side],
                value: write::find(&held.sides[*side], path)?,
                path: &entry.path,
            })
        });
        let new: Option<Vec<_>> = new.collect();
        let made = new.and_then(|new| write::copy_values((&batch.text, &node), &new, format));
        match (made, part) {
            (Some(made), _) => {
                (batch.text, node) = made;
                batch.applied += part.len();
            }
            (None, [(entry, side, path)]) => {
                others.push((entry, *side, path.clone(), [true, true]))
            }
            (None, _) => {
                let (first, rest) = part.split_at(part.len() / 2);
                parts.extend([rest, first]);
            }
        }
    }
    for (entry, side, path, holds) in others {
        check_cancel()?;
        let from = ((texts[side], &held.sides[side]), &path[..]);
        match write::copy_node(from, ((&batch.text, &node), &entry.path), format, holds) {
            Ok(made) => {
                (batch.text, node) = made;
                batch.applied += 1;
            }
            Err(_) => left_out.push(entry),
        }
    }
    for (path, entries) in arrays {
        check_cancel()?;
        let key = super::array_key(base_node, &path, held.options, format);
        // All of it or nothing: an element that is left out would be lost, or be there twice.
        let made = key
            .filter(|_| shapes.get(&path) == Some(&entries.len()))
            .and_then(|key| {
                super::keyed::merge_array(&batch.text, [left, base, right], &path, &key, format)
            });
        match made {
            Some(text) => {
                batch.text = text;
                batch.applied += entries.len();
            }
            None => left_out.extend(entries),
        }
    }
    batch.skipped = left_out.len();
    Ok((batch, left_out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_combines_independent_edits_without_reapplying_or_overwriting() {
        let base = r#"{"a":1,"b":1,"c":1,"d":1,"e":1,"items":[1,2]}"#;
        let left = r#"{"a":2,"b":1,"c":2,"d":2,"e":1,"items":[1,2,3]}"#;
        let right = r#"{"a":1,"b":3,"c":3,"d":2,"e":4,"items":[1,2]}"#;
        let middle = base.replace(r#""e":1"#, r#""e":9"#);
        let run = |middle| {
            merge_non_conflicting(
                [left, base, right, middle],
                Format::Json,
                &Options::default(),
                || Ok(()),
            )
            .unwrap()
        };
        let batch = run(&middle);
        assert_eq!((batch.applied, batch.skipped), (3, 3));
        let value: serde_json::Value = serde_json::from_str(&batch.text).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"a":2,"b":3,"c":1,"d":2,"e":9,"items":[1,2]})
        );
        let retry = run(&batch.text);
        assert_eq!(retry.applied, 0);
        assert_eq!(retry.text, batch.text);
    }

    /// An element more or less in XML makes the ones after it look changed. Taking those alone
    /// would lose one and double another.
    #[test]
    fn a_batch_never_takes_a_part_of_what_moved_in_xml() {
        let base = "<r><a>1</a><b>2</b><k x='1'><c>3</c></k></r>";
        let run = |left: &str, right: &str| {
            let sides = [left, base, right, base];
            let options = Options::default();
            merge_non_conflicting(sides, Format::Xml, &options, || Ok(())).unwrap()
        };
        for other in [
            "<r><n>0</n><a>1</a><b>2</b><k x='1'><c>3</c></k></r>",
            "<r><b>2</b><k x='1'><c>3</c></k></r>",
        ] {
            for (left, right) in [(other, base), (base, other), (other, other)] {
                let batch = run(left, right);
                assert_eq!(
                    (&batch.text[..], batch.applied),
                    (base, 0),
                    "{left} {right}"
                );
                assert!(batch.skipped > 0);
            }
        }
        // One goes into its neighbour while another comes out of that: neither is lost or doubled.
        for (base, left, once) in [
            (
                r#"<m><i key="o" label="Open">Opens</i><i label="More"><l id="h">Help</l></i></m>"#,
                r#"<m><i label="More"><i key="o" label="Open">Opens</i></i><l id="h">Help</l></m>"#,
                "More",
            ),
            (
                r#"<r><a id="t1">t2</a><a id="t3"><a id="t4" v="t5"></a></a></r>"#,
                r#"<r><a id="t3"><a id="t1">t2</a></a><a id="t4" v="t5" w="t6"></a></r>"#,
                "t3",
            ),
        ] {
            for sides in [[left, base, base, base], [base, base, left, base]] {
                let options = Options::default();
                let batch = merge_non_conflicting(sides, Format::Xml, &options, || Ok(())).unwrap();
                assert_eq!(batch.text.matches(once).count(), 1, "{}", batch.text);
            }
        }
        // An element put around another is an edit in its place, also with the name of others.
        let section = |id: &str, title: &str, text: &str| {
            format!(r#"<s id="{id}"><t>{title}</t><p>{text}</p></s>"#)
        };
        let of = |first: &str, [one, usage, two, three]: [&str; 4]| {
            let sections = [
                section("a", "Start", one),
                section("b", usage, two),
                section("c", "End", three),
            ];
            format!("<d>{first}{}</d>", sections.concat())
        };
        let intro = "<p>Intro</p>";
        let base = of(intro, ["One", "Usage", "Two", "Three"]);
        let left = of("<s><p>Intro</p></s>", ["1", "Use", "Two", "3"]);
        let right = of(intro, ["One", "Usage", "2", "Three"]);
        let options = Options::default();
        for (sides, made) in [
            (
                [&left[..], &base, &right, &base],
                of("<s><p>Intro</p></s>", ["1", "Use", "2", "3"]),
            ),
            (
                [
                    "<d><p><b>Click here</b></p><p>a</p></d>",
                    "<d><p>Click here</p><p>a</p></d>",
                    r#"<d><p x="1">Click here</p><p>a</p></d>"#,
                    "<d><p>Click here</p><p>a</p></d>",
                ],
                r#"<d><p x="1"><b>Click here</b></p><p>a</p></d>"#.into(),
            ),
            // An element with an `id` is the same one, also when most of it changed and another
            // one inside it has an `id`.
            (
                [
                    r#"<c><b id="1" n="1"><a id="a">X</a><t>Y</t><p>Z</p></b><b id="2" n="1"><a id="b">R</a><t>S</t><p>T</p></b></c>"#,
                    r#"<c><b id="1" n="1"><a id="a">K</a><t>L</t><p>M</p></b><b id="2" n="1"><a id="b">R</a><t>S</t><p>T</p></b></c>"#,
                    r#"<c><b id="1" n="0"><a id="a">K</a><t>L</t><p>M</p></b><b id="2" n="1"><a id="b">R</a><t>S</t><p>T</p></b></c>"#,
                    r#"<c><b id="1" n="1"><a id="a">K</a><t>L</t><p>M</p></b><b id="2" n="1"><a id="b">R</a><t>S</t><p>T</p></b></c>"#,
                ],
                r#"<c><b id="1" n="0"><a id="a">X</a><t>Y</t><p>Z</p></b><b id="2" n="1"><a id="b">R</a><t>S</t><p>T</p></b></c>"#.into(),
            ),
        ] {
            let batch = merge_non_conflicting(sides, Format::Xml, &options, || Ok(())).unwrap();
            assert_eq!((batch.text, batch.skipped), (made, 0));
        }
        let base = "<r><a>1</a><b>2</b><k x='1'><c>3</c></k></r>";
        // So it is when only a part of it is a conflict: the rest is not taken without it.
        let batch = run(
            "<r><n>0</n><a>1</a><b>2</b><k x='1'><c>3</c></k></r>",
            &base.replace("<b>2", "<b>8"),
        );
        assert_eq!((&batch.text[..], batch.applied), (base, 0));
        // Nor is it when as many went out as came in, and the conflict is further inside.
        let list = |items: &str| {
            let items = items.chars().map(|c| format!("<i>{c}</i>"));
            format!("<r>{}</r>", items.collect::<String>())
        };
        let options = Options::default();
        let run_list = |left: &str, right: &str| {
            let [left, base, right] = [left, "123", right].map(list);
            let sides = [&left[..], &base, &right, &base];
            merge_non_conflicting(sides, Format::Xml, &options, || Ok(())).unwrap()
        };
        for (left, right) in [("234", "193"), ("193", "234")] {
            let batch = run_list(left, right);
            assert_eq!((batch.text, batch.applied), (list("123"), 0));
        }
        // Edits in place are each a change of their own.
        assert_eq!(run_list("184", "193").text, list("124"));
        // The other side's change, and one in an element that has as many, are still taken.
        let inner = "<r><a>1</a><b>2</b><k x='2'><n/><c>3</c></k></r>";
        let batch = run(inner, &base.replace("<a>1", "<a>7"));
        assert_eq!(batch.text, "<r><a>7</a><b>2</b><k x='2'><c>3</c></k></r>");
    }

    /// Random moves of XML elements with attributes, also into one another: what all sides have is
    /// in the merge once.
    #[test]
    fn random_xml_elements_that_move_are_neither_lost_nor_doubled() {
        // The elements in each one, and what each has itself.
        type Inner = Vec<Vec<usize>>;
        fn print(inner: &Inner, own: &[[String; 3]], n: usize) -> String {
            let [name, attribute, text] = &own[n];
            let elements: String = inner[n].iter().map(|n| print(inner, own, *n)).collect();
            format!("<{name}{attribute}>{text}{elements}</{name}>")
        }
        fn holds(inner: &Inner, outer: usize, n: usize) -> bool {
            outer == n || inner[outer].iter().any(|outer| holds(inner, *outer, n))
        }
        let mut seed = 5u32;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) as usize % n
        };
        let options = Options::default();
        let mut taken = 0;
        for _ in 0..2000 {
            let count = 3 + next(7);
            let own: Vec<[String; 3]> = (0..count)
                .map(|n| {
                    let name = ["a", "b", "item"][next(3)].to_owned();
                    let attribute = match next(3) {
                        0 => format!(r#" id="i{n}.""#),
                        1 => format!(r#" x="i{n}." y="j{n}.""#),
                        _ => String::new(),
                    };
                    let text = (next(3) > 0).then(|| format!("t{n}."));
                    [name, attribute, text.unwrap_or_default()]
                })
                .collect();
            let mut base: Inner = vec![Vec::new(); count];
            for n in 1..count {
                let outer = if next(2) == 0 { 0 } else { next(n) };
                base[outer].push(n);
            }
            let mut left = base.clone();
            for _ in 0..1 + next(2) {
                let (n, to) = (1 + next(count - 1), next(count));
                if !holds(&left, n, to) {
                    left.iter_mut()
                        .for_each(|inner| inner.retain(|other| *other != n));
                    let at = next(left[to].len() + 1);
                    left[to].insert(at, n);
                }
            }
            let mut edited = own.clone();
            if next(2) == 0 {
                edited[next(count)][1] = r#" x="new""#.into();
            }
            let texts = [
                print(&left, &own, 0),
                print(&base, &own, 0),
                print(&base, &edited, 0),
            ];
            let [left, base, right] = texts.each_ref().map(|text| &**text);
            let sides = match next(2) {
                0 => [left, base, right, base],
                _ => [right, base, left, base],
            };
            let batch = merge_non_conflicting(sides, Format::Xml, &options, || Ok(())).unwrap();
            taken += batch.applied;
            for n in 0..count {
                for mark in ["i", "j", "t"].map(|kind| format!("{kind}{n}.")) {
                    if right.contains(&mark) {
                        let found = batch.text.matches(&mark).count();
                        assert_eq!(found, 1, "{mark}: {texts:#?} {}", batch.text);
                    }
                }
            }
        }
        assert!(taken > 100, "{taken}");
    }

    /// Random edits of lists without a key, in every format: a value that both sides kept is
    /// there once, and what one of them put in is there as often as the sides have it at most.
    #[test]
    fn random_lists_without_a_key_lose_and_double_nothing() {
        let mut seed = 7u32;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) as usize % n
        };
        let print = |format, items: &[usize]| {
            let items: Vec<_> = items.iter().map(|n| format!("v{n}")).collect();
            let quoted = format!("[\"{}\"]", items.join("\", \""));
            match format {
                Format::Json => format!("{{\"u\": {quoted}, \"w\": 1}}"),
                Format::Toml => format!("u = {quoted}\nw = 1\n"),
                Format::Yaml => format!("u:\n  - {}\nw: 1\n", items.join("\n  - ")),
                Format::Xml => format!("<r><u>{}</u></r>", {
                    let items = items.iter().map(|v| format!("<i>{v}</i>"));
                    items.collect::<String>()
                }),
            }
        };
        let read = |text: &str| -> Vec<usize> {
            let words = text.split(|c: char| !c.is_ascii_alphanumeric());
            let numbers = words.filter_map(|word| word.strip_prefix('v')?.parse().ok());
            numbers.collect()
        };
        let options = Options::default();
        let mut taken = [0; 4];
        for round in 0..2000 {
            let (which, format) = [Format::Json, Format::Yaml, Format::Toml, Format::Xml]
                .into_iter()
                .enumerate()
                .nth(round % 4)
                .unwrap();
            let base: Vec<_> = (1..4 + next(3)).collect();
            let sides = [10, 20].map(|new| {
                let mut items = base.clone();
                for n in 0..next(4) {
                    let at = next(items.len());
                    match next(5) {
                        0 if items.len() > 1 => drop(items.remove(at)),
                        1 => items.insert(at, new + n),
                        2 => items.swap(at, 0),
                        3 => {
                            // As many go out as come in.
                            items.remove(at);
                            items.push(new + n);
                        }
                        _ => items[at] = new + n,
                    }
                }
                items
            });
            let [left, was, right] =
                [&sides[0], &base, &sides[1]].map(|items| print(format, items));
            let texts = [&left[..], &was, &right, &was];
            let batch = merge_non_conflicting(texts, format, &options, || Ok(())).unwrap();
            let made = read(&batch.text);
            let count = |items: &[usize], n| items.iter().filter(|&&item| item == n).count();
            for &n in base.iter().chain(&sides[0]).chain(&sides[1]) {
                let of = [&base, &sides[0], &sides[1]].map(|items| count(items, n));
                let told = || format!("{format:?}: {base:?} {sides:?} -> {made:?}");
                assert!(count(&made, n) <= 1, "{n} twice, {}", told());
                if of == [1, 1, 1] {
                    assert_eq!(count(&made, n), 1, "{n} lost, {}", told());
                }
            }
            taken[which] += usize::from(batch.applied > 0);
        }
        // Enough of them are merged for the checks above to mean something.
        assert!(taken.iter().all(|&n| n > 50), "{taken:?}");
    }

    /// An element that was moved and edited at once is known by the values that it kept.
    #[test]
    fn random_elements_moved_and_edited_lose_and_double_nothing() {
        let mut seed = 11u32;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) as usize % n
        };
        // Each is an object of two values, or a list of two in the odd rounds.
        let print = |format, objects: bool, items: &[[usize; 2]]| {
            let item = |[a, b]: &[usize; 2]| match (format, objects) {
                (Format::Json, true) => format!("{{\"a\": \"v{a}\", \"b\": \"v{b}\"}}"),
                (Format::Toml, true) => format!("{{ a = \"v{a}\", b = \"v{b}\" }}"),
                (Format::Json | Format::Toml, false) => format!("[\"v{a}\", \"v{b}\"]"),
                (Format::Yaml, true) => format!("  - a: v{a}\n    b: v{b}\n"),
                (Format::Yaml, false) => format!("  - [v{a}, v{b}]\n"),
                (Format::Xml, true) => format!("<i a='v{a}'><b>v{b}</b></i>"),
                (Format::Xml, false) => format!("<i><c>v{a}</c><c>v{b}</c></i>"),
            };
            let items: Vec<String> = items.iter().map(item).collect();
            match format {
                Format::Json => format!("{{\"u\": [{}]}}", items.join(", ")),
                Format::Toml => format!("u = [{}]\n", items.join(", ")),
                Format::Yaml => format!("u:\n{}", items.concat()),
                Format::Xml => format!("<u>{}</u>", items.concat()),
            }
        };
        let read = |text: &str| {
            let mut found = std::collections::BTreeMap::new();
            for word in text.split(|c: char| !c.is_ascii_alphanumeric()) {
                if let Some(n) = word.strip_prefix('v').and_then(|n| n.parse::<usize>().ok()) {
                    *found.entry(n).or_insert(0) += 1;
                }
            }
            found
        };
        let formats = [Format::Json, Format::Yaml, Format::Toml, Format::Xml];
        let mut taken = [0; 4];
        for round in 0..2400 {
            let (format, objects) = (formats[round % 4], round % 8 < 4);
            let base: Vec<_> = (0..2 + next(3)).map(|n| [10 * n + 1, 10 * n + 2]).collect();
            let sides = [100, 200].map(|new| {
                let mut items = base.clone();
                for n in 0..next(4) {
                    let at = next(items.len());
                    match next(5) {
                        0 if items.len() > 1 => drop(items.remove(at)),
                        1 => items.insert(at, [new + 2 * n, new + 2 * n + 1]),
                        2 => items.swap(at, 0),
                        3 => items.rotate_left(1),
                        _ => items[at][next(2)] = new + 2 * n,
                    }
                }
                items
            });
            let texts = [&sides[0], &base, &sides[1]].map(|items| print(format, objects, items));
            let all = [&texts[0][..], &texts[1], &texts[2], &texts[1]];
            let options = Options::default();
            let batch = merge_non_conflicting(all, format, &options, || Ok(())).unwrap();
            let [left, was, right, made] =
                [&texts[0], &texts[1], &texts[2], &batch.text].map(|text| read(text));
            let told = || format!("{format:?}: {texts:#?} -> {}", batch.text);
            assert!(made.values().all(|&n| n == 1), "twice, {}", told());
            let kept = was
                .keys()
                .filter(|n| left.contains_key(n) && right.contains_key(n));
            for n in kept {
                assert!(made.contains_key(n), "{n} lost, {}", told());
            }
            taken[round % 4] += usize::from(batch.applied > 0);
        }
        assert!(taken.iter().all(|&n| n > 50), "{taken:?}");
    }

    /// The result of a batch on the base, and how many changes it took.
    /// Values that change go in together. One that cannot, as its name means nothing in the middle,
    /// does not keep the others out.
    #[test]
    fn a_value_that_cannot_be_taken_leaves_the_others_to_be_taken() {
        let xml = |root: &str, first: &str, rest: [u8; 4]| {
            let [b, c, d, e] = rest;
            format!("<r{root}><a>{first}</a><b>{b}</b><c>{c}</c><d>{d}</d><e>{e}</e></r>")
        };
        let base = xml("", "<x/>", [1, 1, 1, 1]);
        let left = xml(" xmlns:p=\"urn:p\"", "<p:x/>", [2, 1, 3, 1]);
        let right = xml("", "<x/>", [1, 4, 1, 5]);
        let texts = [&left[..], &base, &right, &base];
        let batch =
            merge_non_conflicting(texts, Format::Xml, &Options::default(), || Ok(())).unwrap();
        assert_eq!((batch.applied, batch.skipped), (4, 1));
        assert_eq!(batch.text, xml("", "<x/>", [2, 4, 3, 5]));
    }

    fn batch_json([left, base, right]: [&str; 3]) -> (String, usize) {
        let options = Options::default();
        let texts = [left, base, right, base];
        let batch = merge_non_conflicting(texts, Format::Json, &options, || Ok(())).unwrap();
        (batch.text, batch.applied)
    }

    /// Elements that are known by the name of a member, as the steps of a pipeline are, are not
    /// made into one element of two names.
    #[test]
    fn elements_that_were_moved_or_replaced_are_not_mixed_with_others() {
        let [a, b, c] = [r#"{"build":"a"}"#, r#"{"lint":"b"}"#, r#"{"test":"c"}"#];
        let list = |items: &[&str]| format!("[{}]", items.join(","));
        let [a2, b2, b3] = [r#"{"build":"a2"}"#, r#"{"lint":"b2"}"#, r#"{"lint":"b3"}"#];
        let new = r#"{"compile":"z"}"#;
        let base = list(&[a, b, c]);
        for (left, right, made) in [
            // One value is a conflict: nothing else of the side that moved them is taken.
            (list(&[b2, a2, c]), list(&[a, b3, c]), base.clone()),
            // No path is a conflict, but the first element is.
            (
                list(&[b, a, r#"{"test":"c2"}"#]),
                list(&[new, b, c]),
                base.clone(),
            ),
            (
                list(&[r#"{"pack":"y"}"#, b, c]),
                list(&[new, b, c]),
                base.clone(),
            ),
            // What the other side did elsewhere is taken.
            (
                list(&[r#"{"pack":"y"}"#, b2, c]),
                list(&[new, b, c]),
                list(&[a, b2, c]),
            ),
            (
                list(&[b2, a2, c]),
                list(&[a, b, r#"{"test":"c2"}"#]),
                list(&[b2, a2, r#"{"test":"c2"}"#]),
            ),
        ] {
            for (left, right) in [(&left, &right), (&right, &left)] {
                let (text, _) = batch_json([left, &base, right]);
                let read = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
                assert_eq!(read(&text), read(&made), "{left} {right}");
            }
        }
        // An element that one side moved and the other edited: the edit is not put into the one
        // that is there now.
        let record = |name: &str, port: usize| format!(r#"{{"name":"{name}","port":{port}}}"#);
        let [web, db] = [record("web", 80), record("db", 80)];
        let base = format!(r#"{{"servers":[{web},{db}]}}"#);
        let moved = format!(r#"{{"servers":[{},{web}]}}"#, record("db", 81));
        let edited = base.replace(&db, &record("db", 90));
        for sides in [[&moved, &edited], [&edited, &moved]] {
            let (text, _) = batch_json([sides[0], &base, sides[1]]);
            assert_eq!(text, edited);
        }
    }

    /// Merges both ways round, and compares the values with those of `made`.
    fn merges_to(left: &str, base: &str, right: &str, made: &str) {
        let read = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
        for [left, right] in [[left, right], [right, left]] {
            let (text, _) = batch_json([left, base, right]);
            assert_eq!(read(&text), read(made), "{left} {right}");
        }
    }

    /// An element that gave way to another one with members of the same names: what the other side
    /// did to the first is not put into the second, nor is only a part of the second taken.
    #[test]
    fn an_element_replaced_by_one_with_the_same_names_is_not_mixed_with_it() {
        let step = |name: &str, run: &str, more: &str| {
            format!(r#"{{"name":"{name}","run":"{run}"{more}}}"#)
        };
        let test = step("Test", "npm test", "");
        let list = |first: &str| format!("[{first},{test}]");
        let base = list(&step("Lint", "npm run lint", ""));
        let deploy = list(&step("Deploy", "./deploy.sh", ""));
        let edited = list(&step("Lint", "npm run lint", r#","if":"x""#));
        merges_to(&deploy, &base, &edited, &edited);
        merges_to(&deploy, &base, &base, &deploy);

        let timed = |name, run, n| list(&step(name, run, &format!(r#","timeout":{n}"#)));
        let base = timed("Lint", "npm run lint", 5);
        let right = timed("Lint", "npm run lint", 30);
        merges_to(&timed("Format", "npm run fmt", 5), &base, &right, &right);
        // With its name, it is still the same one.
        let left = timed("Lint", "npx lint", 5);
        merges_to(&left, &base, &right, &timed("Lint", "npx lint", 30));

        // A list in it that cannot be merged keeps the rest of the new one out.
        let web = r#"[{"name":"web","args":["--port=80"]},{"name":"db","args":["--data=/d"]}]"#;
        let api = web
            .replace("web", "api")
            .replace(r#""--port=80""#, r#""--port=81","--v=2""#);
        merges_to(&api, web, web, web);
    }

    /// A value that another element had before does not make an edit in place look like a move.
    #[test]
    fn a_value_that_another_element_had_is_a_plain_edit() {
        let servers = |ports: [u16; 3], image: &str| {
            let server = |(name, port)| {
                let image = if name == "c" { image } else { name };
                format!(r#"{{"name":"{name}","port":{port},"image":"{image}"}}"#)
            };
            let all: Vec<_> = ["a", "b", "c"].into_iter().zip(ports).map(server).collect();
            format!("[{}]", all.join(","))
        };
        let base = servers([8001, 8002, 8003], "c");
        let left = servers([8002, 8003, 8004], "c");
        let right = servers([8001, 8002, 8003], "new");
        merges_to(&left, &base, &right, &servers([8002, 8003, 8004], "new"));
        // Nor does a conflict in one of them hold the others back.
        let right = servers([8001, 8002, 9000], "c");
        merges_to(&left, &base, &right, &servers([8002, 8003, 8003], "c"));
    }

    /// Values that a side moved from one list to another go together, wherever else they are.
    #[test]
    fn values_that_moved_between_lists_go_together() {
        let base = r#"{"primary":["db1"],"replicas":["db2","db3"],"n":1}"#;
        let left = r#"{"primary":["db2"],"replicas":["db1","db3"],"n":1}"#;
        let right = r#"{"primary":["db1b"],"replicas":["db2","db3"],"n":2}"#;
        merges_to(left, base, right, &base.replace(":1}", ":2}"));
        // Without a conflict both are taken.
        let right = r#"{"primary":["db1"],"replicas":["db2","db4"],"n":2}"#;
        let made = r#"{"primary":["db2"],"replicas":["db1","db4"],"n":2}"#;
        merges_to(left, base, right, made);

        let teams = |x: &str, y: &str| {
            format!(
                r#"[{{"team":"x","who":["ann","{x}"]}},{{"team":"y","who":["{y}","dan"]}},{{"team":"z","who":["bob","cid"]}}]"#
            )
        };
        let base = teams("bob", "cid");
        merges_to(&teams("cid", "bob"), &base, &teams("bobby", "cid"), &base);

        // Each side put it into another list: it would be there twice.
        let base = r#"{"a":["v"],"b":["b"],"c":["c"]}"#;
        let left = r#"{"a":["n"],"b":["v"],"c":["c"]}"#;
        let right = r#"{"a":["n"],"b":["b"],"c":["v"]}"#;
        merges_to(left, base, right, base);
        // A list that lost the value, and is shorter now, is left as a whole.
        let base = r#"{"on":["a","b"],"off":["c","d"]}"#;
        let left = r#"{"on":["a"],"off":["b","d"]}"#;
        merges_to(left, base, base, base);
    }

    /// A value that both sides moved, each to another place, stays where it was.
    #[test]
    fn values_that_moved_to_or_from_a_whole_list_go_together() {
        let merged = |[left, base, right]: [&str; 3], format| {
            let texts = [left, base, right, base];
            let batch = merge_non_conflicting(texts, format, &Options::default(), || Ok(()));
            batch.unwrap().text
        };
        // One list is gone, new, or was another value; one is in an element of another list. The
        // same for the left side.
        for (base, there) in [
            (
                r#"{"beta":["d"],"stable":["s"]}"#,
                r#"{"stable":["s","d"]}"#,
            ),
            (
                r#"{"stable":["s","d"]}"#,
                r#"{"stable":["s"],"beta":["d"]}"#,
            ),
            (
                r#"{"n":1,"stable":["s","d"]}"#,
                r#"{"n":["d"],"stable":["s"]}"#,
            ),
            (
                r#"{"stable":["s","d"]}"#,
                r#"{"stable":["s"],"x":{"beta":[["d"]]}}"#,
            ),
            (
                r#"{"m":[["a","b"],["c","d"]],"on":["x"]}"#,
                r#"{"m":[["a","b"],["c"]],"on":["d"]}"#,
            ),
        ] {
            for texts in [[base, base, there], [there, base, base]] {
                let made = merged(texts, Format::Json);
                assert!([base, there].contains(&&made[..]), "{there}: {made}");
            }
        }
        // The other side changed one of the places. The last one also changed on the way.
        for (left, base, right) in [
            (
                r#"{"m":[["d","a"]],"on":["x","n"]}"#,
                r#"{"m":[["a"]],"on":["x","d"]}"#,
                r#"{"m":[["a","z"]],"on":["x","d"]}"#,
            ),
            (
                r#"{"teams":[{"who":["ann","bobby"]}],"lead":["cid"]}"#,
                r#"{"teams":[{"who":["ann","bob"]}],"lead":["cid"]}"#,
                r#"{"teams":[{"who":["ann"]}],"lead":["bob"]}"#,
            ),
            (
                r#"{"beta":["d"],"stable":["z"]}"#,
                r#"{"beta":["d"],"stable":["x"]}"#,
                r#"{"stable":["d"]}"#,
            ),
            (
                r#"{"on":[{"id":"a","at":"1"}],"off":["x"]}"#,
                r#"{"on":[{"id":"a","at":"0"}],"off":["x"]}"#,
                r#"{"on":["y"],"off":["x",{"id":"a","at":"2"}]}"#,
            ),
        ] {
            assert_eq!(merged([left, base, right], Format::Json), base);
            assert_eq!(merged([right, base, left], Format::Json), base);
        }
        for (base, there, format) in [
            (
                "[a]\nl = [\"x\"]\n\n[b]\nl = [\"y\"]\n",
                "[b]\nl = [\"y\", \"x\"]\n",
                Format::Toml,
            ),
            (
                "beta:\n  - d\nstable:\n  - s\n",
                "stable:\n  - s\n  - d\n",
                Format::Yaml,
            ),
            (
                "<r><a><u n='x'/></a><b><u n='y'/></b></r>",
                "<r><b><u n='y'/><u n='x'/></b></r>",
                Format::Xml,
            ),
        ] {
            let made = merged([base, base, there], format);
            assert!([base, there].contains(&&made[..]), "{made}");
        }
    }

    /// Records have much in common with others, such as a role. One that went to another list, and
    /// was edited on the way, is known by what only it has.
    #[test]
    fn random_records_with_common_values_lose_and_double_nothing() {
        let mut seed = 5u32;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) as usize % n
        };
        type Record = [String; 4];
        let json = |key: &str, lists: &[Vec<Record>]| {
            let record = |[id, role, team, note]: &Record| {
                format!(r#"{{"{key}":"{id}","role":"{role}","team":"{team}","note":"{note}"}}"#)
            };
            let list = |(n, records): (usize, &Vec<Record>)| {
                let records: Vec<String> = records.iter().map(record).collect();
                format!(r#""l{n}":[{}]"#, records.join(","))
            };
            let lists: Vec<String> = lists.iter().enumerate().map(list).collect();
            format!("{{{}}}", lists.join(","))
        };
        let mut taken = 0;
        for round in 0..1500 {
            let mut id = 0;
            let mut record = |next: &mut dyn FnMut(usize) -> usize| {
                id += 1;
                let [role, team] = [["dev", "ops"][next(2)], ["core", "web"][next(2)]];
                [
                    format!("id{id}"),
                    role.into(),
                    team.into(),
                    format!("n{id}"),
                ]
            };
            let base: Vec<Vec<Record>> = (0..3)
                .map(|_| (0..next(3)).map(|_| record(&mut next)).collect())
                .collect();
            let all: Vec<(usize, usize)> = (0..3)
                .flat_map(|l| (0..base[l].len()).map(move |n| (l, n)))
                .collect();
            if all.is_empty() {
                continue;
            }
            let mut left = base.clone();
            let (l, n) = all[next(all.len())];
            let field = 1 + next(3);
            left[l][n][field] = format!("left{round}");
            let mut right = base.clone();
            let (l, n) = all[next(all.len())];
            let mut moved = right[l].remove(n);
            if next(5) > 0 {
                moved[1 + next(3)] = format!("right{round}");
            }
            if next(3) == 0 {
                right[l].insert(n, record(&mut next));
            }
            let to = &mut right[(l + 1 + next(2)) % 3];
            let at = next(to.len() + 1);
            to.insert(at, moved);
            let key = ["name", "user"][round % 2];
            let texts = [&left, &base, &right].map(|lists| json(key, lists));
            let (made, applied) = batch_json([&texts[0], &texts[1], &texts[2]]);
            for n in 1..=all.len() {
                let there = made.matches(&format!("\"id{n}\"")).count();
                assert_eq!(there, 1, "id{n}: {texts:#?} -> {made}");
            }
            taken += applied;
        }
        assert!(taken > 400, "{taken}");
    }

    /// The next stage gets what the one before had, in elements that keep their names: these were
    /// edited, and nothing moved.
    #[test]
    fn a_text_that_passes_from_one_named_element_to_another_is_an_edit() {
        let json = |[a, b, c]: [&str; 3]| {
            let one = |list: &str, name: &str, level: &str| {
                format!(r#""{list}":[{{"name":"{name}","level":"{level}"}}]"#)
            };
            let all = [one("loggers", "root", a), one("handlers", "console", b)];
            format!("{{{},{}}}", all.join(","), one("files", "audit", c))
        };
        let yaml = |tags: [&str; 3]| {
            let one = |(stage, tag): (&str, &str)| {
                format!("{stage}:\n  - name: shop-{stage}\n    image: shop:{tag}\n")
            };
            let all = ["prod", "staging", "dev"].into_iter().zip(tags).map(one);
            all.collect::<String>()
        };
        let xml = |tags: [&str; 3]| {
            let one =
                |(n, tag): (usize, &str)| format!("<s{n}><svc id=\"{n}\" v=\"{tag}\"/></s{n}>");
            let all: String = tags.into_iter().enumerate().map(one).collect();
            format!("<cfg>{all}</cfg>")
        };
        type Print<'a> = &'a dyn Fn([&str; 3]) -> String;
        let formats: [(Print, Format); 3] = [
            (&json, Format::Json),
            (&yaml, Format::Yaml),
            (&xml, Format::Xml),
        ];
        for (print, format) in formats {
            let base = print(["1.2.0", "1.3.0", "1.4.0"]);
            let left = print(["1.2.1", "1.3.0", "1.4.0"]);
            let right = print(["1.3.0", "1.4.0", "1.5.0"]);
            let texts = [&left[..], &base, &right, &base];
            let batch = merge_non_conflicting(texts, format, &Options::default(), || Ok(()));
            assert_eq!(batch.unwrap().text, print(["1.2.0", "1.4.0", "1.5.0"]));
        }
    }

    /// The port of one service becomes that of the next one: these were edited, and did not move.
    #[test]
    fn numbers_that_shift_from_list_to_list_are_edits() {
        let json = |f: &dyn Fn(usize) -> usize| {
            let service = |i: usize| format!(r#""s{i}":{{"ports":[{}]}}"#, f(i));
            let all: Vec<String> = (0..30).map(service).collect();
            format!("{{{}}}", all.join(","))
        };
        let xml = |f: &dyn Fn(usize) -> usize| {
            let service = |i: usize| format!("<s{i}><port>{}</port></s{i}>", f(i));
            let all: Vec<String> = (0..30).map(service).collect();
            format!("<r>{}</r>", all.concat())
        };
        type Print<'a> = &'a dyn Fn(&dyn Fn(usize) -> usize) -> String;
        let formats: [(Print, Format); 2] = [(&json, Format::Json), (&xml, Format::Xml)];
        for (print, format) in formats {
            let base = print(&|i| 8000 + i);
            let left = print(&|i| 8001 + i);
            let right = print(&|i| if i == 0 { 1 } else { 8000 + i });
            let texts = [&left[..], &base, &right, &base];
            let batch = merge_non_conflicting(texts, format, &Options::default(), || Ok(()));
            let batch = batch.unwrap();
            assert_eq!((batch.applied, batch.skipped), (29, 1), "{}", batch.text);
            let made = print(&|i| if i == 0 { 8000 } else { 8001 + i });
            assert_eq!(batch.text, made);
        }
        // So were the values of elements with names of their own.
        let [base, left, right, made] = [
            ["1.0a", "1.1a", "1.2a"],
            ["1.1a", "1.2a", "1.3a"],
            ["9", "1.1a", "1.2a"],
            ["1.0a", "1.2a", "1.3a"],
        ]
        .map(|[a, b, c]| format!("<p><a>{a}</a><b>{b}</b><c>{c}</c></p>"));
        let texts = [&left[..], &base, &right, &base];
        let batch = merge_non_conflicting(texts, Format::Xml, &Options::default(), || Ok(()));
        assert_eq!(batch.unwrap().text, made);
        // One that is in a list with one element less now, and in another with one more, did move.
        let texts = [r#"{"a":[1,3],"b":[2]}"#, r#"{"a":[1,3],"b":[2]}"#];
        let right = r#"{"a":[3],"b":[2,1]}"#;
        let (made, _) = batch_json([r#"{"a":[1,3],"b":[2,7]}"#, texts[1], right]);
        assert_eq!(made, texts[0]);
    }

    #[test]
    fn a_value_that_both_sides_moved_to_two_places_is_not_doubled() {
        for (print, base) in [
            ("[A,B,C]", ["\"a\"", "\"b\"", "\"c\"", "\"x\""]),
            (
                "[A,B,C]",
                ["{\"n\":1}", "{\"n\":2}", "{\"n\":3}", "{\"n\":4}"],
            ),
        ] {
            let list = |of: [usize; 3]| {
                let place = |text: String, (name, n): (&str, usize)| text.replace(name, base[n]);
                ["A", "B", "C"]
                    .into_iter()
                    .zip(of)
                    .fold(print.to_owned(), place)
            };
            let base = list([0, 1, 2]);
            assert_eq!(
                batch_json([&list([3, 0, 2]), &base, &list([3, 1, 0])]),
                (base, 0)
            );
        }
        // One side did all that the other did, and more.
        let (text, applied) = batch_json(["[2,5,3]", "[1,2,3]", "[2,5,4]"]);
        assert_eq!((&text[..], applied), ("[2,5,4]", 3));
    }

    /// Values that many elements have do not make edits in place look like a move.
    #[test]
    fn edits_in_place_among_values_that_repeat_are_all_taken() {
        let list = |edit: &dyn Fn(usize, &mut [usize; 4])| {
            let record = |n: usize| {
                let mut v = [n % 2, n / 2 % 2, n / 3 % 2, n / 5 % 2];
                edit(n, &mut v);
                let [a, b, c, d] = v;
                format!("{{\"host\":\"h{n}\",\"a\":{a},\"b\":{b},\"c\":{c},\"d\":{d}}}")
            };
            let records: Vec<String> = (0..30).map(record).collect();
            format!("[{}]", records.join(","))
        };
        let base = list(&|_, _| {});
        // Each side changes other records, and both one value, each to something else.
        let left = list(&|n, v| match n {
            0 => v[0] = 7,
            _ if n % 5 == 1 => v[n % 4] = 1 - v[n % 4],
            _ => {}
        });
        let right = list(&|n, v| match n {
            0 => v[0] = 8,
            _ if n % 5 == 3 => v[n % 4] = 1 - v[n % 4],
            _ => {}
        });
        let both = list(&|n, v| {
            if n % 5 == 1 || n % 5 == 3 {
                v[n % 4] = 1 - v[n % 4];
            }
        });
        assert_eq!(batch_json([&left, &base, &right]), (both, 12));
    }

    /// What cannot be written holds back the changes that only make sense with it.
    #[test]
    fn a_batch_never_takes_a_part_of_what_moved_in_a_list() {
        let run = |format, [left, base, right]: [&str; 3]| {
            let options = Options::default();
            merge_non_conflicting([left, base, right, base], format, &options, || Ok(())).unwrap()
        };
        let base = r#"["v1","v2","v3"]"#;
        for (left, right) in [
            (r#"["v2","v3","v4"]"#, r#"["v1","v9","v3"]"#),
            (r#"["v1","v9","v3"]"#, r#"["v2","v3","v4"]"#),
        ] {
            let batch = run(Format::Json, [left, base, right]);
            assert_eq!((&batch.text[..], batch.applied), (base, 0));
            assert!(batch.skipped > 0);
        }
        // The list inside is of another length, so how it was changed is unclear.
        let base = "[[1,2],[5],[6]]";
        let left = "[[5],[6],[7,8]]";
        let batch = run(Format::Json, [left, base, base]);
        assert_eq!((&batch.text[..], batch.applied), (base, 0));
        // Edits in place are each a change of their own, and so are those of keyed elements.
        let edited = run(Format::Json, ["[1,8,4]", "[1,2,3]", "[1,9,3]"]);
        assert_eq!(edited.text, "[1,2,4]");
        let keyed = Options {
            array_key: Some("id".into()),
            ..Default::default()
        };
        let [left, base, right] = [
            r#"[{"id":1,"v":2},{"id":2,"v":2},{"id":3,"v":1}]"#,
            r#"[{"id":1,"v":1},{"id":2,"v":1},{"id":3,"v":1}]"#,
            r#"[{"id":1,"v":1},{"id":2,"v":9},{"id":3,"v":7}]"#,
        ];
        let texts = [left, base, right, base];
        let batch = merge_non_conflicting(texts, Format::Json, &keyed, || Ok(())).unwrap();
        assert_eq!((batch.applied, batch.skipped), (2, 1), "{}", batch.text);
    }

    fn states(r: &ThreeWayReport) -> Vec<(String, MergeState)> {
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        r.entries
            .iter()
            .map(|e| (e.path.clone(), e.state))
            .collect()
    }

    #[test]
    fn changes_group_by_base_path_and_conflict_when_they_overlap() {
        let base = r#"{"a": 1, "b": {"x": 1, "y": 2}, "c": [1, 2], "d": 1, "e": 1}"#;
        let left = r#"{"a": 2, "b": {"x": 5, "y": 2}, "c": [1, 2], "d": 9, "e": 1, "n": 1}"#;
        let right = r#"{"a": 1, "b": "gone", "c": [1, 2, 3], "d": 9, "e": 7, "n": 2}"#;
        let r = compare_three(left, base, right, Format::Json, &Options::default());
        assert_eq!(
            states(&r),
            [
                (r#"$["a"]"#.into(), MergeState::Left),
                (r#"$["b"]"#.into(), MergeState::Conflict),
                (r#"$["c"][2]"#.into(), MergeState::Right),
                (r#"$["d"]"#.into(), MergeState::Both),
                (r#"$["e"]"#.into(), MergeState::Right),
                (r#"$["n"]"#.into(), MergeState::Conflict),
            ]
        );
        assert_eq!(r.conflicts(), 2);
        assert!(compare_three(base, base, base, Format::Json, &Options::default()).identical());
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains(r#""state":"conflict""#), "{json}");

        let bad = compare_three("{", base, right, Format::Json, &Options::default());
        assert!(bad.errors[0].starts_with("Left:"), "{:?}", bad.errors);
    }

    #[test]
    fn an_element_one_side_added_or_removed_is_taken_without_touching_its_neighbours() {
        let keyed = Options {
            array_key: Some("id".into()),
            ..Default::default()
        };
        let base = r#"[{"id":1,"v":"a"},{"id":2,"v":"b"}]"#;
        let left = r#"[{"id":3,"v":"c"},{"id":1,"v":"a"},{"id":2,"v":"b"}]"#;
        let right = r#"[{"id":2,"v":"b"}]"#;
        let r = compare_three(left, base, right, Format::Json, &keyed);
        let read = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
        let added = r.entries.iter().find(|e| !e.left.is_empty()).unwrap();
        let merged = take(added, 0, [left, base, right], Format::Json).unwrap();
        assert_eq!(read(&merged), read(left));
        let removed = r.entries.iter().find(|e| !e.right.is_empty()).unwrap();
        let merged = take(removed, 1, [left, base, right], Format::Json).unwrap();
        assert_eq!(read(&merged), read(right));
    }

    #[test]
    fn an_array_both_sides_changed_by_an_ambiguous_pairing_is_one_conflict() {
        let base = r#"{"l": [1, 2, 3], "k": 1}"#;
        let left = r#"{"l": [1, 2], "k": 2}"#;
        let right = r#"{"l": [1, 3], "k": 1}"#;
        let r = compare_three(left, base, right, Format::Json, &Options::default());
        assert_eq!(
            states(&r),
            [
                (r#"$["k"]"#.into(), MergeState::Left),
                (r#"$["l"]"#.into(), MergeState::Conflict),
            ]
        );
        let conflict = &r.entries[1];
        for (side, list) in [(0, "[1,2]"), (1, "[1,3]")] {
            let out = take(conflict, side, [left, base, right], Format::Json).unwrap();
            let v: serde_json::Value = serde_json::from_str(&out).unwrap();
            assert_eq!(v["l"].to_string(), list, "{out}");
        }
        // one side alone keeps its entries
        let r = compare_three(base, base, right, Format::Json, &Options::default());
        assert!(r.entries.iter().all(|e| e.state == MergeState::Right));
        assert!(r.entries.len() > 1, "{:?}", states(&r));
    }

    #[test]
    fn a_side_taken_into_the_base_leaves_only_the_other_side_differing() {
        let base = "a: 1\nb:\n  x: 1\nc: 1\nd:\n  x: 1\nlist:\n  - p\n";
        let left = "a: 2\nb:\n  x: 1\n  y: 2\nc: 1\nd:\n  x: 1\n  y: 2\nlist:\n  - p\n";
        let right = "a: 1\nb: none\nc: 3\nd:\n  x: 3\nlist:\n  - p\n  - q\n";
        let texts = [left, base, right];
        let r = compare_three(left, base, right, Format::Yaml, &Options::default());
        // members of one mapping changed on each side do not conflict
        assert_eq!(
            states(&r),
            [
                (r#"$["a"]"#.into(), MergeState::Left),
                (r#"$["b"]"#.into(), MergeState::Conflict),
                (r#"$["c"]"#.into(), MergeState::Right),
                (r#"$["d"]["x"]"#.into(), MergeState::Right),
                (r#"$["d"]["y"]"#.into(), MergeState::Left),
                (r#"$["list"][1]"#.into(), MergeState::Right),
            ]
        );
        let mut merged = base.to_owned();
        for entry in &r.entries {
            let side = usize::from(entry.state == MergeState::Right);
            if entry.state == MergeState::Conflict {
                continue;
            }
            merged = take(entry, side, [left, &merged, right], Format::Yaml).unwrap();
        }
        assert_eq!(
            merged,
            "a: 2\nb:\n  x: 1\nc: 3\nd:\n  x: 3\n  y: 2\nlist:\n  - p\n  - q\n"
        );
        let conflict = r
            .entries
            .iter()
            .find(|e| e.state == MergeState::Conflict)
            .unwrap();
        assert_eq!(conflict.path, r#"$["b"]"#);
        for side in [0, 1] {
            let out = take(conflict, side, texts, Format::Yaml).unwrap();
            let theirs = [left, right][side];
            let r = super::super::compare(&out, theirs, Format::Yaml);
            assert!(
                r.changes.iter().all(|c| !c.path.starts_with(r#"$["b"]"#)),
                "{out}"
            );
        }
    }
}
