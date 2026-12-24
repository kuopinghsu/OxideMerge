//! Matching the records of two tables by key columns instead of by position.
//!
//! Records whose key is unique on both sides are paired, whatever their order. Records with a
//! duplicate, empty or missing key are never paired by guess: they are paired by position among
//! themselves only to be shown side by side, and are marked ambiguous so that nothing copies
//! them automatically. Values are normalized for comparing only; the tables are not changed.

use super::decimal::{Decimal, Tolerance};
use super::table::Table;
use super::table_rules::{ColumnRule, Compiled, Judged};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Tables with more records than this are compared by position only.
pub const MAX_RECORDS: usize = 2_000_000;

/// A key column, by its header name or, without a header row, by its position (0-based).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyColumn {
    Name(String),
    Index(usize),
}

/// How the columns of the two sides are paired for comparing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColumnPolicy {
    /// The same position on both sides.
    #[default]
    Position,
    /// The same header name, wherever the column is.
    Name,
}

/// The order the matched rows are shown in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowOrder {
    /// The order of the left side; records only on the right follow the right record before
    /// them.
    #[default]
    Left,
    /// The order of the right side; records only on the left follow the left record before them.
    Right,
    /// By key value, numbers by value; records without a key last, in left order.
    Key,
}

/// How records are matched; matching by key is on when `keys` is not empty.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TableMatch {
    /// The first record of each side holds the column names.
    pub header: bool,
    pub keys: Vec<KeyColumn>,
    pub columns: ColumnPolicy,
    /// Records in another order are not differences (they are still counted).
    pub ignore_order: bool,
    /// Numbers at most this far apart are equal; 0 is off.
    pub abs_tolerance: f64,
    /// Numbers apart by at most this fraction of the larger one are equal; 0 is off.
    pub rel_tolerance: f64,
    pub order: RowOrder,
    /// Columns with another name on the right side: the left name, then the right one. Used
    /// where columns are paired by name, and for keys.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<[String; 2]>,
    /// How single columns are compared; a column without a rule uses the tolerances above.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<ColumnRule>,
}

impl TableMatch {
    pub fn by_key(&self) -> bool {
        !self.keys.is_empty()
    }
}

/// What a matched row shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowState {
    Identical,
    /// Both sides have the record, and some compared cells differ.
    Modified,
    /// Only the right side has the record.
    Added,
    /// Only the left side has the record.
    Removed,
    /// The key is duplicate, empty or missing: the records are not matched, unless those that
    /// share it are the same on both sides, one by one.
    Ambiguous,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MatchedRow {
    /// Record index on the left and on the right side.
    pub records: [Option<usize>; 2],
    pub state: RowState,
    /// The record is in another order relative to the other matched records.
    pub moved: bool,
    /// The column names of a header row.
    pub header: bool,
    /// Columns, on each side, whose value differs from the paired column.
    pub changed: [Vec<usize>; 2],
}

impl MatchedRow {
    pub(super) fn new(records: [Option<usize>; 2], state: RowState) -> MatchedRow {
        MatchedRow {
            records,
            state,
            moved: false,
            header: false,
            changed: [Vec::new(), Vec::new()],
        }
    }

    /// The row counts as a difference: a change, a record of one side, an ambiguous key, or
    /// unless the order is ignored, a move.
    pub fn differs(&self, ignore_order: bool) -> bool {
        self.state != RowState::Identical || (self.moved && !ignore_order)
    }
}

/// Why a key or column could not be used as asked.
#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    /// A key column is not on a side (0 left, 1 right).
    MissingKey {
        side: usize,
        column: String,
    },
    /// A key column name is on a side more than once.
    DuplicateKeyColumn {
        side: usize,
        column: String,
    },
    /// Matching by name needs a header row.
    NoHeader,
    /// A column rule that cannot be used, and why.
    BadRule(String),
    TooLarge,
    /// The user stopped the matching.
    Cancelled,
    /// The matching stopped on an internal error.
    Failed,
}

/// Something the user should know about a match that was still made.
#[derive(Clone, Debug, PartialEq)]
pub enum Warning {
    /// A header name is on a side more than once; such columns are paired in their order.
    DuplicateHeader { side: usize, column: String },
    /// An alias or a rule names a column that the side does not have, so it does nothing.
    UnknownColumn { side: usize, column: String },
    /// Columns that only one side has, so they are not compared.
    UnpairedColumns { side: usize, columns: Vec<String> },
    /// Records whose key is on that side more than once.
    DuplicateKeys { side: usize, records: usize },
    /// Records whose key cells are empty or missing.
    EmptyKeys { side: usize, records: usize },
}

const SIDES: [&str; 2] = ["left", "right"];

/// In English, for the command line; the window has its own words.
impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Problem::MissingKey { side, column } => {
                write!(f, "The {} side has no key column {column:?}", SIDES[*side])
            }
            Problem::DuplicateKeyColumn { side, column } => write!(
                f,
                "The {} side has more than one column {column:?}, which is a key",
                SIDES[*side]
            ),
            Problem::NoHeader => f.write_str("Names of columns need a header row"),
            Problem::BadRule(why) => f.write_str(why),
            Problem::TooLarge => write!(f, "More than {MAX_RECORDS} records"),
            Problem::Cancelled => f.write_str("Cancelled"),
            Problem::Failed => f.write_str("Internal error"),
        }
    }
}

/// As [`Problem`].
impl std::fmt::Display for Warning {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Warning::DuplicateHeader { side, column } => write!(
                f,
                "The {} side has more than one column {column:?}; they are paired in their order",
                SIDES[*side]
            ),
            Warning::UnknownColumn { side, column } => write!(
                f,
                "The {} side has no column {column:?}, so its rule or other name has no effect",
                SIDES[*side]
            ),
            Warning::UnpairedColumns { side, columns } => write!(
                f,
                "Columns only on the {} side are not compared: {}",
                SIDES[*side],
                columns.join(", ")
            ),
            Warning::DuplicateKeys { side, records } => write!(
                f,
                "{records} records of the {} side share their key and are not matched",
                SIDES[*side]
            ),
            Warning::EmptyKeys { side, records } => write!(
                f,
                "{records} records of the {} side have no key and are not matched",
                SIDES[*side]
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub identical: usize,
    pub added: usize,
    pub removed: usize,
    pub modified: usize,
    pub moved: usize,
    pub ambiguous: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableDiff {
    /// In the order of [`TableMatch::order`], the header row first.
    pub rows: Vec<MatchedRow>,
    /// Compared columns: the left and right column of each pair.
    pub columns: Vec<[Option<usize>; 2]>,
    /// How each pair of `columns` was compared.
    pub rules: Vec<Compiled>,
    /// The key columns of each side.
    pub key_columns: [Vec<usize>; 2],
    pub counts: Counts,
    pub warnings: Vec<Warning>,
    pub ignore_order: bool,
}

impl TableDiff {
    /// Compares the cells of column pair `pair` in a row again, telling the numbers and how far
    /// apart they are; nothing when a side has no such cell.
    pub fn judge(
        &self,
        tables: [&Table; 2],
        records: [Option<usize>; 2],
        pair: usize,
        eq: &dyn Fn(&str, &str) -> bool,
    ) -> Option<Judged> {
        let cell = |side: usize| {
            let column = self.columns.get(pair)?[side]?;
            let record = tables[side].records.get(records[side]?)?;
            Some(cell(record, column))
        };
        Some(self.rules.get(pair)?.judge(cell(0)?, cell(1)?, eq))
    }

    /// The column of side `to` paired with column `column` of side `from`.
    pub fn paired_column(&self, from: usize, column: usize, to: usize) -> Option<usize> {
        self.columns
            .iter()
            .find(|c| c[from] == Some(column))
            .and_then(|c| c[to])
    }

    #[cfg(test)]
    pub fn differences(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.differs(self.ignore_order))
            .count()
    }
}

/// The cell of `record` in `column`, which the table has. A record that ends before it has nothing
/// there: those of a workbook end at their last value.
pub fn cell(record: &super::table::Record, column: usize) -> &str {
    record.cells.get(column).map_or("", String::as_str)
}

/// How many of the first column pairs a record can have a cell in.
struct Reach(Vec<usize>);

impl Reach {
    fn new(columns: &[[Option<usize>; 2]], side: usize) -> Reach {
        let width = columns.iter().filter_map(|pair| pair[side]).max();
        // For each column the number of its pair, and then the largest up to there.
        let mut reach = vec![0; width.map_or(0, |c| c + 1) + 1];
        for (at, pair) in columns.iter().enumerate() {
            if let Some(column) = pair[side] {
                reach[column + 1] = at + 1;
            }
        }
        for column in 1..reach.len() {
            reach[column] = reach[column].max(reach[column - 1]);
        }
        Reach(reach)
    }

    /// The pairs after these have no cell in `record`.
    fn of(&self, record: &super::table::Record) -> usize {
        self.0[record.cells.len().min(self.0.len() - 1)]
    }
}

/// How cells are compared: `key` normalizes a key cell; `eq` tells whether two values are
/// the same under the compare options.
pub struct Compare<'a> {
    pub key: &'a dyn Fn(&str) -> String,
    pub eq: &'a dyn Fn(&str, &str) -> bool,
}

/// Cells compared as text by the compare options.
pub struct CellText {
    normalizer: super::diff::Normalizer,
    ignore_eol: bool,
    options: super::diff::DiffOptions,
}

