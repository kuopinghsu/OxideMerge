use super::*;
use std::path::PathBuf;

/// The fields of a section as [`elf`] writes it.
struct S<'a> {
    name: &'a str,
    kind: u32,
    flags: u64,
    address: u64,
    bytes: &'a [u8],
    /// For a section without bytes in the file.
    cleared: u64,
}

fn s<'a>(name: &'a str, kind: u32, flags: u64, address: u64, bytes: &'a [u8]) -> S<'a> {
    S {
        name,
        kind,
        flags,
        address,
        bytes,
        cleared: 0,
    }
}

/// An ELF program of the given width and byte order. Each loaded section is a segment of its
/// own, loaded `apart` below where it runs when it can be written to. `symbols` are name,
/// address, size, type and binding, and section number.
fn elf(
    wide: bool,
    little: bool,
    sections: &[S],
    symbols: &[(&str, u64, u64, u8, u16)],
    apart: u64,
    table: bool,
) -> Vec<u8> {
    let number = |value: u64, size: usize| -> Vec<u8> {
        let mut b = value.to_le_bytes()[..size].to_vec();
        if !little {
            b.reverse();
        }
        b
    };
    let native = if wide { 8 } else { 4 };
    let (head, ph, sh) = if wide { (64, 56, 64) } else { (52, 32, 40) };
    let mut strings = vec![0u8];
    let mut entries = vec![0u8; if wide { 24 } else { 16 }];
    for &(name, address, size, info, section) in symbols {
        let at = strings.len() as u64;
        strings.extend(name.as_bytes());
        strings.push(0);
        entries.extend(number(at, 4));
        if wide {
            entries.extend([info, 0]);
            entries.extend(number(section.into(), 2));
            entries.extend(number(address, 8));
            entries.extend(number(size, 8));
        } else {
            entries.extend(number(address, 4));
            entries.extend(number(size, 4));
            entries.extend([info, 0]);
            entries.extend(number(section.into(), 2));
        }
    }
    let strtab = sections.len() as u32 + 2;
    let mut all: Vec<(S, u32)> = sections
        .iter()
        .map(|x| {
            let copy = S {
                cleared: x.cleared,
                ..s(x.name, x.kind, x.flags, x.address, x.bytes)
            };
            (copy, 0)
        })
        .collect();
    if !symbols.is_empty() {
        all.push((s(".symtab", 2, 0, 0, &entries), strtab));
        all.push((s(".strtab", 3, 0, 0, &strings), 0));
    }
    let mut names = vec![0u8];
    let mut name_at: Vec<u64> = Vec::new();
    for name in all.iter().map(|x| x.0.name).chain([".shstrtab"]) {
        name_at.push(names.len() as u64);
        names.extend(name.as_bytes());
        names.push(0);
    }
    all.push((s(".shstrtab", 3, 0, 0, &names), 0));
    let loaded: Vec<usize> = (0..all.len())
        .filter(|&i| all[i].0.flags & 2 != 0)
        .collect();
    let mut at = (head + ph * loaded.len()) as u64;
    let mut body: Vec<u8> = Vec::new();
    let mut offsets = Vec::new();
    for (section, _) in &all {
        offsets.push(at);
        body.extend(section.bytes);
        at += section.bytes.len() as u64;
    }
    let size = |x: &S| x.bytes.len() as u64 + x.cleared;
    let mut out = b"\x7fELF".to_vec();
    out.extend([if wide { 2 } else { 1 }, if little { 1 } else { 2 }, 1, 0]);
    out.extend([0; 8]);
    out.extend(number(2, 2));
    out.extend(number(243, 2));
    out.extend(number(1, 4));
    out.extend(number(sections.first().map_or(0, |x| x.address), native));
    out.extend(number(head as u64, native));
    out.extend(number(if table { at } else { 0 }, native));
    out.extend(number(0, 4));
    let counts = [
        head as u64,
        ph as u64,
        loaded.len() as u64,
        sh as u64,
        if table { all.len() as u64 + 1 } else { 0 },
        if table { all.len() as u64 } else { 0 },
    ];
    for n in counts {
        out.extend(number(n, 2));
    }
    for &i in &loaded {
        let x = &all[i].0;
        let flags = 4 | if x.flags & 1 != 0 { 2 } else { 0 } | u64::from(x.flags & 4 != 0);
        let physical = if x.flags & 1 != 0 {
            x.address - apart
        } else {
            x.address
        };
        out.extend(number(1, 4));
        if wide {
            out.extend(number(flags, 4));
        }
        for n in [
            offsets[i],
            x.address,
            physical,
            x.bytes.len() as u64,
            size(x),
        ] {
            out.extend(number(n, native));
        }
        if !wide {
            out.extend(number(flags, 4));
        }
        out.extend(number(4, native));
    }
    out.extend(body);
    if table {
        out.extend(vec![0; sh]);
        for (i, (x, link)) in all.iter().enumerate() {
            out.extend(number(name_at[i], 4));
            out.extend(number(x.kind.into(), 4));
            for n in [x.flags, x.address, offsets[i], size(x)] {
                out.extend(number(n, native));
            }
            out.extend(number((*link).into(), 4));
            out.extend(number(0, 4));
            out.extend(number(4, native));
            out.extend(number(0, native));
        }
    }
    out
}

/// A program of code, data and cleared memory.
fn board(wide: bool, little: bool, code: &[u8], bss: u64, table: bool) -> Vec<u8> {
    let sections = [
        s(".text", 1, 6, 0x0800_0000, code),
        s(".data", 1, 3, 0x2000_0000, &[1, 2, 3, 4]),
        S {
            cleared: bss,
            ..s(".bss", 8, 3, 0x2000_0010, &[])
        },
    ];
    let symbols = [
        ("main", 0x0800_0000, code.len() as u64, 0x12, 1),
        ("helper", 0x0800_0002, 2, 0x02, 1),
        ("helper", 0x0800_0004, 4, 0x02, 1),
        ("state", 0x2000_0000, 4, 0x11, 2),
        ("missing", 0, 0, 0x10, 0),
    ];
    elf(wide, little, &sections, &symbols, 0x1800_0000 - 0x10, table)
}

fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn run(a: &Path, b: &Path) -> Report {
    compare([a, b], &Options::default()).unwrap()
}

const CODE: [u8; 8] = [1, 2, 3, 4, 5, 6, 7, 8];

