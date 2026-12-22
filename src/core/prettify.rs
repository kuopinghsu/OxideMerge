//! Reformats JSON and XML so that layout differences (indentation, line breaks, key order)
//! do not show up as changes.

use std::fmt::Write;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Json,
    Xml,
}

pub const JSON_EXTS: &[&str] = &["json", "geojson", "jsonl", "har", "ipynb", "webmanifest"];
pub const XML_EXTS: &[&str] = &[
    "xml", "xsd", "xsl", "xslt", "svg", "xaml", "csproj", "vbproj", "vcxproj", "props", "targets",
    "resx", "nuspec", "wsdl", "pom", "plist", "config", "manifest", "rss", "atom", "gpx", "kml",
];

const HTML_EXTS: &[&str] = &["html", "htm", "xhtml", "shtml", "xht"];

/// Whether this is an HTML page rather than an XML document. The two are not the same: an
/// XHTML page opens with an XML declaration and would otherwise pass for XML, and reading
/// HTML as a tree of elements says nothing a reader of the page would recognise. `text` need
/// only be the start of the file; an XML declaration and comments before the doctype are
/// stepped over.
pub fn is_html(path: Option<&Path>, text: &str) -> bool {
    if path
        .map(super::text::extension)
        .is_some_and(|e| HTML_EXTS.contains(&e.as_str()))
    {
        return true;
    }
    let mut head = text.trim_start_matches('\u{feff}').trim_start();
    loop {
        let rest = if let Some(rest) = head.strip_prefix("<?xml") {
            rest.split_once("?>")
        } else if let Some(rest) = head.strip_prefix("<!--") {
            rest.split_once("-->")
        } else {
            break;
        };
        head = rest.map_or("", |(_, after)| after).trim_start();
    }
    let start: String = head
        .chars()
        .take(16)
        .collect::<String>()
        .to_ascii_lowercase();
    start.starts_with("<!doctype html") || start.starts_with("<html")
}

/// The format of a file, from its extension, or else from how its text starts.
pub fn detect(path: Option<&Path>, text: &str) -> Option<Format> {
    if let Some(ext) = path.map(super::text::extension) {
        if JSON_EXTS.contains(&ext.as_str()) {
            return Some(Format::Json);
        }
        if XML_EXTS.contains(&ext.as_str()) {
            return Some(Format::Xml);
        }
    }
    let head = text.trim_start_matches('\u{feff}').trim_start();
    if head.starts_with("<?xml") {
        Some(Format::Xml)
    } else if (head.starts_with('{') || head.starts_with('['))
        && serde_json::from_str::<serde_json::Value>(text).is_ok()
    {
        Some(Format::Json)
    } else {
        None
    }
}

/// `text` reformatted, or `None` when it is not valid in that format.
pub fn format(text: &str, format: Format) -> Option<String> {
    match format {
        Format::Json => json(text),
        Format::Xml => xml(text),
    }
}

/// JSON with two-space indentation and object keys in alphabetical order. A file of one value
/// per line (JSON Lines) is formatted value by value.
fn json(text: &str) -> Option<String> {
    // A reformatted object keeps one value of each key: one that repeats a key is left as it
    // is written, so that a difference in a copy the reformatting would drop still shows.
    if !serde_json::Deserializer::from_str(text)
        .into_iter::<NoRepeatedKeys>()
        .all(|v| v.is_ok())
    {
        return None;
    }
    let mut out = String::new();
    let values: Vec<serde_json::Value> = serde_json::Deserializer::from_str(text)
        .into_iter()
        .collect::<Result<_, _>>()
        .ok()?;
    if values.is_empty() {
        return None;
    }
    for v in &values {
        write_json(&mut out, v, 0);
        out.push('\n');
    }
    Some(out)
}

/// A JSON value read only to check that no object in it has a key twice.
struct NoRepeatedKeys;

