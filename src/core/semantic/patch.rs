//! The changes between two JSON files as a JSON Patch (RFC 6902) or a JSON Merge Patch
//! (RFC 7396). A patch is given only after applying it to the first file has made the second.
use super::{elements, json, node_fingerprint, Node};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Map, Value};

/// A JSON Patch that makes `b` of `a`. Each value it replaces or removes is tested first, so
/// that it fails on a file in which that value is another. It is not always the shortest one:
/// elements put into the middle of an array along with other changes are written as changes of
/// those after them.
pub fn json_patch(a: &str, b: &str) -> Result<Value> {
    let (from, to) = (read(a, "first")?, read(b, "second")?);
    let mut out = Vec::new();
    changes(&from, &to, &mut String::new(), [a, b], &mut out)?;
    let patch = Value::Array(out);
    check(apply(serde_json::from_str(a)?, &patch)?, &to)?;
    Ok(patch)
}

/// A JSON Merge Patch that makes `b` of `a`. It cannot set a member to `null`, which removes it
/// in such a patch, and it writes out every array that changed.
pub fn merge_patch(a: &str, b: &str) -> Result<Value> {
    let (from, to) = (read(a, "first")?, read(b, "second")?);
    let patch = merge(&from, &to, "$", b)?;
    let patch = match patch {
        Some(patch) => patch,
        // Nothing differs. A patch without members makes an object of anything else.
        None if to.kind == "object" => json!({}),
        None => value(&to, b)?,
    };
    check(merged(serde_json::from_str(a)?, &patch), &to)?;
    Ok(patch)
}

fn read(text: &str, which: &str) -> Result<Node> {
    super::parse(text, super::Format::Json).with_context(|| format!("The {which} file"))
}

fn check(made: Value, wanted: &Node) -> Result<()> {
    let made = json::parse(&made.to_string())?;
    ensure!(
        node_fingerprint(&made) == node_fingerprint(wanted),
        "The patch did not make the second file of the first; none was written"
    );
    Ok(())
}

/// The value of `node` as its file has it, so that no digit of a number is lost.
fn value(node: &Node, source: &str) -> Result<Value> {
    let text = source.get(node.span.bytes.clone()).unwrap_or_default();
    Ok(serde_json::from_str(text)?)
}

/// The name in an object member's step of a path.
fn name(step: &str) -> Result<String> {
    Ok(serde_json::from_str(&step[1..step.len() - 1])?)
}

fn changes(
    a: &Node,
    b: &Node,
    at: &mut String,
    sources: [&str; 2],
    out: &mut Vec<Value>,
) -> Result<()> {
    super::super::cancel::check();
    let length = at.len();
    match (a.kind.as_str(), b.kind.as_str()) {
        ("object", "object") => {
            let steps: std::collections::BTreeSet<_> =
                a.children.keys().chain(b.children.keys()).collect();
            for step in steps {
                let name = name(step)?.replace('~', "~0").replace('/', "~1");
                at.push('/');
                at.push_str(&name);
                match (a.children.get(step), b.children.get(step)) {
                    (Some(x), Some(y)) => changes(x, y, at, sources, out)?,
                    (Some(x), None) => remove(x, at, sources[0], out)?,
                    (None, Some(y)) => {
                        out.push(json!({"op": "add", "path": at, "value": value(y, sources[1])?}));
                    }
                    (None, None) => {}
                }
                at.truncate(length);
            }
        }
        ("array", "array") => {
            let (xs, ys) = (elements(a), elements(b));
            let prints = [&xs, &ys].map(|items| {
                let print = |node: &&Node| node_fingerprint(node);
                items.iter().map(print).collect::<Vec<_>>()
            });
            let pairs = prints[0].iter().zip(&prints[1]);
            let first = pairs.take_while(|(x, y)| x == y).count();
            let pairs = prints[0][first..]
                .iter()
                .rev()
                .zip(prints[1][first..].iter().rev());
            let last = pairs.take_while(|(x, y)| x == y).count();
            let (xs, ys) = (&xs[first..xs.len() - last], &ys[first..ys.len() - last]);
            let both = xs.len().min(ys.len());
            for n in 0..both {
                at.push_str(&format!("/{}", first + n));
                changes(xs[n], ys[n], at, sources, out)?;
                at.truncate(length);
            }
            // From the end, so that the places of the others stay as they are.
            for (n, x) in xs.iter().enumerate().skip(both).rev() {
                at.push_str(&format!("/{}", first + n));
                remove(x, at, sources[0], out)?;
                at.truncate(length);
            }
            for (n, y) in ys.iter().enumerate().skip(both) {
                let path = format!("{at}/{}", first + n);
                out.push(json!({"op": "add", "path": path, "value": value(y, sources[1])?}));
            }
        }
        _ if a.kind == b.kind && a.value == b.value => {}
        _ => {
            out.push(json!({"op": "test", "path": at, "value": value(a, sources[0])?}));
            out.push(json!({"op": "replace", "path": at, "value": value(b, sources[1])?}));
        }
    }
    Ok(())
}

