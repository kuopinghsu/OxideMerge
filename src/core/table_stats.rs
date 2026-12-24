//! How far apart the numbers of matched records are, column by column. Only pairs of cells that
//! both hold a number are measured; everything left out is counted, by why it was.
use super::decimal::Decimal;
use super::table::Table;
use super::table_match::{MatchedRow, RowState, TableDiff};
use super::table_rules::Verdict;
use serde::{Serialize, Serializer};
use std::cmp::Ordering;

/// The measured differences of one pair of columns.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ColumnStats {
    /// Which of [`TableDiff::columns`].
    #[serde(skip)]
    pub pair: usize,
    /// Pairs of cells that both hold a number: `equal`, `within` and `outside` together.
    pub measured: usize,
    pub equal: usize,
    /// Other numbers, near enough by the rule of the column.
    pub within: usize,
    pub outside: usize,
    /// Pairs of which one cell or both stand for no value.
    pub missing: usize,
    /// Pairs of which a cell should hold a number or a date, and does not.
    pub invalid: usize,
    /// Pairs compared as text.
    pub text: usize,
    /// Of the differences of the measured pairs without their signs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub absolute: Option<Spread>,
    /// The largest difference in percent of the larger number.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub largest_percent: Option<f64>,
    /// The records, from 0, with the largest difference, if there is one.
    #[serde(skip)]
    pub largest_at: Option<[usize; 2]>,
}

fn as_text<S: Serializer>(value: &Decimal, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(value)
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Spread {
    #[serde(serialize_with = "as_text")]
    pub min: Decimal,
    #[serde(serialize_with = "as_text")]
    pub median: Decimal,
    /// To the precision of a binary fraction; the others are exact.
    pub mean: f64,
    #[serde(serialize_with = "as_text")]
    pub max: Decimal,
}

/// The records that no statistics count, as there is no pair to measure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Excluded {
    pub added: usize,
    pub removed: usize,
    pub ambiguous: usize,
}

pub fn excluded(diff: &TableDiff) -> Excluded {
    Excluded {
        added: diff.counts.added,
        removed: diff.counts.removed,
        ambiguous: diff.counts.ambiguous,
    }
}

/// The records of a row that are a pair to measure, not only shown side by side.
pub fn pair(row: &MatchedRow) -> Option<[usize; 2]> {
    let matched = matches!(row.state, RowState::Identical | RowState::Modified) && !row.header;
    matched.then_some([row.records[0]?, row.records[1]?])
}

/// The columns that both sides have and whose rule does not ignore them.
fn measurable(diff: &TableDiff) -> impl Iterator<Item = usize> + '_ {
    let pairs = diff.columns.iter().zip(&diff.rules).enumerate();
    pairs
        .filter(|(_, (columns, rule))| !columns.contains(&None) && !rule.ignores())
        .map(|(at, _)| at)
}

/// Measures the columns one after the other, so that only the differences of one are in memory.
/// Stops, with nothing, once `stop` tells so.
pub fn columns(
    tables: [&Table; 2],
    diff: &TableDiff,
    eq: &dyn Fn(&str, &str) -> bool,
    stop: &dyn Fn() -> bool,
) -> Option<Vec<ColumnStats>> {
    measurable(diff)
        .map(|at| column(tables, diff, at, eq, stop, &mut |_, _, _| {}))
        .collect()
}

/// Some rows next to each other, for one column.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stretch {
    /// Of the rows of the comparison.
    pub rows: std::ops::Range<usize>,
    pub measured: usize,
    pub outside: usize,
    /// The largest difference in them, and in which row.
    pub largest: Option<(Decimal, usize)>,
}

/// Stretches that a column is divided into.
const STRETCHES: usize = 48;

/// The statistics with where in the table the differences are.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Survey {
    pub columns: Vec<ColumnStats>,
    /// For each of `columns`, from the first row to the last.
    pub stretches: Vec<Vec<Stretch>>,
    /// Rows with a number out of its tolerance, in order.
    pub outside: Vec<usize>,
}

