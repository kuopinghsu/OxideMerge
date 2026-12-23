//! What the Outline and the Change inspector tell of a binary compare: the bytes that differ,
//! the blocks that moved and, of programs, the sections and symbols that changed.
use super::super::analysis::Task;
use super::super::outline_panel::{hash_of, Details, Navigable};
use super::*;
use crate::core::change_explorer::ChangeKind;
use crate::core::firmware::{self, ProgramDiff, SectionChange, Status, SymbolChange};
use crate::core::outline::{Outline, Place};
use crate::core::report::side_name;
use std::sync::atomic::{AtomicBool, Ordering};

/// Files are not read for their sections beyond this: it takes a while, and memory.
const MAX_PROGRAM: usize = 256 << 20;

/// What two programs differ in, read apart from the window once the panels ask.
#[derive(Default)]
pub(super) struct Programs {
    /// The state of the bytes that `found` and `job` are of, and whether they were in the files.
    of: (Vec<u64>, bool),
    job: Option<Task<Option<ProgramDiff>>>,
    /// Stops `job` when set.
    stop: Arc<AtomicBool>,
    found: Option<ProgramDiff>,
}

impl Drop for Programs {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn kind_of(status: Status) -> ChangeKind {
    match status {
        Status::Added => ChangeKind::Added,
        Status::Removed => ChangeKind::Removed,
        Status::Changed => ChangeKind::Modified,
        Status::Moved => ChangeKind::Moved,
    }
}

/// Reads both files again; nothing when they are not programs with sections in the file.
fn read(paths: [std::path::PathBuf; 2]) -> anyhow::Result<Option<ProgramDiff>> {
    use firmware::Kind;
    for path in &paths {
        let kind = firmware::detect(path)?;
        if !matches!(kind, Kind::Elf | Kind::Pe | Kind::Coff | Kind::MachO) {
            return Ok(None);
        }
    }
    let report = firmware::compare([&paths[0], &paths[1]], &firmware::Options::default())?;
    Ok(report.program)
}

/// The side a symbol is shown on, and where it is in that file, by the section it is in.
fn symbol_offset(diff: &ProgramDiff, symbol: &SymbolChange) -> Option<(usize, u64)> {
    let side = usize::from(symbol.before.is_none());
    let symbol = [&symbol.before, &symbol.after][side].as_ref()?;
    let at = diff.sections.iter().find_map(|s| {
        let facts = [&s.before, &s.after][side].as_ref()?;
        let within = symbol.address.checked_sub(facts.address)?;
        (s.name == symbol.section && within < facts.file_size).then(|| facts.offset + within)
    });
    Some((side, at?))
}

/// The side a section is shown on, and where it is in that file.
fn section_offset(section: &SectionChange) -> Option<(usize, u64)> {
    let of = |side: usize| {
        let facts = [&section.before, &section.after][side].as_ref()?;
        (facts.file_size > 0).then_some((side, facts.offset))
    };
    of(0).or_else(|| of(1))
}

impl BinaryView {
    /// The section with the byte at `offset` on a side, of those that differ.
    fn section_at(&self, side: usize, offset: usize) -> Option<&SectionChange> {
        self.programs.found.as_ref()?.sections.iter().find(|s| {
            let facts = [&s.before, &s.after][side.min(1)].as_ref();
            facts.is_some_and(|f| (f.offset..f.offset + f.file_size).contains(&(offset as u64)))
        })
    }

    /// The side and the offset a section or a symbol is at.
    fn program_offset(&self, place: Place) -> Option<(usize, usize)> {
        let program = self.programs.found.as_ref()?;
        let (side, at) = match place {
            Place::Section(i) => section_offset(program.sections.get(i)?)?,
            Place::Symbol(i) => symbol_offset(program, program.symbols.get(i)?)?,
            _ => return None,
        };
        Some((side, at as usize))
    }

    /// The first symbol that only the right file has.
    #[cfg(test)]
    pub fn added_symbol(&self) -> Option<Place> {
        let program = self.programs.found.as_ref()?;
        let mut symbols = program.symbols.iter();
        let added = |s: &SymbolChange| s.before.is_none() && symbol_offset(program, s).is_some();
        symbols.position(added).map(Place::Symbol)
    }