fn remove(node: &Node, at: &str, source: &str, out: &mut Vec<Value>) -> Result<()> {
    out.push(json!({"op": "test", "path": at, "value": value(node, source)?}));
    out.push(json!({"op": "remove", "path": at}));
    Ok(())
}

/// The merge patch between two nodes, or nothing when they are equal.
fn merge(a: &Node, b: &Node, path: &str, source: &str) -> Result<Option<Value>> {
    if node_fingerprint(a) == node_fingerprint(b) {
        return Ok(None);
    }
    if a.kind != "object" || b.kind != "object" {
        no_null_member(b, path)?;
        return Ok(Some(value(b, source)?));
    }
    let mut out = Map::new();
    for step in a.children.keys().filter(|s| !b.children.contains_key(*s)) {
        out.insert(name(step)?, Value::Null);
    }
    for (step, y) in &b.children {
        let below = format!("{path}{step}");
        let patch = match a.children.get(step) {
            Some(x) => merge(x, y, &below, source)?,
            None => {
                no_null_member(y, &below)?;
                Some(value(y, source)?)
            }
        };
        match patch {
            Some(Value::Null) => cannot_set_null(&below)?,
            Some(patch) => {
                out.insert(name(step)?, patch);
            }
            None => {}
        }
    }
    Ok(Some(Value::Object(out)))
}

fn cannot_set_null(path: &str) -> Result<()> {
    bail!(
        "A JSON Merge Patch cannot set {path} to null, which removes a member there; write a JSON \
         Patch instead"
    )
}

/// Fails when an object in `node`, not counting what is inside arrays, has a `null` member.
fn no_null_member(node: &Node, path: &str) -> Result<()> {
    if node.kind != "object" {
        return Ok(());
    }
    for (step, child) in &node.children {
        let below = format!("{path}{step}");
        if child.kind == "null" {
            cannot_set_null(&below)?;
        }
        no_null_member(child, &below)?;
    }
    Ok(())
}

/// RFC 7396, section 2.
fn merged(target: Value, patch: &Value) -> Value {
    let Value::Object(patch) = patch else {
        return patch.clone();
    };
    let mut target = match target {
        Value::Object(members) => members,
        _ => Map::new(),
    };
    for (name, value) in patch {
        if value.is_null() {
            target.remove(name);
        } else {
            let old = target.remove(name).unwrap_or(Value::Null);
            target.insert(name.clone(), merged(old, value));
        }
    }
    Value::Object(target)
}

