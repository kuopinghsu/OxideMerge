//! ELF executables, shared objects, object files and cores: their headers, segments, sections,
//! symbols and the libraries they need, read once for the text shown of a file and for the
//! comparison of two ([`firmware`](crate::core::firmware)).

use super::{piece, MAX_OUTPUT, MAX_PART, MAX_SECTIONS, MAX_SYMBOLS};
use anyhow::{bail, Result};
use std::fs::File;
use std::path::Path;

/// The most libraries listed that a program needs.
const MAX_NEEDED: usize = 4096;
/// The longest name kept, in bytes: a damaged file may have one of many megabytes, for each of
/// its symbols.
const MAX_NAME: usize = 4096;
/// The most symbol tables read. A file has two at most.
const MAX_TABLES: usize = 64;

/// An ELF file as read. A file may claim anything of itself, so what does not fit in it is left
/// out or zero.
pub(crate) struct Elf {
    pub wide: bool,
    pub little: bool,
    pub kind: String,
    pub machine: u64,
    abi: u8,
    abi_version: u8,
    version: u64,
    pub entry: u64,
    pub flags: u64,
    header_size: u64,
    phoff: u64,
    ph_count: u64,
    ph_size: u64,
    shoff: u64,
    /// The sections the file says there are.
    pub section_count: usize,
    /// How many of `sections` are listed.
    listed: usize,
    section_size: usize,
    /// Whether `segments` has all that the file says it has.
    pub all_segments: bool,
    pub segments: Vec<Segment>,
    /// The program that loads a dynamically linked one.
    pub interpreter: Option<String>,
    pub sections: Vec<Section>,
    pub tables: Vec<SymbolTable>,
    /// The shared libraries it asks for, in the order it does.
    pub needed: Vec<String>,
    pub soname: Option<String>,
    /// Where it looks for libraries (`RPATH` or `RUNPATH`).
    pub search_path: Option<String>,
}

pub(crate) struct Segment {
    pub kind: u64,
    pub flags: u64,
    pub offset: u64,
    pub vaddr: u64,
    pub paddr: u64,
    pub filesz: u64,
    pub memsz: u64,
    align: u64,
}

pub(crate) struct Section {
    pub name: String,
    pub kind: u64,
    pub flags: u64,
    pub addr: u64,
    pub offset: u64,
    pub size: u64,
    pub align: u64,
    entsize: u64,
    pub link: usize,
    info: u64,
}

pub(crate) struct SymbolTable {
    pub name: String,
    /// By name, then by the rest.
    pub symbols: Vec<Symbol>,
    /// Marks of where code or data starts, left out.
    mapping: usize,
    /// Past [`MAX_SYMBOLS`].
    pub unlisted: usize,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Symbol {
    pub name: String,
    pub value: u64,
    pub size: u64,
    pub info: u8,
    pub other: u8,
    pub section: String,
}

impl Elf {
    /// The sections that are listed.
    pub fn listed(&self) -> &[Section] {
        &self.sections[..self.listed]
    }

    /// Whether the full symbol table was taken out, as `strip` does.
    pub fn stripped(&self) -> bool {
        !self.sections.iter().any(|s| s.kind == 2)
    }