impl CellText {
    /// The compare options for text, but for the tolerance of numbers: a table has its own.
    pub fn new(options: &super::diff::DiffOptions) -> CellText {
        let options = super::diff::DiffOptions {
            numeric_tolerance_enabled: false,
            ..options.clone()
        };
        CellText {
            normalizer: super::diff::Normalizer::new(&options),
            ignore_eol: options.ignore_eol,
            options,
        }
    }

    fn clean<'a>(&self, cell: &'a str) -> std::borrow::Cow<'a, str> {
        if self.ignore_eol && cell.contains('\r') {
            return cell.replace("\r\n", "\n").replace('\r', "\n").into();
        }
        cell.into()
    }

    pub fn key(&self, cell: &str) -> String {
        self.normalizer.key(&self.clean(cell)).into_owned()
    }

    pub fn same(&self, a: &str, b: &str) -> bool {
        a == b || self.normalizer.close(&self.clean(a), &self.clean(b))
    }

    /// Where each record after the header is among the rows of the two tables lined up as text
    /// is, so that a record put in between does not make all below it differ. Only the columns
    /// compared count.
    fn places(
        &self,
        tables: [&Table; 2],
        first: usize,
        columns: &[[Option<usize>; 2]],
        rules: &[Compiled],
    ) -> [Vec<usize>; 2] {
        let lines_of = |wanted: &dyn Fn(&Compiled) -> bool| {
            let compared: Vec<[Option<usize>; 2]> = columns
                .iter()
                .zip(rules)
                .filter(|(pair, rule)| pair[0].is_some() && pair[1].is_some() && wanted(rule))
                .map(|(pair, _)| *pair)
                .collect();
            let reach = [0, 1].map(|side| Reach::new(&compared, side));
            [0, 1].map(|side| {
                let records = tables[side].records.get(first..).unwrap_or_default();
                let line = |r: &super::table::Record| {
                    let mut line = String::new();
                    let mut before = 0;
                    // Nothing is written for the cells after the last with a value: a sheet may
                    // be thousands of columns wide for one cell in it.
                    for (at, pair) in compared[..reach[side].of(r)].iter().enumerate() {
                        let cell = pair[side].map_or("", |c| cell(r, c));
                        if !cell.is_empty() {
                            line.extend(std::iter::repeat_n('\u{1f}', at - before));
                            line.push_str(cell);
                            before = at;
                        }
                    }
                    line
                };
                records.iter().map(line).collect::<Vec<_>>()
            })
        };
        // Values within a tolerance are other text. The columns without one, such as a time,
        // tell which records belong together, when no two records of a side have the same there.
        let distinct = |lines: &[Vec<String>; 2]| {
            lines.iter().all(|lines| {
                let mut seen = HashSet::with_capacity(lines.len());
                lines.iter().all(|line| seen.insert(line.as_str()))
            })
        };
        let some_near = rules.iter().any(|r| !r.ignores() && !r.as_text());
        let lines = Some(lines_of(&|rule| rule.as_text()))
            .filter(|lines| some_near && distinct(lines))
            .unwrap_or_else(|| lines_of(&|rule| !rule.ignores()));
        super::cancel::check();
        let options = super::diff::DiffOptions {
            // The cells of a table are no program text, and no records are left out.
            ignore_blank_lines: false,
            detect_moved: false,
            ..self.options.clone()
        };
        let aligned = super::diff::compute(&[&lines[0], &lines[1]], &options);
        let mut out = [Vec::new(), Vec::new()];
        for (at, row) in aligned.rows.iter().enumerate() {
            for (side, places) in out.iter_mut().enumerate() {
                places.extend(row.line(side).map(|_| at));
            }
        }
        out
    }

    /// [`compare_with_stop`] with these. Without a key, the records are lined up as text is,
    /// unless each is the same as the one at its place when the rules are applied.
    pub fn compare(
        &self,
        left: &Table,
        right: &Table,
        opts: &TableMatch,
        stop: &dyn Fn(usize) -> bool,
    ) -> Result<TableDiff, Problem> {
        let (key, eq) = (|s: &str| self.key(s), |a: &str, b: &str| self.same(a, b));
        let compare = Compare { key: &key, eq: &eq };
        let first = usize::from(opts.header);
        if opts.by_key() {
            return compare_placed(left, right, opts, &compare, None, stop);
        }
        let places = |columns: &[[Option<usize>; 2]], rules: &[Compiled]| {
            self.places([left, right], first, columns, rules)
        };
        let found = compare_placed(left, right, opts, &compare, Some(&places), stop)?;
        let differs = |diff: &TableDiff| diff.rows.iter().any(|row| row.differs(false));
        if left.records.len() == right.records.len() && differs(&found) {
            // Values within the tolerance are other text, so they may be lined up wrongly.
            let straight = compare_placed(left, right, opts, &compare, None, stop)?;
            if !differs(&straight) {
                return Ok(straight);
            }
        }
        Ok(found)
    }
}

fn header_names(table: &Table) -> Vec<String> {
    table
        .records
        .first()
        .map(|r| r.cells.iter().map(|c| c.trim().to_string()).collect())
        .unwrap_or_default()
}

fn column_label(names: &[String], column: usize) -> String {
    match names.get(column) {
        Some(name) if !name.is_empty() => name.clone(),
        _ => format!("#{}", column + 1),
    }
}

/// The name on the right side of the column that the left side calls `name`.
fn right_name<'a>(aliases: &'a [[String; 2]], name: &'a str) -> &'a str {
    let alias = aliases.iter().find(|[left, _]| left.trim() == name.trim());
    alias.map_or(name, |[_, right]| right)
}

/// The position of key column `key` on a side.
fn key_index(
    names: &[String],
    key: &KeyColumn,
    side: usize,
    aliases: &[[String; 2]],
) -> Result<usize, Problem> {
    match key {
        KeyColumn::Index(i) => Ok(*i),
        KeyColumn::Name(name) => {
            let name = match side {
                0 => name,
                _ => right_name(aliases, name),
            };
            let mut found = names.iter().enumerate().filter(|(_, n)| *n == name.trim());
            match (found.next(), found.next()) {
                (Some((i, _)), None) => Ok(i),
                (None, _) => Err(Problem::MissingKey {
                    side,
                    column: name.to_owned(),
                }),
                (Some(_), Some(_)) => Err(Problem::DuplicateKeyColumn {
                    side,
                    column: name.to_owned(),
                }),
            }
        }
    }
}

/// How many columns `table` has up to the last with a value.
pub fn width(table: &Table) -> usize {
    table
        .records
        .iter()
        .map(|r| r.cells.len())
        .max()
        .unwrap_or(0)
}

/// Pairs the columns of the two sides.
fn pair_columns(
    widths: [usize; 2],
    names: &[Vec<String>; 2],
    policy: ColumnPolicy,
    aliases: &[[String; 2]],
    warnings: &mut Vec<Warning>,
) -> Vec<[Option<usize>; 2]> {
    if policy == ColumnPolicy::Position {
        let pairs: Vec<[Option<usize>; 2]> = (0..widths[0].max(widths[1]))
            .map(|c| [(c < widths[0]).then_some(c), (c < widths[1]).then_some(c)])
            .collect();
        unpaired(&pairs, names, warnings);
        return pairs;
    }
    for (side, side_names) in names.iter().enumerate() {
        let mut seen = HashMap::new();
        for name in side_names.iter().filter(|n| !n.is_empty()) {
            *seen.entry(name.as_str()).or_insert(0) += 1;
        }
        let mut dups: Vec<&str> = seen
            .into_iter()
            .filter(|&(_, n)| n > 1)
            .map(|(k, _)| k)
            .collect();
        dups.sort_unstable();
        for column in dups {
            warnings.push(Warning::DuplicateHeader {
                side,
                column: column.to_string(),
            });
        }
    }
    // The n-th column of a name on the right, for each name.
    let mut right: HashMap<(&str, usize), usize> = HashMap::new();
    let mut occurrence: HashMap<&str, usize> = HashMap::new();
    // Columns without a name are paired with each other in their order.
    let unnamed = |side: usize| {
        let name = move |c: &usize| names[side].get(*c).is_none_or(String::is_empty);
        (0..widths[side]).filter(name)
    };
    let blank: HashMap<usize, usize> = unnamed(0).zip(unnamed(1)).collect();
    for (j, name) in names[1].iter().enumerate().take(widths[1]) {
        if name.is_empty() {
            continue;
        }
        let k = occurrence.entry(name.as_str()).or_insert(0);
        right.insert((name.as_str(), *k), j);
        *k += 1;
    }
    let mut used = vec![false; widths[1]];
    let mut partners = vec![None; widths[0]];
    occurrence.clear();
    // An alias is meant, a name that is the same by itself is not: it gives way, wherever the
    // two columns stand.
    let has_alias = |name: &str| aliases.iter().any(|[left, _]| left.trim() == name.trim());
    for with_alias in [true, false] {
        for (i, name) in names[0].iter().enumerate().take(widths[0]) {
            if name.is_empty() || has_alias(name) != with_alias {
                continue;
            }
            let k = occurrence.entry(name.as_str()).or_insert(0);
            let j = right.get(&(right_name(aliases, name).trim(), *k)).copied();
            *k += 1;
            partners[i] = j.filter(|&j| !std::mem::replace(&mut used[j], true));
        }
    }
    let mut pairs = Vec::new();
    for (i, partner) in partners.into_iter().enumerate() {
        let j = partner.or_else(|| blank.get(&i).copied());
        if let Some(j) = j {
            used[j] = true;
        }
        pairs.push([Some(i), j]);
    }
    for (j, used) in used.iter().enumerate() {
        if !used {
            pairs.push([None, Some(j)]);
        }
    }
    unpaired(&pairs, names, warnings);
    pairs
}

