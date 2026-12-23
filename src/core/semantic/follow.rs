//! Finds the changes of one report in the next one, after a file was edited or a change was copied.

use super::three_way::MergeEntry;
use super::{segments, write, Change};
use std::collections::{HashMap, VecDeque};

/// A change as the two outer files have it: a copy changes neither its path nor what is there,
/// unless it is in a list that got shorter or longer.
#[derive(Clone, PartialEq)]
pub struct Seen<'a> {
    pub path: &'a str,
    /// The structure of the values on each side: none where there is none.
    values: [Vec<&'a str>; 2],
}

impl<'a> Seen<'a> {
    pub fn change(change: &'a Change) -> Seen<'a> {
        Seen {
            path: &change.path,
            values: change
                .prints
                .each_ref()
                .map(|p| p.as_deref().into_iter().collect()),
        }
    }

    pub fn entry(entry: &'a MergeEntry) -> Seen<'a> {
        // A side that changed nothing has what the middle has.
        let value = |own: &'a [Change], other: &'a [Change]| {
            let (changes, n) = if own.is_empty() { (other, 0) } else { (own, 1) };
            let prints = changes.iter().map(|c| c.prints[n].as_deref());
            prints.flatten().collect()
        };
        let (left, right) = (&entry.left, &entry.right);
        let mut values: [Vec<&str>; 2] = [value(left, right), value(right, left)];
        if values.iter().all(Vec::is_empty) {
            // Both removed it: then it is told from others by what it was.
            let was = left.iter().filter_map(|c| c.prints[0].as_deref());
            values[0].extend(was);
        }
        Seen {
            path: &entry.path,
            values,
        }
    }

    fn in_a_list(&self) -> bool {
        let steps = segments(self.path);
        steps.iter().any(|step| write::position(step).is_some())
    }

    /// Whether `other`, which has the same path, is certainly the same change.
    fn same(&self, other: &Seen) -> bool {
        self.values == other.values || !self.in_a_list()
    }

    /// Whether `other`, which has the same path in a list, can be the same change: one side has
    /// the same there, or still nothing.
    fn alike(&self, other: &Seen) -> bool {
        let mut sides = self.values.iter().zip(&other.values);
        sides.any(|(a, b)| a == b || a.iter().any(|value| b.contains(value)))
    }

    /// The path without the places in lists.
    fn outline(&self) -> String {
        let names = segments(self.path).into_iter();
        let names = names.map(|step| write::position(step).map_or(step, |(prefix, _)| prefix));
        names.collect::<Vec<_>>().join("\0")
    }
}

/// Which change of `new` each one of `old` is, if it is still there.
pub fn follow(old: &[Seen], new: &[Seen]) -> Vec<Option<usize>> {
    let mut found = vec![None; old.len()];
    let mut taken = vec![false; new.len()];
    let mut at: HashMap<&str, Vec<usize>> = HashMap::new();
    for (n, seen) in new.iter().enumerate() {
        at.entry(seen.path).or_default().push(n);
    }
    type Found = [Option<usize>];
    let in_place = |found: &mut Found, taken: &mut [bool], is: fn(&Seen, &Seen) -> bool| {
        for (seen, found) in old.iter().zip(found).filter(|(_, n)| n.is_none()) {
            let mut places = at.get(seen.path).into_iter().flatten().copied();
            *found = places.find(|&n| !taken[n] && is(seen, &new[n]));
            if let Some(n) = *found {
                taken[n] = true;
            }
        }
    };
    in_place(&mut found, &mut taken, |a, b| a.same(b));
    // Then the same change at another place of its list, before one that is only like it.
    let mut others: HashMap<(String, &[Vec<&str>; 2]), VecDeque<usize>> = HashMap::new();
    for (n, seen) in new.iter().enumerate().filter(|(n, _)| !taken[*n]) {
        let others = others.entry((seen.outline(), &seen.values)).or_default();
        others.push_back(n);
    }
    for (seen, found) in old.iter().zip(&mut found).filter(|(_, n)| n.is_none()) {
        let others = others.get_mut(&(seen.outline(), &seen.values));
        *found = others.and_then(VecDeque::pop_front);
        if let Some(n) = *found {
            taken[n] = true;
        }
    }
    in_place(&mut found, &mut taken, |a, b| a.alike(b));
    found
}

/// Where the next one is after change `i` is gone, when [`follow`] gave `found`: after all those
/// before it that are left. Ones that are alike can have changed places.
pub fn after(found: &[Option<usize>], i: usize) -> usize {
    let before = found.iter().take(i).flatten().max();
    before.map_or(0, |n| n + 1)
}

#[cfg(test)]
mod tests {
    use super::super::{compare_with, three_way::compare_three, Format, Options};
    use super::*;

    fn keyed() -> Options {
        Options {
            array_key: Some("id".into()),
            ..Options::default()
        }
    }

    /// The changes from `left` to the texts, and where those of the first one are in the second.
    fn followed(left: &str, rights: [&str; 2]) -> Vec<Option<usize>> {
        let reports = rights.map(|right| compare_with(left, right, Format::Json, &keyed()));
        let [old, new] = reports
            .each_ref()
            .map(|report| report.changes.iter().map(Seen::change).collect::<Vec<_>>());
        follow(&old, &new)
    }

    #[test]
    fn changes_are_found_again_after_others_are_gone() {
        let members = r#"{"a":0,"b":0,"c":0,"d":0}"#;
        let all = r#"{"a":1,"b":1,"c":1,"d":1}"#;
        let some = r#"{"a":0,"b":1,"c":0,"d":2}"#;
        let found = [None, Some(0), None, Some(1)];
        assert_eq!(followed(members, [all, some]), found);
        // Elements move up when one before them is gone, but no other one is taken for it.
        let list = |ids: &[u32]| {
            let items = ids.iter().map(|id| format!(r#"{{"id":{id}}}"#));
            format!(r#"{{"u":[{}]}}"#, items.collect::<Vec<_>>().join(","))
        };
        let (one, four) = (list(&[1, 9]), list(&[1, 2, 3, 4, 9]));
        let found = followed(&one, [&four, &list(&[1, 3, 4, 9])]);
        assert_eq!(found, [None, Some(0), Some(1)]);
        let found = followed(&one, [&four, &list(&[1, 2, 4, 9])]);
        assert_eq!(found, [Some(0), None, Some(1)]);
        // The same edit in two elements: the one that is gone is not the other one.
        let list = |values: [u32; 2]| {
            let [a, b] = values;
            format!(r#"{{"u":[{{"id":1,"n":{a}}},{{"id":2,"n":{b}}}]}}"#)
        };
        let found = followed(&list([0, 0]), [&list([1, 1]), &list([0, 1])]);
        assert_eq!(found, [None, Some(0)]);
        // One value in common, at the place that another one has now, does not make them the same.
        let list = |items: &[[u32; 2]]| {
            let items = items
                .iter()
                .map(|[id, n]| format!(r#"{{"id":{id},"n":{n}}}"#));
            format!(r#"{{"u":[{}]}}"#, items.collect::<Vec<_>>().join(","))
        };
        let left = list(&[[1, 0], [2, 0], [3, 0], [4, 0]]);
        let right = list(&[[2, 5], [3, 6], [4, 7]]);
        let copied = list(&[[1, 0], [2, 5], [3, 6], [4, 7]]);
        let found = followed(&left, [&right, &copied]);
        assert_eq!(found, [Some(0), Some(1), Some(2), None]);
    }

    /// Random lists, of which a random change is copied to either side: each other change is found
    /// again, and the next step goes to the one that came after the copied one.
    #[test]
    fn the_next_change_is_found_after_random_copies() {
        let mut seed = 11u32;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) as usize % n
        };
        // The number of an element and its value: with a key, `{"id":3,"n":"v7"}`.
        type Items = Vec<(usize, usize)>;
        let print = |items: &Items, keyed: bool| {
            let item = |(id, n): &(usize, usize)| match keyed {
                true => format!(r#"{{"id":{id},"n":"v{n}"}}"#),
                false => format!(r#""v{n}""#),
            };
            let items: Vec<String> = items.iter().map(item).collect();
            format!(r#"{{"a":0,"u":[{}]}}"#, items.join(","))
        };
        // What tells a change from the others, as all values are different.
        let named = |change: &Change| {
            let text = |side: &Option<String>| side.clone().unwrap_or_default();
            let kind = format!("{:?}", change.kind);
            (kind, text(&change.before), text(&change.after))
        };
        fn seen(of: &[Change]) -> Vec<Seen<'_>> {
            of.iter().map(Seen::change).collect()
        }
        let mut steps = 0;
        for round in 0..1500 {
            let keyed = round % 2 == 0;
            let options = if keyed {
                self::keyed()
            } else {
                Options::default()
            };
            let count = 2 + next(14);
            let left: Items = (0..count).map(|id| (id, id)).collect();
            let mut right = left.clone();
            for item in &mut right {
                if next(3) == 0 {
                    item.1 += 100;
                }
            }
            if keyed {
                right.retain(|_| next(4) > 0);
                for n in 0..next(5) {
                    right.insert(next(right.len() + 1), (200 + n, 200 + n));
                }
            } else {
                // By place, only the end of a list can be told from edits.
                right.truncate(1 + next(count));
                if right.len() == count {
                    right.extend((0..next(8)).map(|n| (200 + n, 200 + n)));
                }
            }
            let texts = [print(&left, keyed), print(&right, keyed)];
            let old = compare_with(&texts[0], &texts[1], Format::Json, &options);
            if old.changes.is_empty() {
                continue;
            }
            let i = next(old.changes.len());
            let from = next(2);
            let both = [&*texts[0], &*texts[1]];
            let Ok(text) = write::copy_change(&old.changes[i], both, Format::Json, from) else {
                continue;
            };
            let both = match from {
                0 => [&*texts[0], &*text],
                _ => [&*text, &*texts[1]],
            };
            let new = compare_with(both[0], both[1], Format::Json, &options);
            let found = follow(&seen(&old.changes), &seen(&new.changes));
            let told = || format!("{texts:?} {} from {from}: {found:?}", old.changes[i].path);
            // An unkeyed element taken out of the middle moves the others to other places.
            let names: Vec<_> = new.changes.iter().map(named).collect();
            let place = |change: &Change| names.iter().position(|name| *name == named(change));
            if names.len() + 1 != old.changes.len() || place(&old.changes[i]).is_some() {
                continue;
            }
            for (change, found) in old.changes.iter().zip(&found) {
                assert_eq!(*found, place(change), "{} {}", change.path, told());
            }
            let wanted = old.changes[i + 1..].iter().find_map(place);
            assert_eq!(
                after(&found, i),
                wanted.unwrap_or(names.len()),
                "{}",
                told()
            );
            steps += 1;
        }
        assert!(steps > 700, "{steps}");
    }

    /// With three files, a change that was taken into the middle is one of the other side then.
    #[test]
    fn a_change_taken_into_the_middle_is_the_same_one() {
        let seen = |texts: [&str; 3]| {
            let [left, base, right] = texts;
            let report = compare_three(left, base, right, Format::Json, &keyed());
            assert!(report.errors.is_empty());
            report
        };
        for (left, base, right, taken) in [
            (
                r#"{"a":1,"b":1}"#,
                r#"{"a":0,"b":0}"#,
                r#"{"a":0,"b":0}"#,
                r#"{"a":1,"b":0}"#,
            ),
            (
                r#"{"a":1,"b":1}"#,
                r#"{"a":0,"b":0}"#,
                r#"{"b":0}"#,
                r#"{"a":1,"b":0}"#,
            ),
            (
                r#"{"b":1}"#,
                r#"{"a":0,"b":0}"#,
                r#"{"a":0,"b":0}"#,
                r#"{"b":0}"#,
            ),
            (r#"[1,2]"#, r#"[0,0]"#, r#"[0,0]"#, r#"[1,0]"#),
        ] {
            let [old, new] = [base, taken].map(|base| seen([left, base, right]));
            let [old, new] = [&old, &new].map(|report| {
                let entries = report.entries.iter();
                entries.map(Seen::entry).collect::<Vec<_>>()
            });
            assert_eq!(follow(&old, &new), [Some(0), Some(1)], "{left} {right}");
        }
        // Both removed three elements, and one of them is gone from the middle; then one side
        // removed what the other one edited.
        let list = |items: &[[u32; 2]]| {
            let items = items
                .iter()
                .map(|[id, n]| format!(r#"{{"id":{id},"n":{n}}}"#));
            format!(r#"{{"u":[{}]}}"#, items.collect::<Vec<_>>().join(","))
        };
        let all = [[1, 0], [2, 0], [3, 0], [4, 0], [5, 0]];
        let ends = list(&[all[0], all[4]]);
        let fewer = list(&[all[0], all[2], all[3], all[4]]);
        let fewer_still = list(&[[2, 0], [3, 8]]);
        let edited = list(&[[1, 9], [2, 0], [3, 8]]);
        for (sides, middles, wanted) in [
            (
                [&ends, &ends],
                [&list(&all), &fewer],
                vec![None, Some(0), Some(1)],
            ),
            (
                [&list(&all[1..3]), &edited],
                [&list(&all[..3]), &list(&all[1..3])],
                vec![Some(0), Some(1)],
            ),
            (
                [&fewer_still, &edited],
                [&list(&all[..3]), &edited],
                vec![Some(0), None],
            ),
        ] {
            let [old, new] = middles.map(|middle| seen([sides[0], middle, sides[1]]));
            let [old, new] = [&old, &new].map(|report| {
                let entries = report.entries.iter();
                entries.map(Seen::entry).collect::<Vec<_>>()
            });
            assert_eq!(follow(&old, &new), wanted);
        }
    }
}
