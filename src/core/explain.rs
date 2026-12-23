//! Why a difference counts, or does not: which compare options would make two pieces of text
//! the same, which of those in use already do, and how far apart their numbers are.
use super::decimal::Decimal;
use super::diff::{numbers, DiffOptions, Normalizer, WhitespaceMode};

/// The most lines, and bytes, of a side that are looked at.
const MAX_LINES: usize = 2_000;
const MAX_BYTES: usize = 1 << 20;

/// A compare option that leaves something out of the comparison of lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leaves {
    BlankLines,
    SpaceAmount,
    Space,
    Case,
    Numbers,
    Tolerance,
    Filters,
    Substitutions,
    Comments,
    Blocks,
}

impl Leaves {
    pub fn key(self) -> &'static str {
        match self {
            Leaves::BlankLines => "compare.profile_blank",
            Leaves::SpaceAmount => "compare.profile_ws_change",
            Leaves::Space => "compare.profile_ws_all",
            Leaves::Case => "compare.profile_case",
            Leaves::Numbers => "compare.profile_numbers_on",
            Leaves::Tolerance => "explain.tolerance",
            Leaves::Filters => "explain.filters",
            Leaves::Substitutions => "explain.substitutions",
            Leaves::Comments => "compare.profile_comments",
            Leaves::Blocks => "explain.blocks",
        }
    }

    fn is_on(self, opts: &DiffOptions) -> bool {
        match self {
            Leaves::BlankLines => opts.ignore_blank_lines,
            Leaves::SpaceAmount => opts.whitespace == WhitespaceMode::IgnoreChange,
            Leaves::Space => opts.whitespace == WhitespaceMode::IgnoreAll,
            Leaves::Case => opts.ignore_case,
            Leaves::Numbers => opts.ignore_numbers,
            Leaves::Tolerance => opts.numeric_tolerance_enabled,
            Leaves::Filters => opts.line_filters_enabled && !opts.line_filters.is_empty(),
            Leaves::Substitutions => opts.substitutions_enabled && !opts.substitutions.is_empty(),
            Leaves::Comments => opts.ignore_comments,
            Leaves::Blocks => opts.block_filters_enabled && !opts.block_filters.is_empty(),
        }
    }

    fn set(self, opts: &mut DiffOptions, on: bool) {
        let whitespace = |mode| if on { mode } else { WhitespaceMode::Compare };
        match self {
            Leaves::BlankLines => opts.ignore_blank_lines = on,
            Leaves::SpaceAmount => opts.whitespace = whitespace(WhitespaceMode::IgnoreChange),
            Leaves::Space => opts.whitespace = whitespace(WhitespaceMode::IgnoreAll),
            Leaves::Case => opts.ignore_case = on,
            Leaves::Numbers => opts.ignore_numbers = on,
            Leaves::Tolerance => opts.numeric_tolerance_enabled = on,
            Leaves::Filters => opts.line_filters_enabled = on,
            Leaves::Substitutions => opts.substitutions_enabled = on,
            Leaves::Comments => opts.ignore_comments = on,
            Leaves::Blocks => opts.block_filters_enabled = on,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reasons {
    /// The lines have the same characters: only their ends or the format of the file differ.
    pub same_text: bool,
    /// For lines that do not count: the options in use that leave them out.
    pub left_out_by: Vec<Leaves>,
    /// For lines that count: the fewest options that would leave them out, if any would.
    pub same_with: Vec<Leaves>,
    /// The first lines that differ, as they are compared, where the options change them.
    pub compared_as: Option<[String; 2]>,
    /// The largest difference between two numbers, where nothing but numbers differs.
    pub largest_step: Option<Decimal>,
}

/// Whether the lines are the same under `opts`, line by line.
fn same(a: &[String], b: &[String], opts: &DiffOptions) -> bool {
    let compare = Normalizer::new(opts);
    let mut a = a.iter().filter(|l| !compare.is_ignorable(l));
    let mut b = b.iter().filter(|l| !compare.is_ignorable(l));
    loop {
        match (a.next(), b.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) if compare.close(x, y) => {}
            _ => return false,
        }
    }
}

/// The options of `of` that are needed to have the lines the same, when all of them do.
fn needed(a: &[String], b: &[String], base: &DiffOptions, of: &[Leaves]) -> Vec<Leaves> {
    let mut opts = base.clone();
    for option in of {
        option.set(&mut opts, true);
    }
    if !same(a, b, &opts) {
        return Vec::new();
    }
    let mut kept = of.to_vec();
    for &option in of {
        let mut without = opts.clone();
        option.set(&mut without, false);
        if same(a, b, &without) {
            opts = without;
            kept.retain(|o| *o != option);
        }
    }
    kept
}

/// The largest difference between the numbers of two lines that are the same but for them.
fn step(a: &str, b: &str) -> Option<Decimal> {
    let rest = |line: &str| {
        let mut out = String::new();
        let mut from = 0;
        for number in numbers(line) {
            out.push_str(&line[from..number.start()]);
            out.push('0');
            from = number.end();
        }
        out.push_str(&line[from..]);
        out
    };
    if rest(a) != rest(b) {
        return None;
    }
    let mut most: Option<Decimal> = None;
    for (x, y) in numbers(a).zip(numbers(b)) {
        let apart = Decimal::parse(y.as_str())?
            .minus(&Decimal::parse(x.as_str())?)?
            .abs();
        if most.as_ref().is_none_or(|m| apart.cmp_abs(m).is_gt()) {
            most = Some(apart);
        }
    }
    most
}

/// Why the lines `a` and `b` differ, or with `ignored`, why that does not count. Nothing for
/// lines too many or too long to look at while the window waits.
pub fn lines(a: &[String], b: &[String], opts: &DiffOptions, ignored: bool) -> Option<Reasons> {
    let too_much = |side: &[String]| {
        side.len() > MAX_LINES || side.iter().map(String::len).sum::<usize>() > MAX_BYTES
    };
    if too_much(a) || too_much(b) {
        return None;
    }
    let mut out = Reasons::default();
    if a == b {
        out.same_text = true;
        return Some(out);
    }
    use Leaves::*;
    if ignored {
        let by_line = [
            BlankLines,
            SpaceAmount,
            Space,
            Case,
            Numbers,
            Tolerance,
            Filters,
            Substitutions,
        ];
        let on: Vec<Leaves> = by_line.into_iter().filter(|o| o.is_on(opts)).collect();
        out.left_out_by = needed(a, b, opts, &on);
        if out.left_out_by.is_empty() {
            // These go by what is around the lines, which is not known here.
            out.left_out_by = [Comments, Blocks]
                .into_iter()
                .filter(|o| o.is_on(opts))
                .collect();
        }
    } else {
        // The mildest option for white space that is enough.
        let others = [Numbers, Case, BlankLines];
        // With all white space left out, how much there is of it does not matter.
        let milder = (!Space.is_on(opts)).then_some(SpaceAmount);
        for space in milder.into_iter().chain([Space]) {
            let tried: Vec<Leaves> = others.into_iter().chain([space]).collect();
            let found = needed(a, b, opts, &tried);
            if !found.is_empty() {
                out.same_with = found.into_iter().filter(|o| !o.is_on(opts)).collect();
                break;
            }
        }
        let compare = Normalizer::new(opts);
        let differing = a.iter().zip(b).find(|(x, y)| !compare.close(x, y));
        if let Some((x, y)) = differing {
            let keys = [compare.key(x), compare.key(y)];
            if *keys[0] != **x || *keys[1] != **y {
                out.compared_as = Some(keys.map(|k| k.into_owned()));
            }
        }
    }
    if a.len() == b.len() {
        let mut most: Option<Decimal> = None;
        for (x, y) in a.iter().zip(b).filter(|(x, y)| x != y) {
            let Some(apart) = step(x, y) else {
                return Some(out);
            };
            if most.as_ref().is_none_or(|m| apart.cmp_abs(m).is_gt()) {
                most = Some(apart);
            }
        }
        out.largest_step = most;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Leaves::*;

    fn of(a: &str, b: &str, opts: &DiffOptions, ignored: bool) -> Reasons {
        let split = |s: &str| s.lines().map(str::to_owned).collect::<Vec<_>>();
        lines(&split(a), &split(b), opts, ignored).unwrap()
    }

    #[test]
    fn the_fewest_options_that_would_make_lines_the_same_are_named() {
        let opts = DiffOptions::default();
        let with = |a, b| of(a, b, &opts, false).same_with;
        assert_eq!(with("Hello", "hello"), [Case]);
        assert_eq!(with("a  b", "a b"), [SpaceAmount]);
        assert_eq!(with("a b", "ab"), [Space]);
        assert_eq!(with("one\n\ntwo", "one\ntwo"), [BlankLines]);
        assert_eq!(with("x = 10", "x = 12"), [Numbers]);
        assert_eq!(with("Total  1", "total 1"), [Case, SpaceAmount]);
        assert_eq!(with("one", "two"), []);
        // An option that is on already is not proposed.
        let spaces = DiffOptions {
            whitespace: WhitespaceMode::IgnoreAll,
            ..Default::default()
        };
        assert_eq!(of("A b", "ab", &spaces, false).same_with, [Case]);
        assert_eq!(of("A  b", "a b", &spaces, false).same_with, [Case]);
    }

    #[test]
    fn a_difference_that_does_not_count_names_the_options_that_leave_it_out() {
        let opts = DiffOptions {
            ignore_case: true,
            ignore_blank_lines: true,
            ignore_comments: true,
            ..Default::default()
        };
        assert_eq!(of("Hello", "hello", &opts, true).left_out_by, [Case]);
        assert_eq!(of("", "", &opts, true).left_out_by, []);
        assert_eq!(of("\n", "", &opts, true).left_out_by, [BlankLines]);
        // No option for lines explains it, so what is around them does.
        assert_eq!(of("// a", "// b", &opts, true).left_out_by, [Comments]);
        let close = DiffOptions {
            numeric_tolerance_enabled: true,
            numeric_tolerance: 0.5,
            ..Default::default()
        };
        let reasons = of("v 1.25", "v 1.5", &close, true);
        assert_eq!(reasons.left_out_by, [Tolerance]);
        assert_eq!(reasons.largest_step.unwrap().to_string(), "0.25");
    }

    #[test]
    fn compared_text_and_number_steps_are_told() {
        let opts = DiffOptions {
            ignore_case: true,
            ..Default::default()
        };
        let reasons = of("SAME\nSize 10 mm", "same\nsize 12 MM", &opts, false);
        assert_eq!(
            reasons.compared_as,
            Some(["size 10 mm".into(), "size 12 mm".into()])
        );
        // The case differs too, so the numbers are not all there is.
        assert_eq!(reasons.largest_step, None);
        let plain = DiffOptions::default();
        let reasons = of("a 1 b 20\nc", "a 4 b 18\nc", &plain, false);
        assert_eq!(reasons.largest_step.unwrap().to_string(), "3");
        assert_eq!(reasons.compared_as, None);
        assert!(of("same", "same", &plain, false).same_text);
        let long = vec![String::from("x"); MAX_LINES + 1];
        assert_eq!(lines(&long, &[], &plain, false), None);
    }
}