    fn poll_programs(&mut self, ctx: &egui::Context) {
        let same_as_saved = self.state == self.saved;
        if self.programs.of.0 != self.state || self.programs.of.1 != same_as_saved {
            self.programs = Programs::default();
            self.programs.of = (self.state.clone(), same_as_saved);
            let small = self.data.iter().all(|d| d.len() <= MAX_PROGRAM);
            // The files are read again, so what is shown has to be what is saved.
            if let ([a, b], true, true) = (&self.paths[..], small, same_as_saved) {
                let paths = [a.clone(), b.clone()];
                let stop = self.programs.stop.clone();
                self.programs.job = Some(Task::start(move |_, _| {
                    let found = crate::core::cancel::run(stop, || read(paths));
                    found.unwrap_or(Ok(None))
                }));
            }
        }
        if let Some(job) = &mut self.programs.job {
            match job.poll() {
                Some(found) => {
                    self.programs.found = found.ok().flatten();
                    self.programs.job = None;
                }
                None => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
            }
        }
    }
}

fn range_text(range: &Range<usize>) -> String {
    match range.len() {
        0 | 1 => format!("0x{:08X}", range.start),
        _ => format!("0x{:08X}–0x{:08X}", range.start, range.end - 1),
    }
}

fn bytes_text(n: impl ToString) -> String {
    format!("{} B", n.to_string())
}

impl Navigable for BinaryView {
    fn sides(&self) -> usize {
        self.n()
    }

    /// A section, a symbol or a moved block is not copied: only the difference it starts in
    /// would be.
    fn can_copy(&self) -> bool {
        matches!(self.place(), Some(Place::Difference(_)))
    }

    fn outline_version(&mut self, ctx: &egui::Context) -> Option<u64> {
        self.poll_programs(ctx);
        let language = crate::i18n::current_language();
        let moved = self.moved.first().map(|m| (m.source.start, m.target.start));
        let found = self.programs.found.is_some();
        let lists = (self.diffs.len(), self.moved.len(), moved, found);
        Some(hash_of(&(self.serial, &self.state, lists, language)))
    }

    fn outline(&self) -> Outline {
        let mut out = Outline::default();
        let program = self.programs.found.as_ref();
        let sections = program.map_or(&[][..], |p| &p.sections);
        let grouped = !sections.is_empty() || !self.moved.is_empty();
        if let Some(program) = program.filter(|p| !p.sections.is_empty()) {
            out.push(0, tr("outline.sections"), String::new(), None);
            for (i, section) in sections.iter().enumerate() {
                let place = section_offset(section).map(|_| Place::Section(i));
                let size = match section.size_delta {
                    0 => String::new(),
                    delta => bytes_text(format!("{delta:+}")),
                };
                let item = out.push(1, &section.name, size, place);
                item.kind = Some(kind_of(section.status));
                item.marks.ambiguous = section.ambiguous;
                for (i, symbol) in program.symbols.iter().enumerate() {
                    let facts = symbol.before.as_ref().or(symbol.after.as_ref());
                    let Some(facts) = facts.filter(|f| f.section == section.name) else {
                        continue;
                    };
                    let place = symbol_offset(program, symbol).map(|_| Place::Symbol(i));
                    let address = format!("0x{:x}", facts.address);
                    let item = out.push(2, &symbol.name, address, place);
                    item.kind = Some(kind_of(symbol.status));
                    item.marks.ambiguous = symbol.ambiguous;
                }
            }
        }
        if grouped && !self.diffs.is_empty() {
            out.push(0, tr("outline.bytes"), String::new(), None);
        }
        for (i, range) in self.diffs.iter().enumerate() {
            let place = Some(Place::Difference(i));
            let name = range_text(range);
            let at = match self.section_at(0, range.start) {
                Some(section) => section.name.clone(),
                None => bytes_text(range.len()),
            };
            let item = out.push(usize::from(grouped), &name, at, place);
            let has = |p: usize| range.start < self.data[p].len();
            item.kind = Some(match (self.n(), has(0), has(self.n() - 1)) {
                (2, false, true) => ChangeKind::Added,
                (2, true, false) => ChangeKind::Removed,
                _ => ChangeKind::Modified,
            });
        }
        if !self.moved.is_empty() {
            out.push(0, tr("binary.moved_blocks"), String::new(), None);
        }
        for (i, m) in self.moved.iter().enumerate() {
            let name = format!("0x{:08X} → 0x{:08X}", m.source.start, m.target.start);
            let size = bytes_text(m.source.len());
            out.push(1, &name, size, Some(Place::Moved(i))).kind = Some(ChangeKind::Moved);
        }
        out.finish()
    }

    fn place(&self) -> Option<Place> {
        // What was chosen in the list, as long as the cursor is still there.
        if let Some((place, cursor)) = self.chosen {
            if self.cursor == Some(cursor) {
                return Some(place);
            }
        }
        self.cur.map(Place::Difference)
    }

