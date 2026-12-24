//! The comparison of two tables or workbooks without the window: records matched as a profile
//! says, each changed cell with the decision on it, how far the numbers of each column are apart,
//! and for workbooks the formulas, number formats and merged ranges apart from the values.
use super::extract::cell_at;
use super::extract::workbook::{self, address, Workbook};
use super::table::{self, Table};
use super::table_match::{self, CellText, Counts, KeyColumn, RowState, TableDiff, TableMatch};
use super::table_rules::{Compiled, Verdict};
use super::table_stats::{self, ColumnStats, Excluded};
use super::{analysis, diff, table_join};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The largest text table read.
const MAX_TEXT: u64 = 1 << 30;
/// Changed records and cells listed for a sheet; more are counted.
pub(super) const MAX_LISTED: usize = 10_000;
/// Text tables that are larger than this together are matched by key a part at a time.
const IN_PARTS: u64 = 64 << 20;

/// Which parts of a workbook are compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Parts {
    pub values: bool,
    /// Formulas as they are written, whatever result is stored with them.
    pub formulas: bool,
    pub merges: bool,
    pub formats: bool,
}

impl Default for Parts {
    fn default() -> Self {
        Parts {
            values: true,
            formulas: true,
            merges: true,
            formats: false,
        }
    }
}

/// How the tables of a file are compared, kept in a file of its own.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableProfile {
    pub version: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// A plain table, and every sheet that is not named below.
    #[serde(default)]
    pub table: TableMatch,
    /// Sheets by their name on the left side.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sheets: BTreeMap<String, TableMatch>,
    /// Sheets with another name on the right side: the left name, then the right one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sheet_aliases: Vec<[String; 2]>,
    #[serde(default)]
    pub workbook: Parts,
}

/// The settings that `table` and each of `sheets` have.
const SETTINGS: [&str; 9] = [
    "header",
    "keys",
    "columns",
    "ignore_order",
    "abs_tolerance",
    "rel_tolerance",
    "order",
    "aliases",
    "rules",
];

impl TableProfile {
    pub const VERSION: u32 = 1;

    pub fn new(table: TableMatch) -> TableProfile {
        TableProfile {
            version: Self::VERSION,
            table,
            ..TableProfile::default()
        }
    }

    pub fn load(path: &Path) -> Result<TableProfile> {
        let read = || Self::parse(std::str::from_utf8(&analysis::read(path)?)?);
        read().with_context(|| format!("Table profile {}", path.display()))
    }

    pub fn parse(text: &str) -> Result<TableProfile> {
        let value: serde_json::Value = serde_json::from_str(text)?;
        let version = value.get("version").and_then(serde_json::Value::as_u64);
        ensure!(
            version == Some(u64::from(Self::VERSION)),
            "\"version\" has to be {}",
            Self::VERSION
        );
        // The settings of a project from a later version may have more, and are read as far as
        // they are known; here a misspelled one would change what is reported without a word.
        let tables = value.get("table").into_iter().chain(
            value
                .get("sheets")
                .and_then(serde_json::Value::as_object)
                .into_iter()
                .flat_map(serde_json::Map::values),
        );
        for name in tables.filter_map(|t| t.as_object()).flat_map(|t| t.keys()) {
            ensure!(
                SETTINGS.contains(&name.as_str()),
                "unknown setting {name:?}"
            );
        }
        let profile: TableProfile = serde_json::from_value(value)?;
        for table in profile.sheets.values().chain([&profile.table]) {
            for tolerance in [table.abs_tolerance, table.rel_tolerance] {
                ensure!(tolerance >= 0.0, "a tolerance is negative");
            }
            for rule in &table.rules {
                rule.compile()?;
            }
        }
        Ok(profile)
    }

    pub fn for_sheet(&self, name: &str) -> &TableMatch {
        self.sheets.get(name).unwrap_or(&self.table)
    }

