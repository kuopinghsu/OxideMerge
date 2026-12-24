//! Exact decimal numbers, for tolerances: whether `0.3` and `0.1` are at most `0.2` apart is
//! decided by their digits, not by the nearest binary fractions.
use std::cmp::Ordering;

/// Digits that a number may have, and that two numbers may span when one is taken from the
/// other. Numbers past it are compared as they are written, without a tolerance.
const MAX_DIGITS: usize = 10_000;

/// ±`digits` × 10^`exponent`; the default is zero.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Decimal {
    negative: bool,
    /// The most significant first, without zeros at either end; none for zero.
    digits: Vec<u8>,
    exponent: i64,
}

impl Decimal {
    /// Adds this number to `bytes`, for [`Decimal::unpack`].
    pub fn pack(&self, bytes: &mut Vec<u8>) {
        let long = (self.digits.len() as u64) << 1 | u64::from(self.negative);
        bytes.extend(long.to_le_bytes());
        bytes.extend(self.exponent.to_le_bytes());
        bytes.extend(&self.digits);
    }

    /// Takes the next number from the front of `bytes`; nothing after the last.
    pub fn unpack(bytes: &mut &[u8]) -> Option<Decimal> {
        let (long, rest) = bytes.split_first_chunk()?;
        let (exponent, rest) = rest.split_first_chunk()?;
        let long = u64::from_le_bytes(*long);
        let (digits, rest) = rest.split_at_checked((long >> 1) as usize)?;
        *bytes = rest;
        Some(Decimal {
            negative: long & 1 == 1,
            digits: digits.to_vec(),
            exponent: i64::from_le_bytes(*exponent),
        })
    }

    /// Reads `12`, `-0.5`, `.5`, `5.` or `1.5e-3`; no spaces, separators, `inf` or `nan`.
    pub fn parse(text: &str) -> Option<Decimal> {
        let (negative, unsigned) = match text.as_bytes().first()? {
            b'-' => (true, &text[1..]),
            b'+' => (false, &text[1..]),
            _ => (false, text),
        };
        let (mantissa, exponent) = match unsigned.split_once(['e', 'E']) {
            Some((m, e)) => (m, e.parse::<i64>().ok()?),
            None => (unsigned, 0),
        };
        let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let count = whole.len() + fraction.len();
        if count == 0 || count > MAX_DIGITS {
            return None;
        }
        let digits: Vec<u8> = whole.bytes().chain(fraction.bytes()).collect();
        if !digits.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let digits = digits.into_iter().map(|d| d - b'0').collect();
        let exponent = exponent.checked_sub(fraction.len() as i64)?;
        Self::new(negative, digits, exponent)
    }

    fn new(negative: bool, mut digits: Vec<u8>, mut exponent: i64) -> Option<Decimal> {
        while digits.last() == Some(&0) {
            digits.pop();
            exponent = exponent.checked_add(1)?;
        }
        let zeros = digits.iter().take_while(|d| **d == 0).count();
        digits.drain(..zeros);
        let zero = digits.is_empty();
        Some(Decimal {
            negative: negative && !zero,
            digits,
            exponent: if zero { 0 } else { exponent },
        })
    }

    pub fn is_zero(&self) -> bool {
        self.digits.is_empty()
    }

    pub fn is_negative(&self) -> bool {
        self.negative
    }

    pub fn negated(&self) -> Decimal {
        Decimal {
            negative: !self.negative && !self.is_zero(),
            ..self.clone()
        }
    }

    /// It without its sign.
    pub fn abs(&self) -> Decimal {
        Decimal {
            negative: false,
            ..self.clone()
        }
    }

    /// Whether it has no fraction.
    pub fn is_integer(&self) -> bool {
        self.exponent >= 0
    }

    /// The power of ten just above its first digit.
    fn top(&self) -> i64 {
        self.exponent.saturating_add(self.digits.len() as i64)
    }