#[test]
fn elf_files_of_every_width_and_byte_order_are_read_alike() {
    let dir = tempfile::tempdir().unwrap();
    for (wide, little) in [(false, false), (false, true), (true, false), (true, true)] {
        let a = write(dir.path(), "a.elf", &board(wide, little, &CODE, 8, true));
        let mut longer = CODE.to_vec();
        longer.extend([9, 10]);
        let b = write(dir.path(), "b.elf", &board(wide, little, &longer, 24, true));
        assert_eq!(run(&a, &a).outcome, Outcome::Identical);
        let r = run(&a, &b);
        assert_eq!(r.outcome, Outcome::Different);
        let p = r.program.unwrap();
        assert!(p.properties.is_empty(), "{:?}", p.properties);
        let text = p.sections.iter().find(|s| s.name == ".text").unwrap();
        assert_eq!((text.status, text.size_delta), (Status::Changed, 2));
        assert_eq!(text.changed, ["size", "file_size", "content"]);
        assert_eq!(text.before.as_ref().unwrap().access, "rx");
        let bss = p.sections.iter().find(|s| s.name == ".bss").unwrap();
        assert_eq!((bss.changed.clone(), bss.size_delta), (vec!["size"], 16));
        assert_eq!(bss.after.as_ref().unwrap().file_size, 0);
        let main = p.symbols.iter().find(|s| s.name == "main").unwrap();
        assert_eq!((main.size_delta, main.ambiguous), (Some(2), false));
        assert_eq!((p.symbol_counts.changed, p.symbol_counts.same), (1, 4));
    }
}

/// Two functions of one name, as `static` ones of two files are, are told apart by their size
/// before their place; when nothing tells them apart, they are marked ambiguous.
#[test]
fn symbols_that_share_a_name_are_paired_by_what_tells_them_apart() {
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str, symbols: &[(&str, u64, u64, u8, u16)]| {
        let bytes = elf(
            true,
            true,
            &[s(".text", 1, 6, 0x1000, &CODE)],
            symbols,
            0,
            true,
        );
        write(dir.path(), name, &bytes)
    };
    let a = file("a", &[("init", 0x1000, 2, 2, 1), ("init", 0x1002, 4, 2, 1)]);
    let swapped = file("b", &[("init", 0x1000, 4, 2, 1), ("init", 0x1004, 2, 2, 1)]);
    let p = run(&a, &swapped).program.unwrap();
    assert_eq!(p.symbol_counts.moved, 2);
    assert!(p
        .symbols
        .iter()
        .all(|s| s.changed == ["address"] && s.ambiguous));
    let grown = file("c", &[("init", 0x1000, 2, 2, 1), ("init", 0x1002, 8, 2, 1)]);
    let p = run(&a, &grown).program.unwrap();
    assert_eq!((p.symbol_counts.same, p.symbol_counts.changed), (1, 1));
    assert_eq!(p.symbols[0].size_delta, Some(4));
    let gone = file("d", &[("init", 0x1002, 4, 2, 1)]);
    let p = run(&a, &gone).program.unwrap();
    assert_eq!((p.symbol_counts.removed, p.symbol_counts.same), (1, 1));
}

#[test]
fn a_stripped_or_sectionless_file_says_what_it_lacks() {
    let dir = tempfile::tempdir().unwrap();
    let full = write(dir.path(), "full", &board(true, true, &CODE, 8, true));
    let stripped = elf(
        true,
        true,
        &[s(".text", 1, 6, 0x0800_0000, &CODE)],
        &[],
        0,
        true,
    );
    let stripped = write(dir.path(), "stripped", &stripped);
    let p = run(&full, &stripped).program.unwrap();
    let change = p.properties.iter().find(|c| c.name == "symbols_stripped");
    assert_eq!(change.unwrap().after.as_deref(), Some("yes"));

    // Without a section table the segments are what there is to compare.
    let a = write(dir.path(), "a", &board(false, true, &CODE, 8, false));
    let mut code = CODE;
    code[3] = 0;
    let b = write(dir.path(), "b", &board(false, true, &code, 8, false));
    let r = run(&a, &b);
    assert!(r.sides[0].warnings[0].contains("no section table"));
    let p = r.program.unwrap();
    assert_eq!(p.sections.len(), 1);
    assert_eq!(p.sections[0].name, "segment 0");
    assert_eq!(p.sections[0].changed, ["content"]);
}

/// What an ELF file loads is the same memory as the HEX file made of it, with initialized data
/// at the address it is loaded to and nothing for memory that is only cleared.
#[test]
fn an_elf_file_is_compared_with_hex_and_raw_images_by_what_it_loads() {
    let dir = tempfile::tempdir().unwrap();
    let program = write(dir.path(), "app.elf", &board(false, true, &CODE, 64, true));
    let raw: Vec<u8> = CODE
        .iter()
        .chain(&[0xff; 8])
        .chain(&[1, 2, 3, 4])
        .copied()
        .collect();
    let hex = write(
        dir.path(),
        "app.hex",
        b":020000040800F2\n:080000000102030405060708D4\n:0400100001020304E2\n:00000001FF\n",
    );
    let r = run(&program, &hex);
    assert_eq!(r.outcome, Outcome::Identical, "{r:?}");
    assert_eq!(r.memory.as_ref().unwrap().same_bytes, 12);
    let raw = write(dir.path(), "app.bin", &raw);
    let at = Options {
        base: [None, Some(0x0800_0000)],
        ..Default::default()
    };
    // The raw file has bytes for the gap between code and data.
    let r = compare([&hex, &raw], &at).unwrap();
    let ranges = &r.memory.as_ref().unwrap().ranges;
    assert_eq!((ranges[0].address, ranges[0].length), (0x0800_0008, 8));
    assert_eq!((r.outcome, ranges.len()), (Outcome::Different, 1));
    let erased = Options {
        memory: memory::Options { erased: Some(0xff) },
        ..at
    };
    assert_eq!(
        compare([&hex, &raw], &erased).unwrap().outcome,
        Outcome::Identical
    );
    let e = compare([&hex, &raw], &Options::default()).unwrap_err();
    assert!(format!("{e:#}").contains("--address-right"), "{e:#}");
}