/// Applies the operations that [`json_patch`] writes.
fn apply(mut document: Value, patch: &Value) -> Result<Value> {
    for operation in patch.as_array().into_iter().flatten() {
        let text = |key: &str| operation.get(key).and_then(Value::as_str).unwrap_or("");
        let (op, path) = (text("op"), text("path"));
        let given = || operation.get("value").cloned().unwrap_or(Value::Null);
        let nowhere = || format!("The patch leads nowhere at {path:?}");
        if op == "test" || op == "replace" {
            let place = document.pointer_mut(path).with_context(nowhere)?;
            if op == "replace" {
                *place = given();
            } else {
                let same = |a: &Value, b: &Value| -> Result<bool> {
                    let print =
                        |v: &Value| json::parse(&v.to_string()).map(|n| node_fingerprint(&n));
                    Ok(print(a)? == print(b)?)
                };
                ensure!(same(place, &given())?, "The value at {path:?} is another");
            }
            continue;
        }
        let (parent, last) = path.rsplit_once('/').with_context(nowhere)?;
        let last = last.replace("~1", "/").replace("~0", "~");
        match document.pointer_mut(parent).with_context(nowhere)? {
            Value::Object(members) if op == "add" => {
                members.insert(last, given());
            }
            Value::Object(members) => {
                members.remove(&last).with_context(nowhere)?;
            }
            Value::Array(items) => {
                let at: usize = last.parse().ok().with_context(nowhere)?;
                ensure!(at < items.len() + usize::from(op == "add"), nowhere());
                if op == "add" {
                    items.insert(at, given());
                } else {
                    items.remove(at);
                }
            }
            _ => bail!(nowhere()),
        }
    }
    Ok(document)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn both(a: &str, b: &str) -> (Value, Option<Value>) {
        (json_patch(a, b).unwrap(), merge_patch(a, b).ok())
    }

    #[test]
    fn patches_name_what_changed_and_test_what_they_replace() {
        let a = r#"{"a/b":1,"m~n":{"x":1.10,"y":[1,2,3]},"gone":null}"#;
        let b = r#"{"a/b":2,"m~n":{"x":1.1,"y":[1,3]},"new":[null,{"k":null}]}"#;
        let (patch, merge) = both(a, b);
        assert_eq!(
            patch,
            json!([
                {"op": "test", "path": "/a~1b", "value": 1},
                {"op": "replace", "path": "/a~1b", "value": 2},
                {"op": "test", "path": "/gone", "value": null},
                {"op": "remove", "path": "/gone"},
                {"op": "test", "path": "/m~0n/y/1", "value": 2},
                {"op": "remove", "path": "/m~0n/y/1"},
                {"op": "add", "path": "/new", "value": [null, {"k": null}]},
            ])
        );
        // `null` inside an array is a value like any other.
        assert_eq!(
            merge.unwrap(),
            json!({"a/b": 2, "gone": null, "m~n": {"y": [1, 3]}, "new": [null, {"k": null}]})
        );
        assert_eq!(both(a, a), (json!([]), Some(json!({}))));
        assert_eq!(both("[1]", "{}").0[1]["path"], "");
    }

    #[test]
    fn files_that_are_the_same_have_a_merge_patch() {
        for text in ["{\"a\": null}", "[1, null]", "1.0", "\"x\"", "null"] {
            let patch = merge_patch(text, text).unwrap();
            assert_eq!(patch == json!({}), text.starts_with('{'), "{text}");
        }
    }

    #[test]
    fn a_merge_patch_that_would_lose_a_null_is_refused() {
        for (a, b) in [
            (r#"{"a":1}"#, r#"{"a":null}"#),
            ("{}", r#"{"a":{"b":{"c":null}}}"#),
            (r#"{"a":[1]}"#, r#"{"a":{"b":null}}"#),
            ("1", r#"{"a":null}"#),
        ] {
            let e = merge_patch(a, b).unwrap_err().to_string();
            assert!(e.contains("null") && e.contains("$[\"a\"]"), "{e}");
            json_patch(a, b).unwrap();
        }
        // One that was null and stays so is not in the patch.
        let patch = merge_patch(r#"{"a":null,"b":1}"#, r#"{"a":null,"b":2}"#).unwrap();
        assert_eq!(patch, json!({"b": 2}));
        assert_eq!(merge_patch(r#"{"a":null}"#, "null").unwrap(), Value::Null);
    }

    #[test]
    fn numbers_keep_their_digits() {
        let (patch, _) = both(r#"{"n":1}"#, r#"{"n":0.1234567890123456789012345}"#);
        assert!(patch.to_string().contains("0.1234567890123456789012345"));
        assert!(json_patch(r#"{"a":1,"a":2}"#, "{}").is_err());
        assert!(json_patch("{", "{}").is_err());
    }

    /// Random documents: each patch makes the second of the first, which both functions check
    /// themselves; here with a reader of its own.
    #[test]
    fn random_documents_survive_the_round_trip() {
        fn random(next: &mut impl FnMut(u32) -> u32, depth: u32) -> Value {
            match next(if depth == 0 { 4 } else { 7 }) {
                0 => json!(next(3)),
                1 => Value::Null,
                2 => json!(["x", "y/~"][next(2) as usize]),
                3 => json!(next(2) == 0),
                4 | 5 => (0..next(5)).map(|_| random(next, depth - 1)).collect(),
                _ => Value::Object(
                    (0..next(5))
                        .map(|_| {
                            let name = ["a", "b/", "~c", "", "0"][next(5) as usize];
                            (name.to_owned(), random(next, depth - 1))
                        })
                        .collect(),
                ),
            }
        }
        let mut seed = 2026u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) % n
        };
        let mut merges = 0;
        for _ in 0..3000 {
            let (a, b) = (random(&mut next, 3), random(&mut next, 3));
            let (patch, merge) = both(&a.to_string(), &b.to_string());
            assert_eq!(apply(a.clone(), &patch).unwrap(), b);
            if let Some(merge) = merge {
                assert_eq!(merged(a, &merge), b);
                merges += 1;
            }
        }
        assert!(merges > 1000, "{merges}");
    }
}
