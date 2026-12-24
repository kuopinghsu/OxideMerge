//! Tables in text files that are too large to hold, matched by key: the records of both sides are
//! put by their keys into parts small enough to compare in memory, in temporary files, and the
//! parts are compared one after the other. What is found is what [`table_match`] finds in the
//! tables as a whole; only a few numbers for each record are held for all of them.
use super::cancel;
use super::diff::DiffOptions;
use super::large_file::lines::{self, Index};
use super::large_file::source::Source;
use super::large_file::spill::Shelves;
use super::table::{self, Table};
use super::table_match::{self, CellText, Compare, Counts, Keys, MatchedRow, Plan, Problem};
use super::table_match::{RowOrder, RowState, TableDiff, TableMatch};
use super::table_report::{self, Record, Values, MAX_LISTED};
use super::table_stats::{self, Excluded, Measured};
use anyhow::{anyhow, ensure, Context, Result};
use std::collections::{BinaryHeap, HashMap};
use std::ops::Range;
use std::path::Path;

/// The longest record read.
const LONGEST: usize = 64 << 20;
/// How much of a file is looked at to tell what separates its columns.
const SNIFFED: usize = 1 << 20;
/// No record.
const NONE: u32 = u32::MAX;

/// How much is held at a time, in bytes.
#[derive(Clone, Copy)]
struct Sizes {
    /// Read from a file.
    read: usize,
    /// Of the text of the records of a side in one part, on average.
    part: u64,
    /// Of a part before it goes into the temporary file.
    block: usize,
}

const SIZES: Sizes = Sizes {
    read: 4 << 20,
    part: 4 << 20,
    block: 64 << 10,
};
/// The most parts, so that what is held of each stays small.
const PARTS: u64 = 1024;

/// What two tables have in common, or why their records could not be matched.
pub(super) type Found = Result<(Values, Vec<table_match::Warning>), Problem>;

/// Compares the tables in the text files `paths` by the keys of `settings`.
pub(super) fn compare(
    paths: [&Path; 2],
    settings: &TableMatch,
    options: &DiffOptions,
) -> Result<Found> {
    compare_in(paths, settings, options, SIZES)
}

/// The records of a table in a file, one after the other.
struct Reader<'a> {
    source: &'a Source,
    decoder: encoding_rs::Decoder,
    delim: char,
    /// How far the file was read.
    at: u64,
    part: usize,
    /// What was read and not taken yet.
    text: String,
    next: usize,
    line: usize,
    ended: bool,
    /// How many records were taken.
    records: usize,
    /// The last of them: its cells, where it is in `text`, and the line it starts at.
    cells: Vec<String>,
    record: Range<usize>,
    record_line: usize,
}