    /// Whether it carries DWARF debug information.
    pub fn has_debug_info(&self) -> bool {
        self.sections
            .iter()
            .any(|s| s.name == ".debug_info" || s.name == ".zdebug_info")
    }
}

/// How much of a file is listed.
pub(crate) struct Limits {
    pub sections: usize,
    /// Of each symbol table.
    pub symbols: usize,
    /// About so many bytes of names, those of a symbol and of its section for each symbol.
    pub names: usize,
}

/// What is listed in the text of a file, which has no room for more.
pub(super) const IN_TEXT: Limits = Limits {
    sections: MAX_SECTIONS,
    symbols: MAX_SYMBOLS,
    names: MAX_OUTPUT,
};

/// Reads the headers and tables of the ELF file at `path`. A program or a core file can be very
/// large, so only its headers, the table of its sections, the program's interpreter and its
/// symbol, string and dynamic tables are read, each at most `MAX_PART`.
pub(crate) fn read(path: &Path, limits: &Limits) -> Result<Elf> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let header = piece(&mut file, 0, 64, len)?;
    if header.len() < 64 || header[..4] != *b"\x7fELF" {
        bail!("not an ELF file");
    }
    let wide = match header[4] {
        1 => false,
        2 => true,
        other => bail!("unknown ELF class {other}"),
    };
    let little = match header[5] {
        1 => true,
        2 => false,
        other => bail!("unknown ELF byte order {other}"),
    };
    let number = |bytes: &[u8]| -> u64 {
        let mut value = 0u64;
        for (i, b) in bytes.iter().enumerate() {
            let shift = if little { i } else { bytes.len() - 1 - i } * 8;
            value |= (*b as u64) << shift;
        }
        value
    };
    // A number of a header or a table entry, whose size was checked.
    let at = |bytes: &[u8], offset: usize, size: usize| number(&bytes[offset..offset + size]);
    let native = if wide { 8 } else { 4 };
    let head = |offset: usize, size: usize| at(&header, offset, size);
    let offsets = if wide {
        (24, 32, 40, 48, 52)
    } else {
        (24, 28, 32, 36, 40)
    };
    let (entry_o, phoff_o, shoff_o, flags_o, sizes_o) = offsets;
    let kind = match head(16, 2) {
        0 => "none".to_string(),
        1 => "relocatable".to_string(),
        2 => "executable".to_string(),
        3 => "shared object".to_string(),
        4 => "core".to_string(),
        other => format!("type {other}"),
    };
    let mut elf = Elf {
        wide,
        little,
        kind,
        machine: head(18, 2),
        abi: header[7],
        abi_version: header[8],
        version: head(20, 4),
        entry: head(entry_o, native),
        flags: head(flags_o, 4),
        header_size: head(sizes_o, 2),
        phoff: head(phoff_o, native),
        ph_size: head(sizes_o + 2, 2),
        ph_count: head(sizes_o + 4, 2),
        shoff: head(shoff_o, native),
        section_size: head(sizes_o + 6, 2) as usize,
        section_count: head(sizes_o + 8, 2) as usize,
        listed: 0,
        all_segments: false,
        segments: Vec::new(),
        interpreter: None,
        sections: Vec::new(),
        tables: Vec::new(),
        needed: Vec::new(),
        soname: None,
        search_path: None,
    };
    let mut names_index = head(sizes_o + 10, 2) as usize;
    let first_section = |file: &mut File| -> Result<Option<Vec<u8>>> {
        let size = head(sizes_o + 6, 2);
        if head(shoff_o, native) == 0 || size < if wide { 64 } else { 40 } {
            return Ok(None);
        }
        let first = piece(file, head(shoff_o, native), size, len)?;
        Ok((first.len() as u64 == size).then_some(first))
    };
    // A number of segments that does not fit the header is in the first section.
    let mut segment_count = Some(elf.ph_count);
    if elf.ph_count == 0xffff {
        let first = first_section(&mut file)?;
        segment_count = first
            .map(|s| at(&s, if wide { 44 } else { 28 }, 4))
            .filter(|count| *count > 0);
        elf.ph_count = segment_count.unwrap_or(elf.ph_count);
    }

