//! The differences of a comparison as a list with headings, whatever kind of files are compared:
//! what the Outline panel shows, searches and filters. Each view makes one of what it already
//! knows; nothing is compared again here.
use super::change_explorer::ChangeKind;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

/// The most items an outline has. The differences after them are counted.
pub const MAX_ITEMS: usize = 100_000;
/// The longest name kept, in characters.
const MAX_NAME: usize = 200;

/// Where an item leads, in the terms of the view it is from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    /// A difference of lines, of bytes or of an image, by its number.
    Difference(usize),
    /// A record of a table.
    Record(usize),
    /// A row of the Tree view.
    Node(usize),
    /// A change of the Semantic view.
    Change(usize),
    /// A block of a binary file that moved.
    Moved(usize),
    /// A section of a program, by its number among those that differ.
    Section(usize),
    /// A symbol of a program, by its number among those that differ.
    Symbol(usize),
    /// A row of lines, or of the blocks of a formatted page, such as that of a heading.
    Row(usize),
    /// A file or folder of a folder comparison.
    File(usize),
    /// A difference of a file of *All differences*: the file, and the number of the difference.
    Hunk(usize, usize),
}

/// What else is known of an item, which it can be filtered by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Marks {
    pub conflict: bool,
    /// Another pairing is as likely.
    pub ambiguous: bool,
    /// The compare options do not count it.
    pub ignored: bool,
    /// Part of a review, and not decided on.
    pub unreviewed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// Stays the same when the files are compared again, as long as its name and the headings
    /// above it do.
    pub id: u64,
    /// How many headings are above it.
    pub depth: usize,
    pub name: String,
    /// Its lines, offsets or the like.
    pub at: String,
    /// What changed; nothing for a heading and for what is the same.
    pub kind: Option<ChangeKind>,
    pub marks: Marks,
    /// Where choosing it leads; a heading may lead nowhere.
    pub place: Option<Place>,
    /// The changes below it.
    pub below: usize,
}

impl Item {
    /// Whether it is a change that counts.
    pub fn counts(&self) -> bool {
        self.kind.is_some() && !self.marks.ignored
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outline {
    pub items: Vec<Item>,
    /// The items there was no room for.
    pub left_out: usize,
}

/// Which items are listed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Only {
    #[default]
    All,
    Changed,
    Conflicts,
    Ambiguous,
    Ignored,
    Unreviewed,
}

impl Only {
    pub const ALL: [Only; 6] = [
        Only::All,
        Only::Changed,
        Only::Conflicts,
        Only::Ambiguous,
        Only::Ignored,
        Only::Unreviewed,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Only::All => "outline.all",
            Only::Changed => "outline.changed",
            Only::Conflicts => "outline.conflicts",
            Only::Ambiguous => "outline.ambiguous",
            Only::Ignored => "outline.ignored",
            Only::Unreviewed => "outline.unreviewed",
        }
    }

    fn takes(self, item: &Item) -> bool {
        // Headings are listed for what is below them.
        let is_heading = item.kind.is_none() && item.below > 0;
        match self {
            _ if is_heading => false,
            Only::All => true,
            Only::Changed => item.counts(),
            Only::Conflicts => item.marks.conflict,
            Only::Ambiguous => item.marks.ambiguous,
            Only::Ignored => item.marks.ignored,
            Only::Unreviewed => item.marks.unreviewed,
        }
    }
}

/// A line of the list: an item, and how it is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub item: usize,
    /// It has listed items below it, and whether these are folded away.
    pub folded: Option<bool>,
    /// The chosen item, which the filter would leave out.
    pub outside: bool,
}

impl Outline {
    /// Adds an item below the last one that has a smaller depth.
    pub fn push(
        &mut self,
        depth: usize,
        name: &str,
        at: String,
        place: Option<Place>,
    ) -> &mut Item {
        if self.items.len() >= MAX_ITEMS {
            // Written over by the next one, and dropped at the end.
            self.items.truncate(MAX_ITEMS);
            self.left_out += 1;
        }
        self.items.push(Item {
            id: 0,
            depth,
            name: one_line(name),
            at,
            kind: None,
            marks: Marks::default(),
            place,
            below: 0,
        });
        self.items.last_mut().expect("just added")
    }

    /// Counts the changes below each heading and names the items, once all are added.
    pub fn finish(mut self) -> Outline {
        self.items.truncate(MAX_ITEMS);
        // How many items had the same name below the same heading so far.
        let mut same: HashMap<u64, usize> = HashMap::new();
        // The items above the current one, from the top.
        let mut above: Vec<usize> = Vec::new();
        for i in 0..self.items.len() {
            let depth = self.items[i].depth.min(above.len());
            self.items[i].depth = depth;
            above.truncate(depth);
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            above.last().map(|&a| self.items[a].id).hash(&mut hash);
            self.items[i].name.hash(&mut hash);
            let nth = same.entry(hash.finish()).or_default();
            nth.hash(&mut hash);
            *nth += 1;
            self.items[i].id = hash.finish();
            if self.items[i].kind.is_some() {
                for &a in &above {
                    self.items[a].below += 1;
                }
            }
            above.push(i);
        }
        self
    }