/// Warns of the columns of one side that have none on the other, which are not compared.
fn unpaired(pairs: &[[Option<usize>; 2]], names: &[Vec<String>; 2], warnings: &mut Vec<Warning>) {
    for side in 0..2 {
        let columns: Vec<String> = pairs
            .iter()
            .filter(|p| p[1 - side].is_none())
            .filter_map(|p| p[side])
            .map(|c| column_label(&names[side], c))
            .collect();
        if !columns.is_empty() {
            warnings.push(Warning::UnpairedColumns { side, columns });
        }
    }
}

/// The tolerance of columns without a rule of their own.
fn general_tolerance(opts: &TableMatch) -> Tolerance {
    // The shortest digits that give the setting are those the user typed.
    let limit = |value: f64| {
        (value > 0.0)
            .then(|| Decimal::parse(&value.to_string()))
            .flatten()
    };
    Tolerance {
        absolute: limit(opts.abs_tolerance),
        relative: limit(opts.rel_tolerance),
    }
}

/// Which of `rules` is for the column called `name`, at place `column` of the left side.
pub fn rule_of(rules: &[ColumnRule], name: &str, column: Option<usize>) -> Option<usize> {
    let place = |rule: &ColumnRule| {
        let place = rule.column.trim().strip_prefix('#')?;
        place.parse::<usize>().ok()?.checked_sub(1)
    };
    let named = |rule: &ColumnRule| !name.is_empty() && rule.column.trim() == name;
    let placed = |rule: &ColumnRule| column.is_some() && place(rule) == column;
    let every = |rule: &ColumnRule| rule.column.trim() == "*";
    let first = |test: &dyn Fn(&ColumnRule) -> bool| rules.iter().position(test);
    first(&named)
        .or_else(|| first(&placed))
        .or_else(|| first(&every))
}

/// How each pair of columns is compared: by the rule for its left name (that of the right side
/// where the left one has no such column), else for its place on the left,
/// else for all columns (`*`), else as `opts` says for the table.
fn pair_rules(
    opts: &TableMatch,
    names: &[Vec<String>; 2],
    pairs: &[[Option<usize>; 2]],
    warnings: &mut Vec<Warning>,
) -> Result<Vec<Compiled>, Problem> {
    let mut rules = Vec::with_capacity(opts.rules.len());
    for rule in &opts.rules {
        let compiled = rule.compile();
        rules.push(compiled.map_err(|e| Problem::BadRule(format!("{e:#}")))?);
    }
    let mut used = vec![false; rules.len()];
    let plain = Compiled::plain(general_tolerance(opts));
    let mut out = Vec::with_capacity(pairs.len());
    for pair in pairs {
        let side = usize::from(pair[0].is_none());
        let name = pair[side].and_then(|c| names[side].get(c));
        out.push(
            match rule_of(&opts.rules, name.map_or("", |n| n), pair[0]) {
                Some(i) => {
                    used[i] = true;
                    rules[i].clone()
                }
                None => plain.clone(),
            },
        );
    }
    for (rule, used) in opts.rules.iter().zip(used) {
        if !used && rule.column.trim() != "*" {
            warnings.push(Warning::UnknownColumn {
                side: 0,
                column: rule.column.trim().to_owned(),
            });
        }
    }
    for alias in &opts.aliases {
        for (side, name) in alias.iter().enumerate() {
            // An empty side has no columns to miss one of.
            if !names[side].is_empty() && !names[side].iter().any(|n| n == name.trim()) {
                warnings.push(Warning::UnknownColumn {
                    side,
                    column: name.trim().to_owned(),
                });
            }
        }
    }
    Ok(out)
}

/// Indices into `seq` of a longest increasing subsequence of it.
fn longest_increasing(seq: &[u32]) -> Vec<u32> {
    let mut tails: Vec<u32> = Vec::new();
    let mut prev = vec![u32::MAX; seq.len()];
    for (i, &v) in seq.iter().enumerate() {
        let pos = tails.partition_point(|&t| seq[t as usize] < v);
        if pos > 0 {
            prev[i] = tails[pos - 1];
        }
        if pos == tails.len() {
            tails.push(i as u32);
        } else {
            tails[pos] = i as u32;
        }
    }
    let mut out = Vec::with_capacity(tails.len());
    let mut cur = tails.last().copied();
    while let Some(i) = cur {
        out.push(i);
        cur = Some(prev[i as usize]).filter(|&before| before != u32::MAX);
    }
    out.reverse();
    out
}

/// Which matched records are out of their order: those with a key off a longest run in the same
/// order, and of the others, which say less, those that do not fit in between that run. `matched`
/// has the right record of each, in the order of the left ones, and whether a key of its own says
/// that the two are the same.
pub(super) fn moves(matched: &[(u32, bool)]) -> Vec<bool> {
    let keyed = matched.iter().enumerate().filter(|(_, m)| m.1);
    let keyed: Vec<u32> = keyed.map(|(n, _)| n as u32).collect();
    let order: Vec<u32> = keyed.iter().map(|&n| matched[n as usize].0).collect();
    let mut moved = vec![true; matched.len()];
    for i in longest_increasing(&order) {
        moved[keyed[i as usize] as usize] = false;
    }
    drop((keyed, order));
    let mut next = vec![u32::MAX; matched.len()];
    let mut following = u32::MAX;
    for n in (0..matched.len()).rev() {
        next[n] = following;
        if !moved[n] {
            following = matched[n].0;
        }
    }
    let mut before = None;
    for (n, &(right, keyed)) in matched.iter().enumerate() {
        moved[n] &= keyed || before.is_some_and(|b| right < b) || right > next[n];
        if !moved[n] {
            before = Some(right);
        }
    }
    moved
}

/// Matches the records of `left` and `right` by the key columns of `opts`, or without any, each
/// with the one in the same place.
#[cfg(test)]
pub fn compare(
    left: &Table,
    right: &Table,
    opts: &TableMatch,
    cmp: &Compare,
) -> Result<TableDiff, Problem> {
    compare_with_stop(left, right, opts, cmp, &|_| false)
}

/// The columns whose names differ: names are text, whatever the rule of the column, and one
/// that an alias gives on purpose is not a difference.
fn header_changes(
    tables: [&Table; 2],
    columns: &[[Option<usize>; 2]],
    rules: &[Compiled],
    opts: &TableMatch,
    cmp: &Compare,
) -> [Vec<usize>; 2] {
    let mut out = [Vec::new(), Vec::new()];
    for (pair, rule) in columns.iter().zip(rules) {
        let [Some(a), Some(b)] = *pair else { continue };
        let headers = tables.map(|t| &t.records[0]);
        let (x, y) = (cell(headers[0], a), cell(headers[1], b));
        let alias = opts
            .aliases
            .iter()
            .find(|[left, _]| left.trim() == x.trim());
        let same = (cmp.eq)(x, y) || alias.is_some_and(|[_, right]| right.trim() == y.trim());
        if !same && !rule.ignores() {
            out[0].extend(Some(a).filter(|&a| a < headers[0].cells.len()));
            out[1].extend(Some(b).filter(|&b| b < headers[1].cells.len()));
        }
    }
    out
}

/// The keys of the records of one side, one after another in one text: a list of texts for each
/// of a million records would take many times the room.
#[derive(Default)]
pub(super) struct Keys {
    text: String,
    /// Where the key of each record ends in `text`; one that is empty is a record without a key.
    ends: Vec<usize>,
}

impl Keys {
    /// Adds the key made of the cells `parts`. There is none when all of them are blank.
    pub(super) fn push(&mut self, parts: impl Iterator<Item = String>) {
        let start = self.text.len();
        let mut blank = true;
        for part in parts {
            blank &= part.trim().is_empty();
            // Its length goes before a part, so that no two keys read the same.
            self.text.push_str(&format!("{}:{part}", part.len()));
        }
        if blank {
            self.text.truncate(start);
        }
        self.ends.push(self.text.len());
    }

    pub(super) fn clear(&mut self) {
        self.text.clear();
        self.ends.clear();
    }

    pub(super) fn get(&self, record: usize) -> Option<&str> {
        let end = *self.ends.get(record)?;
        let start = record.checked_sub(1).map_or(0, |i| self.ends[i]);
        (start < end).then(|| &self.text[start..end])
    }

    fn iter(&self) -> impl Iterator<Item = Option<&str>> {
        (0..self.ends.len()).map(|i| self.get(i))
    }
}

/// The parts of a key of [`Keys`].
fn key_parts(mut key: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    while let Some((length, rest)) = key.split_once(':') {
        let length = length.parse().unwrap_or(rest.len());
        let (part, rest) = rest.split_at(length);
        parts.push(part);
        key = rest;
    }
    parts
}

/// The records of one side with the same key: the first of them, and how many they are.
#[derive(Clone, Copy, Default)]
struct Group {
    first: u32,
    count: u32,
}