    // The program headers: the segments the program is loaded as.
    let ph_size = elf.ph_size as usize;
    if elf.ph_count > 0 && ph_size >= if wide { 56 } else { 32 } {
        let count = (elf.ph_count as usize).min(MAX_SECTIONS);
        let headers = piece(&mut file, elf.phoff, (count * ph_size) as u64, len)?;
        for h in headers.chunks_exact(ph_size) {
            let of = |wide_o: usize, narrow_o: usize| {
                at(h, if wide { wide_o } else { narrow_o }, native)
            };
            let segment = Segment {
                kind: at(h, 0, 4),
                flags: at(h, if wide { 4 } else { 24 }, 4),
                offset: of(8, 4),
                vaddr: of(16, 8),
                paddr: of(24, 12),
                filesz: of(32, 16),
                memsz: of(40, 20),
                align: of(48, 28),
            };
            if segment.kind == 3 && elf.interpreter.is_none() {
                let path = piece(&mut file, segment.offset, segment.filesz.min(4096), len)?;
                elf.interpreter = Some(c_string(&path, 0));
            }
            elf.segments.push(segment);
        }
    }
    elf.all_segments = segment_count == Some(elf.segments.len() as u64);

    // All of them, listed or not: the tables of names and symbols are usually the last. Numbers
    // that do not fit the header are in the first one.
    let size = elf.section_size;
    let known = size >= if wide { 64 } else { 40 };
    if elf.shoff > 0 && known && (elf.section_count == 0 || names_index == 0xffff) {
        if let Some(first) = first_section(&mut file)? {
            let (count_o, link_o) = if wide { (32, 40) } else { (20, 24) };
            if elf.section_count == 0 {
                let most = (len - elf.shoff) / size as u64;
                elf.section_count = at(&first, count_o, native).min(most) as usize;
            }
            if names_index == 0xffff {
                names_index = at(&first, link_o, 4) as usize;
            }
        }
    }
    let count = elf.section_count as u64;
    let table = piece(&mut file, elf.shoff, count.saturating_mul(size as u64), len)?;
    let mut name_offsets = Vec::new();
    // An entry shorter than a section's fields holds none.
    if known {
        for (n, s) in table.chunks_exact(size).enumerate() {
            crate::core::cancel::check_every(n, 1 << 14);
            let of = |wide_o: usize, narrow_o: usize| {
                at(s, if wide { wide_o } else { narrow_o }, native)
            };
            name_offsets.push(at(s, 0, 4) as usize);
            elf.sections.push(Section {
                name: String::new(),
                kind: at(s, 4, 4),
                flags: of(8, 8),
                addr: of(16, 12),
                offset: of(24, 16),
                size: of(32, 20),
                link: at(s, if wide { 40 } else { 24 }, 4) as usize,
                info: at(s, if wide { 44 } else { 28 }, 4),
                align: of(48, 32),
                entsize: of(56, 36),
            });
        }
    }
    // The names of the sections are in the section the header points at.
    let names = match elf.sections.get(names_index) {
        Some(s) if s.offset.checked_add(s.size).is_some_and(|end| end <= len) => {
            piece(&mut file, s.offset, s.size, len)?
        }
        _ => Vec::new(),
    };
    let mut named = 0;
    for (section, offset) in elf.sections.iter_mut().zip(name_offsets) {
        if named <= limits.names {
            section.name = c_string(&names, offset);
            named += section.name.len();
        }
    }
    elf.listed = elf.sections.len().min(limits.sections);

    if limits.symbols > 0 {
        elf.tables = symbols(&mut file, &elf, len, &number, limits)?;
    }
    dynamic(&mut file, &mut elf, len, &number)?;
    Ok(elf)
}

