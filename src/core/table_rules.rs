//! Rules for single columns of a table: which count, how far apart two values may be, in which
//! unit, how many decimals or which date format they have, and what stands for no value. They
//! decide on exact decimal numbers and change what is reported, never the files.
use super::decimal::{Decimal, Tolerance};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Number;

/// Decimals that a value may be rounded to.
const MAX_ROUND: u32 = 100;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// As text under the compare options, or else as numbers.
    #[default]
    Auto,
    /// As text under the compare options, without a tolerance.
    Text,
    /// As numbers: a cell that has none is reported as invalid.
    Number,
    /// As moments, in the formats of `dates`; `absolute` is in seconds.
    Date,
    /// Not at all.
    Ignore,
}

/// How the cells of one column are compared.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColumnRule {
    /// The name of the column on the left side, `#3` for the third column, or `*` for all.
    pub column: String,
    #[serde(default, rename = "as")]
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absolute: Option<Number>,
    /// Of the larger of the two numbers without their signs: `0.01` is one percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative: Option<Number>,
    /// Both values are rounded to so many decimals first, halves away from zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<u32>,
    /// What the left and the right values are multiplied with first, to have one unit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<[Number; 2]>,
    /// The unit that both have then, for reports.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unit: String,
    /// Cells that stand for no value, such as `n/a`. An empty cell is one if `""` is here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
    /// The formats of the left and the right dates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dates: Option<[DateFormat; 2]>,
}

/// `YYYY`, `MM`, `DD`, `hh`, `mm`, `ss` and `Z` (an offset such as `+02:00`, or `Z`) stand for the
/// parts of a date; all else stands for itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DateFormat {
    pub format: String,
    /// The offset from UTC of dates that have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<String>,
}

/// What a comparison of two cells found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// The same text or value.
    Equal,
    /// Other values, near enough.
    Within,
    Outside,
    /// Other texts, that are not both numbers.
    Different,
    /// One side has no value; two sides without one are equal.
    Missing,
    /// A cell of a column of numbers or dates that holds none; `Equal` when both are the same.
    Invalid,
    Ignored,
}

impl Verdict {
    pub fn same(self) -> bool {
        matches!(self, Verdict::Equal | Verdict::Within | Verdict::Ignored)
    }
}

/// Two cells side by side.
#[derive(Clone, Debug, PartialEq)]
pub struct Judged {
    pub verdict: Verdict,
    /// The two numbers as they were compared, scaled and rounded; not those of dates, of which
    /// no fraction can be told.
    pub values: Option<[Decimal; 2]>,
    /// The right one less the left one.
    pub delta: Option<Decimal>,
    /// Neither cell has a value.
    pub no_value: bool,
}

impl Judged {
    fn new(verdict: Verdict) -> Judged {
        Judged {
            verdict,
            values: None,
            delta: None,
            no_value: false,
        }
    }

    /// The difference in percent of the larger number without its sign.
    pub fn percent(&self) -> Option<f64> {
        let [a, b] = self.values.as_ref()?;
        let delta = self.delta.as_ref()?;
        let most = if a.cmp_abs(b).is_lt() { b } else { a };
        if delta.is_zero() {
            return Some(0.0);
        }
        Some(100.0 * delta.to_f64() / most.to_f64().abs()).filter(|p| p.is_finite())
    }
}

/// A rule ready to use.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Compiled {
    pub unit: String,
    kind: Kind,
    pub tolerance: Tolerance,
    round: Option<u32>,
    scale: [Option<Decimal>; 2],
    missing: Vec<String>,
    dates: Option<[Pattern; 2]>,
}

fn decimal(number: &Number, what: &str) -> Result<Decimal> {
    let parsed = Decimal::parse(&number.to_string());
    parsed.with_context(|| format!("{what} {number} is not a number that can be used"))
}

