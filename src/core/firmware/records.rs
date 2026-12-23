//! Firmware images written as lines of text: Intel HEX and Motorola S-records. Both are read
//! strictly. A line with a wrong length or checksum fails the file, since a comparison of the
//! rest would say something about an image that no programmer would accept.

use super::memory::{Builder, MemoryImage};
use anyhow::{bail, Result};
use std::io::BufRead;

/// No record of either format is longer than this: a mark, a type and 255 bytes as digits.
const MAX_LINE: usize = 1024;

/// A file of records, read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Records {
    pub image: MemoryImage,
    /// Where the program starts, when the file says so.
    pub entry: Option<u64>,
    /// The text of an S0 record.
    pub header: Option<String>,
    pub warnings: Vec<String>,
    /// The record that ends the file is missing, so the file may be cut short.
    pub incomplete: bool,
}

/// The lines of `input` with their numbers, without their line ends, empty ones left out.
fn each_line(input: &mut dyn BufRead, f: &mut dyn FnMut(u32, &[u8]) -> Result<()>) -> Result<()> {
    use std::io::Read;
    let mut line = Vec::new();
    for number in 1u32.. {
        super::super::cancel::check_every(number as usize, 1 << 12);
        line.clear();
        let read = (&mut *input)
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if read == 0 {
            break;
        }
        if line.len() > MAX_LINE {
            bail!("line {number}: longer than any record");
        }
        let text = line.trim_ascii();
        if !text.is_empty() {
            f(number, text).map_err(|e| anyhow::anyhow!("line {number}: {e}"))?;
        }
    }
    Ok(())
}

/// The bytes the hexadecimal digits of `text` name.
fn bytes(text: &[u8], out: &mut Vec<u8>) -> Result<()> {
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    };
    out.clear();
    if !text.len().is_multiple_of(2) {
        bail!("an odd number of hexadecimal digits");
    }
    for &[high, low] in text.as_chunks::<2>().0 {
        match (digit(high), digit(low)) {
            (Some(high), Some(low)) => out.push(high << 4 | low),
            _ => bail!("a character that is not a hexadecimal digit"),
        }
    }
    Ok(())
}

fn sum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |s, &b| s.wrapping_add(b))
}

/// Notes the start address of a file, which it should give once.
fn set_entry(entry: &mut Option<u64>, value: u64, warnings: &mut Vec<String>) {
    match *entry {
        Some(old) if old != value => warnings.push(format!(
            "two start addresses, 0x{old:X} and 0x{value:X}; the first is used"
        )),
        Some(_) => {}
        None => *entry = Some(value),
    }
}