#[test]
fn an_image_that_is_cut_short_or_contradicts_itself_is_never_identical() {
    let dir = tempfile::tempdir().unwrap();
    let whole = write(dir.path(), "a.hex", b":0100000001FE\n:00000001FF\n");
    let cut = write(dir.path(), "b.hex", b":0100000001FE\n");
    assert_eq!(run(&whole, &cut).outcome, Outcome::Incomplete);
    let twice = write(
        dir.path(),
        "c.hex",
        b":0100000001FE\n:0100000002FD\n:00000001FF\n",
    );
    let r = run(&whole, &twice);
    assert_eq!(r.outcome, Outcome::Incomplete);
    assert!(r.sides[1].overlaps[0].conflicting);
    // Nor is it with itself: nobody knows what it stands for.
    for path in [&cut, &twice] {
        assert_eq!(run(path, path).outcome, Outcome::Incomplete);
    }
    // The start address is part of what a programmer is given.
    let entry = write(
        dir.path(),
        "d.hex",
        b":0100000001FE\n:0400000508000000EF\n:00000001FF\n",
    );
    let other = write(
        dir.path(),
        "e.hex",
        b":0100000001FE\n:0400000508000100EE\n:00000001FF\n",
    );
    assert_eq!(run(&entry, &other).outcome, Outcome::Different);
    let one = run(&whole, &entry);
    assert_eq!(one.outcome, Outcome::Different);
    assert!(
        one.notes[0].starts_with("Only the right file"),
        "{:?}",
        one.notes
    );
    // Address 0 and none are one in S-records.
    let zero = b":0100000001FE\n:0400000500000000F7\n:00000001FF\n";
    let zero = write(dir.path(), "z.hex", zero);
    let records = write(dir.path(), "z.s19", b"S104000001FA\nS9030000FC\n");
    assert_eq!(run(&zero, &records).outcome, Outcome::Identical);
}

/// What an ELF file loads is known only when all of its segments were read.
#[test]
fn a_table_of_segments_that_is_not_whole_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = board(true, true, &CODE, 8, true);
    let hex = write(dir.path(), "a.hex", b":0100000001FE\n:00000001FF\n");
    let refused = |bytes: &[u8]| {
        let path = write(dir.path(), "a.elf", bytes);
        let e = compare([&path, &hex], &Options::default());
        e.err().map(|e| format!("{e:#}"))
    };
    assert_eq!(refused(&bytes), None);
    // More than are read, more than the file has, and a number that is told in a section that
    // does not say it.
    for count in [5000u16, 4000, 0xffff] {
        let mut more = bytes.clone();
        more[56..58].copy_from_slice(&count.to_le_bytes());
        let e = refused(&more).unwrap_or_else(|| panic!("{count} segments were taken"));
        assert!(e.contains("table of segments"), "{e}");
    }
    // One that says it is read.
    let mut told = bytes.clone();
    let real = u16::from_le_bytes([told[56], told[57]]);
    told[56..58].copy_from_slice(&[0xff, 0xff]);
    let sections = u64::from_le_bytes(told[40..48].try_into().unwrap()) as usize;
    told[sections + 44..sections + 48].copy_from_slice(&u32::from(real).to_le_bytes());
    assert_eq!(refused(&told), None);
}

/// The tables of names and symbols are after all other sections, however many there are.
#[test]
fn the_symbols_of_a_program_of_very_many_sections_are_read() {
    let dir = tempfile::tempdir().unwrap();
    let names: Vec<String> = (0..5000).map(|i| format!(".text.f{i}")).collect();
    let sections: Vec<S> = names.iter().map(|n| s(n, 1, 0, 0, &[])).collect();
    for wide in [true, false] {
        let symbols = [("main", 16, 4, 0x12, 1), ("late", 32, 4, 0x12, 4999)];
        let mut bytes = elf(wide, true, &sections, &symbols, 0, true);
        for extended in [false, true] {
            if extended {
                // Numbers too large for the header are in the first section's entry.
                let (at, count, size, link) = match wide {
                    true => (40, 60, 32, 40),
                    false => (32, 48, 20, 24),
                };
                let table = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
                let [n, index] = [0, 2].map(|o| [bytes[count + o], bytes[count + o + 1]]);
                bytes[table + size..table + size + 2].copy_from_slice(&n);
                bytes[table + link..table + link + 2].copy_from_slice(&index);
                bytes[count..count + 4].copy_from_slice(&[0, 0, 0xff, 0xff]);
            }
            let path = write(dir.path(), "a.o", &bytes);
            let read = program::elf(&path).unwrap();
            assert_eq!(read.sections[0].name, ".text.f0");
            let found = read.symbols.iter().map(|s| (&s.name[..], &s.section[..]));
            let found: Vec<_> = found.collect();
            assert_eq!(found, [("late", ".text.f4998"), ("main", ".text.f0")]);
            assert!(read.cut && read.warnings[0].contains("of 5004 sections"));
        }
    }
}

/// A damaged file may give each of its symbols the same very long name.
#[test]
fn very_long_names_are_cut() {
    let dir = tempfile::tempdir().unwrap();
    let long = "n".repeat(3 << 20);
    let sections = [s(".text", 1, 6, 0x1000, &CODE)];
    let mut bytes = elf(
        true,
        true,
        &sections,
        &[(&long[..], 0, 0, 0x12, 1); 3],
        0,
        true,
    );
    let read = program::elf(&write(dir.path(), "a", &bytes)).unwrap();
    assert!(read
        .symbols
        .iter()
        .all(|s| s.name.len() < 5000 && s.name.ends_with('…')));
    assert_eq!(read.symbols.len(), 3);
    // Nor does it take long when no name ever ends.
    let ends = bytes.iter().rposition(|&b| b == b'n').unwrap();
    bytes[ends + 1] = b'n';
    program::elf(&write(dir.path(), "b", &bytes)).unwrap();
    let object = "o".repeat(1 << 20);
    let head = map::tests::GNU;
    let line = format!(" .text          0x080000c0       0x20 {object}\n");
    let text = head.replacen(" .text          0x080000c0       0x20 crt0.o\n", &line, 1);
    let read = map::read(&text).unwrap();
    assert!(read.objects.iter().any(|o| o.object.len() == 4096));
}