/// Records handled between two calls of the `stop` callback.
const STEP: usize = 4096;

/// [`compare`], calling `stop` with the number of records handled so far every few thousand
/// records; it returns [`Problem::Cancelled`] once `stop` returns true.
#[cfg(test)]
pub fn compare_with_stop(
    left: &Table,
    right: &Table,
    opts: &TableMatch,
    cmp: &Compare,
    stop: &dyn Fn(usize) -> bool,
) -> Result<TableDiff, Problem> {
    compare_placed(left, right, opts, cmp, None, stop)
}

/// What pairs records without a key: their places, from the columns paired and their rules.
type Places<'a> = &'a dyn Fn(&[[Option<usize>; 2]], &[Compiled]) -> [Vec<usize>; 2];

/// What is settled before records are matched: which columns are compared with which, and how.
pub(super) struct Plan {
    /// The key columns of each side.
    pub keys: [Vec<usize>; 2],
    pub columns: Vec<[Option<usize>; 2]>,
    /// How each pair of `columns` is compared.
    pub rules: Vec<Compiled>,
    pub warnings: Vec<Warning>,
    reach: [Reach; 2],
}

/// The key columns of each side. Of each table no more than its first record is looked at.
pub(super) fn key_columns(
    tables: [&Table; 2],
    opts: &TableMatch,
) -> Result<[Vec<usize>; 2], Problem> {
    if !opts.header
        && (opts.columns == ColumnPolicy::Name
            || !opts.aliases.is_empty()
            || opts.keys.iter().any(|k| matches!(k, KeyColumn::Name(_))))
    {
        return Err(Problem::NoHeader);
    }
    let mut keys = [Vec::new(), Vec::new()];
    for (side, k) in keys.iter_mut().enumerate() {
        // An empty side has no records to key, nor a header to find the columns in.
        if tables[side].records.is_empty() {
            continue;
        }
        let names = match opts.header {
            true => header_names(tables[side]),
            false => Vec::new(),
        };
        for key in &opts.keys {
            k.push(key_index(&names, key, side, &opts.aliases)?);
        }
    }
    Ok(keys)
}

impl Plan {
    /// For tables that are `widths` columns wide and start with the same record as `tables`.
    pub fn new(
        tables: [&Table; 2],
        widths: [usize; 2],
        opts: &TableMatch,
    ) -> Result<Plan, Problem> {
        let keys = key_columns(tables, opts)?;
        let names = match opts.header {
            true => tables.map(header_names),
            false => [Vec::new(), Vec::new()],
        };
        let mut warnings = Vec::new();
        let columns = pair_columns(widths, &names, opts.columns, &opts.aliases, &mut warnings);
        let rules = pair_rules(opts, &names, &columns, &mut warnings)?;
        let reach = [0, 1].map(|side| Reach::new(&columns, side));
        Ok(Plan {
            keys,
            columns,
            rules,
            warnings,
            reach,
        })
    }

    /// The columns of each side whose value in its record of `records` differs from the other.
    pub fn changed(
        &self,
        tables: [&Table; 2],
        records: [usize; 2],
        eq: &dyn Fn(&str, &str) -> bool,
    ) -> [Vec<usize>; 2] {
        let [a, b] = [0, 1].map(|side| &tables[side].records[records[side]]);
        let mut out = [Vec::new(), Vec::new()];
        // Where both records have ended there is nothing to differ.
        let most = self.reach[0].of(a).max(self.reach[1].of(b));
        for (pair, rule) in self.columns.iter().zip(&self.rules).take(most) {
            // A column that only one side has is not compared.
            let [Some(x), Some(y)] = *pair else { continue };
            if !rule.same(cell(a, x), cell(b, y), eq) {
                out[0].extend(pair[0].filter(|&c| c < a.cells.len()));
                out[1].extend(pair[1].filter(|&c| c < b.cells.len()));
            }
        }
        out
    }
}

/// The records of two tables put together by their keys, not yet in an order for both.
pub(super) struct Paired {
    /// The header row, if there is one, and a row for each record of the left side, in order.
    pub rows: Vec<MatchedRow>,
    /// The records of the right side that have no part in `rows`, in order.
    pub right_only: Vec<MatchedRow>,
    /// Which of `rows` are records that both sides have, and whether a key of their own says so.
    pub matched: Vec<(usize, bool)>,
    /// The keys of the records after the header.
    pub keys: [Keys; 2],
    /// Records of each side whose key others there have too, and those without a key.
    pub duplicate: [usize; 2],
    pub empty: [usize; 2],
}

/// Pairs the records of `tables` by their keys, or without any by `places`, or the place they are
/// at. `stop` is told how many records were handled.
pub(super) fn pair_records(
    tables: [&Table; 2],
    plan: &Plan,
    opts: &TableMatch,
    cmp: &Compare,
    places: Option<Places>,
    stop: &dyn Fn(usize) -> bool,
) -> Result<Paired, Problem> {
    if tables.iter().any(|t| t.records.len() > MAX_RECORDS) {
        return Err(Problem::TooLarge);
    }
    let [left, right] = tables;
    let first = usize::from(opts.header);
    let places = places.map(|places| places(&plan.columns, &plan.rules));

    // Records handled, for `stop`: keys of both sides, then the left, then the right records.
    let mut done = 0;
    let mut step = |n: usize| {
        done += n;
        if stop(done) {
            Err(Problem::Cancelled)
        } else {
            Ok(())
        }
    };
    // Normalized keys; `None` when a key cell is missing or all of them are empty.
    let mut record_keys = [Keys::default(), Keys::default()];
    for (side, out) in record_keys.iter_mut().enumerate() {
        let records = tables[side].records.get(first..).unwrap_or_default();
        out.ends.reserve_exact(records.len());
        for (at, chunk) in records.chunks(STEP).enumerate() {
            for (i, r) in chunk.iter().enumerate() {
                if opts.by_key() {
                    let cells = plan.keys[side].iter().map(|&c| cell(r, c));
                    out.push(cells.map(|v| (cmp.key)(v)));
                } else {
                    let i = at * STEP + i;
                    let place = places.as_ref().map_or(i, |p| p[side][i]);
                    out.push([place.to_string()].into_iter());
                }
            }
            step(chunk.len())?;
        }
    }
    let mut index: HashMap<&str, [Group; 2]> = HashMap::new();
    for (side, keys) in record_keys.iter().enumerate() {
        for (i, key) in keys.iter().enumerate() {
            if i % STEP == STEP - 1 {
                step(0)?;
            }
            if let Some(key) = key {
                let group = &mut index.entry(key).or_default()[side];
                if group.count == 0 {
                    group.first = (i + first) as u32;
                }
                group.count += 1;
            }
        }
    }
    let count = |side: usize, key: &str| index.get(key).map_or(0, |g| g[side].count);

    let changed = |l: usize, r: usize| plan.changed(tables, [l, r], cmp.eq);

    let mut rows: Vec<MatchedRow> = Vec::new();
    if opts.header {
        let has = [!left.records.is_empty(), !right.records.is_empty()];
        let (state, ch) = match has {
            [true, true] => {
                let ch = header_changes(tables, &plan.columns, &plan.rules, opts, cmp);
                let same = ch[0].is_empty() && ch[1].is_empty();
                let state = if same {
                    RowState::Identical
                } else {
                    RowState::Modified
                };
                (state, ch)
            }
            [true, false] => (RowState::Removed, Default::default()),
            [false, true] => (RowState::Added, Default::default()),
            [false, false] => (RowState::Identical, Default::default()),
        };
        if has[0] || has[1] {
            rows.push(MatchedRow {
                header: true,
                changed: ch,
                ..MatchedRow::new([has[0].then_some(0), has[1].then_some(0)], state)
            });
        }
    }

    // Ambiguous records of each side, in order, grouped so the n-th of a group is shown beside
    // the n-th of the same group.
    type Groups<'a> = HashMap<Option<&'a str>, std::collections::VecDeque<usize>>;
    let [left_groups, mut right_groups] = [0, 1].map(|side| {
        let mut groups = Groups::new();
        for (i, k) in record_keys[side].iter().enumerate() {
            if k.is_none_or(|k| count(0, k) > 1 || count(1, k) > 1) {
                groups.entry(k).or_default().push_back(i + first);
            }
        }
        groups
    });
    // Records that are the same one by one on both sides, such as empty ones, need no key to go
    // together: nothing about them differs, whichever goes with which.
    let mut same_groups: HashSet<Option<&str>> = HashSet::new();
    for (k, ls) in &left_groups {
        let Some(rs) = right_groups.get(k).filter(|rs| rs.len() == ls.len()) else {
            continue;
        };
        let mut same = true;
        for (n, (&l, &r)) in ls.iter().zip(rs).enumerate() {
            if n % STEP == STEP - 1 {
                step(0)?;
            }
            let ch = changed(l, r);
            same = ch[0].is_empty() && ch[1].is_empty();
            if !same {
                break;
            }
        }
        if same {
            same_groups.insert(*k);
        }
    }
    let mut placed_right = vec![false; right.records.len()];
    if opts.header && !right.records.is_empty() {
        placed_right[0] = true;
    }
    // The rows of records on both sides, and whether a key of their own says that they are.
    let mut matched: Vec<(usize, bool)> = Vec::new();
    for (i, k) in record_keys[0].iter().enumerate() {
        if i % STEP == STEP - 1 {
            step(STEP)?;
        }
        let l = i + first;
        match k {
            Some(k) if count(0, k) == 1 && count(1, k) == 1 => {
                let r = index[k][1].first as usize;
                placed_right[r] = true;
                let ch = changed(l, r);
                let state = if ch[0].is_empty() && ch[1].is_empty() {
                    RowState::Identical
                } else {
                    RowState::Modified
                };
                matched.push((rows.len(), true));
                rows.push(MatchedRow {
                    changed: ch,
                    ..MatchedRow::new([Some(l), Some(r)], state)
                });
            }
            Some(k) if count(0, k) == 1 && count(1, k) == 0 => {
                rows.push(MatchedRow::new([Some(l), None], RowState::Removed));
            }
            _ if same_groups.contains(&k) => {
                let r = right_groups.get_mut(&k).and_then(|g| g.pop_front());
                placed_right[r.expect("as many on both sides")] = true;
                matched.push((rows.len(), false));
                rows.push(MatchedRow::new([Some(l), r], RowState::Identical));
            }
            _ => {
                let r = right_groups.get_mut(&k).and_then(|g| g.pop_front());
                let ch = r.map(|r| changed(l, r)).unwrap_or_default();
                if let Some(r) = r {
                    placed_right[r] = true;
                }
                rows.push(MatchedRow {
                    changed: ch,
                    ..MatchedRow::new([Some(l), r], RowState::Ambiguous)
                });
            }
        }
    }

    let mut right_only = Vec::new();
    let header_slots = first.min(right.records.len());
    for (r, k) in std::iter::repeat_n(None, header_slots)
        .chain(record_keys[1].iter())
        .enumerate()
    {
        if r % STEP == STEP - 1 {
            step(STEP)?;
        }
        if !placed_right[r] {
            let state = match k {
                Some(k) if count(0, k) == 0 && count(1, k) == 1 => RowState::Added,
                _ => RowState::Ambiguous,
            };
            right_only.push(MatchedRow::new([None, Some(r)], state));
        }
    }
    let mut duplicate = [0usize; 2];
    let mut empty = [0usize; 2];
    for (side, keys) in record_keys.iter().enumerate() {
        for k in keys.iter() {
            match k {
                _ if same_groups.contains(&k) => {}
                None => empty[side] += 1,
                Some(k) if count(side, k) > 1 => duplicate[side] += 1,
                _ => {}
            }
        }
    }
    Ok(Paired {
        rows,
        right_only,
        matched,
        keys: record_keys,
        duplicate,
        empty,
    })
}