pub fn survey(
    tables: [&Table; 2],
    diff: &TableDiff,
    eq: &dyn Fn(&str, &str) -> bool,
    stop: &dyn Fn() -> bool,
) -> Option<Survey> {
    let mut out = Survey::default();
    let long = diff.rows.len().div_ceil(STRETCHES).max(1);
    let mut outside = vec![false; diff.rows.len()];
    for at in measurable(diff) {
        let mut stretches: Vec<Stretch> = (0..diff.rows.len())
            .step_by(long)
            .map(|start| Stretch {
                rows: start..(start + long).min(diff.rows.len()),
                ..Stretch::default()
            })
            .collect();
        let mut note = |row: usize, verdict: Verdict, delta: &Decimal| {
            let part = &mut stretches[row / long];
            part.measured += 1;
            if verdict == Verdict::Outside {
                part.outside += 1;
                outside[row] = true;
            }
            let more = |(most, _): &(Decimal, usize)| delta.cmp_abs(most) == Ordering::Greater;
            if part.largest.as_ref().is_none_or(more) {
                part.largest = Some((delta.abs(), row));
            }
        };
        let stats = column(tables, diff, at, eq, stop, &mut note)?;
        out.columns.push(stats);
        out.stretches.push(stretches);
    }
    let rows = outside.iter().enumerate();
    out.outside = rows.filter(|(_, o)| **o).map(|(row, _)| row).collect();
    Some(out)
}

/// All rows, those with the largest difference in column pair `at` first. Rows that are not
/// measured follow in their order.
pub fn largest_first(
    tables: [&Table; 2],
    diff: &TableDiff,
    at: usize,
    eq: &dyn Fn(&str, &str) -> bool,
    stop: &dyn Fn() -> bool,
) -> Option<Vec<usize>> {
    let mut apart: Vec<(Decimal, usize)> = Vec::new();
    column(tables, diff, at, eq, stop, &mut |row, _, delta| {
        apart.push((delta.abs(), row));
    })?;
    let mut measured = vec![false; diff.rows.len()];
    for (_, row) in &apart {
        measured[*row] = true;
    }
    apart.sort_by(|a, b| b.0.cmp_abs(&a.0));
    let rest = (0..diff.rows.len()).filter(|row| !measured[*row]);
    Some(apart.iter().map(|(_, row)| *row).chain(rest).collect())
}

/// What was measured of a pair of columns, before its differences are put in order.
pub(super) struct Measured {
    pub stats: ColumnStats,
    largest: Decimal,
    /// The differences that are not zero, without their signs.
    pub apart: Vec<Decimal>,
}

impl Measured {
    /// Adds what was measured in other records of the same columns, but for `apart`. The records
    /// of `later` with the largest difference are those that count when `first` tells that they
    /// come before these.
    pub fn add(&mut self, later: Measured, first: impl FnOnce([usize; 2], [usize; 2]) -> bool) {
        let (to, from) = (&mut self.stats, later.stats);
        to.measured += from.measured;
        to.equal += from.equal;
        to.within += from.within;
        to.outside += from.outside;
        to.missing += from.missing;
        to.invalid += from.invalid;
        to.text += from.text;
        to.largest_percent = match (to.largest_percent, from.largest_percent) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        let more = match (from.largest_at, to.largest_at) {
            (Some(new), Some(old)) => match later.largest.cmp_abs(&self.largest) {
                Ordering::Equal => first(new, old),
                order => order == Ordering::Greater,
            },
            (new, _) => new.is_some(),
        };
        if more {
            (self.largest, to.largest_at) = (later.largest, from.largest_at);
        }
    }

    /// The statistics, with `apart` the differences of all records.
    pub fn finish(mut self, apart: Vec<Decimal>) -> ColumnStats {
        self.stats.absolute = spread(self.stats.measured - apart.len(), apart);
        self.stats
    }
}

/// [`columns`] before the differences are put in order, for some of the records.
pub(super) fn measure(
    tables: [&Table; 2],
    diff: &TableDiff,
    eq: &dyn Fn(&str, &str) -> bool,
    stop: &dyn Fn() -> bool,
) -> Option<Vec<Measured>> {
    measurable(diff)
        .map(|at| measured(tables, diff, at, eq, stop, &mut |_, _, _| {}))
        .collect()
}

fn column(
    tables: [&Table; 2],
    diff: &TableDiff,
    at: usize,
    eq: &dyn Fn(&str, &str) -> bool,
    stop: &dyn Fn() -> bool,
    note: &mut dyn FnMut(usize, Verdict, &Decimal),
) -> Option<ColumnStats> {
    let mut measured = measured(tables, diff, at, eq, stop, note)?;
    let apart = std::mem::take(&mut measured.apart);
    Some(measured.finish(apart))
}

