//! Comparing what firmware files put in memory and what programs are made of, rather than how
//! their files are laid out: Intel HEX, S-record and raw images by address, and ELF, PE, COFF and
//! Mach-O files and linker maps by section, symbol and size. Everything here only reads; no
//! program is run and no device is written.

pub mod macho;
pub mod map;
pub mod memory;
pub mod pe;
pub mod program;
pub mod records;

use super::{analysis, html_page::Page};
use anyhow::{bail, Context, Result};
use memory::{MemoryDiff, MemoryImage};
use program::{Program, Region};
use serde::{Serialize, Serializer};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::path::Path;

/// The version of the JSON a comparison gives.
pub const REPORT_VERSION: u32 = 1;
/// The largest linker map read, since a map is read whole.
const MAX_MAP: u64 = 256 << 20;
/// Entries listed at most in each table of a report; the counts are of all of them.
const MAX_LISTED: usize = 10_000;

fn hex_address<S: Serializer>(value: &u64, s: S) -> Result<S::Ok, S::Error> {
    // A number past 2^53 would lose digits in readers that take JSON numbers for floats.
    s.serialize_str(&format!("0x{value:x}"))
}
fn hex_address_option<S: Serializer>(value: &Option<u64>, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&format!("0x{:x}", value.unwrap_or_default()))
}
fn is_zero(value: &usize) -> bool {
    *value == 0
}
fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

/// What a file is read as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    IntelHex,
    SRecord,
    /// Bytes without addresses of their own.
    Raw,
    Elf,
    Pe,
    Coff,
    MachO,
    LinkerMap,
}

impl Kind {
    fn is_memory(self) -> bool {
        matches!(self, Kind::IntelHex | Kind::SRecord | Kind::Raw)
    }
}

/// What the file at `path` is, from what it holds: names such as `.bin` and `.map` say little.
pub fn detect(path: &Path) -> Result<Kind> {
    // Windows does not open a folder, and says only that access is denied.
    if std::fs::metadata(path)?.is_dir() {
        bail!("not a file");
    }
    let mut file = File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        bail!("not a file");
    }
    let len = meta.len();
    let head = super::extract::piece(&mut file, 0, 4096, len)?;
    if head.starts_with(b"\x7fELF") {
        return Ok(Kind::Elf);
    }
    if macho::is(&head) {
        return Ok(Kind::MachO);
    }
    if pe::header_offset(&mut file, &head[..head.len().min(64)], len)?.is_some() {
        return Ok(Kind::Pe);
    }
    match head.trim_ascii_start() {
        [b':', a, b, ..] if a.is_ascii_hexdigit() && b.is_ascii_hexdigit() => {
            return Ok(Kind::IntelHex)
        }
        [b'S' | b's', b'0'..=b'9', a, b, ..] if a.is_ascii_hexdigit() && b.is_ascii_hexdigit() => {
            return Ok(Kind::SRecord)
        }
        _ => {}
    }
    if !head.contains(&0) && len <= MAX_MAP {
        let bytes = std::fs::read(path)?;
        if map::dialect(&String::from_utf8_lossy(&bytes)).is_some() {
            return Ok(Kind::LinkerMap);
        }
    }
    if pe::is_object(&head, len) {
        return Ok(Kind::Coff);
    }
    Ok(Kind::Raw)
}

/// How two files are compared.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Options {
    /// The address of the first byte of a raw file, on each side.
    #[serde(skip_serializing_if = "none_given")]
    pub base: [Option<u64>; 2],
    #[serde(flatten)]
    pub memory: memory::Options,
    /// The processor to compare of a universal Mach-O file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,
    /// Memory whose use is worked out; a linker map brings its own.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<Region>,
}

fn none_given(base: &[Option<u64>; 2]) -> bool {
    base.iter().all(Option::is_none)
}

/// One of the files compared.
#[derive(Clone, Debug, Serialize)]
pub struct Side {
    pub path: String,
    pub format: Kind,
    pub size: u64,
    pub sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    /// Bytes with an address, of a memory image.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub overlaps: Vec<memory::Overlap>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Added,
    Removed,
    Changed,
    /// At another address, and otherwise the same.
    Moved,
}

impl Status {
    /// Its name in the JSON report.
    pub fn word(self) -> &'static str {
        match self {
            Status::Added => "added",
            Status::Removed => "removed",
            Status::Changed => "changed",
            Status::Moved => "moved",
        }
    }
}

