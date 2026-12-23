//! Windows executables and libraries (PE) and object files (COFF): headers, sections, imports,
//! exports and the symbols an object file or a MinGW build keeps. Nothing is run, and a
//! signature is only told to be there: whether it can be trusted is for Windows to say.

use super::super::extract::{
    elf::{c_string, name_in},
    piece,
};
use super::program::{digest_sections, yes_no, Format, Load, Program, Section, Symbol};
use anyhow::{bail, Result};
use std::fs::File;
use std::path::Path;

const MAX_SECTIONS: usize = 4096;
const MAX_LIBRARIES: usize = 4096;
/// Imported or exported names read in total.
const MAX_NAMES: usize = 200_000;
/// The longest name read of a function or library.
const MAX_NAME: u64 = 4096;

fn u16_at(b: &[u8], at: usize) -> u64 {
    b.get(at..at + 2)
        .map_or(0, |b| u64::from(u16::from_le_bytes([b[0], b[1]])))
}
fn u32_at(b: &[u8], at: usize) -> u64 {
    b.get(at..at + 4).map_or(0, |b| {
        u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    })
}
fn u64_at(b: &[u8], at: usize) -> u64 {
    u32_at(b, at) | u32_at(b, at + 4) << 32
}

/// The name of a machine, or none for a number that is no known one.
fn machine(value: u64) -> Option<&'static str> {
    Some(match value {
        0x014c => "x86",
        0x8664 => "x86-64",
        0x01c0 => "ARM",
        0x01c4 => "ARM Thumb-2",
        0xaa64 => "ARM64",
        0xa641 => "ARM64EC",
        0x0200 => "IA-64",
        0x5032 => "RISC-V 32-bit",
        0x5064 => "RISC-V 64-bit",
        0x0ebc => "EFI byte code",
        _ => return None,
    })
}

fn subsystem(value: u64) -> String {
    match value {
        1 => "native".into(),
        2 => "Windows".into(),
        3 => "console".into(),
        9 => "Windows CE".into(),
        10 => "EFI application".into(),
        11 => "EFI boot driver".into(),
        12 => "EFI runtime driver".into(),
        14 => "Xbox".into(),
        16 => "boot application".into(),
        other => format!("{other}"),
    }
}

/// A file being read, with the way from an address in memory to a place in it.
struct Image<'a> {
    file: &'a mut File,
    len: u64,
    /// Address, size in memory or in the file, whichever is more, and offset of each section.
    map: Vec<(u64, u64, u64)>,
}

impl Image<'_> {
    fn offset(&self, address: u64) -> Option<u64> {
        self.map
            .iter()
            .find(|&&(start, size, _)| address >= start && address - start < size)
            .and_then(|&(start, _, offset)| offset.checked_add(address - start))
    }
    fn at(&mut self, address: u64, size: u64) -> Result<Vec<u8>> {
        match self.offset(address) {
            Some(offset) => piece(self.file, offset, size, self.len),
            None => Ok(Vec::new()),
        }
    }
    fn name(&mut self, address: u64) -> Result<String> {
        // Most names are short; only a longer one needs the second read.
        let short = self.at(address, 128)?;
        if short.contains(&0) || short.len() < 128 {
            return Ok(c_string(&short, 0));
        }
        Ok(c_string(&self.at(address, MAX_NAME)?, 0))
    }
}

/// Whether `head`, the first bytes of a file, are those of a COFF object file. It has no mark
/// of its own, so all of its header has to make sense.
pub fn is_object(head: &[u8], len: u64) -> bool {
    head.len() >= 20
        && machine(u16_at(head, 0)).is_some()
        && (1..=MAX_SECTIONS as u64).contains(&u16_at(head, 2))
        && u16_at(head, 16) == 0
        && 20 + 40 * u16_at(head, 2) <= len
        && u32_at(head, 8) + 18 * u32_at(head, 12) <= len
}

/// Where the PE header is in a file that starts with `head`, if it is an executable.
pub fn header_offset(file: &mut File, head: &[u8], len: u64) -> Result<Option<u64>> {
    if head.len() < 64 || &head[..2] != b"MZ" {
        return Ok(None);
    }
    let at = u32_at(head, 0x3c);
    let mark = piece(file, at, 4, len)?;
    Ok((mark == b"PE\0\0").then_some(at + 4))
}

