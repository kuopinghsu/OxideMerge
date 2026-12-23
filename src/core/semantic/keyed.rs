//! Merges what two sides did to an array whose elements all have a key: which elements it has,
//! and in which order. Whatever could be read in two ways is left to the user.
use super::{elements, node_fingerprint, parse, write, Format, Node};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The order of the merged array, by key, or nothing when the two sides do not say one: both
/// reordered it differently, both added elements at one place, or one added elements to what
/// the other reordered.
fn merged_order(base: &[String], sides: [&[String]; 2]) -> Option<Vec<String>> {
    let sets = [base, sides[0], sides[1]].map(|keys| keys.iter().collect::<BTreeSet<_>>());
    let kept = |key: &&String| sets.iter().all(|set| set.contains(key));
    let of = |keys: &[String]| keys.iter().filter(kept).cloned().collect::<Vec<_>>();
    let was = of(base);
    let now = sides.map(of);
    let moved = [now[0] != was, now[1] != was];
    if moved == [true, true] && now[0] != now[1] {
        return None;
    }
    // After which kept element each side adds which; nothing is the start.
    let added = sides.map(|keys| {
        let mut out: BTreeMap<Option<&String>, Vec<&String>> = BTreeMap::new();
        let mut after = None;
        for key in keys {
            if kept(&key) {
                after = Some(key);
            } else if !sets[0].contains(key) {
                out.entry(after).or_default().push(key);
            }
        }
        out
    });
    if (moved[0] && !added[1].is_empty() || moved[1] && !added[0].is_empty())
        && added[0] != added[1]
    {
        return None;
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let order = &now[usize::from(!moved[0])];
    for place in std::iter::once(None).chain(order.iter().map(Some)) {
        out.extend(place.cloned());
        let keys = match (added[0].get(&place), added[1].get(&place)) {
            (Some(a), Some(b)) if a != b => return None,
            (a, b) => a.or(b),
        };
        for key in keys.into_iter().flatten() {
            if !seen.insert(*key) {
                return None;
            }
            out.push((*key).clone());
        }
    }
    Some(out)
}

/// `text` with what the two sides did to the elements of the array at `path`, which has the
/// elements that it has in `base`, some with other values by now. Nothing when that is unclear
/// or no edit of the text gives it.
pub(super) fn merge_array(
    text: &str,
    [left, base, right]: [&str; 3],
    path: &str,
    key: &str,
    format: Format,
) -> Option<String> {
    let trees = [left, base, right, text].map(|text| parse(text, format).ok());
    let [Some(left_tree), Some(base_tree), Some(right_tree), Some(now)] = &trees else {
        return None;
    };
    let items = |root: &Node| -> Option<(Vec<String>, Vec<String>)> {
        let array = write::find(root, path).filter(|node| node.kind == "array")?;
        let items = elements(array);
        let prints = items.iter().map(|node| node_fingerprint(node)).collect();
        Some((super::element_keys(&items, key)?, prints))
    };
    let (left_keys, left_prints) = items(left_tree)?;
    let (base_keys, base_prints) = items(base_tree)?;
    let (right_keys, right_prints) = items(right_tree)?;
    let (now_keys, now_prints) = items(now)?;
    if now_keys != base_keys {
        return None;
    }
    fn places(keys: &[String]) -> HashMap<&String, usize> {
        keys.iter().enumerate().map(|(n, key)| (key, n)).collect()
    }
    let (left_places, right_places) = (places(&left_keys), places(&right_keys));
    let sides = [(&left_places, &left_prints), (&right_places, &right_prints)];
    let find = |(places, prints): (&HashMap<&String, usize>, &Vec<String>), key: &String| {
        let at = *places.get(key)?;
        Some((at, prints[at].clone()))
    };
    // One side removes no element that the other changed.
    for (n, key) in base_keys.iter().enumerate() {
        let found = sides.map(|side| find(side, key));
        if found.iter().any(Option::is_none)
            && found
                .iter()
                .flatten()
                .any(|(_, print)| *print != base_prints[n])
        {
            return None;
        }
    }
    let order = merged_order(&base_keys, [&left_keys, &right_keys])?;
    let mut wanted = Vec::new();
    let mut additions = Vec::new();
    let base_places = places(&base_keys);
    for (at, key) in order.iter().enumerate() {
        if let Some(&n) = base_places.get(key) {
            wanted.push(now_prints[n].clone());
            continue;
        }
        let found = sides.map(|side| find(side, key));
        let (side, (from, print)) = match &found {
            [Some(a), Some(b)] if a.1 != b.1 => return None,
            [Some(found), _] => (left, found),
            [_, Some(found)] => (right, found),
            _ => return None,
        };
        wanted.push(print.clone());
        additions.push((at, side, *from));
    }

    let mut text = text.to_owned();
    let mut keys = base_keys;
    let staying: BTreeSet<&String> = order.iter().collect();
    for n in (0..keys.len()).rev() {
        if !staying.contains(&keys[n]) {
            super::super::cancel::check();
            let at = format!("{path}[{n}]");
            text = write::copy_value((&text, &at), (&text, &at), format, [false, true]).ok()?;
            keys.remove(n);
        }
    }
    let now = places(&keys);
    let kept = order.iter().filter_map(|key| now.get(key).copied());
    let kept: Vec<usize> = kept.collect();
    if !kept.is_sorted() {
        text = write::reorder(&text, path, &kept, format).ok()?;
    }
    for (at, side, from) in additions {
        super::super::cancel::check();
        let from = format!("{path}[{from}]");
        let to = format!("{path}[{at}]");
        text = write::copy_value((side, &from), (&text, &to), format, [true, false]).ok()?;
    }
    let (made_keys, made) = items(&parse(&text, format).ok()?)?;
    (made_keys == order && made == wanted).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::super::{three_way::merge_non_conflicting, Options};
    use super::*;

    fn order(base: &str, left: &str, right: &str) -> Option<String> {
        let keys = |text: &str| text.chars().map(String::from).collect::<Vec<_>>();
        merged_order(&keys(base), [&keys(left), &keys(right)]).map(|keys| keys.concat())
    }

    #[test]
    fn an_order_is_merged_only_where_both_sides_leave_no_doubt() {
        for (base, left, right, merged) in [
            ("abc", "abc", "abc", Some("abc")),
            ("abc", "cab", "abc", Some("cab")),
            ("abc", "abc", "cab", Some("cab")),
            ("abc", "cab", "cab", Some("cab")),
            ("abc", "cab", "bac", None),
            ("abc", "ac", "abc", Some("ac")),
            ("abc", "bc", "ab", Some("b")),
            ("abc", "xabc", "abcy", Some("xabcy")),
            ("abc", "axbc", "abyc", Some("axbyc")),
            // Both at one place, unless with the same.
            ("abc", "abcx", "abcy", None),
            ("abc", "abcx", "abcx", Some("abcx")),
            ("abc", "xabc", "abcx", None),
            // What follows an element that the other side removed goes where that was.
            ("abc", "abxc", "ac", Some("axc")),
            ("abc", "abxc", "axc", Some("axc")),
            // Where does it go in an order that its side does not know?
            ("abc", "cab", "abcx", None),
            ("abc", "cabx", "abc", Some("cabx")),
            ("abc", "ca", "abc", Some("ca")),
            ("", "a", "", Some("a")),
        ] {
            let found = order(base, left, right);
            assert_eq!(found.as_deref(), merged, "{base} {left} {right}");
            let back = order(base, right, left);
            assert_eq!(back.as_deref(), merged, "{base} {right} {left}");
        }
    }

    fn merged(texts: [&str; 4], format: Format) -> (String, usize, usize) {
        let options = Options {
            array_key: Some("id".into()),
            ..Options::default()
        };
        let batch = merge_non_conflicting(texts, format, &options, || Ok(())).unwrap();
        (batch.text, batch.applied, batch.skipped)
    }

    #[test]
    fn keyed_arrays_take_additions_removals_and_a_new_order() {
        let base = "{\n  \"v\": 1,\n  \"users\": [\n    {\"id\": 1, \"n\":  \"a\"},\n    {\"id\": 2, \"n\": \"b\"},\n    {\"id\": 3, \"n\": \"c\"}\n  ]\n}\n";
        let left = base.replace(
            "    {\"id\": 1, \"n\":  \"a\"},\n",
            "    {\"id\": 1, \"n\":  \"a\"},\n    {\"id\": 9, \"n\": \"new\"},\n",
        );
        let right = base
            .replace(",\n    {\"id\": 3, \"n\": \"c\"}", "")
            .replace("\"b\"", "\"B\"");
        let (text, applied, skipped) = merged([&left, base, &right, base], Format::Json);
        assert_eq!((applied, skipped), (3, 0), "{text}");
        assert_eq!(
            text,
            "{\n  \"v\": 1,\n  \"users\": [\n    {\"id\": 1, \"n\":  \"a\"},\n    {\"id\": 9, \"n\": \"new\"},\n    {\"id\": 2, \"n\": \"B\"}\n  ]\n}\n"
        );
        // A new order on one side, a new value on the other: the text of each element stays.
        let left = "{\"v\": 1, \"users\": [{\"id\": 3, \"n\": \"c\"}, {\"id\": 1, \"n\": \"a\"}, {\"id\": 2, \"n\": \"b\"}]}";
        let right = base.replace("\"a\"", "\"A\"");
        let (text, _, skipped) = merged([left, base, &right, base], Format::Json);
        assert_eq!(skipped, 0, "{text}");
        assert_eq!(
            text,
            "{\n  \"v\": 1,\n  \"users\": [\n    {\"id\": 3, \"n\": \"c\"},\n    {\"id\": 1, \"n\":  \"A\"},\n    {\"id\": 2, \"n\": \"b\"}\n  ]\n}\n"
        );
    }

    #[test]
    fn what_is_unclear_or_edited_is_left_alone() {
        let base = r#"{"u":[{"id":1,"n":1},{"id":2,"n":1}]}"#;
        let first = r#"{"u":[{"id":1,"n":1},{"id":2,"n":1},{"id":3}]}"#;
        let second = r#"{"u":[{"id":1,"n":1},{"id":2,"n":1},{"id":4}]}"#;
        let swapped = r#"{"u":[{"id":2,"n":1},{"id":1,"n":1}]}"#;
        let removed = r#"{"u":[{"id":1,"n":1}]}"#;
        let changed = r#"{"u":[{"id":1,"n":1},{"id":2,"n":2}]}"#;
        for (left, right, middle) in [
            (first, second, base),
            (swapped, first, base),
            (removed, changed, base),
            // The result has an edit of the user's in the array.
            (first, base, changed),
            (swapped, base, removed),
        ] {
            for (left, right) in [(left, right), (right, left)] {
                let (text, applied, skipped) = merged([left, base, right, middle], Format::Json);
                assert_eq!(text, middle, "{left} {right}");
                assert!(applied == 0 && skipped > 0, "{left} {right}");
            }
        }
        // An element that is in another place and has another value or member: the edit would be
        // lost with the new order alone.
        let base = r#"{"u":[{"id":1,"n":1},{"id":2,"n":1},{"id":3,"n":1}]}"#;
        for moved in [r#"{"id":3,"n":7}"#, r#"{"id":3,"n":1,"m":1}"#] {
            let left = format!(r#"{{"u":[{moved},{{"id":1,"n":1}},{{"id":2,"n":1}}]}}"#);
            for (left, right) in [(&left[..], base), (base, &left), (&left, &left)] {
                for format in [Format::Json, Format::Yaml] {
                    let (text, applied, skipped) = merged([left, base, right, base], format);
                    assert_eq!(text, base, "{left} {right}");
                    assert!(applied == 0 && skipped > 0, "{left} {right}");
                }
            }
        }
        // So it is without an order, where an element put in between is at the place of another.
        let rules = r#"{"version":1,"arrays":[{"path":"$.u","key":"id","order":"ignore"}]}"#;
        let profile = crate::core::semantic::profile::Profile::parse(rules).unwrap();
        let options = Options {
            profile: Some(Box::new(profile)),
            ..Options::default()
        };
        let base = r#"{"u":[{"id":1,"n":1},{"id":2,"n":1}]}"#;
        let left = r#"{"u":[{"id":1,"n":1},{"id":9,"n":1},{"id":2,"n":7}]}"#;
        let texts = [left, base, base, base];
        let batch = merge_non_conflicting(texts, Format::Json, &options, || Ok(())).unwrap();
        assert_eq!((&batch.text[..], batch.applied), (base, 0));
        assert!(batch.skipped > 0);
        // Without a key for every element, elements have no name to go by.
        let (left, base) = (r#"{"u":[{"id":1},5,6]}"#, r#"{"u":[{"id":1},5]}"#);
        assert_eq!(merged([left, base, base, base], Format::Json).0, base);
    }

    /// An element that a side moved to another array is in one of them afterwards, not in none and
    /// not in both. What the sides did elsewhere, and what has no doubt, is taken.
    #[test]
    fn an_element_moved_to_another_array_is_neither_lost_nor_doubled() {
        // `2!` is the second element with another value.
        let array = |name: &str, items: &str| {
            let item = |item: &str| match item.strip_suffix('!') {
                Some(id) => format!(r#"{{"id":{id},"n":"edited {id}"}}"#),
                None => format!(r#"{{"id":{item},"n":"e{item}"}}"#),
            };
            let items: Vec<String> = items.split_whitespace().map(item).collect();
            format!(r#""{name}":[{}]"#, items.join(","))
        };
        let of = |text: &str| {
            let (u, v) = text.split_once('|').unwrap();
            format!("{{{},{}}}", array("u", u), array("v", v))
        };
        for (base, left, right, made) in [
            // What both added to `v` is a conflict, so that the element stays in `u`.
            ("1 2 3|7", "1 3|7 2", "1 2 3 4|7 8", None),
            ("1 2|7", "1|7 2", "1 2!|8 7", None),
            ("1 2|7", "1|9 7 2", "1 2!|7", None),
            // Its place in `v` comes after another one that is new there.
            ("1 2|7", "1|9 7 2", "1 2|7", Some("1|9 7 2")),
            ("1 2|7", "1|7 2", "1! 2|7!", Some("1!|7! 2")),
            // The last one of an array, which is not clear without another to compare with.
            ("2|7", "|7 2", "2!|7", None),
            ("2|7", "|7 2", "2|7 8", None),
            // Not moved, but at another place as one before it is gone or new.
            ("1 2 3|7", "2 3|7", "1 9 2 3|7", Some("9 2 3|7")),
            ("1 2 3|7", "2 3|7", "9 1 2 3|7", Some("9 2 3|7")),
            ("1 2|7", "8 9 1 2|7", "1 7 2|7", Some("8 9 1 7 2|7")),
        ] {
            for swapped in [false, true] {
                let [left, right] = match swapped {
                    true => [right, left],
                    false => [left, right],
                };
                let texts = [left, base, right, base].map(of);
                let texts = texts.each_ref().map(|text| &**text);
                let (text, applied, skipped) = merged(texts, Format::Json);
                let told = format!("{base} / {left} / {right}: {text} {applied} {skipped}");
                match made {
                    Some(made) => assert!(text == of(made) && skipped == 0, "{told}"),
                    None => {
                        assert!(skipped > 0, "{told}");
                        assert_eq!(text.matches(r#""id":2,"#).count(), 1, "{told}");
                    }
                }
            }
        }
    }

    /// The same when an element that holds an array is gone or new, next to one that takes the place
    /// it had: a member of a group is not lost with it, and not doubled by a new one.
    #[test]
    fn a_member_of_a_group_that_is_gone_or_new_is_neither_lost_nor_doubled() {
        // `1:6,7 2:5` is two groups with their members.
        let of = |groups: &str| {
            let group = |group: &str| {
                let (id, members) = group.split_once(':').unwrap();
                let member = |id: &str| format!(r#"{{"id":{id},"n":"n{id}"}}"#);
                let members: Vec<String> = members
                    .split(',')
                    .filter(|id| !id.is_empty())
                    .map(member)
                    .collect();
                format!(r#"{{"id":{id},"m":[{}]}}"#, members.join(","))
            };
            let groups: Vec<String> = groups.split_whitespace().map(group).collect();
            format!(r#"{{"g":[{}]}}"#, groups.join(","))
        };
        for (base, left, right) in [
            ("1:6,7 2:5", "2:5,7", "1:6,7 2:5"),
            ("1:6,7 2:5", "1:6,5,7", "1:6,7 2:5"),
            ("1:6,7 2:5", "3:7 1:6 2:5", "1:6,7 2:5"),
            ("1:6,7 2:5", "1:6 3:7 2:5", "1:6,7 2:5"),
            // Two groups are new at one place, and the member is in the second one.
            ("1:6,7,8", "1:6,8 2:9 3:7", "1:6,7,8 4:10"),
            ("1:6,7,8", "1:6,8 3:7 2:9", "1:6,7,8 4:10"),
        ] {
            for swapped in [false, true] {
                let [left, right] = match swapped {
                    true => [right, left],
                    false => [left, right],
                };
                let texts = [left, base, right, base].map(of);
                let texts = texts.each_ref().map(|text| &**text);
                let (text, applied, skipped) = merged(texts, Format::Json);
                let told = format!("{base} / {left} / {right}: {text} {applied} {skipped}");
                assert_eq!(text.matches(r#""id":7,"#).count(), 1, "{told}");
            }
        }
        // No key pairs these, and the element was edited on its way into a list in a list.
        let base = r#"{"u":[{"a":"x"},{"a":"y"}]}"#;
        for rows in [r#"[{"a":"x","b":"new"}]"#, r#"[[{"a":"x","b":"new"}]]"#] {
            let left = format!(r#"{{"u":[{{"a":"y"}}],"rows":{rows}}}"#);
            let (text, _, skipped) = merged([&left, base, base, base], Format::Json);
            assert_eq!(text.matches(r#""a":"x""#).count(), 1, "{text} {skipped}");
        }
    }

    /// Random moves between arrays, with other edits: each element that both sides have is in the
    /// merge once, as one of them has it, and each change is in it unless some were left out.
    #[test]
    fn random_moves_between_arrays_lose_and_double_nothing() {
        type Items = [Vec<(usize, usize)>; 3];
        let mut seed = 7u32;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) as usize % n
        };
        let print = |items: &Items| {
            let array = |(n, items): (usize, &Vec<(usize, usize)>)| {
                let item = |(id, n): &(usize, usize)| format!(r#"{{"id":{id},"n":"{n}"}}"#);
                let items: Vec<String> = items.iter().map(item).collect();
                format!(r#""{}":[{}]"#, ["u", "v", "w"][n], items.join(","))
            };
            let arrays: Vec<String> = items.iter().enumerate().map(array).collect();
            format!("{{{}}}", arrays.join(","))
        };
        let read = |text: &str| -> Vec<(usize, (usize, usize))> {
            let value: serde_json::Value = serde_json::from_str(text).unwrap();
            let mut out = Vec::new();
            for (n, name) in ["u", "v", "w"].into_iter().enumerate() {
                for item in value[name].as_array().unwrap() {
                    let value = item["n"].as_str().unwrap().parse().unwrap();
                    out.push((item["id"].as_u64().unwrap() as usize, (n, value)));
                }
            }
            out
        };
        let mut whole = 0;
        for _ in 0..2000 {
            let mut id = 0;
            let base: Items = std::array::from_fn(|_| {
                let ids = id..id + 1 + next(3);
                id = ids.end;
                ids.map(|id| (id, 0)).collect()
            });
            let sides = [100, 200].map(|new| {
                let mut items = base.clone();
                for n in 0..next(4) {
                    let (from, to) = (next(3), next(3));
                    if items[from].is_empty() {
                        continue;
                    }
                    let at = next(items[from].len());
                    let place = next(items[to].len() + 1);
                    match next(6) {
                        0 => drop(items[from].remove(at)),
                        1 => items[to].insert(place, (new + n, new)),
                        2 => items[from][at].1 = new + next(2),
                        3 => items[from].swap(at, 0),
                        _ => {
                            let mut item = items[from].remove(at);
                            if next(4) == 0 {
                                item.1 = new;
                            }
                            let place = place.min(items[to].len());
                            items[to].insert(place, item);
                        }
                    }
                }
                items
            });
            let texts = [print(&sides[0]), print(&base), print(&sides[1])];
            let all = [&*texts[0], &texts[1], &texts[2], &texts[1]];
            let (text, applied, skipped) = merged(all, Format::Json);
            whole += usize::from(applied > 0 && skipped == 0);
            let [left, was, right, made] = [&*texts[0], &texts[1], &texts[2], &text].map(read);
            let told = format!("{texts:#?} {text} {applied} {skipped}");
            let ids: BTreeSet<usize> = [&left, &was, &right, &made]
                .into_iter()
                .flatten()
                .map(|item| item.0)
                .collect();
            for id in ids {
                let of = |items: &[(usize, (usize, usize))]| {
                    let mut found = items.iter().filter(|item| item.0 == id);
                    let first = found.next().map(|item| item.1);
                    assert!(found.next().is_none(), "{id} is there twice: {told}");
                    first
                };
                let [left, was, right, made] = [&left, &was, &right, &made].map(|all| of(all));
                if skipped == 0 {
                    let wanted = match (left == was, right == was) {
                        (true, _) => Some(right),
                        (_, true) => Some(left),
                        _ => (left == right).then_some(left),
                    };
                    assert!(wanted.is_none_or(|wanted| made == wanted), "{id}: {told}");
                }
                if left.is_some() && right.is_some() {
                    let made = made.unwrap_or_else(|| panic!("{id} is gone: {told}"));
                    let known = [left, was, right].map(|item| item.unwrap_or(made));
                    assert!(known.iter().any(|item| item.0 == made.0), "{id}: {told}");
                    assert!(known.iter().any(|item| item.1 == made.1), "{id}: {told}");
                }
            }
        }
        assert!(whole > 500, "{whole}");
    }

    /// Random moves between the arrays in groups, which can be gone or new themselves: a member that
    /// both sides have is in the merge once.
    #[test]
    fn random_groups_that_are_gone_or_new_lose_and_double_nothing() {
        type Groups = Vec<(usize, Vec<usize>)>;
        let mut seed = 3u32;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) as usize % n
        };
        let print = |groups: &Groups| {
            let group = |(id, members): &(usize, Vec<usize>)| {
                let member = |id: &usize| format!(r#"{{"id":{id},"n":"n{id}"}}"#);
                let members: Vec<String> = members.iter().map(member).collect();
                format!(r#"{{"id":{id},"m":[{}]}}"#, members.join(","))
            };
            let groups: Vec<String> = groups.iter().map(group).collect();
            format!(r#"{{"g":[{}]}}"#, groups.join(","))
        };
        let mut some = 0;
        for _ in 0..2000 {
            let mut id = 10;
            let base: Groups = (0..2 + next(2))
                .map(|group| {
                    let ids = id..id + 1 + next(3);
                    id = ids.end;
                    (group, ids.collect())
                })
                .collect();
            let sides = [100, 200].map(|new| {
                let mut groups = base.clone();
                for n in 0..next(3) {
                    let from = next(groups.len());
                    match next(5) {
                        // A group goes into another one.
                        0 if groups.len() > 1 => {
                            let (_, gone) = groups.remove(from);
                            let to = next(groups.len());
                            groups[to].1.extend(gone);
                        }
                        // New groups, of which the last one takes a member.
                        1 if !groups[from].1.is_empty() => {
                            let at = next(groups[from].1.len());
                            let member = groups[from].1.remove(at);
                            let place = next(groups.len() + 1);
                            groups.insert(place, (new + n, vec![member]));
                            if next(2) == 0 {
                                groups.insert(place, (new + 10 + n, vec![new + 20 + n]));
                            }
                        }
                        2 => groups[from].1.push(new + 30 + n),
                        _ if !groups[from].1.is_empty() => {
                            let at = next(groups[from].1.len());
                            let member = groups[from].1.remove(at);
                            let to = next(groups.len());
                            let place = next(groups[to].1.len() + 1);
                            groups[to].1.insert(place, member);
                        }
                        _ => {}
                    }
                }
                groups
            });
            let texts = [print(&sides[0]), print(&base), print(&sides[1])];
            let all = [&*texts[0], &texts[1], &texts[2], &texts[1]];
            let (text, applied, skipped) = merged(all, Format::Json);
            some += usize::from(applied > 0);
            for id in base.iter().flat_map(|group| &group.1) {
                let found = text.matches(&format!(r#""n{id}""#)).count();
                assert_eq!(found, 1, "{id}: {texts:#?} {text} {applied} {skipped}");
            }
        }
        assert!(some > 20, "{some}");
    }

    /// A member more in an element, or an array in it that is left to the user, does not keep
    /// others from being added.
    #[test]
    fn what_changed_in_the_elements_does_not_keep_the_array_from_being_merged() {
        let base = r#"{"u":[{"id":1,"t":[{"id":1}]},{"id":2}]}"#;
        let left = r#"{"u":[{"id":1,"t":[{"id":1}]},{"id":2},{"id":3}]}"#;
        let member = r#"{"u":[{"id":1,"t":[{"id":1}]},{"id":2,"m":5}]}"#;
        let (text, _, skipped) = merged([left, base, member, base], Format::Json);
        assert_eq!(skipped, 0, "{text}");
        let all = r#"{"u":[{"id":1,"t":[{"id":1}]},{"id":2,"m":5},{"id":3}]}"#;
        assert_eq!(text, all);
        let inner = r#"{"u":[{"id":1,"t":[{"id":1},{"id":4}]},{"id":2}]}"#;
        let (text, applied, skipped) = merged([left, base, inner, base], Format::Json);
        assert_eq!((&text[..], applied, skipped), (left, 1, 1));
    }

    #[test]
    fn yaml_and_toml_arrays_keep_their_text() {
        let base = "users:\n  - id: 1\n    name: a\n  - id: 2\n    name: b\n";
        let swapped = "users:\n  - id: 2\n    name: b\n  - id: 1\n    name: a\n";
        let (text, _, skipped) = merged([swapped, base, base, base], Format::Yaml);
        assert_eq!((text.as_str(), skipped), (swapped, 0));
        let added =
            "users:\n  - id: 1\n    name: a\n  - id: 2\n    name: b\n  - id: 3\n    name: c\n";
        assert_eq!(merged([base, base, added, base], Format::Yaml).0, added);
        // A comment belongs to an element, and nothing says to which.
        let base = "users:\n  # the first\n  - id: 1\n  # the second\n  - id: 2\n";
        let swapped = "users:\n  # the second\n  - id: 2\n  # the first\n  - id: 1\n";
        let (text, applied, _) = merged([swapped, base, base, base], Format::Yaml);
        assert_eq!((text.as_str(), applied), (base, 0));
        let base = "u = [{ id = 1 }, { id = 2 }]\n";
        let swapped = "u = [{ id = 2 }, { id = 1 }]\n";
        assert_eq!(merged([base, base, swapped, base], Format::Toml).0, swapped);
    }

    /// Random edits of keyed arrays: the merge has what each side did, or is left out whole.
    #[test]
    fn random_keyed_merges_lose_and_invent_nothing() {
        let mut seed = 99u32;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) as usize % n
        };
        let print = |items: &[(usize, usize)]| {
            let items: Vec<_> = items
                .iter()
                .map(|(id, n)| format!("{{\"id\":{id},\"n\":{n}}}"))
                .collect();
            format!("{{\"u\":[{}]}}", items.join(", "))
        };
        let mut done = 0;
        for _ in 0..1500 {
            let base: Vec<_> = (0..2 + next(4)).map(|id| (id, 0)).collect();
            let sides = [10, 20].map(|new| {
                let mut items = base.clone();
                for _ in 0..next(3) {
                    let at = next(items.len());
                    match next(4) {
                        0 if items.len() > 1 => drop(items.remove(at)),
                        1 => items.insert(at, (new + items.len(), 7)),
                        2 => items.swap(at, 0),
                        _ => items[at].1 = 1 + next(2),
                    }
                }
                items
            });
            let texts = [print(&sides[0]), print(&base), print(&sides[1])];
            if super::super::keyed_keys(&texts[0], "u").is_none() {
                continue;
            }
            let all = [&*texts[0], &texts[1], &texts[2], &texts[1]];
            let (text, applied, skipped) = merged(all, Format::Json);
            let ids = |text: &str| super::super::keyed_keys(text, "u").unwrap();
            let [left, was, right, made] = [&*texts[0], &texts[1], &texts[2], &text].map(ids);
            if skipped == 0 {
                done += usize::from(applied > 0);
                let has = |keys: &Vec<String>, id: &String| keys.contains(id);
                for id in left.iter().chain(&right).chain(&was) {
                    let all = has(&left, id) && has(&right, id);
                    let new = !has(&was, id) && (has(&left, id) || has(&right, id));
                    assert_eq!(has(&made, id), all || new, "{texts:?} {text}");
                }
            } else {
                // The shape is taken whole or not at all.
                assert!(
                    made == was
                        || made
                            .iter()
                            .all(|id| { left.contains(id) || right.contains(id) })
                );
            }
        }
        assert!(done > 300, "{done}");
    }
}