/// The symbols of each symbol table, the full one and the one for dynamic linking.
fn symbols(
    file: &mut File,
    elf: &Elf,
    len: u64,
    number: &dyn Fn(&[u8]) -> u64,
    limits: &Limits,
) -> Result<Vec<SymbolTable>> {
    let entry_size = if elf.wide { 24 } else { 16 };
    // All the symbol tables, with their names, are read up to this much together, so that a file
    // of many tables that share one long table of names cannot take long to read.
    let mut budget = 4 * MAX_PART;
    // At least how long the lines of the symbols are.
    let mut listed = 0usize;
    let mut tables = Vec::new();
    // The section indexes that do not fit the symbols' 16 bits, by the table they are for.
    let mut wide_tables = std::collections::HashMap::new();
    for section in elf.sections.iter().filter(|s| s.kind == 18) {
        wide_tables.entry(section.link).or_insert(section);
    }
    for (table_index, table) in elf.sections.iter().enumerate() {
        if !matches!(table.kind, 2 | 11) {
            continue;
        }
        if tables.len() == MAX_TABLES {
            break;
        }
        let entries = piece(file, table.offset, table.size.min(budget), len)?;
        budget -= entries.len() as u64;
        // What the file has of it.
        let whole = table.size.min(len.saturating_sub(table.offset)) / entry_size as u64;
        let wide_indexes = match wide_tables.get(&table_index) {
            Some(s) => piece(file, s.offset, s.size.min(budget), len)?,
            None => Vec::new(),
        };
        budget -= wide_indexes.len() as u64;
        let names = elf.sections.get(table.link).filter(|s| s.kind == 3);
        let names_size = names.map_or(0, |s| s.size);
        let strings = match names {
            Some(s) => piece(file, s.offset, s.size.min(budget), len)?,
            None => Vec::new(),
        };
        budget -= strings.len() as u64;
        let mut out = SymbolTable {
            name: table.name.clone(),
            symbols: Vec::new(),
            mapping: 0,
            unlisted: (whole as usize).saturating_sub((entries.len() / entry_size).max(1)),
        };
        // The first entry of a table is always empty.
        for (n, entry) in entries.chunks_exact(entry_size).enumerate().skip(1) {
            crate::core::cancel::check_every(n, 1 << 14);
            let read = |o: usize, n: usize| number(&entry[o..o + n]);
            let (value, size, info, other, index) = if elf.wide {
                (read(8, 8), read(16, 8), entry[4], entry[5], read(6, 2))
            } else {
                (read(4, 4), read(8, 4), entry[12], entry[13], read(14, 2))
            };
            let Some(name) = name_in(&strings, names_size, read(0, 4) as usize) else {
                out.unlisted += 1;
                continue;
            };
            // A section's own symbol has no name; the section table already lists it.
            if name.is_empty() {
                continue;
            }
            // The marks ARM and RISC-V assemblers put where code or data starts (`$x`, `$d`,
            // `$t.n`, `$xrv32i2p1…`) say nothing of the program and change with every build.
            if info == 0 && name.starts_with('$') {
                out.mapping += 1;
                continue;
            }
            if out.symbols.len() == limits.symbols || listed > limits.names {
                out.unlisted += 1;
                continue;
            }
            let named = |i: u64| {
                elf.sections
                    .get(i as usize)
                    .map_or_else(|| format!("[{i}]"), |s| s.name.clone())
            };
            let section = match index {
                0 => "UND".to_string(),
                0xfff1 => "ABS".to_string(),
                0xfff2 => "COMMON".to_string(),
                // The index is in the table of wide indexes, at the symbol's place.
                0xffff => wide_indexes
                    .get(n * 4..n * 4 + 4)
                    .map_or_else(|| "XINDEX".to_string(), |i| named(number(i))),
                i @ 0xff00.. => format!("reserved 0x{i:x}"),
                i => named(i),
            };
            listed += name.len().max(32) + section.len() + 64;
            out.symbols.push(Symbol {
                name,
                value,
                size,
                info,
                other,
                section,
            });
        }
        out.symbols.sort();
        tables.push(out);
    }
    Ok(tables)
}

