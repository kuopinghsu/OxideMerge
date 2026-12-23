//! Which lines of two long lists are the same ones, in bounded time and room. The lists are taken
//! a window at a time; in a window, lines that both sides have exactly once hold the rest in
//! place, and what lies between them is searched for the fewest changes up to a limit.
use super::spill::Spill;
use super::Progress;
use crate::core::cancel;
use anyhow::Result;
use std::collections::HashMap;
use std::ops::Range;

/// Lines of each side looked at together, at first and at most.
const WINDOW: u64 = 1 << 20;
const WIDEST: u64 = 1 << 23;
/// Changes that the search between two lines held in place may count before it takes the best way
/// found so far.
const MOST_CHANGES: usize = 1024;

/// Lines `left` and `right`, one after the other `len` times, are the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match {
    pub left: u64,
    pub right: u64,
    pub len: u64,
}

#[derive(Debug, Default)]
pub struct Aligned {
    /// In order on both sides.
    pub matches: Vec<Match>,
    /// The way with the fewest changes was searched for to its end. The matches are right in any
    /// case; without this, some lines may be shown as different that have their like nearby.
    pub shortest: bool,
}

impl Aligned {
    fn add(&mut self, left: u64, right: u64, len: u64) {
        if len == 0 {
            return;
        }
        if let Some(last) = self.matches.last_mut() {
            if last.left + last.len == left && last.right + last.len == right {
                last.len += len;
                return;
            }
        }
        self.matches.push(Match { left, right, len });
    }
}

/// Lines up two lists of hashes; equal hashes are taken for equal lines, whatever their lowest
/// bit, which the caller has for itself.
pub fn align(sides: [&mut Spill; 2], progress: &Progress) -> Result<Aligned> {
    let [left, right] = sides;
    windows(left, right, WINDOW, WIDEST, progress)
}

fn windows(
    left: &mut Spill,
    right: &mut Spill,
    first: u64,
    widest: u64,
    progress: &Progress,
) -> Result<Aligned> {
    let mut out = Aligned {
        shortest: true,
        ..Aligned::default()
    };
    let (mut at, mut window) = ([0, 0], first);
    loop {
        cancel::check();
        let before = at[0] + at[1];
        let hashes = |list: &mut Spill, at: u64| -> Result<Vec<u64>> {
            let mut out = list.read(at..at + window)?;
            out.iter_mut().for_each(|hash| *hash |= 1);
            Ok(out)
        };
        let (a, b) = (hashes(left, at[0])?, hashes(right, at[1])?);
        // Whether each side is seen to its end.
        let whole = [
            at[0] + a.len() as u64 == left.len(),
            at[1] + b.len() as u64 == right.len(),
        ];
        let last = whole[0] && whole[1];
        if a.is_empty() || b.is_empty() {
            break;
        }
        // Files that are the same for long stretches are gone through without a search.
        let same = common(&a, &b) as u64;
        if same > 0 && !(last && same < a.len().max(b.len()) as u64) {
            out.add(at[0], at[1], same);
            at = [at[0] + same, at[1] + same];
            progress.add(2 * same);
            if last {
                break;
            }
            continue;
        }
        let mut found = Aligned {
            shortest: true,
            ..Aligned::default()
        };
        between(&a, &b, 0..a.len(), 0..b.len(), &mut found, 0);
        // Near the end of a window a line may have its like behind it: what comes last there is
        // looked at again with the next window.
        let keep = if last {
            found.matches.len()
        } else {
            let sure = |m: &Match| {
                (whole[0] || m.left < a.len() as u64 * 3 / 4)
                    && (whole[1] || m.right < b.len() as u64 * 3 / 4)
            };
            found.matches.iter().take_while(|m| sure(m)).count()
        };
        if keep == 0 && !last && window < widest {
            window *= 2;
            continue;
        }
        out.shortest &= found.shortest;
        for m in &found.matches[..keep] {
            out.add(at[0] + m.left, at[1] + m.right, m.len);
        }
        if last {
            break;
        }
        at = match found.matches[..keep].last() {
            Some(m) => [at[0] + m.left + m.len, at[1] + m.right + m.len],
            None => {
                // Nothing in common in all that is looked at together.
                out.shortest = false;
                let past = |side: usize, len: usize| match whole[side] {
                    true => at[side],
                    false => at[side] + len as u64,
                };
                [past(0, a.len()), past(1, b.len())]
            }
        };
        window = first;
        progress.add(at[0] + at[1] - before);
    }
    Ok(out)
}