impl<'a> Reader<'a> {
    fn open(source: &'a Source, part: usize) -> Result<Reader<'a>> {
        let encoding = lines::encoding(source, None)?;
        let mut first = vec![0; SNIFFED.min(source.len() as usize)];
        let got = source.read_at(encoding.1, &mut first)?;
        let cut = encoding.1 + (got as u64) < source.len();
        let first = Index::empty(encoding).decode(&first[..got], cut);
        let delim = table::text_delimiter(source.path(), &first)
            .context("not a table: no delimiter separates its columns")?;
        let sep = table::sep_line(&first, delim);
        let mut reader = Reader {
            source,
            decoder: lines::decoder(encoding.0),
            delim,
            at: encoding.1,
            part,
            text: String::new(),
            next: 0,
            line: usize::from(sep.is_some()),
            ended: false,
            records: 0,
            cells: Vec::new(),
            record: 0..0,
            record_line: 0,
        };
        while reader.text.len() < sep.unwrap_or(0) {
            reader.fill()?;
        }
        reader.next = sep.unwrap_or(0);
        Ok(reader)
    }

    /// Reads on, at least as much as is held already.
    fn fill(&mut self) -> Result<()> {
        cancel::check();
        self.text.drain(..self.next);
        self.next = 0;
        let left = self.source.len().saturating_sub(self.at);
        let want = self.part.max(self.text.len());
        let mut bytes = vec![0; usize::try_from(left).map_or(want, |left| left.min(want))];
        let got = self.source.read_at(self.at, &mut bytes)?;
        self.at += got as u64;
        self.ended = self.at >= self.source.len();
        let most = self.decoder.max_utf8_buffer_length(got);
        self.text.reserve(most.context("the file is too large")?);
        let _ = self
            .decoder
            .decode_to_string(&bytes[..got], &mut self.text, self.ended);
        Ok(())
    }

    /// Takes the next record; there is none after the last.
    fn take(&mut self) -> Result<bool> {
        loop {
            let held = self.text.len() - self.next;
            if held == 0 && self.ended {
                return Ok(false);
            }
            if held > 0 {
                let (mut at, mut line) = (self.next, self.line);
                self.cells.clear();
                let cells = &mut self.cells;
                let read =
                    table::read_record(&self.text, self.delim, &mut at, &mut line, |_, value| {
                        cells.push(value);
                    });
                let whole = match read {
                    // More of its last field, or of the end of its line, may follow.
                    Ok(_) => at < self.text.len(),
                    Err(e) => e != table::UNCLOSED,
                };
                if whole || self.ended {
                    self.records += 1;
                    read.map_err(|e| anyhow!("{e} in record {}", self.records))?;
                    self.record = self.next..at;
                    self.record_line = self.line;
                    self.next = at;
                    self.line = line + 1;
                    return Ok(true);
                }
                let record = self.records + 1;
                ensure!(
                    held <= LONGEST,
                    "record {record} is longer than {} MiB",
                    LONGEST >> 20
                );
            }
            self.fill()?;
        }
    }

    /// The text of the last record without the end of its line, which is that of another place.
    fn raw(&self) -> &str {
        let raw = &self.text[self.record.clone()];
        let raw = raw.strip_suffix('\n').unwrap_or(raw);
        raw.strip_suffix('\r').unwrap_or(raw)
    }
}

/// One side while it is compared in parts.
struct Side {
    /// The first record of the table, which may be the header.
    first: Table,
    /// The text of the header with the end of its line.
    header: String,
    delim: char,
    shelves: Shelves,
    records: usize,
    width: usize,
}

/// The records of a side that are in one part, after the header if there is one.
struct Part {
    table: Table,
    /// Which record of the file each is.
    ids: Vec<u32>,
}

impl Side {
    /// Puts each record after the header into the part that its key belongs to.
    fn divide(
        mut reader: Reader,
        first: Table,
        keys: &[usize],
        settings: &TableMatch,
        cells: &CellText,
        shelves: Shelves,
    ) -> Result<Side> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut side = Side {
            first,
            header: String::new(),
            delim: reader.delim,
            shelves,
            records: 0,
            width: 0,
        };
        let mut key = Keys::default();
        // The first record was taken to tell the columns.
        let mut more = reader.records > 0;
        while more {
            let id = side.records;
            side.records += 1;
            side.width = side.width.max(reader.cells.len());
            if id == 0 && settings.header {
                side.header = format!("{}\n", reader.raw());
            } else {
                key.clear();
                let value = |&column: &usize| reader.cells.get(column).map_or("", |c| c);
                key.push(keys.iter().map(|column| cells.key(value(column))));
                let mut hash = DefaultHasher::new();
                key.get(0).hash(&mut hash);
                let shelf = (hash.finish() % side.shelves.count() as u64) as usize;
                let raw = reader.raw();
                let mut head = [0; 16];
                head[..4].copy_from_slice(&(id as u32).to_le_bytes());
                head[4..8].copy_from_slice(&(raw.len() as u32).to_le_bytes());
                head[8..].copy_from_slice(&(reader.record_line as u64).to_le_bytes());
                side.shelves.put(shelf, &[&head, raw.as_bytes()])?;
            }
            more = reader.take()?;
        }
        ensure!(side.records < NONE as usize / 2, "too many records");
        reader.source.check_fresh()?;
        Ok(side)
    }

