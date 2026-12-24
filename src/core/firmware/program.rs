//! What an executable, a library, an object file or a linker map says of a program: the parts
//! compared of any of them, whichever format it was read from.

use super::super::extract::elf::{self, Elf};
use anyhow::Result;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::path::Path;

/// Symbols kept of one program.
pub const MAX_SYMBOLS: usize = 400_000;
/// The bytes of all names kept of one program: a damaged file may give each symbol a very long
/// one.
pub const MAX_NAMES: usize = 256 << 20;
/// Sections kept of an ELF file.
const MAX_SECTIONS: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Elf,
    Pe,
    Coff,
    MachO,
    LinkerMap,
}

impl Format {
    pub fn label(self) -> &'static str {
        match self {
            Format::Elf => "ELF",
            Format::Pe => "PE",
            Format::Coff => "COFF",
            Format::MachO => "Mach-O",
            Format::LinkerMap => "linker map",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    pub kind: String,
    /// `r`, `w` and `x` where it may be read, written and executed.
    pub access: String,
    pub address: u64,
    /// Bytes in memory.
    pub size: u64,
    /// Bytes in the file; less than `size` where memory is only cleared, as `.bss` is.
    pub file_size: u64,
    pub offset: u64,
    /// Where a linker map says its bytes are loaded, when that is not where it runs.
    pub load_address: Option<u64>,
    pub align: u64,
    /// SHA-256 of the bytes in the file.
    pub content: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Symbol {
    pub name: String,
    pub kind: String,
    pub section: String,
    pub binding: String,
    /// None in the formats that do not give it.
    pub size: Option<u64>,
    pub address: u64,
}

/// Bytes an object file brought to an output section, as a linker map lists them.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Contribution {
    pub object: String,
    pub section: String,
    pub size: u64,
}

/// Where part of a program is in memory while it runs, and where its bytes are loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Load {
    pub address: u64,
    pub size: u64,
    pub load_address: u64,
    pub file_size: u64,
}

/// A named range of memory, such as the flash or RAM of a chip.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Region {
    pub name: String,
    #[serde(serialize_with = "super::hex_address")]
    pub origin: u64,
    pub length: u64,
}

#[derive(Clone, Debug)]
pub struct Program {
    pub format: Format,
    /// Facts of the header by name, in the order they are shown.
    pub properties: Vec<(&'static str, String)>,
    pub sections: Vec<Section>,
    pub symbols: Vec<Symbol>,
    /// Symbols left out for want of room, so a symbol that seems absent may be one of them.
    pub symbols_omitted: usize,
    /// Bytes of the names in `symbols`.
    names: usize,
    /// Other parts than symbols were left out, as a warning says.
    pub cut: bool,
    pub libraries: Vec<String>,
    pub objects: Vec<Contribution>,
    pub loads: Vec<Load>,
    /// The memory a linker map describes.
    pub regions: Vec<Region>,
    /// What tells the lines of a linker map that were not understood from other ones.
    pub not_understood: u64,
    /// What tells where a linker map places the sections of each object file, and how large
    /// each is, from other maps: `objects` has only their sums.
    pub placed: u64,
    pub warnings: Vec<String>,
}

impl Program {
    pub fn new(format: Format) -> Program {
        Program {
            format,
            properties: Vec::new(),
            sections: Vec::new(),
            symbols: Vec::new(),
            symbols_omitted: 0,
            names: 0,
            cut: false,
            libraries: Vec::new(),
            objects: Vec::new(),
            loads: Vec::new(),
            regions: Vec::new(),
            not_understood: 0,
            placed: 0,
            warnings: Vec::new(),
        }
    }