    /// Compares without the signs.
    pub fn cmp_abs(&self, other: &Decimal) -> Ordering {
        match (self.is_zero(), other.is_zero()) {
            (true, true) => return Ordering::Equal,
            (true, false) => return Ordering::Less,
            (false, true) => return Ordering::Greater,
            _ => {}
        }
        // Neither has zeros at its end, so with one top the longer of two that agree is larger.
        self.top()
            .cmp(&other.top())
            .then_with(|| self.digits.cmp(&other.digits))
    }

    pub fn compare(&self, other: &Decimal) -> Ordering {
        match (self.negative, other.negative) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => self.cmp_abs(other),
            (true, true) => other.cmp_abs(self),
        }
    }

    /// Its digits down to 10^`exponent`, the least significant first.
    fn aligned(&self, exponent: i64) -> Option<Vec<u8>> {
        let zeros = usize::try_from(self.exponent.checked_sub(exponent)?).ok()?;
        if self.is_zero() {
            return Some(Vec::new());
        }
        if zeros + self.digits.len() > MAX_DIGITS {
            return None;
        }
        let mut out = vec![0; zeros];
        out.extend(self.digits.iter().rev());
        Some(out)
    }

    /// `self` − `other`, or nothing when they are too many digits apart.
    pub fn minus(&self, other: &Decimal) -> Option<Decimal> {
        if other.is_zero() {
            return Some(self.clone());
        }
        let turned = other.negated();
        if self.is_zero() {
            return Some(turned);
        }
        let exponent = self.exponent.min(other.exponent);
        let (large, small) = match self.cmp_abs(other) {
            Ordering::Less => (&turned, self),
            _ => (self, &turned),
        };
        let (mut digits, other) = (large.aligned(exponent)?, small.aligned(exponent)?);
        let add = large.negative == small.negative;
        let mut carry = 0;
        for (i, digit) in digits.iter_mut().enumerate() {
            let by = other.get(i).copied().unwrap_or(0) + carry;
            if add {
                let sum = *digit + by;
                (*digit, carry) = (sum % 10, sum / 10);
            } else {
                carry = u8::from(*digit < by);
                *digit = *digit + 10 * carry - by;
            }
        }
        if add && carry > 0 {
            digits.push(carry);
        }
        digits.reverse();
        Self::new(large.negative, digits, exponent)
    }

    pub fn times(&self, other: &Decimal) -> Option<Decimal> {
        // The time is the product of the two lengths.
        if self.digits.len() * other.digits.len() > 4 * MAX_DIGITS {
            return None;
        }
        let mut out = vec![0u32; self.digits.len() + other.digits.len()];
        for (i, a) in self.digits.iter().rev().enumerate() {
            let mut carry = 0;
            for (j, b) in other.digits.iter().rev().enumerate() {
                let sum = out[i + j] + u32::from(*a) * u32::from(*b) + carry;
                out[i + j] = sum % 10;
                carry = sum / 10;
            }
            out[i + other.digits.len()] += carry;
        }
        let digits = out.into_iter().rev().map(|d| d as u8).collect();
        let exponent = self.exponent.checked_add(other.exponent)?;
        Self::new(self.negative != other.negative, digits, exponent)
    }

    /// It with at most `places` decimals, halves away from zero.
    pub fn rounded(&self, places: u32) -> Decimal {
        let last = -i64::from(places);
        if self.exponent >= last {
            return self.clone();
        }
        // The digits that stay, the first of those that go telling whether to round up.
        let kept = usize::try_from(self.top().saturating_sub(last));
        let Ok(kept) = kept else {
            return Decimal::default();
        };
        let up = self.digits.get(kept).is_some_and(|d| *d >= 5);
        let mut digits = self.digits[..kept.min(self.digits.len())].to_vec();
        if up {
            let nines = digits.iter().rev().take_while(|d| **d == 9).count();
            let end = digits.len();
            digits[end - nines..].fill(0);
            match end.checked_sub(nines + 1) {
                Some(at) => digits[at] += 1,
                None => digits.insert(0, 1),
            }
        }
        Self::new(self.negative, digits, last).unwrap_or_else(|| self.clone())
    }

    /// The nearest binary fraction, for showing and for statistics; infinite past its range.
    pub fn to_f64(&self) -> f64 {
        self.to_string().parse().unwrap_or(f64::NAN)
    }

    /// Whether it is a whole multiple of `unit`; nothing when the division is too long.
    pub fn is_multiple_of(&self, unit: &Decimal) -> Option<bool> {
        if unit.is_zero() {
            return None;
        }
        if self.is_zero() {
            return Some(true);
        }
        let exponent = self.exponent.min(unit.exponent);
        let (digits, unit) = (self.aligned(exponent)?, unit.aligned(exponent)?);
        if digits.len() * unit.len() > 100 * MAX_DIGITS {
            return None;
        }
        // Long division, keeping only the rest: the least significant digit first.
        let mut rest: Vec<u8> = Vec::new();
        for digit in digits.iter().rev() {
            rest.insert(0, *digit);
            while rest.last() == Some(&0) {
                rest.pop();
            }
            let reaches = |rest: &[u8]| {
                rest.len()
                    .cmp(&unit.len())
                    .then_with(|| rest.iter().rev().cmp(unit.iter().rev()))
                    != Ordering::Less
            };
            while reaches(&rest) {
                let mut borrow = 0;
                for (i, d) in rest.iter_mut().enumerate() {
                    let by = unit.get(i).copied().unwrap_or(0) + borrow;
                    borrow = u8::from(*d < by);
                    *d = *d + 10 * borrow - by;
                }
                while rest.last() == Some(&0) {
                    rest.pop();
                }
            }
        }
        Some(rest.is_empty())
    }
}