impl<'de> serde::Deserialize<'de> for NoRepeatedKeys {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::{self, MapAccess, SeqAccess, Visitor};
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = NoRepeatedKeys;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut seen = std::collections::HashSet::new();
                while let Some(key) = map.next_key::<String>()? {
                    if !seen.insert(key) {
                        return Err(de::Error::custom("a key is repeated"));
                    }
                    map.next_value::<NoRepeatedKeys>()?;
                }
                Ok(NoRepeatedKeys)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<NoRepeatedKeys>()?.is_some() {}
                Ok(NoRepeatedKeys)
            }
            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(NoRepeatedKeys)
            }
            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                Ok(NoRepeatedKeys)
            }
            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
                Ok(NoRepeatedKeys)
            }
            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(NoRepeatedKeys)
            }
            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
                Ok(NoRepeatedKeys)
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(NoRepeatedKeys)
            }
        }
        d.deserialize_any(V)
    }
}

fn write_json(out: &mut String, v: &serde_json::Value, depth: usize) {
    use serde_json::Value;
    let pad = |out: &mut String, d: usize| {
        for _ in 0..d {
            out.push_str("  ");
        }
    };
    match v {
        Value::Array(items) if !items.is_empty() => {
            out.push_str("[\n");
            for (i, item) in items.iter().enumerate() {
                pad(out, depth + 1);
                write_json(out, item, depth + 1);
                out.push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
            }
            pad(out, depth);
            out.push(']');
        }
        Value::Object(map) if !map.is_empty() => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push_str("{\n");
            for (i, k) in keys.iter().enumerate() {
                pad(out, depth + 1);
                let _ = write!(out, "{}: ", Value::String((*k).clone()));
                write_json(out, &map[*k], depth + 1);
                out.push_str(if i + 1 < keys.len() { ",\n" } else { "\n" });
            }
            pad(out, depth);
            out.push('}');
        }
        other => {
            let _ = write!(out, "{other}");
        }
    }
}