    /// Gives `each` the number, the line and the text of the records in part `part`.
    fn records_of(&self, part: usize, mut each: impl FnMut(u32, usize, &str)) -> Result<()> {
        let bytes = self.shelves.read(part)?;
        let mut rest = bytes.as_slice();
        while let Some((head, after)) = rest.split_at_checked(16) {
            let number = |at: usize| u32::from_le_bytes(std::array::from_fn(|i| head[at + i]));
            let line = u64::from_le_bytes(std::array::from_fn(|i| head[8 + i]));
            let (raw, after) = after
                .split_at_checked(number(4) as usize)
                .context("temporary file")?;
            each(number(0), line as usize, std::str::from_utf8(raw)?);
            rest = after;
        }
        Ok(())
    }

    /// A table of the header and `records`, each with the end of its line.
    fn table(&self, records: &str) -> Result<Table> {
        let source = format!("{}{records}", self.header);
        Table::of_records(source, self.delim, None).map_err(anyhow::Error::msg)
    }

    fn part(&self, part: usize) -> Result<Part> {
        let mut text = String::new();
        let mut ids = vec![0; usize::from(!self.header.is_empty())];
        self.records_of(part, |id, _, raw| {
            text.push_str(raw);
            text.push('\n');
            ids.push(id);
        })?;
        let table = self.table(&text)?;
        ensure!(table.records.len() == ids.len(), "temporary file");
        Ok(Part { table, ids })
    }
}

/// What became of a record of the left side.
#[derive(Clone, Copy)]
struct Fate {
    /// The record of the right side beside it.
    right: u32,
    /// How many of its cells differ.
    cells: u32,
    state: RowState,
    /// A key of its own says which record it is on the other side.
    keyed: bool,
    moved: bool,
}

/// A row that is to be listed. The greatest is the last in the order asked for.
struct Listed {
    /// The key of its record, when rows are in the order of their keys.
    key: Option<String>,
    place: u64,
    records: [u32; 2],
    state: RowState,
    moved: bool,
    cells: u32,
}

impl Ord for Listed {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        table_match::key_order(self.key.as_deref(), other.key.as_deref())
            .then(self.place.cmp(&other.place))
    }
}

impl PartialOrd for Listed {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Listed {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Listed {}

/// The first rows that differ in the order asked for, as many as are listed at most.
#[derive(Default)]
struct First {
    rows: BinaryHeap<Listed>,
    /// All that differ.
    count: usize,
}

impl First {
    fn add(&mut self, row: Listed) {
        self.count += 1;
        if self.rows.len() < MAX_LISTED {
            self.rows.push(row);
        } else if let Some(mut last) = self.rows.peek_mut().filter(|last| row < **last) {
            *last = row;
        }
    }
}

/// A place among the rows that sorts by `at`, then by `kind`, then by `record`.
fn place(at: u32, kind: u32, record: u32) -> u64 {
    u64::from(at * 2 + kind) << 32 | u64::from(record)
}

/// Both sides once their records are paired.
struct Pairing {
    /// Of each record of the left side.
    left: Vec<Fate>,
    /// Records of the right side with none beside them, in order.
    right_only: Vec<(u32, RowState)>,
    ignore_order: bool,
}

impl Pairing {
    fn row(&self, left: u32) -> Option<Listed> {
        let fate = self.left[left as usize];
        let differs = fate.state != RowState::Identical || (fate.moved && !self.ignore_order);
        differs.then_some(Listed {
            key: None,
            place: 0,
            records: [left, fate.right],
            state: fate.state,
            moved: fate.moved,
            cells: fate.cells,
        })
    }