/// A table of names is read up to 64 MiB. Symbols whose names lie beyond that are told of, in
/// each kind of file.
#[test]
fn symbols_whose_names_are_not_read_are_counted() {
    let dir = tempfile::tempdir().unwrap();
    let long = "n".repeat(64 << 20);
    let sections = [s(".text", 1, 6, 0x1000, &CODE)];
    let names = [("early", 0x1000), (&long[..], 0x1002), ("late", 0x1004)];
    let elf_names = names.map(|(name, at)| (name, at, 2, 0x12, 1));
    let read_elf = program::elf(&write(
        dir.path(),
        "a.elf",
        &elf(true, true, &sections, &elf_names, 0, true),
    ));
    let macho_names = names.map(|(name, at)| (name, 0x0f, at));
    let read_macho = macho::read(
        &write(
            dir.path(),
            "a.macho",
            &macho(0x0100_000c, &CODE, &macho_names),
        ),
        None,
    );
    let mut object = pe(true, &CODE, "Sleep", 1);
    let symbols_at = object.len() as u32;
    object[0x44 + 8..0x44 + 12].copy_from_slice(&symbols_at.to_le_bytes());
    object[0x44 + 12] = 3;
    let mut strings = vec![0; 4];
    for (name, at) in names {
        object.extend([0; 4]);
        object.extend((strings.len() as u32).to_le_bytes());
        object.extend((at as u32).to_le_bytes());
        object.extend([1, 0, 0x20, 0, 2, 0]);
        strings.extend(name.as_bytes());
        strings.push(0);
    }
    let size = strings.len() as u32;
    strings[..4].copy_from_slice(&size.to_le_bytes());
    object.extend(strings);
    let read_pe = pe::read(&write(dir.path(), "a.exe", &object));
    for (kind, read) in [("ELF", read_elf), ("Mach-O", read_macho), ("PE", read_pe)] {
        let read = read.unwrap();
        assert_eq!(read.symbols_omitted, 1, "{kind}");
        let has = |name: &str| read.symbols.iter().any(|s| s.name == name);
        assert!(has("early") && !has("late"), "{kind}");
    }
}

#[test]
fn memory_use_counts_loaded_data_twice_and_cleared_memory_once() {
    let dir = tempfile::tempdir().unwrap();
    let a = write(dir.path(), "a", &board(true, true, &CODE, 100, true));
    let b = write(dir.path(), "b", &board(true, true, &CODE, 200, true));
    let options = Options {
        regions: vec![
            parse_region("FLASH:0x08000000:512K").unwrap(),
            parse_region("RAM:0x20000000:0x10000").unwrap(),
        ],
        ..Default::default()
    };
    let usage = compare([&a, &b], &options).unwrap().program.unwrap().usage;
    // Code and the bytes of `.data`; then `.data` where it runs and `.bss`.
    assert_eq!((usage[0].used, usage[0].up_to), ([12, 12], [20, 20]));
    assert_eq!((usage[1].used, usage[1].up_to), ([104, 204], [116, 216]));
    assert_eq!(usage[1].used_delta, 100);
    assert_eq!(usage[0].region.length, 512 << 10);
    for bad in [
        "FLASH",
        "A:1",
        "A:x:1",
        "A:0:0",
        ":0:1",
        "A:0:1:2",
        "A:0xffffffffffffffff:2",
    ] {
        assert!(parse_region(bad).is_err(), "{bad}");
    }
}

#[test]
fn linker_maps_compare_sections_objects_and_memory() {
    let dir = tempfile::tempdir().unwrap();
    let text = |main: u64, total: u64| {
        format!(
            "Memory Configuration\n\nName Origin Length Attributes\n\
             FLASH 0x08000000 0x00010000 xr\n*default* 0x0 0xffffffff\n\n\
             Linker script and memory map\n\n\
             .text           0x08000000      0x{total:x}\n\
             \x20.text          0x08000000       0x20 crt0.o\n\
             \x20.text          0x08000020      0x{main:x} main.o\n\
             \x20               0x08000020                main\n"
        )
    };
    let a = write(dir.path(), "a.map", text(0x100, 0x120).as_bytes());
    let b = write(dir.path(), "b.map", text(0x180, 0x1a0).as_bytes());
    let r = run(&a, &b);
    assert_eq!(r.sides[0].format, Kind::LinkerMap);
    let p = r.program.unwrap();
    assert_eq!((p.objects.len(), p.objects[0].size_delta), (1, 0x80));
    assert_eq!(p.objects[0].object, "main.o");
    assert_eq!(
        (p.usage[0].used, p.usage[0].used_delta),
        ([0x120, 0x1a0], 0x80)
    );
    // What is not compared is not passed over in silence.
    let other = text(0x100, 0x120).replace("0x00010000 xr", "0x00010000 r");
    let c = write(dir.path(), "c.map", other.as_bytes());
    let r = run(&a, &c);
    assert_eq!(r.outcome, Outcome::Identical);
    assert!(r.notes[0].contains("not the same text"), "{:?}", r.notes);
    assert!(run(&a, &a).notes.is_empty());
}

/// The sums of an object file may stay as they are while its functions change.
#[test]
fn linker_maps_with_other_parts_of_the_same_size_differ() {
    let dir = tempfile::tempdir().unwrap();
    let gnu = "Memory Configuration\n\nName Origin Length Attributes\n\
               FLASH 0x08000000 0x00010000 xr\n\n\
               Linker script and memory map\n\n\
               .text           0x08000000      0x120\n\
               \x20.text.parse    0x08000000       0x20 main.o\n\
               \x20.text.crc      0x08000020       0xa0 main.o\n\
               \x20.text          0x080000c0       0x30 a.o\n\
               \x20.text          0x080000f0       0x30 b.o\n";
    let grown = gnu
        .replace("0x08000000       0x20 main", "0x08000000       0x90 main")
        .replace("0x08000020       0xa0 main", "0x08000090       0x30 main");
    let swapped = gnu
        .replace("a.o", "c.o")
        .replace("b.o", "a.o")
        .replace("c.o", "b.o");
    let renamed = gnu.replace(".text.parse", ".text.other");
    let lld = map::tests::LLD;
    let a = write(dir.path(), "a.map", gnu.as_bytes());
    for (n, text) in [&grown, &swapped, &renamed].into_iter().enumerate() {
        let r = run(&a, &write(dir.path(), "b.map", text.as_bytes()));
        assert_eq!(r.outcome, Outcome::Different, "{n}");
        assert!(
            r.notes[0].contains("other names, sizes"),
            "{n} {:?}",
            r.notes
        );
    }
    let spaced = write(
        dir.path(),
        "c.map",
        gnu.replace("0x20 main", "0x20  main").as_bytes(),
    );
    assert_eq!(run(&a, &spaced).outcome, Outcome::Identical);
    let a = write(dir.path(), "l.map", lld.as_bytes());
    let b = lld.replace("(.text.main)", "(.text.start)");
    let r = run(&a, &write(dir.path(), "m.map", b.as_bytes()));
    assert_eq!(r.outcome, Outcome::Different);
}

