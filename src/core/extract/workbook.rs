//! Workbooks sheet by sheet, with what the compared text leaves out of a cell: its formula,
//! whether a result is stored for it, and its number format. Formulas are read and compared as
//! they are written. None is ever calculated, and no macro or outside data is touched.
use super::{
    markdown, ods_sheets, optional_part, part, part_name, relationships, shared_strings, sheet,
    workbook_sheets, TableMerge, TableMerges, Values, MAX_COLUMNS, MAX_MERGE_PADDING_ROWS,
    MAX_OUTPUT, MAX_XLSX_ROWS,
};
use anyhow::{bail, Result};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// A formula as the file has it.
pub(super) struct RawFormula {
    pub text: String,
    /// `shared`, `array` or `dataTable`; empty for an ordinary one.
    pub kind: String,
    /// Cells with the same number share the formula of the first one, moved along.
    pub shared: Option<String>,
    /// The cells that an array formula or a data table fills.
    pub range: Option<String>,
    /// The cells that a data table puts its values into, of which there may be two (`both`), or
    /// one that takes those of a row (`of_row`) or of a column.
    pub inputs: [Option<String>; 2],
    pub both: bool,
    pub of_row: bool,
}

impl RawFormula {
    /// The range filled, unless it is the cell `at` alone.
    fn filled(&self, at: (usize, usize)) -> String {
        let range = self.range.as_deref().map(str::trim).unwrap_or_default();
        let one = address(at);
        if range.is_empty() || range == one || range == format!("{one}:{one}") {
            return String::new();
        }
        format!(" in {range}")
    }

    /// The input cells of a data table as a spreadsheet program shows them: of the row, then of
    /// the column. They stay where they are when the table moves.
    fn table_inputs(&self) -> String {
        let fixed = |input: &Option<String>| {
            let cell = input.as_deref().and_then(super::cell_at);
            let fixed = cell.map(|(row, column)| format!("${}${}", letters(column), row + 1));
            fixed.or(input.clone()).unwrap_or_default()
        };
        let [first, second] = [&self.inputs[0], &self.inputs[1]].map(fixed);
        match (self.both, self.of_row) {
            (true, _) => format!("{first},{second}"),
            (_, true) => format!("{first},"),
            _ => format!(",{first}"),
        }
    }
}

/// A cell that has a formula or a number format, at a record and column of its sheet.
pub(super) struct Detail {
    pub at: (usize, usize),
    pub formula: Option<RawFormula>,
    pub has_value: bool,
    pub format: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    /// Without the equals sign; in braces for an array formula, with the range it fills.
    pub formula: Option<String>,
    /// A result is stored in the file.
    pub stored: bool,
    /// Empty for a cell in the general format.
    pub format: String,
}

#[derive(Clone, Debug, Default)]
pub struct Sheet {
    pub name: String,
    /// Its rows as comma separated records from row 1: numbers as stored, dates and times in ISO
    /// form, with the time of day of a date where it has one, shown or not.
    pub text: String,
    pub merges: TableMerges,
    /// The merged ranges, such as `B2:C4`, in the order of their first cells.
    pub merged: Vec<String>,
    /// Those with a formula or a number format, by record and column from 0.
    pub cells: HashMap<(usize, usize), Cell>,
}

#[derive(Clone, Debug, Default)]
pub struct Workbook {
    pub sheets: Vec<Sheet>,
    /// Formulas and formats could be read; an OpenDocument file gives its values only.
    pub detailed: bool,
    /// Formulas are calculated only when asked for, so that stored results may be out of date.
    pub manual: bool,
    /// The program that opens the file is told to calculate it anew, as the stored results were
    /// not made with it.
    pub calculate_on_load: bool,
    /// There was more in the file than is read.
    pub cut: bool,
    /// The sheets that are listed, but are not in the file.
    pub missing: Vec<String>,
}

