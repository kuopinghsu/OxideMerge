//! Mach-O programs, libraries and object files of macOS and iOS: headers, load commands,
//! sections, symbols and the libraries they need. A universal file holds one program for each
//! of several processors, of which one is chosen to compare.

use super::super::extract::{
    elf::{c_string, name_in},
    piece,
};
use super::program::{digest_sections, yes_no, Format, Load, Program, Section, Symbol};
use anyhow::{bail, Result};
use std::fs::File;
use std::path::Path;

const MAX_COMMANDS: u64 = 10_000;
const MAX_COMMAND_BYTES: u64 = 16 << 20;
/// A Java class file starts with the same four bytes as a universal file, and then its version,
/// 45 or more.
const MAX_ARCHITECTURES: u64 = 30;

/// Numbers in the byte order of the file.
#[derive(Clone, Copy)]
struct Order {
    little: bool,
}

impl Order {
    fn number(self, b: &[u8], at: usize, size: usize) -> u64 {
        let Some(b) = at.checked_add(size).and_then(|end| b.get(at..end)) else {
            return 0;
        };
        let add = |n: u64, &b: &u8| n << 8 | u64::from(b);
        if self.little {
            b.iter().rev().fold(0, add)
        } else {
            b.iter().fold(0, add)
        }
    }
}

/// The name of a processor, as `lipo` and `--arch` write it.
fn architecture(cpu: u64, subtype: u64) -> String {
    let subtype = subtype & 0x00ff_ffff;
    match (cpu, subtype) {
        (7, _) => "i386".into(),
        (0x0100_0007, 8) => "x86_64h".into(),
        (0x0100_0007, _) => "x86_64".into(),
        (12, 9) => "armv7".into(),
        (12, 11) => "armv7s".into(),
        (12, 12) => "armv7k".into(),
        (12, _) => "arm".into(),
        (0x0100_000c, 2) => "arm64e".into(),
        (0x0100_000c, _) => "arm64".into(),
        (0x0200_000c, _) => "arm64_32".into(),
        (18, _) => "ppc".into(),
        (0x0100_0012, _) => "ppc64".into(),
        _ => format!("cpu {cpu}"),
    }
}

/// Whether `head`, the first bytes of a file, are those of a Mach-O or universal file.
pub fn is(head: &[u8]) -> bool {
    match head.get(..4) {
        Some([0xfe, 0xed, 0xfa, 0xce | 0xcf] | [0xce | 0xcf, 0xfa, 0xed, 0xfe]) => true,
        Some([0xca, 0xfe, 0xba, 0xbe | 0xbf]) => {
            let count = Order { little: false }.number(head, 4, 4);
            head.len() >= 8 && (1..=MAX_ARCHITECTURES).contains(&count)
        }
        _ => false,
    }
}

/// Reads the program for `wanted`, or the only one there is.
pub fn read(path: &Path, wanted: Option<&str>) -> Result<Program> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let head = piece(&mut file, 0, 8, len)?;
    if !is(&head) {
        bail!("not a Mach-O file");
    }
    let mut found = vec![(0, len, String::new())];
    let universal = head[..3] == [0xca, 0xfe, 0xba];
    if universal {
        let order = Order { little: false };
        let entry = if head[3] == 0xbf { 32 } else { 20 };
        let count = order.number(&head, 4, 4);
        let table = piece(&mut file, 8, count * entry, len)?;
        found = table
            .chunks_exact(entry as usize)
            .map(|e| {
                let (at, size) = if entry == 32 {
                    (order.number(e, 8, 8), order.number(e, 16, 8))
                } else {
                    (order.number(e, 8, 4), order.number(e, 12, 4))
                };
                let name = architecture(order.number(e, 0, 4), order.number(e, 4, 4));
                (at, size, name)
            })
            .collect();
        if (found.len() as u64) < count {
            bail!("the list of architectures is cut short");
        }
    }
    let names: Vec<String> = found.iter().map(|f| f.2.clone()).collect();
    let (start, size, _) = match wanted {
        Some(name) if universal => match found.into_iter().find(|f| f.2 == name) {
            Some(f) => f,
            None => bail!(
                "holds no {name} program, only {}; choose one with --arch",
                names.join(", ")
            ),
        },
        None if found.len() > 1 => bail!(
            "is a universal file for {}; choose one with --arch",
            names.join(", ")
        ),
        _ => found.remove(0),
    };
    if start.checked_add(size).is_none_or(|end| end > len) {
        bail!("the program lies outside the file");
    }
    let mut out = thin(&mut file, start, start + size)?;
    if universal {
        out.properties.push(("architectures", names.join(", ")));
    }
    let name = &out.properties[0].1;
    if let Some(wanted) = wanted.filter(|w| w != name) {
        bail!("is for {name}, not {wanted}");
    }
    digest_sections(&mut file, &mut out)?;
    Ok(out)
}