impl ColumnRule {
    pub fn compile(&self) -> Result<Compiled> {
        let compile = || -> Result<Compiled> {
            let limit = |number: &Option<Number>, what| -> Result<Option<Decimal>> {
                let Some(number) = number else {
                    return Ok(None);
                };
                let limit = decimal(number, what)?;
                ensure!(!limit.is_negative(), "{what} {number} is negative");
                Ok(Some(limit))
            };
            ensure!(!self.column.trim().is_empty(), "it names no column");
            ensure!(
                self.round.is_none_or(|places| places <= MAX_ROUND),
                "\"round\" is at most {MAX_ROUND}"
            );
            let mut scale = [None, None];
            for (out, factor) in scale.iter_mut().zip(self.scale.iter().flatten()) {
                let factor = decimal(factor, "scale")?;
                ensure!(!factor.is_zero(), "a scale of 0 makes all values equal");
                *out = Some(factor);
            }
            let dates = match (&self.dates, self.kind) {
                (Some([a, b]), Kind::Date) => Some([Pattern::new(a)?, Pattern::new(b)?]),
                (None, Kind::Date) => bail!("dates need \"dates\", the format of each side"),
                (Some(_), _) => bail!("\"dates\" goes with \"as\": \"date\""),
                (None, _) => None,
            };
            let numeric = self.absolute.is_some()
                || self.relative.is_some()
                || self.round.is_some()
                || self.scale.is_some();
            ensure!(
                !numeric || !matches!(self.kind, Kind::Text | Kind::Ignore),
                "a column compared as text, or not at all, has no tolerance, round or scale"
            );
            ensure!(
                self.kind != Kind::Date
                    || (self.relative.is_none() && self.round.is_none() && self.scale.is_none()),
                "dates take \"absolute\" only, in seconds"
            );
            Ok(Compiled {
                unit: self.unit.clone(),
                kind: self.kind,
                tolerance: Tolerance {
                    absolute: limit(&self.absolute, "absolute")?,
                    relative: limit(&self.relative, "relative")?,
                },
                round: self.round,
                scale,
                missing: self.missing.iter().map(|m| m.trim().to_owned()).collect(),
                dates,
            })
        };
        compile().with_context(|| format!("Rule for column {:?}", self.column))
    }
}

impl Compiled {
    /// All columns without a rule of their own: as text, or as numbers so far apart.
    pub fn plain(tolerance: Tolerance) -> Compiled {
        Compiled {
            tolerance,
            ..Compiled::default()
        }
    }

    pub fn ignores(&self) -> bool {
        self.kind == Kind::Ignore
    }

    /// Whether the cells are the same only as text.
    pub fn as_text(&self) -> bool {
        self.missing.is_empty() && self.dates.is_none() && self.number_as_text()
    }

    /// Whether nothing is said of numbers.
    fn number_as_text(&self) -> bool {
        let plain = self.tolerance.is_none() && self.round.is_none() && self.scale == [None, None];
        self.kind == Kind::Text || self.kind == Kind::Auto && plain
    }

    fn number(&self, cell: &str, side: usize) -> Option<Decimal> {
        let mut number = match &self.dates {
            Some(patterns) => patterns[side].seconds(cell.trim())?,
            None => Decimal::parse(cell.trim())?,
        };
        if let Some(factor) = &self.scale[side] {
            number = number.times(factor)?;
        }
        match self.round {
            Some(places) => Some(number.rounded(places)),
            None => Some(number),
        }
    }

    /// Whether the cells are the same: [`Self::judge`], as fast as it can be told.
    pub fn same(&self, a: &str, b: &str, eq: &dyn Fn(&str, &str) -> bool) -> bool {
        let plain = self.scale == [None, None] && self.dates.is_none() && self.missing.is_empty();
        match self.kind {
            Kind::Ignore => true,
            _ if plain && eq(a, b) => true,
            Kind::Auto if plain && self.tolerance.is_none() && self.round.is_none() => false,
            _ => self.judge(a, b, eq).verdict.same(),
        }
    }