/// [`compare_with_stop`], where records without a key are paired by `places` instead of by
/// their positions.
fn compare_placed(
    left: &Table,
    right: &Table,
    opts: &TableMatch,
    cmp: &Compare,
    places: Option<Places>,
    stop: &dyn Fn(usize) -> bool,
) -> Result<TableDiff, Problem> {
    let tables = [left, right];
    if tables.iter().any(|t| t.records.len() > MAX_RECORDS) {
        return Err(Problem::TooLarge);
    }
    let first = usize::from(opts.header);
    let plan = Plan::new(tables, tables.map(width), opts)?;
    let paired = pair_records(tables, &plan, opts, cmp, places, stop)?;
    let (mut rows, record_keys) = (paired.rows, paired.keys);

    // Records only on the right go after the row of the right record before them.
    let mut row_of_right = vec![u32::MAX; right.records.len()];
    for (i, r) in rows.iter().enumerate() {
        if let Some(rr) = r.records[1] {
            row_of_right[rr] = i as u32;
        }
    }
    let mut after: Vec<(usize, MatchedRow)> = Vec::with_capacity(paired.right_only.len());
    let (mut last, mut seen) = (None, 0);
    for extra in paired.right_only {
        let at = extra.records[1].unwrap_or(0);
        for &row in &row_of_right[seen..at] {
            last = Some(row).filter(|&row| row != u32::MAX).or(last);
        }
        seen = at;
        after.push((last.map_or(0, |i| i as usize + 1), extra));
    }
    drop(row_of_right);

    let right_of = |&(i, keyed): &(usize, bool)| (rows[i].records[1].unwrap_or(0) as u32, keyed);
    let order: Vec<(u32, bool)> = paired.matched.iter().map(right_of).collect();
    for (&(i, _), moved) in paired.matched.iter().zip(moves(&order)) {
        rows[i].moved = moved;
    }

    // Put in from the last on, so that the rows are not held a second time.
    after.sort_by_key(|(at, _)| *at);
    let mut out = rows;
    let mut from = out.len();
    out.resize(
        from + after.len(),
        MatchedRow::new([None, None], RowState::Identical),
    );
    let mut to = out.len();
    while let Some((at, extra)) = after.pop() {
        while from > at {
            from -= 1;
            to -= 1;
            out.swap(from, to);
        }
        to -= 1;
        out[to] = extra;
    }
    let key_of = |r: &MatchedRow| {
        (0..2).find_map(|side| {
            let i = r.records[side]?.checked_sub(first)?;
            record_keys[side].get(i)
        })
    };
    reorder(&mut out, opts.order, key_of);
    let mut counts = Counts::default();
    for r in out.iter().filter(|r| !r.header) {
        match r.state {
            RowState::Identical => counts.identical += 1,
            RowState::Modified => counts.modified += 1,
            RowState::Added => counts.added += 1,
            RowState::Removed => counts.removed += 1,
            RowState::Ambiguous => counts.ambiguous += 1,
        }
        if r.moved {
            counts.moved += 1;
        }
    }
    let mut warnings = plan.warnings;
    warnings.extend(key_warnings(paired.duplicate, paired.empty));
    Ok(TableDiff {
        rows: out,
        columns: plan.columns,
        rules: plan.rules,
        key_columns: plan.keys,
        counts,
        warnings,
        ignore_order: opts.ignore_order,
    })
}

/// The warnings of the records of each side whose key is `duplicate` or `empty`.
pub(super) fn key_warnings(duplicate: [usize; 2], empty: [usize; 2]) -> Vec<Warning> {
    let mut warnings = Vec::new();
    for side in 0..2 {
        if duplicate[side] > 0 {
            warnings.push(Warning::DuplicateKeys {
                side,
                records: duplicate[side],
            });
        }
        if empty[side] > 0 {
            warnings.push(Warning::EmptyKeys {
                side,
                records: empty[side],
            });
        }
    }
    warnings
}

/// `content`, a report of a 2-way compare as `format`, with what matching by key found added
/// after its differences, which stay those of the text: `<table-match>` in XML, and `lines`
/// (a heading, then the settings, counts and warnings in words) in HTML and slideshows. Other
/// formats come back unchanged.
pub fn annotate_report(
    mut content: String,
    format: super::report::ReportFormat,
    opts: &TableMatch,
    found: (&Counts, &[Warning]),
    lines: &[String],
) -> String {
    use super::report::ReportFormat;
    use std::fmt::Write;
    let esc = super::xml_report::esc;
    match format {
        ReportFormat::Xml => {
            let columns = match opts.columns {
                ColumnPolicy::Position => "position",
                ColumnPolicy::Name => "name",
            };
            let order = match opts.order {
                RowOrder::Left => "left",
                RowOrder::Right => "right",
                RowOrder::Key => "key",
            };
            let mut x = format!(
                "  <table-match version=\"1\" header=\"{}\" columns=\"{}\" order=\"{}\" ignore-order=\"{}\" abs-tolerance=\"{}\" rel-tolerance=\"{}\">\n",
                opts.header, columns, order, opts.ignore_order,
                opts.abs_tolerance,
                opts.rel_tolerance,
            );
            for key in &opts.keys {
                let _ = match key {
                    KeyColumn::Name(n) => writeln!(x, "    <key name=\"{}\"/>", esc(n)),
                    KeyColumn::Index(i) => writeln!(x, "    <key column=\"{}\"/>", i + 1),
                };
            }
            for [left, right] in &opts.aliases {
                let _ = writeln!(
                    x,
                    "    <alias left=\"{}\" right=\"{}\"/>",
                    esc(left),
                    esc(right)
                );
            }
            for rule in &opts.rules {
                // As in a profile, so that nothing of the rule is left out.
                let json = serde_json::to_string(rule).unwrap_or_default();
                let _ = writeln!(
                    x,
                    "    <rule column=\"{}\">{}</rule>",
                    esc(&rule.column),
                    esc(&json)
                );
            }
            let (c, warnings) = found;
            let _ = writeln!(
                x,
                "    <counts identical=\"{}\" added=\"{}\" removed=\"{}\" modified=\"{}\" moved=\"{}\" ambiguous=\"{}\"/>",
                c.identical, c.added, c.removed, c.modified, c.moved, c.ambiguous
            );
            for w in warnings {
                let _ = match w {
                    Warning::DuplicateHeader { side, column } => writeln!(
                        x,
                        "    <warning kind=\"duplicate_header\" side=\"{side}\" column=\"{}\"/>",
                        esc(column)
                    ),
                    Warning::UnknownColumn { side, column } => writeln!(
                        x,
                        "    <warning kind=\"unknown_column\" side=\"{side}\" column=\"{}\"/>",
                        esc(column)
                    ),
                    Warning::UnpairedColumns { side, columns } => writeln!(
                        x,
                        "    <warning kind=\"unpaired_columns\" side=\"{side}\">{}</warning>",
                        columns
                            .iter()
                            .map(|c| format!("<column>{}</column>", esc(c)))
                            .collect::<String>()
                    ),
                    Warning::DuplicateKeys { side, records } => writeln!(
                        x,
                        "    <warning kind=\"duplicate_keys\" side=\"{side}\" records=\"{records}\"/>"
                    ),
                    Warning::EmptyKeys { side, records } => writeln!(
                        x,
                        "    <warning kind=\"empty_keys\" side=\"{side}\" records=\"{records}\"/>"
                    ),
                };
            }
            x.push_str("  </table-match>\n");
            let at = content.rfind("</comparison>").unwrap_or(content.len());
            content.insert_str(at, &x);
        }
        ReportFormat::Html | ReportFormat::Slideshow => {
            let mut h = String::from("<section class=\"table-match\">");
            let mut lines = lines.iter();
            if let Some(title) = lines.next() {
                let _ = write!(h, "<h3>{}</h3>", super::report::esc(title));
            }
            h.push_str("<ul>");
            for line in lines {
                let _ = write!(h, "<li>{}</li>", super::report::esc(line));
            }
            h.push_str("</ul></section>\n");
            let at = content
                .rfind("<p class=\"foot\">")
                .or_else(|| content.rfind("<section class=\"end\">"))
                .or_else(|| content.rfind("</main>"))
                .or_else(|| content.rfind("</body>"))
                .unwrap_or(content.len());
            content.insert_str(at, &h);
        }
        ReportFormat::Csv | ReportFormat::Text => {}
    }
    content
}