/// The program from `start` to `end` in the file, for one architecture.
fn thin(file: &mut File, start: u64, end: u64) -> Result<Program> {
    let header = piece(file, start, 32, end)?;
    let (little, wide) = match header.get(..4) {
        Some([0xfe, 0xed, 0xfa, 0xce]) => (false, false),
        Some([0xfe, 0xed, 0xfa, 0xcf]) => (false, true),
        Some([0xce, 0xfa, 0xed, 0xfe]) => (true, false),
        Some([0xcf, 0xfa, 0xed, 0xfe]) => (true, true),
        _ => bail!("not a Mach-O program"),
    };
    let order = Order { little };
    let native = if wide { 8 } else { 4 };
    let kind = order.number(&header, 12, 4);
    let mut out = Program::new(Format::MachO);
    out.properties = vec![
        (
            "machine",
            architecture(order.number(&header, 4, 4), order.number(&header, 8, 4)),
        ),
        ("class", if wide { "64-bit" } else { "32-bit" }.into()),
        (
            "type",
            match kind {
                1 => "object file".into(),
                2 => "executable".into(),
                6 => "library".into(),
                7 => "dynamic linker".into(),
                8 => "bundle".into(),
                9 => "library stub".into(),
                10 => "debug symbols".into(),
                11 => "kernel extension".into(),
                other => format!("type {other}"),
            },
        ),
        ("flags", format!("0x{:08x}", order.number(&header, 24, 4))),
    ];
    let count = order.number(&header, 16, 4);
    let size = order.number(&header, 20, 4);
    if count > MAX_COMMANDS || size > MAX_COMMAND_BYTES {
        bail!("{count} load commands of {size} bytes are more than any program has");
    }
    let commands = piece(file, start + if wide { 32 } else { 28 }, size, end)?;
    let mut rest = commands.as_slice();
    let (mut text_at, mut entry, mut table) = (None, None, None);
    let mut signed = false;
    let mut paths = Vec::new();
    // Where each section is in `out.sections`, by the number that symbols call it.
    let mut numbered = Vec::new();
    for n in 0..count {
        let (command, length) = (order.number(rest, 0, 4), order.number(rest, 4, 4) as usize);
        if length < 8 || length > rest.len() {
            out.warnings
                .push(format!("only {n} of {count} load commands could be read"));
            break;
        }
        let (c, after) = rest.split_at(length);
        rest = after;
        let text = |at: usize| c_string(c, order.number(c, at, 4) as usize);
        let version = |at: usize| {
            let v = order.number(c, at, 4);
            format!("{}.{}.{}", v >> 16, v >> 8 & 0xff, v & 0xff)
        };
        match command {
            0x1 | 0x19 => {
                let wide = command == 0x19;
                if c.len() < if wide { 72 } else { 56 } {
                    continue;
                }
                segment(&mut out, &mut numbered, order, c, wide, start, &mut text_at);
            }
            0x2 => {
                table = Some([8, 12, 16, 20].map(|at| order.number(c, at, 4)));
            }
            0xc | 0x20 | 0x8000_0018 | 0x8000_001f | 0x8000_0023 => out.libraries.push(text(8)),
            0xd => out.properties.push(("library_name", text(8))),
            0x1b if c.len() >= 24 => {
                let id: String = c[8..24].iter().map(|b| format!("{b:02x}")).collect();
                out.properties.push(("uuid", id));
            }
            0x1d => signed = true,
            0x24 | 0x25 => out.properties.push(("minimum_system", version(8))),
            0x32 => {
                let platform = match order.number(c, 8, 4) {
                    1 => "macOS".into(),
                    2 => "iOS".into(),
                    3 => "tvOS".into(),
                    4 => "watchOS".into(),
                    6 => "Mac Catalyst".into(),
                    11 => "visionOS".into(),
                    other => format!("platform {other}"),
                };
                out.properties
                    .push(("minimum_system", format!("{platform} {}", version(12))));
                out.properties.push(("sdk", version(16)));
            }
            0x8000_001c => paths.push(text(8)),
            0x8000_0028 => entry = Some(order.number(c, 8, 8)),
            _ => {}
        }
    }
    if let Some(entry) = entry {
        let address = text_at.unwrap_or(0u64).wrapping_add(entry);
        out.properties.push(("entry", format!("0x{address:x}")));
    }
    if !paths.is_empty() {
        out.properties
            .push(("library_search_path", paths.join(":")));
    }
    out.properties.push(("certificate_present", yes_no(signed)));
    let mut debug = out.sections.iter().any(|s| s.name.starts_with("__DWARF,"));
    if let Some([symbols_at, count, strings_at, strings_size]) = table {
        let strings = piece(file, start + strings_at, strings_size, end)?;
        let entry = 8 + native;
        let bytes = piece(file, start + symbols_at, count * entry as u64, end)?;
        if bytes.len() as u64 != count * entry as u64 {
            out.warnings
                .push("the symbol table is cut short or too large to read whole".into());
            out.symbols_omitted += (count as usize).saturating_sub(bytes.len() / entry);
        }
        for (n, s) in bytes.chunks_exact(entry).enumerate() {
            super::super::cancel::check_every(n, 1 << 14);
            let kind = s[4];
            // Marks for the debugger.
            if kind & 0xe0 != 0 {
                debug = true;
                continue;
            }
            let Some(name) = name_in(&strings, strings_size, order.number(s, 0, 4) as usize) else {
                out.symbols_omitted += 1;
                continue;
            };
            if name.is_empty() {
                continue;
            }
            let section = match kind & 0x0e {
                0 => "UND".to_string(),
                2 => "ABS".to_string(),
                _ => (s[5] as usize)
                    .checked_sub(1)
                    .and_then(|i| *numbered.get(i)?)
                    .map_or_else(
                        || format!("[{}]", s[5]),
                        |i: usize| out.sections[i].name.clone(),
                    ),
            };
            let binding = match (kind & 1 != 0, order.number(s, 6, 2) & 0xc0 != 0) {
                (true, true) => "WEAK",
                (true, false) => "GLOBAL",
                _ => "LOCAL",
            };
            out.symbol(Symbol {
                name,
                kind: if section == "UND" { "import" } else { "symbol" }.into(),
                section,
                binding: binding.into(),
                size: None,
                address: order.number(s, 8, native),
            });
        }
    }
    let local = out.symbols.iter().any(|s| s.binding == "LOCAL");
    out.properties.push(("symbols_stripped", yes_no(!local)));
    out.properties.push(("debug_information", yes_no(debug)));
    Ok(out)
}