fn measured(
    tables: [&Table; 2],
    diff: &TableDiff,
    at: usize,
    eq: &dyn Fn(&str, &str) -> bool,
    stop: &dyn Fn() -> bool,
    note: &mut dyn FnMut(usize, Verdict, &Decimal),
) -> Option<Measured> {
    let mut stats = ColumnStats {
        pair: at,
        measured: 0,
        equal: 0,
        within: 0,
        outside: 0,
        missing: 0,
        invalid: 0,
        text: 0,
        absolute: None,
        largest_percent: None,
        largest_at: None,
    };
    let mut apart: Vec<Decimal> = Vec::new();
    let mut largest = Decimal::default();
    // Where both records have ended, as most have in a sheet that is wide for one cell, it is
    // always the same: two cells with nothing in them.
    let ended = |records: [usize; 2]| {
        (0..2).all(|side| {
            let record = tables[side].records.get(records[side]);
            let column = diff.columns[at][side];
            record.is_some_and(|r| column.is_none_or(|c| c >= r.cells.len()))
        })
    };
    let empty = diff.rules[at].judge("", "", eq);
    for (n, row) in diff.rows.iter().enumerate() {
        if n % 4096 == 0 && stop() {
            return None;
        }
        let Some(records) = pair(row) else { continue };
        if ended(records) && empty.delta.is_none() {
            match empty.no_value {
                true => stats.missing += 1,
                false if empty.verdict == Verdict::Invalid => stats.invalid += 1,
                false => stats.text += 1,
            }
            continue;
        }
        let Some(judged) = diff.judge(tables, records.map(Some), at, eq) else {
            stats.missing += 1;
            continue;
        };
        let Some(delta) = &judged.delta else {
            match judged.verdict {
                Verdict::Missing => stats.missing += 1,
                Verdict::Invalid => stats.invalid += 1,
                // Two cells without a value are equal, and two equal texts may be no numbers.
                Verdict::Equal if judged.no_value => stats.missing += 1,
                _ => stats.text += 1,
            }
            continue;
        };
        stats.measured += 1;
        note(n, judged.verdict, delta);
        match judged.verdict {
            Verdict::Within => stats.within += 1,
            Verdict::Outside => stats.outside += 1,
            _ => stats.equal += 1,
        }
        if let Some(percent) = judged.percent().map(f64::abs) {
            let most = stats.largest_percent.unwrap_or(0.0).max(percent);
            stats.largest_percent = Some(most);
        }
        if delta.cmp_abs(&largest) == Ordering::Greater {
            largest = delta.clone();
            stats.largest_at = Some(records);
        }
        // Most numbers of two measurements that agree are equal: those are only counted.
        if !delta.is_zero() {
            apart.push(delta.abs());
        }
    }
    Some(Measured {
        stats,
        largest,
        apart,
    })
}

/// The spread of `zeros` differences of nothing and the others, `values`, without signs.
fn spread(zeros: usize, mut values: Vec<Decimal>) -> Option<Spread> {
    let count = zeros + values.len();
    if count == 0 {
        return None;
    }
    // In this order the sum is the same however the records are in the table.
    values.sort_unstable_by(Decimal::cmp_abs);
    // The sum with what rounding took from it, so that many small values are not lost.
    let (mut sum, mut lost) = (0.0f64, 0.0f64);
    for value in values.iter().map(Decimal::to_f64) {
        let next = sum + value;
        lost += if sum >= value {
            (sum - next) + value
        } else {
            (value - next) + sum
        };
        sum = next;
    }
    let sum = if sum.is_finite() { sum + lost } else { sum };
    let at = |place: usize| match place.checked_sub(zeros) {
        Some(place) => values[place].clone(),
        None => Decimal::default(),
    };
    let upper = at(count / 2);
    let median = match count % 2 {
        1 => upper,
        _ => midpoint(&at(count / 2 - 1), &upper).unwrap_or(upper),
    };
    Some(Spread {
        min: at(0),
        median,
        mean: sum / count as f64,
        max: at(count - 1),
    })
}