/// Puts `rows`, which are in left order, in the order `order` asks for.
pub(super) fn reorder<'k>(
    rows: &mut Vec<MatchedRow>,
    order: RowOrder,
    key_of: impl Fn(&MatchedRow) -> Option<&'k str>,
) {
    match order {
        RowOrder::Left => {}
        RowOrder::Right => {
            // A row without a right record goes after the row of the left record before it,
            // or first.
            let mut anchor = 0;
            let mut keyed: Vec<((usize, usize, usize), MatchedRow)> = std::mem::take(rows)
                .into_iter()
                .enumerate()
                .map(|(i, r)| {
                    let at = match (r.header, r.records[1]) {
                        (true, _) => (0, 0, 0),
                        (false, Some(right)) => {
                            if r.records[0].is_some() {
                                anchor = right + 1;
                            }
                            (right + 1, 0, i)
                        }
                        (false, None) => (anchor, 1, i),
                    };
                    (at, r)
                })
                .collect();
            keyed.sort_by_key(|(at, _)| *at);
            rows.extend(keyed.into_iter().map(|(_, r)| r));
        }
        RowOrder::Key => {
            let start = usize::from(rows.first().is_some_and(|r| r.header));
            // A stable sort keeps rows with the same key, and those without one, in left order.
            rows[start..].sort_by(|a, b| key_order(key_of(a), key_of(b)));
        }
    }
}