/// Plain digits for numbers of a usual size, else with an exponent.
impl std::fmt::Display for Decimal {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        if self.is_zero() {
            return f.write_str("0");
        }
        if self.negative {
            f.write_str("-")?;
        }
        let digits: String = self.digits.iter().map(|d| char::from(d + b'0')).collect();
        let top = self.top();
        if self.exponent >= 0 && top <= 21 {
            write!(f, "{digits}{}", "0".repeat(self.exponent as usize))
        } else if self.exponent < 0 && top > 0 {
            let (whole, fraction) = digits.split_at(top as usize);
            write!(f, "{whole}.{fraction}")
        } else if self.exponent < 0 && top > -7 {
            write!(f, "0.{}{digits}", "0".repeat(-top as usize))
        } else {
            let (first, rest) = digits.split_at(1);
            let point = if rest.is_empty() { "" } else { "." };
            write!(f, "{first}{point}{rest}e{}", top - 1)
        }
    }
}

/// How far apart two numbers may be and still count as equal: at most `absolute`, or at most
/// `relative` times the larger of the two without their signs. One of the two is enough. Next to
/// zero only `absolute` allows a difference, unless `relative` is 1 or more.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tolerance {
    pub absolute: Option<Decimal>,
    pub relative: Option<Decimal>,
}

impl Tolerance {
    pub fn is_none(&self) -> bool {
        self.absolute.is_none() && self.relative.is_none()
    }