    /// The row of a record of the right side with none beside it, and which of them it is.
    fn alone(&self, right: u32) -> Option<(usize, Listed)> {
        let n = self.right_only.partition_point(|(r, _)| *r < right);
        let &(r, state) = self.right_only.get(n).filter(|(r, _)| *r == right)?;
        let row = Listed {
            key: None,
            place: 0,
            records: [NONE, r],
            state,
            moved: false,
            cells: 0,
        };
        Some((n, row))
    }

    /// Gives `each` the rows that differ with their places among those in the order of the left
    /// or the right side.
    fn rows(&self, first: usize, rights: usize, order: RowOrder, mut each: impl FnMut(Listed)) {
        let by_right = order == RowOrder::Right;
        // A left record with none beside it follows the one before it that has one.
        let mut anchor = 0;
        let mut left_of = vec![NONE; if by_right { 0 } else { rights }];
        for (l, fate) in self.left.iter().enumerate() {
            cancel::check_every(l, 1 << 16);
            let paired = fate.right != NONE;
            if paired && !by_right {
                left_of[fate.right as usize] = l as u32;
            }
            if l < first {
                continue;
            }
            let l = l as u32;
            if paired {
                anchor = fate.right + 1;
            }
            if let Some(row) = self.row(l) {
                let place = match (by_right, paired) {
                    (false, _) => place(l, 1, 0),
                    (true, true) => place(anchor, 0, 0),
                    (true, false) => place(anchor, 1, l),
                };
                each(Listed { place, ..row });
            }
        }
        let (mut after, mut seen) = (0, 0);
        for n in 0..self.right_only.len() {
            cancel::check_every(n, 1 << 16);
            let r = self.right_only[n].0;
            let Some((_, row)) = self.alone(r) else {
                continue;
            };
            if !by_right {
                for &l in left_of[seen..r as usize].iter().filter(|&&l| l != NONE) {
                    after = l + 1;
                }
                seen = r as usize;
            }
            let place = match by_right {
                true => place(r + 1, 0, 0),
                false => place(after, 0, r),
            };
            each(Listed { place, ..row });
        }
    }
}

fn compare_in(
    paths: [&Path; 2],
    settings: &TableMatch,
    options: &DiffOptions,
    sizes: Sizes,
) -> Result<Found> {
    let cells = CellText::new(options);
    let (key, eq) = (|s: &str| cells.key(s), |a: &str, b: &str| cells.same(a, b));
    let cmp = Compare { key: &key, eq: &eq };
    let named = |side: usize| move || paths[side].display().to_string();
    let open = |side: usize| Source::open(paths[side]);
    let sources = [open(0)?, open(1)?];
    let first = usize::from(settings.header);

    // The first record of each side tells the columns.
    let start = |side: usize| -> Result<(Reader, Table)> {
        let mut reader = Reader::open(&sources[side], sizes.read)?;
        let text = match reader.take()? {
            true => format!("{}\n", reader.raw()),
            false => String::new(),
        };
        let table = Table::of_records(text, reader.delim, None).map_err(anyhow::Error::msg)?;
        Ok((reader, table))
    };
    let (left, right) = (
        start(0).with_context(named(0))?,
        start(1).with_context(named(1))?,
    );
    let keys = match table_match::key_columns([&left.1, &right.1], settings) {
        Ok(keys) => keys,
        Err(problem) => return Ok(Err(problem)),
    };
    let size = sources[0].len().max(sources[1].len());
    let parts = size.div_ceil(sizes.part).clamp(1, PARTS) as usize;
    let divide = |side: usize, (reader, table): (Reader, Table)| {
        // Each thread has its own, as what is compared often is kept in it.
        let cells = CellText::new(options);
        let shelves = Shelves::new(parts, sizes.block);
        Side::divide(reader, table, &keys[side], settings, &cells, shelves)
            .with_context(named(side))
    };
    let job = cancel::current();
    let (left, right) = std::thread::scope(|s| {
        let other = s.spawn(|| cancel::share(&job, || divide(1, right)));
        let left = divide(0, left);
        (left, other.join())
    });
    cancel::check();
    let right = right.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    let sides = [left?, right.context("stopped")??];

    let firsts = [&sides[0].first, &sides[1].first];
    let widths = [sides[0].width, sides[1].width];
    let plan = match Plan::new(firsts, widths, settings) {
        Ok(plan) => plan,
        Err(problem) => return Ok(Err(problem)),
    };
    let stop = |_| {
        cancel::check();
        false
    };
    let stop_now = || stop(0);
    let mut pairing = Pairing {
        left: vec![
            Fate {
                right: NONE,
                cells: 0,
                state: RowState::Removed,
                keyed: false,
                moved: false,
            };
            sides[0].records
        ],
        right_only: Vec::new(),
        ignore_order: settings.ignore_order,
    };
    let (mut duplicate, mut empty) = ([0; 2], [0; 2]);
    let mut header_changed = false;
    // Whether a column without one on the other side holds a value.
    let mut filled = vec![false; plan.columns.len()];
    let mut stats: Vec<Measured> = Vec::new();
    // The key of the record with the largest difference in each column, for that order.
    let mut largest: Vec<Option<String>> = Vec::new();
    let mut apart = Shelves::new(plan.columns.len(), sizes.block);
    for part in 0..parts {
        let [a, b] = [sides[0].part(part)?, sides[1].part(part)?];
        let tables = [&a.table, &b.table];
        let paired = table_match::pair_records(tables, &plan, settings, &cmp, None, &stop);
        let paired = match paired {
            Ok(paired) => paired,
            // The records with one key, or without any, are all in the same part.
            Err(problem) => return Ok(Err(problem)),
        };
        for side in 0..2 {
            duplicate[side] += paired.duplicate[side];
            empty[side] += paired.empty[side];
        }
        let mut keyed = vec![false; paired.rows.len()];
        for &(row, own) in &paired.matched {
            keyed[row] = own;
        }
        for (row, keyed) in paired.rows.iter().zip(keyed) {
            if row.header {
                header_changed = row.state == RowState::Modified;
            }
            let Some(l) = row.records[0].map(|l| a.ids[l]) else {
                continue;
            };
            let differs = |pair: &&[Option<usize>; 2]| {
                (0..2).any(|s| pair[s].is_some_and(|c| row.changed[s].contains(&c)))
            };
            let changed = row.changed.iter().any(|columns| !columns.is_empty());
            let listed = changed && row.state != RowState::Ambiguous;
            pairing.left[l as usize] = Fate {
                right: row.records[1].map_or(NONE, |r| b.ids[r]),
                cells: match listed {
                    true => plan.columns.iter().filter(differs).count() as u32,
                    false => 0,
                },
                state: row.state,
                keyed,
                moved: false,
            };
        }
        let alone = paired.right_only.iter();
        let alone = alone.filter_map(|row| Some((b.ids[row.records[1]?], row.state)));
        pairing.right_only.extend(alone);
        for (pair, filled) in plan.columns.iter().zip(&mut filled) {
            let (side, column) = match *pair {
                [Some(column), None] => (0, column),
                [None, Some(column)] => (1, column),
                _ => continue,
            };
            let mut records = tables[side].records.iter();
            *filled |= records.any(|r| r.cells.get(column).is_some_and(|c| !c.is_empty()));
        }

        // Measured in the order of the rows, as the first of the largest differences is told.
        let key_of = |row: &MatchedRow| {
            let own = |side: usize| paired.keys[side].get(row.records[side]?.checked_sub(first)?);
            own(0).or_else(|| own(1))
        };
        let mut diff = TableDiff {
            rows: paired.rows,
            columns: plan.columns.clone(),
            rules: plan.rules.clone(),
            ..TableDiff::default()
        };
        table_match::reorder(&mut diff.rows, settings.order, key_of);
        let found = table_stats::measure(tables, &diff, &eq, &stop_now).unwrap_or_default();
        for (n, mut found) in found.into_iter().enumerate() {
            let mut bytes = Vec::new();
            for value in std::mem::take(&mut found.apart) {
                value.pack(&mut bytes);
            }
            apart.put(n, &[&bytes])?;
            let by_key = settings.order == RowOrder::Key;
            let key = found.stats.largest_at.filter(|_| by_key);
            let key = key.and_then(|at| {
                let key = paired.keys[0].get(at[0].checked_sub(first)?);
                key.map(str::to_owned)
            });
            let at = found.stats.largest_at;
            found.stats.largest_at = at.map(|[l, r]| [a.ids[l] as usize, b.ids[r] as usize]);
            let Some(before) = stats.get_mut(n) else {
                stats.push(found);
                largest.push(key);
                continue;
            };
            let at = found.stats.largest_at;
            before.add(found, |new, old| {
                let side = usize::from(settings.order == RowOrder::Right);
                table_match::key_order(key.as_deref(), largest[n].as_deref())
                    .then(new[side].cmp(&old[side]))
                    .is_lt()
            });
            if before.stats.largest_at == at {
                largest[n] = key;
            }
        }
    }
    pairing.right_only.sort_unstable_by_key(|(r, _)| *r);

    // Which records are in another order is told by all of them together.
    let both = |fate: &Fate| {
        fate.right != NONE && matches!(fate.state, RowState::Identical | RowState::Modified)
    };
    let after_header = pairing.left.get_mut(first..).unwrap_or_default();
    let matched: Vec<(u32, bool)> = after_header
        .iter()
        .filter(|fate| both(fate))
        .map(|fate| (fate.right, fate.keyed))
        .collect();
    let moves = table_match::moves(&matched);
    drop(matched);
    for (fate, moved) in after_header.iter_mut().filter(|f| both(f)).zip(moves) {
        fate.moved = moved;
    }
    let mut counts = Counts::default();
    let states = after_header.iter().map(|fate| fate.state);
    for state in states.chain(pairing.right_only.iter().map(|(_, state)| *state)) {
        *match state {
            RowState::Identical => &mut counts.identical,
            RowState::Modified => &mut counts.modified,
            RowState::Added => &mut counts.added,
            RowState::Removed => &mut counts.removed,
            RowState::Ambiguous => &mut counts.ambiguous,
        } += 1;
    }
    counts.moved = after_header.iter().filter(|fate| fate.moved).count();

    let mut found = First::default();
    if settings.order == RowOrder::Key {
        // Rows with the same key are in the order of the left side.
        let mut places = Vec::with_capacity(pairing.right_only.len());
        pairing.rows(first, sides[1].records, RowOrder::Left, |row| {
            if row.records[0] == NONE {
                places.push(row.place);
            }
        });
        for part in 0..parts {
            for side in 0..2 {
                let records = sides[side].part(part)?;
                let mut key = Keys::default();
                let ids = records.ids.iter().zip(&records.table.records).skip(first);
                for (n, (&id, record)) in ids.enumerate() {
                    cancel::check_every(n, 1 << 12);
                    let row = match side {
                        0 => pairing.row(id).map(|row| Listed {
                            place: place(id, 1, 0),
                            ..row
                        }),
                        _ => pairing.alone(id).map(|(n, row)| Listed {
                            place: places[n],
                            ..row
                        }),
                    };
                    let Some(row) = row else { continue };
                    key.clear();
                    let value = |&c: &usize| cells.key(table_match::cell(record, c));
                    key.push(plan.keys[side].iter().map(value));
                    found.add(Listed {
                        key: key.get(0).map(str::to_owned),
                        ..row
                    });
                }
            }
        }
    } else {
        pairing.rows(first, sides[1].records, settings.order, |row| {
            found.add(row)
        });
    }
    drop(pairing);
    let mut listed = 0;
    let mut rows = found.rows.into_sorted_vec();
    let room = rows.iter().take_while(|row| {
        let room = listed < MAX_LISTED;
        listed += 1 + row.cells as usize;
        room
    });
    let room = room.count();
    rows.truncate(room);

    let names: Vec<String> = plan
        .columns
        .iter()
        .map(|c| table_report::column_name(firsts, settings.header, *c))
        .collect();
    let mut unpaired_columns = [Vec::new(), Vec::new()];
    for (pair, name) in names.iter().enumerate() {
        if filled[pair] && !plan.rules[pair].ignores() {
            unpaired_columns[usize::from(plan.columns[pair][0].is_none())].push(name.clone());
        }
    }
    let mut columns = Vec::with_capacity(stats.len());
    for (n, stats) in stats.into_iter().enumerate() {
        cancel::check();
        let bytes = apart.read(n)?;
        let mut rest = bytes.as_slice();
        let values = std::iter::from_fn(|| super::decimal::Decimal::unpack(&mut rest)).collect();
        let stats = stats.finish(values);
        columns.push(table_report::column(
            stats,
            &names,
            &plan.columns,
            &plan.rules,
        ));
    }
    Ok(Ok((
        Values {
            identical: counts.identical,
            modified: counts.modified,
            added: counts.added,
            removed: counts.removed,
            moved: counts.moved,
            ambiguous: counts.ambiguous,
            header_changed,
            unpaired_columns,
            columns,
            excluded: Excluded {
                added: counts.added,
                removed: counts.removed,
                ambiguous: counts.ambiguous,
            },
            omitted_records: found.count - rows.len(),
            records: records(&sides, &plan, &names, &rows, &eq)?,
        },
        {
            let mut warnings = plan.warnings;
            warnings.extend(table_match::key_warnings(duplicate, empty));
            warnings
        },
    )))
}

/// `rows` as the report lists them, with their cells read again.
fn records(
    sides: &[Side; 2],
    plan: &Plan,
    names: &[String],
    rows: &[Listed],
    eq: &dyn Fn(&str, &str) -> bool,
) -> Result<Vec<Record>> {
    // The line and the text of each record that is listed.
    let mut wanted: [HashMap<u32, (usize, String)>; 2] = [HashMap::new(), HashMap::new()];
    for row in rows {
        for (side, wanted) in wanted.iter_mut().enumerate() {
            if row.records[side] != NONE {
                wanted.insert(row.records[side], (0, String::new()));
            }
        }
    }
    for (side, wanted) in sides.iter().zip(&mut wanted) {
        for part in 0..side.shelves.count() {
            cancel::check();
            side.records_of(part, |id, line, raw| {
                if let Some(record) = wanted.get_mut(&id) {
                    *record = (line, format!("{raw}\n"));
                }
            })?;
        }
    }
    let mut diff = TableDiff {
        columns: plan.columns.clone(),
        rules: plan.rules.clone(),
        key_columns: plan.keys.clone(),
        ..TableDiff::default()
    };
    let mut out = Vec::with_capacity(rows.len());
    for (n, row) in rows.iter().enumerate() {
        cancel::check_every(n, 256);
        let there = [0, 1].map(|side| wanted[side].get(&row.records[side]));
        let table = |side: usize| sides[side].table(there[side].map_or("", |(_, text)| text));
        let tables = [table(0)?, table(1)?];
        let tables = [&tables[0], &tables[1]];
        let at = [0, 1].map(|side| there[side].and(tables[side].records.len().checked_sub(1)));
        let mut matched = MatchedRow::new(at, row.state);
        matched.moved = row.moved;
        if let [Some(l), Some(r)] = at {
            matched.changed = plan.changed(tables, [l, r], eq);
        }
        diff.rows = vec![matched];
        let mut record = table_report::record(tables, &diff, names, &diff.rows[0], eq);
        record.records = [0, 1].map(|side| there[side].map(|_| row.records[side] as usize + 1));
        record.lines = Some(there.map(|there| there.map(|(line, _)| line + 1)));
        out.push(record);
    }
    Ok(out)
}

#[cfg(test)]
#[path = "table_join_tests.rs"]
mod tests;
