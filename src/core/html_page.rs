//! A page of plain tables, for the reports of the command line. Everything put on it is escaped,
//! since most of it comes from the compared files.
use super::xml_report::esc;
use std::fmt::Write;

pub struct Page(String);

impl Page {
    pub fn new(title: &str) -> Page {
        let title = esc(title);
        Page(format!(
            "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\">\
             <meta name=\"viewport\" content=\"width=device-width\">\
             <title>OxideMerge {}</title><style>\
             :root{{color-scheme:light dark}}body{{font:15px system-ui;margin:2rem}}\
             table{{border-collapse:collapse;margin:0 0 1.5rem}}\
             th,td{{border:1px solid #8886;padding:.25rem .6rem;text-align:left;vertical-align:top}}\
             code{{font:13px ui-monospace,monospace;overflow-wrap:anywhere;white-space:pre-wrap}}\
             .scroll{{overflow-x:auto}}</style><h1>{title}</h1>",
            title.to_lowercase()
        ))
    }

    /// The result, in bold.
    pub fn outcome(&mut self, text: &str) {
        let _ = write!(self.0, "<p><strong>{}</strong></p>", esc(text));
    }

    pub fn heading(&mut self, text: &str) {
        let _ = write!(self.0, "<h2>{}</h2>", esc(text));
    }

    pub fn list(&mut self, items: &[String]) {
        if items.is_empty() {
            return;
        }
        self.0.push_str("<ul>");
        for item in items {
            let _ = write!(self.0, "<li>{}</li>", esc(item));
        }
        self.0.push_str("</ul>");
    }

    /// A table under a heading of its own, or nothing without rows. `omitted` rows were left out.
    pub fn table(&mut self, title: &str, heads: &[&str], rows: Vec<Vec<String>>, omitted: usize) {
        if rows.is_empty() {
            return;
        }
        let out = &mut self.0;
        let title = esc(title);
        let _ = write!(out, "<h2>{title}</h2><div class=\"scroll\"><table><tr>");
        for head in heads {
            let _ = write!(out, "<th scope=\"col\">{}</th>", esc(head));
        }
        out.push_str("</tr>");
        for row in rows {
            out.push_str("<tr>");
            for cell in row {
                let _ = write!(out, "<td><code>{}</code></td>", esc(&cell));
            }
            out.push_str("</tr>");
        }
        out.push_str("</table></div>");
        if omitted > 0 {
            let _ = write!(out, "<p>{omitted} more are not listed.</p>");
        }
    }

    pub fn finish(self) -> String {
        self.0 + "</html>\n"
    }
}