    pub fn symbol(&mut self, symbol: Symbol) {
        let names = self.names + symbol.name.len() + symbol.section.len();
        if self.symbols.len() < MAX_SYMBOLS && names <= MAX_NAMES {
            self.names = names;
            self.symbols.push(symbol);
        } else {
            self.symbols_omitted += 1;
        }
    }
}

pub fn yes_no(value: bool) -> String {
    if value { "yes" } else { "no" }.into()
}

/// The digest of the bytes each section has in the file, read in pieces. A damaged file may
/// have thousands of sections that each claim all of it, so no more is read in total than twice
/// the file; a section past that is left without a digest, and a warning says so.
pub fn digest_sections(file: &mut File, program: &mut Program) -> Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    let len = file.metadata()?.len();
    let mut budget = len.saturating_mul(2);
    let mut left_out = 0usize;
    let mut outside = 0usize;
    let mut buffer = vec![0u8; 1 << 16];
    for section in &mut program.sections {
        if section.file_size == 0 {
            continue;
        }
        let fits = section
            .offset
            .checked_add(section.file_size)
            .is_some_and(|end| end <= len);
        if !fits {
            outside += 1;
            continue;
        }
        if section.file_size > budget {
            left_out += 1;
            continue;
        }
        budget -= section.file_size;
        file.seek(SeekFrom::Start(section.offset))?;
        let mut hash = Sha256::new();
        let mut left = section.file_size;
        while left > 0 {
            super::super::cancel::check();
            let take = left.min(buffer.len() as u64) as usize;
            file.read_exact(&mut buffer[..take])?;
            hash.update(&buffer[..take]);
            left -= take as u64;
        }
        section.content = Some(super::super::fsutil::hex(&hash.finalize()));
    }
    if outside > 0 {
        program.warnings.push(format!(
            "{outside} sections lie outside the file, so their contents were not compared"
        ));
    }
    if left_out > 0 {
        program.warnings.push(format!(
            "{left_out} sections overlap others too often for their contents to be compared"
        ));
    }
    Ok(())
}

/// Reads the ELF file at `path`.
pub fn elf(path: &Path) -> Result<Program> {
    let limits = elf::Limits {
        sections: MAX_SECTIONS,
        symbols: MAX_SYMBOLS,
        names: MAX_NAMES,
    };
    let e = elf::read(path, &limits)?;
    let mut out = Program::new(Format::Elf);
    out.properties = vec![
        ("class", if e.wide { "64-bit" } else { "32-bit" }.into()),
        (
            "byte_order",
            if e.little {
                "little-endian"
            } else {
                "big-endian"
            }
            .into(),
        ),
        ("type", e.kind.clone()),
        ("machine", elf::machine_name(e.machine)),
        ("entry", format!("0x{:x}", e.entry)),
        ("flags", format!("0x{:08x}", e.flags)),
        ("symbols_stripped", yes_no(e.stripped())),
        ("debug_information", yes_no(e.has_debug_info())),
    ];
    for (name, value) in [
        ("interpreter", &e.interpreter),
        ("library_name", &e.soname),
        ("library_search_path", &e.search_path),
    ] {
        if let Some(value) = value {
            out.properties.push((name, value.clone()));
        }
    }
    if e.section_count > e.listed().len() {
        out.cut = true;
        out.warnings.push(format!(
            "{} of {} sections were read",
            e.listed().len(),
            e.section_count
        ));
    }
    // The first section of every file is an empty one.
    for s in e.listed().iter().filter(|s| s.kind != 0) {
        let nobits = s.kind == 8;
        let allocated = s.flags & 2 != 0;
        let mut access = String::new();
        if allocated {
            access.push('r');
            for (bit, letter) in [(1, 'w'), (4, 'x')] {
                if s.flags & bit != 0 {
                    access.push(letter);
                }
            }
            if let Some(load) = load_of(&e, s.addr, s.size, nobits) {
                out.loads.push(load);
            }
        }
        out.sections.push(Section {
            name: s.name.clone(),
            kind: elf::section_type(s.kind),
            access,
            address: s.addr,
            size: s.size,
            file_size: if nobits { 0 } else { s.size },
            offset: s.offset,
            align: s.align,
            load_address: None,
            content: None,
        });
    }
    if e.sections.is_empty() {
        out.warnings
            .push("the file has no section table; its segments are compared instead".into());
        for (n, s) in e.segments.iter().enumerate() {
            out.sections.push(Section {
                name: format!("segment {n}"),
                kind: elf::segment_type(s.kind),
                access: elf::segment_flags(s.flags)
                    .chars()
                    .filter(|c| *c != '-')
                    .map(|c| {
                        if c == 'E' {
                            'x'
                        } else {
                            c.to_ascii_lowercase()
                        }
                    })
                    .collect(),
                address: s.vaddr,
                size: s.memsz,
                file_size: s.filesz,
                offset: s.offset,
                align: 0,
                load_address: None,
                content: None,
            });
            if s.kind == 1 {
                out.loads.push(Load {
                    address: s.vaddr,
                    size: s.memsz,
                    load_address: s.paddr,
                    file_size: s.filesz,
                });
            }
        }
    }
    // The full table holds the dynamic one's symbols too, so that one is read only without it.
    let full = e
        .tables
        .iter()
        .any(|t| !t.symbols.is_empty() && t.name != ".dynsym");
    for table in &e.tables {
        if full && table.name == ".dynsym" {
            continue;
        }
        out.symbols_omitted += table.unlisted;
        for s in &table.symbols {
            // Labels that the assembler makes by itself, which RISC-V programs keep.
            if s.info == 0 && s.name.starts_with(".L") {
                continue;
            }
            out.symbol(Symbol {
                name: s.name.clone(),
                kind: elf::symbol_type(s.info & 0xf),
                section: s.section.clone(),
                binding: elf::symbol_binding(s.info >> 4),
                size: Some(s.size),
                address: s.value,
            });
        }
    }
    out.libraries = e.needed;
    digest_sections(&mut File::open(path)?, &mut out)?;
    Ok(out)
}