    fn go_to_place(&mut self, place: Place) {
        match place {
            Place::Difference(i) => self.go_to_diff(i),
            Place::Moved(i) => {
                if let Some(m) = self.moved.get(i) {
                    let (from, start) = (m.from, m.source.start);
                    self.go_to(start);
                    self.scroll_side = Some(from);
                    self.pane = self.pane.map(|_| from);
                }
            }
            Place::Section(_) | Place::Symbol(_) => {
                if let Some((side, at)) = self.program_offset(place) {
                    self.go_to(at);
                    self.scroll_side = Some(side);
                    self.pane = self.pane.map(|_| side);
                }
            }
            _ => {}
        }
        self.chosen = self.cursor.map(|cursor| (place, cursor));
    }

    fn details(&self, place: Place) -> Details {
        let mut out = Details::default();
        let at = match place {
            Place::Difference(i) => self.diffs.get(i).cloned(),
            Place::Moved(i) => self.moved.get(i).map(|m| m.source.clone()),
            Place::Section(_) | Place::Symbol(_) => {
                self.program_offset(place).map(|(_, at)| at..at + 1)
            }
            _ => None,
        };
        let Some(range) = at else { return out };
        out.fact(tr("label.offset"), range_text(&range));
        if let Place::Moved(i) = place {
            let m = &self.moved[i];
            out.fact(tr("col.size"), bytes_text(range.len()));
            let of = [
                ("side", side_name(m.to, self.n()).to_owned()),
                ("offset", format!("{:08X}", m.target.start)),
            ];
            out.why.push(trf("binary.moved_at", &of));
            return out;
        }
        if let Place::Section(_) | Place::Symbol(_) = place {
            self.program_details(place, &mut out);
        } else {
            out.fact(tr("col.size"), bytes_text(range.len()));
            if let Some(section) = self.section_at(0, range.start) {
                out.fact(tr("inspector.section"), section.name.clone());
            }
            let lens: Vec<usize> = self.data.iter().map(|d| d.len()).collect();
            let ends = lens.iter().any(|&len| len <= range.start);
            let key = match ends {
                true => "explain.past_end",
                false => "explain.bytes_differ",
            };
            out.why.push(tr(key).into());
        }
        // The line of 16 bytes each side has there.
        let line = range.start / 16 * 16;
        for (p, data) in self.data.iter().enumerate() {
            let Some(bytes) = data.get(line..(line + 32).min(data.len())) else {
                continue;
            };
            let rows: Vec<String> = bytes
                .chunks(16)
                .enumerate()
                .map(|(i, row)| {
                    let hex: Vec<String> = row.iter().map(|b| format!("{b:02X}")).collect();
                    format!("{:08X}  {}", line + i * 16, hex.join(" "))
                })
                .collect();
            if !rows.is_empty() {
                out.excerpts.push((p, rows.join("\n")));
            }
        }
        out
    }
}

impl BinaryView {
    /// What differs in a section or a symbol of the list.
    fn program_details(&self, place: Place, out: &mut Details) {
        let Some(program) = &self.programs.found else {
            return;
        };
        let told = |out: &mut Details, name: &str, status: Status, changed: &[&str]| {
            out.fact(tr("col.name"), name);
            let mut parts = vec![tr(kind_of(status).word_key()).to_owned()];
            // The same words as in the reports, which name the facts in English.
            parts.extend(changed.iter().map(|c| c.replace('_', " ")));
            out.why.push(parts.join(" · "));
        };
        if let Place::Symbol(i) = place {
            let Some(symbol) = program.symbols.get(i) else {
                return;
            };
            told(out, &symbol.name, symbol.status, &symbol.changed);
            for (side, facts) in [&symbol.before, &symbol.after].into_iter().enumerate() {
                if let Some(f) = facts {
                    let size = f.size.map_or(String::new(), |s| format!(" · {s} B"));
                    let text = format!("0x{:x} · {}{size}", f.address, f.section);
                    out.fact(side_name(side, 2), text);
                }
            }
        }
        if let Place::Section(i) = place {
            let Some(section) = program.sections.get(i) else {
                return;
            };
            told(out, &section.name, section.status, &section.changed);
            for (side, facts) in [&section.before, &section.after].into_iter().enumerate() {
                if let Some(f) = facts {
                    let text = format!("0x{:x} · {} B · {}", f.address, f.size, f.access);
                    out.fact(side_name(side, 2), text);
                }
            }
        }
    }
}