/// The libraries a dynamically linked file needs, from its dynamic table: the section of it, or
/// in a file without sections, the segment.
fn dynamic(file: &mut File, elf: &mut Elf, len: u64, number: &dyn Fn(&[u8]) -> u64) -> Result<()> {
    let native = if elf.wide { 8 } else { 4 };
    let section = elf.sections.iter().find(|s| s.kind == 6);
    let (offset, size) = match (section, elf.segments.iter().find(|s| s.kind == 2)) {
        (Some(s), _) => (s.offset, s.size),
        (None, Some(s)) => (s.offset, s.filesz),
        (None, None) => return Ok(()),
    };
    let strings_section = section.and_then(|s| elf.sections.get(s.link));
    let table = piece(file, offset, size.min(1 << 20), len)?;
    let entries: Vec<(u64, u64)> = table
        .chunks_exact(2 * native)
        .map(|e| (number(&e[..native]), number(&e[native..])))
        .take_while(|&(tag, _)| tag != 0)
        .collect();
    let value = |tag: u64| entries.iter().find(|e| e.0 == tag).map(|e| e.1);
    let strings = match strings_section.filter(|s| s.kind == 3) {
        Some(s) => piece(file, s.offset, s.size, len)?,
        None => {
            // The table gives the address its strings are loaded at, not where they are.
            let place = value(5).and_then(|address| {
                let s = elf
                    .segments
                    .iter()
                    .find(|s| s.kind == 1 && address >= s.vaddr && address - s.vaddr < s.filesz)?;
                s.offset.checked_add(address - s.vaddr)
            });
            match place {
                Some(place) => piece(file, place, value(10).unwrap_or(0), len)?,
                None => Vec::new(),
            }
        }
    };
    let text = |offset: u64| {
        let name = c_string(&strings, usize::try_from(offset).unwrap_or(usize::MAX));
        (!name.is_empty()).then_some(name)
    };
    elf.needed = entries
        .iter()
        .filter(|e| e.0 == 1)
        .take(MAX_NEEDED)
        .filter_map(|e| text(e.1))
        .collect();
    elf.soname = value(14).and_then(text);
    elf.search_path = value(29).or_else(|| value(15)).and_then(text);
    Ok(())
}