    /// How many differences each filter lists. Sections and records without one are listed to
    /// lead there, and are not counted.
    pub fn counts(&self) -> [usize; Only::ALL.len()] {
        let differs = |item: &&Item| item.kind.is_some() || item.marks != Marks::default();
        let items = || self.items.iter().filter(differs);
        Only::ALL.map(|only| items().filter(|item| only.takes(item)).count())
    }

    /// The lines of the list: the items that `only` and the words of `text` take, with the
    /// headings above them. Headings in `folded` hide what is below them, but not from a
    /// search. The item `chosen` is always there, so that the list never loses the place.
    pub fn rows(
        &self,
        only: Only,
        text: &str,
        folded: &HashSet<u64>,
        chosen: Option<usize>,
    ) -> Vec<Row> {
        let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
        let found = |item: &Item| {
            if words.is_empty() {
                return true;
            }
            let name = item.name.to_lowercase();
            let at = item.at.to_lowercase();
            words.iter().all(|w| name.contains(w) || at.contains(w))
        };
        // From the end, so that a heading knows of what is below it.
        let mut shown = vec![false; self.items.len()];
        let mut has_rows = vec![false; self.items.len()];
        // Whether a row is listed at each depth since the last item with a smaller one.
        let mut listed: Vec<bool> = Vec::new();
        for (i, item) in self.items.iter().enumerate().rev() {
            has_rows[i] = listed.iter().skip(item.depth + 1).any(|&is| is);
            listed.truncate(item.depth + 1);
            let takes = (only.takes(item) || only == Only::All && item.below > 0) && found(item);
            shown[i] = has_rows[i]
                || takes && (item.below == 0 || item.kind.is_some())
                || takes && !words.is_empty();
            shown[i] |= chosen == Some(i);
            listed.resize(listed.len().max(item.depth + 1), false);
            listed[item.depth] |= shown[i];
        }
        let mut rows = Vec::new();
        // The depth of a folded heading, while what follows is below it.
        let mut hidden_below = None;
        for (i, item) in self.items.iter().enumerate() {
            if hidden_below.is_some_and(|depth| item.depth <= depth) {
                hidden_below = None;
            }
            if !shown[i] || hidden_below.is_some() {
                continue;
            }
            let is_folded = words.is_empty() && folded.contains(&item.id);
            if is_folded && has_rows[i] {
                hidden_below = Some(item.depth);
            }
            rows.push(Row {
                item: i,
                folded: has_rows[i].then_some(is_folded),
                outside: chosen == Some(i) && !has_rows[i] && !(only.takes(item) && found(item)),
            });
        }
        rows
    }

    /// The headings above `item`, which have to be unfolded to see it.
    pub fn above(&self, item: usize) -> Vec<u64> {
        let mut out = Vec::new();
        let mut depth = self.items.get(item).map_or(0, |i| i.depth);
        for item in self.items[..item.min(self.items.len())].iter().rev() {
            if item.depth < depth {
                out.push(item.id);
                depth = item.depth;
            }
        }
        out
    }
}