/// Adds a segment's sections, or the segment where it has none. Only sections have a number, so
/// `__PAGEZERO` and the like take none; one that cannot be read keeps its own.
#[allow(clippy::too_many_arguments)]
fn segment(
    out: &mut Program,
    numbered: &mut Vec<Option<usize>>,
    order: Order,
    c: &[u8],
    wide: bool,
    start: u64,
    text_at: &mut Option<u64>,
) {
    let fixed = |b: &[u8]| c_string(b, 0);
    let native = if wide { 8 } else { 4 };
    let name = fixed(&c[8..24]);
    let number = |n: usize| order.number(c, 24 + n * native, native);
    let (address, size, offset, file_size) = (number(0), number(1), number(2), number(3));
    let protection = order.number(c, 24 + 4 * native + 4, 4);
    let count = order.number(c, 24 + 4 * native + 8, 4) as usize;
    let access: String = [(1, 'r'), (2, 'w'), (4, 'x')]
        .iter()
        .filter(|(bit, _)| protection & bit != 0)
        .map(|&(_, letter)| letter)
        .collect();
    if name == "__TEXT" {
        *text_at = Some(address);
    }
    if size > 0 && !access.is_empty() {
        out.loads.push(Load {
            address,
            size,
            load_address: address,
            file_size,
        });
    }
    let entry = if wide { 80 } else { 68 };
    let sections = &c[if wide { 72 } else { 56 }..];
    let read = (sections.len() / entry).min(count);
    if read < count {
        out.warnings.push(format!(
            "only {read} of {count} sections of {name} could be read"
        ));
    }
    let listed = out.sections.len();
    numbered.extend((listed..listed + read).map(Some));
    // A symbol has one byte for the number.
    numbered.extend(std::iter::repeat_n(None, (count - read).min(255)));
    if read == 0 {
        out.sections.push(Section {
            name,
            kind: "segment".into(),
            access,
            address,
            size,
            file_size,
            offset: start.wrapping_add(offset),
            align: 0,
            load_address: None,
            content: None,
        });
        return;
    }
    for s in sections.chunks_exact(entry).take(read) {
        let after = 32 + 2 * native;
        let size = order.number(s, 32 + native, native);
        let traits = order.number(s, after + 16, 4);
        // Zero-filled sections have no bytes in the file.
        let cleared = matches!(traits & 0xff, 1 | 0xc | 0x12);
        out.sections.push(Section {
            name: format!("{},{}", fixed(&s[16..32]), fixed(&s[..16])),
            kind: if cleared {
                "cleared"
            } else if traits & 0x8000_0400 != 0 {
                "code"
            } else {
                "data"
            }
            .into(),
            access: access.clone(),
            address: order.number(s, 32, native),
            size,
            file_size: if cleared { 0 } else { size },
            offset: start.wrapping_add(order.number(s, after, 4)),
            load_address: None,
            align: 1u64
                .checked_shl(order.number(s, after + 4, 4) as u32)
                .unwrap_or(0),
            content: None,
        });
    }
}