/// The header, section table and symbols of an ELF file, as lines. Addresses and sizes are
/// written in full so that two builds of the same program line up line by line, and the symbols
/// of each symbol table are sorted by name, so that a symbol that moved is one changed line.
pub(super) fn text(elf: &Elf) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "ELF {} {} {}\n",
        if elf.wide { "64-bit" } else { "32-bit" },
        if elf.little {
            "little-endian"
        } else {
            "big-endian"
        },
        elf.kind
    ));
    out.push_str(&format!("Machine: {}\n", machine_name(elf.machine)));
    out.push_str(&format!(
        "ABI: {} version {}\n",
        abi_name(elf.abi),
        elf.abi_version
    ));
    out.push_str(&format!("Version: {}\n", elf.version));
    out.push_str(&format!("Entry point: 0x{:016x}\n", elf.entry));
    out.push_str(&format!("Flags: 0x{:08x}\n", elf.flags));
    out.push_str(&format!("Header size: {}\n", elf.header_size));
    out.push_str(&format!(
        "Program headers: {} of {} bytes at 0x{:x}\n",
        elf.ph_count, elf.ph_size, elf.phoff
    ));
    out.push_str(&format!(
        "Section headers: {} of {} bytes at 0x{:x}\n",
        elf.section_count, elf.section_size, elf.shoff
    ));

    if elf.ph_count > 0 && elf.ph_size >= if elf.wide { 56 } else { 32 } {
        out.push_str("\nProgram headers:\n");
        let mut interpreter = elf.interpreter.as_ref();
        for (i, s) in elf.segments.iter().enumerate() {
            out.push_str(&format!(
                "[{i:3}] {:<14} off 0x{:08x} vaddr 0x{:016x} paddr 0x{:016x} filesz {:>10} memsz {:>10} align {:>6} flags {}\n",
                segment_type(s.kind),
                s.offset,
                s.vaddr,
                s.paddr,
                s.filesz,
                s.memsz,
                s.align,
                segment_flags(s.flags),
            ));
            if s.kind == 3 {
                if let Some(path) = interpreter.take() {
                    out.push_str(&format!("      interpreter {path}\n"));
                }
            }
        }
    }

    out.push_str("\nSections:\n");
    for (i, s) in elf.listed().iter().enumerate() {
        out.push_str(&format!(
            "[{i:3}] {:<20} {:<14} addr 0x{:016x} off 0x{:08x} size {:>10} align {:>5} entsize {:>4} link {} info {} flags {}\n",
            s.name,
            section_type(s.kind),
            s.addr,
            s.offset,
            s.size,
            s.align,
            s.entsize,
            s.link,
            s.info,
            section_flags(s.flags),
        ));
    }

    // Only a dynamically linked file has any of these.
    if !elf.needed.is_empty() || elf.soname.is_some() || elf.search_path.is_some() {
        out.push_str("\nDynamic linking:\n");
        if let Some(name) = &elf.soname {
            out.push_str(&format!("name {name}\n"));
        }
        if let Some(path) = &elf.search_path {
            out.push_str(&format!("search path {path}\n"));
        }
        for name in &elf.needed {
            out.push_str(&format!("needs {name}\n"));
        }
    }

    for table in &elf.tables {
        // The text is cut to `MAX_OUTPUT` in the end; nothing past it is worth making.
        if out.len() > MAX_OUTPUT {
            break;
        }
        out.push_str(&format!(
            "\nSymbols in {}: {}\n",
            table.name,
            table.symbols.len()
        ));
        for s in &table.symbols {
            if out.len() > MAX_OUTPUT {
                break;
            }
            out.push_str(&format!(
                "{:<32} addr 0x{:016x} size {:>8} {:<7} {:<6} {:<9} {}\n",
                s.name,
                s.value,
                s.size,
                symbol_type(s.info & 0xf),
                symbol_binding(s.info >> 4),
                symbol_visibility(s.other & 0x3),
                s.section,
            ));
        }
        if table.mapping > 0 {
            out.push_str(&format!("({} mapping symbols left out)\n", table.mapping));
        }
        if table.unlisted > 0 {
            out.push_str(&format!("... {} more symbols not listed\n", table.unlisted));
        }
    }
    out
}

/// The name at `offset` of a table of strings that is `size` long and of which `table` was read;
/// nothing for one that is in the rest, or goes on there.
pub(crate) fn name_in(table: &[u8], size: u64, offset: usize) -> Option<String> {
    let cut = (table.len() as u64) < size && (offset as u64) < size;
    if cut {
        let rest = table.get(offset..).unwrap_or_default();
        let most = &rest[..rest.len().min(MAX_NAME)];
        if rest.len() <= MAX_NAME && !most.contains(&0) {
            return None;
        }
    }
    Some(c_string(table, offset))
}

/// The text from `offset` in a table of strings, to the zero byte that ends it, or as much of it
/// as [`MAX_NAME`] says.
pub(crate) fn c_string(table: &[u8], offset: usize) -> String {
    let rest = table.get(offset..).unwrap_or_default();
    let most = &rest[..rest.len().min(MAX_NAME)];
    let end = most.iter().position(|&b| b == 0);
    let mut out = String::from_utf8_lossy(&most[..end.unwrap_or(most.len())]).into_owned();
    if end.is_none() && rest.len() > MAX_NAME {
        out.push('…');
    }
    out
}

pub(crate) fn segment_type(value: u64) -> String {
    match value {
        0 => "NULL".into(),
        1 => "LOAD".into(),
        2 => "DYNAMIC".into(),
        3 => "INTERP".into(),
        4 => "NOTE".into(),
        5 => "SHLIB".into(),
        6 => "PHDR".into(),
        7 => "TLS".into(),
        0x6474e550 => "GNU_EH_FRAME".into(),
        0x6474e551 => "GNU_STACK".into(),
        0x6474e552 => "GNU_RELRO".into(),
        0x6474e553 => "GNU_PROPERTY".into(),
        0x70000001 => "ARM_EXIDX".into(),
        0x70000003 => "RISCV_ATTRIBUTES".into(),
        other => format!("0x{other:x}"),
    }
}