/// `text` on one line, and not too long.
fn one_line(text: &str) -> String {
    let mut out = String::new();
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
        if let Some((end, _)) = out.char_indices().nth(MAX_NAME) {
            out.truncate(end);
            out.push('…');
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two sheets with three changes, one of them ignored, and a record that is the same.
    fn sample() -> Outline {
        let mut out = Outline::default();
        out.push(0, "Sheet One", String::new(), None);
        let first = out.push(1, "key 1", "row 2".into(), Some(Place::Record(1)));
        first.kind = Some(ChangeKind::Modified);
        let ignored = out.push(1, "key 2", "row 3".into(), Some(Place::Record(2)));
        ignored.kind = Some(ChangeKind::Modified);
        ignored.marks.ignored = true;
        out.push(1, "key 3", "row 4".into(), Some(Place::Record(3)));
        out.push(0, "Sheet Two", String::new(), None);
        let conflict = out.push(1, "key 1", "row 9".into(), Some(Place::Record(8)));
        conflict.kind = Some(ChangeKind::Conflict);
        conflict.marks.conflict = true;
        out.finish()
    }

    fn names(outline: &Outline, rows: &[Row]) -> Vec<String> {
        let name = |r: &Row| {
            let item = &outline.items[r.item];
            let sign = if r.outside { " (outside)" } else { "" };
            format!("{}{} {}{sign}", "-".repeat(item.depth), item.name, item.at)
        };
        rows.iter().map(|r| name(r).trim_end().to_owned()).collect()
    }

    #[test]
    fn items_are_counted_and_named_apart() {
        let outline = sample();
        assert_eq!(outline.items[0].below, 2);
        assert_eq!(outline.items[4].below, 1);
        // "key 3" is the same on both sides.
        assert_eq!(outline.counts(), [3, 2, 1, 0, 1, 0]);
        let ids: HashSet<u64> = outline.items.iter().map(|i| i.id).collect();
        assert_eq!(ids.len(), outline.items.len());
        // "key 1" is on both sheets; each keeps its id when the lists are made again.
        assert_eq!(outline, sample());
        let mut twice = Outline::default();
        twice.push(0, "same", String::new(), None);
        twice.push(0, "same", String::new(), None);
        let twice = twice.finish();
        assert_ne!(twice.items[0].id, twice.items[1].id);
    }

    #[test]
    fn filters_keep_the_headings_of_what_they_list() {
        let outline = sample();
        let rows = |only, text| {
            let rows = outline.rows(only, text, &HashSet::new(), None);
            names(&outline, &rows)
        };
        assert_eq!(rows(Only::All, "").len(), 6);
        assert_eq!(
            rows(Only::Changed, ""),
            ["Sheet One", "-key 1 row 2", "Sheet Two", "-key 1 row 9"]
        );
        assert_eq!(rows(Only::Conflicts, ""), ["Sheet Two", "-key 1 row 9"]);
        assert_eq!(rows(Only::Ambiguous, ""), [""; 0]);
        // Each word counts, in the name or the place, whatever its case.
        assert_eq!(
            rows(Only::All, "ROW key 3"),
            ["Sheet One", "-key 2 row 3", "-key 3 row 4"]
        );
        assert_eq!(rows(Only::All, "sheet two"), ["Sheet Two"]);
        assert_eq!(rows(Only::Changed, "nothing"), [""; 0]);
    }

    #[test]
    fn folded_headings_hide_their_items_but_not_from_a_search() {
        let outline = sample();
        let folded = HashSet::from([outline.items[0].id]);
        let rows = outline.rows(Only::All, "", &folded, None);
        assert_eq!(
            names(&outline, &rows),
            ["Sheet One", "Sheet Two", "-key 1 row 9"]
        );
        assert_eq!(rows[0].folded, Some(true));
        assert_eq!(rows[1].folded, Some(false));
        assert_eq!(rows[2].folded, None);
        let rows = outline.rows(Only::All, "key 2 row 3", &folded, None);
        assert_eq!(names(&outline, &rows), ["Sheet One", "-key 2 row 3"]);
        assert_eq!(outline.above(2), [outline.items[0].id]);
        assert_eq!(outline.above(0), [0; 0]);
    }

    #[test]
    fn the_chosen_item_stays_listed_and_is_marked() {
        let outline = sample();
        let chosen = outline
            .items
            .iter()
            .position(|i| i.place == Some(Place::Record(3)));
        assert_eq!(chosen, Some(3));
        let rows = outline.rows(Only::Changed, "", &HashSet::new(), chosen);
        assert_eq!(
            names(&outline, &rows)[..3],
            ["Sheet One", "-key 1 row 2", "-key 3 row 4 (outside)"]
        );
        let rows = outline.rows(Only::All, "", &HashSet::new(), chosen);
        assert!(rows.iter().all(|r| !r.outside));
    }

    #[test]
    fn long_names_and_lists_are_cut_and_counted() {
        let mut outline = Outline::default();
        outline.push(
            0,
            &format!("a\tb\n{}", "é".repeat(500)),
            String::new(),
            None,
        );
        assert!(outline.items[0].name.starts_with("a b é"));
        assert_eq!(outline.items[0].name.chars().count(), MAX_NAME + 1);
        for i in 0..MAX_ITEMS + 5 {
            let item = outline.push(0, "x", String::new(), Some(Place::Difference(i)));
            item.kind = Some(ChangeKind::Added);
        }
        let outline = outline.finish();
        assert_eq!((outline.items.len(), outline.left_out), (MAX_ITEMS, 6));
        // Items of the same name are told apart, without a search through all of them.
        let ids: HashSet<u64> = outline.items.iter().map(|i| i.id).collect();
        assert_eq!(ids.len(), MAX_ITEMS);
        // An item deeper than there are headings is put below the last one.
        let mut deep = Outline::default();
        deep.push(4, "x", String::new(), None);
        assert_eq!(deep.finish().items[0].depth, 0);
        assert!(Outline::default()
            .finish()
            .rows(Only::All, "", &HashSet::new(), None)
            .is_empty());
    }
}
