//! Linker maps of GNU ld and LLVM lld: the memory a program is laid out in, its sections, what
//! each object file brought to them, and the addresses of its symbols. A map is written for
//! people and has no specification, so lines that are not understood are counted and reported
//! rather than passed over.

use super::program::{Contribution, Format, Load, Program, Region, Section, Symbol, MAX_NAMES};
use anyhow::{bail, Result};
use std::collections::BTreeMap;

/// Lines not understood that are quoted; the rest are counted.
const MAX_QUOTED: usize = 5;
const MAX_REGIONS: usize = 1000;
const MAX_SECTIONS: usize = 100_000;
/// The longest name kept, in bytes.
const MAX_NAME: usize = 4096;

/// `name`, or as much of it as is kept.
fn short(name: &str) -> &str {
    let mut end = name.len().min(MAX_NAME);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    &name[..end]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    Gnu,
    Lld,
}

/// The dialect of a map, by the headings each linker writes.
pub fn dialect(text: &str) -> Option<Dialect> {
    let head = |line: &&str| !line.trim().is_empty();
    let first: Vec<&str> = text
        .lines()
        .find(head)
        .unwrap_or_default()
        .split_whitespace()
        .collect();
    if first == ["VMA", "LMA", "Size", "Align", "Out", "In", "Symbol"] {
        return Some(Dialect::Lld);
    }
    text.lines()
        .any(|l| l.trim_end() == "Linker script and memory map")
        .then_some(Dialect::Gnu)
}

/// A number written `0x…`, as GNU ld writes every address and size.
fn hex(word: &str) -> Option<u64> {
    u64::from_str_radix(word.strip_prefix("0x")?, 16).ok()
}

/// Sections that only clear memory, told by name: a map does not say so.
fn cleared(name: &str) -> bool {
    let is = |prefix: &str| {
        name.strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '_']))
    };
    [
        ".bss",
        ".sbss",
        ".tbss",
        ".noinit",
        ".heap",
        ".stack",
        "._user_heap_stack",
    ]
    .iter()
    .any(|p| is(p))
}

/// Sections that are never in the memory of the program.
fn unloaded(name: &str) -> bool {
    [
        ".debug",
        ".zdebug",
        ".comment",
        ".stab",
        ".symtab",
        ".strtab",
        ".shstrtab",
        ".line",
        ".gnu.build.attributes",
        ".gnu.attributes",
        ".ARM.attributes",
        ".riscv.attributes",
        ".note.GNU-stack",
        ".gnu_debug",
    ]
    .iter()
    .any(|p| name.starts_with(p))
}

/// Collects what a map says, from whichever dialect.
struct Reader {
    out: Program,
    /// Bytes by object file and output section.
    objects: BTreeMap<(String, String), u64>,
    /// Bytes of the names in `objects`.
    names: usize,
    /// Sections and contributions left out for want of room.
    left_out: usize,
    unknown: usize,
    quoted: Vec<String>,
}

impl Reader {
    fn new(dialect: &str) -> Reader {
        let mut out = Program::new(Format::LinkerMap);
        out.properties.push(("linker", dialect.into()));
        Reader {
            out,
            objects: BTreeMap::new(),
            names: 0,
            left_out: 0,
            unknown: 0,
            quoted: Vec::new(),
        }
    }

    fn unknown(&mut self, number: usize, line: &str) {
        use std::hash::{Hash, Hasher};
        self.unknown += 1;
        let mut hash = std::hash::DefaultHasher::new();
        (self.out.not_understood, line.trim()).hash(&mut hash);
        self.out.not_understood = hash.finish();
        if self.quoted.len() < MAX_QUOTED {
            let short: String = line.trim().chars().take(80).collect();
            self.quoted.push(format!("line {}: {short}", number + 1));
        }
    }