/// A section on one side of a [`SectionChange`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SectionFacts {
    #[serde(serialize_with = "hex_address")]
    pub address: u64,
    pub size: u64,
    pub file_size: u64,
    /// Where its bytes are in the file, to show them there.
    pub offset: u64,
    /// Where its bytes are loaded, when a linker map says that it is not where it runs.
    #[serde(
        serialize_with = "hex_address_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub load_address: Option<u64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub access: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SectionChange {
    pub name: String,
    pub kind: String,
    pub status: Status,
    /// Which facts differ: `address`, `load_address`, `size`, `file_size`, `access`, `kind`,
    /// `align`, `content`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<&'static str>,
    pub size_delta: i128,
    pub before: Option<SectionFacts>,
    pub after: Option<SectionFacts>,
    /// The name is on a side more than once, so another pairing is as likely.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ambiguous: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SymbolFacts {
    #[serde(serialize_with = "hex_address")]
    pub address: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    pub section: String,
    pub kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub binding: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SymbolChange {
    pub name: String,
    pub status: Status,
    /// Which facts differ: `address`, `size`, `section`, `kind`, `binding`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_delta: Option<i128>,
    pub before: Option<SymbolFacts>,
    pub after: Option<SymbolFacts>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ambiguous: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ObjectChange {
    pub object: String,
    pub section: String,
    pub before: u64,
    pub after: u64,
    pub size_delta: i128,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PropertyChange {
    pub name: &'static str,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// How much of a memory region a program takes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Usage {
    #[serde(flatten)]
    pub region: Region,
    /// Bytes of it that hold something, counted once however many sections share them.
    pub used: [u64; 2],
    /// Bytes up to the highest one used, so gaps left for alignment count.
    pub up_to: [u64; 2],
    pub used_delta: i128,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub added: usize,
    pub removed: usize,
    pub changed: usize,
    pub moved: usize,
    pub same: usize,
    pub ambiguous: usize,
    /// Changes left out of the list for want of room.
    #[serde(skip_serializing_if = "is_zero")]
    pub omitted: usize,
}

impl Counts {
    fn add(&mut self, status: Option<Status>, ambiguous: bool) {
        *match status {
            Some(Status::Added) => &mut self.added,
            Some(Status::Removed) => &mut self.removed,
            Some(Status::Changed) => &mut self.changed,
            Some(Status::Moved) => &mut self.moved,
            None => &mut self.same,
        } += 1;
        self.ambiguous += usize::from(ambiguous && status.is_some());
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ProgramDiff {
    pub properties: Vec<PropertyChange>,
    pub libraries_added: Vec<String>,
    pub libraries_removed: Vec<String>,
    pub section_counts: Counts,
    pub sections: Vec<SectionChange>,
    pub symbol_counts: Counts,
    pub symbols: Vec<SymbolChange>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<ObjectChange>,
    #[serde(skip_serializing_if = "is_zero")]
    pub objects_omitted: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub usage: Vec<Usage>,
}

impl ProgramDiff {
    fn identical(&self) -> bool {
        let same = |c: &Counts| c.added + c.removed + c.changed + c.moved == 0;
        self.properties.is_empty()
            && self.libraries_added.is_empty()
            && self.libraries_removed.is_empty()
            && same(&self.section_counts)
            && same(&self.symbol_counts)
            && self.objects.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Identical,
    Different,
    /// Nothing differs in what could be read, but not everything could be: a file that seems
    /// cut short, records that contradict each other, or tables too large to read whole.
    Incomplete,
}

/// The comparison of two files.
#[derive(Clone, Debug, Serialize)]
pub struct Report {
    pub version: u32,
    pub outcome: Outcome,
    /// The files are the same byte for byte.
    pub same_file_bytes: bool,
    pub options: Options,
    pub sides: [Side; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory: Option<MemoryDiff>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub program: Option<ProgramDiff>,
    /// What the comparison does not say.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// A file as read, whichever kind it is.
enum Content {
    Memory(MemoryImage),
    Program(Box<Program>),
}

/// The digest of a whole file, read in pieces.
fn digest_file(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        super::cancel::check();
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(super::fsutil::hex(&hash.finalize()))
}

/// Reads one side. `as_memory` asks for the bytes an ELF file loads rather than its parts.
fn load(
    path: &Path,
    kind: Kind,
    side: usize,
    options: &Options,
    as_memory: bool,
) -> Result<(Side, Content, bool)> {
    let sha256 = digest_file(path)?;
    let mut out = Side {
        path: path.display().to_string(),
        format: kind,
        size: std::fs::metadata(path)?.len(),
        sha256,
        entry: None,
        header: None,
        image_bytes: None,
        overlaps: Vec::new(),
        warnings: Vec::new(),
    };
    let mut complete = true;
    let content = match kind {
        Kind::IntelHex | Kind::SRecord => {
            let mut input = std::io::BufReader::with_capacity(1 << 16, File::open(path)?);
            let records = if kind == Kind::IntelHex {
                records::intel_hex(&mut input)?
            } else {
                records::s_records(&mut input)?
            };
            complete &= !records.incomplete;
            out.entry = records.entry.map(|e| format!("0x{e:x}"));
            out.header = records.header;
            out.warnings = records.warnings;
            Content::Memory(records.image)
        }
        Kind::Raw => {
            if out.size > memory::MAX_IMAGE {
                bail!(
                    "larger than {} MiB; use the binary compare (-t binary)",
                    memory::MAX_IMAGE >> 20
                );
            }
            let mut builder = memory::Builder::default();
            builder.add(options.base[side].unwrap_or(0), &std::fs::read(path)?, None)?;
            Content::Memory(builder.finish())
        }
        Kind::Elf if as_memory => {
            let (image, entry) = program::elf_image(path)?;
            out.entry = (entry != 0).then(|| format!("0x{entry:x}"));
            Content::Memory(image)
        }
        Kind::Elf => Content::Program(Box::new(program::elf(path)?)),
        Kind::Pe | Kind::Coff => Content::Program(Box::new(pe::read(path)?)),
        Kind::MachO => Content::Program(Box::new(macho::read(path, options.arch.as_deref())?)),
        Kind::LinkerMap => {
            let bytes = std::fs::read(path)?;
            Content::Program(Box::new(map::read(&String::from_utf8_lossy(&bytes))?))
        }
    };
    match &content {
        Content::Memory(image) => {
            out.image_bytes = Some(image.len());
            out.overlaps = image.overlaps.clone();
            complete &= !image.ambiguous();
            if image.ambiguous() {
                out.warnings.push(
                    "records give one address different bytes; the first of them is compared"
                        .into(),
                );
            }
        }
        Content::Program(p) => {
            out.warnings = p.warnings.clone();
            complete &= p.symbols_omitted == 0 && !p.cut;
            // A section whose bytes were not read may differ in them.
            complete &= p.format == program::Format::LinkerMap
                || p.sections
                    .iter()
                    .all(|s| s.file_size == 0 || s.content.is_some());
            if p.symbols_omitted > 0 {
                out.warnings
                    .push(format!("{} symbols were not read", p.symbols_omitted));
            }
        }
    }
    // Reading in parts, a file replaced meanwhile would give a mixture of both.
    if digest_file(path)? != out.sha256 {
        bail!("changed while it was read");
    }
    Ok((out, content, complete))
}

/// Compares two files by what they hold: memory images by address, programs by their parts. An
/// ELF file beside a HEX, S-record or raw file is compared by the bytes it loads.
pub fn compare(paths: [&Path; 2], options: &Options) -> Result<Report> {
    let mut kinds = [Kind::Raw; 2];
    for (side, path) in paths.iter().enumerate() {
        kinds[side] = match options.base[side] {
            // An address says that the file has none of its own.
            Some(_) => Kind::Raw,
            None => detect(path).with_context(|| path.display().to_string())?,
        };
    }
    let memory = kinds.iter().any(|k| k.is_memory());
    if memory {
        for (side, kind) in kinds.iter().enumerate() {
            if !kind.is_memory() && *kind != Kind::Elf {
                bail!(
                    "{}: only HEX, S-record, raw and ELF files are compared by address",
                    paths[side].display()
                );
            }
            let other = kinds[1 - side];
            if *kind == Kind::Raw && options.base[side].is_none() && other != Kind::Raw {
                bail!(
                    "{}: a raw image has no addresses; give the address of its first byte with \
                     --address-{}",
                    paths[side].display(),
                    ["left", "right"][side]
                );
            }
        }
        if kinds == [Kind::Raw; 2] && options.base[0].is_some() != options.base[1].is_some() {
            bail!("give the address of both raw images, or of neither");
        }
    } else if kinds[0] != kinds[1] {
        bail!(
            "the files have no parts in common to compare: the left one is {}, the right one {}",
            name(kinds[0]),
            name(kinds[1])
        );
    }
    if options.arch.is_some() && !kinds.contains(&Kind::MachO) {
        bail!("--arch chooses the processor of a Mach-O file");
    }
    if options.memory.erased.is_some() && !memory {
        bail!("--erased applies to images compared by address");
    }
    let mut sides = Vec::new();
    let mut contents = Vec::new();
    let mut complete = true;
    for (side, path) in paths.iter().enumerate() {
        let (info, content, whole) = load(path, kinds[side], side, options, memory)
            .with_context(|| path.display().to_string())?;
        sides.push(info);
        contents.push(content);
        complete &= whole;
    }
    let sides: [Side; 2] = sides.try_into().expect("two sides");
    let same_file_bytes = sides[0].sha256 == sides[1].sha256;
    let mut notes = Vec::new();
    let (mut memory, mut program) = (None, None);
    let identical = match (&contents[0], &contents[1]) {
        (Content::Memory(a), Content::Memory(b)) => {
            let diff = memory::compare(a, b, options.memory);
            let mut identical = diff.identical();
            // Where the program starts is not in memory, but a programmer passes it on. A raw
            // image cannot say it, and S-records that say nothing end with address 0.
            let says = |kind: Kind| kind != Kind::Raw;
            match [&sides[0].entry, &sides[1].entry] {
                [Some(a), Some(b)] if a != b => {
                    notes.push(format!("The start addresses differ: {a} and {b}."));
                    identical = false;
                }
                [Some(at), None] | [None, Some(at)]
                    if kinds.into_iter().all(says) && at != "0x0" =>
                {
                    let side = if sides[0].entry.is_some() {
                        "left"
                    } else {
                        "right"
                    };
                    notes.push(format!("Only the {side} file gives a start address: {at}."));
                    // An ELF file always does, whether or not the other was asked to.
                    identical &= kinds.contains(&Kind::Elf);
                }
                _ => {}
            }
            memory = Some(diff);
            identical
        }
        (Content::Program(a), Content::Program(b)) => {
            let diff = compare_programs(a, b, &options.regions)?;
            let mut identical = diff.identical();
            if identical && !same_file_bytes && a.format != program::Format::LinkerMap {
                notes.push(
                    "The parts compared are the same, but the files are not: bytes outside the \
                     sections differ. Compare them with -t binary."
                        .into(),
                );
                identical = false;
            }
            if identical && a.placed != b.placed {
                notes.push(
                    "The sections that the object files brought have other names, sizes or \
                     addresses, though each file brought as many bytes in all."
                        .into(),
                );
                identical = false;
            } else if identical && a.not_understood != b.not_understood {
                notes.push(
                    "The lines of the maps that were not understood are not the same, so whether \
                     the programs differ in them is not known."
                        .into(),
                );
                complete = false;
            } else if identical && !same_file_bytes && a.format == program::Format::LinkerMap {
                notes.push(
                    "The maps are not the same text, though no difference was found in what is \
                     compared. The attributes of memory regions, for one, are not."
                        .into(),
                );
            }
            program = Some(diff);
            identical
        }
        _ => unreachable!("both sides are read as the same kind"),
    };
    Ok(Report {
        version: REPORT_VERSION,
        // Programs that are the same bytes are the same, whatever of them could be read. Of an
        // image that can be read in two ways or is cut short nobody knows what it stands for.
        outcome: if !identical {
            Outcome::Different
        } else if complete || same_file_bytes && program.is_some() {
            Outcome::Identical
        } else {
            Outcome::Incomplete
        },
        same_file_bytes,
        options: options.clone(),
        sides,
        memory,
        program,
        notes,
    })
}

fn name(kind: Kind) -> &'static str {
    match kind {
        Kind::IntelHex => "HEX",
        Kind::SRecord => "S-record",
        Kind::Raw => "raw",
        Kind::Elf => program::Format::Elf.label(),
        Kind::Pe => program::Format::Pe.label(),
        Kind::Coff => program::Format::Coff.label(),
        Kind::MachO => program::Format::MachO.label(),
        Kind::LinkerMap => program::Format::LinkerMap.label(),
    }
}

/// The items of two sides that go together, and whether another pairing is as likely.
type Pairs<'a, T> = Vec<(Option<&'a T>, Option<&'a T>, bool)>;

/// Whether two items of one name agree in something.
type Test<'t, T> = &'t dyn Fn(&T, &T) -> bool;

/// Pairs items by name. Items that share a name are paired by the first of `tests` that tells
/// them apart, then in order, and are marked ambiguous unless every test held.
fn pair<'a, T>(
    a: &'a [T],
    b: &'a [T],
    name: impl Fn(&T) -> &str,
    tests: &[Test<T>],
) -> Pairs<'a, T> {
    let mut groups: BTreeMap<&str, [Vec<&'a T>; 2]> = BTreeMap::new();
    for (side, items) in [a, b].into_iter().enumerate() {
        for item in items {
            groups.entry(name(item)).or_default()[side].push(item);
        }
    }
    let mut out = Vec::new();
    for [mut left, mut right] in groups.into_values() {
        super::cancel::check();
        let repeated = left.len() > 1 || right.len() > 1;
        if !repeated {
            out.push((left.pop(), right.pop(), false));
            continue;
        }
        // Hundreds of items of one name are paired in order: trying each against each would
        // take the square of their number.
        const MAX_TRIED: usize = 256;
        if left.len().max(right.len()) <= MAX_TRIED {
            for depth in (1..=tests.len()).rev() {
                left.retain(|x| {
                    let found = right
                        .iter()
                        .position(|y| tests[..depth].iter().all(|t| t(x, y)));
                    if let Some(at) = found {
                        out.push((Some(*x), Some(right.remove(at)), depth < tests.len()));
                    }
                    found.is_none()
                });
            }
        }
        let shared = left.len().min(right.len());
        let rest = right.split_off(shared);
        let mut left = left.into_iter();
        out.extend(
            left.by_ref()
                .take(shared)
                .zip(right)
                .map(|(x, y)| (Some(x), Some(y), true)),
        );
        out.extend(left.map(|x| (Some(x), None, true)));
        out.extend(rest.into_iter().map(|y| (None, Some(y), true)));
    }
    out
}

fn delta(before: u64, after: u64) -> i128 {
    i128::from(after) - i128::from(before)
}

/// The status of a pair whose facts `changed` differ.
fn status(present: [bool; 2], changed: &[&str]) -> Option<Status> {
    match present {
        [false, _] => Some(Status::Added),
        [_, false] => Some(Status::Removed),
        _ if changed.is_empty() => None,
        _ if changed.iter().all(|c| c.ends_with("address")) => Some(Status::Moved),
        _ => Some(Status::Changed),
    }
}

fn compare_programs(a: &Program, b: &Program, regions: &[Region]) -> Result<ProgramDiff> {
    let mut out = ProgramDiff::default();
    for &(name, _) in a.properties.iter().chain(&b.properties) {
        let value = |p: &Program| {
            p.properties
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| v.clone())
        };
        let (before, after) = (value(a), value(b));
        if before != after && !out.properties.iter().any(|p| p.name == name) {
            out.properties.push(PropertyChange {
                name,
                before,
                after,
            });
        }
    }
    let set = |p: &Program| p.libraries.iter().cloned().collect::<BTreeSet<_>>();
    let (la, lb) = (set(a), set(b));
    out.libraries_added = lb.difference(&la).cloned().collect();
    out.libraries_removed = la.difference(&lb).cloned().collect();

    let section_facts = |s: &program::Section| SectionFacts {
        address: s.address,
        size: s.size,
        file_size: s.file_size,
        offset: s.offset,
        load_address: s.load_address,
        access: s.access.clone(),
        sha256: s.content.clone(),
    };
    let pairs = pair(
        &a.sections,
        &b.sections,
        |s| &s.name,
        &[
            &|x, y| x.kind == y.kind,
            &|x, y| x.size == y.size && x.content == y.content,
            &|x, y| x.address == y.address,
        ],
    );
    for (x, y, ambiguous) in pairs {
        let mut changed = Vec::new();
        if let (Some(x), Some(y)) = (x, y) {
            for (name, differs) in [
                ("address", x.address != y.address),
                ("load_address", x.load_address != y.load_address),
                ("size", x.size != y.size),
                ("file_size", x.file_size != y.file_size),
                ("access", x.access != y.access),
                ("kind", x.kind != y.kind),
                ("align", x.align != y.align),
                ("content", x.content != y.content),
            ] {
                if differs {
                    changed.push(name);
                }
            }
        }
        let status = status([x.is_some(), y.is_some()], &changed);
        out.section_counts.add(status, ambiguous);
        if let Some(status) = status {
            let shown = y.or(x).expect("a pair has a side");
            out.sections.push(SectionChange {
                name: shown.name.clone(),
                kind: shown.kind.clone(),
                status,
                changed,
                size_delta: delta(x.map_or(0, |s| s.size), y.map_or(0, |s| s.size)),
                before: x.map(section_facts),
                after: y.map(section_facts),
                ambiguous,
            });
        }
    }

    let symbol_facts = |s: &program::Symbol| SymbolFacts {
        address: s.address,
        size: s.size,
        section: s.section.clone(),
        kind: s.kind.clone(),
        binding: s.binding.clone(),
    };
    let pairs = pair(
        &a.symbols,
        &b.symbols,
        |s| &s.name,
        &[
            &|x, y| x.kind == y.kind && x.section == y.section && x.binding == y.binding,
            &|x, y| x.size == y.size,
            &|x, y| x.address == y.address,
        ],
    );
    for (x, y, ambiguous) in pairs {
        let mut changed = Vec::new();
        if let (Some(x), Some(y)) = (x, y) {
            for (name, differs) in [
                ("address", x.address != y.address),
                ("size", x.size != y.size),
                ("section", x.section != y.section),
                ("kind", x.kind != y.kind),
                ("binding", x.binding != y.binding),
            ] {
                if differs {
                    changed.push(name);
                }
            }
        }
        let status = status([x.is_some(), y.is_some()], &changed);
        out.symbol_counts.add(status, ambiguous);
        if let Some(status) = status {
            let size = |s: Option<&program::Symbol>| s.map_or(Some(0), |s| s.size);
            out.symbols.push(SymbolChange {
                name: x.or(y).expect("a pair has a side").name.clone(),
                status,
                changed,
                size_delta: size(x).zip(size(y)).map(|(x, y)| delta(x, y)),
                before: x.map(symbol_facts),
                after: y.map(symbol_facts),
                ambiguous,
            });
        }
    }
    // What changed most in size first; what only moved last.
    out.symbols.sort_by(|x, y| {
        let weight = |s: &SymbolChange| s.size_delta.unwrap_or(0).unsigned_abs();
        (x.status == Status::Moved)
            .cmp(&(y.status == Status::Moved))
            .then(weight(y).cmp(&weight(x)))
            .then_with(|| x.name.cmp(&y.name))
    });
    let cut = |len: usize| len.saturating_sub(MAX_LISTED);
    out.symbol_counts.omitted = cut(out.symbols.len());
    out.symbols.truncate(MAX_LISTED);
    out.section_counts.omitted = cut(out.sections.len());
    out.sections.truncate(MAX_LISTED);

    let mut objects: BTreeMap<(&str, &str), [u64; 2]> = BTreeMap::new();
    for (side, p) in [a, b].into_iter().enumerate() {
        for c in &p.objects {
            objects.entry((&c.object, &c.section)).or_default()[side] += c.size;
        }
    }
    out.objects = objects
        .into_iter()
        .filter(|(_, [before, after])| before != after)
        .map(|((object, section), [before, after])| ObjectChange {
            object: object.into(),
            section: section.into(),
            before,
            after,
            size_delta: delta(before, after),
        })
        .collect();
    out.objects
        .sort_by_key(|o| std::cmp::Reverse(o.size_delta.unsigned_abs()));
    out.objects_omitted = cut(out.objects.len());
    out.objects.truncate(MAX_LISTED);
    out.usage = usage([a, b], regions);
    Ok(out)
}

/// How much each program takes of each region: those asked for, or those of the linker maps.
fn usage(programs: [&Program; 2], asked: &[Region]) -> Vec<Usage> {
    let mut regions = asked.to_vec();
    if regions.is_empty() {
        for p in programs {
            for r in &p.regions {
                if !regions.contains(r) {
                    regions.push(r.clone());
                }
            }
        }
    }
    regions
        .into_iter()
        .map(|region| {
            let of = programs.map(|p| used(&p.loads, &region));
            Usage {
                used: of.map(|u| u.0),
                up_to: of.map(|u| u.1),
                used_delta: delta(of[0].0, of[1].0),
                region,
            }
        })
        .collect()
}

/// Bytes of `region` that `loads` take, each counted once, and bytes up to the last of them.
/// What is loaded somewhere else than it runs, as initialized data copied from flash to RAM,
/// takes room in both places; what is only cleared takes none where it would be loaded.
fn used(loads: &[program::Load], region: &Region) -> (u64, u64) {
    let end = region.origin.saturating_add(region.length);
    let mut spans: Vec<(u64, u64)> = loads
        .iter()
        .flat_map(|l| [(l.address, l.size), (l.load_address, l.file_size)])
        .filter(|&(_, size)| size > 0)
        .map(|(at, size)| (at.max(region.origin), at.saturating_add(size).min(end)))
        .filter(|(from, to)| from < to)
        .collect();
    spans.sort_unstable();
    let (mut total, mut reached) = (0, region.origin);
    for (from, to) in spans {
        total += to.saturating_sub(from.max(reached));
        reached = reached.max(to);
    }
    (total, reached - region.origin)
}

/// An address or size as typed: decimal, `0x…`, and for a size with a `K` or `M` after it.
pub fn parse_number(text: &str) -> Option<u64> {
    let t = text.trim().replace('_', "");
    let (digits, unit) = match t.chars().last()? {
        'K' | 'k' => (&t[..t.len() - 1], 1 << 10),
        'M' | 'm' => (&t[..t.len() - 1], 1 << 20),
        _ => (t.as_str(), 1),
    };
    let value = match digits.strip_prefix("0x").or(digits.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok()?,
        None => digits.parse().ok()?,
    };
    value.checked_mul(unit)
}

/// A region as given on the command line: `FLASH:0x08000000:512K`.
pub fn parse_region(text: &str) -> Result<Region, String> {
    let bad = || format!("{text:?} is not NAME:ORIGIN:LENGTH, such as FLASH:0x08000000:512K");
    let mut parts = text.split(':');
    let (Some(name), Some(origin), Some(length), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(bad());
    };
    let (origin, length) = parse_number(origin)
        .zip(parse_number(length))
        .filter(|&(origin, length)| length > 0 && origin.checked_add(length - 1).is_some())
        .ok_or_else(bad)?;
    if name.trim().is_empty() {
        return Err(bad());
    }
    Ok(Region {
        name: name.trim().into(),
        origin,
        length,
    })
}

/// Writes `report` to `path`: tables as a page for `.html`, else as the other analyses do.
pub fn write_report(report: &Report, path: &Path, inputs: &[std::path::PathBuf]) -> Result<()> {
    match super::text::extension(path).as_str() {
        "html" | "htm" => analysis::write_report_text(path, &html(report), inputs),
        _ => analysis::report(report, path, inputs),
    }
}

/// The report as a page of tables. Everything read from the files is escaped.
pub fn html(report: &Report) -> String {
    let mut page = Page::new("Firmware comparison");
    let outcome = match report.outcome {
        Outcome::Identical => "Identical",
        Outcome::Different => "Different",
        Outcome::Incomplete => {
            "Incomplete: nothing differs in what could be read, but not everything could be"
        }
    };
    page.outcome(outcome);
    let mut table = |title: &str, heads: &[&str], rows, omitted| {
        page.table(title, heads, rows, omitted);
    };
    let opt = |v: Option<String>| v.unwrap_or_else(|| "–".into());
    let sign = |n: i128| {
        if n > 0 {
            format!("+{n}")
        } else {
            n.to_string()
        }
    };
    table(
        "Files",
        &["Side", "Path", "Format", "Bytes", "SHA-256"],
        ["Left", "Right"]
            .iter()
            .zip(&report.sides)
            .map(|(side, s)| {
                vec![
                    side.to_string(),
                    s.path.clone(),
                    name(s.format).into(),
                    s.size.to_string(),
                    s.sha256.clone(),
                ]
            })
            .collect(),
        0,
    );
    if let Some(m) = &report.memory {
        table(
            "Bytes",
            &["Same", "Modified", "Added", "Removed", "Erased"],
            vec![[
                m.same_bytes,
                m.modified_bytes,
                m.added_bytes,
                m.removed_bytes,
                m.erased_bytes,
            ]
            .iter()
            .map(u64::to_string)
            .collect()],
            0,
        );
        table(
            "Address ranges",
            &["Change", "Address", "Length", "Left", "Right"],
            m.ranges
                .iter()
                .map(|r| {
                    vec![
                        r.kind.word().into(),
                        format!("0x{:08X}", r.address),
                        r.length.to_string(),
                        opt(r.before.clone()),
                        opt(r.after.clone()),
                    ]
                })
                .collect(),
            m.ranges_omitted,
        );
    }
    if let Some(p) = &report.program {
        table(
            "Header",
            &["Property", "Left", "Right"],
            p.properties
                .iter()
                .map(|c| vec![c.name.into(), opt(c.before.clone()), opt(c.after.clone())])
                .collect(),
            0,
        );
        table(
            "Memory regions",
            &["Region", "Origin", "Length", "Left", "Right", "Difference"],
            p.usage
                .iter()
                .map(|u| {
                    vec![
                        u.region.name.clone(),
                        format!("0x{:08X}", u.region.origin),
                        u.region.length.to_string(),
                        u.used[0].to_string(),
                        u.used[1].to_string(),
                        sign(u.used_delta),
                    ]
                })
                .collect(),
            0,
        );
        let mut libraries = Vec::new();
        for (change, names) in [
            ("added", &p.libraries_added),
            ("removed", &p.libraries_removed),
        ] {
            libraries.extend(names.iter().map(|n| vec![change.to_string(), n.clone()]));
        }
        table("Libraries", &["Change", "Name"], libraries, 0);
        table(
            "Sections",
            &[
                "Change",
                "Name",
                "Left",
                "Right",
                "Size difference",
                "Differs in",
            ],
            p.sections
                .iter()
                .map(|s| {
                    let side = |f: &Option<SectionFacts>| {
                        opt(f.as_ref().map(|f| {
                            let load = f.load_address;
                            let load = load.map(|at| format!(", loaded from 0x{at:08X}"));
                            let load = load.unwrap_or_default();
                            format!("0x{:08X}, {} bytes{load}", f.address, f.size)
                        }))
                    };
                    vec![
                        mark(s.status.word(), s.ambiguous),
                        s.name.clone(),
                        side(&s.before),
                        side(&s.after),
                        sign(s.size_delta),
                        s.changed.join(", "),
                    ]
                })
                .collect(),
            p.section_counts.omitted,
        );
        table(
            "Symbols",
            &[
                "Change",
                "Name",
                "Left",
                "Right",
                "Size difference",
                "Differs in",
            ],
            p.symbols
                .iter()
                .map(|s| {
                    let side = |f: &Option<SymbolFacts>| {
                        opt(f.as_ref().map(|f| {
                            let size = f.size.map(|n| format!(", {n} bytes")).unwrap_or_default();
                            format!("0x{:08X}{size}", f.address)
                        }))
                    };
                    vec![
                        mark(s.status.word(), s.ambiguous),
                        s.name.clone(),
                        side(&s.before),
                        side(&s.after),
                        opt(s.size_delta.map(sign)),
                        s.changed.join(", "),
                    ]
                })
                .collect(),
            p.symbol_counts.omitted,
        );
        table(
            "Object files",
            &["Object", "Section", "Left", "Right", "Difference"],
            p.objects
                .iter()
                .map(|o| {
                    vec![
                        o.object.clone(),
                        o.section.clone(),
                        o.before.to_string(),
                        o.after.to_string(),
                        sign(o.size_delta),
                    ]
                })
                .collect(),
            p.objects_omitted,
        );
    }
    let mut notes: Vec<Vec<String>> = report.notes.iter().map(|n| vec![n.clone()]).collect();
    for (side, s) in ["Left", "Right"].iter().zip(&report.sides) {
        notes.extend(s.warnings.iter().map(|w| vec![format!("{side}: {w}")]));
    }
    table("Notes", &["Note"], notes, 0);
    page.finish()
}

fn mark(status: &str, ambiguous: bool) -> String {
    if ambiguous {
        format!("{status} (ambiguous)")
    } else {
        status.into()
    }
}

#[cfg(test)]
mod tests;