    /// Compares the left cell `a` with the right cell `b`; `eq` compares two texts.
    pub fn judge(&self, a: &str, b: &str, eq: &dyn Fn(&str, &str) -> bool) -> Judged {
        if self.kind == Kind::Ignore {
            return Judged::new(Verdict::Ignored);
        }
        let none = [a, b].map(|cell| self.missing.iter().any(|m| m == cell.trim()));
        match none {
            [true, true] => {
                return Judged {
                    no_value: true,
                    ..Judged::new(Verdict::Equal)
                }
            }
            [false, false] => {}
            _ => return Judged::new(Verdict::Missing),
        }
        let texts = |other| if eq(a, b) { Verdict::Equal } else { other };
        if self.kind == Kind::Text {
            return Judged::new(texts(Verdict::Different));
        }
        let (Some(x), Some(y)) = (self.number(a, 0), self.number(b, 1)) else {
            return Judged::new(texts(match self.kind {
                Kind::Auto => Verdict::Different,
                _ => Verdict::Invalid,
            }));
        };
        let near = self.tolerance.within(&x, &y);
        // Without anything said of numbers, `1` and `1.0` are two texts.
        let verdict = if self.number_as_text() {
            texts(if x == y {
                Verdict::Different
            } else {
                Verdict::Outside
            })
        } else if x == y {
            Verdict::Equal
        } else if near {
            Verdict::Within
        } else if self.scale == [None, None] && self.dates.is_none() && eq(a, b) {
            // The compare options may take two numbers for the same, as "Ignore numbers" does.
            Verdict::Equal
        } else {
            Verdict::Outside
        };
        Judged {
            verdict,
            delta: y.minus(&x),
            values: self.dates.is_none().then_some([x, y]),
            no_value: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Piece {
    Year,
    Month,
    Day,
    Hour,
    Minute,
    Second,
    Offset,
    Text(char),
}

/// A date format, read into its parts.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Pattern {
    pieces: Vec<Piece>,
    /// Seconds east of UTC.
    offset: i64,
}

impl Pattern {
    fn new(from: &DateFormat) -> Result<Pattern> {
        let mut rest = from.format.as_str();
        let mut pieces = Vec::new();
        const NAMED: [(&str, Piece); 7] = [
            ("YYYY", Piece::Year),
            ("MM", Piece::Month),
            ("DD", Piece::Day),
            ("hh", Piece::Hour),
            ("mm", Piece::Minute),
            ("ss", Piece::Second),
            ("Z", Piece::Offset),
        ];
        while let Some(c) = rest.chars().next() {
            let named = NAMED.iter().find(|(name, _)| rest.starts_with(name));
            let (piece, len) = match named {
                Some((name, piece)) => {
                    let format = &from.format;
                    ensure!(
                        !pieces.contains(piece),
                        "date format {format:?} has {name} twice"
                    );
                    (*piece, name.len())
                }
                None => (Piece::Text(c), c.len_utf8()),
            };
            pieces.push(piece);
            rest = &rest[len..];
        }
        let format = &from.format;
        for (piece, name) in [
            (Piece::Year, "YYYY"),
            (Piece::Month, "MM"),
            (Piece::Day, "DD"),
        ] {
            ensure!(
                pieces.contains(&piece),
                "date format {format:?} has no {name}"
            );
        }
        let offset = match &from.offset {
            Some(text) => match offset(text) {
                Some((seconds, "")) => seconds,
                _ => bail!("{text:?} is no offset from UTC, such as +02:00"),
            },
            None => 0,
        };
        Ok(Pattern { pieces, offset })
    }

    /// The seconds from 1970 to the moment that `text` names, fractions of one included.
    fn seconds(&self, text: &str) -> Option<Decimal> {
        let mut rest = text;
        let (mut year, mut month, mut day) = (0, 0, 0);
        let (mut hour, mut minute, mut second) = (0, 0, 0);
        let mut fraction = "";
        let mut east = self.offset;
        for piece in &self.pieces {
            let mut digits = |count: usize| -> Option<i64> {
                let (number, after) = rest.split_at_checked(count)?;
                rest = after;
                let plain = number.bytes().all(|b| b.is_ascii_digit());
                plain.then(|| number.parse().ok())?
            };
            match piece {
                Piece::Year => year = digits(4)?,
                Piece::Month => month = digits(2)?,
                Piece::Day => day = digits(2)?,
                Piece::Hour => hour = digits(2)?,
                Piece::Minute => minute = digits(2)?,
                Piece::Second => {
                    second = digits(2)?;
                    if let Some(after) = rest.strip_prefix('.') {
                        let count = after.bytes().take_while(u8::is_ascii_digit).count();
                        (fraction, rest) = after.split_at(count);
                    }
                }
                Piece::Offset => (east, rest) = offset(rest)?,
                Piece::Text(c) => rest = rest.strip_prefix(*c)?,
            }
        }
        // A workbook has the time of a date, or its seconds, only where it is not zero: no one
        // format is of all cells of a column.
        let named = |piece| self.pieces.contains(&piece);
        if !rest.is_empty() && !named(Piece::Second) && !named(Piece::Offset) {
            // Two digits after the character `before`.
            fn two(rest: &mut &str, before: char) -> Option<i64> {
                let (number, after) = rest.strip_prefix(before)?.split_at_checked(2)?;
                *rest = after;
                let plain = number.bytes().all(|b| b.is_ascii_digit());
                plain.then(|| number.parse().ok())?
            }
            match (named(Piece::Hour), named(Piece::Minute)) {
                (false, false) => (hour, minute) = (two(&mut rest, ' ')?, two(&mut rest, ':')?),
                (true, true) => {}
                _ => return None,
            }
            if !rest.is_empty() {
                second = two(&mut rest, ':')?;
                if let Some(after) = rest.strip_prefix('.') {
                    let count = after.bytes().take_while(u8::is_ascii_digit).count();
                    (fraction, rest) = after.split_at(count);
                }
            }
        }
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let last = match month {
            2 => 28 + i64::from(leap),
            4 | 6 | 9 | 11 => 30,
            1..=12 => 31,
            _ => return None,
        };
        if !rest.is_empty() || day < 1 || day > last || hour > 23 || minute > 59 || second > 60 {
            return None;
        }
        // Days from the civil date, counting years from March.
        let (y, m) = if month > 2 {
            (year, month - 3)
        } else {
            (year - 1, month + 9)
        };
        let era = y.div_euclid(400);
        let of_era = y.rem_euclid(400);
        let days =
            era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + (153 * m + 2) / 5 + day
                - 1
                - 719_468;
        let whole = days * 86_400 + hour * 3600 + minute * 60 + second - east;
        let whole = Decimal::parse(&whole.to_string())?;
        if fraction.is_empty() {
            return Some(whole);
        }
        // Taken away with its sign turned, as there is no sum.
        whole.minus(&Decimal::parse(&format!("-0.{fraction}"))?)
    }
}

/// The offset from UTC that `text` starts with, in seconds, and what follows it.
fn offset(text: &str) -> Option<(i64, &str)> {
    if let Some(rest) = text.strip_prefix('Z') {
        return Some((0, rest));
    }
    let sign = match text.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let two = |at: usize| -> Option<i64> {
        let digits = text.get(at..at + 2)?;
        let plain = digits.bytes().all(|b| b.is_ascii_digit());
        plain.then(|| digits.parse().ok())?
    };
    let hours = two(1)?;
    let colon = usize::from(text.as_bytes().get(3) == Some(&b':'));
    let minutes = two(3 + colon)?;
    (hours <= 18 && minutes < 60)
        .then(|| (sign * (hours * 3600 + minutes * 60), &text[5 + colon..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(json: &str) -> Compiled {
        let rule: ColumnRule = serde_json::from_str(json).unwrap_or_else(|e| panic!("{json}: {e}"));
        rule.compile().unwrap_or_else(|e| panic!("{json}: {e:#}"))
    }

    fn found(rule: &Compiled, a: &str, b: &str) -> Verdict {
        let eq = |a: &str, b: &str| a == b;
        let judged = rule.judge(a, b, &eq);
        assert_eq!(rule.same(a, b, &eq), judged.verdict.same(), "{a} {b}");
        judged.verdict
    }

    #[test]
    fn tolerances_hold_exactly_at_their_limit() {
        use Verdict::*;
        let absolute = rule(r#"{"column":"a","absolute":0.2}"#);
        // As binary fractions these are more than 0.2 apart.
        assert_eq!(found(&absolute, "0.1", "0.3"), Within);
        assert_eq!(found(&absolute, "0.1", "0.30000000000000000001"), Outside);
        assert_eq!(found(&absolute, "-0.1", "0.1"), Within);
        assert_eq!(found(&absolute, "1", "1.0"), Equal);
        assert_eq!(found(&absolute, "1e400", "1e400"), Equal);
        assert_eq!(found(&absolute, "a", "b"), Different);
        assert_eq!(found(&absolute, "NaN", "0"), Different);
        // One percent of the larger one; nothing but 0 is near 0.
        let relative = rule(r#"{"column":"a","relative":0.01}"#);
        assert_eq!(found(&relative, "99", "100"), Within);
        assert_eq!(found(&relative, "98.99", "100"), Outside);
        assert_eq!(found(&relative, "0", "0.0000001"), Outside);
        assert_eq!(found(&relative, "0", "-0.0"), Equal);
        // Either is enough.
        let both = rule(r#"{"column":"a","absolute":0.5,"relative":0.01}"#);
        assert_eq!(found(&both, "0", "0.5"), Within);
        assert_eq!(found(&both, "1000", "1009"), Within);
        assert_eq!(found(&both, "10", "10.51"), Outside);
    }

    #[test]
    fn units_rounding_missing_values_and_kinds() {
        use Verdict::*;
        let scaled = rule(r#"{"column":"d","as":"number","scale":[1,1000],"unit":"mm"}"#);
        assert_eq!(found(&scaled, "1500", "1.5"), Equal);
        // The same text is another length.
        assert_eq!(found(&scaled, "1", "1"), Outside);
        assert_eq!(found(&scaled, "x", "1"), Invalid);
        assert_eq!(found(&scaled, "x", "x"), Equal);
        let rounded = rule(r#"{"column":"d","round":2}"#);
        assert_eq!(found(&rounded, "0.125", "0.13"), Equal);
        assert_eq!(found(&rounded, "-0.125", "-0.13"), Equal);
        assert_eq!(found(&rounded, "0.124", "0.13"), Outside);
        let missing = rule(r#"{"column":"d","as":"number","missing":["","n/a"]}"#);
        assert_eq!(found(&missing, " ", "n/a"), Equal);
        assert_eq!(found(&missing, "0", ""), Missing);
        let empty = rule(r#"{"column":"d"}"#);
        assert_eq!(found(&empty, "", "0"), Different);
        assert_eq!(found(&empty, "1", "1.0"), Different);
        assert_eq!(found(&empty, "1", "2"), Outside);
        assert_eq!(
            found(&rule(r#"{"column":"d","as":"ignore"}"#), "1", "2"),
            Ignored
        );
        assert_eq!(
            found(&rule(r#"{"column":"d","as":"text"}"#), "1", "1.0"),
            Different
        );
    }

    #[test]
    fn dates_compare_by_their_moment() {
        use Verdict::*;
        let dates = rule(
            r#"{"column":"t","as":"date","absolute":60,"dates":[{"format":"DD.MM.YYYY hh:mm","offset":"+02:00"},{"format":"YYYY-MM-DDThh:mm:ssZ"}]}"#,
        );
        assert_eq!(
            found(&dates, "01.03.2024 01:30", "2024-02-29T23:30:00Z"),
            Equal
        );
        assert_eq!(
            found(&dates, "01.03.2024 01:30", "2024-03-01T00:31:00+01:00"),
            Within
        );
        assert_eq!(
            found(&dates, "01.03.2024 01:30", "2024-02-29T23:31:00.5Z"),
            Outside
        );
        // The same text in two formats is two dates.
        let swapped = rule(
            r#"{"column":"t","as":"date","dates":[{"format":"DD.MM.YYYY"},{"format":"MM.DD.YYYY"}]}"#,
        );
        assert_eq!(found(&swapped, "01.02.2024", "01.02.2024"), Outside);
        assert_eq!(found(&swapped, "01.02.2024", "02.01.2024"), Equal);
        for bad in [
            "29.02.2023 00:00",
            "1.3.2024 01:30",
            "01.03.2024",
            "01.03.2024 24:00",
        ] {
            assert_eq!(found(&dates, bad, "2024-02-29T23:30:00Z"), Invalid, "{bad}");
        }
        let day = Pattern::new(&DateFormat {
            format: "YYYYMMDD".into(),
            offset: None,
        })
        .unwrap();
        assert_eq!(day.seconds("19700101").unwrap().to_string(), "0");
        assert_eq!(day.seconds("20000301").unwrap().to_string(), "951868800");
        assert_eq!(day.seconds("19691231").unwrap().to_string(), "-86400");
    }

    /// The cells of one column of a workbook have a time, or seconds, only where there are any.
    #[test]
    fn a_date_may_have_the_time_that_its_format_does_not_name() {
        let seconds = |format: &str, text: &str| {
            let from = DateFormat {
                format: format.into(),
                offset: None,
            };
            let found = Pattern::new(&from).unwrap().seconds(text);
            found.map(|n| n.to_string())
        };
        for (format, text, found) in [
            ("YYYY-MM-DD", "1970-01-01 06:00", Some("21600")),
            ("YYYY-MM-DD", "1970-01-01 06:00:01.250", Some("21601.25")),
            ("YYYY-MM-DD hh:mm", "1970-01-01 06:00:01", Some("21601")),
            ("YYYY-MM-DD hh:mm", "1970-01-01 06:00:0", None),
            ("YYYY-MM-DD hh:mm", "1970-01-01 06:00 x", None),
            ("YYYY-MM-DD", "1970-01-01 6:00", None),
            ("YYYY-MM-DD", "1970-01-01 06", None),
            ("YYYY-MM-DD", "1970-01-01 25:00", None),
            ("YYYY-MM-DDZ", "1970-01-01Z 06:00", None),
        ] {
            assert_eq!(seconds(format, text).as_deref(), found, "{format} {text}");
        }
    }

    #[test]
    fn rules_that_make_no_sense_are_refused() {
        for (json, says) in [
            (r#"{"column":" "}"#, "no column"),
            (r#"{"column":"a","absolute":-1}"#, "negative"),
            (r#"{"column":"a","round":101}"#, "at most 100"),
            (r#"{"column":"a","scale":[1,0]}"#, "scale of 0"),
            (r#"{"column":"a","as":"text","absolute":1}"#, "no tolerance"),
            (r#"{"column":"a","as":"date"}"#, "the format of each side"),
            (
                r#"{"column":"a","dates":[{"format":"YYYY-MM-DD"},{"format":"YYYY-MM-DD"}]}"#,
                "goes with",
            ),
            (
                r#"{"column":"a","as":"date","dates":[{"format":"YYYY-MM"},{"format":"YYYY-MM-DD"}]}"#,
                "no DD",
            ),
            (
                r#"{"column":"a","as":"date","dates":[{"format":"YYYY-MM-DD MM"},{"format":"YYYY-MM-DD"}]}"#,
                "twice",
            ),
            (
                r#"{"column":"a","as":"date","round":1,"dates":[{"format":"YYYY-MM-DD"},{"format":"YYYY-MM-DD"}]}"#,
                "only",
            ),
        ] {
            let rule: ColumnRule = serde_json::from_str(json).unwrap();
            let e = format!("{:#}", rule.compile().unwrap_err());
            assert!(e.contains(says), "{json}: {e}");
        }
        assert!(serde_json::from_str::<ColumnRule>(r#"{"column":"a","tolerance":1}"#).is_err());
    }
}
