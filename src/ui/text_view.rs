//! File compare / merge view for text files (2-way and 3-way).

use crate::config::{Config, TextLayout};
use crate::core::comments;
use crate::core::diff::{self, BlockKind, DiffOptions, DiffResult, InlineMode, SyncPoint};
use crate::core::edit;
use crate::core::patch::{self, PatchStyle};
use crate::core::prettify;
use crate::core::report::side_name;
use crate::core::rules::{self, RuleDraft, RuleKind, RuleSet};
use crate::core::saved::{SavedCompare, SavedPane};
use crate::core::table;
use crate::core::table_match::{self, KeyColumn, RowState, TableDiff, TableMatch};
use crate::core::text::{self, Eol, TextDoc, TextEncoding, COMMON_ENCODINGS};
use crate::i18n::{tr, trf};
use crate::ui::commands::Cmd;
use crate::ui::file_dialog::Ask;
use crate::ui::icons;
use crate::ui::markdown_view::{MarkdownView, Prepared};
use crate::ui::syntax::{self, LineSpans};
use crate::ui::theme::{self, Colors};
use crate::ui::widgets::{self, Icon, Mark, Outcome};
use egui::text::{CCursor, LayoutJob};
use egui::{
    pos2, vec2, Align2, Color32, FontId, Galley, Key, Modifiers, Rect, RichText, Sense, Stroke,
    StrokeKind, TextFormat, Ui,
};
use regex::Regex;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::time::SystemTime;

pub struct Pane {
    pub doc: TextDoc,
    hl: Option<Vec<LineSpans>>,
    hl_rx: Option<Receiver<Option<Vec<LineSpans>>>>,
    hl_dirty: bool,
    hl_dark: bool,
    /// The [`syntax::style_key`] the highlighting was last started with.
    hl_style: u64,
    /// Too large to highlight within the budget of the options; said once in the status bar.
    hl_over_budget: bool,
    /// What to say of a file found over the budget, which is worth saying only if it has a
    /// syntax.
    hl_note: Option<HlNote>,
    /// The budget (MiB) the highlighting was last started or refused with.
    hl_limit: u32,
    /// Number of times this pane was saved; undo snapshots from before a save are unsaved changes.
    saves: u64,
    /// Modification time of the file when it was loaded or saved.
    disk_time: Option<SystemTime>,
    /// The document as loaded while a reformatted (JSON / XML) copy is shown instead.
    original: Option<TextDoc>,
    /// Hashes of the lines as loaded, to tell which lines were edited since.
    baseline: Vec<u32>,
    /// Lines inserted or changed since the document was loaded.
    edited: HashSet<usize>,
}

/// The status bar's word on a file over the highlighting budget, with the part of the budget
/// it goes over.
enum HlNote {
    /// Waiting to hear whether the file has a syntax.
    Asked(Receiver<bool>, syntax::Over),
    /// It has: to be said with the other panes' notes.
    Due(syntax::Over),
}

/// Modification time of a document's file. Documents with a description (unpacked or
/// generated text) do not mirror their file, so they are not watched.
/// Where the sign of a changed line starts in the gutter of the text compare, after the
/// bookmark and edit marks.
const SIGN_X: f32 = 10.0;

/// The space the user chose to add under each line, in range.
fn line_spacing(cfg: &Config) -> f32 {
    cfg.line_spacing.clamp(0.0, crate::config::LINE_SPACING_MAX)
}

const MAC: bool = cfg!(target_os = "macos");

/// Whether `m` moves or deletes by word: Option on macOS (`mac`), Ctrl on Windows and Linux,
/// with Shift to select.
fn word_key_on(mac: bool, m: Modifiers) -> bool {
    if mac {
        m.alt && !m.mac_cmd && !m.ctrl
    } else {
        m.ctrl && !m.alt
    }
}

fn disk_time(doc: &TextDoc) -> Option<SystemTime> {
    if doc.description.is_some() {
        return None;
    }
    std::fs::metadata(doc.path.as_ref()?).ok()?.modified().ok()
}

impl Pane {
    fn new(doc: TextDoc) -> Self {
        let disk_time = disk_time(&doc);
        let baseline = line_hashes(&doc.lines);
        Pane {
            doc,
            hl: None,
            hl_rx: None,
            hl_dirty: true,
            hl_dark: false,
            hl_style: 0,
            hl_over_budget: false,
            hl_note: None,
            hl_limit: 0,
            saves: 0,
            disk_time,
            original: None,
            baseline,
            edited: HashSet::new(),
        }
    }

    /// Takes the current lines as the unedited state.
    fn reset_baseline(&mut self) {
        self.baseline = line_hashes(&self.doc.lines);
        self.edited.clear();
    }

    /// Reads the file of the pane again, as it is on disk now.
    fn reload(&mut self) -> Result<(), String> {
        let Some(path) = self.doc.path.clone() else {
            return Ok(());
        };
        let mut d = text::load_doc(&path, Some(self.doc.encoding)).map_err(|e| e.to_string())?;
        d.read_only = self.doc.read_only;
        d.compare_only = self.doc.compare_only;
        if d.lines != self.doc.lines {
            self.hl_dirty = true;
        }
        if d.lines != self.doc.lines || format_of(&d) != format_of(&self.doc) {
            // Undo steps from before hold text that is no longer the file's.
            self.saves += 1;
        }
        self.doc = d;
        self.disk_time = disk_time(&self.doc);
        self.reset_baseline();
        Ok(())
    }
}

/// A 32-bit hash of each line: half the memory of a full hash for every line of a large file,
/// and two lines with the same hash only hide one line's edit marker.
fn line_hashes(lines: &[String]) -> Vec<u32> {
    use std::hash::{Hash, Hasher};
    lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            crate::core::cancel::check_every(i, 1 << 16);
            let mut h = std::collections::hash_map::DefaultHasher::new();
            l.hash(&mut h);
            h.finish() as u32
        })
        .collect()
}

/// Lines of `new` inserted or changed since the lines hashed in `old`.
fn edited_lines(old: &[u32], new: &[String]) -> HashSet<usize> {
    let new = line_hashes(new);
    if old == new {
        return HashSet::new();
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(300);
    similar::capture_diff_deadline(
        similar::Algorithm::Myers,
        old,
        0..old.len(),
        &new,
        0..new.len(),
        Some(deadline),
    )
    .iter()
    .filter(|op| op.tag() != similar::DiffTag::Equal)
    .flat_map(|op| op.new_range())
    .collect()
}

/// Where each line of `old` ended up in `new`, and whether it is still there (deleted lines map
/// to where they were). With `edited`, lines replaced by as many others count as still there,
/// each as the line that took its place.
fn line_map(old: &[String], new: &[String], edited: bool) -> Vec<(usize, bool)> {
    let mut map = vec![(0, false); old.len()];
    // Bounded in time: past the deadline the map is coarser but still valid.
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(100);
    for op in
        similar::capture_diff_slices_deadline(similar::Algorithm::Myers, old, new, Some(deadline))
    {
        let (tag, o, n) = op.as_tag_tuple();
        let kept = tag == similar::DiffTag::Equal
            || (edited && tag == similar::DiffTag::Replace && o.len() == n.len());
        for (k, i) in o.enumerate() {
            map[i] = if kept {
                (n.start + k, true)
            } else {
                (n.start, false)
            };
        }
    }
    map
}

/// A reformatted, read-only copy of `doc` when it is JSON or XML whose layout changes.
fn prettified(doc: &TextDoc) -> Option<TextDoc> {
    let text = doc.text();
    let format = prettify::detect(doc.path.as_deref(), &text)?;
    let pretty = prettify::format(&text, format)?;
    let mut d = TextDoc::from_text(doc.path.clone(), &pretty);
    if d.lines == doc.lines {
        return None;
    }
    d.encoding = doc.encoding;
    d.bom = doc.bom;
    d.syntax = doc.syntax.clone();
    d.read_only = true;
    d.compare_only = true;
    let name = doc
        .description
        .clone()
        .or_else(|| doc.path.as_ref().map(|p| p.display().to_string()))
        .unwrap_or_else(|| tr("untitled").to_string());
    d.description = Some(format!("{name} [{}]", tr("label.formatted")));
    Some(d)
}

/// For each stretch between two of the sorted `cuts`, which of `ranges` it starts in, the
/// first of them if there are several.
fn covering<'a>(
    cuts: &[usize],
    ranges: impl Iterator<Item = &'a Range<usize>>,
) -> Vec<Option<usize>> {
    let mut found = vec![None; cuts.len().saturating_sub(1)];
    for (i, r) in ranges.enumerate() {
        let from = cuts.partition_point(|&c| c < r.start).min(found.len());
        for (slot, &at) in found[from..].iter_mut().zip(&cuts[from..]) {
            if at >= r.end {
                break;
            }
            slot.get_or_insert(i);
        }
    }
    found
}

/// Whether `re` matches nothing at every place, as `x*` does: then its empty matches are not
/// ones to go to. Those of `$`, `^` or `^$` are: they are at one place of a line, or of some.
fn matches_empty_everywhere(re: &Regex) -> bool {
    // A character such a pattern passes over, with an empty match before and after it: one
    // that is no word character, and one that is, for `x*` made a whole word (`\b(?:x*)\b`),
    // which matches nothing at every word's start and end.
    ["\u{1}", "a"]
        .into_iter()
        .any(|probe| re.find_iter(probe).filter(|m| m.is_empty()).count() >= 2)
}

/// The matches of `re` in `line` that find goes to: without the empty ones when `re`
/// [`matches_empty_everywhere`].
fn line_matches<'a>(
    re: &'a Regex,
    line: &'a str,
    empty_everywhere: bool,
) -> impl Iterator<Item = Range<usize>> + 'a {
    re.find_iter(line)
        .map(|m| m.range())
        .filter(move |m| !(empty_everywhere && m.is_empty()))
}

/// The text that stands out wherever it is in the files: what is selected with the text
/// caret, or the word the caret is in.
struct SameText {
    text: String,
    /// Only where it is a whole word.
    whole_word: bool,
}

impl SameText {
    fn ranges(&self, line: &str) -> Vec<Range<usize>> {
        let line = clip_line(line);
        if self.whole_word {
            edit::whole_word_matches(line, &self.text)
        } else {
            line.match_indices(&self.text)
                .map(|(i, m)| i..i + m.len())
                .collect()
        }
    }
}

/// What a [`HighlightCache`] holds the highlights of: the find (when its matches are shown)
/// and the text pointed out, as whole word or not.
type HighlightKey = (Option<FindKey>, Option<(String, bool)>);

/// The find matches and the places of the same text found in the lines drawn, by (pane,
/// line), each with the text it was found in, so that a line drawn frame after frame is
/// searched only when it, the find or the text pointed out changes.
#[derive(Default)]
struct HighlightCache {
    key: Option<HighlightKey>,
    lines: HashMap<(usize, usize), CachedHighlights>,
}

struct CachedHighlights {
    /// The part of the line drawn ([`clip_line`]), and [`rest_hash`] of the rest.
    text: String,
    rest: u64,
    hits: Vec<Range<usize>>,
    same: Vec<Range<usize>>,
}

/// Lines kept in a [`HighlightCache`]: many screens' worth, so scrolling back finds them.
const HIGHLIGHT_CACHE_LINES: usize = 1024;

/// A line being typed in its own editor in one pane (see [`TextView::begin_edit`]).
struct EditState {
    row: usize,
    pane: usize,
    text: String,
    focus: bool,
}

/// A column (rectangular) selection: the same display columns of the rows from `anchor` to
/// `head` in one pane. Each end is (row, column); equal columns make a caret on every row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColSel {
    pub pane: usize,
    pub anchor: (usize, usize),
    pub head: (usize, usize),
}

/// Where the view was, by source line, while the comparison is computed again: the line at the
/// top, the cursor row's line and the column selection's lines, so that an edit that adds or
/// removes rows above them leaves the same text in view rather than the same row numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct HeldView {
    /// (pane, line, how far into its row the view is scrolled, in display lines).
    top: Option<(usize, usize, f32)>,
    /// (pane, line) of the cursor row.
    cursor: Option<(usize, usize)>,
    /// (pane, anchor line, head line) of the column selection.
    col: Option<(usize, usize, usize)>,
}

/// The text caret of a pane: where typing goes, and the other end of its selection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Caret {
    pub pane: usize,
    pub pos: edit::Pos,
    pub anchor: edit::Pos,
    /// The display column that Up and Down keep to.
    want: Option<usize>,
}

impl Caret {
    fn range(&self) -> (edit::Pos, edit::Pos) {
        (self.pos.min(self.anchor), self.pos.max(self.anchor))
    }

    fn has_selection(&self) -> bool {
        self.pos != self.anchor
    }
}

/// A comparison slower than this (in milliseconds) waits while typing goes on in a line.
const SLOW_REDIFF_MS: f32 = 8.0;
/// How long typing pauses (in seconds) before a comparison it put off is done.
const TYPING_PAUSE: f64 = 0.3;

/// The caret with the text the input method is composing at it.
struct CaretState {
    at: Caret,
    preedit: String,
    /// The other carets of the same pane, added with Ctrl+click (⌘-click on macOS) or Ctrl+Alt
    /// with Up or Down; `at` is the primary one, the last added, which the view follows.
    others: Vec<Caret>,
    /// Set while one key is applied at each caret in turn: edits then only change the lines.
    batch: Option<Batch>,
}

/// What applying one key at several carets did so far.
#[derive(Clone, Copy, Debug)]
struct Batch {
    changed: bool,
    /// Every edit was typing within a line, so the step can join the one before it.
    typing: bool,
}

/// Sorts `carets` (the primary one marked) and merges those that overlap or meet at a bare
/// caret, keeping the primary mark on the merged one.
fn merge_carets(carets: &mut Vec<(Caret, bool)>) {
    carets.sort_by_key(|(c, _)| c.range());
    let mut out: Vec<(Caret, bool)> = Vec::with_capacity(carets.len());
    for (c, primary) in carets.drain(..) {
        if let Some((last, last_primary)) = out.last_mut() {
            let (a0, a1) = last.range();
            let (b0, b1) = c.range();
            let touch = b0 == a1 && (!c.has_selection() || !last.has_selection());
            if b0 < a1 || touch || (b0, b1) == (a0, a1) {
                let (lo, hi) = (a0.min(b0), a1.max(b1));
                // The merged caret keeps the direction of the primary one, or of the first.
                let forward = if primary && !*last_primary {
                    c.pos >= c.anchor
                } else {
                    last.pos >= last.anchor
                };
                let (anchor, pos) = if forward { (lo, hi) } else { (hi, lo) };
                last.anchor = anchor;
                last.pos = pos;
                last.want = if primary { c.want } else { last.want };
                *last_primary |= primary;
                continue;
            }
        }
        out.push((c, primary));
    }
    *carets = out;
}

/// Where position `p` of the text is after an edit before it changed the line count from
/// `old_len`: `tail` is what followed `p` on its line, which the edit did not touch.
fn shift_past_edit(after: &[String], old_len: usize, p: edit::Pos, tail: &str) -> edit::Pos {
    let line = p.0 as isize + after.len() as isize - old_len as isize;
    if let Some(t) = usize::try_from(line).ok().and_then(|l| after.get(l)) {
        if t.ends_with(tail) {
            return (line as usize, t.len() - tail.len());
        }
    }
    edit::clamp(after, (line.max(0) as usize, p.1))
}

/// What a key or input event asks of the caret, in the order they came.
enum CaretInput {
    Text(String),
    Paste(String),
    Copy,
    Cut,
    Key(Key, Modifiers),
}

impl ColSel {
    fn rows(&self) -> (usize, usize) {
        let (a, b) = (self.anchor.0, self.head.0);
        (a.min(b), a.max(b))
    }

    fn cols(&self) -> std::ops::Range<usize> {
        let (a, b) = (self.anchor.1, self.head.1);
        a.min(b)..a.max(b)
    }
}

#[derive(Default)]
pub struct FindState {
    pub open: bool,
    pub query: String,
    pub match_case: bool,
    pub whole_word: bool,
    pub regex: bool,
    pub focus: bool,
    pub show_replace: bool,
    pub replace: String,
    /// Whether a field or button of the find bar had the keys when it was last drawn.
    focused: bool,
    /// The text selected in the files that *Find* took as the query, as it was before
    /// escaping: the query follows *Regular expression* being switched while it is that text.
    taken: Option<String>,
}

impl FindState {
    /// After *Regular expression* was switched: a query taken from the files is escaped or
    /// put back as it was, so that it still finds that text.
    fn retake_query(&mut self) {
        let Some(text) = &self.taken else { return };
        let escaped = regex::escape(text);
        if self.regex && self.query == *text {
            self.query = escaped;
        } else if !self.regex && self.query == escaped {
            self.query = text.clone();
        }
    }
}

/// The query, match case, whole word and regular expression settings of a search.
type FindKey = (String, bool, bool, bool);

impl FindState {
    fn key(&self) -> FindKey {
        (
            self.query.clone(),
            self.match_case,
            self.whole_word,
            self.regex,
        )
    }
}

/// The pattern of a find query: the text itself unless `regex`, case-insensitive unless
/// `match_case`, and only at word boundaries with `whole_word`.
pub fn find_regex(
    query: &str,
    match_case: bool,
    whole_word: bool,
    regex: bool,
) -> Result<Regex, regex::Error> {
    let body = if regex {
        query.to_string()
    } else {
        regex::escape(query)
    };
    let body = if whole_word {
        format!(r"\b(?:{body})\b")
    } else {
        body
    };
    regex::RegexBuilder::new(&body)
        .case_insensitive(!match_case)
        .build()
}

/// Replaces every match of `re` in `lines`; `$1`-style groups are expanded only for regex
/// searches. Returns how many matches were replaced. Like the find, a pattern that matches
/// nothing everywhere, such as `x*`, replaces only where it matches some text.
#[cfg(test)]
pub fn replace_all(lines: &mut [String], re: &Regex, with: &str, expand: bool) -> usize {
    let (n, changed) = replaced_lines(lines, re, with, expand);
    for (l, text) in changed {
        lines[l] = text;
    }
    n
}

/// What *Replace All* ([`TextView::replace_everywhere`]) makes of `lines`: how many matches it replaces, and each line it
/// changes (its index and new text), leaving `lines` as they are.
fn replaced_lines(
    lines: &[String],
    re: &Regex,
    with: &str,
    expand: bool,
) -> (usize, Vec<(usize, String)>) {
    let empty_everywhere = matches_empty_everywhere(re);
    let mut n = 0;
    let mut changed = Vec::new();
    for (l, line) in lines.iter().enumerate() {
        let mut out = String::new();
        let mut last = 0;
        let mut here = 0;
        // Groups are looked for only in the matches, and only when they are expanded: that
        // takes the regex engine several times longer than finding the matches.
        for m in line_matches(re, line, empty_everywhere) {
            out.push_str(&line[last..m.start]);
            match expand.then(|| re.captures_at(line, m.start)).flatten() {
                Some(caps) => caps.expand(with, &mut out),
                None => out.push_str(with),
            }
            last = m.end;
            here += 1;
        }
        if here == 0 {
            continue;
        }
        n += here;
        out.push_str(&line[last..]);
        changed.push((l, out));
    }
    (n, changed)
}

struct Snapshot {
    /// The lines of each pane. Below the top of its stack, a step keeps only the lines between
    /// the ones it shares with the step above, which `kept` counts.
    lines: Vec<Vec<String>>,
    /// For each pane, how many of the first and the last lines of the step above this step
    /// has too, and were left out of `lines`.
    kept: Vec<(usize, usize)>,
    modified: Vec<bool>,
    saves: Vec<u64>,
    /// The format of each pane before this step, where the step changed it.
    formats: Vec<Option<DocumentFormat>>,
    /// The synchronization points before this step, so that undo brings back the ones whose
    /// lines the step deleted.
    sync_points: Vec<SyncPoint>,
    /// The carets, the primary one first, when there were several: undo and redo put them back.
    carets: Vec<Caret>,
}

impl Snapshot {
    /// Leaves out of each pane the first and last lines `above`, all of whose lines are kept,
    /// has too.
    fn share_with(&mut self, above: &Snapshot) {
        for (i, lines) in self.lines.iter_mut().enumerate() {
            let Some(other) = above.lines.get(i) else {
                continue;
            };
            let head = lines.iter().zip(other).take_while(|(a, b)| a == b).count();
            let room = lines.len().min(other.len()) - head;
            let tail = lines
                .iter()
                .rev()
                .zip(other.iter().rev())
                .take(room)
                .take_while(|(a, b)| a == b)
                .count();
            let len = lines.len();
            lines.truncate(len - tail);
            lines.drain(..head);
            lines.shrink_to_fit();
            self.kept[i] = (head, tail);
        }
    }

    /// Puts back the lines [`share_with`](Self::share_with) left out, from `above`.
    fn unshare(&mut self, above: &Snapshot) {
        for (i, lines) in self.lines.iter_mut().enumerate() {
            let (head, tail) = std::mem::take(&mut self.kept[i]);
            if head + tail == 0 {
                continue;
            }
            let other = &above.lines[i];
            let mut whole = Vec::with_capacity(head + lines.len() + tail);
            whole.extend_from_slice(&other[..head]);
            whole.append(lines);
            whole.extend_from_slice(&other[other.len() - tail..]);
            *lines = whole;
        }
    }

    /// The lines this step holds.
    fn size(&self) -> usize {
        self.lines.iter().map(Vec::len).sum()
    }
}

/// Puts `s` on top of `steps`; the step below then keeps only the lines it does not share
/// with `s`.
fn push_step(steps: &mut Vec<Snapshot>, s: Snapshot) {
    if let Some(below) = steps.last_mut() {
        below.share_with(&s);
    }
    steps.push(s);
}

/// How many of the oldest undo steps go, given the lines each step holds, oldest first. Steps
/// below the top keep only the lines they changed; past 200 steps, or once the steps that stay
/// below the top hold more than five million lines, the oldest go, keeping at least ten.
fn undo_overflow(sizes: &[usize]) -> usize {
    let mut drop = sizes.len().saturating_sub(200);
    let below_top = sizes.len().saturating_sub(1);
    let mut held: usize = sizes[drop.min(below_top)..below_top].iter().sum();
    while held > 5_000_000 && sizes.len() - drop > 10 {
        held -= sizes[drop];
        drop += 1;
    }
    drop
}

/// Takes the top step off `steps`, and makes the one below it whole again.
fn pop_step(steps: &mut Vec<Snapshot>) -> Option<Snapshot> {
    let s = steps.pop()?;
    if let Some(below) = steps.last_mut() {
        below.unshare(&s);
    }
    Some(s)
}

/// Save-format state shared by merge operations and their undo snapshots.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DocumentFormat {
    encoding: TextEncoding,
    bom: bool,
    eol: Eol,
    final_newline: bool,
    mixed_eol: bool,
    original_eols: Vec<Option<Eol>>,
    preserve_eols: bool,
}

impl DocumentFormat {
    fn restore(self, doc: &mut TextDoc) {
        doc.encoding = self.encoding;
        doc.bom = self.bom;
        doc.eol = self.eol;
        doc.final_newline = self.final_newline;
        doc.mixed_eol = self.mixed_eol;
        doc.original_eols = self.original_eols;
        doc.preserve_eols = self.preserve_eols;
    }
}

fn format_of(doc: &TextDoc) -> DocumentFormat {
    DocumentFormat {
        encoding: doc.encoding,
        bom: doc.bom,
        eol: doc.eol,
        final_newline: doc.final_newline,
        mixed_eol: doc.mixed_eol,
        original_eols: doc.original_eols.clone(),
        preserve_eols: doc.preserve_eols,
    }
}

/// Key column `column`: by its header name when there is a header row and the name is
/// usable, else by position.
fn key_column(names: &[String], column: usize, header: bool) -> KeyColumn {
    match names.get(column) {
        Some(name) if header && !name.is_empty() => KeyColumn::Name(name.clone()),
        _ => KeyColumn::Index(column),
    }
}

fn key_label(key: &KeyColumn, names: &[String]) -> String {
    match key {
        KeyColumn::Name(name) => name.clone(),
        KeyColumn::Index(i) => match names.get(*i) {
            Some(name) if !name.is_empty() => format!("{} ({name})", i + 1),
            _ => format!("{} {}", tr("table.column"), i + 1),
        },
    }
}

/// A numeric tolerance as typed: "0.01" is absolute, "1%" relative, empty is none.
fn parse_tolerance(text: &str) -> Option<(f64, f64)> {
    let text = text.trim();
    if text.is_empty() {
        return Some((0.0, 0.0));
    }
    let (number, relative) = match text.strip_suffix('%') {
        Some(n) => (n.trim(), true),
        None => (text, false),
    };
    let value = number
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)?;
    Some(if relative {
        (0.0, value / 100.0)
    } else {
        (value, 0.0)
    })
}

fn tolerance_text(m: &TableMatch) -> String {
    // Rounded to 12 digits, so 7% is not shown as 7.000000000000001%.
    let short = |x: f64| format!("{x:.11e}").parse::<f64>().unwrap_or(x).to_string();
    if m.rel_tolerance > 0.0 {
        format!("{}%", short(m.rel_tolerance * 100.0))
    } else if m.abs_tolerance > 0.0 {
        short(m.abs_tolerance)
    } else {
        String::new()
    }
}

fn problem_text(problem: &table_match::Problem) -> String {
    use table_match::Problem;
    match problem {
        Problem::MissingKey { side, column } => trf(
            "table.err_missing_key",
            &[
                ("column", column.clone()),
                ("side", side_name(*side, 2).to_string()),
            ],
        ),
        Problem::DuplicateKeyColumn { side, column } => trf(
            "table.err_duplicate_key_column",
            &[
                ("column", column.clone()),
                ("side", side_name(*side, 2).to_string()),
            ],
        ),
        Problem::NoHeader => tr("table.err_no_header").to_string(),
        Problem::TooLarge => trf(
            "table.err_too_large",
            &[("count", table_match::MAX_RECORDS.to_string())],
        ),
        Problem::Cancelled => tr("table.err_cancelled").to_string(),
        Problem::Failed => tr("table.err_failed").to_string(),
    }
}

/// Records, both sides together, above which matching by key runs in the background.
const BACKGROUND_RECORDS: usize = 100_000;

/// Matches the records of `a` and `b` by the key columns of `m`, comparing cells with the
/// compare options; `stop` as in [`table_match::compare_with_stop`].
fn match_records(
    a: &table::Table,
    b: &table::Table,
    m: &TableMatch,
    opts: &DiffOptions,
    stop: &dyn Fn(usize) -> bool,
) -> Result<TableDiff, table_match::Problem> {
    let normalizer = diff::Normalizer::new(opts);
    let clean = |s: &str| {
        if opts.ignore_eol {
            s.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            s.to_string()
        }
    };
    let key = |s: &str| normalizer.key(&clean(s)).into_owned();
    let eq = |x: &str, y: &str| normalizer.close(&clean(x), &clean(y));
    let compare = table_match::Compare { key: &key, eq: &eq };
    table_match::compare_with_stop(a, b, m, &compare, stop)
}

fn warning_text(warning: &table_match::Warning) -> String {
    use table_match::Warning;
    match warning {
        Warning::DuplicateHeader { side, column } => trf(
            "table.warn_duplicate_header",
            &[
                ("column", column.clone()),
                ("side", side_name(*side, 2).to_string()),
            ],
        ),
        Warning::UnpairedColumns { side, columns } => trf(
            "table.warn_unpaired",
            &[
                ("columns", columns.join(", ")),
                ("side", side_name(*side, 2).to_string()),
            ],
        ),
        Warning::DuplicateKeys { side, records } => trf(
            "table.warn_duplicate_keys",
            &[
                ("count", records.to_string()),
                ("side", side_name(*side, 2).to_string()),
            ],
        ),
        Warning::EmptyKeys { side, records } => trf(
            "table.warn_empty_keys",
            &[
                ("count", records.to_string()),
                ("side", side_name(*side, 2).to_string()),
            ],
        ),
    }
}

/// Whether the first row of both tables reads as a header: when the two first rows share
/// nearly all their cells, as two versions of a table share their header, and read as names
/// rather than as an unchanged record (see `names_like` below); or when names stand over
/// columns of numbers more than numbers do. Otherwise it is taken as a record, which the table
/// says, as telling a header from a record goes wrong in both ways.
fn first_row_is_header(a: &table::Table, b: &table::Table) -> bool {
    let first = |t: &table::Table| -> Option<Vec<String>> {
        let r = t.records.first()?;
        Some(r.cells.iter().map(|c| c.trim().to_string()).collect())
    };
    let (Some(left), Some(right)) = (first(a), first(b)) else {
        return false;
    };
    let named = |row: &[String]| row.iter().any(|c| !c.is_empty() && !is_number(c));
    if !named(&left) || !named(&right) {
        return false;
    }
    let filled =
        |row: &[String]| -> Vec<String> { row.iter().filter(|c| !c.is_empty()).cloned().collect() };
    let (l, r) = (filled(&left), filled(&right));
    // Whether `cells` repeat the first row `row`, but for empty cells at their end, which an
    // export may add or leave out.
    let copies = |cells: &[String], row: &[String]| {
        let filled = |cells: &[String]| {
            cells
                .iter()
                .map(|c| c.trim())
                .rposition(|c| !c.is_empty())
                .map_or(0, |i| i + 1)
        };
        let n = filled(row);
        filled(cells) == n && cells[..n].iter().zip(&row[..n]).all(|(c, r)| c.trim() == r)
    };
    // Whether a number of the first row may head a column: a year, or one of three or more
    // numbers counting up across the row, such as months or weeks. Three at least, as two
    // numbers of a record, such as a least and a most, may count up by chance.
    fn year(c: &str) -> bool {
        c.len() == 4 && c.parse::<u16>().is_ok_and(|y| (1000..3000).contains(&y))
    }
    fn counting(row: &[String]) -> bool {
        let whole: Vec<Option<u64>> = row
            .iter()
            .filter(|c| is_number(c))
            .map(|c| c.parse::<u64>().ok())
            .collect();
        whole.len() >= 3
            && whole
                .windows(2)
                .all(|w| matches!(w, [Some(a), Some(b)] if *b == a + 1))
    }
    // The cells of column `column` of the records `sample`, trimmed and not empty.
    fn column_of<'a>(sample: &[&'a table::Record], column: usize) -> Vec<&'a str> {
        sample
            .iter()
            .filter_map(|r| r.cells.get(column).map(|c| c.trim()))
            .filter(|c| !c.is_empty())
            .collect()
    }
    // The records below the first row `row` that are looked at, worked out once a table. A
    // table made of several exports repeats its header, and those copies are left out; but
    // only when a name in the row, or a year or a count heading a column, stands over a
    // column of numbers without them, as a record may also be repeated, such as a line of a
    // log, and its copies then count. Past the first thousand records no more are looked at,
    // so a table of the same row over and over is not read to its end.
    fn sample<'a>(
        t: &'a table::Table,
        row: &[String],
        copies: impl Fn(&[String], &[String]) -> bool,
    ) -> Vec<&'a table::Record> {
        let all: Vec<&table::Record> = t.records.iter().skip(1).take(50).collect();
        if !all.iter().any(|r| copies(&r.cells, row)) {
            return all;
        }
        let others: Vec<&table::Record> = t
            .records
            .iter()
            .skip(1)
            .take(1000)
            .filter(|r| !copies(&r.cells, row))
            .take(50)
            .collect();
        let counts = counting(row);
        let named_over_numbers = row.iter().enumerate().any(|(column, name)| {
            let cells = column_of(&others, column);
            !name.is_empty()
                && (!is_number(name) || year(name) || counts)
                && !cells.is_empty()
                && cells.iter().all(|c| is_number(c))
        });
        if named_over_numbers {
            others
        } else {
            all
        }
    }
    let (left_below, right_below) = (sample(a, &left, copies), sample(b, &right, copies));
    // A row reads as names unless a number in it stands over a column of numbers as one of
    // them, as an age or an amount of a record does, though a year may head a column, and so
    // may numbers counting up across the row, such as months or weeks; or most of its cells
    // recur in their columns below, as a record's status or country does.
    let names_like = |below: &[&table::Record], row: &[String]| {
        let counting = counting(row);
        let (mut filled, mut recurring) = (0, 0);
        for (column, name) in row.iter().enumerate().filter(|(_, n)| !n.is_empty()) {
            let cells = column_of(below, column);
            if is_number(name)
                && !year(name)
                && !counting
                && !cells.is_empty()
                && cells.iter().all(|c| is_number(c))
            {
                return false;
            }
            filled += 1;
            recurring += usize::from(cells.contains(&name.as_str()));
        }
        recurring * 2 < filled.max(1)
    };
    // Nearly all, as two records can share a few values such as a status or a country. An
    // unchanged first record shares all of its cells too, so the row has to read as names.
    // Looked up in a set, as a sheet may be thousands of columns wide.
    let right_cells: HashSet<&String> = r.iter().collect();
    let shared = l.iter().filter(|c| right_cells.contains(c)).count();
    if shared * 5 >= l.len().min(r.len()).max(1) * 4
        && names_like(&left_below, &left)
        && names_like(&right_below, &right)
    {
        return true;
    }
    // Over a column of numbers, a name is one vote for a header and a number one against.
    let votes = |below: &[&table::Record], row: &[String]| -> i32 {
        (0..row.len())
            .map(|column| {
                let cells = column_of(below, column);
                let numbers = !cells.is_empty() && cells.iter().all(|c| is_number(c));
                match (numbers, row[column].as_str()) {
                    (false, _) | (_, "") => 0,
                    (true, cell) if is_number(cell) => -1,
                    (true, _) => 1,
                }
            })
            .sum()
    };
    votes(&left_below, &left) + votes(&right_below, &right) > 0
}

/// How to match by key the records of two tables that hold mostly the same records in another
/// order: by the first column whose values are unique on both sides and largely shared.
fn reorder_hint(a: &table::Table, b: &table::Table, current: &TableMatch) -> Option<TableMatch> {
    let names = |t: &table::Table| -> Vec<String> {
        let first = t.records.first();
        first.map_or_else(Vec::new, |r| {
            r.cells.iter().map(|c| c.trim().to_string()).collect()
        })
    };
    let (left, right) = (names(a), names(b));
    let header = first_row_is_header(a, b);
    let start = usize::from(header);
    if a.records.len() < start + 3 || b.records.len() < start + 3 {
        return None;
    }
    // The distinct values of a column in record order, when nearly every record has its own.
    let unique = |t: &table::Table, column: usize| -> Option<Vec<String>> {
        let records = &t.records[start..];
        let mut seen = HashSet::new();
        let values: Vec<String> = records
            .iter()
            .filter_map(|r| r.cells.get(column).map(|c| c.trim()))
            .filter(|value| !value.is_empty() && seen.insert(*value))
            .map(str::to_string)
            .collect();
        (values.len() + (records.len() / 10).max(1) >= records.len()).then_some(values)
    };
    (0..left.len()).find_map(|i| {
        let j = if header {
            right.iter().position(|n| *n == left[i])?
        } else {
            i
        };
        let (x, y) = (unique(a, i)?, unique(b, j)?);
        let on_right: HashSet<&String> = y.iter().collect();
        let on_left: HashSet<&String> = x.iter().collect();
        let shared: Vec<&String> = x.iter().filter(|v| on_right.contains(v)).collect();
        let shared_right: Vec<&String> = y.iter().filter(|v| on_left.contains(v)).collect();
        (shared.len() * 2 >= x.len().min(y.len()) && shared != shared_right).then(|| TableMatch {
            header,
            keys: vec![key_column(&left, i, header)],
            columns: if header {
                table_match::ColumnPolicy::Name
            } else {
                table_match::ColumnPolicy::Position
            },
            ..current.clone()
        })
    })
}

/// Whether a cell holds a number, which is shown right-aligned: also one written as a number
/// format shows it, with a currency sign, a percent sign, separators of thousands or in
/// brackets when negative.
fn is_number(cell: &str) -> bool {
    let cell = cell.trim();
    let bare = cell
        .trim_start_matches(['(', '-', '+', '$', '€', '£', '¥'])
        .trim_end_matches([')', '%'])
        .replace(',', "");
    cell.len() <= 40
        && bare.starts_with(|c: char| c.is_ascii_digit())
        && bare.parse::<f64>().is_ok()
}

/// The value of a cell that reads as a number, as [`is_number`] tells them.
fn number_value(cell: &str) -> Option<f64> {
    if !is_number(cell) {
        return None;
    }
    let cell = cell.trim();
    let rest = cell.trim_start_matches(['(', '-', '+', '$', '€', '£', '¥']);
    // The sign may stand before or after a currency sign, as in `-$5` and `$-5`.
    let prefix = &cell[..cell.len() - rest.len()];
    let negative = prefix.contains('-') || (cell.starts_with('(') && cell.ends_with(')'));
    let bare = rest.trim_end_matches([')', '%']).replace(',', "");
    let value: f64 = bare.parse().ok()?;
    Some(if negative { -value } else { value })
}

/// How much the number on the right differs from the one on the left, with as many decimals
/// as the more precise of them, such as `+0.005`; none when either is not a number or they
/// are equal.
fn numeric_change(left: &str, right: &str) -> Option<String> {
    let (a, b) = (number_value(left)?, number_value(right)?);
    let decimals = |s: &str| {
        let bare = s.trim().trim_end_matches([')', '%']);
        bare.split_once('.').map_or(0, |(_, d)| d.len())
    };
    let places = decimals(left).max(decimals(right)).min(10);
    let change = b - a;
    let shown = format!("{change:+.places$}");
    let zero = format!("{:+.places$}", 0.0);
    (shown != zero && shown != zero.replace('+', "-")).then_some(shown)
}

/// What the heading of a sheet starts with in the records of a workbook of several sheets, in
/// any language it can have been read in.
fn sheet_prefix() -> Vec<String> {
    crate::core::extract::sheet_prefixes()
}

/// The name of the sheet whose heading the record of `cells` is; `prefix` is [`sheet_prefix`].
fn sheet_name<'a>(cells: &'a [String], prefix: &[String]) -> Option<&'a str> {
    match cells {
        [cell] => crate::core::extract::sheet_name_after(cell, prefix),
        _ => None,
    }
}

/// Sheet names and their record ranges, in workbook order.
type SheetRanges = Vec<(String, Range<usize>)>;

/// Aligns the records of workbooks sheet by sheet, the sheets paired by name, so that a sheet
/// only one side has is a difference as a whole and never lined up with another. `keys` are
/// the records of each side, `sheets` the name and records of each of its sheets.
fn diff_by_sheet(keys: &[Vec<String>], sheets: &[SheetRanges], opts: &DiffOptions) -> DiffResult {
    // The sheets in the order of the first side, with those only another has after the sheet
    // they follow there.
    let mut order: Vec<&str> = Vec::new();
    for side in sheets {
        let mut at = 0;
        for (name, _) in side {
            match order.iter().position(|n| n == name) {
                Some(i) => at = i + 1,
                None => {
                    // after the sheets only the sides before have there
                    while order
                        .get(at)
                        .is_some_and(|n| side.iter().all(|(s, _)| s != n))
                    {
                        at += 1;
                    }
                    order.insert(at, name);
                    at += 1;
                }
            }
        }
    }
    let n = keys.len();
    let mut out = DiffResult {
        panes: n,
        rows: Vec::new(),
        blocks: Vec::new(),
        moved: Default::default(),
    };
    for name in order {
        let ranges: Vec<Range<usize>> = sheets
            .iter()
            .map(|side| {
                let sheet = side.iter().find(|(n, _)| n == name);
                sheet.map_or(0..0, |(_, records)| records.clone())
            })
            .collect();
        let parts: Vec<&[String]> = keys
            .iter()
            .zip(&ranges)
            .map(|(k, r)| &k[r.clone()])
            .collect();
        let d = diff::compute_with(&parts, opts, None);
        let (row0, block0) = (out.rows.len(), out.blocks.len());
        out.rows.extend(d.rows.iter().map(|row| {
            let mut lines = [None; 3];
            for (p, line) in lines.iter_mut().enumerate().take(n) {
                *line = row.line(p).map(|l| l + ranges[p].start);
            }
            diff::Row::new(lines, row.block().map(|b| b + block0))
        }));
        out.blocks.extend(d.blocks.into_iter().map(|mut b| {
            for (p, range) in ranges.iter().enumerate().take(n) {
                let at = range.start;
                b.ranges[p] = b.ranges[p].start + at..b.ranges[p].end + at;
            }
            b.first_row += row0;
            b
        }));
        for (p, range) in ranges.iter().enumerate().take(n) {
            out.moved[p].extend(d.moved[p].iter().map(|l| l + range.start));
        }
    }
    out
}

/// The letters of a column as a spreadsheet names it: A, B, …, Z, AA, ….
fn column_letters(mut column: usize) -> String {
    let mut letters = Vec::new();
    loop {
        letters.push(b'A' + (column % 26) as u8);
        if column < 26 {
            break;
        }
        column = column / 26 - 1;
    }
    letters.reverse();
    String::from_utf8(letters).unwrap_or_default()
}

fn merged_range(merge: crate::core::extract::TableMerge) -> String {
    let (top, left) = merge.first;
    let (bottom, right) = merge.last;
    format!(
        "{}{}:{}{}",
        column_letters(left),
        top + 1,
        column_letters(right),
        bottom + 1
    )
}

/// Colours a table cell.
fn fill_cell(ui: &Ui, fill: Color32) {
    ui.painter().rect_filled(ui.max_rect(), 0.0, fill);
}

/// The grid lines of a table cell: below it and to its right.
fn grid_cell(ui: &Ui, c: &Colors) {
    grid_edges(ui, c, true, true);
}

fn grid_edges(ui: &Ui, c: &Colors, bottom: bool, right: bool) {
    let rect = ui.max_rect();
    let stroke = Stroke::new(1.0, c.table_grid_line);
    if bottom {
        ui.painter()
            .hline(rect.x_range(), rect.bottom() - 0.5, stroke);
    }
    if right {
        ui.painter()
            .vline(rect.right() - 0.5, rect.y_range(), stroke);
    }
}

/// Marks a table cell of a record its side does not have.
fn hatch_cell(ui: &Ui, c: &Colors) {
    let rect = ui.max_rect();
    fill_cell(ui, c.missing_line);
    let painter = ui.painter();
    let mut x = rect.left() - rect.height();
    while x < rect.right() {
        painter.line_segment(
            [pos2(x, rect.bottom()), pos2(x + rect.height(), rect.top())],
            Stroke::new(1.0, c.table_grid_line),
        );
        x += 8.0;
    }
}

/// The text of a cell, its line breaks kept, with what differs from `against` on the
/// background `mark`: all but what the two start and end with alike.
fn cell_job(
    text: &str,
    against: Option<&str>,
    mark: Color32,
    font: FontId,
    ink: Color32,
) -> LayoutJob {
    // Shown on its lines, which a line break of either kind ends.
    let flat = |s: &str| s.replace("\r\n", "\n").replace('\r', "\n");
    let text: Vec<char> = flat(text).chars().collect();
    let plain = TextFormat {
        font_id: font.clone(),
        color: ink,
        ..Default::default()
    };
    let mut job = LayoutJob::default();
    let other: Vec<char> = match against.map(flat) {
        Some(other) if other.chars().ne(text.iter().copied()) => other.chars().collect(),
        _ => {
            job.append(&text.iter().collect::<String>(), 0.0, plain);
            return job;
        }
    };
    let head = text.iter().zip(&other).take_while(|(a, b)| a == b).count();
    let room = text.len().min(other.len()) - head;
    let tail = text
        .iter()
        .rev()
        .zip(other.iter().rev())
        .take(room)
        .take_while(|(a, b)| a == b)
        .count();
    let part = |range: Range<usize>| text[range].iter().collect::<String>();
    job.append(&part(0..head), 0.0, plain.clone());
    job.append(
        &part(head..text.len() - tail),
        0.0,
        TextFormat {
            background: mark,
            ..plain.clone()
        },
    );
    job.append(&part(text.len() - tail..text.len()), 0.0, plain);
    job
}

/// The marker, description and edge colour of a row matched by key.
fn row_marker(m: &table_match::MatchedRow, c: &Colors) -> (String, String, Option<Color32>) {
    let (mark, key, fill) = match m.state {
        RowState::Identical => ("", None, None),
        RowState::Added => ("+", Some("table.state_added"), Some(c.added_marker)),
        RowState::Removed => ("−", Some("table.state_removed"), Some(c.removed_marker)),
        RowState::Modified => ("~", Some("table.state_modified"), Some(c.modified)),
        RowState::Ambiguous => ("?", Some("table.state_ambiguous"), Some(c.conflict_marker)),
    };
    let mut tips: Vec<&str> = Vec::new();
    if m.header {
        tips.push(tr("table.state_header"));
    }
    tips.extend(key.map(tr));
    let mut mark = mark.to_string();
    if m.moved {
        mark.push('↕');
        tips.push(tr("table.state_moved"));
    }
    (mark, tips.join(" · "), fill.or(m.moved.then_some(c.moved)))
}

/// The source of `dst` with the changed cells of record `s` of `src` copied into record `t`,
/// or `None` when a changed cell has no counterpart on the other side.
fn copy_record_cells(
    d: &TableDiff,
    r: &table_match::MatchedRow,
    (src, s, from): (&table::Table, usize, usize),
    (dst, t, to): (&table::Table, usize, usize),
) -> Option<String> {
    let (a, b) = (&src.records[s], &dst.records[t]);
    if b.cells.is_empty()
        || r.changed[to].iter().any(|&c| {
            d.paired_column(to, c, from)
                .is_none_or(|f| f >= a.cells.len())
        })
    {
        return None;
    }
    // A destination record shorter than a column is lengthened by the copy.
    let cells = r.changed[from]
        .iter()
        .map(|&c| Some((d.paired_column(from, c, to)?, a.cells[c].as_str())))
        .collect::<Option<Vec<_>>>()?;
    dst.replace_cells(t, &cells, dst.delim).ok()
}

/// Makes the merge result pane (the middle of three, else the right one) save to `out`.
/// It counts as modified when `out` is another file, so saving always writes the result.
pub fn redirect_output(docs: &mut [TextDoc], out: &std::path::Path) {
    let target = if docs.len() == 3 { 1 } else { docs.len() - 1 };
    let d = &mut docs[target];
    if d.description.is_none() {
        d.description = Some(format!("{} → {}", d.title(), out.display()));
    }
    if d.path.as_deref() != Some(out) {
        d.modified = true;
    }
    d.path = Some(out.to_path_buf());
    d.read_only = d.compare_only;
}

/// Unchanged lines kept visible around each difference when folding.
const FOLD_CONTEXT: usize = 3;
/// Rows whose inline differences are kept at most; see [`TextView::ensure_inline`].
const INLINE_CACHE_ROWS: usize = 8192;
/// Shorter unchanged runs are not worth folding.
const MIN_FOLD: usize = 4;
const SCROLL_ANIM_SECS: f64 = 0.18;

/// One line on screen: a wrapped segment of a diff row, or a fold of unchanged rows.
#[derive(Clone, Copy, PartialEq, Debug)]
enum VLine {
    Row(usize, u32),
    /// Rows `start..end` hidden behind a clickable bar.
    Fold(usize, usize),
}

/// Copy direction on a divider: from pane, to pane, icon, tooltip key.
type MergeArrow = (usize, usize, Icon, &'static str);

#[derive(Default)]
struct Layout {
    /// (wrap columns or 0, tab size, folding, layout generation, spacing) of these lines.
    key: Option<(usize, usize, bool, u64, TextLayout)>,
    lines: Vec<VLine>,
    /// First display line of every diff row (the fold line for hidden rows).
    row_line: Vec<usize>,
    panes: Vec<PaneLayout>,
}

/// Per-pane display lines and their mapping to shared comparison rows.
#[derive(Default)]
struct PaneLayout {
    /// Shared display boundary -> compact pane boundary, including the end sentinel.
    boundaries: LineMap,
    /// Compact line -> shared display line, for pointer and keyboard navigation.
    shared: LineMap,
}

impl PaneLayout {
    fn position(&self, shared: f32) -> f32 {
        let i = (shared.floor() as usize).min(self.boundaries.len().saturating_sub(1));
        let start = self.boundaries.get(i);
        let end = if i + 1 < self.boundaries.len() {
            self.boundaries.get(i + 1)
        } else {
            start
        };
        start as f32 + shared.fract() * (end - start) as f32
    }
}

/// Display line numbers, one for each display line of a pane. In the aligned layout each is
/// its own index, so only how many there are is kept: a large file has millions of lines, and
/// a number for each, in each pane, would take tens of megabytes for nothing.
#[derive(Clone, Debug)]
enum LineMap {
    /// `0..n`.
    Same(usize),
    Listed(Vec<u32>),
}

impl Default for LineMap {
    fn default() -> Self {
        LineMap::Same(0)
    }
}

impl LineMap {
    fn len(&self) -> usize {
        match self {
            LineMap::Same(n) => *n,
            LineMap::Listed(v) => v.len(),
        }
    }

    /// The number at `i`, which must be less than [`LineMap::len`].
    fn get(&self, i: usize) -> usize {
        match self {
            LineMap::Same(n) => {
                assert!(i < *n, "line {i} of {n}");
                i
            }
            LineMap::Listed(v) => v[i] as usize,
        }
    }

    /// The numbers from `range.start` (up to `range.end`, at most [`LineMap::len`]).
    fn range(&self, range: std::ops::Range<usize>) -> impl DoubleEndedIterator<Item = usize> + '_ {
        let range = range.start.min(self.len())..range.end.min(self.len());
        range.map(|i| self.get(i))
    }

    #[cfg(test)]
    fn iter(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        self.range(0..self.len())
    }
}

/// A sampled cubic strip supports both an insertion's zero-height endpoint and
/// unequal block heights without relying on convex polygon triangulation.
fn paint_link(
    painter: &egui::Painter,
    left_x: f32,
    right_x: f32,
    left: (f32, f32),
    right: (f32, f32),
    fill: Color32,
    edge: Color32,
) {
    const STEPS: usize = 16;
    let mut mesh = egui::Mesh::default();
    let mut upper = Vec::with_capacity(STEPS + 1);
    let mut lower = Vec::with_capacity(STEPS + 1);
    for i in 0..=STEPS {
        let t = i as f32 / STEPS as f32;
        let ease = t * t * (3.0 - 2.0 * t);
        let x = egui::lerp(left_x..=right_x, t);
        let top = pos2(x, egui::lerp(left.0..=right.0, ease));
        let bottom = pos2(x, egui::lerp(left.1..=right.1, ease));
        upper.push(top);
        lower.push(bottom);
        mesh.colored_vertex(top, fill);
        mesh.colored_vertex(bottom, fill);
        if i > 0 {
            let k = (i * 2) as u32;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k, k - 1, k + 1);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
    painter.add(egui::Shape::line(upper, Stroke::new(1.0_f32, edge)));
    painter.add(egui::Shape::line(lower, Stroke::new(1.0_f32, edge)));
}

fn is_wide(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x115F
        | 0x2E80..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF
        | 0x20000..=0x3FFFD)
}

/// A hash of the part of a very long line past what [`clip_line`] draws, which a
/// [`HighlightCache`] keeps in place of the text; 0 for a line drawn whole.
fn rest_hash(rest: &str) -> u64 {
    use std::hash::BuildHasher;
    if rest.is_empty() {
        return 0;
    }
    std::hash::BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default()
        .hash_one(rest)
}

/// Very long lines are cut before layout to keep painting fast.
fn clip_line(text: &str) -> &str {
    if text.len() <= 8000 {
        return text;
    }
    let mut end = 8000;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// The first `max` characters of `text`, with an ellipsis when it is longer.
fn shorten(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// A semantic report of two files, or of three with the middle one as the base.
enum Structured {
    Two(crate::core::semantic::SemanticReport),
    Three(crate::core::semantic::three_way::ThreeWayReport),
}

impl Structured {
    fn options(&self) -> &crate::core::semantic::Options {
        match self {
            Structured::Two(r) => &r.options,
            Structured::Three(r) => &r.options,
        }
    }
}

/// What a click in the semantic view asks for.
enum SemanticAction {
    /// Show this line of this pane in the text view.
    Jump(usize, usize),
    /// Copy the value of a change from this side to the other.
    Copy(Box<crate::core::semantic::Change>, usize),
    /// Take the value of an entry of a three-way report from the left (0) or right (1) pane
    /// into the middle one.
    Take(Box<crate::core::semantic::three_way::MergeEntry>, usize),
}

enum SemanticBatch {
    Planning(super::analysis::Task<crate::core::semantic::three_way::Batch>),
    Preview(crate::core::semantic::three_way::Batch),
}

/// What a change does, and where it was moved from.
fn change_label(change: &crate::core::semantic::Change) -> String {
    use crate::core::semantic::ChangeKind;
    let kind = tr(match change.kind {
        ChangeKind::Added => "analysis.added",
        ChangeKind::Removed => "analysis.removed",
        ChangeKind::Modified => "analysis.modified",
        ChangeKind::TypeChanged => "analysis.type_changed",
        ChangeKind::Moved => "analysis.moved",
    });
    let label = match &change.from {
        Some(from) => format!(
            "{kind} · {}",
            trf("analysis.moved_from", &[("path", shorten(from, 240))])
        ),
        None => kind.to_owned(),
    };
    if change.ambiguous {
        format!("{label} · {}", tr("analysis.ambiguous"))
    } else {
        label
    }
}

/// A changed value on one line, its whitespace made visible: a line break as ↵ and a tab
/// as ⇥, and each space as · when the value is only whitespace, as a pretty-printed XML
/// text node between elements is. A raw line break would end the row in the middle.
fn shown_value(v: &str) -> String {
    let blank = v.chars().all(char::is_whitespace);
    v.replace("\r\n", "\n")
        .chars()
        .map(|c| match c {
            '\n' | '\r' => '↵',
            '\t' => '⇥',
            ' ' if blank => '·',
            c => c,
        })
        .collect()
}

/// The values of a change, how sure its pairing is, and links to where it is in panes `panes`
/// (of its first and second side), followed on the same row by what `more` adds.
fn change_details(
    ui: &mut Ui,
    change: &crate::core::semantic::Change,
    panes: [usize; 2],
    out: &mut Option<SemanticAction>,
    more: impl FnOnce(&mut Ui, &mut Option<SemanticAction>),
) {
    // the old value on a red ground and the new on a green one, as the text view marks them
    let colors = super::theme::colors(ui.visuals().dark_mode);
    let mono = egui::TextStyle::Monospace.resolve(ui.style());
    let text = ui.visuals().text_color();
    let fmt = |background: Color32, color: Color32| egui::TextFormat {
        font_id: mono.clone(),
        color,
        background,
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::default();
    match change.before.as_deref() {
        Some(v) => job.append(
            &shown_value(&shorten(v, 512)),
            0.0,
            fmt(colors.removed_text, text),
        ),
        None => job.append(
            "∅",
            0.0,
            fmt(Color32::TRANSPARENT, widgets::pal(ui).text_dim),
        ),
    }
    job.append(
        " → ",
        0.0,
        fmt(Color32::TRANSPARENT, widgets::pal(ui).text_dim),
    );
    match change.after.as_deref() {
        Some(v) => job.append(
            &shown_value(&shorten(v, 512)),
            0.0,
            fmt(colors.added_text, text),
        ),
        None => job.append(
            "∅",
            0.0,
            fmt(Color32::TRANSPARENT, widgets::pal(ui).text_dim),
        ),
    }
    ui.label(job);
    let paired = match change.confidence.as_str() {
        "array_key" => Some("analysis.paired_by_key"),
        "reordered" => Some("analysis.paired_by_reordering"),
        "position" => Some("analysis.paired_by_position"),
        _ => None,
    };
    if let Some(key) = paired {
        ui.small(tr(key));
    }
    if change.ambiguous {
        ui.colored_label(widgets::pal(ui).warning, tr("analysis.ambiguous_hint"));
    }
    ui.add_space(theme::space::XXS as f32);
    ui.horizontal_wrapped(|ui| {
        for (side, span) in change.spans.iter().enumerate() {
            if let Some(span) = span {
                let pane = panes[side];
                let link = format!("{} {}:{}", tr("analysis.source"), pane + 1, span.line);
                if widgets::compact_button(ui, &link).clicked() {
                    *out = Some(SemanticAction::Jump(pane, span.line - 1));
                }
            }
        }
        more(ui, out);
    });
    ui.add_space(theme::space::XS as f32);
}

/// The changes of a two-way semantic report under `node`, each a section with its values,
/// links to where it is in each file and, to a pane in `writable`, a button copying it there.
fn semantic_tree_ui(
    ui: &mut Ui,
    node: &crate::core::semantic::PathTree,
    depth: usize,
    writable: [bool; 2],
    out: &mut Option<SemanticAction>,
) {
    use crate::core::semantic::ChangeKind;
    for change in &node.changes {
        let pal = widgets::pal(ui);
        let c = crate::ui::theme::colors(ui.visuals().dark_mode);
        let color = match change.kind {
            ChangeKind::Added => c.added_marker,
            ChangeKind::Removed => c.removed_marker,
            ChangeKind::Modified => c.modified,
            ChangeKind::TypeChanged => pal.warning,
            ChangeKind::Moved => c.moved,
        };
        let header = egui::RichText::new(change_label(change))
            .color(color)
            .strong();
        egui::CollapsingHeader::new(header)
            .icon(widgets::collapse_chevron)
            .id_salt(&change.id)
            .default_open(true)
            .show(ui, |ui| {
                change_details(ui, change, [0, 1], out, |ui, out| {
                    if change.kind == ChangeKind::Moved {
                        return;
                    }
                    widgets::toolbar_sep(ui);
                    for (to, key) in [(0, "analysis.copy_to_left"), (1, "analysis.copy_to_right")] {
                        if writable[to] && widgets::compact_button(ui, tr(key)).clicked() {
                            *out = Some(SemanticAction::Copy(Box::new((*change).clone()), 1 - to));
                        }
                    }
                });
            });
    }
    for child in &node.children {
        egui::CollapsingHeader::new(format!("{} ({})", shorten(&child.label, 240), child.count))
            .icon(widgets::collapse_chevron)
            .id_salt(&child.label)
            .default_open(depth < 4 || child.count <= 20)
            .show(ui, |ui| {
                semantic_tree_ui(ui, child, depth + 1, writable, out)
            });
    }
}

/// The entries of a three-way semantic report: what each side changed at a path of the middle
/// one and, when it can be written, buttons taking a side's value into it.
fn three_way_ui(
    ui: &mut Ui,
    entries: &[&crate::core::semantic::three_way::MergeEntry],
    writable: bool,
    out: &mut Option<SemanticAction>,
) {
    use crate::core::semantic::three_way::MergeState;
    for entry in entries {
        let state = tr(match entry.state {
            MergeState::Left => "analysis.state_left",
            MergeState::Right => "analysis.state_right",
            MergeState::Both => "analysis.state_both",
            MergeState::Conflict => "analysis.state_conflict",
        });
        let header = egui::RichText::new(format!("{state} · {}", shorten(&entry.path, 240)));
        let header = if entry.state == MergeState::Conflict {
            header.color(widgets::pal(ui).danger)
        } else {
            header
        };
        egui::CollapsingHeader::new(header)
            .icon(widgets::collapse_chevron)
            .id_salt(("three_way", &entry.path))
            .default_open(true)
            .show(ui, |ui| {
                for (side, changes, pane, name) in [
                    (0, &entry.left, 0, "side.left"),
                    (1, &entry.right, 2, "side.right"),
                ] {
                    if changes.is_empty() {
                        continue;
                    }
                    ui.label(egui::RichText::new(tr(name)).strong());
                    for change in changes {
                        ui.indent(("change", side, &change.id), |ui| {
                            ui.label(format!(
                                "{} · {}",
                                change_label(change),
                                shorten(&change.path, 240)
                            ));
                            change_details(ui, change, [1, pane], out, |_, _| {});
                        });
                    }
                }
                if !writable {
                    return;
                }
                ui.horizontal(|ui| {
                    for (side, changes, key) in [
                        (0, &entry.left, "analysis.use_left"),
                        (1, &entry.right, "analysis.use_right"),
                    ] {
                        let both = entry.state == MergeState::Both;
                        if !changes.is_empty()
                            && !(both && side == 1)
                            && widgets::compact_button(ui, tr(key)).clicked()
                        {
                            *out = Some(SemanticAction::Take(Box::new((*entry).clone()), side));
                        }
                    }
                });
            });
    }
}

/// Display columns where each wrapped segment of `text` starts, breaking after
/// whitespace when possible. Wide characters take two columns.
fn wrap_starts(text: &str, tab: usize, cols: usize) -> Vec<usize> {
    let tab = tab.max(1);
    let mut starts = vec![0];
    let (mut col, mut tcol, mut seg, mut brk) = (0, 0, 0, 0);
    for ch in clip_line(text).chars() {
        let (w, n, space) = match ch {
            '\t' => (1, tab - tcol % tab, true),
            ' ' => (1, 1, true),
            c => (if is_wide(c) { 2 } else { 1 }, 1, false),
        };
        tcol += n;
        for _ in 0..n {
            if col + w > seg + cols {
                seg = if brk > seg { brk } else { col };
                starts.push(seg);
            }
            col += w;
            if space {
                brk = col;
            }
        }
    }
    starts
}

/// Each character of `text` that wrapping lays out, with its byte and the display columns it
/// covers, counted as [`wrap_starts`] counts them (a tab to its stop, a wide character as two).
fn wrap_columns(text: &str, tab: usize) -> impl Iterator<Item = (usize, Range<usize>)> + '_ {
    let tab = tab.max(1);
    let (mut col, mut tcol) = (0, 0);
    clip_line(text).char_indices().map(move |(i, ch)| {
        let (w, n) = match ch {
            '\t' => (1, tab - tcol % tab),
            c => (if is_wide(c) { 2 } else { 1 }, 1),
        };
        let start = col;
        col += w * n;
        tcol += n;
        (i, start..col)
    })
}

/// The display column (as [`wrap_starts`] counts) where byte `at` of `text` starts.
fn wrap_col(text: &str, tab: usize, at: usize) -> usize {
    let mut end = 0;
    for (i, cols) in wrap_columns(text, tab) {
        if i >= at {
            return cols.start;
        }
        end = cols.end;
    }
    end
}

/// The byte of `text` where the character covering display column `col` starts, or the end.
fn wrap_byte(text: &str, tab: usize, col: usize) -> usize {
    wrap_columns(text, tab)
        .find(|(_, cols)| col < cols.end)
        .map_or(text.len(), |(i, _)| i)
}

/// The wrapped display line of `starts` that display column `col` is on.
fn wrap_segment(starts: &[usize], col: usize) -> usize {
    starts.partition_point(|&s| s <= col).saturating_sub(1)
}

/// X offsets inside `galley` of the display columns in `starts`.
fn segment_x(galley: &Galley, starts: &[usize]) -> Vec<f32> {
    let mut out = Vec::with_capacity(starts.len());
    let mut next = starts.iter().peekable();
    let mut col = 0;
    for g in galley.rows.iter().flat_map(|r| &r.glyphs) {
        while next.next_if(|&&s| s <= col).is_some() {
            out.push(g.pos.x);
        }
        col += if is_wide(g.chr) { 2 } else { 1 };
    }
    out.extend(next.map(|_| galley.size().x));
    out
}

#[derive(Clone, Copy)]
enum MenuAction {
    Copy(usize, usize, usize),
    Edit(usize, usize),
    InsertBelow(usize, usize),
    DeleteLine(usize, usize),
    CopyText(usize, usize),
    /// Copy the selected lines from one pane to another.
    CopyLines(usize, usize),
    ToggleBookmark(usize, usize),
    EditNote(usize, usize),
    TakeBoth(usize, bool),
    AddRule(RuleKind, usize, usize),
    SyncPoint(usize, usize),
    ClearSyncPoints,
    Diagnostics,
}

/// A bookmark comment being edited: pane, line, text, and whether the field needs focus.
type NoteEdit = (usize, usize, String, bool);

struct CellEdit {
    pane: usize,
    record: usize,
    column: usize,
    value: String,
    source: String,
    focus: bool,
}

type OtherTables<T> = Vec<Option<(T, bool)>>;

#[derive(Default)]
struct TableState {
    docs: Vec<Result<Arc<table::Table>, String>>,
    diff: DiffResult,
    edit: Option<CellEdit>,
    column: usize,
    /// Rows matched by key (2-way, with key columns chosen), or why they could not be;
    /// `diff` then holds the same rows.
    keyed: Option<Box<Result<TableDiff, table_match::Problem>>>,
    /// Matching by key of large tables; `diff` is empty until it ends.
    job: Option<super::analysis::Task<Result<TableDiff, table_match::Problem>>>,
    /// The lines of the row selected when `job` started, to select it again.
    restore: Option<[Option<usize>; 3]>,
    /// Overrides [`BACKGROUND_RECORDS`].
    background_at: Option<usize>,
    /// The selected row of `diff`.
    selected: Option<usize>,
    /// Shareable table row to select once `diff.rows` is ready (Goto location).
    pending_location_row: Option<usize>,
    /// Optional row fingerprint for remap when the deferred Goto fills.
    pending_location_key: Option<String>,
    /// A selected row with no physical line in the underlying workbook.
    scroll_to_row: Option<usize>,
    /// Text of the numeric tolerance field.
    tolerance: String,
    /// How to match the records by key instead, offered when most rows differ by position
    /// though a column tells them apart; `None` until worked out for these records.
    hint: Option<Option<TableMatch>>,
    /// Which rows are listed.
    filter: RowFilter,
    /// Columns taken out of view, each the column `.2` of pane `.1` on sheet `.0`.
    hidden: HashSet<(usize, usize, usize)>,
    /// Whether only the columns holding a changed cell are shown, and which those are; `None`
    /// until worked out for these rows.
    changed_only: bool,
    changed_columns: Option<HashSet<(usize, usize)>>,
    /// Whether the columns are as wide as their contents, rather than as wide as set by hand;
    /// the widths set by hand are kept for when this is turned off.
    fit: bool,
    /// The columns take the width of their contents on the next frame.
    fit_now: bool,
    /// The width of each column, as fitted or as set by hand (`.0`), on sheet `.1`: of
    /// column `.3` of pane `.2`, or of the record column with [`RECORD_COLUMN`] as the pane.
    /// Columns compared with each other share a width, so resizing one resizes the others.
    widths: HashMap<(bool, usize, usize, usize), f32>,
    /// The table is laid out again from `widths` on the next frame, after they changed.
    relayout: bool,
    /// How to match the records, as chosen in the menu this frame, taken on the next.
    pending_match: Option<TableMatch>,
    /// The key columns being chosen in the matching menu, in place of its settings.
    key_picker: Option<KeyPicker>,
    /// How well each column would serve as a key, for the first row as header or not; `None`
    /// until the picker needs it for these records.
    key_hints: Option<((bool, bool), Vec<KeyHint>)>,
    /// Whether the first row reads as the header, as [`first_row_is_header`] tells; `None`
    /// until asked for these records.
    header_guess: std::cell::Cell<Option<bool>>,
    /// Matching by key started with the first row as a record, as it did not read as a
    /// header: the table says so, until the header is chosen or the note dismissed.
    header_note: bool,
    /// How far down the rows are scrolled, and whether to scroll there again: the fitted table
    /// keeps a place of its own, so turning the fit on or off would lose this one.
    scroll: f32,
    restore_scroll: bool,
    /// Whether the cells of a spreadsheet show their values as stored, rather than as its
    /// number formats show them. The rows are compared as the text has them either way.
    stored_values: bool,
    /// The records of each side read the other way than its text has them (see
    /// [`crate::core::extract::other_cells`]), and whether those are the values as shown;
    /// `None` for a side that is no spreadsheet or could not be read so. Not read yet when
    /// the whole is `None`.
    other: Option<OtherTables<Arc<table::Table>>>,
    other_job: Option<super::analysis::Task<OtherTables<table::Table>>>,
    /// The sheets of the rows, one for a plain table; `None` until worked out for these rows.
    sheets: Option<Vec<Sheet>>,
    /// The sheet shown.
    sheet: usize,
}

/// Choosing the key columns among many: the filter typed, and the row the arrow keys are on.
#[derive(Default)]
struct KeyPicker {
    filter: String,
    cursor: usize,
    focus: bool,
    /// The column ticked or unticked last frame, which the cursor follows to its new place, and
    /// whether the list scrolls to it there: with the keyboard, not with the mouse, which
    /// stays where it was in the list.
    follow: Option<(usize, bool)>,
    /// Whether the first row reads as a header, which it is taken as when matching by key
    /// starts.
    header_guess: bool,
    /// The first row of the right table, by which a key is named only when it has the name.
    right: Vec<String>,
}

/// A column of the left table as a key: the column of the right table it is paired with, and
/// how many records of each side repeat a value of it or leave it empty.
#[derive(Clone, Debug, PartialEq)]
struct KeyHint {
    column: usize,
    right: Option<usize>,
    repeated: usize,
    empty: usize,
}

impl KeyHint {
    /// A key that tells every record apart on both sides.
    fn unique(&self) -> bool {
        self.right.is_some() && self.repeated == 0 && self.empty == 0
    }

    fn text(&self) -> String {
        if self.right.is_none() {
            return tr("table.key_left_only").to_string();
        }
        let mut parts = Vec::new();
        if self.repeated > 0 {
            parts.push(trf(
                "table.key_repeated",
                &[("count", self.repeated.to_string())],
            ));
        }
        if self.empty > 0 {
            parts.push(trf("table.key_empty", &[("count", self.empty.to_string())]));
        }
        if parts.is_empty() {
            parts.push(tr("table.key_unique").to_string());
        }
        parts.join(" · ")
    }
}

/// The key for column `column` of the left table, whose first row is `left` and the right
/// table's `right`: named when the first row is the header and both sides have the name once,
/// otherwise by its place, which finds a column on both sides.
fn shared_key(left: &[String], right: &[String], column: usize, header: bool) -> KeyColumn {
    let once = |row: &[String], name: &str| row.iter().filter(|n| *n == name).count() == 1;
    match left.get(column) {
        Some(name) if header && !name.is_empty() && once(left, name) && once(right, name) => {
            KeyColumn::Name(name.clone())
        }
        _ => KeyColumn::Index(column),
    }
}

/// The column of the left table, whose first row is `left`, that key `key` is.
fn key_place(left: &[String], key: &KeyColumn) -> Option<usize> {
    match key {
        KeyColumn::Index(i) => Some(*i),
        KeyColumn::Name(name) => left.iter().position(|n| n == name),
    }
}

/// Ticks or unticks column `column` of the left table as a key of `m`, `rows` the two first
/// rows; a first key turns matching by key on, with the first row as header when `header`
/// guesses it is one. The last key stays: matching by position unticks them all.
fn toggle_key(m: &mut TableMatch, rows: (&[String], &[String]), column: usize, header: bool) {
    let (left, right) = rows;
    if !m.by_key() {
        m.header = header;
        m.keys = vec![shared_key(left, right, column, header)];
        return;
    }
    if m.keys.iter().any(|k| key_place(left, k) == Some(column)) {
        if m.keys.len() > 1 {
            m.keys.retain(|k| key_place(left, k) != Some(column));
        }
    } else {
        m.keys.push(shared_key(left, right, column, m.header));
    }
}

/// The picker of the *Match rows by* chip: by position, or by the key columns ticked in a list
/// that a filter narrows, the chosen ones first, then those that tell every record apart, then
/// the others, each with how well it would serve. The arrow keys move through the list and
/// Enter ticks the column they are on. It is never taller than `room`.
fn key_picker_ui(
    ui: &mut Ui,
    picker: &mut KeyPicker,
    m: &mut TableMatch,
    names: &[String],
    width: usize,
    hints: &[KeyHint],
    room: f32,
) {
    let header_guess = picker.header_guess;
    // A fixed width, which the hints at the right of each row would otherwise widen.
    ui.set_width(320.0);
    let mut by_key = m.by_key();
    ui.horizontal(|ui| {
        widgets::radio_value(ui, &mut by_key, false, tr("table.match_position"));
        widgets::radio_value(ui, &mut by_key, true, tr("table.match_keys"));
    });
    if by_key != m.by_key() {
        if by_key {
            // The first column that tells every record apart, or else the first.
            let column = hints.iter().find(|h| h.unique()).map_or(0, |h| h.column);
            toggle_key(m, (names, &picker.right), column, header_guess);
        } else {
            m.keys.clear();
        }
    }
    ui.separator();
    // The list's keys, taken before the filter field would move its cursor or lose the focus.
    let (up, down, enter) = ui.input_mut(|i| {
        (
            i.consume_key(Modifiers::NONE, Key::ArrowUp),
            i.consume_key(Modifiers::NONE, Key::ArrowDown),
            i.consume_key(Modifiers::NONE, Key::Enter),
        )
    });
    let field = ui.add(
        egui::TextEdit::singleline(&mut picker.filter)
            .hint_text(tr("table.key_filter"))
            .desired_width(f32::INFINITY),
    );
    if std::mem::take(&mut picker.focus) {
        field.request_focus();
    }
    if field.changed() {
        picker.cursor = 0;
    }
    let header = if m.by_key() { m.header } else { header_guess };
    let name = |column: usize| match names.get(column).filter(|n| header && !n.is_empty()) {
        Some(n) => n.clone(),
        None => format!("{} {}", tr("table.column"), column + 1),
    };
    let wanted = picker.filter.trim().to_lowercase();
    let shown = |column: usize| {
        wanted.is_empty()
            || name(column).to_lowercase().contains(&wanted)
            || column_letters(column).to_lowercase() == wanted
    };
    let is_key = |m: &TableMatch, c: usize| {
        m.by_key() && m.keys.iter().any(|k| key_place(names, k) == Some(c))
    };
    let chosen: Vec<usize> = (0..width).filter(|&c| is_key(m, c)).collect();
    let hint = |column: usize| hints.iter().find(|h| h.column == column);
    let suggested: Vec<usize> = (0..width)
        .filter(|c| !chosen.contains(c) && hint(*c).is_some_and(KeyHint::unique))
        .collect();
    let others: Vec<usize> = (0..width)
        .filter(|c| !chosen.contains(c) && !suggested.contains(c))
        .collect();
    let sections: Vec<(&str, Vec<usize>)> = [
        ("table.keys_chosen", chosen),
        ("table.keys_suggested", suggested),
        ("table.keys_other", others),
    ]
    .into_iter()
    .map(|(title, columns)| (title, columns.into_iter().filter(|&c| shown(c)).collect()))
    .filter(|(_, columns): &(&str, Vec<usize>)| !columns.is_empty())
    .collect();
    let listed: Vec<usize> = sections
        .iter()
        .flat_map(|(_, c)| c.iter().copied())
        .collect();
    // Saved keys no column has, such as from a project, which can be unticked.
    let missing: Vec<KeyColumn> = m
        .keys
        .iter()
        .filter(|k| key_place(names, k).is_none_or(|c| c >= width))
        .cloned()
        .collect();
    let mut moved = up || down;
    // A column ticked moves among the keys, and one unticked out of them: the cursor goes
    // with it, so that Enter again unticks it.
    if let Some((column, scroll)) = picker.follow.take() {
        if let Some(i) = listed.iter().position(|&c| c == column) {
            picker.cursor = i;
            moved |= scroll;
        }
    }
    if down {
        picker.cursor = (picker.cursor + 1).min(listed.len().saturating_sub(1));
    }
    if up {
        picker.cursor = picker.cursor.saturating_sub(1);
    }
    picker.cursor = picker.cursor.min(listed.len().saturating_sub(1));
    if enter {
        if let Some(&column) = listed.get(picker.cursor) {
            toggle_key(m, (names, &picker.right), column, header_guess);
            picker.follow = Some((column, true));
        }
    }
    let mut toggled = None;
    let mut untick = None;
    egui::ScrollArea::vertical()
        .id_salt("key_picker_list")
        .max_height((room - 110.0).max(80.0))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for key in &missing {
                let mut on = true;
                if widgets::checkbox(ui, &mut on, key_label(key, names)).changed() {
                    untick = Some(key.clone());
                }
            }
            let mut index = 0;
            for (title, columns) in &sections {
                ui.add_space(f32::from(theme::space::XS));
                ui.label(RichText::new(tr(title)).small().weak());
                for &column in columns {
                    let on_cursor = index == picker.cursor;
                    index += 1;
                    let row = ui.horizontal(|ui| {
                        let mut on = is_key(m, column);
                        // Short enough to leave room for the hint beside it.
                        let full = name(column);
                        let hint_w = hint(column)
                            .map_or(0.0, |h| text_width(ui, &h.text(), egui::TextStyle::Small));
                        let room = 320.0 - KEY_ROW_SPARE - hint_w;
                        let short = fit_text(ui, &full, room);
                        let shortened = short != full;
                        let response = widgets::checkbox(ui, &mut on, short);
                        let response = if shortened {
                            response.on_hover_text(full)
                        } else {
                            response
                        };
                        if response.changed() {
                            toggled = Some(column);
                        }
                        ui.weak(RichText::new(column_letters(column)).monospace());
                        if let Some(h) = hint(column) {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.weak(RichText::new(h.text()).small());
                                },
                            );
                        }
                    });
                    if on_cursor {
                        ui.painter().rect_stroke(
                            row.response.rect.expand(1.0),
                            theme::radius::SM,
                            Stroke::new(1.0, widgets::pal(ui).accent),
                            StrokeKind::Outside,
                        );
                        if moved {
                            row.response.scroll_to_me(None);
                        }
                    }
                }
            }
            if listed.is_empty() && missing.is_empty() {
                ui.weak(tr("table.keys_none"));
            }
        });
    if let Some(column) = toggled {
        toggle_key(m, (names, &picker.right), column, header_guess);
        picker.follow = Some((column, false));
    }
    if let Some(key) = untick.filter(|_| m.keys.len() > 1) {
        m.keys.retain(|k| *k != key);
    }
}

/// Takes the first row as the header of `m` or not. Without it, keys are named by their
/// places; with it, by the header's name when both sides' headers, `names` the left's and
/// `right` the right's, have it once, and otherwise still by their places, which find them on
/// both sides.
fn set_header(m: &mut TableMatch, names: &[String], right: &[String], header: bool) {
    m.header = header;
    m.keys = m
        .keys
        .iter()
        .map(|k| match k {
            KeyColumn::Index(i) if header => shared_key(names, right, *i, true),
            KeyColumn::Index(_) => k.clone(),
            // A name no column has stays, to be shown as missing and removed.
            KeyColumn::Name(n) if header => KeyColumn::Name(n.clone()),
            KeyColumn::Name(n) => names
                .iter()
                .position(|x| x == n)
                .map_or_else(|| k.clone(), KeyColumn::Index),
        })
        .collect();
    if !header {
        m.columns = table_match::ColumnPolicy::Position;
    }
}

/// The settings of matching by key under the *Options* chip, each a fixed size, whatever the
/// number of columns.
fn match_options_ui(
    ui: &mut Ui,
    m: &mut TableMatch,
    (names, right): (&[String], &[String]),
    tolerance: &mut String,
) {
    let mut header = m.header;
    if widgets::checkbox(ui, &mut header, tr("table.header_row")).changed() {
        set_header(m, names, right, header);
    }
    ui.separator();
    ui.label(tr("table.columns_by"));
    widgets::radio_value(
        ui,
        &mut m.columns,
        table_match::ColumnPolicy::Position,
        tr("table.columns_position"),
    );
    ui.add_enabled_ui(header, |ui| {
        widgets::radio_value(
            ui,
            &mut m.columns,
            table_match::ColumnPolicy::Name,
            tr("table.columns_name"),
        );
    });
    ui.separator();
    widgets::checkbox(ui, &mut m.ignore_order, tr("table.ignore_order"));
    ui.label(tr("table.order"))
        .on_hover_text(tr("tip.table_order"));
    for (o, key) in [
        (table_match::RowOrder::Left, "table.order_left"),
        (table_match::RowOrder::Right, "table.order_right"),
        (table_match::RowOrder::Key, "table.order_key"),
    ] {
        widgets::radio_value(ui, &mut m.order, o, tr(key));
    }
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(tr("table.tolerance"));
        let response = ui
            .add(
                egui::TextEdit::singleline(tolerance)
                    .desired_width(64.0)
                    .hint_text("0"),
            )
            .on_hover_text(tr("tip.table_tolerance"));
        if response.changed() {
            if let Some((abs, rel)) = parse_tolerance(tolerance) {
                m.abs_tolerance = abs;
                m.rel_tolerance = rel;
            }
        }
    });
}

/// The room in a row of the key picker not left to the column name and its hint: the check
/// box, the column's letters and the spaces between them.
const KEY_ROW_SPARE: f32 = 80.0;

/// How wide `text` is in `style` on one line.
fn text_width(ui: &Ui, text: &str, style: egui::TextStyle) -> f32 {
    let font = style.resolve(ui.style());
    ui.painter()
        .layout_no_wrap(text.to_string(), font, Color32::WHITE)
        .size()
        .x
}

/// `text` as it fits in `room` points of body text, its end cut and marked `…` if it does not:
/// by width, so that wide letters are counted as such.
fn fit_text(ui: &Ui, text: &str, room: f32) -> String {
    if text_width(ui, text, egui::TextStyle::Body) <= room {
        return text.to_string();
    }
    // The most characters that fit with the mark, found by halving.
    let chars: Vec<char> = text.chars().collect();
    let cut = |n: usize| format!("{}…", chars[..n].iter().collect::<String>());
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if text_width(ui, &cut(mid), egui::TextStyle::Body) <= room {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    cut(lo)
}

/// The most cells [`key_hints`] reads, so that the picker opens at once: beyond, it gives no
/// hints.
const KEY_HINT_CELLS: usize = 1_000_000;

/// How well each column of `a` would serve as a key for matching it with `b`, past the header
/// row when `header`: with the right column of the same name when `by_name`, as columns are
/// then paired, otherwise of the same place.
fn key_hints(a: &table::Table, b: &table::Table, header: bool, by_name: bool) -> Vec<KeyHint> {
    let width = |t: &table::Table| t.records.iter().map(|r| r.cells.len()).max().unwrap_or(0);
    let cells = (a.records.len() + b.records.len()) * width(a).max(width(b));
    if cells > KEY_HINT_CELLS {
        return Vec::new();
    }
    let names = |t: &table::Table| -> Vec<String> {
        t.records.first().map_or_else(Vec::new, |r| {
            r.cells.iter().map(|c| c.trim().to_string()).collect()
        })
    };
    let (left, right) = (names(a), names(b));
    let start = usize::from(header);
    // How many records repeat a value of the column, and how many leave it empty.
    let tally = |t: &table::Table, column: usize| {
        let mut seen = HashSet::new();
        let (mut repeated, mut empty) = (0, 0);
        for record in t.records.iter().skip(start) {
            match record.cells.get(column).map(|c| c.trim()) {
                Some(value) if !value.is_empty() => {
                    if !seen.insert(value) {
                        repeated += 1;
                    }
                }
                _ => empty += 1,
            }
        }
        (repeated, empty)
    };
    (0..width(a))
        .map(|column| {
            let paired = if header && by_name {
                left.get(column)
                    .filter(|n| !n.is_empty())
                    .and_then(|n| right.iter().position(|r| r == n))
            } else {
                (column < width(b)).then_some(column)
            };
            let (mut repeated, mut empty) = tally(a, column);
            if let Some(j) = paired {
                let (r, e) = tally(b, j);
                repeated += r;
                empty += e;
            }
            KeyHint {
                column,
                right: paired,
                repeated,
                empty,
            }
        })
        .collect()
}

/// What a column header's menu does with its column as a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyAction {
    /// Matches the rows by this column alone.
    Use,
    /// Adds it to the key columns.
    Add,
    /// Takes it out of the key columns.
    Remove,
}

/// The pane named in [`TableState::widths`] for the record column.
const RECORD_COLUMN: usize = usize::MAX;

/// The rows of the table view that are listed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum RowFilter {
    #[default]
    All,
    Changed,
    Added,
    Removed,
    Modified,
    Moved,
    Ambiguous,
}

/// A sheet of a workbook among the rows of the table view.
#[derive(Clone, Debug, Default)]
struct Sheet {
    name: String,
    /// Its rows, the row of its heading first when it has one.
    rows: Range<usize>,
    heading: bool,
    /// The rows that differ.
    differences: usize,
    /// The most cells a record of each side has.
    widths: [usize; 3],
}

/// Aligned rows between two consecutive records of one worksheet.
struct MergeGap {
    rows: Range<usize>,
    records: (usize, usize),
}

/// A line of the inline view.
#[derive(Clone, Copy)]
enum ULine {
    /// Row `row` as pane `pane` has it; `change` for a removed (left) or added (right) line.
    Line {
        row: usize,
        pane: usize,
        change: bool,
    },
    /// Unchanged rows `lo..hi`, folded away.
    Fold(usize, usize),
}

/// The panels of the side drawer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TextPanel {
    Review,
    Verification,
    /// The list of the differences, to go to one.
    Changes,
}

/// What a file is shown as in the Formatted view.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FormattedKind {
    Document,
    Workbook,
    /// A PDF file, read from the structure it is tagged with.
    Pdf,
    /// A PowerPoint presentation (`.pptx` and macro/template variants).
    Presentation,
}

/// Whether `path` can be shown in the Formatted view, and as what.
/// The name a pane's header gives its file, and the folder shown beside it: its description
/// when it has one (a web page's address, a file in an archive), or its file name.
pub(crate) fn pane_name(doc: &TextDoc) -> (String, String) {
    match (&doc.description, &doc.path) {
        (Some(d), _) => (d.clone(), String::new()),
        (None, Some(path)) => (
            path.file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path.parent()
                .map(|d| d.display().to_string())
                .unwrap_or_default(),
        ),
        _ => (tr("untitled").to_string(), String::new()),
    }
}

/// What the files of a text compare are, for the views it offers: the documents a Formatted
/// view reads, and the data format the Semantic and Tree views read.
struct FileKinds {
    documents: Option<Vec<std::path::PathBuf>>,
    format: Option<crate::core::semantic::Format>,
}

/// How the files of a text compare are shown, chosen on a toolbar row of its own or with
/// [`crate::ui::commands::Cmd::ShowView`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ViewMode {
    Text,
    Table,
    Formatted,
    Semantic,
    Tree,
}

impl ViewMode {
    /// Language key of the command that shows this view.
    pub fn command_label(self) -> &'static str {
        match self {
            ViewMode::Text => "cmd.view_text",
            ViewMode::Table => "cmd.view_table",
            ViewMode::Formatted => "cmd.view_formatted",
            ViewMode::Semantic => "cmd.view_semantic",
            ViewMode::Tree => "cmd.view_tree",
        }
    }
}

fn formatted_kind(path: &std::path::Path) -> Option<FormattedKind> {
    match text::extension(path).as_str() {
        "docx" | "docm" | "dotx" | "dotm" => Some(FormattedKind::Document),
        "xlsx" | "xlsm" | "xltx" | "xltm" => Some(FormattedKind::Workbook),
        "pdf" => Some(FormattedKind::Pdf),
        "pptx" | "pptm" | "potx" => Some(FormattedKind::Presentation),
        _ => None,
    }
}

/// A file's size and time of last change, when they can be read.
type FileStamp = Option<(u64, Option<SystemTime>)>;

/// What a Formatted view was made from: each file as it was on disk, and the compare options.
#[derive(Clone, PartialEq)]
struct FormattedKey {
    files: Vec<(std::path::PathBuf, FileStamp)>,
    opts: DiffOptions,
}

/// The Formatted view of Word documents.
#[derive(Default)]
struct FormattedSession {
    /// The view and what it was made from, or why it could not be made.
    view: Option<(FormattedKey, Result<MarkdownView, String>)>,
    inferred: bool,
    /// Whether why the view could not be made is only that a file has no text to show, as a
    /// scan without a text layer: a note rather than an error.
    no_text: bool,
    /// The view being made, and what from.
    job: Option<(FormattedKey, super::analysis::Task<(Prepared, bool)>)>,
}

impl FormattedSession {
    /// Dropping a job cancels it and prevents its result from replacing the current view.
    fn discard_stale_job(&mut self, key: &FormattedKey) {
        if self.job.as_ref().is_some_and(|(pending, _)| pending != key) {
            self.job = None;
        }
    }
}

impl FormattedKey {
    fn of(paths: &[std::path::PathBuf], opts: &DiffOptions) -> Self {
        FormattedKey {
            files: paths
                .iter()
                .map(|p| {
                    let meta = std::fs::metadata(p).ok();
                    (p.clone(), meta.map(|m| (m.len(), m.modified().ok())))
                })
                .collect(),
            opts: opts.clone(),
        }
    }
}

pub struct TextView {
    /// Whether the side drawer is open, and the panel it shows.
    pub drawer_open: bool,
    /// Whether the drawer was open when last drawn, `None` before that: see
    /// [`widgets::remember_open`].
    drawer_seen: Option<bool>,
    /// What the drawer's width and whether it is open are remembered under, shared by the
    /// views of a kind: text tabs, or the file compares docked below a folder list, which
    /// have less room.
    pub drawer_memory: &'static str,
    pub drawer_tab: TextPanel,
    /// The difference the Changes list last scrolled to.
    changes_shown: Option<usize>,
    /// Of three files, the middle one is the common ancestor of the other two, and is called
    /// the base. A conflict file without the base's text keeps calling it the middle.
    pub middle_is_base: bool,
    pub review_decision: Option<Box<crate::core::review_state::Decision>>,
    pub review_dirty: bool,
    semantic_mode: bool,
    semantic_page: usize,
    semantic_cache: Option<(u64, Structured)>,
    semantic_job: Option<(u64, super::analysis::Task<Structured>)>,
    semantic_base: Option<String>,
    semantic_batch: Option<(u64, crate::core::semantic::Options, SemanticBatch)>,
    semantic_filter: Option<crate::core::semantic::ChangeKind>,
    semantic_state_filter: Option<crate::core::semantic::three_way::MergeState>,
    /// Why the last value was not copied.
    semantic_message: Option<String>,
    /// The array matching key of the semantic view; empty compares arrays by position.
    semantic_array_key: String,
    /// The Tree view of two XML files, which takes the place of the text panes.
    tree_mode: bool,
    /// Whether the Tree view was shown last frame, so difference commands step through it.
    tree_active: bool,
    /// The comparison and state of the Tree view.
    pub tree: Box<super::xml_tree_view::TreeSession>,
    /// The Formatted view of Word documents, which takes the place of the text panes.
    formatted_mode: bool,
    /// Whether the Formatted view was shown last frame, so difference commands step through it.
    formatted_active: bool,
    /// Whether the Formatted, Tree or Semantic view was drawn in place of the lines.
    lines_hidden: bool,
    /// The match *Find next* or *Find previous* selected, while the text caret is still on it:
    /// keys that would change the text leave it alone, and Escape goes back to the rows.
    found_match: Option<Caret>,
    /// The Formatted view and the one being made.
    formatted: Box<FormattedSession>,
    merge_validation_generation: Option<u64>,
    merge_freshness: Option<(u64, bool)>,
    merge_preview_job: Option<(
        u64,
        super::analysis::Task<crate::core::merge_validation::MergePlan>,
    )>,
    merge_preview: Option<Box<crate::core::merge_validation::MergePlan>>,
    merge_validation: Option<Box<crate::core::merge_validation::MergeValidationReport>>,

    pub panes: Vec<Pane>,
    pub diff: DiffResult,
    opts: DiffOptions,
    frozen_options: Option<Box<DiffOptions>>,
    /// Set by the compare profile chip; the app opens the full compare options dialog.
    pub open_compare_options: bool,
    /// Compare options edited in the chip pulldown; the app writes them into settings.
    pub pending_diff: Option<DiffOptions>,
    pub cur_block: Option<usize>,
    scroll: f32,
    hscroll: f32,
    pub active_pane: usize,
    pub cursor_row: Option<usize>,
    /// Other end of the selected rows; the cursor row is one end.
    sel_anchor: Option<usize>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    inline_cache: HashMap<usize, [Vec<Range<usize>>; 3]>,
    /// The find matches and the places of the same text in the lines drawn (see
    /// [`TextView::highlights`]).
    highlight_cache: std::cell::RefCell<HighlightCache>,
    /// Rows asked for in this frame (at most a quarter of [`INLINE_CACHE_ROWS`]): kept when the
    /// cache makes room, so that two places drawn in one frame do not push each other out.
    inline_frame: HashSet<usize>,
    edit: Option<EditState>,
    /// The column selection made by Alt+dragging, if any (boxed: it is rare).
    pub col_sel: Option<Box<ColSel>>,
    /// The text caret, once a pane was clicked (boxed to keep the view small).
    caret: Option<Box<CaretState>>,
    /// Whether the last edit was typing in a line, which the next keystroke joins as one undo
    /// step.
    typing_group: bool,
    /// Whether to scroll sideways to the caret when it is next drawn.
    caret_reveal: bool,
    /// The view by source line from before the comparison was last computed again, until the
    /// rows and the layout are rebuilt.
    held: Option<Box<HeldView>>,
    pub find: FindState,
    /// The compiled find query, rebuilt when the query or its options change.
    /// The compiled find query (boxed: the view is kept small, and it is rare).
    find_re: Option<Box<(FindKey, Result<Regex, String>)>>,
    pub goto: Option<String>,
    pub table_mode: bool,
    pub table_delim: Option<char>,
    /// The delimiter of each pane's records; see [`Self::pane_delim`].
    table_delims: Vec<char>,
    /// The file each of [`Self::table_delims`] was worked out for.
    table_delim_paths: Vec<Option<std::path::PathBuf>>,
    /// How the table view matches records: by position, or by key columns (2-way).
    pub table_match: TableMatch,
    table: Box<TableState>,
    pub status: String,
    /// Message about an edit that changed many differences at once, for an undo toast.
    pub bulk_edit: Option<String>,
    scroll_to: Option<usize>,
    max_cols: usize,
    /// How long the last comparison took, in milliseconds.
    rediff_ms: f32,
    /// When typing put off comparing again: the time it is done by, unless something else
    /// needs the comparison first ([`Self::settle_diff`]).
    rediff_due: Option<f64>,
    /// The input time of the frame being drawn.
    now: f64,
    ctx_target: Option<(usize, usize)>,
    page_rows: usize,
    /// Modified panes whose file was changed by another program.
    disk_changed: Vec<usize>,
    layout: Layout,
    /// Bumped whenever rows or folds change so the layout is rebuilt.
    layout_gen: u64,
    text_layout: TextLayout,
    /// Folds (by first hidden row) the user opened.
    expanded: HashSet<usize>,
    pub collapse: bool,
    pub wrap: bool,
    /// Animated scroll: (from, to, start time).
    scroll_anim: Option<(f32, f32, f64)>,
    /// Set when difference navigation ran past the last (true) or first (false) difference,
    /// so the app can move on to the next or previous file of the folder compare.
    pub step_file: Option<bool>,
    /// Set whenever a pane was written to disk by [`Self::save_pane`], however that was
    /// triggered (the `Cmd::Save` command, but also the merge view's own "Save result"
    /// button, which calls it directly). The app checks this every frame to repack the
    /// archive this tab was opened from, if any, even when that bypassed `Cmd::Save`.
    pub saved: bool,
    /// Set when next (true) or previous conflict ran past the last or first open conflict.
    pub step_conflict: Option<bool>,
    /// Bookmarked lines of each pane, with their comments (empty when there is none).
    pub bookmarks: Vec<BTreeMap<usize, String>>,
    /// Lines the compare puts on one row (see [`SyncPoint`]), in order.
    pub sync_points: Vec<SyncPoint>,
    /// The line picked in each pane for a synchronization point being set.
    sync_pending: Vec<Option<usize>>,
    note_edit: Option<NoteEdit>,
    /// Off for a preview that must leave the keyboard to the view around it.
    pub keys_enabled: bool,
    /// A read-only preview, as the folder compare's docked one: it leaves out what would change
    /// the files (copying, merging, editing, the locks and the line-ending choice) rather than
    /// show it disabled.
    pub preview: bool,
    /// Said by a preview asked to edit, for the folder compare showing it to pass on: the
    /// preview has no status line of its own.
    pub preview_notice: Option<&'static str>,
    /// Whether the view around this one chooses how the files are shown, as a web page compare
    /// does: no Text / Semantic / Tree switch of this view's own then.
    pub modes_elsewhere: bool,
    /// The pane that shows a "paste the text here" placeholder while it is blank, for a
    /// compare that waits for its second text (File → Compare clipboard).
    pub paste_hint: Option<usize>,
    /// Whether edited lines are marked, so they are only worked out when shown.
    edit_markers: bool,
    tab_size: usize,
    /// Compare rules file of this compare (a name or path, "" = none); `None` follows the
    /// options.
    pub rules: Option<String>,
    rule_set: Option<RuleSet>,
    /// A rule to add, picked from the context menu, until the app takes it.
    pub rule_request: Option<RuleDraft>,
    /// Set when the context menu asks to open comparison diagnostics.
    pub diagnostics_request: bool,
    /// Whether the HTML report was asked for from the toolbar, until the app takes it.
    pub export_request: bool,
    sheet_request: Option<Box<[TextDoc; 2]>>,
    /// The layout picked in the toolbar, until the app takes it into the settings.
    pub layout_choice: Option<TextLayout>,
    /// Conflicts accepted as they are, by their content (see [`Self::block_key`]).
    resolved: HashSet<u64>,
    /// See [`Self::open_conflicts`]: the layout generation, number of resolved conflicts and
    /// of blocks it was worked out for, and whether each block is an open conflict.
    open_cache: std::cell::RefCell<((u64, usize, usize), Vec<bool>)>,
    /// 2-way: both files in one column instead of side by side.
    pub unified: bool,
    /// The lines of the inline view, with the layout generation, folding and row count they
    /// were worked out for.
    unified_lines: Option<((u64, bool, usize), Vec<ULine>)>,
    /// How far the inline view is scrolled and how tall it is, as last drawn.
    unified_shown: (f32, f32),
    /// Whether the inline view was the one last drawn.
    shown_unified: bool,
    id: egui::Id,
}

impl TextView {
    pub fn new(docs: Vec<TextDoc>, cfg: &Config) -> Self {
        // The whole open, beside the diff steps it runs, so a slow local compare
        // shows whether the wait was this or a later edit.
        let mut perf = crate::perf_monitor::op("compare.open").total();
        perf.set("panes", docs.len());
        perf.set("lines", docs.iter().map(|d| d.lines.len()).sum::<usize>());
        let comparison = cfg.comparison_options();
        let table_delim = docs
            .iter()
            .find_map(|d| table::delimiter_of_doc(d, &comparison));
        let bookmarks = vec![BTreeMap::new(); docs.len()];
        let mut v = TextView {
            drawer_open: false,
            drawer_seen: None,
            drawer_memory: "text_drawer",
            drawer_tab: TextPanel::Review,
            changes_shown: None,
            middle_is_base: true,
            review_decision: None,
            review_dirty: false,
            semantic_mode: false,
            semantic_page: 0,
            semantic_cache: None,
            semantic_job: None,
            semantic_base: None,
            semantic_batch: None,
            semantic_filter: None,
            semantic_state_filter: None,
            semantic_message: None,
            semantic_array_key: String::new(),
            tree_mode: false,
            tree_active: false,
            tree: Default::default(),
            formatted_mode: false,
            formatted_active: false,
            lines_hidden: false,
            found_match: None,
            formatted: Default::default(),
            merge_validation_generation: None,
            merge_freshness: None,
            merge_preview_job: None,
            merge_preview: None,
            merge_validation: None,

            panes: docs.into_iter().map(Pane::new).collect(),
            diff: DiffResult::default(),
            opts: cfg.comparison_options(),
            frozen_options: None,
            open_compare_options: false,
            pending_diff: None,
            cur_block: None,
            scroll: 0.0,
            hscroll: 0.0,
            active_pane: 0,
            cursor_row: None,
            sel_anchor: None,
            undo: Vec::new(),
            redo: Vec::new(),
            inline_cache: HashMap::new(),
            highlight_cache: Default::default(),
            inline_frame: HashSet::new(),
            edit: None,
            col_sel: None,
            caret: None,
            typing_group: false,
            caret_reveal: false,
            held: None,
            find: FindState::default(),
            find_re: None,
            goto: None,
            table_mode: table_delim.is_some(),
            table_delim,
            table_delims: Vec::new(),
            table_delim_paths: Vec::new(),
            table_match: TableMatch::default(),
            table: Box::default(),
            status: String::new(),
            bulk_edit: None,
            scroll_to: None,
            max_cols: 0,
            rediff_ms: 0.0,
            rediff_due: None,
            now: 0.0,
            ctx_target: None,
            page_rows: 30,
            disk_changed: Vec::new(),
            layout: Layout::default(),
            layout_gen: 0,
            text_layout: cfg.text_layout,
            expanded: HashSet::new(),
            collapse: cfg.collapse_unchanged,
            wrap: cfg.word_wrap,
            scroll_anim: None,
            step_file: None,
            saved: false,
            step_conflict: None,
            sync_pending: vec![None; bookmarks.len()],
            bookmarks,
            sync_points: Vec::new(),
            note_edit: None,
            keys_enabled: true,
            preview: false,
            preview_notice: None,
            modes_elsewhere: false,
            paste_hint: None,
            edit_markers: cfg.show_edit_markers,
            tab_size: cfg.tab_size,
            rules: None,
            rule_set: None,
            rule_request: None,
            diagnostics_request: false,
            export_request: false,
            sheet_request: None,
            layout_choice: None,
            resolved: HashSet::new(),
            open_cache: Default::default(),
            unified: false,
            unified_lines: None,
            unified_shown: (0.0, 0.0),
            shown_unified: false,
            id: egui::Id::unique(("textview", std::time::Instant::now())),
        };
        if v.n() == 3 && v.analysis_format().is_some() {
            v.semantic_base = Some(table::source(&v.panes[1].doc));
        }
        v.apply_prettify();
        v.rediff();
        v.first_diff();
        // Word documents, PowerPoint and PDFs open in the Formatted view; workbooks open as a table.
        v.formatted_mode = v.documents().is_some_and(|paths| {
            matches!(
                formatted_kind(&paths[0]),
                Some(FormattedKind::Document | FormattedKind::Pdf | FormattedKind::Presentation)
            )
        });
        perf.set("rows", v.diff.rows.len());
        v
    }

    pub fn n(&self) -> usize {
        self.panes.len()
    }

    pub fn title(&self) -> String {
        let names: Vec<String> = self
            .panes
            .iter()
            .map(|p| {
                // A file is named by its filename, including one read as text
                // (Word, spreadsheet, PDF, notebook, ELF). The description keeps
                // the longer note for the pane, and names a side that has no file.
                let name = p
                    .doc
                    .path
                    .as_ref()
                    .and_then(|path| path.file_name())
                    .map(|f| f.to_string_lossy().into_owned())
                    .filter(|name| !name.is_empty())
                    .or_else(|| p.doc.description.clone())
                    .unwrap_or_else(|| tr("untitled").to_string());
                if p.doc.modified {
                    format!("{name}*")
                } else {
                    name
                }
            })
            .collect();
        names.join(" ↔ ")
    }

    /// Whether there are unsaved changes, counting a line still being typed.
    pub fn is_modified(&self) -> bool {
        self.panes.iter().any(|p| p.doc.modified)
            || self.table.edit.as_ref().is_some_and(|e| {
                self.table
                    .docs
                    .get(e.pane)
                    .and_then(|t| t.as_ref().ok())
                    .and_then(|t| t.records.get(e.record))
                    .and_then(|r| r.cells.get(e.column))
                    != Some(&e.value)
            })
            || self
                .edit
                .as_ref()
                .is_some_and(|e| self.edit_original(e) != e.text)
    }

    /// Local overlays/editors get Escape before the tab-level close shortcut.
    pub fn handles_escape(&self) -> bool {
        let editing = !self.shows_inline() && (self.col_sel.is_some() || self.caret.is_some());
        self.find.open
            || self.goto.is_some()
            || self.edit.is_some()
            || editing
            || self.note_edit.is_some()
            || self.table.edit.is_some()
    }

    /// Takes in a line still being typed, as if it had been left.
    pub fn commit_pending_edit(&mut self) {
        if let Some(edit) = self.table.edit.take() {
            if let Err(error) = self.apply_cell_edit(&edit) {
                self.status = error;
            }
        }
        if let Some(e) = self.edit.take() {
            self.commit_edit(e);
        }
    }

    /// Uses the compare rules file `rules` ("" = none, `None` = the one of the options).
    pub fn set_rules(&mut self, rules: Option<String>) {
        self.rules = rules;
        self.reload_rules();
    }

    /// Reads the compare rules file again.
    pub fn reload_rules(&mut self) {
        self.rule_set = self.rules.as_deref().and_then(rules::find);
    }

    /// The options to compare with: `base` with this compare's rules, when it has its own.
    pub fn options_for(&self, base: &DiffOptions) -> Option<DiffOptions> {
        if let Some(options) = &self.frozen_options {
            return Some((**options).clone());
        }
        self.rules
            .as_ref()
            .map(|_| rules::options_with(base, self.rule_set.as_ref()))
    }

    /// A rule of `kind` taken from the line at row `r` of pane `p`, or from the selected lines.
    fn rule_draft(&self, kind: RuleKind, r: usize, p: usize) -> RuleDraft {
        let line = |row: usize, pane: usize| {
            let l = self.diff.rows.get(row)?.line(pane)?;
            self.panes[pane].doc.lines.get(l).map(String::as_str)
        };
        let text = line(r, p)
            .or_else(|| (0..self.n()).find_map(|q| line(r, q)))
            .unwrap_or("");
        // The line on every side of a row, so a pattern built from it matches all of them.
        let sides = |row: usize| -> Option<String> {
            let mut all: Vec<&str> = line(row, p).into_iter().collect();
            all.extend(
                (0..self.n())
                    .filter(|&q| q != p)
                    .filter_map(|q| line(row, q)),
            );
            (!all.is_empty()).then(|| rules::lines_pattern(&all))
        };
        let (a, b) = match kind {
            RuleKind::IgnoreLine => (
                sides(r).unwrap_or_else(|| rules::line_pattern(text)),
                String::new(),
            ),
            RuleKind::Substitute => {
                let other = (0..self.n())
                    .filter(|&q| q != p)
                    .find_map(|q| line(r, q).filter(|o| *o != text))
                    .unwrap_or(text);
                let s = rules::substitution_for(text, other);
                (s.find, s.replace)
            }
            RuleKind::IgnoreBlock => {
                let (r0, r1) = self
                    .selection()
                    .filter(|&(a, b)| (a..=b).contains(&r))
                    .unwrap_or((r, r));
                let first = (r0..=r1).find_map(|row| line(row, p).and(sides(row)));
                let last = (r0..=r1).rev().find_map(|row| line(row, p).and(sides(row)));
                let end = match (r1 > r0, last) {
                    (true, Some(l)) => l,
                    _ => String::new(),
                };
                (first.unwrap_or_else(|| rules::line_pattern(text)), end)
            }
        };
        RuleDraft { kind, a, b }
    }

    pub fn freeze_options(&mut self, mut opts: DiffOptions) {
        opts.unpackers.clear();
        self.set_options(&opts);
        self.frozen_options = Some(Box::new(opts));
    }

    /// Whether compare options are locked (snapshot / saved review).
    pub fn is_frozen(&self) -> bool {
        self.frozen_options.is_some()
    }

    pub fn set_options(&mut self, opts: &DiffOptions) {
        if self.opts != *opts {
            self.invalidate_review();
            self.opts = opts.clone();
            self.apply_prettify();
            self.rediff();
        }
    }

    /// Shows JSON / XML panes reformatted while the option is on, and the loaded text otherwise.
    /// Panes with unsaved edits are left alone.
    fn apply_prettify(&mut self) {
        if !self.opts.prettify && self.panes.iter().all(|p| p.original.is_none()) {
            return;
        }
        let _perf = crate::perf_monitor::op("compare.prettify");
        for (p, pane) in self.panes.iter_mut().enumerate() {
            if pane.doc.modified {
                continue;
            }
            let swap = if self.opts.prettify {
                match pane.original {
                    None => prettified(&pane.doc).map(|d| {
                        pane.original = Some(std::mem::replace(&mut pane.doc, d));
                    }),
                    Some(_) => None,
                }
            } else {
                pane.original.take().map(|o| pane.doc = o)
            };
            if swap.is_some() {
                pane.hl_dirty = true;
                pane.reset_baseline();
                self.bookmarks[p].clear();
                self.sync_pending[p] = None;
                self.sync_points.clear();
            }
        }
    }

    /// Comment syntax of the compared files, from the first pane whose language is known.
    fn comment_syntax(&self) -> Option<&'static comments::CommentSyntax> {
        self.panes.iter().find_map(|p| {
            p.doc
                .path
                .as_deref()
                .and_then(comments::for_path)
                .or_else(|| p.doc.syntax.as_deref().and_then(comments::for_extension))
        })
    }

    pub fn rediff(&mut self) {
        self.rediff_after_edit(None);
    }

    fn rediff_after_edit(&mut self, changed: Option<&[usize]>) {
        let started = std::time::Instant::now();
        let mut perf = crate::perf_monitor::op("diff.rediff").total();
        // A pending typing edit may have changed a pane outside this edit's scope.
        let changed = if self.rediff_due.is_some() {
            None
        } else {
            changed
        };
        self.rediff_due = None;
        self.rediff_inner(changed);
        perf.set(
            "lines",
            self.panes.iter().map(|p| p.doc.lines.len()).sum::<usize>(),
        );
        perf.set("rows", self.diff.rows.len());
        self.rediff_ms = started.elapsed().as_secs_f32() * 1000.0;
    }

    /// After typing within a line: compares again now when that is quick, else once typing
    /// pauses for [`TYPING_PAUSE`] or something else needs the comparison. The line count did not
    /// change, so until then the rows stay right and only the edited line's colors lag.
    fn rediff_soon(&mut self) {
        if self.rediff_ms < SLOW_REDIFF_MS {
            return self.rediff();
        }
        self.rediff_due = Some(self.now + TYPING_PAUSE);
        // The edited line is drawn from the text, so its layout must be made again.
        self.inline_cache.clear();
        self.layout_gen += 1;
    }

    /// Compares again now if typing put it off; every command that reads the comparison
    /// runs after this.
    pub fn settle_diff(&mut self) {
        if self.rediff_due.is_some() {
            self.rediff();
        }
    }

    /// The input of this frame: comparing again waits while it is only more typing, and is
    /// done before anything else (a click, a key that is not typing) or once typing pauses.
    fn settle_diff_for_input(&mut self, ctx: &egui::Context) {
        let (now, only_typing, typed) = ctx.input(|i| {
            let typing = |e: &egui::Event| match e {
                egui::Event::Text(_) | egui::Event::Ime(_) => true,
                egui::Event::PointerMoved(_) | egui::Event::ModifiersChanged(_) => true,
                egui::Event::Key { pressed: false, .. } => true,
                egui::Event::Key { key, modifiers, .. } => {
                    !modifiers.command
                        && !modifiers.ctrl
                        && (key.name().chars().count() == 1
                            || matches!(key, Key::Space | Key::Backspace | Key::Delete))
                }
                _ => false,
            };
            let typed = i.events.iter().any(|e| {
                matches!(e, egui::Event::Text(_) | egui::Event::Ime(_))
                    || matches!(e, egui::Event::Key { pressed: true, .. })
            });
            (i.time, i.events.iter().all(typing), typed)
        });
        self.now = now;
        let Some(due) = self.rediff_due else { return };
        if !only_typing || (!typed && now >= due) {
            self.rediff();
        } else {
            if typed {
                self.rediff_due = Some(now + TYPING_PAUSE);
            }
            let wait = self.rediff_due.map_or(0.0, |d| (d - now).max(0.0));
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
        }
    }

    fn rediff_inner(&mut self, changed: Option<&[usize]>) {
        self.hold_view();
        let syntax = self.comment_syntax();
        let refs: Vec<&[String]> = self.panes.iter().map(|p| p.doc.lines.as_slice()).collect();
        let lens: Vec<usize> = refs.iter().map(|l| l.len()).collect();
        self.sync_points = diff::valid_sync_points(&self.sync_points, &lens);
        // Do not hold the previous large alignment while allocating its replacement.
        self.diff = DiffResult::default();
        self.diff = diff::compute_synced(&refs, &self.opts, syntax, &self.sync_points);
        {
            let _perf = crate::perf_monitor::op("compare.formats");
            diff::include_doc_formats(
                &mut self.diff,
                &self.panes.iter().map(|p| &p.doc).collect::<Vec<_>>(),
                &self.opts,
            );
        }
        for (p, marks) in self.bookmarks.iter_mut().enumerate() {
            let n = self.panes[p].doc.lines.len();
            marks.retain(|&l, _| l < n);
        }
        self.update_edited(changed);
        self.recheck_review_hunks();
        self.inline_cache.clear();
        self.sel_anchor = None;
        self.restore_held_rows();
        let rows = self.diff.rows.len();
        let n = self.panes.len();
        if self
            .col()
            .is_some_and(|c| c.pane >= n || c.rows().1 >= rows)
        {
            self.col_sel = None;
        }
        if self.caret().is_some_and(|c| c.pane >= n) {
            self.drop_carets();
        }
        self.layout_gen += 1;
        if let Some(b) = self.cur_block {
            if b >= self.diff.blocks.len() {
                self.cur_block = None;
            }
        }
        {
            // Every character of every line. A file with a few enormous lines spends
            // the compare here, after the diff itself has finished.
            let _perf = crate::perf_monitor::op("compare.columns");
            self.max_cols = self
                .panes
                .iter()
                .flat_map(|p| p.doc.lines.iter())
                .map(|l| l.chars().count() + l.matches('\t').count() * 3)
                .max()
                .unwrap_or(0);
        }
        if self.table_delim.is_some() {
            let _perf = crate::perf_monitor::op("compare.table");
            self.update_table_delims();
            self.table.docs = self
                .panes
                .iter()
                .zip(&self.table_delims)
                .map(|(p, &d)| {
                    table::Table::parse(table::source(&p.doc), d)
                        .map(|t| Arc::new(t.with_spreadsheet_merges(&p.doc.sheet_merges)))
                })
                .collect();
            // The records of the selected row, to select them again in the new rows; while a
            // match runs there are no rows, only the selection to make when it ends.
            let selected = match self.table.job {
                Some(_) => self.table.restore.take(),
                None => self
                    .table
                    .selected
                    .and_then(|r| self.table.diff.rows.get(r))
                    .map(|r| r.lines()),
            };
            self.table.keyed = None;
            self.table.job = None;
            self.table.hint = None;
            self.table.key_hints = None;
            self.table.header_guess.set(None);
            self.table.sheets = None;
            self.table.scroll_to_row = None;
            self.table.changed_columns = None;
            self.table.other = None;
            self.table.other_job = None;
            if self.table.docs.iter().all(Result::is_ok) {
                if self.table_mode
                    && self.table_match.by_key()
                    && self.n() == 2
                    && !self.several_sheets()
                {
                    self.match_table_by_key(selected);
                }
                if self.table.job.is_none() && !matches!(self.table.keyed.as_deref(), Some(Ok(_))) {
                    self.table_by_position();
                }
            } else {
                self.table.diff = DiffResult::default();
            }
            self.select_table_lines(selected);
        }
    }

    /// The text changed: the file's review decision is stale. Its hunks' decisions are checked
    /// when the comparison is next computed ([`Self::recheck_review_hunks`]), so that only those
    /// whose hunk changed go stale.
    fn invalidate_review(&mut self) {
        if let Some(review) = &mut self.review_decision {
            review.stale = true;
            self.review_dirty = true;
        }
    }

    /// After the text of a reviewed file changed: a hunk decision goes stale when no hunk has its
    /// identity any more (its lines, the two lines around them or the options changed). One whose
    /// hunk is still there as it was stays as it is; a stale one never becomes current by itself.
    /// Past the size the review handles, every hunk decision goes stale.
    fn recheck_review_hunks(&mut self) {
        let Some(review) = self.review_decision.as_deref() else {
            return;
        };
        if !review.stale || review.hunks.values().all(|h| h.stale) {
            return;
        }
        let current: Option<std::collections::HashSet<String>> =
            (self.review_within_budget() && self.diff.blocks.len() <= 1000).then(|| {
                self.diff
                    .blocks
                    .iter()
                    .map(|b| self.review_hunk_id(b))
                    .collect()
            });
        let Some(review) = self.review_decision.as_deref_mut() else {
            return;
        };
        for (id, h) in &mut review.hunks {
            if !h.stale && current.as_ref().is_none_or(|ids| !ids.contains(id)) {
                h.stale = true;
                self.review_dirty = true;
            }
        }
    }
    fn mark_changed(&mut self, panes: &[usize]) {
        self.invalidate_review();
        // What find selected is gone or moved: it is the files' text now.
        self.found_match = None;
        // the rows and layout are still those of the text before the change
        self.hold_view();
        // Taken out for the remapping rather than copied: a pane can have millions of lines.
        let last = self.undo.pop();
        for &p in panes {
            self.panes[p].doc.modified = true;
            self.panes[p].hl_dirty = true;
            if let Some(before) = last.as_ref().map(|s| &s.lines[p]) {
                self.remap_bookmarks(p, before);
                self.remap_sync_points(p, before);
                self.remap_view(p, before);
            }
        }
        if let Some(s) = last {
            self.undo.push(s);
        }
        self.rediff_after_edit(Some(panes));
    }

    /// Notes where the view is by source line, while the rows and the layout are still those of
    /// the text as it is shown; kept until the layout is rebuilt, so several changes before the
    /// next frame keep the first view.
    fn hold_view(&mut self) {
        if self.held.is_some() {
            return;
        }
        let rows = &self.diff.rows;
        let line_of = |r: usize, prefer: usize| {
            let row = rows.get(r)?;
            std::iter::once(prefer)
                .chain(0..self.n())
                .find_map(|p| row.line(p).map(|l| (p, l)))
        };
        let shown = self.layout.key.is_some_and(|k| k.3 == self.layout_gen)
            && self.layout.row_line.len() == rows.len();
        // The top keeps to a pane other than the active one when it can: that is the one an edit
        // usually changes.
        let other = (0..self.n()).find(|&p| p != self.active_pane).unwrap_or(0);
        // How far into its row the view is: the display lines of a wrapped line above the top,
        // and the part of a line scrolled past.
        let scroll = self.scroll.max(0.0);
        let top = shown
            .then(|| self.layout.lines.get(scroll as usize))
            .flatten()
            .and_then(|l| match *l {
                VLine::Row(r, _) | VLine::Fold(r, _) => {
                    let into = scroll - self.layout.row_line.get(r).map_or(0.0, |&v| v as f32);
                    line_of(r, other).map(|(p, l)| (p, l, into.max(0.0)))
                }
            });
        let cursor = self.cursor_row.and_then(|r| line_of(r, self.active_pane));
        let col = self.col().and_then(|c| {
            let at = |r: usize| rows.get(r).and_then(|row| row.line(c.pane));
            Some((c.pane, at(c.anchor.0)?, at(c.head.0)?))
        });
        self.held = Some(Box::new(HeldView { top, cursor, col }));
    }

    /// Moves the held view and the caret of pane `p` with its lines after they changed from
    /// `before`: a line that is still there keeps its place in it, and one that went lands on
    /// the nearest line after it.
    fn remap_view(&mut self, p: usize, before: &[String]) {
        let caret_here = self.caret().is_some_and(|c| c.pane == p);
        let held = self.held.as_deref().copied().unwrap_or_default();
        let in_pane = held.top.is_some_and(|t| t.0 == p)
            || held.cursor.is_some_and(|c| c.0 == p)
            || held.col.is_some_and(|c| c.0 == p);
        if !caret_here && !in_pane {
            return;
        }
        let after = &self.panes[p].doc.lines;
        let map = line_map(before, after, false);
        let last = after.len().saturating_sub(1);
        let line = |l: usize| map.get(l).map_or(last, |&(to, _)| to.min(last));
        let pos = |(l, b): edit::Pos| match map.get(l) {
            Some(&(to, true)) => (to, b),
            Some(&(to, false)) => (to.min(last), 0),
            None => (last, usize::MAX),
        };
        if let Some(h) = &mut self.held {
            if let Some(t) = h.top.as_mut().filter(|t| t.0 == p) {
                t.1 = line(t.1);
            }
            if let Some(c) = h.cursor.as_mut().filter(|c| c.0 == p) {
                c.1 = line(c.1);
            }
            if let Some(c) = h.col.as_mut().filter(|c| c.0 == p) {
                (c.1, c.2) = (line(c.1), line(c.2));
            }
        }
        if let Some(cs) = self.caret.as_deref_mut().filter(|cs| cs.at.pane == p) {
            for k in std::iter::once(&mut cs.at).chain(cs.others.iter_mut()) {
                k.pos = edit::clamp(after, pos(k.pos));
                k.anchor = edit::clamp(after, pos(k.anchor));
            }
        }
    }

    /// Points the cursor row and the column selection at the rows their held lines now have.
    fn restore_held_rows(&mut self) {
        let Some(h) = self.held.as_mut() else { return };
        let (cursor, col) = (h.cursor.take(), h.col.take());
        if self.diff.rows.is_empty() {
            return;
        }
        let row = |p: usize, l: usize| self.diff.row_of_line(p, l);
        if let Some((p, l)) = cursor {
            self.cursor_row = Some(row(p, l));
        }
        if let (Some((p, a, b)), Some(s)) = (col, self.col_sel.as_deref_mut()) {
            if s.pane == p {
                let (ra, rb) = (self.diff.row_of_line(p, a), self.diff.row_of_line(p, b));
                s.anchor.0 = ra;
                s.head.0 = rb;
            }
        }
        if let Some(c) = self.caret.as_deref_mut() {
            let lines = &self.panes[c.at.pane].doc.lines;
            for k in std::iter::once(&mut c.at).chain(c.others.iter_mut()) {
                k.pos = edit::clamp(lines, k.pos);
                k.anchor = edit::clamp(lines, k.anchor);
            }
        }
    }

    /// Moves the bookmarks of pane `p` along with its lines after they changed from `before`.
    fn remap_bookmarks(&mut self, p: usize, before: &[String]) {
        let editing = self.note_edit.as_ref().is_some_and(|n| n.0 == p);
        if self.bookmarks[p].is_empty() && !editing {
            return;
        }
        let map = line_map(before, &self.panes[p].doc.lines, false);
        if editing {
            match self.note_edit.as_ref().and_then(|n| map.get(n.1).copied()) {
                Some((to, _)) => {
                    if let Some(n) = &mut self.note_edit {
                        n.1 = to;
                    }
                }
                None => self.note_edit = None,
            }
        }
        // Bookmarks of deleted lines join the line they land on, after its own comment.
        let notes = std::mem::take(&mut self.bookmarks[p]);
        let mut moved: BTreeMap<usize, String> = BTreeMap::new();
        for kept_pass in [true, false] {
            for (&l, note) in &notes {
                let Some(&(to, kept)) = map.get(l) else {
                    continue;
                };
                if kept != kept_pass {
                    continue;
                }
                let joined = moved.entry(to).or_default();
                if !note.is_empty() {
                    if !joined.is_empty() {
                        joined.push('\n');
                    }
                    joined.push_str(note);
                }
            }
        }
        self.bookmarks[p] = moved;
    }

    /// Moves the synchronization points of pane `p` along with its lines after they changed
    /// from `before`, also when the line itself was edited; a point whose line was deleted is
    /// dropped (undo brings it back).
    fn remap_sync_points(&mut self, p: usize, before: &[String]) {
        if self.sync_points.is_empty() && self.sync_pending[p].is_none() {
            return;
        }
        let map = line_map(before, &self.panes[p].doc.lines, true);
        let moved = |l: usize| map.get(l).filter(|(_, kept)| *kept).map(|&(to, _)| to);
        self.sync_points.retain_mut(|s| match moved(s[p]) {
            Some(to) => {
                s[p] = to;
                true
            }
            None => false,
        });
        self.sync_pending[p] = self.sync_pending[p].and_then(moved);
    }

    // ---------- synchronization points ----------

    /// Picks the active pane's line on the cursor row for a synchronization point (see
    /// [`Self::set_sync_point_at`]).
    pub fn set_sync_point(&mut self) {
        if let Some(r) = self.cursor_row {
            self.set_sync_point_at(r, self.active_pane);
        }
    }

    /// Picks the line of `pane` on `row` for a synchronization point. Once a line is picked in
    /// every pane, they are put on one row and the compare is worked out again. Picking a line
    /// that is part of a synchronization point removes that point.
    pub fn set_sync_point_at(&mut self, row: usize, pane: usize) {
        let Some(line) = self.diff.rows.get(row).and_then(|r| r.line(pane)) else {
            self.status = tr("sync.no_line").to_string();
            return;
        };
        if let Some(i) = self.sync_points.iter().position(|s| s[pane] == line) {
            self.sync_points.remove(i);
            self.sync_pending.iter_mut().for_each(|p| *p = None);
            self.status = tr("sync.removed").to_string();
            self.rediff();
            self.layout_gen += 1;
            return;
        }
        if self.sync_pending[pane] == Some(line) {
            // The line picked again: it is no longer picked.
            self.sync_pending[pane] = None;
            self.status = tr("sync.unpicked").to_string();
            self.layout_gen += 1;
            return;
        }
        self.sync_pending[pane] = Some(line);
        let n = self.n();
        if let Some(lines) = (0..n)
            .map(|p| self.sync_pending[p])
            .collect::<Option<Vec<_>>>()
        {
            let mut point = [0; 3];
            point[..n].copy_from_slice(&lines);
            self.sync_pending.iter_mut().for_each(|p| *p = None);
            // Points stay in order: one that would cross an existing point is refused.
            let crosses = self.sync_points.iter().any(|e| {
                let before = (0..n).all(|p| point[p] < e[p]);
                let after = (0..n).all(|p| point[p] > e[p]);
                !before && !after
            });
            if crosses {
                self.status = tr("sync.crossing").to_string();
            } else {
                self.sync_points.push(point);
                self.sync_points.sort_unstable();
                self.rediff();
                if let Some(r) = self
                    .diff
                    .rows
                    .iter()
                    .position(|r| r.line(0) == Some(point[0]))
                {
                    self.cursor_row = Some(r);
                    self.scroll_to = Some(r);
                }
                self.status = trf("sync.added", &[("n", self.sync_points.len().to_string())]);
            }
        } else {
            let missing: Vec<&str> = (0..n)
                .filter(|&p| self.sync_pending[p].is_none())
                .map(|p| self.side(p))
                .collect();
            self.status = trf(
                "sync.pick",
                &[
                    ("line", (line + 1).to_string()),
                    ("side", self.side(pane).to_string()),
                    ("others", missing.join(" / ")),
                ],
            );
        }
        self.layout_gen += 1;
    }

    pub fn has_sync_points(&self) -> bool {
        !self.sync_points.is_empty() || self.sync_pending.iter().any(Option::is_some)
    }

    /// Removes every synchronization point, and any line picked for one.
    pub fn clear_sync_points(&mut self) {
        self.sync_pending.iter_mut().for_each(|p| *p = None);
        if !self.sync_points.is_empty() {
            self.sync_points.clear();
            self.rediff();
        }
        self.status = tr("sync.cleared").to_string();
        self.layout_gen += 1;
    }

    // ---------- bookmarks ----------

    /// The pane and line a bookmark toggled on `row` refers to: the active pane's line, or the
    /// first line on that row.
    fn bookmark_target(&self, row: usize, pane: usize) -> Option<(usize, usize)> {
        let r = self.diff.rows.get(row)?;
        r.line(pane)
            .map(|l| (pane, l))
            .or_else(|| (0..self.n()).find_map(|p| r.line(p).map(|l| (p, l))))
    }

    pub fn toggle_bookmark(&mut self) {
        if let Some(r) = self.cursor_row {
            self.toggle_bookmark_at(r, self.active_pane);
        }
    }

    fn toggle_bookmark_at(&mut self, row: usize, pane: usize) {
        if let Some((p, l)) = self.bookmark_target(row, pane) {
            if self.bookmarks[p].remove(&l).is_none() {
                self.bookmarks[p].insert(l, String::new());
            }
        }
    }

    pub fn has_bookmarks(&self) -> bool {
        self.bookmarks.iter().any(|b| !b.is_empty())
    }

    pub fn clear_bookmarks(&mut self) {
        self.bookmarks.iter_mut().for_each(BTreeMap::clear);
    }

    /// Diff rows that hold a bookmark, sorted.
    fn bookmark_rows(&self) -> Vec<usize> {
        let mut rows: Vec<usize> = self
            .bookmarks
            .iter()
            .enumerate()
            .flat_map(|(p, ls)| ls.keys().map(move |&l| (p, l)))
            .map(|(p, l)| self.diff.row_of_line(p, l))
            .collect();
        rows.sort_unstable();
        rows.dedup();
        rows
    }

    fn row_bookmarked(&self, r: usize, p: usize) -> bool {
        self.diff.rows[r]
            .line(p)
            .is_some_and(|l| self.bookmarks[p].contains_key(&l))
    }

    /// The comment of a bookmark on row `r`, in the pane that has one.
    fn row_note(&self, r: usize) -> Option<&str> {
        let row = self.diff.rows.get(r)?;
        (0..self.n()).find_map(|p| {
            let note = self.bookmarks[p].get(&row.line(p)?)?;
            (!note.is_empty()).then_some(note.as_str())
        })
    }

    /// Opens the comment of the bookmark on `row` for editing, adding the bookmark if needed.
    fn edit_note_at(&mut self, row: usize, pane: usize) {
        if let Some((p, l)) = self.bookmark_target(row, pane) {
            let text = self.bookmarks[p].get(&l).cloned().unwrap_or_default();
            self.note_edit = Some((p, l, text, true));
        }
    }

    pub fn edit_note(&mut self) {
        if let Some(r) = self.cursor_row {
            self.edit_note_at(r, self.active_pane);
        }
    }

    /// Moves the cursor to the next (or previous) bookmark, wrapping around.
    pub fn goto_bookmark(&mut self, forward: bool) {
        let rows = self.bookmark_rows();
        let cur = self.cursor_row;
        let found = if forward {
            rows.iter()
                .find(|&&r| cur.is_none_or(|c| r > c))
                .or(rows.first())
        } else {
            rows.iter()
                .rev()
                .find(|&&r| cur.is_some_and(|c| r < c))
                .or(rows.last())
        };
        match found {
            Some(&row) => {
                self.sel_anchor = None;
                self.cursor_row = Some(row);
                self.scroll_to = Some(row);
                self.cur_block = self.diff.rows[row]
                    .block()
                    .filter(|&b| !self.diff.blocks[b].ignored);
                self.status = self.row_note(row).unwrap_or_default().to_string();
            }
            None => self.status = tr("msg.no_bookmarks").to_string(),
        }
    }

    // ---------- navigation ----------

    fn significant(&self) -> impl Iterator<Item = usize> + '_ {
        self.diff
            .blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| !b.ignored)
            .map(|(i, _)| i)
    }

    pub fn select_block(&mut self, b: usize) {
        if self
            .review_decision
            .as_ref()
            .is_some_and(|review| review.current_hunk.is_some())
            && self.review_within_budget()
        {
            let id = self.review_hunk_id(&self.diff.blocks[b]);
            if let Some(review) = &mut self.review_decision {
                if review.current_hunk.as_deref() != Some(&id) {
                    review.current_hunk = Some(id);
                    self.review_dirty = true;
                }
            }
        }
        self.cur_block = Some(b);
        let row = self.diff.blocks[b].first_row;
        self.cursor_row = Some(row);
        self.scroll_to = Some(row);
    }

    /// Runs `step` on the Formatted view while it is shown.
    fn formatted_step<R>(&mut self, step: impl FnOnce(&mut MarkdownView) -> R) -> Option<R> {
        match &mut self.formatted.view {
            Some((_, Ok(view))) if self.formatted_active => Some(step(view)),
            _ => None,
        }
    }

    /// Runs `step` on the Tree view and its comparison while the Tree view is shown.
    fn tree_step<R>(
        &mut self,
        step: impl FnOnce(
            &mut super::xml_tree_view::XmlTreeView,
            &crate::core::semantic::xml_tree::TreeDiff,
        ) -> R,
    ) -> Option<R> {
        match &self.tree.cache {
            Some((_, _, Ok(result))) if self.tree_active => {
                Some(step(&mut self.tree.view, &result.diff))
            }
            _ => None,
        }
    }

    pub fn first_diff(&mut self) {
        if self.formatted_step(MarkdownView::first_diff).is_some() {
            return;
        }
        if self.tree_step(|view, diff| view.edge(diff, true)).is_some() {
            return;
        }
        if let Some(rows) = self.keyed_differences() {
            if let Some(&r) = rows.first() {
                self.select_keyed_row(r);
            }
            return;
        }
        if self.positional_merge_table() {
            let first = self.table_difference_blocks().next();
            if let Some(block) = first {
                self.select_table_difference(block);
            }
            return;
        }
        let first = self.significant().next();
        if let Some(b) = first {
            self.select_block(b);
        }
    }

    /// Selects difference `n` (0-based), or the last one when there are fewer.
    pub fn go_to_diff(&mut self, n: usize) {
        if let Some(rows) = self.keyed_differences() {
            if let Some(&r) = rows.get(n).or(rows.last()) {
                self.select_keyed_row(r);
            }
            return;
        }
        if self.positional_merge_table() {
            let block = self
                .table_difference_blocks()
                .nth(n)
                .or_else(|| self.table_difference_blocks().next_back());
            if let Some(block) = block {
                self.select_table_difference(block);
            }
            return;
        }
        let sig: Vec<usize> = self.significant().collect();
        if let Some(&b) = sig.get(n).or(sig.last()) {
            self.select_block(b);
        }
    }

    pub fn last_diff(&mut self) {
        if self.formatted_step(MarkdownView::last_diff).is_some() {
            return;
        }
        if self
            .tree_step(|view, diff| view.edge(diff, false))
            .is_some()
        {
            return;
        }
        if let Some(rows) = self.keyed_differences() {
            if let Some(&r) = rows.last() {
                self.select_keyed_row(r);
            }
            return;
        }
        if self.positional_merge_table() {
            let last = self.table_difference_blocks().next_back();
            if let Some(block) = last {
                self.select_table_difference(block);
            }
            return;
        }
        let last = self.significant().last();
        if let Some(b) = last {
            self.select_block(b);
        }
    }

    /// What the three sides of block `b` hold, so a resolved conflict is known again after
    /// the differences are worked out anew.
    fn block_key(&self, b: usize) -> u64 {
        use std::hash::{Hash, Hasher};
        let blk = &self.diff.blocks[b];
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for (p, pane) in self.panes.iter().enumerate() {
            pane.doc.lines[blk.ranges[p].clone()].hash(&mut h);
        }
        h.finish()
    }

    /// Which blocks are open conflicts, worked out again once the differences or the resolved
    /// conflicts change: hashing a large conflict for every row drawn is slow.
    fn open_conflicts(&self) -> std::cell::Ref<'_, Vec<bool>> {
        let key = (self.layout_gen, self.resolved.len(), self.diff.blocks.len());
        if self.open_cache.borrow().0 != key {
            let open = (0..self.diff.blocks.len())
                .map(|b| {
                    let blk = &self.diff.blocks[b];
                    blk.kind == BlockKind::Conflict
                        && !blk.ignored
                        && (self.resolved.is_empty() || !self.resolved.contains(&self.block_key(b)))
                })
                .collect();
            *self.open_cache.borrow_mut() = (key, open);
        }
        std::cell::Ref::map(self.open_cache.borrow(), |c| &c.1)
    }

    /// A conflict that still needs a decision: not ignored and not marked resolved.
    pub fn is_open_conflict(&self, b: usize) -> bool {
        self.open_conflicts().get(b).copied().unwrap_or(false)
    }

    pub fn conflicts_left(&self) -> usize {
        self.open_conflicts().iter().filter(|&&o| o).count()
    }

    /// Block indices marked resolved (for session recovery).
    pub fn resolved_conflict_blocks(&self) -> Vec<usize> {
        if self.resolved.is_empty() {
            return Vec::new();
        }
        (0..self.diff.blocks.len())
            .filter(|&b| {
                self.diff.blocks[b].kind == BlockKind::Conflict
                    && self.resolved.contains(&self.block_key(b))
            })
            .collect()
    }

    /// Accepts the middle of conflict `b` as it is, typically after editing it by hand.
    pub fn mark_resolved(&mut self, b: usize) {
        if b < self.diff.blocks.len() && self.is_open_conflict(b) {
            self.resolved.insert(self.block_key(b));
            let row = self.diff.blocks[b].first_row;
            self.cursor_row = Some(row);
            if !self.next_diff(true) {
                self.cur_block = Some(b);
            }
        }
    }

    /// Re-applies a resolved conflict from session recovery without moving the caret.
    pub fn restore_resolved(&mut self, b: usize) {
        if b < self.diff.blocks.len() && self.diff.blocks[b].kind == BlockKind::Conflict {
            self.resolved.insert(self.block_key(b));
        }
    }

    /// Selects the first (or last) open conflict; false when there is none.
    pub fn edge_conflict(&mut self, first: bool) -> bool {
        if self.keyed().is_some() {
            return false;
        }
        let found = {
            let mut open = self.significant().filter(|&b| self.is_open_conflict(b));
            if first {
                open.next()
            } else {
                open.last()
            }
        };
        if let Some(b) = found {
            self.select_block(b);
        }
        found.is_some()
    }

    /// Selects the next difference; false when there is none after the cursor.
    pub fn next_diff(&mut self, conflicts_only: bool) -> bool {
        if let Some(found) = self.formatted_step(|view| !conflicts_only && view.next_diff()) {
            return found;
        }
        if let Some(found) = self.tree_step(|view, diff| !conflicts_only && view.step(diff, true)) {
            return found;
        }
        if self.matching() {
            return false;
        }
        if self.keyed().is_some() {
            return !conflicts_only && self.step_keyed(true) == Some(true);
        }
        if !conflicts_only && self.positional_merge_table() {
            return self.step_table_difference(true);
        }
        let blocks = &self.diff.blocks;
        let start = self.cursor_row.map_or(0, |row| {
            blocks.partition_point(|block| block.first_row <= row)
        });
        let found = (start..blocks.len())
            .find(|&b| !blocks[b].ignored && (!conflicts_only || self.is_open_conflict(b)));
        if let Some(b) = found {
            self.select_block(b);
        }
        found.is_some()
    }

    /// Selects the previous difference; false when there is none before the cursor.
    pub fn prev_diff(&mut self, conflicts_only: bool) -> bool {
        if let Some(found) = self.formatted_step(|view| !conflicts_only && view.prev_diff()) {
            return found;
        }
        if let Some(found) = self.tree_step(|view, diff| !conflicts_only && view.step(diff, false))
        {
            return found;
        }
        if self.matching() {
            return false;
        }
        if self.keyed().is_some() {
            return !conflicts_only && self.step_keyed(false) == Some(true);
        }
        if !conflicts_only && self.positional_merge_table() {
            return self.step_table_difference(false);
        }
        let row = self.cursor_row.unwrap_or(self.diff.rows.len());
        let containing = self.diff.rows.get(row).and_then(|r| r.block());
        let blocks = &self.diff.blocks;
        let end = blocks.partition_point(|block| block.first_row < row);
        let found = (0..end).rev().find(|&b| {
            Some(b) != containing
                && !blocks[b].ignored
                && (!conflicts_only || self.is_open_conflict(b))
        });
        if let Some(b) = found {
            self.select_block(b);
        }
        found.is_some()
    }

    /// Which difference of the Formatted view is selected and how many it has, while it is
    /// shown: its blocks are what the toolbar steps through then, not the lines of the text.
    fn formatted_position(&self) -> Option<(Option<usize>, usize)> {
        match &self.formatted.view {
            Some((_, Ok(view))) if self.formatted_active => Some(view.position()),
            _ => None,
        }
    }

    /// Why the formatted view shown could not be made, and whether that is only a note, such
    /// as a file without a text layer.
    fn formatted_failure(&self) -> Option<(&str, bool)> {
        match &self.formatted.view {
            Some((_, Err(error))) if self.formatted_active && !self.formatted_busy() => {
                Some((error, self.formatted.no_text))
            }
            _ => None,
        }
    }

    fn formatted_error(&self) -> Option<&str> {
        self.formatted_failure()
            .and_then(|(error, note)| (!note).then_some(error))
    }

    /// Whether the formatted view shown is being made. Only work still going on counts: a
    /// result waiting to be collected, as by a tab that is not shown, is not.
    fn formatted_busy(&self) -> bool {
        self.formatted_active
            && self
                .formatted
                .job
                .as_ref()
                .is_some_and(|(_, task)| task.running())
            && !matches!(self.formatted.view, Some((_, Ok(_))))
    }

    /// Which change of the Tree view is selected and how many there are, while it is shown:
    /// the toolbar steps through those, not the lines of the text.
    /// Until the first result is made, or when it could not be, there is no change to step
    /// through: the text's differences are not counted in its place.
    fn tree_position(&self) -> Option<(Option<usize>, usize)> {
        if !self.tree_active {
            return None;
        }
        match &self.tree.cache {
            Some((_, _, Ok(result))) => Some(self.tree.view.position(&result.diff)),
            _ => Some((None, 0)),
        }
    }

    /// Whether the Tree or Semantic view shown is being made. As for the Formatted view, only
    /// work still going on counts.
    fn analysis_busy(&self) -> bool {
        match self.view_mode() {
            ViewMode::Tree => {
                self.tree_active
                    && self
                        .tree
                        .job
                        .as_ref()
                        .is_some_and(|(_, _, task)| task.running())
            }
            ViewMode::Semantic => self
                .semantic_job
                .as_ref()
                .is_some_and(|(_, task)| task.running()),
            _ => false,
        }
    }

    /// Why the Tree view shown has no result, once nothing is being made.
    fn tree_error(&self) -> Option<&str> {
        match &self.tree.cache {
            Some((_, _, Err(error))) if self.tree_active && !self.analysis_busy() => Some(error),
            _ => None,
        }
    }

    /// Whether the view shown only compares, so nothing may be copied, merged or edited from
    /// the toolbar, the menus or the keyboard: the Tree view, whose copies would go to the
    /// text panes it hides, and a read-only preview.
    pub fn compare_only(&self) -> bool {
        self.tree_active || self.preview
    }

    /// Whether the difference commands have differences to step through: not in a Formatted
    /// or Tree view without its result, whose hidden text they would otherwise move through.
    pub(super) fn difference_navigation_available(&self) -> bool {
        (!self.formatted_active || self.formatted_position().is_some())
            && (!self.tree_active || matches!(self.tree.cache, Some((_, _, Ok(_)))))
    }

    pub fn diff_position(&self) -> (Option<usize>, usize) {
        // Asked for several times a frame, so counted without collecting.
        let place = |stops: &mut dyn Iterator<Item = usize>, at: Option<usize>| {
            let (mut pos, mut total) = (None, 0);
            for s in stops {
                if Some(s) == at {
                    pos = Some(total);
                }
                total += 1;
            }
            (pos, total)
        };
        if let Some(position) = self.formatted_position() {
            return position;
        }
        if let Some(position) = self.tree_position() {
            return position;
        }
        if let Some(d) = self.keyed() {
            let mut rows = (0..d.rows.len()).filter(|&i| d.rows[i].differs(d.ignore_order));
            return place(&mut rows, self.table.selected);
        }
        if self.positional_merge_table() {
            return place(
                &mut self.table_difference_blocks(),
                self.current_table_block(),
            );
        }
        place(&mut self.significant(), self.cur_block)
    }

    // ---------- merging ----------

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            lines: self.panes.iter().map(|p| p.doc.lines.clone()).collect(),
            kept: vec![(0, 0); self.panes.len()],
            modified: self.panes.iter().map(|p| p.doc.modified).collect(),
            saves: self.panes.iter().map(|p| p.saves).collect(),
            formats: vec![None; self.panes.len()],
            sync_points: self.sync_points.clone(),
            carets: if self.multi_caret() {
                self.carets()
            } else {
                Vec::new()
            },
        }
    }

    fn push_undo(&mut self) {
        self.typing_group = false;
        let s = self.snapshot();
        push_step(&mut self.undo, s);
        let sizes: Vec<usize> = self.undo.iter().map(Snapshot::size).collect();
        self.undo.drain(..undo_overflow(&sizes));
        self.redo.clear();
    }

    fn restore(&mut self, s: Snapshot) {
        self.hold_view();
        let keep: Vec<bool> = self.panes.iter().map(|p| p.doc.read_only).collect();
        if (0..self.n()).any(|i| !keep[i] && self.step_changes(&s, i)) {
            // The text is no longer the one that was reviewed.
            self.invalidate_review();
        }
        for (i, f) in s.formats.into_iter().enumerate() {
            if let Some(f) = f.filter(|_| !keep[i]) {
                f.restore(&mut self.panes[i].doc);
            }
        }
        for (i, lines) in s.lines.into_iter().enumerate() {
            if keep[i] || self.panes[i].doc.lines == lines {
                continue;
            }
            let before = std::mem::replace(&mut self.panes[i].doc.lines, lines);
            self.panes[i].hl_dirty = true;
            self.remap_bookmarks(i, &before);
            self.remap_sync_points(i, &before);
            self.remap_view(i, &before);
        }
        // Points set since the step stay; ones the step dropped come back (crossing ones are
        // left out by the compare).
        self.sync_points.extend(s.sync_points);
        self.sync_points.sort_unstable();
        self.sync_points.dedup();
        for (i, p) in self.panes.iter_mut().enumerate() {
            if !keep[i] {
                p.doc.modified = s.modified[i] || s.saves[i] != p.saves;
            }
        }
        self.rediff();
        self.typing_group = false;
        if let Some(c) = self.caret() {
            // the caret moved with its line; the selection stays if both ends survived
            let lines = &self.panes[c.pane].doc.lines;
            let (pos, anchor) = (edit::clamp(lines, c.pos), edit::clamp(lines, c.anchor));
            self.place_caret(c.pane, anchor, false);
            self.place_caret(c.pane, pos, true);
        }
        if !s.carets.is_empty() {
            let list = s
                .carets
                .iter()
                .enumerate()
                .map(|(i, &c)| (c, i == 0))
                .collect();
            self.set_carets(list);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) {
        if self
            .undo
            .last()
            .is_some_and(|s| self.steps_into_read_only(s))
        {
            self.status = tr("msg.readonly").to_string();
            return;
        }
        if let Some(s) = pop_step(&mut self.undo) {
            let cur = self.snapshot_for(&s);
            push_step(&mut self.redo, cur);
            self.restore(s);
        }
    }

    pub fn redo(&mut self) {
        if self
            .redo
            .last()
            .is_some_and(|s| self.steps_into_read_only(s))
        {
            self.status = tr("msg.readonly").to_string();
            return;
        }
        if let Some(s) = pop_step(&mut self.redo) {
            let cur = self.snapshot_for(&s);
            push_step(&mut self.undo, cur);
            self.restore(s);
        }
    }

    /// Whether going back to `s` would change pane `i`.
    fn step_changes(&self, s: &Snapshot, i: usize) -> bool {
        let doc = &self.panes[i].doc;
        s.lines[i] != doc.lines || s.formats[i].as_ref().is_some_and(|f| *f != format_of(doc))
    }

    /// Whether `s` would change only panes that are read-only now (made read-only after the
    /// step, or reloaded from disk since): the step then stays, with a message. Undo never
    /// writes a read-only pane; it leaves such panes as they are and restores the others.
    fn steps_into_read_only(&self, s: &Snapshot) -> bool {
        let (mut read_only, mut writable) = (false, false);
        for i in 0..self.n() {
            if self.step_changes(s, i) {
                if self.panes[i].doc.read_only {
                    read_only = true;
                } else {
                    writable = true;
                }
            }
        }
        read_only && !writable
    }

    /// The panes as they are, to go back to after restoring `s`: with the formats `s` changes.
    fn snapshot_for(&self, s: &Snapshot) -> Snapshot {
        let mut cur = self.snapshot();
        // Several carets can merge into one during a deletion. Redo must restore that
        // resulting caret too, rather than remapping the pre-edit carets through the text.
        if !s.carets.is_empty() {
            cur.carets = self.carets();
        }
        for (i, f) in s.formats.iter().enumerate() {
            if f.is_some() {
                cur.formats[i] = Some(format_of(&self.panes[i].doc));
            }
        }
        cur
    }

    fn replace_block_lines(&mut self, b: usize, from: usize, to: usize) {
        let blk = self.diff.blocks[b].clone();
        let src: Vec<String> = self.panes[from].doc.lines[blk.ranges[from].clone()].to_vec();
        let eof = blk.ranges[from].end == self.panes[from].doc.lines.len()
            && blk.ranges[to].end == self.panes[to].doc.lines.len();
        let whole = eof && blk.ranges[from].start == 0 && blk.ranges[to].start == 0;
        let source = format_of(&self.panes[from].doc);
        let old = format_of(&self.panes[to].doc);
        let d = &mut self.panes[to].doc;
        d.lines.splice(blk.ranges[to].clone(), src);
        if eof {
            d.final_newline = source.final_newline;
        }
        if whole && !self.opts.ignore_eol {
            d.eol = source.eol;
            d.mixed_eol = false;
        }
        if whole && !self.opts.ignore_codepage {
            d.encoding = source.encoding;
            d.bom = source.bom;
        }
        if format_of(d) != old {
            if let Some(s) = self.undo.last_mut() {
                s.formats[to].get_or_insert(old);
            }
        }
    }

    /// A new or empty file is written like the one it is first copied from, with one kind of
    /// line ending: `to`, `was_empty` before the last undo step, now has lines of `from`.
    fn take_format(&mut self, from: usize, to: usize, was_empty: bool) {
        if !was_empty || self.panes[to].doc.lines.is_empty() {
            return;
        }
        let (f, old) = (
            format_of(&self.panes[from].doc),
            format_of(&self.panes[to].doc),
        );
        let d = &mut self.panes[to].doc;
        (d.encoding, d.bom, d.eol, d.final_newline) = (f.encoding, f.bom, f.eol, f.final_newline);
        d.mixed_eol = false;
        if let Some(s) = self.undo.last_mut() {
            s.formats[to].get_or_insert(old);
        }
    }

    /// Writes `pane` with the line ending `e` from now on, as a step that can be undone.
    fn set_eol(&mut self, pane: usize, e: Eol) {
        let d = &self.panes[pane].doc;
        if e == d.eol && !d.mixed_eol {
            return;
        }
        let old = format_of(d);
        self.push_undo();
        if let Some(s) = self.undo.last_mut() {
            s.formats[pane] = Some(old);
        }
        let d = &mut self.panes[pane].doc;
        (d.eol, d.mixed_eol, d.modified) = (e, false, true);
        self.rediff();
    }

    fn writable(&mut self, pane: usize) -> bool {
        if self.panes[pane].doc.read_only {
            self.refuse_edit(pane);
            false
        } else {
            true
        }
    }

    /// Why typing into pane `pane` was refused: which side it is, and how to edit it if it can be.
    /// Locks or unlocks the side `pane` for editing. A file out of an archive that cannot
    /// be written back stays locked: saving it would change nothing but a temporary copy.
    fn set_lock(&mut self, pane: usize, read_only: bool) {
        let doc = &mut self.panes[pane].doc;
        let copy = !read_only
            && doc
                .path
                .as_deref()
                .is_some_and(crate::core::archive::read_only_copy);
        if copy {
            self.status = tr("msg.archive_copy_locked").to_string();
        } else {
            doc.read_only = read_only;
        }
    }

    /// What side `p` is called: in a three-way merge whose middle file is the common
    /// ancestor of the other two, the middle is the base.
    pub fn side(&self, p: usize) -> &'static str {
        if self.n() == 3 && p == 1 && !self.middle_is_base {
            tr("side.middle")
        } else {
            side_name(p, self.n())
        }
    }

    /// Says why `pane` cannot be changed: in the status line, and for a preview, which has none,
    /// through the folder compare showing it.
    fn refuse_edit(&mut self, pane: usize) {
        self.status = self.read_only_message(pane);
        if self.preview {
            self.preview_notice = Some("msg.preview_read_only");
        }
    }

    fn read_only_message(&self, pane: usize) -> String {
        let side = self.side(pane).to_string();
        // A preview has no lock to open: its file is edited in a tab of its own.
        let key = if self.preview {
            "msg.preview_read_only"
        } else if self.panes[pane].doc.compare_only {
            "msg.side_compare_only"
        } else {
            "msg.side_read_only"
        };
        trf(key, &[("side", side)])
    }

    /// Whether a control other than the files has the keyboard, or had it when this frame's
    /// keys were pressed: keys pressed on a button, the Tab that went there from the find
    /// field among them, are not for the files.
    fn another_control_has_keys(&self, ctx: &egui::Context) -> bool {
        let files = self.id.with("body");
        let other = |focus: Option<egui::Id>| focus.is_some_and(|id| id != files);
        other(widgets::start_focus(ctx)) || other(ctx.memory(|m| m.focused()))
    }

    /// Whether typed text would go into the caret's pane now: it can be edited, no other field
    /// has the keyboard and the window has it. The caret is drawn dimmed otherwise.
    fn caret_live(&self, ctx: &egui::Context) -> bool {
        self.caret()
            .is_some_and(|c| !self.panes[c.pane].doc.read_only)
            && !self.shows_inline()
            && !self.another_control_has_keys(ctx)
            && ctx.input(|i| i.focused)
    }

    pub fn copy_block(&mut self, b: usize, from: usize, to: usize) {
        if from == to
            || from >= self.n()
            || to >= self.n()
            || b >= self.diff.blocks.len()
            || !self.writable(to)
        {
            return;
        }
        if self.table_mode {
            // Line blocks pair records by position, which rows matched by key do not.
            if self.keyed().is_some() || self.table.job.is_some() {
                return;
            }
            if let (Some(Ok(a)), Some(Ok(btable))) =
                (self.table.docs.get(from), self.table.docs.get(to))
            {
                let block = &self.diff.blocks[b];
                let source = btable.copy_lines(
                    block.ranges[to].clone(),
                    a,
                    block.ranges[from].clone(),
                    self.panes[to].doc.eol.as_str(),
                );
                // A line block can hold part of a quoted cell with line breaks in it; copied
                // without the rest, its quotes no longer open and close the cell.
                let (a, btable) = (a.clone(), btable.clone());
                let checked = self
                    .pane_delim(to)
                    .ok_or("No table delimiter".to_string())
                    .and_then(|d| {
                        let copied = table::Table::parse(source.clone(), d)?;
                        if copied.copy_is_sound(&btable, &a) {
                            Ok(source)
                        } else {
                            Err("The copy would split a quoted field that has line breaks"
                                .to_string())
                        }
                    });
                if let Err(error) = checked.and_then(|source| self.replace_table_source(to, source))
                {
                    self.status = error;
                }
            }
            return;
        }
        self.push_undo();
        let was_empty = self.panes[to].doc.lines.is_empty();
        let row = self.diff.blocks[b].first_row;
        self.replace_block_lines(b, from, to);
        self.take_format(from, to, was_empty);
        self.mark_changed(&[to]);
        // stay near the merged position
        self.cur_block = None;
        self.cursor_row = Some(row);
        let blocks = &self.diff.blocks;
        let start = blocks.partition_point(|block| block.first_row < row);
        if let Some(offset) = blocks[start..].iter().position(|block| !block.ignored) {
            self.select_block(start + offset);
        }
    }

    /// Alt+Right / Alt+Left semantics.
    /// The selected rows, when more than one row is selected.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let (a, c) = (self.sel_anchor?, self.cursor_row?);
        (a != c && a.max(c) < self.diff.rows.len()).then(|| (a.min(c), a.max(c)))
    }

    /// The lines of `pane` in the selected rows, or on the cursor row.
    pub fn selected_text(&self, pane: usize) -> Option<String> {
        let (r0, r1) = self
            .selection()
            .or_else(|| self.cursor_row.map(|r| (r, r)))?;
        let rows = self.diff.rows.get(r0..=r1)?;
        let doc = &self.panes[pane].doc;
        let lines: Vec<&str> = rows
            .iter()
            .filter_map(|r| r.line(pane))
            .map(|l| doc.lines[l].as_str())
            .collect();
        (!lines.is_empty()).then(|| {
            let mut text = lines.join(doc.eol.as_str());
            if lines.len() > 1 {
                text.push_str(doc.eol.as_str());
            }
            text
        })
    }

    /// Replaces the lines of `to` in rows `r0..=r1` with the lines of `from` in those rows.
    pub fn copy_rows(&mut self, r0: usize, r1: usize, from: usize, to: usize) {
        if from == to
            || to >= self.n()
            || r1 >= self.diff.rows.len()
            || !self.writable(to)
            || self.matching()
        {
            return;
        }
        let rows = &self.diff.rows[r0..=r1];
        let src: Vec<String> = rows
            .iter()
            .filter_map(|r| r.line(from))
            .map(|l| self.panes[from].doc.lines[l].clone())
            .collect();
        let range = self.line_range(to, r0, r1);
        if self.panes[to].doc.lines[range.clone()] == src[..] {
            return;
        }
        let n = src.len().max(range.len());
        let start = range.start;
        self.push_undo();
        let was_empty = self.panes[to].doc.lines.is_empty();
        self.panes[to].doc.lines.splice(range, src);
        self.take_format(from, to, was_empty);
        self.mark_changed(&[to]);
        let row = self.diff.row_of_line(to, start);
        self.cursor_row = Some(row);
        self.cur_block = self.diff.rows.get(row).and_then(|r| r.block());
        self.status = trf("msg.copied_lines", &[("n", n.to_string())]);
    }

    /// Source and target panes of copying to the right or to the left.
    fn copy_direction(&self, to_right: bool) -> (usize, usize) {
        if self.n() == 2 {
            if to_right {
                (0, 1)
            } else {
                (1, 0)
            }
        } else if to_right {
            let from = self.active_pane.min(1);
            (from, from + 1)
        } else {
            let from = self.active_pane.max(1);
            (from, from - 1)
        }
    }

    pub fn copy_current(&mut self, to_right: bool) {
        if self.matching() {
            return;
        }
        if self.keyed().is_some() {
            if let Some(row) = self.table_cursor() {
                let (from, to) = if to_right { (0, 1) } else { (1, 0) };
                self.copy_keyed_row(row, from, to);
            }
            return;
        }
        if let Some((r0, r1)) = self.selection() {
            let (from, to) = self.copy_direction(to_right);
            self.copy_rows(r0, r1, from, to);
            return;
        }
        if self.positional_merge_table() {
            let Some(index) = self.current_table_block() else {
                return;
            };
            let (from, to) = self.copy_direction(to_right);
            if self.table.diff.blocks[index].ignored || !self.writable(to) {
                return;
            }
            let block = &self.table.diff.blocks[index];
            let (Ok(source), Ok(destination)) = (&self.table.docs[from], &self.table.docs[to])
            else {
                return;
            };
            let copied = destination.copy_lines(
                destination.record_lines(block.ranges[to].clone()),
                source,
                source.record_lines(block.ranges[from].clone()),
                self.panes[to].doc.eol.as_str(),
            );
            if let Err(error) = self.replace_table_source(to, copied) {
                self.status = error;
            }
            return;
        }
        let Some(b) = self.cur_block else { return };
        let (from, to) = if self.n() == 2 {
            if to_right {
                (0, 1)
            } else {
                (1, 0)
            }
        } else if to_right {
            let from = self.active_pane.min(1);
            (from, from + 1)
        } else {
            let from = self.active_pane.max(1);
            (from, from - 1)
        };
        self.copy_block(b, from, to);
    }

    pub fn copy_all(&mut self, from: usize, to: usize) {
        if from == to || to >= self.n() || !self.writable(to) {
            return;
        }
        self.push_undo();
        let was_empty = self.panes[to].doc.lines.is_empty();
        let blocks: Vec<usize> = self.significant().collect();
        for &b in blocks.iter().rev() {
            self.replace_block_lines(b, from, to);
        }
        self.take_format(from, to, was_empty);
        let old = format_of(&self.panes[to].doc);
        let source = format_of(&self.panes[from].doc);
        let d = &mut self.panes[to].doc;
        if !self.opts.ignore_eol {
            (d.eol, d.mixed_eol, d.original_eols) =
                (source.eol, source.mixed_eol, source.original_eols);
        }
        if !self.opts.ignore_codepage {
            (d.encoding, d.bom) = (source.encoding, source.bom);
        }
        if format_of(d) != old {
            self.undo.last_mut().unwrap().formats[to].get_or_insert(old);
        }
        self.mark_changed(&[to]);
        self.cur_block = None;
        self.status = trf("msg.copied_blocks", &[("n", blocks.len().to_string())]);
        if !blocks.is_empty() {
            self.bulk_edit = Some(self.status.clone());
        }
    }

    /// Three-way: replaces the middle of the current difference with the left lines followed by
    /// the right lines (`left_first`), or the other way round.
    pub fn take_both(&mut self, left_first: bool) {
        let Some(b) = self.cur_block else { return };
        self.take_both_at(b, left_first);
    }

    fn take_both_at(&mut self, b: usize, left_first: bool) {
        if self.n() != 3 || b >= self.diff.blocks.len() || !self.writable(1) {
            return;
        }
        let blk = self.diff.blocks[b].clone();
        let (first, second) = if left_first { (0, 2) } else { (2, 0) };
        let mut lines = self.panes[first].doc.lines[blk.ranges[first].clone()].to_vec();
        lines.extend_from_slice(&self.panes[second].doc.lines[blk.ranges[second].clone()]);
        if self.panes[1].doc.lines[blk.ranges[1].clone()] == lines[..] {
            return;
        }
        self.push_undo();
        let was_empty = self.panes[1].doc.lines.is_empty();
        let start = blk.ranges[1].start;
        self.panes[1].doc.lines.splice(blk.ranges[1].clone(), lines);
        let from = if blk.ranges[first].is_empty() {
            second
        } else {
            first
        };
        self.take_format(from, 1, was_empty);
        self.mark_changed(&[1]);
        let row = self.diff.row_of_line(1, start);
        self.cursor_row = Some(row);
        self.cur_block = self.diff.rows.get(row).and_then(|r| r.block());
        // The middle now differs from both sides, which alone would still read as a conflict.
        if let Some(nb) = self.cur_block.filter(|&nb| self.is_open_conflict(nb)) {
            self.resolved.insert(self.block_key(nb));
        }
    }

    /// Whether "take both" applies to the current difference.
    pub fn can_take_both(&self) -> bool {
        self.n() == 3
            && !self.panes[1].doc.read_only
            && self
                .cur_block
                .is_some_and(|b| self.diff.blocks.get(b).is_some_and(|b| !b.ignored))
    }

    /// Three-way: merges all non-conflicting changes into the middle pane.
    /// Run the same merge on an isolated in-memory view; never save or modify this view.
    pub fn preview_merge(
        &self,
        cfg: &Config,
    ) -> anyhow::Result<crate::core::merge_validation::MergePlan> {
        anyhow::ensure!(self.n() == 3, "Merge preview requires three panes");
        let docs: Vec<_> = self.panes.iter().map(|p| p.doc.clone()).collect();
        let mut local = cfg.clone();
        local.diff = self.opts.clone();
        let mut preview = Self::new(docs.clone(), &local);
        preview.opts = self.opts.clone();
        preview.sync_points = self.sync_points.clone();
        preview.panes[1].doc.read_only = false;
        let refs: Vec<_> = docs.iter().map(|d| d.lines.as_slice()).collect();
        let mut alignment =
            diff::compute_synced(&refs, &self.opts, self.comment_syntax(), &self.sync_points);
        diff::include_doc_formats(&mut alignment, &docs.iter().collect::<Vec<_>>(), &self.opts);
        preview.auto_merge();
        Ok(crate::core::merge_validation::text_plan(
            &docs,
            &self.opts,
            &preview.panes[1].doc,
            &alignment,
        ))
    }

    pub fn auto_merge(&mut self) {
        if self.n() != 3 || !self.writable(1) {
            return;
        }
        // One line for the whole merge. The diff, the line endings and the block
        // writes are their own lines, so a slow local merge names which of them it was.
        let mut perf = crate::perf_monitor::op("merge.auto").always().total();
        let lines = self.panes.iter().map(|p| p.doc.lines.len()).sum::<usize>();
        perf.set("lines", lines);
        fn merge<T: PartialEq + Clone>(left: &T, base: &T, right: &T) -> T {
            if left == base {
                right.clone()
            } else if right == base || left == right {
                left.clone()
            } else {
                base.clone()
            }
        }
        let formats: Vec<_> = self.panes.iter().map(|p| format_of(&p.doc)).collect();
        let refs: Vec<&[String]> = self.panes.iter().map(|p| p.doc.lines.as_slice()).collect();
        self.diff =
            diff::compute_synced(&refs, &self.opts, self.comment_syntax(), &self.sync_points);
        // Building one terminator per line, then walking the alignment when endings count.
        let endings_perf = crate::perf_monitor::op("merge.endings");
        let mut endings: Vec<Vec<Eol>> = self
            .panes
            .iter()
            .map(|p| {
                (0..p.doc.lines.len())
                    .map(|i| p.doc.line_eol(i).unwrap_or(p.doc.eol))
                    .collect()
            })
            .collect();
        // Reuse text alignment, so terminator changes on retained lines also follow
        // insertions/deletions. Missing sides do not invent a terminator change.
        if !self.opts.ignore_eol {
            for row in &self.diff.rows {
                if let Some(base) = row.line(1) {
                    let b = endings[1][base];
                    let l = row
                        .line(0)
                        .and_then(|i| self.panes[0].doc.line_eol(i))
                        .unwrap_or(b);
                    let r = row
                        .line(2)
                        .and_then(|i| self.panes[2].doc.line_eol(i))
                        .unwrap_or(b);
                    let merged = merge(&l, &b, &r);
                    for (p, line) in row.lines().iter().enumerate() {
                        if let Some(i) = line {
                            endings[p][*i] = merged;
                        }
                    }
                }
            }
        }
        drop(endings_perf);
        let mut output_endings = endings[1].clone();
        self.push_undo();
        let was_empty = self.panes[1].doc.lines.is_empty();
        let blocks: Vec<(usize, BlockKind)> = self
            .significant()
            .map(|b| (b, self.diff.blocks[b].kind))
            .collect();
        let mut merged = 0;
        // Of the first block merged, as the blocks are merged from the end.
        let mut first_from = 0;
        let mut apply = crate::perf_monitor::op("merge.apply");
        apply.set("blocks", blocks.len());
        for &(b, kind) in blocks.iter().rev() {
            let from = match kind {
                BlockKind::LeftOnly | BlockKind::BothSame => 0,
                BlockKind::RightOnly => 2,
                _ => continue,
            };
            let block = &self.diff.blocks[b];
            output_endings.splice(
                block.ranges[1].clone(),
                endings[from][block.ranges[from].clone()].iter().copied(),
            );
            self.replace_block_lines(b, from, 1);
            first_from = from;
            merged += 1;
        }
        apply.set("merged", merged);
        drop(apply);
        self.take_format(first_from, 1, was_empty);
        let [l, b, r] = [&formats[0], &formats[1], &formats[2]];
        let d = &mut self.panes[1].doc;
        // These are independent properties: a text edit need not conflict with a BOM edit.
        if !self.opts.ignore_codepage {
            d.encoding = merge(&l.encoding, &b.encoding, &r.encoding);
            d.bom = merge(&l.bom, &b.bom, &r.bom);
        }
        d.final_newline = merge(&l.final_newline, &b.final_newline, &r.final_newline);
        if !self.opts.ignore_eol {
            let last = output_endings.len().saturating_sub(1);
            let terminators: Vec<_> = output_endings
                .iter()
                .enumerate()
                .map(|(i, &eol)| {
                    if i == last && !d.final_newline {
                        None
                    } else {
                        Some(eol)
                    }
                })
                .collect();
            let mut counts = text::EolCounts::default();
            for &eol in &terminators {
                counts.add(eol);
            }
            d.eol = counts.dominant().unwrap_or(b.eol);
            d.mixed_eol = counts.mixed();
            d.original_eols = if d.mixed_eol { terminators } else { Vec::new() };
            // A successful mixed-EOL merge must retain those edits when it is saved.
            if d.mixed_eol {
                d.preserve_eols = true;
            }
        }
        if format_of(d) != formats[1] {
            self.undo.last_mut().unwrap().formats[1].get_or_insert(formats[1].clone());
        }
        self.mark_changed(&[1]);
        self.cur_block = None;
        let conflicts = self.conflicts_left();
        perf.set("merged", merged);
        perf.set("conflicts", conflicts);
        self.status = trf(
            "msg.auto_merged",
            &[("n", merged.to_string()), ("c", conflicts.to_string())],
        );
        if merged > 0 {
            self.bulk_edit = Some(self.status.clone());
        }
        if conflicts > 0 {
            self.cursor_row = Some(0);
            self.next_diff(true);
        }
    }

    // ---------- editing ----------

    fn insert_index(&self, pane: usize, row: usize) -> usize {
        for r in (0..row.min(self.diff.rows.len())).rev() {
            if let Some(l) = self.diff.rows[r].line(pane) {
                return l + 1;
            }
        }
        0
    }

    fn begin_edit(&mut self, row: usize, pane: usize) {
        if self.table_mode {
            if let Some(line) = self.diff.rows.get(row).and_then(|r| r.line(pane)) {
                if let Some(record) = self
                    .table
                    .docs
                    .get(pane)
                    .and_then(|t| t.as_ref().ok())
                    .and_then(|t| t.records.iter().position(|r| r.lines.contains(&line)))
                {
                    self.begin_cell_edit(pane, record, self.table.column);
                }
            }
            return;
        }
        if self.panes[pane].doc.read_only {
            self.refuse_edit(pane);
            return;
        }
        self.col_sel = None;
        self.drop_carets();
        let mut e = EditState {
            row,
            pane,
            text: String::new(),
            focus: true,
        };
        e.text = self.edit_original(&e);
        self.edit = Some(e);
    }

    /// The lines of `pane` in rows `r0..=r1`, or the place where lines would go there when those
    /// rows have none of its lines.
    fn line_range(&self, pane: usize, r0: usize, r1: usize) -> std::ops::Range<usize> {
        let rows = self.diff.rows.get(r0..=r1).unwrap_or(&[]);
        let mut lines = rows.iter().filter_map(|r| r.line(pane));
        match (lines.next(), lines.next_back()) {
            (Some(a), b) => a..b.unwrap_or(a) + 1,
            _ => {
                let at = self.insert_index(pane, r0);
                at..at
            }
        }
    }

    /// The text an edit started from: its lines joined by newlines.
    fn edit_original(&self, e: &EditState) -> String {
        self.panes[e.pane].doc.lines[self.line_range(e.pane, e.row, e.row)].join("\n")
    }

    /// Replaces the lines of the edit with its text, as one undo step.
    fn commit_edit(&mut self, e: EditState) {
        let range = self.line_range(e.pane, e.row, e.row);
        let new_lines: Vec<String> = e
            .text
            .split('\n')
            .map(|s| s.trim_end_matches('\r').to_string())
            .collect();
        let doc = &self.panes[e.pane].doc;
        // Leaving an untouched editor, or an empty one on a row without a line, changes nothing.
        if doc.lines[range.clone()] == new_lines[..] || (range.is_empty() && e.text.is_empty()) {
            return;
        }
        self.push_undo();
        self.panes[e.pane].doc.lines.splice(range, new_lines);
        self.mark_changed(&[e.pane]);
    }

    /// Removes the lines of `pane` in rows `r0..=r1` as one undo step, and returns how many.
    fn delete_rows(&mut self, pane: usize, r0: usize, r1: usize) -> usize {
        if !self.writable(pane) {
            return 0;
        }
        let range = self.line_range(pane, r0, r1);
        if range.is_empty() {
            return 0;
        }
        let (start, n) = (range.start, range.len());
        self.push_undo();
        self.panes[pane].doc.lines.drain(range);
        self.mark_changed(&[pane]);
        let len = self.panes[pane].doc.lines.len();
        let row = self
            .diff
            .row_of_line(pane, start.min(len.saturating_sub(1)));
        self.cursor_row = (row < self.diff.rows.len()).then_some(row);
        self.cur_block = self.cursor_row.and_then(|r| self.diff.rows[r].block());
        self.status = trf("msg.deleted_lines", &[("n", n.to_string())]);
        n
    }

    pub fn caret(&self) -> Option<Caret> {
        self.caret.as_deref().map(|s| s.at)
    }

    /// Every caret, the primary one first.
    pub fn carets(&self) -> Vec<Caret> {
        self.caret.as_deref().map_or_else(Vec::new, |s| {
            std::iter::once(s.at)
                .chain(s.others.iter().copied())
                .collect()
        })
    }

    /// Whether there is more than one caret.
    fn multi_caret(&self) -> bool {
        self.caret.as_ref().is_some_and(|s| !s.others.is_empty())
    }

    /// Makes `carets` the carets (marked `true`: the primary one), merged where they overlap,
    /// and points the view at the primary one.
    fn set_carets(&mut self, mut carets: Vec<(Caret, bool)>) {
        merge_carets(&mut carets);
        let Some(i) = carets
            .iter()
            .position(|(_, p)| *p)
            .or(carets.len().checked_sub(1))
        else {
            self.drop_carets();
            return;
        };
        let (primary, _) = carets.remove(i);
        let preedit = self
            .caret
            .as_mut()
            .map(|s| std::mem::take(&mut s.preedit))
            .unwrap_or_default();
        let lines = &self.panes[primary.pane].doc.lines;
        let fit = |c: Caret| Caret {
            pos: edit::clamp(lines, c.pos),
            anchor: edit::clamp(lines, c.anchor),
            ..c
        };
        self.caret = Some(Box::new(CaretState {
            at: fit(primary),
            preedit,
            others: carets.into_iter().map(|(c, _)| fit(c)).collect(),
            batch: None,
        }));
        self.col_sel = None;
        self.follow_caret();
    }

    /// Removes every caret: the keys go back to the rows.
    fn drop_carets(&mut self) {
        self.caret = None;
        self.found_match = None;
    }

    /// Whether the text caret is on the match *Find next* or *Find previous* selected.
    fn on_found_match(&self) -> bool {
        !self.multi_caret() && self.found_match.is_some() && self.found_match == self.caret()
    }

    /// Keeps only the primary caret.
    fn single_caret(&mut self) {
        if let Some(s) = &mut self.caret {
            s.others.clear();
        }
        self.typing_group = false;
    }

    /// Applies `op`, written for one caret, at each caret in turn, from the last in the text to
    /// the first, as one undo step: carets already done move with the text each edit changes
    /// before them. `op` gets the caret's index in text order and the number of carets.
    fn at_each_caret(&mut self, op: impl FnMut(&mut Self, usize, usize)) {
        self.at_each_caret_with(true, op);
    }

    /// [`Self::at_each_caret`]; without `edits`, `op` only moves carets, so no text is kept
    /// for an undo step.
    fn at_each_caret_with(&mut self, edits: bool, mut op: impl FnMut(&mut Self, usize, usize)) {
        if !self.multi_caret() {
            op(self, 0, 1);
            return;
        }
        let state = self.caret.take().expect("carets");
        let pane = state.at.pane;
        let mut carets: Vec<(Caret, bool)> = std::iter::once((state.at, true))
            .chain(state.others.iter().map(|&c| (c, false)))
            .collect();
        merge_carets(&mut carets);
        // A key at a caret changes only the lines of its selection and the line on each side
        // (Backspace at a line start, Delete at its end), so only those are kept for the undo
        // step, not the whole file at every key.
        let old_len = self.panes[pane].doc.lines.len();
        let lo = carets
            .iter()
            .map(|(c, _)| c.range().0 .0)
            .min()
            .unwrap_or(0)
            .saturating_sub(1)
            .min(old_len);
        let hi = carets
            .iter()
            .map(|(c, _)| c.range().1 .0)
            .max()
            .unwrap_or(0)
            .saturating_add(2)
            .clamp(lo, old_len);
        let kept: Vec<String> = if edits {
            self.panes[pane].doc.lines[lo..hi].to_vec()
        } else {
            Vec::new()
        };
        #[cfg(debug_assertions)]
        let whole = self.panes[pane].doc.lines.clone();
        let count = carets.len();
        let mut batch = Batch {
            changed: false,
            typing: true,
        };
        let mut done: Vec<(Caret, bool)> = Vec::with_capacity(count);
        for (index, &(c, primary)) in carets.iter().enumerate().rev() {
            let lines = &self.panes[pane].doc.lines;
            let old_len = lines.len();
            let tail = |p: edit::Pos| {
                lines
                    .get(p.0)
                    .and_then(|t| t.get(p.1..))
                    .unwrap_or("")
                    .to_string()
            };
            let tails: Vec<(String, String)> = done
                .iter()
                .map(|(d, _)| (tail(d.pos), tail(d.anchor)))
                .collect();
            self.caret = Some(Box::new(CaretState {
                at: c,
                preedit: String::new(),
                others: Vec::new(),
                batch: Some(Batch {
                    changed: false,
                    typing: true,
                }),
            }));
            op(self, index, count);
            let Some(after) = self.caret.take() else {
                done.push((c, primary));
                continue;
            };
            let edited = after.batch.is_some_and(|b| b.changed);
            if edited {
                let b = after.batch.unwrap_or(batch);
                batch.changed = true;
                batch.typing &= b.typing;
                let lines = &self.panes[pane].doc.lines;
                for ((d, _), (pos_tail, anchor_tail)) in done.iter_mut().zip(&tails) {
                    d.pos = shift_past_edit(lines, old_len, d.pos, pos_tail);
                    d.anchor = shift_past_edit(lines, old_len, d.anchor, anchor_tail);
                }
            }
            done.push((after.at, primary));
        }
        debug_assert!(edits || !batch.changed, "a caret move changed the text");
        if batch.changed {
            // One undo step for all of them, taken from the text before the first edit: the
            // kept lines go back in for the snapshot, and the edited ones after it.
            let new_len = self.panes[pane].doc.lines.len();
            let end = (hi + new_len).saturating_sub(old_len).max(lo);
            #[cfg(debug_assertions)]
            {
                let now = &self.panes[pane].doc.lines;
                debug_assert!(
                    now[..lo] == whole[..lo] && now[end..] == whole[hi..],
                    "a caret edit changed lines outside {lo}..{hi}"
                );
            }
            let joins = batch.typing && self.typing_group && !self.undo.is_empty();
            self.caret = Some(state);
            if !joins {
                let lines = &mut self.panes[pane].doc.lines;
                let edited: Vec<String> = lines.splice(lo..end, kept).collect();
                self.push_undo();
                self.panes[pane].doc.lines.splice(lo..hi, edited);
            }
            if batch.typing {
                self.invalidate_review();
                let p = &mut self.panes[pane];
                p.doc.modified = true;
                p.hl_dirty = true;
                self.redo.clear();
                self.rediff_soon();
            } else {
                self.mark_changed(&[pane]);
            }
        } else {
            self.caret = Some(state);
        }
        self.set_carets(done);
        self.typing_group = batch.changed && batch.typing;
    }

    /// Ctrl+click (⌘-click on macOS) at `at` of pane `pane`: adds a caret there, or removes the
    /// one there when there are others. In another pane, or without a caret, it is just placed.
    fn toggle_caret(&mut self, pane: usize, at: edit::Pos) {
        let carets = self.carets();
        if carets.first().is_none_or(|c| c.pane != pane) {
            self.place_caret(pane, at, false);
            return;
        }
        let hit = carets.iter().position(|c| {
            let (a, b) = c.range();
            c.pos == at || (c.has_selection() && a <= at && at <= b)
        });
        let mut list: Vec<(Caret, bool)> = carets.into_iter().map(|c| (c, false)).collect();
        match hit {
            Some(i) if list.len() > 1 => {
                list.remove(i);
                let last = list.len() - 1;
                // The primary one stays, or the one added before it takes over.
                let keep = if i == 0 { last } else { 0 };
                list[keep].1 = true;
            }
            Some(_) => return,
            None => {
                let at = edit::clamp(&self.panes[pane].doc.lines, at);
                list.push((
                    Caret {
                        pane,
                        pos: at,
                        anchor: at,
                        want: None,
                    },
                    true,
                ));
            }
        }
        self.set_carets(list);
        self.typing_group = false;
    }

    /// Ctrl+Alt+Up or Down (⌘⌥ on macOS): a new caret on the line above the first caret, or
    /// below the last, at the same display column.
    fn add_caret_line(&mut self, down: bool) {
        let carets = self.carets();
        let Some(&first) = carets.first() else { return };
        let edge = if down {
            carets.iter().max_by_key(|c| c.pos)
        } else {
            carets.iter().min_by_key(|c| c.pos)
        };
        let Some(&edge) = edge else { return };
        let lines = &self.panes[first.pane].doc.lines;
        let tab = self.tab_size;
        let Some(line) = edge.pos.0.checked_add_signed(if down { 1 } else { -1 }) else {
            return;
        };
        let Some(text) = lines.get(line) else { return };
        let want = edge.want.unwrap_or_else(|| {
            edit::col_at(
                lines.get(edge.pos.0).map_or("", String::as_str),
                edge.pos.1,
                tab,
            )
        });
        let at = (line, edit::byte_at(text, want, tab).0);
        let mut list: Vec<(Caret, bool)> = carets.into_iter().map(|c| (c, false)).collect();
        list.push((
            Caret {
                pane: first.pane,
                pos: at,
                anchor: at,
                want: Some(want),
            },
            true,
        ));
        self.set_carets(list);
        self.typing_group = false;
    }

    /// Whether typed keys go into a pane, so that one-key shortcuts must leave them alone. The
    /// inline view only shows the files: a caret kept from the side-by-side view waits there.
    pub fn takes_text(&self) -> bool {
        self.caret.is_some() && !self.table_mode && !self.shows_inline()
    }

    /// Whether typed characters are taken here: by the caret or by a column selection.
    pub fn takes_typing(&self) -> bool {
        self.takes_text() || self.col_sel.is_some()
    }

    /// Whether typed characters would go into the caret's pane, which is not read-only, so
    /// shortcuts that type a character (Option+letter on macOS) must leave it alone.
    pub fn types_into_pane(&self) -> bool {
        self.takes_text()
            && self
                .caret
                .as_ref()
                .is_some_and(|s| !self.panes[s.at.pane].doc.read_only)
    }

    /// Whether the inline view is the one shown, which shows the files without editing them.
    pub fn shows_inline(&self) -> bool {
        self.unified && self.n() == 2 && !self.table_mode
    }

    /// Edit side by side: leaves the inline view for the side-by-side one, with the text caret
    /// on the inline view's cursor line (or where it was, when it is still on that line).
    pub fn edit_side_by_side(&mut self) {
        let at = self.cursor_row.and_then(|row| {
            let pane = self.active_pane;
            let line = self.diff.rows.get(row)?.line(pane)?;
            Some((row, pane, line))
        });
        self.unified = false;
        let Some((row, pane, line)) = at else { return };
        if !self
            .caret()
            .is_some_and(|c| c.pane == pane && c.pos.0 == line)
        {
            self.place_caret(pane, (line, 0), false);
        }
        self.cursor_row = Some(row);
        self.scroll_to = Some(row);
    }

    /// Whether the text caret takes `key` with modifiers `m` before the shortcuts see it (the
    /// word keys of macOS, Option+Left and Option+Right, are Alt+Left and Alt+Right).
    pub fn takes_key(&self, key: Key, m: Modifiers) -> bool {
        self.takes_text() && Self::caret_key(key, m)
    }

    /// Puts the caret of `pane` at `pos`; `extend` keeps the other end of the selection.
    pub fn place_caret(&mut self, pane: usize, pos: edit::Pos, extend: bool) {
        if pane >= self.n() {
            return;
        }
        let pos = edit::clamp(&self.panes[pane].doc.lines, pos);
        let anchor = match self.caret() {
            Some(c) if extend && c.pane == pane => c.anchor,
            _ => pos,
        };
        let batch = self.caret.as_ref().and_then(|s| s.batch);
        self.caret = Some(Box::new(CaretState {
            at: Caret {
                pane,
                pos,
                anchor,
                want: None,
            },
            preedit: String::new(),
            others: Vec::new(),
            batch,
        }));
        self.col_sel = None;
        self.typing_group = false;
        self.follow_caret();
    }

    /// Points the cursor row and the row selection at the caret, and scrolls to it.
    fn follow_caret(&mut self) {
        let Some(c) = self.caret() else { return };
        self.active_pane = c.pane;
        self.caret_reveal = true;
        if self.diff.rows.is_empty() {
            return;
        }
        // A selection over several lines selects their rows, for copying them to another side;
        // when it ends at the start of a line (a whole line, say), that line is not one of them.
        let (a, b) = c.range();
        let last = if b.0 > a.0 && b.1 == 0 { b.0 - 1 } else { b.0 };
        let line_of = |end: edit::Pos| if end == b { last } else { end.0 };
        let (pos_line, anchor_line) = (line_of(c.pos), line_of(c.anchor));
        let row = self.diff.row_of_line(c.pane, pos_line);
        self.cursor_row = Some(row);
        self.scroll_to = Some(self.diff.row_of_line(c.pane, c.pos.0));
        self.cur_block = self.diff.rows[row]
            .block()
            .filter(|&b| !self.diff.blocks[b].ignored);
        self.sel_anchor =
            (anchor_line != pos_line).then(|| self.diff.row_of_line(c.pane, anchor_line));
    }

    /// What *Copy text* in the context menu of row `r` of pane `p` copies: the text caret's
    /// selection when the menu is on its lines, else the selected rows when the menu is on
    /// them, else the line clicked.
    fn menu_copy_text(&self, r: usize, p: usize) -> Option<String> {
        let line = self.diff.rows.get(r).and_then(|row| row.line(p));
        let on_caret = self.caret().is_some_and(|c| {
            let (a, b) = c.range();
            c.pane == p && c.has_selection() && line.is_some_and(|l| a.0 <= l && l <= b.0)
        });
        if on_caret {
            return self.caret_text();
        }
        match self.selection() {
            Some((a, b)) if (a..=b).contains(&r) && p == self.active_pane => self.selected_text(p),
            _ => line.map(|l| self.panes[p].doc.lines[l].clone()),
        }
    }

    /// The selected text of the caret's pane, with the document's line ending between lines.
    pub fn caret_text(&self) -> Option<String> {
        let c = self.caret().filter(Caret::has_selection)?;
        let doc = &self.panes[c.pane].doc;
        let (a, b) = c.range();
        Some(edit::text_between(&doc.lines, a, b, doc.eol.as_str()))
    }

    /// Applies `f` to the lines of the caret's pane, given the selection's ends, and puts the
    /// caret where it returns. Each edit is one undo step, except that typing within a line
    /// (`typing`) joins the step of the keystroke before it.
    fn caret_edit(
        &mut self,
        typing: bool,
        f: impl FnOnce(&mut Vec<String>, edit::Pos, edit::Pos) -> edit::Pos,
    ) {
        let Some(c) = self.caret() else { return };
        if c.pane >= self.n() || self.matching() || !self.writable(c.pane) {
            return;
        }
        if let Some(state) = self.caret.as_mut().filter(|s| s.batch.is_some()) {
            // One of several carets: the caller makes the undo step once for all of them.
            let (a, b) = c.range();
            let pos = f(&mut self.panes[c.pane].doc.lines, a, b);
            state.at = Caret {
                pos,
                anchor: pos,
                want: None,
                ..c
            };
            if let Some(batch) = &mut state.batch {
                batch.changed = true;
                batch.typing &= typing;
            }
            return;
        }
        let joins = typing && self.typing_group && !self.undo.is_empty();
        if !joins {
            self.push_undo();
        }
        let (a, b) = c.range();
        let pos = f(&mut self.panes[c.pane].doc.lines, a, b);
        if typing {
            // The lines stay where they were, so bookmarks and synchronization points do too.
            self.invalidate_review();
            let pane = &mut self.panes[c.pane];
            pane.doc.modified = true;
            pane.hl_dirty = true;
            self.redo.clear();
            self.rediff_soon();
        } else {
            self.mark_changed(&[c.pane]);
        }
        self.place_caret(c.pane, pos, false);
        self.typing_group = typing;
    }

    /// Types `text` at the caret, over the selection.
    pub fn caret_insert(&mut self, text: &str) {
        let Some(c) = self.caret() else { return };
        if text.is_empty() && !c.has_selection() {
            return;
        }
        let typing = !c.has_selection() && !text.contains(['\n', '\r']);
        self.caret_edit(typing, |lines, a, b| {
            let at = edit::remove(lines, a, b);
            edit::insert(lines, at, text)
        });
    }

    /// Pastes `text` at the caret, over the selection, as an undo step of its own.
    pub fn caret_paste(&mut self, text: &str) {
        let Some(c) = self.caret() else { return };
        if text.is_empty() && !c.has_selection() {
            return;
        }
        self.caret_edit(false, |lines, a, b| {
            let at = edit::remove(lines, a, b);
            edit::insert(lines, at, text)
        });
    }

    /// Enter: a new line, indented like the one the caret is on.
    fn caret_newline(&mut self) {
        let Some(c) = self.caret() else { return };
        let line = self.panes[c.pane]
            .doc
            .lines
            .get(c.range().0 .0)
            .map_or("", String::as_str);
        let indent: String = line
            .chars()
            .take_while(|ch| *ch == ' ' || *ch == '\t')
            .take(c.range().0 .1)
            .collect();
        self.caret_insert(&format!("\n{indent}"));
    }

    /// Backspace (`forward` false) or Delete: removes the selection, or the character before
    /// or after the caret, joining lines at their ends.
    /// Backspace (`forward` false) or Delete at the caret: the selection, or else one character,
    /// or with `word` the word up to the caret (or after it), as one undo step.
    fn caret_delete(&mut self, forward: bool, word: bool) {
        let carets = self.carets();
        let Some(c) = carets.first() else { return };
        let lines = &self.panes[c.pane].doc.lines;
        let ranges: Vec<_> = carets
            .iter()
            .map(|c| {
                if c.has_selection() {
                    c.range()
                } else if forward && word {
                    (c.pos, edit::word_right(lines, c.pos))
                } else if forward {
                    (c.pos, edit::after(lines, c.pos))
                } else if word {
                    (edit::word_left(lines, c.pos), c.pos)
                } else {
                    (edit::before(lines, c.pos), c.pos)
                }
            })
            .collect();
        let typing = !word
            && carets.iter().all(|c| !c.has_selection())
            && ranges.iter().all(|(a, b)| a.0 == b.0);
        self.delete_at_carets(ranges, typing);
    }

    /// Deletes ranges computed against the original text, merging overlaps before editing.
    /// Each caret lands at the start of its range, moved through every deletion. In particular,
    /// overlapping word deletes and whole-line cuts never consume text that moved into place.
    fn delete_at_carets(&mut self, ranges: Vec<(edit::Pos, edit::Pos)>, typing: bool) {
        let carets = self.carets();
        let Some(c) = carets.first() else { return };
        let pane = c.pane;
        if self.matching() || !self.writable(pane) {
            return;
        }
        let mut merged: Vec<(edit::Pos, edit::Pos)> = Vec::new();
        let mut ordered: Vec<_> = ranges.iter().copied().filter(|(a, b)| a < b).collect();
        ordered.sort_unstable();
        for (a, b) in ordered {
            match merged.last_mut() {
                Some((_, end)) if a <= *end => *end = (*end).max(b),
                _ => merged.push((a, b)),
            }
        }
        if merged.is_empty() {
            return;
        }
        let joins = typing && self.typing_group && !self.undo.is_empty();
        if !joins {
            self.push_undo();
        }
        let mut positions: Vec<_> = ranges.iter().map(|&(a, _)| a).collect();
        for (a, b) in merged.into_iter().rev() {
            edit::remove(&mut self.panes[pane].doc.lines, a, b);
            for pos in &mut positions {
                *pos = if *pos < a {
                    *pos
                } else if *pos <= b {
                    a
                } else if pos.0 == b.0 {
                    (a.0, a.1 + pos.1 - b.1)
                } else {
                    (pos.0 - (b.0 - a.0), pos.1)
                };
            }
        }
        if typing {
            self.invalidate_review();
            let p = &mut self.panes[pane];
            p.doc.modified = true;
            p.hl_dirty = true;
            self.redo.clear();
            self.rediff_soon();
        } else {
            self.mark_changed(&[pane]);
        }
        self.set_carets(
            carets
                .iter()
                .zip(positions)
                .enumerate()
                .map(|(i, (c, pos))| {
                    (
                        Caret {
                            pos,
                            anchor: pos,
                            want: None,
                            ..*c
                        },
                        i == 0,
                    )
                })
                .collect(),
        );
        self.typing_group = typing;
    }

    /// Copy or Cut at the carets: their selections, or with none their whole lines. Read every
    /// piece before editing, and copy a whole line only once when several carets are on it.
    fn caret_copy(&mut self, ctx: &egui::Context, cut: bool) {
        let mut carets = self.carets();
        let Some(c) = carets.first() else { return };
        let doc = &self.panes[c.pane].doc;
        let eol = doc.eol.as_str();
        carets.sort_by_key(Caret::range);
        let mut pieces = Vec::new();
        let mut whole_lines = std::collections::BTreeSet::new();
        for c in &carets {
            if c.has_selection() {
                let (a, b) = c.range();
                pieces.push((edit::text_between(&doc.lines, a, b, eol), false));
            } else if whole_lines.insert(c.pos.0) {
                if let Some(line) = doc.lines.get(c.pos.0) {
                    pieces.push((format!("{line}{eol}"), true));
                }
            }
        }
        let text = if pieces.iter().all(|(_, line)| *line) {
            pieces.iter().map(|(t, _)| t.as_str()).collect::<String>()
        } else {
            pieces
                .iter()
                .map(|(t, line)| {
                    if *line {
                        t.strip_suffix(eol).unwrap_or(t)
                    } else {
                        t
                    }
                })
                .collect::<Vec<_>>()
                .join(eol)
        };
        if !pieces.is_empty() {
            ctx.copy_text(text);
        }
        if cut {
            // Keep the primary-first order for mapping the resulting carets and undo state.
            let ranges = self
                .carets()
                .iter()
                .map(|c| {
                    if c.has_selection() {
                        c.range()
                    } else {
                        let (mut first, mut last) = (c.pos.0, c.pos.0);
                        while first > 0 && whole_lines.contains(&(first - 1)) {
                            first -= 1;
                        }
                        while whole_lines.contains(&(last + 1)) {
                            last += 1;
                        }
                        if last + 1 < doc.lines.len() {
                            ((first, 0), (last + 1, 0))
                        } else {
                            let start = if first > 0 {
                                (first - 1, doc.lines[first - 1].len())
                            } else {
                                (0, 0)
                            };
                            (start, (last, doc.lines.get(last).map_or(0, String::len)))
                        }
                    }
                })
                .collect();
            self.delete_at_carets(ranges, false);
        }
    }

    /// Paste at the carets: with as many lines as carets, one line at each, else all of `text`
    /// at each, as one undo step.
    fn paste_at_carets(&mut self, text: &str) {
        // Into an empty document, a paste is the whole text, its final line break included,
        // just as without a caret, rather than text inserted before an empty last line.
        if let Some(c) = self
            .caret()
            .filter(|c| !self.multi_caret() && !c.has_selection())
        {
            if self.pane_is_blank(c.pane) {
                self.active_pane = c.pane;
                self.paste(text);
                let lines = &self.panes[c.pane].doc.lines;
                let end = lines.len().saturating_sub(1);
                let col = lines.get(end).map_or(0, String::len);
                self.place_caret(c.pane, (end, col), false);
                return;
            }
        }
        let (lines, ..) = text::split_lines(text);
        self.at_each_caret(|v, i, count| match lines.get(i) {
            Some(line) if count > 1 && lines.len() == count => v.caret_paste(line),
            _ => v.caret_paste(text),
        });
    }

    /// Moves the caret to `pos`, extending the selection with Shift.
    fn caret_to(&mut self, pos: edit::Pos, extend: bool) {
        if let Some(c) = self.caret() {
            self.place_caret(c.pane, pos, extend);
        }
    }

    /// Moves the caret `delta` lines up or down, keeping its column.
    /// The display columns lines wrap at, or 0 when they do not wrap.
    fn wrap_cols(&self) -> usize {
        self.layout.key.map_or(0, |k| k.0)
    }

    /// The wrapped display lines of `line` of `pane`, by the display column each starts at.
    fn wrap_starts_of(&self, pane: usize, line: usize) -> Vec<usize> {
        let cols = self.wrap_cols();
        match self.panes[pane].doc.lines.get(line) {
            Some(t) if cols > 0 => wrap_starts(t, self.tab_size, cols),
            _ => vec![0],
        }
    }

    /// The bytes of `line` of `pane` that its wrapped display line `seg` shows: from its start
    /// to its last place before the next display line (its end, for the last one).
    fn wrap_span(&self, pane: usize, line: usize, starts: &[usize], seg: usize) -> (usize, usize) {
        let text = self.panes[pane]
            .doc
            .lines
            .get(line)
            .map_or("", String::as_str);
        let tab = self.tab_size;
        let start = wrap_byte(text, tab, starts[seg]);
        let end = match starts.get(seg + 1) {
            Some(&next) => edit::char_before(text, wrap_byte(text, tab, next)).max(start),
            None => text.len(),
        };
        (start, end)
    }

    /// Which wrapped display line of its line the caret is on (0 without wrapping).
    fn caret_segment(&self, c: &Caret) -> usize {
        let Some(text) = self.panes[c.pane].doc.lines.get(c.pos.0) else {
            return 0;
        };
        let starts = self.wrap_starts_of(c.pane, c.pos.0);
        wrap_segment(&starts, wrap_col(text, self.tab_size, c.pos.1))
    }

    /// Home and End (⌘← and ⌘→ on macOS) on a wrapped line: the start or the end of the
    /// caret's display line, when the caret is not there yet and that is not the line's own.
    fn caret_row_edge(&self, c: &Caret, end: bool) -> Option<edit::Pos> {
        let starts = self.wrap_starts_of(c.pane, c.pos.0);
        let seg = self.caret_segment(c);
        let (a, b) = self.wrap_span(c.pane, c.pos.0, &starts, seg);
        let (to, own) = if end {
            (b, seg + 1 == starts.len())
        } else {
            (a, seg == 0)
        };
        (!own && c.pos.1 != to).then_some((c.pos.0, to))
    }

    /// Up and Down by `delta` display lines of wrapped text, keeping the column within them.
    fn caret_rows(&mut self, c: Caret, delta: isize, extend: bool) {
        let (pane, tab) = (c.pane, self.tab_size);
        let doc_lines = self.panes[pane].doc.lines.len();
        let text = |v: &Self, l: usize| v.panes[pane].doc.lines.get(l).cloned().unwrap_or_default();
        let (mut l, mut starts) = (c.pos.0, self.wrap_starts_of(pane, c.pos.0));
        let mut seg = self.caret_segment(&c);
        let want = c
            .want
            .unwrap_or_else(|| wrap_col(&text(self, l), tab, c.pos.1) - starts[seg]);
        let mut moved = 0;
        for _ in 0..delta.unsigned_abs() {
            if delta > 0 && seg + 1 < starts.len() {
                seg += 1;
            } else if delta > 0 && l + 1 < doc_lines {
                l += 1;
                starts = self.wrap_starts_of(pane, l);
                seg = 0;
            } else if delta < 0 && seg > 0 {
                seg -= 1;
            } else if delta < 0 && l > 0 {
                l -= 1;
                starts = self.wrap_starts_of(pane, l);
                seg = starts.len() - 1;
            } else {
                break;
            }
            moved += 1;
        }
        let pos = if moved == 0 {
            // Past the first or last display line: to its start or end.
            let len = text(self, l).len();
            (l, if delta > 0 { len } else { 0 })
        } else {
            let (a, b) = self.wrap_span(pane, l, &starts, seg);
            let at = wrap_byte(&text(self, l), tab, starts[seg] + want);
            (l, at.clamp(a, b))
        };
        self.place_caret(pane, pos, extend);
        if let Some(c) = &mut self.caret {
            c.at.want = Some(want);
        }
    }

    fn caret_lines(&mut self, delta: isize, extend: bool) {
        let Some(c) = self.caret() else { return };
        if self.wrap_cols() > 0 {
            return self.caret_rows(c, delta, extend);
        }
        let lines = &self.panes[c.pane].doc.lines;
        let tab = self.tab_size;
        let want = c.want.unwrap_or_else(|| {
            let line = lines.get(c.pos.0.min(lines.len().saturating_sub(1)));
            edit::col_at(line.map_or("", String::as_str), c.pos.1, tab)
        });
        let last = lines.len().saturating_sub(1);
        let target = c.pos.0.saturating_add_signed(delta).min(last);
        let pos = match lines.get(target) {
            Some(t) if target != c.pos.0 => (target, edit::byte_at(t, want, tab).0),
            // Past the first or last line: to its start or end.
            Some(t) if delta > 0 => (target, t.len()),
            Some(_) => (target, 0),
            None => (0, 0),
        };
        self.place_caret(c.pane, pos, extend);
        if let Some(c) = &mut self.caret {
            c.at.want = Some(want);
        }
    }

    /// The keys of the caret. Returns false when there is no caret to take them.
    fn caret_keys(&mut self, ui: &Ui) -> bool {
        let Some(c) = self.caret() else { return false };
        if c.pane >= self.n() || self.table_mode {
            self.drop_carets();
            return false;
        }
        let mut inputs = Vec::new();
        let mut preedit = None;
        ui.input_mut(|i| {
            for e in &i.events {
                match e {
                    egui::Event::Text(t) => inputs.push(CaretInput::Text(t.clone())),
                    egui::Event::Ime(egui::ImeEvent::Commit(t)) => {
                        preedit = Some(String::new());
                        inputs.push(CaretInput::Text(t.clone()));
                    }
                    egui::Event::Ime(egui::ImeEvent::Preedit { text, .. }) => {
                        preedit = Some(text.clone());
                    }
                    egui::Event::Paste(t) => inputs.push(CaretInput::Paste(t.clone())),
                    egui::Event::Copy => inputs.push(CaretInput::Copy),
                    egui::Event::Cut => inputs.push(CaretInput::Cut),
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } if Self::caret_key(*key, *modifiers) => {
                        inputs.push(CaretInput::Key(*key, *modifiers));
                    }
                    _ => {}
                }
            }
            // Taken here, so that the row keys and the shortcuts leave them alone.
            for input in &inputs {
                if let CaretInput::Key(key, m) = input {
                    i.consume_key(*m, *key);
                }
            }
        });
        // A match find selected is not changed by a stray key: Replace changes it, and a click
        // in the text edits there. Escape goes back to the rows at once.
        if !self.on_found_match() {
            // Moved off it: the caret's place is the text's again, wherever it goes later.
            self.found_match = None;
        } else {
            if inputs
                .iter()
                .any(|i| matches!(i, CaretInput::Key(Key::Escape, _)))
            {
                self.drop_carets();
                return true;
            }
            inputs.retain(|i| {
                !matches!(
                    i,
                    CaretInput::Text(_)
                        | CaretInput::Paste(_)
                        | CaretInput::Cut
                        | CaretInput::Key(Key::Enter | Key::Backspace | Key::Delete, _)
                )
            });
            preedit = None;
        }
        if let (Some(p), Some(c)) = (preedit, &mut self.caret) {
            c.preedit = p;
        }
        for input in inputs {
            match input {
                CaretInput::Text(t) => {
                    let t: String = t.chars().filter(|c| !c.is_control()).collect();
                    if !t.is_empty() {
                        self.at_each_caret(|v, _, _| v.caret_insert(&t));
                    }
                }
                CaretInput::Paste(t) => self.paste_at_carets(&t),
                CaretInput::Copy => self.caret_copy(ui.ctx(), false),
                CaretInput::Cut => self.caret_copy(ui.ctx(), true),
                CaretInput::Key(key, m) => self.caret_key_pressed(key, m),
            }
        }
        true
    }

    /// Whether the caret takes `key` with modifiers `m`. Alt combinations stay with the
    /// difference commands, except the word keys of macOS (Option with Left, Right, Backspace
    /// and Delete).
    fn caret_key(key: Key, m: Modifiers) -> bool {
        Self::caret_key_on(MAC, key, m)
    }

    /// [`Self::caret_key`] on macOS (`mac`) or on Windows and Linux, for tests of both.
    fn caret_key_on(mac: bool, key: Key, m: Modifiers) -> bool {
        // Ctrl+Alt+Up and Down (⌘⌥ on macOS) add a caret above or below.
        if m.alt && m.command && matches!(key, Key::ArrowUp | Key::ArrowDown) {
            return true;
        }
        if m.alt {
            // `command` rather than `mac_cmd`: shortcut bindings set only `command`.
            return mac
                && !m.command
                && !m.mac_cmd
                && !m.ctrl
                && matches!(
                    key,
                    Key::ArrowLeft | Key::ArrowRight | Key::Backspace | Key::Delete
                );
        }
        match key {
            Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown => true,
            Key::Home | Key::End | Key::PageUp | Key::PageDown => true,
            Key::Enter => !m.command && !m.shift,
            // Shift+Tab outdents the caret's lines
            Key::Tab => !m.command,
            // Ctrl+Backspace and Ctrl+Delete remove a word, but on macOS ⌘ stays with the menus
            Key::Backspace | Key::Delete => !m.command || !mac,
            Key::Escape => !m.command,
            Key::A => m.command && !m.shift,
            _ => false,
        }
    }

    fn caret_key_pressed(&mut self, key: Key, m: Modifiers) {
        self.caret_key_pressed_on(MAC, key, m);
    }

    /// [`Self::caret_key_pressed`] on macOS (`mac`) or on Windows and Linux, for tests of both.
    fn caret_key_pressed_on(&mut self, mac: bool, key: Key, m: Modifiers) {
        if m.alt && m.command && matches!(key, Key::ArrowUp | Key::ArrowDown) {
            return self.add_caret_line(key == Key::ArrowDown);
        }
        if self.multi_caret() {
            match key {
                // Escape first goes back to the primary caret, with its selection.
                Key::Escape => return self.single_caret(),
                Key::A if m.command => self.single_caret(),
                Key::Backspace | Key::Delete => {
                    return self.caret_delete(key == Key::Delete, word_key_on(mac, m));
                }
                Key::Tab if m.shift => return self.caret_indent(true),
                Key::Tab if self.carets().iter().any(|c| self.tab_indents(c)) => {
                    return self.caret_indent(false)
                }
                _ => {
                    use Key::*;
                    let moves = matches!(
                        key,
                        ArrowLeft
                            | ArrowRight
                            | ArrowUp
                            | ArrowDown
                            | Home
                            | End
                            | PageUp
                            | PageDown
                    );
                    return self.at_each_caret_with(!moves, |v, _, _| v.caret_key_one(mac, key, m));
                }
            }
        }
        self.caret_key_one(mac, key, m);
    }

    /// One caret's key, for [`Self::caret_key_pressed_on`].
    fn caret_key_one(&mut self, mac: bool, key: Key, m: Modifiers) {
        let Some(c) = self.caret() else { return };
        let lines = &self.panes[c.pane].doc.lines;
        let shift = m.shift;
        let end = lines
            .len()
            .checked_sub(1)
            .map_or((0, 0), |l| (l, lines[l].len()));
        let line_len = lines.get(c.pos.0).map_or(0, String::len);
        // Left and Right first end a selection at its side.
        let (start, stop) = c.range();
        let word = word_key_on(mac, m);
        match key {
            Key::ArrowLeft if word => self.caret_to(edit::word_left(lines, c.pos), shift),
            Key::ArrowRight if word => self.caret_to(edit::word_right(lines, c.pos), shift),
            Key::ArrowLeft if m.mac_cmd => {
                let to = self.caret_row_edge(&c, false).unwrap_or((c.pos.0, 0));
                self.caret_to(to, shift);
            }
            Key::ArrowRight if m.mac_cmd => {
                let to = self.caret_row_edge(&c, true).unwrap_or((c.pos.0, line_len));
                self.caret_to(to, shift);
            }
            Key::ArrowUp if m.mac_cmd => self.caret_to((0, 0), shift),
            Key::ArrowDown if m.mac_cmd => self.caret_to(end, shift),
            Key::ArrowLeft if c.has_selection() && !shift => self.caret_to(start, false),
            Key::ArrowRight if c.has_selection() && !shift => self.caret_to(stop, false),
            Key::ArrowLeft => {
                let to = edit::before(lines, c.pos);
                self.caret_to(to, shift);
            }
            Key::ArrowRight => {
                let to = edit::after(lines, c.pos);
                self.caret_to(to, shift);
            }
            Key::ArrowUp => self.caret_lines(-1, shift),
            Key::ArrowDown => self.caret_lines(1, shift),
            Key::PageUp => self.caret_lines(-(self.page_rows.max(1) as isize), shift),
            Key::PageDown => self.caret_lines(self.page_rows.max(1) as isize, shift),
            Key::Home if m.command => self.caret_to((0, 0), shift),
            Key::End if m.command => self.caret_to(end, shift),
            Key::Home => {
                // On a wrapped line, to the start of the display line first; then to the
                // first character that is not a space, then to the line start.
                let indent = lines
                    .get(c.pos.0)
                    .map_or(0, |t| t.len() - t.trim_start_matches([' ', '\t']).len());
                let to = if c.pos.1 == indent { 0 } else { indent };
                let to = self.caret_row_edge(&c, false).unwrap_or((c.pos.0, to));
                self.caret_to(to, shift);
            }
            Key::End => {
                // On a wrapped line, to the end of the display line first, then the line's.
                let to = self.caret_row_edge(&c, true).unwrap_or((c.pos.0, line_len));
                self.caret_to(to, shift);
            }
            Key::Enter => self.caret_newline(),
            Key::Tab if shift => self.caret_indent(true),
            Key::Tab if self.tab_indents(&c) => self.caret_indent(false),
            Key::Tab => self.caret_insert("\t"),
            Key::Backspace => self.caret_delete(false, word),
            Key::Delete => self.caret_delete(true, word),
            Key::A => {
                self.place_caret(c.pane, (0, 0), false);
                self.place_caret(c.pane, end, true);
            }
            Key::Escape if c.has_selection() => self.caret_to(c.pos, false),
            Key::Escape => self.drop_carets(),
            _ => {}
        }
    }

    fn col(&self) -> Option<ColSel> {
        self.col_sel.as_deref().copied()
    }

    /// The text of the column selection, one line per row with a line.
    pub fn col_text(&self) -> Option<String> {
        let s = self.col()?;
        let (r0, r1) = s.rows();
        let doc = &self.panes.get(s.pane)?.doc;
        let lines: Vec<&str> = doc.lines[self.line_range(s.pane, r0, r1)]
            .iter()
            .map(String::as_str)
            .collect();
        (!lines.is_empty())
            .then(|| edit::take(&lines, &s.cols(), self.tab_size).join(doc.eol.as_str()))
    }

    /// Replaces the column selection with `with` (one line goes into every row, several go
    /// row by row) as one undo step, and leaves a caret after the new text.
    pub fn col_replace(&mut self, with: &[String]) {
        let Some(s) = self.col() else { return };
        if !self.writable(s.pane) {
            return;
        }
        let (r0, r1) = s.rows();
        let range = self.line_range(s.pane, r0, r1);
        let cols = s.cols();
        if range.is_empty() || (cols.is_empty() && with.iter().all(String::is_empty)) {
            return;
        }
        let tab = self.tab_size;
        // Only the lines the text goes into are copied and compared, not the whole pane.
        let doc = &self.panes[s.pane].doc.lines;
        let reach = range
            .len()
            .max(if with.len() == 1 { 0 } else { with.len() });
        let end = (range.start + reach).min(doc.len());
        let mut part = doc[range.start..end].to_vec();
        edit::replace(&mut part, 0, range.len(), &cols, with, tab);
        if part == doc[range.start..end] {
            return;
        }
        self.push_undo();
        self.panes[s.pane].doc.lines.splice(range.start..end, part);
        self.mark_changed(&[s.pane]);
        // The caret goes after the text put in, on the rows the selection covered.
        let width = with.iter().map(|w| edit::col_at(w, w.len(), tab)).max();
        let col = cols.start
            + if with.len() == 1 {
                width.unwrap_or(0)
            } else {
                0
            };
        let last = range.start + range.len().max(with.len()) - 1;
        let len = self.panes[s.pane].doc.lines.len();
        let (a, b) = (
            self.diff.row_of_line(s.pane, range.start),
            self.diff
                .row_of_line(s.pane, last.min(len.saturating_sub(1))),
        );
        let b = a.max(b);
        self.col_sel = Some(Box::new(ColSel {
            pane: s.pane,
            anchor: (a, col),
            head: (b, col),
        }));
        self.cursor_row = Some(b.min(self.diff.rows.len().saturating_sub(1)));
    }

    /// Backspace (`forward` false) or Delete on the column selection: removes the selected
    /// columns, or one column on each side of a caret.
    fn col_delete(&mut self, forward: bool) {
        let Some(mut s) = self.col() else { return };
        let cols = s.cols();
        if cols.is_empty() {
            let c = cols.start;
            let (from, to) = if forward {
                (c, c + 1)
            } else {
                (c.saturating_sub(1), c)
            };
            if from == to {
                return;
            }
            s.anchor.1 = from;
            s.head.1 = to;
            self.col_sel = Some(Box::new(s));
        }
        self.col_replace(&[]);
    }

    /// The rows Cut and Delete act on: the selected rows, or the cursor row.
    fn edit_rows(&self) -> Option<(usize, usize)> {
        self.selection()
            .or_else(|| self.cursor_row.map(|r| (r, r)))
            .filter(|&(_, b)| b < self.diff.rows.len())
    }

    fn insert_below(&mut self, row: usize, pane: usize) {
        if !self.writable(pane) {
            return;
        }
        let at = match self.diff.rows.get(row).and_then(|r| r.line(pane)) {
            Some(l) => l + 1,
            None => self.insert_index(pane, row),
        };
        self.push_undo();
        self.panes[pane].doc.lines.insert(at, String::new());
        self.mark_changed(&[pane]);
        let r = self.diff.row_of_line(pane, at);
        self.cursor_row = Some(r);
        self.begin_edit(r, pane);
    }

    /// Whether pane `p` holds no text at all: a single empty line.
    pub fn pane_is_blank(&self, p: usize) -> bool {
        let doc = &self.panes[p].doc;
        doc.lines.len() <= 1 && doc.lines.iter().all(String::is_empty)
    }

    /// Makes blank pane `p` wait for the text it is to be compared with: it takes the keys, with
    /// a caret for typing, and says to paste the text there until it has some.
    pub fn await_paste(&mut self, p: usize) {
        if p >= self.n() {
            return;
        }
        self.active_pane = p;
        self.paste_hint = Some(p);
        self.place_caret(p, (0, 0), false);
    }

    /// Pastes `text` into the active pane: it replaces an empty document or the selected lines,
    /// and is otherwise inserted below the cursor row.
    pub fn paste(&mut self, text: &str) {
        let p = self.active_pane;
        if p >= self.n() || !self.writable(p) {
            return;
        }
        let (new_lines, _, _, final_newline) = text::split_lines(text);
        if new_lines.is_empty() {
            return;
        }
        let blank = self.pane_is_blank(p);
        let doc = &self.panes[p].doc;
        let range = if blank {
            0..doc.lines.len()
        } else if let Some((r0, r1)) = self.selection() {
            self.line_range(p, r0, r1)
        } else if let Some(r) = self.cursor_row {
            let at = self.insert_index(p, r + 1);
            at..at
        } else {
            doc.lines.len()..doc.lines.len()
        };
        let n = new_lines.len();
        let last = range.start + n - 1;
        self.push_undo();
        let doc = &mut self.panes[p].doc;
        if blank {
            doc.final_newline = final_newline;
        }
        doc.lines.splice(range, new_lines);
        self.mark_changed(&[p]);
        self.sel_anchor = None;
        let row = self.diff.row_of_line(p, last);
        self.cursor_row = Some(row);
        self.scroll_to = Some(row);
        self.cur_block = self.diff.rows.get(row).and_then(|r| r.block());
        self.status = trf("msg.pasted_lines", &[("n", n.to_string())]);
    }

    fn delete_line(&mut self, row: usize, pane: usize) {
        if self.diff.rows.get(row).and_then(|r| r.line(pane)).is_some() {
            self.delete_rows(pane, row, row);
        }
    }

    // ---------- files ----------

    pub fn save_pane(&mut self, p: usize) -> anyhow::Result<bool> {
        self.commit_pending_edit();
        if self.panes[p].doc.compare_only {
            anyhow::bail!("{}", self.read_only_message(p));
        }
        let doc = &mut self.panes[p].doc;
        if doc.read_only {
            anyhow::bail!("{}", tr("msg.readonly"));
        }
        let path = match doc.path.clone() {
            Some(path) => path,
            None => {
                let Some(path) = rfd::FileDialog::new()
                    .set_title(tr("dlg.save_as"))
                    .ask_save()
                else {
                    return Ok(false);
                };
                path
            }
        };
        // A file read-only on disk is refused before the pane takes its name.
        text::refuse_read_only(&path)?;
        doc.path = Some(path);
        let warning = doc.save()?;
        self.status = crate::core::fsutil::saved_status(doc.title(), warning);
        self.mark_saved(p);
        self.saved = true;
        self.rediff();
        Ok(true)
    }

    fn mark_saved(&mut self, p: usize) {
        let pane = &mut self.panes[p];
        pane.saves += 1;
        pane.disk_time = disk_time(&pane.doc);
        self.disk_changed.retain(|&c| c != p);
        // Typing after a save is a new undo step, so that undo can stop at the saved text.
        self.typing_group = false;
    }

    /// Reacts to files changed by another program: unmodified panes are reloaded, and panes with
    /// unsaved edits are listed in a warning bar.
    pub fn check_disk(&mut self) {
        let times: Vec<_> = self.panes.iter().map(|p| disk_time(&p.doc)).collect();
        if self
            .panes
            .iter()
            .zip(&times)
            .any(|(p, now)| p.disk_time.is_some() && now.is_none())
        {
            self.invalidate_review();
            self.merge_validation = None;
        }
        let changed = |(p, now): (&Pane, &Option<SystemTime>)| now.is_some() && *now != p.disk_time;
        if !self.panes.iter().zip(&times).any(changed) {
            return;
        }
        self.invalidate_review();
        self.merge_validation = None;
        // A line still being typed is an edit of its file, which is then not reloaded.
        self.commit_pending_edit();
        let mut reloaded = Vec::new();
        let mut failed = None;
        for (i, (p, now)) in self.panes.iter_mut().zip(times).enumerate() {
            if now.is_none() || now == p.disk_time {
                continue;
            }
            if p.doc.modified || p.doc.description.is_some() {
                p.disk_time = now;
                if p.doc.modified && !self.disk_changed.contains(&i) {
                    self.disk_changed.push(i);
                }
                continue;
            }
            // A file that cannot be read (say, still being written) is tried again next time.
            match p.reload() {
                Ok(()) => reloaded.push(p.doc.title()),
                Err(e) => failed = Some(e),
            }
        }
        if !reloaded.is_empty() {
            self.typing_group = false;
            self.rediff();
            self.status = trf("msg.reloaded", &[("file", reloaded.join(", "))]);
        }
        if let Some(e) = failed {
            self.status = e;
        }
    }

    /// Reloads the panes showing `files` from disk, discarding their unsaved edits (undoable), as
    /// *Reload from server* asked the user to agree to; the other panes as [`Self::check_disk`]
    /// does. Reloaded whether or not their files' modified times tell they changed.
    pub fn reload_from_disk(&mut self, files: &[std::path::PathBuf]) {
        self.check_disk();
        let shows = |p: &Pane| p.doc.path.as_ref().is_some_and(|path| files.contains(path));
        let others = self
            .disk_changed
            .iter()
            .copied()
            .filter(|&i| !shows(&self.panes[i]))
            .collect();
        self.disk_changed = (0..self.panes.len())
            .filter(|&i| shows(&self.panes[i]))
            .collect();
        if !self.disk_changed.is_empty() {
            self.reload_changed();
        }
        self.disk_changed = others;
    }

    /// Replaces the listed panes with the file contents on disk, discarding their edits (undoable).
    fn reload_changed(&mut self) {
        let panes = std::mem::take(&mut self.disk_changed);
        self.hold_view();
        self.push_undo();
        for p in panes {
            let pane = &mut self.panes[p];
            let Some(path) = pane.doc.path.clone() else {
                continue;
            };
            match text::load_doc(&path, Some(pane.doc.encoding)) {
                Ok(mut d) => {
                    d.read_only = pane.doc.read_only;
                    d.compare_only = pane.doc.compare_only;
                    let before = std::mem::replace(&mut pane.doc, d).lines;
                    pane.hl_dirty = true;
                    pane.saves += 1;
                    pane.disk_time = disk_time(&pane.doc);
                    pane.reset_baseline();
                    // Bookmarks, synchronization points and the view stay with their lines.
                    self.remap_bookmarks(p, &before);
                    self.remap_sync_points(p, &before);
                    self.remap_view(p, &before);
                }
                Err(e) => self.status = e.to_string(),
            }
        }
        self.rediff();
    }

    pub fn save_pane_as(&mut self, p: usize) -> anyhow::Result<bool> {
        self.commit_pending_edit();
        let mut dlg = rfd::FileDialog::new().set_title(tr("dlg.save_as"));
        if let Some(path) = &self.panes[p].doc.path {
            if let Some(dir) = path.parent() {
                dlg = dlg.set_directory(dir);
            }
            if let Some(name) = path.file_name() {
                dlg = dlg.set_file_name(name.to_string_lossy());
            }
        }
        let Some(path) = dlg.ask_save() else {
            return Ok(false);
        };
        self.save_pane_to(p, &path)?;
        Ok(true)
    }

    /// Writes pane `p` to `path`, which it is then the file of, for *Save As*.
    fn save_pane_to(&mut self, p: usize, path: &std::path::Path) -> anyhow::Result<()> {
        let doc = &self.panes[p].doc;
        let canonical = |p: &std::path::Path| std::fs::canonicalize(p).ok();
        if doc.compare_only
            && canonical(path).is_some()
            && doc.path.as_deref().and_then(canonical) == canonical(path)
        {
            anyhow::bail!("{}", self.read_only_message(p));
        }
        // Text read from a document, written over a file of a kind that is itself read by
        // converting it, would replace that file's contents with something it cannot hold;
        // whether such files are read as text now does not change that.
        if doc.compare_only
            && (crate::core::unpacker::find(&self.opts, path).is_some()
                || crate::core::extract::Kind::of(path).is_some())
        {
            anyhow::bail!(
                "{}",
                trf(
                    "msg.extracted_over_document",
                    &[("file", path.display().to_string())]
                )
            );
        }
        text::refuse_read_only(path)?;
        self.panes[p].original = None;
        let doc = &mut self.panes[p].doc;
        let warning = doc.save_as(path)?;
        doc.read_only = false;
        doc.compare_only = false;
        doc.description = None;
        self.status = crate::core::fsutil::saved_status(doc.title(), warning);
        self.mark_saved(p);
        self.rediff();
        Ok(())
    }

    pub fn save_modified(&mut self) -> anyhow::Result<()> {
        self.commit_pending_edit();
        let mut saved = Vec::new();
        for p in 0..self.n() {
            if self.panes[p].doc.modified && self.save_pane(p)? {
                saved.push(self.status.clone());
            }
        }
        if !saved.is_empty() {
            self.status = saved.join(" · ");
        }
        Ok(())
    }

    pub fn reload_encoding(&mut self, p: usize, enc: TextEncoding) {
        let Some(path) = self.panes[p].doc.path.clone() else {
            return;
        };
        match text::load_doc(&path, Some(enc)) {
            Ok(mut d) => {
                let old = &self.panes[p].doc;
                d.read_only = old.read_only;
                d.compare_only = old.compare_only;
                d.description = old.description.clone();
                let format = format_of(old);
                self.hold_view();
                if !d.read_only {
                    // Reading the file again discards its edits, which undo brings back.
                    self.push_undo();
                    self.undo.last_mut().unwrap().formats[p] = Some(format);
                }
                let before = std::mem::replace(&mut self.panes[p].doc, d).lines;
                let pane = &mut self.panes[p];
                pane.hl_dirty = true;
                pane.saves += 1;
                pane.disk_time = disk_time(&pane.doc);
                pane.reset_baseline();
                self.remap_bookmarks(p, &before);
                self.remap_sync_points(p, &before);
                self.remap_view(p, &before);
                self.invalidate_review();
                self.rediff();
            }
            Err(e) => self.status = e.to_string(),
        }
    }

    /// Reloads unmodified files and the compare rules file from disk and recomputes the
    /// differences.
    pub fn refresh(&mut self) {
        let before = self.review_decision.as_ref().map(|_| {
            (
                self.opts.clone(),
                self.panes
                    .iter()
                    .map(|p| crate::core::merge_validation::doc_fingerprint(&p.doc))
                    .collect::<Vec<_>>(),
            )
        });
        self.commit_pending_edit();
        self.reload_rules();
        if let Some(o) = self.options_for(&self.opts) {
            self.opts = o;
        }
        for p in &mut self.panes {
            if p.doc.modified || p.doc.description.is_some() {
                continue;
            }
            let _ = p.reload();
        }
        self.typing_group = false;
        if before.is_some_and(|(options, digests)| {
            options != self.opts
                || digests
                    != self
                        .panes
                        .iter()
                        .map(|p| crate::core::merge_validation::doc_fingerprint(&p.doc))
                        .collect::<Vec<_>>()
        }) {
            self.invalidate_review();
        }
        self.rediff();
    }

    pub fn make_patch(&self, style: PatchStyle, context: usize) -> Result<Option<String>, String> {
        if self.n() != 2 {
            return Ok(None);
        }
        let a = &self.panes[0].doc;
        let b = &self.panes[1].doc;
        let date = |d: &TextDoc| {
            d.path
                .as_ref()
                .and_then(|p| std::fs::metadata(p).ok())
                .and_then(|m| m.modified().ok())
                .map(|t| crate::core::report::fmt_time(Some(t)))
                .unwrap_or_default()
        };
        let input = patch::PatchInput {
            name_a: &a.title(),
            name_b: &b.title(),
            date_a: &date(a),
            date_b: &date(b),
            a: &a.lines,
            b: &b.lines,
            final_newline_a: a.final_newline,
            final_newline_b: b.final_newline,
        };
        patch::make_doc_patch(&input, &[a, b], &self.opts, style, context).map(Some)
    }

    /// The title of every side.
    pub fn titles(&self) -> Vec<String> {
        self.panes.iter().map(|p| p.doc.title()).collect()
    }

    /// Makes the HTML report of the compare as it is now, on any thread; `default_rules` is the
    /// compare rules file of the options, used when the compare has none of its own. A rules
    /// file that could not be read is not named: the compare runs without it.
    pub fn html_report_job(
        &self,
        default_rules: &str,
        detail: crate::core::report::ReportDetail,
    ) -> crate::core::report::ReportJob {
        self.report_job(
            crate::core::report::ReportFormat::Html,
            default_rules,
            detail,
        )
    }

    /// Makes the report of this compare as `format` (HTML, XML or a slideshow); it can run on
    /// another thread.
    pub fn report_job(
        &self,
        format: crate::core::report::ReportFormat,
        default_rules: &str,
        detail: crate::core::report::ReportDetail,
    ) -> crate::core::report::ReportJob {
        let titles = self.titles();
        let lines: Vec<Vec<String>> = self.panes.iter().map(|p| p.doc.lines.clone()).collect();
        let rules = self.report_rules(default_rules);
        let (diff, opts, notes) = (self.diff.clone(), self.opts.clone(), self.bookmarks.clone());
        let table = self.keyed().map(|d| {
            let summary = self.table_report_lines(d);
            (
                self.table_match.clone(),
                d.counts,
                d.warnings.clone(),
                summary,
            )
        });
        let base = self.n() == 3 && self.middle_is_base;
        Box::new(move || {
            crate::core::report::with_middle_as_base(base, || {
                let refs: Vec<&[String]> = lines.iter().map(Vec::as_slice).collect();
                let report = crate::core::report::text_report(
                    format, &titles, &refs, &diff, &opts, &notes, &rules, detail,
                );
                match &table {
                    Some((m, counts, warnings, summary)) => {
                        table_match::annotate_report(report, format, m, (counts, warnings), summary)
                    }
                    None => report,
                }
            })
        })
    }

    /// The compare rules file a report names: the tab's own, or `default_rules`, when found.
    fn report_rules(&self, default_rules: &str) -> String {
        let found = match &self.rules {
            Some(_) => self.rule_set.is_some(),
            None => rules::find(default_rules).is_some(),
        };
        match &self.rules {
            Some(r) if found => r.clone(),
            None if found => default_rules.to_string(),
            _ => String::new(),
        }
    }

    /// Makes the PDF report of this compare, with the same content as its HTML report; it loads
    /// the fonts for `lang` and lays out every page, so it runs on another thread.
    pub fn pdf_job(
        &self,
        default_rules: &str,
        pdf: crate::core::pdf_report::PdfOptions,
        lang: String,
    ) -> crate::core::pdf_report::PdfJob {
        let titles = self.titles();
        let lines: Vec<Vec<String>> = self.panes.iter().map(|p| p.doc.lines.clone()).collect();
        let rules = self.report_rules(default_rules);
        let (diff, opts, notes) = (self.diff.clone(), self.opts.clone(), self.bookmarks.clone());
        let sections: Vec<crate::core::pdf_report::Section> = self
            .keyed()
            .map(|d| {
                let mut summary = self.table_report_lines(d).into_iter();
                crate::core::pdf_report::Section {
                    title: summary.next().unwrap_or_default(),
                    lines: summary.collect(),
                    mono: false,
                }
            })
            .into_iter()
            .collect();
        let base = self.n() == 3 && self.middle_is_base;
        Box::new(move || {
            crate::core::report::with_middle_as_base(base, || {
                let refs: Vec<&[String]> = lines.iter().map(Vec::as_slice).collect();
                let fonts = crate::ui::fonts::document_fonts(&lang);
                crate::core::pdf_report::text_pdf(
                    &titles, &refs, &diff, &opts, &notes, &rules, &sections, &fonts, &pdf,
                )
            })
        })
    }

    /// What matching by key used and found, in words: a heading, the settings, the counts and
    /// the warnings.
    fn table_report_lines(&self, d: &TableDiff) -> Vec<String> {
        let m = &self.table_match;
        let names: Vec<String> = self
            .table
            .docs
            .first()
            .and_then(|t| t.as_ref().ok())
            .filter(|_| m.header)
            .and_then(|t| t.records.first())
            .map(|r| r.cells.iter().map(|c| c.trim().to_string()).collect())
            .unwrap_or_default();
        let keys: Vec<String> = m.keys.iter().map(|k| key_label(k, &names)).collect();
        let mut settings = vec![format!("{}: {}", tr("table.choose_keys"), keys.join(" + "))];
        if m.header {
            settings.push(tr("table.header_row").to_string());
        }
        settings.push(format!(
            "{}: {}",
            tr("table.columns_by"),
            tr(match m.columns {
                table_match::ColumnPolicy::Position => "table.columns_position",
                table_match::ColumnPolicy::Name => "table.columns_name",
            })
        ));
        settings.push(format!(
            "{}: {}",
            tr("table.order"),
            tr(match m.order {
                table_match::RowOrder::Left => "table.order_left",
                table_match::RowOrder::Right => "table.order_right",
                table_match::RowOrder::Key => "table.order_key",
            })
        ));
        if m.ignore_order {
            settings.push(tr("table.ignore_order").to_string());
        }
        let tolerance = tolerance_text(m);
        if !tolerance.is_empty() {
            settings.push(format!("{}: {tolerance}", tr("table.tolerance")));
        }
        let n = d.counts;
        let mut lines = vec![
            tr("table.report_title").to_string(),
            settings.join(" · "),
            trf(
                "table.summary",
                &[
                    ("added", n.added.to_string()),
                    ("removed", n.removed.to_string()),
                    ("modified", n.modified.to_string()),
                    ("moved", n.moved.to_string()),
                    ("ambiguous", n.ambiguous.to_string()),
                ],
            ),
        ];
        lines.extend(d.warnings.iter().map(warning_text));
        lines
    }

    /// The compare with its bookmarks, to save as one file.
    pub fn saved_compare(&self) -> SavedCompare {
        let n = self.n();
        let mut saved = SavedCompare::new(
            self.panes
                .iter()
                .zip(&self.bookmarks)
                .map(|(p, marks)| SavedPane {
                    title: p.doc.title(),
                    path: p.doc.path.as_ref().map(|p| p.display().to_string()),
                    text: p.doc.text(),
                    syntax: p
                        .doc
                        .path
                        .as_deref()
                        .map(syntax::key)
                        .or_else(|| p.doc.syntax.clone()),
                    bookmarks: marks.iter().map(|(&l, n)| (l + 1, n.clone())).collect(),
                })
                .collect(),
        );
        saved.sync_points = self
            .sync_points
            .iter()
            .map(|s| s[..n].iter().map(|l| l + 1).collect())
            .collect();
        saved
    }

    /// A read-only compare of a saved comparison, with its bookmarks.
    pub fn from_saved(saved: &SavedCompare, cfg: &Config) -> TextView {
        let docs = saved
            .panes
            .iter()
            .map(|p| {
                let mut d = TextDoc::from_text(None, &p.text);
                d.description = Some(p.title.clone());
                d.syntax = p.syntax.clone();
                d.read_only = true;
                d.compare_only = true;
                d
            })
            .collect();
        let mut v = TextView::new(docs, cfg);
        for (p, pane) in saved.panes.iter().enumerate() {
            let n = v.panes[p].doc.lines.len();
            v.bookmarks[p] = pane
                .bookmarks
                .iter()
                .filter(|(&l, _)| (1..=n).contains(&l))
                .map(|(&l, c)| (l - 1, c.clone()))
                .collect();
        }
        let n = v.n();
        let points: Vec<SyncPoint> = saved
            .sync_points
            .iter()
            .filter(|s| s.len() == n && s.iter().all(|&l| l >= 1))
            .map(|s| {
                let mut p = [0; 3];
                for (i, &l) in s.iter().enumerate() {
                    p[i] = l - 1;
                }
                p
            })
            .collect();
        if !points.is_empty() {
            // Ones that don't fit these texts are left out by the compare.
            v.sync_points = points;
            v.rediff();
        }
        v
    }

    /// Line statistics of every pair of sides: the pair's name, then its counts.
    /// Structured explanation of why this text compare reports identical or different,
    /// with localized effective-rule labels from the compare profile chip.
    pub fn comparison_diagnostics(
        &self,
    ) -> (crate::core::diagnostics::ComparisonDiagnostics, Vec<String>) {
        let docs: Vec<&crate::core::text::TextDoc> = self.panes.iter().map(|p| &p.doc).collect();
        let mut d = crate::core::diagnostics::for_text(&docs, &self.diff, &self.opts);
        d.extras
            .extend(crate::core::diagnostics::source_extras(&docs, &self.opts));
        match self.view_mode() {
            ViewMode::Table => match self.table.keyed.as_deref() {
                Some(Ok(diff)) => {
                    d.extras.extend(crate::core::diagnostics::table_extras(
                        diff,
                        &self.table_match,
                    ));
                }
                Some(Err(problem)) => {
                    d.extras.push(crate::core::diagnostics::DiagnosticRow {
                        label: "diagnostics.table_warning",
                        value: problem_text(problem),
                    });
                }
                None if self.table.job.is_some() => {
                    d.notes.push("diagnostics.note_table_busy");
                }
                None => {
                    d.notes.push("diagnostics.note_table_position");
                }
            },
            ViewMode::Tree => match self.tree.cache.as_ref() {
                Some((gen, _, Ok(result))) if *gen == self.layout_gen => {
                    d.extras
                        .extend(crate::core::diagnostics::tree_extras(&result.diff));
                }
                Some((_, _, Err(_))) => {
                    d.notes.push("diagnostics.note_tree_unavailable");
                }
                _ => {
                    d.notes.push("diagnostics.note_tree_busy");
                }
            },
            ViewMode::Formatted => {
                d.notes.push("diagnostics.note_formatted_view");
            }
            ViewMode::Semantic | ViewMode::Text => {}
        }
        let mut rules = crate::ui::compare_profile::parts(&self.opts);
        if let Some(name) = self
            .rules
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
        {
            rules.insert(
                0,
                crate::i18n::trf("compare.profile_rules", &[("name", name.to_string())]),
            );
        }
        (d, rules)
    }

    pub fn statistics(&self) -> Vec<(String, diff::Stats)> {
        let n = self.n();
        let name = |a: usize, b: usize| format!("{} ↔ {}", self.side(a), self.side(b));
        if n == 2 {
            return vec![(name(0, 1), self.diff.stats())];
        }
        let syntax = self.comment_syntax();
        [(0, 1), (1, 2), (0, 2)]
            .into_iter()
            .map(|(a, b)| {
                let refs = [
                    self.panes[a].doc.lines.as_slice(),
                    self.panes[b].doc.lines.as_slice(),
                ];
                (
                    name(a, b),
                    diff::compute_with(&refs, &self.opts, syntax).stats(),
                )
            })
            .collect()
    }

    /// What one level of indentation is in `pane`: a tab when the file indents more lines with
    /// tabs than with spaces, and otherwise the tab size in spaces.
    fn indent_unit(&self, pane: usize) -> String {
        let doc = &self.panes[pane].doc;
        let (tabs, spaces) = doc.lines.iter().take(5000).fold((0, 0), |(t, s), l| {
            (
                t + l.starts_with('\t') as usize,
                s + l.starts_with(' ') as usize,
            )
        });
        if tabs > spaces {
            "\t".to_string()
        } else {
            " ".repeat(self.tab_size.max(1))
        }
    }

    /// `line` indented by `unit`, or outdented by one level (a leading tab, or up to the tab
    /// size in spaces), and the bytes added or removed at its start. A blank line is not
    /// indented, so that indenting adds no trailing spaces.
    fn indent_line(line: &str, outdent: bool, unit: &str, tab: usize) -> (String, usize) {
        if outdent {
            let cut = if line.starts_with('\t') {
                1
            } else {
                (line.len() - line.trim_start_matches(' ').len()).min(tab.max(1))
            };
            (line[cut..].to_string(), cut)
        } else if line.trim().is_empty() {
            (line.to_string(), 0)
        } else {
            (format!("{unit}{line}"), unit.len())
        }
    }

    /// Whether Tab at the caret indents its lines rather than typing a tab: when the selection
    /// goes over more than one line, or is a whole line.
    fn tab_indents(&self, c: &Caret) -> bool {
        let (a, b) = c.range();
        let len = self.panes[c.pane].doc.lines.get(a.0).map_or(0, String::len);
        b.0 > a.0 || (a.1 == 0 && b.1 == len && len > 0 && a != b)
    }

    /// Tab (indent) or Shift+Tab (`outdent`) at the caret: the lines of the selection, or the
    /// caret's line, as one undo step; a selection ending at the start of a line leaves that
    /// line alone. Both ends of the selection move with the indentation of their lines, so
    /// outdenting right after indenting gives back the same text and selection.
    fn caret_indent(&mut self, outdent: bool) {
        let carets = self.carets();
        let Some(&c) = carets.first() else { return };
        if c.pane >= self.n() || self.matching() || !self.writable(c.pane) {
            return;
        }
        let (unit, tab) = (self.indent_unit(c.pane), self.tab_size);
        let doc = &self.panes[c.pane].doc;
        let top = doc.lines.len().saturating_sub(1);
        // The lines of every caret, each once.
        let mut wanted: Vec<usize> = carets
            .iter()
            .flat_map(|k| {
                let (a, b) = k.range();
                let last = if b.0 > a.0 && b.1 == 0 { b.0 - 1 } else { b.0 };
                a.0..=last.min(top)
            })
            .collect();
        wanted.sort_unstable();
        wanted.dedup();
        let changed: Vec<(usize, String, usize)> = wanted
            .into_iter()
            .filter_map(|l| {
                let (text, n) = Self::indent_line(doc.lines.get(l)?, outdent, &unit, tab);
                (n > 0).then_some((l, text, n))
            })
            .collect();
        if changed.is_empty() {
            return;
        }
        self.push_undo();
        for (l, text, _) in &changed {
            self.panes[c.pane].doc.lines[*l] = text.clone();
        }
        self.mark_changed(&[c.pane]);
        let moved = |(l, at): edit::Pos| match changed.iter().find(|(cl, ..)| *cl == l) {
            Some(&(_, _, n)) if outdent => (l, at.saturating_sub(n)),
            Some(&(_, _, n)) if at > 0 => (l, at + n),
            _ => (l, at),
        };
        let list = carets
            .iter()
            .enumerate()
            .map(|(i, k)| {
                let k = Caret {
                    pos: moved(k.pos),
                    anchor: moved(k.anchor),
                    want: None,
                    ..*k
                };
                (k, i == 0)
            })
            .collect();
        self.set_carets(list);
    }

    /// Indents (or outdents) the active pane's lines in the selected rows, or on the cursor
    /// row, by a tab when the file indents with tabs and by the tab size in spaces otherwise.
    /// With the text caret in the pane, its lines are the ones indented.
    pub fn indent(&mut self, outdent: bool) {
        if self.shows_inline() {
            return;
        }
        if self.caret().is_some_and(|c| c.pane == self.active_pane) {
            return self.caret_indent(outdent);
        }
        let p = self.active_pane;
        let Some((r0, r1)) = self.selection().or_else(|| self.cursor_row.map(|r| (r, r))) else {
            return;
        };
        let lines: Vec<usize> = self.diff.rows[r0..=r1]
            .iter()
            .filter_map(|r| r.line(p))
            .collect();
        let (Some(&first), Some(&last)) = (lines.first(), lines.last()) else {
            return;
        };
        if !self.writable(p) {
            return;
        }
        let (unit, tab) = (self.indent_unit(p), self.tab_size);
        let doc = &self.panes[p].doc;
        let changed: Vec<String> = lines
            .iter()
            .map(|&l| Self::indent_line(&doc.lines[l], outdent, &unit, tab).0)
            .collect();
        if lines.iter().zip(&changed).all(|(&l, c)| doc.lines[l] == *c) {
            return;
        }
        let forward = self.sel_anchor.is_none_or(|a| Some(a) <= self.cursor_row);
        self.push_undo();
        for (&l, c) in lines.iter().zip(changed) {
            self.panes[p].doc.lines[l] = c;
        }
        self.mark_changed(&[p]);
        let (a, b) = (
            self.diff.row_of_line(p, first),
            self.diff.row_of_line(p, last),
        );
        let (anchor, cursor) = if forward { (a, b) } else { (b, a) };
        self.sel_anchor = (r0 != r1).then_some(anchor);
        self.cursor_row = Some(cursor);
    }

    /// The lines the line commands act on, as their pane and runs of lines (first, last), in
    /// order and apart: with the text caret in the active pane, the lines of each caret's
    /// selection (one ending at the start of a line leaves that line out) or its line;
    /// otherwise the active pane's lines in the selected rows, or on the cursor row.
    fn command_lines(&self) -> Option<(usize, Vec<(usize, usize)>)> {
        let carets = self.carets();
        if let Some(c) = carets.first().filter(|c| c.pane == self.active_pane) {
            let mut runs: Vec<(usize, usize)> = carets
                .iter()
                .map(|k| {
                    let (a, b) = k.range();
                    (a.0, if b.0 > a.0 && b.1 == 0 { b.0 - 1 } else { b.0 })
                })
                .collect();
            runs.sort_unstable();
            let mut merged: Vec<(usize, usize)> = Vec::with_capacity(runs.len());
            for (f, l) in runs {
                match merged.last_mut() {
                    // Next to each other: moving them apart would swap their lines.
                    Some(last) if f <= last.1 + 1 => last.1 = last.1.max(l),
                    _ => merged.push((f, l)),
                }
            }
            return Some((c.pane, merged));
        }
        let p = self.active_pane;
        let (r0, r1) = self
            .selection()
            .or_else(|| self.cursor_row.map(|r| (r, r)))?;
        let mut lines = self
            .diff
            .rows
            .get(r0..=r1)?
            .iter()
            .filter_map(|r| r.line(p));
        let first = lines.next()?;
        Some((p, vec![(first, lines.next_back().unwrap_or(first))]))
    }

    /// Duplicate lines: puts a copy of the lines of [`Self::command_lines`] under them and selects
    /// the copy, as one undo step.
    pub fn duplicate_lines(&mut self) {
        self.line_command(None);
    }

    /// Move lines up (`up`) or down: moves the lines of [`Self::command_lines`] past the line
    /// next to them, with their selection, as one undo step.
    pub fn move_lines(&mut self, up: bool) {
        self.line_command(Some(up));
    }

    /// Duplicates the runs of [`Self::command_lines`] (`moving` `None`), or moves them up or
    /// down; a move none of them can make changes nothing.
    fn line_command(&mut self, moving: Option<bool>) {
        if self.shows_inline() || self.matching() {
            return;
        }
        let Some((p, runs)) = self.command_lines() else {
            return;
        };
        let len = self.panes[p].doc.lines.len();
        if runs.last().is_none_or(|&(_, l)| l >= len) || !self.writable(p) {
            return;
        }
        let mut lines = self.panes[p].doc.lines.clone();
        // How far down each run's selection goes.
        let shifts: Vec<isize> = match moving {
            None => {
                for &(f, l) in runs.iter().rev() {
                    edit::duplicate_lines(&mut lines, f, l);
                }
                let mut total = 0;
                runs.iter()
                    .map(|&(f, l)| {
                        total += (l - f + 1) as isize;
                        total
                    })
                    .collect()
            }
            Some(up) => {
                let blocked = if up {
                    runs[0].0 == 0
                } else {
                    runs[runs.len() - 1].1 + 1 >= len
                };
                if blocked {
                    return;
                }
                for &(f, l) in &runs {
                    edit::move_lines(&mut lines, f, l, up);
                }
                vec![if up { -1 } else { 1 }; runs.len()]
            }
        };
        let carets: Vec<Caret> = self.carets().into_iter().filter(|c| c.pane == p).collect();
        let forward = self.sel_anchor.is_none_or(|a| Some(a) <= self.cursor_row);
        self.push_undo();
        self.panes[p].doc.lines = lines;
        self.mark_changed(&[p]);
        let shift_of = |l: usize| {
            let i = runs
                .iter()
                .position(|&(_, last)| l <= last)
                .unwrap_or(runs.len() - 1);
            shifts[i]
        };
        if carets.is_empty() {
            let (first, last) = runs[0];
            let a = self
                .diff
                .row_of_line(p, first.saturating_add_signed(shifts[0]));
            let b = self
                .diff
                .row_of_line(p, last.saturating_add_signed(shifts[0]));
            let (anchor, cursor) = if forward { (a, b) } else { (b, a) };
            self.sel_anchor = (a != b).then_some(anchor);
            self.cursor_row = Some(cursor);
            self.scroll_to = Some(cursor);
            return;
        }
        // A selection that ended at the start of the line under its lines ends at the end of the
        // file once they are the last lines.
        let doc = &self.panes[p].doc.lines;
        let end = doc
            .len()
            .checked_sub(1)
            .map_or((0, 0), |l| (l, doc[l].len()));
        let list = carets
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let by = shift_of(c.range().0 .0);
                let to = |(l, at): edit::Pos| {
                    let l = l.saturating_add_signed(by);
                    if l > end.0 {
                        end
                    } else {
                        (l, at)
                    }
                };
                let k = Caret {
                    pos: to(c.pos),
                    anchor: to(c.anchor),
                    want: None,
                    ..*c
                };
                (k, i == 0)
            })
            .collect();
        self.set_carets(list);
    }

    // ---------- find ----------

    /// Opens the find bar with all of its query selected. Text selected within a line of the
    /// files becomes the query, unless the keys are already in the find bar.
    pub fn open_find(&mut self) {
        // A match of the query, such as the one Find next selected, leaves the query as it is:
        // its pattern or its case would be lost.
        if !(self.find.open && self.find.focused) && !self.selection_is_a_match() {
            if let Some(text) = self.selection_in_line().map(str::to_string) {
                self.find.query = if self.find.regex {
                    regex::escape(&text)
                } else {
                    text.clone()
                };
                self.find.taken = Some(text);
                self.status.clear();
            }
        }
        self.find.open = true;
        self.find.focus = true;
    }

    pub fn open_replace(&mut self) {
        self.open_find();
        self.find.show_replace = true;
    }

    /// The compiled find query, or why it does not compile.
    fn matcher(&mut self) -> Option<Result<Regex, String>> {
        if self.find.query.is_empty() {
            return None;
        }
        let key = self.find.key();
        if self.find_re.as_deref().map(|(k, _)| k) != Some(&key) {
            let re = find_regex(&key.0, key.1, key.2, key.3).map_err(|e| e.to_string());
            self.find_re = Some(Box::new((key, re)));
        }
        self.find_re.as_deref().map(|(_, re)| re.clone())
    }

    /// The compiled find query, with a status message when it is not a valid pattern.
    fn valid_matcher(&mut self) -> Option<Regex> {
        match self.matcher()? {
            Ok(re) => Some(re),
            Err(e) => {
                self.status = trf("msg.bad_regex", &[("error", e)]);
                None
            }
        }
    }

    /// Whether the files are shown as text side by side, where text can be selected.
    fn side_by_side_text(&self) -> bool {
        self.view_mode() == ViewMode::Text && !self.shows_inline()
    }

    /// Whether the view shown has lines for *Go to line* to go to.
    pub fn shows_lines(&self) -> bool {
        !self.lines_hidden
    }

    /// The text selected with the caret, when it is within one line.
    fn selection_in_line(&self) -> Option<&str> {
        if !self.side_by_side_text() {
            return None;
        }
        let c = self.caret().filter(Caret::has_selection)?;
        let (a, b) = c.range();
        let line = self.panes.get(c.pane)?.doc.lines.get(a.0)?;
        line.get(a.1..b.1).filter(|_| a.0 == b.0)
    }

    /// Whether the text selected within a line is just what the find query matches there.
    fn selection_is_a_match(&mut self) -> bool {
        let Some(c) = self.caret().filter(Caret::has_selection) else {
            return false;
        };
        let (a, b) = c.range();
        if a.0 != b.0 {
            return false;
        }
        let Some(Ok(re)) = self.matcher() else {
            return false;
        };
        self.panes
            .get(c.pane)
            .and_then(|p| p.doc.lines.get(a.0))
            .is_some_and(|line| re.find_iter(line).any(|m| m.range() == (a.1..b.1)))
    }

    /// The text to point out wherever it is: the selection, unless it is only spaces or goes
    /// over several lines, or without one the word at the caret.
    fn same_text(&self) -> Option<SameText> {
        if !self.side_by_side_text() {
            return None;
        }
        let c = self.caret()?;
        let (a, b) = c.range();
        let line = self.panes.get(c.pane)?.doc.lines.get(a.0)?;
        let line = clip_line(line);
        if !c.has_selection() {
            // Not a word of one character or a number, which would light up all over the
            // files at every click: selected, they are pointed out too.
            let word = edit::identifier_at(line, a.1)
                .filter(|w| !edit::is_minor_word(&line[w.clone()]))?;
            return Some(SameText {
                text: line[word].to_string(),
                whole_word: true,
            });
        }
        let text = self.selection_in_line().filter(|t| !t.trim().is_empty())?;
        Some(SameText {
            text: text.to_string(),
            whole_word: edit::identifier_at(line, a.1) == Some(a.1..b.1),
        })
    }

    /// The text caret find goes on from: the one of the active pane, while the cursor row is
    /// still on its lines.
    fn find_origin(&self) -> Option<Caret> {
        if !self.side_by_side_text() {
            return None;
        }
        let row = self.diff.rows.get(self.cursor_row?)?;
        self.caret().filter(|c| {
            let (a, b) = c.range();
            c.pane == self.active_pane && row.line(c.pane).is_some_and(|l| a.0 <= l && l <= b.0)
        })
    }

    /// Goes to the next or the previous match in the active pane, wrapping around. Side by
    /// side, the text caret selects each match in turn; in the other views, the cursor row
    /// goes from one line with a match to the next.
    pub fn find_next(&mut self, forward: bool) {
        let Some(re) = self.valid_matcher() else {
            return;
        };
        let pane = self.active_pane;
        let total = self.diff.rows.len();
        if total == 0 {
            return;
        }
        // Where to go on from in the first line searched: after the selection, or before it.
        let from = self.find_origin().map(|c| {
            let (a, b) = c.range();
            if forward {
                b
            } else {
                a
            }
        });
        let start = match from {
            Some((l, _)) => self.diff.row_of_line(pane, l),
            None => self
                .cursor_row
                .unwrap_or(if forward { total - 1 } else { 0 }),
        };
        let everywhere = matches_empty_everywhere(&re);
        // The first line is searched from the caret, and again as a whole after all others.
        for k in usize::from(from.is_none())..=total {
            let r = if forward {
                (start + k) % total
            } else {
                (start + total * 2 - k) % total
            };
            let Some(l) = self.diff.rows[r].line(pane) else {
                continue;
            };
            let found = {
                let mut matches = line_matches(&re, &self.panes[pane].doc.lines[l], everywhere);
                match (forward, from.filter(|_| k == 0)) {
                    // An empty match at the caret is the one it is on.
                    (true, Some((_, at))) => {
                        matches.find(|m| m.start > at || (m.start == at && !m.is_empty()))
                    }
                    (false, Some((_, at))) => {
                        matches.take_while(|m| m.end <= at && m.start < at).last()
                    }
                    (true, None) => matches.next(),
                    (false, None) => matches.last(),
                }
            };
            if let Some(m) = found {
                if self.side_by_side_text() {
                    let (a, b) = self.match_span(pane, l, &m);
                    self.place_caret(pane, a, false);
                    self.place_caret(pane, b, true);
                    self.found_match = self.caret();
                } else {
                    self.cursor_row = Some(r);
                    self.scroll_to = Some(r);
                    self.cur_block = self.diff.rows[r].block();
                }
                self.status.clear();
                return;
            }
        }
        self.status = trf("msg.not_found", &[("text", self.find.query.clone())]);
    }

    /// The ends of a selection of the match `m` of line `l`.
    fn match_span(&self, pane: usize, l: usize, m: &Range<usize>) -> (edit::Pos, edit::Pos) {
        let lines = &self.panes[pane].doc.lines;
        (
            edit::clamp(lines, (l, m.start)),
            edit::clamp_end(lines, (l, m.end)),
        )
    }

    /// Replaces the selected match, or else the first one from the caret (without a caret,
    /// the first one on the current line of the active pane), then finds the next one.
    pub fn replace_next(&mut self) {
        let Some(re) = self.valid_matcher() else {
            return;
        };
        let pane = self.active_pane;
        let line = self
            .cursor_row
            .and_then(|r| self.diff.rows.get(r))
            .and_then(|r| r.line(pane));
        let origin = self.find_origin().map(|c| c.range());
        let line = origin.map(|(a, _)| a.0).or(line);
        let found = line.and_then(|l| {
            let text = &self.panes[pane].doc.lines[l];
            let at = origin.map_or(0, |(a, _)| a.1);
            let mut matches = line_matches(&re, text, matches_empty_everywhere(&re));
            let first = matches.next()?;
            let Some(origin) = origin else {
                return Some((l, first));
            };
            // The selected match, or else the first from the caret, or else the line's first,
            // so that a press always replaces one on the line when it has one.
            let mut from_caret = None;
            for m in std::iter::once(first.clone()).chain(matches) {
                if origin == self.match_span(pane, l, &m) {
                    return Some((l, m));
                }
                if m.start >= at && from_caret.is_none() {
                    from_caret = Some(m);
                }
            }
            Some((l, from_caret.unwrap_or(first)))
        });
        if let Some((l, m)) = found {
            if !self.writable(pane) {
                return;
            }
            let row = self.cursor_row;
            let text = &self.panes[pane].doc.lines[l];
            let mut with = String::new();
            match re.captures_at(text, m.start).filter(|_| self.find.regex) {
                Some(groups) => groups.expand(&self.find.replace, &mut with),
                None => with.push_str(&self.find.replace),
            }
            let new = [&text[..m.start], &with, &text[m.end..]].concat();
            self.push_undo();
            self.panes[pane].doc.lines[l] = new;
            self.mark_changed(&[pane]);
            if self.side_by_side_text() {
                // The search goes on after what was put in, never inside it.
                let end = edit::clamp_end(&self.panes[pane].doc.lines, (l, m.start + with.len()));
                self.place_caret(pane, end, false);
            } else {
                self.cursor_row = row.map(|_| self.diff.row_of_line(pane, l));
            }
        }
        self.find_next(true);
    }

    /// Replaces every match in the active pane, as one undoable edit.
    pub fn replace_everywhere(&mut self) {
        let Some(re) = self.valid_matcher() else {
            return;
        };
        let pane = self.active_pane;
        if !self.writable(pane) {
            return;
        }
        let (n, changed) = replaced_lines(
            &self.panes[pane].doc.lines,
            &re,
            &self.find.replace,
            self.find.regex,
        );
        if n == 0 {
            self.status = trf("msg.not_found", &[("text", self.find.query.clone())]);
            return;
        }
        self.push_undo();
        let lines = &mut self.panes[pane].doc.lines;
        for (l, text) in changed {
            lines[l] = text;
        }
        self.mark_changed(&[pane]);
        self.bulk_edit = Some(trf("msg.replaced", &[("n", n.to_string())]));
    }

    /// The side the caret is in and its line there (from 0), when the caret is on a line.
    pub fn caret_line(&self) -> Option<(usize, usize)> {
        let p = self.active_pane;
        let line = self.diff.rows.get(self.cursor_row?)?.line(p)?;
        Some((p, line))
    }

    /// Puts the caret on `line` (from 0) of side `pane`, and the view on it.
    pub fn set_caret_line(&mut self, pane: usize, line: usize) {
        if pane < self.panes.len() && line < self.panes[pane].doc.lines.len() {
            self.active_pane = pane;
            self.goto_line(line + 1);
        }
    }

    /// Vertical and horizontal scroll offsets as last drawn.
    pub fn scroll_offset(&self) -> (f32, f32) {
        (self.scroll, self.hscroll)
    }

    /// Restores scroll without jumping to the caret; clears any pending scroll animation.
    pub fn set_scroll_offset(&mut self, scroll: f32, hscroll: f32) {
        self.scroll = scroll.max(0.0);
        self.hscroll = hscroll;
        self.scroll_to = None;
        self.scroll_anim = None;
    }

    /// Expanded unchanged-fold starts (display rows), sorted.
    pub fn expanded_folds(&self) -> Vec<usize> {
        let mut folds: Vec<usize> = self.expanded.iter().copied().collect();
        folds.sort_unstable();
        folds
    }

    /// Restores which unchanged folds the user opened.
    pub fn restore_expanded_folds(&mut self, folds: &[usize]) {
        self.expanded = folds.iter().copied().collect();
    }

    /// Goes to `line` (from 1) of the active pane. A text caret moves to the start of it.
    pub fn goto_line(&mut self, line: usize) {
        let line = line.saturating_sub(1);
        if self.caret().is_some() && !self.table_mode {
            self.place_caret(self.active_pane, (line, 0), false);
            // Scrolled as a jump, not as a caret that moved: from the first column, with a
            // line far away a third of the way down.
            self.caret_reveal = false;
            self.hscroll = 0.0;
            return;
        }
        let r = self.diff.row_of_line(self.active_pane, line);
        self.cursor_row = Some(r);
        self.scroll_to = Some(r);
    }

    pub fn outcome(&self) -> Outcome {
        if self.formatted_busy() || self.analysis_busy() {
            Outcome::Busy
        } else if self.formatted_error().is_some() || self.tree_error().is_some() {
            Outcome::Error
        } else if self.diff_position().1 == 0 {
            Outcome::Identical
        } else {
            Outcome::Different
        }
    }

    /// Lines removed from the left and added on the right of a 2-way compare.
    pub fn change_counts(&self) -> Option<(usize, usize)> {
        (self.n() == 2).then(|| {
            if self.positional_merge_table() {
                return self
                    .table_difference_blocks()
                    .fold((0, 0), |(del, add), b| {
                        let r = &self.table.diff.blocks[b].ranges;
                        (del + r[0].len(), add + r[1].len())
                    });
            }
            self.significant().fold((0, 0), |(del, add), b| {
                let r = &self.diff.blocks[b].ranges;
                (del + r[0].len(), add + r[1].len())
            })
        })
    }

    pub fn status_line(&self) -> String {
        self.status_text(true)
    }

    /// The status line for the status bar: the toolbar shows where among the differences the
    /// cursor is and how many lines changed, and the merge bar how many conflicts are left.
    /// The words for whether a document can be edited and saved: locked in the app, a file the
    /// system will not let us write, or writable.
    fn access_key(doc: &TextDoc) -> &'static str {
        if doc.compare_only {
            "label.compare_only"
        } else if doc.read_only {
            "label.read_only"
        } else if doc
            .path
            .as_deref()
            .and_then(|p| std::fs::metadata(p).ok())
            .is_some_and(|m| m.permissions().readonly())
        {
            "label.read_only_disk"
        } else {
            "label.writable"
        }
    }

    pub fn status_detail(&self) -> String {
        self.status_text(false)
    }

    fn status_text(&self, counts: bool) -> String {
        if self.formatted_busy() || self.analysis_busy() {
            return tr("analysis.progress").to_string();
        }
        if let Some(error) = self.tree_error() {
            return format!("{}: {error}", tr("status.error"));
        }
        match self.formatted_failure() {
            Some((note, true)) => return note.to_string(),
            Some((error, false)) => return format!("{}: {error}", tr("status.error")),
            None => {}
        }
        let (pos, total) = self.diff_position();
        let mut s = if total == 0 {
            tr("msg.identical").to_string()
        } else if !counts {
            tr("view.different").to_string()
        } else {
            match pos {
                Some(p) => trf(
                    "msg.diff_of",
                    &[("n", (p + 1).to_string()), ("total", total.to_string())],
                ),
                None => trf("msg.diff_count", &[("total", total.to_string())]),
            }
        };
        if let Some((del, add)) = self.change_counts().filter(|&(d, a)| counts && d + a > 0) {
            s.push_str(&format!("  (+{add} −{del})"));
        }
        // The merge bar shows the conflicts left, but not in table mode.
        if (counts || self.table_mode) && self.n() == 3 {
            s.push_str(&format!(
                "  |  {}: {}",
                tr("label.conflicts"),
                self.conflicts_left()
            ));
        }
        if let Some(r) = self.cursor_row {
            if let Some(l) = self
                .diff
                .rows
                .get(r)
                .and_then(|row| row.line(self.active_pane))
            {
                s.push_str(&format!("  |  {} {}", tr("label.line"), l + 1));
            }
        }
        if self.tree_active || self.formatted_active {
            // The Tree and Formatted views show the files, but edits go to the text panes.
            s.push_str(&format!("  |  {}", tr("label.compare_only")));
        } else if let Some(pane) = self.panes.get(self.active_pane) {
            s.push_str(&format!(
                "  |  {}: {}",
                self.side(self.active_pane),
                tr(Self::access_key(&pane.doc))
            ));
            if pane.doc.modified {
                s.push_str(&format!(", {}", tr("label.modified")));
            }
        }
        if let Some((r0, r1)) = self.selection() {
            let n = r1 - r0 + 1;
            s.push_str(&format!(
                "  |  {}",
                trf("text.rows_selected", &[("n", n.to_string())])
            ));
        }
        if !self.status.is_empty() {
            s.push_str("  |  ");
            s.push_str(&self.status);
        }
        s
    }

    // ---------- rendering ----------

    fn poll_highlight(&mut self, cfg: &Config) {
        for p in &mut self.panes {
            if let Some(rx) = &p.hl_rx {
                match rx.try_recv() {
                    Ok(res) => {
                        p.hl = res;
                        p.hl_rx = None;
                    }
                    Err(TryRecvError::Empty) => {}
                    Err(TryRecvError::Disconnected) => {
                        p.hl = None;
                        p.hl_rx = None;
                    }
                }
            }
            if !cfg.syntax_highlight {
                p.hl = None;
                p.hl_note = None;
                p.hl_dirty = true;
                continue;
            }
            // The colors of the theme, its syntax colors among them, may change too.
            let style = syntax::style_key(cfg.dark_mode);
            let restyle = p.hl_dirty || p.hl_dark != cfg.dark_mode || p.hl_style != style;
            let limit_changed = p.hl_limit != cfg.highlight_limit_mb;
            if (restyle || limit_changed) && p.hl_rx.is_none() {
                p.hl_dirty = false;
                p.hl_dark = cfg.dark_mode;
                p.hl_style = style;
                p.hl_limit = cfg.highlight_limit_mb;
                let ext = p
                    .doc
                    .path
                    .as_deref()
                    .map(syntax::key)
                    .or_else(|| p.doc.syntax.clone())
                    .unwrap_or_default();
                // Check the highlighter's limit before cloning a potentially gigabyte document.
                let budget = syntax::Budget::of_mb(cfg.highlight_limit_mb);
                let over = syntax::over_budget(&p.doc.lines, budget);
                match over {
                    // The highlighting of a file within the old budget and the new one is
                    // the same: only the budget changing does not start it again.
                    None if restyle || p.hl_over_budget || p.hl.is_none() => {
                        p.hl_note = None;
                        p.hl_rx = Some(syntax::spawn(
                            p.doc.lines.clone(),
                            ext,
                            cfg.dark_mode,
                            budget,
                        ));
                    }
                    None => {}
                    Some(over) => {
                        p.hl = None;
                        if !p.hl_over_budget {
                            let first = p.doc.lines.first().cloned().unwrap_or_default();
                            p.hl_note =
                                Some(HlNote::Asked(syntax::spawn_has_syntax(ext, first), over));
                        }
                    }
                }
                p.hl_over_budget = over.is_some();
            }
            if let Some(HlNote::Asked(rx, over)) = &p.hl_note {
                match rx.try_recv() {
                    Ok(true) => p.hl_note = Some(HlNote::Due(*over)),
                    Ok(false) | Err(TryRecvError::Disconnected) => p.hl_note = None,
                    Err(TryRecvError::Empty) => {}
                }
            }
        }
        // Each pane's answer comes in a frame of its own: said together, one does not
        // replace another in the status bar.
        if self
            .panes
            .iter()
            .any(|p| matches!(p.hl_note, Some(HlNote::Asked(..))))
        {
            return;
        }
        let (mut over_lines, mut over_bytes) = (Vec::new(), Vec::new());
        for p in &mut self.panes {
            match p.hl_note.take() {
                Some(HlNote::Due(syntax::Over::Lines)) => over_lines.push(p.doc.title()),
                Some(HlNote::Due(syntax::Over::Bytes)) => over_bytes.push(p.doc.title()),
                _ => {}
            }
        }
        let budget = syntax::Budget::of_mb(cfg.highlight_limit_mb);
        let mb = cfg.highlight_limit_mb.max(1).to_string();
        let mut said = Vec::new();
        if !over_lines.is_empty() {
            said.push(trf(
                "view.syntax_over_line_budget",
                &[
                    ("file", over_lines.join(", ")),
                    ("lines", budget.lines.to_string()),
                    ("mb", mb.clone()),
                ],
            ));
        }
        if !over_bytes.is_empty() {
            said.push(trf(
                "view.syntax_over_budget",
                &[("file", over_bytes.join(", ")), ("mb", mb)],
            ));
        }
        if !said.is_empty() {
            self.status = said.join("  |  ");
        }
    }

    fn ensure_inline(&mut self, r: usize) {
        let near = INLINE_CACHE_ROWS / 4;
        if self.inline_frame.len() < near {
            self.inline_frame.insert(r);
        }
        if self.inline_cache.contains_key(&r) || self.opts.inline == InlineMode::Off {
            return;
        }
        // Bounded: past the limit, rows far from this one go and are worked out again when
        // they are shown again. Scrolling through a file of millions of changed lines would
        // otherwise keep the inline differences of every line seen. Rows already asked for in
        // this frame stay, as they are about to be drawn.
        if self.inline_cache.len() >= INLINE_CACHE_ROWS {
            let frame = &self.inline_frame;
            self.inline_cache
                .retain(|&k, _| k.abs_diff(r) < near || frame.contains(&k));
        }
        let row = self.diff.rows[r];
        let mut out: [Vec<Range<usize>>; 3] = Default::default();
        if let Some(b) = row.block() {
            if !self.diff.blocks[b].ignored {
                let line = |p: usize| row.line(p).map(|l| self.panes[p].doc.lines[l].as_str());
                if self.n() == 2 {
                    if let (Some(a), Some(bb)) = (line(0), line(1)) {
                        let (x, y) = diff::inline_diff(a, bb, &self.opts);
                        out[0] = x;
                        out[1] = y;
                    }
                } else {
                    if let (Some(a), Some(m)) = (line(0), line(1)) {
                        let (x, y) = diff::inline_diff(a, m, &self.opts);
                        out[0] = x;
                        out[1] = y;
                    }
                    if let (Some(c), Some(m)) = (line(2), line(1)) {
                        let (x, y) = diff::inline_diff(c, m, &self.opts);
                        out[2] = x;
                        out[1].extend(y);
                        out[1].sort_by_key(|r| r.start);
                    }
                }
            }
        }
        self.inline_cache.insert(r, out);
    }

    fn row_bg(&self, r: usize, p: usize, c: &Colors) -> Option<Color32> {
        let row = &self.diff.rows[r];
        let b = row.block()?;
        let blk = &self.diff.blocks[b];
        let sel = self.cur_block == Some(b);
        if blk.ignored {
            return Some(c.ignored_line);
        }
        let Some(l) = row.line(p) else {
            return Some(if sel {
                c.missing_line_current
            } else {
                c.missing_line
            });
        };
        if !sel && self.diff.moved[p].contains(&l) {
            return Some(c.moved_line);
        }
        if self.n() == 3 {
            // the side that equals the base is drawn lighter
            let unchanged = matches!(
                (blk.kind, p),
                (BlockKind::LeftOnly, 2) | (BlockKind::RightOnly, 0)
            );
            if unchanged && !sel {
                return None;
            }
        }
        if self.n() == 2 && blk.one_sided() {
            return Some(if sel {
                c.added_line_current
            } else {
                c.added_line
            });
        }
        let conflict = blk.kind == BlockKind::Conflict && self.is_open_conflict(b);
        Some(match (conflict, sel) {
            (true, false) => c.conflict_line,
            (true, true) => c.conflict_line_current,
            (_, false) => c.changed_line,
            (_, true) => c.changed_line_current,
        })
    }

    /// The sign of a changed line of pane `p`, which tells what changed without its color, as
    /// the Table view's: `+` added and `−` removed (in a two-way comparison), `~` changed, `↕`
    /// moved and `!` in an unresolved conflict, which outweighs a move.
    fn row_sign(&self, r: usize, p: usize) -> Option<&'static str> {
        let row = &self.diff.rows[r];
        let b = row.block()?;
        let blk = &self.diff.blocks[b];
        let l = row.line(p)?;
        if blk.ignored {
            return None;
        }
        // A conflict still to resolve outweighs the move.
        if self.is_open_conflict(b) {
            return Some("!");
        }
        if self.diff.moved[p].contains(&l) {
            return Some("↕");
        }
        if self.n() == 3
            && matches!(
                (blk.kind, p),
                (BlockKind::LeftOnly, 2) | (BlockKind::RightOnly, 0)
            )
        {
            return None;
        }
        if self.n() == 2 && blk.one_sided() {
            return Some(if p == 0 { "−" } else { "+" });
        }
        Some("~")
    }

    fn row_bar(&self, r: usize, p: usize, c: &Colors) -> Option<Color32> {
        let row = &self.diff.rows[r];
        let b = row.block()?;
        let blk = &self.diff.blocks[b];
        if blk.ignored || row.line(p).is_none() {
            return None;
        }
        Some(if self.is_open_conflict(b) {
            c.conflict_marker
        } else if self.n() == 2 && blk.ranges[..2].iter().any(Range::is_empty) {
            c.added_marker
        } else {
            c.change_marker
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn line_job(
        text: &str,
        spans: Option<&LineSpans>,
        inline: &[Range<usize>],
        hits: &[Range<usize>],
        same: (&[Range<usize>], Color32),
        inline_bg: Color32,
        hit_bg: Color32,
        color: Color32,
        font: &FontId,
        tab: usize,
        show_ws: bool,
    ) -> LayoutJob {
        let text = clip_line(text);
        let mut cuts: Vec<usize> = vec![0, text.len()];
        if let Some(sp) = spans {
            for (r, _) in sp {
                cuts.push(r.start.min(text.len()));
                cuts.push(r.end.min(text.len()));
            }
        }
        for r in inline.iter().chain(hits).chain(same.0) {
            cuts.push(r.start.min(text.len()));
            cuts.push(r.end.min(text.len()));
        }
        cuts.sort_unstable();
        cuts.dedup();
        // Found once for each range: a long line can have thousands, one at every cut.
        let syntax = covering(
            &cuts,
            spans.into_iter().flat_map(|sp| sp.iter().map(|s| &s.0)),
        );
        let [hit, same_here, changed] = [hits, same.0, inline].map(|r| covering(&cuts, r.iter()));
        let mut job = LayoutJob::default();
        let mut col = 0usize;
        for (i, w) in cuts.windows(2).enumerate() {
            let (a, b) = (w[0], w[1]);
            if a >= b || !text.is_char_boundary(a) || !text.is_char_boundary(b) {
                continue;
            }
            let fg = spans.zip(syntax[i]).map_or(color, |(sp, s)| sp[s].1);
            let bg = if hit[i].is_some() {
                hit_bg
            } else if same_here[i].is_some() {
                same.1
            } else if changed[i].is_some() {
                inline_bg
            } else {
                Color32::TRANSPARENT
            };
            let mut seg = String::with_capacity(b - a);
            for ch in text[a..b].chars() {
                match ch {
                    '\t' => {
                        let n = tab.max(1) - col % tab.max(1);
                        if show_ws {
                            seg.push('→');
                            seg.extend(std::iter::repeat_n(' ', n - 1));
                        } else {
                            seg.extend(std::iter::repeat_n(' ', n));
                        }
                        col += n;
                    }
                    ' ' if show_ws => {
                        seg.push('·');
                        col += 1;
                    }
                    c => {
                        seg.push(c);
                        col += 1;
                    }
                }
            }
            job.append(
                &seg,
                0.0,
                TextFormat {
                    font_id: font.clone(),
                    color: fg,
                    background: bg,
                    ..Default::default()
                },
            );
        }
        job
    }

    fn find_hits(&self, line: &str) -> Vec<Range<usize>> {
        let Some(re) = self.shown_find() else {
            return Vec::new();
        };
        // Of a very long line, only the start is drawn: the search stops at its end, and a
        // match that runs over it is cut there. The line is searched whole, as `$` or `\b`
        // match where it ends.
        let drawn = clip_line(line).len();
        re.find_iter(line)
            .take_while(|m| m.start() < drawn)
            .filter(|m| !m.is_empty())
            .map(|m| m.start()..m.end().min(drawn))
            .collect()
    }

    /// The compiled find whose matches are highlighted: while the find bar is open, with a
    /// valid query.
    fn shown_find(&self) -> Option<&Regex> {
        if !self.find.open {
            return None;
        }
        match self.find_re.as_deref() {
            Some((key, Ok(re))) if *key == self.find.key() => Some(re),
            _ => None,
        }
    }

    /// The find matches ([`Self::find_hits`]) and the places of `same` in `line`, line `l` of
    /// pane `pane`, kept from the frame before while the line, the find and `same` are as they
    /// were.
    fn highlights(
        &self,
        pane: usize,
        l: usize,
        line: &str,
        same: Option<&SameText>,
    ) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
        // Compared in place, as this is asked for every line drawn.
        let find = self.shown_find().map(|_| &self.find);
        if find.is_none() && same.is_none() {
            return (Vec::new(), Vec::new());
        }
        let mut cache = self.highlight_cache.borrow_mut();
        let kept = cache.key.as_ref().is_some_and(|(k, s)| {
            k.as_ref().map(|k| (k.0.as_str(), k.1, k.2, k.3))
                == find.map(|f| (f.query.as_str(), f.match_case, f.whole_word, f.regex))
                && s.as_ref().map(|(t, w)| (t.as_str(), *w))
                    == same.map(|s| (s.text.as_str(), s.whole_word))
        });
        if !kept {
            cache.key = Some((
                find.map(FindState::key),
                same.map(|s| (s.text.clone(), s.whole_word)),
            ));
            cache.lines.clear();
        }
        // A very long line keeps only the start that is drawn, and, while find matches are
        // shown (`$` or a match over the cut reads past it), a hash of the rest: the same
        // text is looked for in the start alone.
        let drawn = clip_line(line);
        let rest = if find.is_some() {
            rest_hash(&line[drawn.len()..])
        } else {
            0
        };
        if let Some(c) = cache
            .lines
            .get(&(pane, l))
            .filter(|c| c.text == drawn && c.rest == rest)
        {
            return (c.hits.clone(), c.same.clone());
        }
        let hits = self.find_hits(line);
        let same = same.map_or_else(Vec::new, |s| s.ranges(line));
        if cache.lines.len() >= HIGHLIGHT_CACHE_LINES {
            cache.lines.clear();
        }
        cache.lines.insert(
            (pane, l),
            CachedHighlights {
                text: drawn.to_string(),
                rest,
                hits: hits.clone(),
                same: same.clone(),
            },
        );
        (hits, same)
    }

    /// The toolbars: how the files are shown, on a row of its own when there is a choice, and
    /// below it the differences, merging, editing and the view.
    ///
    /// A folder docked preview leaves them out: its strip already has the path, difference
    /// counter and previous / next, and deeper views or edits open in a tab of their own.
    fn toolbar(&mut self, ui: &mut Ui, kinds: &FileKinds) {
        if self.preview {
            return;
        }
        let modes = self.view_modes(kinds);
        if !modes.is_empty() {
            widgets::toolbar(ui, |ui| {
                let mut mode = self.view_mode();
                if widgets::segmented_tips(ui, &mut mode, &modes) {
                    self.set_view_mode(mode);
                }
            });
        }
        widgets::toolbar(ui, |ui| self.toolbar_items(ui));
    }

    /// The ways these files can be shown: Text and Table for a table, Formatted for a
    /// document, Semantic and Tree for data files. Empty when only Text is.
    fn view_modes(&self, kinds: &FileKinds) -> Vec<(ViewMode, &'static str, Option<&'static str>)> {
        if self.modes_elsewhere {
            return Vec::new();
        }
        let text = (ViewMode::Text, tr("view.mode_text"), None);
        let formatted = (
            ViewMode::Formatted,
            tr("view.mode_formatted"),
            Some(tr("view.mode_formatted_tip")),
        );
        let documents = kinds.documents.is_some();
        if self.table_delim.is_some() {
            let mut modes = vec![
                text,
                (
                    ViewMode::Table,
                    tr("view.mode_table"),
                    Some(tr("view.mode_table_tip")),
                ),
            ];
            if documents {
                modes.push(formatted);
            }
            return modes;
        }
        if documents {
            return vec![text, formatted];
        }
        let Some(format) = kinds.format else {
            return Vec::new();
        };
        let mut modes = vec![text, (ViewMode::Semantic, tr("view.mode_semantic"), None)];
        if self.n() == 2 {
            let tip = if format == crate::core::semantic::Format::Xml {
                "view.mode_tree_tip"
            } else {
                "view.mode_tree_tip_values"
            };
            modes.push((ViewMode::Tree, tr("view.mode_tree"), Some(tr(tip))));
        }
        modes
    }

    pub fn view_mode(&self) -> ViewMode {
        if self.formatted_mode {
            ViewMode::Formatted
        } else if self.table_mode {
            ViewMode::Table
        } else if self.tree_mode {
            ViewMode::Tree
        } else if self.semantic_mode {
            ViewMode::Semantic
        } else {
            ViewMode::Text
        }
    }

    /// The views these files can be shown in other than the one shown now: the modes of the
    /// toolbar row above the differences. Works out what the files are once for all of them.
    pub fn offered_views(&self) -> Vec<ViewMode> {
        let kinds = FileKinds {
            documents: self.documents(),
            format: self.analysis_format(),
        };
        let shown = self.view_mode();
        self.view_modes(&kinds)
            .into_iter()
            .map(|(m, _, _)| m)
            .filter(|&m| m != shown)
            .collect()
    }

    /// Shows the files in `mode`, when they can be shown that way.
    pub fn show_view(&mut self, mode: ViewMode) {
        if self.offered_views().contains(&mode) {
            self.set_view_mode(mode);
        }
    }

    fn set_view_mode(&mut self, mode: ViewMode) {
        if mode == ViewMode::Tree && !self.tree_mode {
            // the Tree view opens where the text cursor is
            self.tree.cursor = self.cursor_row.and_then(|row| {
                let line = self.diff.rows.get(row)?.line(self.active_pane.min(1))?;
                Some((self.active_pane.min(1), line + 1))
            });
        }
        if mode != ViewMode::Tree {
            self.tree.pending_path = None;
        }
        if mode != ViewMode::Table && mode != ViewMode::Formatted {
            self.table.pending_location_row = None;
            self.table.pending_location_key = None;
        }
        // The Formatted view keeps which of Text and Table it was opened from.
        if mode != ViewMode::Formatted {
            self.table_mode = mode == ViewMode::Table;
        }
        self.formatted_mode = mode == ViewMode::Formatted;
        self.semantic_mode = mode == ViewMode::Semantic;
        self.tree_mode = mode == ViewMode::Tree;
    }

    /// The tools: the differences, merging, editing and the view.
    fn toolbar_items(&mut self, ui: &mut Ui) {
        {
            let pal = widgets::pal(ui);
            let wide = ui.available_width() > 1250.0;
            let caption = |key: &'static str| wide.then(|| tr(key));
            let drawer_width = (!self.panel_tabs().is_empty())
                .then(|| widgets::icon_button_size(ui).x + ui.spacing().item_spacing.x);
            if let Some(width) = drawer_width {
                widgets::toolbar_reserve(ui, width);
            }
            widgets::tool_group(ui, caption("toolbar.differences"), |ui| {
                // The Tree view's first result, which the counter counts, is being made. A
                // result already shown stays counted while another is made for new key rules.
                let tree_made = matches!(self.tree.cache, Some((_, _, Ok(_))));
                if self.formatted_busy() || (self.tree_active && !tree_made && self.analysis_busy())
                {
                    widgets::chip(ui, tr("analysis.progress"), pal.accent, pal.control);
                    return;
                }
                if let Some(error) = self.tree_error() {
                    widgets::chip(ui, tr("status.error"), pal.danger, pal.control)
                        .on_hover_text(error);
                    return;
                }
                match self.formatted_failure() {
                    Some((note, true)) => {
                        widgets::chip(ui, tr("view.mode_formatted"), pal.text_dim, pal.control)
                            .on_hover_text(note);
                        return;
                    }
                    Some((error, false)) => {
                        widgets::chip(ui, tr("status.error"), pal.danger, pal.control)
                            .on_hover_text(error);
                        return;
                    }
                    None => {}
                }
                if widgets::icon_button(ui, Icon::First, &Cmd::FirstDiff.tip()).clicked() {
                    self.first_diff();
                }
                if widgets::icon_button_hint(
                    ui,
                    Icon::Prev,
                    &Cmd::PrevDiff.tip(),
                    tr("tip.nav_diff"),
                )
                .clicked()
                    && !self.prev_diff(false)
                {
                    self.step_file = Some(false);
                }
                let (pos, total) = self.diff_position();
                let counter = match pos {
                    Some(p) => format!("{} / {total}", p + 1),
                    None => format!("– / {total}"),
                };
                let shown = widgets::chip(ui, &counter, pal.text, pal.control);
                let spoken = match pos {
                    Some(p) => trf(
                        "msg.diff_of",
                        &[("n", (p + 1).to_string()), ("total", total.to_string())],
                    ),
                    None => trf("msg.diff_count", &[("total", total.to_string())]),
                };
                widgets::announce_as(ui, &shown, &spoken, false);
                shown.on_hover_ui(|ui| {
                    ui.label(self.status_line());
                });
                // Lines added and removed say nothing of the blocks the Formatted view shows,
                // the nodes of the Tree view or the records and cells of a table.
                let other_units = self.formatted_position().is_some()
                    || self.tree_position().is_some()
                    || self.table_mode;
                let counts = if other_units {
                    None
                } else {
                    self.change_counts()
                };
                if let Some((del, add)) = counts.filter(|&(d, a)| d + a > 0) {
                    let (added, removed) = (format!("+{add}"), format!("−{del}"));
                    let diff = theme::colors(ui.visuals().dark_mode).ui;
                    // Monospace keeps the toolbar width stable as the counts change, so a tool
                    // group does not jump between rows and shift the text pane under tests and
                    // clicks.
                    ui.label(RichText::new(&added).monospace().color(diff.success));
                    ui.label(RichText::new(&removed).monospace().color(diff.danger))
                        .on_hover_text(trf(
                            "text.change_counts",
                            &[("add", add.to_string()), ("del", del.to_string())],
                        ));
                }
                if widgets::icon_button_hint(
                    ui,
                    Icon::Next,
                    &Cmd::NextDiff.tip(),
                    tr("tip.nav_diff"),
                )
                .clicked()
                    && !self.next_diff(false)
                {
                    self.step_file = Some(true);
                }
                if widgets::icon_button(ui, Icon::Last, &Cmd::LastDiff.tip()).clicked() {
                    self.last_diff();
                }
                // Going from conflict to conflict is navigation too: the Merge group only
                // resolves.
                // The Tree view has no conflicts to go to; a preview steps through them as
                // through differences.
                if self.n() == 3 && !self.tree_active {
                    widgets::toolbar_sep(ui);
                    if widgets::icon_button_hint(
                        ui,
                        Icon::PrevConflict,
                        &Cmd::PrevConflict.tip_if(self.keys_enabled),
                        tr("tip.nav_conflict"),
                    )
                    .clicked()
                        && !self.prev_diff(true)
                    {
                        self.step_conflict = Some(false);
                    }
                    if widgets::icon_button_hint(
                        ui,
                        Icon::NextConflict,
                        &Cmd::NextConflict.tip_if(self.keys_enabled),
                        tr("tip.nav_conflict"),
                    )
                    .clicked()
                        && !self.next_diff(true)
                    {
                        self.step_conflict = Some(true);
                    }
                }
            });
            // The compare options in force; frozen reviews are read-only.
            let frozen = self.frozen_options.is_some();
            let profile_opts = self.frozen_options.as_deref().unwrap_or(&self.opts);
            let copy = crate::ui::compare_profile::chip_copy_with_rules(
                profile_opts,
                frozen,
                self.rules.as_deref(),
            );
            let profile_caption = if frozen {
                "compare.profile_frozen"
            } else {
                "compare.profile"
            };
            let mut opts_edit = None;
            let mut open_full = false;
            widgets::tool_group(ui, caption(profile_caption), |ui| {
                let icon = if frozen { Icon::Lock } else { Icon::Compare };
                let label = tr(profile_caption);
                let chip = ui.push_id(self.id.with("compare_profile"), |ui| {
                    // Unfilled: the tool_group outline is the chrome (avoid a gray pill in a frame).
                    // Show the "Compare" label when the group caption is hidden (narrow).
                    widgets::chip_button_named(
                        ui,
                        icon,
                        label,
                        &copy.summary,
                        !wide,
                        widgets::ChipOpts {
                            a11y: Some(&copy.a11y),
                            openable: !frozen,
                            filled: false,
                            quiet: copy.quiet,
                            value_max: None,
                        },
                    )
                });
                if !frozen {
                    let popup = egui::Popup::from_toggle_button_response(&chip.inner)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .frame(widgets::pick_frame(ui));
                    // Tip only when the menu is closed — otherwise it covers the pulldown.
                    if !popup.is_open() {
                        chip.inner.clone().on_hover_text(&copy.tip);
                    }
                    popup.show(|ui| {
                        let mut draft = self.opts.clone();
                        let outcome = crate::ui::compare_profile::menu(ui, &mut draft);
                        if outcome.changed {
                            opts_edit = Some(draft);
                        }
                        if outcome.open_full {
                            open_full = true;
                        }
                    });
                } else {
                    chip.inner.on_hover_text(&copy.tip);
                }
            });
            if let Some(draft) = opts_edit {
                let mut next = self.opts.clone();
                crate::ui::compare_profile::apply_profile_fields(&mut next, &draft);
                self.set_options(&next);
                let mut stored = next;
                stored.unpackers.clear();
                self.pending_diff = Some(stored);
            }
            if open_full {
                self.open_compare_options = true;
            }
            let merge = if self.n() == 2 {
                "toolbar.copy"
            } else {
                "menu.merge"
            };
            // Copying and editing are left out where the view only compares.
            let edits = !self.compare_only();
            widgets::tool_group_if(ui, edits, caption(merge), |ui| {
                // A copy into a locked side is disabled, saying why and how to unlock it.
                let keys = self.keys_enabled;
                let locked = |v: &Self, to: usize| {
                    v.panes[to].doc.read_only.then(|| v.read_only_message(to))
                };
                let copy = |ui: &mut Ui, icon: Icon, tip: &str, to: Option<String>| {
                    widgets::icon_button_enabled_tips(
                        ui,
                        to.is_none(),
                        icon,
                        tip,
                        to.as_deref().unwrap_or(tip),
                    )
                    .clicked()
                };
                if self.n() == 2 {
                    let (to_right, to_left) = (locked(self, 1), locked(self, 0));
                    if copy(
                        ui,
                        Icon::CopyRight,
                        &Cmd::CopyRight.tip_if(keys),
                        to_right.clone(),
                    ) {
                        self.copy_current(true);
                    }
                    if copy(
                        ui,
                        Icon::CopyLeft,
                        &Cmd::CopyLeft.tip_if(keys),
                        to_left.clone(),
                    ) {
                        self.copy_current(false);
                    }
                    if copy(
                        ui,
                        Icon::CopyAllRight,
                        &Cmd::CopyAllRight.tip_if(keys),
                        to_right,
                    ) {
                        self.copy_all(0, 1);
                    }
                    if copy(
                        ui,
                        Icon::CopyAllLeft,
                        &Cmd::CopyAllLeft.tip_if(keys),
                        to_left,
                    ) {
                        self.copy_all(1, 0);
                    }
                } else {
                    // Everything here goes into the middle. The keys of the commands that do
                    // the same are shown; Alt+arrow copies from the side the caret is in, so
                    // it is not given for the current difference. Auto merge has no key.
                    let to_middle = locked(self, 1);
                    let keyed = |label: &str, cmd: Cmd| {
                        if keys && !cmd.key().is_empty() {
                            widgets::with_key(label, cmd.key())
                        } else {
                            label.to_owned()
                        }
                    };
                    if copy(
                        ui,
                        Icon::CopyRight,
                        tr("cmd.copy_from_left"),
                        to_middle.clone(),
                    ) {
                        if let Some(b) = self.cur_block {
                            self.copy_block(b, 0, 1);
                        }
                    }
                    if copy(
                        ui,
                        Icon::CopyLeft,
                        tr("cmd.copy_from_right"),
                        to_middle.clone(),
                    ) {
                        if let Some(b) = self.cur_block {
                            self.copy_block(b, 2, 1);
                        }
                    }
                    if copy(
                        ui,
                        Icon::CopyAllRight,
                        &keyed(tr("cmd.copy_all_from_left"), Cmd::CopyAllRight),
                        to_middle.clone(),
                    ) {
                        self.copy_all(0, 1);
                    }
                    if copy(
                        ui,
                        Icon::CopyAllLeft,
                        &keyed(tr("cmd.copy_all_from_right"), Cmd::CopyAllLeft),
                        to_middle.clone(),
                    ) {
                        self.copy_all(2, 1);
                    }
                    let auto = tr("cmd.auto_merge").to_owned();
                    if widgets::ghost_icon_button_enabled(
                        ui,
                        to_middle.is_none(),
                        Icon::Bolt,
                        tr("cmd.auto_merge"),
                    )
                    .on_hover_text(&auto)
                    .on_disabled_hover_text(to_middle.as_deref().unwrap_or(&auto))
                    .clicked()
                    {
                        self.auto_merge();
                    }
                }
            });
            widgets::tool_group_if(ui, edits, caption("menu.edit"), |ui| {
                if widgets::icon_button_enabled(
                    ui,
                    self.can_undo(),
                    Icon::Undo,
                    &Cmd::Undo.tip_if(self.keys_enabled),
                )
                .clicked()
                {
                    self.undo();
                }
                if widgets::icon_button_enabled(
                    ui,
                    self.can_redo(),
                    Icon::Redo,
                    &Cmd::Redo.tip_if(self.keys_enabled),
                )
                .clicked()
                {
                    self.redo();
                }
            });
            widgets::tool_group(ui, caption("menu.view"), |ui| {
                let mut find_open = self.find.open;
                if widgets::toggle_icon_button(
                    ui,
                    &mut find_open,
                    Some(Icon::Search),
                    "",
                    &Cmd::Find.tip_if(self.keys_enabled),
                )
                .clicked()
                {
                    if find_open {
                        self.open_find();
                    } else {
                        self.find.open = false;
                    }
                }
                // Folding and wrapping stay on, as their keys and the View menu do in every
                // view: they take effect when the text is shown again. The inline view and the
                // layout only change the text panes, which the Tree view hides.
                // A preview shows its text, only not to be changed.
                let text_shown = !self.tree_active;
                let mut collapse = self.collapse;
                if widgets::toggle_icon_button(
                    ui,
                    &mut collapse,
                    Some(Icon::Fold),
                    "",
                    &Cmd::ToggleCollapse.tip_if(self.keys_enabled),
                )
                .clicked()
                {
                    self.set_collapse(collapse);
                }
                if self.n() == 2 && !self.table_mode && text_shown {
                    widgets::toggle_icon_button(
                        ui,
                        &mut self.unified,
                        Some(Icon::Inline),
                        "",
                        tr("cmd.inline_view"),
                    );
                }
                ui.add_enabled_ui(!self.table_mode && !self.unified, |ui| {
                    widgets::toggle_icon_button(
                        ui,
                        &mut self.wrap,
                        Some(Icon::Wrap),
                        "",
                        &Cmd::ToggleWrap.tip_if(self.keys_enabled),
                    );
                });
                ui.add_enabled_ui(
                    !self.table_mode && !self.shows_inline() && text_shown,
                    |ui| {
                        let mut layout = self.text_layout;
                        if widgets::layout_choice(ui, &mut layout) {
                            self.layout_choice = Some(layout);
                            ui.ctx().request_repaint();
                        }
                    },
                );
            });
            widgets::tool_extra(ui, |ui| {
                let tip = Cmd::HtmlReport.tip_if(self.keys_enabled);
                if widgets::ghost_icon_button(ui, Icon::Export, tr("btn.export_html"))
                    .on_hover_text(tip)
                    .clicked()
                {
                    self.export_request = true;
                }
            });
            if let Some(width) = drawer_width {
                widgets::toolbar_end(ui, width, |ui| {
                    widgets::drawer_toggle(ui, &mut self.drawer_open);
                });
            }
        }
    }

    /// 3-way: how many conflicts are left, what to do with the current difference, and saving
    /// the result.
    fn merge_bar(&mut self, ui: &mut Ui) {
        let left = self.conflicts_left();
        let cur = self.cur_block.filter(|&b| b < self.diff.blocks.len());
        let open = cur.filter(|&b| self.is_open_conflict(b));
        let conflict = cur.is_some_and(|b| self.diff.blocks[b].kind == BlockKind::Conflict);
        let editable = !self.panes[1].doc.read_only;
        let modified = self.panes[1].doc.modified || self.edit.is_some();
        let keys = self.keys_enabled;
        widgets::toolbar(ui, |ui| {
            let save = tr("merge.save_result");
            let font = FontId::proportional(theme::size::dense());
            let text_w = |ui: &Ui, text: &str| {
                ui.painter()
                    .layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER)
                    .size()
                    .x
            };
            // Leave the Save button on the row. The destination takes any space still free.
            const SAVE_INSET: f32 = 4.0;
            let save_width = text_w(ui, save) + 20.0 + SAVE_INSET + ui.spacing().item_spacing.x;
            widgets::toolbar_reserve(ui, save_width);
            let pal = widgets::pal(ui);
            let (icon, color, text) = if left > 0 {
                let n = left.to_string();
                (
                    Icon::Warning,
                    pal.warning,
                    trf(
                        if left == 1 {
                            "merge.conflicts_left_one"
                        } else {
                            "merge.conflicts_left"
                        },
                        &[("n", n)],
                    ),
                )
            } else {
                (
                    Icon::Check,
                    pal.success,
                    tr("merge.no_conflicts").to_string(),
                )
            };
            ui.add_space(f32::from(theme::space::XS));
            widgets::inline_icon(ui, icon, color);
            ui.add_space(f32::from(theme::space::XS));
            let said = ui.label(
                RichText::new(text)
                    .font(FontId::proportional(theme::size::dense()))
                    .color(color),
            );
            widgets::announce(ui, &said, false);
            let next = left > 0
                && widgets::tool_extra(ui, |ui| {
                    widgets::bar_button(
                        ui,
                        true,
                        Some(Icon::NextConflict),
                        tr("merge.next_conflict"),
                        false,
                    )
                    .on_hover_text(Cmd::NextConflict.tip_if(keys))
                    .clicked()
                });
            if next && !self.next_diff(true) {
                self.cursor_row = None;
                self.next_diff(true);
            }
            if let Some(b) = cur.filter(|_| editable) {
                // What to take for the current difference: in the More menu when the bar is too
                // narrow, unlike the conflicts left and saving.
                // Taking a side whose lines the result already has would change nothing.
                let has = |side: usize| {
                    let blk = &self.diff.blocks[b];
                    self.panes[side].doc.lines.get(blk.ranges[side].clone())
                        == self.panes[1].doc.lines.get(blk.ranges[1].clone())
                };
                let (left_in, right_in) = (has(0), has(2));
                let (left_name, right_name) = (self.side(0), self.side(2));
                let (from_left, both, from_right, resolve) = widgets::tool_extra(ui, |ui| {
                    widgets::toolbar_sep(ui);
                    let take = |ui: &mut Ui, icon, key, taken: Option<&str>| {
                        let why =
                            taken.map(|side| trf("merge.already_has", &[("side", side.into())]));
                        let r = widgets::bar_button(ui, why.is_none(), icon, tr(key), false);
                        match why {
                            Some(why) => r.on_disabled_hover_text(why).clicked(),
                            None => r.clicked(),
                        }
                    };
                    let from_left = take(
                        ui,
                        Some(Icon::CopyRight),
                        "merge.take_left",
                        left_in.then_some(left_name),
                    );
                    let both = conflict && take(ui, None, "merge.take_both", None);
                    let from_right = take(
                        ui,
                        Some(Icon::CopyLeft),
                        "merge.take_right",
                        right_in.then_some(right_name),
                    );
                    let resolve = open.is_some()
                        && widgets::bar_button(
                            ui,
                            true,
                            Some(Icon::Check),
                            tr("merge.mark_resolved"),
                            false,
                        )
                        .on_hover_text(tr("merge.mark_resolved_tip"))
                        .clicked();
                    (from_left, both, from_right, resolve)
                });
                if from_left {
                    self.copy_block(b, 0, 1);
                } else if both {
                    self.take_both_at(b, true);
                } else if from_right {
                    self.copy_block(b, 2, 1);
                } else if resolve {
                    self.mark_resolved(b);
                }
            }
            // Where the result goes, and whether it has changes not written there yet.
            let output = self.panes[1].doc.path.clone();
            let file = output
                .as_deref()
                .and_then(std::path::Path::file_name)
                .map(|f| f.to_string_lossy().into_owned());
            let destination = match (&file, modified) {
                (Some(f), true) => trf("merge.unsaved_to", &[("file", f.clone())]),
                (Some(f), false) => trf("merge.saved_to", &[("file", f.clone())]),
                (None, _) => tr("merge.save_asks").to_string(),
            };
            let on_row = ui.max_rect().right() - ui.cursor().min.x >= save_width;
            let row_left = if on_row {
                ui.cursor().min.x
            } else {
                ui.max_rect().left()
            };
            widgets::toolbar_end(ui, save_width, |ui| {
                ui.add_space(SAVE_INSET);
                let r = widgets::bar_button(ui, modified, None, save, left == 0);
                let room = ui.cursor().max.x - row_left - ui.spacing().item_spacing.x;
                let tip = Cmd::Save.tip_if(keys);
                if room >= text_w(ui, &destination).min(36.0) {
                    r.clone().on_hover_text(tip);
                    let color = if modified || file.is_none() {
                        pal.warning
                    } else {
                        pal.text_dim
                    };
                    let shown = ui
                        .scope(|ui| {
                            ui.set_max_width(room);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&destination).font(font.clone()).color(color),
                                )
                                .truncate(),
                            )
                        })
                        .inner;
                    if let Some(path) = &output {
                        shown.on_hover_text(path.display().to_string());
                    }
                } else {
                    r.clone().on_hover_text(format!("{tip}\n{destination}"));
                }
                if r.clicked() {
                    self.commit_pending_edit();
                    if let Err(e) = self.save_pane(1) {
                        self.status = e.to_string();
                    }
                }
            });
        });
    }

    /// The lines of the inline view: unchanged rows once, and each difference as its removed
    /// lines followed by its added lines. Folds like the side-by-side layout.
    fn build_unified(&self) -> Vec<ULine> {
        let rows = self.diff.rows.len();
        let unchanged = |r: usize| {
            self.diff.rows[r]
                .block()
                .is_none_or(|b| self.diff.blocks[b].ignored)
        };
        let mut out = Vec::with_capacity(rows);
        let mut r = 0;
        while r < rows {
            let mut e = r + 1;
            if unchanged(r) {
                while e < rows && unchanged(e) {
                    e += 1;
                }
                let lo = if r == 0 { 0 } else { r + FOLD_CONTEXT };
                let hi = if e == rows {
                    e
                } else {
                    e.saturating_sub(FOLD_CONTEXT)
                };
                let fold = self.collapse && hi >= lo + MIN_FOLD && !self.expanded.contains(&lo);
                for (k, &row) in self.diff.rows.iter().enumerate().take(e).skip(r) {
                    if fold && k == lo {
                        out.push(ULine::Fold(lo, hi));
                    }
                    if fold && (lo..hi).contains(&k) {
                        continue;
                    }
                    let pane = if row.line(1).is_some() { 1 } else { 0 };
                    out.push(ULine::Line {
                        row: k,
                        pane,
                        change: false,
                    });
                }
            } else {
                let block = self.diff.rows[r].block();
                while e < rows && self.diff.rows[e].block() == block {
                    e += 1;
                }
                for pane in 0..2 {
                    out.extend(
                        (r..e)
                            .filter(|&k| self.diff.rows[k].line(pane).is_some())
                            .map(|row| ULine::Line {
                                row,
                                pane,
                                change: true,
                            }),
                    );
                }
            }
            r = e;
        }
        out
    }

    /// 2-way: both files in one column, the removed lines of each difference above the added
    /// ones.
    fn unified_ui(&mut self, ui: &mut Ui, cfg: &Config, c: &Colors) {
        // The inline view does not edit or select: finish what the side-by-side view started.
        self.commit_pending_edit();
        self.sel_anchor = None;
        let key = (self.layout_gen, self.collapse, self.diff.rows.len());
        let lines = match self.unified_lines.take() {
            Some((k, lines)) if k == key => lines,
            _ => self.build_unified(),
        };
        self.tab_size = cfg.tab_size;
        self.ensure_layout(0, cfg.tab_size);
        let font = FontId::monospace(cfg.code_px());
        let row_h =
            ui.fonts_mut(|f| f.row_height(&font)) + theme::row_padding() + line_spacing(cfg);
        let char_w = ui.fonts_mut(|f| f.glyph_width(&font, 'M'));
        self.page_rows = ((ui.available_height() / row_h) as usize)
            .saturating_sub(1)
            .max(1);
        // `show_rows` adds the spacing between items to each row.
        let step = row_h + ui.spacing().item_spacing.y;
        // Enter or F2 edits the cursor line side by side, as they edit a line there.
        let free = self.keys_enabled
            && !self.another_control_has_keys(ui.ctx())
            && self.goto.is_none()
            && !widgets::modal_open(ui.ctx());
        if free
            && self.cursor_row.is_some()
            && ui.input_mut(|i| {
                i.consume_key(Modifiers::NONE, Key::Enter) | i.consume_key(Modifiers::NONE, Key::F2)
            })
        {
            self.edit_side_by_side();
            ui.ctx().request_repaint();
            return;
        }
        // Read-only: say so, with the way to edit.
        let mut to_edit = false;
        widgets::toolbar(ui, |ui| {
            let pal = widgets::pal(ui);
            widgets::inline_icon(ui, Icon::Lock, pal.text_dim);
            ui.add_space(f32::from(theme::space::XS));
            ui.label(egui::RichText::new(tr("msg.inline_read_only")).color(pal.text_dim));
            if ui
                .button(tr("cmd.edit_side_by_side"))
                .on_hover_text(tr("tip.edit_side_by_side"))
                .clicked()
            {
                to_edit = true;
            }
        });
        if to_edit {
            self.edit_side_by_side();
            ui.ctx().request_repaint();
            return;
        }
        let moved_to = self.unified_keys(ui, &lines, step);
        let digits = self
            .panes
            .iter()
            .map(|p| p.doc.lines.len())
            .max()
            .unwrap_or(1)
            .to_string()
            .len()
            .max(3);
        let num_w = if cfg.show_line_numbers {
            (digits as f32 + 1.0) * char_w
        } else {
            0.0
        };
        let gutter_w = 2.0 * num_w + 2.0 * char_w + 8.0;
        let mut area = egui::ScrollArea::both()
            .id_salt(self.id.with("unified"))
            .auto_shrink(false);
        if let Some(i) = moved_to {
            // Scroll only as far as needed to show the whole cursor line.
            let (offset, height) = self.unified_shown;
            let (top, bottom) = (i as f32 * step, (i + 1) as f32 * step);
            if top < offset {
                area = area.vertical_scroll_offset(top);
            } else if bottom > offset + height {
                area = area.vertical_scroll_offset((bottom - height).max(0.0));
            }
        } else if let Some(row) = self.scroll_to.take() {
            let folded = lines.iter().find_map(|l| match *l {
                ULine::Fold(lo, hi) if (lo..hi).contains(&row) => Some(lo),
                _ => None,
            });
            if let Some(lo) = folded {
                // Unfold first; the next frame scrolls to the row.
                self.expanded.insert(lo);
                self.layout_gen += 1;
                self.scroll_to = Some(row);
                ui.ctx().request_repaint();
            } else if let Some(i) = lines.iter().position(|l| match *l {
                ULine::Line { row: r, .. } => r >= row,
                ULine::Fold(_, hi) => hi > row,
            }) {
                let top = i as f32 * step - ui.available_height() / 3.0;
                area = area.vertical_scroll_offset(top.max(0.0));
            }
        }
        let mut clicked = None;
        let mut double = false;
        let mut open = None;
        let tab = cfg.tab_size;
        let cursor_at = self.unified_cursor(&lines);
        let shown = egui::Frame::new().fill(c.text_background).show(ui, |ui| {
            area.show_rows(ui, row_h, lines.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let width = ui.available_width();
                for (i, line) in lines.iter().enumerate().take(range.end).skip(range.start) {
                    let (row, pane, change) = match *line {
                        ULine::Fold(lo, hi) => {
                            let size = vec2(width, row_h);
                            let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
                            let hovered = resp.hovered();
                            let fill = if hovered {
                                c.ui.frame_background.blend(c.ui.item_hover)
                            } else {
                                c.ui.frame_background
                            };
                            ui.painter().rect_filled(rect, 0.0, fill);
                            let fg = if hovered { c.ui.accent } else { c.ui.text_dim };
                            let label = trf("text.folded", &[("n", (hi - lo).to_string())]);
                            let small = FontId::proportional((cfg.code_px() - 1.0).max(10.0));
                            ui.painter().text(
                                pos2(rect.left() + gutter_w + 4.0, rect.center().y),
                                Align2::LEFT_CENTER,
                                label,
                                small,
                                fg,
                            );
                            if resp
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(tr("help.expand_fold"))
                                .clicked()
                            {
                                open = Some(lo);
                            }
                            continue;
                        }
                        ULine::Line { row, pane, change } => (row, pane, change),
                    };
                    let Some(&r) = self.diff.rows.get(row) else {
                        continue;
                    };
                    self.ensure_inline(row);
                    let Some(l) = r.line(pane) else { continue };
                    let text = &self.panes[pane].doc.lines[l];
                    let block = r.block().filter(|&b| !self.diff.blocks[b].ignored);
                    let ignored = r.block().is_some() && block.is_none();
                    let sel = block.is_some() && block == self.cur_block;
                    let (bg, inline_bg, sign) = match (change, pane) {
                        (false, _) => (None, c.changed_text, ""),
                        (true, 0) => (
                            Some(if sel {
                                c.removed_line_current
                            } else {
                                c.removed_line
                            }),
                            c.removed_text,
                            "−",
                        ),
                        _ => (
                            Some(if sel {
                                c.added_line_current
                            } else {
                                c.added_line
                            }),
                            c.added_text,
                            "+",
                        ),
                    };
                    let fg = if ignored { c.gutter_text } else { c.text };
                    let spans = if ignored {
                        None
                    } else {
                        self.panes[pane].hl.as_ref().and_then(|h| h.get(l))
                    };
                    let inline = match self.inline_cache.get(&row) {
                        Some(v) if change => v[pane].as_slice(),
                        _ => &[],
                    };
                    let hits = self.find_hits(text);
                    let job = Self::line_job(
                        text,
                        spans,
                        inline,
                        &hits,
                        (&[], Color32::TRANSPARENT),
                        inline_bg,
                        c.search_match,
                        fg,
                        &font,
                        tab,
                        cfg.show_whitespace,
                    );
                    let galley = ui.fonts_mut(|f| f.layout_job(job));
                    let w = (gutter_w + 12.0 + galley.size().x).max(width);
                    let (rect, resp) = ui.allocate_exact_size(vec2(w, row_h), Sense::click());
                    let painter = ui.painter();
                    let gutter = Rect::from_min_size(rect.min, vec2(gutter_w, row_h));
                    painter.rect_filled(gutter, 0.0, c.gutter_background);
                    if let Some(bg) = bg {
                        painter.rect_filled(rect.with_min_x(gutter.right()), 0.0, bg);
                        let bar = if pane == 0 {
                            c.removed_marker
                        } else {
                            c.added_marker
                        };
                        let edge = Rect::from_min_size(
                            pos2(gutter.right() - 3.0, rect.top()),
                            vec2(3.0, row_h),
                        );
                        painter.rect_filled(edge, 0.0, bar);
                    }
                    let y = rect.center().y;
                    for (side, x) in [(0, num_w), (1, 2.0 * num_w)] {
                        let shown = cfg.show_line_numbers && (!change || side == pane);
                        if let Some(n) = r.line(side).filter(|_| shown) {
                            painter.text(
                                pos2(rect.left() + x, y),
                                Align2::RIGHT_CENTER,
                                (n + 1).to_string(),
                                font.clone(),
                                c.gutter_text,
                            );
                        }
                    }
                    painter.text(
                        pos2(rect.left() + 2.0 * num_w + char_w + 4.0, y),
                        Align2::CENTER_CENTER,
                        sign,
                        font.clone(),
                        if pane == 0 {
                            c.removed_marker
                        } else {
                            c.added_marker
                        },
                    );
                    painter.galley(pos2(gutter.right() + 6.0, rect.top() + 1.0), galley, fg);
                    if cursor_at == Some(i) {
                        painter.rect_stroke(
                            rect.with_min_x(gutter.right()).shrink(0.5),
                            theme::radius::XS,
                            Stroke::new(1.5_f32, c.current_line),
                            StrokeKind::Inside,
                        );
                    }
                    if resp.double_clicked() {
                        double = true;
                    }
                    if resp.clicked() || resp.double_clicked() {
                        clicked = Some((row, pane));
                    }
                }
            })
        });
        let area = shown.inner;
        self.unified_shown = (area.state.clamped_offset().y, area.inner_rect.height());
        if let Some((row, pane)) = clicked {
            self.sel_anchor = None;
            self.cursor_row = Some(row);
            self.active_pane = pane;
            self.cur_block = self.diff.rows[row]
                .block()
                .filter(|&b| !self.diff.blocks[b].ignored);
        }
        if let Some(lo) = open {
            self.expanded.insert(lo);
            self.layout_gen += 1;
        }
        self.unified_lines = Some((key, lines));
        if double && clicked.is_some() {
            self.edit_side_by_side();
            ui.ctx().request_repaint();
        }
    }

    /// The index in `lines` of the cursor line: the one on the active side, or on the other
    /// side when the cursor row has no line on the active one (going to an added line).
    fn unified_cursor(&self, lines: &[ULine]) -> Option<usize> {
        let at = self.cursor_row?;
        let find = |any_side: bool| {
            lines.iter().position(|l| {
                matches!(*l, ULine::Line { row, pane, change }
                    if row == at && (any_side || pane == self.active_pane || !change))
            })
        };
        find(false).or_else(|| find(true))
    }

    /// The keys of the inline view, which only shows the files: the arrow keys, Page Up/Down
    /// and Cmd+Home/End move the cursor along its lines, and Copy copies the cursor line.
    /// Returns the index in `lines` the cursor moved to; `line_h` is the height of a line.
    fn unified_keys(&mut self, ui: &Ui, lines: &[ULine], line_h: f32) -> Option<usize> {
        if !self.keys_enabled
            || self.another_control_has_keys(ui.ctx())
            || self.goto.is_some()
            || widgets::modal_open(ui.ctx())
            || lines.is_empty()
        {
            return None;
        }
        if ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
            if let Some(ULine::Line { row, pane, .. }) =
                self.unified_cursor(lines).map(|i| lines[i])
            {
                if let Some(l) = self.diff.rows.get(row).and_then(|r| r.line(pane)) {
                    ui.ctx().copy_text(self.panes[pane].doc.lines[l].clone());
                }
            }
        }
        let page = self.page_rows.max(1) as isize;
        let step = ui.input_mut(|i| {
            let mut step = None;
            for (mods, key, d) in [
                (Modifiers::NONE, Key::ArrowDown, 1),
                (Modifiers::NONE, Key::ArrowUp, -1),
                (Modifiers::NONE, Key::PageDown, page),
                (Modifiers::NONE, Key::PageUp, -page),
                (Modifiers::COMMAND, Key::Home, isize::MIN),
                (Modifiers::COMMAND, Key::End, isize::MAX),
            ] {
                if i.consume_key(mods, key) {
                    step = Some(d);
                }
            }
            step
        })?;
        let last = lines.len() - 1;
        let cur = self.unified_cursor(lines);
        let target = match step {
            isize::MIN => 0,
            isize::MAX => last,
            // Without a cursor, start on the first line shown.
            d => match cur {
                Some(i) => (i as isize + d).clamp(0, last as isize) as usize,
                None => ((self.unified_shown.0 / line_h).ceil() as usize).min(last),
            },
        };
        let is_line = |i: &usize| matches!(lines[*i], ULine::Line { .. });
        let found = if step > 0 {
            (target..=last)
                .find(is_line)
                .or_else(|| (0..target).rev().find(is_line))
        } else {
            (0..=target)
                .rev()
                .find(is_line)
                .or_else(|| (target..=last).find(is_line))
        }?;
        let ULine::Line { row, pane, .. } = lines[found] else {
            return None;
        };
        self.cursor_row = Some(row);
        self.active_pane = pane;
        self.cur_block = self.diff.rows[row]
            .block()
            .filter(|&b| !self.diff.blocks[b].ignored);
        Some(found)
    }

    fn disk_changed_bar(&mut self, ui: &mut Ui) {
        let names: Vec<String> = self
            .disk_changed
            .iter()
            .map(|&p| self.panes[p].doc.title())
            .collect();
        let mut reload = false;
        let mut ignore = false;
        widgets::toolbar(ui, |ui| {
            let pal = widgets::pal(ui);
            // The buttons take their room first, from the right, and the message wraps in
            // what is left, so that a long path never pushes them out of the window.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ignore = widgets::ghost_button(ui, tr("btn.ignore")).clicked();
                reload = widgets::ghost_button(ui, tr("btn.reload")).clicked();
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    widgets::inline_icon(ui, Icon::Warning, pal.warning);
                    ui.add_space(f32::from(theme::space::XS));
                    let message = trf("msg.changed_on_disk", &[("file", names.join(", "))]);
                    let message = egui::RichText::new(message).color(pal.warning);
                    ui.add(egui::Label::new(message).wrap());
                });
            });
        });
        if reload {
            self.reload_changed();
        } else if ignore {
            self.disk_changed.clear();
        }
    }

    fn find_bar(&mut self, ui: &mut Ui) {
        widgets::toolbar(ui, |ui| {
            let hint = tr("label.find").trim_end_matches([':', '：']);
            let dim = widgets::pal(ui).text_dim;
            ui.add_space(f32::from(theme::space::XS));
            widgets::inline_icon(ui, Icon::Search, dim);
            ui.add_space(f32::from(theme::space::XS));
            let r = ui.add(widgets::bar_field(&mut self.find.query, hint));
            if self.find.focus {
                r.request_focus();
                widgets::select_all(ui.ctx(), r.id, &self.find.query);
                self.find.focus = false;
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                let back = ui.input(|i| i.modifiers.shift);
                self.find_next(!back);
                r.request_focus();
            }
            // Escape closes the find bar first, and only it: the selection and the caret stay
            // for the next Escape.
            if self.edit.is_none()
                && self.goto.is_none()
                && !widgets::modal_open(ui.ctx())
                && !egui::Popup::is_any_open(ui.ctx())
                && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
            {
                self.find.open = false;
            }
            let mut focused = r.has_focus();
            if let Some(Err(e)) = self.matcher() {
                let danger = widgets::pal(ui).danger;
                ui.painter().rect_stroke(
                    r.rect,
                    theme::radius::MD,
                    Stroke::new(1.5_f32, danger),
                    egui::StrokeKind::Inside,
                );
                r.on_hover_text(e);
            }
            ui.add_space(f32::from(theme::space::XS));
            let case =
                widgets::toggle_button(ui, &mut self.find.match_case, "Aa", tr("label.match_case"));
            let word =
                widgets::toggle_button(ui, &mut self.find.whole_word, "ab", tr("label.whole_word"));
            let regex = widgets::toggle_button(ui, &mut self.find.regex, ".*", tr("label.regex"));
            if regex.clicked() {
                self.find.retake_query();
            }
            let key = widgets::with_key;
            let prev =
                widgets::icon_button(ui, Icon::Prev, &Cmd::FindPrev.tip_if(self.keys_enabled));
            if prev.clicked() {
                self.find_next(false);
            }
            let next =
                widgets::icon_button(ui, Icon::Next, &Cmd::FindNext.tip_if(self.keys_enabled));
            if next.clicked() {
                self.find_next(true);
            }
            let replace = widgets::toggle_button(
                ui,
                &mut self.find.show_replace,
                tr("cmd.replace"),
                &Cmd::Replace.tip_if(self.keys_enabled),
            );
            let close = ui
                .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    widgets::icon_button(ui, Icon::Close, &key(tr("btn.close"), "Esc"))
                })
                .inner;
            if close.clicked() {
                self.find.open = false;
            }
            focused |= [&case, &word, &regex, &prev, &next, &replace, &close]
                .iter()
                .any(|r| r.has_focus());
            self.find.focused = focused;
        });
        if !self.find.show_replace {
            return;
        }
        widgets::toolbar(ui, |ui| {
            // Under the find field: the room the search icon and the spaces around it take.
            ui.add_space(widgets::find_icon_room(ui));
            let r = ui.add(widgets::bar_field(
                &mut self.find.replace,
                tr("label.replace_with"),
            ));
            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                self.replace_next();
                r.request_focus();
            }
            ui.add_space(f32::from(theme::space::XS));
            ui.spacing_mut().item_spacing.x = f32::from(theme::space::MD);
            let one = widgets::bar_secondary_button(ui, tr("cmd.replace"));
            if one.clicked() {
                self.replace_next();
            }
            let all = widgets::bar_secondary_button(ui, tr("cmd.replace_all"));
            if all.clicked() {
                self.replace_everywhere();
            }
            self.find.focused |= [&r, &one, &all].iter().any(|r| r.has_focus());
        });
    }

    fn pane_header(&mut self, ui: &mut Ui, p: usize, rect: Rect) {
        let n = self.n();
        let active = self.active_pane == p;
        let pal = widgets::pal(ui);
        ui.painter().rect_filled(rect, 0.0, pal.frame_background);
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            Stroke::new(1.0_f32, pal.border),
        );
        let doc = &self.panes[p].doc;
        let title = doc.title();
        let (name, dir) = pane_name(doc);
        let modified = doc.modified;
        let mut ro = doc.read_only;
        let compare_only = doc.compare_only;
        let mut unlocked = false;
        let access_key = Self::access_key(doc);
        let header = widgets::PaneHeader {
            side: p,
            panes: n,
            label: self.side(p),
            active,
            name: &name,
            dir: &dir,
            hover: &title,
        };
        let preview = self.preview;
        widgets::pane_header(ui, rect, &header, |ui| {
            // A preview is read-only throughout: its header says so, with no lock to open.
            if preview {
                widgets::pane_state(ui, access_key, modified, None);
                return;
            }
            let lock = if ro { Icon::Lock } else { Icon::Unlock };
            // What clicking the lock does, from the state it is in.
            let lock_tip = if ro {
                tr("tip.unlock_side")
            } else {
                tr("tip.lock_side")
            };
            // Text read from a file cannot be unlocked: saving it would replace the file
            // with its text.
            unlocked = ui
                .add_enabled_ui(!compare_only, |ui| {
                    widgets::toggle_button_named(
                        ui,
                        &mut ro,
                        Some(lock),
                        "",
                        tr("label.read_only"),
                        lock_tip,
                    )
                    .on_disabled_hover_text(tr("tip.compare_only"))
                    .clicked()
                })
                .inner;
            // Whether typing goes into this side, and whether it has changes not saved.
            widgets::pane_state(ui, access_key, modified, None);
        });
        if unlocked {
            self.set_lock(p, ro);
        }
    }

    fn pane_footer(&mut self, ui: &mut Ui, p: usize, rect: Rect) {
        let pal = widgets::pal(ui);
        ui.painter().rect_filled(rect, 0.0, pal.frame_background);
        ui.painter()
            .hline(rect.x_range(), rect.top(), Stroke::new(1.0_f32, pal.border));
        let mut enc_choice = None;
        let mut eol_choice = None;
        let doc = &self.panes[p].doc;
        let enc_name = doc.encoding.name();
        let bom = if doc.bom { " BOM" } else { "" };
        let eol = doc.eol;
        let mixed = doc.mixed_eol;
        let mut footer_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt((self.id, "footer", p))
                .max_rect(rect.shrink2(vec2(8.0, 1.0))),
        );
        let ui = &mut footer_ui;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let eol_label = if mixed {
                format!("{}*", eol.label())
            } else {
                eol.label().to_string()
            };
            // Chips like the folder toolbar's choices, in the footer's small text. A preview,
            // never saved, only says which the file has.
            const EOLS: [Eol; 3] = [Eol::CrLf, Eol::Lf, Eol::Cr];
            if self.preview {
                ui.label(
                    RichText::new(&eol_label)
                        .size(theme::size::small())
                        .color(widgets::pal(ui).text_dim),
                )
                .on_hover_text(tr("tip.eol_file"));
            } else {
                let chip = ui.push_id((self.id, "eol", p), |ui| {
                    widgets::chip_select(ui, tr("tip.eol"), &eol_label, 58.0)
                        .on_hover_text(tr("tip.eol"))
                });
                let labels = EOLS.map(Eol::label);
                if let Some(i) =
                    widgets::chip_popup(ui, &chip.inner, &labels, |i| EOLS[i] == eol, false)
                {
                    eol_choice = Some(EOLS[i]);
                }
            }
            let chip = ui.push_id((self.id, "enc", p), |ui| {
                widgets::chip_select(ui, tr("tip.encoding"), &format!("{enc_name}{bom}"), 96.0)
                    .on_hover_text(tr("tip.encoding"))
            });
            if let Some(i) = widgets::chip_popup(
                ui,
                &chip.inner,
                COMMON_ENCODINGS,
                |i| enc_name.eq_ignore_ascii_case(COMMON_ENCODINGS[i]),
                false,
            ) {
                enc_choice = TextEncoding::from_label(COMMON_ENCODINGS[i]);
            }
            let count = self.panes[p].doc.lines.len();
            let line = self
                .cursor_row
                .and_then(|r| self.diff.rows.get(r))
                .and_then(|r| r.line(p))
                .map_or(0, |l| l + 1);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("{line} / {count}"))
                            .small()
                            .color(pal.text_dim),
                    )
                    .truncate(),
                );
            });
        });
        if let Some(e) = enc_choice {
            self.reload_encoding(p, e);
        }
        if let Some(e) = eol_choice {
            self.set_eol(p, e);
        }
    }

    /// Rebuilds the display lines when folding, wrapping or the diff changed.
    fn ensure_layout(&mut self, wrap_cols: usize, tab: usize) {
        let key = (
            wrap_cols,
            tab,
            self.collapse,
            self.layout_gen,
            self.text_layout,
        );
        let rows = self.diff.rows.len();
        if self.layout.key == Some(key) && self.layout.row_line.len() == rows {
            return;
        }
        let mut perf = crate::perf_monitor::op("compare.layout");
        perf.set("rows", rows);
        // after the comparison was computed again, the line that was at the top stays there
        let held_top = self.held.take().and_then(|h| h.top);
        let top = self
            .layout
            .lines
            .get(self.scroll as usize)
            .map(|l| match *l {
                VLine::Row(r, _) => r,
                VLine::Fold(s, _) => s,
            });
        let unchanged = |r: usize| {
            self.diff.rows[r]
                .block()
                .is_none_or(|b| self.diff.blocks[b].ignored)
        };
        let mut lines = Vec::with_capacity(rows);
        let mut row_line = vec![0; rows];
        let mut r = 0;
        while r < rows {
            let (lo, hi, end) = if self.collapse && unchanged(r) {
                let mut e = r;
                while e < rows && unchanged(e) {
                    e += 1;
                }
                let lo = if r == 0 { 0 } else { r + FOLD_CONTEXT };
                let hi = if e == rows {
                    e
                } else {
                    e.saturating_sub(FOLD_CONTEXT)
                };
                if hi >= lo + MIN_FOLD && !self.expanded.contains(&lo) {
                    (lo, hi, e)
                } else {
                    (e, e, e)
                }
            } else {
                (r + 1, r + 1, r + 1)
            };
            for k in r..end {
                if k == lo && hi > lo {
                    row_line[lo..hi].fill(lines.len());
                    lines.push(VLine::Fold(lo, hi));
                }
                if (lo..hi).contains(&k) {
                    continue;
                }
                row_line[k] = lines.len();
                let segs = if wrap_cols > 0 {
                    self.row_segments(k, wrap_cols, tab)
                } else {
                    1
                };
                lines.extend((0..segs).map(|s| VLine::Row(k, s)));
            }
            r = end;
        }
        let panes = (0..self.n())
            .map(|p| {
                if self.text_layout == TextLayout::Aligned {
                    return PaneLayout {
                        boundaries: LineMap::Same(lines.len() + 1),
                        shared: LineMap::Same(lines.len()),
                    };
                }
                let (mut boundaries, mut shared) = (Vec::new(), Vec::new());
                let mut segments = 0;
                for (v, &line) in lines.iter().enumerate() {
                    boundaries.push(shared.len() as u32);
                    let include = self.text_layout == TextLayout::Aligned
                        || match line {
                            VLine::Fold(..) => true,
                            VLine::Row(r, seg) => {
                                if seg == 0 {
                                    segments = self.diff.rows[r].line(p).map_or(0, |l| {
                                        if wrap_cols == 0 {
                                            1
                                        } else {
                                            wrap_starts(&self.panes[p].doc.lines[l], tab, wrap_cols)
                                                .len()
                                                as u32
                                        }
                                    });
                                }
                                seg < segments
                            }
                        };
                    if include {
                        shared.push(v as u32);
                    }
                }
                boundaries.push(shared.len() as u32);
                PaneLayout {
                    boundaries: LineMap::Listed(boundaries),
                    shared: LineMap::Listed(shared),
                }
            })
            .collect();
        self.layout = Layout {
            key: Some(key),
            lines,
            row_line,
            panes,
        };
        if let Some((p, l, into)) = held_top.filter(|_| rows > 0) {
            let row = self.diff.row_of_line(p, l);
            if let Some(&v) = self.layout.row_line.get(row) {
                // Within the row as it is laid out now, which an edit may have made shorter.
                let span = self
                    .layout
                    .row_line
                    .get(row + 1)
                    .map_or(self.layout.lines.len(), |&n| n)
                    .saturating_sub(v)
                    .max(1);
                self.scroll = v as f32 + into.min(span as f32 - 0.001);
            }
        } else if let Some(&v) = top.and_then(|t| self.layout.row_line.get(t)) {
            self.scroll = v as f32 + self.scroll.fract();
        }
    }

    fn row_segments(&self, r: usize, cols: usize, tab: usize) -> u32 {
        let row = &self.diff.rows[r];
        (0..self.n())
            .filter_map(|p| row.line(p).map(|l| &self.panes[p].doc.lines[l]))
            .map(|line| wrap_starts(line, tab, cols).len() as u32)
            .max()
            .unwrap_or(1)
    }

    /// Expands the fold hiding `row`, if any.
    fn reveal_row(&mut self, row: usize, wrap_cols: usize, tab: usize) {
        let Some(&v) = self.layout.row_line.get(row) else {
            return;
        };
        if let Some(VLine::Fold(s, _)) = self.layout.lines.get(v) {
            self.expanded.insert(*s);
            self.layout_gen += 1;
            self.ensure_layout(wrap_cols, tab);
        }
    }

    /// First display line of a row and the line after its last wrapped segment.
    fn row_span(&self, r: usize) -> Option<(usize, usize)> {
        let lines = &self.layout.lines;
        let v0 = *self.layout.row_line.get(r)?;
        if !matches!(lines.get(v0), Some(VLine::Row(..))) {
            return None;
        }
        let mut v1 = v0 + 1;
        while matches!(lines.get(v1), Some(VLine::Row(x, _)) if *x == r) {
            v1 += 1;
        }
        Some((v0, v1))
    }

    /// Display lines covered by a block.
    fn block_span(&self, b: usize) -> (usize, usize) {
        let blk = &self.diff.blocks[b];
        let map = &self.layout.row_line;
        let v0 = map.get(blk.first_row).copied().unwrap_or(0);
        let v1 = map
            .get(blk.first_row + blk.rows)
            .copied()
            .unwrap_or(self.layout.lines.len());
        (v0, v1.max(v0 + 1))
    }

    /// The row shown nearest to display line `v`, looking in the given direction first.
    fn row_near(&self, v: usize, forward: bool) -> Option<usize> {
        let lines = &self.layout.panes[self.active_pane].shared;
        let v = v.min(lines.len().checked_sub(1)?);
        let row = |index: usize| match self.layout.lines[index] {
            VLine::Row(r, _) => Some(r),
            VLine::Fold(..) => None,
        };
        let find = |fwd: bool| {
            if fwd {
                lines.range(v..lines.len()).find_map(row)
            } else {
                lines.range(0..v + 1).rev().find_map(row)
            }
        };
        find(forward).or_else(|| find(!forward))
    }

    pub fn set_collapse(&mut self, on: bool) {
        self.collapse = on;
        self.expanded.clear();
        self.layout_gen += 1;
        self.scroll_to = self.cursor_row;
    }

    /// After the text took a Tab, keeps egui from also moving the keyboard to a control.
    fn keep_tab(&self, ctx: &egui::Context, tab: bool) {
        if tab {
            ctx.memory_mut(|m| {
                m.move_focus(egui::FocusDirection::None);
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
        }
    }

    fn handle_keys(&mut self, ui: &Ui) {
        if !self.keys_enabled
            || widgets::typing(ui.ctx())
            || self.edit.is_some()
            || self.goto.is_some()
            || widgets::modal_open(ui.ctx())
            // An open menu takes the keys, Escape first of all: it closes only the menu.
            || egui::Popup::is_any_open(ui.ctx())
        {
            return;
        }
        let files = self.id.with("body");
        let before = widgets::start_focus(ui.ctx());
        let tab = ui.input(|i| i.key_pressed(Key::Tab));
        if tab {
            // Tab is for the text only while no control has the keyboard; from one, the files
            // included, it goes on to the next. So it does from a match find selected, leaving the text, which
            // Tab would otherwise indent over.
            if before.is_some() || self.on_found_match() {
                return;
            }
        } else if self.another_control_has_keys(ui.ctx()) {
            return;
        }
        if self.col_sel.is_some() && self.col_keys(ui) {
            self.keep_tab(ui.ctx(), tab);
            return;
        }
        if self.caret.is_some() && self.caret_keys(ui) {
            self.keep_tab(ui.ctx(), tab);
            return;
        }
        if tab
            && ui
                .ctx()
                .memory(|m| m.focused())
                .is_some_and(|id| id != files)
        {
            return;
        }
        let pasted = ui.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Paste(s) => Some(s.clone()),
                _ => None,
            })
        });
        if let Some(text) = pasted {
            self.paste(&text);
        }
        let cut = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Cut)));
        let delete = self.selection().is_some()
            && ui.input_mut(|i| {
                i.consume_key(Modifiers::NONE, Key::Delete)
                    | i.consume_key(Modifiers::NONE, Key::Backspace)
            });
        if cut || delete {
            let p = self.active_pane;
            if let Some((r0, r1)) = self.edit_rows().filter(|_| p < self.n()) {
                if cut {
                    if let Some(text) = self.selected_text(p) {
                        ui.ctx().copy_text(text);
                    }
                }
                self.delete_rows(p, r0, r1);
                self.sel_anchor = None;
            }
        }
        let pane_layout = &self.layout.panes[self.active_pane];
        let total = pane_layout.shared.len();
        if total == 0 {
            return;
        }
        let page = self.page_rows.max(1);
        let (cur, below) = match self.cursor_row.and_then(|r| self.row_span(r)) {
            Some((start, end)) => (
                pane_layout.boundaries.get(start),
                pane_layout.boundaries.get(end),
            ),
            None => {
                let v = (pane_layout.position(self.scroll) as usize).min(total - 1);
                (v, v)
            }
        };
        let mut target: Option<(usize, bool)> = None;
        let mut extend = false;
        let mut copy = false;
        ui.input_mut(|i| {
            copy = i.events.iter().any(|e| matches!(e, egui::Event::Copy));
            // Unshifted patterns also match with Shift held, so the Shift ones go first.
            for (key, fwd) in [
                (Key::ArrowDown, true),
                (Key::ArrowUp, false),
                (Key::PageDown, true),
                (Key::PageUp, false),
            ] {
                if i.consume_key(Modifiers::SHIFT, key) {
                    target = Some(match (key, fwd) {
                        (Key::ArrowDown, _) => (below, true),
                        (Key::ArrowUp, _) => (cur.saturating_sub(1), false),
                        (_, true) => (cur + page, true),
                        _ => (cur.saturating_sub(page), false),
                    });
                    extend = true;
                }
            }
            if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                target = Some((below, true));
            }
            if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                target = Some((cur.saturating_sub(1), false));
            }
            if i.consume_key(Modifiers::NONE, Key::PageDown) {
                target = Some((cur + page, true));
            }
            if i.consume_key(Modifiers::NONE, Key::PageUp) {
                target = Some((cur.saturating_sub(page), false));
            }
            if i.consume_key(Modifiers::COMMAND, Key::Home) {
                target = Some((0, true));
            }
            if i.consume_key(Modifiers::COMMAND, Key::End) {
                target = Some((total - 1, false));
            }
            if i.consume_key(Modifiers::NONE, Key::ArrowLeft) && self.active_pane > 0 {
                self.active_pane -= 1;
            }
            if i.consume_key(Modifiers::NONE, Key::ArrowRight)
                && self.active_pane + 1 < self.panes.len()
            {
                self.active_pane += 1;
            }
        });
        if copy {
            if let Some(text) = self.selected_text(self.active_pane) {
                ui.ctx().copy_text(text);
            }
        }
        if let Some(row) = target.and_then(|(v, fwd)| self.row_near(v, fwd)) {
            self.col_sel = None;
            self.sel_anchor = if extend {
                self.sel_anchor.or(self.cursor_row)
            } else {
                None
            };
            self.cursor_row = Some(row);
            self.scroll_to = Some(row);
            self.cur_block = self.diff.rows[row]
                .block()
                .filter(|&b| !self.diff.blocks[b].ignored);
        }
        if ui.input(|i| {
            i.modifiers.is_none() && (i.key_pressed(Key::F2) || i.key_pressed(Key::Enter))
        }) {
            if let Some(r) = self.cursor_row.filter(|&r| r < self.diff.rows.len()) {
                let p = self.active_pane;
                if self.table_mode {
                    self.begin_edit(r, p);
                } else {
                    // The caret goes to the end of the row's line, ready for typing.
                    let pos = match self.diff.rows[r].line(p) {
                        Some(l) => (l, self.panes[p].doc.lines[l].len()),
                        None => (self.insert_index(p, r), 0),
                    };
                    self.place_caret(p, pos, false);
                }
            }
        }
    }

    /// The keys of a column selection: typing, Backspace, Delete, Copy, Cut and Paste edit it,
    /// and Escape ends it. Returns true when the frame's keys were taken.
    fn col_keys(&mut self, ui: &Ui) -> bool {
        let mut typed = String::new();
        let mut paste = None;
        let (mut copy, mut cut) = (false, false);
        let (mut back, mut del, mut escape) = (false, false, false);
        ui.input_mut(|i| {
            for e in &i.events {
                match e {
                    egui::Event::Text(t) => typed.push_str(t),
                    egui::Event::Paste(t) => paste = Some(t.clone()),
                    egui::Event::Copy => copy = true,
                    egui::Event::Cut => cut = true,
                    _ => {}
                }
            }
            back = i.consume_key(Modifiers::NONE, Key::Backspace);
            del = i.consume_key(Modifiers::NONE, Key::Delete);
            escape = i.consume_key(Modifiers::NONE, Key::Escape);
        });
        if escape {
            self.col_sel = None;
            return true;
        }
        if copy || cut {
            if let Some(text) = self.col_text() {
                ui.ctx().copy_text(text);
            }
        }
        if let Some(text) = paste {
            let (lines, ..) = text::split_lines(&text);
            if !lines.is_empty() {
                self.col_replace(&lines);
            }
        } else if !typed.is_empty() {
            self.col_replace(&[typed]);
        } else if cut || back || del {
            if cut || !self.col().is_some_and(|s| s.cols().is_empty()) {
                self.col_replace(&[]);
            } else {
                self.col_delete(del);
            }
        } else {
            return false;
        }
        true
    }

    /// The cursor row of every side one above the other, wrapped to the full width.
    fn line_detail(&mut self, ui: &Ui, rect: Rect, cfg: &Config, c: &Colors) {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, c.ui.frame_background);
        painter.line_segment(
            [rect.left_top(), rect.right_top()],
            Stroke::new(1.0_f32, c.ui.border),
        );
        let Some(r) = self.cursor_row.filter(|&r| r < self.diff.rows.len()) else {
            return;
        };
        self.ensure_inline(r);
        let n = self.n();
        let font = FontId::monospace(cfg.code_px());
        let label_w = 70.0;
        let slot_h = (rect.height() - 6.0) / n as f32;
        let row = self.diff.rows[r];
        let sel = row.block().is_some() && row.block() == self.cur_block;
        let inline_bg = if sel {
            c.changed_text_current
        } else {
            c.changed_text
        };
        for p in 0..n {
            let slot = Rect::from_min_size(
                pos2(rect.left(), rect.top() + 3.0 + p as f32 * slot_h),
                vec2(rect.width(), slot_h),
            )
            .shrink2(vec2(6.0, 2.0));
            if let Some(bg) = self.row_bg(r, p, c) {
                painter.rect_filled(slot, theme::radius::XS, bg);
            }
            let label = match row.line(p) {
                Some(l) => format!("{} {}", self.side(p), l + 1),
                None => self.side(p).to_string(),
            };
            painter.text(
                slot.left_top() + vec2(4.0, 1.0),
                Align2::LEFT_TOP,
                label,
                FontId::proportional(cfg.code_px() - 1.0),
                c.gutter_text,
            );
            let Some(l) = row.line(p) else { continue };
            let line = &self.panes[p].doc.lines[l];
            let inline = self
                .inline_cache
                .get(&r)
                .map(|v| v[p].as_slice())
                .unwrap_or(&[]);
            let mut job = Self::line_job(
                line,
                None,
                inline,
                &[],
                (&[], Color32::TRANSPARENT),
                inline_bg,
                c.search_match,
                c.text,
                &font,
                cfg.tab_size,
                cfg.show_whitespace,
            );
            job.wrap.max_width = slot.width() - label_w - 4.0;
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            painter.with_clip_rect(slot).galley(
                slot.left_top() + vec2(label_w, 1.0),
                galley,
                c.text,
            );
        }
    }

    /// The dialog editing a bookmark's comment.
    fn note_window(&mut self, ui: &Ui) {
        let Some((p, l, mut text, focus)) = self.note_edit.take() else {
            return;
        };
        let mut open = !ui.input(|i| i.key_pressed(Key::Escape));
        let mut done = false;
        let mut cancel = false;
        widgets::modal(ui.ctx(), self.id.with("bookmark_comment")).show(ui.ctx(), |ui| {
            widgets::fixed_dialog(ui, widgets::dialog_size::COMPACT);
            if widgets::dialog_title(ui, tr("dlg.bookmark_comment")) {
                open = false;
            }
            widgets::dialog_hint(
                ui,
                &format!("{} {} {}", self.side(p), tr("label.line"), l + 1),
            );
            let r = ui.add(
                egui::TextEdit::multiline(&mut text)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY),
            );
            if focus {
                r.request_focus();
            }
            widgets::dialog_footer(ui, |ui| {
                done = widgets::primary_button(ui, tr("btn.ok")).clicked();
                cancel = widgets::secondary_button(ui, tr("btn.cancel")).clicked();
            });
        });
        if done {
            if l < self.panes[p].doc.lines.len() {
                self.bookmarks[p].insert(l, text.trim().to_string());
            }
        } else if open && !cancel {
            self.note_edit = Some((p, l, text, false));
        }
    }

    /// The rows matched by key, when the table view shows them.
    fn keyed(&self) -> Option<&TableDiff> {
        match self.table.keyed.as_deref() {
            Some(Ok(d)) if self.table_mode => Some(d),
            _ => None,
        }
    }

    /// Whether the table rows wait for a background match by key, so no rows can be copied or
    /// stepped through yet.
    fn matching(&self) -> bool {
        self.table_mode && self.table.job.is_some()
    }

    /// Matches the records of the two sides by the key columns of [`Self::table_match`]: at
    /// once, or for large tables in the background, selecting `selected` again when it ends.
    fn match_table_by_key(&mut self, selected: Option<[Option<usize>; 3]>) {
        let (Some(Ok(a)), Some(Ok(b))) = (self.table.docs.first(), self.table.docs.get(1)) else {
            return;
        };
        let (a, b) = (a.clone(), b.clone());
        let limit = self.table.background_at.unwrap_or(BACKGROUND_RECORDS);
        if a.records.len() + b.records.len() <= limit {
            let result = match_records(&a, &b, &self.table_match, &self.opts, &|_| false);
            self.show_keyed(result);
            return;
        }
        let (m, opts) = (self.table_match.clone(), self.opts.clone());
        self.table.job = Some(super::analysis::Task::start(move |cancel, progress| {
            let stop = |done: usize| {
                progress.store(done, std::sync::atomic::Ordering::Relaxed);
                cancel.load(std::sync::atomic::Ordering::Relaxed)
            };
            Ok(match_records(&a, &b, &m, &opts, &stop))
        }));
        self.table.restore = selected;
        self.table.diff = DiffResult::default();
    }

    /// Ends a background match by key that has finished.
    fn poll_table_job(&mut self) {
        let Some(job) = self.table.job.as_mut() else {
            return;
        };
        let cancelled = job.cancel.clone();
        let Some(result) = job.poll() else {
            return;
        };
        self.table.job = None;
        let problem = if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            table_match::Problem::Cancelled
        } else {
            table_match::Problem::Failed
        };
        self.show_keyed(result.unwrap_or(Err(problem)));
        if !matches!(self.table.keyed.as_deref(), Some(Ok(_))) {
            self.table_by_position();
        }
        let restore = self.table.restore.take();
        self.select_table_lines(restore);
        self.apply_pending_table_location();
    }

    /// Applies a deferred Goto table row once `table.diff.rows` is populated.
    fn apply_pending_table_location(&mut self) {
        let Some(row) = self.table.pending_location_row else {
            return;
        };
        if self.table.diff.rows.is_empty() {
            return;
        }
        let key = self.table.pending_location_key.take();
        self.table.pending_location_row = None;
        let resolved = match key.as_deref() {
            Some(k) => self.find_table_row_by_key(k),
            None => (row < self.table.diff.rows.len()).then_some(row),
        };
        match resolved {
            Some(resolved) => {
                self.select_table_row(
                    resolved,
                    self.active_pane.min(self.n().saturating_sub(1)),
                    0,
                );
            }
            None => self.status = tr("msg.change_location_stale").to_string(),
        }
    }

    /// Fingerprint of a table alignment row for shareable locations (side line indexes).
    fn table_row_key(&self, row: usize) -> Option<String> {
        let aligned = self.table.diff.rows.get(row)?;
        let parts: Vec<String> = (0..self.n())
            .map(|p| {
                aligned
                    .line(p)
                    .map(|line| line.to_string())
                    .unwrap_or_else(|| "-".into())
            })
            .collect();
        Some(parts.join("|"))
    }

    fn find_table_row_by_key(&self, key: &str) -> Option<usize> {
        (0..self.table.diff.rows.len()).find(|&r| self.table_row_key(r).as_deref() == Some(key))
    }

    /// Shows the rows matched by key, or keeps why they could not be.
    fn show_keyed(&mut self, mut result: Result<TableDiff, table_match::Problem>) {
        if let Ok(d) = &mut result {
            // Blank merge continuations have no key to match.
            let mut empty_merge_keys = [0; 2];
            for row in d.rows.iter_mut().filter(|r| r.state == RowState::Ambiguous) {
                let mut only_merge_rows = true;
                for (p, count) in empty_merge_keys.iter_mut().enumerate() {
                    if let Some(record) = row.records[p] {
                        let blank = self.panes[p].doc.sheet_merges.extends_to(record)
                            && self.table.docs[p].as_ref().is_ok_and(|table| {
                                table.records[record].cells.iter().all(String::is_empty)
                            });
                        *count += usize::from(blank);
                        only_merge_rows &= blank;
                    }
                }
                if only_merge_rows {
                    row.state = RowState::Identical;
                    row.changed = Default::default();
                    d.counts.ambiguous -= 1;
                    d.counts.identical += 1;
                }
            }
            d.warnings.retain_mut(|warning| {
                if let table_match::Warning::EmptyKeys { side, records } = warning {
                    *records = records.saturating_sub(empty_merge_keys[*side]);
                    *records != 0
                } else {
                    true
                }
            });
            let mut blocks = Vec::new();
            let rows = d
                .rows
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    let block = r.differs(d.ignore_order).then(|| {
                        let range = |x: Option<usize>| x.map_or(0..0, |x| x..x + 1);
                        blocks.push(diff::Block {
                            ranges: [range(r.records[0]), range(r.records[1]), 0..0],
                            kind: BlockKind::Diff,
                            ignored: false,
                            first_row: i,
                            rows: 1,
                        });
                        blocks.len() - 1
                    });
                    diff::Row::new([r.records[0], r.records[1], None], block)
                })
                .collect();
            self.table.diff = DiffResult {
                panes: 2,
                rows,
                blocks,
                moved: Default::default(),
            };
        }
        self.table.keyed = Some(Box::new(result));
        self.table.sheets = None;
        self.table.changed_columns = None;
    }

    /// Aligns the records of the sides by position, as text lines are.
    fn table_by_position(&mut self) {
        let mut keys: Vec<Vec<String>> = self
            .table
            .docs
            .iter()
            .filter_map(|t| t.as_ref().ok())
            .map(|t| t.keys(self.opts.ignore_eol))
            .collect();
        let has_merges = self.panes.iter().any(|p| !p.doc.sheet_merges.is_empty());
        self.table.diff = match self.sheet_ranges() {
            Some(sheets) => {
                if has_merges {
                    // Match the empty separator with the other separator, even when one sheet
                    // has additional empty rows to show the rest of a vertical merge.
                    for (keys, ranges) in keys.iter_mut().zip(&sheets) {
                        for (_, records) in ranges {
                            if records.len() > 1 && keys[records.end - 1] == r#"[""]"# {
                                keys[records.end - 1] = "\0".into();
                            }
                        }
                    }
                }
                diff_by_sheet(&keys, &sheets, &self.opts)
            }
            None => diff::compute_with(
                &keys.iter().map(Vec::as_slice).collect::<Vec<_>>(),
                &self.opts,
                None,
            ),
        };
        if has_merges {
            for b in 0..self.table.diff.blocks.len() {
                let block = &self.table.diff.blocks[b];
                let rows = block.first_row..block.first_row + block.rows;
                if !block.ignored && rows.into_iter().all(|i| self.merge_only_row(i)) {
                    self.table.diff.blocks[b].ignored = true;
                }
            }
        }
        self.table.sheets = None;
        self.table.changed_columns = None;
    }

    /// Selects the row holding one of the record `lines`, or none.
    fn select_table_lines(&mut self, lines: Option<[Option<usize>; 3]>) {
        self.table.selected =
            lines.and_then(|lines| {
                self.table.diff.rows.iter().position(|r| {
                    (0..self.n()).any(|p| lines[p].is_some() && r.line(p) == lines[p])
                })
            });
    }

    /// The rows matched by key that are differences.
    fn keyed_differences(&self) -> Option<Vec<usize>> {
        let d = self.keyed()?;
        Some(
            (0..d.rows.len())
                .filter(|&i| d.rows[i].differs(d.ignore_order))
                .collect(),
        )
    }

    /// Positional workbooks can have different raw text and displayed cell values.
    fn positional_merge_table(&self) -> bool {
        self.table_mode
            && self.table_delim.is_some()
            && self.panes.iter().any(|p| !p.doc.sheet_merges.is_empty())
            && self.table.docs.iter().all(Result::is_ok)
    }

    fn table_difference_blocks(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        self.table
            .diff
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(index, block)| (!block.ignored).then_some(index))
    }

    fn current_table_block(&self) -> Option<usize> {
        self.table.diff.rows.get(self.table_cursor()?)?.block()
    }

    fn select_table_difference(&mut self, block: usize) {
        let b = &self.table.diff.blocks[block];
        let row = (b.first_row..b.first_row + b.rows)
            .find(|&row| !self.merge_only_row(row))
            .unwrap_or(b.first_row);
        let aligned = self.table.diff.rows[row];
        let pane = std::iter::once(self.active_pane)
            .chain(0..self.n())
            .find(|&p| aligned.line(p).is_some())
            .unwrap_or(self.active_pane);
        self.select_table_row(row, pane, self.table.column);
        self.scroll_to = None;
        self.table.scroll_to_row = Some(row);
    }

    fn step_table_difference(&mut self, forward: bool) -> bool {
        let row = self.table_cursor();
        let current = self.current_table_block();
        let found = if forward {
            self.table_difference_blocks()
                .find(|&b| row.is_none_or(|r| self.table.diff.blocks[b].first_row > r))
        } else {
            self.table_difference_blocks().rev().find(|&b| {
                Some(b) != current && row.is_none_or(|r| self.table.diff.blocks[b].first_row < r)
            })
        };
        if let Some(block) = found {
            self.select_table_difference(block);
        }
        found.is_some()
    }

    /// Selects row `row` of the rows matched by key, on a side that has its record, at its
    /// first changed column.
    fn select_keyed_row(&mut self, row: usize) {
        let Some(r) = self.keyed().and_then(|d| d.rows.get(row)) else {
            return;
        };
        let active = self.active_pane.min(1);
        let pane = if r.records[active].is_some() {
            active
        } else {
            usize::from(r.records[0].is_none())
        };
        let column = r.changed[pane]
            .first()
            .copied()
            .unwrap_or(self.table.column);
        self.select_table_row(row, pane, column);
    }

    /// Next or previous difference of the rows matched by key; `None` when rows are not
    /// matched by key.
    fn step_keyed(&mut self, forward: bool) -> Option<bool> {
        let rows = self.keyed_differences()?;
        let cur = self.table.selected;
        let found = if forward {
            rows.into_iter().find(|&r| cur.is_none_or(|c| r > c))
        } else {
            rows.into_iter().rev().find(|&r| cur.is_none_or(|c| r < c))
        };
        if let Some(r) = found {
            self.select_keyed_row(r);
        }
        Some(found.is_some())
    }

    /// Copies row `row` of the rows matched by key from side `from` to side `to`: the changed
    /// cells of a record both sides have, the record only `from` has, or removes the record
    /// only `to` has. Records with an ambiguous key are not copied.
    fn copy_keyed_row(&mut self, row: usize, from: usize, to: usize) {
        let Some(d) = self.keyed() else { return };
        let Some(r) = d.rows.get(row).cloned() else {
            return;
        };
        if r.state == RowState::Ambiguous {
            self.status = tr("table.ambiguous_copy").into();
            return;
        }
        if !r.differs(true) || from == to || !self.writable(to) {
            return;
        }
        let d = self.keyed().unwrap();
        let (Some(Ok(src)), Some(Ok(dst))) = (self.table.docs.get(from), self.table.docs.get(to))
        else {
            return;
        };
        // Whole records keep their cells in place only when columns pair by position.
        let in_place = d
            .columns
            .iter()
            .all(|c| c[0].is_none() || c[1].is_none() || c[0] == c[1]);
        let eol = self.panes[to].doc.eol.as_str();
        let result = match (r.records[from], r.records[to]) {
            (Some(s), Some(t)) => match copy_record_cells(d, &r, (src, s, from), (dst, t, to)) {
                Some(source) => Ok(source),
                None if in_place => Ok(dst.copy_lines(
                    dst.records[t].lines.clone(),
                    src,
                    src.records[s].lines.clone(),
                    eol,
                )),
                None => Err(tr("table.copy_columns_differ").to_string()),
            },
            (Some(s), None) if in_place => {
                let at = d.rows[..row]
                    .iter()
                    .rev()
                    .find_map(|x| x.records[to])
                    .map_or(0, |t| dst.records[t].lines.end);
                Ok(dst.copy_lines(at..at, src, src.records[s].lines.clone(), eol))
            }
            (Some(_), None) => Err(tr("table.copy_columns_differ").to_string()),
            (None, Some(t)) => Ok(dst.copy_lines(dst.records[t].lines.clone(), src, 0..0, eol)),
            (None, None) => return,
        };
        let removed = r.records[from].is_none();
        match result.and_then(|source| self.replace_table_source(to, source)) {
            Ok(()) => {
                // The rows after a removed record move up into its place.
                if removed {
                    self.table.selected = row.checked_sub(1);
                }
                self.step_keyed(true);
            }
            Err(error) => self.status = error,
        }
    }

    /// Whether table row `row` holds raw row `raw` on side `pane`.
    fn holds(&self, row: &diff::Row, raw: &diff::Row, pane: usize) -> bool {
        match (row.line(pane), raw.line(pane)) {
            (Some(record), Some(line)) => self.table.docs[pane]
                .as_ref()
                .is_ok_and(|table| table.records[record].lines.contains(&line)),
            _ => false,
        }
    }

    /// The table row holding raw row `raw_row`, preferring the record of side `pane`.
    fn table_row_at(&self, raw_row: usize, pane: usize) -> Option<usize> {
        let raw = self.diff.rows.get(raw_row)?;
        let rows = &self.table.diff.rows;
        rows.iter()
            .position(|row| self.holds(row, raw, pane))
            .or_else(|| {
                rows.iter()
                    .position(|row| (0..self.n()).any(|p| self.holds(row, raw, p)))
            })
    }

    /// The columns of the table view from left to right, each the column `.1` of pane `.0`:
    /// the columns that are compared with each other stand side by side.
    fn table_columns(&self) -> Vec<(usize, usize)> {
        if let Some(d) = self.keyed() {
            let mut columns: Vec<_> = d
                .columns
                .iter()
                .flat_map(|pair| (0..2).filter_map(move |p| pair[p].map(|column| (p, column))))
                .collect();
            let widths = [0, 1].map(|p| self.panes[p].doc.sheet_merges.width(None));
            if widths == [0, 0] {
                return columns;
            }
            let present: HashSet<_> = columns.iter().copied().collect();
            columns.extend(
                (0..widths[0].max(widths[1]))
                    .flat_map(|k| (0..2).map(move |p| (p, k)))
                    .filter(|&(p, k)| k < widths[p] && !present.contains(&(p, k))),
            );
            return columns;
        }
        let n = self.n();
        let columns = self
            .table
            .docs
            .iter()
            .filter_map(|t| t.as_ref().ok())
            .flat_map(|t| &t.records)
            .map(|r| r.cells.len())
            .chain(self.panes.iter().map(|p| p.doc.sheet_merges.width(None)))
            .max()
            .unwrap_or(1)
            .max(1);
        (0..columns)
            .flat_map(|column| (0..n).map(move |p| (p, column)))
            .collect()
    }

    fn table_cursor(&self) -> Option<usize> {
        if let Some(row) = self.table.selected.filter(|&index| {
            self.table.diff.rows.get(index).is_some_and(|row| {
                self.keyed().is_some()
                    || (self.cursor_row.is_none() && self.table_padding_row(row))
                    || (self.positional_merge_table()
                        && self
                            .cursor_row
                            .and_then(|r| self.diff.rows.get(r))
                            .is_some_and(|raw| (0..self.n()).any(|p| self.holds(row, raw, p))))
            })
        }) {
            return Some(row);
        }
        self.table_row_at(self.cursor_row?, self.active_pane)
    }

    fn table_padding_row(&self, row: &diff::Row) -> bool {
        (0..self.n()).any(|p| {
            row.line(p)
                .is_some_and(|r| self.panes[p].doc.sheet_merges.is_padding(r))
        })
    }

    /// Pick an actual changed physical line within the record, even when its opening
    /// line is unchanged. Prefer the current pane, then use another side for gaps.
    fn select_table_row(&mut self, row: usize, pane: usize, column: usize) {
        let Some(aligned) = self.table.diff.rows.get(row) else {
            return;
        };
        self.table.selected = Some(row);
        let contains = |raw: &diff::Row, side: usize| match (aligned.line(side), raw.line(side)) {
            (Some(record), Some(line)) => self.table.docs[side]
                .as_ref()
                .is_ok_and(|table| table.records[record].lines.contains(&line)),
            _ => false,
        };
        let significant =
            |raw: &diff::Row| raw.block().is_some_and(|b| !self.diff.blocks[b].ignored);
        let rows = &self.diff.rows;
        let found = rows
            .iter()
            .position(|r| contains(r, pane) && significant(r))
            .or_else(|| {
                rows.iter()
                    .position(|r| significant(r) && (0..self.n()).any(|p| contains(r, p)))
            })
            .or_else(|| rows.iter().position(|r| contains(r, pane)))
            .or_else(|| {
                rows.iter()
                    .position(|r| (0..self.n()).any(|p| contains(r, p)))
            });
        if let Some(raw) = found {
            self.active_pane = pane;
            self.table.column = column;
            self.cursor_row = Some(raw);
            self.scroll_to = Some(raw);
            self.table.scroll_to_row = None;
            self.cur_block = rows[raw].block().filter(|&b| !self.diff.blocks[b].ignored);
            self.sel_anchor = None;
        } else if self.table_padding_row(aligned) {
            self.active_pane = pane;
            self.table.column = column;
            self.cursor_row = None;
            self.scroll_to = None;
            self.table.scroll_to_row = Some(row);
            self.cur_block = None;
            self.sel_anchor = None;
        }
    }

    fn handle_table_keys(&mut self, ui: &Ui) {
        if !self.keys_enabled
            || self.another_control_has_keys(ui.ctx())
            || self.table.edit.is_some()
            || self.goto.is_some()
            || widgets::modal_open(ui.ctx())
            || self.table.diff.rows.is_empty()
        {
            return;
        }
        // The arrow keys move through the rows and columns listed.
        self.note_sheets();
        let rows = self.table_rows();
        if rows.is_empty() {
            return;
        }
        let current = self.table_cursor().unwrap_or(rows[0]);
        // From a row that is not listed, a step down goes to the first listed row after it.
        let here = rows.partition_point(|&r| r < current);
        let listed = rows.get(here) == Some(&current);
        let step = |by: isize| {
            let by = if listed || by < 0 { by } else { by - 1 };
            rows[here.saturating_add_signed(by).min(rows.len() - 1)]
        };
        let (mut target, mut pane, mut column) = (current, self.active_pane, self.table.column);
        let page = self.page_rows as isize;
        let mut navigate = false;
        let mut edit = false;
        let shown = self.shown_columns();
        ui.input_mut(|input| {
            for (key, next) in [
                (Key::ArrowDown, step(1)),
                (Key::ArrowUp, step(-1)),
                (Key::PageDown, step(page)),
                (Key::PageUp, step(-page)),
            ] {
                if input.consume_key(Modifiers::NONE, key) {
                    target = next;
                    navigate = true;
                }
            }
            if input.consume_key(Modifiers::COMMAND, Key::Home) {
                target = rows[0];
                navigate = true;
            }
            if input.consume_key(Modifiers::COMMAND, Key::End) {
                target = rows[rows.len() - 1];
                navigate = true;
            }
            let at = shown.iter().position(|&cell| cell == (pane, column));
            if input.consume_key(Modifiers::NONE, Key::ArrowRight) {
                if let Some(&cell) = at.map_or(shown.first(), |i| shown.get(i + 1)) {
                    (pane, column) = cell;
                }
                navigate = true;
            }
            if input.consume_key(Modifiers::NONE, Key::ArrowLeft) {
                if let Some(&cell) = at.and_then(|i| i.checked_sub(1)).and_then(|i| shown.get(i)) {
                    (pane, column) = cell;
                }
                navigate = true;
            }
            edit = input.consume_key(Modifiers::NONE, Key::F2)
                || input.consume_key(Modifiers::NONE, Key::Enter);
        });
        if navigate {
            self.select_table_row(target, pane, column);
        }
        let Some(record) = self.table.diff.rows[target].line(pane) else {
            return;
        };
        if edit {
            self.begin_cell_edit(pane, record, column);
        }
        if let Some(value) = self.table.docs[pane]
            .as_ref()
            .ok()
            .and_then(|t| t.records[record].cells.get(column))
        {
            if ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
                ui.ctx().copy_text(value.clone());
            }
        }
        let pasted = ui.input(|i| {
            i.events.iter().find_map(|e| {
                if let egui::Event::Paste(value) = e {
                    Some(value.clone())
                } else {
                    None
                }
            })
        });
        if let Some(value) = pasted {
            self.begin_cell_edit(pane, record, column);
            if let Some(mut edit) = self.table.edit.take() {
                edit.value = value;
                if let Err(error) = self.apply_cell_edit(&edit) {
                    self.status = error;
                }
            }
        }
    }

    fn begin_cell_edit(&mut self, pane: usize, record: usize, column: usize) {
        if !self.writable(pane) {
            return;
        }
        let Some(table) = self.table.docs.get(pane).and_then(|t| t.as_ref().ok()) else {
            return;
        };
        // A cell past the end of a short record is empty, and editing it lengthens the record;
        // a blank row added only to show a merge has no fields to edit.
        let Some(value) = table
            .records
            .get(record)
            .filter(|r| !r.cells.is_empty())
            .map(|r| r.cells.get(column).cloned().unwrap_or_default())
        else {
            return;
        };
        self.table.edit = Some(CellEdit {
            pane,
            record,
            column,
            value,
            source: table.source.clone(),
            focus: true,
        });
    }

    fn apply_cell_edit(&mut self, edit: &CellEdit) -> Result<(), String> {
        if !self.writable(edit.pane) {
            return Err(tr("msg.readonly").into());
        }
        if table::source(&self.panes[edit.pane].doc) != edit.source {
            return Err(tr("table.stale").into());
        }
        let delim = self.pane_delim(edit.pane).ok_or("No table delimiter")?;
        let table = table::Table::parse(edit.source.clone(), delim)?;
        let source = table.replace_cell(edit.record, edit.column, &edit.value, delim)?;
        if source == edit.source {
            return Ok(());
        }
        self.replace_table_source(edit.pane, source)
    }

    /// What separates the fields of pane `pane`'s records: its own delimiter, as a `.tsv` and a
    /// `.csv` compared with each other each keep theirs.
    fn pane_delim(&self, pane: usize) -> Option<char> {
        self.table_delim?;
        self.table_delims.get(pane).copied().or(self.table_delim)
    }

    /// Works out [`Self::table_delims`] for the panes whose file it is not known for yet. A
    /// pane keeps the delimiter its file was opened with, so that editing the first line, such
    /// as a column name with a comma in it, never reads the whole file another way.
    fn update_table_delims(&mut self) {
        let Some(fallback) = self.table_delim else {
            self.table_delims.clear();
            self.table_delim_paths.clear();
            return;
        };
        let n = self.panes.len();
        self.table_delims.truncate(n);
        self.table_delim_paths.truncate(n);
        for (i, pane) in self.panes.iter().enumerate() {
            let path = pane.doc.path.clone();
            if self.table_delim_paths.get(i) == Some(&path) {
                continue;
            }
            let d = table::delimiter_of_doc(&pane.doc, &self.opts).unwrap_or(fallback);
            if i < self.table_delims.len() {
                (self.table_delims[i], self.table_delim_paths[i]) = (d, path);
            } else {
                self.table_delims.push(d);
                self.table_delim_paths.push(path);
            }
        }
    }

    fn replace_table_source(&mut self, pane: usize, source: String) -> Result<(), String> {
        table::Table::parse(
            source.clone(),
            self.pane_delim(pane).ok_or("No table delimiter")?,
        )?;
        self.replace_source(pane, source);
        Ok(())
    }

    /// Replaces the text of pane `pane` as one undoable edit, keeping its line breaks where its
    /// lines stay.
    fn replace_source(&mut self, pane: usize, source: String) {
        if source == table::source(&self.panes[pane].doc) {
            return;
        }
        self.push_undo();
        self.undo.last_mut().unwrap().formats[pane] = Some(format_of(&self.panes[pane].doc));
        let parsed = TextDoc::from_text(None, &source);
        let doc = &mut self.panes[pane].doc;
        doc.lines = parsed.lines;
        doc.eol = parsed.eol;
        doc.final_newline = parsed.final_newline;
        doc.mixed_eol = parsed.mixed_eol;
        doc.original_eols = parsed.original_eols;
        doc.preserve_eols = true;
        self.mark_changed(&[pane]);
    }

    fn copy_cell(&mut self, row: usize, column: usize, from: usize, to: usize) {
        let Some(aligned) = self.table.diff.rows.get(row) else {
            return;
        };
        let (Some(src), Some(dst)) = (aligned.line(from), aligned.line(to)) else {
            return;
        };
        let target = match self.keyed().and_then(|d| Some((d, d.rows.get(row)?))) {
            Some((_, m)) if m.state == RowState::Ambiguous => {
                self.status = tr("table.ambiguous_copy").into();
                return;
            }
            Some((d, _)) => d.paired_column(from, column, to),
            None => Some(column),
        };
        let Some(target) = target else {
            self.status = tr("table.copy_columns_differ").into();
            return;
        };
        let (Ok(a), Ok(b)) = (&self.table.docs[from], &self.table.docs[to]) else {
            return;
        };
        let Some(value) = a.records[src].cells.get(column) else {
            return;
        };
        let edit = CellEdit {
            pane: to,
            record: dst,
            column: target,
            value: value.clone(),
            source: b.source.clone(),
            focus: false,
        };
        if let Err(error) = self.apply_cell_edit(&edit) {
            self.status = error;
        }
    }

    fn cell_window(&mut self, ui: &Ui) {
        let Some(mut edit) = self.table.edit.take() else {
            return;
        };
        let mut open = !ui.input(|i| i.key_pressed(Key::Escape));
        let mut apply = false;
        let mut cancel = false;
        widgets::fixed_dialog_window(ui.ctx(), tr("table.edit_cell"), widgets::dialog_size::SMALL)
            .id(self.id.with("cell_edit"))
            .show(ui.ctx(), |ui| {
                if widgets::dialog_title(ui, tr("table.edit_cell")) {
                    open = false;
                }
                ui.label(format!(
                    "{} · {} {} · {} {}",
                    self.panes[edit.pane].doc.title(),
                    tr("table.record"),
                    edit.record + 1,
                    tr("table.column"),
                    edit.column + 1
                ));
                let response = ui.add(
                    egui::TextEdit::multiline(&mut edit.value)
                        .desired_rows(5)
                        .desired_width(widgets::dialog_size::SMALL),
                );
                if edit.focus {
                    response.request_focus();
                    edit.focus = false;
                }
                widgets::dialog_footer(ui, |ui| {
                    apply = widgets::primary_button(ui, tr("btn.ok")).clicked();
                    cancel = widgets::secondary_button(ui, tr("btn.cancel")).clicked();
                });
            });
        if apply {
            if let Err(error) = self.apply_cell_edit(&edit) {
                self.status = error;
            }
        } else if open && !cancel {
            self.table.edit = Some(edit);
        }
    }

    /// Record-aware rendering leaves the raw text diff intact for reports and ordinary merges.
    /// Matches records as `m` says, keeping the tolerance field in step.
    pub fn set_table_match(&mut self, m: TableMatch) {
        self.table.tolerance = tolerance_text(&m);
        if m != self.table_match {
            self.table_match = m;
            self.rediff();
        }
    }

    pub fn take_sheet_request(&mut self, cfg: &Config) -> Option<TextView> {
        let docs = *self.sheet_request.take()?;
        let mut view = TextView::new(Vec::from(docs), cfg);
        view.table_delim = Some(',');
        view.table_mode = true;
        view.set_rules(self.rules.clone());
        view.frozen_options = self.frozen_options.clone();
        view.opts = self.opts.clone();
        view.rediff();
        let header = |side: usize| -> Option<&[String]> {
            Some(
                &view
                    .table
                    .docs
                    .get(side)?
                    .as_ref()
                    .ok()?
                    .records
                    .first()?
                    .cells,
            )
        };
        let shared_key = header(0).zip(header(1)).and_then(|(left, right)| {
            let counts = [left, right].map(|cells| {
                let mut counts = HashMap::new();
                for cell in cells {
                    *counts.entry(cell.trim()).or_insert(0usize) += 1;
                }
                counts
            });
            left.iter()
                .map(|name| name.trim())
                .find(|name| {
                    !name.is_empty() && counts.iter().all(|side| side.get(name) == Some(&1))
                })
                .map(str::to_owned)
        });
        if let Some(key) = shared_key {
            view.set_table_match(TableMatch {
                header: true,
                keys: vec![KeyColumn::Name(key)],
                columns: table_match::ColumnPolicy::Name,
                ..Default::default()
            });
        }
        Some(view)
    }

    /// Offers to match by key when the rows, matched by position, mostly differ though a column
    /// tells the records apart.
    fn reorder_hint_bar(&mut self, ui: &mut Ui, names: &[String]) {
        if self.table_match.by_key() || self.table.job.is_some() {
            return;
        }
        if self.table.hint.is_none() {
            let rows = &self.table.diff.rows;
            let differing = rows
                .iter()
                .filter(|r| {
                    r.block()
                        .is_some_and(|b| !self.table.diff.blocks[b].ignored)
                })
                .count();
            self.table.hint = Some(match (self.table.docs.first(), self.table.docs.get(1)) {
                (Some(Ok(a)), Some(Ok(b)))
                    if differing * 2 >= rows.len().max(1)
                        && a.records.len() + b.records.len() <= BACKGROUND_RECORDS =>
                {
                    reorder_hint(a, b, &self.table_match)
                }
                _ => None,
            });
        }
        let Some(Some(m)) = &self.table.hint else {
            return;
        };
        let column = m
            .keys
            .first()
            .map_or_else(String::new, |k| key_label(k, names));
        let (mut apply, mut dismiss) = (false, false);
        ui.horizontal_wrapped(|ui| {
            ui.label(trf("table.hint_reordered", &[("column", column.clone())]));
            apply = widgets::bar_secondary_button(
                ui,
                &trf("table.hint_match", &[("column", column.clone())]),
            )
            .clicked();
            dismiss = widgets::bar_secondary_button(ui, tr("table.hint_dismiss")).clicked();
        });
        if apply {
            let m = m.clone();
            // Without the header, as the first row did not read as one: the table says so.
            self.table.header_note = !m.header;
            self.set_table_match(m);
        } else if dismiss {
            self.table.hint = Some(None);
        }
    }

    /// The margins and row gaps of a bar above the table, and its controls one height, as a
    /// toolbar's are: a combo box and a menu button would otherwise each take their own.
    fn table_bar_frame(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(theme::space::MD, theme::space::XS))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = theme::space::SM as f32;
                ui.spacing_mut().interact_size.y = 28.0;
                widgets::secondary_controls(ui);
                add(ui);
            });
    }

    /// Makes column `column` of the left table the key, adds it to the keys or takes it out
    /// of them, from the menu of its heading or of a heading compared with it: keys are named
    /// by the left table, as the matching menu names them. On the next frame, as the menus'
    /// changes are.
    fn key_from_column(&mut self, column: usize, action: KeyAction) {
        let mut m = self.table_match.clone();
        let header = if m.by_key() {
            m.header
        } else {
            self.header_guess()
        };
        let (names, right) = (self.first_row(0), self.first_row(1));
        let key = shared_key(&names, &right, column, header);
        let is_key = |k: &KeyColumn| key_place(&names, k) == Some(column);
        match action {
            KeyAction::Use => {
                self.table.header_note |= !m.by_key() && !header;
                m.header = header;
                m.keys = vec![key];
            }
            KeyAction::Add if !m.keys.iter().any(is_key) => m.keys.push(key),
            KeyAction::Remove if m.keys.len() > 1 => m.keys.retain(|k| !is_key(k)),
            _ => {}
        }
        if m != self.table_match {
            self.table.pending_match = Some(m);
        }
    }

    /// Whether the first row of the two tables reads as their header, for matching by key
    /// before it is told.
    fn header_guess(&self) -> bool {
        if let Some(guess) = self.table.header_guess.get() {
            return guess;
        }
        let guess = match (self.table.docs.first(), self.table.docs.get(1)) {
            (Some(Ok(a)), Some(Ok(b))) => first_row_is_header(a, b),
            _ => true,
        };
        self.table.header_guess.set(Some(guess));
        guess
    }

    /// The cells of the first row of pane `p`'s table, trimmed.
    fn first_row(&self, p: usize) -> Vec<String> {
        self.table
            .docs
            .get(p)
            .and_then(|t| t.as_ref().ok())
            .and_then(|t| t.records.first())
            .map(|r| r.cells.iter().map(|c| c.trim().to_string()).collect())
            .unwrap_or_default()
    }

    /// The names of the first row, and how many columns the widest side has: the columns a
    /// key can be chosen from.
    fn key_choices(&self) -> (Vec<String>, usize) {
        let names: Vec<String> = self
            .table
            .docs
            .first()
            .and_then(|t| t.as_ref().ok())
            .and_then(|t| t.records.first())
            .map(|r| r.cells.iter().map(|c| c.trim().to_string()).collect())
            .unwrap_or_default();
        let width = self
            .table
            .docs
            .iter()
            .filter_map(|t| t.as_ref().ok())
            .flat_map(|t| t.records.first())
            .map(|r| r.cells.len())
            .max()
            .unwrap_or(1)
            .max(names.len());
        (names, width)
    }

    /// How the table view matches records, as two chips at the start of the row of chips:
    /// *Match rows by*, which shows the keys and opens the picker that chooses them, and, when
    /// matching by key, *Options*. A change takes effect on the next frame, before the rows are
    /// laid out.
    fn table_match_menu(&mut self, ui: &mut Ui) {
        let (names, width) = self.key_choices();
        let right_names = self.first_row(1);
        let header_guess = self.header_guess();
        let mut m = self.table_match.clone();
        let value = if m.by_key() {
            m.keys
                .iter()
                .map(|k| key_label(k, &names))
                .collect::<Vec<_>>()
                .join(" + ")
        } else {
            tr("table.match_position").to_string()
        };
        // Each popup has its own id, so it stays open as the line above the chips comes and
        // goes with the matching.
        let keys_id = self.id.with("match_keys_popup");
        let options_id = self.id.with("match_options_popup");
        let chip = ui.push_id(self.id.with("match_menu"), |ui| {
            // Its own scope is laid out apart from the row: as tall, so the chip stays centred.
            ui.set_row_height(widgets::icon_button_size(ui).y);
            widgets::chip_button(ui, Icon::Table, tr("table.match_by"), &value, true)
        });
        if !egui::Popup::is_id_open(ui.ctx(), keys_id) {
            self.table.key_picker = None;
        }
        // The popups open above or below their chip, where there is more room, and are never
        // taller than that room: what does not fit scrolls.
        let window = ui.ctx().content_rect();
        let room = |chip: &egui::Response| {
            let below = window.bottom() - chip.rect.bottom();
            let above = chip.rect.top() - window.top();
            (below.max(above) - 24.0).max(120.0)
        };
        let picking = egui::Popup::from_toggle_button_response(&chip.inner)
            .id(keys_id)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .frame(widgets::pick_frame(ui))
            .show(|ui| {
                // Before matching by key, whether the first row is a header is a guess.
                let header = if m.by_key() { m.header } else { header_guess };
                let by_name = header && m.columns == table_match::ColumnPolicy::Name;
                if self
                    .table
                    .key_hints
                    .as_ref()
                    .is_none_or(|(h, _)| *h != (header, by_name))
                {
                    let hints = match (self.table.docs.first(), self.table.docs.get(1)) {
                        (Some(Ok(a)), Some(Ok(b))) => key_hints(a, b, header, by_name),
                        _ => Vec::new(),
                    };
                    self.table.key_hints = Some(((header, by_name), hints));
                }
                let hints = self.table.key_hints.as_ref().map(|(_, h)| h.as_slice());
                let picker = self.table.key_picker.get_or_insert_with(|| KeyPicker {
                    focus: true,
                    ..Default::default()
                });
                picker.header_guess = header_guess;
                picker.right.clone_from(&right_names);
                key_picker_ui(
                    ui,
                    picker,
                    &mut m,
                    &names,
                    width,
                    hints.unwrap_or(&[]),
                    room(&chip.inner),
                );
            });
        widgets::chip_open(ui, &chip.inner, picking.is_some());
        if m.by_key() {
            let chip = ui.push_id(self.id.with("match_options"), |ui| {
                widgets::chip_button(ui, Icon::Settings, tr("table.options"), "", true)
            });
            let tolerance = &mut self.table.tolerance;
            let shown = egui::Popup::from_toggle_button_response(&chip.inner)
                .id(options_id)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .frame(widgets::pick_frame(ui))
                .show(|ui| {
                    egui::ScrollArea::vertical()
                        .max_height(room(&chip.inner))
                        .auto_shrink([true, true])
                        .show(ui, |ui| {
                            match_options_ui(ui, &mut m, (&names, &right_names), tolerance);
                        });
                });
            widgets::chip_open(ui, &chip.inner, shown.is_some());
        }
        if m != self.table_match {
            self.table.header_note |= !self.table_match.by_key() && m.by_key() && !m.header;
            self.table.pending_match = Some(m);
            ui.ctx().request_repaint();
        }
    }

    /// What matching by key is doing or found, on one line below the table's tools, and
    /// nothing at all when there is nothing to say.
    fn table_match_notes(&mut self, ui: &mut Ui, c: &Colors) {
        let (names, _) = self.key_choices();
        let mut show = None;
        let mut again = false;
        if let Some(job) = &self.table.job {
            let total: usize = self
                .table
                .docs
                .iter()
                .filter_map(|t| t.as_ref().ok())
                .map(|t| t.records.len())
                .sum();
            // the records are handled twice: their keys first, then the records themselves
            let done = job.progress.load(std::sync::atomic::Ordering::Relaxed) / 2;
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(trf(
                    "table.matching",
                    &[
                        ("done", done.min(total).to_string()),
                        ("total", total.to_string()),
                    ],
                ));
                if widgets::bar_secondary_button(ui, tr("btn.cancel")).clicked() {
                    job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            });
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(60));
        }
        match self.table.keyed.as_deref() {
            Some(Ok(d)) => {
                // One line: what the matching left unpaired or ignored, then the way to the
                // ambiguous records. Nothing at all when there is nothing to say.
                let n = d.counts;
                let order_note = d.ignore_order && n.moved > 0;
                if order_note || n.ambiguous > 0 || !d.warnings.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        if !d.warnings.is_empty() {
                            widgets::inline_icon(ui, Icon::Warning, c.ui.warning);
                        }
                        for (i, warning) in d.warnings.iter().enumerate() {
                            if i > 0 {
                                ui.weak("·");
                            }
                            ui.colored_label(c.ui.warning, warning_text(warning));
                        }
                        if order_note {
                            ui.weak(tr("table.order_ignored"));
                        }
                        if n.ambiguous > 0
                            && widgets::bar_secondary_button(ui, tr("table.show_ambiguous"))
                                .clicked()
                        {
                            let ambiguous = || {
                                (0..d.rows.len())
                                    .filter(|&i| d.rows[i].state == RowState::Ambiguous)
                            };
                            let after = self.table.selected;
                            show = ambiguous()
                                .find(|&i| after.is_none_or(|s| i > s))
                                .or_else(|| ambiguous().next());
                        }
                    });
                }
            }
            Some(Err(problem)) => {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(
                        c.ui.warning,
                        format!(
                            "{}: {}",
                            crate::core::problem::Problem::of_table(problem).label(),
                            problem_text(problem)
                        ),
                    );
                    if *problem == table_match::Problem::Cancelled {
                        again =
                            widgets::bar_secondary_button(ui, tr("table.match_again")).clicked();
                    }
                });
            }
            None => {}
        }
        if let Some(row) = show {
            self.select_keyed_row(row);
        }
        if again {
            self.rediff();
        }
        self.header_note_bar(ui, &names);
        self.reorder_hint_bar(ui, &names);
    }

    /// That the first row is compared as a record, when matching by key started so as it did
    /// not read as a header, with a button that makes it the header.
    fn header_note_bar(&mut self, ui: &mut Ui, names: &[String]) {
        let m = &self.table_match;
        if !m.by_key() || m.header {
            self.table.header_note = false;
        }
        if !self.table.header_note || self.table.job.is_some() {
            return;
        }
        let (mut apply, mut dismiss) = (false, false);
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("table.header_note"));
            apply = widgets::bar_secondary_button(ui, tr("table.header_use")).clicked();
            dismiss = widgets::bar_secondary_button(ui, tr("table.hint_dismiss")).clicked();
        });
        if apply {
            let mut m = self.table_match.clone();
            set_header(&mut m, names, &self.first_row(1), true);
            self.set_table_match(m);
        }
        if apply || dismiss {
            self.table.header_note = false;
        }
    }

    /// Works out the sheets of the rows, when they are not known.
    fn note_sheets(&mut self) {
        if self.table.sheets.is_some() {
            return;
        }
        let n = self.n();
        let sheets = {
            let docs: Vec<Option<&table::Table>> = self
                .table
                .docs
                .iter()
                .map(|t| t.as_ref().ok().map(Arc::as_ref))
                .collect();
            let prefix = sheet_prefix();
            let heading = |p: usize, record: usize| -> Option<&str> {
                let cells = &docs.get(p).copied().flatten()?.records.get(record)?.cells;
                sheet_name(cells, &prefix)
            };
            // Only a workbook read here starts with the heading of a sheet.
            let sheeted = (0..n).any(|p| heading(p, 0).is_some());
            let diff = &self.table.diff;
            let mut sheets: Vec<Sheet> = Vec::new();
            for (i, row) in diff.rows.iter().enumerate() {
                let names: Vec<&str> = (0..n)
                    .filter(|_| sheeted)
                    .filter_map(|p| heading(p, row.line(p)?))
                    .collect();
                if !names.is_empty() || sheets.is_empty() {
                    let mut name: Vec<&str> = Vec::new();
                    for x in &names {
                        if !name.contains(x) {
                            name.push(x);
                        }
                    }
                    if let Some(last) = sheets.last_mut() {
                        last.rows.end = i;
                    }
                    sheets.push(Sheet {
                        name: name.join(" / "),
                        rows: i..diff.rows.len(),
                        heading: !names.is_empty(),
                        ..Default::default()
                    });
                }
                let sheet = sheets.last_mut().unwrap();
                if row.block().is_some_and(|b| !diff.blocks[b].ignored) && !self.merge_only_row(i) {
                    sheet.differences += 1;
                }
                for (p, doc) in docs.iter().copied().enumerate().take(n) {
                    if let Some(record) = row.line(p).filter(|&r| heading(p, r).is_some()) {
                        sheet.widths[p] = sheet.widths[p]
                            .max(self.panes[p].doc.sheet_merges.width(Some(record + 1)));
                    }
                    let record = row.line(p).zip(doc).map(|(r, t)| &t.records[r]);
                    if let Some(record) = record {
                        sheet.widths[p] = sheet.widths[p].max(record.cells.len());
                    }
                }
            }
            sheets
        };
        if self.table.sheet >= sheets.len() {
            self.table.sheet = 0;
        }
        self.table.sheets = Some(sheets);
    }

    /// The record of pane `pane` on the selected row of the table view.
    #[cfg(test)]
    pub fn selected_record(&self, pane: usize) -> Option<usize> {
        self.table.diff.rows.get(self.table_cursor()?)?.line(pane)
    }

    /// Whether the columns of the table view are as wide as their contents.
    #[cfg(test)]
    pub fn columns_fitted(&self) -> bool {
        self.table.fit
    }

    /// The sheets of each side of a compare of workbooks of several sheets: the name of each
    /// and its records, heading first. Records before the first heading, as of a side that is
    /// no such workbook, are a sheet without a name.
    fn sheet_ranges(&self) -> Option<Vec<SheetRanges>> {
        if !self.several_sheets() {
            return None;
        }
        let prefix = sheet_prefix();
        self.table
            .docs
            .iter()
            .map(|t| {
                let records = &t.as_ref().ok()?.records;
                let mut sheets = SheetRanges::new();
                for (i, record) in records.iter().enumerate() {
                    let name = sheet_name(&record.cells, &prefix);
                    if name.is_some() || sheets.is_empty() {
                        if let Some(last) = sheets.last_mut() {
                            last.1.end = i;
                        }
                        sheets.push((name.unwrap_or_default().to_string(), i..records.len()));
                    }
                }
                Some(sheets)
            })
            .collect()
    }

    /// Whether a side is a workbook of several sheets, whose records start with the heading of
    /// a sheet. The records of such sheets have no key in common, so they are never matched by
    /// key, whatever [`Self::table_match`] says.
    fn several_sheets(&self) -> bool {
        self.table.docs.iter().any(|t| {
            t.as_ref()
                .ok()
                .and_then(|t| t.records.first())
                .is_some_and(|r| match r.cells.as_slice() {
                    [cell] => crate::core::extract::is_sheet_heading(cell),
                    _ => false,
                })
        })
    }

    /// The files of the sides that are spreadsheets OxideMerge reads itself.
    fn spreadsheets(&self) -> Vec<Option<std::path::PathBuf>> {
        self.panes
            .iter()
            .map(|p| {
                let path = p.doc.path.as_deref()?;
                let read_here = table::delimiter_for(path).is_none() && self.table_delim.is_some();
                let sheet = crate::core::extract::Kind::of(path)
                    == Some(crate::core::extract::Kind::Spreadsheet);
                (read_here && sheet).then(|| path.to_path_buf())
            })
            .collect()
    }

    /// Reads, in the background, the records of the spreadsheets the other way than their text
    /// has them, for the values to be shown formatted or as stored.
    fn load_other_cells(&mut self) {
        if let Some(job) = &mut self.table.other_job {
            if let Some(result) = job.poll() {
                let other = result.unwrap_or_default();
                self.table.other = Some(
                    other
                        .into_iter()
                        .map(|o| o.map(|(table, shown)| (Arc::new(table), shown)))
                        .collect(),
                );
                self.table.other_job = None;
            }
            return;
        }
        let paths = self.spreadsheets();
        if self.table.other.is_some() || paths.iter().all(Option::is_none) {
            return;
        }
        self.table.other_job = Some(super::analysis::Task::start(move |cancel, _| {
            Ok(paths
                .iter()
                .map(|path| {
                    let other =
                        crate::core::extract::other_cells(path.as_deref()?, Some(cancel)).ok()?;
                    let table = table::Table::parse(other.text, ',')
                        .ok()?
                        .with_spreadsheet_merges(&other.sheet_merges);
                    Some((table, other.shown))
                })
                .collect())
        }));
    }

    /// The cell of record `record` in column `column` of pane `p` as the table shows it: of
    /// a spreadsheet, the value as its number format shows it or as stored, as chosen.
    fn display_cell(&self, p: usize, record: usize, column: usize) -> Option<&str> {
        let own = self.table.docs[p].as_ref().ok()?.records[record]
            .cells
            .get(column)?;
        let other = self.table.other.as_ref().and_then(|o| o.get(p)?.as_ref());
        let other = other
            .filter(|(_, shown)| *shown != self.table.stored_values)
            .zip(self.table.docs[p].as_ref().ok())
            // read at another time, the file may hold other records than the text
            .filter(|((table, _), doc)| table.records.len() == doc.records.len())
            .and_then(|((table, _), _)| table.records[record].cells.get(column));
        Some(other.unwrap_or(own).as_str())
    }

    /// The sheet shown.
    fn sheet(&self) -> Option<&Sheet> {
        self.table.sheets.as_deref()?.get(self.table.sheet)
    }

    /// Whether row `index` is one the row filter lists.
    fn row_matches(&self, index: usize) -> bool {
        let filter = self.table.filter;
        if filter == RowFilter::All {
            return true;
        }
        match self.keyed().and_then(|d| Some((d, d.rows.get(index)?))) {
            Some((d, m)) => match filter {
                RowFilter::All => true,
                RowFilter::Changed => m.differs(d.ignore_order),
                RowFilter::Added => m.state == RowState::Added,
                RowFilter::Removed => m.state == RowState::Removed,
                RowFilter::Modified => m.state == RowState::Modified,
                RowFilter::Moved => m.moved,
                RowFilter::Ambiguous => m.state == RowState::Ambiguous,
            },
            None => self.table.diff.rows.get(index).is_some_and(|row| {
                row.block()
                    .is_some_and(|b| !self.table.diff.blocks[b].ignored)
                    && !self.merge_only_row(index)
            }),
        }
    }

    /// An unmatched blank row inside a merge has no value change.
    fn merge_only_row(&self, index: usize) -> bool {
        let row = self.table.diff.rows[index];
        let mut missing = false;
        let mut continuation = false;
        for (p, doc) in self.table.docs.iter().enumerate() {
            let Some(record) = row.line(p) else {
                missing = true;
                continue;
            };
            if doc.as_ref().is_ok_and(|doc| {
                doc.records[record]
                    .cells
                    .iter()
                    .any(|cell| !cell.is_empty())
            }) {
                return false;
            }
            continuation |= self.panes[p].doc.sheet_merges.extends_to(record);
        }
        missing && continuation
    }

    /// The rows listed: those of the sheet shown that the filter lets through, without the
    /// heading of the sheet and the header row that names the columns.
    fn table_rows(&self) -> Vec<usize> {
        let range = match self.sheet() {
            Some(s) => s.rows.start + usize::from(s.heading)..s.rows.end,
            None => 0..self.table.diff.rows.len(),
        };
        let header = self
            .keyed()
            .filter(|_| self.table_match.header)
            .and_then(|d| d.rows.iter().position(|r| r.header));
        range
            .filter(|&i| Some(i) != header && self.row_matches(i))
            .collect()
    }

    fn table_merge_gaps(&self) -> [Vec<MergeGap>; 3] {
        std::array::from_fn(|pane| {
            let mut gaps = Vec::new();
            if self
                .panes
                .get(pane)
                .is_none_or(|p| p.doc.sheet_merges.is_empty())
            {
                return gaps;
            }
            let rows = self
                .sheet()
                .map_or(0..self.table.diff.rows.len(), |s| s.rows.clone());
            let mut previous = None;
            for index in rows {
                if let Some(record) = self.table.diff.rows[index].line(pane) {
                    if let Some((row, last)) = previous {
                        if row + 1 < index && record.abs_diff(last) == 1 {
                            gaps.push(MergeGap {
                                rows: row + 1..index,
                                records: (last.min(record), last.max(record)),
                            });
                        }
                    }
                    previous = Some((index, record));
                }
            }
            gaps
        })
    }

    fn merged_cell(
        &self,
        index: usize,
        pane: usize,
        column: usize,
        gaps: &[MergeGap],
    ) -> Option<crate::core::extract::TableMerge> {
        let merges = &self.panes[pane].doc.sheet_merges;
        if merges.is_empty() {
            return None;
        }
        let records = match self.table.diff.rows[index].line(pane) {
            Some(record) => (record, record),
            None => {
                let gap = gaps.get(gaps.partition_point(|gap| gap.rows.end <= index))?;
                if !gap.rows.contains(&index) {
                    return None;
                }
                gap.records
            }
        };
        merges.covering(records, column)
    }

    /// Shows the sheet of row `row`, and every row when the filter leaves it out.
    fn reveal_table_row(&mut self, row: usize) {
        let sheet = self
            .table
            .sheets
            .as_ref()
            .and_then(|sheets| sheets.iter().position(|s| s.rows.contains(&row)));
        if let Some(sheet) = sheet {
            self.table.sheet = sheet;
        }
        if !self.row_matches(row) {
            self.table.filter = RowFilter::All;
        }
    }

    /// The key columns of each side, when the rows are matched by key.
    fn key_columns(&self) -> Vec<Vec<usize>> {
        let keyed = self.keyed().is_some();
        (0..self.n())
            .map(|p| {
                let names = self.table.docs[p]
                    .as_ref()
                    .ok()
                    .and_then(|t| t.records.first())
                    .filter(|_| self.table_match.header);
                self.table_match
                    .keys
                    .iter()
                    .filter(|_| keyed)
                    .filter_map(|k| match k {
                        KeyColumn::Index(i) => Some(*i),
                        KeyColumn::Name(name) => names?.cells.iter().position(|c| c.trim() == name),
                    })
                    .collect()
            })
            .collect()
    }

    /// Whether the cell of row `index` in column `column` of pane `p` differs from the cell it
    /// is compared with. A record only one side has is no changed cell.
    fn cell_changed(
        &self,
        index: usize,
        p: usize,
        column: usize,
        normalizer: &diff::Normalizer,
    ) -> bool {
        if let Some(m) = self.keyed().and_then(|d| d.rows.get(index)) {
            return m.changed[p].contains(&column);
        }
        let Some(aligned) = self.table.diff.rows.get(index) else {
            return false;
        };
        let cell = |q: usize| {
            aligned.line(q).and_then(|r| {
                self.table.docs[q]
                    .as_ref()
                    .ok()
                    .and_then(|t| t.records[r].cells.get(column))
            })
        };
        let Some(value) = cell(p) else {
            return false;
        };
        let clean = |s: &str| {
            if self.opts.ignore_eol {
                s.replace("\r\n", "\n").replace('\r', "\n")
            } else {
                s.to_string()
            }
        };
        aligned
            .block()
            .is_some_and(|b| !self.table.diff.blocks[b].ignored)
            && (0..self.n())
                .filter(|&q| q != p && aligned.line(q).is_some())
                .any(|q| match cell(q) {
                    Some(other) => !normalizer.close(&clean(value), &clean(other)),
                    None => true,
                })
    }

    /// The columns that hold a changed cell.
    fn changed_columns(&self) -> HashSet<(usize, usize)> {
        let mut changed = HashSet::new();
        if let Some(d) = self.keyed() {
            for m in &d.rows {
                for (p, columns) in m.changed.iter().enumerate().take(2) {
                    changed.extend(columns.iter().map(|&column| (p, column)));
                }
            }
            return changed;
        }
        let normalizer = diff::Normalizer::new(&self.opts);
        let n = self.n();
        for (index, row) in self.table.diff.rows.iter().enumerate() {
            if row
                .block()
                .is_none_or(|b| self.table.diff.blocks[b].ignored)
            {
                continue;
            }
            let width = self
                .table
                .docs
                .iter()
                .enumerate()
                .filter_map(|(p, doc)| Some(doc.as_ref().ok()?.records[row.line(p)?].cells.len()))
                .max()
                .unwrap_or(0);
            for column in 0..width {
                if !changed.contains(&(0, column))
                    && (0..n).any(|p| self.cell_changed(index, p, column, &normalizer))
                {
                    changed.extend((0..n).map(|q| (q, column)));
                }
            }
        }
        changed
    }

    /// The columns shown, from left to right: those of [`Self::table_columns`] the sheet has
    /// that are not hidden, and with only the changed columns shown, those and the keys. The
    /// key columns come first, as they stay at the left edge when the table is scrolled
    /// sideways.
    fn shown_columns(&self) -> Vec<(usize, usize)> {
        let keys = self.key_columns();
        let several = self.table.sheets.as_ref().is_some_and(|s| s.len() > 1);
        let sheet = self.sheet().filter(|_| several);
        let changed = self
            .table
            .changed_columns
            .as_ref()
            .filter(|changed| self.table.changed_only && !changed.is_empty());
        let (mut shown, rest): (Vec<_>, Vec<_>) = self
            .table_columns()
            .into_iter()
            .filter(|cell @ &(p, column)| {
                !self.table.hidden.contains(&(self.table.sheet, p, column))
                    && sheet.is_none_or(|s| column < s.widths[p])
                    && changed.is_none_or(|c| c.contains(cell) || keys[p].contains(&column))
            })
            .partition(|&(p, column)| keys[p].contains(&column));
        shown.extend(rest);
        shown
    }

    /// The width kept for column `column` of pane `p` on the sheet shown, as set by hand.
    #[cfg(test)]
    pub(crate) fn column_width(&self, p: usize, column: usize) -> Option<f32> {
        let key = (self.table.fit, self.table.sheet, p, column);
        self.table.widths.get(&key).copied()
    }

    /// How many of the columns shown, from the left, are key columns: those stay in view as
    /// the table is scrolled sideways.
    fn frozen_columns(&self, shown: &[(usize, usize)]) -> usize {
        let keys = self.key_columns();
        shown
            .iter()
            .take_while(|&&(p, column)| keys[p].contains(&column))
            .count()
    }

    /// The columns shown in groups of those compared with each other, which share a heading:
    /// a run of columns of different sides, each compared with the first of the run.
    fn column_groups(&self, shown: &[(usize, usize)]) -> Vec<std::ops::Range<usize>> {
        let mut groups: Vec<std::ops::Range<usize>> = Vec::new();
        for (i, &(p, column)) in shown.iter().enumerate() {
            let joins = groups.last().is_some_and(|g| {
                let (first_p, first_column) = shown[g.start];
                shown[g.clone()].iter().all(|&(q, _)| q != p)
                    && self
                        .paired_columns(first_p, first_column)
                        .contains(&(p, column))
            });
            match groups.last_mut() {
                Some(g) if joins => g.end = i + 1,
                _ => groups.push(i..i + 1),
            }
        }
        groups
    }

    /// The columns compared with column `column` of pane `p`, itself among them.
    fn paired_columns(&self, p: usize, column: usize) -> Vec<(usize, usize)> {
        match self.keyed() {
            Some(d) => d
                .columns
                .iter()
                .find(|pair| pair[p] == Some(column))
                .map(|pair| (0..2).filter_map(|q| Some((q, pair[q]?))).collect())
                .unwrap_or_else(|| vec![(p, column)]),
            None => (0..self.n()).map(|q| (q, column)).collect(),
        }
    }

    /// Takes column `column` of pane `p`, and the columns it is compared with, out of view on
    /// the sheet shown.
    fn hide_column(&mut self, p: usize, column: usize) {
        let sheet = self.table.sheet;
        let columns = self.paired_columns(p, column);
        self.table
            .hidden
            .extend(columns.into_iter().map(|(p, column)| (sheet, p, column)));
    }

    /// Which rows and columns the table lists.
    fn table_tools(&mut self, ui: &mut Ui) {
        let counts = self.keyed().map(|d| d.counts);
        let header = usize::from(self.keyed().is_some() && self.table_match.header);
        let (all, changed) = self.sheet().map_or((0, 0), |s| {
            (
                (s.rows.len() - usize::from(s.heading)).saturating_sub(header),
                s.differences,
            )
        });
        let mut chips = vec![
            (RowFilter::All, "table.filter_all", all),
            (RowFilter::Changed, "table.filter_changed", changed),
        ];
        if let Some(n) = counts {
            chips.extend([
                (RowFilter::Added, "table.filter_added", n.added),
                (RowFilter::Removed, "table.filter_removed", n.removed),
                (RowFilter::Modified, "table.filter_modified", n.modified),
                (RowFilter::Moved, "table.filter_moved", n.moved),
                (RowFilter::Ambiguous, "table.filter_ambiguous", n.ambiguous),
            ]);
        }
        let sheet = self.table.sheet;
        let hidden = self.table.hidden.iter().filter(|h| h.0 == sheet).count();
        let (filter_before, changed_before, hidden_before) =
            (self.table.filter, self.table.changed_only, hidden);
        ui.horizontal_wrapped(|ui| {
            // As tall as the toggles at its end, so the chips are centred on their line.
            ui.set_row_height(widgets::icon_button_size(ui).y);
            if self.n() == 2 && !self.several_sheets() {
                self.table_match_menu(ui);
                ui.add_space(theme::space::SM as f32);
            }
            for (filter, key, count) in chips {
                let always = matches!(filter, RowFilter::All | RowFilter::Changed);
                let on = self.table.filter == filter;
                if (count > 0 || always || on)
                    && widgets::filter_chip(ui, on, tr(key), Some(count), None).clicked()
                {
                    self.table.filter = filter;
                }
            }
            // How the table is shown, not which rows: apart, at the far end of the row, or of a
            // row of its own when the chips leave too little room.
            widgets::row_end(ui, self.id.with("table_view_toggles"), |ui| {
                widgets::toggle_button(
                    ui,
                    &mut self.table.changed_only,
                    tr("table.changed_columns"),
                    tr("tip.table_changed_columns"),
                );
                if self.table.other.is_some() || self.table.other_job.is_some() {
                    let mut formatted = !self.table.stored_values;
                    widgets::toggle_button(
                        ui,
                        &mut formatted,
                        tr("table.formatted_values"),
                        tr("tip.table_formatted_values"),
                    );
                    self.table.stored_values = !formatted;
                }
                let fitted = self.table.fit;
                widgets::toggle_button(
                    ui,
                    &mut self.table.fit,
                    tr("table.fit_columns"),
                    tr("tip.table_fit_columns"),
                );
                // What is listed is measured again, as its contents differ.
                let listed = (self.table.filter, self.table.changed_only, hidden);
                let before = (filter_before, changed_before, hidden_before);
                self.table.fit_now |= self.table.fit && (!fitted || listed != before);
                self.table.restore_scroll |= self.table.fit != fitted;
                if hidden > 0
                    && widgets::bar_secondary_button(
                        ui,
                        &trf("table.show_columns", &[("count", hidden.to_string())]),
                    )
                    .clicked()
                {
                    self.table.hidden.retain(|h| h.0 != sheet);
                }
            });
        });
    }

    /// The name of column `column` of pane `p`: its header name when the first row is the
    /// header, otherwise its letters, as a spreadsheet names it.
    fn column_title(&self, p: usize, column: usize) -> String {
        self.table.docs[p]
            .as_ref()
            .ok()
            .filter(|_| self.keyed().is_some() && self.table_match.header)
            .and_then(|t| t.records.first())
            .and_then(|r| r.cells.get(column))
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map_or_else(|| column_letters(column), str::to_string)
    }

    /// The record of row `index` as a reader names it: by its key values when the rows are
    /// matched by key, otherwise by its number.
    fn record_name(&self, index: usize) -> String {
        if self
            .keyed()
            .and_then(|d| d.rows.get(index))
            .is_some_and(|m| m.header)
        {
            return tr("table.state_header").to_string();
        }
        let aligned = self.table.diff.rows[index];
        let keys = self.key_columns();
        let by_key = (0..self.n()).find_map(|p| {
            let r = aligned.line(p)?;
            let record = &self.table.docs[p].as_ref().ok()?.records[r];
            let parts: Vec<String> = keys[p]
                .iter()
                .map(|&k| {
                    let value = record.cells.get(k).map_or("", |s| s.trim());
                    format!("{} {value}", self.column_title(p, k))
                })
                .collect();
            (!parts.is_empty()).then(|| parts.join(" · "))
        });
        by_key.unwrap_or_else(|| {
            let heading = self.sheet().filter(|s| s.heading).map(|s| s.rows.start);
            let number = heading.map_or(index + 1, |heading| index.saturating_sub(heading));
            format!("{} {number}", tr("table.record"))
        })
    }

    /// What became of the selected cell: on one side only, changed or the same, and what is
    /// told of its record, such as an ambiguous key or another place.
    fn cell_state(&self, index: usize, p: usize, column: usize) -> (String, bool) {
        let n = self.n();
        let aligned = self.table.diff.rows[index];
        let normalizer = diff::Normalizer::new(&self.opts);
        let present: Vec<usize> = (0..n).filter(|&q| aligned.line(q).is_some()).collect();
        let (mut parts, differs) = if present.len() < n {
            let only = if n == 2 && present == [0] {
                tr("table.state_removed").to_string()
            } else if n == 2 && present == [1] {
                tr("table.state_added").to_string()
            } else {
                let sides: Vec<&str> = present.iter().map(|&q| self.side(q)).collect();
                trf("table.state_only", &[("sides", sides.join(", "))])
            };
            (vec![only], true)
        } else if self.cell_changed(index, p, column, &normalizer) {
            (vec![tr("table.state_modified").to_string()], true)
        } else {
            (vec![tr("table.state_same").to_string()], false)
        };
        if let Some(m) = self.keyed().and_then(|d| d.rows.get(index)) {
            if m.state == RowState::Ambiguous {
                parts.push(tr("table.state_ambiguous").to_string());
            }
            if m.moved {
                parts.push(tr("table.state_moved").to_string());
            }
        }
        (parts.join(" · "), differs)
    }

    /// The height a table needs below its toolbars to show the cell details as well as some rows.
    const CELL_DETAILS_ROOM: f32 = 260.0;

    /// The selected cell, below the table: where it is, the column and the record it belongs
    /// to, what became of it, and what each side has there in full, with what differs marked.
    fn cell_details(&self, ui: &mut Ui, c: &Colors, merge_gaps: &[Vec<MergeGap>; 3]) {
        let n = self.n();
        let pal = widgets::pal(ui);
        let (p, column) = (self.active_pane.min(n - 1), self.table.column);
        let row = self
            .table_cursor()
            .and_then(|i| Some((i, *self.table.diff.rows.get(i)?)));
        let side_column = |q| match self.keyed() {
            Some(d) if q != p => d.paired_column(p, column, q),
            _ => Some(column),
        };
        let cell = |q| self.display_cell(q, row?.1.line(q)?, side_column(q)?);
        // A sheet's rows are numbered from its first, as the grid numbers them.
        let heading = self.sheet().filter(|s| s.heading).map(|s| s.rows.start);
        let address = |q: usize| {
            let (i, aligned) = row?;
            let record = aligned.line(q)?;
            Some(format!(
                "{}{}",
                column_letters(side_column(q)?),
                heading.map_or(record + 1, |heading| i.saturating_sub(heading))
            ))
        };
        let font = egui::TextStyle::Body.resolve(ui.style());
        let ink = ui.visuals().text_color();
        // Folded away or shown, for every table and the next run, as the Tree view's details.
        let memory = widgets::remembered("table_cell_details");
        let was_shown = ui
            .data_mut(|d| d.get_persisted::<bool>(memory.with("open")))
            .unwrap_or(true);
        let mut shown = was_shown;
        let fold = |ui: &mut Ui, shown: &mut bool| {
            let (icon, tip) = if *shown {
                (Icon::Next, "analysis.tree_details_hide")
            } else {
                (Icon::ChevronRight, "analysis.tree_details_show")
            };
            if widgets::mini_icon_button(ui, icon, tr(tip))
                .on_hover_text(tr(tip))
                .clicked()
            {
                *shown = !*shown;
            }
        };
        let frame = egui::Frame::new()
            .fill(pal.frame_background)
            .inner_margin(egui::Margin::symmetric(8, 6));
        if !was_shown {
            egui::Panel::bottom(memory.with("folded"))
                .resizable(false)
                .frame(frame)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        fold(ui, &mut shown);
                        ui.label(RichText::new(tr("analysis.tree_details")).strong());
                    });
                });
            if shown {
                ui.data_mut(|d| d.insert_persisted(memory.with("open"), true));
            }
            return;
        }
        egui::Panel::bottom(memory)
            .resizable(true)
            .default_size(96.0)
            .min_size(64.0)
            .frame(frame)
            .show(ui, |ui| {
                let Some((index, _)) = row else {
                    ui.horizontal(|ui| {
                        fold(ui, &mut shown);
                        ui.weak(tr("table.no_cell"));
                    });
                    return;
                };
                let (state, differs) = self.cell_state(index, p, column);
                // The column's name on each side, once when they are the same.
                let mut names: Vec<String> = Vec::new();
                for q in 0..n {
                    if let Some(name) = side_column(q).map(|k| self.column_title(q, k)) {
                        if !names.contains(&name) {
                            names.push(name);
                        }
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    fold(ui, &mut shown);
                    ui.label(
                        RichText::new(address(p).unwrap_or_else(|| column_letters(column)))
                            .monospace()
                            .strong(),
                    )
                    .on_hover_text(self.panes[p].doc.title());
                    ui.label(RichText::new(names.join(" / ")).strong());
                    ui.label("·");
                    ui.label(self.record_name(index));
                    ui.label("·");
                    let color = if differs {
                        pal.accent
                    } else {
                        ui.visuals().weak_text_color()
                    };
                    ui.label(RichText::new(state).color(color));
                    let change = (n == 2).then(|| numeric_change(cell(0)?, cell(1)?));
                    if let Some(change) = change.flatten() {
                        ui.label("·");
                        ui.label(trf("table.difference", &[("value", change)]));
                    }
                });
                ui.add_space(f32::from(theme::space::XS));
                egui::ScrollArea::vertical()
                    .id_salt(self.id.with("cell_details_scroll"))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.columns(n, |columns| {
                            for (q, ui) in columns.iter_mut().enumerate() {
                                ui.horizontal_wrapped(|ui| {
                                    widgets::side_chip_named(ui, q, n, self.side(q));
                                    if let Some(place) = address(q) {
                                        ui.weak(RichText::new(place).monospace());
                                    }
                                    if let Some(merge) = row.and_then(|(i, _)| {
                                        self.merged_cell(i, q, side_column(q)?, &merge_gaps[q])
                                    }) {
                                        let range = merged_range(merge);
                                        ui.weak(&range).on_hover_text(trf(
                                            "table.merged_range",
                                            &[("range", range.clone())],
                                        ));
                                    }
                                });
                                let Some(value) = cell(q) else {
                                    ui.weak("—");
                                    continue;
                                };
                                // Each side against the selected one; that against another.
                                let against = (0..n)
                                    .filter(|&o| differs && o != q && (q == p || o == p))
                                    .find_map(cell);
                                let mark = if q == 0 && n == 2 {
                                    c.removed_text
                                } else {
                                    c.added_text
                                };
                                ui.add(
                                    egui::Label::new(cell_job(
                                        value,
                                        against,
                                        mark,
                                        font.clone(),
                                        ink,
                                    ))
                                    .wrap(),
                                );
                            }
                        });
                    });
            });
        if !shown {
            ui.data_mut(|d| d.insert_persisted(memory.with("open"), false));
        }
    }

    /// The sheets of a workbook as tabs below the table, each with how many rows differ.
    fn sheet_tabs(&mut self, ui: &mut Ui, c: &Colors) {
        let Some(sheets) = self.table.sheets.as_ref().filter(|s| s.len() > 1) else {
            return;
        };
        let tabs: Vec<String> = sheets
            .iter()
            .map(|s| match s.differences {
                0 => s.name.clone(),
                differences => format!("{}  ·  {differences}", s.name),
            })
            .collect();
        let mut pick = None;
        let mut compare = false;
        egui::Panel::bottom(self.id.with("sheet_tabs"))
            .frame(
                egui::Frame::new()
                    .fill(c.gutter_background)
                    .inner_margin(egui::Margin::symmetric(6, 3)),
            )
            .show(ui, |ui| {
                egui::ScrollArea::horizontal()
                    .id_salt(self.id.with("sheet_tabs_scroll"))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for (i, tab) in tabs.iter().enumerate() {
                                // Chips, as the other choices of one of several are.
                                let on = i == self.table.sheet;
                                if widgets::filter_chip(ui, on, tab, None, None).clicked() {
                                    pick = Some(i);
                                }
                            }
                            if self.n() == 2 && self.spreadsheets().iter().all(Option::is_some) {
                                compare = widgets::bar_secondary_button(
                                    ui,
                                    tr("table.compare_sheet_keys"),
                                )
                                .clicked();
                            }
                        });
                    });
            });
        if let Some(sheet) = pick.filter(|&i| i != self.table.sheet) {
            self.table.sheet = sheet;
            self.table.fit_now = self.table.fit;
            if let Some(&row) = self.table_rows().first() {
                self.select_table_row(row, self.active_pane, 0);
            }
        }
        if compare {
            let Some(name) = self.sheet().map(|s| s.name.as_str()) else {
                return;
            };
            self.sheet_request = self.sheet_documents(name).map(Box::new);
        }
    }

    fn sheet_documents(&self, name: &str) -> Option<[TextDoc; 2]> {
        let ranges = self.sheet_ranges()?;
        let document = |side: usize| {
            let table = self.table.docs.get(side)?.as_ref().ok()?;
            let workbook = &self.panes[side].doc;
            let sheets = ranges.get(side)?;
            // A single-sheet side has no heading, so its only range is unnamed. Pair it with
            // the named sheet chosen on the other side.
            let range = sheets
                .iter()
                .find(|(n, _)| n == name)
                .or_else(|| (sheets.len() == 1 && sheets[0].0.is_empty()).then_some(&sheets[0]))
                .map(|(_, range)| range.clone())?;
            // Named sheets from a multi-sheet workbook start with a heading and end with a
            // blank separator. A side that is only one sheet has neither, so its records are
            // kept as they are. Rows added so a merge can extend past the last written record
            // are already in this table; leave them out of the text so the sheet's own padding
            // puts them back once.
            let prefix = sheet_prefix();
            let headed = table
                .records
                .get(range.start)
                .is_some_and(|r| sheet_name(&r.cells, &prefix).is_some());
            let start = if headed {
                (range.start + 1).min(range.end)
            } else {
                range.start
            };
            let end = if headed
                && range.end > start
                && table.records[range.end - 1]
                    .cells
                    .iter()
                    .all(|cell| cell.is_empty())
            {
                range.end - 1
            } else {
                range.end
            };
            let records = start..end;
            let source = table.records[records.clone()]
                .iter()
                .enumerate()
                .filter(|(offset, _)| !workbook.sheet_merges.is_padding(records.start + offset))
                .map(|(_, record)| table::encode_record(&record.cells, ',') + "\n")
                .collect::<String>();
            let mut doc = TextDoc::from_text(None, &source);
            doc.sheet_merges = workbook.sheet_merges.for_sheet(records);
            doc.read_only = true;
            doc.compare_only = true;
            doc.description = Some(format!("{} — {name}", workbook.title()));
            Some(doc)
        };
        Some([document(0)?, document(1)?])
    }

    /// A cell of a key column drawn where it stays as the table is scrolled sideways: its
    /// colour, value and outline as in the table, and a response to clicks.
    fn frozen_cell(
        &self,
        ui: &mut Ui,
        c: &Colors,
        (index, p, column): (usize, usize, usize),
        focused: bool,
        row_fill: Option<Color32>,
        normalizer: &diff::Normalizer,
    ) -> egui::Response {
        let rect = ui.max_rect();
        let response = ui.interact(rect, ui.scope_id().with("cell"), Sense::click());
        let record = self.table.diff.rows[index].line(p);
        match record {
            None => hatch_cell(ui, c),
            Some(_) => {
                fill_cell(ui, c.text_background);
                if self.cell_changed(index, p, column, normalizer) {
                    fill_cell(ui, c.changed_text);
                } else if let Some(fill) = row_fill {
                    fill_cell(ui, fill);
                }
            }
        }
        grid_cell(ui, c);
        if focused {
            ui.painter().rect_stroke(
                rect.shrink(0.5),
                0.0,
                Stroke::new(2.0, widgets::pal(ui).accent),
                StrokeKind::Inside,
            );
        }
        let Some(text) = record.and_then(|r| self.display_cell(p, r, column)) else {
            return response;
        };
        let number = is_number(text);
        let label = egui::Label::new(if number {
            RichText::new(text).monospace()
        } else {
            RichText::new(text)
        })
        .selectable(false);
        if number {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(f32::from(theme::space::SM));
                ui.add(label);
            });
        } else {
            ui.add_space(f32::from(theme::space::SM));
            ui.add(label);
        }
        response.on_hover_text(text)
    }

    fn table_ui(&mut self, ui: &mut Ui, cfg: &Config, c: &Colors) {
        if let Some(m) = self.table.pending_match.take() {
            self.table_match = m;
            self.rediff();
        }
        self.poll_table_job();
        self.apply_pending_table_location();
        // matched when table mode is turned on, not while it is off
        if self.table_match.by_key()
            && self.n() == 2
            && !self.several_sheets()
            && self.table.keyed.is_none()
            && self.table.job.is_none()
            && self.table.docs.iter().all(Result::is_ok)
        {
            let selected = self
                .table
                .selected
                .and_then(|r| self.table.diff.rows.get(r))
                .map(|r| r.lines());
            self.match_table_by_key(selected);
            if self.table.job.is_none() {
                self.select_table_lines(selected);
            }
        }
        if let Some(error) = self.table.docs.iter().find_map(|t| t.as_ref().err()) {
            ui.colored_label(c.ui.warning, error);
            ui.label(tr("table.invalid"));
            if widgets::bar_secondary_button(ui, tr("cmd.table_mode")).clicked() {
                self.table_mode = false;
                self.table.pending_location_row = None;
                self.table.pending_location_key = None;
            }
            return;
        }
        self.note_sheets();
        if self.n() == 2 && !self.several_sheets() {
            // Only as tall as what it has to say.
            let top = ui.cursor().top();
            Self::table_bar_frame(ui, |ui| self.table_match_notes(ui, c));
            if ui.cursor().top() - top > 12.0 {
                ui.separator();
            }
        }
        if self.table.job.is_some() {
            return;
        }
        self.note_sheets();
        let n = self.n();
        let keyed = self.keyed().is_some();
        // The header row of a table matched by key names the columns instead of being a row.
        let named = keyed && self.table_match.header;
        let target = self
            .scroll_to
            .take()
            .and_then(|raw_row| {
                let raw = self.diff.rows.get(raw_row)?;
                self.table
                    .selected
                    .filter(|&s| {
                        keyed
                            && self
                                .table
                                .diff
                                .rows
                                .get(s)
                                .is_some_and(|row| (0..n).any(|p| self.holds(row, raw, p)))
                    })
                    .or_else(|| self.table_row_at(raw_row, self.active_pane))
            })
            .or(self.table.scroll_to_row.take());
        if keyed && target.is_some() {
            self.table.selected = target;
        }
        if let Some(row) = target {
            self.reveal_table_row(row);
        }
        if self.table.changed_only && self.table.changed_columns.is_none() {
            self.table.changed_columns = Some(self.changed_columns());
        }
        self.load_other_cells();
        Self::table_bar_frame(ui, |ui| self.table_tools(ui));
        let merge_gaps = self.table_merge_gaps();
        self.sheet_tabs(ui, c);
        // Below the table and above the sheet tabs, when there is room for both: in a short
        // pane, such as the folder compare's preview, the table's rows come first.
        if ui.available_height() >= Self::CELL_DETAILS_ROOM {
            self.cell_details(ui, c, &merge_gaps);
        }
        let visible = self.table_rows();
        let shown = self.shown_columns();
        let mut next_column = [None; 3];
        let mut following_columns = vec![None; shown.len()];
        for (i, &(pane, column)) in shown.iter().enumerate().rev() {
            following_columns[i] = next_column[pane].replace(column);
        }
        if visible.is_empty() {
            ui.add_space(f32::from(theme::space::MD));
            ui.weak(tr("table.no_rows"));
            self.cell_window(ui);
            return;
        }
        let line_height = cfg.code_px() + 6.0;
        // A one-line row is as high as the density says, or its line and a little room when
        // the code font is too big for that; each further line adds a line.
        let first_line = theme::density::table_row().max(line_height + 2.0);
        let heights: Vec<f32> = visible
            .iter()
            .map(|&i| {
                let row = &self.table.diff.rows[i];
                let lines = (0..n)
                    .filter_map(|p| {
                        row.line(p)
                            .map(|r| &self.table.docs[p].as_ref().unwrap().records[r])
                    })
                    .flat_map(|r| &r.cells)
                    .map(|s| s.lines().count().clamp(1, 8))
                    .max()
                    .unwrap_or(1) as f32;
                (lines - 1.0) * line_height + first_line
            })
            .collect();
        let cursor = self.table_cursor();
        let focus = (self.active_pane, self.table.column);
        let fit = self.table.fit;
        let fit_now = std::mem::take(&mut self.table.fit_now);
        let relayout = std::mem::take(&mut self.table.relayout);
        let mut new_widths: Option<Vec<((usize, usize), f32)>> = None;
        let restore = std::mem::take(&mut self.table.restore_scroll).then_some(self.table.scroll);
        let mut scroll = None;
        let pal = widgets::pal(ui);
        let normalizer = diff::Normalizer::new(&self.opts);
        let header_row = self
            .keyed()
            .filter(|_| named)
            .and_then(|d| d.rows.iter().find(|r| r.header));
        let header_cell = |p: usize, column: usize| {
            self.table.docs[p]
                .as_ref()
                .ok()
                .and_then(|t| t.records.first())
                .and_then(|r| r.cells.get(column))
                .map(|s| s.trim())
                .filter(|s| named && !s.is_empty())
        };
        // A column is named by its header, or as a spreadsheet does, by its letters.
        let title = |p: usize, column: usize| {
            header_cell(p, column).map_or_else(|| column_letters(column), str::to_string)
        };
        // The rows of a sheet are numbered from its first, as in the workbook.
        let heading = self.sheet().filter(|s| s.heading).map(|s| s.rows.start);
        let number = |index: usize| heading.map_or(index + 1, |heading| index - heading);
        // The colour of a row: of its cells on side `pane`, or of the row as a whole.
        let row_fill = |index: usize, pane: Option<usize>| -> Option<Color32> {
            let aligned = self.table.diff.rows[index];
            match self.keyed().and_then(|d| Some((d, d.rows.get(index)?))) {
                Some((d, m)) => match m.state {
                    RowState::Ambiguous => Some(c.conflict_line),
                    RowState::Added => Some(c.added_line),
                    RowState::Removed => Some(c.removed_line),
                    // A row in another place is no difference when the order is ignored.
                    _ => (m.moved && !d.ignore_order).then_some(c.moved_line),
                },
                None => {
                    let differs = aligned
                        .block()
                        .is_some_and(|b| !self.table.diff.blocks[b].ignored)
                        && !self.merge_only_row(index);
                    let gap = (0..n).any(|q| aligned.line(q).is_none());
                    let here = pane.is_none_or(|p| aligned.line(p).is_some());
                    (differs && gap && here).then_some(if n == 2 && aligned.line(1).is_none() {
                        c.removed_line
                    } else {
                        c.added_line
                    })
                }
            }
        };
        // Columns compared with each other share one heading, over a row of their sides.
        let groups = self.column_groups(&shown);
        let key_columns_to_freeze = self.frozen_columns(&shown);
        let group_titles: Vec<String> = groups
            .iter()
            .map(|g| {
                let mut names: Vec<String> = Vec::new();
                for &(p, column) in &shown[g.clone()] {
                    let name = title(p, column);
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
                names.join(" / ")
            })
            .collect();
        let group_of: Vec<usize> = groups
            .iter()
            .enumerate()
            .flat_map(|(i, g)| g.clone().map(move |_| i))
            .collect();
        // Under the heading, the side, and where the column is unless the heading says so.
        let place = |i: usize| {
            let (p, column) = shown[i];
            let letters = column_letters(column);
            if group_titles[group_of[i]] == letters {
                self.side(p).to_string()
            } else {
                format!("{} · {letters}", self.side(p))
            }
        };
        let header_changed =
            |p: usize, column: usize| header_row.is_some_and(|m| m.changed[p].contains(&column));
        let mut clicked = None;
        let mut edit_cell = None;
        let mut copy = None;
        let mut hide = None;
        let mut key_action = None;
        let choose_keys = n == 2 && !self.several_sheets();
        let key_columns = self.key_columns();
        let key_count = self.table_match.keys.len();
        // The left column each column shown is compared with, which names a key; none for a
        // right column the left table does not have.
        let left_width = self.table.docs[0].as_ref().map_or(0, |t| {
            t.records.iter().map(|r| r.cells.len()).max().unwrap_or(0)
        });
        // Before matching by key, columns are compared by place; a right column whose name the
        // left table has is that one, whatever its place.
        let first_row = |q: usize| -> Vec<String> {
            self.table.docs[q]
                .as_ref()
                .ok()
                .and_then(|t| t.records.first())
                .map(|r| r.cells.iter().map(|c| c.trim().to_string()).collect())
                .unwrap_or_default()
        };
        let named_on_left = (!keyed && self.header_guess()).then(|| (first_row(0), first_row(1)));
        let left_of: Vec<Option<usize>> = shown
            .iter()
            .map(
                |&(p, column)| match named_on_left.as_ref().filter(|_| p == 1) {
                    // A key is named, and the left table must have the name.
                    Some((l, r)) => {
                        let name = r.get(column).filter(|n| !n.is_empty())?;
                        l.iter().position(|n| n == name)
                    }
                    None => self
                        .paired_columns(p, column)
                        .into_iter()
                        .find(|&(q, _)| q == 0)
                        .map(|(_, c)| c)
                        .filter(|&c| c < left_width),
                },
            )
            .collect();
        // The cells sit on the text color, as in the text compare.
        let area = ui.available_rect_before_wrap();
        ui.painter().rect_filled(area, 0.0, c.text_background);
        egui::ScrollArea::horizontal()
            .id_salt(self.id.with("table_horizontal"))
            .show(ui, |ui| {
                // The record column fits its heading, which is longer in some languages.
                let record_w = {
                    let font = egui::TextStyle::Small.resolve(ui.style());
                    let label = ui.painter().layout_no_wrap(
                        tr("table.record").to_owned(),
                        font,
                        Color32::PLACEHOLDER,
                    );
                    (8.0 + label.size().x + 8.0).max(55.0).ceil()
                };
                let sheet = self.table.sheet;
                let width_of = |p: usize, column: usize, otherwise: f32| {
                    self.table
                        .widths
                        .get(&(fit, sheet, p, column))
                        .copied()
                        .unwrap_or(otherwise)
                };
                let record_w = width_of(RECORD_COLUMN, 0, record_w);
                let widths: Vec<f32> = shown
                    .iter()
                    .map(|&(p, column)| width_of(p, column, 140.0))
                    .collect();
                ui.set_min_width(widths.iter().sum::<f32>() + record_w + 5.0);
                // Cells touch, with grid lines between them, as in a spreadsheet.
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                let view = ui.clip_rect();
                let scrolled = ui.max_rect().left() < view.left() - 0.5;
                // Cells out of view are not drawn, so a row is as high as one that was.
                let band = std::cell::Cell::new(None);
                // Where each header cell is: the record column's, then each column's.
                let mut heads: Vec<Rect> = Vec::with_capacity(shown.len() + 1);
                let mut header_band = None;
                // The rows drawn, as in the diff, with their height on screen.
                let mut drawn: Vec<(usize, egui::Rangef)> = Vec::new();
                // A column's header holds its group's name over its side, at any font.
                let group_h = (4.0 + ui.text_style_height(&egui::TextStyle::Body) + 3.0).ceil();
                let header_h = (group_h + ui.text_style_height(&egui::TextStyle::Small) + 6.0)
                    .max(40.0)
                    .ceil();
                theme::list_states(ui.visuals_mut(), &pal);
                let mut builder = egui_extras::TableBuilder::new(ui)
                    // No taller than the room left: by default a table takes at least 200 pt,
                    // which in a short pane (the folder compare's preview) runs over the sheet
                    // tabs and cell details below it.
                    .min_scrolled_height(0.0)
                    // Fitted widths are kept apart from those set by hand, which come back.
                    .id_salt(self.id.with((
                        "records",
                        self.table.sheet,
                        fit,
                        crate::i18n::current_language(),
                    )))
                    .resizable(true)
                    .striped(false)
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                    .sense(Sense::click())
                    .column(egui_extras::Column::initial(record_w).at_least(40.0));
                for &width in &widths {
                    builder = builder.column(
                        egui_extras::Column::initial(width)
                            .at_least(40.0)
                            .clip(true)
                            .auto_size_this_frame(fit_now),
                    );
                }
                // The widths kept changed: the table takes them, as the ones it keeps are
                // those it was last given.
                if relayout {
                    builder.reset();
                }
                if let Some(row) = target.and_then(|t| visible.iter().position(|&i| i == t)) {
                    builder = builder.scroll_to_row(row, Some(egui::Align::Center));
                } else if let Some(offset) = restore {
                    builder = builder.vertical_scroll_offset(offset);
                }
                let body = builder
                    .header(header_h, |mut header| {
                        header.col(|ui| {
                            band.set(Some(ui.max_rect().y_range()));
                            heads.push(ui.max_rect());
                            fill_cell(ui, c.gutter_background);
                            grid_cell(ui, c);
                            ui.add_space(f32::from(theme::space::MD));
                            ui.label(
                                RichText::new(tr("table.record"))
                                    .small()
                                    .color(c.gutter_text),
                            );
                        });
                        for (i, &(p, column)) in shown.iter().enumerate() {
                            header.col(|ui| {
                                band.set(Some(ui.max_rect().y_range()));
                                heads.push(ui.max_rect());
                                fill_cell(
                                    ui,
                                    if header_changed(p, column) {
                                        c.changed_text
                                    } else if cursor.is_some() && focus == (p, column) {
                                        pal.item_selected
                                    } else {
                                        c.gutter_background
                                    },
                                );
                                grid_cell(ui, c);
                                let place = place(i);
                                let cell = ui
                                    .interact(
                                        ui.max_rect(),
                                        ui.scope_id().with("head"),
                                        Sense::click(),
                                    )
                                    .on_hover_text(self.panes[p].doc.title());
                                if cell.double_clicked() && header_cell(p, column).is_some() {
                                    edit_cell = Some((p, 0, column));
                                }
                                cell.context_menu(|ui| {
                                    widgets::menu_setup(ui);
                                    // A column can be made the key, or one of the keys, here.
                                    if let Some(left) = left_of[i].filter(|_| choose_keys) {
                                        let is_key = key_columns[p].contains(&column);
                                        let mut item = |key: &'static str, action: KeyAction| {
                                            if ui.button(tr(key)).clicked() {
                                                key_action = Some((left, action));
                                                ui.close();
                                            }
                                        };
                                        if !is_key {
                                            item("table.use_as_key", KeyAction::Use);
                                        }
                                        if keyed && !is_key {
                                            item("table.add_to_keys", KeyAction::Add);
                                        }
                                        if is_key && key_count > 1 {
                                            item("table.remove_from_keys", KeyAction::Remove);
                                        }
                                        ui.separator();
                                    }
                                    if ui.button(tr("table.hide_column")).clicked() {
                                        hide = Some((p, column));
                                        ui.close();
                                    }
                                });
                                // The group's name is drawn over the band above, across its
                                // columns, once they are all laid out.
                                ui.add_space(f32::from(theme::space::SM));
                                ui.vertical(|ui| {
                                    ui.add_space(group_h);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(place)
                                                .small()
                                                .color(widgets::side_color(ui, p, n)),
                                        )
                                        .truncate()
                                        .selectable(false),
                                    );
                                });
                            });
                        }
                        header_band = band.take();
                    })
                    .body(|body| {
                        body.heterogeneous_rows(heights.into_iter(), |mut row| {
                            let row_index = row.index();
                            let index = visible[row_index];
                            let aligned = self.table.diff.rows[index];
                            let matched = self.keyed().and_then(|d| d.rows.get(index));
                            row.col(|ui| {
                                band.set(Some(ui.max_rect().y_range()));
                                let on = cursor == Some(index);
                                fill_cell(
                                    ui,
                                    if on {
                                        pal.item_selected
                                    } else {
                                        c.gutter_background
                                    },
                                );
                                grid_cell(ui, c);
                                let (mark, tip, edge) = match matched {
                                    Some(m) => row_marker(m, c),
                                    None => (String::new(), String::new(), None),
                                };
                                if let Some(edge) = edge.or(row_fill(index, None)) {
                                    let mut rect = ui.max_rect();
                                    rect.set_width(4.0);
                                    ui.painter().rect_filled(rect, 0.0, edge);
                                }
                                ui.add_space(f32::from(theme::space::MD));
                                let text = RichText::new(format!("{} {mark}", number(index)))
                                    .color(c.gutter_text);
                                let label = ui.label(if on { text.strong() } else { text });
                                if !tip.is_empty() {
                                    label.on_hover_text(tip);
                                }
                            });
                            for (&(p, column), &following) in shown.iter().zip(&following_columns) {
                                row.col(|ui| {
                                    band.set(Some(ui.max_rect().y_range()));
                                    let focused = cursor == Some(index) && focus == (p, column);
                                    let outline = |ui: &Ui| {
                                        if focused {
                                            ui.painter().rect_stroke(
                                                ui.max_rect().shrink(0.5),
                                                0.0,
                                                Stroke::new(2.0, pal.accent),
                                                StrokeKind::Inside,
                                            );
                                        }
                                    };
                                    let cell = ui.interact(
                                        ui.max_rect(),
                                        ui.scope_id().with("cell"),
                                        Sense::click(),
                                    );
                                    if cell.clicked() {
                                        clicked = Some((index, p, column));
                                    }
                                    let merge = self.merged_cell(index, p, column, &merge_gaps[p]);
                                    let mut merge_tip = None;
                                    let (bottom, right) = if let Some(merge) = merge {
                                        let range = merged_range(merge);
                                        let tip = trf("table.merged_range", &[("range", range)]);
                                        let bottom =
                                            visible.get(row_index + 1).is_none_or(|&next| {
                                                self.merged_cell(next, p, column, &merge_gaps[p])
                                                    != Some(merge)
                                            });
                                        let right = following.is_none_or(|next| {
                                            !(merge.first.1..=merge.last.1).contains(&next)
                                        });
                                        fill_cell(
                                            ui,
                                            ui.visuals()
                                                .panel_fill
                                                .lerp_to_gamma(widgets::side_color(ui, p, n), 0.18),
                                        );
                                        let first = aligned.line(p) == Some(merge.first_record());
                                        let anchor = first && column == merge.first.1;
                                        if !anchor {
                                            grid_edges(ui, c, bottom, right);
                                            outline(ui);
                                            if first {
                                                ui.add_space(f32::from(theme::space::SM));
                                                ui.weak("←");
                                            }
                                            cell.on_hover_text(tip).context_menu(|ui| {
                                                widgets::menu_setup(ui);
                                                if ui.button(tr("table.hide_column")).clicked() {
                                                    hide = Some((p, column));
                                                    ui.close();
                                                }
                                            });
                                            return;
                                        }
                                        merge_tip = Some(tip);
                                        (bottom, right)
                                    } else {
                                        (true, true)
                                    };
                                    let Some(record) = aligned
                                        .line(p)
                                        .map(|r| &self.table.docs[p].as_ref().unwrap().records[r])
                                    else {
                                        // A record this side does not have.
                                        hatch_cell(ui, c);
                                        grid_cell(ui, c);
                                        outline(ui);
                                        return;
                                    };
                                    let value = record.cells.get(column);
                                    let text = aligned
                                        .line(p)
                                        .and_then(|r| self.display_cell(p, r, column));
                                    if self.cell_changed(index, p, column, &normalizer) {
                                        fill_cell(ui, c.changed_text);
                                    } else if let Some(fill) = row_fill(index, Some(p)) {
                                        fill_cell(ui, fill);
                                    }
                                    grid_edges(ui, c, bottom, right);
                                    outline(ui);
                                    if merge_tip.is_some() {
                                        ui.add_space(f32::from(theme::space::SM));
                                        ui.weak("▣");
                                    }
                                    let number = text.is_some_and(is_number);
                                    let text = match text {
                                        Some(v) if number => RichText::new(v).monospace(),
                                        Some(v) => RichText::new(v),
                                        None => RichText::new(""),
                                    };
                                    let label = egui::Label::new(text).selectable(false);
                                    // Numbers line up on the right, to be compared at a glance.
                                    if number {
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.add_space(f32::from(theme::space::SM));
                                                ui.add(label);
                                            },
                                        );
                                    } else {
                                        ui.add_space(f32::from(theme::space::SM));
                                        ui.add(label);
                                    }
                                    let cell = match (value, merge_tip) {
                                        (Some(v), Some(tip)) if !v.is_empty() => {
                                            cell.on_hover_text(format!("{tip}\n{v}"))
                                        }
                                        (_, Some(tip)) => cell.on_hover_text(tip),
                                        (Some(v), None) => cell.on_hover_text(v.as_str()),
                                        (None, None) => cell,
                                    };
                                    if cell.double_clicked() {
                                        if let Some(r) = aligned.line(p) {
                                            edit_cell = Some((p, r, column));
                                        }
                                    }
                                    cell.context_menu(|ui| {
                                        widgets::menu_setup(ui);
                                        // A preview offers no edits, not even disabled ones.
                                        if let Some(r) = aligned.line(p).filter(|_| !self.preview) {
                                            if ui
                                                .add_enabled(
                                                    !self.panes[p].doc.read_only && value.is_some(),
                                                    egui::Button::new(tr("table.edit_cell")),
                                                )
                                                .clicked()
                                            {
                                                edit_cell = Some((p, r, column));
                                                ui.close();
                                            }
                                            let safe = matched
                                                .is_none_or(|m| m.state != RowState::Ambiguous);
                                            for (to, pane) in self.panes.iter().enumerate().take(n)
                                            {
                                                if to != p
                                                    && aligned.line(to).is_some()
                                                    && ui
                                                        .add_enabled(
                                                            !pane.doc.read_only
                                                                && value.is_some()
                                                                && safe,
                                                            egui::Button::new(format!(
                                                                "{} → {}",
                                                                tr("table.copy_cell"),
                                                                self.side(to)
                                                            )),
                                                        )
                                                        .clicked()
                                                {
                                                    copy = Some((index, column, p, to));
                                                    ui.close();
                                                }
                                            }
                                        }
                                        if ui.button(tr("table.hide_column")).clicked() {
                                            hide = Some((p, column));
                                            ui.close();
                                        }
                                    });
                                });
                            }
                            if let Some(band) = band.take() {
                                drawn.push((index, band));
                            }
                        });
                    });
                scroll = Some(body.state.clamped_offset().y);
                let (Some(header_band), Some((&record_head, heads))) =
                    (header_band, heads.split_first())
                else {
                    return;
                };
                if heads.len() != shown.len() {
                    return;
                }
                // A column resized, by hand or to fit, gives its width to those it is compared
                // with: the widest of those changed in a group, which all take it.
                let mut keep = vec![((RECORD_COLUMN, 0), record_head.width())];
                for g in &groups {
                    let changed = g
                        .clone()
                        .filter(|&i| (heads[i].width() - widths[i]).abs() > 0.5)
                        .map(|i| heads[i].width())
                        .fold(None, |most: Option<f32>, w| {
                            Some(most.map_or(w, |m| m.max(w)))
                        });
                    let width = changed.unwrap_or(widths[g.start]);
                    keep.extend(g.clone().map(|i| (shown[i], width)));
                }
                new_widths = Some(keep);
                let edge = Stroke::new(1.0, c.table_grid_line);
                let header_clip = Rect::from_x_y_ranges(view.x_range(), header_band);
                let body_clip = Rect::from_min_max(pos2(view.left(), header_band.max), view.max);
                // Keep whole key groups at the left, leaving at least a third of the viewport
                // for scrolling. Extra key groups scroll with the other columns.
                let shift = view.left() - record_head.left();
                let freeze_limit = record_head.left() + view.width() * (2.0 / 3.0);
                let freeze_record = record_head.right() <= freeze_limit;
                let frozen = groups
                    .iter()
                    .take_while(|g| {
                        g.end <= key_columns_to_freeze && heads[g.end - 1].right() <= freeze_limit
                    })
                    .last()
                    .map_or(0, |g| g.end);
                let frozen_right = if frozen > 0 {
                    heads[frozen - 1].right() + shift
                } else if freeze_record {
                    record_head.right() + shift
                } else {
                    view.left()
                };
                let open_left = if scrolled { frozen_right } else { view.left() };
                // The heading of group `g` across its columns, moved by `shift`, and shown
                // right of `left`: its name stays in view while part of the group is.
                let group_heading = |ui: &mut Ui, g: usize, shift: f32, left: f32| {
                    let range = groups[g].clone();
                    let rect = Rect::from_x_y_ranges(
                        heads[range.start].left() + shift..=heads[range.end - 1].right() + shift,
                        header_band.min..=header_band.min + group_h,
                    );
                    let clip = header_clip
                        .intersect(Rect::from_x_y_ranges(left..=view.right(), header_band));
                    if rect.right() <= clip.left() {
                        return;
                    }
                    let painter = ui.painter().with_clip_rect(clip);
                    let changed = shown[range].iter().any(|&(p, col)| header_changed(p, col));
                    painter.rect_filled(
                        rect,
                        0.0,
                        if changed {
                            c.changed_text
                        } else {
                            c.gutter_background
                        },
                    );
                    painter.hline(rect.x_range(), rect.bottom() - 0.5, edge);
                    painter.vline(rect.right() - 0.5, header_band, edge);
                    let name = Rect::from_min_max(
                        pos2(rect.left().max(left) + 6.0, rect.top() + 4.0),
                        pos2(rect.right() - 4.0, rect.bottom()),
                    );
                    if name.width() < 8.0 {
                        return;
                    }
                    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(name)
                            .layout(egui::Layout::left_to_right(egui::Align::Min)),
                    );
                    child.set_clip_rect(name.intersect(clip));
                    child.add(
                        egui::Label::new(RichText::new(&group_titles[g]).strong())
                            .truncate()
                            .selectable(false),
                    );
                };
                for g in 0..groups.len() {
                    group_heading(ui, g, 0.0, open_left);
                }
                if !scrolled || !freeze_record {
                    return;
                }
                let strip =
                    |band: egui::Rangef| Rect::from_x_y_ranges(view.left()..=frozen_right, band);
                let font = egui::TextStyle::Body.resolve(ui.style());
                let base = ui.visuals().panel_fill;
                let column_rect = |i: usize, band: egui::Rangef| {
                    Rect::from_x_y_ranges(heads[i].left() + shift..=heads[i].right() + shift, band)
                };
                for &(index, band) in &drawn {
                    let strip = strip(band);
                    let painter = ui.painter().with_clip_rect(strip.intersect(body_clip));
                    painter.rect_filled(strip, 0.0, base);
                    let mut gutter = strip;
                    gutter.set_width(record_head.width());
                    let on = cursor == Some(index);
                    painter.rect_filled(
                        gutter,
                        0.0,
                        if on {
                            pal.item_selected
                        } else {
                            c.gutter_background
                        },
                    );
                    if let Some(edge) = self
                        .keyed()
                        .and_then(|d| d.rows.get(index))
                        .and_then(|m| row_marker(m, c).2)
                        .or(row_fill(index, None))
                    {
                        let mut mark = gutter;
                        mark.set_width(4.0);
                        painter.rect_filled(mark, 0.0, edge);
                    }
                    let mark = self
                        .keyed()
                        .and_then(|d| d.rows.get(index))
                        .map(|m| row_marker(m, c).0)
                        .unwrap_or_default();
                    painter.with_clip_rect(gutter.intersect(body_clip)).text(
                        pos2(strip.left() + 8.0, strip.center().y),
                        Align2::LEFT_CENTER,
                        format!("{} {mark}", number(index)),
                        font.clone(),
                        c.gutter_text,
                    );
                    painter.hline(gutter.x_range(), gutter.bottom() - 0.5, edge);
                    painter.vline(gutter.right() - 0.5, gutter.y_range(), edge);
                    let id = self.id.with(("pinned", index));
                    if ui
                        .interact(gutter.intersect(body_clip), id, Sense::click())
                        .clicked()
                    {
                        clicked = Some((index, self.active_pane, self.table.column));
                    }
                    for (i, &(p, column)) in shown.iter().enumerate().take(frozen) {
                        let rect = column_rect(i, band);
                        let clip = rect.intersect(body_clip);
                        if !clip.is_positive() {
                            continue;
                        }
                        let mut cell_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .id_salt(("frozen", index, i))
                                .max_rect(rect)
                                .layout(egui::Layout::left_to_right(egui::Align::Center)),
                        );
                        cell_ui.set_clip_rect(clip);
                        let focused = on && focus == (p, column);
                        let cell = self.frozen_cell(
                            &mut cell_ui,
                            c,
                            (index, p, column),
                            focused,
                            row_fill(index, Some(p)),
                            &normalizer,
                        );
                        if cell.clicked() {
                            clicked = Some((index, p, column));
                        }
                        if cell.double_clicked() {
                            if let Some(r) = self.table.diff.rows[index].line(p) {
                                edit_cell = Some((p, r, column));
                            }
                        }
                    }
                }
                // The frozen part of the header: the record column's and the key columns'.
                let head = strip(header_band);
                let painter = ui.painter().with_clip_rect(head.intersect(view));
                painter.rect_filled(head, 0.0, c.gutter_background);
                painter.text(
                    pos2(head.left() + 8.0, head.center().y),
                    Align2::LEFT_CENTER,
                    tr("table.record"),
                    egui::TextStyle::Small.resolve(ui.style()),
                    c.gutter_text,
                );
                painter.vline(head.left() + record_head.width() - 0.5, header_band, edge);
                for (i, &(p, column)) in shown.iter().enumerate().take(frozen) {
                    let rect = column_rect(i, header_band);
                    painter.rect_filled(
                        rect,
                        0.0,
                        if header_changed(p, column) {
                            c.changed_text
                        } else if cursor.is_some() && focus == (p, column) {
                            pal.item_selected
                        } else {
                            c.gutter_background
                        },
                    );
                    painter.vline(rect.right() - 0.5, header_band, edge);
                    let name = Rect::from_min_max(
                        pos2(rect.left() + 6.0, rect.top() + group_h),
                        pos2(rect.right() - 4.0, rect.bottom()),
                    );
                    let mut child = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(name)
                            .layout(egui::Layout::left_to_right(egui::Align::Min)),
                    );
                    child.set_clip_rect(name.intersect(head.intersect(view)));
                    child.add(
                        egui::Label::new(
                            RichText::new(place(i))
                                .small()
                                .color(widgets::side_color(ui, p, n)),
                        )
                        .truncate()
                        .selectable(false),
                    );
                }
                let mut frozen_groups: Vec<usize> = group_of[..frozen].to_vec();
                frozen_groups.dedup();
                for g in frozen_groups {
                    group_heading(ui, g, shift, view.left());
                }
                painter.hline(head.x_range(), head.bottom() - 0.5, edge);
                // A heavier line where the columns that stay meet those that pass under them.
                ui.painter().with_clip_rect(view).vline(
                    frozen_right - 0.5,
                    header_band.min..=view.bottom(),
                    Stroke::new(2.0, c.table_grid_line),
                );
            });
        if let Some(scroll) = scroll {
            self.table.scroll = scroll;
        }
        if let Some(keep) = new_widths {
            let (fit, sheet) = (self.table.fit, self.table.sheet);
            for ((p, column), width) in keep {
                let before = self.table.widths.insert((fit, sheet, p, column), width);
                // A partner takes a width it does not have yet on the next frame.
                if before.is_some_and(|b| (b - width).abs() > 0.5) || before.is_none() {
                    self.table.relayout = true;
                }
            }
            if self.table.relayout {
                ui.ctx().request_repaint();
            }
        }
        if let Some((row, pane, column)) = clicked {
            self.select_table_row(row, pane, column);
        }
        if let Some((p, r, col)) = edit_cell {
            self.begin_cell_edit(p, r, col);
        }
        if let Some((r, col, from, to)) = copy {
            self.copy_cell(r, col, from, to);
        }
        if let Some((p, column)) = hide {
            self.hide_column(p, column);
        }
        if let Some((column, action)) = key_action {
            self.key_from_column(column, action);
        }
        // Matching chosen this frame is taken now, the table being laid out, so that nothing
        // shown or saved before the next frame has the old one.
        if let Some(m) = self.table.pending_match.take() {
            self.table_match = m;
            self.rediff();
            ui.ctx().request_repaint();
        }
        self.cell_window(ui);
    }

    fn goto_window(&mut self, ui: &Ui) {
        // go to line dialog
        if let Some(mut g) = self.goto.take() {
            let mut open = !ui.input(|i| i.key_pressed(Key::Escape));
            let mut go = false;
            let max = self.panes[self.active_pane].doc.lines.len().max(1);
            // Floating, not modal: the text behind stays in reach (scrolled, selected in, its
            // view changed) while the dialog is open.
            widgets::fixed_dialog_window(ui.ctx(), tr("dlg.goto"), widgets::dialog_size::COMPACT)
                .show(ui.ctx(), |ui| {
                    // A menu or a dialog over this one has the keys while it is open.
                    let covered =
                        widgets::modal_open(ui.ctx()) || egui::Popup::is_any_open(ui.ctx());
                    let keys = (!covered).then(|| widgets::DialogKeys::begin(ui));
                    let moved = keys.as_ref().is_some_and(widgets::DialogKeys::moved);
                    let close = widgets::dialog_title_close(ui, tr("dlg.goto"));
                    open &= !close.clicked();
                    let field = ui.horizontal(|ui| {
                        ui.label(tr("label.line"));
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut g)
                                .hint_text(format!("{} · 1 – {max}", tr("dlg.goto_hint_location")))
                                .desired_width(f32::INFINITY),
                        );
                        // Enter takes the keys from the field: look before giving them back.
                        if !moved && r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            go = true;
                        }
                        r
                    });
                    widgets::dialog_footer(ui, |ui| {
                        let ok = widgets::primary_button(ui, tr("btn.ok"));
                        let cancel = widgets::secondary_button(ui, tr("btn.cancel"));
                        go |= ok.clicked();
                        open &= !cancel.clicked();
                        if let Some(keys) = keys {
                            keys.end(ui.ctx(), &[&field.inner, &ok, &cancel, &close]);
                        }
                    });
                });
            if go {
                let trimmed = g.trim();
                let mut ok = false;
                if let Ok(loc) = crate::core::change_explorer::parse_location(trimmed) {
                    match self.apply_change_location(&loc) {
                        Ok(()) => ok = true,
                        Err(msg) => self.status = tr(msg).to_string(),
                    }
                } else if let Ok(line) = trimmed.parse::<usize>() {
                    self.goto_line(line);
                    ok = true;
                } else if !trimmed.is_empty() {
                    self.status = tr("msg.change_location_not_found").to_string();
                }
                if ok {
                    open = false;
                }
            }
            if open {
                self.goto = Some(g);
            }
        }
    }

    /// Table-row or tree-path location for the current selection, when those views are active.
    pub fn structured_or_table_location(
        &self,
        file: String,
    ) -> Option<crate::core::change_explorer::ChangeLocation> {
        use crate::core::change_explorer::ChangeLocation;
        if self.table_mode {
            let row = self.table.selected?;
            return Some(ChangeLocation::TableRecord {
                file,
                row,
                key: self.table_row_key(row),
            });
        }
        if self.tree_active {
            let path = self.tree.view.selected.and_then(|row| {
                let (_, _, Ok(result)) = self.tree.cache.as_ref()? else {
                    return None;
                };
                result
                    .diff
                    .path(0, row)
                    .or_else(|| result.diff.path(1, row))
            })?;
            return Some(ChangeLocation::StructuredPath { file, path });
        }
        None
    }

    /// Applies a shareable change location to this text comparison.
    ///
    /// Returns an i18n key when the location does not belong here.
    pub fn apply_change_location(
        &mut self,
        loc: &crate::core::change_explorer::ChangeLocation,
    ) -> Result<(), &'static str> {
        use crate::core::change_explorer::ChangeLocation;
        match loc {
            ChangeLocation::FolderFile { file } => {
                if self.location_file_matches(file) {
                    Ok(())
                } else {
                    Err("msg.change_location_wrong_file")
                }
            }
            ChangeLocation::TextHunk { file, block } => {
                if !self.location_file_matches(file) {
                    return Err("msg.change_location_wrong_file");
                }
                let block = crate::core::change_explorer::resolve_text_hunk_block_filtered(
                    file,
                    *block,
                    &self.diff,
                    |b| b < self.diff.blocks.len() && !self.diff.blocks[b].ignored,
                )?;
                self.select_block(block);
                Ok(())
            }
            ChangeLocation::BinaryRange { .. } => Err("msg.change_location_wrong_file"),
            ChangeLocation::TableRecord { file, row, key } => {
                if !self.location_file_matches(file) {
                    return Err("msg.change_location_wrong_file");
                }
                // `offered_views` excludes the mode already shown.
                if self.view_mode() != ViewMode::Table
                    && !self.offered_views().contains(&ViewMode::Table)
                {
                    return Err("msg.change_location_not_found");
                }
                if !self.table.diff.rows.is_empty() {
                    let resolved = match key.as_deref() {
                        Some(k) => self.find_table_row_by_key(k),
                        None => (*row < self.table.diff.rows.len()).then_some(*row),
                    };
                    let Some(resolved) = resolved else {
                        return Err("msg.change_location_stale");
                    };
                    self.set_view_mode(ViewMode::Table);
                    self.table.pending_location_row = None;
                    self.table.pending_location_key = None;
                    self.select_table_row(
                        resolved,
                        self.active_pane.min(self.n().saturating_sub(1)),
                        0,
                    );
                    return Ok(());
                }
                // Empty during keyed recompute / before first paint: defer like Tree Goto.
                self.set_view_mode(ViewMode::Table);
                self.table.pending_location_row = Some(*row);
                self.table.pending_location_key = key.clone();
                Ok(())
            }
            ChangeLocation::StructuredPath { file, path } => {
                if !self.location_file_matches(file) {
                    return Err("msg.change_location_wrong_file");
                }
                if self.view_mode() != ViewMode::Tree
                    && !self.offered_views().contains(&ViewMode::Tree)
                {
                    return Err("msg.change_location_not_found");
                }
                let paths = [Some(path.clone()), Some(path.clone())];
                let format = self.analysis_format();
                let keys = format!(
                    "{}\u{1f}{}",
                    format.map(|f| f.label()).unwrap_or(""),
                    self.tree.view.applied_keys.trim()
                );
                let cache_current = self
                    .tree
                    .cache
                    .as_ref()
                    .is_some_and(|(g, k, r)| *g == self.layout_gen && *k == keys && r.is_ok());
                if cache_current {
                    let Some((_, _, Ok(result))) = self.tree.cache.as_ref() else {
                        return Err("msg.change_location_not_found");
                    };
                    let Some(row) = result.diff.row_at_path(&paths) else {
                        return Err("msg.change_location_stale");
                    };
                    let diff = result.diff.clone();
                    self.set_view_mode(ViewMode::Tree);
                    self.tree.cursor = None;
                    self.tree.pending_path = None;
                    self.tree.view.select(&diff, row);
                    self.tree_active = true;
                    return Ok(());
                }
                // Stale, cold, or evicted: switch to Tree and select once tree_ui fills cache.
                self.set_view_mode(ViewMode::Tree);
                self.tree.cursor = None;
                self.tree.pending_path = Some(path.clone());
                Ok(())
            }
        }
    }

    fn location_file_matches(&self, file: &str) -> bool {
        let want = file.replace('\\', "/");
        let base = std::path::Path::new(&want)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(file);
        let path_ok = |s: &str| {
            if s == want {
                return true;
            }
            if !want.contains('/') {
                return std::path::Path::new(s).file_name().and_then(|n| n.to_str()) == Some(base);
            }
            // Path-component suffix: avoids `mylib/util.rs` matching `lib/util.rs`.
            let path: Vec<_> = std::path::Path::new(s).components().collect();
            let suffix: Vec<_> = std::path::Path::new(&want).components().collect();
            path.len() >= suffix.len() && path[path.len() - suffix.len()..] == suffix[..]
        };
        self.panes.iter().any(|p| {
            p.doc
                .path
                .as_ref()
                .is_some_and(|path| path_ok(&path.to_string_lossy().replace('\\', "/")))
        }) || self.title().split(" ↔ ").any(|part| {
            let name = part.trim().trim_end_matches('*');
            name == want || (!want.contains('/') && name == base)
        })
    }

    /// Works out the edited lines of every pane, when they are marked.
    fn update_edited(&mut self, changed: Option<&[usize]>) {
        for (index, pane) in self.panes.iter_mut().enumerate() {
            if changed.is_some_and(|panes| !panes.contains(&index)) {
                continue;
            }
            pane.edited = if self.edit_markers {
                edited_lines(&pane.baseline, &pane.doc.lines)
            } else {
                HashSet::new()
            };
        }
    }

    fn review_within_budget(&self) -> bool {
        self.panes.iter().all(|pane| {
            let mut bytes = 0usize;
            pane.doc.lines.iter().enumerate().all(|(i, line)| {
                let ending = if i + 1 < pane.doc.lines.len() || pane.doc.final_newline {
                    if pane.doc.preserve_eols {
                        pane.doc.line_eol(i).map_or(0, |e| e.as_str().len())
                    } else {
                        pane.doc.eol.as_str().len()
                    }
                } else {
                    0
                };
                bytes = bytes.saturating_add(line.len()).saturating_add(ending);
                bytes as u64 <= crate::core::analysis::MAX_FILE
            })
        })
    }
    pub fn restore_review_cursor(&mut self) {
        let Some(id) = self
            .review_decision
            .as_ref()
            .and_then(|review| review.current_hunk.clone())
        else {
            return;
        };
        if !self.review_within_budget() {
            if let Some(review) = &mut self.review_decision {
                review.stale = true;
                self.review_dirty = true;
            }
            return;
        }
        let matches: Vec<_> = self
            .diff
            .blocks
            .iter()
            .enumerate()
            .take(1000)
            .filter_map(|(i, block)| (self.review_hunk_id(block) == id).then_some(i))
            .collect();
        if matches.len() == 1 && self.diff.blocks.len() <= 1000 {
            self.select_block(matches[0]);
        } else if let Some(review) = &mut self.review_decision {
            review.stale = true;
            self.review_dirty = true;
        }
    }
    fn review_hunk_id(&self, block: &crate::core::diff::Block) -> String {
        let context: Vec<_> = self
            .panes
            .iter()
            .zip(&block.ranges)
            .map(|(p, r)| {
                let start = r.start.saturating_sub(2);
                let end = (r.end + 2).min(p.doc.lines.len());
                (&p.doc.lines[start..end], &p.doc.lines[r.clone()])
            })
            .collect();
        crate::core::analysis::identity(&(context, &self.opts))
    }
    /// Which change difference `b` is, in words.
    fn change_kind(&self, b: usize) -> &'static str {
        let blk = &self.diff.blocks[b];
        if self.n() == 3 {
            return match blk.kind {
                BlockKind::LeftOnly => tr("changes.left"),
                BlockKind::RightOnly => tr("changes.right"),
                BlockKind::BothSame => tr("changes.both_same"),
                BlockKind::Compatible => tr("changes.compatible"),
                BlockKind::Conflict if self.is_open_conflict(b) => tr("changes.conflict"),
                BlockKind::Conflict => tr("changes.resolved"),
                BlockKind::Diff => tr("changes.changed"),
            };
        }
        match (blk.ranges[0].is_empty(), blk.ranges[1].is_empty()) {
            (true, _) => tr("changes.added"),
            (_, true) => tr("changes.removed"),
            _ => tr("changes.changed"),
        }
    }

    /// The lines of difference `b` on each side, from 1: "4–7 ↔ 4", a dash where a side has none.
    fn change_lines(&self, b: usize) -> String {
        let blk = &self.diff.blocks[b];
        blk.ranges[..self.n()]
            .iter()
            .map(|r| match r.len() {
                0 => "—".to_string(),
                1 => (r.start + 1).to_string(),
                _ => format!("{}–{}", r.start + 1, r.end),
            })
            .collect::<Vec<_>>()
            .join(" ↔ ")
    }

    /// The Changes tab of the drawer: each difference, its lines and what changed. Choosing
    /// one goes to it; the current one is checked and kept in view.
    fn changes_ui(&mut self, ui: &mut Ui) {
        let blocks: Vec<usize> = self.significant().collect();
        if blocks.is_empty() {
            ui.label(tr("msg.identical"));
            return;
        }
        let row_h = widgets::pick_row_height() + ui.spacing().item_spacing.y;
        let current = self
            .cur_block
            .and_then(|c| blocks.iter().position(|&b| b == c));
        let mut area = egui::ScrollArea::vertical()
            .id_salt(self.id.with("changes"))
            .auto_shrink(false);
        if self.changes_shown != self.cur_block {
            self.changes_shown = self.cur_block;
            if let Some(i) = current {
                let view = ui.available_height();
                area = area.vertical_scroll_offset((i as f32 * row_h - view / 2.0).max(0.0));
            }
        }
        let mut chosen = None;
        area.show_rows(
            ui,
            row_h - ui.spacing().item_spacing.y,
            blocks.len(),
            |ui, rows| {
                for i in rows {
                    let b = blocks[i];
                    let label = format!("{}   {}", self.change_lines(b), self.change_kind(b));
                    if widgets::pick_row(ui, Some(i) == current, None, &label, false).clicked() {
                        chosen = Some(b);
                    }
                }
            },
        );
        if let Some(b) = chosen {
            self.select_block(b);
            self.changes_shown = Some(b);
        }
    }

    fn hunk_review_ui(&mut self, ui: &mut Ui) {
        use crate::core::review_state::{Decision, State};
        if self.review_decision.is_none() {
            return;
        }
        {
            if !self.review_within_budget() {
                ui.label(tr("analysis.too_large"));
                return;
            }
            let Some(block) = self.cur_block.and_then(|i| self.diff.blocks.get(i)) else {
                ui.label(tr("workspace.select_hunk"));
                return;
            };
            let id = self.review_hunk_id(block);
            if let Some(review) = &mut self.review_decision {
                if review.current_hunk.as_deref() != Some(&id) {
                    review.current_hunk = Some(id.clone());
                    self.review_dirty = true;
                }
            }
            let ambiguous = self.diff.blocks.len() > 1000
                || self
                    .diff
                    .blocks
                    .iter()
                    .filter(|b| self.review_hunk_id(b) == id)
                    .take(2)
                    .count()
                    > 1;
            let mut decision = self
                .review_decision
                .as_ref()
                .unwrap()
                .hunks
                .get(&id)
                .map(|d| (**d).clone())
                .unwrap_or_default();
            let mut changed = false;
            ui.horizontal_wrapped(|ui| {
                for state in State::ALL {
                    // Chips, as the other choices of one of several are.
                    if widgets::filter_chip(
                        ui,
                        decision.state == state,
                        tr(state.key()),
                        None,
                        None,
                    )
                    .clicked()
                    {
                        decision.id = id.clone();
                        decision.fingerprint = id.clone();
                        decision.state = if ambiguous { State::NeedsAction } else { state };
                        decision.stale = ambiguous;
                        changed = true;
                    }
                }
            });
            changed |= ui
                .add(
                    egui::TextEdit::multiline(&mut decision.comment)
                        .hint_text(tr("workspace.comment"))
                        .char_limit(4096)
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                )
                .changed();
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut decision.rationale)
                        .hint_text(tr("workspace.rationale"))
                        .char_limit(4096)
                        .desired_width(f32::INFINITY),
                )
                .changed();
            if ambiguous || decision.stale {
                ui.colored_label(ui.visuals().warn_fg_color, tr("workspace.ambiguous"));
            }
            if changed {
                let file = self.review_decision.as_mut().unwrap();
                file.hunks.insert(id, Box::new(Decision { ..decision }));
                if file.state == State::Unreviewed {
                    file.state = State::InReview;
                }
                self.review_dirty = true;
            }
        }
    }

    /// Merge verification of a 3-way compare: keeps its background work going, and draws the
    /// panel when given a place for it.
    fn verification_ui(&mut self, ui: Option<&mut Ui>, cfg: &Config) {
        if self.merge_validation_generation != Some(self.layout_gen) {
            self.merge_validation = None;
        }
        use crate::core::{analysis, merge_validation as mv};
        if self
            .merge_preview_job
            .as_ref()
            .is_some_and(|(generation, _)| *generation != self.layout_gen)
        {
            self.merge_preview_job = None;
        }
        if let Some((_, task)) = &mut self.merge_preview_job {
            if let Some(result) = task.poll() {
                match result {
                    Ok(plan) => {
                        self.merge_preview = Some(Box::new(plan));
                        self.merge_freshness = None;
                        self.merge_validation = None;
                    }
                    Err(e) => self.status = e.to_string(),
                };
                self.merge_preview_job = None;
            }
        }

        if self.n() == 3 {
            if self
                .merge_freshness
                .is_none_or(|(generation, _)| generation != self.layout_gen)
            {
                let current = self.merge_preview.as_ref().is_some_and(|plan| {
                    plan.rules == self.opts
                        && [0, 2].into_iter().all(|side| {
                            plan.inputs.get(side).is_some_and(|(_, digest)| {
                                *digest == mv::doc_fingerprint(&self.panes[side].doc)
                            })
                        })
                });
                self.merge_freshness = Some((self.layout_gen, current));
            }
            let plan_current = self.merge_preview.is_some()
                && self.merge_freshness.is_some_and(|(_, current)| current);
            let Some(ui) = ui else { return };
            {
                ui.horizontal(|ui| {
                    if widgets::bar_secondary_button(ui, tr("analysis.preview_merge")).clicked() {
                        self.merge_preview = None;
                        self.merge_validation = None;
                        let docs: Vec<_> = self.panes.iter().map(|p| p.doc.clone()).collect();
                        let cfg = cfg.clone();
                        let opts = self.opts.clone();
                        let sync = self.sync_points.clone();
                        self.merge_preview_job = Some((
                            self.layout_gen,
                            super::analysis::Task::start(move |cancel, _| {
                                analysis::check_cancel(cancel)?;
                                anyhow::ensure!(
                                    docs.iter()
                                        .all(|d| d.text().len() as u64 <= analysis::MAX_FILE),
                                    "{}",
                                    tr("analysis.too_large")
                                );
                                let mut view = Self::new(docs, &cfg);
                                view.opts = opts;
                                view.sync_points = sync;
                                let plan = view.preview_merge(&cfg)?;
                                analysis::check_cancel(cancel)?;
                                Ok(plan)
                            }),
                        ));
                    }
                    if ui
                        .add_enabled_ui(plan_current, |ui| {
                            widgets::bar_secondary_button(ui, tr("analysis.validate_result"))
                        })
                        .inner
                        .clicked()
                    {
                        let plan = self.merge_preview.as_ref().unwrap();
                        if let Some(path) = &self.panes[1].doc.path {
                            match mv::validate_file(plan, path) {
                                Ok(report) => {
                                    self.merge_validation = Some(Box::new(report));
                                    self.merge_validation_generation = Some(self.layout_gen);
                                }
                                Err(e) => self.status = e.to_string(),
                            }
                        } else {
                            self.status = tr("analysis.save_result_first").into();
                        }
                    }
                    if ui
                        .add_enabled_ui(self.merge_preview.is_some(), |ui| {
                            widgets::bar_secondary_button(ui, tr("analysis.export"))
                        })
                        .inner
                        .clicked()
                    {
                        if let Some(path) = rfd::FileDialog::new()
                            .set_file_name("merge-plan.json")
                            .ask_save()
                        {
                            let inputs = self
                                .panes
                                .iter()
                                .filter_map(|p| p.doc.path.clone())
                                .collect::<Vec<_>>();
                            if let Some(report) = &self.merge_validation {
                                if let Err(e) = analysis::report(report, &path, &inputs) {
                                    self.status = e.to_string();
                                }
                            } else if let Some(plan) = &self.merge_preview {
                                if let Err(e) = analysis::report(plan, &path, &inputs) {
                                    self.status = e.to_string();
                                }
                            }
                        }
                    }
                });
                if let Some((_, task)) = &self.merge_preview_job {
                    task.status(ui);
                }
                ui.small(tr("analysis.mechanical_only"));
                if self.merge_preview.is_some() && !plan_current {
                    ui.colored_label(ui.visuals().warn_fg_color, tr("analysis.repreview"));
                }
                if let Some(plan) = &self.merge_preview {
                    ui.label(format!(
                        "{}: {}",
                        tr("analysis.planned_changes"),
                        plan.actions.len()
                    ));
                    if let Some(preview) = &plan.preview {
                        egui::CollapsingHeader::new(tr("analysis.preview"))
                            .icon(widgets::collapse_chevron)
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical()
                                    .max_height(160.0)
                                    .show(ui, |ui| {
                                        let excerpt = preview
                                            .lines()
                                            .take(200)
                                            .map(|line| line.chars().take(500).collect::<String>())
                                            .collect::<Vec<_>>()
                                            .join("\n");
                                        ui.monospace(excerpt);
                                        ui.small(tr("analysis.preview_limit"));
                                    });
                            });
                    }
                    let status = self
                        .merge_validation
                        .as_ref()
                        .map_or(mv::ValidationStatus::NotRun, |r| r.status.clone());
                    ui.label(tr(match status {
                        mv::ValidationStatus::NotRun => "analysis.not_run",
                        mv::ValidationStatus::Passed => "analysis.passed",
                        mv::ValidationStatus::Warning => "analysis.warning",
                        mv::ValidationStatus::Failed => "analysis.failed",
                    }));
                    let findings = self
                        .merge_validation
                        .as_ref()
                        .map_or(&plan.findings, |r| &r.findings);
                    let mut navigate = None;
                    egui::ScrollArea::vertical()
                        .max_height(120.0)
                        .show(ui, |ui| {
                            for finding in findings {
                                if ui
                                    .selectable_label(
                                        false,
                                        format!(
                                            "{} · {} · {}",
                                            finding.severity.label(),
                                            if finding.mechanical {
                                                tr("analysis.mechanical")
                                            } else {
                                                tr("analysis.heuristic")
                                            },
                                            finding.shown_message()
                                        ),
                                    )
                                    .clicked()
                                {
                                    navigate = finding.row;
                                }
                            }
                        });
                    if let Some(row) = navigate {
                        self.cursor_row = Some(row);
                        self.scroll_to = Some(row);
                        self.cur_block = self.diff.rows.get(row).and_then(|r| r.block());
                    }
                }
            }
        }
    }

    /// The side panels this compare has: hunk review for a reviewed file, merge verification
    /// for a 3-way compare.
    fn panel_tabs(&self) -> Vec<(TextPanel, &'static str)> {
        let mut tabs = Vec::new();
        if self.review_decision.is_some() {
            tabs.push((TextPanel::Review, tr("workspace.hunk_title")));
        }
        if self.n() == 3 {
            tabs.push((TextPanel::Verification, tr("analysis.merge_verification")));
        }
        // The differences of the lines; tables, and the Tree and Formatted views, have their own.
        if self.n() >= 2 && !self.table_mode && !self.tree_active && !self.formatted_active {
            tabs.push((TextPanel::Changes, tr("changes.title")));
        }
        tabs
    }

    /// The Text / Semantic switch of JSON, XML, TOML and YAML compares, and the semantic view.
    /// Returns true when the semantic view took the place of the text panes.
    /// The data format the Semantic and Tree views read these files as: JSON, XML, YAML or
    /// TOML, when two or three files are compared.
    fn analysis_format(&self) -> Option<crate::core::semantic::Format> {
        use crate::core::semantic;
        if !matches!(self.n(), 2 | 3) {
            return None;
        }
        self.panes.first().and_then(|p| {
            let hint = p
                .doc
                .syntax
                .as_ref()
                .map(|extension| std::path::PathBuf::from(format!("source.{extension}")));
            let path = p.doc.path.as_deref().or(hint.as_deref());
            path.and_then(|path| {
                semantic::Format::of_extension(&text::extension(path))
                    .filter(|f| matches!(f, semantic::Format::Toml | semantic::Format::Yaml))
            })
            .or_else(|| {
                // Enough of the start to tell an HTML page from an XML document: the doctype
                // may follow an XML declaration, a comment or a blank line.
                let mut head = String::new();
                for line in p.doc.lines.iter().take(8) {
                    if head.len() >= 512 {
                        break;
                    }
                    head.push_str(line);
                    head.push('\n');
                }
                if crate::core::prettify::is_html(path, &head) {
                    // HTML is not one of the formats these views read.
                    return None;
                }
                crate::core::prettify::detect(path, &head).map(|f| match f {
                    crate::core::prettify::Format::Json => semantic::Format::Json,
                    crate::core::prettify::Format::Xml => semantic::Format::Xml,
                })
            })
        })
    }

    fn analysis_ui(&mut self, ui: &mut Ui, format: Option<crate::core::semantic::Format>) -> bool {
        self.tree_active = false;
        let Some(format) = format else {
            return false;
        };
        // Text, Semantic and Tree are chosen in the toolbar.
        self.tree_mode &= self.n() == 2;
        if !self.tree_mode && !self.semantic_mode {
            return false;
        }
        // Inset from the window's edges, as the toolbar and the bars above the panes are.
        let side = theme::space::MD;
        egui::Frame::new()
            .inner_margin(egui::Margin {
                left: side,
                right: side,
                top: 0,
                bottom: 0,
            })
            .show(ui, |ui| {
                if self.tree_mode {
                    self.tree_ui(ui, format);
                } else {
                    self.semantic_ui(ui, format);
                }
            });
        true
    }

    /// The Semantic view: what changed in the structure of JSON, YAML, TOML or XML.
    fn semantic_ui(&mut self, ui: &mut Ui, format: crate::core::semantic::Format) {
        use crate::core::{analysis, semantic};
        // While the array key is being typed, the report keeps the key it was made with. The
        // field stays shown while a report is made, so typing in it goes on.
        let typed_id = self.id.with("array_key_typed");
        if format.keyed() {
            ui.horizontal(|ui| {
                let label = tr("analysis.array_key");
                ui.label(label);
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.semantic_array_key)
                        .hint_text(tr("analysis.array_key_hint"))
                        .char_limit(256)
                        .desired_width(160.0),
                );
                let key = self.semantic_array_key.as_str();
                response.widget_info(|| {
                    let mut info = egui::WidgetInfo::text_edit(true, key, key, "");
                    info.label = Some(label.into());
                    info
                });
                let now = ui.input(|i| i.time);
                if response.changed() {
                    ui.data_mut(|d| d.insert_temp(typed_id, now));
                }
                if let Some(typed) = ui.data(|d| d.get_temp::<f64>(typed_id)) {
                    const PAUSE: f64 = 0.3;
                    let waited = now - typed;
                    if waited >= PAUSE || response.lost_focus() {
                        ui.data_mut(|d| d.remove::<f64>(typed_id));
                        ui.ctx().request_repaint();
                    } else {
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_secs_f64(
                                PAUSE - waited,
                            ));
                    }
                }
            });
        }
        let typing = ui.data(|d| d.get_temp::<f64>(typed_id)).is_some();
        let options = match self.semantic_cache.as_ref().filter(|_| typing) {
            Some((_, report)) => report.options().clone(),
            None => semantic::Options {
                array_key: Some(self.semantic_array_key.trim().to_owned())
                    .filter(|k| !k.is_empty()),
            },
        };
        if self
            .semantic_batch
            .as_ref()
            .is_some_and(|(generation, key, _)| {
                *generation != self.layout_gen || key != &options || typing
            })
        {
            self.semantic_batch = None;
        }
        if self
            .semantic_cache
            .as_ref()
            .is_none_or(|(generation, report)| {
                *generation != self.layout_gen || report.options() != &options
            })
            && self
                .semantic_job
                .as_ref()
                .is_none_or(|(generation, _)| *generation != self.layout_gen)
        {
            let docs: Vec<_> = self.panes.iter().map(|p| p.doc.text()).collect();
            let job_options = options.clone();
            self.semantic_job = Some((
                self.layout_gen,
                super::analysis::Task::start(move |cancel, _| {
                    analysis::check_cancel(cancel)?;
                    let report = match &docs[..] {
                        [a, b] => {
                            Structured::Two(semantic::compare_with(a, b, format, &job_options))
                        }
                        [left, base, right] => {
                            Structured::Three(semantic::three_way::compare_three(
                                left,
                                base,
                                right,
                                format,
                                &job_options,
                            ))
                        }
                        _ => anyhow::bail!("Semantic comparison takes two or three files"),
                    };
                    analysis::check_cancel(cancel)?;
                    Ok(report)
                }),
            ));
        }
        if let Some((generation, task)) = &mut self.semantic_job {
            if let Some(result) = task.poll() {
                let report = result.unwrap_or_else(|e| {
                    self.status = e.to_string();
                    Structured::Two(semantic::SemanticReport {
                        version: 1,
                        format,
                        changes: Vec::new(),
                        errors: vec![e.to_string()],
                        policies: Vec::new(),
                        options: options.clone(),
                        notes: Vec::new(),
                    })
                });
                // a page of the same report stays shown after a value is copied
                if self
                    .semantic_cache
                    .as_ref()
                    .is_none_or(|(_, old)| old.options() != report.options())
                {
                    self.semantic_page = 0;
                }
                self.semantic_cache = Some((*generation, report));
                self.semantic_job = None;
            }
        }
        if let Some((_, task)) = &self.semantic_job {
            task.status(ui);
            return;
        }
        let Some((generation, report)) = self.semantic_cache.take() else {
            ui.label(&self.status);
            return;
        };
        ui.add_space(theme::space::SM as f32);
        // Wrapped, so the whole policy shows in a narrow window.
        ui.add(
            egui::Label::new(egui::RichText::new(tr("analysis.semantic_policy")).small()).wrap(),
        );
        ui.add_space(theme::space::XS as f32);
        if let Some(message) = &self.semantic_message {
            ui.colored_label(widgets::pal(ui).warning, message);
        }
        let mut action = None;
        match &report {
            Structured::Two(r) => self.semantic_two_ui(ui, r, &mut action),
            Structured::Three(r) => self.semantic_three_ui(ui, r, &mut action),
        }
        self.semantic_cache = Some((generation, report));
        match action {
            Some(SemanticAction::Jump(side, line)) => {
                self.show_line(side, line);
                self.semantic_mode = false;
            }
            Some(SemanticAction::Copy(change, from)) => {
                let to = 1 - from;
                if self.writable(to) {
                    let docs = [self.panes[0].doc.text(), self.panes[1].doc.text()];
                    let copied =
                        semantic::write::copy_change(&change, [&docs[0], &docs[1]], format, from);
                    self.semantic_copied(to, copied);
                }
            }
            Some(SemanticAction::Take(entry, side)) if self.writable(1) => {
                let docs: Vec<_> = self.panes.iter().map(|p| p.doc.text()).collect();
                let taken =
                    semantic::three_way::take(&entry, side, [&docs[0], &docs[1], &docs[2]], format);
                self.semantic_copied(1, taken);
            }
            Some(SemanticAction::Take(..)) | None => {}
        }
    }

    /// Moves the cursor of the text panes to 0-based `line` of pane `side`.
    fn show_line(&mut self, side: usize, line: usize) {
        self.active_pane = side;
        self.cursor_row = self
            .diff
            .rows
            .iter()
            .position(|r| r.line(side) == Some(line));
        self.scroll_to = self.cursor_row;
        self.sel_anchor = None;
        self.cur_block = self
            .cursor_row
            .and_then(|row| self.diff.rows[row].block())
            .filter(|&b| !self.diff.blocks[b].ignored);
    }

    /// The Word documents or workbooks the panes show, when every pane shows one of the same
    /// kind read from its file.
    fn documents(&self) -> Option<Vec<std::path::PathBuf>> {
        if !matches!(self.n(), 2 | 3) {
            return None;
        }
        self.panes
            .iter()
            .map(|p| {
                p.doc
                    .path
                    .clone()
                    .filter(|path| p.doc.read_only && formatted_kind(path).is_some())
            })
            .collect::<Option<Vec<_>>>()
            .filter(|paths| {
                let kind = formatted_kind(&paths[0]);
                paths.iter().all(|p| formatted_kind(p) == kind)
            })
    }

    /// The Text / Table switch of CSV, TSV and spreadsheet compares, where the other views have
    /// their own switch; a workbook that has a Formatted view too has it on the same switch,
    /// which [`Self::formatted_ui`] then leaves out.
    fn table_tabs(&mut self, documents: bool) {
        if self.table_delim.is_none() {
            return;
        }
        // Text, Table and Formatted are chosen in the toolbar.
        self.formatted_mode &= documents;
    }

    /// The Text / Formatted switch of Word document, workbook and PDF compares, and the
    /// Formatted view: the files as Markdown, block by block side by side, with their tables
    /// drawn as tables, merged cells included; a workbook is a heading and a table for each sheet,
    /// a PDF is read from the structure it is tagged with. Made in the background and kept until
    /// a file or the compare options change. Returns true when the Formatted view took the place
    /// of the text panes.
    fn formatted_ui(
        &mut self,
        ui: &mut Ui,
        cfg: &Config,
        c: &Colors,
        documents: Option<Vec<std::path::PathBuf>>,
    ) -> bool {
        self.formatted_active = false;
        let Some(paths) = documents else {
            return false;
        };
        // Text and Formatted are chosen in the toolbar.
        if !self.formatted_mode {
            return false;
        }
        self.formatted_active = true;
        let key = FormattedKey::of(&paths, &self.opts);
        self.formatted.discard_stale_job(&key);
        let made = self.formatted.view.as_ref().is_some_and(|(k, _)| *k == key)
            || self.formatted.job.as_ref().is_some_and(|(k, _)| *k == key);
        if !made {
            let opts = self.opts.clone();
            self.formatted.job = Some((
                key,
                super::analysis::Task::start(move |cancel, _| {
                    if formatted_kind(&paths[0]) == Some(FormattedKind::Presentation) {
                        let documents = paths
                            .iter()
                            .map(|path| crate::core::extract::pptx_blocks(path, Some(cancel)))
                            .collect::<anyhow::Result<Vec<_>>>()?;
                        return Ok((Prepared::presentations(documents, &opts), false));
                    }
                    let mut inferred = false;
                    let pages = paths
                        .iter()
                        .map(|p| match formatted_kind(p) {
                            Some(FormattedKind::Workbook) => {
                                crate::core::extract::xlsx_blocks(p, Some(cancel))
                            }
                            Some(FormattedKind::Pdf) => {
                                let (blocks, approximate) =
                                    crate::core::extract::pdf_blocks(p, Some(cancel))?;
                                inferred |= approximate;
                                Ok(blocks)
                            }
                            _ => crate::core::extract::docx_blocks(p, Some(cancel)),
                        })
                        .collect::<anyhow::Result<Vec<_>>>()?;
                    Ok((Prepared::new(pages, &opts), inferred))
                }),
            ));
        }
        let finished = self
            .formatted
            .job
            .as_mut()
            .and_then(|(key, task)| task.poll().map(|result| (key.clone(), result)));
        if let Some((key, result)) = finished {
            self.formatted.job = None;
            let labels = self.panes.iter().map(|p| p.doc.title()).collect();
            let names = self.panes.iter().map(|p| pane_name(&p.doc)).collect();
            let view = result
                // The toolbar above steps through its differences and says where it is.
                .map(|(prepared, inferred)| {
                    self.formatted.inferred = inferred;
                    MarkdownView::from_prepared(prepared, labels)
                        .with_header_names(names)
                        .hosted()
                })
                .map_err(|e| {
                    // A file without a text layer is nothing gone wrong: it is a note.
                    self.formatted.no_text = e
                        .downcast_ref::<crate::core::extract::NoTextLayer>()
                        .is_some();
                    format!("{e:#}")
                });
            self.formatted.view = Some((key, view));
        }
        if let Some((_, task)) = &self.formatted.job {
            task.status(ui);
            // the last view stays shown while the next is made
            if self.formatted_busy() {
                return true;
            }
        }
        match &mut self.formatted.view {
            Some((_, Ok(view))) => {
                if self.formatted.inferred {
                    let color = widgets::pal(ui).text_dim;
                    widgets::info_bar(ui, Icon::Help, tr("text.pdf_inferred"), color);
                }
                view.middle_is_base = self.middle_is_base;
                view.ui(ui, c, cfg.location_lane());
                if let Some(forward) = view.step_file.take() {
                    self.step_file = Some(forward);
                }
            }
            Some((_, Err(error))) => {
                let p = widgets::pal(ui);
                if self.formatted.no_text {
                    widgets::empty_state(
                        ui,
                        widgets::StateMark::Icon(Icon::Help),
                        error.as_str(),
                        None,
                        p.text,
                        |ui| {
                            if widgets::bar_secondary_button(ui, tr("analysis.text_fallback"))
                                .clicked()
                            {
                                self.formatted_mode = false;
                                self.formatted_active = false;
                                ui.ctx().request_repaint();
                            }
                        },
                    );
                } else {
                    widgets::error_state(ui, error.as_str(), None, |ui| {
                        if widgets::bar_secondary_button(ui, tr("analysis.text_fallback")).clicked()
                        {
                            self.formatted_mode = false;
                            self.formatted_active = false;
                            ui.ctx().request_repaint();
                        }
                    });
                }
            }
            None => {}
        }
        true
    }

    /// The Tree view of two XML, JSON, YAML or TOML files, made in the background and kept
    /// until the files or the key rules change.
    fn tree_ui(&mut self, ui: &mut Ui, format: crate::core::semantic::Format) {
        use super::xml_tree_view::{TreeAction, TreeResult};
        use crate::core::semantic::xml_tree::{TreeDiff, TreeOptions};
        self.tree_active = true;
        let values = format != crate::core::semantic::Format::Xml;
        self.tree.view.values = values;
        // What the view pairs and counts is behind the About button of its toolbar, and in the
        // details pane while no row is selected.
        ui.add_space(theme::space::SM as f32);
        let keys = self.tree.view.applied_keys.trim().to_owned();
        let options = TreeOptions::parse(&keys);
        // a comparison of one format is not kept for another
        let keys = format!("{}\u{1f}{keys}", format.label());
        let want = (self.layout_gen, keys.clone());
        let made =
            |entry: Option<(u64, &String)>| entry.is_some_and(|(g, k)| (g, k.clone()) == want);
        if let Ok(options) = &options {
            if !made(self.tree.cache.as_ref().map(|c| (c.0, &c.1)))
                && !made(self.tree.job.as_ref().map(|j| (j.0, &j.1)))
            {
                let docs = [self.panes[0].doc.text(), self.panes[1].doc.text()];
                let options = options.clone();
                self.tree.job = Some((
                    self.layout_gen,
                    keys.clone(),
                    super::analysis::Task::start(move |cancel, _| {
                        let [a, b] = docs;
                        let diff = TreeDiff::compare_as(&a, &b, format, &options, cancel)?;
                        Ok(TreeResult {
                            diff,
                            sources: [a, b],
                            format,
                        })
                    }),
                ));
            }
        }
        if let Some((generation, keys, task)) = &mut self.tree.job {
            if let Some(result) = task.poll() {
                self.tree.cache = Some((
                    *generation,
                    std::mem::take(keys),
                    result.map(Box::new).map_err(|e| format!("{e:#}")),
                ));
                self.tree.job = None;
            }
        }
        if let Err(e) = &options {
            ui.colored_label(widgets::pal(ui).danger, e.to_string());
        }
        if let Some((_, _, task)) = &self.tree.job {
            task.status(ui);
            // the last comparison stays shown, so typing a key rule goes on
            if !matches!(self.tree.cache, Some((_, _, Ok(_)))) {
                ui.horizontal(|ui| self.tree.view.keys_ui(ui));
                self.tree.view.keys_alone = true;
                return;
            }
        }
        let Some((generation, keys, result)) = self.tree.cache.take() else {
            return;
        };
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                let mut retry = false;
                widgets::error_state(ui, &error, None, |ui| {
                    ui.horizontal(|ui| {
                        if widgets::bar_secondary_button(ui, tr("analysis.text_fallback")).clicked()
                        {
                            self.tree_mode = false;
                            self.tree.pending_path = None;
                        }
                        retry =
                            widgets::bar_secondary_button(ui, tr("analysis.tree_retry")).clicked();
                    });
                });
                if !retry {
                    self.tree.cache = Some((generation, keys, Err(error)));
                }
                return;
            }
        };
        if let Some((side, line)) = self.tree.cursor.take() {
            self.tree.view.attach(&result.diff);
            if let Some(row) = result.diff.row_at_line(side, line) {
                self.tree.view.select(&result.diff, row);
            }
        }
        if let Some(path) = self.tree.pending_path.take() {
            // Wait for the cache that matches this layout/keys; keep pending otherwise.
            if (generation, keys.as_str()) == (want.0, want.1.as_str()) {
                self.tree.view.attach(&result.diff);
                let paths = [Some(path.clone()), Some(path)];
                match result.diff.row_at_path(&paths) {
                    Some(row) => self.tree.view.select(&result.diff, row),
                    None => {
                        self.tree.view.message =
                            Some(crate::i18n::tr("msg.change_location_stale").to_owned());
                    }
                }
            } else {
                self.tree.pending_path = Some(path);
            }
        }
        let titles = [self.panes[0].doc.title(), self.panes[1].doc.title()];
        self.tree.view.owner = Some(self.id);
        let action = self
            .tree
            .view
            .ui(ui, &result, [titles[0].as_str(), titles[1].as_str()]);
        self.tree.cache = Some((generation, keys, Ok(result)));
        match action {
            Some(TreeAction::Jump(side, line)) => {
                self.show_line(side, line.saturating_sub(1));
                self.tree_mode = false;
                self.tree_active = false;
                self.tree.pending_path = None;
            }
            None => {}
        }
    }

    /// Puts the text a semantic copy made into pane `to`, or says why there is none.
    fn semantic_copied(
        &mut self,
        to: usize,
        result: Result<String, crate::core::semantic::write::Refusal>,
    ) {
        use crate::core::semantic::write::Refusal;
        match result {
            Ok(text) => {
                self.semantic_message = None;
                self.replace_source(to, text);
            }
            Err(refusal) => {
                self.semantic_message = Some(
                    tr(match refusal {
                        Refusal::Moved => "analysis.copy_moved",
                        Refusal::Stale => "analysis.copy_stale",
                        Refusal::NoEdit => "analysis.copy_no_edit",
                    })
                    .to_owned(),
                )
            }
        }
    }

    /// Errors, notes, filters and the paged tree of a semantic report of two files.
    fn semantic_two_ui(
        &mut self,
        ui: &mut Ui,
        report: &crate::core::semantic::SemanticReport,
        action: &mut Option<SemanticAction>,
    ) {
        use crate::core::semantic;
        if !report.errors.is_empty() {
            let detail = report.errors.join("\n");
            widgets::error_state(ui, &detail, None, |ui| {
                if widgets::bar_secondary_button(ui, tr("analysis.text_fallback")).clicked() {
                    self.semantic_mode = false;
                }
            });
            return;
        }
        ui.horizontal_wrapped(|ui| {
            use super::xml_tree_view::filter_chip;
            let pal = widgets::pal(ui);
            let c = crate::ui::theme::colors(ui.visuals().dark_mode);
            let all = self.semantic_filter.is_none();
            if filter_chip(ui, all, tr("analysis.all"), report.changes.len(), None).clicked() {
                self.semantic_filter = None;
            }
            for (kind, key, dot) in [
                (
                    semantic::ChangeKind::Added,
                    "analysis.added",
                    c.added_marker,
                ),
                (
                    semantic::ChangeKind::Removed,
                    "analysis.removed",
                    c.removed_marker,
                ),
                (
                    semantic::ChangeKind::Modified,
                    "analysis.modified",
                    c.modified,
                ),
                (
                    semantic::ChangeKind::TypeChanged,
                    "analysis.type_changed",
                    pal.warning,
                ),
                (semantic::ChangeKind::Moved, "analysis.moved", c.moved),
            ] {
                let n = report.changes.iter().filter(|c| c.kind == kind).count();
                let on = self.semantic_filter.as_ref() == Some(&kind);
                if filter_chip(ui, on, tr(key), n, Some(dot)).clicked() {
                    self.semantic_filter = if on { None } else { Some(kind) };
                }
            }
            // An action, not a filter: at the far end of the row, apart from the chips.
            let export = ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                widgets::compact_icon_button(ui, super::icons::Icon::Export, tr("analysis.export"))
            });
            if export.inner.clicked() {
                self.export_semantic(report);
            }
        });
        for note in &report.notes {
            ui.colored_label(widgets::pal(ui).warning, note);
        }
        if report.identical() {
            ui.label(
                egui::RichText::new(tr("analysis.semantic_identical"))
                    .color(crate::ui::theme::colors(ui.visuals().dark_mode).unchanged),
            );
        }
        let filter = self.semantic_filter.clone();
        let shown: Vec<_> = report
            .changes
            .iter()
            .filter(|change| filter.as_ref().is_none_or(|f| f == &change.kind))
            .collect();
        let page = self.semantic_pager(ui, shown.len());
        let tree = semantic::PathTree::of(page.map(|i| shown[i]));
        let writable = [0, 1].map(|p| !self.panes[p].doc.read_only);
        // Fill the panel, so the scroll bar sits at its right edge whatever the rows' width.
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                semantic_tree_ui(ui, &tree, 0, writable, action);
            });
    }

    /// Errors, notes, filters and the paged entries of a semantic report of three files.
    fn semantic_three_ui(
        &mut self,
        ui: &mut Ui,
        report: &crate::core::semantic::three_way::ThreeWayReport,
        action: &mut Option<SemanticAction>,
    ) {
        use crate::core::semantic::three_way::MergeState;
        if !report.errors.is_empty() {
            let detail = report.errors.join("\n");
            widgets::error_state(ui, &detail, None, |ui| {
                if widgets::bar_secondary_button(ui, tr("analysis.text_fallback")).clicked() {
                    self.semantic_mode = false;
                }
            });
            return;
        }
        ui.horizontal_wrapped(|ui| {
            let all = self.semantic_state_filter.is_none();
            let total = report.entries.len();
            if widgets::filter_chip(ui, all, tr("analysis.all"), Some(total), None).clicked() {
                self.semantic_state_filter = None;
            }
            let states = [
                (MergeState::Conflict, "analysis.state_conflict"),
                (MergeState::Left, "analysis.state_left"),
                (MergeState::Right, "analysis.state_right"),
                (MergeState::Both, "analysis.state_both"),
            ];
            // Counted in one pass over the entries, as their list is filtered each frame too.
            let mut counts = [0usize; 4];
            for e in &report.entries {
                if let Some(i) = states.iter().position(|(s, _)| *s == e.state) {
                    counts[i] += 1;
                }
            }
            for ((state, key), n) in states.into_iter().zip(counts) {
                let on = self.semantic_state_filter == Some(state);
                if widgets::filter_chip(ui, on, tr(key), Some(n), None).clicked() {
                    self.semantic_state_filter = if on { None } else { Some(state) };
                }
            }
            // An action, not a filter: at the far end of the row, apart from the chips.
            let export = ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                widgets::compact_icon_button(ui, super::icons::Icon::Export, tr("analysis.export"))
            });
            if export.inner.clicked() {
                self.export_semantic(report);
            }
        });
        for note in &report.notes {
            ui.colored_label(widgets::pal(ui).warning, note);
        }
        if report.identical() {
            ui.label(
                egui::RichText::new(tr("analysis.semantic_identical"))
                    .color(crate::ui::theme::colors(ui.visuals().dark_mode).unchanged),
            );
        } else {
            ui.label(trf(
                "analysis.three_way_summary",
                &[
                    ("n", report.entries.len().to_string()),
                    ("conflicts", report.conflicts().to_string()),
                ],
            ));
        }
        if self.semantic_base.is_some() && !self.panes[1].doc.read_only {
            self.semantic_batch_ui(ui, report);
        }
        let filter = self.semantic_state_filter;
        let shown: Vec<_> = report
            .entries
            .iter()
            .filter(|e| filter.is_none_or(|f| f == e.state))
            .collect();
        let page = self.semantic_pager(ui, shown.len());
        let entries = &shown[page];
        let writable = !self.panes[1].doc.read_only;
        // Fill the panel, so the scroll bar sits at its right edge whatever the rows' width.
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                three_way_ui(ui, entries, writable, action);
            });
    }

    fn semantic_batch_ui(
        &mut self,
        ui: &mut Ui,
        report: &crate::core::semantic::three_way::ThreeWayReport,
    ) {
        use crate::core::semantic::three_way;
        if let Some((_, _, state)) = &mut self.semantic_batch {
            match state {
                SemanticBatch::Planning(task) => match task.poll() {
                    None => task.status(ui),
                    Some(Ok(batch)) => {
                        *state = SemanticBatch::Preview(batch);
                        ui.ctx().request_repaint();
                    }
                    Some(Err(e)) => {
                        self.semantic_message = Some(e.to_string());
                        self.semantic_batch = None;
                    }
                },
                SemanticBatch::Preview(batch) => {
                    let mut apply = false;
                    let mut close = false;
                    ui.horizontal_wrapped(|ui| {
                        ui.label(trf(
                            "analysis.batch_summary",
                            &[
                                ("apply", batch.applied.to_string()),
                                ("skip", batch.skipped.to_string()),
                            ],
                        ));
                        if batch.applied > 0 {
                            apply =
                                widgets::primary_button(ui, tr("analysis.batch_apply")).clicked();
                        }
                        close = ui.button(tr("btn.cancel")).clicked();
                    });
                    if apply || close {
                        let text = apply.then(|| batch.text.clone());
                        self.semantic_batch = None;
                        if let Some(text) = text.filter(|_| self.writable(1)) {
                            self.semantic_copied(1, Ok(text));
                        }
                    }
                }
            }
            return;
        }
        if widgets::bar_secondary_button(ui, tr("analysis.batch_preview")).clicked() {
            let base = self.semantic_base.clone().expect("three-way base");
            let [left, middle, right] = std::array::from_fn(|i| table::source(&self.panes[i].doc));
            let options = report.options.clone();
            let format = report.format;
            self.semantic_message = None;
            self.semantic_batch = Some((
                self.layout_gen,
                options.clone(),
                SemanticBatch::Planning(super::analysis::Task::start(move |cancel, _| {
                    three_way::merge_non_conflicting(
                        [&left, &base, &right, &middle],
                        format,
                        &options,
                        || crate::core::analysis::check_cancel(cancel),
                    )
                })),
            ));
        }
    }

    /// Page buttons for `count` items, 100 a page; the range of the page shown.
    fn semantic_pager(&mut self, ui: &mut Ui, count: usize) -> std::ops::Range<usize> {
        const PAGE: usize = 100;
        let pages = count.div_ceil(PAGE).max(1);
        self.semantic_page = self.semantic_page.min(pages - 1);
        widgets::button_row(ui, |ui| {
            if widgets::icon_button_enabled(
                ui,
                self.semantic_page > 0,
                Icon::ChevronLeft,
                tr("btn.prev_page"),
            )
            .clicked()
            {
                self.semantic_page -= 1;
            }
            ui.label(format!(
                "{} {}/{} · {}",
                tr("analysis.page"),
                self.semantic_page + 1,
                pages,
                count
            ));
            if widgets::icon_button_enabled(
                ui,
                self.semantic_page + 1 < pages,
                Icon::ChevronRight,
                tr("btn.next_page"),
            )
            .clicked()
            {
                self.semantic_page += 1;
            }
            ui.small(tr("analysis.value_limit"));
        });
        let start = self.semantic_page * PAGE;
        start..(start + PAGE).min(count)
    }

    fn export_semantic(&mut self, report: &impl serde::Serialize) {
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name("semantic.json")
            .ask_save()
        {
            let inputs = self
                .panes
                .iter()
                .filter_map(|p| p.doc.path.clone())
                .collect::<Vec<_>>();
            if let Err(e) = crate::core::analysis::report(report, &path, &inputs) {
                self.status = e.to_string();
            }
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, cfg: &Config, c: &Colors) {
        self.inline_frame.clear();
        self.settle_diff_for_input(ui.ctx());
        if self.text_layout != cfg.text_layout {
            self.text_layout = cfg.text_layout;
            self.scroll_anim = None;
        }
        self.poll_highlight(cfg);
        if self.edit_markers != cfg.show_edit_markers {
            self.edit_markers = cfg.show_edit_markers;
            self.update_edited(None);
        }
        if self
            .panes
            .iter()
            .any(|p| p.hl_rx.is_some() || p.hl_note.is_some())
        {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
        // What the files are, worked out once for the toolbar and the views below it.
        let kinds = FileKinds {
            documents: self.documents(),
            format: self.analysis_format(),
        };
        widgets::remember_open(
            ui,
            self.drawer_memory,
            &mut self.drawer_open,
            &mut self.drawer_seen,
        );
        self.toolbar(ui, &kinds);
        let tabs = self.panel_tabs();
        if self.drawer_open && !tabs.is_empty() {
            let mut tab = self.drawer_tab;
            if widgets::drawer(
                ui,
                self.id.with("drawer"),
                self.drawer_memory,
                &mut tab,
                &tabs,
                |ui, tab| {
                    let verify = tab == TextPanel::Verification;
                    if tab == TextPanel::Review {
                        self.hunk_review_ui(ui);
                    }
                    if tab == TextPanel::Changes {
                        self.changes_ui(ui);
                    }
                    self.verification_ui(verify.then_some(ui), cfg);
                },
            ) {
                // Overlay drawer: click the dimmed compare to close and restore full width.
                self.drawer_open = false;
            }
            self.drawer_tab = tab;
        } else {
            self.verification_ui(None, cfg);
        }
        self.table_tabs(kinds.documents.is_some());
        let format = kinds.format;
        self.lines_hidden =
            self.formatted_ui(ui, cfg, c, kinds.documents) || self.analysis_ui(ui, format);
        if self.lines_hidden {
            // These views have no lines to go to, and the dialog is not drawn in them.
            self.goto = None;
            return;
        }
        if self.outcome() == Outcome::Identical {
            let color = widgets::pal(ui).success;
            widgets::info_bar(ui, Icon::Check, tr("msg.identical"), color);
        }
        // A docked preview leaves merging for a tab: its strip already has previous / next.
        if self.n() == 3
            && !self.preview
            && !self.table_mode
            && (self.significant().next().is_some() || self.panes[1].doc.modified)
        {
            self.merge_bar(ui);
        }
        if !self.disk_changed.is_empty() {
            self.disk_changed_bar(ui);
        }
        if self.find.open {
            self.find_bar(ui);
        }

        if self.table_mode && self.table_delim.is_some() {
            self.page_rows = (ui.available_height() / (cfg.code_px() + 14.0)).max(1.0) as usize;
            self.handle_table_keys(ui);
            self.table_ui(ui, cfg, c);
            self.note_window(ui);
            self.goto_window(ui);
            return;
        }
        let unified = self.unified && self.n() == 2;
        if unified != self.shown_unified {
            // Each view keeps its own scroll position: show the cursor in the one switched to.
            self.shown_unified = unified;
            self.scroll_to = self.scroll_to.or(self.cursor_row);
        }
        if unified {
            self.unified_ui(ui, cfg, c);
            self.goto_window(ui);
            return;
        }
        let n = self.n();
        self.tab_size = cfg.tab_size;
        let full = ui.available_rect_before_wrap();
        let detail_h = if cfg.show_line_detail {
            let row = ui.fonts_mut(|f| f.row_height(&FontId::monospace(cfg.code_px())));
            (n as f32 * (2.0 * row + 6.0) + 6.0).min(full.height() / 2.0)
        } else {
            0.0
        };
        let mut avail = full;
        avail.max.y -= detail_h;
        let header_h = 36.0;
        // Grows with the chips in it, as toolbars do with a bigger interface font.
        let footer_h = 28.0 + theme::grow();
        let wrap = self.wrap && !self.table_mode;
        let hbar_h = if wrap { 0.0 } else { 12.0 };
        let loc_w = if cfg.show_location_pane {
            cfg.map_width(n)
        } else {
            0.0
        };
        let vbar_w = 12.0;
        let content_left = avail.left();
        let content_right = avail.right() - vbar_w - loc_w;
        let link_w = cfg.connector_band(n);
        let pane_w = ((content_right - content_left - link_w * (n - 1) as f32) / n as f32).max(1.0);
        let pane_step = pane_w + link_w;
        let pane_at = |x: f32| (((x - content_left) / pane_step).floor() as usize).min(n - 1);
        let body_top = avail.top() + header_h;
        let body_bottom = (avail.bottom() - footer_h - hbar_h).max(body_top + 20.0);
        let font = FontId::monospace(cfg.code_px());
        let row_h =
            ui.fonts_mut(|f| f.row_height(&font)) + theme::row_padding() + line_spacing(cfg);
        let char_w = ui.fonts_mut(|f| f.glyph_width(&font, 'M'));
        let body_h = body_bottom - body_top;
        let visible = body_h / row_h;
        self.page_rows = (visible as usize).saturating_sub(1).max(1);

        // The gaps around the files (header and footer rows, link column ends) are one frame.
        ui.painter().rect_filled(avail, 0.0, c.ui.frame_background);
        // The right column (location pane and scroll bar) is one strip down to the footer.
        let vtrack = if loc_w > 0.0 {
            c.overview_background
        } else {
            c.text_background
        };
        let column = Rect::from_min_max(
            pos2(content_right, body_top),
            pos2(avail.right(), body_bottom + hbar_h),
        );
        ui.painter().rect_filled(column, 0.0, vtrack);
        // The lines under the headers and over the footers also close the right column; the
        // link column stays open to the header and footer rows, so the panes read apart.
        let border = Stroke::new(1.0_f32, c.ui.border);
        let right = content_right..=avail.right();
        ui.painter().hline(right.clone(), body_top - 0.5, border);
        ui.painter().hline(right, avail.bottom() - footer_h, border);

        // headers
        for p in 0..n {
            let r = Rect::from_min_size(
                pos2(content_left + p as f32 * pane_step, avail.top()),
                vec2(pane_w, header_h),
            );
            self.pane_header(ui, p, r);
            let footer = Rect::from_min_size(
                pos2(
                    content_left + p as f32 * pane_step,
                    avail.bottom() - footer_h,
                ),
                vec2(pane_w, footer_h),
            );
            self.pane_footer(ui, p, footer);
        }

        let body_rect = Rect::from_min_max(
            pos2(content_left, body_top),
            pos2(content_right, body_bottom),
        );
        let resp = ui.interact(body_rect, self.id.with("body"), Sense::click_and_drag());
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Document, true, tr("help.text_compare"))
        });
        // A press in the files takes the keyboard back from a control Tab went to.
        if resp.is_pointer_button_down_on() {
            self.found_match = None;
            ui.memory_mut(|m| {
                if let Some(id) = m.focused().filter(|&id| id != resp.id) {
                    m.surrender_focus(id);
                }
            });
        }

        let digits = self
            .panes
            .iter()
            .map(|p| p.doc.lines.len())
            .max()
            .unwrap_or(1)
            .to_string()
            .len()
            .max(3);
        // The bookmark and edit marks, then a column for the sign of a changed line, so that
        // what changed is told apart without its color, when signs are shown, then the line
        // number.
        let signs = cfg.change_signs();
        let gutter_w = SIGN_X
            + if signs { char_w } else { 0.0 }
            + if cfg.show_line_numbers {
                (digits as f32 + 0.5) * char_w + 6.0
            } else {
                2.0
            };
        let text_w = pane_w - gutter_w - 2.0;
        let tab = cfg.tab_size;
        let wrap_cols = if wrap {
            (((text_w - 8.0) / char_w).floor() as usize).max(8)
        } else {
            0
        };
        let fresh = self.layout.key.is_none();
        self.ensure_layout(wrap_cols, tab);
        self.handle_keys(ui);
        // Keys may have edited the text; the rows drawn below are those of the new compare.
        self.ensure_layout(wrap_cols, tab);

        // scrolling
        let now = ui.input(|i| i.time);
        if ui.rect_contains_pointer(body_rect) {
            let d = ui.input(|i| i.smooth_scroll_delta);
            if d != egui::Vec2::ZERO {
                self.scroll_anim = None;
                self.scroll -= d.y / row_h;
                self.hscroll -= d.x;
            }
        }
        if let Some(row) = self.scroll_to.take() {
            self.reveal_row(row, wrap_cols, tab);
            if let Some(&v) = self.layout.row_line.get(row) {
                // A caret further down a wrapped line: its own display line.
                let seg = self
                    .caret()
                    .filter(|c| self.caret_reveal && self.diff.row_of_line(c.pane, c.pos.0) == row)
                    .map_or(0, |c| self.caret_segment(&c));
                let span = self
                    .layout
                    .row_line
                    .get(row + 1)
                    .map_or(self.layout.lines.len(), |&n| n)
                    .saturating_sub(v)
                    .max(1);
                let v = (v + seg.min(span - 1)) as f32;
                let (top, bottom) = (self.scroll, self.scroll + visible - 2.0);
                // A caret that moved or typed just past an edge scrolls only as far as needed;
                // a jump further away puts its line a third of the way down.
                let near = self.caret_reveal && v > top - visible && v < bottom + visible;
                if near && (v < top || v > bottom) {
                    self.scroll_anim = None;
                    self.scroll = if v < top { v } else { v - visible + 2.0 };
                } else if v < top || v > bottom {
                    let target = v - (visible / 3.0).floor();
                    if fresh || ui.style().animation_time <= 0.0 {
                        self.scroll = target;
                    } else {
                        self.scroll_anim = Some((self.scroll, target, now));
                    }
                }
            }
        }
        let total = self.layout.lines.len();
        let max_scroll = (total as f32 - visible + 1.0).max(0.0);
        if let Some((from, to, start)) = self.scroll_anim {
            let t = ((now - start) / SCROLL_ANIM_SECS).clamp(0.0, 1.0) as f32;
            let ease = 1.0 - (1.0 - t).powi(3);
            self.scroll = from + (to.clamp(0.0, max_scroll) - from) * ease;
            if t >= 1.0 {
                self.scroll_anim = None;
            } else {
                ui.ctx().request_repaint();
            }
        }
        self.scroll = self.scroll.clamp(0.0, max_scroll);

        let content_w = self.max_cols as f32 * char_w + 40.0;
        self.hscroll = if wrap {
            0.0
        } else {
            self.hscroll.clamp(0.0, (content_w - text_w).max(0.0))
        };

        let pane_scroll: Vec<f32> = self
            .layout
            .panes
            .iter()
            .map(|p| p.position(self.scroll))
            .collect();
        let pane_shown: Vec<(usize, Vec<VLine>)> = self
            .layout
            .panes
            .iter()
            .zip(&pane_scroll)
            .map(|(p, &scroll)| {
                let start = (scroll.floor() as usize).min(p.shared.len());
                let end = (start + visible.ceil() as usize + 1).min(p.shared.len());
                (
                    start,
                    p.shared
                        .range(start..end)
                        .map(|v| self.layout.lines[v])
                        .collect(),
                )
            })
            .collect();
        for l in pane_shown.iter().flat_map(|(_, lines)| lines) {
            if let VLine::Row(r, _) = *l {
                self.ensure_inline(r);
            }
        }
        let pane_shared: Vec<Vec<usize>> = self
            .layout
            .panes
            .iter()
            .map(|p| {
                let start = p.position(self.scroll).floor() as usize;
                p.shared
                    .range(start..start.saturating_add(visible.ceil() as usize + 2))
                    .collect()
            })
            .collect();
        let line_at = |p: usize, y: f32| {
            let v = (pane_scroll[p].fract() + (y - body_top) / row_h).floor();
            (v >= 0.0)
                .then(|| pane_shared[p].get(v as usize).copied())
                .flatten()
        };
        // Not under a menu or popup open over the compare: the rows there aren't hovered.
        let hover_pos = widgets::pointer_on_layer(ui);
        let hover_v = hover_pos
            .filter(|p| body_rect.contains(*p))
            .and_then(|p| line_at(pane_at(p.x), p.y));
        let hover_block = hover_v
            .and_then(|v| match self.layout.lines[v] {
                VLine::Row(r, _) => self.diff.rows[r].block(),
                VLine::Fold(..) => None,
            })
            .filter(|&b| !self.diff.blocks[b].ignored);
        let hover_fold = hover_v.filter(|&v| matches!(self.layout.lines[v], VLine::Fold(..)));
        if hover_fold.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        if let Some(pos) = hover_pos.filter(|p| body_rect.contains(*p)) {
            let p = pane_at(pos.x);
            let in_gutter = pos.x - (content_left + p as f32 * pane_step) < gutter_w;
            let note = match hover_v.map(|v| self.layout.lines[v]) {
                Some(VLine::Row(r, _)) if in_gutter => self.diff.rows[r]
                    .line(p)
                    .and_then(|l| self.bookmarks[p].get(&l))
                    .filter(|n| !n.is_empty())
                    .cloned(),
                _ => None,
            };
            if let Some(note) = note {
                resp.clone().on_hover_text_at_pointer(note);
            }
        }

        // Where a point is in the text of pane `p`: the line and byte the caret goes to.
        let show_ws = cfg.show_whitespace;
        let caret_hit = |this: &Self, p: usize, v: usize, x: f32| -> Option<edit::Pos> {
            let VLine::Row(r, seg) = *this.layout.lines.get(v)? else {
                return None;
            };
            let Some(l) = this.diff.rows[r].line(p) else {
                // A gap row: the start of the line that comes after it.
                return Some((this.insert_index(p, r), 0));
            };
            let line = &this.panes[p].doc.lines[l];
            let left = content_left + p as f32 * pane_step + gutter_w + 4.0;
            let job = Self::line_job(
                line,
                None,
                &[],
                &[],
                (&[], Color32::TRANSPARENT),
                Color32::TRANSPARENT,
                Color32::TRANSPARENT,
                Color32::WHITE,
                &font,
                tab,
                show_ws,
            );
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            // With wrapping, the x where the display line of the point ends, if another follows.
            let (gx, end) = if wrap {
                let xs = segment_x(&galley, &wrap_starts(line, tab, wrap_cols));
                let seg = seg as usize;
                let x0 = xs.get(seg).copied().unwrap_or(0.0);
                (x0 + (x - left), xs.get(seg + 1).copied())
            } else {
                (x - left + this.hscroll, None)
            };
            let mut cursor = galley.cursor_from_pos(vec2(gx.max(0.0), 1.0));
            // Past the end of a wrapped display line, the caret stays on it, before the
            // character the next display line starts with.
            if let Some(end) = end {
                let at_next = |c| galley.pos_from_cursor(c).min.x >= end - 0.5;
                while cursor.index.0 > 0 && at_next(cursor) {
                    cursor.index.0 -= 1;
                }
            }
            let col = cursor.index.0;
            Some((l, edit::byte_at(line, col, tab).0))
        };

        // A caret the pointer puts down is already where the pointer is, so it does not scroll
        // to it: a click or drag on the last lines would otherwise jump the view. Dragging past
        // an edge scrolls by itself, below.
        let scroll_asked = self.scroll_to;

        // clicks
        if resp.clicked() || resp.double_clicked() || resp.secondary_clicked() {
            if let Some(pos) = resp
                .interact_pointer_pos()
                .filter(|pos| pos.x < content_left + pane_at(pos.x) as f32 * pane_step + pane_w)
            {
                let p = pane_at(pos.x);
                match line_at(p, pos.y).map(|v| self.layout.lines[v]) {
                    Some(VLine::Row(r, _)) => {
                        let hit = line_at(p, pos.y).and_then(|v| caret_hit(self, p, v, pos.x));
                        // In the text caret's selection, or in the selected rows without one.
                        let in_sel = match self.caret().filter(|c| c.has_selection()) {
                            Some(c) => {
                                let (a, b) = c.range();
                                c.pane == p && hit.is_some_and(|at| a <= at && at <= b)
                            }
                            None => self.selection().is_some_and(|(a, b)| (a..=b).contains(&r)),
                        };
                        // Right-clicking the selection keeps it for the context menu.
                        if !(resp.secondary_clicked() && in_sel && p == self.active_pane) {
                            self.col_sel = None;
                            self.sel_anchor = if ui.input(|i| i.modifiers.shift) {
                                self.sel_anchor.or(self.cursor_row)
                            } else {
                                None
                            };
                            self.active_pane = p;
                            self.cursor_row = Some(r);
                            if let Some(b) = self.diff.rows[r].block() {
                                if !self.diff.blocks[b].ignored {
                                    self.cur_block = Some(b);
                                }
                            }
                            if let Some(at) = hit.filter(|_| !self.table_mode) {
                                // The caret goes where the text was clicked (a right-click
                                // outside the selection too, for the context menu); a
                                // double-click selects the word there, and a triple-click the
                                // line with its line break.
                                let shift = ui.input(|i| i.modifiers.shift);
                                // Ctrl+click (⌘-click on macOS) adds a caret, or removes one;
                                // with a double- or triple-click, the new one selects.
                                let add = ui.input(|i| i.modifiers.command)
                                    && !shift
                                    && !resp.secondary_clicked()
                                    && self.caret().is_some_and(|c| c.pane == p);
                                let others: Vec<Caret> = if add {
                                    self.carets().into_iter().skip(1).collect()
                                } else {
                                    Vec::new()
                                };
                                if add && !resp.double_clicked() && !resp.triple_clicked() {
                                    self.toggle_caret(p, at);
                                } else if resp.triple_clicked() {
                                    let lines = &self.panes[p].doc.lines;
                                    let end = if at.0 + 1 < lines.len() {
                                        (at.0 + 1, 0)
                                    } else {
                                        (at.0, lines.get(at.0).map_or(0, String::len))
                                    };
                                    self.place_caret(p, (at.0, 0), false);
                                    self.place_caret(p, end, true);
                                } else if resp.double_clicked() {
                                    let line = &self.panes[p].doc.lines;
                                    let w = line.get(at.0).map_or(0..0, |t| edit::word_at(t, at.1));
                                    self.place_caret(p, (at.0, w.start), false);
                                    self.place_caret(p, (at.0, w.end), true);
                                } else {
                                    self.place_caret(p, at, shift && !resp.secondary_clicked());
                                }
                                if add && (resp.double_clicked() || resp.triple_clicked()) {
                                    if let Some(primary) = self.caret() {
                                        let list = std::iter::once((primary, true))
                                            .chain(others.into_iter().map(|c| (c, false)))
                                            .collect();
                                        self.set_carets(list);
                                    }
                                }
                            } else if resp.double_clicked() {
                                self.begin_edit(r, p);
                            }
                        }
                        if resp.secondary_clicked() {
                            self.ctx_target = Some((r, p));
                        }
                    }
                    Some(VLine::Fold(s, _)) if resp.clicked() => {
                        self.expanded.insert(s);
                        self.layout_gen += 1;
                    }
                    // Below the last line of an empty pane: it takes the keys, with a caret, so a
                    // text can be pasted or typed into it. A pane with text is left as it was, so
                    // that the pane that takes the keys stays the one with the caret.
                    None if !resp.secondary_clicked()
                        && self.pane_is_blank(p)
                        && !self.table_mode =>
                    {
                        self.active_pane = p;
                        self.col_sel = None;
                        self.place_caret(p, (0, 0), false);
                    }
                    _ => {}
                }
            }
        }

        // dragging selects rows of the pane where the drag started; Alt+dragging selects columns
        let hscroll = self.hscroll;
        let col_galley = |ui: &Ui, line: &str| {
            let job = Self::line_job(
                line,
                None,
                &[],
                &[],
                (&[], Color32::TRANSPARENT),
                Color32::TRANSPARENT,
                Color32::TRANSPARENT,
                Color32::WHITE,
                &font,
                tab,
                show_ws,
            );
            ui.fonts_mut(|f| f.layout_job(job))
        };
        // Columns are characters as laid out, so a wide character is one column however wide
        // it is drawn; past the end of a line they are `char_w` wide.
        let col_at_x = |this: &Self, p: usize, r: usize, x: f32| {
            let left = content_left + p as f32 * pane_step + gutter_w + 4.0;
            let gx = (x - left + hscroll).max(0.0);
            let cells = |w: f32| (w / char_w.max(1.0)).round().max(0.0) as usize;
            let Some(line) = this.diff.rows[r]
                .line(p)
                .map(|l| &this.panes[p].doc.lines[l])
            else {
                return cells(gx);
            };
            let galley = col_galley(ui, line);
            if gx > galley.rect.width() {
                galley.text().chars().count() + cells(gx - galley.rect.width())
            } else {
                galley.cursor_from_pos(vec2(gx, 1.0)).index.0
            }
        };
        if resp.dragged_by(egui::PointerButton::Primary) {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                if resp.drag_started() {
                    let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(pos);
                    self.active_pane = pane_at(origin.x);
                    self.col_sel = None;
                    let columns = ui.input(|i| i.modifiers.alt) && !wrap && !self.table_mode;
                    if let Some(VLine::Row(r, _)) = line_at(self.active_pane, origin.y)
                        .map(|v| self.layout.lines[v])
                        .filter(|_| columns)
                    {
                        let at = (r, col_at_x(self, self.active_pane, r, origin.x));
                        self.drop_carets();
                        self.col_sel = Some(Box::new(ColSel {
                            pane: self.active_pane,
                            anchor: at,
                            head: at,
                        }));
                    }
                    let at = line_at(self.active_pane, origin.y)
                        .and_then(|v| caret_hit(self, self.active_pane, v, origin.x));
                    if let Some(at) = at.filter(|_| self.col_sel.is_none() && !self.table_mode) {
                        let shift = ui.input(|i| i.modifiers.shift);
                        self.place_caret(self.active_pane, at, shift);
                    } else if self.col_sel.is_none() && !ui.input(|i| i.modifiers.shift) {
                        self.sel_anchor = match line_at(self.active_pane, origin.y)
                            .map(|v| self.layout.lines[v])
                        {
                            Some(VLine::Row(r, _)) => Some(r),
                            _ => None,
                        };
                    }
                }
                let edge = if pos.y < body_top {
                    pos.y - body_top
                } else {
                    (pos.y - body_bottom).max(0.0)
                };
                if edge != 0.0 {
                    self.scroll = (self.scroll + edge / row_h * 0.5).clamp(0.0, max_scroll);
                    ui.ctx().request_repaint();
                }
                let y = pos.y.clamp(body_top, body_bottom - 1.0);
                let row = line_at(self.active_pane, y).map(|v| self.layout.lines[v]);
                let at = line_at(self.active_pane, y)
                    .and_then(|v| caret_hit(self, self.active_pane, v, pos.x));
                let head = match (self.col_sel.as_deref(), row) {
                    (Some(s), Some(VLine::Row(r, _))) => {
                        Some((r, col_at_x(self, s.pane, r, pos.x)))
                    }
                    _ => None,
                };
                if let (Some(s), Some((r, col))) = (self.col_sel.as_deref_mut(), head) {
                    s.head = (r, col);
                    self.sel_anchor = None;
                    self.cursor_row = Some(r);
                } else if let (Some(at), Some(c)) = (at, self.caret()) {
                    if c.pane == self.active_pane && !self.table_mode {
                        self.place_caret(c.pane, at, true);
                    }
                } else if let Some(VLine::Row(r, _)) = row {
                    if self.sel_anchor.is_none() {
                        self.sel_anchor = Some(r);
                    }
                    self.cursor_row = Some(r);
                    self.cur_block = self.diff.rows[r]
                        .block()
                        .filter(|&b| !self.diff.blocks[b].ignored);
                }
            }
        }
        self.scroll_to = scroll_asked;
        let selection = self.selection();
        let caret = self.caret().filter(|_| !self.table_mode);
        let carets = if self.table_mode {
            Vec::new()
        } else {
            self.carets()
        };
        let caret_live = self.caret_live(ui.ctx());
        let same_text = self.same_text();
        let mut caret_rect: Option<Rect> = None;

        // painting
        let painter = ui.painter();
        for p in 0..n {
            let x0 = content_left + p as f32 * pane_step;
            let gutter_rect =
                Rect::from_min_max(pos2(x0, body_top), pos2(x0 + gutter_w, body_bottom));
            let text_rect = Rect::from_min_max(
                pos2(x0 + gutter_w, body_top),
                pos2(x0 + pane_w - 2.0, body_bottom),
            );
            painter.rect_filled(gutter_rect, 0.0, c.gutter_background);
            painter.rect_filled(text_rect.with_max_x(x0 + pane_w), 0.0, c.text_background);
            let gp = ui.painter_at(gutter_rect);
            let tp = ui.painter_at(text_rect);
            let pane = &self.panes[p];
            let (pane_first, shown) = &pane_shown[p];
            let line_y = |v: usize| body_top + (v as f32 - pane_scroll[p]) * row_h;
            let mut laid: Option<(usize, Arc<Galley>, Vec<f32>)> = None;
            for (k, l) in shown.iter().enumerate() {
                let VLine::Row(r, seg) = *l else { continue };
                let seg = seg as usize;
                let y = line_y(pane_first + k);
                let row_rect =
                    Rect::from_min_size(pos2(text_rect.left(), y), vec2(text_rect.width(), row_h));
                if let Some(bg) = self.row_bg(r, p, c) {
                    tp.rect_filled(row_rect, 0.0, bg);
                    if let Some(bar) = self.row_bar(r, p, c) {
                        gp.rect_filled(
                            Rect::from_min_size(
                                pos2(gutter_rect.right() - 3.0, y),
                                vec2(3.0, row_h),
                            ),
                            0.0,
                            bar,
                        );
                    }
                }
                // With a caret, its own selection is drawn instead of whole rows.
                if p == self.active_pane
                    && caret.is_none()
                    && selection.is_some_and(|(a, b)| (a..=b).contains(&r))
                {
                    tp.rect_filled(row_rect, 0.0, c.text_selection.gamma_multiply(0.7));
                }
                if let Some(s) = self.col().filter(|s| s.pane == p) {
                    let (a, b) = s.rows();
                    if (a..=b).contains(&r) {
                        let cols = s.cols();
                        let x = text_rect.left() + 4.0 - self.hscroll;
                        // Over the characters the columns are, as laid out.
                        let line = self.diff.rows[r]
                            .line(p)
                            .map(|l| &self.panes[p].doc.lines[l]);
                        let galley = line.map(|t| col_galley(ui, t));
                        let col_x = |col: usize| match &galley {
                            Some(g) => {
                                let n = g.text().chars().count();
                                if col <= n {
                                    g.pos_from_cursor(egui::text::CCursor::new(col)).min.x
                                } else {
                                    g.rect.width() + (col - n) as f32 * char_w
                                }
                            }
                            None => col as f32 * char_w,
                        };
                        let x0 = x + col_x(cols.start);
                        let x1 = (x + col_x(cols.end)).max(x0 + 1.5);
                        tp.rect_filled(
                            Rect::from_min_max(pos2(x0, y), pos2(x1, y + row_h)),
                            0.0,
                            c.text_selection.gamma_multiply(0.8),
                        );
                    }
                }
                let row = self.diff.rows[r];
                let Some(l) = row.line(p) else { continue };
                if seg == 0 {
                    if self.sync_points.iter().any(|s| s[p] == l) {
                        // A synchronization point: a line across the top of the row.
                        tp.line_segment(
                            [row_rect.left_top(), row_rect.right_top()],
                            Stroke::new(2.0_f32, c.ui.accent),
                        );
                    } else if self.sync_pending.get(p).copied().flatten() == Some(l) {
                        tp.rect_filled(row_rect, 0.0, c.ui.accent.gamma_multiply(0.18));
                        tp.line_segment(
                            [row_rect.left_top(), row_rect.right_top()],
                            Stroke::new(1.0_f32, c.ui.accent.gamma_multiply(0.6)),
                        );
                    }
                }
                let bookmarked = self.bookmarks[p].contains_key(&l);
                if bookmarked && seg == 0 {
                    gp.rect_filled(
                        Rect::from_min_size(pos2(x0 + 1.0, y + 2.0), vec2(4.0, row_h - 4.0)),
                        2.0,
                        c.ui.warning,
                    );
                }
                if cfg.show_edit_markers && pane.edited.contains(&l) {
                    gp.rect_filled(
                        Rect::from_min_size(pos2(x0 + 6.0, y), vec2(3.0, row_h)),
                        0.0,
                        c.ui.accent,
                    );
                }
                if let Some(sign) = self.row_sign(r, p).filter(|_| signs && seg == 0) {
                    gp.text(
                        pos2(x0 + SIGN_X + char_w / 2.0, y + row_h / 2.0),
                        Align2::CENTER_CENTER,
                        sign,
                        font.clone(),
                        c.gutter_text,
                    );
                }
                if cfg.show_line_numbers && seg == 0 {
                    gp.text(
                        pos2(gutter_rect.right() - 6.0, y + row_h / 2.0),
                        Align2::RIGHT_CENTER,
                        (l + 1).to_string(),
                        font.clone(),
                        if bookmarked {
                            c.ui.warning
                        } else {
                            c.gutter_text
                        },
                    );
                }
                let line = &pane.doc.lines[l];
                let ignored = row
                    .block()
                    .map(|b| self.diff.blocks[b].ignored)
                    .unwrap_or(false);
                let fg = if ignored { c.gutter_text } else { c.text };
                let sel = row.block().is_some() && row.block() == self.cur_block;
                let inline_bg = if sel {
                    c.changed_text_current
                } else {
                    c.changed_text
                };
                if laid.as_ref().map(|(lr, ..)| *lr) != Some(r) {
                    let spans = if ignored {
                        None
                    } else {
                        pane.hl.as_ref().and_then(|h| h.get(l))
                    };
                    let inline = self
                        .inline_cache
                        .get(&r)
                        .map(|v| v[p].as_slice())
                        .unwrap_or(&[]);
                    let (mut hits, mut same) = self.highlights(p, l, line, same_text.as_ref());
                    // Selections show as selections, under no highlight of their own: the
                    // match find is on stands out from the other matches.
                    let selected = |m: &Range<usize>| {
                        carets
                            .iter()
                            .filter(|k| k.pane == p && k.has_selection())
                            .any(|k| {
                                let (a, b) = k.range();
                                a < (l, m.end) && (l, m.start) < b
                            })
                    };
                    same.retain(|m| !selected(m));
                    hits.retain(|m| !selected(m));
                    let job = Self::line_job(
                        line,
                        spans,
                        inline,
                        &hits,
                        (&same, c.text_occurrence),
                        inline_bg,
                        c.search_match,
                        fg,
                        &font,
                        tab,
                        cfg.show_whitespace,
                    );
                    let galley = ui.fonts_mut(|f| f.layout_job(job));
                    let xs = if wrap {
                        segment_x(&galley, &wrap_starts(line, tab, wrap_cols))
                    } else {
                        vec![0.0]
                    };
                    laid = Some((r, galley, xs));
                }
                let Some((_, galley, xs)) = &laid else {
                    continue;
                };
                let left = text_rect.left() + 4.0;
                // Screen x of display column `col` of this line, when it is in this segment.
                let col_x = |col: usize| -> Option<f32> {
                    let gx = galley.pos_from_cursor(CCursor::new(col)).min.x;
                    if !wrap {
                        return Some(left - self.hscroll + gx);
                    }
                    let start = *xs.get(seg)?;
                    let end = xs.get(seg + 1).copied().unwrap_or(f32::INFINITY);
                    (start <= gx && (gx < end || xs.len() == seg + 1)).then_some(left + gx - start)
                };
                // The match find is on, framed to tell it from the others.
                let mut current_match = None;
                for k in carets.iter().filter(|k| k.pane == p && k.has_selection()) {
                    let (a, b) = k.range();
                    if (a.0..=b.0).contains(&l) {
                        let from = if l == a.0 {
                            edit::col_at(line, a.1, tab)
                        } else {
                            0
                        };
                        let to_byte = if l == b.0 { b.1 } else { line.len() };
                        let to = edit::col_at(line, to_byte, tab);
                        // In galley x, then cut to this wrapped segment.
                        let gx = |col: usize| galley.pos_from_cursor(CCursor::new(col)).min.x;
                        let mut g0 = gx(from);
                        let mut g1 = gx(to) + if l < b.0 { char_w * 0.6 } else { 0.0 };
                        let (x0, x1) = if wrap {
                            let start = xs.get(seg).copied().unwrap_or(0.0);
                            let end = xs.get(seg + 1).copied().unwrap_or(f32::INFINITY);
                            g0 = g0.max(start);
                            g1 = g1.min(end);
                            (left + g0 - start, left + g1 - start)
                        } else {
                            (left - self.hscroll + g0, left - self.hscroll + g1)
                        };
                        if x1 > x0 {
                            let rect = Rect::from_min_max(pos2(x0, y), pos2(x1, y + row_h));
                            tp.rect_filled(rect, 0.0, c.text_selection.gamma_multiply(0.8));
                            if Some(*k) == caret
                                && a.0 == b.0
                                && self
                                    .highlights(p, l, line, same_text.as_ref())
                                    .0
                                    // A match over the end of what is drawn is cut there.
                                    .contains(&(a.1..b.1.min(clip_line(line).len())))
                            {
                                current_match = Some(rect);
                            }
                        }
                    }
                }
                if !wrap {
                    tp.galley(pos2(left - self.hscroll, y + 1.0), galley.clone(), fg);
                } else if let Some(&sx) = xs.get(seg) {
                    let right = xs
                        .get(seg + 1)
                        .map_or(text_rect.right(), |&e| left + e - sx);
                    let clip =
                        Rect::from_min_max(pos2(text_rect.left(), y), pos2(right, y + row_h))
                            .intersect(text_rect);
                    tp.with_clip_rect(clip)
                        .galley(pos2(left - sx, y + 1.0), galley.clone(), fg);
                }
                if let Some(rect) = current_match {
                    tp.rect_stroke(
                        rect,
                        theme::radius::XS,
                        Stroke::new(1.0_f32, c.text),
                        egui::StrokeKind::Inside,
                    );
                }
                // The other carets: bars only (the input method composes at the primary one).
                for k in carets
                    .iter()
                    .skip(1)
                    .filter(|k| k.pane == p && k.pos.0 == l)
                {
                    if let Some(x) = col_x(edit::col_at(line, k.pos.1, tab)) {
                        let rect =
                            Rect::from_min_max(pos2(x, y + 1.0), pos2(x + 2.0, y + row_h - 1.0));
                        if caret_live {
                            tp.rect_filled(rect, 0.0, c.text);
                        } else {
                            let thin = Rect::from_min_size(rect.min, vec2(1.0, rect.height()));
                            tp.rect_filled(thin, 0.0, c.text.gamma_multiply(0.45));
                        }
                    }
                }
                if let Some(k) = caret.filter(|k| k.pane == p && k.pos.0 == l) {
                    if let Some(x) = col_x(edit::col_at(line, k.pos.1, tab)) {
                        let rect =
                            Rect::from_min_max(pos2(x, y + 1.0), pos2(x + 2.0, y + row_h - 1.0));
                        let preedit = self.caret.as_ref().map_or("", |s| s.preedit.as_str());
                        if !preedit.is_empty() {
                            // Text the input method is composing, underlined at the caret.
                            let g = ui.fonts_mut(|f| {
                                f.layout_no_wrap(preedit.to_string(), font.clone(), fg)
                            });
                            let w = g.size().x;
                            tp.rect_filled(
                                Rect::from_min_size(pos2(x, y), vec2(w, row_h)),
                                0.0,
                                c.text_background,
                            );
                            tp.galley(pos2(x, y + 1.0), g, fg);
                            tp.line_segment(
                                [pos2(x, y + row_h - 2.0), pos2(x + w, y + row_h - 2.0)],
                                Stroke::new(1.0_f32, fg),
                            );
                        }
                        // Dimmed and thin where typing would not go into the text.
                        if caret_live {
                            tp.rect_filled(rect, 0.0, c.text);
                        } else {
                            let thin = Rect::from_min_size(rect.min, vec2(1.0, rect.height()));
                            tp.rect_filled(thin, 0.0, c.text.gamma_multiply(0.45));
                        }
                        caret_rect = Some(rect);
                    }
                }
            }
            if let Some((v0, v1)) = self.cursor_row.and_then(|cr| self.row_span(cr)) {
                let v0 = self.layout.panes[p].boundaries.get(v0);
                let v1 = self.layout.panes[p].boundaries.get(v1);
                if v1 > *pane_first && v0 < pane_first + shown.len() {
                    let rr = Rect::from_min_max(
                        pos2(text_rect.left() + 1.0, line_y(v0)),
                        pos2(text_rect.right() - 1.0, line_y(v1)),
                    );
                    let color = if p == self.active_pane {
                        c.current_line
                    } else {
                        c.current_line.gamma_multiply(0.35)
                    };
                    tp.rect_stroke(
                        rr,
                        theme::radius::XS,
                        Stroke::new(1.5_f32, color),
                        StrokeKind::Inside,
                    );
                }
            }
            if self.paste_hint == Some(p) && self.pane_is_blank(p) {
                // Keys go to the active pane, so another pane is to be clicked first.
                let key = if p == self.active_pane {
                    "text.paste_here"
                } else {
                    "text.click_to_paste"
                };
                let hint = trf(key, &[("key", widgets::key_text("Ctrl+V"))]);
                let galley = ui.fonts_mut(|f| {
                    f.layout(
                        hint.clone(),
                        FontId::proportional(theme::size::control()),
                        c.ui.text_dim,
                        (text_rect.width() - 24.0).max(40.0),
                    )
                });
                let at = pos2(
                    text_rect.center().x - galley.size().x / 2.0,
                    body_top + row_h * 2.0,
                );
                // Painted, so it is also named for screen readers; hovering takes no clicks.
                let rect = Rect::from_min_size(at, galley.size());
                ui.interact(rect, self.id.with(("paste_hint", p)), Sense::hover())
                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &hint));
                tp.galley(at, galley, c.ui.text_dim);
            }
        }

        // folded runs of unchanged lines
        for (p, (pane_first, shown)) in pane_shown.iter().enumerate() {
            let x = content_left + p as f32 * pane_step;
            let pane_rect = Rect::from_min_max(pos2(x, body_top), pos2(x + pane_w, body_bottom));
            let bp = ui.painter_at(pane_rect);
            for (k, l) in shown.iter().enumerate() {
                let VLine::Fold(s, e) = *l else { continue };
                let y = body_top + ((pane_first + k) as f32 - pane_scroll[p]) * row_h;
                let rect = Rect::from_min_max(pos2(x, y), pos2(x + pane_w, y + row_h));
                let hovered = hover_fold == Some(self.layout.panes[p].shared.get(pane_first + k));
                bp.rect_filled(
                    rect,
                    0.0,
                    if hovered {
                        c.ui.frame_background.blend(c.ui.item_hover)
                    } else {
                        c.ui.frame_background
                    },
                );
                for edge in [rect.top() + 0.5, rect.bottom() - 0.5] {
                    bp.hline(rect.x_range(), edge, Stroke::new(1.0_f32, c.ui.border));
                }
                let fg = if hovered { c.ui.accent } else { c.ui.text_dim };
                let label = trf("text.folded", &[("n", (e - s).to_string())]);
                let small = FontId::proportional((cfg.code_px() - 1.0).max(10.0));
                let galley = ui.fonts_mut(|f| f.layout_no_wrap(label, small, fg));
                let icon = row_h - 6.0;
                let w = icon + 6.0 + galley.size().x;
                let x = (rect.center().x - w / 2.0).max(rect.left() + 8.0);
                icons::paint(
                    &bp,
                    Rect::from_min_size(pos2(x, y + 3.0), vec2(icon, icon)),
                    Icon::Fold,
                    fg,
                );
                bp.galley(
                    pos2(x + icon + 6.0, rect.center().y - galley.size().y / 2.0),
                    galley,
                    fg,
                );
            }
        }

        // Link maps use each pane’s display coordinates in either spacing mode.
        // Only visit blocks intersecting a visible pane, even for very large files.
        let blocks: std::collections::BTreeSet<usize> = pane_shown
            .iter()
            .flat_map(|(_, lines)| lines)
            .filter_map(|line| match *line {
                VLine::Row(r, _) => self.diff.rows[r].block(),
                VLine::Fold(..) => None,
            })
            .collect();
        let mut merge = None;
        for div in 0..n - 1 {
            let x = content_left + div as f32 * pane_step + pane_w;
            let gap = Rect::from_min_max(pos2(x, body_top), pos2(x + link_w, body_bottom));
            let painter = ui.painter_at(gap);
            painter.rect_filled(gap, 0.0, c.ui.frame_background);
            // Both edges of the link column are bordered, down through the scroll bar row.
            let rows = body_top..=body_bottom + hbar_h;
            ui.painter().vline(gap.left() + 0.5, rows.clone(), border);
            ui.painter().vline(gap.right() - 0.5, rows, border);
            for &b in &blocks {
                let blk = &self.diff.blocks[b];
                if blk.ignored {
                    continue;
                }
                let lines = |q: usize| &self.panes[q].doc.lines[blk.ranges[q].clone()];
                if lines(div) == lines(div + 1) {
                    continue;
                }
                let (start, end) = self.block_span(b);
                let span = |p: usize| {
                    let layout = &self.layout.panes[p];
                    let top =
                        body_top + (layout.boundaries.get(start) as f32 - pane_scroll[p]) * row_h;
                    let bottom =
                        body_top + (layout.boundaries.get(end) as f32 - pane_scroll[p]) * row_h;
                    (top, bottom)
                };
                let left = span(div);
                let right = span(div + 1);
                let selected = self.cur_block == Some(b) || hover_block == Some(b);
                let insertion = blk.ranges[div].is_empty() || blk.ranges[div + 1].is_empty();
                let pointer = hover_pos.filter(|p| {
                    gap.contains(*p) && p.y >= left.0.min(right.0) && p.y <= left.1.max(right.1)
                });
                let selected = selected || pointer.is_some();
                let (fill, edge) = if self.is_open_conflict(b) {
                    (
                        if selected {
                            c.conflict_line_current
                        } else {
                            c.conflict_line
                        },
                        c.conflict_marker,
                    )
                } else if insertion {
                    (
                        if selected {
                            c.added_line_current
                        } else {
                            c.added_line
                        },
                        c.added_marker,
                    )
                } else {
                    (
                        if selected {
                            c.changed_line_current
                        } else {
                            c.changed_line
                        },
                        c.change_marker,
                    )
                };
                // Only the current or pointed-at difference is drawn at full strength.
                let (fill, edge) = if selected {
                    (fill, edge)
                } else {
                    (fill.gamma_multiply(0.6), edge.gamma_multiply(0.35))
                };
                paint_link(&painter, x, x + link_w, left, right, fill, edge);
                if self.edit.is_some() {
                    continue;
                }
                let arrows: [MergeArrow; 2] = [
                    (
                        div,
                        div + 1,
                        Icon::CopyRight,
                        if n == 2 {
                            "cmd.copy_right"
                        } else if div == 0 {
                            "cmd.copy_from_left"
                        } else {
                            "cmd.copy_middle_right"
                        },
                    ),
                    (
                        div + 1,
                        div,
                        Icon::CopyLeft,
                        if n == 2 {
                            "cmd.copy_left"
                        } else if div == 0 {
                            "cmd.copy_middle_left"
                        } else {
                            "cmd.copy_from_right"
                        },
                    ),
                ];
                let d = row_h.clamp(16.0, 22.0);
                for (i, &(from, to, icon, key)) in arrows.iter().enumerate() {
                    if self.panes[to].doc.read_only {
                        continue;
                    }
                    let (top, bottom) = if i == 0 { left } else { right };
                    let cy = top + ((bottom - top) / 2.0).min(row_h / 2.0);
                    if cy < body_top || cy > body_bottom {
                        continue;
                    }
                    let cx = if i == 0 {
                        x + d / 2.0 + 1.0
                    } else {
                        x + link_w - d / 2.0 - 1.0
                    };
                    let rect = Rect::from_center_size(pos2(cx, cy), vec2(d, d)).intersect(gap);
                    let r = ui
                        .interact(rect, self.id.with(("merge", b, from, to)), Sense::click())
                        .on_hover_text(tr(key))
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr(key)));
                    if r.hovered() {
                        painter.rect_filled(rect, theme::radius::XS, c.ui.accent);
                    }
                    if selected || r.hovered() {
                        icons::paint(
                            &painter,
                            rect.shrink(3.0),
                            icon,
                            if r.hovered() {
                                c.ui.accent_text
                            } else {
                                c.ui.text
                            },
                        );
                    }
                    if r.clicked() {
                        merge = Some((b, from, to));
                    }
                }
            }
        }
        if let Some((b, from, to)) = merge {
            self.copy_block(b, from, to);
        }

        // the caret: keep it in view sideways, and tell the input method where it is
        if let (Some(k), Some(rect)) = (caret, caret_rect) {
            if self.caret_reveal && !wrap {
                let x0 = content_left + k.pane as f32 * pane_step + gutter_w + 4.0;
                let x1 = x0 + text_w - 12.0;
                if rect.left() < x0 {
                    self.hscroll = (self.hscroll - (x0 - rect.left()) - 4.0 * char_w).max(0.0);
                } else if rect.right() > x1 {
                    self.hscroll += rect.right() - x1 + 4.0 * char_w;
                }
                ui.ctx().request_repaint();
            }
            self.caret_reveal = false;
            if !widgets::typing(ui.ctx()) && !self.panes[k.pane].doc.read_only {
                ui.output_mut(|o| {
                    o.ime = Some(egui::output::IMEOutput {
                        purpose: egui::IMEPurpose::Normal,
                        rect: body_rect,
                        cursor_rect: rect,
                        should_interrupt_composition: false,
                    });
                });
            }
        }

        // inline editor
        let edit_line = self.edit.as_ref().and_then(|e| {
            let (v0, v1) = self.row_span(e.row)?;
            let b = &self.layout.panes[e.pane].boundaries;
            Some((b.get(v0), b.get(v1)))
        });
        if let Some(e) = &mut self.edit {
            let mut done: Option<bool> = None;
            match edit_line.filter(|&(v0, _)| {
                (v0 as f32) >= pane_scroll[e.pane].floor()
                    && (v0 as f32) < pane_scroll[e.pane] + visible
            }) {
                Some((v0, _)) => {
                    let x0 = content_left + e.pane as f32 * pane_step + gutter_w;
                    let y = body_top + (v0 as f32 - pane_scroll[e.pane]) * row_h;
                    let rect = Rect::from_min_size(pos2(x0, y - 1.0), vec2(text_w, row_h + 2.0));
                    let te = egui::TextEdit::singleline(&mut e.text)
                        .font(font.clone())
                        .desired_width(text_w);
                    let r = ui.put(rect, te);
                    if e.focus {
                        r.request_focus();
                        e.focus = false;
                    } else if r.lost_focus() {
                        done = Some(!ui.input(|i| i.key_pressed(Key::Escape)));
                    }
                }
                None => done = Some(true),
            }
            if let Some(commit) = done {
                let e = self.edit.take().unwrap();
                if commit {
                    self.commit_edit(e);
                }
            }
        }

        // context menu
        let mut action: Option<MenuAction> = None;
        let compare_only = self.compare_only();
        if let Some((r, p)) = self.ctx_target {
            let block = self.diff.rows.get(r).and_then(|row| row.block());
            let lines = selection.filter(|&(a, b)| (a..=b).contains(&r));
            resp.context_menu(|ui| {
                widgets::menu(ui, |ui| {
                    let copy = |from, to| match (lines, block) {
                        (Some(_), _) => Some(MenuAction::CopyLines(from, to)),
                        (None, Some(b)) => Some(MenuAction::Copy(b, from, to)),
                        _ => None,
                    };
                    // A preview changes nothing: no copying or editing, not even disabled.
                    let edits = !compare_only;
                    if edits && (lines.is_some() || block.is_some()) {
                        let items: &[(String, usize, usize)] = if n == 2 {
                            &[
                                (format!("→  {}", tr("cmd.copy_right")), 0, 1),
                                (format!("←  {}", tr("cmd.copy_left")), 1, 0),
                            ]
                        } else {
                            &[
                                (tr("cmd.copy_from_left").to_string(), 0, 1),
                                (tr("cmd.copy_from_right").to_string(), 2, 1),
                                (tr("cmd.copy_middle_left").to_string(), 1, 0),
                                (tr("cmd.copy_middle_right").to_string(), 1, 2),
                            ]
                        };
                        for (label, from, to) in items {
                            if ui.button(label).clicked() {
                                action = copy(*from, *to);
                            }
                        }
                        ui.separator();
                    }
                    if edits {
                        if ui.button(tr("cmd.edit_line")).clicked() {
                            action = Some(MenuAction::Edit(r, p));
                        }
                        if ui.button(tr("cmd.insert_line")).clicked() {
                            action = Some(MenuAction::InsertBelow(r, p));
                        }
                        if ui.button(tr("cmd.delete_line")).clicked() {
                            action = Some(MenuAction::DeleteLine(r, p));
                        }
                        ui.separator();
                    }
                    if ui.button(tr("cmd.copy_text")).clicked() {
                        action = Some(MenuAction::CopyText(r, p));
                    }
                    let mark = if self
                        .bookmark_target(r, p)
                        .is_some_and(|(bp, _)| self.row_bookmarked(r, bp))
                    {
                        "cmd.remove_bookmark"
                    } else {
                        "cmd.add_bookmark"
                    };
                    if ui.button(tr(mark)).clicked() {
                        action = Some(MenuAction::ToggleBookmark(r, p));
                    }
                    if ui.button(tr("cmd.bookmark_comment")).clicked() {
                        action = Some(MenuAction::EditNote(r, p));
                    }
                    ui.separator();
                    let synced = self.diff.rows[r]
                        .line(p)
                        .is_some_and(|l| self.sync_points.iter().any(|s| s[p] == l));
                    let picked = self.diff.rows[r].line(p).is_some()
                        && self.sync_pending.get(p).copied().flatten() == self.diff.rows[r].line(p);
                    let sync_label = if synced {
                        "cmd.remove_sync_point"
                    } else if picked {
                        "cmd.unpick_sync_point"
                    } else {
                        "cmd.sync_point"
                    };
                    let enabled = self.diff.rows[r].line(p).is_some();
                    if widgets::menu_item(ui, enabled, tr(sync_label), &Cmd::SyncPoint.shown_key())
                        .clicked()
                    {
                        action = Some(MenuAction::SyncPoint(r, p));
                    }
                    if self.has_sync_points() && ui.button(tr("cmd.clear_sync_points")).clicked() {
                        action = Some(MenuAction::ClearSyncPoints);
                    }
                    widgets::submenu(ui, tr("cmd.add_rule"), |ui| {
                        for kind in RuleKind::ALL {
                            if ui.button(tr(kind.key())).clicked() {
                                action = Some(MenuAction::AddRule(kind, r, p));
                            }
                        }
                    });
                    if n == 3 {
                        if let Some(b) = block.filter(|_| !self.panes[1].doc.read_only) {
                            ui.separator();
                            if ui.button(tr("cmd.take_left_right")).clicked() {
                                action = Some(MenuAction::TakeBoth(b, true));
                            }
                            if ui.button(tr("cmd.take_right_left")).clicked() {
                                action = Some(MenuAction::TakeBoth(b, false));
                            }
                        }
                    }
                    ui.separator();
                    if ui.button(tr("menu.comparison_diagnostics")).clicked() {
                        action = Some(MenuAction::Diagnostics);
                    }
                    if action.is_some() {
                        ui.close();
                    }
                })
            });
        }
        if let Some(a) = action {
            match a {
                MenuAction::Copy(b, from, to) => self.copy_block(b, from, to),
                MenuAction::Edit(r, p) => self.begin_edit(r, p),
                MenuAction::InsertBelow(r, p) => self.insert_below(r, p),
                MenuAction::DeleteLine(r, p) => self.delete_line(r, p),
                MenuAction::CopyText(r, p) => {
                    if let Some(t) = self.menu_copy_text(r, p) {
                        ui.ctx().copy_text(t);
                    }
                }
                MenuAction::CopyLines(from, to) => {
                    if let Some((a, b)) = selection {
                        self.copy_rows(a, b, from, to);
                    }
                }
                MenuAction::ToggleBookmark(r, p) => self.toggle_bookmark_at(r, p),
                MenuAction::SyncPoint(r, p) => self.set_sync_point_at(r, p),
                MenuAction::ClearSyncPoints => self.clear_sync_points(),
                MenuAction::EditNote(r, p) => self.edit_note_at(r, p),
                MenuAction::TakeBoth(b, left_first) => self.take_both_at(b, left_first),
                MenuAction::AddRule(kind, r, p) => {
                    self.rule_request = Some(self.rule_draft(kind, r, p));
                }
                MenuAction::Diagnostics => self.diagnostics_request = true,
            }
        }

        // location pane
        let scroll_before = self.scroll;
        if cfg.show_location_pane && self.layout.row_line.len() == self.diff.rows.len() {
            let loc_rect = Rect::from_min_max(
                pos2(content_right, body_top),
                pos2(content_right + loc_w - 2.0, body_bottom),
            );
            let mut marks: Vec<Mark> = self
                .significant()
                .map(|i| {
                    let b = &self.diff.blocks[i];
                    let sel = self.cur_block == Some(i);
                    let columns = std::array::from_fn(|p| {
                        Some(if b.ranges[p].is_empty() {
                            c.ui.border_strong
                        } else if sel {
                            c.ui.accent
                        } else if self.is_open_conflict(i) {
                            c.conflict_marker
                        } else {
                            c.change_marker
                        })
                    });
                    let (start, end) = self.block_span(i);
                    Mark {
                        start,
                        len: end - start,
                        columns,
                    }
                })
                .collect();
            if self.has_bookmarks() {
                for r in self.bookmark_rows() {
                    marks.push(Mark {
                        start: self.layout.row_line[r],
                        len: 1,
                        columns: std::array::from_fn(|p| {
                            (p < n && self.row_bookmarked(r, p)).then_some(c.ui.warning)
                        }),
                    });
                }
                marks.sort_by_key(|m| m.start);
            }
            if let Some(target) = widgets::location_pane(
                ui,
                self.id.with("loc"),
                loc_rect,
                total,
                n,
                &marks,
                self.scroll,
                visible,
                c.overview_background,
                c.overview_viewport,
            ) {
                self.scroll = (target - visible / 2.0).clamp(0.0, max_scroll);
            }
        }
        // The right column is bordered from the text, as the link column is.
        if loc_w > 0.0 {
            ui.painter()
                .vline(content_right + 0.5, body_top..=body_bottom + hbar_h, border);
        }
        let vbar = Rect::from_min_max(
            pos2(content_right + loc_w, body_top),
            pos2(avail.right(), body_bottom),
        );
        widgets::vscrollbar(
            ui,
            self.id.with("vbar"),
            vbar,
            &mut self.scroll,
            total + 1,
            visible,
        );
        if self.scroll != scroll_before {
            self.scroll_anim = None;
        }
        if !wrap {
            // Each pane has its own scroll bar under its text, as in other diff tools; all move
            // the one shared offset, so they stay in step. The gutter continues down beside it.
            for p in 0..n {
                let x0 = content_left + p as f32 * pane_step;
                let row = body_bottom..=body_bottom + hbar_h;
                let gutter = Rect::from_x_y_ranges(x0..=x0 + gutter_w, row.clone());
                let hbar = Rect::from_x_y_ranges(x0 + gutter_w..=x0 + pane_w, row);
                ui.painter().rect_filled(gutter, 0.0, c.gutter_background);
                ui.painter().rect_filled(hbar, 0.0, c.text_background);
                widgets::hscrollbar(
                    ui,
                    self.id.with(("hbar", p)),
                    hbar,
                    &mut self.hscroll,
                    content_w,
                    text_w,
                );
            }
        }
        ui.allocate_rect(avail, Sense::hover());
        if detail_h > 0.0 {
            let rect = Rect::from_min_max(pos2(full.left(), avail.bottom()), full.max);
            self.line_detail(ui, rect, cfg, c);
            ui.allocate_rect(rect, Sense::hover());
        }
        self.note_window(ui);

        self.goto_window(ui);
    }

    /// Drops layout, inline/highlight caches and syntax spans rebuilt when the tab is drawn
    /// again. Keeps documents, diffs, undo, scroll, caret and bookmarks.
    pub(crate) fn release_recomputable_caches(&mut self) {
        self.inline_cache.clear();
        self.inline_frame.clear();
        *self.highlight_cache.borrow_mut() = HighlightCache::default();
        self.layout = Layout::default();
        self.unified_lines = None;
        *self.open_cache.borrow_mut() = Default::default();
        for pane in &mut self.panes {
            pane.hl = None;
            pane.hl_dirty = true;
        }
        // Structured / document views are expensive; drop recomputable results and cancel jobs.
        self.semantic_cache = None;
        self.semantic_job = None;
        self.tree.cache = None;
        self.tree.job = None;
        // Keep pending_path like table pending_location_* so Goto survives tab eviction.
        self.formatted.view = None;
        self.formatted.job = None;
        self.merge_preview = None;
        self.merge_preview_job = None;
        self.merge_validation = None;
        // Table keyed match and alternate cell values rebuild on draw; keep docs/diff/selection.
        self.table.keyed = None;
        self.table.job = None;
        self.table.other = None;
        self.table.other_job = None;
        self.table.hint = None;
        self.table.key_hints = None;
        self.table.changed_columns = None;
        self.table.sheets = None;
        self.table.header_guess.set(None);
    }
}

/// Bytes held by a list of lines: the list and each line's text.
#[cfg(test)]
fn lines_bytes(lines: &[String], capacity: usize) -> usize {
    capacity * std::mem::size_of::<String>() + lines.iter().map(String::capacity).sum::<usize>()
}

#[cfg(test)]
impl LineMap {
    fn bytes(&self) -> usize {
        match self {
            LineMap::Same(_) => 0,
            LineMap::Listed(v) => v.capacity() * 4,
        }
    }
}

#[cfg(test)]
impl TextView {
    /// What the view holds, by kind, in bytes, as allocated (capacities, not lengths): for the
    /// benchmarks, to tell where memory goes. Find has no index to count: it searches the
    /// lines as they are each time.
    pub(crate) fn memory_use(&self) -> Vec<(&'static str, usize)> {
        use std::mem::size_of;
        let panes = |f: &dyn Fn(&Pane) -> usize| self.panes.iter().map(f).sum::<usize>();
        let snapshots = |list: &[Snapshot]| {
            list.iter()
                .flat_map(|s| &s.lines)
                .map(|l| lines_bytes(l, l.capacity()))
                .sum::<usize>()
        };
        let inline: usize = self
            .inline_cache
            .values()
            .map(|r| {
                size_of::<(usize, [Vec<Range<usize>>; 3])>()
                    + r.iter()
                        .map(|v| v.capacity() * size_of::<Range<usize>>())
                        .sum::<usize>()
            })
            .sum();
        vec![
            (
                "lines",
                panes(&|p| lines_bytes(&p.doc.lines, p.doc.lines.capacity())),
            ),
            (
                "line ends",
                panes(&|p| p.doc.original_eols.capacity() * size_of::<Option<text::Eol>>()),
            ),
            (
                "edit marks",
                panes(&|p| p.baseline.capacity() * 4 + p.edited.capacity() * size_of::<usize>()),
            ),
            (
                "highlighting",
                panes(&|p| {
                    p.hl.as_ref().map_or(0, |h| {
                        h.capacity() * size_of::<syntax::LineSpans>()
                            + h.iter()
                                .map(|s| s.capacity() * size_of::<(Range<usize>, Color32)>())
                                .sum::<usize>()
                    })
                }),
            ),
            (
                "rows",
                self.diff.rows.capacity() * size_of::<diff::Row>()
                    + self.diff.blocks.capacity() * size_of::<diff::Block>()
                    + self
                        .diff
                        .moved
                        .iter()
                        .map(|m| m.capacity() * size_of::<usize>())
                        .sum::<usize>(),
            ),
            (
                "layout",
                self.layout.lines.capacity() * size_of::<VLine>()
                    + self.layout.row_line.capacity() * size_of::<usize>()
                    + self
                        .layout
                        .panes
                        .iter()
                        .map(|p| p.boundaries.bytes() + p.shared.bytes())
                        .sum::<usize>(),
            ),
            ("inline differences", inline),
            ("undo", snapshots(&self.undo) + snapshots(&self.redo)),
        ]
    }
}

#[cfg(test)]
/// Times the text view on `a.txt` and `b.txt` in `dir`, for the benchmarks, as the window
/// opens them: loading, comparing (building the view), the first frame, a frame while
/// scrolling (a different stretch of the files each frame), and a step to the next difference
/// with the frame it is drawn in. Each stage also reports the process's resident memory after
/// it, to tell where memory goes; the benchmark runner measures the peak.
pub(crate) fn render_bench(dir: &std::path::Path) -> String {
    use crate::core::bench::{process_cpu_ms, rss_mib};
    use std::fmt::Write as _;
    use std::time::{Duration, Instant};
    let cfg = Config::default();
    let colors = theme::colors(false);
    let mut stages: Vec<(&str, String, Option<f64>)> = Vec::new();
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;

    let started = Instant::now();
    let docs: Vec<TextDoc> = ["a.txt", "b.txt"]
        .iter()
        .map(|n| text::load_doc(&dir.join(n), None).unwrap())
        .collect();
    stages.push((
        "load",
        format!("{:.0} ms", ms(started.elapsed())),
        rss_mib(),
    ));

    let started = Instant::now();
    let mut view = TextView::new(docs, &cfg);
    stages.push((
        "compare",
        format!("{:.0} ms", ms(started.elapsed())),
        rss_mib(),
    ));
    let rows = view.diff.rows.len();
    let blocks = view.diff.blocks.len();

    let ctx = egui::Context::default();
    let screen = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 820.0));
    let mut time = 0.0;
    let mut paint = |view: &mut TextView| {
        time += 1.0 / 60.0;
        let input = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(time),
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| view.ui(ui, &cfg, &colors));
        });
        std::hint::black_box(out.shapes.len());
    };
    let started = Instant::now();
    paint(&mut view);
    stages.push((
        "first frame",
        format!("{:.0} ms", ms(started.elapsed())),
        rss_mib(),
    ));

    let frames = 100;
    let started = Instant::now();
    for i in 0..frames {
        view.goto_line(1 + i * view.panes[0].doc.lines.len() / frames);
        paint(&mut view);
    }
    stages.push((
        "a scrolled frame",
        format!("{:.2} ms", ms(started.elapsed()) / frames as f64),
        rss_mib(),
    ));

    view.goto_line(1);
    paint(&mut view);
    let steps = 100.min(blocks);
    let started = Instant::now();
    for _ in 0..steps {
        view.next_diff(false);
        paint(&mut view);
    }
    stages.push((
        "a step",
        format!(
            "{:.2} ms over {steps}",
            ms(started.elapsed()) / steps.max(1) as f64
        ),
        rss_mib(),
    ));

    let held: Vec<String> = view
        .memory_use()
        .into_iter()
        .filter(|(_, b)| *b > 0)
        .map(|(what, b)| format!("{what} {:.0} MiB", b as f64 / (1 << 20) as f64))
        .collect();
    stages.push(("held", held.join(" + "), None));

    // Quiet window: no further work, sample process CPU over a short sleep.
    let cpu0 = process_cpu_ms();
    let quiet = Instant::now();
    std::thread::sleep(Duration::from_millis(250));
    let wall = quiet.elapsed();
    let idle = match (cpu0, process_cpu_ms()) {
        (Some(a), Some(b)) => {
            let cpu = (b - a).max(0.0);
            let pct = if wall.as_secs_f64() > 0.0 {
                100.0 * cpu / (wall.as_secs_f64() * 1_000.0)
            } else {
                0.0
            };
            format!("{pct:.1}% over {:.0} ms (cpu {cpu:.1} ms)", ms(wall))
        }
        _ => "n/a".into(),
    };
    stages.push(("idle cpu", idle, rss_mib()));

    let mut out = format!("{rows} rows, {blocks} differences;");
    for (what, value, rss) in stages {
        let _ = write!(out, " {what} {value}");
        if let Some(mb) = rss {
            let _ = write!(out, " ({mb:.0} MiB)");
        }
        out.push(',');
    }
    out.pop();
    out
}

/// Opening the files in `dir` as the window opens large ones, on another thread, and
/// stopping it as *Cancel* does at nine points from 10% to 90% of the time an open takes:
/// how long until the work noticed and stopped, and until the thread had also freed what it
/// built, each the median and the worst. The window does not wait for either: it drops the
/// job at once. Also the time to read the files a second time, from the file cache.
#[cfg(test)]
pub(crate) fn cancel_bench(dir: &std::path::Path) -> String {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let load = || -> Vec<TextDoc> {
        ["a.txt", "b.txt"]
            .iter()
            .map(|n| text::load_doc(&dir.join(n), None).unwrap())
            .collect()
    };
    let started = Instant::now();
    drop(load());
    let first = ms(started.elapsed());
    let started = Instant::now();
    let docs = load();
    let again = ms(started.elapsed());
    let started = Instant::now();
    let view = TextView::new(docs, &Config::default());
    let open = again + ms(started.elapsed());
    let blocks = view.diff.blocks.len();
    drop(view);

    let (mut noticed_ms, mut freed_ms, mut finished) = (Vec::new(), Vec::new(), 0);
    for tenth in 1..10 {
        let stop = Arc::new(AtomicBool::new(false));
        let (job_stop, dir) = (stop.clone(), dir.to_path_buf());
        let job = std::thread::spawn(move || {
            crate::core::cancel::run(job_stop, move || {
                let docs: Vec<TextDoc> = ["a.txt", "b.txt"]
                    .iter()
                    .map(|n| text::load_doc(&dir.join(n), None).unwrap())
                    .collect();
                TextView::new(docs, &Config::default()).diff.rows.len()
            })
        });
        std::thread::sleep(Duration::from_secs_f64(open * tenth as f64 / 10_000.0));
        *crate::core::cancel::NOTICED.lock().unwrap() = None;
        let asked = Instant::now();
        stop.store(true, Ordering::Relaxed);
        if job.join().unwrap().is_none() {
            let noticed = crate::core::cancel::NOTICED.lock().unwrap().unwrap();
            noticed_ms.push(ms(noticed - asked));
            freed_ms.push(ms(asked.elapsed()));
        } else {
            finished += 1;
        }
    }
    let summary = |v: &mut Vec<f64>| {
        v.sort_by(f64::total_cmp);
        match v.last() {
            Some(worst) => format!("{:.0} ms median, {worst:.0} ms at worst", v[v.len() / 2]),
            None => "-".to_string(),
        }
    };
    format!(
        "{blocks} differences; load {first:.0} ms, load again {again:.0} ms, open {open:.0} ms; \
         stopped in {}; freed in {}{}",
        summary(&mut noticed_ms),
        summary(&mut freed_ms),
        if finished > 0 {
            format!("; {finished} of 9 finished first")
        } else {
            String::new()
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_cursor_restores_unique_hunks_and_flags_ambiguous_contexts() {
        let cfg = Config::default();
        let docs = [
            "one\nold a\nthree\nfour\nfive\nold b\nend\n",
            "one\nnew a\nthree\nfour\nfive\nnew b\nend\n",
        ]
        .map(|text| TextDoc::from_text(None, text))
        .to_vec();
        let original = TextView::new(docs.clone(), &cfg);
        let last = original.diff.blocks.len() - 1;
        let id = original.review_hunk_id(&original.diff.blocks[last]);
        let mut reopened = TextView::new(docs, &cfg);
        reopened.review_decision = Some(Box::new(crate::core::review_state::Decision {
            current_hunk: Some(id),
            ..Default::default()
        }));
        reopened.restore_review_cursor();
        assert_eq!(reopened.cur_block, Some(last));
        let docs = [
            "same\nsame\nold\nsame\nsame\nseparator\nsame\nsame\nold\nsame\nsame\n",
            "same\nsame\nnew\nsame\nsame\nseparator\nsame\nsame\nnew\nsame\nsame\n",
        ]
        .map(|text| TextDoc::from_text(None, text))
        .to_vec();
        let mut ambiguous = TextView::new(docs, &cfg);
        let id = ambiguous.review_hunk_id(&ambiguous.diff.blocks[0]);
        ambiguous.review_decision = Some(Box::new(crate::core::review_state::Decision {
            current_hunk: Some(id),
            state: crate::core::review_state::State::Accepted,
            ..Default::default()
        }));
        ambiguous.restore_review_cursor();
        assert!(ambiguous.review_decision.as_ref().unwrap().stale);
    }

    #[test]
    fn spacing_modes_rebuild_cached_rows_without_changing_documents_or_differences() {
        for texts in [
            vec![
                "start\nend\n",
                "start\ninserted long line that wraps\nextra\nend\n",
            ],
            vec![
                "start\nleft\nend\n",
                "start\nend\n",
                "start\ninserted long line that wraps\nextra\nend\n",
            ],
        ] {
            let docs = texts.iter().map(|t| TextDoc::from_text(None, t)).collect();
            let mut view = TextView::new(docs, &Config::default());
            let rows = format!("{:?}", view.diff.rows);
            for cols in [0, 8] {
                view.text_layout = TextLayout::Aligned;
                view.ensure_layout(cols, 4);
                for pane in &view.layout.panes {
                    assert_eq!(
                        pane.shared
                            .iter()
                            .map(|v| view.layout.lines[v])
                            .collect::<Vec<_>>(),
                        view.layout.lines
                    );
                    assert!(pane.boundaries.iter().eq(0..=view.layout.lines.len()));
                }
                assert!(view.layout.lines.iter().any(
                    |line| matches!(line, VLine::Row(r, _) if view.diff.rows[*r].line(0).is_none())
                ));
                view.text_layout = TextLayout::Compact;
                view.ensure_layout(cols, 4);
                assert!(view.layout.panes[0].shared.len() < view.layout.lines.len());
                for (p, expected) in texts.iter().enumerate() {
                    assert_eq!(view.panes[p].doc.text(), *expected);
                }
                assert_eq!(format!("{:?}", view.diff.rows), rows);
            }
            view.set_collapse(true);
            view.text_layout = TextLayout::Aligned;
            view.ensure_layout(8, 4);
            for pane in &view.layout.panes {
                assert_eq!(
                    pane.shared
                        .iter()
                        .map(|v| view.layout.lines[v])
                        .collect::<Vec<_>>(),
                    view.layout.lines
                );
            }
        }
    }

    #[test]
    fn compact_panes_preserve_real_lines_and_wrapped_segments_in_two_and_three_way_views() {
        for texts in [
            vec![
                "start\nleft\nend\n",
                "start\ninserted\nextra long right hand line\nend\n",
            ],
            vec![
                "start\nleft\nend\n",
                "start\nend\n",
                "start\ninserted\nextra long right hand line\nend\n",
            ],
        ] {
            let docs = texts.iter().map(|t| TextDoc::from_text(None, t)).collect();
            let mut v = TextView::new(docs, &Config::default());
            for cols in [0, 8] {
                v.ensure_layout(cols, 4);
                for p in 0..v.n() {
                    let expected: Vec<(usize, u32)> = v.panes[p]
                        .doc
                        .lines
                        .iter()
                        .enumerate()
                        .flat_map(|(l, text)| {
                            let count = if cols == 0 {
                                1
                            } else {
                                wrap_starts(text, 4, cols).len()
                            };
                            (0..count).map(move |seg| (l, seg as u32))
                        })
                        .collect();
                    let pane = &v.layout.panes[p];
                    let actual: Vec<_> = pane
                        .shared
                        .iter()
                        .map(|index| {
                            let line = &v.layout.lines[index];
                            let VLine::Row(r, seg) = *line else {
                                panic!("unexpected fold")
                            };
                            (v.diff.rows[r].line(p).expect("no alignment filler"), seg)
                        })
                        .collect();
                    assert_eq!(actual, expected);
                    for (local, shared) in pane.shared.iter().enumerate() {
                        assert_eq!(pane.position(shared as f32), local as f32);
                        assert_eq!(pane.position(shared as f32 + 0.5), local as f32 + 0.5);
                    }
                    assert_eq!(
                        pane.position(v.layout.lines.len() as f32),
                        expected.len() as f32
                    );
                }
            }
        }
    }

    #[test]
    fn table_block_merge_preserves_unselected_field_changes_and_undo() {
        let dir = tempfile::tempdir().unwrap();
        let left = "\"SOURCE\nsame\nsame2\nend\",keep\n";
        let right = "\"TARGET\nsame\nsame2\nend\",custom\n";
        let path = dir.path().join("right.csv");
        std::fs::write(&path, right).unwrap();
        let mut v = TextView::new(
            vec![
                TextDoc::from_text(Some("left.csv".into()), left),
                text::load_doc(&path, None).unwrap(),
            ],
            &Config::default(),
        );
        assert_eq!(v.diff.blocks.len(), 2);
        v.copy_block(0, 0, 1);
        let expected = right.replacen("TARGET", "SOURCE", 1);
        assert_eq!(v.panes[1].doc.text(), expected);
        assert_eq!(
            v.table.docs[1].as_ref().unwrap().records[0].cells[1],
            "custom"
        );
        assert_eq!(v.diff.blocks.len(), 1);
        v.undo();
        assert_eq!(v.panes[1].doc.text(), right);
        v.redo();
        assert_eq!(v.panes[1].doc.text(), expected);
        v.save_pane(1).unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), expected);
    }

    #[test]
    fn table_block_merge_rejects_partial_quotes_without_changing_the_document() {
        let right = "a\nsame\nsame2\nb,x\n";
        let mut v = TextView::new(
            vec![
                TextDoc::from_text(Some("left.csv".into()), "\"a\nsame\nsame2\nb\",x\n"),
                TextDoc::from_text(Some("right.csv".into()), right),
            ],
            &Config::default(),
        );
        assert_eq!(v.diff.blocks.len(), 2);
        v.copy_block(0, 0, 1);
        assert_eq!(v.panes[1].doc.text(), right);
        assert!(!v.panes[1].doc.modified);
        assert!(!v.can_undo());
        assert!(!v.status.is_empty());
    }

    /// Copying only the closing line of a quoted cell would leave a line that reads as a
    /// value with a quote in it; the copy is refused. A record with such a value on the side
    /// copied from is copied as it is.
    #[test]
    fn table_block_merge_refuses_half_of_a_quoted_cell_but_copies_stray_quotes() {
        let right = "a\nsame\nsame2\nb,x\n";
        let mut v = TextView::new(
            vec![
                TextDoc::from_text(Some("left.csv".into()), "\"a\nsame\nsame2\nb\",x\n"),
                TextDoc::from_text(Some("right.csv".into()), right),
            ],
            &Config::default(),
        );
        assert_eq!(v.diff.blocks.len(), 2);
        v.copy_block(1, 0, 1);
        assert_eq!(v.panes[1].doc.text(), right);
        assert!(!v.can_undo());
        assert!(!v.status.is_empty());

        let left = "id,size\nTV,55\" screen\n";
        let mut v = TextView::new(
            vec![
                TextDoc::from_text(Some("left.csv".into()), left),
                TextDoc::from_text(Some("right.csv".into()), "id,size\nTV,60\n"),
            ],
            &Config::default(),
        );
        v.copy_block(0, 0, 1);
        assert_eq!(v.panes[1].doc.text(), left);
    }

    /// A TSV compared with a CSV reads each side with its own delimiter, and a cell copied from
    /// one to the other is written with the other's.
    #[test]
    fn each_side_of_a_table_keeps_its_own_delimiter() {
        let mut v = TextView::new(
            vec![
                TextDoc::from_text(Some("left.tsv".into()), "id\tname\n1\t\"A, B\"\n"),
                TextDoc::from_text(Some("right.csv".into()), "id,name\n1,Bob\n"),
            ],
            &Config::default(),
        );
        let cells =
            |v: &TextView, p: usize| v.table.docs[p].as_ref().unwrap().records[1].cells.clone();
        assert_eq!(cells(&v, 0), ["1", "A, B"]);
        assert_eq!(cells(&v, 1), ["1", "Bob"]);
        let row = v
            .table
            .diff
            .rows
            .iter()
            .position(|r| r.line(1) == Some(1))
            .unwrap();
        v.copy_cell(row, 1, 0, 1);
        assert_eq!(v.panes[1].doc.text(), "id,name\n1,\"A, B\"\n");
    }

    /// A CSV saved with semicolons, as a spreadsheet set to a language with decimal commas
    /// writes it, is read as the table it is.
    #[test]
    fn a_semicolon_csv_is_read_with_its_delimiter() {
        let v = TextView::new(
            vec![
                TextDoc::from_text(Some("a.csv".into()), "id;name\n1;\"Smith, J\"\n"),
                TextDoc::from_text(Some("b.csv".into()), "sep=;\nid;name\n1;Doe\n"),
            ],
            &Config::default(),
        );
        assert_eq!(v.table_delims, [';', ';']);
        let a = v.table.docs[0].as_ref().unwrap();
        assert_eq!(a.records[1].cells, ["1", "Smith, J"]);
        // The `sep=;` line is not a record: the header row is the one after it.
        let b = v.table.docs[1].as_ref().unwrap();
        assert_eq!(b.records[0].cells, ["id", "name"]);
        assert_eq!(b.records[0].lines, 1..2);
        assert_eq!(b.records[1].cells, ["1", "Doe"]);
    }

    /// A pane keeps the delimiter its file was opened with: a comma typed into a column name
    /// of a semicolon file does not make the file read as comma separated.
    #[test]
    fn editing_the_first_line_keeps_the_delimiter() {
        let mut v = TextView::new(
            vec![
                TextDoc::from_text(Some("a.csv".into()), "id;name\n"),
                TextDoc::from_text(Some("b.csv".into()), "id;other\n"),
            ],
            &Config::default(),
        );
        v.begin_cell_edit(0, 0, 1);
        let mut edit = v.table.edit.take().unwrap();
        edit.value = "name, full".into();
        v.apply_cell_edit(&edit).unwrap();
        assert_eq!(v.panes[0].doc.text(), "id;name, full\n");
        // Read afresh, the line alone splits as well at its comma, and a tie is a comma.
        assert_eq!(v.table_delims, [';', ';']);
        let a = v.table.docs[0].as_ref().unwrap();
        assert_eq!(a.records[0].cells, ["id", "name, full"]);
    }

    /// A cell past the end of a short record can be edited, which lengthens the record.
    #[test]
    fn a_cell_past_the_end_of_a_short_record_can_be_edited() {
        let mut v = TextView::new(
            vec![
                TextDoc::from_text(Some("a.csv".into()), "a,b,c\n1\n"),
                TextDoc::from_text(Some("b.csv".into()), "a,b,c\n1,2,3\n"),
            ],
            &Config::default(),
        );
        v.begin_cell_edit(0, 1, 2);
        let mut edit = v
            .table
            .edit
            .take()
            .expect("the empty cell opens for editing");
        assert_eq!(edit.value, "");
        edit.value = "x,y".into();
        v.apply_cell_edit(&edit).unwrap();
        assert_eq!(v.panes[0].doc.text(), "a,b,c\n1,,\"x,y\"\n");
    }

    #[test]
    fn selecting_a_multiline_table_record_finds_its_later_difference() {
        let left = "id,note\n1,\"same\nold\"\n";
        let right = "id,note\n1,\"same\nnew\"\n";
        let mut v = TextView::new(
            vec![
                TextDoc::from_text(Some("left.csv".into()), left),
                TextDoc::from_text(Some("right.csv".into()), right),
            ],
            &Config::default(),
        );
        let row = v
            .table
            .diff
            .rows
            .iter()
            .position(|r| r.line(1) == Some(1))
            .unwrap();
        assert!(v.diff.rows[v.diff.row_of_line(1, 1)].block().is_none());
        v.select_table_row(row, 1, 1);
        assert!(v.cur_block.is_some());
        assert_eq!(v.diff.rows[v.cursor_row.unwrap()].line(1), Some(2));
        assert_eq!(v.table.column, 1);
        v.copy_current(true);
        assert_eq!(v.panes[1].doc.text(), left);
    }

    #[test]
    fn table_cell_merge_edit_save_and_undo_preserve_records() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.csv");
        let b = dir.path().join("b.csv");
        let original = "id,note,other\r\n1,\"old\r\n世界\",\"untouched\"\n2,last,\r\n";
        std::fs::write(&a, original.replace("old", "new")).unwrap();
        std::fs::write(&b, original).unwrap();
        let mut v = TextView::new(
            vec![
                text::load_doc(&a, None).unwrap(),
                text::load_doc(&b, None).unwrap(),
            ],
            &Config::default(),
        );
        assert_eq!(v.table.docs[1].as_ref().unwrap().records.len(), 3);
        let row = v
            .table
            .diff
            .rows
            .iter()
            .position(|r| r.line(0) == Some(1))
            .unwrap();
        v.copy_cell(row, 1, 0, 1);
        assert_eq!(v.panes[1].doc.text(), original.replace("old", "new"));
        v.save_pane(1).unwrap();
        assert_eq!(
            std::fs::read_to_string(&b).unwrap(),
            original.replace("old", "new")
        );
        v.undo();
        assert_eq!(table::source(&v.panes[1].doc), original);
        v.redo();
        assert_eq!(v.panes[1].doc.text(), original.replace("old", "new"));
        v.begin_cell_edit(1, 1, 1);
        v.table.edit.as_mut().unwrap().value = "quoted, \"value\"\nnext".into();
        assert!(v.is_modified());
        v.commit_pending_edit();
        let output = table::source(&v.panes[1].doc);
        assert!(output.contains("\"quoted, \"\"value\"\"\nnext\",\"untouched\"\n"));
        assert_eq!(v.table.docs[1].as_ref().unwrap().records.len(), 3);
        v.panes[1].doc.read_only = true;
        let before = output;
        v.copy_cell(row, 1, 0, 1);
        assert_eq!(table::source(&v.panes[1].doc), before);
    }

    fn keyed_view(left: &str, right: &str, m: TableMatch) -> TextView {
        let mut v = TextView::new(
            vec![
                TextDoc::from_text(Some("left.csv".into()), left),
                TextDoc::from_text(Some("right.csv".into()), right),
            ],
            &Config::default(),
        );
        v.set_table_match(m);
        v
    }

    #[test]
    fn a_column_that_tells_reordered_records_apart_is_offered_as_the_key() {
        let table = |text: &str| table::Table::parse(text.to_string(), ',').unwrap();
        let left = table("id,name,amount\n1,a,10\n2,b,20\n3,c,30\n4,d,40\n");
        let moved = table("name,id,amount\nc,3,30\na,1,10\nd,4,40\nb,2,20\nd,4,41\n");
        let m = reorder_hint(&left, &moved, &TableMatch::default()).unwrap();
        assert!(m.header);
        assert_eq!(m.keys, vec![KeyColumn::Name("id".into())]);
        assert_eq!(m.columns, table_match::ColumnPolicy::Name);
        // In the same order, matching by position already lines the records up.
        let edited = table("id,name,amount\n1,a,10\n2,b,21\n3,c,30\n4,d,40\n");
        assert_eq!(reorder_hint(&left, &edited, &TableMatch::default()), None);
        // Without a header row the key is the column's position.
        let (a, b) = (table("1,a\n2,b\n3,c\n"), table("3,c\n1,a\n2,b\n"));
        let m = reorder_hint(&a, &b, &TableMatch::default()).unwrap();
        assert_eq!((m.header, m.keys), (false, vec![KeyColumn::Index(0)]));
        // No column tells these records apart.
        let (a, b) = (table("x,1\nx,1\nx,2\ny,2\n"), table("y,2\nx,2\nx,1\nx,1\n"));
        assert_eq!(reorder_hint(&a, &b, &TableMatch::default()), None);
    }

    #[test]
    fn table_columns_stand_beside_the_column_they_are_compared_with() {
        let (left, right) = ("id,a,b\n1,x,y\n", "id,b,a,c\n1,y,x,z\n");
        let mut v = keyed_view(left, right, TableMatch::default());
        v.table_mode = true;
        assert_eq!(v.table_columns()[..4], [(0, 0), (1, 0), (0, 1), (1, 1)]);
        v.set_table_match(TableMatch {
            columns: table_match::ColumnPolicy::Name,
            ..by_id()
        });
        assert_eq!(
            v.table_columns(),
            [(0, 0), (1, 0), (0, 1), (1, 2), (0, 2), (1, 1), (1, 3)]
        );
    }

    #[test]
    fn numbers_are_told_from_text_as_a_number_format_writes_them() {
        for cell in [
            "12",
            " 75.505 ",
            "-3",
            "1e3",
            "$741,700",
            "82.4%",
            "(1,200.50)",
            "€9",
        ] {
            assert!(is_number(cell), "{cell}");
        }
        for cell in [
            "",
            "abc",
            "2026-09-30",
            "1,2,x",
            "inf",
            "NaN",
            "$",
            "A1",
            "12 kg",
        ] {
            assert!(!is_number(cell), "{cell}");
        }
    }

    #[test]
    fn columns_are_lettered_as_in_a_spreadsheet() {
        let letters = [
            (0, "A"),
            (25, "Z"),
            (26, "AA"),
            (27, "AB"),
            (701, "ZZ"),
            (702, "AAA"),
        ];
        for (column, name) in letters {
            assert_eq!(column_letters(column), name);
        }
    }

    #[test]
    fn key_hints_tell_which_columns_set_every_record_apart() {
        let parse = |text: &str| table::Table::parse(text.to_string(), ',').unwrap();
        let a = parse("id,kind,note\n1,x,\n2,x,b\n3,y,c\n");
        let b = parse("note,id,kind,extra\nc,3,y,q\na,1,x,q\n");
        let hints = key_hints(&a, &b, true, true);
        // `id` is unique on both sides, paired by name with the right's second column.
        assert_eq!(
            hints[0],
            KeyHint {
                column: 0,
                right: Some(1),
                repeated: 0,
                empty: 0
            }
        );
        assert!(hints[0].unique());
        assert_eq!((hints[1].repeated, hints[1].right), (1, Some(2)));
        assert_eq!((hints[2].empty, hints[2].unique()), (1, false));
        // Without the header, columns pair by place, the names counted as values.
        let hints = key_hints(&a, &b, false, false);
        assert_eq!(hints[0].right, Some(0));
        // With the header but columns paired by place, `id` is compared with `note`.
        let hints = key_hints(&a, &b, true, false);
        assert_eq!((hints[0].right, hints[0].unique()), (Some(0), true));
        assert_eq!(hints[2].right, Some(2));
        // A first row of numbers is no header; names some empty or repeated are, and so are
        // names with years among them, when both sides share them.
        assert!(first_row_is_header(&a, &b));
        assert!(!first_row_is_header(&parse("1,x\n2,y\n"), &b));
        assert!(first_row_is_header(&parse("id,,id\n1,2,3\n"), &b));
        let years = parse("region,2023,2024\nNorth,1,2\n");
        assert!(first_row_is_header(
            &years,
            &parse("region,2023,2024\nSouth,3,4\n")
        ));
        assert!(!first_row_is_header(&years, &parse("North,1,2\n")));
        assert!(first_row_is_header(
            &parse("region,2023\nNorth,1\n"),
            &years
        ));
        // Headers renamed entirely are told by the numbers below them; records of text that
        // differ on the two sides are no header.
        assert!(first_row_is_header(
            &parse("id,price\n1,2\n"),
            &parse("key,cost\n1,3\n")
        ));
        assert!(!first_row_is_header(
            &parse("Ada,London\nGrace,Paris\n"),
            &parse("Bob,Rome\nAda,London\n")
        ));
        // A short header of years, one renamed, is not told from a record: the table says so.
        assert!(!first_row_is_header(
            &parse("region,2023\nNorth,1.50\n"),
            &parse("region,2024\nSouth,3.25\n")
        ));
        assert!(!first_row_is_header(
            &parse("1001,shipped\n1003,pending\n"),
            &parse("1002,shipped\n1004,pending\n")
        ));
        // Nor is a record whose amount changed, though amounts vary in their digits.
        assert!(!first_row_is_header(
            &parse("Ada,120.5\nGrace,75.25\nLinus,300.00\n"),
            &parse("Ada,120.75\nGrace,75.30\nLinus,300.00\n")
        ));
        // Two records sharing a status and a country are no header either.
        assert!(!first_row_is_header(
            &parse("1001,Ada,shipped,US\n1003,Cy,pending,FR\n"),
            &parse("1002,Bob,shipped,US\n1004,Di,pending,DE\n")
        ));
        // Nor is a first record unchanged on both sides: its age stands over the ages below,
        // and its city and status recur in their columns.
        assert!(!first_row_is_header(
            &parse("Alice,NYC,30\nBob,LA,41\n"),
            &parse("Alice,NYC,30\nCy,SF,25\n")
        ));
        assert!(!first_row_is_header(
            &parse("Alice,NYC,active\nBob,NYC,active\nCy,LA,idle\n"),
            &parse("Alice,NYC,active\nDi,NYC,active\nEd,LA,idle\n")
        ));
        // Numbers counting up across the row head their columns, as months or weeks do.
        let months = "Region,1,2,3\nNorth,10.5,7.25,3\nSouth,4,8.5,2\n";
        assert!(first_row_is_header(&parse(months), &parse(months)));
        // A header repeated further down, as exports joined together repeat it, is still one,
        // with or without an empty cell at its end; and so when the header was renamed on one
        // side and the numbers below decide.
        let joined = "id,name,status\n1,Ada,open\nid,name,status,\n2,Bob,open\n";
        assert!(first_row_is_header(&parse(joined), &parse(joined)));
        // So with a header of years, which head their columns of numbers as names do.
        let years = "region,2023,2024\nNorth,1.5,2.5\nregion,2023,2024\nSouth,3.5,4.5\n";
        assert!(first_row_is_header(&parse(years), &parse(years)));
        // So in a table longer than the rows looked at.
        let mut long = String::from("id,name\n");
        for i in 1..80 {
            long.push_str(&if i % 20 == 0 {
                "id,name\n".to_string()
            } else {
                format!("{i},n{i}\n")
            });
        }
        assert!(first_row_is_header(&parse(&long), &parse(&long)));
        assert!(first_row_is_header(
            &parse("id,name,amount\n1,Ada,5\nid,name,amount\n2,Bob,7\n"),
            &parse("key,label,total\n1,Ada,5\nkey,label,total\n2,Bob,8\n")
        ));
        // A record repeated below, as a line of a log is, is no repeated header: with nothing
        // named over numbers, its copies count as its values recurring.
        let log = "login,web,ok\nlogout,app,ok\nlogin,web,ok\nsync,cli,fail\nlogin,web,ok\n";
        assert!(!first_row_is_header(&parse(log), &parse(log)));
        // Two numbers counting up are no sign of a header: a record's least and most are.
        assert!(!first_row_is_header(
            &parse("Widget,5,6\nGadget,2,9\n"),
            &parse("Widget,5,6\nGizmo,1,4\n")
        ));
        let mut m = TableMatch::default();
        let names: Vec<String> = ["id", "kind", "note"].map(String::from).to_vec();
        toggle_key(&mut m, (&names, &names), 1, true);
        assert_eq!(
            (m.header, m.keys.clone()),
            (true, vec![KeyColumn::Name("kind".into())])
        );
        toggle_key(&mut m, (&names, &names), 0, true);
        toggle_key(&mut m, (&names, &names), 1, true);
        assert_eq!(m.keys, vec![KeyColumn::Name("id".into())]);
        // The last key stays.
        toggle_key(&mut m, (&names, &names), 0, true);
        assert_eq!(m.keys, vec![KeyColumn::Name("id".into())]);
        // A key is named only by a name both headers have once, and found by its column.
        let (l, r): (Vec<String>, Vec<String>) = (
            ["id", "name"].map(String::from).to_vec(),
            ["ID", "name"].map(String::from).to_vec(),
        );
        assert_eq!(shared_key(&l, &r, 0, true), KeyColumn::Index(0));
        assert_eq!(shared_key(&l, &r, 1, true), KeyColumn::Name("name".into()));
        assert_eq!(shared_key(&l, &r, 1, false), KeyColumn::Index(1));
        let mut m = TableMatch {
            header: true,
            keys: vec![KeyColumn::Index(0)],
            ..TableMatch::default()
        };
        toggle_key(&mut m, (&l, &r), 1, true);
        assert_eq!(
            m.keys,
            vec![KeyColumn::Index(0), KeyColumn::Name("name".into())]
        );
        toggle_key(&mut m, (&l, &r), 0, true);
        assert_eq!(m.keys, vec![KeyColumn::Name("name".into())]);
        // Turning the header on names a key only by a name both headers have once.
        let left: Vec<String> = ["id", "x", "x"].map(String::from).to_vec();
        let right: Vec<String> = ["id", "x", "y"].map(String::from).to_vec();
        let mut m = TableMatch {
            keys: vec![
                KeyColumn::Index(0),
                KeyColumn::Index(1),
                KeyColumn::Index(2),
            ],
            ..TableMatch::default()
        };
        set_header(&mut m, &left, &right, true);
        assert_eq!(
            m.keys,
            vec![
                KeyColumn::Name("id".into()),
                KeyColumn::Index(1),
                KeyColumn::Index(2)
            ]
        );
        set_header(&mut m, &left, &right, false);
        assert_eq!(
            m.keys,
            vec![
                KeyColumn::Index(0),
                KeyColumn::Index(1),
                KeyColumn::Index(2)
            ]
        );
    }

    #[test]
    fn the_cell_details_tell_how_much_two_numbers_differ() {
        assert_eq!(numeric_change("75.50", "75.505").as_deref(), Some("+0.005"));
        assert_eq!(numeric_change("120", "99.5").as_deref(), Some("-20.5"));
        assert_eq!(numeric_change("$1,200", "$1,150").as_deref(), Some("-50"));
        assert_eq!(numeric_change("(10)", "5").as_deref(), Some("+15"));
        // The minus may stand after the currency sign.
        assert_eq!(numeric_change("$-5.00", "$3.00").as_deref(), Some("+8.00"));
        assert_eq!(numeric_change("-€2", "€-2"), None);
        assert_eq!(numeric_change("7", "7.00"), None);
        assert_eq!(numeric_change("7", "seven"), None);
    }

    #[test]
    fn compared_columns_share_a_heading_and_keys_come_first() {
        let (left, right) = ("id,a,b\n1,x,y\n", "id,b,a,c\n1,y,x,z\n");
        let mut v = keyed_view(left, right, TableMatch::default());
        v.table_mode = true;
        v.set_table_match(TableMatch {
            columns: table_match::ColumnPolicy::Name,
            ..by_id()
        });
        let shown = v.shown_columns();
        assert_eq!(shown[..2], [(0, 0), (1, 0)]);
        assert_eq!(v.frozen_columns(&shown), 2);
        // id, a, b, and c that only the right has.
        assert_eq!(v.column_groups(&shown), [0..2, 2..4, 4..6, 6..7]);
        assert_eq!(v.column_title(1, 2), "a");
    }

    #[test]
    fn the_cell_details_mark_what_differs_between_two_cells() {
        let marked = |text: &str, against: Option<&str>| -> Vec<String> {
            let mark = Color32::RED;
            let job = cell_job(text, against, mark, FontId::default(), Color32::BLACK);
            job.sections
                .iter()
                .filter(|s| s.format.background == mark)
                .map(|s| job.text[s.byte_range.start.0..s.byte_range.end.0].to_string())
                .collect()
        };
        assert_eq!(marked("shipped", Some("shipped")), Vec::<String>::new());
        assert_eq!(marked("shipped", None), Vec::<String>::new());
        assert_eq!(marked("75.505", Some("75.50")), ["5"]);
        assert_eq!(marked("A. Chen", Some("B. Okafor")), ["A. Chen"]);
        assert_eq!(marked("aXc", Some("aYYc")), ["X"]);
        assert_eq!(marked("a\nb", Some("a\nc")), ["b"]);
    }

    #[test]
    fn the_row_filter_lists_the_rows_of_one_kind() {
        let left = "id,v\n1,a\n2,b\n3,c\n4,d\n";
        let right = "id,v\n1,a\n3,x\n5,e\n4,d\n";
        let mut v = keyed_view(left, right, by_id());
        v.table_mode = true;
        v.note_sheets();
        let ids = |v: &TextView| -> Vec<String> {
            let d = v.keyed().unwrap();
            v.table_rows()
                .into_iter()
                .map(|i| {
                    let side = usize::from(d.rows[i].records[0].is_none());
                    let record = d.rows[i].records[side].unwrap();
                    v.table.docs[side].as_ref().unwrap().records[record].cells[0].clone()
                })
                .collect()
        };
        // The header row names the columns, so it is not listed.
        assert_eq!(ids(&v).len(), 5);
        for (filter, expected) in [
            (RowFilter::Added, vec!["5"]),
            (RowFilter::Removed, vec!["2"]),
            (RowFilter::Modified, vec!["3"]),
            (RowFilter::Changed, vec!["2", "3", "5"]),
        ] {
            v.table.filter = filter;
            let mut found = ids(&v);
            found.sort();
            assert_eq!(found, expected, "{filter:?}");
        }
        // Going to a row the filter leaves out lists every row again.
        let hidden = keyed_row(&v, 0, "1");
        v.table.filter = RowFilter::Added;
        v.reveal_table_row(hidden);
        assert_eq!(v.table.filter, RowFilter::All);
        // Only the column with a changed cell is shown beside the key.
        v.table.changed_only = true;
        v.table.changed_columns = Some(v.changed_columns());
        assert_eq!(v.shown_columns(), [(0, 0), (1, 0), (0, 1), (1, 1)]);
        v.hide_column(0, 1);
        assert_eq!(v.shown_columns(), [(0, 0), (1, 0)]);
    }

    #[test]
    fn the_sheets_of_a_workbook_are_told_apart_by_their_headings() {
        let heading = |name: &str| format!("# {}\n", trf("label.sheet", &[("name", name.into())]));
        let book = |extra: &str| {
            format!(
                "{}a,b\n1,2\n{}x,y,z\n{extra}{}p\n",
                heading("One"),
                heading("Two"),
                heading("Three")
            )
        };
        let mut v = keyed_view(&book(""), &book("3,4,5\n"), TableMatch::default());
        v.table_mode = true;
        v.note_sheets();
        let sheets = v.table.sheets.clone().unwrap();
        let names: Vec<&str> = sheets.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["One", "Two", "Three"]);
        let differences: Vec<usize> = sheets.iter().map(|s| s.differences).collect();
        assert_eq!(differences, [0, 1, 0]);
        assert_eq!(sheets[1].widths[..2], [3, 3]);
        // The heading of a sheet is its tab, not a row, and its columns are its own.
        v.table.sheet = 0;
        assert_eq!(v.table_rows().len(), 2);
        assert_eq!(v.shown_columns(), [(0, 0), (1, 0), (0, 1), (1, 1)]);
        v.table.sheet = 1;
        assert_eq!(v.table_rows().len(), 2);
        assert_eq!(v.shown_columns().len(), 6);
        // A column hidden on one sheet stays on the others.
        v.hide_column(0, 1);
        assert_eq!(v.shown_columns().len(), 4);
        v.table.sheet = 0;
        assert_eq!(v.shown_columns().len(), 4);
        // Going to a row of another sheet shows that sheet.
        v.table.sheet = 1;
        v.reveal_table_row(sheets[0].rows.start + 1);
        assert_eq!(v.table.sheet, 0);
        // Sheets have no key in common, so keys from a project leave the rows in their place.
        v.set_table_match(TableMatch {
            keys: vec![KeyColumn::Index(0)],
            ..Default::default()
        });
        assert!(v.several_sheets() && v.keyed().is_none());
    }

    #[test]
    fn the_sheets_of_two_workbooks_are_paired_by_name() {
        let heading = |name: &str| format!("# {}\n", trf("label.sheet", &[("name", name.into())]));
        let book = |sheets: &[(&str, &str)]| -> String {
            sheets
                .iter()
                .map(|(name, rows)| heading(name) + rows)
                .collect()
        };
        // The right side has a sheet the left has not, between two they share, and its last
        // sheet under another name.
        let left = book(&[("One", "a,b\n"), ("Two", "c,d\n"), ("Old", "x\n")]);
        let right = book(&[
            ("One", "a,b\n"),
            ("Extra", "c,d\n"),
            ("Two", "c,e\n"),
            ("New", "x\n"),
        ]);
        let mut v = keyed_view(&left, &right, TableMatch::default());
        v.table_mode = true;
        v.note_sheets();
        let sheets = v.table.sheets.clone().unwrap();
        let names: Vec<&str> = sheets.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["One", "Extra", "Two", "Old", "New"]);
        // A sheet of one side is not lined up with a sheet of another name.
        for (sheet, sides) in [(1, [false, true]), (3, [true, false]), (4, [false, true])] {
            for row in sheets[sheet].rows.clone() {
                let has = [0, 1].map(|p| v.table.diff.rows[row].line(p).is_some());
                assert_eq!(has, sides, "{}", sheets[sheet].name);
            }
        }
        let differences: Vec<usize> = sheets.iter().map(|s| s.differences).collect();
        assert_eq!(differences, [0, 2, 1, 2, 2]);
        // Every record is on exactly one row, in the order of its side.
        for p in 0..2 {
            let lines: Vec<usize> = v.table.diff.rows.iter().filter_map(|r| r.line(p)).collect();
            let records = v.table.docs[p].as_ref().unwrap().records.len();
            assert_eq!(lines, (0..records).collect::<Vec<_>>());
        }
    }

    #[test]
    fn worksheet_key_compare_uses_only_its_records_and_reports_its_key() {
        let heading = |name: &str| format!("# {}\n", trf("label.sheet", &[("name", name.into())]));
        let other = heading("Other") + "different,columns\na,b\n\n";
        let left = heading("Plan") + "id,value\n1,one\n2,two\n\n" + &other;
        let right = other + &heading("Plan") + "value,id\nupdated,2\none,1\n\n";
        let mut workbook = keyed_view(&left, &right, TableMatch::default());
        workbook.sheet_request = workbook.sheet_documents("Plan").map(Box::new);
        let view = workbook.take_sheet_request(&Config::default()).unwrap();
        let diff = view.keyed().expect("matched by worksheet key");
        assert_eq!(diff.counts.modified, 1);
        assert_eq!(diff.counts.identical, 1);
        assert_eq!(diff.counts.ambiguous, 0);
        assert_eq!((diff.counts.added, diff.counts.removed), (0, 0));
        assert_eq!(view.table_match.keys, [KeyColumn::Name("id".into())]);
        assert_eq!(view.table.docs[0].as_ref().unwrap().records.len(), 3);
        assert!(view.titles().iter().all(|title| title.ends_with(" — Plan")));
        assert!(view.panes.iter().all(|pane| pane.doc.read_only));
        assert!(view
            .table_report_lines(diff)
            .iter()
            .any(|line| line.contains("id")));
    }

    #[test]
    fn worksheet_key_compare_keeps_a_side_without_sheet_headings() {
        let heading = |name: &str| format!("# {}\n", trf("label.sheet", &[("name", name.into())]));
        let left = format!("{}id,value\n1,one\n2,two\n\n", heading("Plan"));
        let right = "id,value\n1,one\n2,two\n".to_string();
        let mut workbook = keyed_view(&left, &right, TableMatch::default());
        workbook.table_mode = true;
        workbook.note_sheets();
        workbook.sheet_request = workbook.sheet_documents("Plan").map(Box::new);
        let view = workbook.take_sheet_request(&Config::default()).unwrap();
        assert_eq!(view.table.docs[0].as_ref().unwrap().records.len(), 3);
        assert_eq!(view.table.docs[1].as_ref().unwrap().records.len(), 3);
        assert_eq!(
            view.table.docs[1].as_ref().unwrap().records[0].cells,
            ["id".to_string(), "value".to_string()]
        );
        let diff = view.keyed().expect("matched by worksheet key");
        assert_eq!(diff.counts.identical, 2);
        assert_eq!(view.table_match.keys, [KeyColumn::Name("id".into())]);
    }

    #[test]
    fn worksheet_key_compare_keeps_merge_padding_once() {
        use crate::core::extract::{TableMerge, TableMerges};
        let heading = |name: &str| format!("# {}\n", trf("label.sheet", &[("name", name.into())]));
        let text = format!(
            "{}id,value\n1,one\n2,two\n\n{}x\n\n",
            heading("Plan"),
            heading("Other")
        );
        let mut workbook = keyed_view(&text, &text, TableMatch::default());
        // Two blank rows past the written Plan records, so the merge can reach them.
        let padding: Vec<_> = std::iter::once(4..6).collect();
        let merge = TableMerge::new(1, (3, 0), (4, 1));
        for pane in &mut workbook.panes {
            pane.doc.sheet_merges = TableMerges::new(vec![merge], padding.clone());
        }
        workbook.rediff();
        workbook.sheet_request = workbook.sheet_documents("Plan").map(Box::new);
        let view = workbook.take_sheet_request(&Config::default()).unwrap();
        let table = view.table.docs[0].as_ref().unwrap();
        assert_eq!(table.records.len(), 5);
        assert_eq!(table.records[2].cells, ["2".to_string(), "two".to_string()]);
        let merges = &view.panes[0].doc.sheet_merges;
        assert!(!merges.is_padding(2));
        assert!(merges.is_padding(3) && merges.is_padding(4));
        let diff = view.keyed().expect("matched by worksheet key");
        assert_eq!(diff.counts.identical, 4);
        assert_eq!(diff.counts.ambiguous, 0);
        assert!(diff.warnings.is_empty());
    }

    #[test]
    fn workbook_merge_geometry_survives_alignment_without_changing_values() {
        use crate::core::extract::{TableMerge, TableMerges};
        let heading = |name: &str| format!("# {}\n", trf("label.sheet", &[("name", name.into())]));
        let book = |rows: &str| {
            TextDoc::from_text(
                Some("book.xlsx".into()),
                &format!("{}{rows}\n{}Other\n\n", heading("First"), heading("Second")),
            )
        };
        let mut left = book("first,Anchor\nsecond\nthird\n");
        let mut right = book("first,Anchor\nsecond\nthird\n");
        let vertical = TableMerge::new(1, (0, 1), (3, 1));
        let horizontal = TableMerge::new(1, (0, 1), (0, 3));
        let blank = TableMerge::new(1, (4, 1), (4, 3));
        left.sheet_merges =
            TableMerges::new(vec![vertical, blank], std::iter::once(4..6).collect());
        right.sheet_merges = TableMerges::new(vec![horizontal], Vec::new());
        let mut v = TextView::new(vec![left.clone(), right], &strict_config());
        v.note_sheets();
        assert!(v.diff.is_identical());
        assert!(v.table.diff.is_identical());
        assert_eq!(v.sheet().unwrap().differences, 0);
        assert!(v.shown_columns().contains(&(1, 3)));
        let gaps = v.table_merge_gaps();
        assert_eq!(v.merged_cell(1, 0, 1, &gaps[0]), Some(vertical));
        assert_eq!(v.merged_cell(1, 1, 3, &gaps[1]), Some(horizontal));
        assert_eq!(v.merged_cell(2, 1, 1, &gaps[1]), None);
        v.table_mode = true;
        let padding = v
            .table
            .diff
            .rows
            .iter()
            .position(|row| row.line(0) == Some(5))
            .unwrap();
        v.select_table_row(padding, 0, 1);
        assert_eq!(v.table_cursor(), Some(padding));
        v.select_table_row(1, 0, 1);
        let output = frame(&mut v, &egui::Context::default(), Vec::new());
        let text: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
                _ => None,
            })
            .collect();
        for label in ["B1:B4", "B1:D1", "▣", "←"] {
            assert!(text.contains(&label), "{label}: {text:?}");
        }

        let right = book("first,Anchor\ninserted\nsecond\nthird,Visible\n");
        let mut v = TextView::new(vec![left, right], &strict_config());
        v.note_sheets();
        let gaps = v.table_merge_gaps();
        let inserted = v
            .table
            .diff
            .rows
            .iter()
            .position(|r| r.line(1) == Some(2))
            .unwrap();
        assert_eq!(v.table.diff.rows[inserted].line(0), None);
        assert_eq!(v.merged_cell(inserted, 0, 1, &gaps[0]), Some(vertical));
        assert_eq!(v.merged_cell(inserted, 0, 2, &gaps[0]), None);
        let changed = v
            .table
            .diff
            .rows
            .iter()
            .position(|r| r.line(1) == Some(4))
            .unwrap();
        assert!(v.cell_changed(changed, 1, 1, &diff::Normalizer::new(&v.opts)));
        assert_eq!(v.changed_columns(), HashSet::from([(0, 1), (1, 1)]));

        let file = |rows| TextDoc::from_text(Some("book.xlsx".into()), rows);
        let mut left = file("id,value\n1,Anchor\n");
        left.sheet_merges = TableMerges::new(
            vec![TableMerge::new(0, (1, 1), (2, 1))],
            std::iter::once(2..3).collect(),
        );
        let mut v = TextView::new(vec![left, file("id,value\n1,Anchor\n")], &strict_config());
        v.table_mode = true;
        v.set_table_match(by_id());
        assert!(v.table.diff.is_identical());
        assert_eq!(v.keyed().unwrap().counts.ambiguous, 0);
        assert!(v.keyed().unwrap().warnings.is_empty());
    }

    #[test]
    fn workbook_row_copy_uses_visible_values_in_both_table_matching_modes() {
        use crate::core::extract::{TableMerge, TableMerges};
        let left_text = "id,value,note\n1,Keep,Shown\n2,Anchor,\"hidden\nvalue\"\n";
        let right_text = "id,value,note\n1,Keep,Shown\n";
        let mut left = TextDoc::from_text(Some("book.xlsx".into()), left_text);
        left.read_only = true;
        left.sheet_merges = TableMerges::new(vec![TableMerge::new(0, (2, 1), (2, 2))], Vec::new());
        for keyed in [false, true] {
            let right = TextDoc::from_text(Some("table.csv".into()), right_text);
            let mut v = TextView::new(vec![left.clone(), right], &strict_config());
            v.table_mode = true;
            if keyed {
                v.set_table_match(by_id());
            }
            assert_eq!(v.diff_position().1, 1);
            v.first_diff();
            v.copy_current(true);
            assert_eq!(
                table::source(&v.panes[1].doc),
                format!("{right_text}2,Anchor\n")
            );
            assert_eq!(table::source(&v.panes[0].doc), left_text);
            assert_eq!(v.diff_position().1, 0);
        }
    }

    #[test]
    fn positional_workbook_navigation_counts_displayed_values() {
        use crate::core::extract::{TableMerge, TableMerges};
        let book = |rows| {
            let mut doc = TextDoc::from_text(Some("book.xlsx".into()), rows);
            doc.sheet_merges =
                TableMerges::new(vec![TableMerge::new(0, (0, 0), (0, 1))], Vec::new());
            doc
        };
        let left = book("Anchor,hidden\nsame\nold\nseparator\nbefore\n");
        let right = book("Anchor,different\nsame\nnew\nseparator\nafter\n");
        let mut v = TextView::new(vec![left, right], &strict_config());
        v.table_mode = true;
        assert_eq!(v.diff_position(), (Some(0), 2));
        assert_eq!(v.change_counts(), Some((2, 2)));
        v.first_diff();
        assert_eq!(v.table_cursor(), Some(2));
        assert_eq!(v.diff_position(), (Some(0), 2));
        assert!(v.next_diff(false));
        assert_eq!(v.table_cursor(), Some(4));
        assert_eq!(v.diff_position(), (Some(1), 2));
        assert!(v.prev_diff(false));
        assert!(!v.prev_diff(false));
        v.last_diff();
        assert_eq!(v.table_cursor(), Some(4));
        v.go_to_diff(0);
        assert_eq!(v.table_cursor(), Some(2));
        v.table_mode = false;
        assert_eq!(v.diff_position().1, 3);
    }

    #[test]
    fn keyed_workbook_matching_ignores_explicit_blank_merge_rows() {
        use crate::core::extract::{TableMerge, TableMerges};
        let file = |rows| TextDoc::from_text(Some("book.xlsx".into()), rows);
        let mut left = file("id,value\n1,Anchor\n,hidden\n");
        left.sheet_merges = TableMerges::new(vec![TableMerge::new(0, (1, 1), (2, 1))], Vec::new());
        let mut v = TextView::new(vec![left, file("id,value\n1,Anchor\n")], &strict_config());
        v.table_mode = true;
        v.set_table_match(by_id());
        assert!(v.table.diff.is_identical());
        assert!(v.display_cell(0, 2, 1).is_none_or(str::is_empty));
        assert_eq!(v.keyed().unwrap().counts.ambiguous, 0);
        assert!(v.keyed().unwrap().warnings.is_empty());
    }

    #[test]
    fn a_vertical_merge_bridges_gaps_when_keyed_order_reverses_its_records() {
        use crate::core::extract::{TableMerge, TableMerges};
        let file = |rows| TextDoc::from_text(Some("book.xlsx".into()), rows);
        let mut left = file("id,value\n30,Anchor\n10\n");
        let merge = TableMerge::new(0, (1, 1), (2, 1));
        left.sheet_merges = TableMerges::new(vec![merge], Vec::new());
        let right = file("id,value\n10\n20,Added\n30,Anchor\n");
        let mut v = TextView::new(vec![left, right], &strict_config());
        v.table_mode = true;
        v.set_table_match(TableMatch {
            order: table_match::RowOrder::Right,
            ..by_id()
        });
        v.note_sheets();
        let index = v
            .table
            .diff
            .rows
            .iter()
            .position(|r| r.line(1) == Some(2))
            .unwrap();
        assert_eq!(v.table.diff.rows[index - 1].line(0), Some(2));
        assert_eq!(v.table.diff.rows[index].line(0), None);
        assert_eq!(v.table.diff.rows[index + 1].line(0), Some(1));
        let gaps = v.table_merge_gaps();
        assert_eq!(v.merged_cell(index, 0, 1, &gaps[0]), Some(merge));
    }

    #[test]
    fn sample_workbooks_cover_each_pair_of_merge_shapes() {
        let cfg = strict_config();
        let docs = ["left", "right"]
            .into_iter()
            .map(|side| {
                let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("samples")
                    .join(side)
                    .join("docs/budget.xlsx");
                crate::core::unpacker::load_doc(&path, &cfg.diff, None).unwrap()
            })
            .collect();
        let mut v = TextView::new(docs, &cfg);
        v.note_sheets();
        v.table.sheet = v
            .table
            .sheets
            .as_ref()
            .unwrap()
            .iter()
            .position(|sheet| sheet.name == "Merged Cells")
            .unwrap();
        let gaps = v.table_merge_gaps();
        let mut cases = HashSet::new();
        for index in v.table_rows() {
            let row = v.table.diff.rows[index];
            let Some(record) = row.line(0) else { continue };
            let cells = &v.table.docs[0].as_ref().unwrap().records[record].cells;
            let [left, right, placement, ..] = cells.as_slice() else {
                continue;
            };
            if !matches!(
                placement.as_str(),
                "Same anchor" | "Offset overlap" | "Disjoint"
            ) {
                continue;
            }
            let left_anchor = (1, 4);
            let right_anchor = match placement.as_str() {
                "Same anchor" => (1, 4),
                "Disjoint" => (1, 7),
                _ if right == "vertical" => (0, 4),
                _ => (1, 3),
            };
            let merge_at = |pane, record, column| {
                let index = v
                    .table
                    .diff
                    .rows
                    .iter()
                    .position(|row| row.line(pane) == Some(record))
                    .unwrap();
                v.merged_cell(index, pane, column, &gaps[pane])
            };
            let right_record = v.table.docs[1]
                .as_ref()
                .unwrap()
                .records
                .iter()
                .position(|r| r.cells.get(..3) == Some(&cells[..3]))
                .unwrap();
            let left_merge = merge_at(0, record + left_anchor.0, left_anchor.1);
            let right_merge = merge_at(1, right_record + right_anchor.0, right_anchor.1);
            for (merge, expected) in [(left_merge, left), (right_merge, right)] {
                let shape = merge.map_or("none", |m| {
                    match (m.first.0 != m.last.0, m.first.1 != m.last.1) {
                        (false, true) => "horizontal",
                        (true, false) => "vertical",
                        (true, true) => "rectangle",
                        (false, false) => unreachable!(),
                    }
                });
                assert_eq!(shape, expected);
            }
            if let (Some(a), Some(b)) = (left_merge, right_merge) {
                let overlaps = a.first.0 <= b.last.0
                    && b.first.0 <= a.last.0
                    && a.first.1 <= b.last.1
                    && b.first.1 <= a.last.1;
                assert_eq!(overlaps, placement != "Disjoint");
                assert_eq!(a.first == b.first, placement == "Same anchor");
            }
            assert!(cases.insert((left, right, placement)));
        }
        assert_eq!(cases.len(), 16 + 9 * 2);
    }

    fn by_id() -> TableMatch {
        TableMatch {
            header: true,
            keys: vec![KeyColumn::Name("id".into())],
            ..Default::default()
        }
    }

    /// The row of the rows matched by key whose record on `side` has `id` in its first cell.
    fn keyed_row(v: &TextView, side: usize, id: &str) -> usize {
        let d = v.keyed().unwrap();
        let table = v.table.docs[side].as_ref().unwrap();
        (0..d.rows.len())
            .find(|&i| d.rows[i].records[side].is_some_and(|r| table.records[r].cells[0] == id))
            .unwrap()
    }

    #[test]
    fn large_tables_match_by_key_in_the_background_and_can_be_stopped() {
        let left: String = std::iter::once("id,v\n".to_string())
            .chain((0..300).map(|i| format!("{i},{i}\n")))
            .collect();
        let right: String = std::iter::once("id,v\n".to_string())
            .chain(
                (0..300)
                    .rev()
                    .map(|i| format!("{i},{}\n", i + usize::from(i == 7))),
            )
            .collect();
        let mut v = keyed_view(&left, &right, by_id());
        let at_once = v.keyed().unwrap().clone();
        v.select_keyed_row(keyed_row(&v, 0, "7"));
        let finish = |v: &mut TextView| {
            let start = std::time::Instant::now();
            while v.table.job.is_some() {
                assert!(start.elapsed() < std::time::Duration::from_secs(20));
                std::thread::sleep(std::time::Duration::from_millis(5));
                v.poll_table_job();
            }
        };

        v.table.background_at = Some(100);
        v.set_table_match(TableMatch {
            order: table_match::RowOrder::Key,
            ..by_id()
        });
        assert!(v.table.job.is_some());
        assert!(v.keyed().is_none() && v.table.diff.rows.is_empty());
        assert_eq!(v.table.selected, None);
        // nothing pairs records by position while the match runs
        let lines = v.panes[1].doc.lines.clone();
        v.copy_current(true);
        let first = v.significant().next().unwrap();
        v.copy_block(first, 0, 1);
        v.copy_rows(0, v.diff.rows.len() - 1, 0, 1);
        assert_eq!(v.panes[1].doc.lines, lines);
        assert!(!v.next_diff(false) && !v.prev_diff(false));
        // compared again before it ends, the selection to make is kept
        v.rediff();
        assert!(v.table.job.is_some());
        finish(&mut v);
        let d = v.keyed().unwrap();
        assert_eq!(d.counts, at_once.counts);
        assert_eq!(d.rows.len(), at_once.rows.len());
        assert_eq!(v.table_cursor(), Some(keyed_row(&v, 0, "7")));

        // Stopped: by position, and saying so, until matched again.
        v.set_table_match(by_id());
        v.table
            .job
            .as_ref()
            .unwrap()
            .cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        finish(&mut v);
        assert_eq!(
            v.table.keyed.as_deref(),
            Some(&Err(table_match::Problem::Cancelled))
        );
        assert!(!v.table.diff.rows.is_empty());
        v.rediff();
        finish(&mut v);
        assert_eq!(v.keyed().unwrap().counts, at_once.counts);
    }

    #[test]
    fn reports_of_tables_matched_by_key_record_how_and_what_was_found() {
        use crate::core::report::ReportFormat;
        let left = "id,v\n1,a\n2,b\n2,c\n";
        let right = "id,v\n2,b\n1,z\n3,d\n";
        let m = TableMatch {
            order: table_match::RowOrder::Key,
            rel_tolerance: 0.01,
            ..by_id()
        };
        let v = keyed_view(left, right, m);
        let xml = (v.report_job(ReportFormat::Xml, "", Default::default()))();
        let at = xml
            .find("<table-match version=\"1\"")
            .expect("table-match element");
        assert!(at < xml.find("</comparison>").unwrap());
        assert!(xml.contains(
            "header=\"true\" columns=\"position\" order=\"key\" ignore-order=\"false\" abs-tolerance=\"0\" rel-tolerance=\"0.01\""
        ));
        assert!(xml.contains("<key name=\"id\"/>"));
        assert!(xml.contains("modified=\"1\""), "{xml}");
        assert!(xml.contains("<warning kind=\"duplicate_keys\" side=\"0\" records=\"2\"/>"));
        // The differences are still those of the text.
        assert!(xml.contains("<difference index=\"1\""));

        let html = (v.report_job(ReportFormat::Html, "", Default::default()))();
        let section = html.find("<section class=\"table-match\">").unwrap();
        assert!(section < html.find("<p class=\"foot\">").unwrap());
        assert!(html.contains("Rows in: Key order"), "{html}");
        assert!(html.contains("Numeric tolerance: 1%"));

        let plain = keyed_view(left, right, TableMatch::default());
        assert!(
            !(plain.report_job(ReportFormat::Xml, "", Default::default()))()
                .contains("table-match")
        );
        assert!(
            !(plain.report_job(ReportFormat::Html, "", Default::default()))()
                .contains("table-match")
        );
    }

    #[test]
    fn rows_matched_by_key_navigate_and_copy_cells_records_and_removals() {
        let left = "id,name,price\n1,Ann,10\n2,Bob,20\n3,Cy,30\n4,Dee,40\n";
        let right = "id,name,price\n3,Cy,30\n1,Ann,11\n2,Bob,20\n5,Eve,50\n";
        let mut v = keyed_view(left, right, by_id());
        let d = v.keyed().unwrap();
        assert_eq!(
            (
                d.counts.modified,
                d.counts.added,
                d.counts.removed,
                d.counts.ambiguous
            ),
            (1, 1, 1, 0)
        );
        assert!(d.counts.moved > 0);
        let mut m = by_id();
        m.ignore_order = true;
        v.set_table_match(m);
        assert_eq!(v.diff_position(), (None, 3));

        v.first_diff();
        assert_eq!(v.table_cursor(), Some(keyed_row(&v, 0, "1")));
        assert_eq!(v.table.column, 2);
        assert_eq!(v.diff_position(), (Some(0), 3));
        v.copy_current(false);
        let left1 = left.replace("1,Ann,10", "1,Ann,11");
        assert_eq!(v.panes[0].doc.text(), left1);
        assert_eq!(v.diff_position().1, 2);

        let added = keyed_row(&v, 1, "5");
        v.select_keyed_row(added);
        v.copy_current(false);
        let left2 = left1.replace("2,Bob,20\n", "2,Bob,20\n5,Eve,50\n");
        assert_eq!(v.panes[0].doc.text(), left2);

        let removed = keyed_row(&v, 0, "4");
        v.select_keyed_row(removed);
        v.copy_current(false);
        assert_eq!(v.panes[0].doc.text(), left2.replace("4,Dee,40\n", ""));
        assert_eq!(v.diff_position(), (None, 0));
        assert!(!v.next_diff(false));

        v.undo();
        v.undo();
        v.undo();
        assert_eq!(v.panes[0].doc.text(), left);
        assert_eq!(v.panes[1].doc.text(), right);
    }

    #[test]
    fn removing_a_record_moves_on_to_the_next_difference_without_passing_it() {
        let mut v = keyed_view("id,v\n2,b\n3,c\n", "id,v\n", by_id());
        v.select_keyed_row(keyed_row(&v, 0, "2"));
        v.copy_current(false);
        assert_eq!(v.panes[0].doc.text(), "id,v\n3,c\n");
        assert_eq!(v.table_cursor(), Some(keyed_row(&v, 0, "3")));
        assert_eq!(v.diff_position(), (Some(0), 1));
    }

    #[test]
    fn rows_with_ambiguous_keys_are_never_copied() {
        let left = "id,v\n1,a\n2,b\n";
        let right = "id,v\n1,x\n1,y\n2,b\n";
        let mut v = keyed_view(left, right, by_id());
        assert_eq!(v.keyed().unwrap().counts.ambiguous, 2);
        v.first_diff();
        let row = v.table_cursor().unwrap();
        assert_eq!(v.keyed().unwrap().rows[row].state, RowState::Ambiguous);
        v.copy_current(true);
        v.copy_current(false);
        v.copy_cell(row, 1, 0, 1);
        assert_eq!(v.panes[0].doc.text(), left);
        assert_eq!(v.panes[1].doc.text(), right);
        assert!(!v.can_undo());
        assert_eq!(v.status, tr("table.ambiguous_copy"));
    }

    #[test]
    fn columns_paired_by_name_copy_into_the_paired_column() {
        let left = "id,a,b\n1,x,y\n2,p,q\n";
        let right = "id,b,a\n1,y,z\n2,q,p\n";
        let mut m = by_id();
        m.columns = table_match::ColumnPolicy::Name;
        let mut v = keyed_view(left, right, m);
        assert_eq!(v.diff_position(), (None, 1));
        v.first_diff();
        v.copy_current(true);
        assert_eq!(v.panes[1].doc.text(), "id,b,a\n1,y,x\n2,q,p\n");
        v.undo();
        let row = keyed_row(&v, 0, "1");
        v.copy_cell(row, 1, 0, 1);
        assert_eq!(v.panes[1].doc.text(), "id,b,a\n1,y,x\n2,q,p\n");
    }

    #[test]
    fn a_missing_key_column_falls_back_to_position_and_says_why() {
        let left = "id,v\n1,a\n";
        let right = "code,v\n1,a\n";
        let v = keyed_view(left, right, by_id());
        assert!(v.keyed().is_none());
        assert!(matches!(
            v.table.keyed.as_deref(),
            Some(Err(table_match::Problem::MissingKey { side: 1, .. }))
        ));
        assert_eq!(v.table.diff.rows.len(), 2);
    }

    #[test]
    fn tolerances_parse_as_absolute_or_percent() {
        assert_eq!(parse_tolerance(""), Some((0.0, 0.0)));
        assert_eq!(parse_tolerance(" 0.5 "), Some((0.5, 0.0)));
        assert_eq!(parse_tolerance("1%"), Some((0.0, 0.01)));
        assert_eq!(parse_tolerance("-1"), None);
        assert_eq!(parse_tolerance("abc"), None);
        assert_eq!(parse_tolerance("inf"), None);
        let m = TableMatch {
            rel_tolerance: 0.01,
            ..Default::default()
        };
        assert_eq!(tolerance_text(&m), "1%");
    }

    #[test]
    fn table_rejects_edits_after_underlying_document_changes() {
        let mut v = TextView::new(
            vec![
                TextDoc::from_text(Some("a.csv".into()), "a,b\n"),
                TextDoc::from_text(Some("b.csv".into()), "a,c\n"),
            ],
            &Config::default(),
        );
        v.begin_cell_edit(1, 0, 1);
        let mut edit = v.table.edit.take().unwrap();
        edit.value = "edited".into();
        v.panes[1].doc.lines[0] = "external,change".into();
        assert!(v.apply_cell_edit(&edit).is_err());
        assert_eq!(v.panes[1].doc.lines[0], "external,change");
    }

    fn strict_config() -> Config {
        Config {
            diff: DiffOptions {
                ignore_eol: false,
                ignore_codepage: false,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn copy_all_transfers_formats_across_content_blocks_and_undoes() {
        let cfg = strict_config();
        let mut a = TextDoc::from_text(None, "one\r\nTWO\r\nthree\r\n");
        a.encoding = TextEncoding::Utf16Le;
        a.bom = true;
        let b = TextDoc::from_text(None, "one\ntwo\nthree\n");
        let old = format_of(&b);
        let mut v = TextView::new(vec![a.clone(), b], &cfg);
        assert!(v.diff.blocks.len() > 1);
        v.copy_all(0, 1);
        assert!(v.diff.is_identical());
        assert_eq!(format_of(&v.panes[1].doc), format_of(&a));
        v.undo();
        assert_eq!(format_of(&v.panes[1].doc), old);
        assert_eq!(v.panes[1].doc.lines[1], "two");
        v.redo();
        assert!(v.diff.is_identical());
    }

    #[test]
    fn auto_merge_combines_text_and_each_independent_format_property() {
        let cfg = strict_config();
        let left = TextDoc::from_text(None, "ONE\ntwo\n");
        let base = TextDoc::from_text(None, "one\ntwo\n");
        let mut right = TextDoc::from_text(None, "one\r\ntwo\r\n");
        right.bom = true;
        right.encoding = TextEncoding::Utf16Le;
        let original = format_of(&base);
        let mut v = TextView::new(vec![left, base, right.clone()], &cfg);
        assert_eq!(v.diff.conflicts(), 0);
        assert!(v
            .diff
            .blocks
            .iter()
            .any(|b| b.kind == BlockKind::Compatible));
        v.auto_merge();
        assert_eq!(v.panes[1].doc.lines, ["ONE", "two"]);
        assert_eq!(format_of(&v.panes[1].doc), format_of(&right));
        assert_eq!(v.diff.conflicts(), 0);
        v.undo();
        assert_eq!(v.panes[1].doc.lines, ["one", "two"]);
        assert_eq!(format_of(&v.panes[1].doc), original);
        v.redo();
        assert_eq!(v.panes[1].doc.lines, ["ONE", "two"]);
        assert_eq!(format_of(&v.panes[1].doc), format_of(&right));
    }

    #[test]
    fn format_regression_mixed_eol_merge_save_undo_redo() {
        for (base, left, right, expected) in [
            ("a\nb\nc\n", "a\r\nb\nc\n", "a\nb\nc\r\n", "a\r\nb\nc\r\n"),
            (
                "a\nb\nc\nd\n",
                "added\na\r\nb\nc\nd\n",
                "a\nb\nc\r\nd\n",
                "added\na\r\nb\nc\r\nd\n",
            ),
            (
                "a\nb\nc\nd\n",
                "a\r\nc\nd\n",
                "a\nb\nc\r\nd\n",
                "a\r\nc\r\nd\n",
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let out = dir.path().join("merged.txt");
            std::fs::write(&out, base).unwrap();
            let docs = vec![
                TextDoc::from_text(None, left),
                TextDoc::from_text(Some(out.clone()), base),
                TextDoc::from_text(None, right),
            ];
            let mut v = TextView::new(docs, &strict_config());
            assert_eq!(v.diff.conflicts(), 0);
            v.auto_merge();
            assert_eq!(v.diff.conflicts(), 0);
            assert_eq!(v.panes[1].doc.text(), expected);
            assert!(v.panes[1].doc.preserve_eols);
            v.save_pane(1).unwrap();
            assert_eq!(std::fs::read(&out).unwrap(), expected.as_bytes());
            v.undo();
            assert_eq!(v.panes[1].doc.text(), base);
            assert!(!v.panes[1].doc.preserve_eols);
            assert!(v.panes[1].doc.modified);
            v.redo();
            assert_eq!(v.panes[1].doc.text(), expected);
            assert!(v.panes[1].doc.preserve_eols);
        }
    }

    #[test]
    fn merge_preview_cannot_validate_unresolved_eol_or_encoding_conflicts() {
        use crate::core::merge_validation::{validate, ValidationStatus};
        let cfg = strict_config();
        let eols = ["one\r\n", "one\n", "one\r"]
            .map(|s| TextDoc::from_text(None, s))
            .to_vec();
        let mut encodings = vec![TextDoc::from_text(None, "one\n"); 3];
        encodings[0].encoding = TextEncoding::Utf16Le;
        encodings[2].encoding = TextEncoding::Utf16Be;
        for docs in [eols, encodings] {
            let output = docs[1].clone();
            let view = TextView::new(docs, &cfg);
            let plan = view.preview_merge(&cfg).unwrap();
            assert!(plan.actions.iter().any(|a| a.operation == "conflict"));
            let bytes = text::encode(&output.text(), output.encoding, output.bom);
            assert_eq!(
                validate(&plan, &output, &bytes).status,
                ValidationStatus::Failed
            );
        }
    }

    #[test]
    fn preview_and_auto_merge_use_the_same_nontrivial_synchronization_points() {
        let cfg = Config::default();
        let docs = [
            "left\nsame\nend\n",
            "base\nsame\nend\n",
            "right\nsame\nend\n",
        ]
        .map(|s| TextDoc::from_text(None, s))
        .to_vec();
        let unsynced = TextView::new(docs.clone(), &cfg)
            .preview_merge(&cfg)
            .unwrap();
        let mut actual = TextView::new(docs, &cfg);
        actual.sync_points = vec![[1, 0, 1]];
        let plan = actual.preview_merge(&cfg).unwrap();
        // Conflicts retain the base, so different alignments can produce the same bytes.
        // Check that the synchronization point changes the planned ranges instead.
        assert_ne!(
            plan.actions.iter().map(|a| &a.ranges).collect::<Vec<_>>(),
            unsynced
                .actions
                .iter()
                .map(|a| &a.ranges)
                .collect::<Vec<_>>()
        );
        actual.auto_merge();
        let output = &actual.panes[1].doc;
        assert_eq!(plan.preview.as_deref(), Some(output.text().as_str()));
        assert_eq!(
            plan.expected_digest,
            Some(crate::core::analysis::digest(&text::encode(
                &output.text(),
                output.encoding,
                output.bom
            )))
        );
    }

    #[test]
    fn empty_document_bom_edits_are_not_reported_as_deletions() {
        use crate::core::merge_validation::{validate, ValidationStatus};
        let cfg = strict_config();
        let mut left = TextDoc::empty(None);
        left.bom = true;
        let mut actual =
            TextView::new(vec![left, TextDoc::empty(None), TextDoc::empty(None)], &cfg);
        let plan = actual.preview_merge(&cfg).unwrap();
        assert_eq!(plan.actions.len(), 1);
        actual.auto_merge();
        let output = &actual.panes[1].doc;
        let bytes = text::encode(&output.text(), output.encoding, output.bom);
        assert_eq!(bytes, b"\xef\xbb\xbf");
        assert_eq!(
            validate(&plan, output, &bytes).status,
            ValidationStatus::Passed
        );
    }

    #[test]
    fn merge_preview_accepts_independent_text_and_format_changes_with_sync_points() {
        use crate::core::merge_validation::{validate, ValidationStatus};
        let cfg = strict_config();
        let left = TextDoc::from_text(None, "start\nLEFT\nanchor\nend\n");
        let base = TextDoc::from_text(None, "start\nbase\nanchor\nend\n");
        let mut right = base.clone();
        right.encoding = TextEncoding::Utf16Le;
        right.bom = true;
        let mut actual = TextView::new(vec![left, base, right], &cfg);
        actual.sync_points = vec![[2, 2, 2]];
        let plan = actual.preview_merge(&cfg).unwrap();
        assert!(plan
            .findings
            .iter()
            .all(|f| f.severity != crate::core::merge_validation::ValidationSeverity::Error));
        actual.auto_merge();
        let output = &actual.panes[1].doc;
        assert_eq!(output.text(), "start\nLEFT\nanchor\nend\n");
        assert_eq!(output.encoding, TextEncoding::Utf16Le);
        assert!(output.bom);
        let bytes = text::encode(&output.text(), output.encoding, output.bom);
        assert_eq!(
            validate(&plan, output, &bytes).status,
            ValidationStatus::Passed
        );
    }

    #[test]
    fn automatic_merge_keeps_real_format_conflicts_visible() {
        let cfg = strict_config();
        let left = TextDoc::from_text(None, "one\r\n");
        let base = TextDoc::from_text(None, "one\n");
        let right = TextDoc::from_text(None, "one\r");
        let mut v = TextView::new(vec![left, base, right], &cfg);
        assert_eq!(v.diff.conflicts(), 1);
        v.auto_merge();
        assert_eq!(v.panes[1].doc.eol, Eol::Lf);
        assert_eq!(v.diff.conflicts(), 1);
    }

    #[test]
    fn saving_mixed_endings_refreshes_the_comparison() {
        let dir = tempfile::tempdir().unwrap();
        let paths = [dir.path().join("a.txt"), dir.path().join("b.txt")];
        std::fs::write(&paths[0], b"ONE\r\ntwo\nthree\n").unwrap();
        std::fs::write(&paths[1], b"one\r\ntwo\nthree\n").unwrap();
        let docs = paths
            .iter()
            .map(|p| text::load_doc(p, None).unwrap())
            .collect();
        let mut v = TextView::new(docs, &strict_config());
        v.copy_block(0, 0, 1);
        assert!(v.diff.is_identical());
        v.save_pane(1).unwrap();
        assert!(!v.diff.is_identical());
        assert_eq!(std::fs::read(&paths[1]).unwrap(), b"ONE\ntwo\nthree\n");
    }

    /// Releasing recomputable caches clears layout and inline/highlight work without touching
    /// the documents, diff result, scroll or caret.
    #[test]
    fn release_recomputable_caches_keeps_edits_and_navigation() {
        let left: Vec<String> = (0..200).map(|i| format!("left {i} old")).collect();
        let right: Vec<String> = (0..200).map(|i| format!("right {i} new")).collect();
        let mut v = TextView::new(
            vec![
                TextDoc::from_text(None, &(left.join("\n") + "\n")),
                TextDoc::from_text(None, &(right.join("\n") + "\n")),
            ],
            &Config::default(),
        );
        v.ensure_layout(0, 4);
        v.ensure_inline(5);
        v.scroll = 12.0;
        v.cur_block = Some(0);
        let rows = v.diff.rows.len();
        let blocks = v.diff.blocks.len();
        assert!(!v.inline_cache.is_empty());
        assert!(v.layout.key.is_some());

        v.release_recomputable_caches();

        assert!(v.inline_cache.is_empty());
        assert!(v.layout.key.is_none());
        assert!(v.layout.lines.is_empty());
        assert!(v.unified_lines.is_none());
        assert!(v.panes.iter().all(|p| p.hl.is_none() && p.hl_dirty));
        assert_eq!(v.diff.rows.len(), rows);
        assert_eq!(v.diff.blocks.len(), blocks);
        assert_eq!(v.scroll, 12.0);
        assert_eq!(v.cur_block, Some(0));
        assert_eq!(v.panes[0].doc.lines.len(), 200);
        v.tree.cache = Some((1, String::new(), Err("cached".into())));
        v.table.keyed = Some(Box::new(Err(table_match::Problem::Failed)));
        v.release_recomputable_caches();
        assert!(v.semantic_cache.is_none());
        assert!(v.tree.cache.is_none());
        assert!(v.formatted.view.is_none());
        assert!(v.table.keyed.is_none());
        assert!(v.table.job.is_none());
        assert!(v.table.other.is_none());
        v.tree.pending_path = Some("/a/b".into());
        v.table.pending_location_row = Some(3);
        v.table.pending_location_key = Some("k".into());
        v.release_recomputable_caches();
        assert_eq!(v.tree.pending_path.as_deref(), Some("/a/b"));
        assert_eq!(v.table.pending_location_row, Some(3));
        assert_eq!(v.table.pending_location_key.as_deref(), Some("k"));
    }

    /// The inline differences kept stay within their bound however far the view goes, and a
    /// row whose differences were let go gets the same ones back.
    #[test]
    fn inline_differences_kept_are_bounded_and_come_back_the_same() {
        let n = INLINE_CACHE_ROWS * 3;
        let left: Vec<String> = (0..n).map(|i| format!("value {i} old")).collect();
        let right: Vec<String> = (0..n).map(|i| format!("value {i} new")).collect();
        let mut v = TextView::new(
            vec![
                TextDoc::from_text(None, &(left.join("\n") + "\n")),
                TextDoc::from_text(None, &(right.join("\n") + "\n")),
            ],
            &Config::default(),
        );
        v.ensure_inline(5);
        let first = v.inline_cache[&5].clone();
        assert!(!first[0].is_empty(), "row 5 has inline differences");
        // Scrolled through, a frame's worth of rows at a time.
        for r in 0..v.diff.rows.len() {
            if r % 100 == 0 {
                v.inline_frame.clear();
            }
            v.ensure_inline(r);
            assert!(v.inline_cache.len() <= INLINE_CACHE_ROWS);
        }
        assert!(!v.inline_cache.contains_key(&5), "row 5 was let go");
        v.ensure_inline(5);
        assert_eq!(v.inline_cache[&5], first);

        // A frame that draws two places far apart keeps both, even with the cache full.
        v.inline_cache.clear();
        v.inline_frame.clear();
        for r in 0..INLINE_CACHE_ROWS {
            v.ensure_inline(r);
            if r % 100 == 0 {
                v.inline_frame.clear();
            }
        }
        assert_eq!(v.inline_cache.len(), INLINE_CACHE_ROWS);
        v.inline_frame.clear();
        let shown: Vec<usize> = (100..150).collect();
        for &r in &shown {
            v.ensure_inline(r);
        }
        v.ensure_inline(n - 10);
        assert!(shown.iter().all(|r| v.inline_cache.contains_key(r)));
        assert!(v.inline_cache.contains_key(&(n - 10)));
    }

    /// A file past the highlighting budget of the options is shown plain, the status bar says
    /// once which part of the budget it is past, and a larger budget highlights it. Changing
    /// only the budget leaves highlighting that is within both alone.
    #[test]
    fn files_past_the_highlight_budget_say_so_and_a_larger_budget_highlights_them() {
        let doc = |text: String| {
            let mut d = TextDoc::from_text(None, &text);
            d.syntax = Some("rs".into());
            d
        };
        // Past 3,125 lines, but well within 1 MiB; and past 1 MiB in a few lines.
        let many: String = (0..4_000).map(|i| format!("let v{i} = {i};\n")).collect();
        let long: String = (0..1_000)
            .map(|i| format!("let v{i} = {i}; // {}\n", "padding ".repeat(140)))
            .collect();
        assert!(many.len() < 1 << 20 && long.len() > 1 << 20 && long.len() < 2 << 20);
        let settle = |v: &mut TextView, cfg: &Config| {
            let started = std::time::Instant::now();
            v.poll_highlight(cfg);
            while v
                .panes
                .iter()
                .any(|p| p.hl_rx.is_some() || p.hl_note.is_some())
            {
                assert!(started.elapsed() < std::time::Duration::from_secs(60));
                std::thread::sleep(std::time::Duration::from_millis(5));
                v.poll_highlight(cfg);
            }
        };
        let mut cfg = Config {
            highlight_limit_mb: 1,
            ..Config::default()
        };
        let mut v = TextView::new(vec![doc(many), doc(long)], &cfg);
        v.poll_highlight(&cfg);
        assert!(v.panes.iter().all(|p| p.hl_rx.is_none() && p.hl.is_none()));
        settle(&mut v, &cfg);
        let title = v.panes[0].doc.title();
        let said = format!(
            "{}  |  {}",
            trf(
                "view.syntax_over_line_budget",
                &[
                    ("file", title.clone()),
                    ("lines", "3125".into()),
                    ("mb", "1".into())
                ],
            ),
            trf(
                "view.syntax_over_budget",
                &[("file", title), ("mb", "1".into())],
            ),
        );
        assert_eq!(v.status, said);
        v.status.clear();
        v.panes[0].hl_dirty = true;
        settle(&mut v, &cfg);
        assert_eq!(v.status, "", "said once, not on every check");

        cfg.highlight_limit_mb = 2;
        v.poll_highlight(&cfg);
        assert!(
            v.panes.iter().all(|p| p.hl_rx.is_some()),
            "highlighting started"
        );
        settle(&mut v, &cfg);
        assert!(v.panes.iter().all(|p| p.hl.is_some()));

        cfg.highlight_limit_mb = 3;
        v.poll_highlight(&cfg);
        assert!(
            v.panes.iter().all(|p| p.hl_rx.is_none() && p.hl.is_some()),
            "highlighting within both budgets is kept"
        );
        cfg.highlight_limit_mb = 1;
        settle(&mut v, &cfg);
        assert!(v.panes.iter().all(|p| p.hl.is_none()));
        assert_eq!(v.status, said, "said again once within the budget before");
    }

    /// The memory the benchmarks report is counted for each kind, and an edit shows up as
    /// undo history.
    #[test]
    fn memory_is_counted_by_kind() {
        let docs = ["one\ntwo\nthree\n", "one\n2\nthree\n"]
            .map(|t| TextDoc::from_text(None, t))
            .to_vec();
        let mut v = TextView::new(docs, &Config::default());
        let held = |v: &TextView, kind: &str| {
            v.memory_use()
                .into_iter()
                .find(|(k, _)| *k == kind)
                .unwrap()
                .1
        };
        assert!(held(&v, "lines") >= 6 * std::mem::size_of::<String>());
        assert!(held(&v, "rows") > 0 && held(&v, "edit marks") > 0);
        assert_eq!(held(&v, "undo"), 0);
        v.copy_block(0, 0, 1);
        assert!(held(&v, "undo") > 0, "{:?}", v.memory_use());
    }

    #[test]
    fn rediff_and_eol_changes_use_document_formats() {
        let cfg = Config {
            diff: DiffOptions {
                ignore_eol: false,
                ignore_codepage: false,
                ..Default::default()
            },
            ..Default::default()
        };
        let a = TextDoc::from_text(None, "one\r\n");
        let b = TextDoc::from_text(None, "one\n");
        let mut v = TextView::new(vec![a, b], &cfg);
        assert!(!v.diff.is_identical());
        v.copy_block(0, 0, 1);
        assert!(v.diff.is_identical());
        v.undo();
        assert!(!v.diff.is_identical());
        v.set_eol(1, Eol::CrLf);
        assert!(v.diff.is_identical());
        v.undo();
        assert!(!v.diff.is_identical());
        let a = TextDoc::from_text(None, "one\n");
        let b = TextDoc::from_text(None, "one");
        let mut v = TextView::new(vec![a, b], &cfg);
        v.copy_block(0, 0, 1);
        assert!(v.diff.is_identical());
        assert!(v.panes[1].doc.final_newline);
        v.undo();
        assert!(!v.panes[1].doc.final_newline);
    }

    #[test]
    fn finds_words_and_patterns_and_replaces_them() {
        let re = find_regex("foo", false, false, false).unwrap();
        assert!(re.is_match("a FOO b"));
        let re = find_regex("foo", true, true, false).unwrap();
        assert!(!re.is_match("a FOO b") && !re.is_match("food") && re.is_match("a foo."));
        let re = find_regex("a.c", true, false, false).unwrap();
        assert!(re.is_match("xa.cx") && !re.is_match("abc"));
        assert!(find_regex("(", true, false, true).is_err());

        let mut lines = vec!["x = 1; y = 2".to_string(), "none".into(), "z = 3".into()];
        let re = find_regex(r"(\w) = (\d)", true, false, true).unwrap();
        assert_eq!(replace_all(&mut lines, &re, "$2 = $1", true), 3);
        assert_eq!(lines, ["1 = x; 2 = y", "none", "3 = z"]);
        let re = find_regex("none", true, false, false).unwrap();
        assert_eq!(replace_all(&mut lines, &re, "$1", false), 1);
        assert_eq!(lines[1], "$1");

        // A pattern that matches nothing everywhere replaces only the text it matches, as
        // the find shows only those; one that matches nothing in one place replaces there.
        let mut lines = vec!["abxxc".to_string(), "none".into()];
        let re = find_regex("x*", true, false, true).unwrap();
        assert_eq!(replace_all(&mut lines, &re, "Y", true), 1);
        assert_eq!(lines, ["abYc", "none"]);
        let re = find_regex("^", true, false, true).unwrap();
        assert_eq!(replace_all(&mut lines, &re, "> ", true), 2);
        assert_eq!(lines, ["> abYc", "> none"]);
    }
    use std::time::Duration;

    fn touch(path: &std::path::Path, text: &str, age: u64) {
        std::fs::write(path, text).unwrap();
        let t = SystemTime::now() - Duration::from_secs(age);
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }

    #[test]
    fn wraps_after_spaces_and_counts_wide_chars_twice() {
        assert_eq!(wrap_starts("hello world foo", 4, 8), [0, 6, 12]);
        assert_eq!(wrap_starts("abcdefghij", 4, 4), [0, 4, 8]);
        assert_eq!(wrap_starts("漢字漢字漢", 4, 4), [0, 4, 8]);
        assert_eq!(wrap_starts("", 4, 8), [0]);
    }

    fn two_way(a: &str, b: &str) -> TextView {
        let docs = vec![TextDoc::from_text(None, a), TextDoc::from_text(None, b)];
        TextView::new(docs, &Config::default())
    }

    #[test]
    fn changed_lines_carry_a_sign_that_says_what_changed_without_color() {
        let v = two_way("a\nb\nc\nold\n", "a\nB\nc\n");
        let sign = |v: &TextView, p: usize, line: usize| {
            let r = (0..v.diff.rows.len())
                .find(|&r| v.diff.rows[r].line(p) == Some(line))
                .unwrap();
            v.row_sign(r, p)
        };
        assert_eq!(sign(&v, 0, 0), None, "unchanged");
        assert_eq!(sign(&v, 0, 1), Some("~"));
        assert_eq!(sign(&v, 1, 1), Some("~"));
        assert_eq!(sign(&v, 0, 3), Some("−"), "only on the left");
        let v = two_way("a\n", "a\nnew\n");
        assert_eq!(sign(&v, 1, 1), Some("+"), "only on the right");
        let three = |a: &str, base: &str, b: &str| {
            let docs = [a, base, b].map(|t| TextDoc::from_text(None, t)).to_vec();
            TextView::new(docs, &Config::default())
        };
        let v = three("a\nL\nc\n", "a\nb\nc\n", "a\nR\nc\n");
        assert_eq!(sign(&v, 0, 1), Some("!"), "in conflict");
        assert_eq!(sign(&v, 2, 1), Some("!"));
        let v = three("a\nc\n", "a\nc\n", "a\nnew\nc\n");
        assert_eq!(
            sign(&v, 2, 1),
            Some("~"),
            "one side of three: a change from the base"
        );
    }

    fn lines(v: &TextView, p: usize) -> Vec<&str> {
        v.panes[p].doc.lines.iter().map(String::as_str).collect()
    }

    /// The highlights kept from frame to frame follow the line, the find and the text
    /// pointed out as they change.
    #[test]
    fn kept_highlights_follow_the_line_the_find_and_the_same_text() {
        let mut v = two_way("ab ab\n", "ab\n");
        let word = |t: &str| SameText {
            text: t.into(),
            whole_word: true,
        };
        let at = |v: &mut TextView| {
            v.matcher();
            let line = v.panes[0].doc.lines[0].clone();
            v.highlights(0, 0, &line, Some(&word("ab")))
        };
        assert_eq!(at(&mut v), (vec![], vec![0..2, 3..5]));
        v.find.open = true;
        v.find.query = "b".into();
        assert_eq!(at(&mut v), (vec![1..2, 4..5], vec![0..2, 3..5]));
        v.find.query = "a".into();
        assert_eq!(at(&mut v), (vec![0..1, 3..4], vec![0..2, 3..5]));
        v.panes[0].doc.lines[0] = "xab".into();
        let (hits, same) = at(&mut v);
        assert_eq!(
            (hits.len(), hits.first(), same.len()),
            (1, Some(&(1..2)), 0)
        );
        let line = v.panes[0].doc.lines[0].clone();
        let same = v.highlights(0, 0, &line, Some(&word("xab"))).1;
        assert_eq!((same.len(), same.first()), (1, Some(&(0..3))));
        assert!(v.highlights(0, 0, &line, None).1.is_empty());
        v.find.open = false;
        assert!(v.highlights(0, 0, &line, None).0.is_empty());

        // On a line too long to draw whole, a match over the cut is cut there, and one past
        // it is left out.
        let long = format!("{}word {}word", "x".repeat(7998), "y".repeat(100));
        v.panes[0].doc.lines[0] = long.clone();
        v.find.open = true;
        v.find.query = "word".into();
        v.matcher();
        let drawn = clip_line(&long).len();
        let hits = v.highlights(0, 0, &long, None).0;
        assert_eq!((hits.len(), hits.first()), (1, Some(&(7998..drawn))));

        // `$` matches where the whole line ends, and a change past the cut is seen.
        v.find.query = "a+$".into();
        v.find.regex = true;
        v.matcher();
        let long = format!("{}b", "a".repeat(20_000));
        assert!(v.highlights(0, 0, &long, None).0.is_empty());
        let long = "a".repeat(20_001);
        let drawn = clip_line(&long).len();
        assert_eq!(v.highlights(0, 0, &long, None).0, vec![0..drawn]);
    }

    #[test]
    fn the_inline_view_lists_removed_lines_before_added_ones_and_folds_the_rest() {
        let same: String = (1..=20).map(|i| format!("same {i}\n")).collect();
        let mut v = two_way(
            &format!("a\nold 1\nold 2\n{same}z\n"),
            &format!("a\nnew\n{same}z\n"),
        );
        let text = |v: &TextView| -> Vec<String> {
            v.build_unified()
                .iter()
                .map(|l| match *l {
                    ULine::Line { row, pane, change } => {
                        let line = v.diff.rows[row].line(pane).unwrap();
                        let sign = match (change, pane) {
                            (false, _) => " ",
                            (true, 0) => "-",
                            _ => "+",
                        };
                        format!("{sign}{}", v.panes[pane].doc.lines[line])
                    }
                    ULine::Fold(lo, hi) => format!("~{}", hi - lo),
                })
                .collect()
        };
        let all = text(&v);
        assert_eq!(all[..5], [" a", "-old 1", "-old 2", "+new", " same 1"]);
        assert_eq!(all.len(), 1 + 3 + 20 + 1);

        v.set_collapse(true);
        let folded = text(&v);
        let fold = folded.iter().position(|l| l.starts_with('~')).unwrap();
        assert_eq!(folded[fold - 1], " same 3");
        assert_eq!(folded[fold..], ["~18"]);

        // Going to a line folded away unfolds it.
        v.unified = true;
        v.goto_line(15);
        let (ctx, cfg, colors) = (
            egui::Context::default(),
            Config::default(),
            theme::colors(false),
        );
        for _ in 0..2 {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| v.unified_ui(ui, &cfg, &colors));
            })
            .textures_delta
            .clear();
        }
        assert!(text(&v).contains(&" same 13".to_string()));
    }

    #[test]
    fn switching_to_the_side_by_side_view_shows_the_cursor() {
        let left: String = (1..=200).map(|i| format!("l{i}\n")).collect();
        let mut v = two_way(&left, &left.replace("l150\n", "changed\n"));
        v.unified = true;
        let (ctx, cfg, colors) = (
            egui::Context::default(),
            Config::default(),
            theme::colors(false),
        );
        crate::ui::fonts::setup(&ctx, "en");
        let frame = |v: &mut TextView| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 400.0))),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| v.ui(ui, &cfg, &colors));
            })
            .textures_delta
            .clear();
        };
        // The inline view takes the scroll to the first difference.
        for _ in 0..3 {
            frame(&mut v);
        }
        assert_eq!((v.cursor_row, v.scroll_to), (Some(149), None));
        v.unified = false;
        for _ in 0..3 {
            frame(&mut v);
        }
        assert!(v.scroll > 0.0);
    }

    #[test]
    fn the_inline_cursor_moves_on_from_an_added_line() {
        let left: String = (1..=60).map(|i| format!("l{i}\n")).collect();
        let right = left.replace("l30\n", "l30\nadded\n");
        let mut v = two_way(&left, &right);
        v.unified = true;
        // The first difference is on the right only, while the left side is active.
        assert_eq!((v.cursor_row, v.active_pane), (Some(30), 0));
        let (ctx, cfg, colors) = (
            egui::Context::default(),
            Config::default(),
            theme::colors(false),
        );
        let frame = |v: &mut TextView, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| v.unified_ui(ui, &cfg, &colors));
            });
            out.textures_delta.clear();
            out
        };
        frame(&mut v, vec![]);
        let copied = frame(&mut v, vec![egui::Event::Copy])
            .platform_output
            .commands;
        assert!(copied.contains(&egui::OutputCommand::CopyText("added".into())));
        let down = egui::Event::Key {
            key: Key::ArrowDown,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        frame(&mut v, vec![down]);
        assert_eq!(v.cursor_row, Some(31));
    }

    #[test]
    fn sync_points_align_picked_lines_and_follow_edits() {
        let mut v = two_way("intro\nkeep\nend\n", "head\nmore\nintro\nkeep\nend\n");
        // Pick "head" on the right and "intro" on the left: they share a row.
        v.set_sync_point_at(v.diff.row_of_line(1, 0), 1);
        assert!(
            v.has_sync_points() && v.sync_points.is_empty(),
            "one side picked"
        );
        assert!(!v.status.is_empty());
        v.set_sync_point_at(v.diff.row_of_line(0, 0), 0);
        assert_eq!(v.sync_points, [[0, 0, 0]]);
        let row = v.diff.row_of_line(0, 0);
        assert_eq!(v.diff.rows[row].lines()[..2], [Some(0), Some(0)]);
        // An edit above the point on the left moves it along with its line.
        v.push_undo();
        v.panes[0].doc.lines.insert(0, "zero".into());
        v.mark_changed(&[0]);
        assert_eq!(lines(&v, 0)[1], "intro");
        assert_eq!(v.sync_points, [[1, 0, 0]]);
        // Undo and redo move it back and forth with its line.
        v.undo();
        assert_eq!(v.sync_points, [[0, 0, 0]], "undo");
        v.redo();
        assert_eq!(v.sync_points, [[1, 0, 0]], "redo");
        // Picking a picked line again cancels the pick.
        v.set_sync_point_at(v.diff.row_of_line(0, 3), 0);
        assert!(v.has_sync_points() && v.sync_pending[0] == Some(3));
        v.set_sync_point_at(v.diff.row_of_line(0, 3), 0);
        assert_eq!(v.sync_pending[0], None);
        assert_eq!(v.sync_points, [[1, 0, 0]]);
        // Picking a line of a point again removes the point.
        v.set_sync_point_at(v.diff.row_of_line(1, 0), 1);
        assert!(v.sync_points.is_empty() && !v.has_sync_points());
        // Points that would cross an earlier one are not kept.
        v.set_sync_point_at(v.diff.row_of_line(0, 3), 0);
        v.set_sync_point_at(v.diff.row_of_line(1, 1), 1);
        v.set_sync_point_at(v.diff.row_of_line(0, 1), 0);
        v.set_sync_point_at(v.diff.row_of_line(1, 3), 1);
        assert_eq!(v.sync_points, [[3, 1, 0]], "the first point is kept");
        // Editing a point's line keeps the point; deleting it drops it until undone.
        v.push_undo();
        v.panes[0].doc.lines[3] = "end!".into();
        v.mark_changed(&[0]);
        assert_eq!(v.sync_points, [[3, 1, 0]], "edited");
        v.delete_line(v.diff.row_of_line(0, 3), 0);
        assert!(v.sync_points.is_empty(), "deleted");
        v.undo();
        assert_eq!(v.sync_points, [[3, 1, 0]], "undo brings it back");
        v.redo();
        assert!(v.sync_points.is_empty(), "redo drops it again");
        v.clear_sync_points();
        assert!(!v.has_sync_points());
    }

    #[test]
    fn takes_both_sides_pastes_and_keeps_bookmarks_on_their_lines() {
        let docs = ["a\nL\nz\n", "a\nb\nz\n", "a\nR\nz\n"]
            .iter()
            .map(|t| TextDoc::from_text(None, t))
            .collect();
        let mut v = TextView::new(docs, &Config::default());
        assert!(v.can_take_both());
        v.take_both(true);
        assert_eq!(lines(&v, 1), ["a", "L", "R", "z"]);
        v.undo();
        v.take_both(false);
        assert_eq!(lines(&v, 1), ["a", "R", "L", "z"]);

        let mut empty = TextDoc::empty(None);
        empty.lines.push(String::new());
        let mut v = TextView::new(vec![empty.clone(), empty], &Config::default());
        v.active_pane = 1;
        v.paste("x\ny\n");
        assert_eq!(lines(&v, 1), ["x", "y"]);
        assert!(v.panes[1].doc.final_newline && v.panes[1].doc.modified);
        v.cursor_row = Some(v.diff.row_of_line(1, 0));
        v.paste("between");
        assert_eq!(lines(&v, 1), ["x", "between", "y"]);

        let mut v = two_way("one\ntwo\nthree\n", "one\ntwo\nthree\n");
        v.active_pane = 0;
        v.cursor_row = Some(2);
        v.toggle_bookmark();
        v.cursor_row = Some(0);
        v.paste("zero");
        assert_eq!(v.bookmarks[0].keys().copied().collect::<Vec<_>>(), [3]);
        v.cursor_row = Some(0);
        v.goto_bookmark(true);
        assert_eq!(v.cursor_row, Some(v.diff.row_of_line(0, 3)));
        v.undo();
        assert_eq!(v.bookmarks[0].keys().copied().collect::<Vec<_>>(), [2]);
        v.toggle_bookmark_at(v.diff.row_of_line(0, 2), 0);
        assert!(!v.has_bookmarks());
    }

    #[test]
    fn keeps_bookmark_comments_and_marks_edited_lines() {
        let mut v = two_way("one\ntwo\nthree\n", "one\nTWO\nthree\n");
        v.active_pane = 0;
        v.edit_note_at(2, 0);
        let (p, l, ..) = v.note_edit.take().unwrap();
        v.bookmarks[p].insert(l, "check this".into());
        v.edit_note_at(2, 0);
        v.cursor_row = Some(0);
        v.paste("zero");
        assert_eq!(v.note_edit.take().map(|n| n.1), Some(3));
        assert_eq!(
            v.bookmarks[0].get(&3).map(String::as_str),
            Some("check this")
        );
        assert_eq!(v.panes[0].edited, HashSet::from([1]));
        assert_eq!(v.row_note(v.diff.row_of_line(0, 3)), Some("check this"));

        let mut d = two_way("a\nb\nc\nd\n", "a\nb\nc\nd\n");
        d.bookmarks[0].insert(1, String::new());
        d.bookmarks[0].insert(2, "keep me".into());
        d.bookmarks[1].insert(1, "first".into());
        d.bookmarks[1].insert(2, "second".into());
        for p in 0..2 {
            let before = d.panes[p].doc.lines.clone();
            d.panes[p].doc.lines.remove(1);
            d.remap_bookmarks(p, &before);
        }
        assert_eq!(d.bookmarks[0].get(&1).map(String::as_str), Some("keep me"));
        assert_eq!(
            d.bookmarks[1].get(&1).map(String::as_str),
            Some("second\nfirst")
        );

        let saved = v.saved_compare();
        assert_eq!(
            saved.panes[0].bookmarks.get(&4).map(String::as_str),
            Some("check this")
        );
        let r = TextView::from_saved(&saved, &Config::default());
        assert_eq!(r.bookmarks[0], v.bookmarks[0]);
        assert_eq!(lines(&r, 0), lines(&v, 0));
        assert!(r.panes.iter().all(|p| p.doc.read_only));
        assert!(saved.sync_points.is_empty());
    }

    #[test]
    fn saved_comparisons_keep_their_sync_points() {
        let mut v = two_way("a\nb\nc\nd\n", "x\na\nc\nd\n");
        v.sync_points = vec![[1, 0, 0], [3, 3, 0]];
        v.rediff();
        let saved = v.saved_compare();
        assert_eq!(
            saved.sync_points,
            [vec![2, 1], vec![4, 4]],
            "1-based, one per side"
        );
        let r = TextView::from_saved(&saved, &Config::default());
        assert_eq!(r.sync_points, v.sync_points);
        assert_eq!(
            r.diff.rows.len(),
            v.diff.rows.len(),
            "compared the same way"
        );
        // Points that don't fit the texts are left out, not an error.
        let mut odd = saved.clone();
        odd.sync_points = vec![vec![9, 9], vec![1], vec![0, 1]];
        assert!(TextView::from_saved(&odd, &Config::default())
            .sync_points
            .is_empty());
        // Files saved before sync points were kept still open.
        let json = serde_json::to_string(&saved.panes).unwrap();
        let old: crate::core::saved::SavedCompare = serde_json::from_str(&format!(
            "{{\"version\":1,\"saved\":\"x\",\"panes\":{json}}}"
        ))
        .unwrap();
        assert!(old.sync_points.is_empty());
    }

    #[test]
    fn indents_selected_lines_and_counts_statistics() {
        let mut v = two_way("a\n\tb\nc\n", "a\nx\nc\nd\n");
        v.active_pane = 1;
        v.tab_size = 4;
        v.sel_anchor = Some(0);
        v.cursor_row = Some(1);
        v.indent(false);
        assert_eq!(lines(&v, 1), ["    a", "    x", "c", "d"]);
        v.indent(true);
        assert_eq!(lines(&v, 1), ["a", "x", "c", "d"]);
        v.active_pane = 0;
        v.sel_anchor = None;
        v.cursor_row = Some(v.diff.row_of_line(0, 1));
        v.indent(true);
        assert_eq!(lines(&v, 0), ["a", "b", "c"]);

        let stats = v.statistics();
        assert_eq!(stats.len(), 1);
        assert_eq!(
            stats[0].1,
            diff::Stats {
                identical: 2,
                changed: 1,
                added: 1,
                differences: 2,
                ..Default::default()
            }
        );
    }

    #[test]
    fn shows_json_reformatted_while_the_option_is_on() {
        let dir = std::env::temp_dir().join(format!("om_pretty_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.json"), dir.join("b.json"));
        std::fs::write(&a, r#"{"b":1,"a":[1,2]}"#).unwrap();
        std::fs::write(&b, "{\n  \"a\": [1, 2],\n  \"b\": 1\n}\n").unwrap();
        let docs = vec![
            text::load_doc(&a, None).unwrap(),
            text::load_doc(&b, None).unwrap(),
        ];
        let mut v = TextView::new(docs, &Config::default());
        assert!(!v.diff.is_identical());
        let mut opts = DiffOptions {
            prettify: true,
            ..Default::default()
        };
        v.set_options(&opts);
        assert!(v.panes[0].original.is_some() && v.diff.is_identical());
        assert!(v.panes[0].doc.read_only);
        opts.prettify = false;
        v.set_options(&opts);
        assert!(v.panes[0].original.is_none() && lines(&v, 0) == [r#"{"b":1,"a":[1,2]}"#]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_caret_types_splits_and_pastes_lines_like_an_editor() {
        let ctx = egui::Context::default();
        let mut v = two_way("a\nb\nc\n", "a\nb\nc\n");
        frame(&mut v, &ctx, vec![]);
        v.place_caret(1, (1, 1), false);
        assert!(v.takes_text());
        let text = |t: &str| egui::Event::Text(t.into());
        frame(&mut v, &ctx, vec![text("X"), text("Y")]);
        assert_eq!(lines(&v, 1), ["a", "bXY", "c"]);
        // Enter splits the line; the caret goes to the new one.
        frame(
            &mut v,
            &ctx,
            vec![key(Key::Enter, Modifiers::NONE), text("Z")],
        );
        assert_eq!(lines(&v, 1), ["a", "bXY", "Z", "c"]);
        assert_eq!(v.caret().map(|c| c.pos), Some((2, 1)));
        // Several lines paste at the caret at once.
        frame(&mut v, &ctx, vec![egui::Event::Paste("1\n2\n3".into())]);
        assert_eq!(lines(&v, 1), ["a", "bXY", "Z1", "2", "3", "c"]);
        assert_eq!(v.caret().map(|c| c.pos), Some((4, 1)));
        // Backspace at a line start joins it to the line above.
        frame(&mut v, &ctx, vec![key(Key::Home, Modifiers::NONE)]);
        frame(&mut v, &ctx, vec![key(Key::Backspace, Modifiers::NONE)]);
        assert_eq!(lines(&v, 1), ["a", "bXY", "Z1", "23", "c"]);
        // Shift+arrows select across lines; copying gives the text, typing replaces it.
        v.place_caret(1, (1, 1), false);
        frame(&mut v, &ctx, vec![key(Key::ArrowDown, Modifiers::SHIFT)]);
        let out = frame(&mut v, &ctx, vec![egui::Event::Copy]);
        assert!(out
            .platform_output
            .commands
            .contains(&egui::OutputCommand::CopyText("XY\nZ".into())));
        assert_eq!(
            v.selection(),
            Some((1, 2)),
            "the rows follow, for copying across"
        );
        frame(&mut v, &ctx, vec![text("-")]);
        assert_eq!(lines(&v, 1), ["a", "b-1", "23", "c"]);
        assert_eq!(lines(&v, 0), ["a", "b", "c"], "only the caret's pane");
        // Cut without a selection takes the whole line.
        let out = frame(&mut v, &ctx, vec![egui::Event::Cut]);
        assert!(out
            .platform_output
            .commands
            .contains(&egui::OutputCommand::CopyText("b-1\n".into())));
        assert_eq!(lines(&v, 1), ["a", "23", "c"]);
        // Each action is one undo step; typing in a line is one step until the caret moves.
        v.undo();
        assert_eq!(lines(&v, 1), ["a", "b-1", "23", "c"]);
        v.undo();
        assert_eq!(lines(&v, 1), ["a", "bXY", "Z1", "23", "c"]);
        for _ in 0..4 {
            v.undo();
        }
        assert_eq!(lines(&v, 1), ["a", "bXY", "c"]);
        v.undo();
        assert_eq!(lines(&v, 1), ["a", "b", "c"], "XY typed as one step");
        // Select all, then Escape ends the selection and a second Escape the caret.
        v.place_caret(1, (0, 0), false);
        frame(&mut v, &ctx, vec![key(Key::A, Modifiers::COMMAND)]);
        assert_eq!(v.caret_text().as_deref(), Some("a\nb\nc"));
        frame(&mut v, &ctx, vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(v.caret().is_some() && v.caret_text().is_none());
        frame(&mut v, &ctx, vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(v.caret().is_none());
    }

    #[test]
    fn clicks_place_the_caret_and_drags_select_text() {
        let ctx = egui::Context::default();
        crate::ui::fonts::setup(&ctx, "en");
        let text = "alpha beta\ngamma\ndelta\n";
        let mut v = two_way(text, text);
        frame(&mut v, &ctx, vec![]);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let click = |v: &mut TextView, p: egui::Pos2| {
            frame(v, &ctx, vec![egui::Event::PointerMoved(p), button(p, true)]);
            frame(v, &ctx, vec![button(p, false)]);
            // A probe can hit the Compare options chip and open its menu over the text.
            egui::Popup::close_all(&ctx);
            frame(v, &ctx, vec![]);
            frame(v, &ctx, vec![]);
        };
        // Find a point in the first and third lines of the left pane.
        let mut at = [None; 3];
        for y in (0..500).step_by(3) {
            let p = pos2(400.0, y as f32);
            click(&mut v, p);
            if let Some(c) = v.caret().filter(|c| c.pane == 0 && c.pos.0 < 3) {
                at[c.pos.0].get_or_insert(p.y);
            }
        }
        let (Some(y0), Some(y2)) = (at[0], at[2]) else {
            panic!("lines not found: {at:?}");
        };
        // Find the x of each column by clicking along the line.
        let mut x_of = std::collections::HashMap::new();
        for x in (0..400).step_by(2) {
            click(&mut v, pos2(x as f32, y0 + 2.0));
            if let Some(c) = v.caret().filter(|c| c.pane == 0 && c.pos.0 == 0) {
                x_of.entry(c.pos.1).or_insert(x as f32);
            }
        }
        assert!((0..=10).all(|c| x_of.contains_key(&c)), "{x_of:?}");
        // A double-click selects the word.
        let p = pos2(x_of[&7] + 1.0, y0 + 2.0);
        frame(
            &mut v,
            &ctx,
            vec![egui::Event::PointerMoved(p), button(p, true)],
        );
        frame(&mut v, &ctx, vec![button(p, false)]);
        frame(&mut v, &ctx, vec![button(p, true), button(p, false)]);
        assert_eq!(v.caret_text().as_deref(), Some("beta"));
        // A drag selects from the press to the pointer, across lines.
        let (from, to) = (
            pos2(x_of[&2] + 1.0, y0 + 2.0),
            pos2(x_of[&3] + 1.0, y2 + 2.0),
        );
        frame(
            &mut v,
            &ctx,
            vec![egui::Event::PointerMoved(from), button(from, true)],
        );
        for k in 1..=4 {
            let p = from + (to - from) * (k as f32 / 4.0);
            frame(&mut v, &ctx, vec![egui::Event::PointerMoved(p)]);
        }
        frame(&mut v, &ctx, vec![button(to, false)]);
        assert_eq!(v.caret_text().as_deref(), Some("pha beta\ngamma\ndel"));
        // Clicking right of the text puts the caret at the line end, where typing goes.
        frame(&mut v, &ctx, vec![]);
        frame(&mut v, &ctx, vec![]);
        click(&mut v, pos2(400.0, y0 + 2.0));
        assert_eq!(v.caret().map(|c| (c.pane, c.pos)), Some((0, (0, 10))));
        frame(&mut v, &ctx, vec![egui::Event::Text("!".into())]);
        assert_eq!(lines(&v, 0)[0], "alpha beta!");
    }

    /// The modifiers egui reports for a key on macOS (`mac`) or on Windows and Linux.
    fn mods(mac: bool, names: &str) -> Modifiers {
        let mut m = Modifiers::NONE;
        for n in names.split('+').filter(|n| !n.is_empty()) {
            match n {
                "shift" => m.shift = true,
                "alt" => m.alt = true,
                "ctrl" if mac => m.ctrl = true,
                "ctrl" => (m.ctrl, m.command) = (true, true),
                "cmd" => (m.mac_cmd, m.command) = (true, true),
                _ => panic!("{n}"),
            }
        }
        m
    }

    #[test]
    fn the_caret_keys_follow_each_platform_and_leave_the_difference_commands_alone() {
        use Key::*;
        // (platform, modifiers, key, whether the caret takes it)
        let both = [
            ("", ArrowLeft, true),
            ("shift", ArrowDown, true),
            ("", Home, true),
            ("shift", End, true),
            ("", PageUp, true),
            ("shift", PageDown, true),
            ("", Enter, true),
            ("", Tab, true),
            ("shift", Tab, true),
            ("", Escape, true),
            ("", Backspace, true),
            ("shift", Delete, true),
            // the difference commands
            ("alt", ArrowUp, false),
            ("alt", ArrowDown, false),
            ("alt", Home, false),
            ("alt", End, false),
            ("ctrl+alt", ArrowLeft, false),
            ("ctrl+alt", ArrowRight, false),
        ];
        let mac = [
            ("alt", ArrowLeft, true),
            ("alt+shift", ArrowRight, true),
            ("alt", Backspace, true),
            ("alt", Delete, true),
            ("cmd", ArrowLeft, true),
            ("cmd+shift", ArrowDown, true),
            ("cmd", A, true),
            ("cmd+shift", A, false),
            ("cmd", Backspace, false),
            ("cmd", Enter, false),
            ("cmd", Escape, false),
            ("cmd+alt", ArrowLeft, false),
            ("ctrl", A, false),
        ];
        let other = [
            ("ctrl", ArrowLeft, true),
            ("ctrl+shift", ArrowRight, true),
            ("ctrl", Backspace, true),
            ("ctrl", Delete, true),
            ("ctrl", Home, true),
            ("ctrl", A, true),
            ("ctrl+shift", A, false),
            ("ctrl", Enter, false),
            ("alt", ArrowLeft, false),
            ("alt", ArrowRight, false),
            ("alt", Backspace, false),
        ];
        for (is_mac, extra) in [(true, &mac[..]), (false, &other[..])] {
            for &(names, k, takes) in both.iter().chain(extra) {
                let m = mods(is_mac, names);
                assert_eq!(
                    TextView::caret_key_on(is_mac, k, m),
                    takes,
                    "{} {names}+{k:?}",
                    if is_mac { "macOS" } else { "Windows/Linux" }
                );
            }
        }
        // A shortcut binding sets `command` only, without `mac_cmd`: ⌘⌥→ stays Copy All.
        let binding = Modifiers::COMMAND | Modifiers::ALT;
        assert!(!TextView::caret_key_on(true, ArrowRight, binding));
        assert!(!TextView::caret_key_on(true, ArrowLeft, binding));
        // Only Option (macOS) or Ctrl (elsewhere) is the word key.
        assert!(word_key_on(true, mods(true, "alt+shift")));
        assert!(!word_key_on(true, mods(true, "ctrl")));
        assert!(!word_key_on(true, mods(true, "cmd+alt")));
        assert!(word_key_on(false, mods(false, "ctrl+shift")));
        assert!(!word_key_on(false, mods(false, "alt")));
        assert!(!word_key_on(false, mods(false, "ctrl+alt")));
    }

    #[test]
    fn the_caret_moves_and_deletes_by_each_platforms_keys() {
        use Key::*;
        let text = "  let foo_bar = x;\nnext\n";
        for is_mac in [true, false] {
            let mut v = two_way("x\n", text);
            let at = |v: &mut TextView, pos, names: &str, k: Key| {
                v.place_caret(1, pos, false);
                v.caret_key_pressed_on(is_mac, k, mods(is_mac, names));
                let c = v.caret().unwrap();
                (c.pos, v.caret_text())
            };
            let (word, line, doc) = if is_mac {
                ("alt", "cmd", "cmd")
            } else {
                ("ctrl", "", "ctrl")
            };
            let p = |l, b| ((l, b), None);
            let name = if is_mac { "macOS" } else { "Windows/Linux" };
            assert_eq!(at(&mut v, (0, 6), word, ArrowRight), p(0, 13), "{name}");
            assert_eq!(at(&mut v, (0, 13), word, ArrowLeft), p(0, 6), "{name}");
            assert_eq!(
                at(&mut v, (0, 6), &format!("{word}+shift"), ArrowRight)
                    .1
                    .as_deref(),
                Some("foo_bar"),
                "{name}"
            );
            // to the line's first character, then its start, and to its end
            let (start, end) = if is_mac {
                (ArrowLeft, ArrowRight)
            } else {
                (Home, End)
            };
            // (⌘← on macOS goes straight to the line start)
            let first = if is_mac { 0 } else { 2 };
            assert_eq!(at(&mut v, (0, 9), line, start), p(0, first), "{name}");
            assert_eq!(at(&mut v, (0, 2), line, start), p(0, 0), "{name}");
            assert_eq!(at(&mut v, (0, 9), line, end), p(0, 18), "{name}");
            // to the document's start and end
            let (top, bottom) = if is_mac {
                (ArrowUp, ArrowDown)
            } else {
                (Home, End)
            };
            assert_eq!(at(&mut v, (1, 2), doc, top), p(0, 0), "{name}");
            assert_eq!(at(&mut v, (0, 2), doc, bottom), p(1, 4), "{name}");
            // word deletes, each one undo step
            v.place_caret(1, (0, 13), false);
            v.caret_key_pressed_on(is_mac, Backspace, mods(is_mac, word));
            v.caret_key_pressed_on(is_mac, Delete, mods(is_mac, word));
            assert_eq!(lines(&v, 1)[0], "  let  x;", "{name}");
            v.undo();
            assert_eq!(lines(&v, 1)[0], "  let  = x;", "{name}");
            v.undo();
            assert_eq!(lines(&v, 1)[0], "  let foo_bar = x;", "{name}");
            // the other platform's word key is not one here
            let other = if is_mac { "ctrl" } else { "alt" };
            assert_eq!(at(&mut v, (0, 6), other, ArrowRight), p(0, 7), "{name}");
            assert_eq!(lines(&v, 0), ["x"], "{name}: the other pane is untouched");
        }
    }

    #[test]
    fn arrows_and_deletes_keep_accents_emoji_and_wide_characters_whole() {
        let ctx = egui::Context::default();
        let line = "e\u{301}🇹🇼👩\u{200d}💻中\tz";
        let mut v = two_way("x\n", &format!("{line}\n"));
        frame(&mut v, &ctx, vec![]);
        v.place_caret(1, (0, 0), false);
        let mut stops = vec![0];
        for _ in 0..7 {
            frame(&mut v, &ctx, vec![key(Key::ArrowRight, Modifiers::NONE)]);
            stops.push(v.caret().unwrap().pos.1);
        }
        assert_eq!(stops, [0, 3, 11, 22, 25, 26, 27, 27]);
        stops.dedup();
        for &b in stops.iter().rev().skip(1) {
            frame(&mut v, &ctx, vec![key(Key::ArrowLeft, Modifiers::NONE)]);
            assert_eq!(v.caret().unwrap().pos.1, b);
        }
        // Up and Down, and a click, never land inside a character.
        v.place_caret(1, (0, 5), false);
        assert_eq!(v.caret().unwrap().pos, (0, 3));
        // Backspace and Delete take whole characters.
        v.place_caret(1, (0, 22), false);
        frame(&mut v, &ctx, vec![key(Key::Backspace, Modifiers::NONE)]);
        assert_eq!(lines(&v, 1)[0], "e\u{301}🇹🇼中\tz");
        v.place_caret(1, (0, 0), false);
        frame(&mut v, &ctx, vec![key(Key::Delete, Modifiers::NONE)]);
        assert_eq!(lines(&v, 1)[0], "🇹🇼中\tz");
        // Typed and pasted text of any script goes in whole.
        frame(
            &mut v,
            &ctx,
            vec![
                egui::Event::Text("é".into()),
                egui::Event::Paste("한글\u{1f469}\u{200d}\u{1f52c}".into()),
            ],
        );
        assert_eq!(lines(&v, 1)[0], "é한글👩\u{200d}🔬🇹🇼中\tz");
        assert_eq!(v.caret().unwrap().pos, (0, 2 + 6 + 11));
        v.undo();
        v.undo();
        v.undo();
        v.undo();
        assert_eq!(lines(&v, 1)[0], line);
    }

    #[test]
    fn clicks_land_between_characters_with_tabs_wide_characters_and_wrapping() {
        let ctx = egui::Context::default();
        crate::ui::fonts::setup(&ctx, "en");
        let mixed = "a\tb中文e\u{301}x";
        let long = "word ".repeat(60);
        let mut v = two_way(&format!("{mixed}\n{long}\n"), "x\n");
        v.wrap = true;
        frame(&mut v, &ctx, vec![]);
        frame(&mut v, &ctx, vec![]);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let click = |v: &mut TextView, p: egui::Pos2| {
            frame(v, &ctx, vec![egui::Event::PointerMoved(p), button(p, true)]);
            frame(v, &ctx, vec![button(p, false)]);
            // A probe can hit the Compare options chip and open its menu over the text.
            egui::Popup::close_all(&ctx);
            frame(v, &ctx, vec![]);
            frame(v, &ctx, vec![]);
            v.caret().filter(|c| c.pane == 0).map(|c| c.pos)
        };
        // The y of each display line of the left pane, and the x where its text starts.
        let mut ys: Vec<(edit::Pos, f32)> = Vec::new();
        for y in (0..400).step_by(2) {
            if let Some(pos) = click(&mut v, pos2(400.0, y as f32)) {
                if ys.last().is_none_or(|&(p, _)| p != pos) {
                    ys.push((pos, y as f32 + 1.0));
                }
            }
        }
        let y0 = ys.iter().find(|(p, _)| p.0 == 0).unwrap().1;
        // Just left of where a click moves past the first character: inside it.
        let left = (0..300)
            .map(|x| x as f32)
            .find(|&x| click(&mut v, pos2(x, y0)) == Some((0, 1)))
            .unwrap()
            - 2.0;
        assert_eq!(click(&mut v, pos2(left, y0)), Some((0, 0)));
        // Along the mixed line every place is a character boundary, in order, and every
        // boundary can be clicked.
        let mut seen = Vec::new();
        for x in (left as usize..400).step_by(1) {
            let pos = click(&mut v, pos2(x as f32, y0)).unwrap();
            assert_eq!(pos.0, 0);
            if seen.last() != Some(&pos.1) {
                assert!(
                    seen.last().is_none_or(|&b| b < pos.1),
                    "{seen:?} then {pos:?}"
                );
                seen.push(pos.1);
            }
        }
        assert_eq!(seen, [0, 1, 2, 3, 6, 9, 12, 13]);
        // On the wrapped line, a click at the left of each display line is at its wrap start.
        let (cols, tab) = (v.layout.key.unwrap().0, v.layout.key.unwrap().1);
        assert!(cols > 0);
        let starts = wrap_starts(&long, tab, cols);
        assert!(starts.len() >= 3, "{starts:?}");
        let rows: Vec<f32> = ys
            .iter()
            .filter(|(p, _)| p.0 == 1)
            .map(|&(_, y)| y)
            .collect();
        assert_eq!(rows.len(), starts.len());
        for (k, (&y, &start)) in rows.iter().zip(&starts).enumerate() {
            assert_eq!(click(&mut v, pos2(left, y)), Some((1, start)), "row {k}");
            // Right of the text, the caret stays on the display line.
            let end = starts.get(k + 1).map_or(long.len(), |&next| next - 1);
            assert_eq!(click(&mut v, pos2(400.0, y)), Some((1, end)), "row {k}");
        }
    }

    #[test]
    fn an_input_method_composes_over_a_selection_and_can_give_up() {
        let ctx = egui::Context::default();
        let mut v = two_way("hello world\n", "hello world\n");
        frame(&mut v, &ctx, vec![]);
        let pre = |t: &str| {
            egui::Event::Ime(egui::ImeEvent::Preedit {
                text: t.into(),
                active_range_chars: None,
            })
        };
        let commit = |t: &str| egui::Event::Ime(egui::ImeEvent::Commit(t.into()));
        let select = |v: &mut TextView| {
            v.place_caret(1, (0, 0), false);
            v.place_caret(1, (0, 5), true);
        };
        let preedit = |v: &TextView| v.caret.as_ref().map(|c| c.preedit.clone());
        select(&mut v);
        frame(&mut v, &ctx, vec![pre("n"), pre("ni")]);
        // Composing shows the text but changes nothing, and the selection stays.
        assert_eq!(preedit(&v).as_deref(), Some("ni"));
        assert_eq!(lines(&v, 1), ["hello world"]);
        assert_eq!(v.caret_text().as_deref(), Some("hello"));
        // The differences are found again meanwhile (the other side changed).
        v.panes[0].doc.lines[0] = "hello there".into();
        v.mark_changed(&[0]);
        assert_eq!(preedit(&v).as_deref(), Some("ni"));
        assert_eq!(v.caret_text().as_deref(), Some("hello"));
        // The result replaces the selection, as one undo step.
        frame(&mut v, &ctx, vec![commit("你好")]);
        assert_eq!(lines(&v, 1), ["你好 world"]);
        assert_eq!(v.caret().unwrap().pos, (0, 6));
        assert_eq!(preedit(&v).as_deref(), Some(""));
        v.undo();
        assert_eq!(lines(&v, 1), ["hello world"]);
        // Given up (an empty preedit), or ended with a bare Enter: nothing is typed.
        for end in [pre(""), commit("\n")] {
            select(&mut v);
            frame(&mut v, &ctx, vec![pre("x")]);
            frame(&mut v, &ctx, vec![end]);
            assert_eq!(preedit(&v).as_deref(), Some(""));
            assert_eq!(lines(&v, 1), ["hello world"]);
            assert_eq!(v.caret_text().as_deref(), Some("hello"));
        }
        assert_eq!(lines(&v, 0), ["hello there"], "only the caret's pane");
    }

    #[test]
    fn ime_preedit_and_commit_keep_the_selection_while_a_diff_is_pending() {
        for layout in [TextLayout::Aligned, TextLayout::Compact] {
            for cancel in [false, true] {
                let ctx = egui::Context::default();
                let mut v = two_way("alpha tail\n", "alpha tail\n");
                v.text_layout = layout;
                frame(&mut v, &ctx, vec![]);
                v.place_caret(1, (0, 10), false);
                v.rediff_ms = 100.0;
                frame(&mut v, &ctx, vec![egui::Event::Text("!".into())]);
                assert!(v.rediff_due.is_some());
                // Select backwards while that comparison is pending.
                v.place_caret(1, (0, 5), false);
                v.place_caret(1, (0, 0), true);
                let selected = v.caret().unwrap();
                let undo_steps = v.undo.len();
                let pre = |t: &str| {
                    egui::Event::Ime(egui::ImeEvent::Preedit {
                        text: t.into(),
                        active_range_chars: None,
                    })
                };
                let out = frame(&mut v, &ctx, vec![pre("n"), pre("ni")]);
                assert!(
                    out.platform_output.ime.is_some(),
                    "the native backend is told to allow IME"
                );
                assert!(v.rediff_due.is_some());
                assert_eq!(v.caret(), Some(selected));
                assert_eq!(v.undo.len(), undo_steps);
                assert_eq!(lines(&v, 1), ["alpha tail!"]);
                let end = if cancel {
                    pre("")
                } else {
                    egui::Event::Ime(egui::ImeEvent::Commit("你好 e\u{301} 👩\u{200d}💻".into()))
                };
                frame(&mut v, &ctx, vec![end]);
                v.settle_diff();
                assert!(v.rediff_due.is_none());
                if cancel {
                    assert_eq!(lines(&v, 1), ["alpha tail!"]);
                    assert_eq!(v.caret(), Some(selected));
                    assert_eq!(v.undo.len(), undo_steps);
                } else {
                    assert_eq!(lines(&v, 1), ["你好 e\u{301} 👩\u{200d}💻 tail!"]);
                    assert_eq!(v.undo.len(), undo_steps + 1);
                    v.undo();
                    assert_eq!(lines(&v, 1), ["alpha tail!"]);
                    v.redo();
                    assert_eq!(lines(&v, 1), ["你好 e\u{301} 👩\u{200d}💻 tail!"]);
                }
                assert_eq!(lines(&v, 0), ["alpha tail"]);
            }
        }
    }

    #[test]
    fn edits_keep_the_shape_of_blank_unterminated_mixed_long_and_large_files() {
        let ctx = &egui::Context::default();
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let edit = |path: &std::path::Path, f: &dyn Fn(&mut TextView)| {
            let docs = vec![
                TextDoc::from_text(None, "x\n"),
                text::load_doc(path, None).unwrap(),
            ];
            let mut v = TextView::new(docs, &Config::default());
            frame(&mut v, ctx, vec![]);
            f(&mut v);
            v.save_pane(1).unwrap();
            std::fs::read(path).unwrap()
        };
        let typing = |pos: edit::Pos, text: &'static str| {
            move |v: &mut TextView| {
                v.place_caret(1, pos, false);
                frame(v, ctx, vec![egui::Event::Text(text.into())]);
            }
        };
        // A blank file takes typing; a file without a final newline keeps it that way.
        let blank = file("blank.txt", b"");
        // (a blank file has no line ending to keep, and gets the usual final newline)
        assert_eq!(
            edit(&blank, &typing((0, 0), "hi")),
            format!("hi{}", Eol::platform().as_str()).as_bytes()
        );
        let open = file("open.txt", b"a\nb");
        assert_eq!(edit(&open, &typing((1, 1), "c")), b"a\nbc");
        // Mixed line endings are written as the file's usual one, as Save always has; Enter
        // uses the file's line ending.
        let mixed = file("mixed.txt", b"a\r\nb\nc\r\n");
        assert_eq!(edit(&mixed, &typing((1, 1), "X")), b"a\r\nbX\r\nc\r\n");
        let crlf = file("crlf.txt", b"a\r\nb\r\n");
        let enter = |v: &mut TextView| {
            v.place_caret(1, (0, 1), false);
            frame(v, ctx, vec![key(Key::Enter, Modifiers::NONE)]);
        };
        assert_eq!(edit(&crlf, &enter), b"a\r\n\r\nb\r\n");
        // A long line: End reaches its end, and typing there keeps the rest.
        let long = "a".repeat(200_000);
        let path = file("long.txt", format!("{long}\n").as_bytes());
        let out = edit(&path, &|v: &mut TextView| {
            v.place_caret(1, (0, 7), false);
            frame(v, ctx, vec![key(Key::End, Modifiers::NONE)]);
            assert_eq!(v.caret().unwrap().pos, (0, 200_000));
            frame(v, ctx, vec![egui::Event::Text("!".into())]);
        });
        assert_eq!(out, format!("{long}!\n").as_bytes());
        // A large file: the end of the document, an edit and a page up.
        let big: String = (0..30_000).map(|i| format!("line {i}\n")).collect();
        let path = file("big.txt", big.as_bytes());
        let to_end = mods(MAC, if MAC { "cmd" } else { "ctrl" });
        let out = edit(&path, &|v: &mut TextView| {
            v.place_caret(1, (5, 0), false);
            let end = if MAC { Key::ArrowDown } else { Key::End };
            frame(v, ctx, vec![key(end, to_end)]);
            assert_eq!(v.caret().unwrap().pos, (29_999, 10));
            v.place_caret(1, (29_999, 0), false);
            frame(v, ctx, vec![egui::Event::Text("#".into())]);
            frame(v, ctx, vec![key(Key::PageUp, Modifiers::NONE)]);
            assert!(v.caret().unwrap().pos.0 < 29_999);
            assert_eq!(lines(v, 1)[29_999], "#line 29999");
        });
        assert_eq!(out, big.replacen("line 29999", "#line 29999", 1).as_bytes());
    }

    #[test]
    fn home_end_and_the_vertical_keys_follow_wrapped_display_lines_and_keep_the_selection() {
        use Key::*;
        let long = "alpha beta gamma delta epsilon zeta eta theta iota kappa";
        let wide = "中文中文中文中文中文中文中文中文";
        let text = format!("{long}\nshort\n{wide}\n");
        let mut v = two_way("x\n", &text);
        let tab = v.tab_size;
        v.ensure_layout(20, tab);
        v.page_rows = 2;
        let starts = wrap_starts(long, tab, 20);
        assert!(starts.len() >= 3, "{starts:?}");
        // the bytes each display line of the long line shows
        let span = |k: usize| {
            let a = wrap_byte(long, tab, starts[k]);
            let b = starts.get(k + 1).map_or(long.len(), |&n| {
                edit::char_before(long, wrap_byte(long, tab, n))
            });
            (a, b)
        };
        let last = starts.len() - 1;
        for mac in [true, false] {
            let name = if mac { "macOS" } else { "Windows/Linux" };
            let press = |v: &mut TextView, names: &str, k: Key| {
                v.caret_key_pressed_on(mac, k, mods(mac, names));
                v.caret().unwrap().pos
            };
            let (home, end, line) = if mac {
                (ArrowLeft, ArrowRight, "cmd")
            } else {
                (Home, End, "")
            };
            // End: the display line's end, then the line's; Home: its start, then the line's.
            v.place_caret(1, (0, 2), false);
            assert_eq!(press(&mut v, line, end), (0, span(0).1), "{name}");
            assert_eq!(press(&mut v, line, end), (0, long.len()), "{name}");
            let shift = format!("{line}+shift").trim_start_matches('+').to_string();
            assert_eq!(press(&mut v, &shift, home), (0, span(last).0), "{name}");
            assert_eq!(
                v.caret_text().as_deref(),
                Some(&long[span(last).0..]),
                "{name}"
            );
            assert_eq!(press(&mut v, &shift, home), (0, 0), "{name}");
            assert_eq!(
                v.caret_text().as_deref(),
                Some(long),
                "{name}: one selection"
            );
            // Shift+End from the middle of a display line selects to its end only.
            v.place_caret(1, (0, span(1).0 + 2), false);
            press(&mut v, &shift, end);
            assert_eq!(
                v.caret_text().as_deref(),
                Some(&long[span(1).0 + 2..span(1).1]),
                "{name}"
            );
        }
        // Down and Up go through the display lines, keeping the column.
        let down = |v: &mut TextView, names: &str, k: Key| {
            v.caret_key_pressed_on(MAC, k, mods(MAC, names));
            v.caret().unwrap().pos
        };
        v.place_caret(1, (0, 3), false);
        for k in 1..=last {
            assert_eq!(
                down(&mut v, "", ArrowDown),
                (0, span(k).0 + 3),
                "display line {k}"
            );
        }
        // on to the short line (its end), and back to the same column on the wide line
        assert_eq!(down(&mut v, "", ArrowDown), (1, 3));
        v.place_caret(1, (0, 8), false);
        for _ in 0..last {
            down(&mut v, "", ArrowDown);
        }
        assert_eq!(down(&mut v, "", ArrowDown), (1, 5));
        // 8 columns are 4 wide characters (12 bytes); the second display line starts at 20
        let wide_starts = wrap_starts(wide, tab, 20);
        assert_eq!(wide_starts, [0, 20]);
        assert_eq!(down(&mut v, "", ArrowDown), (2, 12));
        assert_eq!(down(&mut v, "", ArrowDown), (2, 30 + 12));
        assert_eq!(
            down(&mut v, "", ArrowDown),
            (2, wide.len()),
            "past the last line"
        );
        assert_eq!(
            down(&mut v, "", ArrowUp),
            (2, 12),
            "the column is kept past the end"
        );
        // Shift+PageDown and Shift+PageUp move two display lines and keep one selection.
        v.place_caret(1, (0, 3), false);
        assert_eq!(down(&mut v, "shift", PageDown), (0, span(2).0 + 3));
        assert_eq!(v.caret_text().as_deref(), Some(&long[3..span(2).0 + 3]));
        assert_eq!(down(&mut v, "shift", PageUp), (0, 3));
        assert_eq!(v.caret_text(), None);
        assert_eq!(down(&mut v, "shift", PageUp), (0, 0), "past the first line");
        assert_eq!(v.caret_text().as_deref(), Some("alp"));
        // Without wrapping, the keys go by whole lines as before.
        v.ensure_layout(0, tab);
        v.place_caret(1, (0, 3), false);
        assert_eq!(down(&mut v, "", ArrowDown), (1, 3));
        v.place_caret(1, (0, 3), false);
        let end = if MAC { ArrowRight } else { End };
        assert_eq!(
            down(&mut v, if MAC { "cmd" } else { "" }, end),
            (0, long.len())
        );
        assert_eq!(lines(&v, 0), ["x"]);
    }

    #[test]
    fn the_view_follows_the_caret_down_a_long_wrapped_line() {
        let ctx = egui::Context::default();
        crate::ui::fonts::setup(&ctx, "en");
        let long = "word ".repeat(600);
        let mut v = two_way(&format!("{long}\nend\n"), "x\n");
        v.wrap = true;
        frame(&mut v, &ctx, vec![]);
        frame(&mut v, &ctx, vec![]);
        v.place_caret(0, (0, 0), false);
        let visible = |v: &TextView| {
            let c = v.caret().unwrap();
            let line = v.layout.row_line[v.diff.row_of_line(0, c.pos.0)] + v.caret_segment(&c);
            (
                line as f32 >= v.scroll.floor(),
                (line as f32) < v.scroll + v.page_rows as f32,
                line,
            )
        };
        let segs = v.wrap_starts_of(0, 0).len();
        assert!(
            segs > v.page_rows + 5,
            "{segs} display lines, {} on a page",
            v.page_rows
        );
        for _ in 0..segs - 1 {
            frame(&mut v, &ctx, vec![key(Key::ArrowDown, Modifiers::NONE)]);
            frame(&mut v, &ctx, vec![]);
            let (above, below, line) = visible(&v);
            assert!(above && below, "display line {line} at scroll {}", v.scroll);
        }
        assert_eq!(v.caret().unwrap().pos.0, 0, "still on the long line");
        frame(&mut v, &ctx, vec![key(Key::PageUp, Modifiers::NONE)]);
        frame(&mut v, &ctx, vec![]);
        let (above, below, line) = visible(&v);
        assert!(above && below, "display line {line} at scroll {}", v.scroll);
    }

    #[test]
    fn tab_and_shift_tab_indent_the_selected_lines_and_keep_the_selection() {
        let ctx = egui::Context::default();
        let text = "fn a() {\nx = 1;\n\ny = 2;\n}\n";
        let mut v = two_way("other\n", text);
        v.tab_size = 4;
        frame(&mut v, &ctx, vec![]);
        let select = |v: &mut TextView, a: edit::Pos, b: edit::Pos| {
            v.place_caret(1, a, false);
            v.place_caret(1, b, true);
        };
        let tab = |v: &mut TextView, m: Modifiers| frame(v, &ctx, vec![key(Key::Tab, m)]);
        let ends = |v: &TextView| {
            let c = v.caret().unwrap();
            (c.anchor, c.pos)
        };
        // Several lines: each is indented by the tab size in spaces (the file has no tabs), the
        // blank line is left alone, and the selection moves with its text.
        select(&mut v, (1, 2), (3, 3));
        tab(&mut v, Modifiers::NONE);
        assert_eq!(
            lines(&v, 1),
            ["fn a() {", "    x = 1;", "", "    y = 2;", "}"]
        );
        assert_eq!(ends(&v), ((1, 6), (3, 7)));
        assert_eq!(v.caret_text().as_deref(), Some("= 1;\n\n    y ="));
        tab(&mut v, Modifiers::SHIFT);
        assert_eq!(lines(&v, 1), lines_of(text));
        assert_eq!(
            ends(&v),
            ((1, 2), (3, 3)),
            "outdenting gives back the selection"
        );
        // A backward selection keeps its direction.
        select(&mut v, (3, 3), (1, 2));
        tab(&mut v, Modifiers::NONE);
        assert_eq!(ends(&v), ((3, 7), (1, 6)));
        v.undo();
        assert_eq!(lines(&v, 1), lines_of(text), "one undo step");
        // Whole lines (ending at the start of the next one) keep starting at column 0, and the
        // line after them is not indented.
        select(&mut v, (1, 0), (3, 0));
        tab(&mut v, Modifiers::NONE);
        assert_eq!(lines(&v, 1)[1..4], ["    x = 1;", "", "y = 2;"]);
        assert_eq!(v.caret_text().as_deref(), Some("    x = 1;\n\n"));
        tab(&mut v, Modifiers::SHIFT);
        assert_eq!(lines(&v, 1), lines_of(text));
        // One whole line is indented too; part of a line, or no selection, types a tab.
        select(&mut v, (1, 0), (1, 6));
        tab(&mut v, Modifiers::NONE);
        assert_eq!(lines(&v, 1)[1], "    x = 1;");
        assert_eq!(v.caret_text().as_deref(), Some("    x = 1;"));
        v.undo();
        select(&mut v, (1, 0), (1, 1));
        tab(&mut v, Modifiers::NONE);
        assert_eq!(lines(&v, 1)[1], "\t = 1;");
        v.place_caret(1, (4, 0), false);
        tab(&mut v, Modifiers::NONE);
        assert_eq!(lines(&v, 1)[4], "\t}");
        v.undo();
        v.undo();
        // Shift+Tab with a plain caret outdents its line by up to the tab size, and the caret
        // stays with its text; a shorter indent goes entirely; no indent changes nothing.
        let mut v = two_way("other\n", "      z\n  w\nq\n \tm\n");
        v.tab_size = 4;
        frame(&mut v, &ctx, vec![]);
        v.place_caret(1, (0, 7), false);
        tab(&mut v, Modifiers::SHIFT);
        assert_eq!((lines(&v, 1)[0], ends(&v).1), ("  z", (0, 3)));
        v.place_caret(1, (1, 1), false);
        tab(&mut v, Modifiers::SHIFT);
        assert_eq!((lines(&v, 1)[1], ends(&v).1), ("w", (1, 0)));
        v.place_caret(1, (2, 1), false);
        let steps = v.undo.len();
        tab(&mut v, Modifiers::SHIFT);
        assert_eq!(lines(&v, 1)[2], "q");
        assert_eq!(v.undo.len(), steps, "no undo step for no change");
        // Mixed: a space before a tab is removed first, then the tab.
        v.place_caret(1, (3, 3), false);
        tab(&mut v, Modifiers::SHIFT);
        assert_eq!(lines(&v, 1)[3], "\tm");
        tab(&mut v, Modifiers::SHIFT);
        assert_eq!(lines(&v, 1)[3], "m");
        assert_eq!(lines(&v, 0), ["other"], "only the caret's pane");
        // A file indented with tabs is indented with tabs, by Tab and by Ctrl+] alike.
        let mut v = two_way("other\n", "\ta\n\tb\nc\n");
        frame(&mut v, &ctx, vec![]);
        select(&mut v, (0, 1), (2, 1));
        tab(&mut v, Modifiers::NONE);
        assert_eq!(lines(&v, 1), ["\t\ta", "\t\tb", "\tc"]);
        v.active_pane = 1;
        v.indent(true);
        assert_eq!(lines(&v, 1), ["\ta", "\tb", "c"]);
        assert_eq!(
            ends(&v),
            ((0, 1), (2, 1)),
            "Ctrl+[ outdents the caret's lines"
        );
        // A read-only pane is not changed.
        v.panes[1].doc.read_only = true;
        select(&mut v, (0, 1), (2, 1));
        tab(&mut v, Modifiers::NONE);
        tab(&mut v, Modifiers::SHIFT);
        assert_eq!(lines(&v, 1), ["\ta", "\tb", "c"]);
    }

    fn lines_of(text: &str) -> Vec<&str> {
        text.lines().collect()
    }

    #[test]
    fn triple_clicks_drags_and_right_clicks_select_the_same_text_in_both_layouts() {
        for layout in [TextLayout::Compact, TextLayout::Aligned] {
            let ctx = egui::Context::default();
            crate::ui::fonts::setup(&ctx, "en");
            let mut v = two_way(
                "alpha beta\ngamma\ndelta\n",
                "alpha beta\nnew line\ngamma\ndelta\n",
            );
            v.text_layout = layout;
            frame(&mut v, &ctx, vec![]);
            frame(&mut v, &ctx, vec![]);
            let button = |pos, pressed, secondary: bool| egui::Event::PointerButton {
                pos,
                button: if secondary {
                    egui::PointerButton::Secondary
                } else {
                    egui::PointerButton::Primary
                },
                pressed,
                modifiers: Modifiers::NONE,
            };
            let settle = |v: &mut TextView| {
                frame(v, &ctx, vec![]);
                frame(v, &ctx, vec![]);
            };
            let click = |v: &mut TextView, p: egui::Pos2| {
                frame(
                    v,
                    &ctx,
                    vec![egui::Event::PointerMoved(p), button(p, true, false)],
                );
                frame(v, &ctx, vec![button(p, false, false)]);
                settle(v);
                v.caret().map(|c| (c.pane, c.pos))
            };
            // The y of each line of each pane, and an x inside each pane's text.
            let mut ys = std::collections::HashMap::new();
            // (below the pane headers, and clear of the right pane's scroll bar at its edge)
            for (pane, x) in [(0, 400.0), (1, 650.0)] {
                for y in (90..300).step_by(2) {
                    if let Some((p, pos)) = click(&mut v, pos2(x, y as f32)) {
                        if p == pane {
                            ys.entry((pane, pos.0)).or_insert(y as f32 + 2.0);
                        }
                    }
                }
            }
            let y = |pane: usize, line: usize| ys[&(pane, line)];
            let name = format!("{layout:?}");
            // A triple-click selects the line with its line break, the last one to its end.
            let p = pos2(650.0, y(1, 1));
            frame(
                &mut v,
                &ctx,
                vec![egui::Event::PointerMoved(p), button(p, true, false)],
            );
            frame(&mut v, &ctx, vec![button(p, false, false)]);
            frame(
                &mut v,
                &ctx,
                vec![button(p, true, false), button(p, false, false)],
            );
            assert_eq!(
                v.caret_text().as_deref(),
                Some("line"),
                "{name}: a double-click, a word"
            );
            frame(
                &mut v,
                &ctx,
                vec![button(p, true, false), button(p, false, false)],
            );
            assert_eq!(v.caret_text().as_deref(), Some("new line\n"), "{name}");
            // Its row is the selected one: not the next, where the selection ends at column 0.
            let row = v.diff.row_of_line(1, 1);
            assert_eq!((v.cursor_row, v.selection()), (Some(row), None), "{name}");
            // the same as the keys select
            let mouse = v.caret().map(|c| (c.anchor, c.pos));
            v.place_caret(1, (1, 4), false);
            v.caret_key_pressed_on(MAC, Key::Home, Modifiers::NONE);
            v.caret_key_pressed_on(MAC, Key::ArrowDown, Modifiers::SHIFT);
            assert_eq!(v.caret().map(|c| (c.anchor, c.pos)), mouse, "{name}");
            settle(&mut v);
            for _ in 0..4 {
                settle(&mut v);
            }
            let p = pos2(650.0, y(1, 3));
            frame(
                &mut v,
                &ctx,
                vec![egui::Event::PointerMoved(p), button(p, true, false)],
            );
            frame(&mut v, &ctx, vec![button(p, false, false)]);
            frame(
                &mut v,
                &ctx,
                vec![button(p, true, false), button(p, false, false)],
            );
            frame(
                &mut v,
                &ctx,
                vec![button(p, true, false), button(p, false, false)],
            );
            assert_eq!(
                v.caret_text().as_deref(),
                Some("delta"),
                "{name}: the last line"
            );
            for _ in 0..4 {
                settle(&mut v);
            }
            // A drag across a line the other side does not have selects its text in order.
            let (from, to) = (pos2(650.0, y(1, 0)), pos2(650.0, y(1, 2)));
            click(&mut v, pos2(650.0, y(1, 3)));
            for _ in 0..4 {
                settle(&mut v);
            }
            frame(
                &mut v,
                &ctx,
                vec![egui::Event::PointerMoved(from), button(from, true, false)],
            );
            for k in 1..=4 {
                let p = from + (to - from) * (k as f32 / 4.0);
                frame(&mut v, &ctx, vec![egui::Event::PointerMoved(p)]);
            }
            frame(&mut v, &ctx, vec![button(to, false, false)]);
            let text = v.caret_text().unwrap();
            assert!(
                text.ends_with("\nnew line\ngam") || text.ends_with("\nnew line\ngamma"),
                "{name}: {text:?}"
            );
            let (a, b) = v.caret().unwrap().range();
            assert_eq!((a.0, b.0), (0, 2), "{name}");
            // A right-click in the selection keeps it, and Copy text copies just it.
            settle(&mut v);
            let r = v.diff.row_of_line(1, 1);
            let inside = pos2(650.0, y(1, 1));
            frame(
                &mut v,
                &ctx,
                vec![
                    egui::Event::PointerMoved(inside),
                    button(inside, true, true),
                ],
            );
            frame(&mut v, &ctx, vec![button(inside, false, true)]);
            assert_eq!(v.caret_text().as_deref(), Some(text.as_str()), "{name}");
            assert_eq!(v.ctx_target, Some((r, 1)));
            assert_eq!(
                v.menu_copy_text(r, 1).as_deref(),
                Some(text.as_str()),
                "{name}"
            );
            // Outside the selection, it moves the caret there first. (A click closes the menu
            // first, as a click outside an open menu only closes it.)
            let outside = pos2(650.0, y(1, 3));
            click(&mut v, pos2(650.0, y(1, 0)));
            for _ in 0..4 {
                settle(&mut v);
            }
            v.place_caret(1, (0, 10), false);
            v.place_caret(1, (2, 5), true);
            for _ in 0..4 {
                settle(&mut v);
            }
            frame(
                &mut v,
                &ctx,
                vec![
                    egui::Event::PointerMoved(outside),
                    button(outside, true, true),
                ],
            );
            frame(&mut v, &ctx, vec![button(outside, false, true)]);
            let c = v.caret().unwrap();
            assert!(!c.has_selection() && c.pos.0 == 3, "{name}: {c:?}");
            assert_eq!(
                v.menu_copy_text(v.diff.row_of_line(1, 3), 1).as_deref(),
                Some("delta")
            );
            assert_eq!(lines(&v, 1), ["alpha beta", "new line", "gamma", "delta"]);
        }
    }

    #[test]
    fn a_drag_past_the_bottom_scrolls_and_keeps_selecting() {
        for layout in [TextLayout::Aligned, TextLayout::Compact] {
            let ctx = egui::Context::default();
            crate::ui::fonts::setup(&ctx, "en");
            let text: String = (0..300)
                .map(|i| format!("line {i} 中文 e\u{301} 👩\u{200d}💻\n"))
                .collect();
            let other: String = (0..300)
                .map(|i| {
                    if i % 7 == 0 {
                        format!("changed {i} 中文 e\u{301} 👩\u{200d}💻\n")
                    } else {
                        format!("line {i} 中文 e\u{301} 👩\u{200d}💻\n")
                    }
                })
                .collect();
            let mut v = two_way(&text, &other);
            v.text_layout = layout;
            frame(&mut v, &ctx, vec![]);
            frame(&mut v, &ctx, vec![]);
            let press = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            // Find the first line, then drag from it to below the window and hold there.
            let start = (0..200)
                .step_by(2)
                .map(|y| pos2(400.0, y as f32))
                .find(|&p| {
                    frame(
                        &mut v,
                        &ctx,
                        vec![egui::Event::PointerMoved(p), press(p, true)],
                    );
                    frame(&mut v, &ctx, vec![press(p, false)]);
                    // A probe can hit the Compare options chip and open its menu over the text.
                    egui::Popup::close_all(&ctx);
                    frame(&mut v, &ctx, vec![]);
                    frame(&mut v, &ctx, vec![]);
                    v.caret().is_some_and(|c| c.pane == 0 && c.pos.0 == 0)
                })
                .unwrap();
            for _ in 0..4 {
                frame(&mut v, &ctx, vec![]);
            }
            frame(
                &mut v,
                &ctx,
                vec![egui::Event::PointerMoved(start), press(start, true)],
            );
            let below = pos2(400.0, 560.0);
            for k in 1..=5 {
                let p = start + (below - start) * (k as f32 / 5.0);
                frame(&mut v, &ctx, vec![egui::Event::PointerMoved(p)]);
            }
            let first = v.caret().unwrap().pos.0;
            for _ in 0..40 {
                frame(&mut v, &ctx, vec![]);
            }
            let c = v.caret().unwrap();
            assert!(v.scroll > 5.0, "scrolled: {}", v.scroll);
            assert!(
                c.pos.0 > first + 5,
                "kept selecting: {first} then {:?}",
                c.pos
            );
            // Pressed right of the first line, so selection starts at its end.
            assert_eq!(c.anchor, (0, v.panes[0].doc.lines[0].len()));
            frame(&mut v, &ctx, vec![press(below, false)]);
            let c = v.caret().unwrap();
            let selected = v.caret_text().unwrap();
            let offset = |p: edit::Pos| {
                v.panes[0].doc.lines[..p.0]
                    .iter()
                    .map(|l| l.len() + 1)
                    .sum::<usize>()
                    + p.1
            };
            let expected = &text[offset(c.anchor)..offset(c.pos)];
            assert_eq!(selected, expected);
            assert!(c.pos.0 >= 14, "drag crossed at least two differences");
            let output = frame(&mut v, &ctx, vec![egui::Event::Copy]);
            assert!(output
                .platform_output
                .commands
                .contains(&egui::OutputCommand::CopyText(expected.into())));
            // Round-trip the clipboard through the other pane, undo/redo and saving.
            v.place_caret(1, (0, 0), false);
            frame(&mut v, &ctx, vec![egui::Event::Paste(selected)]);
            let pasted = format!("{expected}{other}");
            assert_eq!(v.panes[1].doc.text(), pasted);
            v.undo();
            assert_eq!(v.panes[1].doc.text(), other);
            v.redo();
            assert_eq!(v.panes[1].doc.text(), pasted);
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("pasted.txt");
            v.panes[1].doc.path = Some(path.clone());
            v.save_pane(1).unwrap();
            assert_eq!(std::fs::read(path).unwrap(), pasted.as_bytes());
            assert_eq!(v.panes[0].doc.text(), text);
        }
    }

    #[test]
    fn the_status_says_whether_the_active_pane_is_writable_and_modified() {
        let mut v = two_way("a\n", "a\n");
        v.panes[0].doc.read_only = true;
        v.active_pane = 0;
        let read_only = format!("{}: {}", side_name(0, 2), tr("label.read_only"));
        assert!(
            v.status_detail().contains(&read_only),
            "{}",
            v.status_detail()
        );
        v.place_caret(1, (0, 1), false);
        v.caret_insert("b");
        let s = v.status_detail();
        let writable = format!(
            "{}: {}, {}",
            side_name(1, 2),
            tr("label.writable"),
            tr("label.modified")
        );
        assert!(s.contains(&writable), "{s}");
        // A file the system will not let us write says so, though the pane can be edited.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("locked.txt");
        std::fs::write(&path, "a\n").unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&path, perms.clone()).unwrap();
        v.panes[1].doc.path = Some(path.clone());
        assert!(v.status_detail().contains(tr("label.read_only_disk")));
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(&path, perms).unwrap();
    }
    /// A file out of an archive that cannot be written back, as a RAR archive cannot,
    /// stays locked: unlocked, it would be saved to a temporary copy and nowhere else.
    #[test]
    fn a_file_from_a_read_only_archive_cannot_be_unlocked() {
        let work = tempfile::tempdir().unwrap();
        let rar = work.path().join("a.rar");
        let fixture =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rar/v5.rar");
        std::fs::copy(fixture, &rar).unwrap();
        let extracted = crate::core::archive::extract_to_temp(&rar).unwrap();
        let mut v = two_way("keep\n", "keep\n");
        for pane in &mut v.panes {
            pane.doc.read_only = true;
        }
        v.panes[1].doc.path = Some(extracted.path().join("keep.txt"));
        v.set_lock(1, false);
        assert!(v.panes[1].doc.read_only);
        assert_eq!(v.status, tr("msg.archive_copy_locked"));
        assert!(v.save_pane(1).is_err());
        // Any other file is unlocked as asked, and locking is always allowed.
        v.set_lock(0, false);
        assert!(!v.panes[0].doc.read_only);
        v.set_lock(0, true);
        assert!(v.panes[0].doc.read_only);
    }

    #[test]
    fn saving_over_a_file_read_only_on_disk_is_refused_and_keeps_the_edit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("locked.txt");
        std::fs::write(&path, "a\n").unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&path, perms.clone()).unwrap();
        let mut v = two_way("a\n", "a\n");
        v.panes[1].doc.path = Some(path.clone());
        v.active_pane = 1;
        v.place_caret(1, (0, 1), false);
        v.caret_insert("b");
        let err = v.save_pane(1).unwrap_err().to_string();
        assert_eq!(
            err,
            trf("msg.read_only_disk", &[("file", "locked.txt".into())])
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a\n");
        assert!(v.panes[1].doc.modified);
        assert_eq!(lines(&v, 1), ["ab"]);
        // Once the file may be written again, saving works.
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(&path, perms).unwrap();
        assert!(v.save_pane(1).unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "ab\n");
        assert!(!v.panes[1].doc.modified);
    }

    #[test]
    fn a_large_oldest_undo_step_dropped_by_the_step_cap_drops_no_other() {
        // 201 steps: the oldest, a whole large file, goes for the 200-step cap; the rest
        // hold far less than the line budget and must all stay.
        let mut sizes = vec![4_900_000];
        sizes.extend(std::iter::repeat_n(1_500, 199));
        sizes.push(10);
        assert_eq!(undo_overflow(&sizes), 1);
        // Over the line budget, the oldest go until it fits, but never the last ten.
        let mut sizes = vec![3_000_000, 3_000_000];
        sizes.extend([10; 11]);
        assert_eq!(undo_overflow(&sizes), 1);
        assert_eq!(undo_overflow(&[6_000_000; 12]), 2);
        assert_eq!(undo_overflow(&[3_000_000, 3_000_000, 10]), 0);
        assert_eq!(undo_overflow(&[]), 0);
    }

    #[test]
    fn compare_only_text_says_so_and_stays_locked() {
        let ctx = egui::Context::default();
        let mut v = two_way("a\n", "a\n");
        v.panes[0].doc.read_only = true;
        v.panes[0].doc.compare_only = true;
        let s = v.status_detail();
        let expected = format!("{}: {}", side_name(0, 2), tr("label.compare_only"));
        assert!(s.contains(&expected), "{s}");
        // Typing does nothing, and the lock in the header cannot be opened.
        frame(&mut v, &ctx, vec![]);
        v.place_caret(0, (0, 1), false);
        frame(&mut v, &ctx, vec![egui::Event::Text("x".into())]);
        assert_eq!(lines(&v, 0), ["a"]);
        // The Tree and Formatted views only compare.
        v.tree_active = true;
        assert!(v.status_detail().contains(tr("label.compare_only")));
        assert!(!v.status_detail().contains(tr("label.writable")));
    }

    #[test]
    fn a_read_only_pane_takes_the_caret_but_not_edits() {
        let ctx = egui::Context::default();
        let mut v = two_way("a\n", "a\n");
        v.panes[0].doc.read_only = true;
        frame(&mut v, &ctx, vec![]);
        v.place_caret(0, (0, 1), false);
        // The caret still moves, but shortcuts that type a character are free to run.
        assert!(v.takes_text() && !v.types_into_pane());
        frame(&mut v, &ctx, vec![egui::Event::Text("x".into())]);
        assert_eq!(lines(&v, 0), ["a"]);
        assert!(!v.status.is_empty());
        v.place_caret(1, (0, 1), false);
        assert!(v.types_into_pane());
    }

    #[test]
    fn the_arrow_keys_in_an_empty_pane_keep_the_caret_at_its_start() {
        let ctx = egui::Context::default();
        let mut v = two_way("a\nb\n", "");
        frame(&mut v, &ctx, vec![]);
        assert!(v.panes[1].doc.lines.is_empty());
        v.place_caret(1, (0, 0), false);
        for key in [Key::ArrowDown, Key::ArrowUp, Key::PageDown, Key::PageUp] {
            v.caret_key_pressed(key, Modifiers::NONE);
            assert_eq!(v.caret().map(|c| c.pos), Some((0, 0)), "{key:?}");
        }
    }

    #[test]
    fn typing_into_a_read_only_side_says_which_side_and_how_to_edit_it() {
        let ctx = egui::Context::default();
        let mut v = two_way("a\n", "a\n");
        v.panes[1].doc.read_only = true;
        frame(&mut v, &ctx, vec![]);
        v.place_caret(1, (0, 1), false);
        // The caret is drawn dimmed: typing would not go in.
        assert!(!v.caret_live(&ctx));
        frame(&mut v, &ctx, vec![egui::Event::Text("x".into())]);
        assert_eq!(lines(&v, 1), ["a"]);
        let want = trf("msg.side_read_only", &[("side", side_name(1, 2).into())]);
        assert_eq!(v.status, want);
        // Unlocked, the same caret takes the text.
        v.panes[1].doc.read_only = false;
        assert!(v.caret_live(&ctx));
        frame(&mut v, &ctx, vec![egui::Event::Text("x".into())]);
        assert_eq!(lines(&v, 1), ["ax"]);
        // Text read from a document cannot be unlocked, and the message says so.
        v.panes[0].doc.read_only = true;
        v.panes[0].doc.compare_only = true;
        v.place_caret(0, (0, 0), false);
        frame(&mut v, &ctx, vec![egui::Event::Text("x".into())]);
        assert_eq!(lines(&v, 0), ["a"]);
        let want = trf("msg.side_compare_only", &[("side", side_name(0, 2).into())]);
        assert_eq!(v.status, want);
    }

    #[test]
    fn the_caret_is_dimmed_while_the_find_field_has_the_keys() {
        let ctx = egui::Context::default();
        let mut v = two_way("alpha\n", "alpha\n");
        frame(&mut v, &ctx, vec![]);
        v.place_caret(0, (0, 2), false);
        assert!(v.caret_live(&ctx));
        v.find.open = true;
        v.find.focus = true;
        frame(&mut v, &ctx, vec![]);
        frame(&mut v, &ctx, vec![]);
        assert!(!v.caret_live(&ctx));
        // Typed text goes to the find field, not the file.
        frame(&mut v, &ctx, vec![egui::Event::Text("x".into())]);
        assert_eq!(lines(&v, 0), ["alpha"]);
    }

    /// The selection of the caret, as (pane, from, to).
    fn selected(v: &TextView) -> Option<(usize, edit::Pos, edit::Pos)> {
        v.caret().map(|c| {
            let (a, b) = c.range();
            (c.pane, a, b)
        })
    }

    #[test]
    fn find_takes_the_selected_text_or_selects_the_last_query() {
        let ctx = egui::Context::default();
        let typed = |t: &str| vec![egui::Event::Text(t.into())];
        let mut v = two_way("alpha a.b(\nbeta\n", "alpha a.b(\nbeta\n");
        frame(&mut v, &ctx, vec![]);
        // The selection becomes the query; the caret stays on it.
        v.place_caret(0, (0, 0), false);
        v.place_caret(0, (0, 5), true);
        v.open_find();
        assert_eq!(v.find.query, "alpha");
        frame(&mut v, &ctx, vec![]);
        assert_eq!(selected(&v), Some((0, (0, 0), (0, 5))));
        // All of it is selected in the field, so typing replaces it.
        frame(&mut v, &ctx, typed("x"));
        assert_eq!(v.find.query, "x");
        assert_eq!(lines(&v, 0), ["alpha a.b(", "beta"]);
        // With the keys in the field, Find again selects what is there.
        v.open_find();
        assert_eq!(v.find.query, "x");
        frame(&mut v, &ctx, vec![]);
        frame(&mut v, &ctx, typed("beta"));
        assert_eq!(v.find.query, "beta");
        // Without a selection the last query stays, selected as well.
        v.find.open = false;
        v.place_caret(0, (0, 2), false);
        frame(&mut v, &ctx, vec![]);
        v.open_find();
        assert_eq!(v.find.query, "beta");
        frame(&mut v, &ctx, vec![]);
        frame(&mut v, &ctx, vec![]);
        frame(&mut v, &ctx, typed("z"));
        assert_eq!(v.find.query, "z");
        // A selection over several lines is not a query.
        v.find.open = false;
        v.place_caret(0, (0, 0), false);
        v.place_caret(0, (1, 2), true);
        v.open_find();
        assert_eq!(v.find.query, "z");
        // A regular expression search looks for the selected text itself.
        v.find.open = false;
        v.find.regex = true;
        v.place_caret(1, (0, 6), false);
        v.place_caret(1, (0, 10), true);
        v.open_find();
        assert_eq!(v.find.query, r"a\.b\(");
        // Rows selected in the inline view are not text.
        v.find.open = false;
        v.find.query = "kept".into();
        v.unified = true;
        v.open_find();
        assert_eq!(v.find.query, "kept");
    }

    #[test]
    fn find_takes_a_new_selection_while_the_bar_is_open() {
        let ctx = egui::Context::default();
        let mut v = two_way("alpha beta\n", "gamma\n");
        frame(&mut v, &ctx, vec![]);
        v.open_find();
        frame(&mut v, &ctx, vec![]);
        frame(&mut v, &ctx, vec![]);
        assert!(v.find.focused);
        // A double-click on a word of the left file, which takes the keys from the field.
        let out = frame(&mut v, &ctx, vec![]);
        let at = out
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(t) if t.galley.job.text == "alpha beta" => {
                    let cursor = egui::text::CCursor::new(8);
                    Some(t.pos + t.galley.pos_from_cursor(cursor).center().to_vec2())
                }
                _ => None,
            })
            .expect("the line is drawn");
        frame(&mut v, &ctx, vec![egui::Event::PointerMoved(at)]);
        for pressed in [true, false, true, false] {
            let button = egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(&mut v, &ctx, vec![button]);
        }
        assert_eq!(v.caret_text().as_deref(), Some("beta"));
        assert!(!v.find.focused);
        v.open_find();
        assert_eq!(v.find.query, "beta");
    }

    #[test]
    fn find_again_keeps_the_query_that_selected_the_match() {
        let mut v = two_way(
            "foo12 FOO7
",
            "foo12 FOO7
",
        );
        // A pattern, and a query that differs in case from what it finds.
        for (regex, query, found) in [(true, r"foo\d+", "foo12"), (false, "foo", "FOO")] {
            v.find.regex = regex;
            v.find.query = query.into();
            v.find_next(true);
            assert_eq!(v.caret_text().as_deref(), Some(found));
            v.open_find();
            assert_eq!(v.find.query, query);
        }
        // Text selected by hand that is no match is taken.
        v.place_caret(0, (0, 3), false);
        v.place_caret(0, (0, 7), true);
        v.open_find();
        assert_eq!(v.find.query, "12 F");
    }

    #[test]
    fn a_match_find_selected_is_not_changed_by_a_stray_key() {
        let ctx = egui::Context::default();
        let text = "alpha beta
beta
";
        let mut v = two_way(text, text);
        frame(&mut v, &ctx, vec![]);
        v.find.query = "beta".into();
        v.find_next(true);
        let found = v.caret();
        for event in [
            egui::Event::Text("Z".into()),
            egui::Event::Paste("Z".into()),
            egui::Event::Cut,
            key(Key::Delete, Modifiers::NONE),
            key(Key::Backspace, Modifiers::NONE),
            key(Key::Enter, Modifiers::NONE),
        ] {
            frame(&mut v, &ctx, vec![event]);
            assert_eq!(lines(&v, 0), ["alpha beta", "beta"]);
            assert_eq!(v.caret(), found);
        }
        // Escape goes back to the rows at once, and forgets the match.
        frame(&mut v, &ctx, vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(v.caret().is_none());
        assert!(v.found_match.is_none());
        // Once the caret is moved off it, the text edits as ever.
        v.find_next(true);
        frame(&mut v, &ctx, vec![key(Key::ArrowRight, Modifiers::NONE)]);
        frame(&mut v, &ctx, vec![egui::Event::Text("!".into())]);
        assert_ne!(lines(&v, 0), ["alpha beta", "beta"]);
        // An edit forgets it too: the caret back on the same place is the text's.
        assert!(v.found_match.is_none());
        // Tab takes the keyboard out of the text from a match, instead of indenting over it.
        let mut v = two_way(text, text);
        frame(&mut v, &ctx, vec![]);
        v.find_next(true);
        let found = v.caret();
        frame(&mut v, &ctx, vec![key(Key::Tab, Modifiers::NONE)]);
        assert_eq!(lines(&v, 0), ["alpha beta", "beta"]);
        assert_eq!(v.caret(), found);
    }

    #[test]
    fn replace_takes_a_match_of_the_line_wherever_the_caret_is() {
        let mut v = two_way(
            "foo bar foo
",
            "foo bar foo
",
        );
        v.find.query = "foo".into();
        v.find.replace = "X".into();
        v.place_caret(0, (0, 11), false);
        v.replace_next();
        assert_eq!(lines(&v, 0), ["X bar foo"]);
    }

    #[test]
    fn a_pattern_that_matches_nothing_everywhere_finds_nothing() {
        // Blank lines too, where `x*` matches nothing just once.
        let text = "ab\n\ncd\n";
        let mut v = two_way(text, text);
        v.find.regex = true;
        for query in ["x*", "z?", r"\B"] {
            v.find.query = query.into();
            v.find_next(true);
            assert!(v.caret().is_none(), "{query}");
            assert!(!v.status.is_empty(), "{query}");
            v.status.clear();
        }
        // With Whole word, `x*` finds nothing either, not the bounds of the words.
        v.find.whole_word = true;
        v.find.query = "x*".into();
        v.find_next(true);
        assert!(v.caret().is_none());
        v.find.whole_word = false;
        // A blank line is found as one, and the end of a line.
        v.find.query = "^$".into();
        v.find_next(true);
        assert_eq!(v.caret().map(|c| c.range()), Some(((1, 0), (1, 0))));
        for everywhere in ["x*", r"\b(?:x*)\b", r"\b"] {
            let re = Regex::new(everywhere).unwrap();
            assert!(matches_empty_everywhere(&re), "{everywhere}");
        }
        for one_place in ["$", "^", "^$", ".*", r"\b(?:$)\b"] {
            assert!(
                !matches_empty_everywhere(&Regex::new(one_place).unwrap()),
                "{one_place}"
            );
        }
    }

    #[test]
    fn a_query_taken_from_the_files_follows_the_regex_switch() {
        let mut v = two_way(
            "a.b
", "a.b
",
        );
        v.find.regex = true;
        v.place_caret(0, (0, 0), false);
        v.place_caret(0, (0, 3), true);
        v.open_find();
        assert_eq!(v.find.query, r"a\.b");
        v.find.regex = false;
        v.find.retake_query();
        assert_eq!(v.find.query, "a.b");
        v.find.regex = true;
        v.find.retake_query();
        assert_eq!(v.find.query, r"a\.b");
        // A query typed since is left alone.
        v.find.query = "x.y".into();
        v.find.regex = false;
        v.find.retake_query();
        assert_eq!(v.find.query, "x.y");
    }

    #[test]
    fn find_next_selects_each_match_in_turn() {
        let ctx = egui::Context::default();
        let mut v = two_way("ab ab\nx\nab\n", "ab ab\nx\nab\n");
        frame(&mut v, &ctx, vec![]);
        v.find.query = "ab".into();
        let at = |l: usize, a: usize| Some((0, (l, a), (l, a + 2)));
        for want in [at(0, 0), at(0, 3), at(2, 0), at(0, 0)] {
            v.find_next(true);
            assert_eq!(selected(&v), want);
        }
        for want in [at(2, 0), at(0, 3), at(0, 0), at(2, 0)] {
            v.find_next(false);
            assert_eq!(selected(&v), want);
        }
        // From a caret inside a line, the next match of that line.
        v.place_caret(0, (0, 1), false);
        v.find_next(true);
        assert_eq!(selected(&v), at(0, 3));
        // The only match is found again.
        v.find.query = "x".into();
        v.find_next(true);
        v.find_next(true);
        assert_eq!(selected(&v), Some((0, (1, 0), (1, 1))));
        // Empty matches do not hold the search in place.
        v.find.regex = true;
        v.find.query = "$".into();
        for want in [(2, 2), (0, 5), (1, 1), (2, 2)] {
            v.find_next(true);
            assert_eq!(v.caret().map(|c| c.pos), Some(want));
        }
        for want in [(1, 1), (0, 5), (2, 2)] {
            v.find_next(false);
            assert_eq!(v.caret().map(|c| c.pos), Some(want));
        }
        // Nor does a match of part of a character, which selects all of it.
        let mut v = two_way("e\u{301} e\u{301}\n", "\n");
        v.find.query = "e".into();
        for want in [(0, 3), (4, 7), (0, 3)] {
            v.find_next(true);
            assert_eq!(selected(&v), Some((0, (0, want.0), (0, want.1))));
        }
    }

    #[test]
    fn enter_in_the_find_field_goes_through_the_matches_without_editing() {
        let ctx = egui::Context::default();
        let enter = |m| vec![key(Key::Enter, m)];
        let mut v = two_way("ab ab ab\n", "ab ab ab\n");
        frame(&mut v, &ctx, vec![]);
        v.place_caret(0, (0, 0), false);
        v.place_caret(0, (0, 2), true);
        v.open_find();
        frame(&mut v, &ctx, vec![]);
        frame(&mut v, &ctx, vec![]);
        frame(&mut v, &ctx, enter(Modifiers::NONE));
        assert_eq!(selected(&v), Some((0, (0, 3), (0, 5))));
        frame(&mut v, &ctx, enter(Modifiers::NONE));
        assert_eq!(selected(&v), Some((0, (0, 6), (0, 8))));
        frame_with(&mut v, &ctx, enter(Modifiers::SHIFT), Modifiers::SHIFT);
        assert_eq!(selected(&v), Some((0, (0, 3), (0, 5))));
        assert_eq!(lines(&v, 0), ["ab ab ab"]);
    }

    #[test]
    fn replace_takes_the_selected_match_and_goes_on_after_it() {
        let ctx = egui::Context::default();
        let mut v = two_way("aa aa aa\n", "\n");
        frame(&mut v, &ctx, vec![]);
        v.find.query = "a(a)".into();
        v.find.regex = true;
        v.find.replace = "${1}a$1".into();
        v.place_caret(0, (0, 3), false);
        v.place_caret(0, (0, 5), true);
        v.replace_next();
        assert_eq!(lines(&v, 0), ["aa aaa aa"]);
        assert_eq!(selected(&v), Some((0, (0, 7), (0, 9))));
    }

    #[test]
    fn the_selection_or_the_word_at_the_caret_stands_out_in_every_pane() {
        let ctx = egui::Context::default();
        let text = "cat catalog Cat\nconcat cat\n";
        let mut v = two_way(text, text);
        let colors = theme::colors(false);
        // The text drawn on the highlight, one entry for each place it is drawn.
        let marked = |v: &mut TextView| -> Vec<String> {
            let out = frame(v, &ctx, vec![]);
            let mut found = Vec::new();
            for shape in &out.shapes {
                let egui::Shape::Text(t) = &shape.shape else {
                    continue;
                };
                for s in &t.galley.job.sections {
                    if s.format.background == colors.text_occurrence {
                        let range = s.byte_range.start.0..s.byte_range.end.0;
                        found.push(t.galley.job.text[range].to_string());
                    }
                }
            }
            found
        };
        assert_eq!(marked(&mut v), Vec::<String>::new());
        // A caret in a word: that whole word, with its case, in both panes.
        v.place_caret(0, (0, 1), false);
        assert_eq!(marked(&mut v), ["cat"; 4]);
        // At its end too.
        v.place_caret(0, (0, 3), false);
        assert_eq!(marked(&mut v), ["cat"; 4]);
        // A whole word selected, as a double-click does: the others, not the selection.
        v.place_caret(0, (0, 0), false);
        v.place_caret(0, (0, 3), true);
        assert_eq!(marked(&mut v), ["cat"; 3]);
        // Part of a word: wherever it is.
        v.place_caret(0, (0, 4), false);
        v.place_caret(0, (0, 6), true);
        assert_eq!(marked(&mut v), ["ca"; 7]);
        // Spaces, and text over several lines, point out nothing.
        v.place_caret(0, (0, 3), false);
        v.place_caret(0, (0, 4), true);
        assert_eq!(marked(&mut v), Vec::<String>::new());
        v.place_caret(0, (0, 0), false);
        v.place_caret(0, (1, 3), true);
        assert_eq!(marked(&mut v), Vec::<String>::new());
        // Find hits are drawn over it.
        v.place_caret(0, (0, 1), false);
        v.find.open = true;
        v.find.query = "cat".into();
        v.find.match_case = true;
        assert_eq!(marked(&mut v), Vec::<String>::new());
    }

    #[test]
    fn the_match_find_is_on_shows_the_selection_not_the_matches_color() {
        let ctx = egui::Context::default();
        let text = "beta
beta
";
        let mut v = two_way(text, text);
        let colors = theme::colors(false);
        v.find.open = true;
        v.find.query = "beta".into();
        v.find_next(true);
        assert_eq!(
            v.caret().map(|c| (c.pane, c.range())),
            Some((0, ((0, 0), (0, 4))))
        );
        let out = frame(&mut v, &ctx, vec![]);
        // Rows drawn top to bottom, left pane first: which ones are drawn as matches.
        let mut hits = Vec::new();
        for shape in &out.shapes {
            let egui::Shape::Text(t) = &shape.shape else {
                continue;
            };
            if t.galley.job.text == "beta" {
                let hit = t
                    .galley
                    .job
                    .sections
                    .iter()
                    .any(|s| s.format.background == colors.search_match);
                hits.push((t.pos.x, t.pos.y, hit));
            }
        }
        // Not the find field's "beta", above the files.
        let first_row = hits
            .iter()
            .filter(|h| h.2)
            .map(|h| h.1)
            .fold(f32::MAX, f32::min);
        hits.retain(|h| h.1 > first_row - 30.0);
        hits.sort_by(|a, b| a.partial_cmp(b).unwrap());
        // The left pane's first row is the selected match; every other one is a match.
        assert_eq!(hits.len(), 4, "{hits:?}");
        assert!(!hits[0].2, "{hits:?}");
        assert!(hits[1..].iter().all(|h| h.2), "{hits:?}");
    }

    #[test]
    fn a_caret_in_chinese_text_points_out_nothing_but_a_selection_does() {
        let ctx = egui::Context::default();
        let text = "測試資料 測試
";
        let mut v = two_way(text, text);
        let colors = theme::colors(false);
        let marked = |v: &mut TextView| -> Vec<String> {
            let out = frame(v, &ctx, vec![]);
            let mut found = Vec::new();
            for shape in &out.shapes {
                let egui::Shape::Text(t) = &shape.shape else {
                    continue;
                };
                for s in &t.galley.job.sections {
                    if s.format.background == colors.text_occurrence {
                        let range = s.byte_range.start.0..s.byte_range.end.0;
                        found.push(t.galley.job.text[range].to_string());
                    }
                }
            }
            found
        };
        // A click in the text: one character is no word to point out.
        v.place_caret(0, (0, 3), false);
        assert_eq!(marked(&mut v), Vec::<String>::new());
        // What is selected is pointed out, here in the other places it stands.
        v.place_caret(0, (0, 0), false);
        v.place_caret(0, (0, 6), true);
        assert_eq!(marked(&mut v), ["測試"; 3]);
    }

    #[test]
    fn each_stretch_of_a_line_finds_the_first_range_it_starts_in() {
        let cuts = [0, 2, 3, 5, 8, 9];
        // Unsorted, overlapping, empty and past the end, as `any` over all of them would see.
        let ranges = [5..8, 2..5, 3..9, 4..4, 20..30];
        let want: Vec<Option<usize>> = cuts[..cuts.len() - 1]
            .iter()
            .map(|&a| ranges.iter().position(|r| r.contains(&a)))
            .collect();
        assert_eq!(covering(&cuts, ranges.iter()), want);
        assert_eq!(covering(&[], ranges.iter()), []);
    }

    #[test]
    fn a_line_with_very_many_highlights_is_laid_out_quickly() {
        let line = "a ".repeat(4000);
        let ranges: Vec<Range<usize>> = (0..4000).map(|i| 2 * i..2 * i + 1).collect();
        let colors = theme::colors(false);
        let started = std::time::Instant::now();
        for _ in 0..50 {
            let job = TextView::line_job(
                &line,
                None,
                &[],
                &[],
                (&ranges, colors.text_occurrence),
                Color32::TRANSPARENT,
                colors.search_match,
                colors.text,
                &FontId::monospace(12.0),
                4,
                false,
            );
            assert_eq!(job.sections.len(), 8000);
            assert_eq!(job.sections[7998].format.background, colors.text_occurrence);
            assert_eq!(job.sections[7999].format.background, Color32::TRANSPARENT);
        }
        // Searching all ranges at every cut took tens of seconds here in a debug build.
        let took = started.elapsed();
        assert!(took.as_secs() < 10, "{took:?}");
    }

    #[test]
    fn selected_text_columns_and_rows_take_the_theme_selection_color() {
        let ctx = egui::Context::default();
        let mut v = two_way("alpha beta\ngamma\n", "alpha beta\ngamma\n");
        frame(&mut v, &ctx, vec![]);
        let mut colors = theme::colors(false);
        colors.text_selection = Color32::from_rgb(0x80, 0xA0, 0x40);
        // The rectangles filled in the color, at the strength selections are drawn with.
        let filled = |v: &mut TextView, amount: f32| {
            let want = colors.text_selection.gamma_multiply(amount);
            let cfg = Config::default();
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 500.0))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| v.ui(ui, &cfg, &colors));
            });
            out.textures_delta.clear();
            out.shapes
                .iter()
                .filter(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.fill == want))
                .count()
        };
        assert_eq!(filled(&mut v, 0.8), 0);
        v.place_caret(0, (0, 0), false);
        v.place_caret(0, (0, 5), true);
        assert_eq!(filled(&mut v, 0.8), 1);
        v.caret = None;
        v.col_sel = Some(Box::new(ColSel {
            pane: 0,
            anchor: (0, 0),
            head: (1, 3),
        }));
        assert_eq!(filled(&mut v, 0.8), 2);
        v.col_sel = None;
        v.cursor_row = Some(1);
        v.sel_anchor = Some(0);
        assert_eq!(filled(&mut v, 0.7), 2);
    }

    #[test]
    fn escape_closes_a_menu_the_find_bar_the_selection_and_the_caret_one_at_a_time() {
        let ctx = egui::Context::default();
        let esc = || key(Key::Escape, Modifiers::NONE);
        let mut v = two_way("alpha beta\n", "alpha beta\n");
        frame(&mut v, &ctx, vec![]);
        v.place_caret(0, (0, 0), false);
        v.place_caret(0, (0, 5), true);
        v.find.open = true;
        frame(&mut v, &ctx, vec![]);
        // An open menu takes Escape for itself.
        egui::Popup::open_id(&ctx, egui::Id::unique("menu"));
        frame(&mut v, &ctx, vec![esc()]);
        assert!(v.find.open);
        assert!(v.caret().is_some_and(|c| c.has_selection()));
        egui::Popup::close_all(&ctx);
        // Then the find bar.
        frame(&mut v, &ctx, vec![esc()]);
        assert!(!v.find.open);
        assert!(v.caret().is_some_and(|c| c.has_selection()));
        // Then the selection: the caret stays where it was.
        assert!(v.handles_escape());
        frame(&mut v, &ctx, vec![esc()]);
        let c = v.caret().unwrap();
        assert!(!c.has_selection());
        assert_eq!(c.pos, (0, 5));
        // Then the caret, and the next Escape is the tab's.
        frame(&mut v, &ctx, vec![esc()]);
        assert!(v.caret().is_none());
        assert!(!v.handles_escape());
        // A column selection goes the same way.
        v.find.open = true;
        v.col_sel = Some(Box::new(ColSel {
            pane: 0,
            anchor: (0, 0),
            head: (0, 3),
        }));
        frame(&mut v, &ctx, vec![esc()]);
        assert!(!v.find.open);
        assert!(v.col_sel.is_some());
        frame(&mut v, &ctx, vec![esc()]);
        assert!(v.col_sel.is_none());
    }

    #[test]
    fn enter_keeps_the_indentation_up_to_the_caret() {
        let ctx = egui::Context::default();
        let enter = || key(Key::Enter, Modifiers::NONE);
        let mut v = two_way("x\n", "    if a {\n\t\tb\n");
        frame(&mut v, &ctx, vec![]);
        // Spaces, from the end of the line.
        v.place_caret(1, (0, 10), false);
        frame(&mut v, &ctx, vec![enter(), egui::Event::Text("c".into())]);
        assert_eq!(lines(&v, 1), ["    if a {", "    c", "\t\tb"]);
        // Tabs, and a caret inside the indentation keeps only what is before it.
        v.place_caret(1, (2, 1), false);
        frame(&mut v, &ctx, vec![enter()]);
        assert_eq!(lines(&v, 1), ["    if a {", "    c", "\t", "\t\tb"]);
        assert_eq!(v.caret().map(|c| c.pos), Some((3, 1)));
        // A selection is replaced by the line break, indented like its first line.
        v.place_caret(1, (0, 4), false);
        v.place_caret(1, (0, 10), true);
        frame(&mut v, &ctx, vec![enter()]);
        assert_eq!(lines(&v, 1)[..2], ["    ", "    "]);
        // One undo step brings the selected text back.
        v.undo();
        assert_eq!(lines(&v, 1)[0], "    if a {");
    }

    #[test]
    fn duplicate_and_move_lines_take_the_caret_selection_or_the_selected_rows() {
        let ctx = egui::Context::default();
        let mut v = two_way("a\nb\nc\nd\n", "a\nb\nc\nd\n");
        frame(&mut v, &ctx, vec![]);
        // The caret's line, with the caret on the copy.
        v.place_caret(1, (1, 1), false);
        v.duplicate_lines();
        assert_eq!(lines(&v, 1), ["a", "b", "b", "c", "d"]);
        assert_eq!(v.caret().map(|c| c.pos), Some((2, 1)));
        v.undo();
        assert_eq!(lines(&v, 1), ["a", "b", "c", "d"]);
        // A selection to the start of a line leaves that line out, and moves with its lines.
        v.place_caret(1, (1, 0), false);
        v.place_caret(1, (3, 0), true);
        v.move_lines(true);
        assert_eq!(lines(&v, 1), ["b", "c", "a", "d"]);
        let c = v.caret().unwrap();
        assert_eq!((c.anchor, c.pos), ((0, 0), (2, 0)));
        // At the top nothing changes, and there is nothing to undo for it.
        let steps = v.undo.len();
        v.move_lines(true);
        assert_eq!(lines(&v, 1), ["b", "c", "a", "d"]);
        assert_eq!(v.undo.len(), steps);
        v.move_lines(false);
        v.move_lines(false);
        assert_eq!(lines(&v, 1), ["a", "d", "b", "c"]);
        // At the bottom, the selection ends at the end of the file.
        assert_eq!(v.caret().map(|c| c.range()), Some(((2, 0), (3, 1))));
        // Duplicating a selection selects the copy.
        v.duplicate_lines();
        assert_eq!(lines(&v, 1), ["a", "d", "b", "c", "b", "c"]);
        assert_eq!(v.caret().map(|c| c.range()), Some(((4, 0), (5, 1))));
        // Without a caret: the active pane's lines in the selected rows.
        v.caret = None;
        v.panes[0].doc.lines = ["1", "2", "3"].map(String::from).to_vec();
        v.rediff();
        v.active_pane = 0;
        v.sel_anchor = Some(0);
        v.cursor_row = Some(v.diff.row_of_line(0, 1));
        v.move_lines(false);
        assert_eq!(lines(&v, 0), ["3", "1", "2"]);
        assert_eq!(v.cursor_row, Some(v.diff.row_of_line(0, 2)));
        assert_eq!(v.sel_anchor, Some(v.diff.row_of_line(0, 1)));
        // A read-only side says so and keeps its lines.
        v.panes[0].doc.read_only = true;
        v.duplicate_lines();
        assert_eq!(lines(&v, 0), ["3", "1", "2"]);
        assert_eq!(v.status, v.read_only_message(0));
    }

    /// Puts carets at `at` in pane `pane`, the last one primary.
    fn put_carets(v: &mut TextView, pane: usize, at: &[(edit::Pos, edit::Pos)]) {
        let n = at.len();
        let list = at
            .iter()
            .enumerate()
            .map(|(i, &(anchor, pos))| {
                let c = Caret {
                    pane,
                    pos,
                    anchor,
                    want: None,
                };
                (c, i + 1 == n)
            })
            .collect();
        v.set_carets(list);
    }

    /// The carets in text order, as (anchor, pos).
    fn caret_spots(v: &TextView) -> Vec<(edit::Pos, edit::Pos)> {
        let mut c: Vec<_> = v.carets().iter().map(|c| (c.anchor, c.pos)).collect();
        c.sort();
        c
    }

    #[test]
    fn typing_after_escape_from_several_carets_is_its_own_undo_step() {
        let ctx = egui::Context::default();
        let mut v = two_way("x\n", "a\nb\n");
        frame(&mut v, &ctx, vec![]);
        put_carets(&mut v, 1, &[((0, 1), (0, 1)), ((1, 1), (1, 1))]);
        let text = |t: &str| egui::Event::Text(t.into());
        frame(&mut v, &ctx, vec![text("x"), text("y")]);
        assert_eq!(lines(&v, 1), ["axy", "bxy"]);
        v.caret_key_pressed(Key::Escape, Modifiers::NONE);
        assert_eq!(v.carets().len(), 1);
        frame(&mut v, &ctx, vec![text("z")]);
        assert_eq!(lines(&v, 1), ["axy", "bxyz"]);
        v.undo();
        assert_eq!(lines(&v, 1), ["axy", "bxy"]);
    }

    #[test]
    fn overlapping_multi_caret_deletions_use_the_original_text_and_undo_once() {
        for mac in [false, true] {
            let modifiers = if mac { Modifiers::ALT } else { Modifiers::CTRL };
            for (key, spots, expected) in [
                (
                    Key::Backspace,
                    vec![((0, 2), (0, 2)), ((0, 4), (0, 4))],
                    "o world",
                ),
                (
                    Key::Delete,
                    vec![((0, 1), (0, 1)), ((0, 3), (0, 3))],
                    "h world",
                ),
                (
                    Key::Backspace,
                    vec![((0, 1), (0, 3)), ((0, 4), (0, 4))],
                    "o world",
                ),
            ] {
                let mut v = two_way("untouched\n", "hello world\n");
                put_carets(&mut v, 1, &spots);
                let original = caret_spots(&v);
                v.caret_key_pressed_on(mac, key, modifiers);
                assert_eq!(lines(&v, 1), [expected]);
                assert_eq!(v.carets().len(), 1, "overlapping ranges collapse together");
                let after = caret_spots(&v);
                assert_eq!(lines(&v, 0), ["untouched"]);
                assert_eq!(v.undo.len(), 1);
                v.undo();
                assert_eq!(lines(&v, 1), ["hello world"]);
                assert_eq!(caret_spots(&v), original);
                v.redo();
                assert_eq!(lines(&v, 1), [expected]);
                assert_eq!(caret_spots(&v), after);
            }
        }
        // Newline joins, grapheme clusters, and non-overlapping positions on one line.
        for (text, spots, key, expected) in [
            (
                "a\nb\nc\n",
                vec![((1, 0), (1, 0)), ((2, 0), (2, 0))],
                Key::Backspace,
                vec!["abc"],
            ),
            (
                "é漢😀\n",
                vec![((0, 2), (0, 2)), ((0, 5), (0, 5))],
                Key::Backspace,
                vec!["😀"],
            ),
            (
                "abcd\n",
                vec![((0, 0), (0, 0)), ((0, 2), (0, 2))],
                Key::Delete,
                vec!["bd"],
            ),
        ] {
            let mut v = two_way("x\n", text);
            put_carets(&mut v, 1, &spots);
            v.caret_key_pressed_on(false, key, Modifiers::NONE);
            assert_eq!(lines(&v, 1), expected);
            v.undo();
            assert_eq!(v.panes[1].doc.text(), text);
            v.redo();
            assert_eq!(lines(&v, 1), expected);
        }
    }

    #[test]
    fn multi_caret_cuts_copy_original_lines_once_and_preserve_the_rest() {
        for (spots, expected, copied) in [
            (
                vec![((0, 1), (0, 1)), ((0, 2), (0, 2))],
                vec!["def", "ghi"],
                "abc\n",
            ),
            (
                vec![((0, 0), (0, 0)), ((0, 1), (0, 1)), ((0, 2), (0, 2))],
                vec!["def", "ghi"],
                "abc\n",
            ),
            (
                vec![((1, 1), (1, 1)), ((2, 1), (2, 1))],
                vec!["abc"],
                "def\nghi\n",
            ),
            (
                vec![((0, 1), (0, 1)), ((2, 1), (2, 1))],
                vec!["def"],
                "abc\nghi\n",
            ),
            (
                vec![((0, 1), (0, 2)), ((0, 3), (0, 3))],
                vec!["def", "ghi"],
                "b\nabc",
            ),
            (
                vec![((0, 0), (0, 0)), ((1, 0), (1, 0)), ((2, 0), (2, 0))],
                vec![""],
                "abc\ndef\nghi\n",
            ),
        ] {
            for read_only in [false, true] {
                let ctx = egui::Context::default();
                let mut v = two_way("untouched\n", "abc\ndef\nghi\n");
                put_carets(&mut v, 1, &spots);
                let original = caret_spots(&v);
                v.panes[1].doc.read_only = read_only;
                let output = frame(&mut v, &ctx, vec![egui::Event::Cut]);
                assert!(output
                    .platform_output
                    .commands
                    .contains(&egui::OutputCommand::CopyText(copied.into())));
                assert_eq!(lines(&v, 0), ["untouched"]);
                if read_only {
                    assert_eq!(lines(&v, 1), ["abc", "def", "ghi"]);
                    assert_eq!(caret_spots(&v), original);
                    assert!(v.undo.is_empty());
                } else {
                    assert_eq!(lines(&v, 1), expected);
                    assert_eq!(v.undo.len(), 1);
                    let after = caret_spots(&v);
                    v.undo();
                    assert_eq!(lines(&v, 1), ["abc", "def", "ghi"]);
                    assert_eq!(caret_spots(&v), original);
                    v.redo();
                    assert_eq!(lines(&v, 1), expected);
                    assert_eq!(caret_spots(&v), after);
                }
            }
        }
    }

    #[test]
    fn carets_merge_where_they_meet_and_follow_edits_before_them() {
        let k = |a: edit::Pos, p: edit::Pos| Caret {
            pane: 0,
            pos: p,
            anchor: a,
            want: None,
        };
        let mut list = vec![
            (k((0, 5), (0, 5)), false),
            (k((0, 1), (0, 3)), true),
            (k((0, 3), (0, 3)), false),
            (k((1, 0), (1, 2)), false),
            (k((1, 2), (1, 4)), false),
            (k((0, 1), (0, 1)), false),
        ];
        merge_carets(&mut list);
        let got: Vec<_> = list.iter().map(|(c, p)| (c.anchor, c.pos, *p)).collect();
        // A bare caret inside or at the end of a selection joins it, with the primary mark;
        // two selections that only touch stay apart.
        assert_eq!(
            got,
            [
                ((0, 1), (0, 3), true),
                ((0, 5), (0, 5), false),
                ((1, 0), (1, 2), false),
                ((1, 2), (1, 4), false),
            ]
        );
        let after: Vec<String> = ["xy", "ab", "aXcd"].map(String::from).to_vec();
        // An edit before it on its line: the text after it says where it is now.
        assert_eq!(shift_past_edit(&after, 3, (2, 2), "cd"), (2, 2));
        // A line added above.
        assert_eq!(shift_past_edit(&after, 2, (1, 1), "cd"), (2, 2));
        assert_eq!(shift_past_edit(&after, 3, (0, 9), ""), (0, 2));
    }

    #[test]
    fn typing_deleting_and_moving_at_several_carets_is_one_step_each() {
        let ctx = egui::Context::default();
        let text = |t: &str| egui::Event::Text(t.into());
        let k = |key| super::tests::key(key, Modifiers::NONE);
        let mut v = two_way("x\n", "alpha\nbeta\ngamma\n");
        frame(&mut v, &ctx, vec![]);
        put_carets(
            &mut v,
            1,
            &[((0, 0), (0, 0)), ((1, 0), (1, 0)), ((2, 0), (2, 0))],
        );
        frame(&mut v, &ctx, vec![text("-"), text("-")]);
        assert_eq!(lines(&v, 1), ["--alpha", "--beta", "--gamma"]);
        assert_eq!(v.carets().len(), 3);
        // Typing joins one undo step, which puts the carets back.
        v.undo();
        assert_eq!(lines(&v, 1), ["alpha", "beta", "gamma"]);
        assert_eq!(
            caret_spots(&v),
            [((0, 0), (0, 0)), ((1, 0), (1, 0)), ((2, 0), (2, 0))]
        );
        v.redo();
        assert_eq!(lines(&v, 1), ["--alpha", "--beta", "--gamma"]);
        assert_eq!(
            caret_spots(&v),
            [((0, 2), (0, 2)), ((1, 2), (1, 2)), ((2, 2), (2, 2))]
        );
        // Backspace, End and Enter with each caret's own indentation.
        frame(&mut v, &ctx, vec![k(Key::Backspace)]);
        assert_eq!(lines(&v, 1), ["-alpha", "-beta", "-gamma"]);
        frame(&mut v, &ctx, vec![k(Key::End), text("!")]);
        assert_eq!(lines(&v, 1), ["-alpha!", "-beta!", "-gamma!"]);
        // Up from the first line goes to its start, so two carets meet there and merge.
        frame(&mut v, &ctx, vec![k(Key::ArrowUp)]);
        assert_eq!(v.carets().len(), 3);
        assert_eq!(v.carets().iter().filter(|c| c.pos == (0, 0)).count(), 1);
        frame(&mut v, &ctx, vec![k(Key::ArrowUp)]);
        assert_eq!(v.carets().len(), 2, "two reach the top and merge");
        // Escape goes back to the primary caret; the next one removes it.
        frame(&mut v, &ctx, vec![k(Key::Escape)]);
        assert_eq!(v.carets().len(), 1);
        frame(&mut v, &ctx, vec![k(Key::Escape)]);
        assert!(v.caret().is_none());

        // Several carets on one line, with characters of several bytes.
        let mut v = two_way("x\n", "é漢😀\n");
        frame(&mut v, &ctx, vec![]);
        put_carets(
            &mut v,
            1,
            &[((0, 2), (0, 2)), ((0, 5), (0, 5)), ((0, 9), (0, 9))],
        );
        frame(&mut v, &ctx, vec![text("|")]);
        assert_eq!(lines(&v, 1), ["é|漢|😀|"]);
        frame(&mut v, &ctx, vec![k(Key::Backspace), k(Key::Backspace)]);
        assert_eq!(lines(&v, 1), [""]);
        assert_eq!(v.carets().len(), 1, "all at the start, merged");
    }

    #[test]
    fn several_carets_paste_one_line_each_copy_in_order_and_indent_once() {
        let ctx = egui::Context::default();
        let mut v = two_way("x\n", "a\nb\nc\n");
        frame(&mut v, &ctx, vec![]);
        put_carets(
            &mut v,
            1,
            &[((0, 1), (0, 1)), ((1, 1), (1, 1)), ((2, 1), (2, 1))],
        );
        // As many lines as carets: one each.
        frame(&mut v, &ctx, vec![egui::Event::Paste("1\n2\n3".into())]);
        assert_eq!(lines(&v, 1), ["a1", "b2", "c3"]);
        // Otherwise the whole text at each, as one undo step.
        frame(&mut v, &ctx, vec![egui::Event::Paste("z".into())]);
        assert_eq!(lines(&v, 1), ["a1z", "b2z", "c3z"]);
        v.undo();
        assert_eq!(lines(&v, 1), ["a1", "b2", "c3"]);
        // Copy: the selections one per line, in text order.
        put_carets(&mut v, 1, &[((2, 0), (2, 1)), ((0, 0), (0, 2))]);
        let copied = |out: egui::FullOutput, want: &str| {
            assert!(
                out.platform_output
                    .commands
                    .contains(&egui::OutputCommand::CopyText(want.into())),
                "{:?}",
                out.platform_output.commands
            );
        };
        copied(frame(&mut v, &ctx, vec![egui::Event::Copy]), "a1\nc");
        // Without selections, each caret's whole line.
        put_carets(&mut v, 1, &[((0, 0), (0, 0)), ((2, 0), (2, 0))]);
        copied(frame(&mut v, &ctx, vec![egui::Event::Copy]), "a1\nc3\n");
        // Tab with two carets on one line indents it once; Shift+Tab takes it back.
        put_carets(
            &mut v,
            1,
            &[((1, 0), (1, 0)), ((1, 1), (1, 1)), ((0, 0), (0, 2))],
        );
        frame(&mut v, &ctx, vec![key(Key::Tab, Modifiers::NONE)]);
        assert_eq!(lines(&v, 1), ["    a1", "    b2", "c3"]);
        frame(&mut v, &ctx, vec![key(Key::Tab, Modifiers::SHIFT)]);
        assert_eq!(lines(&v, 1), ["a1", "b2", "c3"]);
        // Duplicate and move act on each caret's lines, as runs.
        put_carets(&mut v, 1, &[((0, 0), (0, 0)), ((2, 1), (2, 1))]);
        v.duplicate_lines();
        assert_eq!(lines(&v, 1), ["a1", "a1", "b2", "c3", "c3"]);
        assert_eq!(caret_spots(&v), [((1, 0), (1, 0)), ((4, 1), (4, 1))]);
        v.move_lines(false);
        assert_eq!(
            lines(&v, 1),
            ["a1", "a1", "b2", "c3", "c3"],
            "the last can't move: none do"
        );
        put_carets(&mut v, 1, &[((2, 0), (2, 0)), ((4, 0), (4, 0))]);
        v.move_lines(true);
        assert_eq!(lines(&v, 1), ["a1", "b2", "a1", "c3", "c3"]);
        assert_eq!(caret_spots(&v), [((1, 0), (1, 0)), ((3, 0), (3, 0))]);
    }

    #[test]
    fn carets_move_with_lines_copied_in_and_a_read_only_side_refuses_them_all() {
        let ctx = egui::Context::default();
        let mut v = two_way("new\na\nb\n", "a\nb\n");
        frame(&mut v, &ctx, vec![]);
        put_carets(&mut v, 1, &[((0, 1), (0, 1)), ((1, 1), (1, 1))]);
        v.copy_block(0, 0, 1);
        assert_eq!(lines(&v, 1), ["new", "a", "b"]);
        assert_eq!(caret_spots(&v), [((1, 1), (1, 1)), ((2, 1), (2, 1))]);
        // Ctrl+Alt+Down (⌘⌥ on macOS) adds a caret below the last, at its column.
        let add = Modifiers::ALT.plus(Modifiers::COMMAND);
        frame(&mut v, &ctx, vec![key(Key::ArrowUp, add)]);
        assert_eq!(caret_spots(&v)[0], ((0, 1), (0, 1)));
        assert_eq!(v.carets().len(), 3);
        v.panes[1].doc.read_only = true;
        frame(&mut v, &ctx, vec![egui::Event::Text("x".into())]);
        assert_eq!(lines(&v, 1), ["new", "a", "b"]);
        assert_eq!(v.status, v.read_only_message(1));
        assert_eq!(v.carets().len(), 3, "the carets stay");
    }

    #[test]
    fn ctrl_click_adds_and_removes_carets_in_both_layouts() {
        for layout in [TextLayout::Compact, TextLayout::Aligned] {
            let ctx = egui::Context::default();
            crate::ui::fonts::setup(&ctx, "en");
            let mut v = two_way("one\ntwo\nthree\n", "one\nextra\ntwo\nthree\n");
            v.text_layout = layout;
            frame(&mut v, &ctx, vec![]);
            frame(&mut v, &ctx, vec![]);
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            let click = |v: &mut TextView, p: egui::Pos2, m: Modifiers| {
                let down = vec![egui::Event::PointerMoved(p), button(p, true)];
                frame_with(v, &ctx, down, m);
                frame_with(v, &ctx, vec![button(p, false)], m);
                // Apart from the next click, so it does not count as a double-click.
                for _ in 0..3 {
                    frame(v, &ctx, vec![]);
                }
            };
            let mut ys = std::collections::HashMap::new();
            for y in (90..300).step_by(2) {
                click(&mut v, pos2(650.0, y as f32), Modifiers::NONE);
                if let Some(c) = v.caret().filter(|c| c.pane == 1) {
                    ys.entry(c.pos.0).or_insert(y as f32 + 2.0);
                }
            }
            let name = format!("{layout:?}");
            let at = |l: usize| pos2(650.0, ys[&l]);
            click(&mut v, at(0), Modifiers::NONE);
            click(&mut v, at(1), Modifiers::COMMAND);
            click(&mut v, at(3), Modifiers::COMMAND);
            let lines_of_carets: Vec<usize> = caret_spots(&v).iter().map(|c| c.1 .0).collect();
            assert_eq!(lines_of_carets, [0, 1, 3], "{name}");
            assert_eq!(
                v.caret().map(|c| c.pos.0),
                Some(3),
                "{name}: the last added leads"
            );
            // Ctrl+click on a caret removes it.
            click(&mut v, at(1), Modifiers::COMMAND);
            let lines_of_carets: Vec<usize> = caret_spots(&v).iter().map(|c| c.1 .0).collect();
            assert_eq!(lines_of_carets, [0, 3], "{name}");
            // Typing goes in at both, as one undo step.
            frame(&mut v, &ctx, vec![key(Key::Home, Modifiers::NONE)]);
            frame(&mut v, &ctx, vec![egui::Event::Text("#".into())]);
            assert_eq!(lines(&v, 1), ["#one", "extra", "two", "#three"], "{name}");
            v.undo();
            assert_eq!(lines(&v, 1), ["one", "extra", "two", "three"], "{name}");
            // A plain click goes back to one caret.
            click(&mut v, at(2), Modifiers::NONE);
            assert_eq!(v.carets().len(), 1, "{name}");
        }
    }

    #[test]
    fn a_slow_comparison_waits_while_typing_goes_on_and_never_longer() {
        let ctx = egui::Context::default();
        let text = |t: &str| egui::Event::Text(t.into());
        let mut v = two_way("a\nb\n", "a\nb\n");
        frame(&mut v, &ctx, vec![]);
        v.place_caret(1, (0, 1), false);
        let slow = |v: &mut TextView| v.rediff_ms = 100.0;
        // Typing in a line: the text changes at once, the comparison waits.
        slow(&mut v);
        frame(&mut v, &ctx, vec![text("x")]);
        frame(&mut v, &ctx, vec![text("y")]);
        assert_eq!(lines(&v, 1), ["axy", "b"]);
        assert!(v.rediff_due.is_some());
        assert!(v.diff.blocks.is_empty(), "not compared yet");
        // A pause in typing compares.
        for _ in 0..3 {
            frame(&mut v, &ctx, vec![]);
        }
        assert!(v.rediff_due.is_none());
        assert_eq!(v.diff.blocks.len(), 1);
        // So does any other key, before it acts,
        slow(&mut v);
        frame(&mut v, &ctx, vec![text("z")]);
        assert!(v.rediff_due.is_some());
        frame(&mut v, &ctx, vec![key(Key::ArrowLeft, Modifiers::NONE)]);
        assert!(v.rediff_due.is_none());
        // and any command, which the app runs after settling the comparison.
        slow(&mut v);
        frame(&mut v, &ctx, vec![text("w")]);
        assert!(v.rediff_due.is_some());
        v.settle_diff();
        assert!(v.rediff_due.is_none());
        assert_eq!(lines(&v, 1), ["axywz", "b"]);
        // A new line always compares at once; the undo steps are those of typing as before:
        // the new line, "w", then "xyz" typed in one go.
        slow(&mut v);
        frame(&mut v, &ctx, vec![key(Key::Enter, Modifiers::NONE)]);
        assert!(v.rediff_due.is_none());
        v.undo();
        v.undo();
        assert_eq!(lines(&v, 1), ["axyz", "b"]);
        v.undo();
        assert_eq!(lines(&v, 1), ["a", "b"]);
    }

    /// Editing latency on large files, run by hand in a release build:
    /// `cargo test --release --bin oxidemerge editing_latency -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn editing_latency() {
        for (lines_n, every) in [(10_000, 20), (50_000, 20), (50_000, 2), (200_000, 50)] {
            let a: String = (0..lines_n)
                .map(|i| format!("    let value_{i} = compute({i}, \"text\");\n"))
                .collect();
            let b: String = (0..lines_n)
                .map(|i| {
                    if i % every == 0 {
                        format!("    let value_{i} = changed({i});\n")
                    } else {
                        format!("    let value_{i} = compute({i}, \"text\");\n")
                    }
                })
                .collect();
            let ctx = egui::Context::default();
            let mut v = two_way(&a, &b);
            frame(&mut v, &ctx, vec![]);
            let time = |v: &mut TextView, events: Vec<egui::Event>, n: usize| {
                let mut ts = Vec::new();
                for _ in 0..n {
                    let t = std::time::Instant::now();
                    frame(v, &ctx, events.clone());
                    ts.push(t.elapsed().as_secs_f64() * 1000.0);
                }
                ts.sort_by(f64::total_cmp);
                (ts[ts.len() / 2], ts[ts.len() - 1])
            };
            let idle = time(&mut v, vec![], 10);
            let mid = lines_n / 2;
            v.place_caret(1, (mid, 8), false);
            frame(&mut v, &ctx, vec![]);
            // The first keystroke takes an undo snapshot; the next ones join it.
            let first = time(&mut v, vec![egui::Event::Text("x".into())], 1);
            let typing = time(&mut v, vec![egui::Event::Text("x".into())], 20);
            let enter = time(&mut v, vec![key(Key::Enter, Modifiers::NONE)], 5);
            let select = time(&mut v, vec![key(Key::ArrowDown, Modifiers::SHIFT)], 20);
            let t = std::time::Instant::now();
            v.rediff();
            let rediff = t.elapsed().as_secs_f64() * 1000.0;
            println!(
                "{lines_n} lines, 1 in {every} changed ({} blocks): idle frame {:.1} ms, first key {:.1}, typing {:.1} (max {:.1}), Enter {:.1} (max {:.1}), Shift+Down {:.1} (max {:.1}), rediff {rediff:.1}",
                v.diff.blocks.len(), idle.0, first.0, typing.0, typing.1, enter.0, enter.1, select.0, select.1
            );
        }
    }

    #[test]
    fn a_click_or_drag_at_the_bottom_edge_never_jumps_the_view() {
        let text: String = (0..300).map(|i| format!("line {i}\n")).collect();
        let mut v = two_way(&text, &format!("x\n{text}"));
        let ctx = egui::Context::default();
        crate::ui::fonts::setup(&ctx, "en");
        frame(&mut v, &ctx, vec![]);
        frame(&mut v, &ctx, vec![]);
        let button = |p: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        // Clicking the lowest lines puts the caret there and leaves the view alone.
        let mut lowest = None;
        for y in (300..500).rev().step_by(4) {
            let p = pos2(200.0, y as f32);
            frame(
                &mut v,
                &ctx,
                vec![egui::Event::PointerMoved(p), button(p, true)],
            );
            frame(&mut v, &ctx, vec![button(p, false)]);
            for _ in 0..4 {
                frame(&mut v, &ctx, vec![]);
            }
            if v.caret().is_some() {
                lowest = Some(p);
                break;
            }
        }
        assert!(lowest.is_some(), "no line found to click");
        assert_eq!(v.scroll, 0.0);
        // Dragging past the bottom scrolls a little each frame, with the selection's end at
        // the bottom edge.
        frame(&mut v, &ctx, vec![]);
        frame(&mut v, &ctx, vec![]);
        let from = pos2(200.0, 160.0);
        frame(
            &mut v,
            &ctx,
            vec![egui::Event::PointerMoved(from), button(from, true)],
        );
        for y in [200.0, 300.0, 400.0, 495.0] {
            frame(
                &mut v,
                &ctx,
                vec![egui::Event::PointerMoved(pos2(200.0, y))],
            );
        }
        let mut last = v.scroll;
        for _ in 0..12 {
            frame(&mut v, &ctx, vec![]);
            let step = v.scroll - last;
            assert!((0.0..2.0).contains(&step), "the view jumped {step} lines");
            last = v.scroll;
            let end = v.caret().map(|c| c.pos.0).unwrap_or(0) as f32;
            assert!(
                end >= v.scroll + 10.0,
                "end {end} left the bottom (top {})",
                v.scroll
            );
        }
        assert!(v.scroll > 10.0);
        frame(&mut v, &ctx, vec![button(pos2(200.0, 495.0), false)]);
        for _ in 0..4 {
            frame(&mut v, &ctx, vec![]);
        }
        assert_eq!(v.scroll, last, "the view moved after the drag");
    }

    #[test]
    fn a_blank_side_waiting_for_a_paste_says_so_until_text_is_pasted_into_it() {
        let painted = |out: &egui::FullOutput, key: &'static str| {
            let text = trf(key, &[("key", widgets::key_text("Ctrl+V"))]);
            out.shapes.iter().any(
                |shape| matches!(&shape.shape, egui::Shape::Text(t) if t.galley.job.text == text),
            )
        };
        let any_hint = |out: &egui::FullOutput| {
            painted(out, "text.paste_here") || painted(out, "text.click_to_paste")
        };
        let waiting = || {
            let left = TextDoc::from_text(None, "one\ntwo\n");
            TextView::new(vec![left, TextDoc::from_text(None, "")], &Config::default())
        };
        let ctx = egui::Context::default();
        crate::ui::fonts::setup(&ctx, "en");

        // Only the pane named waits for a paste: a plain new compare shows no placeholder.
        let mut v = waiting();
        assert!(!any_hint(&frame(&mut v, &ctx, Vec::new())));
        v.await_paste(1);
        assert_eq!(v.active_pane, 1);
        assert_eq!(v.caret().map(|c| (c.pane, c.pos)), Some((1, (0, 0))));
        assert!(painted(&frame(&mut v, &ctx, Vec::new()), "text.paste_here"));

        // Pasted at the caret, the text replaces the blank document whole: no empty last line
        // is left over to differ from the other side.
        let paste = vec![egui::Event::Paste("one\nTWO\n".into())];
        let out = frame(&mut v, &ctx, paste);
        assert_eq!(v.panes[0].doc.lines, ["one", "two"]);
        assert_eq!(v.panes[1].doc.lines, ["one", "TWO"]);
        assert!(v.panes[1].doc.final_newline);
        assert_eq!(v.diff.blocks.len(), 1);
        assert!(!any_hint(&out));
        // Emptied again, it asks for a text again.
        v.undo();
        assert!(painted(&frame(&mut v, &ctx, Vec::new()), "text.paste_here"));

        // The caret also takes typing straight away.
        let mut v = waiting();
        v.await_paste(1);
        frame(&mut v, &ctx, vec![egui::Event::Text("x".into())]);
        assert_eq!(v.panes[1].doc.lines, ["x"]);
        assert_eq!(v.panes[0].doc.lines, ["one", "two"]);

        // With the other side active, it says to click it first; a click below its last line
        // makes it the active side again, with its caret.
        let mut v = waiting();
        v.await_paste(1);
        v.active_pane = 0;
        v.caret = None;
        assert!(painted(
            &frame(&mut v, &ctx, Vec::new()),
            "text.click_to_paste"
        ));
        // The hint is drawn below the blank side's only line: clicking it is clicking there.
        let at = ctx
            .read_response(v.id.with(("paste_hint", 1)))
            .expect("the hint is laid out")
            .rect
            .center();
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(
            &mut v,
            &ctx,
            vec![egui::Event::PointerMoved(at), button(true)],
        );
        frame(&mut v, &ctx, vec![button(false)]);
        assert_eq!(v.active_pane, 1);
        assert_eq!(v.caret().map(|c| c.pane), Some(1));
        assert!(painted(&frame(&mut v, &ctx, Vec::new()), "text.paste_here"));
    }

    #[test]
    fn a_finished_formatted_job_waiting_to_be_collected_is_not_busy() {
        let doc = || TextDoc::from_text(None, "same");
        let mut view = TextView::new(vec![doc(), doc()], &Config::default());
        view.formatted_active = true;
        view.formatted.job = Some((
            FormattedKey::of(&[], &view.opts),
            super::super::analysis::Task::start(|_, _| anyhow::bail!("done")),
        ));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while view
            .formatted
            .job
            .as_ref()
            .is_some_and(|(_, t)| t.running())
        {
            assert!(std::time::Instant::now() < deadline, "the job finishes");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        // As in a tab that is not shown, nothing has collected it yet.
        assert!(view.formatted.job.is_some());
        assert_ne!(view.outcome(), Outcome::Busy);
    }

    #[test]
    fn a_pdf_without_a_text_layer_is_a_note_not_an_error() {
        let doc = || TextDoc::from_text(None, "same");
        let mut view = TextView::new(vec![doc(), doc()], &Config::default());
        view.formatted_active = true;
        let why = "PDF page 1 contains an image but no extractable text";
        view.formatted.view = Some((FormattedKey::of(&[], &view.opts), Err(why.into())));
        view.formatted.no_text = true;
        assert_ne!(view.outcome(), Outcome::Error);
        assert_eq!(view.status_line(), why);
        view.formatted.no_text = false;
        assert_eq!(view.outcome(), Outcome::Error);
    }

    #[test]
    fn a_click_below_the_text_of_the_other_side_keeps_keys_and_caret_together() {
        let left = TextDoc::from_text(None, "one\ntwo\n");
        let right = TextDoc::from_text(None, "three\n");
        let mut v = TextView::new(vec![left, right], &Config::default());
        let ctx = egui::Context::default();
        crate::ui::fonts::setup(&ctx, "en");
        frame(&mut v, &ctx, Vec::new());
        v.place_caret(0, (0, 1), false);
        // The frames are 900 by 500 points (see frame_with): the middle of the right half is
        // below the one line of the right side, whatever the toolbar above it.
        let at = pos2(900.0 * 0.75, 500.0 * 0.6);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(
            &mut v,
            &ctx,
            vec![egui::Event::PointerMoved(at), button(true)],
        );
        frame(&mut v, &ctx, vec![button(false)]);
        assert_eq!(v.active_pane, 0);
        assert_eq!(v.caret().map(|c| (c.pane, c.pos)), Some((0, (0, 1))));
    }

    /// Runs one frame of the side-by-side view with `events`.
    #[test]
    fn reverting_formatted_settings_discards_the_superseded_job() {
        let mut session = FormattedSession::default();
        let key = FormattedKey::of(&[], &DiffOptions::default());
        let other = FormattedKey::of(&["other.pdf".into()], &DiffOptions::default());
        session.view = Some((key.clone(), Err("cached result".into())));
        session.job = Some((
            other.clone(),
            super::super::analysis::Task::start(|_, _| anyhow::bail!("superseded result")),
        ));
        session.discard_stale_job(&other);
        assert!(session.job.is_some());
        session.discard_stale_job(&key);
        assert!(session.job.is_none());
        assert_eq!(session.view.as_ref().unwrap().0.files, key.files);
    }

    #[test]
    fn a_tree_being_made_or_failed_does_not_count_the_text_lines() {
        let doc = |t: &str| TextDoc::from_text(None, t);
        let mut view = TextView::new(vec![doc("<a>1</a>"), doc("<a>2</a>")], &Config::default());
        assert_eq!(view.outcome(), Outcome::Different);
        view.tree_mode = true;
        view.tree_active = true;
        // The first result is still being made: nothing to count yet, and the view is busy.
        view.tree.job = Some((
            0,
            String::new(),
            super::super::analysis::Task::start(|cancel, _| {
                while !cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                anyhow::bail!("test job")
            }),
        ));
        assert_eq!(view.diff_position(), (None, 0));
        assert_eq!(view.outcome(), Outcome::Busy);
        assert_eq!(view.status_line(), tr("analysis.progress"));
        assert!(!view.difference_navigation_available());
        // It could not be made: an error, not identical files.
        view.tree.job = None;
        view.tree.cache = Some((0, String::new(), Err("not well-formed".to_string())));
        assert_eq!(view.outcome(), Outcome::Error);
        assert!(view.status_line().contains("not well-formed"));
        assert!(!view.difference_navigation_available());
        // Back in the Text view, the lines count again.
        view.tree_mode = false;
        view.tree_active = false;
        assert_eq!(view.outcome(), Outcome::Different);
        assert!(view.difference_navigation_available());
    }

    #[test]
    fn a_formatted_extraction_error_takes_precedence_over_the_text_result() {
        let doc = || TextDoc::from_text(None, "same");
        let mut view = TextView::new(vec![doc(), doc()], &Config::default());
        view.formatted.view = Some((
            FormattedKey::of(&[], &view.opts),
            Err("PDF page has no extractable text".to_string()),
        ));
        assert_eq!(view.outcome(), Outcome::Identical);
        view.formatted_active = true;
        assert_eq!(view.outcome(), Outcome::Error);
        assert!(view
            .status_line()
            .contains("PDF page has no extractable text"));
        // A job still at work, until it is dropped.
        view.formatted.job = Some((
            FormattedKey::of(&[], &view.opts),
            super::super::analysis::Task::start(|cancel, _| {
                while !cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                anyhow::bail!("test job")
            }),
        ));
        assert_eq!(view.outcome(), Outcome::Busy);
        assert!(!view.difference_navigation_available());
        assert_eq!(view.status_line(), tr("analysis.progress"));
        view.formatted_active = false;
        assert!(view.difference_navigation_available());
        assert_eq!(view.outcome(), Outcome::Identical);
    }

    fn frame(v: &mut TextView, ctx: &egui::Context, events: Vec<egui::Event>) -> egui::FullOutput {
        frame_with(v, ctx, events, Modifiers::NONE)
    }

    /// Runs one frame with `modifiers` held.
    fn frame_with(
        v: &mut TextView,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        modifiers: Modifiers,
    ) -> egui::FullOutput {
        let (cfg, colors) = (Config::default(), theme::colors(false));
        let mut events = events;
        events.insert(0, egui::Event::ModifiersChanged(modifiers));
        thread_local!(static CLOCK: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) });
        // Frames are 0.15 s apart: clicks a frame apart make a double-click, three apart do not.
        let time = CLOCK.with(|c| {
            c.set(c.get() + 0.15);
            c.get()
        });
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 500.0))),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| v.ui(ui, &cfg, &colors));
        });
        out.textures_delta.clear();
        out
    }

    fn key(key: Key, modifiers: Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    /// The text of the line at the top of pane `p` as it is scrolled now.
    fn top_text(v: &TextView, p: usize) -> Option<String> {
        let VLine::Row(r, _) = *v.layout.lines.get(v.scroll as usize)? else {
            return None;
        };
        let l = v.diff.rows[r].line(p)?;
        Some(v.panes[p].doc.lines[l].clone())
    }

    #[test]
    fn the_view_and_the_caret_keep_their_text_when_rows_above_them_change() {
        let ctx = egui::Context::default();
        let body: String = (0..200).map(|i| format!("line {i}\n")).collect();
        let mut v = two_way(&format!("extra 1\nextra 2\nextra 3\n{body}"), &body);
        frame(&mut v, &ctx, vec![]);
        assert_eq!(v.diff.blocks.len(), 1, "the three extra lines");
        v.scroll = 120.0;
        frame(&mut v, &ctx, vec![]);
        let top = top_text(&v, 1).unwrap();
        // A caret with a selection in the right side, in view, below the copied lines.
        v.place_caret(1, (125, 2), false);
        v.place_caret(1, (126, 4), true);
        v.scroll = 120.0;
        frame(&mut v, &ctx, vec![]);
        let selected = v.caret_text();

        // Copying the block adds three rows of text to the right side above both.
        v.copy_block(0, 0, 1);
        frame(&mut v, &ctx, vec![]);
        assert_eq!(lines(&v, 1)[..3], ["extra 1", "extra 2", "extra 3"]);
        assert_eq!(
            top_text(&v, 1).as_ref(),
            Some(&top),
            "the same text at the top"
        );
        let c = v.caret().unwrap();
        assert_eq!(
            (c.pos, c.anchor),
            ((129, 4), (128, 2)),
            "moved with its lines"
        );
        assert_eq!(v.caret_text(), selected);

        // Undo takes them out again: the view, the caret and the selection go back with them.
        v.undo();
        frame(&mut v, &ctx, vec![]);
        assert_eq!(top_text(&v, 1).as_ref(), Some(&top));
        let c = v.caret().unwrap();
        assert_eq!((c.pos, c.anchor), ((126, 4), (125, 2)));
        assert_eq!(v.caret_text(), selected);
        v.redo();
        frame(&mut v, &ctx, vec![]);
        assert_eq!(v.caret().unwrap().pos, (129, 4));

        // Without a caret, the cursor row keeps to its line.
        v.caret = None;
        v.cursor_row = Some(v.diff.row_of_line(1, 160));
        v.undo();
        frame(&mut v, &ctx, vec![]);
        let row = v.cursor_row.unwrap();
        assert_eq!(v.diff.rows[row].line(1), Some(157));
        assert_eq!(lines(&v, 1)[157], "line 157");
    }

    /// The display line where pane `p`'s line `l` starts.
    fn display_line_of(v: &TextView, p: usize, l: usize) -> usize {
        v.layout.row_line[v.diff.row_of_line(p, l)]
    }

    #[test]
    fn the_view_keeps_its_text_with_folded_and_wrapped_lines() {
        let ctx = egui::Context::default();
        // Folded: unchanged lines between two differences are collapsed.
        let body: String = (0..300).map(|i| format!("line {i}\n")).collect();
        // A difference every 20 lines, so that the folded view is longer than the window.
        let changed: String = (0..300)
            .map(|i| match i % 20 {
                10 => format!("line {i} changed\n"),
                _ => format!("line {i}\n"),
            })
            .collect();
        let mut v = two_way(&format!("extra 1\nextra 2\nextra 3\n{body}"), &changed);
        v.set_collapse(true);
        frame(&mut v, &ctx, vec![]);
        assert!(v.layout.lines.iter().any(|l| matches!(l, VLine::Fold(..))));
        v.scroll = display_line_of(&v, 1, 149) as f32;
        frame(&mut v, &ctx, vec![]);
        assert_eq!(top_text(&v, 1).as_deref(), Some("line 149"));
        v.place_caret(1, (150, 4), false);
        v.scroll = display_line_of(&v, 1, 149) as f32;
        frame(&mut v, &ctx, vec![]);
        v.copy_block(0, 0, 1);
        frame(&mut v, &ctx, vec![]);
        assert_eq!(lines(&v, 1)[..3], ["extra 1", "extra 2", "extra 3"]);
        assert_eq!(top_text(&v, 1).as_deref(), Some("line 149"), "folded");
        assert_eq!(v.caret().map(|c| c.pos), Some((153, 4)));
        // Copying moves on to the next difference; back to where the test looks.
        v.scroll_anim = None;
        v.scroll = display_line_of(&v, 1, 152) as f32;
        frame(&mut v, &ctx, vec![]);
        v.undo();
        for _ in 0..6 {
            frame(&mut v, &ctx, vec![]);
        }
        assert_eq!(
            top_text(&v, 1).as_deref(),
            Some("line 149"),
            "folded, undone"
        );

        // Wrapped: the view stays on the same display line of a long line.
        let long = |i: usize| format!("{i:03} {}", "word ".repeat(60));
        let body: String = (0..120).map(|i| long(i) + "\n").collect();
        let mut v = two_way(&format!("extra 1\nextra 2\nextra 3\n{body}"), &body);
        v.wrap = true;
        frame(&mut v, &ctx, vec![]);
        frame(&mut v, &ctx, vec![]);
        let first = display_line_of(&v, 1, 80);
        assert!(display_line_of(&v, 1, 81) > first + 1, "line 80 wraps");
        v.scroll = (first + 1) as f32 + 0.25;
        frame(&mut v, &ctx, vec![]);
        v.copy_block(0, 0, 1);
        frame(&mut v, &ctx, vec![]);
        assert_eq!(
            v.scroll,
            (display_line_of(&v, 1, 83) + 1) as f32 + 0.25,
            "wrapped"
        );
    }

    #[test]
    fn a_caret_moving_past_the_edge_scrolls_one_line_at_a_time() {
        let ctx = egui::Context::default();
        let body: String = (0..300).map(|i| format!("line {i}\n")).collect();
        let mut v = two_way(&body, &body);
        frame(&mut v, &ctx, vec![]);
        v.place_caret(1, (0, 0), false);
        frame(&mut v, &ctx, vec![]);
        let mut last = v.scroll;
        let mut moved = 0;
        for _ in 0..80 {
            frame(&mut v, &ctx, vec![key(Key::ArrowDown, Modifiers::NONE)]);
            let step = v.scroll - last;
            assert!(
                (0.0..=1.001).contains(&step),
                "scrolled {step} lines at once"
            );
            moved += (step > 0.0) as usize;
            last = v.scroll;
        }
        assert!(moved > 20, "the view followed the caret");
        // Typing a new line at the bottom edge scrolls one line too.
        let before = v.scroll;
        frame(&mut v, &ctx, vec![key(Key::Enter, Modifiers::NONE)]);
        assert!(v.scroll - before <= 1.001, "{} -> {}", before, v.scroll);
        // A jump far away still centres the caret's line a third of the way down.
        frame(&mut v, &ctx, vec![key(Key::End, Modifiers::COMMAND)]);
        for _ in 0..4 {
            frame(&mut v, &ctx, vec![]);
        }
        assert!(v.scroll > 200.0, "{}", v.scroll);
    }

    #[test]
    fn word_keys_move_select_and_delete_by_word() {
        let ctx = egui::Context::default();
        let mut v = two_way("x\n", "let foo_bar = x.len();\nnext\n");
        frame(&mut v, &ctx, vec![]);
        // Option on macOS, Ctrl (which egui also reports as the command key) elsewhere.
        let word = if MAC {
            Modifiers::ALT
        } else {
            Modifiers::CTRL.plus(Modifiers::COMMAND)
        };
        let shift_word = word.plus(Modifiers::SHIFT);
        let press = |v: &mut TextView, k: Key, m: Modifiers| frame(v, &ctx, vec![key(k, m)]);
        v.place_caret(1, (0, 0), false);
        press(&mut v, Key::ArrowRight, word);
        assert_eq!(v.caret().unwrap().pos, (0, 3));
        press(&mut v, Key::ArrowRight, word);
        assert_eq!(v.caret().unwrap().pos, (0, 11));
        press(&mut v, Key::ArrowLeft, word);
        assert_eq!(v.caret().unwrap().pos, (0, 4));
        // With Shift the selection grows by words, and shrinks back.
        press(&mut v, Key::ArrowRight, shift_word);
        press(&mut v, Key::ArrowRight, shift_word);
        assert_eq!(v.caret_text().as_deref(), Some("foo_bar ="));
        press(&mut v, Key::ArrowLeft, shift_word);
        assert_eq!(v.caret_text().as_deref(), Some("foo_bar "));
        // A word key deletes the selection first.
        press(&mut v, Key::Backspace, word);
        assert_eq!(lines(&v, 1)[0], "let = x.len();");
        v.undo();
        assert_eq!(lines(&v, 1)[0], "let foo_bar = x.len();");
        // Backspace and Delete by word, each one undo step.
        v.place_caret(1, (0, 15), false);
        press(&mut v, Key::Backspace, word);
        assert_eq!(lines(&v, 1)[0], "let foo_bar = .len();");
        press(&mut v, Key::Delete, word);
        assert_eq!(lines(&v, 1)[0], "let foo_bar = len();");
        v.undo();
        assert_eq!(lines(&v, 1)[0], "let foo_bar = .len();");
        v.undo();
        assert_eq!(lines(&v, 1)[0], "let foo_bar = x.len();");
        // At a line end the word move goes to the next line, and Delete by word joins it.
        v.place_caret(1, (0, 22), false);
        press(&mut v, Key::ArrowRight, word);
        assert_eq!(v.caret().unwrap().pos, (1, 0));
        // The plain keys still move one character.
        press(&mut v, Key::ArrowRight, Modifiers::NONE);
        assert_eq!(v.caret().unwrap().pos, (1, 1));
        assert_eq!(lines(&v, 0), ["x"], "the other side is untouched");

        // A read-only side moves by word but does not change.
        v.panes[0].doc.read_only = true;
        v.place_caret(0, (0, 1), false);
        press(&mut v, Key::Backspace, word);
        assert_eq!(lines(&v, 0), ["x"]);
        press(&mut v, Key::ArrowLeft, word);
        assert_eq!(v.caret().unwrap().pos, (0, 0));
    }

    #[test]
    fn cut_and_delete_remove_the_selected_rows() {
        let ctx = egui::Context::default();
        let mut v = two_way("a\nb\nc\nd\n", "a\nb\nc\nd\n");
        frame(&mut v, &ctx, vec![]);
        v.active_pane = 1;
        v.sel_anchor = Some(1);
        v.cursor_row = Some(2);
        let out = frame(&mut v, &ctx, vec![egui::Event::Cut]);
        assert!(out
            .platform_output
            .commands
            .contains(&egui::OutputCommand::CopyText("b\nc\n".into())));
        assert_eq!(lines(&v, 1), ["a", "d"]);
        assert_eq!(lines(&v, 0), ["a", "b", "c", "d"], "only the active pane");
        v.undo();
        assert_eq!(lines(&v, 1), ["a", "b", "c", "d"]);

        // Delete needs a selection: on the cursor row alone it does nothing.
        v.sel_anchor = None;
        v.cursor_row = Some(0);
        frame(&mut v, &ctx, vec![key(Key::Delete, Modifiers::NONE)]);
        assert_eq!(lines(&v, 1), ["a", "b", "c", "d"]);
        v.sel_anchor = Some(0);
        v.cursor_row = Some(1);
        frame(&mut v, &ctx, vec![key(Key::Backspace, Modifiers::NONE)]);
        assert_eq!(lines(&v, 1), ["c", "d"]);
    }

    #[test]
    fn column_selections_copy_type_delete_and_paste() {
        let ctx = egui::Context::default();
        let mut v = two_way("let a = 1;\nlet b = 2;\nx\n", "let a = 1;\nlet b = 2;\nx\n");
        frame(&mut v, &ctx, vec![]);
        let sel = |a, b| {
            Some(Box::new(ColSel {
                pane: 1,
                anchor: a,
                head: b,
            }))
        };
        v.col_sel = sel((2, 6), (0, 4));
        let out = frame(&mut v, &ctx, vec![egui::Event::Copy]);
        assert!(out
            .platform_output
            .commands
            .contains(&egui::OutputCommand::CopyText("a \nb \n".into())));
        // Typing replaces the columns on every row and leaves a caret after the text.
        frame(&mut v, &ctx, vec![egui::Event::Text("v".into())]);
        assert_eq!(lines(&v, 1), ["let v= 1;", "let v= 2;", "x   v"]);
        assert_eq!(v.col().map(|s| (s.rows(), s.cols())), Some(((0, 2), 5..5)));
        frame(&mut v, &ctx, vec![egui::Event::Text(" ".into())]);
        assert_eq!(lines(&v, 1), ["let v = 1;", "let v = 2;", "x   v "]);
        // Backspace at a caret removes a column on each row.
        frame(&mut v, &ctx, vec![key(Key::Backspace, Modifiers::NONE)]);
        frame(&mut v, &ctx, vec![key(Key::Backspace, Modifiers::NONE)]);
        assert_eq!(lines(&v, 1), ["let = 1;", "let = 2;", "x   "]);
        // Each action is one undo step.
        v.undo();
        assert_eq!(lines(&v, 1), ["let v= 1;", "let v= 2;", "x   v"]);
        // A pasted block goes row by row.
        v.col_sel = sel((0, 0), (1, 3));
        frame(
            &mut v,
            &ctx,
            vec![egui::Event::Paste("var\nconst\n".into())],
        );
        assert_eq!(lines(&v, 1), ["var v= 1;", "const v= 2;", "x   v"]);
        // Cut copies the columns and removes them; Escape ends the selection.
        v.col_sel = sel((0, 0), (1, 4));
        let out = frame(&mut v, &ctx, vec![egui::Event::Cut]);
        assert!(out
            .platform_output
            .commands
            .contains(&egui::OutputCommand::CopyText("var \ncons".into())));
        assert_eq!(lines(&v, 1), ["v= 1;", "t v= 2;", "x   v"]);
        frame(&mut v, &ctx, vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(v.col_sel.is_none());
        assert_eq!(
            lines(&v, 0),
            ["let a = 1;", "let b = 2;", "x"],
            "only its pane"
        );
    }

    #[test]
    fn alt_dragging_selects_columns() {
        let ctx = egui::Context::default();
        let text = "abcdefgh\nabcdefgh\nabcdefgh\n";
        let mut v = two_way(text, text);
        crate::ui::fonts::setup(&ctx, "en");
        frame(&mut v, &ctx, vec![]);
        let button = |pos, pressed, modifiers| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        // Find the heights of the first and third rows of the left pane by clicking.
        let mut at = [None; 3];
        for y in (0..500).step_by(3) {
            let p = pos2(120.0, y as f32);
            frame(
                &mut v,
                &ctx,
                vec![
                    egui::Event::PointerMoved(p),
                    button(p, true, Modifiers::NONE),
                ],
            );
            frame(&mut v, &ctx, vec![button(p, false, Modifiers::NONE)]);
            if let Some(r) = v.cursor_row.filter(|&r| r < 3 && v.active_pane == 0) {
                at[r].get_or_insert(p.y);
            }
            v.cursor_row = None;
        }
        let (Some(y0), Some(y2)) = (at[0], at[2]) else {
            panic!("rows not found: {at:?}");
        };
        let (from, to) = (pos2(120.0, y0 + 2.0), pos2(170.0, y2 + 2.0));
        frame_with(
            &mut v,
            &ctx,
            vec![
                egui::Event::PointerMoved(from),
                button(from, true, Modifiers::ALT),
            ],
            Modifiers::ALT,
        );
        for k in 1..=4 {
            let p = from + (to - from) * (k as f32 / 4.0);
            frame_with(
                &mut v,
                &ctx,
                vec![egui::Event::PointerMoved(p)],
                Modifiers::ALT,
            );
        }
        frame_with(
            &mut v,
            &ctx,
            vec![button(to, false, Modifiers::ALT)],
            Modifiers::ALT,
        );
        let s = v.col().expect("a column selection");
        assert_eq!((s.pane, s.rows()), (0, (0, 2)));
        assert!(!s.cols().is_empty(), "{s:?}");
        assert!(v.selection().is_none(), "no row selection with it");
        // A plain click ends it.
        frame(
            &mut v,
            &ctx,
            vec![
                egui::Event::PointerMoved(from),
                button(from, true, Modifiers::NONE),
            ],
        );
        frame(&mut v, &ctx, vec![button(from, false, Modifiers::NONE)]);
        assert!(v.col_sel.is_none());
    }

    #[test]
    fn block_and_column_edits_keep_line_endings_and_bom_on_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("crlf.txt");
        std::fs::write(&path, b"\xEF\xBB\xBFone\r\ntwo\r\nthree\r\n").unwrap();
        let left = TextDoc::from_text(None, "one\ntwo\nthree\n");
        let right = text::load_doc(&path, None).unwrap();
        let mut v = TextView::new(vec![left, right], &Config::default());
        // A paste over a selection across lines, then a column insert.
        v.place_caret(1, (0, 0), false);
        v.place_caret(1, (1, 3), true);
        v.caret_insert("ONE\nTWO\nnew");
        v.col_sel = Some(Box::new(ColSel {
            pane: 1,
            anchor: (0, 0),
            head: (3, 0),
        }));
        v.col_replace(&["> ".to_string()]);
        assert_eq!(lines(&v, 1), ["> ONE", "> TWO", "> new", "> three"]);
        v.save_pane(1).unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"\xEF\xBB\xBF> ONE\r\n> TWO\r\n> new\r\n> three\r\n"
        );
        // Two undo steps bring back the exact text.
        v.undo();
        v.undo();
        assert_eq!(lines(&v, 1), ["one", "two", "three"]);
    }

    #[test]
    fn edits_in_a_large_file_stay_quick() {
        let text: String = (0..100_000)
            .map(|i| format!("line {i} of the file\n"))
            .collect();
        let mut v = two_way(&text, &text.replace("line 50000 ", "LINE 50000 "));
        let start = std::time::Instant::now();
        v.col_sel = Some(Box::new(ColSel {
            pane: 1,
            anchor: (10, 0),
            head: (20, 0),
        }));
        for ch in ["a", "b", "c"] {
            v.col_replace(&[ch.to_string()]);
        }
        // Typing at the caret: three keys, Enter and a paste of two lines.
        v.place_caret(1, (30, 0), false);
        for ch in ["x", "y", "z"] {
            v.caret_insert(ch);
        }
        v.caret_newline();
        v.caret_insert("p\nq");
        let took = start.elapsed();
        eprintln!("8 edits of a 100,000-line file: {took:?}");
        assert!(lines(&v, 1)[10].starts_with("abcline 10"));
        assert_eq!(lines(&v, 1)[30..33], ["xyz", "p", "qline 30 of the file"]);
        assert!(took < std::time::Duration::from_secs(20), "{took:?}");
    }

    #[test]
    fn copies_selected_lines_and_undoes() {
        let mut v = two_way("a\nb\nc\nd\n", "a\nB\nC\nd\n");
        v.cursor_row = Some(0);
        assert_eq!(v.selected_text(0).as_deref(), Some("a"));
        v.sel_anchor = Some(0);
        v.cursor_row = Some(1);
        assert_eq!(v.selection(), Some((0, 1)));
        assert_eq!(v.selected_text(1).as_deref(), Some("a\nB\n"));

        // copy only the first changed line of the block to the right
        let row_b = v.diff.row_of_line(0, 1);
        v.sel_anchor = Some(row_b);
        v.cursor_row = Some(v.diff.row_of_line(0, 0));
        v.copy_current(true);
        assert_eq!(lines(&v, 1), ["a", "b", "C", "d"]);
        assert!(v.panes[1].doc.modified && v.selection().is_none());

        v.undo();
        assert_eq!(lines(&v, 1), ["a", "B", "C", "d"]);
        v.redo();
        assert_eq!(lines(&v, 1), ["a", "b", "C", "d"]);

        // copying into a pane with no lines in those rows inserts them
        let mut v = two_way("a\nnew\nb\n", "a\nb\n");
        let r = v.diff.row_of_line(0, 1);
        v.copy_rows(r, r, 0, 1);
        assert_eq!(lines(&v, 1), ["a", "new", "b"]);
        assert_eq!(v.outcome(), Outcome::Identical);
    }

    #[test]
    fn merges_three_way_and_replaces_in_the_active_pane() {
        let base = "one\ntwo\nthree\nfour\n";
        let docs = vec![
            TextDoc::from_text(None, "one\nTWO\nthree\nfour\n"),
            TextDoc::from_text(None, base),
            TextDoc::from_text(None, "one\ntwo\nthree\nFOUR\n"),
        ];
        let mut v = TextView::new(docs, &Config::default());
        v.auto_merge();
        assert_eq!(lines(&v, 1), ["one", "TWO", "three", "FOUR"]);
        assert_eq!(v.diff.conflicts(), 0);

        v.active_pane = 1;
        v.find.query = "t(\\w+)".into();
        v.find.regex = true;
        v.find.replace = "T$1".into();
        v.replace_everywhere();
        assert_eq!(lines(&v, 1), ["one", "TWO", "Three", "FOUR"]);
        v.find.match_case = true;
        v.find.query = "one".into();
        v.find.regex = false;
        v.find.replace = "1".into();
        v.cursor_row = None;
        v.replace_next();
        assert_eq!(v.cursor_row, Some(0));
        v.replace_next();
        assert_eq!(lines(&v, 1), ["1", "TWO", "Three", "FOUR"]);
        v.panes[0].doc.read_only = true;
        v.active_pane = 0;
        v.find.query = "TWO".into();
        v.replace_everywhere();
        assert_eq!(lines(&v, 0)[1], "TWO");
    }

    #[test]
    fn merges_into_the_output_file_like_git_mergetool() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, text: &str| {
            let p = dir.path().join(name);
            std::fs::write(&p, text).unwrap();
            p
        };
        let local = file("local", "a\nLOCAL\nc\nd\n");
        let base = file("base", "a\nb\nc\nd\n");
        let remote = file("remote", "a\nb\nc\nREMOTE\n");
        let merged = file("merged", "<<<<<<< conflict markers from git\n");
        let mut docs: Vec<TextDoc> = [&local, &base, &remote]
            .iter()
            .map(|p| text::load_doc(p, None).unwrap())
            .collect();
        redirect_output(&mut docs, &merged);
        let mut v = TextView::new(docs, &Config::default());
        assert!(v.panes[1].doc.modified);
        v.auto_merge();
        v.save_modified().unwrap();
        assert_eq!(
            std::fs::read_to_string(&merged).unwrap(),
            "a\nLOCAL\nc\nREMOTE\n"
        );
        assert_eq!(std::fs::read_to_string(&base).unwrap(), "a\nb\nc\nd\n");
        assert!(!v.is_modified());

        // two files: the right one is the result, even when nothing was changed
        let docs = vec![
            text::load_doc(&local, None).unwrap(),
            text::load_doc(&remote, None).unwrap(),
        ];
        let out = dir.path().join("out");
        let mut docs = docs;
        redirect_output(&mut docs, &out);
        let mut v = TextView::new(docs, &Config::default());
        v.save_modified().unwrap();
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "a\nb\nc\nREMOTE\n");
    }

    #[test]
    fn folds_unchanged_runs_around_differences() {
        let a: String = (0..20).map(|i| format!("line {i}\n")).collect();
        let b = a.replace("line 9\n", "changed\n");
        let docs = vec![TextDoc::from_text(None, &a), TextDoc::from_text(None, &b)];
        let mut v = TextView::new(docs, &Config::default());
        let folds = |v: &TextView| {
            v.layout
                .lines
                .iter()
                .filter(|l| matches!(l, VLine::Fold(..)))
                .count()
        };
        v.collapse = true;
        v.ensure_layout(0, 4);
        assert_eq!(folds(&v), 2);
        assert_eq!(v.layout.row_line.len(), v.diff.rows.len());
        assert_eq!(v.layout.lines[0], VLine::Fold(0, 6));
        v.reveal_row(2, 0, 4);
        assert_eq!(folds(&v), 1);
        assert_eq!(v.layout.lines[2], VLine::Row(2, 0));
    }

    #[test]
    fn stops_waiting_for_a_highlighter_that_died() {
        let cfg = Config::default();
        let docs = vec![
            text::TextDoc::from_text(Some("a.rs".into()), "fn main() {}\n"),
            text::TextDoc::from_text(Some("b.rs".into()), ""),
        ];
        let mut v = TextView::new(docs, &cfg);
        let (tx, rx) = std::sync::mpsc::channel();
        drop(tx);
        let p = &mut v.panes[0];
        (p.hl_rx, p.hl_dirty, p.hl_dark, p.hl_limit) =
            (Some(rx), false, cfg.dark_mode, cfg.highlight_limit_mb);
        p.hl_style = syntax::style_key(cfg.dark_mode);
        v.poll_highlight(&cfg);
        assert!(v.panes[0].hl_rx.is_none() && v.panes[0].hl.is_none());
    }

    #[test]
    fn handles_files_changed_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.txt"), dir.path().join("b.txt"));
        touch(&a, "one\ntwo\n", 100);
        touch(&b, "one\nTWO\n", 100);
        let docs = [&a, &b].map(|p| text::load_doc(p, None).unwrap()).to_vec();
        let mut v = TextView::new(docs, &Config::default());

        // Unmodified pane: reloaded silently.
        touch(&a, "one\nthree\n", 50);
        v.check_disk();
        assert_eq!(v.panes[0].doc.lines, ["one", "three"]);
        assert!(v.disk_changed.is_empty());

        // Pane with edits: reported, then reloaded on request; undo brings the edits back.
        v.push_undo();
        v.panes[0].doc.lines[1] = "edited".into();
        v.mark_changed(&[0]);
        touch(&a, "one\nfour\n", 10);
        v.check_disk();
        assert_eq!(v.disk_changed, [0]);
        assert_eq!(v.panes[0].doc.lines[1], "edited");
        v.reload_changed();
        assert_eq!(v.panes[0].doc.lines, ["one", "four"]);
        assert!(!v.panes[0].doc.modified);
        v.undo();
        assert_eq!(v.panes[0].doc.lines[1], "edited");
        assert!(v.panes[0].doc.modified);
    }

    #[test]
    fn undo_after_save_marks_pane_modified() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.txt"), dir.path().join("b.txt"));
        touch(&a, "one\n", 100);
        touch(&b, "two\n", 100);
        let docs = [&a, &b].map(|p| text::load_doc(p, None).unwrap()).to_vec();
        let mut v = TextView::new(docs, &Config::default());
        v.push_undo();
        v.panes[0].doc.lines[0] = "edited".into();
        v.mark_changed(&[0]);
        v.save_pane(0).unwrap();
        assert!(!v.panes[0].doc.modified);
        v.undo();
        assert!(
            v.panes[0].doc.modified,
            "disk has the edit, the pane does not"
        );
        v.redo();
        assert!(!v.panes[0].doc.modified, "back to the saved text");
    }

    /// The differences of `v`, as a fresh comparison of the same documents would find them.
    fn diff_state(v: &TextView) -> String {
        format!("{:?}{:?}", v.diff.rows, v.diff.blocks)
    }

    fn fresh_diff_state(v: &TextView) -> String {
        let docs = v.panes.iter().map(|p| p.doc.clone()).collect();
        diff_state(&TextView::new(docs, &Config::default()))
    }

    #[test]
    fn copying_left_advances_and_refreshes_pending_edit_markers() {
        let mut v = two_way("old\nanchor\nleft\nend\n", "new\nanchor\nright\nend\n");
        v.place_caret(1, (3, 3), false);
        v.rediff_ms = 100.0;
        v.caret_insert("!");
        assert!(v.rediff_due.is_some());
        assert!(v.panes[1].edited.is_empty());

        v.select_block(0);
        v.copy_current(false);

        assert_eq!(lines(&v, 0), ["new", "anchor", "left", "end"]);
        assert_eq!(v.cursor_row, Some(2));
        assert_eq!(v.scroll_to, Some(2));
        assert_eq!(v.panes[0].edited, HashSet::from([0]));
        assert_eq!(v.panes[1].edited, HashSet::from([3]));
    }

    #[test]
    fn typing_pastes_hunk_copies_and_merges_undo_and_redo_one_step_at_a_time() {
        let docs = [
            "a\nleft 1\nb\nleft 2\nc\nd\ne\n",
            "a\nbase 1\nb\nbase 2\nc\nd\ne\n",
            "a\nright 1\nb\nright 2\nc\nd\ne\n",
        ]
        .map(|t| TextDoc::from_text(None, t))
        .to_vec();
        let mut v = TextView::new(docs, &Config::default());
        let sides = |v: &TextView| (lines(v, 0).join("|"), lines(v, 2).join("|"));
        let outside = sides(&v);
        let mut states = vec![lines(&v, 1).join("|")];
        let mut step = |v: &mut TextView, f: &dyn Fn(&mut TextView)| {
            f(v);
            states.push(lines(v, 1).join("|"));
        };
        // typing in a line is one step, however many keys
        step(&mut v, &|v| {
            v.place_caret(1, (6, 1), false);
            for ch in ["x", "y", "z"] {
                v.caret_insert(ch);
            }
        });
        // a paste right after typing is a step of its own
        step(&mut v, &|v| v.caret_paste("P"));
        step(&mut v, &|v| v.caret_insert("q"));
        // a hunk copied from the left, then the next one taken from both sides
        step(&mut v, &|v| {
            let b = v.significant().next().unwrap();
            v.copy_block(b, 0, 1)
        });
        step(&mut v, &|v| {
            let b = v.diff.blocks.iter().position(|b| b.ranges[1].contains(&3));
            v.select_block(b.unwrap());
            v.take_both(true);
        });
        // typing again after the merge starts a new step
        step(&mut v, &|v| {
            v.place_caret(1, (0, 0), false);
            v.caret_insert("!");
            v.caret_insert("!");
        });
        assert_eq!(
            states,
            [
                "a|base 1|b|base 2|c|d|e",
                "a|base 1|b|base 2|c|d|exyz",
                "a|base 1|b|base 2|c|d|exyzP",
                "a|base 1|b|base 2|c|d|exyzPq",
                "a|left 1|b|base 2|c|d|exyzPq",
                "a|left 1|b|left 2|right 2|c|d|exyzPq",
                "!!a|left 1|b|left 2|right 2|c|d|exyzPq",
            ]
        );
        for want in states.iter().rev().skip(1) {
            v.undo();
            assert_eq!(lines(&v, 1).join("|"), *want);
            assert_eq!(sides(&v), outside, "undo never touches the other panes");
            assert_eq!(diff_state(&v), fresh_diff_state(&v));
        }
        assert!(!v.can_undo());
        assert!(!v.panes[1].doc.modified, "back to the text as loaded");
        for want in states.iter().skip(1) {
            v.redo();
            assert_eq!(lines(&v, 1).join("|"), *want);
            assert_eq!(sides(&v), outside);
            assert_eq!(diff_state(&v), fresh_diff_state(&v));
            assert!(v.panes[1].doc.modified);
        }
        assert!(!v.can_redo());
    }

    #[test]
    fn redo_is_dropped_only_by_a_new_edit() {
        let mut v = two_way("one\n", "two\n");
        v.copy_all(0, 1);
        v.undo();
        assert!(v.can_redo());
        // no change: copying what is already there, a caret move, a delete at the start
        v.copy_rows(0, 0, 1, 1);
        v.place_caret(1, (0, 0), false);
        v.caret_delete(false, false);
        v.caret_paste("");
        assert!(v.can_redo(), "nothing was edited");
        v.panes[0].doc.read_only = true;
        v.copy_all(1, 0);
        v.place_caret(0, (0, 0), false);
        v.caret_insert("x");
        assert_eq!(lines(&v, 0), ["one"]);
        assert!(v.can_redo(), "a read-only pane takes no edit");
        v.place_caret(1, (0, 0), false);
        v.caret_insert("x");
        assert!(!v.can_redo());
        assert_eq!(lines(&v, 1), ["xtwo"]);
    }

    #[test]
    fn a_save_ends_the_typing_step_so_that_undo_stops_at_the_saved_text() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.txt"), dir.path().join("b.txt"));
        touch(&a, "one\n", 100);
        touch(&b, "two\n", 100);
        let docs = [&a, &b].map(|p| text::load_doc(p, None).unwrap()).to_vec();
        let mut v = TextView::new(docs, &Config::default());
        v.place_caret(1, (0, 3), false);
        v.caret_insert("a");
        v.caret_insert("b");
        v.save_pane(1).unwrap();
        v.caret_insert("c");
        assert!(v.panes[1].doc.modified);
        v.undo();
        assert_eq!(lines(&v, 1), ["twoab"]);
        assert!(!v.panes[1].doc.modified, "the text is the saved one");
        v.undo();
        assert_eq!(lines(&v, 1), ["two"]);
        assert!(v.panes[1].doc.modified, "the file has the typing");
        v.redo();
        assert!(!v.panes[1].doc.modified);
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "twoab\n");
    }

    #[test]
    fn save_pane_flags_saved_so_the_app_can_repack_its_archive_but_save_pane_as_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.txt"), dir.path().join("b.txt"));
        touch(&a, "one\n", 100);
        touch(&b, "two\n", 100);
        let docs = [&a, &b].map(|p| text::load_doc(p, None).unwrap()).to_vec();
        let mut v = TextView::new(docs, &Config::default());
        v.place_caret(1, (0, 3), false);
        v.caret_insert("a");

        // However it is called (`Cmd::Save`, or a button like the merge view's own "Save
        // result", which calls it directly), `save_pane` must flag that a save happened, so
        // the app can repack the archive this tab was opened from, if any (see
        // `App::refresh_saved_folders`). `save_pane_as` writes to a path the user picked
        // instead, unrelated to any extraction this tab may have come from, so it does not
        // set the flag (it needs a file dialog, so it is not exercised here).
        assert!(!v.saved);
        v.save_pane(1).unwrap();
        assert!(v.saved);
    }

    /// Text read from a notebook can be saved as a text file, which it can then be edited as,
    /// but not over the notebook or any other file read by converting it.
    #[test]
    fn text_read_from_a_notebook_saves_as_a_text_file_only() {
        let dir = tempfile::tempdir().unwrap();
        let (nb, b) = (dir.path().join("a.ipynb"), dir.path().join("b.txt"));
        let notebook = r#"{"cells":[{"cell_type":"code","source":["print(1)\n"],"metadata":{},"outputs":[],"execution_count":null}],"metadata":{},"nbformat":4,"nbformat_minor":5}"#;
        std::fs::write(&nb, notebook).unwrap();
        touch(&b, "two\n", 100);
        let cfg = Config::default();
        let read = crate::core::unpacker::load_doc(&nb, &cfg.comparison_options(), None).unwrap();
        assert!(read.compare_only);
        let docs = vec![read, text::load_doc(&b, None).unwrap()];
        let mut v = TextView::new(docs, &cfg);

        let other = dir.path().join("c.ipynb");
        assert!(v.save_pane_to(0, &nb).is_err());
        assert!(v.save_pane_to(0, &other).is_err());
        // Nor once documents are no longer read as text: the file still is one.
        v.opts.extract_documents = false;
        assert!(v.save_pane_to(0, &other).is_err());
        v.opts.extract_documents = true;
        assert!(!other.exists());
        assert_eq!(std::fs::read_to_string(&nb).unwrap(), notebook);

        let txt = dir.path().join("c.txt");
        v.save_pane_to(0, &txt).unwrap();
        assert!(!v.panes[0].doc.compare_only && !v.panes[0].doc.read_only);
        assert!(std::fs::read_to_string(&txt).unwrap().contains("print(1)"));
        v.place_caret(0, (0, 0), false);
        v.caret_insert("x");
        v.save_pane(0).unwrap();
        assert!(std::fs::read_to_string(&txt).unwrap().starts_with('x'));
    }

    #[test]
    fn undo_leaves_read_only_panes_alone_and_older_text_counts_as_unsaved() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.txt"), dir.path().join("b.txt"));
        touch(&a, "one\n", 100);
        touch(&b, "two\n", 100);
        let docs = [&a, &b].map(|p| text::load_doc(p, None).unwrap()).to_vec();
        let mut v = TextView::new(docs, &Config::default());

        // A pane made read-only after its edit keeps it: undo refuses, and keeps the step.
        v.place_caret(0, (0, 0), false);
        v.caret_insert("x");
        v.panes[0].doc.read_only = true;
        v.undo();
        assert_eq!(lines(&v, 0), ["xone"]);
        assert!(v.can_undo());
        assert_eq!(v.status, tr("msg.readonly"));
        v.panes[0].doc.read_only = false;
        v.undo();
        assert_eq!(lines(&v, 0), ["one"]);

        // A read-only pane reloaded from disk keeps the file's text through an undo of
        // another pane's edit.
        v.panes[0].doc.read_only = true;
        v.place_caret(1, (0, 0), false);
        v.caret_insert("y");
        touch(&a, "ONE\n", 50);
        v.check_disk();
        assert_eq!(lines(&v, 0), ["ONE"]);
        v.undo();
        assert_eq!((lines(&v, 0), lines(&v, 1)), (vec!["ONE"], vec!["two"]));
        assert!(!v.panes[0].doc.modified && !v.panes[1].doc.modified);
        v.redo();
        assert_eq!((lines(&v, 0), lines(&v, 1)), (vec!["ONE"], vec!["ytwo"]));

        // A writable pane reloaded from disk gets its older text back as unsaved.
        v.panes[0].doc.read_only = false;
        v.place_caret(1, (0, 0), false);
        v.caret_paste("z");
        touch(&a, "uno\n", 20);
        v.check_disk();
        assert_eq!(lines(&v, 0), ["uno"]);
        v.undo();
        assert_eq!(lines(&v, 0), ["ONE"]);
        assert!(v.panes[0].doc.modified, "the file holds another text now");
        assert_eq!(diff_state(&v), fresh_diff_state(&v));
    }

    #[test]
    fn an_edit_makes_stale_only_the_review_of_the_hunk_it_changed() {
        use crate::core::review_state::{Decision, State};
        let a: String = (0..30).map(|i| format!("line {i}\n")).collect();
        let b = a
            .replace("line 5\n", "five\n")
            .replace("line 20\n", "twenty\n");
        let mut v = two_way(&a, &b);
        assert_eq!(v.diff.blocks.len(), 2);
        let ids: Vec<String> = v.diff.blocks.iter().map(|b| v.review_hunk_id(b)).collect();
        let mut review = Decision::default();
        for id in &ids {
            let d = Decision {
                id: id.clone(),
                state: State::Accepted,
                ..Default::default()
            };
            review.hunks.insert(id.clone(), Box::new(d));
        }
        v.review_decision = Some(Box::new(review));
        v.review_dirty = false;
        let stale = |v: &TextView| -> Vec<bool> {
            let r = v.review_decision.as_ref().unwrap();
            ids.iter().map(|id| r.hunks[id].stale).collect()
        };
        // Typing in the second hunk: the file and that hunk are stale, the first is not.
        v.place_caret(1, (20, 6), false);
        v.caret_insert("!");
        assert_eq!(lines(&v, 1)[20], "twenty!");
        assert!(v.review_decision.as_ref().unwrap().stale && v.review_dirty);
        assert_eq!(stale(&v), [false, true]);
        // Undo gives the hunk back as it was, but its decision stays stale.
        v.undo();
        assert_eq!(lines(&v, 1)[20], "twenty");
        assert_eq!(stale(&v), [false, true]);
        // A line next to the first hunk is part of its identity.
        v.place_caret(1, (6, 0), false);
        v.caret_insert("x");
        assert_eq!(stale(&v), [true, true]);
    }

    #[test]
    fn undo_marks_a_review_stale_and_keeps_the_review_out_of_the_saved_state() {
        let mut v = two_way("one\n", "two\n");
        v.copy_all(0, 1);
        v.review_decision = Some(Box::default());
        v.review_dirty = false;
        let modified = v.panes[1].doc.modified;
        v.undo();
        let review = v.review_decision.as_ref().unwrap();
        assert!(review.stale && v.review_dirty);
        assert!(
            !v.panes[1].doc.modified && modified,
            "only the text says what is unsaved"
        );
        v.review_decision.as_mut().unwrap().stale = false;
        v.undo();
        assert!(
            !v.review_decision.as_ref().unwrap().stale,
            "nothing to undo, nothing changed"
        );
    }

    #[test]
    fn a_new_file_is_written_like_the_one_copied_into_it() {
        let dir = tempfile::tempdir().unwrap();
        let new = dir.path().join("new.txt");
        let docs = vec![
            TextDoc::from_text(None, "one\r\ntwo"),
            TextDoc::empty(Some(new.clone())),
        ];
        let mut v = TextView::new(docs, &Config::default());
        v.copy_all(0, 1);
        let d = &v.panes[1].doc;
        assert_eq!((d.eol, d.final_newline), (Eol::CrLf, false));
        v.save_pane(1).unwrap();
        assert_eq!(std::fs::read(&new).unwrap(), b"one\r\ntwo");
        v.undo();
        assert_eq!(v.panes[1].doc.eol, Eol::platform());
        assert!(v.panes[1].doc.final_newline);
        v.redo();
        assert_eq!(v.panes[1].doc.eol, Eol::CrLf);

        // Undoing an edit keeps the line ending chosen since, and a mixed file stays mixed only
        // until saved.
        let mixed = TextDoc::from_text(Some(dir.path().join("mixed.txt")), "a\nb\r\n");
        let mut v = TextView::new(
            vec![TextDoc::from_text(None, "x\n"), mixed],
            &Config::default(),
        );
        v.push_undo();
        v.panes[1].doc.lines[0] = "edited".into();
        v.mark_changed(&[1]);
        v.panes[1].doc.eol = Eol::Cr;
        v.save_pane(1).unwrap();
        assert!(!v.panes[1].doc.mixed_eol);
        v.undo();
        assert_eq!(v.panes[1].doc.eol, Eol::Cr);
        assert!(!v.panes[1].doc.mixed_eol);

        let mut v = TextView::new(
            vec![v.panes[0].doc.clone(), TextDoc::empty(None)],
            &Config::default(),
        );
        v.panes[0].doc.mixed_eol = true;
        v.copy_all(0, 1);
        assert!(!v.panes[1].doc.mixed_eol);

        // A line ending chosen is undone like an edit, and with it the mark of a change.
        let mut v = TextView::new(
            vec![
                TextDoc::from_text(None, "x\n"),
                TextDoc::from_text(None, "a\nb\n"),
            ],
            &Config::default(),
        );
        v.set_eol(1, Eol::CrLf);
        assert!(v.panes[1].doc.modified);
        v.undo();
        assert_eq!(v.panes[1].doc.eol, Eol::Lf);
        assert!(!v.panes[1].doc.modified);
        v.redo();
        assert_eq!(v.panes[1].doc.eol, Eol::CrLf);
        assert!(v.panes[1].doc.modified);

        // A line ending chosen for a new file before typing into it survives undo.
        let mut v = TextView::new(
            vec![TextDoc::from_text(None, "x\n"), TextDoc::empty(None)],
            &Config::default(),
        );
        v.set_eol(1, Eol::Cr);
        v.push_undo();
        v.panes[1].doc.lines = vec!["typed".into()];
        v.mark_changed(&[1]);
        v.undo();
        assert_eq!(v.panes[1].doc.eol, Eol::Cr);
        v.redo();
        assert_eq!(v.panes[1].doc.eol, Eol::Cr);

        // Copying nothing into an empty file leaves its format alone.
        let mut v = TextView::new(
            vec![TextDoc::empty(None), TextDoc::empty(None)],
            &Config::default(),
        );
        v.panes[0].doc.eol = Eol::Cr;
        v.copy_all(0, 1);
        assert_eq!(v.panes[1].doc.eol, Eol::platform());

        // Taking both sides or merging into an empty middle takes a side's format too.
        let three = || {
            let crlf = TextDoc::from_text(None, "a\r\nb\r\n");
            let lf = TextDoc::from_text(None, "c\n");
            TextView::new(vec![crlf, TextDoc::empty(None), lf], &Config::default())
        };
        let mut v = three();
        let b = v.significant().next().unwrap();
        v.take_both_at(b, true);
        assert_eq!(v.panes[1].doc.eol, Eol::CrLf);
        v.undo();
        assert_eq!(v.panes[1].doc.eol, Eol::platform());
        let mut v = three();
        let b = v.significant().next().unwrap();
        v.take_both_at(b, false);
        assert_eq!(v.panes[1].doc.eol, Eol::Lf);
        let mut v = TextView::new(
            vec![
                TextDoc::from_text(None, "a\r\n"),
                TextDoc::empty(None),
                TextDoc::empty(None),
            ],
            &Config::default(),
        );
        v.auto_merge();
        assert_eq!(v.panes[1].doc.lines, vec!["a".to_string()]);
        assert_eq!(v.panes[1].doc.eol, Eol::CrLf);
    }

    #[test]
    fn undo_steps_below_the_top_keep_only_the_lines_they_changed() {
        let text: String = (0..20_000).map(|i| format!("line {i}\n")).collect();
        let mut v = two_way(&text, &text);
        let mut states = vec![v.panes[1].doc.lines.clone()];
        for step in 0..30usize {
            v.push_undo();
            let lines = &mut v.panes[1].doc.lines;
            match step % 3 {
                0 => lines[step * 600] = format!("changed {step}"),
                1 => lines.insert(step * 600, format!("inserted {step}")),
                _ => drop(lines.remove(step * 600)),
            }
            v.mark_changed(&[1]);
            states.push(v.panes[1].doc.lines.clone());
        }
        let below =
            |steps: &[Snapshot]| -> usize { steps.iter().rev().skip(1).map(Snapshot::size).sum() };
        assert_eq!(v.undo.len(), 30);
        assert!(below(&v.undo) <= 2 * 30, "{} lines held", below(&v.undo));
        for state in states.iter().rev().skip(1) {
            v.undo();
            assert!(v.panes[1].doc.lines == *state);
            assert_eq!(v.panes[0].doc.lines, states[0]);
        }
        assert!(!v.can_undo());
        assert!(below(&v.redo) <= 2 * 30, "{} lines held", below(&v.redo));
        for state in states.iter().skip(1) {
            v.redo();
            assert!(v.panes[1].doc.lines == *state);
        }
        assert!(!v.can_redo());
        for state in states.iter().rev().skip(1).take(5) {
            v.undo();
            assert!(v.panes[1].doc.lines == *state);
        }
    }

    #[test]
    fn a_semantic_value_shows_its_whitespace_on_one_line() {
        assert_eq!(shown_value("\n  "), "↵··");
        assert_eq!(shown_value("a b\r\nc\td"), "a b↵c⇥d");
    }
}