/// Reads the workbook at `path`.
pub fn read(path: &Path, cancel: Option<&AtomicBool>) -> Result<Workbook> {
    if crate::core::text::extension(path) == "ods" {
        let sheets = ods_sheets(&part(path, "content.xml")?, cancel, true)?;
        let read: usize = sheets.iter().map(|(_, text)| text.len()).sum();
        return Ok(Workbook {
            sheets: sheets
                .into_iter()
                .map(|(name, text)| Sheet {
                    name,
                    text,
                    ..Sheet::default()
                })
                .collect(),
            cut: read > MAX_OUTPUT,
            ..Workbook::default()
        });
    }
    let (formats, date1904) = markdown::number_formats(path, cancel)?;
    let shared = match optional_part(path, "xl/sharedStrings.xml")? {
        Some(xml) => shared_strings(&xml)?,
        None => Vec::new(),
    };
    let targets =
        relationships(&optional_part(path, "xl/_rels/workbook.xml.rels")?.unwrap_or_default());
    let main = part(path, "xl/workbook.xml")?;
    let mut out = Workbook {
        detailed: true,
        ..Workbook::default()
    };
    (out.manual, out.calculate_on_load) = markdown::calculation(&main, cancel)?;
    let mut read = 0;
    for (name, id) in workbook_sheets(&main)? {
        let target = targets.iter().find(|(r, _)| Some(r) == id.as_ref());
        let target = target.and_then(|(_, t)| part_name("xl", t));
        let xml = match target {
            Some(target) => optional_part(path, &target)?,
            None => None,
        };
        let Some(xml) = xml else {
            out.missing.push(name);
            continue;
        };
        if read > MAX_OUTPUT {
            out.cut = true;
            break;
        }
        let values = Values::Detailed(&formats, date1904);
        let found = sheet(&xml, &shared, values, read, MAX_MERGE_PADDING_ROWS, cancel)?;
        read += found.text.len();
        let mut merged = [&found.merges[..], &found.far_merges].concat();
        merged.sort_unstable_by_key(|m| (m.first, m.last));
        let ranges = found.merges.iter().map(|m| TableMerge {
            sheet_start: 0,
            first: m.first,
            last: m.last,
            visible_last: (
                m.last.0.min(found.records - 1),
                m.last.1.min(found.width - 1),
            ),
        });
        let mut padding = Vec::new();
        if found.written < found.records {
            padding.push(found.written..found.records);
        }
        out.sheets.push(Sheet {
            name,
            merges: TableMerges::new(ranges.collect(), padding),
            merged: merged
                .iter()
                .map(|m| format!("{}:{}", address(m.first), address(m.last)))
                .collect(),
            cells: cells(found.details),
            text: found.text,
        });
    }
    out.cut |= read > MAX_OUTPUT;
    if out.sheets.is_empty() {
        bail!("none of the sheets the workbook lists is in the file");
    }
    Ok(out)
}

fn cells(details: Vec<Detail>) -> HashMap<(usize, usize), Cell> {
    let mut shared: HashMap<String, ((usize, usize), String)> = HashMap::new();
    let mut out = HashMap::with_capacity(details.len());
    for detail in details {
        let formula = detail.formula.map(|raw| {
            let text = raw.text.trim().to_owned();
            match (raw.kind.as_str(), &raw.shared) {
                ("array", _) => format!("{{{text}}}{}", raw.filled(detail.at)),
                ("dataTable", _) => {
                    format!(
                        "TABLE({}){text}{}",
                        raw.table_inputs(),
                        raw.filled(detail.at)
                    )
                }
                ("shared", Some(id)) if text.is_empty() => match shared.get(id) {
                    Some((from, text)) => moved(text, *from, detail.at),
                    None => text,
                },
                ("shared", Some(id)) => {
                    shared.insert(id.clone(), (detail.at, text.clone()));
                    text
                }
                _ => text,
            }
        });
        let cell = Cell {
            formula,
            stored: detail.has_value,
            format: detail.format,
        };
        out.insert(detail.at, cell);
    }
    out
}

/// The letters of a column from 0.
pub fn letters(mut column: usize) -> String {
    let mut out = Vec::new();
    loop {
        out.push(b'A' + (column % 26) as u8);
        column = match (column / 26).checked_sub(1) {
            Some(next) => next,
            None => break,
        };
    }
    out.reverse();
    String::from_utf8(out).expect("letters")
}

/// The name, such as `C7`, of a cell at a row and column from 0.
pub fn address((row, column): (usize, usize)) -> String {
    format!("{}{}", letters(column), row + 1)
}

/// Part of a reference: whether it is fixed with `$`, and the column or row from 0.
#[derive(Clone, Copy)]
struct Place {
    fixed: bool,
    at: usize,
}