/// Where the section at `address` runs and is loaded from: the segment that holds it says how
/// far apart those are.
fn load_of(e: &Elf, address: u64, size: u64, nobits: bool) -> Option<Load> {
    let end = address.checked_add(size)?;
    let segment = e.segments.iter().find(|p| {
        p.kind == 1
            && address >= p.vaddr
            && p.vaddr.checked_add(p.memsz).is_some_and(|stop| end <= stop)
    });
    let load_address = match segment {
        Some(p) => p.paddr.checked_add(address - p.vaddr)?,
        None => address,
    };
    (size > 0).then_some(Load {
        address,
        size,
        load_address,
        file_size: if nobits { 0 } else { size },
    })
}

/// The bytes the ELF file at `path` loads, at the addresses they are loaded to, and where it
/// starts: what a
/// programmer writes to flash, to be compared with a HEX file or a raw image.
pub fn elf_image(path: &Path) -> Result<(super::memory::MemoryImage, u64)> {
    use super::memory::{Builder, MAX_IMAGE};
    // Of a program only its segments are taken.
    let limits = elf::Limits {
        sections: 0,
        symbols: 0,
        names: 0,
    };
    let e = elf::read(path, &limits)?;
    anyhow::ensure!(
        e.all_segments,
        "the table of segments of the ELF file is cut short, or has more than {} entries",
        super::super::extract::MAX_SECTIONS
    );
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut builder = Builder::default();
    for s in e.segments.iter().filter(|s| s.kind == 1 && s.filesz > 0) {
        let fits = s.offset.checked_add(s.filesz).is_some_and(|end| end <= len);
        anyhow::ensure!(fits, "a segment of the ELF file lies outside it");
        anyhow::ensure!(
            s.filesz <= MAX_IMAGE,
            "a segment is larger than {} MiB",
            MAX_IMAGE >> 20
        );
        // `piece` reads at most so much at once.
        let mut done = 0;
        while done < s.filesz {
            let bytes = super::super::extract::piece(
                &mut file,
                s.offset + done,
                (s.filesz - done).min(16 << 20),
                len,
            )?;
            anyhow::ensure!(!bytes.is_empty(), "the ELF file ends inside a segment");
            let address = s
                .paddr
                .checked_add(done)
                .ok_or_else(|| anyhow::anyhow!("a segment runs past the end of memory"))?;
            builder.add(address, &bytes, None)?;
            done += bytes.len() as u64;
        }
    }
    Ok((builder.finish(), e.entry))
}
