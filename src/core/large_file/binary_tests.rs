use super::*;

fn next(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

fn random(seed: &mut u64, len: usize) -> Vec<u8> {
    (0..len).map(|_| (next(seed) >> 32) as u8).collect()
}

fn sources(a: &[u8], b: &[u8]) -> [Source; 2] {
    [Source::memory(a), Source::memory(b)]
}

#[test]
fn differences_are_those_of_the_whole_comparison_wherever_parts_end() {
    let mut seed = 11;
    for round in 0..300 {
        let mut a = random(&mut seed, 200);
        a.truncate((next(&mut seed) % 200) as usize);
        let mut b = a.clone();
        for _ in 0..next(&mut seed) % 5 {
            if !b.is_empty() {
                let at = (next(&mut seed) % b.len() as u64) as usize;
                b[at] ^= 1 << (next(&mut seed) % 8);
            }
        }
        match next(&mut seed) % 3 {
            0 => b.extend(random(&mut seed, 9)),
            1 => b.truncate(b.len() / 2),
            _ => {}
        }
        let whole = crate::core::binary::diff_ranges(&[&a, &b]);
        let [x, y] = sources(&a, &b);
        for part in [1, 7, 64, 1000] {
            let got = compare_with([&x, &y], &Progress::default(), part, 1000).unwrap();
            let runs: Vec<_> = got
                .runs
                .iter()
                .map(|r| r.start as usize..r.end as usize)
                .collect();
            assert_eq!(runs, whole, "{round} {part}");
            assert!(got.exact);
            assert_eq!(
                got.differing,
                whole.iter().map(|r| r.len() as u64).sum::<u64>()
            );
            assert_eq!(got.identical(), a == b);
        }
    }
}

#[test]
fn too_many_differences_are_joined_and_still_counted() {
    let a = vec![0; 100_000];
    let b: Vec<u8> = (0..100_000).map(|i| u8::from(i % 10 == 0)).collect();
    let [x, y] = sources(&a, &b);
    let got = compare_with([&x, &y], &Progress::default(), 4096, 100).unwrap();
    assert!(!got.exact && got.runs.len() < 100);
    assert_eq!(got.differing, 10_000);
    assert!(b
        .iter()
        .enumerate()
        .all(|(i, byte)| { *byte == 0 || got.runs[got.run_at(i as u64)].contains(&(i as u64)) }));
}

fn moves(a: &[u8], b: &[u8]) -> Moves {
    let [x, y] = sources(a, b);
    let progress = Progress::default();
    let diff = compare([&x, &y], &progress).unwrap();
    let moves = moved_with([&x, &y], &diff, &progress, 64).unwrap();
    for m in &moves.blocks {
        let range = |r: &Range<u64>| r.start as usize..r.end as usize;
        assert_eq!(a[range(&m.left)], b[range(&m.right)]);
        assert_ne!(m.left.start, m.right.start);
    }
    moves
}

#[test]
fn what_stands_behind_an_insertion_is_found_again() {
    let mut seed = 5;
    let a = random(&mut seed, 50_000);
    for (at, len) in [(0, 1), (100, 777), (3000, 6400), (49_000, 64)] {
        let mut b = a.clone();
        b.splice(at..at, random(&mut seed, len));
        let found = moves(&a, &b);
        assert_eq!(found.ambiguous, 0);
        assert_eq!(found.blocks.len(), 1, "{at} {len}: {found:?}");
        let block = &found.blocks[0];
        assert_eq!(block.left.end, 50_000);
        // It may begin a few bytes sooner, where the inserted ones are the same by chance.
        assert!(block.left.start <= at as u64 && at as u64 - block.left.start < 8);
        let back = moves(&b, &a);
        assert_eq!(back.blocks.len(), 1);
        assert_eq!(back.blocks[0].left.end, b.len() as u64);
    }
}

#[test]
fn repeated_bytes_are_not_called_moved() {
    let mut seed = 21;
    // Zeroes have no place of their own.
    let [zeroes, ones] = [0, 1].map(|byte| vec![byte; 10_000]);
    let found = moves(
        &[&zeroes[..], &ones].concat(),
        &[&ones[..], &zeroes].concat(),
    );
    assert!(found.blocks.is_empty(), "{found:?}");
    assert!(found.ambiguous > 0);

    // A block that is at two places on the right came from the left to neither for sure.
    let part = random(&mut seed, 1000);
    let mut a = random(&mut seed, 10_000);
    a[2000..3000].copy_from_slice(&part);
    let mut b = random(&mut seed, 10_000);
    b[5000..6000].copy_from_slice(&part);
    assert_eq!(moves(&a, &b).blocks.len(), 1);
    b[8000..9000].copy_from_slice(&part);
    let found = moves(&a, &b);
    assert_eq!((found.blocks.len(), found.ambiguous), (0, 2));

    // One long block is not lost for a small part of it being elsewhere too.
    let a = random(&mut seed, 20_000);
    let mut b = random(&mut seed, 500);
    b.extend(&a);
    b.extend(random(&mut seed, 100));
    b.extend(&a[5000..5300]);
    let found = moves(&a, &b);
    assert_eq!((found.blocks.len(), found.ambiguous), (1, 1), "{found:?}");
    assert_eq!(moves(&a, &a), Moves::default());
}

#[test]
fn patterns_are_found_across_the_ends_of_parts() {
    assert_eq!(Pattern::parse("?? ??"), None);
    // The first of two overlapping places of the solid part is none of the whole pattern.
    let zeros = Pattern::parse("01 ?? 00 00").unwrap();
    let overlapping = [0xff, 1, 0, 0, 0];
    for first in [true, false] {
        assert_eq!(zeros.find(&overlapping, first), Some(1));
    }
    assert_eq!(Pattern::parse(""), None);
    let masked = Pattern::parse("0x01 ?? 03 04").unwrap();
    assert_eq!((masked.len(), masked.solid.clone()), (4, 2..4));
    assert_eq!(Pattern::parse("what??").unwrap().len(), 6, "as text");
    let mut bytes = vec![0; 100];
    for at in [10, 37, 38, 90] {
        bytes[at] = 1;
        bytes[at + 2] = 3;
        bytes[at + 3] = 4;
    }
    let source = Source::memory(bytes.clone());
    let all: Vec<u64> = (0..97)
        .filter(|i| masked.is_at(&bytes[*i..]))
        .map(|i| i as u64)
        .collect();
    assert_eq!(all, [10, 38, 90], "38 overwrote the one before it");
    for part in [1, 3, 5, 38, 39, 1000] {
        for from in 0..=100u64 {
            let find = |forward| {
                find_in_parts(&source, &masked, from, forward, &Progress::default(), part).unwrap()
            };
            assert_eq!(find(true), all.iter().copied().find(|at| *at >= from));
            assert_eq!(find(false), all.iter().copied().rev().find(|at| *at < from));
        }
    }
}

#[test]
fn an_exported_range_says_where_it_is_from() {
    let dir = tempfile::tempdir().unwrap();
    let from = dir.path().join("image.bin");
    let bytes: Vec<u8> = (0..10_000).map(|i| (i % 253) as u8).collect();
    std::fs::write(&from, &bytes).unwrap();
    let source = Source::open(&from).unwrap();
    let to = dir.path().join("part.bin");
    export(&source, 100..200, &to, &Progress::default()).unwrap();
    assert_eq!(std::fs::read(&to).unwrap(), &bytes[100..200]);
    let note = std::fs::read_to_string(dir.path().join("part.bin.json")).unwrap();
    let note: serde_json::Value = serde_json::from_str(&note).unwrap();
    assert_eq!(
        (note["offset"].as_u64(), note["length"].as_u64()),
        (Some(100), Some(100))
    );
    let digest = crate::core::analysis::digest;
    assert_eq!(note["source_sha256"], digest(&bytes));
    assert_eq!(note["sha256"], digest(&bytes[100..200]));
    assert!(export(&source, 0..1, &from, &Progress::default()).is_err());
    assert_eq!(std::fs::read(&from).unwrap(), bytes);
}

#[test]
fn very_large_files_are_cut_into_longer_blocks() {
    assert_eq!(block_for(0), BLOCK);
    assert_eq!(block_for(8 << 30), BLOCK);
    assert_eq!(block_for((8 << 30) + BLOCK as u64), 2 * BLOCK);
    assert_eq!(block_for(1 << 40), 128 * BLOCK);
    assert_eq!(block_for(u64::MAX), PART);
}