/// XML with one element per line, indented by two spaces. Text between tags is trimmed;
/// comments, CDATA and processing instructions are kept.
fn xml(text: &str) -> Option<String> {
    use quick_xml::events::{BytesText, Event};
    let mut reader = quick_xml::Reader::from_str(text.trim_start_matches('\u{feff}'));
    let mut writer = quick_xml::Writer::new_with_indent(Vec::new(), b' ', 2);
    let mut elements = 0;
    // Text arrives in pieces split at entity references; it is trimmed as a whole, in its
    // escaped form, and dropped when it is only the whitespace between tags.
    let mut run = String::new();
    loop {
        let event = reader.read_event().ok()?;
        match &event {
            Event::Text(t) => {
                run.push_str(t);
                continue;
            }
            Event::GeneralRef(r) => {
                run.push('&');
                run.push_str(r);
                run.push(';');
                continue;
            }
            _ => {}
        }
        let piece = run.trim();
        if !piece.is_empty() {
            writer
                .write_event(Event::Text(BytesText::from_escaped(piece)))
                .ok()?;
        }
        run.clear();
        match event {
            Event::Eof => break,
            e => {
                if matches!(e, Event::Start(_) | Event::Empty(_)) {
                    elements += 1;
                }
                writer.write_event(e).ok()?;
            }
        }
    }
    if elements == 0 {
        return None;
    }
    let mut s = String::from_utf8(writer.into_inner()).ok()?;
    s.push('\n');
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_with_a_repeated_key_is_left_as_written() {
        assert_eq!(
            format(r#"{"timeout": 5, "timeout": 30}"#, Format::Json),
            None
        );
        assert_eq!(format(r#"[{"a": {"b": 1, "b": 2}}]"#, Format::Json), None);
        assert_eq!(
            format("{\"a\": 1}\n{\"a\": 1, \"a\": 1}\n", Format::Json),
            None
        );
        // The same key in different objects, escaped spellings and exact numbers still format.
        assert_eq!(
            format(r#"{"b": {"a": 1}, "a": {"a": 12345678901234567890.5}}"#, Format::Json)
                .unwrap(),
            "{\n  \"a\": {\n    \"a\": 12345678901234567890.5\n  },\n  \"b\": {\n    \"a\": 1\n  }\n}\n"
        );
        assert_eq!(format(r#"{"a": 1, "a": 2}"#, Format::Json), None);
    }

    #[test]
    fn an_html_page_is_not_taken_for_an_xml_document() {
        let page = "<!DOCTYPE html>\n<html><body><table></table></body></html>\n";
        let xhtml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html>\n<html></html>\n";
        assert!(is_html(None, page));
        assert!(is_html(None, xhtml));
        assert!(is_html(None, "\u{feff}  \n<HTML>\n"));
        let commented =
            "<?xml version=\"1.0\"?>\n<!-- generated -->\n<!-- twice -->\n<!DOCTYPE html>\n";
        assert!(is_html(None, commented));
        assert!(!is_html(None, "<!-- a feed -->\n<rss/>\n"));
        assert!(is_html(Some(Path::new("page.htm")), "anything"));
        assert!(is_html(Some(Path::new("source.html")), ""));
        // An XML document, including one named like a page, is not HTML.
        assert!(!is_html(None, "<?xml version=\"1.0\"?>\n<catalog/>\n"));
        assert!(!is_html(None, "<catalog><item/></catalog>"));
        assert!(!is_html(
            Some(Path::new("a.xml")),
            "<?xml version=\"1.0\"?>"
        ));
        assert!(!is_html(None, "{\"a\": 1}"));
        // An XHTML page would otherwise pass for XML on its declaration alone.
        assert_eq!(detect(None, xhtml), Some(Format::Xml));
    }

    #[test]
    fn formats_json_and_xml_the_same_way_whatever_their_layout() {
        let a = r#"{"b": [1, 2], "a": {"y": null, "x": "s"}, "e": {}}"#;
        let b = "{\n    \"a\": {\"x\": \"s\", \"y\": null},\n \"e\": {},\n\t\"b\": [1,\n 2]\n}";
        let fa = format(a, Format::Json).unwrap();
        assert_eq!(fa, format(b, Format::Json).unwrap());
        assert_eq!(
            fa,
            "{\n  \"a\": {\n    \"x\": \"s\",\n    \"y\": null\n  },\n  \"b\": [\n    1,\n    2\n  ],\n  \"e\": {}\n}\n"
        );
        assert!(format("{oops", Format::Json).is_none());
        assert_eq!(
            format("{\"a\":1}\n{\"b\":2}\n", Format::Json).unwrap(),
            "{\n  \"a\": 1\n}\n{\n  \"b\": 2\n}\n"
        );

        let x = "<?xml version=\"1.0\"?><root><a k=\"v\">text</a><!-- c --><b/></root>";
        let fx = format(x, Format::Xml).unwrap();
        assert_eq!(
            fx,
            "<?xml version=\"1.0\"?>\n<root>\n  <a k=\"v\">text</a>\n  <!-- c -->\n  <b/>\n</root>\n"
        );
        let y =
            "<?xml version=\"1.0\"?>\n<root>\n<a k=\"v\">\n  text\n</a>\n<!-- c -->\n<b/></root>";
        assert_eq!(format(y, Format::Xml).unwrap(), fx);
        assert!(format("<a><b></a>", Format::Xml).is_none());
        assert_eq!(
            format("<a>\n  x &amp; y &lt;z&gt;\n</a>", Format::Xml).unwrap(),
            "<a>x &amp; y &lt;z&gt;</a>\n"
        );

        assert_eq!(detect(Some(Path::new("x.JSON")), ""), Some(Format::Json));
        assert_eq!(
            detect(None, "  <?xml version='1.0'?><a/>"),
            Some(Format::Xml)
        );
        assert_eq!(detect(None, "[1, 2]"), Some(Format::Json));
        assert_eq!(detect(Some(Path::new("x.txt")), "{ not json"), None);
    }
}