pub fn read(path: &Path) -> Result<Program> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let head = piece(&mut file, 0, 64, len)?;
    let (format, coff_at) = match header_offset(&mut file, &head, len)? {
        Some(at) => (Format::Pe, at),
        None if is_object(&head, len) => (Format::Coff, 0),
        None => bail!("not a PE or COFF file"),
    };
    let coff = piece(&mut file, coff_at, 20, len)?;
    if coff.len() < 20 {
        bail!("the PE header is cut short");
    }
    let mut out = Program::new(format);
    let count = u16_at(&coff, 2) as usize;
    let (symbols_at, symbol_count) = (u32_at(&coff, 8), u32_at(&coff, 12));
    let optional_size = u16_at(&coff, 16);
    let traits = u16_at(&coff, 18);
    let optional = piece(&mut file, coff_at + 20, optional_size, len)?;
    let wide = u16_at(&optional, 0) == 0x20b;
    let name = u16_at(&coff, 0);
    out.properties.push((
        "machine",
        machine(name).map_or_else(|| format!("0x{name:04x}"), str::to_owned),
    ));
    let mut base = 0;
    let mut directories = Vec::new();
    if format == Format::Pe {
        if !matches!(u16_at(&optional, 0), 0x10b | 0x20b) {
            bail!("unknown optional header 0x{:x}", u16_at(&optional, 0));
        }
        base = if wide {
            u64_at(&optional, 24)
        } else {
            u32_at(&optional, 28)
        };
        let entry = u32_at(&optional, 16);
        let (counted_at, first) = if wide { (108, 112) } else { (92, 96) };
        let listed = u32_at(&optional, counted_at).min(16) as usize;
        directories = (0..listed)
            .map(|i| {
                (
                    u32_at(&optional, first + 8 * i),
                    u32_at(&optional, first + 8 * i + 4),
                )
            })
            .collect();
        let has = |i: usize| {
            directories
                .get(i)
                .is_some_and(|&(at, size)| at > 0 && size > 0)
        };
        out.properties.extend([
            (
                "type",
                if traits & 0x2000 != 0 {
                    "library"
                } else {
                    "executable"
                }
                .to_string(),
            ),
            ("class", if wide { "PE32+" } else { "PE32" }.to_string()),
            ("subsystem", subsystem(u16_at(&optional, 68))),
            ("image_base", format!("0x{base:x}")),
            (
                "entry",
                if entry == 0 {
                    "none".into()
                } else {
                    format!("0x{:x}", base.wrapping_add(entry))
                },
            ),
            ("time_stamp", format!("0x{:08x}", u32_at(&coff, 4))),
            (
                "dll_characteristics",
                format!("0x{:04x}", u16_at(&optional, 70)),
            ),
            ("certificate_present", yes_no(has(4))),
            ("debug_directory", yes_no(has(6))),
            ("managed_code", yes_no(has(14))),
        ]);
    } else {
        out.properties.push(("type", "object file".into()));
    }

    // Names longer than eight bytes, and those of symbols, are in a table after the symbols.
    let strings_at = symbols_at + 18 * symbol_count;
    let (strings, strings_size) = if symbols_at > 0 {
        let size = u32_at(&piece(&mut file, strings_at, 4, len)?, 0);
        (piece(&mut file, strings_at, size, len)?, size)
    } else {
        (Vec::new(), 0)
    };
    let table = piece(
        &mut file,
        coff_at + 20 + optional_size,
        (count.min(MAX_SECTIONS) * 40) as u64,
        len,
    )?;
    if count > MAX_SECTIONS || table.len() < count.min(MAX_SECTIONS) * 40 {
        out.cut = true;
        out.warnings.push(format!(
            "{} of {count} sections were read",
            table.len() / 40
        ));
    }
    let mut map = Vec::new();
    for s in table.as_chunks::<40>().0 {
        let short = c_string(&s[..8], 0);
        let name = short
            .strip_prefix('/')
            .and_then(|n| n.parse::<usize>().ok())
            .map(|at| c_string(&strings, at))
            .filter(|n| !n.is_empty())
            .unwrap_or(short);
        let (virtual_size, address) = (u32_at(s, 8), u32_at(s, 12));
        let (raw_size, offset) = (u32_at(s, 16), u32_at(s, 20));
        let traits = u32_at(s, 36);
        // An object file has no size in memory; of an image, the file may round its bytes up.
        let size = if virtual_size == 0 {
            raw_size
        } else {
            virtual_size
        };
        let cleared = traits & 0x80 != 0 && traits & 0x60 == 0;
        let file_size = if cleared || offset == 0 {
            0
        } else {
            raw_size.min(size)
        };
        map.push((address, size.max(raw_size), offset));
        let access = [(0x4000_0000, 'r'), (0x8000_0000, 'w'), (0x2000_0000, 'x')]
            .iter()
            .filter(|(bit, _)| traits & bit != 0)
            .map(|&(_, letter)| letter)
            .collect();
        let address = base.wrapping_add(address);
        if format == Format::Pe && size > 0 {
            out.loads.push(Load {
                address,
                size,
                load_address: address,
                file_size,
            });
        }
        let align = (traits >> 20) & 0xf;
        out.sections.push(Section {
            name,
            kind: match traits & 0xe0 {
                0x20 => "code",
                0x40 => "data",
                0x80 => "cleared",
                0x60 | 0xa0 | 0xe0 => "code and data",
                _ => "other",
            }
            .into(),
            access,
            address,
            size,
            file_size,
            offset,
            align: if align > 0 { 1 << (align - 1) } else { 0 },
            load_address: None,
            content: None,
        });
    }

    let mut image = Image {
        file: &mut file,
        len,
        map,
    };
    let directory = |i: usize| directories.get(i).copied().filter(|d| d.0 > 0 && d.1 > 0);
    let mut names_left = MAX_NAMES;
    if let Some((at, _)) = directory(1) {
        imports(&mut image, &mut out, at, wide, &mut names_left)?;
    }
    if let Some((at, _)) = directory(0) {
        exports(&mut image, &mut out, at, base, &mut names_left)?;
    }
    if names_left == 0 {
        out.warnings.push(format!(
            "only {MAX_NAMES} imported and exported names were read"
        ));
        out.symbols_omitted += 1;
    }
    if symbols_at > 0 && symbol_count > 0 {
        let strings = (&strings[..], strings_size);
        coff_symbols(&mut file, &mut out, symbols_at, symbol_count, strings, len)?;
    }
    digest_sections(&mut file, &mut out)?;
    Ok(out)
}