/// The flags of a segment as the letters `readelf` uses: read, write, execute.
pub(crate) fn segment_flags(value: u64) -> String {
    [(4, 'R'), (2, 'W'), (1, 'E')]
        .iter()
        .map(|&(bit, letter)| if value & bit != 0 { letter } else { '-' })
        .collect()
}

pub(crate) fn symbol_type(value: u8) -> String {
    match value {
        0 => "NOTYPE".into(),
        1 => "OBJECT".into(),
        2 => "FUNC".into(),
        3 => "SECTION".into(),
        4 => "FILE".into(),
        5 => "COMMON".into(),
        6 => "TLS".into(),
        10 => "IFUNC".into(),
        other => format!("type{other}"),
    }
}

pub(crate) fn symbol_binding(value: u8) -> String {
    match value {
        0 => "LOCAL".into(),
        1 => "GLOBAL".into(),
        2 => "WEAK".into(),
        10 => "UNIQUE".into(),
        other => format!("bind{other}"),
    }
}

fn symbol_visibility(value: u8) -> &'static str {
    match value {
        1 => "INTERNAL",
        2 => "HIDDEN",
        3 => "PROTECTED",
        _ => "DEFAULT",
    }
}

pub(crate) fn machine_name(value: u64) -> String {
    match value {
        0 => "none".into(),
        3 => "x86".into(),
        8 => "MIPS".into(),
        20 => "PowerPC".into(),
        21 => "PowerPC 64-bit".into(),
        22 => "S/390".into(),
        40 => "ARM".into(),
        42 => "SuperH".into(),
        43 => "SPARC v9".into(),
        50 => "IA-64".into(),
        62 => "x86-64".into(),
        183 => "AArch64".into(),
        243 => "RISC-V".into(),
        other => format!("machine {other}"),
    }
}

fn abi_name(value: u8) -> String {
    match value {
        0 => "System V".into(),
        1 => "HP-UX".into(),
        2 => "NetBSD".into(),
        3 => "Linux".into(),
        6 => "Solaris".into(),
        9 => "FreeBSD".into(),
        12 => "OpenBSD".into(),
        other => format!("ABI {other}"),
    }
}

pub(crate) fn section_type(value: u64) -> String {
    match value {
        0 => "NULL".into(),
        1 => "PROGBITS".into(),
        2 => "SYMTAB".into(),
        3 => "STRTAB".into(),
        4 => "RELA".into(),
        5 => "HASH".into(),
        6 => "DYNAMIC".into(),
        7 => "NOTE".into(),
        8 => "NOBITS".into(),
        9 => "REL".into(),
        11 => "DYNSYM".into(),
        14 => "INIT_ARRAY".into(),
        15 => "FINI_ARRAY".into(),
        16 => "PREINIT_ARRAY".into(),
        17 => "GROUP".into(),
        18 => "SYMTAB_SHNDX".into(),
        0x6ffffff6 => "GNU_HASH".into(),
        0x6ffffffe => "GNU_VERNEED".into(),
        0x6fffffff => "GNU_VERSYM".into(),
        other => format!("0x{other:x}"),
    }
}

/// The flags of a section as the letters `readelf` uses.
pub(crate) fn section_flags(value: u64) -> String {
    let mut out = String::new();
    for (bit, letter) in [
        (0x1, 'W'),
        (0x2, 'A'),
        (0x4, 'X'),
        (0x10, 'M'),
        (0x20, 'S'),
        (0x40, 'I'),
        (0x80, 'L'),
        (0x200, 'G'),
        (0x400, 'T'),
    ] {
        if value & bit != 0 {
            out.push(letter);
        }
    }
    if out.is_empty() {
        out.push('-');
    }
    out
}