fn common(a: &[u64], b: &[u64]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

/// Nesting of lines held in place; deeper, the rest is searched.
const DEEPEST: usize = 32;

/// Finds the matches in `ra` of `a` and `rb` of `b`.
fn between(
    a: &[u64],
    b: &[u64],
    mut ra: Range<usize>,
    mut rb: Range<usize>,
    out: &mut Aligned,
    depth: usize,
) {
    cancel::check();
    let same = common(&a[ra.clone()], &b[rb.clone()]);
    out.add(ra.start as u64, rb.start as u64, same as u64);
    ra.start += same;
    rb.start += same;
    let ends = a[ra.clone()].iter().rev().zip(b[rb.clone()].iter().rev());
    let tail = ends.take_while(|(x, y)| x == y).count();
    ra.end -= tail;
    rb.end -= tail;
    if !ra.is_empty() && !rb.is_empty() {
        let held = if depth < DEEPEST {
            unique(a, b, &ra, &rb)
        } else {
            Vec::new()
        };
        if held.is_empty() {
            search(a, b, &ra, &rb, out);
        } else {
            let mut from = (ra.start, rb.start);
            for (i, j) in held.into_iter().chain([(ra.end, rb.end)]) {
                if (from.0..i).is_empty() || (from.1..j).is_empty() {
                    // Nothing to pair.
                } else {
                    between(a, b, from.0..i, from.1..j, out, depth + 1);
                }
                if i < ra.end {
                    out.add(i as u64, j as u64, 1);
                }
                from = (i + 1, j + 1);
            }
        }
    }
    out.add(ra.end as u64, rb.end as u64, tail as u64);
}

/// Lines that each side has exactly once, as many as keep their order on both.
fn unique(a: &[u64], b: &[u64], ra: &Range<usize>, rb: &Range<usize>) -> Vec<(usize, usize)> {
    const MANY: u32 = u32::MAX;
    let mut seen: HashMap<u64, [u32; 2]> = HashMap::with_capacity(ra.len());
    // Places are counted from 1; 0 is none.
    for (side, (list, range)) in [(a, ra), (b, rb)].into_iter().enumerate() {
        for (at, hash) in list[range.clone()].iter().enumerate() {
            cancel::check_every(at, 1 << 16);
            if side == 1 && !seen.contains_key(hash) {
                continue;
            }
            let place = &mut seen.entry(*hash).or_default()[side];
            *place = if *place == 0 { at as u32 + 1 } else { MANY };
        }
    }
    let single = |n: u32| n != 0 && n != MANY;
    let mut pairs: Vec<(u32, u32)> = seen
        .into_values()
        .filter(|[i, j]| single(*i) && single(*j))
        .map(|[i, j]| (i - 1, j - 1))
        .collect();
    pairs.sort_unstable();
    // The longest run that rises on the right too.
    let mut tails: Vec<usize> = Vec::new();
    let mut before = vec![usize::MAX; pairs.len()];
    for (at, (_, j)) in pairs.iter().enumerate() {
        cancel::check_every(at, 1 << 16);
        let place = tails.partition_point(|&t| pairs[t].1 < *j);
        if place > 0 {
            before[at] = tails[place - 1];
        }
        if place == tails.len() {
            tails.push(at);
        } else {
            tails[place] = at;
        }
    }
    let mut out = Vec::with_capacity(tails.len());
    let mut at = tails.last().copied().unwrap_or(usize::MAX);
    while let Some((i, j)) = pairs.get(at) {
        out.push((ra.start + *i as usize, rb.start + *j as usize));
        at = before[at];
    }
    out.reverse();
    out
}

/// Pairs lines by the fewest changes, leaving out those that only one side has. After
/// [`MOST_CHANGES`] it goes on from the farthest it came.
fn search(a: &[u64], b: &[u64], ra: &Range<usize>, rb: &Range<usize>, out: &mut Aligned) {
    let shared = |list: &[u64], range: &Range<usize>, other: &[u64]| {
        let other: std::collections::HashSet<u64> = other.iter().copied().collect();
        let places = range.clone().filter(|i| other.contains(&list[*i]));
        places.collect::<Vec<usize>>()
    };
    let pa = shared(a, ra, &b[rb.clone()]);
    let pb = shared(b, rb, &a[ra.clone()]);
    let same = |i: usize, j: usize| a[pa[i]] == b[pb[j]];
    let (mut i, mut j) = (0, 0);
    while i < pa.len() && j < pb.len() {
        cancel::check();
        let (n, m) = (pa.len() - i, pb.len() - j);
        // The farthest left line reached on each diagonal (left less right), by changes made.
        let most = MOST_CHANGES.min(n + m);
        let middle = most + 1;
        let mut reach = vec![0usize; 2 * most + 3];
        let mut steps: Vec<Vec<u32>> = Vec::new();
        let mut end = None;
        for d in 0..=most {
            cancel::check_every(d, 64);
            for k in (0..=2 * d).step_by(2).map(|k| k as isize - d as isize) {
                let at = |k: isize| (middle as isize + k) as usize;
                if k > n as isize || -k > m as isize {
                    continue;
                }
                let down =
                    k == -(d as isize) || (k != d as isize && reach[at(k - 1)] < reach[at(k + 1)]);
                let mut x = match d {
                    0 => 0,
                    _ if down => reach[at(k + 1)],
                    _ => reach[at(k - 1)] + 1,
                };
                let mut y = (x as isize - k) as usize;
                if x > n || y > m {
                    // Off the edge: no way through here.
                    reach[at(k)] = x.min(n);
                    continue;
                }
                while x < n && y < m && same(i + x, j + y) {
                    x += 1;
                    y += 1;
                }
                reach[at(k)] = x;
                if x == n && y == m {
                    end = Some((d, k));
                    break;
                }
            }
            steps.push(
                reach[middle - d..=middle + d]
                    .iter()
                    .map(|x| *x as u32)
                    .collect(),
            );
            if end.is_some() {
                break;
            }
        }
        let (d, k) = end.unwrap_or_else(|| {
            out.shortest = false;
            let d = steps.len() - 1;
            let far = (0..=2 * d).step_by(2).map(|k| k as isize - d as isize);
            let reached = |k: &isize| {
                let x = steps[d][(d as isize + k) as usize] as isize;
                let y = x - k;
                (y >= 0 && y <= m as isize && x <= n as isize).then_some(x + y)
            };
            (d, far.max_by_key(|k| reached(k)).unwrap_or(0))
        });
        // Back from there to where it began.
        let mut runs = Vec::new();
        let (mut d, mut k) = (d, k);
        let end_x = steps[d][(d as isize + k) as usize] as usize;
        let (mut x, mut y) = (end_x, (end_x as isize - k) as usize);
        let stop = (x, y);
        while d > 0 {
            let reach = |k: isize| {
                let at = d as isize - 1 + k;
                let row = &steps[d - 1];
                row.get(usize::try_from(at).unwrap_or(usize::MAX))
                    .copied()
                    .unwrap_or(0) as usize
            };
            let down = k == -(d as isize) || (k != d as isize && reach(k - 1) < reach(k + 1));
            let from = if down { k + 1 } else { k - 1 };
            let start = if down { reach(from) } else { reach(from) + 1 };
            let len = x.saturating_sub(start);
            runs.push((x - len, y - len, len));
            (x, k, d) = (if down { x - len } else { x - len - 1 }, from, d - 1);
            y = (x as isize - k) as usize;
        }
        runs.push((0, 0, x));
        for (x, y, len) in runs.into_iter().rev() {
            for n in 0..len {
                out.add(pa[i + x + n] as u64, pb[j + y + n] as u64, 1);
            }
        }
        if stop == (0, 0) {
            // Nothing matched near here at all.
            break;
        }
        i += stop.0;
        j += stop.1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    fn run(a: &[u64], b: &[u64], first: u64, widest: u64) -> Aligned {
        let spill = |list: &[u64]| {
            let mut out = Spill::new();
            // Without the bit that does not count.
            list.iter().for_each(|v| out.push(v << 1).unwrap());
            out
        };
        let out = windows(
            &mut spill(a),
            &mut spill(b),
            first,
            widest,
            &Progress::default(),
        );
        let out = out.unwrap();
        let mut at = (0, 0);
        for m in &out.matches {
            assert!(
                m.len > 0 && m.left >= at.0 && m.right >= at.1,
                "{m:?} {at:?}"
            );
            at = (m.left + m.len, m.right + m.len);
            let (l, r) = (m.left as usize, m.right as usize);
            let len = m.len as usize;
            assert_eq!(a[l..l + len], b[r..r + len]);
        }
        assert!(at.0 as usize <= a.len() && at.1 as usize <= b.len());
        out
    }

    fn matched(out: &Aligned) -> u64 {
        out.matches.iter().map(|m| m.len).sum()
    }

    /// The most lines that can be matched, by trying all.
    fn longest(a: &[u64], b: &[u64]) -> u64 {
        let mut row = vec![0; b.len() + 1];
        for x in a {
            let mut before = 0;
            for (j, y) in b.iter().enumerate() {
                let here = row[j + 1];
                row[j + 1] = if x == y { before + 1 } else { here.max(row[j]) };
                before = here;
            }
        }
        row[b.len()]
    }

    #[test]
    fn the_search_finds_the_most_matches_and_no_wrong_ones() {
        let mut seed = 7;
        for round in 0..3000 {
            let alphabet = 1 + next(&mut seed) % 6;
            let mut list = |most: u64| -> Vec<u64> {
                let len = next(&mut seed) % most;
                (0..len).map(|_| next(&mut seed) % alphabet).collect()
            };
            let (a, b) = (list(25), list(25));
            let mut out = Aligned {
                shortest: true,
                ..Aligned::default()
            };
            search(&a, &b, &(0..a.len()), &(0..b.len()), &mut out);
            assert!(out.shortest);
            assert_eq!(matched(&out), longest(&a, &b), "{round}: {a:?} {b:?}");
            run(&a, &b, 1000, 1000);
        }
    }

    #[test]
    fn small_windows_still_find_edits_insertions_and_removals() {
        let mut seed = 99;
        for round in 0..200 {
            let a: Vec<u64> = (0..2000).map(|_| next(&mut seed)).collect();
            let mut b = a.clone();
            for _ in 0..10 {
                let at = (next(&mut seed) % b.len() as u64) as usize;
                match next(&mut seed) % 3 {
                    0 => b[at] = next(&mut seed),
                    1 => drop(b.splice(at..at, (0..30).map(|i| i + (round << 32)))),
                    _ => drop(b.drain(at..(at + 20).min(b.len()))),
                }
            }
            let out = run(&a, &b, 128, 4096);
            assert!(
                matched(&out) >= 2000 - 10 * 21 - 10,
                "{round}: {}",
                matched(&out)
            );
        }
    }

    #[test]
    fn lists_with_nothing_or_only_repeats_in_common_end_soon() {
        let started = std::time::Instant::now();
        let a: Vec<u64> = (0..300_000).collect();
        let b: Vec<u64> = (1_000_000..1_300_000).collect();
        let out = run(&a, &b, WINDOW, WIDEST);
        assert!(out.matches.is_empty() && out.shortest);
        // Not even with windows that never have anything in common.
        assert!(!run(&a, &b, 1000, 2000).shortest);

        let mut seed = 3;
        let a: Vec<u64> = (0..20_000).map(|_| next(&mut seed) % 50).collect();
        let b: Vec<u64> = (0..20_000).map(|_| next(&mut seed) % 50).collect();
        let out = run(&a, &b, WINDOW, WIDEST);
        assert!(!out.shortest && matched(&out) > 4_000, "{}", matched(&out));

        let a = vec![5; 200_000];
        let mut b = a.clone();
        b.extend([5; 1000]);
        b[70_000] = 6;
        let out = run(&a, &b, WINDOW, WIDEST);
        assert!(matched(&out) >= 199_000);
        assert!(started.elapsed() < std::time::Duration::from_secs(60));
    }
}