    fn right_sheet<'a>(&'a self, name: &'a str) -> &'a str {
        let alias = self.sheet_aliases.iter().find(|[left, _]| left == name);
        alias.map_or(name, |[_, right]| right)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Identical,
    Different,
    /// Nothing differs in what was compared, but not all could be.
    Incomplete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Presence {
    Both,
    Added,
    Removed,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub version: u32,
    pub outcome: Outcome,
    pub files: [String; 2],
    pub profile: TableProfile,
    pub sheets: Vec<SheetReport>,
    /// What the comparison does not say.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct SheetReport {
    /// Empty for a plain table.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right_name: Option<String>,
    pub presence: Presence,
    /// Why the records could not be matched as asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub values: Option<Values>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formulas: Option<Formulas>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formats: Option<Formats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merges: Option<Merges>,
}

#[derive(Debug, Serialize)]
pub struct Values {
    pub identical: usize,
    pub modified: usize,
    pub added: usize,
    pub removed: usize,
    pub moved: usize,
    pub ambiguous: usize,
    /// The header rows have other names.
    pub header_changed: bool,
    /// The columns of each side that hold a value and have none to be compared with on the
    /// other, unless a rule leaves them out.
    #[serde(skip_serializing_if = "none_unpaired")]
    pub unpaired_columns: [Vec<String>; 2],
    pub columns: Vec<Column>,
    /// Records that no column statistics count.
    pub excluded: Excluded,
    pub records: Vec<Record>,
    #[serde(skip_serializing_if = "is_zero")]
    pub omitted_records: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

fn none_unpaired(columns: &[Vec<String>; 2]) -> bool {
    columns.iter().all(Vec::is_empty)
}

#[derive(Debug, Serialize)]
pub struct Column {
    pub name: String,
    /// The columns of the two sides, from 1.
    pub columns: [usize; 2],
    #[serde(skip_serializing_if = "String::is_empty")]
    pub unit: String,
    #[serde(flatten)]
    pub stats: ColumnStats,
    /// The records with the largest difference, from 1 with the header.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub largest_records: Option<[usize; 2]>,
}

/// A record that differs.
#[derive(Debug, Serialize)]
pub struct Record {
    pub state: &'static str,
    /// Where it is on each side, from 1 with the header.
    pub records: [Option<usize>; 2],
    /// The lines of the files it starts at, for a table in a text file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lines: Option<[Option<usize>; 2]>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub key: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub moved: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cells: Vec<Cell>,
}

#[derive(Debug, Serialize)]
pub struct Cell {
    pub column: String,
    pub left: Option<String>,
    pub right: Option<String>,
    pub verdict: Verdict,
    /// The right number less the left one, in the unit of the column.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delta: Option<String>,
    /// Of the larger of the two without their signs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub percent: Option<f64>,
}

#[derive(Debug, Default, Serialize)]
pub struct Formulas {
    /// Formulas of the left and the right side.
    pub count: [usize; 2],
    /// The same formula on both sides.
    pub same: usize,
    pub changed: Vec<FormulaChange>,
    #[serde(skip_serializing_if = "is_zero")]
    pub omitted: usize,
    /// Formulas of each side without a stored result, so that their value is not known.
    pub without_result: [usize; 2],
}

#[derive(Debug, Serialize)]
pub struct FormulaChange {
    pub kind: FormulaKind,
    /// Such as `C7`.
    pub cells: [Option<String>; 2],
    /// The same by row and column from 0.
    #[serde(skip)]
    pub at: [Option<(usize, usize)>; 2],
    pub left: Option<String>,
    pub right: Option<String>,
    pub values: [Option<String>; 2],
    /// Why the stored results may not be those of the formulas.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub uncertain: Vec<Uncertain>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Uncertain {
    /// The file has a formula without its result.
    NoResult,
    /// The formula gives something else each time, such as the time.
    Volatile,
    /// The formula reads another file.
    External,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FormulaKind {
    /// Another formula with the same stored result.
    FormulaOnly,
    /// Another formula with another result.
    FormulaAndValue,
    /// The same formula with another stored result.
    ValueOnly,
    Added,
    Removed,
}

#[derive(Debug, Default, Serialize)]
pub struct Formats {
    pub changed: Vec<FormatChange>,
    #[serde(skip_serializing_if = "is_zero")]
    pub omitted: usize,
}

#[derive(Debug, Serialize)]
pub struct FormatChange {
    pub cells: [String; 2],
    /// The left one by row and column from 0.
    #[serde(skip)]
    pub at: (usize, usize),
    /// Empty for the general format.
    pub left: String,
    pub right: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Merges {
    pub same: usize,
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

/// One table or sheet of a file.
struct Part {
    name: String,
    table: Table,
    /// Which sheet of the workbook.
    sheet: Option<usize>,
}

struct Side {
    parts: Vec<Part>,
    workbook: Option<Workbook>,
}

fn load(path: &Path) -> Result<Side> {
    use super::extract::Kind;
    if Kind::of(path) != Some(Kind::Spreadsheet) {
        let size = std::fs::metadata(path)?.len();
        ensure!(size <= MAX_TEXT, "larger than {} MiB", MAX_TEXT >> 20);
        let text = super::text::read_text(path)?;
        let delimiter = table::text_delimiter(path, &text)
            .context("not a table: no delimiter separates its columns")?;
        let table = Table::parse(text, delimiter).map_err(anyhow::Error::msg)?;
        return Ok(Side {
            parts: vec![Part {
                name: String::new(),
                table,
                sheet: None,
            }],
            workbook: None,
        });
    }
    let mut workbook = workbook::read(path, None)?;
    let mut parts = Vec::new();
    for (i, sheet) in workbook.sheets.iter_mut().enumerate() {
        let table =
            Table::parse(std::mem::take(&mut sheet.text), ',').map_err(anyhow::Error::msg)?;
        parts.push(Part {
            name: sheet.name.clone(),
            table: table.with_spreadsheet_merges(&sheet.merges),
            sheet: Some(i),
        });
    }
    Ok(Side {
        parts,
        workbook: Some(workbook),
    })
}

/// Whether `paths` are two text tables whose records are matched by key and take more than `size`
/// bytes together.
fn larger_than(size: u64, paths: [&Path; 2], profile: &TableProfile) -> bool {
    use super::extract::Kind;
    let text = |path: &&Path| {
        Kind::of(path) != Some(Kind::Spreadsheet) && table::delimiter_for(path).is_some()
    };
    let bytes = |path: &Path| std::fs::metadata(path).map_or(0, |m| m.len());
    profile.for_sheet("").by_key()
        && paths.iter().all(text)
        && bytes(paths[0]).saturating_add(bytes(paths[1])) > size
}

/// Compares two text tables by key without holding them.
fn compare_in_parts(
    paths: [&Path; 2],
    profile: &TableProfile,
    options: &diff::DiffOptions,
) -> Result<Report> {
    let mut sheet = alone("", Presence::Both);
    match table_join::compare(paths, profile.for_sheet(""), options)? {
        Ok((values, warnings)) => {
            sheet.values = Some(values);
            sheet.warnings = warnings.iter().map(ToString::to_string).collect();
        }
        // A part holds that many only when they have to be in the same one.
        Err(table_match::Problem::TooLarge) => {
            let most = table_match::MAX_RECORDS;
            sheet.problem = Some(format!("More than {most} records share a key or have none"));
        }
        Err(problem) => sheet.problem = Some(problem.to_string()),
    }
    let notes = sheets_without_effect(profile, |name| name.is_empty());
    Ok(report(paths, profile, vec![sheet], notes, false))
}

/// A note for each sheet that `profile` has settings for and the left file has not, as `there`
/// tells.
fn sheets_without_effect(profile: &TableProfile, there: impl Fn(&str) -> bool) -> Vec<String> {
    let names = profile.sheets.keys().filter(|name| !there(name));
    names
        .map(|name| format!("The left file has no sheet {name:?}, so its settings have no effect"))
        .collect()
}

/// Compares two tables, two workbooks, or a table with a workbook of one sheet.
pub fn compare(
    paths: [&Path; 2],
    profile: &TableProfile,
    options: &diff::DiffOptions,
) -> Result<Report> {
    if larger_than(IN_PARTS, paths, profile) {
        return compare_in_parts(paths, profile, options);
    }
    let load = |path: &Path| load(path).with_context(|| path.display().to_string());
    let sides = [load(paths[0])?, load(paths[1])?];
    super::cancel::check();
    let many = |side: &Side| {
        let mut parts = side.parts.iter();
        parts.any(|p| p.table.records.len() > table_match::MAX_RECORDS)
    };
    if sides.iter().any(many) && larger_than(0, paths, profile) {
        drop(sides);
        return compare_in_parts(paths, profile, options);
    }
    let mut notes = Vec::new();
    let mut incomplete = false;
    let in_text = sides.iter().all(|s| s.workbook.is_none());
    for (side, name) in sides.iter().zip(["left", "right"]) {
        let detailed = side.workbook.as_ref().is_some_and(|w| w.detailed);
        if !profile.workbook.values && !detailed && !in_text {
            incomplete = true;
            notes.push(format!(
                "The {name} file has only values to compare, which the profile leaves out"
            ));
        }
        let Some(workbook) = &side.workbook else {
            continue;
        };
        if workbook.cut {
            bail!("the {name} workbook holds more text than is read");
        }
        for sheet in &workbook.missing {
            incomplete = true;
            notes.push(format!(
                "The {name} workbook lists a sheet {sheet:?} that is not in the file"
            ));
        }
        let parts = profile.workbook;
        if !workbook.detailed && (parts.formulas || parts.merges || parts.formats) {
            notes.push(format!(
                "Only the values of the {name} file are read: formulas, merged ranges and number formats are not compared"
            ));
        }
        if workbook.manual {
            notes.push(format!(
                "The {name} workbook is calculated only when asked for, so its stored results may be out of date"
            ));
        }
        if workbook.calculate_on_load {
            notes.push(format!(
                "The {name} workbook asks to be calculated when it is opened, so its stored results may be out of date"
            ));
        }
    }
    // A table has no name to find it by, so one is compared with the only sheet of a workbook.
    let single =
        sides.iter().all(|s| s.parts.len() == 1) && sides.iter().any(|s| s.workbook.is_none());
    let mut used = BTreeSet::new();
    let mut sheets = Vec::new();
    for left in &sides[0].parts {
        let wanted = profile.right_sheet(&left.name);
        let right = match single {
            true => Some(0),
            false => sides[1].parts.iter().position(|p| p.name == wanted),
        };
        let Some(right) = right else {
            sheets.push(alone(&left.name, Presence::Removed));
            continue;
        };
        used.insert(right);
        sheets.push(compare_sheet(
            &sides,
            left,
            &sides[1].parts[right],
            profile,
            options,
        ));
    }
    for (i, right) in sides[1].parts.iter().enumerate() {
        if !used.contains(&i) {
            sheets.push(alone(&right.name, Presence::Added));
        }
    }
    notes.extend(sheets_without_effect(profile, |name| {
        sides[0].parts.iter().any(|p| p.name == name)
    }));
    Ok(report(paths, profile, sheets, notes, incomplete))
}

fn report(
    paths: [&Path; 2],
    profile: &TableProfile,
    sheets: Vec<SheetReport>,
    notes: Vec<String>,
    incomplete: bool,
) -> Report {
    let incomplete = incomplete || sheets.iter().any(|s| s.problem.is_some());
    let outcome = if incomplete {
        Outcome::Incomplete
    } else if sheets.iter().any(SheetReport::differs) {
        Outcome::Different
    } else {
        Outcome::Identical
    };
    Report {
        version: 1,
        outcome,
        files: paths.map(|p| p.display().to_string()),
        profile: profile.clone(),
        sheets,
        notes,
    }
}

fn alone(name: &str, presence: Presence) -> SheetReport {
    SheetReport {
        name: name.to_owned(),
        right_name: None,
        presence,
        problem: None,
        warnings: Vec::new(),
        values: None,
        formulas: None,
        formats: None,
        merges: None,
    }
}

impl FormulaChange {
    /// The side, and the row and column there, of a cell with the change.
    pub fn place(&self) -> Option<(usize, (usize, usize))> {
        (0..2).find_map(|side| Some((side, self.at[side]?)))
    }
}

impl SheetReport {
    /// The name of the sheet on a side.
    pub fn side_name(&self, side: usize) -> &str {
        match (side, &self.right_name) {
            (1, Some(name)) => name,
            _ => &self.name,
        }
    }

    pub fn differs(&self) -> bool {
        self.presence != Presence::Both
            || self.values.as_ref().is_some_and(|v| {
                v.header_changed
                    || !none_unpaired(&v.unpaired_columns)
                    || !v.records.is_empty()
                    || v.omitted_records > 0
            })
            || self
                .formulas
                .as_ref()
                .is_some_and(|f| !f.changed.is_empty())
            || self.formats.as_ref().is_some_and(|f| !f.changed.is_empty())
            || self
                .merges
                .as_ref()
                .is_some_and(|m| !m.added.is_empty() || !m.removed.is_empty())
    }
}

fn compare_sheet(
    sides: &[Side; 2],
    left: &Part,
    right: &Part,
    profile: &TableProfile,
    options: &diff::DiffOptions,
) -> SheetReport {
    let mut out = alone(&left.name, Presence::Both);
    out.right_name = (left.name != right.name).then(|| right.name.clone());
    let settings = profile.for_sheet(&left.name);
    let tables = [&left.table, &right.table];
    let cells = CellText::new(options);
    let eq = |a: &str, b: &str| cells.same(a, b);
    let stop = |_| {
        super::cancel::check();
        false
    };
    let found = cells.compare(tables[0], tables[1], settings, &stop);
    let diff = match found {
        Ok(diff) => diff,
        Err(problem) => {
            out.problem = Some(problem.to_string());
            return out;
        }
    };
    out.warnings = diff.warnings.iter().map(ToString::to_string).collect();
    let in_text = sides.iter().all(|s| s.workbook.is_none());
    if profile.workbook.values || in_text {
        out.values = Some(values(tables, &diff, settings, &eq, in_text));
    }
    let detailed = |side: usize, part: &Part| {
        let workbook = sides[side].workbook.as_ref().filter(|w| w.detailed)?;
        workbook.sheets.get(part.sheet?)
    };
    if let (Some(a), Some(b)) = (detailed(0, left), detailed(1, right)) {
        let columns = all_columns(tables, [a, b], &diff, settings.columns);
        if profile.workbook.formulas {
            out.formulas = Some(formulas(tables, [a, b], &diff, &columns, &eq));
        }
        if profile.workbook.formats {
            out.formats = Some(formats(tables, [a, b], &diff, &columns));
        }
        if profile.workbook.merges {
            let past = past_values(tables, settings.columns);
            out.merges = Some(merges([&a.merged, &b.merged], &diff, &columns, past));
        }
    }
    out
}

/// The merged ranges of two sheets: one goes with that of its records and columns on the other
/// side, wherever they are there, and one of cells that are not matched with that of its address.
fn merges(
    merged: [&[String]; 2],
    diff: &TableDiff,
    columns: &[[Option<usize>; 2]],
    past: [usize; 2],
) -> Merges {
    let both = |pair: [Option<usize>; 2]| pair[0].zip(pair[1]);
    let rows = diff
        .rows
        .iter()
        .filter(|row| row.state != RowState::Ambiguous);
    let rows: BTreeMap<usize, usize> = rows.filter_map(|row| both(row.records)).collect();
    let columns: BTreeMap<usize, usize> = columns.iter().copied().filter_map(both).collect();
    let moved = |range: &str| {
        let (first, last) = range.split_once(':').unwrap_or((range, range));
        let (first, last) = (cell_at(first)?, cell_at(last)?);
        let row = |at: usize| rows.get(&at).copied();
        let column = |at: usize| {
            let empty = at.checked_sub(past[0]).map(|n| past[1] + n);
            columns.get(&at).copied().or(empty)
        };
        // All that is between them has to be between them there too.
        let along = |there: &dyn Fn(usize) -> Option<usize>, from: usize, to: usize| {
            let start = there(from)?;
            let kept = (from..=to).all(|at| there(at) == Some(start + (at - from)));
            kept.then_some((start, start + (to - from)))
        };
        let (top, bottom) = along(&row, first.0, last.0)?;
        let (left, right) = along(&column, first.1, last.1)?;
        Some(format!(
            "{}:{}",
            address((top, left)),
            address((bottom, right))
        ))
    };
    let mut free: BTreeSet<&String> = merged[1].iter().collect();
    let mut unmatched = Vec::new();
    for (n, range) in merged[0].iter().enumerate() {
        super::cancel::check_every(n, 256);
        match moved(range) {
            Some(there) if free.remove(&there) => {}
            there => unmatched.push((range, there.is_none())),
        }
    }
    unmatched.retain(|&(range, by_address)| !(by_address && free.remove(range)));
    let removed: Vec<String> = unmatched
        .into_iter()
        .map(|(range, _)| range.clone())
        .collect();
    let added = merged[1].iter().filter(|range| free.contains(range));
    Merges {
        same: merged[0].len() - removed.len(),
        added: added.cloned().collect(),
        removed,
    }
}

fn state(state: RowState) -> &'static str {
    match state {
        RowState::Identical => "identical",
        RowState::Modified => "modified",
        RowState::Added => "added",
        RowState::Removed => "removed",
        RowState::Ambiguous => "ambiguous",
    }
}

/// The name of column pair `pair`: that of the left side, else of the right one, else its place.
pub fn column_name(tables: [&Table; 2], header: bool, columns: [Option<usize>; 2]) -> String {
    let name = |side: usize| {
        let record = tables[side].records.first().filter(|_| header)?;
        let name = record.cells.get(columns[side]?)?.trim();
        (!name.is_empty()).then(|| name.to_owned())
    };
    let place = columns[0].or(columns[1]).unwrap_or(0);
    name(0)
        .or_else(|| name(1))
        .unwrap_or_else(|| format!("#{}", place + 1))
}

/// The statistics of a pair of columns, one of `pairs` with the name and the rule for each.
pub(super) fn column(
    stats: ColumnStats,
    names: &[String],
    pairs: &[[Option<usize>; 2]],
    rules: &[Compiled],
) -> Column {
    Column {
        name: names[stats.pair].clone(),
        columns: pairs[stats.pair].map(|c| c.map_or(0, |c| c + 1)),
        unit: rules[stats.pair].unit.clone(),
        largest_records: stats.largest_at.map(|r| r.map(|r| r + 1)),
        stats,
    }
}

/// A row that differs as the report lists it, but for the lines it is at. `names` are those of
/// the pairs of columns.
pub(super) fn record(
    tables: [&Table; 2],
    diff: &TableDiff,
    names: &[String],
    row: &table_match::MatchedRow,
    eq: &dyn Fn(&str, &str) -> bool,
) -> Record {
    let cell = |side: usize, column: Option<usize>| {
        let record = tables[side].records.get(row.records[side]?)?;
        Some(table_match::cell(record, column?).to_owned())
    };
    let side = usize::from(row.records[0].is_none());
    let changed = |pair: &[Option<usize>; 2]| {
        (0..2).any(|s| pair[s].is_some_and(|c| row.changed[s].contains(&c)))
    };
    let mut cells = Vec::new();
    for (pair, columns) in diff.columns.iter().enumerate() {
        if row.state == RowState::Ambiguous || !changed(columns) {
            continue;
        }
        let judged = diff.judge(tables, row.records, pair, eq);
        cells.push(Cell {
            column: names[pair].clone(),
            left: cell(0, columns[0]),
            right: cell(1, columns[1]),
            verdict: judged.as_ref().map_or(Verdict::Missing, |j| j.verdict),
            percent: judged.as_ref().and_then(|j| j.percent()),
            delta: judged.and_then(|j| j.delta).map(|d| d.to_string()),
        });
    }
    Record {
        state: match row.state {
            RowState::Identical => "moved",
            other => state(other),
        },
        records: row.records.map(|r| r.map(|r| r + 1)),
        lines: None,
        key: diff.key_columns[side]
            .iter()
            .filter_map(|c| cell(side, Some(*c)))
            .collect(),
        moved: row.moved,
        cells,
    }
}

fn values(
    tables: [&Table; 2],
    diff: &TableDiff,
    settings: &TableMatch,
    eq: &dyn Fn(&str, &str) -> bool,
    in_text: bool,
) -> Values {
    let names: Vec<String> = diff
        .columns
        .iter()
        .map(|c| column_name(tables, settings.header, *c))
        .collect();
    let stop = || {
        super::cancel::check();
        false
    };
    let mut unpaired_columns = [Vec::new(), Vec::new()];
    for (pair, columns) in diff.columns.iter().enumerate() {
        let (side, column) = match columns {
            [Some(column), None] => (0, *column),
            [None, Some(column)] => (1, *column),
            _ => continue,
        };
        let filled =
            |record: &table::Record| record.cells.get(column).is_some_and(|c| !c.is_empty());
        if !diff.rules[pair].ignores() && tables[side].records.iter().any(filled) {
            unpaired_columns[side].push(names[pair].clone());
        }
    }
    let stats = table_stats::columns(tables, diff, eq, &stop).unwrap_or_default();
    let columns = stats.into_iter();
    let columns = columns.map(|stats| column(stats, &names, &diff.columns, &diff.rules));
    let columns = columns.collect();
    let mut records = Vec::new();
    let mut omitted_records = 0;
    let mut listed = 0;
    let mut header_changed = false;
    for (n, row) in diff.rows.iter().enumerate() {
        super::cancel::check_every(n, 1024);
        if row.header {
            header_changed = row.differs(true) && row.state == RowState::Modified;
            continue;
        }
        if !row.differs(settings.ignore_order) {
            continue;
        }
        if listed >= MAX_LISTED {
            omitted_records += 1;
            continue;
        }
        let mut record = record(tables, diff, &names, row, eq);
        if in_text {
            let line = |side: usize| {
                let record = tables[side].records.get(row.records[side]?)?;
                Some(record.lines.start + 1)
            };
            record.lines = Some([line(0), line(1)]);
        }
        listed += 1 + record.cells.len();
        records.push(record);
    }
    let Counts {
        identical,
        added,
        removed,
        modified,
        moved,
        ambiguous,
    } = diff.counts;
    Values {
        identical,
        modified,
        added,
        removed,
        moved,
        ambiguous,
        header_changed,
        unpaired_columns,
        columns,
        excluded: table_stats::excluded(diff),
        records,
        omitted_records,
    }
}

/// Where two cells beside each other are, and the rule that compares them.
type Pair<'a> = ([Option<(usize, usize)>; 2], Option<&'a Compiled>);

/// The cells of matched records beside each other, header row included, but not those of columns
/// that are ignored. Records that only one side has, or whose key is ambiguous, have none.
fn pairs<'a>(
    diff: &'a TableDiff,
    columns: &'a [[Option<usize>; 2]],
) -> impl Iterator<Item = Pair<'a>> + 'a {
    // The rule of each column; those after the last one with a value have none.
    let rule = |columns: &[Option<usize>; 2]| {
        let pair = diff.columns.iter().position(|c| c == columns)?;
        diff.rules.get(pair)
    };
    let rules: Vec<Option<&Compiled>> = columns.iter().map(rule).collect();
    let columns: Vec<_> = columns
        .iter()
        .zip(rules)
        .filter(|(_, rule)| !rule.is_some_and(Compiled::ignores))
        .collect();
    diff.rows.iter().flat_map(move |row| {
        let matched = row.header || matches!(row.state, RowState::Identical | RowState::Modified);
        let records = if matched { row.records } else { [None, None] };
        let cells = columns.iter().filter_map(move |(columns, rule)| {
            let at = |side: usize| Some((records[side]?, columns[side]?));
            let found = [at(0), at(1)];
            // A name of a column is not one of its values.
            let rule = rule.filter(|_| !row.header);
            (found != [None, None]).then_some((found, rule))
        });
        cells.collect::<Vec<_>>()
    })
}

/// The first columns of each side that go together though neither has to have a value.
fn past_values(tables: [&Table; 2], policy: table_match::ColumnPolicy) -> [usize; 2] {
    let width = tables.map(table_match::width);
    match policy {
        table_match::ColumnPolicy::Position => [width[0].min(width[1]); 2],
        table_match::ColumnPolicy::Name => width,
    }
}

/// The columns of `diff`, and those after the last with a value, which hold nothing but formulas
/// without a result, or formats. By place, those have the same one; else the first after the last
/// column goes with the first after the last on the other side.
fn all_columns(
    tables: [&Table; 2],
    sheets: [&workbook::Sheet; 2],
    diff: &TableDiff,
    policy: table_match::ColumnPolicy,
) -> Vec<[Option<usize>; 2]> {
    let mut out = diff.columns.clone();
    let width = tables.map(table_match::width);
    let start = past_values(tables, policy);
    let mut more: BTreeSet<usize> = BTreeSet::new();
    for (side, sheet) in sheets.iter().enumerate() {
        let past = sheet.cells.keys().filter(|at| at.1 >= width[side]);
        more.extend(past.map(|at| at.1 - start[side]));
    }
    for n in more {
        let pair = start.map(|start| Some(start + n));
        // What one side has values in is there already, as a column of that side alone.
        out.retain(|old| *old != [pair[0], None] && *old != [None, pair[1]]);
        out.push(pair);
    }
    out
}

fn formulas(
    tables: [&Table; 2],
    sheets: [&workbook::Sheet; 2],
    diff: &TableDiff,
    columns: &[[Option<usize>; 2]],
    eq: &dyn Fn(&str, &str) -> bool,
) -> Formulas {
    let mut out = Formulas::default();
    for (side, sheet) in sheets.iter().enumerate() {
        let formulas = sheet.cells.values().filter(|c| c.formula.is_some());
        for cell in formulas {
            out.count[side] += 1;
            out.without_result[side] += usize::from(!cell.stored);
        }
    }
    for (n, (at, rule)) in pairs(diff, columns).enumerate() {
        super::cancel::check_every(n, 4096);
        let cell = |side: usize| at[side].and_then(|at| sheets[side].cells.get(&at));
        let cells = [cell(0), cell(1)];
        let formula = |side: usize| cells[side].and_then(|c| c.formula.as_deref());
        let both = [formula(0), formula(1)];
        if both == [None, None] {
            continue;
        }
        let value = |side: usize| {
            let (record, column) = at[side]?;
            let stored = cells[side].is_none_or(|c| c.stored || c.formula.is_none());
            let cell = tables[side].records.get(record)?.cells.get(column);
            stored.then(|| cell.cloned().unwrap_or_default())
        };
        let values = [value(0), value(1)];
        let same_value = match &values {
            [Some(a), Some(b)] => rule.map_or_else(|| eq(a, b), |rule| rule.same(a, b, eq)),
            [None, None] => true,
            _ => false,
        };
        // A formula says the same where its references are as far from its cell.
        let same_formula = match (both, at) {
            ([Some(a), Some(b)], [Some(from), Some(to)]) => {
                a == b || workbook::moved(a, from, to) == b
            }
            _ => false,
        };
        let kind = match (both, same_formula, same_value) {
            ([None, _], ..) => FormulaKind::Added,
            ([_, None], ..) => FormulaKind::Removed,
            (_, true, true) => {
                out.same += 1;
                continue;
            }
            (_, true, false) => FormulaKind::ValueOnly,
            (_, false, true) => FormulaKind::FormulaOnly,
            (_, false, false) => FormulaKind::FormulaAndValue,
        };
        if out.changed.len() >= MAX_LISTED {
            out.omitted += 1;
            continue;
        }
        let mut uncertain = Vec::new();
        let any = |test: &dyn Fn(&str) -> bool| both.iter().flatten().any(|f| test(f));
        if (0..2).any(|side| both[side].is_some() && values[side].is_none()) {
            uncertain.push(Uncertain::NoResult);
        }
        if any(&workbook::volatile) {
            uncertain.push(Uncertain::Volatile);
        }
        if any(&workbook::external) {
            uncertain.push(Uncertain::External);
        }
        out.changed.push(FormulaChange {
            kind,
            cells: at.map(|at| at.map(address)),
            at,
            left: both[0].map(str::to_owned),
            right: both[1].map(str::to_owned),
            values,
            uncertain,
        });
    }
    out
}

fn formats(
    tables: [&Table; 2],
    sheets: [&workbook::Sheet; 2],
    diff: &TableDiff,
    columns: &[[Option<usize>; 2]],
) -> Formats {
    let mut out = Formats::default();
    for (n, (at, _)) in pairs(diff, columns).enumerate() {
        super::cancel::check_every(n, 4096);
        let [Some(a), Some(b)] = at else { continue };
        let format = |side: usize, at| {
            let cell = sheets[side].cells.get(at);
            cell.map_or("", |c| c.format.as_str())
        };
        let (left, right) = (format(0, &a), format(1, &b));
        // A format of a cell with nothing in it shows nothing.
        let empty = |side: usize, (record, column): (usize, usize)| {
            let cell = tables[side].records[record].cells.get(column);
            cell.is_none_or(String::is_empty)
        };
        if left == right || (empty(0, a) && empty(1, b)) {
            continue;
        }
        if out.changed.len() >= MAX_LISTED {
            out.omitted += 1;
            continue;
        }
        out.changed.push(FormatChange {
            cells: [address(a), address(b)],
            at: a,
            left: left.to_owned(),
            right: right.to_owned(),
        });
    }
    out
}

/// The profile that key columns named on the command line stand for.
pub fn keyed(keys: &[String]) -> TableProfile {
    let key = |key: &String| {
        let place = key.strip_prefix('#').and_then(|n| n.parse::<usize>().ok());
        match place.and_then(|n| n.checked_sub(1)) {
            Some(index) => KeyColumn::Index(index),
            None => KeyColumn::Name(key.clone()),
        }
    };
    TableProfile::new(TableMatch {
        header: true,
        keys: keys.iter().map(key).collect(),
        columns: table_match::ColumnPolicy::Name,
        ..TableMatch::default()
    })
}

/// Writes `report` to `path`: tables as a page for `.html`, else as the other analyses do.
pub fn write_report(report: &Report, path: &Path, inputs: &[PathBuf]) -> Result<()> {
    match super::text::extension(path).as_str() {
        "html" | "htm" => analysis::write_report_text(path, &html(report), inputs),
        _ => analysis::report(report, path, inputs),
    }
}

/// The report as a page of tables.
pub fn html(report: &Report) -> String {
    let mut page = super::html_page::Page::new("Table comparison");
    page.outcome(match report.outcome {
        Outcome::Identical => "Identical",
        Outcome::Different => "Different",
        Outcome::Incomplete => "Incomplete: not everything could be compared as asked",
    });
    let opt = |v: &Option<String>| v.clone().unwrap_or_else(|| "–".into());
    let number = |v: Option<usize>| opt(&v.map(|n| n.to_string()));
    let percent = |v: Option<f64>| opt(&v.map(|p| format!("{p:.4} %")));
    page.list(&[
        format!("Left: {}", report.files[0]),
        format!("Right: {}", report.files[1]),
    ]);
    page.list(&report.notes);
    for sheet in &report.sheets {
        if !sheet.name.is_empty() {
            let presence = match sheet.presence {
                Presence::Both => "",
                Presence::Added => " (only on the right)",
                Presence::Removed => " (only on the left)",
            };
            page.heading(&format!("Sheet {}{presence}", sheet.name));
        }
        page.list(sheet.problem.as_slice());
        page.list(&sheet.warnings);
        if let Some(v) = &sheet.values {
            let counts = [
                v.identical,
                v.modified,
                v.added,
                v.removed,
                v.moved,
                v.ambiguous,
            ];
            page.table(
                "Records",
                &[
                    "Identical",
                    "Modified",
                    "Added",
                    "Removed",
                    "Moved",
                    "Ambiguous",
                ],
                vec![counts.iter().map(usize::to_string).collect()],
                0,
            );
            let columns = v.columns.iter().filter(|c| c.stats.measured > 0);
            let columns = columns.map(|c| {
                let s = &c.stats;
                let spread = s.absolute.as_ref();
                let of = |value: fn(&table_stats::Spread) -> String| opt(&spread.map(value));
                let name = match c.unit.as_str() {
                    "" => c.name.clone(),
                    unit => format!("{} [{unit}]", c.name),
                };
                vec![
                    name,
                    s.measured.to_string(),
                    s.equal.to_string(),
                    s.within.to_string(),
                    s.outside.to_string(),
                    (s.missing + s.invalid + s.text).to_string(),
                    of(|s| s.min.to_string()),
                    of(|s| s.median.to_string()),
                    of(|s| s.mean.to_string()),
                    of(|s| s.max.to_string()),
                    percent(s.largest_percent),
                ]
            });
            page.table(
                "Measured differences",
                &[
                    "Column",
                    "Pairs",
                    "Equal",
                    "Within tolerance",
                    "Outside",
                    "Not measured",
                    "Smallest",
                    "Median",
                    "Mean",
                    "Largest",
                    "Largest, percent",
                ],
                columns.collect(),
                0,
            );
            let mut rows = Vec::new();
            for r in &v.records {
                let state = match (r.state, r.moved) {
                    ("modified", true) => "modified, moved",
                    (state, _) => state,
                };
                let head = [
                    state.to_owned(),
                    number(r.records[0]),
                    number(r.records[1]),
                    r.key.join(" + "),
                ];
                if r.cells.is_empty() {
                    let mut row = head.to_vec();
                    row.resize(9, String::new());
                    rows.push(row);
                }
                for c in &r.cells {
                    let mut row = head.to_vec();
                    row.extend([
                        c.column.clone(),
                        opt(&c.left),
                        opt(&c.right),
                        opt(&c.delta),
                        percent(c.percent),
                    ]);
                    rows.push(row);
                }
            }
            page.table(
                "Differences",
                &[
                    "Change",
                    "Left record",
                    "Right record",
                    "Key",
                    "Column",
                    "Left",
                    "Right",
                    "Difference",
                    "Percent",
                ],
                rows,
                v.omitted_records,
            );
        }
        if let Some(f) = &sheet.formulas {
            let rows = f.changed.iter().map(|c| {
                let kind = match c.kind {
                    FormulaKind::FormulaOnly => "formula",
                    FormulaKind::FormulaAndValue => "formula and result",
                    FormulaKind::ValueOnly => "result",
                    FormulaKind::Added => "formula added",
                    FormulaKind::Removed => "formula removed",
                };
                let uncertain: Vec<&str> = c
                    .uncertain
                    .iter()
                    .map(|why| match why {
                        Uncertain::NoResult => "no stored result",
                        Uncertain::Volatile => "changes whenever it is calculated",
                        Uncertain::External => "reads another file",
                    })
                    .collect();
                vec![
                    kind.to_owned(),
                    opt(&c.cells[0]),
                    opt(&c.cells[1]),
                    opt(&c.left),
                    opt(&c.right),
                    opt(&c.values[0]),
                    opt(&c.values[1]),
                    uncertain.join(", "),
                ]
            });
            page.table(
                "Formulas",
                &[
                    "Change",
                    "Left cell",
                    "Right cell",
                    "Left formula",
                    "Right formula",
                    "Left result",
                    "Right result",
                    "Uncertain",
                ],
                rows.collect(),
                f.omitted,
            );
        }
        if let Some(f) = &sheet.formats {
            let general = |f: &str| match f {
                "" => "General".to_owned(),
                f => f.to_owned(),
            };
            let rows = f.changed.iter().map(|c| {
                let [a, b] = c.cells.clone();
                vec![a, b, general(&c.left), general(&c.right)]
            });
            page.table(
                "Number formats",
                &["Left cell", "Right cell", "Left", "Right"],
                rows.collect(),
                f.omitted,
            );
        }
        if let Some(m) = &sheet.merges {
            let row = |change: &str| {
                let change = change.to_owned();
                move |range: &String| vec![change.clone(), range.clone()]
            };
            let rows = m.removed.iter().map(row("removed"));
            page.table(
                "Merged ranges",
                &["Change", "Range"],
                rows.chain(m.added.iter().map(row("added"))).collect(),
                0,
            );
        }
    }
    page.finish()
}

#[cfg(test)]
#[path = "table_report_tests.rs"]
mod tests;