/// The functions the image asks other libraries for.
fn imports(
    image: &mut Image,
    out: &mut Program,
    at: u64,
    wide: bool,
    names_left: &mut usize,
) -> Result<()> {
    let size = if wide { 8 } else { 4 };
    for n in 0..MAX_LIBRARIES as u64 {
        super::super::cancel::check();
        let entry = image.at(at + 20 * n, 20)?;
        let (lookup, name, addresses) = (u32_at(&entry, 0), u32_at(&entry, 12), u32_at(&entry, 16));
        if entry.len() < 20 || name == 0 {
            break;
        }
        let library = image.name(name)?;
        // The lookup table is what the file was linked with; without one, the address table
        // still holds it, as nothing has loaded the file.
        let table = if lookup > 0 { lookup } else { addresses };
        for k in 0.. {
            if *names_left == 0 {
                break;
            }
            let thunk = image.at(table + size * k, size)?;
            let value = if wide {
                u64_at(&thunk, 0)
            } else {
                u32_at(&thunk, 0)
            };
            if thunk.len() < size as usize || value == 0 {
                break;
            }
            *names_left -= 1;
            let by_number = value >> (8 * size - 1) == 1;
            let name = if by_number {
                format!("#{}", value & 0xffff)
            } else {
                // Two bytes of hint come before the name.
                image.name((value & 0x7fff_ffff) + 2)?
            };
            out.symbol(Symbol {
                name,
                kind: "import".into(),
                section: library.clone(),
                binding: String::new(),
                size: None,
                address: 0,
            });
        }
        out.libraries.push(library);
    }
    Ok(())
}