/// Two maps that say the program is placed otherwise in memory are different, and those with
/// other lines that are not understood are not called the same.
#[test]
fn linker_maps_with_another_memory_layout_differ() {
    let dir = tempfile::tempdir().unwrap();
    let text = "Memory Configuration\n\nName Origin Length Attributes\n\
                FLASH 0x08000000 0x00010000 xr\nRAM 0x20000000 0x00005000 xrw\n\
                *default* 0x0 0xffffffff\n\n\
                Linker script and memory map\n\n\
                .text           0x08000000      0x120\n\
                \x20.text          0x08000000      0x120 main.o\n\
                .data           0x20000000       0x10 load address 0x08000134\n\
                \x20.data          0x20000000       0x10 main.o\n";
    let a = write(dir.path(), "a.map", text.as_bytes());
    let changed = |from: &str, to: &str| {
        assert!(text.contains(from));
        let b = write(dir.path(), "b.map", text.replace(from, to).as_bytes());
        run(&a, &b)
    };
    for (from, to) in [
        ("0x00010000 xr", "0x00020000 xr"),
        ("0x20000000 0x00005000", "0x20001000 0x00004000"),
        ("RAM ", "SRAM "),
        ("RAM 0x20000000 0x00005000 xrw\n", ""),
    ] {
        let r = changed(from, to);
        assert_eq!(r.outcome, Outcome::Different, "{to}");
        let p = r.program.unwrap();
        assert_eq!(p.properties[0].name, "memory_regions", "{to}");
        assert!(r.notes.is_empty(), "{:?}", r.notes);
    }
    let r = changed("0x08000134", "0x08000200");
    assert_eq!(r.outcome, Outcome::Different);
    let p = r.program.unwrap();
    assert_eq!(p.sections[0].changed, ["load_address"]);
    assert_eq!(p.sections[0].status, Status::Moved);
    let load = |f: &Option<SectionFacts>| f.as_ref().unwrap().load_address;
    let loads = [&p.sections[0].before, &p.sections[0].after].map(load);
    assert_eq!(loads, [Some(0x0800_0134), Some(0x0800_0200)]);
    // The regions in another order are the same ones.
    let (flash, ram) = (
        "FLASH 0x08000000 0x00010000 xr\n",
        "RAM 0x20000000 0x00005000 xrw\n",
    );
    let r = changed(&format!("{flash}{ram}"), &format!("{ram}{flash}"));
    assert_eq!(r.outcome, Outcome::Identical);

    let odd = |line: &str| {
        let text = text.replace(ram, &format!("{ram}{line}\n"));
        write(dir.path(), &format!("{}.map", line.len()), text.as_bytes())
    };
    let [x, y] = ["what is this", "what is this one"].map(odd);
    let r = run(&x, &y);
    assert_eq!(r.outcome, Outcome::Incomplete);
    assert!(r.notes[0].contains("not understood"), "{:?}", r.notes);
    assert_eq!(run(&x, &x).outcome, Outcome::Identical);
}