/// Reads an Intel HEX file: data records, extended segment and linear addresses, start
/// addresses and the end record.
pub fn intel_hex(input: &mut dyn BufRead) -> Result<Records> {
    /// What the last address record set.
    enum Base {
        /// Offsets are added to it, and wrap within 64 KiB, as on the 8086.
        Segment(u64),
        /// The upper 16 bits of a 32-bit address.
        Linear(u64),
    }
    let mut out = Records::default();
    let mut builder = Builder::default();
    let mut base = Base::Linear(0);
    let mut ended = false;
    let mut wrapped = false;
    let mut record = Vec::new();
    each_line(input, &mut |line, text| {
        if ended {
            bail!("data after the end record");
        }
        let Some(digits) = text.strip_prefix(b":") else {
            bail!("does not start with ':'");
        };
        bytes(digits, &mut record)?;
        if record.len() < 5 {
            bail!("shorter than any record");
        }
        let count = record[0] as usize;
        if record.len() != count + 5 {
            bail!(
                "says it holds {count} data bytes but has {}",
                record.len() - 5
            );
        }
        if sum(&record) != 0 {
            let want = sum(&record[..record.len() - 1]).wrapping_neg();
            bail!(
                "the checksum is {:02X}, not {want:02X}",
                record[record.len() - 1]
            );
        }
        let offset = u64::from(u16::from_be_bytes([record[1], record[2]]));
        let data = &record[4..4 + count];
        let exactly = |n: usize| {
            if data.len() == n {
                Ok(())
            } else {
                Err(anyhow::anyhow!(
                    "a record of type {:02X} has {} data bytes, not {n}",
                    record[3],
                    data.len()
                ))
            }
        };
        match record[3] {
            0 => match base {
                Base::Linear(upper) => {
                    let start = upper + offset;
                    if start + data.len() as u64 > 1 << 32 {
                        bail!("data runs past the end of the 32-bit address space");
                    }
                    builder.add(start, data, Some(line))?;
                }
                Base::Segment(start) => {
                    let first = data.len().min((0x10000 - offset) as usize);
                    builder.add(start + offset, &data[..first], Some(line))?;
                    wrapped |= first < data.len();
                    builder.add(start, &data[first..], Some(line))?;
                }
            },
            1 => {
                exactly(0)?;
                ended = true;
            }
            2 => {
                exactly(2)?;
                base = Base::Segment(u64::from(u16::from_be_bytes([data[0], data[1]])) << 4);
            }
            3 => {
                exactly(4)?;
                let segment = u64::from(u16::from_be_bytes([data[0], data[1]]));
                let pointer = u64::from(u16::from_be_bytes([data[2], data[3]]));
                set_entry(&mut out.entry, (segment << 4) + pointer, &mut out.warnings);
            }
            4 => {
                exactly(2)?;
                base = Base::Linear(u64::from(u16::from_be_bytes([data[0], data[1]])) << 16);
            }
            5 => {
                exactly(4)?;
                let entry = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
                set_entry(&mut out.entry, u64::from(entry), &mut out.warnings);
            }
            other => bail!("unknown record type {other:02X}"),
        }
        Ok(())
    })?;
    if wrapped {
        out.warnings
            .push("data wraps around within a 64 KiB segment".into());
    }
    if !ended {
        out.incomplete = true;
        out.warnings
            .push("no end record; the file may be cut short".into());
    }
    out.image = builder.finish();
    Ok(out)
}