    pub fn within(&self, a: &Decimal, b: &Decimal) -> bool {
        if a == b {
            return true;
        }
        let Some(apart) = a.minus(b) else {
            return false;
        };
        let up_to = |limit: &Decimal| apart.cmp_abs(limit) != Ordering::Greater;
        let larger = if a.cmp_abs(b) == Ordering::Less { b } else { a };
        self.absolute.as_ref().is_some_and(up_to)
            || self
                .relative
                .as_ref()
                .and_then(|r| r.times(larger))
                .is_some_and(|limit| up_to(&limit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        Decimal::parse(text).unwrap_or_else(|| panic!("{text}"))
    }

    fn within(absolute: &str, relative: &str, a: &str, b: &str) -> bool {
        let limit = |s: &str| (!s.is_empty()).then(|| d(s));
        Tolerance {
            absolute: limit(absolute),
            relative: limit(relative),
        }
        .within(&d(a), &d(b))
    }

    #[test]
    fn numbers_are_read_and_written_by_value() {
        for (text, shown) in [
            ("0", "0"),
            ("-0.00", "0"),
            ("+1.50", "1.5"),
            (".5", "0.5"),
            ("5.", "5"),
            ("1e3", "1000"),
            ("12.5E-1", "1.25"),
            ("0.000001", "0.000001"),
            ("1e-9", "1e-9"),
            ("1.25e40", "1.25e40"),
            ("-123456789012345678901", "-123456789012345678901"),
        ] {
            assert_eq!(d(text).to_string(), shown, "{text}");
            assert_eq!(d(&d(text).to_string()), d(text), "{text}");
        }
        for bad in [
            "", "-", ".", "1e", "1e+", "e5", "1_0", " 1", "0x1", "nan", "inf", "1.2.3",
        ] {
            assert_eq!(Decimal::parse(bad), None, "{bad}");
        }
        assert_eq!(Decimal::parse("1e99999999999999999999"), None);
        assert_eq!(Decimal::parse(&"1".repeat(MAX_DIGITS + 1)), None);
    }

    #[test]
    fn rounding_takes_halves_away_from_zero() {
        for (text, places, rounded) in [
            ("1.25", 1, "1.3"),
            ("-1.25", 1, "-1.3"),
            ("1.249999", 1, "1.2"),
            ("9.996", 2, "10"),
            ("999.5", 0, "1000"),
            ("0.5", 0, "1"),
            ("0.49", 0, "0"),
            ("0.05", 0, "0"),
            ("0.004", 1, "0"),
            ("1200", 0, "1200"),
            ("1.5", 3, "1.5"),
            ("0", 2, "0"),
            ("1e-400", 2, "0"),
        ] {
            assert_eq!(d(text).rounded(places).to_string(), rounded, "{text}");
        }
        assert_eq!(d("-0.125").to_f64(), -0.125);
        assert_eq!(d("1e400").to_f64(), f64::INFINITY);
    }

    /// Whole numbers small enough for `i128` give the same results as its arithmetic.
    #[test]
    fn arithmetic_agrees_with_whole_numbers() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            i128::from(seed as i64 >> (seed % 60))
        };
        for _ in 0..20_000 {
            let (a, b) = (next(), next());
            let (x, y) = (d(&a.to_string()), d(&b.to_string()));
            assert_eq!(x.minus(&y), Some(d(&(a - b).to_string())), "{a} - {b}");
            assert_eq!(x.times(&y), Some(d(&(a * b).to_string())), "{a} * {b}");
            assert_eq!(x.compare(&y), a.cmp(&b), "{a} {b}");
            if b != 0 {
                assert_eq!(x.is_multiple_of(&y), Some(a % b == 0), "{a} % {b}");
            }
        }
        assert_eq!(d("0.3").is_multiple_of(&d("0.1")), Some(true));
        assert_eq!(d("0.35").is_multiple_of(&d("0.1")), Some(false));
        assert_eq!(d("1").is_multiple_of(&d("0")), None);
    }

    #[test]
    fn the_limit_itself_is_within_the_tolerance() {
        // In binary, 0.3 - 0.1 is more than 0.2.
        assert!(within("0.2", "", "0.3", "0.1"));
        assert!(!within("0.2", "", "0.3000000000000000000001", "0.1"));
        assert!(within("0.5", "", "-0.25", "0.25"));
        assert!(!within("0", "", "1", "1.0000000001"));
        // 1% of the larger one.
        assert!(within("", "0.01", "100", "99"));
        assert!(!within("", "0.01", "100", "98.999"));
        assert!(within("", "0.01", "-99", "-100"));
        // Nothing is relative to zero.
        assert!(!within("", "0.5", "0", "0.000001"));
        assert!(within("0.001", "0.5", "0", "0.000001"));
        assert!(within("", "", "1.0", "1e0"));
        // Too far apart to write out: never within.
        assert!(!within("1", "0.1", "1e100000", "1"));
        assert!(!within(
            "",
            "0.1",
            "1e9223372036854775000",
            "1e-9223372036854775000"
        ));
    }
}