/// `formula` as it reads after being copied from one cell to another, which moves every
/// reference that is not fixed with `$` along. One that would leave the sheet is `#REF!`, as in a
/// spreadsheet program.
pub fn moved(formula: &str, from: (usize, usize), to: (usize, usize)) -> String {
    if from == to {
        return formula.to_owned();
    }
    let bytes = formula.as_bytes();
    let mut out = String::with_capacity(formula.len() + 8);
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        match bytes[i] {
            // Text, and sheet names in quotes; a doubled quote inside is two of them in a row.
            quote @ (b'"' | b'\'') => {
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                i = (i + 1).min(bytes.len());
            }
            // Of a table, or another file: `Table1[Price]`, `[1]Sheet1!A1`.
            b'[' => {
                let mut depth = 0;
                while i < bytes.len() {
                    match bytes[i] {
                        b'[' => depth += 1,
                        b']' => depth -= 1,
                        _ => {}
                    }
                    i += 1;
                    if depth == 0 {
                        break;
                    }
                }
            }
            c if is_word(c) => {
                while i < bytes.len() && is_word(bytes[i]) {
                    i += 1;
                }
                let word = &formula[start..i];
                // A name before `(` is a function, before `!` a sheet and before `[` a table.
                let name = matches!(bytes.get(i), Some(b'(' | b'!' | b'['));
                let mut end = i;
                if let Some(text) = (!name)
                    .then(|| reference(formula, start, word, from, to, &mut end))
                    .flatten()
                {
                    out.push_str(&text);
                    i = end;
                    continue;
                }
            }
            _ => i += 1,
        }
        out.push_str(&formula[start..i]);
    }
    out
}

/// Bytes of names, numbers and references, every one past ASCII with them.
fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'$' | b'_' | b'.' | b'\\' | b'?') || c >= 0x80
}

/// The reference that is `word`, or that goes from `word` over a colon, moved; `end` is put
/// after it.
fn reference(
    formula: &str,
    start: usize,
    word: &str,
    from: (usize, usize),
    to: (usize, usize),
    end: &mut usize,
) -> Option<String> {
    let shift = |place: Place, from: usize, to: usize, most: usize| -> Option<usize> {
        if place.fixed {
            return Some(place.at);
        }
        (place.at + to).checked_sub(from).filter(|at| *at < most)
    };
    let sign = |place: Place| if place.fixed { "$" } else { "" };
    let column = |place: Place| {
        let at = shift(place, from.1, to.1, MAX_COLUMNS)?;
        Some(format!("{}{}", sign(place), letters(at)))
    };
    let row = |place: Place| {
        let at = shift(place, from.0, to.0, MAX_XLSX_ROWS)?;
        Some(format!("{}{}", sign(place), at + 1))
    };
    let lost = || "#REF!".to_owned();
    if let (Some(c), Some(r)) = split_reference(word)? {
        return Some(match (column(c), row(r)) {
            (Some(c), Some(r)) => c + &r,
            _ => lost(),
        });
    }
    // Whole columns or rows, which take two: `A:C`, `$3:5`.
    let rest = formula[start + word.len()..].strip_prefix(':')?;
    let len = rest.bytes().take_while(|c| is_word(*c)).count();
    // From one sheet to another: `Jan:Dec!B5`.
    if rest[len..].starts_with('!') {
        return None;
    }
    let pair = [split_reference(word)?, split_reference(&rest[..len])?];
    let both = match pair {
        [(Some(a), None), (Some(b), None)] => [column(a), column(b)],
        [(None, Some(a)), (None, Some(b))] => [row(a), row(b)],
        _ => return None,
    };
    *end = start + word.len() + 1 + len;
    Some(match both {
        [Some(a), Some(b)] => format!("{a}:{b}"),
        _ => lost(),
    })
}

/// The column and the row that `word` names, when it is nothing but a reference.
fn split_reference(word: &str) -> Option<(Option<Place>, Option<Place>)> {
    let fixed = |text: &mut &str| {
        let rest = text.strip_prefix('$');
        *text = rest.unwrap_or(text);
        rest.is_some()
    };
    let mut rest = word;
    let first = fixed(&mut rest);
    let count = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
    let (name, digits) = rest.split_at(count);
    if name.is_empty() {
        let row = row_place(first, digits)?;
        return Some((None, Some(row)));
    }
    let column = super::column_of(name).filter(|c| *c < MAX_COLUMNS)?;
    let column = Place {
        fixed: first,
        at: column,
    };
    if digits.is_empty() {
        return Some((Some(column), None));
    }
    let mut rest = digits;
    let second = fixed(&mut rest);
    Some((Some(column), Some(row_place(second, rest)?)))
}