    fn section(&mut self, name: &str, address: u64, size: u64, load: u64) {
        if self.out.sections.len() == MAX_SECTIONS {
            self.left_out += 1;
            return;
        }
        let name = short(name);
        let no_bytes = cleared(name);
        let loaded = size > 0 && !unloaded(name);
        if loaded {
            self.out.loads.push(Load {
                address,
                size,
                load_address: if no_bytes { address } else { load },
                file_size: if no_bytes { 0 } else { size },
            });
        }
        self.out.sections.push(Section {
            name: name.into(),
            kind: if no_bytes {
                "cleared"
            } else if loaded || size == 0 {
                "loaded"
            } else {
                "not loaded"
            }
            .into(),
            address,
            size,
            file_size: if no_bytes { 0 } else { size },
            load_address: (loaded && !no_bytes && load != address).then_some(load),
            ..Default::default()
        });
    }

    /// Takes in what `object` brought to the current section: its section `input`, at `address`.
    fn contribute(&mut self, object: &str, input: &str, address: u64, size: u64) {
        use std::hash::{Hash, Hasher};
        let Some(section) = self.out.sections.last() else {
            return;
        };
        if size == 0 {
            return;
        }
        let mut hash = std::hash::DefaultHasher::new();
        (self.out.placed, object, input, address, size).hash(&mut hash);
        self.out.placed = hash.finish();
        let key = (short(object).to_owned(), section.name.clone());
        if let Some(sum) = self.objects.get_mut(&key) {
            *sum = sum.saturating_add(size);
            return;
        }
        let names = self.names + key.0.len() + key.1.len();
        if names > MAX_NAMES {
            self.left_out += 1;
            return;
        }
        self.names = names;
        self.objects.insert(key, size);
    }

    fn symbol(&mut self, name: &str, address: u64, size: Option<u64>) {
        let section = self.out.sections.last().map(|s| s.name.clone());
        self.out.symbol(Symbol {
            name: short(name).into(),
            kind: "symbol".into(),
            section: section.unwrap_or_default(),
            binding: String::new(),
            size,
            address,
        });
    }

    fn finish(mut self) -> Program {
        if self.left_out > 0 {
            self.out.cut = true;
            self.out.warnings.push(format!(
                "the map is too large: {} sections or parts of object files were left out",
                self.left_out
            ));
        }
        self.out.objects = self
            .objects
            .into_iter()
            .map(|((object, section), size)| Contribution {
                object,
                section,
                size,
            })
            .collect();
        // As a fact of the map, another layout of the memory is a difference between two.
        if !self.out.regions.is_empty() {
            let mut regions: Vec<&Region> = self.out.regions.iter().collect();
            regions.sort_by_key(|r| (r.origin, &r.name));
            let shown = regions
                .iter()
                .map(|r| format!("{} 0x{:08X}, {} bytes", r.name, r.origin, r.length));
            let shown = shown.collect::<Vec<_>>().join("; ");
            self.out.properties.push(("memory_regions", shown));
        }
        if self.unknown > 0 {
            self.out.warnings.push(format!(
                "{} lines were not understood and are not compared ({})",
                self.unknown,
                self.quoted.join("; ")
            ));
        }
        if self.out.sections.iter().any(|s| s.kind == "cleared") {
            self.out.warnings.push(
                "sections that only clear memory are told by name, such as .bss: a map does not say"
                    .into(),
            );
        }
        self.out
    }
}

pub fn read(text: &str) -> Result<Program> {
    match dialect(text) {
        Some(Dialect::Gnu) => gnu(text),
        Some(Dialect::Lld) => lld(text),
        None => bail!(
            "not a linker map of a dialect read here: GNU ld (-Map) or LLVM lld (-Map, --print-map)"
        ),
    }
}