/// The functions the image offers.
fn exports(
    image: &mut Image,
    out: &mut Program,
    at: u64,
    base: u64,
    names_left: &mut usize,
) -> Result<()> {
    let directory = image.at(at, 40)?;
    if directory.len() < 40 {
        return Ok(());
    }
    let first = u32_at(&directory, 16);
    let functions = u32_at(&directory, 20).min(MAX_NAMES as u64);
    let names = u32_at(&directory, 24).min(MAX_NAMES as u64);
    let addresses = image.at(u32_at(&directory, 28), 4 * functions)?;
    let name_table = image.at(u32_at(&directory, 32), 4 * names)?;
    let numbers = image.at(u32_at(&directory, 36), 2 * names)?;
    let library = image.name(u32_at(&directory, 12))?;
    if !library.is_empty() {
        out.properties.push(("library_name", library));
    }
    let mut named = std::collections::HashSet::new();
    let add = |out: &mut Program, name: String, index: usize| {
        let address = u32_at(&addresses, 4 * index);
        if address != 0 {
            out.symbol(Symbol {
                name,
                kind: "export".into(),
                section: String::new(),
                binding: "GLOBAL".into(),
                size: None,
                address: base.wrapping_add(address),
            });
        }
    };
    for k in 0..name_table.len() / 4 {
        if *names_left == 0 {
            return Ok(());
        }
        *names_left -= 1;
        let index = u16_at(&numbers, 2 * k) as usize;
        let name = image.name(u32_at(&name_table, 4 * k))?;
        named.insert(index);
        add(out, name, index);
    }
    // What is offered by number alone.
    for index in 0..addresses.len() / 4 {
        if !named.contains(&index) {
            if *names_left == 0 {
                break;
            }
            *names_left -= 1;
            add(out, format!("#{}", first + index as u64), index);
        }
    }
    Ok(())
}

/// The symbol table of an object file, or of an image that kept it, as MinGW's do.
fn coff_symbols(
    file: &mut File,
    out: &mut Program,
    at: u64,
    count: u64,
    (strings, strings_size): (&[u8], u64),
    len: u64,
) -> Result<()> {
    let table = piece(file, at, 18 * count, len)?;
    let mut skip = 0;
    for (n, s) in table.as_chunks::<18>().0.iter().enumerate() {
        super::super::cancel::check_every(n, 1 << 14);
        if skip > 0 {
            skip -= 1;
            continue;
        }
        skip = s[17];
        let name = if u32_at(s, 0) == 0 {
            name_in(strings, strings_size, u32_at(s, 4) as usize)
        } else {
            Some(c_string(&s[..8], 0))
        };
        let number = u16_at(s, 12) as u16 as i16;
        let class = s[16];
        // Files, sections and debugging marks are not symbols of the program.
        if !matches!(class, 2 | 3 | 105) || number == -2 {
            continue;
        }
        let Some(name) = name else {
            out.symbols_omitted += 1;
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let place = usize::try_from(number)
            .ok()
            .and_then(|n| n.checked_sub(1))
            .and_then(|n| out.sections.get(n));
        if class == 3 && place.is_some_and(|p| p.name == name) {
            continue;
        }
        let address = place.map_or(0, |p| p.address).wrapping_add(u32_at(s, 8));
        let section = match number {
            0 => "UND".to_string(),
            -1 => "ABS".to_string(),
            _ => place.map_or_else(|| format!("[{number}]"), |p| p.name.clone()),
        };
        out.symbol(Symbol {
            name,
            kind: if u16_at(s, 14) >> 4 & 3 == 2 {
                "FUNC"
            } else {
                "NOTYPE"
            }
            .into(),
            section,
            binding: match class {
                2 => "GLOBAL",
                105 => "WEAK",
                _ => "LOCAL",
            }
            .into(),
            size: None,
            address,
        });
    }
    if (table.len() as u64) < 18 * count {
        out.warnings
            .push("the symbol table is cut short or too large to read whole".into());
        out.symbols_omitted += (18 * count - table.len() as u64) as usize / 18;
    }
    Ok(())
}