fn row_place(fixed: bool, digits: &str) -> Option<Place> {
    let plain = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    let row: usize = plain.then(|| digits.parse().ok())??;
    let at = row.checked_sub(1).filter(|r| *r < MAX_XLSX_ROWS)?;
    Some(Place { fixed, at })
}

/// Functions whose result changes without a change of any cell, so that two stored results may
/// differ for the same formula and the same data.
const VOLATILE: [&str; 9] = [
    "NOW",
    "TODAY",
    "RAND",
    "RANDBETWEEN",
    "RANDARRAY",
    "OFFSET",
    "INDIRECT",
    "CELL",
    "INFO",
];

/// The name of a function without what a file puts before that of a newer one:
/// `_xlfn._xlws.SORT`.
fn plain_name(name: &str) -> &str {
    let name = name.strip_prefix("_XLFN.").unwrap_or(name);
    name.strip_prefix("_XLWS.").unwrap_or(name)
}

/// Whether `formula` calls a function of [`VOLATILE`].
pub fn volatile(formula: &str) -> bool {
    let mut quoted = false;
    let mut name = String::new();
    for c in formula.chars() {
        match c {
            '"' => quoted = !quoted,
            _ if quoted => {}
            '(' if VOLATILE.contains(&plain_name(&name)) => return true,
            c if c.is_alphanumeric() || matches!(c, '.' | '_') => {
                name.push(c.to_ascii_uppercase());
                continue;
            }
            _ => {}
        }
        name.clear();
    }
    false
}

/// Whether `formula` reads another file, which it names by a number: `[1]Sheet!A1`.
pub fn external(formula: &str) -> bool {
    let bytes = formula.as_bytes();
    let (mut quoted, mut depth) = (false, 0usize);
    for (at, c) in bytes.iter().enumerate() {
        match c {
            b'"' => quoted = !quoted,
            _ if quoted => {}
            b'[' => {
                // One inside another, or after a name, is of a table: `Sales[[#This Row],[2024]]`.
                let named = formula[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_');
                let rest = &bytes[at + 1..];
                let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
                if depth == 0 && !named && digits > 0 && rest.get(digits) == Some(&b']') {
                    return true;
                }
                depth += 1;
            }
            b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copied_formulas_move_their_references() {
        for (formula, to, moved_to) in [
            ("B1*2", (1, 0), "B2*2"),
            ("SUM(B1:C$9)+$D1", (2, 1), "SUM(C3:D$9)+$D3"),
            ("SUM(A:A,1:2,$C:D)", (1, 1), "SUM(B:B,2:3,$C:E)"),
            (
                "\"A1\"&'It''s A1'!B2&Data!C3",
                (1, 0),
                "\"A1\"&'It''s A1'!B3&Data!C4",
            ),
            (
                "LOG10(A1)+Rate2024_x+Q1.total",
                (1, 0),
                "LOG10(A2)+Rate2024_x+Q1.total",
            ),
            ("[1]Sheet1!A1+Prices[A1]", (1, 0), "[1]Sheet1!A2+Prices[A1]"),
            ("Ä1+1E5+2.5+TRUE", (1, 1), "Ä1+1E5+2.5+TRUE"),
            ("XFD1", (0, 1), "#REF!"),
            ("SUM(Jan:Dec!B5,Jan:Dec)", (1, 1), "SUM(Jan:Dec!C6,JAO:DED)"),
            ("aa10", (1, 0), "AA11"),
        ] {
            assert_eq!(moved(formula, (0, 0), to), moved_to, "{formula}");
            assert_eq!(moved(formula, to, to), formula);
        }
        assert_eq!(moved("A1+B$1", (4, 1), (0, 0)), "#REF!+A$1");
        assert_eq!(
            [0, 25, 26, 701, 702].map(letters),
            ["A", "Z", "AA", "ZZ", "AAA"]
        );
    }

    #[test]
    fn functions_and_files_that_change_on_their_own_are_told() {
        assert!(volatile("IF(A1>0,now(),0)"));
        assert!(!volatile("\"NOW(\"&KNOW(A1)+NOW"));
        assert!(external("[1]Sheet1!A1") && external("SUM('[2]My data'!A1)"));
        assert!(!external("SUM(Prices[Net])&\"[1]\"") && !external("Prices[[#All],[Net]]"));
        assert!(!external("Sales[[#This Row],[2024]]") && external("Sales[[#All],[1]]+[2]A!B1"));
        assert!(volatile("_xlfn.RANDARRAY(3)") && !volatile("_xlfn._xlws.SORT(A1:A3)"));
    }
}