/// A PE program with code and one table of imports and exports.
fn pe(wide: bool, code: &[u8], imported: &str, stamp: u32) -> Vec<u8> {
    const RDATA: u32 = 0x2000;
    let mut data = vec![0u8; 0x200];
    let mut put = |at: usize, bytes: &[u8]| data[at..at + bytes.len()].copy_from_slice(bytes);
    let rva = |at: u32| (RDATA + at).to_le_bytes();
    // Imports: one library, one name and one number.
    put(0, &rva(0x60));
    put(12, &rva(0xa0));
    put(16, &rva(0x80));
    if wide {
        put(0x60, &u64::from(RDATA + 0xc0).to_le_bytes());
        put(0x68, &(1u64 << 63 | 7).to_le_bytes());
    } else {
        put(0x60, &rva(0xc0));
        put(0x64, &(1u32 << 31 | 7).to_le_bytes());
    }
    put(0xa0, b"KERNEL32.dll\0");
    put(0xc2, imported.as_bytes());
    // Exports: `run` and one without a name.
    put(0x100 + 12, &rva(0x150));
    put(0x100 + 16, &5u32.to_le_bytes());
    put(0x100 + 20, &2u32.to_le_bytes());
    put(0x100 + 24, &1u32.to_le_bytes());
    put(0x100 + 28, &rva(0x130));
    put(0x100 + 32, &rva(0x140));
    put(0x100 + 36, &rva(0x148));
    put(0x130, &0x1000u32.to_le_bytes());
    put(0x134, &0x1004u32.to_le_bytes());
    put(0x140, &rva(0x160));
    put(0x150, b"app.dll\0");
    put(0x160, b"run\0");
    let optional_size = if wide { 112 } else { 96 } + 16 * 8;
    let mut out = vec![0u8; 0x40];
    out[..2].copy_from_slice(b"MZ");
    out[0x3c] = 0x40;
    out.extend(b"PE\0\0");
    out.extend(if wide { 0x8664u16 } else { 0x14c }.to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(stamp.to_le_bytes());
    out.extend([0; 8]);
    out.extend((optional_size as u16).to_le_bytes());
    out.extend(0x2022u16.to_le_bytes());
    let mut optional = vec![0u8; optional_size];
    optional[..2].copy_from_slice(&if wide { 0x20bu16 } else { 0x10b }.to_le_bytes());
    optional[16..20].copy_from_slice(&0x1000u32.to_le_bytes());
    if wide {
        optional[24..32].copy_from_slice(&0x1_4000_0000u64.to_le_bytes());
    } else {
        optional[28..32].copy_from_slice(&0x40_0000u32.to_le_bytes());
    }
    optional[68] = 3;
    let first = if wide { 112 } else { 96 };
    optional[first - 4] = 16;
    optional[first..first + 4].copy_from_slice(&rva(0x100));
    optional[first + 4] = 40;
    optional[first + 8..first + 12].copy_from_slice(&rva(0));
    optional[first + 12] = 40;
    out.extend(optional);
    let raw = 0x200u32;
    for (name, size, address, raw_size, at, traits) in [
        (
            b".text\0\0\0",
            code.len() as u32,
            0x1000,
            0x200,
            raw,
            0x6000_0020u32,
        ),
        (b".rdata\0\0", 0x200, RDATA, 0x200, raw + 0x200, 0x4000_0040),
    ] {
        out.extend(name);
        for n in [size, address, raw_size, at, 0, 0, 0, traits] {
            out.extend(n.to_le_bytes());
        }
    }
    out.resize(raw as usize, 0);
    out.extend(code);
    out.resize(raw as usize + 0x200, 0);
    out.extend(data);
    out
}

#[test]
fn pe_programs_give_sections_imports_and_exports() {
    let dir = tempfile::tempdir().unwrap();
    for wide in [false, true] {
        let a = write(dir.path(), "a.exe", &pe(wide, &CODE, "Sleep", 1));
        let b = write(dir.path(), "b.exe", &pe(wide, &CODE, "Beep", 1));
        assert_eq!(run(&a, &a).outcome, Outcome::Identical);
        let read = pe::read(&a).unwrap();
        let names: Vec<_> = read
            .symbols
            .iter()
            .map(|s| (s.name.as_str(), s.kind.as_str(), s.address & 0xffff))
            .collect();
        assert_eq!(
            names,
            [
                ("Sleep", "import", 0),
                ("#7", "import", 0),
                ("run", "export", 0x1000),
                ("#6", "export", 0x1004)
            ]
        );
        assert_eq!(read.libraries, ["KERNEL32.dll"]);
        let value = |name: &str| {
            let found = read.properties.iter().find(|p| p.0 == name);
            found.map(|p| p.1.as_str())
        };
        assert_eq!(value("machine"), Some(if wide { "x86-64" } else { "x86" }));
        assert_eq!(value("subsystem"), Some("console"));
        assert_eq!(value("library_name"), Some("app.dll"));
        assert_eq!(value("certificate_present"), Some("no"));
        assert_eq!(
            (read.sections[0].access.as_str(), read.sections[0].size),
            ("rx", 8)
        );
        let p = run(&a, &b).program.unwrap();
        assert_eq!((p.symbol_counts.added, p.symbol_counts.removed), (1, 1));
        // Built again without a change: only the header tells the two apart.
        let c = write(dir.path(), "c.exe", &pe(wide, &CODE, "Sleep", 2));
        let r = run(&a, &c);
        assert_eq!(r.outcome, Outcome::Different);
        assert_eq!(r.program.unwrap().properties[0].name, "time_stamp");
        // Bytes past the sections are none of the parts compared, and are not passed over.
        let mut signed = pe(wide, &CODE, "Sleep", 1);
        signed.extend(b"appended");
        let d = write(dir.path(), "d.exe", &signed);
        let r = run(&a, &d);
        assert_eq!(r.outcome, Outcome::Different);
        assert!(r.notes[0].contains("outside"), "{:?}", r.notes);
    }
}

/// An x86-64 COFF object file: code, cleared memory and a section with a long name. A symbol is a
/// name, the number of its section, its place there and its storage class.
fn object(code: &[u8], symbols: &[(&str, i16, u32, u8)], stamp: u32) -> Vec<u8> {
    const NOTES: &[u8] = b"notes";
    let mut strings = vec![0u8; 4];
    let mut long = |name: &str| {
        let at = strings.len() as u32;
        strings.extend(name.as_bytes());
        strings.push(0);
        at
    };
    let short = |name: &str| {
        let mut bytes = name.as_bytes().to_vec();
        bytes.resize(8, 0);
        bytes
    };
    let notes = format!("/{}", long(".rdata$notes"));
    // The source file and a section, as compilers write them: each with one more record.
    let mut table = Vec::new();
    for (name, section, class) in [(".file", -2i16, 103u8), (".text", 1, 3)] {
        table.extend(short(name));
        table.extend([0; 4]);
        table.extend(section.to_le_bytes());
        table.extend([0, 0, class, 1]);
        table.extend([b'x'; 18]);
    }
    for &(name, section, at, class) in symbols {
        if name.len() > 8 {
            table.extend([0; 4]);
            table.extend(long(name).to_le_bytes());
        } else {
            table.extend(short(name));
        }
        table.extend(at.to_le_bytes());
        table.extend(section.to_le_bytes());
        table.extend([0x20, 0, class, 0]);
    }
    let size = strings.len() as u32;
    strings[..4].copy_from_slice(&size.to_le_bytes());

    let code_at = 20 + 3 * 40;
    let notes_at = code_at + code.len() as u32;
    let mut out = Vec::new();
    out.extend(0x8664u16.to_le_bytes());
    out.extend(3u16.to_le_bytes());
    for n in [
        stamp,
        notes_at + NOTES.len() as u32,
        table.len() as u32 / 18,
        0,
    ] {
        out.extend(n.to_le_bytes());
    }
    for (name, size, at, traits) in [
        (".text", code.len() as u32, code_at, 0x6050_0020u32),
        (".bss", 64, 0, 0xc030_0080),
        (&notes, NOTES.len() as u32, notes_at, 0x4010_0040),
    ] {
        out.extend(short(name));
        for n in [0, 0, size, at, 0, 0, 0, traits] {
            out.extend(n.to_le_bytes());
        }
    }
    out.extend(code);
    out.extend(NOTES);
    out.extend(table);
    out.extend(strings);
    out
}

#[test]
fn coff_object_files_are_compared_by_section_and_symbol() {
    let dir = tempfile::tempdir().unwrap();
    let old = [
        ("main", 1, 0, 2),
        ("a_function_with_a_long_name", 1, 4, 2),
        ("state", 2, 0, 3),
        ("puts", 0, 0, 2),
    ];
    let a = write(dir.path(), "a.obj", &object(&CODE, &old, 1));
    let read = pe::read(&a).unwrap();
    let sections: Vec<_> = read
        .sections
        .iter()
        .map(|s| {
            let kind = (s.kind.as_str(), s.access.as_str());
            (s.name.as_str(), kind, s.size, s.file_size, s.align)
        })
        .collect();
    assert_eq!(
        sections,
        [
            (".text", ("code", "rx"), 8, 8, 16),
            (".bss", ("cleared", "rw"), 64, 0, 4),
            (".rdata$notes", ("data", "r"), 5, 5, 1),
        ]
    );
    // Neither the source file nor the section itself is a symbol of the program.
    let symbols: Vec<_> = read
        .symbols
        .iter()
        .map(|s| {
            let place = (s.section.as_str(), s.address);
            (s.name.as_str(), place, s.kind.as_str(), s.binding.as_str())
        })
        .collect();
    assert_eq!(
        symbols,
        [
            ("main", (".text", 0), "FUNC", "GLOBAL"),
            (
                "a_function_with_a_long_name",
                (".text", 4),
                "FUNC",
                "GLOBAL"
            ),
            ("state", (".bss", 0), "FUNC", "LOCAL"),
            ("puts", ("UND", 0), "FUNC", "GLOBAL"),
        ]
    );
    let value = |name: &str| {
        let found = read.properties.iter().find(|p| p.0 == name);
        found.map(|p| p.1.as_str())
    };
    assert_eq!(value("machine"), Some("x86-64"));
    assert_eq!(value("type"), Some("object file"));
    // Nothing in it has an address yet, so it loads nothing.
    assert!(read.loads.is_empty() && read.warnings.is_empty());

    let same = run(&a, &a);
    assert_eq!(same.outcome, Outcome::Identical);
    assert_eq!(same.sides.map(|s| s.format), [Kind::Coff; 2]);

    // Longer code with one more function, which moves the one after it.
    let new = [
        ("main", 1, 0, 2),
        ("added", 1, 4, 2),
        ("a_function_with_a_long_name", 1, 8, 2),
        ("state", 2, 0, 3),
    ];
    let code = [&CODE[..], &[9, 9, 9, 9]].concat();
    let b = write(dir.path(), "b.obj", &object(&code, &new, 1));
    let r = run(&a, &b);
    assert_eq!(r.outcome, Outcome::Different);
    let p = r.program.unwrap();
    let found: Vec<_> = p.sections.iter().map(|s| (&s.name[..], s.status)).collect();
    assert_eq!(found, [(".text", Status::Changed)]);
    assert_eq!(p.sections[0].size_delta, 4);
    let status = |name: &str| p.symbols.iter().find(|s| s.name == name).map(|s| s.status);
    assert_eq!(status("added"), Some(Status::Added));
    assert_eq!(status("puts"), Some(Status::Removed));
    assert_eq!(status("a_function_with_a_long_name"), Some(Status::Moved));
    assert_eq!((status("main"), status("state")), (None, None));

    // Compiled again without a change: the time in the header is none of the parts compared, and
    // is not passed over.
    let c = write(dir.path(), "c.obj", &object(&CODE, &old, 2));
    let r = run(&a, &c);
    assert_eq!(r.outcome, Outcome::Different);
    assert!(r.notes[0].contains("outside"), "{:?}", r.notes);
}

/// A 64-bit Mach-O program with one section, for a processor. The segment before it has none, as
/// that of every program does.
fn macho(cpu: u32, code: &[u8], symbols: &[(&str, u8, u64)]) -> Vec<u8> {
    let name = |n: &str| {
        let mut b = n.as_bytes().to_vec();
        b.resize(16, 0);
        b
    };
    let mut strings = vec![0u8];
    let mut table = Vec::new();
    for &(n, kind, address) in symbols {
        table.extend((strings.len() as u32).to_le_bytes());
        table.extend([kind, u8::from(kind & 0x0e == 0x0e), 0, 0]);
        table.extend(address.to_le_bytes());
        strings.extend(n.as_bytes());
        strings.push(0);
    }
    let library = b"/usr/lib/libSystem.B.dylib\0\0\0\0\0\0";
    let size = 72 + 72 + 80 + 24 + 24 + library.len() + 24;
    let start = 32 + size;
    let (symbols_at, strings_at) = (start + code.len(), start + code.len() + table.len());
    let mut out = Vec::new();
    for n in [0xfeed_facfu32, cpu, 0, 2, 5, size as u32, 0x85, 0] {
        out.extend(n.to_le_bytes());
    }
    out.extend([0x19u32, 72].iter().flat_map(|n| n.to_le_bytes()));
    out.extend(name("__PAGEZERO"));
    out.extend([0, 0x1_0000_0000u64, 0, 0].map(u64::to_le_bytes).concat());
    out.extend([0; 16]);
    out.extend([0x19u32, 152].iter().flat_map(|n| n.to_le_bytes()));
    out.extend(name("__TEXT"));
    for n in [0x1_0000_0000u64, 0x4000, 0, (start + code.len()) as u64] {
        out.extend(n.to_le_bytes());
    }
    out.extend([5u32, 5, 1, 0].iter().flat_map(|n| n.to_le_bytes()));
    out.extend(name("__text"));
    out.extend(name("__TEXT"));
    out.extend((0x1_0000_0000u64 + start as u64).to_le_bytes());
    out.extend((code.len() as u64).to_le_bytes());
    let fields = [start as u32, 2, 0, 0, 0x8000_0400, 0, 0, 0];
    out.extend(fields.iter().flat_map(|n| n.to_le_bytes()));
    let table_fields = [
        2u32,
        24,
        symbols_at as u32,
        symbols.len() as u32,
        strings_at as u32,
        strings.len() as u32,
    ];
    out.extend(table_fields.iter().flat_map(|n| n.to_le_bytes()));
    let fields = [0xcu32, 24 + library.len() as u32, 24, 0, 0, 0];
    out.extend(fields.iter().flat_map(|n| n.to_le_bytes()));
    out.extend(library);
    out.extend([0x8000_0028u32, 24].iter().flat_map(|n| n.to_le_bytes()));
    out.extend((start as u64).to_le_bytes());
    out.extend(0u64.to_le_bytes());
    assert_eq!(out.len(), start);
    out.extend(code);
    out.extend(table);
    out.extend(strings);
    out
}

/// A universal file of programs for several processors.
fn universal(programs: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![0xca, 0xfe, 0xba, 0xbe];
    out.extend((programs.len() as u32).to_be_bytes());
    let mut at = 0x100u32;
    for (cpu, bytes) in programs {
        for n in [*cpu, 0, at, bytes.len() as u32, 0] {
            out.extend(n.to_be_bytes());
        }
        at += bytes.len() as u32;
    }
    out.resize(0x100, 0);
    for (_, bytes) in programs {
        out.extend(bytes);
    }
    out
}

const ARM64: u32 = 0x0100_000c;
const X86_64: u32 = 0x0100_0007;

#[test]
fn mach_o_programs_are_compared_for_the_processor_chosen() {
    let dir = tempfile::tempdir().unwrap();
    let symbols = [
        ("_main", 0x0f, 0x1_0000_0100),
        ("_puts", 0x01, 0),
        ("_local", 0x0e, 8),
    ];
    let arm = macho(ARM64, &CODE, &symbols);
    let mut code = CODE;
    code[0] = 0;
    let intel = [
        macho(X86_64, &CODE, &symbols),
        macho(X86_64, &code, &symbols),
    ];
    let a = write(
        dir.path(),
        "a",
        &universal(&[(ARM64, arm.clone()), (X86_64, intel[0].clone())]),
    );
    let b = write(
        dir.path(),
        "b",
        &universal(&[(ARM64, arm.clone()), (X86_64, intel[1].clone())]),
    );
    let thin = write(dir.path(), "thin", &arm);
    let e = format!("{:#}", compare([&a, &b], &Options::default()).unwrap_err());
    assert!(e.contains("arm64, x86_64") && e.contains("--arch"), "{e}");
    let on = |arch: &str| Options {
        arch: Some(arch.into()),
        ..Default::default()
    };
    let p = compare([&a, &b], &on("x86_64")).unwrap().program.unwrap();
    assert_eq!(p.sections[0].name, "__TEXT,__text");
    assert_eq!(p.sections[0].changed, ["content"]);
    let r = compare([&a, &b], &on("arm64")).unwrap();
    // The program chosen is the same, the one beside it is not.
    assert_eq!(r.outcome, Outcome::Different);
    assert!(r.program.as_ref().unwrap().sections.is_empty() && !r.notes.is_empty());
    assert!(compare([&a, &b], &on("ppc")).is_err());
    assert!(compare([&thin, &thin], &on("x86_64")).is_err());
    let read = macho::read(&thin, None).unwrap();
    assert_eq!(read.libraries, ["/usr/lib/libSystem.B.dylib"]);
    let kinds: Vec<_> = read
        .symbols
        .iter()
        .map(|s| {
            (
                s.name.as_str(),
                s.kind.as_str(),
                s.binding.as_str(),
                s.section.as_str(),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        [
            ("_main", "symbol", "GLOBAL", "__TEXT,__text"),
            ("_puts", "import", "GLOBAL", "UND"),
            ("_local", "symbol", "LOCAL", "__TEXT,__text"),
        ]
    );
    // A Java class starts with the same four bytes as a universal file.
    let class = write(
        dir.path(),
        "A.class",
        &[0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 65, 0, 1],
    );
    assert_eq!(detect(&class).unwrap(), Kind::Raw);
}

#[test]
fn files_with_nothing_in_common_are_refused_with_a_reason() {
    let dir = tempfile::tempdir().unwrap();
    let program = write(dir.path(), "a.elf", &board(true, true, &CODE, 8, true));
    let windows = write(dir.path(), "a.exe", &pe(true, &CODE, "Sleep", 1));
    let raw = write(dir.path(), "a.bin", &[0, 1, 2]);
    let e = |a: &Path, b: &Path, o: Options| format!("{:#}", compare([a, b], &o).unwrap_err());
    assert!(e(&program, &windows, Options::default()).contains("no parts in common"));
    assert!(e(&windows, &raw, Options::default()).contains("by address"));
    let one = Options {
        base: [Some(0), None],
        ..Default::default()
    };
    assert!(e(&raw, &raw, one).contains("both"));
    let arch = Options {
        arch: Some("arm64".into()),
        ..Default::default()
    };
    assert!(e(&program, &program, arch).contains("Mach-O"));
    assert!(e(dir.path(), &raw, Options::default()).contains("not a file"));
}

#[test]
fn numbers_are_read_in_both_bases_with_units() {
    assert_eq!(parse_number("0x08000000"), Some(0x0800_0000));
    assert_eq!(parse_number("512K"), Some(512 << 10));
    assert_eq!(parse_number("0x10k"), Some(16 << 10));
    assert_eq!(parse_number("2M"), Some(2 << 20));
    assert_eq!(parse_number("1_000"), Some(1000));
    for bad in [
        "",
        "K",
        "0x",
        "-1",
        "1G",
        "99999999999999999999",
        "0xffffffffffffffffK",
    ] {
        assert_eq!(parse_number(bad), None, "{bad}");
    }
}

/// Names in the files are written by whoever made them.
#[test]
fn the_html_report_escapes_what_the_files_say() {
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str, symbol: &str| {
        let symbols = [(symbol, 0x1000, 2, 2, 1)];
        let bytes = elf(
            true,
            true,
            &[s(".text", 1, 6, 0x1000, &CODE)],
            &symbols,
            0,
            true,
        );
        write(dir.path(), name, &bytes)
    };
    let a = file("a", "<script>alert(1)</script>");
    let b = file("b", "x&y");
    let page = html(&run(&a, &b));
    assert!(!page.contains("<script>") && page.contains("&lt;script&gt;"));
    assert!(page.contains("x&amp;y"));
    let out = dir.path().join("report.html");
    write_report(&run(&a, &b), &out, &[a.clone(), b.clone()]).unwrap();
    assert!(write_report(&run(&a, &b), &a, &[a.clone(), b]).is_err());
}

/// Random damage to valid files, as a hostile or broken file has, gives an answer or an error.
#[test]
fn damaged_programs_never_panic_or_hang() {
    let dir = tempfile::tempdir().unwrap();
    let mut seed = 0x51ed_270b_a5a5_1234u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    let symbols = [("_main", 0x0f, 0x1_0000_0100), ("_puts", 0x01, 0)];
    let valid = [
        board(false, false, &CODE, 8, true),
        board(true, true, &CODE, 8, true),
        board(true, true, &CODE, 8, false),
        pe(false, &CODE, "Sleep", 1),
        pe(true, &CODE, "Sleep", 1),
        object(&CODE, &[("a_function_with_a_long_name", 1, 0, 2)], 1),
        macho(ARM64, &CODE, &symbols),
        universal(&[(X86_64, macho(X86_64, &CODE, &symbols))]),
    ];
    let path = dir.path().join("damaged");
    for round in 0..4000 {
        let mut bytes = valid[round % valid.len()].clone();
        for _ in 0..1 + next() % 6 {
            // The headers are where damage does something.
            let at = next()
                % bytes
                    .len()
                    .min(if next() % 2 == 0 { 256 } else { usize::MAX });
            match next() % 4 {
                0 => bytes[at] = 0xff,
                1 => bytes[at] = next() as u8,
                2 => bytes.truncate(at.max(20)),
                _ => {
                    let end = (at + 4).min(bytes.len());
                    bytes[at..end].fill(0xff);
                }
            }
        }
        std::fs::write(&path, &bytes).unwrap();
        let read = [
            program::elf(&path),
            pe::read(&path),
            macho::read(&path, None),
        ];
        for p in read.into_iter().flatten() {
            assert!(p.sections.len() <= 4097 * 4 && p.symbols.len() <= bytes.len());
        }
        let _ = program::elf_image(&path);
        let _ = compare([&path, &path], &Options::default());
    }
}