/// Reads a Motorola S-record file: S1, S2 and S3 data, the S0 header, S5 and S6 counts and the
/// S7, S8 or S9 record that ends it.
pub fn s_records(input: &mut dyn BufRead) -> Result<Records> {
    let mut out = Records::default();
    let mut builder = Builder::default();
    let mut ended: Option<u8> = None;
    let mut widest = 0u8;
    let mut count = 0u64;
    let mut record = Vec::new();
    each_line(input, &mut |line, text| {
        if ended.is_some() {
            bail!("data after the end record");
        }
        let (Some(b'S' | b's'), Some(kind @ b'0'..=b'9')) = (text.first(), text.get(1)) else {
            bail!("does not start with 'S' and a digit");
        };
        let kind = kind - b'0';
        bytes(&text[2..], &mut record)?;
        let address_len = match kind {
            0 | 1 | 5 | 9 => 2,
            2 | 6 | 8 => 3,
            3 | 7 => 4,
            _ => bail!("unknown record type S{kind}"),
        };
        if record.len() < address_len + 2 {
            bail!("shorter than any S{kind} record");
        }
        if record[0] as usize != record.len() - 1 {
            bail!(
                "says {} bytes follow but {} do",
                record[0],
                record.len() - 1
            );
        }
        if sum(&record) != 0xff {
            let want = !sum(&record[..record.len() - 1]);
            bail!(
                "the checksum is {:02X}, not {want:02X}",
                record[record.len() - 1]
            );
        }
        let address = record[1..1 + address_len]
            .iter()
            .fold(0u64, |a, &b| a << 8 | u64::from(b));
        let data = &record[1 + address_len..record.len() - 1];
        if kind >= 5 && !data.is_empty() {
            bail!("an S{kind} record holds no data");
        }
        match kind {
            0 => {
                let text: String = String::from_utf8_lossy(data)
                    .chars()
                    .filter(|c| !c.is_control())
                    .collect();
                if out.header.is_none() && !text.is_empty() {
                    out.header = Some(text);
                }
            }
            1..=3 => {
                let end = address + data.len() as u64;
                if end > 1 << (8 * address_len) {
                    bail!("data runs past the end of its address space");
                }
                builder.add(address, data, Some(line))?;
                widest = widest.max(kind);
                count += 1;
            }
            5 | 6 => {
                // The count is cut to the field's width.
                let mask = (1u64 << (8 * address_len)) - 1;
                if address != count & mask {
                    bail!("counts {address} data records, but {count} came before it");
                }
            }
            _ => {
                ended = Some(kind);
                // S9 with address 0 is what a file without a start address ends with.
                if address != 0 {
                    set_entry(&mut out.entry, address, &mut out.warnings);
                }
            }
        }
        Ok(())
    })?;
    match ended {
        None => {
            out.incomplete = true;
            out.warnings
                .push("no end record; the file may be cut short".into());
        }
        // S1 ends with S9, S2 with S8, S3 with S7.
        Some(end) if widest > 0 && end != 10 - widest => out.warnings.push(format!(
            "ends with S{end}, though its S{widest} data ends with S{}",
            10 - widest
        )),
        Some(_) => {}
    }
    out.image = builder.finish();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Result<Records> {
        intel_hex(&mut text.as_bytes())
    }
    fn srec(text: &str) -> Result<Records> {
        s_records(&mut text.as_bytes())
    }
    /// An Intel HEX record with its checksum worked out.
    fn record(kind: u8, address: u16, data: &[u8]) -> String {
        let mut bytes = vec![data.len() as u8];
        bytes.extend(address.to_be_bytes());
        bytes.push(kind);
        bytes.extend(data);
        bytes.push(sum(&bytes).wrapping_neg());
        let digits: String = bytes.iter().map(|b| format!("{b:02X}")).collect();
        format!(":{digits}\r\n")
    }
    /// An S-record with its count and checksum worked out.
    fn s_record(kind: u8, address: &[u8], data: &[u8]) -> String {
        let mut bytes = vec![(address.len() + data.len() + 1) as u8];
        bytes.extend(address);
        bytes.extend(data);
        bytes.push(!sum(&bytes));
        let digits: String = bytes.iter().map(|b| format!("{b:02X}")).collect();
        format!("S{kind}{digits}\n")
    }

    /// The examples of the format's own description and of its Wikipedia article.
    #[test]
    fn published_examples_read_as_they_say() {
        let r = hex(concat!(
            ":10010000214601360121470136007EFE09D2190140\n",
            ":100110002146017E17C20001FF5F16002148011928\n",
            ":00000001FF\n"
        ))
        .unwrap();
        assert_eq!(r.image.segments().len(), 1);
        assert_eq!(r.image.segments()[0].address, 0x100);
        assert_eq!(r.image.len(), 32);
        assert!(!r.incomplete && r.warnings.is_empty());

        let s = srec(concat!(
            "S00F000068656C6C6F202020202000003C\n",
            "S11F00007C0802A6900100049421FFF07C6C1B787C8C23783C6000003863000026\n",
            "S11F001C4BFFFFE5398000007D83637880010014382100107C0803A64E800020E9\n",
            "S111003848656C6C6F20776F726C642E0A0042\n",
            "S5030003F9\n",
            "S9030000FC\n"
        ))
        .unwrap();
        assert_eq!(s.header.as_deref(), Some("hello     "));
        assert_eq!(s.image.segments().len(), 1);
        assert_eq!(s.image.len(), 28 + 28 + 14);
        assert!(!s.incomplete && s.warnings.is_empty());
    }

    #[test]
    fn both_formats_of_one_image_are_the_same_memory() {
        let end = record(1, 0, &[]);
        let a = hex(&format!(
            "{}{}{}{}{end}",
            record(4, 0, &[0x08, 0x00]),
            record(0, 0x0010, &[1, 2, 3, 4]),
            record(0, 0x0000, &[9; 16]),
            record(5, 0, &[0x08, 0, 0, 0x11]),
        ))
        .unwrap();
        let b = srec(&format!(
            "{}{}{}",
            s_record(3, &[8, 0, 0, 0], &[9; 10]),
            s_record(3, &[8, 0, 0, 10], &[9, 9, 9, 9, 9, 9, 1, 2, 3, 4]),
            s_record(7, &[8, 0, 0, 0x11], &[]),
        ))
        .unwrap();
        assert_eq!(a.image.segments(), b.image.segments());
        assert_eq!((a.entry, b.entry), (Some(0x0800_0011), Some(0x0800_0011)));
    }

    #[test]
    fn segment_addresses_wrap_and_linear_ones_do_not() {
        let end = record(1, 0, &[]);
        let r = hex(&format!(
            "{}{}{end}",
            record(2, 0, &[0x12, 0x00]),
            record(0, 0xffff, &[0xaa, 0xbb])
        ))
        .unwrap();
        let at: Vec<_> = r
            .image
            .segments()
            .iter()
            .map(|s| (s.address, s.bytes.clone()))
            .collect();
        assert_eq!(at, [(0x12000, vec![0xbb]), (0x21fff, vec![0xaa])]);
        assert_eq!(r.warnings.len(), 1);
        let linear = hex(&format!(
            "{}{}{end}",
            record(4, 0, &[0, 1]),
            record(0, 0xffff, &[0xaa, 0xbb])
        ))
        .unwrap();
        assert_eq!(linear.image.segments()[0].address, 0x1ffff);
        assert_eq!(linear.image.segments().len(), 1);
        let past = format!(
            "{}{}{end}",
            record(4, 0, &[0xff, 0xff]),
            record(0, 0xffff, &[1, 2])
        );
        assert!(hex(&past).unwrap_err().to_string().contains("32-bit"));
    }

    #[test]
    fn damaged_files_name_the_line_and_what_is_wrong() {
        let good = record(0, 0, &[1, 2, 3]);
        let end = record(1, 0, &[]);
        let bad_sum = format!("{good}:0300000001020300\n{end}");
        let e = hex(&bad_sum).unwrap_err().to_string();
        assert_eq!(e, "line 2: the checksum is 00, not F7");
        for (text, want) in [
            (":03000000010203F\n", "odd number"),
            (":0300000001020GF7\n", "hexadecimal digit"),
            (":04000000010203F6\n", "holds 4 data bytes but has 3"),
            (":00000006FA\n", "unknown record type 06"),
            (":0100000400FB\n", "data bytes, not 2"),
            ("hello\n", "':'"),
            (":\n", "shorter"),
        ] {
            let e = hex(text).unwrap_err().to_string();
            assert!(e.contains(want), "{text:?}: {e}");
        }
        assert!(hex(&format!("{end}{good}"))
            .unwrap_err()
            .to_string()
            .contains("after the end"));
        for (text, want) in [
            ("S1040000AA50\n", "checksum"),
            ("S1050000AA51\n", "says 5 bytes"),
            ("S4030000FC\n", "unknown record type S4"),
            ("S5030002FA\n", "counts 2 data records, but 0"),
            ("Q1\n", "'S' and a digit"),
        ] {
            let e = srec(text).unwrap_err().to_string();
            assert!(e.contains(want), "{text:?}: {e}");
        }
        let long = format!(":{}", "0".repeat(5000));
        assert!(hex(&long).unwrap_err().to_string().contains("longer"));
    }

    #[test]
    fn a_file_without_its_end_record_is_marked_incomplete() {
        assert!(hex(&record(0, 0, &[1])).unwrap().incomplete);
        assert!(srec(&s_record(1, &[0, 0], &[1])).unwrap().incomplete);
        let odd = format!(
            "{}{}",
            s_record(3, &[0; 4], &[1]),
            s_record(9, &[0, 0], &[])
        );
        let r = srec(&odd).unwrap();
        assert!(!r.incomplete);
        assert_eq!(
            r.warnings,
            ["ends with S9, though its S3 data ends with S7"]
        );
    }

    /// Random bytes, and valid files with random damage, never panic or hang.
    #[test]
    fn damaged_input_never_panics() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let valid = [
            format!(
                "{}{}{}",
                record(4, 0, &[0xff, 0xff]),
                record(0, 0xfff0, &[7; 16]),
                record(1, 0, &[])
            ),
            format!(
                "{}{}",
                s_record(3, &[0xff, 0xff, 0xff, 0xf0], &[7; 16]),
                s_record(7, &[0; 4], &[])
            ),
        ];
        for round in 0..20_000 {
            let mut bytes = valid[round % 2].clone().into_bytes();
            for _ in 0..next() % 4 {
                if bytes.is_empty() {
                    break;
                }
                let at = next() as usize % bytes.len();
                match next() % 3 {
                    0 => bytes[at] = next() as u8,
                    1 => {
                        bytes.remove(at);
                    }
                    _ => bytes.truncate(at.max(1)),
                }
            }
            let _ = intel_hex(&mut bytes.as_slice());
            let _ = s_records(&mut bytes.as_slice());
        }
    }
}