fn gnu(text: &str) -> Result<Program> {
    #[derive(PartialEq)]
    enum Part {
        /// Archive members, discarded sections, common symbols: how the program came about.
        Before,
        Regions,
        Map,
        After,
    }
    let mut r = Reader::new("GNU ld");
    let mut part = Part::Before;
    // A name too long for its column, whose numbers are on the next line.
    let mut waiting: Option<(String, bool)> = None;
    // Whether the lines are inside /DISCARD/, whose sections are not in the program.
    let mut discarded = false;
    for (number, line) in text.lines().enumerate() {
        super::super::cancel::check_every(number, 1 << 12);
        let line = line.trim_end();
        match line {
            "Memory Configuration" => {
                part = Part::Regions;
                continue;
            }
            "Linker script and memory map" => {
                part = Part::Map;
                continue;
            }
            "Cross Reference Table" => part = Part::After,
            _ => {}
        }
        if line.is_empty() {
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        match part {
            Part::Before | Part::After => continue,
            Part::Regions => {
                match words[..] {
                    ["Name", "Origin", "Length", ..] | ["*default*", ..] => {}
                    [name, origin, length, ..] => match (hex(origin), hex(length)) {
                        (Some(origin), Some(length)) if r.out.regions.len() < MAX_REGIONS => {
                            r.out.regions.push(Region {
                                name: name.into(),
                                origin,
                                length,
                            });
                        }
                        _ => r.unknown(number, line),
                    },
                    _ => r.unknown(number, line),
                }
                continue;
            }
            Part::Map => {}
        }
        // A pending name takes the numbers of this line, if it starts with them.
        if let Some((name, output)) = waiting.take() {
            if let (true, Some(address), Some(size)) = (
                line.starts_with(' '),
                words.first().and_then(|w| hex(w)),
                words.get(1).and_then(|w| hex(w)),
            ) {
                place(&mut r, &name, output, address, size, &words[2..], discarded);
                continue;
            }
            // An empty section has no numbers at all.
            if output {
                discarded = name == "/DISCARD/";
            }
        }
        let indent = line.len() - line.trim_start().len();
        let known = |w: &str| {
            matches!(
                w,
                "LOAD" | "START" | "END" | "GROUP" | "TARGET" | "OUTPUT" | "OUTPUT_ARCH"
            ) || w.starts_with("OUTPUT(")
        };
        if indent == 0 {
            if known(words[0]) || line.starts_with("OUTPUT_") {
                continue;
            }
            match (
                words.get(1).and_then(|w| hex(w)),
                words.get(2).and_then(|w| hex(w)),
            ) {
                (Some(address), Some(size)) => {
                    discarded = false;
                    place(&mut r, words[0], true, address, size, &words[3..], false);
                }
                _ if words.len() == 1 => {
                    discarded = words[0] == "/DISCARD/";
                    waiting = Some((words[0].into(), true));
                }
                _ => r.unknown(number, line),
            }
            continue;
        }
        if indent < 16 {
            // A pattern of the linker script, such as ` *(.text .text.*)`.
            if line.trim_start().starts_with(['*', '(']) || words[0].contains('(') {
                if words[0] == "*fill*" {
                    if let [Some(address), Some(size)] = [1, 2].map(|i| hex(words.get(i)?)) {
                        r.contribute("*fill*", "", address, size);
                    }
                }
                continue;
            }
            match (
                words.get(1).and_then(|w| hex(w)),
                words.get(2).and_then(|w| hex(w)),
            ) {
                (Some(address), Some(size)) => {
                    place(
                        &mut r,
                        words[0],
                        false,
                        address,
                        size,
                        &words[3..],
                        discarded,
                    );
                }
                _ if words.len() == 1 => waiting = Some((words[0].into(), false)),
                _ if words[0].starts_with(['.', '_']) || words[0].contains("SORT") => {}
                _ => r.unknown(number, line),
            }
            continue;
        }
        // An address and what is there: a symbol, or an assignment of the linker script.
        match words[..] {
            [address, name] if hex(address).is_some() => {
                if !discarded {
                    r.symbol(name, hex(address).expect("checked"), None);
                }
            }
            // The size a section had before relaxing, and bytes that the script itself puts in:
            // `0x… 0x4 LONG 0x1234`.
            [size, "(size", ..] if hex(size).is_some() => {}
            [address, size, "BYTE" | "SHORT" | "LONG" | "QUAD" | "SQUAD", ..]
                if hex(address).is_some() && hex(size).is_some() =>
            {
                if !discarded {
                    let [address, size] = [address, size].map(|n| hex(n).expect("checked"));
                    r.contribute(&words[2..].join(" "), "", address, size);
                }
            }
            // `0x… _end = .` and `0x… PROVIDE (_end = .)`; `. = ALIGN (4)` names nothing.
            [address, ref rest @ ..] if hex(address).is_some() => {
                let rest = match rest {
                    ["PROVIDE", inner @ ..] | ["PROVIDE_HIDDEN", inner @ ..] => inner,
                    _ => rest,
                };
                let name = rest.first().map(|w| w.trim_start_matches('('));
                let assigns = rest.get(1).is_some_and(|w| w.ends_with('='));
                match name {
                    Some(name) if assigns && name != "." && !name.is_empty() => {
                        r.symbol(name, hex(address).expect("checked"), None);
                    }
                    // C++ names have blanks in them.
                    Some(name) if !assigns && !name.starts_with(['.', '=']) => {
                        let whole = rest.join(" ");
                        if !whole.starts_with("ASSERT") && !discarded {
                            r.symbol(&whole, hex(address).expect("checked"), None);
                        }
                    }
                    _ => {}
                }
            }
            // An assignment that was not made.
            ["[!provide]", ..] | ["*undef*", ..] => {}
            _ => r.unknown(number, line),
        }
    }
    if r.out.sections.is_empty() {
        bail!("the linker map lists no sections");
    }
    Ok(r.finish())
}

/// Takes in a section of a GNU ld map: an output section, or what one object file brought.
fn place(
    r: &mut Reader,
    name: &str,
    output: bool,
    address: u64,
    size: u64,
    rest: &[&str],
    discarded: bool,
) {
    if output {
        let load = match rest {
            ["load", "address", at, ..] => hex(at).unwrap_or(address),
            _ => address,
        };
        r.section(name, address, size, load);
    } else if !discarded && !rest.is_empty() {
        r.contribute(&rest.join(" "), name, address, size);
    }
}

/// What an assignment of a linker script sets, and to what: `_end = .` or `PROVIDE(_end = .)`.
fn assignment(text: &str) -> Option<(&str, &str)> {
    let words = ["PROVIDE_HIDDEN", "PROVIDE", "HIDDEN"];
    let inner = words.iter().find_map(|word| {
        let inner = text.strip_prefix(word)?.trim_start().strip_prefix('(')?;
        Some(inner.trim_end().strip_suffix(')').unwrap_or(inner))
    });
    let (set, value) = inner.unwrap_or(text).trim().split_once('=')?;
    // `_end += 4` depends on more than what is written there.
    let name = set.trim_end_matches(['+', '-', '*', '/', '<', '>', '&', '|', '^']);
    let value = if name == set { value.trim() } else { "" };
    let name = name.trim();
    (!name.is_empty() && !name.contains([' ', '(', ':'])).then_some((name, value))
}

/// Takes in an assignment of a linker script, where the map gives the place reached and not the
/// value: they are the same only for `_end = .`.
fn assigned(r: &mut Reader, number: usize, line: &str, (name, value): (&str, &str), address: u64) {
    match (name, value) {
        (".", _) => {}
        (_, ".") => r.symbol(name, address, None),
        _ => r.unknown(number, line),
    }
}

fn lld(text: &str) -> Result<Program> {
    let mut r = Reader::new("LLVM lld");
    for (number, line) in text.lines().enumerate() {
        super::super::cancel::check_every(number, 1 << 12);
        let mut rest = line.trim_end();
        if rest.trim().is_empty() || rest.trim_start().starts_with("VMA ") {
            continue;
        }
        let mut numbers = [0u64; 4];
        let mut good = true;
        for (i, n) in numbers.iter_mut().enumerate() {
            rest = rest.trim_start();
            let end = rest.find(' ').unwrap_or(rest.len());
            // The alignment is in decimal, the rest in hexadecimal.
            match u64::from_str_radix(&rest[..end], if i == 3 { 10 } else { 16 }) {
                Ok(v) => *n = v,
                Err(_) => good = false,
            }
            rest = &rest[end..];
        }
        // One blank ends the numbers; how far the name is from there tells what it is.
        let name = rest.trim_start();
        let depth = (rest.len() - name.len()).saturating_sub(1);
        if !good || name.is_empty() {
            r.unknown(number, line);
            continue;
        }
        let [address, load, size, align] = numbers;
        match depth {
            0..=7 => {
                // Assignments of a linker script are listed among the sections.
                if let Some(set) = assignment(name) {
                    assigned(&mut r, number, line, set, address);
                    continue;
                }
                r.section(name, address, size, load);
                if let Some(s) = r.out.sections.last_mut() {
                    s.align = align;
                }
            }
            // Bytes that the linker script itself puts in: `LONG(0x1234)`.
            8..=15 if written(name) => r.contribute(name, "", address, size),
            8..=15 => {
                let object = name.rsplit_once(":(").filter(|(object, section)| {
                    // Not `size = DEFINED(x) ? 1 :(2)`: a linker script has a `:` only after a `?`.
                    let set = object.contains('?') && assignment(name).is_some();
                    section.ends_with(')') && !set
                });
                if let Some((object, input)) = object {
                    r.contribute(object, input, address, size);
                } else if let Some(set) = assignment(name) {
                    assigned(&mut r, number, line, set, address);
                } else if name != "." {
                    r.unknown(number, line);
                }
            }
            // Unlike the map of GNU ld, this one lists the labels of the assembler too.
            _ if assembler_label(name) => {}
            _ => r.symbol(name, address, Some(size)),
        }
    }
    if r.out.sections.is_empty() {
        bail!("the linker map lists no sections");
    }
    Ok(r.finish())
}

/// Whether a line of a linker script writes bytes: `BYTE ( 0x11 )`, `QUAD(_start)`.
fn written(line: &str) -> bool {
    line.split_once('(').is_some_and(|(command, _)| {
        ["BYTE", "SHORT", "LONG", "QUAD", "SQUAD"].contains(&command.trim_end())
    })
}

/// Whether a symbol is only a mark of the assembler: where code or data starts (`$x`, `$d.3`,
/// `$xrv32i2p1…`), or a label of its own such as `.L4`. A map does not say that they are local.
fn assembler_label(name: &str) -> bool {
    let mark = name.strip_prefix('$').and_then(|rest| {
        let rest = rest.strip_prefix(['a', 't', 'd', 'x'])?;
        Some(rest.is_empty() || rest.starts_with(['.', 'r']))
    });
    mark == Some(true) || name.starts_with(".L")
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// As GNU ld 2.4x writes one for a small Cortex-M program.
    pub const GNU: &str = "\
Archive member included to satisfy reference by file (symbol)

libc.a(memcpy.o)              main.o (memcpy)

Discarded input sections

 .text          0x00000000        0x0 crt0.o

Memory Configuration

Name             Origin             Length             Attributes
FLASH            0x08000000         0x00010000         xr
RAM              0x20000000         0x00005000         xrw
*default*        0x00000000         0xffffffff

Linker script and memory map

LOAD crt0.o
LOAD main.o
START GROUP
LOAD libc.a
END GROUP
                0x20005000                _estack = (ORIGIN (RAM) + LENGTH (RAM))

.isr_vector     0x08000000       0xc0
                0x08000000                . = ALIGN (0x4)
 *(.isr_vector)
 .isr_vector    0x08000000       0xc0 crt0.o
                0x08000000                vectors

.text           0x080000c0      0x134
 *(.text .text.*)
 .text          0x080000c0       0x20 crt0.o
                0x080000c0                Reset_Handler
 .text.a_function_with_a_long_name
                0x080000e0      0x100 main.o
                0x080000e0                main
                0x08000120                ns::run(int, char)
 *fill*         0x080001e0        0x4 
 .text.memcpy   0x080001e4       0x10 libc.a(memcpy.o)
                0x080001e4                memcpy
                0x080001f4                _etext = .
                0x080001f4                PROVIDE (etext = .)

.data           0x20000000       0x10 load address 0x080001f4
 .data          0x20000000       0x10 main.o

.bss            0x20000010      0x100 load address 0x08000204
 .bss           0x20000010      0x100 main.o
                0x20000010                buffer

/DISCARD/
 *(.note.*)

.debug_info     0x00000000      0x500
 .debug_info    0x00000000      0x500 main.o
OUTPUT(app.elf elf32-littlearm)
";

    pub const LLD: &str = "\
             VMA              LMA     Size Align Out     In      Symbol
         8000000          8000000      134     4 .text
         8000000          8000000       20     4         crt0.o:(.text)
         8000000          8000000       20     1                 _start
         8000020          8000020      114     4         lib.a(main.o):(.text.main)
         8000020          8000020      100     1                 main
        20000000          8000134       10     4 .data
        20000000          8000134       10     4         main.o:(.data)
        20000010         20000010      100     4 .bss
        20000010         20000010      100     4         main.o:(.bss)
        20000110         20000110        0     1 _end = .
               0                0      500     1 .debug_info
               0                0      500     1         main.o:(.debug_info)
";

    #[test]
    fn a_gnu_map_gives_memory_sections_objects_and_symbols() {
        let p = read(GNU).unwrap();
        assert_eq!(p.regions.len(), 2);
        assert_eq!(
            (p.regions[0].origin, p.regions[0].length),
            (0x0800_0000, 0x10000)
        );
        let sections: Vec<_> = p
            .sections
            .iter()
            .map(|s| (s.name.as_str(), s.address, s.size, s.kind.as_str()))
            .collect();
        assert_eq!(
            sections,
            [
                (".isr_vector", 0x0800_0000, 0xc0, "loaded"),
                (".text", 0x0800_00c0, 0x134, "loaded"),
                (".data", 0x2000_0000, 0x10, "loaded"),
                (".bss", 0x2000_0010, 0x100, "cleared"),
                (".debug_info", 0, 0x500, "not loaded"),
            ]
        );
        let symbols: Vec<_> = p.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            symbols,
            [
                "_estack",
                "vectors",
                "Reset_Handler",
                "main",
                "ns::run(int, char)",
                "memcpy",
                "_etext",
                "etext",
                "buffer"
            ]
        );
        let size = |object: &str, section: &str| {
            p.objects
                .iter()
                .find(|c| c.object == object && c.section == section)
                .map(|c| c.size)
        };
        assert_eq!(size("main.o", ".text"), Some(0x100));
        assert_eq!(size("libc.a(memcpy.o)", ".text"), Some(0x10));
        assert_eq!(size("*fill*", ".text"), Some(4));
        // `.data` is loaded from flash and copied to RAM; `.bss` is only cleared.
        assert!(p.loads.contains(&Load {
            address: 0x2000_0000,
            size: 0x10,
            load_address: 0x0800_01f4,
            file_size: 0x10
        }));
        assert!(p
            .loads
            .iter()
            .any(|l| l.address == 0x2000_0010 && l.file_size == 0));
        assert_eq!(p.loads.len(), 4);
        assert!(
            !p.warnings.iter().any(|w| w.contains("not understood")),
            "{:?}",
            p.warnings
        );
    }

    /// Bytes that the script puts in itself, and what a section was before it was relaxed, are no
    /// symbols.
    #[test]
    fn data_and_relaxed_sizes_are_no_symbols() {
        let before = read(GNU).unwrap();
        let line = "                0x080000c0                Reset_Handler\n";
        let more = "                                 0x24 (size before relaxing)
                0x080000c0        0x4 LONG 0x20005000 _estack
                0x080000c4        0x1 BYTE 0x0\n";
        let text = GNU.replacen(line, &format!("{line}{more}"), 1);
        assert!(text.len() > GNU.len());
        let after = read(&text).unwrap();
        assert_eq!(before.symbols, after.symbols);
        assert_eq!(before.warnings, after.warnings);
        // The bytes are listed with what the object files bring.
        let brought = |name: &str| after.objects.iter().any(|c| c.object == name);
        assert!(brought("LONG 0x20005000 _estack") && brought("BYTE 0x0"));
    }

    #[test]
    fn an_lld_map_gives_the_same_kind_of_facts() {
        let p = read(LLD).unwrap();
        let names: Vec<_> = p.sections.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, [".text", ".data", ".bss", ".debug_info"]);
        assert_eq!(p.loads[1].load_address, 0x0800_0134);
        let main = p.symbols.iter().find(|s| s.name == "main").unwrap();
        assert_eq!((main.address, main.size), (0x0800_0020, Some(0x100)));
        assert!(p.symbols.iter().any(|s| s.name == "_end"));
        assert!(p
            .objects
            .iter()
            .any(|c| c.object == "lib.a(main.o)" && c.size == 0x114));
        assert!(!p.warnings.iter().any(|w| w.contains("not understood")));

        // Assignments in a section, and those that are made only when they are needed.
        let with = |line: &str| {
            let after = "main.o:(.bss)\n";
            let line = format!("        20000110         20000110        0     1 {line}\n");
            read(&LLD.replace(after, &format!("{after}{line}"))).unwrap()
        };
        for set in [
            "_stop = .",
            "PROVIDE(_stop = .)",
            "PROVIDE_HIDDEN ( _stop = . )",
        ] {
            for indent in ["", "        "] {
                let p = with(&format!("{indent}{set}"));
                let stop = p.symbols.iter().find(|s| s.name == "_stop");
                assert_eq!(stop.map(|s| s.address), Some(0x2000_0110), "{set}");
                assert_eq!(p.not_understood, 0, "{set}");
            }
        }
        // The map does not say what these come to.
        let odd = [
            "_stop = . + 0x100",
            "_stop = . + 0x200",
            "_stop += 4",
            "PROVIDE(_stop = 1)",
            "_stop = DEFINED(x) ? 1 :(2)",
            "_stop = DEFINED(x) ? 1 :(3)",
            "_stop += DEFINED(x) ? 1 :(2)",
            "_stop=DEFINED(x)?1:(2)",
            "PROVIDE(_stop=DEFINED(x)?1:(2))",
        ];
        let told = odd.map(|set| {
            let p = with(&format!("        {set}"));
            assert_eq!(p.objects.len(), with(". = ALIGN(4)").objects.len(), "{set}");
            p.not_understood
        });
        let distinct: std::collections::BTreeSet<u64> = told.into_iter().collect();
        assert_eq!((distinct.len(), distinct.contains(&0)), (9, false));
        assert_eq!(with("        . = ALIGN(4)").not_understood, 0);
        // The name of an object file can hold a `=` as well.
        let object = LLD.replace("main.o:(.bss)", "arch=arm/a.o:(.bss)");
        let object = read(&object).unwrap();
        assert!(object.objects.iter().any(|o| o.object == "arch=arm/a.o"));
    }

    /// Maps that LLD 23 wrote for the firmware samples, with a section that the linker
    /// script fills by itself. What they say is what the programs beside them had.
    #[test]
    fn maps_written_by_lld_give_the_flash_and_memory_the_program_takes() {
        let left = include_str!("../../../samples/left/firmware/board-lld.map");
        let right = include_str!("../../../samples/right/firmware/board-lld.map");
        for (text, code, bss) in [(left, 300, 72), (right, 348, 136)] {
            let p = read(text).unwrap();
            let size = |name: &str| p.sections.iter().find(|s| s.name == name).unwrap().size;
            assert_eq!([".text", ".bss"].map(size), [code, bss]);
            assert_eq!([".rodata", ".data", ".version"].map(size), [20, 8, 16]);
            let data = p.loads.iter().find(|l| l.address == 0x2000_0000).unwrap();
            assert_eq!(data.load_address, 0x0800_0000 + code + 20);
            let end = p.sections.iter().find(|s| s.name == ".version").unwrap();
            assert_eq!(end.address + end.size, 0x0800_0000 + code + 20 + 8 + 16);

            // What each part of the script and each object file brought.
            let brought = |object: &str, section: &str| {
                let part = |c: &&Contribution| c.object == object && c.section == section;
                p.objects.iter().find(part).map(|c| c.size)
            };
            assert_eq!(brought("SHORT(0x2233)", ".version"), Some(2));
            let long = "LONG(DEFINED(main) ? 1 : 2)";
            assert_eq!(brought(long, ".version"), Some(4));
            assert_eq!(brought("libsensor.a(sensor.o)", ".bss"), Some(bss - 4));
            assert_eq!(brought("start.o", ".text"), Some(82));

            // The two symbols that are set to an expression are told, and nothing else.
            let told = |w: &String| w.starts_with("2 lines were not understood");
            assert!(p.warnings.iter().any(told), "{:?}", p.warnings);
            let names: Vec<_> = p.symbols.iter().map(|s| s.name.as_str()).collect();
            assert!(
                !names.iter().any(|n| n.starts_with(['.', '$'])),
                "{names:?}"
            );
            assert_eq!(names.contains(&"sensor_peak"), code == 348);
            for name in ["_start", "main", "banner", "limit", "samples", "__bss_end"] {
                assert_eq!(names.iter().filter(|n| **n == name).count(), 1, "{name}");
            }
        }
    }

    #[test]
    fn labels_of_the_assembler_are_told_from_symbols() {
        for name in [
            "$x",
            "$d.12",
            "$a",
            "$t.0",
            "$xrv32i2p1_m2p0",
            ".L0",
            ".LC1",
        ] {
            assert!(assembler_label(name), "{name}");
        }
        for name in [
            "$", "$start", "$data", "$total", "L0", "main", "_start", "$y",
        ] {
            assert!(!assembler_label(name), "{name}");
        }
        for line in ["BYTE ( 0x11 )", "QUAD(_start)", "LONG(DEFINED(x) ? 1 :(2))"] {
            assert!(written(line), "{line}");
        }
        for line in ["BYTES(1)", "main.o:(.text)", "LONG", ". = ALIGN(4)"] {
            assert!(!written(line), "{line}");
        }
    }

    #[test]
    fn other_dialects_are_refused_and_odd_lines_are_reported() {
        let apple = "# Path: a.out\n# Arch: arm64\n# Sections:\n";
        assert!(read(apple).unwrap_err().to_string().contains("dialect"));
        assert!(dialect("").is_none());
        let odd = GNU.replace("START GROUP", "SOMETHING NEW here");
        let p = read(&odd).unwrap();
        let warning = p
            .warnings
            .iter()
            .find(|w| w.contains("not understood"))
            .unwrap();
        assert!(warning.contains("SOMETHING NEW here"), "{warning}");
    }

    #[test]
    fn cut_and_shuffled_maps_never_panic() {
        for text in [GNU, LLD] {
            for end in 0..text.len() {
                if text.is_char_boundary(end) {
                    let _ = read(&text[..end]);
                }
            }
            let mut lines: Vec<&str> = text.lines().collect();
            for turn in 0..lines.len() {
                lines.rotate_left(turn % 7);
                let _ = read(&lines.join("\n"));
            }
        }
    }
}