/// Halfway between two numbers of one sign.
fn midpoint(a: &Decimal, b: &Decimal) -> Option<Decimal> {
    // There is no sum, so the negative of one is taken from the other.
    let sum = b.minus(&a.negated())?;
    sum.times(&Decimal::parse("0.5")?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::table_match::{compare_with_stop, Compare, KeyColumn, TableMatch};

    fn table(text: &str) -> Table {
        Table::parse(text.to_owned(), ',').unwrap()
    }

    fn stats(left: &Table, right: &Table, rules: &str) -> (TableDiff, Vec<ColumnStats>) {
        let m = TableMatch {
            header: true,
            keys: vec![KeyColumn::Name("id".into())],
            rules: serde_json::from_str(rules).unwrap(),
            ..TableMatch::default()
        };
        let eq = |a: &str, b: &str| a == b;
        let cmp = Compare {
            key: &|s| s.to_owned(),
            eq: &eq,
        };
        let diff = compare_with_stop(left, right, &m, &cmp, &|_| false).unwrap();
        let stats = columns([left, right], &diff, &eq, &|| false).unwrap();
        (diff, stats)
    }

    #[test]
    fn what_is_measured_and_what_is_left_out_add_up() {
        let left =
            table("id,mm,note\n1,1.0,a\n2,2.0,b\n3,n/a,c\n4,x,d\n5,5,e\n6,6,f\n6,7,g\n8,-1,\n");
        let right = table("id,mm,note\n2,2.05,b\n1,1.5,z\n3,3,c\n4,4,d\n6,1,f\n7,7,h\n8,1\n");
        let rules = r#"[{"column":"mm","as":"number","absolute":0.1,"missing":["n/a"]}]"#;
        let (diff, stats) = stats(&left, &right, rules);
        assert_eq!(
            excluded(&diff),
            Excluded {
                added: 1,
                removed: 1,
                ambiguous: 2
            }
        );
        let mm = &stats[1];
        assert_eq!((mm.measured, mm.equal, mm.within, mm.outside), (3, 0, 1, 2));
        assert_eq!((mm.missing, mm.invalid, mm.text), (1, 1, 0));
        let spread = mm.absolute.as_ref().unwrap();
        assert_eq!(
            [&spread.min, &spread.median, &spread.max].map(|d| d.to_string()),
            ["0.05", "0.5", "2"]
        );
        assert!((spread.mean - 0.85).abs() < 1e-12);
        // Record 8 of the left side is the seventh on the right one.
        assert_eq!(mm.largest_at, Some([8, 7]));
        assert_eq!(mm.largest_percent, Some(200.0));
        // The last record ends before the note on the right side, where the left one is empty.
        let note = &stats[2];
        assert_eq!((note.measured, note.text, note.missing), (0, 5, 0));
        assert_eq!(note.absolute, None);
    }

    #[test]
    fn the_median_and_the_mean_are_those_of_a_plain_calculation() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % 200_001) as i64 - 100_000
        };
        for count in [1usize, 2, 7, 100, 1001] {
            let (mut left, mut right) = ("id,v\n".to_owned(), "id,v\n".to_owned());
            let mut apart = Vec::new();
            for id in 0..count {
                let (a, b) = (next(), next());
                left += &format!("{id},{}\n", a as f64 / 1000.0);
                right += &format!("{id},{}\n", b as f64 / 1000.0);
                apart.push((a - b).abs());
            }
            apart.sort_unstable();
            let (_, stats) = stats(
                &table(&left),
                &table(&right),
                r#"[{"column":"v","as":"number"}]"#,
            );
            let spread = stats[1].absolute.clone().unwrap();
            let middle = apart[(count - 1) / 2] + apart[count / 2];
            assert_eq!(spread.median.to_f64(), middle as f64 / 2000.0);
            assert_eq!(spread.min.to_f64(), apart[0] as f64 / 1000.0);
            assert_eq!(spread.max.to_f64(), apart[count - 1] as f64 / 1000.0);
            let mean = apart.iter().sum::<i64>() as f64 / 1000.0 / count as f64;
            assert!((spread.mean - mean).abs() < 1e-9, "{count}");
        }
    }

    #[test]
    fn a_survey_tells_where_the_differences_are() {
        let (mut left, mut right) = ("id,v\n".to_owned(), "id,v\n".to_owned());
        for id in 0..1000 {
            left += &format!("{id},{id}\n");
            // Record 700 is far off, record 20 a little and record 500 on the left only.
            let more = match id {
                700 => ".9",
                20 => ".2",
                _ => "",
            };
            if id != 500 {
                right += &format!("{id},{id}{more}\n");
            }
        }
        let (left, right) = (table(&left), table(&right));
        let (diff, _) = stats(&left, &right, r#"[{"column":"v","absolute":0.5}]"#);
        let eq = |a: &str, b: &str| a == b;
        let survey = survey([&left, &right], &diff, &eq, &|| false).unwrap();
        assert_eq!(survey.outside, [701]);
        let parts = &survey.stretches[1];
        assert!(parts.len() <= STRETCHES);
        assert_eq!(parts.iter().map(|p| p.measured).sum::<usize>(), 999);
        let far: Vec<_> = parts.iter().filter(|p| p.outside > 0).collect();
        assert_eq!(far.len(), 1);
        assert!(far[0].rows.contains(&701));
        assert_eq!(far[0].largest.as_ref().unwrap().1, 701);
        let order = largest_first([&left, &right], &diff, 1, &eq, &|| false).unwrap();
        assert_eq!(order.len(), diff.rows.len());
        assert_eq!(order[..3], [701, 21, 1]);
        assert_eq!(order[order.len() - 2..], [0, 501]);
    }

    #[test]
    fn measuring_stops_when_asked() {
        let t = table("id,v\n1,2\n");
        let (diff, _) = stats(&t, &t, "[]");
        assert_eq!(columns([&t, &t], &diff, &|a, b| a == b, &|| true), None);
    }
}