/// The order of two keys of [`Keys`]; a record without one comes last.
pub(super) fn key_order(a: Option<&str>, b: Option<&str>) -> std::cmp::Ordering {
    match (a, b) {
        (Some(x), Some(y)) => compare_keys(&key_parts(x), &key_parts(y)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

/// Key values part by part: numbers by value before text, text by its characters.
fn compare_keys(a: &[&str], b: &[&str]) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let number = |s: &str| s.trim().parse::<f64>().ok().filter(|x| x.is_finite());
    for (x, y) in a.iter().zip(b) {
        let o = match (number(x), number(y)) {
            (Some(p), Some(q)) => p.total_cmp(&q),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => x.cmp(y),
        };
        if o.is_ne() {
            return o;
        }
    }
    a.len().cmp(&b.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(s: &str) -> Table {
        Table::parse(s.into(), ',').unwrap()
    }

    fn exact() -> (impl Fn(&str) -> String, impl Fn(&str, &str) -> bool) {
        (|s: &str| s.to_string(), |a: &str, b: &str| a == b)
    }

    fn run(a: &str, b: &str, opts: &TableMatch) -> Result<TableDiff, Problem> {
        let (key, eq) = exact();
        compare(&table(a), &table(b), opts, &Compare { key: &key, eq: &eq })
    }

    fn matched(a: &Table, b: &Table, opts: &TableMatch) -> Result<TableDiff, Problem> {
        let (key, eq) = exact();
        compare(a, b, opts, &Compare { key: &key, eq: &eq })
    }

    fn by(keys: &[&str]) -> TableMatch {
        TableMatch {
            header: true,
            keys: keys
                .iter()
                .map(|k| KeyColumn::Name(k.to_string()))
                .collect(),
            ..Default::default()
        }
    }

    fn states(d: &TableDiff) -> Vec<(Option<usize>, Option<usize>, RowState, bool)> {
        d.rows
            .iter()
            .map(|r| (r.records[0], r.records[1], r.state, r.moved))
            .collect()
    }

    #[test]
    fn the_sample_project_matches_its_orders_by_key() {
        let file = std::path::Path::new("samples/tables/orders.oxmproj");
        let project = super::super::project::Project::load(file).unwrap();
        let opts = project.table.clone().unwrap();
        assert_eq!(opts.order, RowOrder::Key);
        let [a, b] = [0, 1]
            .map(|i| table(&std::fs::read_to_string(&project.resolved_paths(file)[i]).unwrap()));
        let (key, eq) = exact();
        let d = compare(&a, &b, &opts, &Compare { key: &key, eq: &eq }).unwrap();
        let c = d.counts;
        assert_eq!(
            (c.identical, c.modified, c.added, c.removed, c.ambiguous),
            (3, 1, 1, 1, 2),
            "{c:?}"
        );
        assert!(matches!(
            d.warnings[..],
            [Warning::DuplicateKeys { side: 1, .. }]
        ));
    }

    #[test]
    fn reordered_unique_keys_have_no_cell_changes() {
        let d = run(
            "id,name\n1,a\n2,b\n3,c\n",
            "id,name\n3,c\n1,a\n2,b\n",
            &by(&["id"]),
        )
        .unwrap();
        assert_eq!(d.counts.modified, 0);
        assert_eq!(
            d.counts.moved, 1,
            "only the record off the longest run moved"
        );
        assert_eq!(
            states(&d),
            [
                (Some(0), Some(0), RowState::Identical, false),
                (Some(1), Some(2), RowState::Identical, false),
                (Some(2), Some(3), RowState::Identical, false),
                (Some(3), Some(1), RowState::Identical, true),
            ]
        );
        assert_eq!(d.differences(), 1);
        let ignored = run(
            "id,name\n1,a\n2,b\n3,c\n",
            "id,name\n3,c\n1,a\n2,b\n",
            &TableMatch {
                ignore_order: true,
                ..by(&["id"])
            },
        )
        .unwrap();
        assert_eq!(ignored.differences(), 0);
        assert_eq!(ignored.counts.moved, 1, "a move is still counted");
    }

    /// Records without a key follow those that have one: only what is out of its place among them
    /// counts as moved.
    #[test]
    fn records_without_a_key_move_no_record_with_one() {
        let moves = |a: &str, b: &str| {
            let (a, b) = (format!("id,v\n{a}"), format!("id,v\n{b}"));
            let d = run(&a, &b, &by(&["id"])).unwrap();
            assert_eq!(d.counts.ambiguous, 0, "{a}{b}");
            let moved = d.rows.iter().filter(|row| row.moved);
            let keyed: Vec<usize> = moved.filter_map(|row| row.records[0]).collect();
            assert_eq!(d.counts.moved, keyed.len());
            keyed
        };
        assert!(moves("A,1\n,\nB,2\n,\n", "A,1\n,\nB,2\n,\n").is_empty());
        // Two records with an empty one after each change places: one of them moved, and one
        // empty one with it.
        assert_eq!(moves("A,1\n,\nB,2\n,\n", "B,2\n,\nA,1\n,\n").len(), 2);
        // Many empty ones do not outweigh those with a key.
        assert_eq!(
            moves("A,1\n,\n,\n,\nB,2\n", ",\n,\n,\nA,1\nB,2\n"),
            [2, 3, 4]
        );
        assert_eq!(moves("A,1\nB,2\n,\n", "A,1\n,\nB,2\n"), [3]);
    }

    #[test]
    fn one_changed_cell_among_moved_records_is_reported_once() {
        let d = run(
            "id,name,qty\n1,a,5\n2,b,6\n3,c,7\n",
            "id,name,qty\n2,b,6\n3,c,8\n1,a,5\n",
            &by(&["id"]),
        )
        .unwrap();
        assert_eq!(d.counts.modified, 1);
        let row = d
            .rows
            .iter()
            .find(|r| r.state == RowState::Modified)
            .unwrap();
        assert_eq!(row.records, [Some(3), Some(2)]);
        assert_eq!(row.changed, [vec![2], vec![2]]);
    }

    #[test]
    fn added_removed_and_moved_and_modified_records() {
        let d = run(
            "id,v\n1,a\n2,b\n3,c\n",
            "id,v\n4,d\n3,x\n1,a\n",
            &by(&["id"]),
        )
        .unwrap();
        assert_eq!(
            d.counts,
            Counts {
                identical: 1,
                added: 1,
                removed: 1,
                modified: 1,
                moved: 1,
                ambiguous: 0
            }
        );
        // Added "4" goes first: no right record comes before it.
        assert_eq!(d.rows[1].records, [None, Some(1)]);
        assert_eq!(d.rows[1].state, RowState::Added);
        let removed = d
            .rows
            .iter()
            .find(|r| r.state == RowState::Removed)
            .unwrap();
        assert_eq!(removed.records, [Some(2), None]);
    }

    #[test]
    fn composite_keys_do_not_collide_and_take_unicode_and_spaces() {
        let d = run(
            "a,b,v\n\"x|y\",z,1\nx,\"y|z\",2\n名, 前 ,3\n",
            "a,b,v\nx,\"y|z\",2\n\"x|y\",z,1\n名, 前 ,3\n",
            &by(&["a", "b"]),
        )
        .unwrap();
        assert_eq!(d.counts.modified, 0);
        assert_eq!(d.counts.ambiguous, 0);
        assert_eq!(d.counts.identical, 3);
        // An empty part of a composite key is allowed while another part is set.
        let d = run("a,b\n1,\n,2\n", "a,b\n,2\n1,\n", &by(&["a", "b"])).unwrap();
        assert_eq!(d.counts.identical, 2);
    }

    #[test]
    fn duplicate_and_empty_keys_are_ambiguous_and_never_matched_by_guess() {
        let d = run(
            "id,v\n1,a\n1,b\n,c\n2,d\n",
            "id,v\n1,b\n1,a\n,c\n2,d\n",
            &by(&["id"]),
        )
        .unwrap();
        // The one without a key is the same on both sides, so nothing about it is a guess.
        assert_eq!(d.counts.ambiguous, 2);
        assert_eq!(d.counts.identical, 2);
        assert!(
            d.rows
                .iter()
                .filter(|r| r.state == RowState::Ambiguous)
                .count()
                == 2
        );
        assert!(d.warnings.contains(&Warning::DuplicateKeys {
            side: 0,
            records: 2
        }));
        assert_eq!(d.warnings.len(), 2, "{:?}", d.warnings);
        let d = run("id,v\n,c\n", "id,v\n,d\n", &by(&["id"])).unwrap();
        assert_eq!(d.counts.ambiguous, 1);
        assert!(d.warnings.contains(&Warning::EmptyKeys {
            side: 1,
            records: 1
        }));
        // A table is the same as its copy, whatever its keys, and with another order it is not.
        let table = "id,v\n1,a\n\n1,b\n,\n,c\n2,d\n\n";
        let d = run(table, table, &by(&["id"])).unwrap();
        assert!(d.rows.iter().all(|r| !r.differs(false)), "{:?}", d.rows);
        assert_eq!((d.counts.ambiguous, d.warnings.len()), (0, 0));
        let d = run("id,v\n1,a\n,\n2,b\n", "id,v\n1,a\n2,b\n,\n", &by(&["id"])).unwrap();
        assert_eq!((d.counts.ambiguous, d.counts.moved), (0, 1));
        // One empty record more is still a difference.
        let d = run("id,v\n1,a\n,\n", "id,v\n1,a\n,\n,\n", &by(&["id"])).unwrap();
        assert_eq!(d.counts.ambiguous, 2);
        // A key unique on one side but repeated on the other is not matched either.
        let d = run("id,v\n1,a\n", "id,v\n1,a\n1,b\n", &by(&["id"])).unwrap();
        assert_eq!(d.counts.ambiguous, 2);
        assert_eq!(d.counts.identical, 0);
        // A record too short for its key column is ambiguous.
        let d = run("id,v\n1,a\nx\n", "v,id\na,1\n", &by(&["v"])).unwrap();
        assert!(d.rows.iter().any(|r| r.state == RowState::Ambiguous));
    }

    #[test]
    fn columns_pair_by_name_or_position_with_warnings() {
        let opts = TableMatch {
            columns: ColumnPolicy::Name,
            ..by(&["id"])
        };
        let d = run("id,a,b\n1,x,y\n", "b,id,c,a\n y,1,z,x\n", &opts).unwrap();
        assert_eq!(d.counts.identical, 0, "the leading space in b differs");
        let row = &d.rows[1];
        assert_eq!(row.changed, [vec![2], vec![0]]);
        assert_eq!(d.paired_column(0, 1, 1), Some(3));
        assert!(d.warnings.contains(&Warning::UnpairedColumns {
            side: 1,
            columns: vec!["c".into()]
        }));
        let d = run("id,a,a\n1,x,y\n", "id,a,a\n1,x,y\n", &opts).unwrap();
        assert!(d.warnings.contains(&Warning::DuplicateHeader {
            side: 0,
            column: "a".into()
        }));
        assert_eq!(d.counts.identical, 1);

        assert_eq!(
            run("id,v\n", "key,v\n", &by(&["id"])),
            Err(Problem::MissingKey {
                side: 1,
                column: "id".into()
            })
        );
        assert_eq!(
            run("id,id\n", "id\n", &by(&["id"])),
            Err(Problem::DuplicateKeyColumn {
                side: 0,
                column: "id".into()
            })
        );
        let no_header = TableMatch {
            keys: vec![KeyColumn::Index(1)],
            ..Default::default()
        };
        let d = run("a,1\nb,2\n", "b,2\na,1\n", &no_header).unwrap();
        assert_eq!(d.counts.identical, 2);
        assert!(d.rows.iter().all(|r| !r.header));
        assert_eq!(
            run(
                "a\n",
                "a\n",
                &TableMatch {
                    header: false,
                    ..by(&["a"])
                }
            ),
            Err(Problem::NoHeader)
        );
    }

    #[test]
    fn numeric_tolerances_are_opt_in_and_only_for_plain_numbers() {
        let a = "id,v\n1,10.0\n2,100\n3,NaN\n4,abc\n5,-0\n6,1e3\n";
        let b = "id,v\n1,10.05\n2,101\n3,NaN \n4,abd\n5,0\n6,1000.4\n";
        let d = run(a, b, &by(&["id"])).unwrap();
        assert_eq!(d.counts.modified, 6);
        let abs = TableMatch {
            abs_tolerance: 0.1,
            ..by(&["id"])
        };
        let d = run(a, b, &abs).unwrap();
        // 10.0/10.05 and -0/0 are within 0.1; 1e3/1000.4 and 100/101 are not.
        assert_eq!(d.counts.modified, 4);
        let rel = TableMatch {
            rel_tolerance: 0.01,
            ..by(&["id"])
        };
        let d = run(a, b, &rel).unwrap();
        // 1%: 10.0/10.05, 100/101, -0/0 and 1e3/1000.4; NaN and text stay different.
        assert_eq!(d.counts.modified, 2);
    }

    #[test]
    fn multiline_quoted_cells_and_line_endings_and_trailing_delimiters() {
        let d = run(
            "id,note,\r\n1,\"a\r\nb\",\r\n2,\"x,y\",\r\n",
            "id,note,\n2,\"x,y\",\n1,\"a\r\nb\",\n",
            &by(&["id"]),
        )
        .unwrap();
        assert_eq!(d.counts.modified, 0);
        assert_eq!(d.counts.moved, 1);
    }

    #[test]
    fn results_do_not_depend_on_hashing_and_scale_linearly() {
        let n = 10_000;
        let mut a = String::from("id,v\n");
        let mut b = String::from("id,v\n");
        for i in 0..n {
            a.push_str(&format!("{i},{}\n", i * 7));
        }
        for i in (0..n).rev() {
            b.push_str(&format!("{i},{}\n", i * 7));
        }
        let first = run(&a, &b, &by(&["id"])).unwrap();
        let again = run(&a, &b, &by(&["id"])).unwrap();
        assert_eq!(first, again);
        assert_eq!(first.counts.modified, 0);
        assert_eq!(first.counts.identical, n);
        assert_eq!(first.counts.moved, n - 1);
    }

    #[test]
    fn an_empty_side_shows_the_other_header_and_records() {
        let d = run("", "id,v\n1,a\n", &by(&["id"])).unwrap();
        assert_eq!(
            states(&d),
            [
                (None, Some(0), RowState::Added, false),
                (None, Some(1), RowState::Added, false),
            ]
        );
        assert!(d.rows[0].header);
        let d = run("id,v\n1,a\n", "", &by(&["id"])).unwrap();
        assert_eq!(
            states(&d),
            [
                (Some(0), None, RowState::Removed, false),
                (Some(1), None, RowState::Removed, false),
            ]
        );
        assert!(run("", "", &by(&["id"])).unwrap().rows.is_empty());
    }

    #[test]
    fn columns_only_one_side_has_by_position_are_reported() {
        let d = run("id,v\n1,a\n", "id,v,w\n1,a,zzz\n", &by(&["id"])).unwrap();
        assert!(d.warnings.contains(&Warning::UnpairedColumns {
            side: 1,
            columns: vec!["w".into()]
        }));
    }

    #[test]
    fn columns_have_rules_and_other_names_on_the_right() {
        let left = table("id,temp,len,by,note\n1,20.0,1500,ann,x\n2,21.0,900,bob,y\n");
        let right = table("note,LEN,ID,temperature,by\nx,1.5,1,20.4,cat\ny,0.8,2,21.6,bob\n");
        let opts = TableMatch {
            columns: ColumnPolicy::Name,
            aliases: [("id", "ID"), ("temp", "temperature"), ("len", "LEN")]
                .map(|(a, b)| [a.to_owned(), b.to_owned()])
                .to_vec(),
            rules: serde_json::from_str(
                r##"[{"column":"temp","absolute":0.5},{"column":"#3","as":"number","scale":[1,1000]},
                     {"column":"by","as":"ignore"},{"column":"gone","as":"text"}]"##,
            )
            .unwrap(),
            ..by(&["id"])
        };
        let d = matched(&left, &right, &opts).unwrap();
        assert_eq!(
            d.columns[..3],
            [[Some(0), Some(2)], [Some(1), Some(3)], [Some(2), Some(1)]]
        );
        // Names that an alias gives are no change of the header.
        assert_eq!(d.rows[0].state, RowState::Identical);
        assert_eq!(d.rows[1].state, RowState::Identical);
        assert_eq!(d.rows[2].changed, [vec![1, 2], vec![3, 1]]);
        assert_eq!(
            d.warnings,
            [Warning::UnknownColumn {
                side: 0,
                column: "gone".into()
            }]
        );
        let judged = |pair| {
            d.judge([&left, &right], [Some(2), Some(2)], pair, &|a, b| a == b)
                .unwrap()
        };
        assert_eq!(judged(1).delta.unwrap().to_string(), "0.6");
        assert_eq!(judged(2).delta.unwrap().to_string(), "-100");

        let missing = TableMatch {
            aliases: vec![["id".into(), "key".into()]],
            ..opts.clone()
        };
        assert_eq!(
            matched(&left, &right, &missing),
            Err(Problem::MissingKey {
                side: 1,
                column: "key".into()
            })
        );
        let bad = TableMatch {
            rules: serde_json::from_str(r#"[{"column":"temp","absolute":-1}]"#).unwrap(),
            ..opts
        };
        let Err(Problem::BadRule(why)) = matched(&left, &right, &bad) else {
            panic!()
        };
        assert!(why.contains("temp") && why.contains("negative"), "{why}");
    }

    /// A column keeps the name that an alias gives it, though another one on the left has that
    /// name already, before it or after it.
    #[test]
    fn an_alias_goes_before_a_column_of_the_same_name() {
        let right = table("id,temp\n1,20\n2,30\n");
        let opts = TableMatch {
            columns: ColumnPolicy::Name,
            aliases: vec![["t_old".into(), "temp".into()]],
            ..by(&["id"])
        };
        for (left, alias, other) in [
            ("id,temp,t_old\n1,5,20\n2,6,30\n", 2, 1),
            ("id,t_old,temp\n1,20,5\n2,30,6\n", 1, 2),
        ] {
            let d = matched(&table(left), &right, &opts).unwrap();
            assert!(
                d.columns.contains(&[Some(alias), Some(1)]),
                "{:?}",
                d.columns
            );
            assert!(d.columns.contains(&[Some(other), None]), "{:?}", d.columns);
            assert_eq!((d.counts.identical, d.counts.modified), (2, 0));
            assert_eq!(
                d.warnings,
                [Warning::UnpairedColumns {
                    side: 0,
                    columns: vec!["temp".into()]
                }]
            );
        }
    }

    #[test]
    fn without_a_key_records_match_by_their_place() {
        let left = table("id,v\n1,a\n1,b\n");
        let right = table("id,v\n1,a\n2,b\n3,c\n");
        let opts = TableMatch {
            header: true,
            ..TableMatch::default()
        };
        let d = matched(&left, &right, &opts).unwrap();
        let c = d.counts;
        assert_eq!(
            (c.identical, c.modified, c.added, c.ambiguous),
            (1, 1, 1, 0)
        );
    }

    #[test]
    fn settings_round_trip_and_default_is_by_position() {
        let opts = TableMatch {
            header: true,
            keys: vec![KeyColumn::Name("id".into()), KeyColumn::Index(2)],
            columns: ColumnPolicy::Name,
            ignore_order: true,
            abs_tolerance: 0.5,
            rel_tolerance: 0.0,
            order: RowOrder::Key,
            aliases: vec![["a".into(), "b".into()]],
            rules: serde_json::from_str(r#"[{"column":"a","relative":0.01}]"#).unwrap(),
        };
        let json = serde_json::to_string(&opts).unwrap();
        assert_eq!(serde_json::from_str::<TableMatch>(&json).unwrap(), opts);
        let old = serde_json::from_str::<TableMatch>("{}").unwrap();
        assert!(!old.by_key());
        assert_eq!(old.order, RowOrder::Left);
    }

    #[test]
    fn rows_show_in_left_right_or_key_order() {
        // 10 and 2 swapped, 7 only on the left, 5 only on the right, two records without a key.
        let (a, b) = ("id,v\n10,a\n2,b\n7,c\n,x\n", "id,v\n2,b\n5,e\n10,a\n,y\n");
        let ids = |order: RowOrder| {
            let d = run(
                a,
                b,
                &TableMatch {
                    order,
                    ..by(&["id"])
                },
            )
            .unwrap();
            assert!(d.rows[0].header);
            d.rows[1..]
                .iter()
                .map(|r| (r.records[0], r.records[1]))
                .collect::<Vec<_>>()
        };
        let left = ids(RowOrder::Left);
        assert_eq!(
            left,
            [
                (Some(1), Some(3)),
                (Some(2), Some(1)),
                (None, Some(2)),
                (Some(3), None),
                (Some(4), Some(4)),
            ]
        );
        // 7 follows 2, the left record before it, as 5 follows 2 in left order.
        assert_eq!(
            ids(RowOrder::Right),
            [
                (Some(2), Some(1)),
                (Some(3), None),
                (None, Some(2)),
                (Some(1), Some(3)),
                (Some(4), Some(4)),
            ]
        );
        // 2 < 5 < 7 < 10 by value, not as text; the records without a key last.
        assert_eq!(
            ids(RowOrder::Key),
            [
                (Some(2), Some(1)),
                (None, Some(2)),
                (Some(3), None),
                (Some(1), Some(3)),
                (Some(4), Some(4)),
            ]
        );
        // The same rows and counts whatever the order.
        let counts = |order| {
            run(
                a,
                b,
                &TableMatch {
                    order,
                    ..by(&["id"])
                },
            )
            .unwrap()
            .counts
        };
        assert_eq!(counts(RowOrder::Key), counts(RowOrder::Left));
        assert_eq!(counts(RowOrder::Right), counts(RowOrder::Left));
    }

    #[test]
    fn key_order_puts_numbers_before_text_so_any_keys_sort() {
        let keys = ["10", "9", "1a", "b", "-1", "1e1", "a"].map(|k| [k]);
        let mut sorted = keys.to_vec();
        sorted.sort_by(|x, y| compare_keys(x, y));
        let flat: Vec<&str> = sorted.iter().map(|k| k[0]).collect();
        assert_eq!(flat, ["-1", "9", "10", "1e1", "1a", "a", "b"]);
    }

    #[test]
    fn keys_kept_in_one_text_are_told_apart_by_their_parts() {
        let mut keys = Keys::default();
        let rows: [&[&str]; 6] = [
            &["ab", "c"],
            &["a", "bc"],
            &[" ", ""],
            &["1:a", "世界"],
            &[],
            &["", "z"],
        ];
        for row in rows {
            keys.push(row.iter().map(|c| c.to_string()));
        }
        let read: Vec<_> = keys.iter().map(|k| k.map(key_parts)).collect();
        assert_eq!(
            read,
            [
                Some(vec!["ab", "c"]),
                Some(vec!["a", "bc"]),
                None,
                Some(vec!["1:a", "世界"]),
                None,
                Some(vec!["", "z"]),
            ]
        );
        assert_ne!(keys.get(0), keys.get(1));
        assert_eq!(keys.get(7), None);
    }

    #[test]
    fn matching_stops_when_asked_and_reports_progress() {
        let rows: String = (0..20_000).map(|i| format!("{i},v\n")).collect();
        let t = table(&format!("id,v\n{rows}"));
        let (key, eq) = exact();
        let cmp = Compare { key: &key, eq: &eq };
        let seen = std::cell::Cell::new(0);
        let stop = |done: usize| {
            seen.set(done);
            done >= 3 * STEP
        };
        let result = compare_with_stop(&t, &t, &by(&["id"]), &cmp, &stop);
        assert_eq!(result, Err(Problem::Cancelled));
        assert_eq!(seen.get(), 3 * STEP);
        let all = std::cell::Cell::new(0);
        let watch = |done: usize| {
            all.set(done);
            false
        };
        let d = compare_with_stop(&t, &t, &by(&["id"]), &cmp, &watch).unwrap();
        assert_eq!(d.counts.identical, 20_000);
        assert!(all.get() >= 40_000, "{}", all.get());
    }

    #[test]
    fn a_slideshow_shows_the_match_before_its_end_slide() {
        let show = "<main><section class=\"title\">t</section><section>d</section><section class=\"end\">e</section></main>";
        let out = annotate_report(
            show.into(),
            crate::core::report::ReportFormat::Slideshow,
            &by(&["id"]),
            (&Counts::default(), &[]),
            &["Matched by key".into()],
        );
        let at = |s: &str| out.find(s).unwrap();
        assert!(at("table-match") > at("<section>d") && at("table-match") < at("class=\"end\""));
    }
}
