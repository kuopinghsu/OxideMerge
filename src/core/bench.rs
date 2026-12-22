//! Benchmarks of the compare engines, run by hand on an otherwise idle machine:
//!
//! ```sh
//! cargo test --release --bin oxidemerge bench -- --ignored --nocapture --test-threads 1
//! ```
//!
//! Each workload runs several times, each time in a test process of its own, so that its peak
//! memory can be measured (with `/usr/bin/time` where there is one). The median is reported,
//! with the fastest and slowest run beside it, and the median processor time the workload used
//! on all its threads, with how many cores that kept busy on average. Inputs are generated once
//! into `target/bench-data`; results are printed and written to `target/bench/results.md`.
//!
//! - `OXIDEMERGE_BENCH_LARGE=1` adds 100 MB inputs, `=2` also a 1 GB binary compare and a
//!   synchronization of 2 GB files, `=3` 500 MB and 1 GB text compares.
//! - `OXIDEMERGE_BENCH_ONLY=text,folder` runs the workloads whose names contain one of these.
//! - `OXIDEMERGE_BENCH_RUNS=<n>` sets the number of measured runs (default 3; `make bench` uses 5).
//! - `OXIDEMERGE_BENCH_WARMUP=<n>` runs the workload that many extra times first and drops them,
//!   so the measured runs are not the cold one (`make bench` uses 1).
//! - `OXIDEMERGE_BENCH_SAVE=<file>` writes the measured times to that file, after a short header
//!   naming the machine, the commit, the compiler and the run, and the `make bench` lines that
//!   compare or replace that file. Lines starting with `#` are that header, not timings. It runs
//!   after the comparison below, so the same path can be passed to both and a failing comparison
//!   leaves the file unchanged.
//! - `OXIDEMERGE_BENCH_BASELINE=<file>` reads that file and fails when a workload that took at
//!   least 50 ms in the baseline is now slower by more than `OXIDEMERGE_BENCH_TOLERANCE`
//!   (default 1.5) times. It does not write the file. Baselines only compare runs on the same
//!   machine.

use super::diff::{self, DiffOptions};
use super::filter::FileFilter;
use super::folder::{FolderOptions, Progress, Scanner};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

struct Workload {
    name: &'static str,
    what: &'static str,
    /// The `OXIDEMERGE_BENCH_LARGE` level it needs.
    level: u8,
    make: fn(&Path),
    run: fn(&Path) -> String,
}

const MB: usize = 1 << 20;

const WORKLOADS: &[Workload] = &[
    Workload {
        name: "text-10mb",
        what: "2 text files of 10 MB, 1 line in 20 changed",
        level: 0,
        make: |d| text_pair(d, 10 * MB, 20),
        run: |d| diff_files(d, &["a.txt", "b.txt"]),
    },
    Workload {
        name: "text-repeated",
        what: "2 text files of 300,000 equal lines with 300 inserted",
        level: 0,
        make: repeated_pair,
        run: |d| diff_files(d, &["a.txt", "b.txt"]),
    },
    Workload {
        name: "text-100mb",
        what: "2 text files of 100 MB, 1 line in 200 changed",
        level: 1,
        make: |d| text_pair(d, 100 * MB, 200),
        run: |d| diff_files(d, &["a.txt", "b.txt"]),
    },
    Workload {
        name: "text-500mb",
        what: "2 text files of 500 MB, 1 line in 200 changed",
        level: 3,
        make: |d| text_pair(d, 500 * MB, 200),
        run: |d| diff_files(d, &["a.txt", "b.txt"]),
    },
    Workload {
        name: "text-1gb",
        what: "2 text files of 1 GB, 1 line in 200 changed",
        level: 3,
        make: |d| text_pair(d, 1024 * MB, 200),
        run: |d| diff_files(d, &["a.txt", "b.txt"]),
    },
    Workload {
        name: "text-view-10mb",
        what: "the files of text-10mb opened in the text view: compare, first frame, scrolling and stepping",
        level: 0,
        make: |d| text_pair(d, 10 * MB, 20),
        run: crate::ui::text_view::render_bench,
    },
    Workload {
        name: "text-view-100mb",
        what: "2 text files of 100 MB, 1 line in 200 changed, opened in the text view",
        level: 1,
        make: |d| text_pair(d, 100 * MB, 200),
        run: crate::ui::text_view::render_bench,
    },
    Workload {
        name: "text-view-500mb",
        what: "2 text files of 500 MB, 1 line in 200 changed, opened in the text view",
        level: 3,
        make: |d| text_pair(d, 500 * MB, 200),
        run: crate::ui::text_view::render_bench,
    },
    Workload {
        name: "text-view-1gb",
        what: "2 text files of 1 GB, 1 line in 200 changed, opened in the text view",
        level: 3,
        make: |d| text_pair(d, 1024 * MB, 200),
        run: crate::ui::text_view::render_bench,
    },
    Workload {
        name: "text-cancel-100mb",
        what: "the files of text-100mb opened as the window opens large files, cancelled at 10% to 90% of the way",
        level: 1,
        make: |d| text_pair(d, 100 * MB, 200),
        run: crate::ui::text_view::cancel_bench,
    },
    Workload {
        name: "text-cancel-500mb",
        what: "the files of text-500mb opened as the window opens large files, cancelled at 10% to 90% of the way",
        level: 3,
        make: |d| text_pair(d, 500 * MB, 200),
        run: crate::ui::text_view::cancel_bench,
    },
    Workload {
        name: "table-10k",
        what: "2 CSV tables of 10,000 records in another order, matched by key, 1% changed",
        level: 0,
        make: |d| table_pair(d, 10_000),
        run: match_tables,
    },
    Workload {
        name: "table-10k-position",
        what: "the tables of table-10k compared row by row, as without a key",
        level: 0,
        make: |d| table_pair(d, 10_000),
        run: table_by_position,
    },
    Workload {
        name: "table-100k",
        what: "2 CSV tables of 100,000 records in another order, matched by key, 1% changed",
        level: 0,
        make: |d| table_pair(d, 100_000),
        run: match_tables,
    },
    Workload {
        name: "table-100k-position",
        what: "the tables of table-100k compared row by row, as without a key",
        level: 0,
        make: |d| table_pair(d, 100_000),
        run: table_by_position,
    },
    Workload {
        name: "table-cancel-1m",
        what: "2 CSV tables of 1,000,000 records matched by key, stopped half way",
        level: 0,
        make: |d| table_pair(d, 1_000_000),
        run: cancel_table_match,
    },
    Workload {
        name: "xml-tree-12k",
        what: "2 XML files of 12,000 elements, 1% changed, 0.5% inserted and removed, aligned as the Tree view does",
        level: 0,
        make: |d| xml_pair(d, false),
        run: |d| xml_tree(d, ""),
    },
    Workload {
        name: "xml-tree-12k-keyed",
        what: "the elements of xml-tree-12k in another order, paired by the key rule item@id",
        level: 0,
        make: |d| xml_pair(d, true),
        run: |d| xml_tree(d, "item@id"),
    },
    Workload {
        name: "xml-tree-view-12k",
        what: "the comparison of xml-tree-12k drawn in the Tree view: first rows, scrolling, folding and stepping",
        level: 0,
        make: |d| xml_pair(d, false),
        run: |d| crate::ui::xml_tree_view::render_bench(d),
    },
    Workload {
        name: "xml-semantic-12k",
        what: "the files of xml-tree-12k compared path by path, as the Semantic view does",
        level: 0,
        make: |d| xml_pair(d, false),
        run: xml_semantic,
    },
    Workload {
        name: "merge3-10mb",
        what: "3 text files of 10 MB, compared and merged",
        level: 0,
        make: merge_triple,
        run: merge_files,
    },
    Workload {
        name: "merge-verify-10mb",
        what: "a merge result of 10 MB of text checked as Verify, the evidence report and Save draft do",
        level: 0,
        make: merge_triple,
        run: |d| verify_merge(d, "txt"),
    },
    Workload {
        name: "merge-verify-json-10mb",
        what: "a merge result of 10 MB of JSON checked the same way, its syntax too",
        level: 0,
        make: json_triple,
        run: |d| verify_merge(d, "json"),
    },
    Workload {
        name: "binary-10mb",
        what: "2 binary files of 10 MB, 100 bytes changed",
        level: 0,
        make: |d| binary_pair(d, 10 * MB),
        run: diff_binary,
    },
    Workload {
        name: "binary-100mb",
        what: "2 binary files of 100 MB, 100 bytes changed",
        level: 1,
        make: |d| binary_pair(d, 100 * MB),
        run: diff_binary,
    },
    Workload {
        name: "binary-1gb",
        what: "2 binary files of 1 GB, 100 bytes changed",
        level: 2,
        make: |d| binary_pair(d, 1024 * MB),
        run: diff_binary,
    },
    Workload {
        name: "binary-moved-unrelated",
        what: "3 unrelated 5 MiB panes",
        level: 0,
        make: |d| {
            for (name, seed) in [("a.bin", 1), ("b.bin", 2), ("c.bin", 3)] {
                write(&d.join(name), &moved_data(5 * MB, seed));
            }
        },
        run: |d| moved_binary(d, &["a.bin", "b.bin", "c.bin"]),
    },
    Workload {
        name: "binary-moved-swap",
        what: "2 files of 4 MiB with two swapped 64 KiB blocks",
        level: 0,
        make: |d| {
            let mut data = moved_data(4 * MB, 4);
            write(&d.join("a.bin"), &data);
            data[MB..MB + 128 * 1024].rotate_left(64 * 1024);
            write(&d.join("b.bin"), &data);
        },
        run: |d| moved_binary(d, &["a.bin", "b.bin"]),
    },
    Workload {
        name: "binary-moved-large",
        what: "2 files of 64 MiB with two swapped 1 MiB blocks",
        level: 0,
        make: |d| {
            let mut data = moved_data(64 * MB, 4);
            write(&d.join("a.bin"), &data);
            data[8 * MB..10 * MB].rotate_left(MB);
            write(&d.join("b.bin"), &data);
        },
        run: |d| moved_binary(d, &["a.bin", "b.bin"]),
    },
    Workload {
        name: "binary-moved-short-shift",
        what: "2 files of 4 MiB with a 15-byte shifted region",
        level: 0,
        make: |d| {
            let mut data = moved_data(4 * MB, 4);
            write(&d.join("b.bin"), &data);
            data.insert(2 * MB, 0xa6);
            data.remove(2 * MB + 16);
            write(&d.join("a.bin"), &data);
        },
        run: |d| moved_binary(d, &["a.bin", "b.bin"]),
    },
    Workload {
        name: "binary-moved-wide-shift",
        what: "1 MiB repeated payload shifted by a 96-byte insertion",
        level: 0,
        make: |d| {
            let mut data: Vec<_> = (0..251u8).cycle().take(MB).collect();
            write(&d.join("b.bin"), &data);
            data.splice(MB / 2..MB / 2, [255; 96]);
            write(&d.join("a.bin"), &data);
        },
        run: |d| moved_binary(d, &["a.bin", "b.bin"]),
    },
    Workload {
        name: "binary-moved-firmware",
        what: "2 firmware samples with mixed insertions, deletions and overwrites",
        level: 0,
        make: |d| {
            write(&d.join("a.bin"), include_bytes!("../../samples/left/bin/firmware.bin"));
            write(&d.join("b.bin"), include_bytes!("../../samples/right/bin/firmware.bin"));
        },
        run: |d| moved_binary(d, &["a.bin", "b.bin"]),
    },
    Workload {
        name: "image-4k",
        what: "2 PNG images of 3840 x 2160, 1% of the pixels changed",
        level: 0,
        make: image_pair,
        run: diff_images,
    },
    Workload {
        name: "folder-small-files",
        what: "2 folders of 20,000 files of about 400 bytes, 8 levels deep, 1% changed",
        level: 0,
        make: small_files,
        run: compare_folders,
    },
    Workload {
        name: "sync-preview-20k",
        what: "a mirror plan for 2 folders of 20,000 files of about 400 bytes, 1% changed: scan, then plan",
        level: 0,
        make: small_files,
        run: preview_sync,
    },
    Workload {
        name: "sync-apply-large",
        what: "a mirror of 3 files of 2 GiB, one new and one changed in its last byte: plan, then apply",
        level: 2,
        make: huge_files,
        run: apply_sync,
    },
    Workload {
        name: "folder-navigation-20k",
        what: "the folders of folder-small-files compared, then stepped through file by file",
        level: 0,
        make: small_files,
        run: |d| crate::ui::folder_view::navigation_bench(&[d.join("left"), d.join("right")]),
    },
    Workload {
        name: "folder-large-files",
        what: "2 folders of 20 files of 8 MB, 2 changed at the end",
        level: 0,
        make: large_files,
        run: compare_folders,
    },
    Workload {
        name: "folder-mixed",
        what: "2 folders of 2,000 files of 100 bytes to 2 MB, 60 levels deep in places",
        level: 0,
        make: mixed_files,
        run: compare_folders,
    },
    Workload {
        name: "folder-merge-small",
        what: "3 folders of 1,000 files of about 400 bytes, 200 changed on one side or both: plan, then merge with the journal",
        level: 0,
        make: merge_small_files,
        run: merge_folders,
    },
    Workload {
        name: "folder-merge-large",
        what: "3 folders of 6 files of 32 MB, 3 changed on the left: plan, then merge with the journal",
        level: 0,
        make: merge_large_files,
        run: merge_folders,
    },
    Workload {
        name: "revision-full-5k",
        what: "2 commits of a Git repository of 5,000 files, 50 changed, captured whole",
        level: 0,
        make: revision_repo,
        run: |d| capture_revisions(d, super::revisions::Scope::Full),
    },
    Workload {
        name: "revision-changed-5k",
        what: "the commits of revision-full-5k, only the changed files captured",
        level: 0,
        make: revision_repo,
        run: |d| capture_revisions(d, super::revisions::Scope::Changed),
    },
    Workload {
        name: "folder-stats-scan-20k",
        what: "folder-small-files compared with change statistics calculated during the scan",
        level: 0,
        make: small_files,
        run: |d| compare_folders_with(d, true),
    },
    Workload {
        name: "folder-stats-hidden-20k",
        what: "folder-small-files compared and drawn until idle, the Changes column hidden",
        level: 0,
        make: small_files,
        run: |d| statistics_view(d, StatisticsBench::Hidden),
    },
    Workload {
        name: "folder-stats-visible-20k",
        what: "folder-small-files compared and drawn until idle, the rows on screen measured",
        level: 0,
        make: small_files,
        run: |d| statistics_view(d, StatisticsBench::Visible),
    },
    Workload {
        name: "folder-stats-all-20k",
        what: "folder-small-files compared, every changed file measured while the list is drawn",
        level: 0,
        make: small_files,
        run: |d| statistics_view(d, StatisticsBench::All),
    },
    Workload {
        name: "folder-stats-tabs-20k",
        what: "folder-small-files open in 6 tabs, every changed file of each measured at once, the front tab drawn",
        level: 0,
        make: small_files,
        run: |d| {
            crate::ui::folder_view::statistics_tabs_bench(&[d.join("left"), d.join("right")], 6)
        },
    },
    Workload {
        name: "folder-stats-hidden-large",
        what: "2 folders of 10 changed files: 4 texts of 1 MB, 4 binaries of 15 MiB, 2 texts of 32 MiB; the Changes column hidden",
        level: 0,
        make: stats_large_files,
        run: |d| statistics_view(d, StatisticsBench::Hidden),
    },
    Workload {
        name: "folder-stats-visible-large",
        what: "the folders of folder-stats-hidden-large compared and drawn until idle, the rows on screen measured",
        level: 0,
        make: stats_large_files,
        run: |d| statistics_view(d, StatisticsBench::Visible),
    },
    Workload {
        name: "folder-stats-all-large",
        what: "the folders of folder-stats-hidden-large, every changed file measured while drawn",
        level: 0,
        make: stats_large_files,
        run: |d| statistics_view(d, StatisticsBench::All),
    },
    Workload {
        name: "folder-small-files-100k",
        what: "2 folders of 100,000 files of about 400 bytes, 8 levels deep, 1% changed",
        level: 1,
        make: |d| small_files_n(d, 100_000),
        run: compare_folders,
    },
    Workload {
        name: "folder-stats-hidden-100k",
        what: "the folders of folder-small-files-100k compared and drawn, the Changes column hidden",
        level: 1,
        make: |d| small_files_n(d, 100_000),
        run: |d| statistics_view(d, StatisticsBench::Hidden),
    },
    Workload {
        name: "folder-stats-visible-100k",
        what: "the folders of folder-small-files-100k compared and drawn until idle, the rows on screen measured",
        level: 1,
        make: |d| small_files_n(d, 100_000),
        run: |d| statistics_view(d, StatisticsBench::Visible),
    },
    Workload {
        name: "folder-stats-all-100k",
        what: "the folders of folder-small-files-100k, every changed file measured while drawn",
        level: 1,
        make: |d| small_files_n(d, 100_000),
        run: |d| statistics_view(d, StatisticsBench::All),
    },
];

use crate::ui::folder_view::StatisticsBench;

fn statistics_view(dir: &Path, mode: StatisticsBench) -> String {
    crate::ui::folder_view::statistics_bench(&[dir.join("left"), dir.join("right")], mode)
}

// ---------- inputs ----------

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

const WORDS: &[&str] = &[
    "let", "value", "return", "if", "else", "for", "match", "self", "config", "result", "error",
    "index", "count", "name", "path", "line", "=", "+", "(", ")", "{", "}", ";", "0", "1", "42",
];

fn source_line(rng: &mut Rng) -> String {
    let indent = "    ".repeat(rng.below(4));
    let words: Vec<&str> = (0..3 + rng.below(9))
        .map(|_| WORDS[rng.below(WORDS.len())])
        .collect();
    format!("{indent}{}\n", words.join(" "))
}

fn write(path: &Path, bytes: &[u8]) {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(path, bytes).unwrap();
}

/// Two files of about `size` bytes; one line in `every` is changed, inserted or deleted.
fn text_pair(dir: &Path, size: usize, every: usize) {
    text_pair_at(&dir.join("a.txt"), &dir.join("b.txt"), size, every, 7);
}

/// [`text_pair`] written to `a` and `b`, from the random sequence `seed` starts.
fn text_pair_at(a: &Path, b: &Path, size: usize, every: usize, seed: u64) {
    let mut rng = Rng(seed);
    use std::io::Write;
    for path in [a, b] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    }
    let mut a = std::io::BufWriter::new(std::fs::File::create(a).unwrap());
    let mut b = std::io::BufWriter::new(std::fs::File::create(b).unwrap());
    let mut written = 0;
    while written < size {
        let line = source_line(&mut rng);
        a.write_all(line.as_bytes()).unwrap();
        written += line.len();
        match (rng.below(every), rng.below(3)) {
            (0, 0) => b.write_all(source_line(&mut rng).as_bytes()).unwrap(),
            (0, 1) => {
                b.write_all(line.as_bytes()).unwrap();
                b.write_all(source_line(&mut rng).as_bytes()).unwrap();
            }
            (0, _) => {}
            _ => b.write_all(line.as_bytes()).unwrap(),
        }
    }
    a.flush().unwrap();
    b.flush().unwrap();
}

fn repeated_pair(dir: &Path) {
    let mut rng = Rng(11);
    let mut a = String::new();
    let mut b = String::new();
    for i in 0..300_000 {
        a.push_str("}\n");
        b.push_str("}\n");
        if i % 1000 == 0 {
            b.push_str(&source_line(&mut rng));
        }
    }
    write(&dir.join("a.txt"), a.as_bytes());
    write(&dir.join("b.txt"), b.as_bytes());
}

fn merge_triple(dir: &Path) {
    let mut rng = Rng(13);
    let (mut l, mut base, mut r) = (String::new(), String::new(), String::new());
    while base.len() < 10 * MB {
        let line = source_line(&mut rng);
        base.push_str(&line);
        let changed = rng.below(40);
        l.push_str(&if changed == 0 {
            source_line(&mut rng)
        } else {
            line.clone()
        });
        r.push_str(&if changed == 1 {
            source_line(&mut rng)
        } else {
            line
        });
    }
    for (name, text) in [("left.txt", l), ("base.txt", base), ("right.txt", r)] {
        write(&dir.join(name), text.as_bytes());
    }
}

/// Two tables of `n` records keyed by `id`: the right one shuffled, with 1% of the amounts
/// changed, 0.5% of the records removed and as many added.
fn table_pair(dir: &Path, n: usize) {
    let mut rng = Rng(37);
    let row = |id: usize, rng: &mut Rng| {
        format!(
            "{id},{},{}.{:02}\n",
            WORDS[rng.below(WORDS.len())],
            rng.below(10_000),
            rng.below(100)
        )
    };
    let records: Vec<String> = (0..n).map(|id| row(id, &mut rng)).collect();
    let mut right: Vec<String> = Vec::with_capacity(records.len());
    for (id, record) in records.iter().enumerate() {
        match rng.below(200) {
            0 => {}
            1 | 2 => right.push(row(id, &mut rng)),
            _ => right.push(record.clone()),
        }
    }
    right.extend((0..n / 200).map(|i| row(n + i, &mut rng)));
    for i in (1..right.len()).rev() {
        right.swap(i, rng.below(i + 1));
    }
    let header = "id,name,amount\n";
    write(
        &dir.join("a.csv"),
        (header.to_string() + &records.concat()).as_bytes(),
    );
    write(
        &dir.join("b.csv"),
        (header.to_string() + &right.concat()).as_bytes(),
    );
}

/// Two catalogs of 12,000 items, near the semantic parser's 100,000-node limit, written
/// `a.xml`/`b.xml` in order or `a.xml`/`c.xml` with the right one shuffled.
fn xml_pair(dir: &Path, shuffled: bool) {
    let mut rng = Rng(53);
    let n = 12_000;
    let item = |id: usize, rng: &mut Rng| {
        format!(
            "  <item id=\"{id}\" kind=\"{}\"><name>{}</name></item>\n",
            WORDS[rng.below(WORDS.len())],
            rng.below(1_000_000)
        )
    };
    let items: Vec<String> = (0..n).map(|id| item(id, &mut rng)).collect();
    let mut right = Vec::with_capacity(n);
    for (id, it) in items.iter().enumerate() {
        match rng.below(200) {
            0 => {}
            1 | 2 => right.push(item(id, &mut rng)),
            3 => {
                right.push(item(n + id, &mut rng));
                right.push(it.clone());
            }
            _ => right.push(it.clone()),
        }
    }
    if shuffled {
        for i in (1..right.len()).rev() {
            right.swap(i, rng.below(i + 1));
        }
    }
    let doc = |items: &[String]| format!("<catalog>\n{}</catalog>\n", items.concat());
    write(&dir.join("a.xml"), doc(&items).as_bytes());
    write(
        &dir.join(if shuffled { "c.xml" } else { "b.xml" }),
        doc(&right).as_bytes(),
    );
}

fn xml_tree(dir: &Path, keys: &str) -> String {
    use super::semantic::xml_tree::{TreeDiff, TreeOptions};
    let read = |n: &str| std::fs::read_to_string(dir.join(n)).unwrap();
    let other = if keys.is_empty() { "b.xml" } else { "c.xml" };
    let options = TreeOptions::parse(keys).unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let d = TreeDiff::compare(&read("a.xml"), &read(other), &options, &cancel).unwrap();
    let c = d.counts;
    format!(
        "{} rows; {} added, {} removed, {} modified, {} moved, {} ambiguous",
        d.rows.len(),
        c.added,
        c.removed,
        c.modified,
        c.moved,
        c.ambiguous
    )
}

fn xml_semantic(dir: &Path) -> String {
    let read = |n: &str| std::fs::read_to_string(dir.join(n)).unwrap();
    let r = super::semantic::compare(&read("a.xml"), &read("b.xml"), super::semantic::Format::Xml);
    format!("{} changes, {} errors", r.changes.len(), r.errors.len())
}

fn binary_pair(dir: &Path, size: usize) {
    let mut rng = Rng(17);
    let mut a = vec![0u8; size];
    for chunk in a.chunks_mut(8) {
        let n = rng.next().to_le_bytes();
        chunk.copy_from_slice(&n[..chunk.len()]);
    }
    write(&dir.join("a.bin"), &a);
    for _ in 0..100 {
        let at = rng.below(size);
        a[at] = !a[at];
    }
    write(&dir.join("b.bin"), &a);
}

fn moved_data(size: usize, mut state: u32) -> Vec<u8> {
    (0..size)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect()
}

fn moved_binary(dir: &Path, names: &[&str]) -> String {
    let files: Vec<_> = names
        .iter()
        .map(|name| std::fs::read(dir.join(name)).unwrap())
        .collect();
    let inputs: Vec<_> = files.iter().map(Vec::as_slice).collect();
    let blocks = super::binary::moved_blocks(&inputs);
    let matched: usize = blocks.iter().map(|m| m.source.len()).sum();
    format!("{} moved blocks, {matched} matched bytes", blocks.len())
}

fn image_pair(dir: &Path) {
    let (w, h) = (3840, 2160);
    let mut a = image::RgbaImage::from_fn(w, h, |x, y| {
        image::Rgba([(x / 15) as u8, (y / 9) as u8, ((x + y) / 23) as u8, 255])
    });
    a.save(dir.join("a.png")).unwrap();
    let mut rng = Rng(19);
    for _ in 0..(w * h / 100) {
        let (x, y) = (rng.below(w as usize) as u32, rng.below(h as usize) as u32);
        a.put_pixel(x, y, image::Rgba([255, 0, 0, 255]));
    }
    a.save(dir.join("b.png")).unwrap();
}

fn small_files(dir: &Path) {
    small_files_n(dir, 20_000);
}

fn small_files_n(dir: &Path, files: usize) {
    let mut rng = Rng(23);
    for i in 0..files {
        let depth = 1 + i % 8;
        let rel: PathBuf = (0..depth)
            .map(|d| format!("d{}", (i / (d + 1)) % 10))
            .collect();
        let rel = rel.join(format!("f{i}.txt"));
        let text: String = (0..12).map(|_| source_line(&mut rng)).collect();
        match rng.below(100) {
            0 => write(&dir.join("left").join(&rel), text.as_bytes()),
            1 => {
                write(&dir.join("left").join(&rel), text.as_bytes());
                write(
                    &dir.join("right").join(&rel),
                    format!("{text}x\n").as_bytes(),
                );
            }
            _ => {
                write(&dir.join("left").join(&rel), text.as_bytes());
                write(&dir.join("right").join(&rel), text.as_bytes());
            }
        }
    }
}

fn large_files(dir: &Path) {
    let mut rng = Rng(29);
    for i in 0..20 {
        let mut data = vec![0u8; 8 * MB];
        for chunk in data.chunks_mut(8) {
            chunk.copy_from_slice(&rng.next().to_le_bytes());
        }
        write(&dir.join("left").join(format!("f{i}.bin")), &data);
        if i % 10 == 0 {
            *data.last_mut().unwrap() ^= 1;
        }
        write(&dir.join("right").join(format!("f{i}.bin")), &data);
    }
}

/// Two folders of 10 large files, each changed: 4 texts of about 1 MB, under the 1 MiB that
/// change statistics align as text, 4 binaries of 15 MiB, under the 16 MiB they count byte by
/// byte on request (1 MiB automatically), and 2 texts of 32 MiB over every limit.
fn stats_large_files(dir: &Path) {
    let side = |name: &str| [dir.join("left").join(name), dir.join("right").join(name)];
    for i in 0..4 {
        let [a, b] = side(&format!("t{i}.txt"));
        text_pair_at(&a, &b, 1_000_000, 50, 41 + i);
    }
    let mut rng = Rng(47);
    for i in 0..4 {
        let mut data = vec![0u8; 15 * MB];
        for chunk in data.chunks_mut(8) {
            chunk.copy_from_slice(&rng.next().to_le_bytes());
        }
        let [a, b] = side(&format!("b{i}.bin"));
        write(&a, &data);
        // A byte in every 64 KiB: 240 changed bytes at fixed offsets.
        for at in (0..data.len()).step_by(64 * 1024) {
            data[at] = !data[at];
        }
        write(&b, &data);
    }
    for i in 0..2 {
        let [a, b] = side(&format!("h{i}.txt"));
        text_pair_at(&a, &b, 32 * MB, 100, 53 + i);
    }
}

/// Three random 2 GiB files on the left; on the right one is equal, one differs in its last
/// byte and one is missing: 10 GiB in all.
fn huge_files(dir: &Path) {
    use std::io::Write as _;
    let mut rng = Rng(37);
    for i in 0..3 {
        let path = |side: &str| dir.join(side).join(format!("h{i}.bin"));
        std::fs::create_dir_all(dir.join("left")).unwrap();
        std::fs::create_dir_all(dir.join("right")).unwrap();
        let mut left = std::io::BufWriter::new(std::fs::File::create(path("left")).unwrap());
        let mut right =
            (i < 2).then(|| std::io::BufWriter::new(std::fs::File::create(path("right")).unwrap()));
        let mut chunk = vec![0u8; MB];
        for n in 0..2048 {
            for word in chunk.chunks_mut(8) {
                word.copy_from_slice(&rng.next().to_le_bytes());
            }
            left.write_all(&chunk).unwrap();
            if let Some(right) = &mut right {
                if i == 1 && n == 2047 {
                    *chunk.last_mut().unwrap() ^= 1;
                }
                right.write_all(&chunk).unwrap();
            }
        }
    }
}

fn mixed_files(dir: &Path) {
    let mut rng = Rng(31);
    for i in 0..2000 {
        let depth = if i % 50 == 0 { 60 } else { i % 5 };
        let rel: PathBuf = (0..depth).map(|d| format!("n{d}")).collect();
        let rel = rel.join(format!("f{i}.dat"));
        let size = if i % 40 == 0 {
            2 * MB
        } else {
            [100, 4096, 65_536][rng.below(3)]
        };
        let data: Vec<u8> = (0..size).map(|_| rng.next() as u8).collect();
        write(&dir.join("left").join(&rel), &data);
        let mut right = data;
        if i % 25 == 0 {
            right[0] ^= 1;
        }
        write(&dir.join("right").join(&rel), &right);
    }
}

/// Three JSON files of about 10 MB, an object a line, the left one changed in places.
fn json_triple(dir: &Path) {
    let mut rng = Rng(59);
    let (mut l, mut base) = (String::from("[\n"), String::from("[\n"));
    let mut n = 0;
    while base.len() < 10 * MB {
        let row = |v: usize| format!("{{\"id\": {n}, \"name\": \"item {n}\", \"value\": {v}}},\n");
        let v = rng.below(100_000);
        base.push_str(&row(v));
        l.push_str(&row(if rng.below(40) == 0 { v + 1 } else { v }));
        n += 1;
    }
    for text in [&mut l, &mut base] {
        text.push_str("{\"id\": -1}\n]\n");
    }
    write(&dir.join("left.json"), l.as_bytes());
    write(&dir.join("base.json"), base.as_bytes());
    write(&dir.join("right.json"), base.as_bytes());
}

/// Three folders of 1,000 small files. Of the 200 changed, 80 are changed on the left, 80 on
/// the right, 20 on both in different lines, and 20 are deleted on the left.
fn merge_small_files(dir: &Path) {
    let mut rng = Rng(61);
    for i in 0..1000 {
        let rel = format!("d{}/e{}/f{i}.txt", i % 10, i % 7);
        let lines: Vec<String> = (0..12).map(|_| source_line(&mut rng)).collect();
        let changed = |at: usize| {
            let mut lines = lines.clone();
            lines[at].insert(0, 'x');
            lines.concat()
        };
        let base = lines.concat();
        let kind = if i % 5 == 0 { i / 5 % 10 } else { 10 };
        write(&dir.join("middle").join(&rel), base.as_bytes());
        if kind != 9 {
            let left = if matches!(kind, 0..=3 | 8) {
                changed(1)
            } else {
                base.clone()
            };
            write(&dir.join("left").join(&rel), left.as_bytes());
        }
        let right = if matches!(kind, 4..=8) {
            changed(10)
        } else {
            base
        };
        write(&dir.join("right").join(&rel), right.as_bytes());
    }
}

/// Three folders of 6 files of 32 MB, 3 of them changed in their last byte on the left.
fn merge_large_files(dir: &Path) {
    let mut rng = Rng(67);
    for i in 0..6 {
        let name = format!("f{i}.bin");
        let mut data = vec![0u8; 32 * MB];
        for chunk in data.chunks_mut(8) {
            chunk.copy_from_slice(&rng.next().to_le_bytes());
        }
        write(&dir.join("middle").join(&name), &data);
        write(&dir.join("right").join(&name), &data);
        if i % 2 == 0 {
            *data.last_mut().unwrap() ^= 1;
        }
        write(&dir.join("left").join(&name), &data);
    }
}

/// A Git repository of 5,000 files of about 3 KB, with 50 of them changed in its second commit.
fn revision_repo(dir: &Path) {
    let repo = dir.join("repo");
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(&repo)
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args([
                "-c",
                "user.name=bench",
                "-c",
                "user.email=bench@example.invalid",
            ])
            .args(["-c", "core.autocrlf=false", "-c", "gc.auto=0"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    };
    let mut rng = Rng(71);
    let rel = |i: usize| format!("d{}/e{}/f{i}.txt", i % 25, i % 8);
    let files: Vec<String> = (0..5000)
        .map(|_| (0..90).map(|_| source_line(&mut rng)).collect())
        .collect();
    for (i, text) in files.iter().enumerate() {
        write(&repo.join(rel(i)), text.as_bytes());
    }
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "first"]);
    for (i, text) in files.iter().enumerate().step_by(100) {
        write(&repo.join(rel(i)), format!("{text}x\n").as_bytes());
    }
    git(&["commit", "-q", "-a", "-m", "second"]);
}

// ---------- measured work ----------

/// The resident memory of this process in MiB, as `ps` reports it; `None` where there is no
/// `ps` (Windows).
#[cfg(not(unix))]
pub fn rss_mib() -> Option<f64> {
    None
}

#[cfg(unix)]
pub fn rss_mib() -> Option<f64> {
    let out = Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()?;
    let kib: f64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
    Some(kib / 1024.0)
}

/// User + system CPU time of this process in milliseconds, all its threads (`getrusage`,
/// `GetProcessTimes` on Windows); `None` where that call is unavailable.
pub fn process_cpu_ms() -> Option<f64> {
    #[cfg(unix)]
    {
        let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
        // SAFETY: usage points to writable storage for a rusage.
        let ok = unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
        if ok != 0 {
            return None;
        }
        // SAFETY: getrusage initializes the output on success.
        let usage = unsafe { usage.assume_init() };
        let tv = |t: libc::timeval| t.tv_sec as f64 * 1_000.0 + t.tv_usec as f64 / 1_000.0;
        Some(tv(usage.ru_utime) + tv(usage.ru_stime))
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: the pseudo handle of this process, and four FILETIMEs to write to.
        let ok = unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &mut created,
                &mut exited,
                &mut kernel,
                &mut user,
            )
        };
        if ok == 0 {
            return None;
        }
        // In 100-nanosecond units.
        let ms = |t: FILETIME| {
            ((u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)) as f64 / 10_000.0
        };
        Some(ms(kernel) + ms(user))
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

/// Optional local profiling, kept off during ordinary benchmarks.
pub fn profile(phase: &str, detail: impl FnOnce() -> String) {
    let Ok(path) = std::env::var("OXIDEMERGE_BENCH_PROFILE") else {
        return;
    };
    use std::io::Write;
    let rss = rss_mib()
        .map(|mib| format!("{:.0}", mib * 1024.0))
        .unwrap_or_default();
    if let Ok(mut log) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(log, "{phase}: rss_kib={rss}; {}", detail());
    }
}

fn diff_files(dir: &Path, names: &[&str]) -> String {
    let docs: Vec<_> = names
        .iter()
        .map(|n| super::text::load_doc(&dir.join(n), None).unwrap())
        .collect();
    profile("loaded", || {
        format!(
            "{} lines; {} line bytes; {} line capacity; {} vector bytes",
            docs.iter().map(|d| d.lines.len()).sum::<usize>(),
            docs.iter()
                .flat_map(|d| &d.lines)
                .map(String::len)
                .sum::<usize>(),
            docs.iter()
                .flat_map(|d| &d.lines)
                .map(String::capacity)
                .sum::<usize>(),
            docs.iter()
                .map(|d| d.lines.capacity() * std::mem::size_of::<String>())
                .sum::<usize>()
        )
    });
    let panes: Vec<&[String]> = docs.iter().map(|d| d.lines.as_slice()).collect();
    let r = diff::compute(&panes, &DiffOptions::default());
    profile("aligned", || {
        format!(
            "rows={} capacity={} size={}",
            r.rows.len(),
            r.rows.capacity(),
            std::mem::size_of::<diff::Row>()
        )
    });
    format!("{} differences", r.blocks.len())
}

fn merge_files(dir: &Path) -> String {
    let found = diff_files(dir, &["left.txt", "base.txt", "right.txt"]);
    let load = |n| super::text::load_doc(&dir.join(n), None).unwrap().lines;
    let merged = diff::merge3(&load("left.txt"), &load("base.txt"), &load("right.txt"));
    let merged = if merged.is_some() {
        "merged"
    } else {
        "conflicts left"
    };
    format!("{found}, {merged}")
}

fn load_tables(dir: &Path) -> (super::table::Table, super::table::Table) {
    let load = |n| {
        let doc = super::text::load_doc(&dir.join(n), None).unwrap();
        super::table::Table::parse(super::table::source(&doc), ',').unwrap()
    };
    (load("a.csv"), load("b.csv"))
}

fn match_tables(dir: &Path) -> String {
    use super::table_match::{self, Compare, KeyColumn, TableMatch};
    let (a, b) = load_tables(dir);
    let opts = TableMatch {
        header: true,
        keys: vec![KeyColumn::Name("id".into())],
        ..Default::default()
    };
    let key = |s: &str| s.to_string();
    let eq = |x: &str, y: &str| x == y;
    let d = table_match::compare(&a, &b, &opts, &Compare { key: &key, eq: &eq }).unwrap();
    let n = d.counts;
    format!(
        "{} modified, {} added, {} removed, {} reordered",
        n.modified, n.added, n.removed, n.moved
    )
}

fn table_by_position(dir: &Path) -> String {
    let (a, b) = load_tables(dir);
    let opts = DiffOptions::default();
    let keys = [a.keys(opts.ignore_eol), b.keys(opts.ignore_eol)];
    let r = diff::compute_with(&[&keys[0][..], &keys[1][..]], &opts, None);
    format!("{} differences", r.blocks.len())
}

/// Matches by key on another thread and stops it once half the records are keyed, as the
/// Cancel button does; reports how long stopping took.
fn cancel_table_match(dir: &Path) -> String {
    use super::table_match::{self, Compare, KeyColumn, Problem, TableMatch};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let (a, b) = load_tables(dir);
    let total = a.records.len() + b.records.len();
    let opts = TableMatch {
        header: true,
        keys: vec![KeyColumn::Name("id".into())],
        ..Default::default()
    };
    let (cancel, done) = (AtomicBool::new(false), AtomicUsize::new(0));
    let key = |s: &str| s.to_string();
    let eq = |x: &str, y: &str| x == y;
    let (result, asked, stopped) = std::thread::scope(|s| {
        let job = s.spawn(|| {
            let stop = |n: usize| {
                done.store(n, Ordering::Relaxed);
                cancel.load(Ordering::Relaxed)
            };
            let r = table_match::compare_with_stop(
                &a,
                &b,
                &opts,
                &Compare { key: &key, eq: &eq },
                &stop,
            );
            (r, Instant::now())
        });
        while done.load(Ordering::Relaxed) < total / 2 && !job.is_finished() {
            std::thread::sleep(Duration::from_micros(200));
        }
        let asked = Instant::now();
        cancel.store(true, Ordering::Relaxed);
        let (r, stopped) = job.join().unwrap();
        (r, asked, stopped)
    });
    assert!(matches!(result, Err(Problem::Cancelled)), "not stopped");
    format!(
        "stopped {:.1} ms after asked, at {} of {total} records",
        stopped.duration_since(asked).as_secs_f64() * 1000.0,
        done.load(Ordering::Relaxed),
    )
}

fn diff_binary(dir: &Path) -> String {
    let a = std::fs::read(dir.join("a.bin")).unwrap();
    let b = std::fs::read(dir.join("b.bin")).unwrap();
    format!("{} ranges", super::binary::diff_ranges(&[&a, &b]).len())
}

fn diff_images(dir: &Path) -> String {
    let load = |n| image::open(dir.join(n)).unwrap().to_rgba8();
    let (a, b) = (load("a.png"), load("b.png"));
    let d = super::image_cmp::compare(&[&a, &b], 0, 8);
    format!("{} pixels differ", d.diff_pixels)
}

fn preview_sync(dir: &Path) -> String {
    use super::folder_sync::{self, Side, SyncMode, SyncPolicy};
    let roots = [dir.join("left"), dir.join("right")];
    let fopts = FolderOptions::default();
    let compared_at = std::time::SystemTime::now();
    let items = Scanner {
        roots: &roots,
        filter: &FileFilter::parse_mask("*.*"),
        fopts: &fopts,
        dopts: &DiffOptions::default(),
        progress: &Progress::default(),
    }
    .run();
    let started = Instant::now();
    let policy = SyncPolicy {
        mode: SyncMode::Mirror,
        source: Side::Left,
    };
    let scope = sync_scope(&roots, compared_at, fopts.method.trusts_identical_bytes());
    let stop = std::sync::atomic::AtomicBool::new(false);
    let plan = folder_sync::plan(&items, &roots, policy, scope, &stop).unwrap();
    format!(
        "{} copies, {} replaces, plan {} ms",
        plan.estimate.copies,
        plan.estimate.replaces,
        started.elapsed().as_millis()
    )
}

/// The scope a folder sync uses after this compare: clocks probed, and identical bytes trusted
/// only when the compare method proved them.
fn sync_scope(
    roots: &[PathBuf],
    compared_at: std::time::SystemTime,
    content_checked: bool,
) -> super::folder_sync::Scope {
    use super::folder_sync::Scope;
    let (root_clocks, root_devs) =
        super::folder_sync::probe_compare_roots(roots, [true, true], compared_at);
    Scope {
        complete: true,
        content_checked,
        compared_at: Some(compared_at),
        root_clocks,
        root_devs,
        ..Scope::default()
    }
}

/// Plans and applies a mirror into a fresh copy of the right folder, so every run starts the same.
fn apply_sync(dir: &Path) -> String {
    use super::folder_sync::{self, Side, SyncMode, SyncOutcome, SyncPolicy};
    let work = dir.join("work");
    let journal = dir.join("journal");
    let _ = std::fs::remove_dir_all(&work);
    let _ = std::fs::remove_dir_all(&journal);
    std::fs::create_dir_all(&work).unwrap();
    for entry in std::fs::read_dir(dir.join("right")).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), work.join(entry.file_name())).unwrap();
    }
    let roots = [dir.join("left"), work.clone()];
    let fopts = FolderOptions::default();
    let compared_at = std::time::SystemTime::now();
    let started = Instant::now();
    let items = Scanner {
        roots: &roots,
        filter: &FileFilter::parse_mask("*.*"),
        fopts: &fopts,
        dopts: &DiffOptions::default(),
        progress: &Progress::default(),
    }
    .run();
    let policy = SyncPolicy {
        mode: SyncMode::Mirror,
        source: Side::Left,
    };
    let scope = sync_scope(&roots, compared_at, fopts.method.trusts_identical_bytes());
    let stop = std::sync::atomic::AtomicBool::new(false);
    let plan = folder_sync::plan(&items, &roots, policy, scope, &stop).unwrap();
    let previewed = started.elapsed();
    let done = std::sync::atomic::AtomicUsize::new(0);
    let outcome = folder_sync::apply(&plan, &roots, &journal, &stop, &done);
    let applied = started.elapsed() - previewed;
    let result = match outcome {
        SyncOutcome::Applied { changes, .. } => format!("{changes} changes applied"),
        other => panic!("not applied: {:?}", other.problem()),
    };
    let _ = std::fs::remove_dir_all(&work);
    let _ = std::fs::remove_dir_all(&journal);
    format!(
        "{result}; preview {} ms, apply {} ms",
        previewed.as_millis(),
        applied.as_millis()
    )
}

/// The bytes this process has sent to the drive so far, as the system counts them; `None` where
/// it does not (Windows). Only a write that was flushed is sure to be in it.
fn sent_to_disk() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
        // SAFETY: usage is writable storage for the version of the structure asked for.
        let ok = unsafe {
            libc::proc_pid_rusage(
                libc::getpid(),
                libc::RUSAGE_INFO_V4,
                usage.as_mut_ptr().cast(),
            )
        };
        // SAFETY: proc_pid_rusage filled it in, and zeroes are valid for every field.
        (ok == 0).then(|| unsafe { usage.assume_init() }.ri_diskio_byteswritten)
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/self/io")
            .ok()?
            .lines()
            .find_map(|l| l.strip_prefix("write_bytes:")?.trim().parse().ok())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    None
}

/// Runs `work`: how long it took, what it sent to the drive, as text, and what it returned.
fn timed<T>(work: impl FnOnce() -> T) -> (Duration, String, T) {
    let before = sent_to_disk();
    let started = Instant::now();
    let out = work();
    let took = started.elapsed();
    let sent = match (before, sent_to_disk()) {
        (Some(a), Some(b)) => format!(" and {:.1} MB to disk", (b - a) as f64 / MB as f64),
        _ => String::new(),
    };
    (took, sent, out)
}

fn ms(d: Duration) -> String {
    format!("{:.1} ms", d.as_secs_f64() * 1000.0)
}

/// The number of files below `dir`, and their sizes added up.
fn tree_size(dir: &Path) -> (usize, u64) {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .filter_map(|e| e.ok()?.metadata().ok())
        .filter(|m| m.is_file())
        .fold((0, 0), |(n, bytes), m| (n + 1, bytes + m.len()))
}

/// Plans and carries out a merge of three folders into a fresh copy of the middle one, then
/// writes the files it copied again without a journal, and again without waiting for the drive:
/// the differences are what the journal and the flushes cost.
fn merge_folders(dir: &Path) -> String {
    use super::folder_merge::{self, Step};
    let [work, journal, again] = ["work", "journal", "again"].map(|n| dir.join(n));
    let clear = || {
        for d in [&work, &journal, &again] {
            let _ = std::fs::remove_dir_all(d);
        }
    };
    clear();
    let middle = dir.join("middle");
    for e in walkdir::WalkDir::new(&middle) {
        let e = e.unwrap();
        let to = work.join(e.path().strip_prefix(&middle).unwrap());
        if e.file_type().is_dir() {
            std::fs::create_dir_all(&to).unwrap();
        } else {
            std::fs::copy(e.path(), &to).unwrap();
        }
    }
    // What was just written goes to the drive now, not while the merge is timed.
    #[cfg(unix)]
    // SAFETY: it takes nothing and returns nothing.
    unsafe {
        libc::sync()
    };
    let roots = [dir.join("left"), work.clone(), dir.join("right")];
    let (scan, _, items) = timed(|| {
        Scanner {
            roots: &roots,
            filter: &FileFilter::parse_mask("*.*"),
            fopts: &FolderOptions::default(),
            dopts: &DiffOptions::default(),
            progress: &Progress::default(),
        }
        .run()
    });
    let (planned, _, plan) = timed(|| folder_merge::plan(&items, &roots));
    let copied: Vec<(PathBuf, PathBuf)> = plan
        .steps
        .iter()
        .filter_map(|(i, step)| match step {
            Step::Copy(from) => Some((
                items[*i].path(&roots[*from]),
                again.join(items[*i].rel_path().replace(['/', '\\'], "-")),
            )),
            _ => None,
        })
        .collect();
    let bytes: u64 = copied
        .iter()
        .map(|(from, _)| from.metadata().unwrap().len())
        .sum();
    let steps = plan.steps.len();
    // The journal and the kept copies after the last change, before they are removed.
    let kept = std::cell::Cell::new((0, (0, 0), (0, 0)));
    let (applied, wrote, (done, errors)) = timed(|| {
        folder_merge::apply_watched(plan, &items, &roots, &journal, &|done| {
            if done == steps {
                let copies = std::fs::read_dir(&work)
                    .unwrap()
                    .filter_map(|e| Some(e.ok()?.path()))
                    .filter(|p| !middle.join(p.file_name().unwrap()).exists())
                    .map(|p| tree_size(&p))
                    .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
                // Each record is a line, and is flushed on its own.
                let records = walkdir::WalkDir::new(&journal)
                    .into_iter()
                    .filter_map(|e| std::fs::read_to_string(e.ok()?.path()).ok())
                    .map(|t| t.matches('\n').count())
                    .sum::<usize>();
                kept.set((records, tree_size(&journal), copies));
            }
        })
    });
    assert!(
        errors.is_empty() && done == steps,
        "{done} of {steps}: {errors:?}"
    );
    let (records, (_, journal_bytes), (copies, copy_bytes)) = kept.get();

    std::fs::create_dir_all(&again).unwrap();
    let (atomic, atomic_wrote, ()) = timed(|| {
        for (from, to) in &copied {
            super::fsutil::copy_atomic(from, to, false).unwrap();
        }
    });
    let (plain, _, ()) = timed(|| {
        for (from, to) in &copied {
            std::fs::write(to.with_extension("plain"), std::fs::read(from).unwrap()).unwrap();
        }
    });
    let (hashed, _, ()) = timed(|| {
        for (from, _) in &copied {
            std::hint::black_box(super::vcs::file_digest(from));
        }
    });
    clear();
    let mib = |b: u64| b as f64 / MB as f64;
    format!(
        "{done} changes, {} of them copies of {:.1} MB; scan {}, plan {}, merge {}{wrote}; \
         kept meanwhile: journal of {records} records, {:.0} KB, and {copies} copies of {:.1} MB; the same copies alone: \
         each flushed {}{atomic_wrote}, not flushed {}, hashed once {}",
        copied.len(),
        mib(bytes),
        ms(scan),
        ms(planned),
        ms(applied),
        journal_bytes as f64 / 1024.0,
        mib(copy_bytes),
        ms(atomic),
        ms(plain),
        ms(hashed),
    )
}

/// Captures the last two commits, as *Compare revisions* does before it compares them.
fn capture_revisions(dir: &Path, scope: super::revisions::Scope) -> String {
    let request = super::revisions::Request {
        path: dir.join("repo"),
        left: "HEAD~1".into(),
        right: "HEAD".into(),
        scope,
        merge_base: false,
        provider: super::revisions::Provider::Git,
        repo: None,
        timeout: None,
        pinned: [None, None],
    };
    let stop = std::sync::atomic::AtomicBool::new(false);
    let (took, _, capture) = timed(|| super::revisions::capture(&request, &stop).unwrap());
    let sizes = capture.paths.each_ref().map(|p| tree_size(p));
    let (files, bytes) = (sizes[0].0 + sizes[1].0, sizes[0].1 + sizes[1].1);
    let omitted = capture.unchanged_omitted.unwrap_or(0);
    let (removed, _, ()) = timed(|| drop(capture));
    format!(
        "{files} files of {:.1} MB in the two copies, {omitted} unchanged left out; capture {}, \
         copies removed in {}",
        bytes as f64 / MB as f64,
        ms(took),
        ms(removed),
    )
}

/// Checks the middle file as the result of a merge of the three: the fingerprints taken when a
/// merge opens, then what Verify, the evidence report and Save draft do.
fn verify_merge(dir: &Path, ext: &str) -> String {
    use super::merge_session::{self, EvidenceOf, Phase, Sources};
    let [left, base, right] = ["left", "base", "right"].map(|n| dir.join(format!("{n}.{ext}")));
    let mut doc = super::text::load_doc(&base, None).unwrap();
    let text = doc.text();
    let bytes = super::text::encode(&text, doc.encoding, doc.bom);
    let (opened, _, sources) = timed(|| Sources::capture([&*left, &*base, &*right]));
    let (verified, _, verification) =
        timed(|| merge_session::verify(0, &doc.lines, &bytes, &text, Some(&base), &sources));
    assert!(verification.passed(), "{verification:?}");
    let syntax = format!("{:?}", verification.syntax);
    // As when the left was copied over and *Auto merge* not used: the right's changes are missing.
    let sides = [&left, &right].map(|p| super::text::load_doc(p, None).unwrap());
    let (searched, _, missing) = timed(|| {
        super::merge_changes::missing(
            [&sides[0], &doc, &sides[1]],
            &sides[0],
            &Default::default(),
            None,
            &[],
        )
    });
    let missing = missing.count();
    drop(sides);
    let (reported, _, evidence) = timed(|| {
        merge_session::evidence(EvidenceOf {
            phase: Phase::Resolved,
            sources: &sources,
            destination: Some(&base),
            progress: Default::default(),
            verification,
            redact: true,
        })
    });
    assert!(evidence.saved);
    let draft = dir.join(format!("draft.{ext}"));
    std::fs::write(&draft, "").unwrap();
    doc.path = Some(draft.clone());
    let (checked, _, blockers) =
        timed(|| merge_session::blockers_for(1, &doc.lines, &doc.text(), Some(&draft), &sources));
    assert_eq!(blockers.len(), 1);
    let (saved, wrote, result) = timed(|| doc.save_with(false));
    result.unwrap();
    let _ = std::fs::remove_file(&draft);
    format!(
        "{:.1} MB result, syntax {syntax}; inputs hashed at opening {}, verify {}, \
         {missing} missing changes found in {}, evidence report {}, draft checked {} and saved \
         {}{wrote}",
        bytes.len() as f64 / MB as f64,
        ms(opened),
        ms(verified),
        ms(searched),
        ms(reported),
        ms(checked),
        ms(saved),
    )
}

fn compare_folders(dir: &Path) -> String {
    compare_folders_with(dir, false)
}

/// The folders compared, with change statistics worked out during the scan when `statistics`.
fn compare_folders_with(dir: &Path, statistics: bool) -> String {
    let roots = [dir.join("left"), dir.join("right")];
    let mut progress = Progress::live();
    progress.statistics = statistics;
    let started = Instant::now();
    let items = std::thread::scope(|s| {
        let first = s.spawn(|| loop {
            let u = progress.take_updates();
            if !u.items.is_empty() || !u.results.is_empty() {
                return Some(started.elapsed());
            }
            if progress.abort.load(std::sync::atomic::Ordering::Relaxed) {
                return None;
            }
            std::thread::sleep(Duration::from_millis(2));
        });
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::parse_mask("*.*"),
            fopts: &FolderOptions::default(),
            dopts: &DiffOptions::default(),
            progress: &progress,
        }
        .run();
        progress
            .abort
            .store(true, std::sync::atomic::Ordering::Relaxed);
        (items, first.join().unwrap())
    });
    let (items, first) = items;
    let (_, diff, unique, err) = super::folder::status_counts(&items);
    let first = first.map_or("-".into(), |t| format!("{} ms", t.as_millis()));
    let mut detail =
        format!("{diff} differ, {unique} unique, {err} errors; first result after {first}");
    if statistics {
        let measured = items
            .iter()
            .filter(|it| {
                it.status == super::folder::CmpStatus::Different && it.change_stats.is_some()
            })
            .count();
        let _ = write!(detail, "; {measured} of {diff} changed files measured");
    }
    detail
}

// ---------- driver ----------

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn data_dir(w: &Workload) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/bench-data")
        .join(w.name)
}

/// Runs the workload named by `OXIDEMERGE_BENCH_RUN`; started by `benchmarks`.
#[test]
#[ignore]
fn workload() {
    let Some(name) = env("OXIDEMERGE_BENCH_RUN") else {
        return;
    };
    let w = WORKLOADS.iter().find(|w| w.name == name).unwrap();
    let cpu = process_cpu_ms();
    let started = Instant::now();
    let detail = (w.run)(&data_dir(w));
    let secs = started.elapsed().as_secs_f64();
    // The processor time of the workload alone, every thread it ran: not the test harness's.
    let cpu = match (cpu, process_cpu_ms()) {
        (Some(before), Some(after)) => format!("{:.4}", (after - before) / 1000.0),
        _ => "-".into(),
    };
    println!("BENCH {secs:.4} {cpu} {detail}");
}

struct Measured {
    name: &'static str,
    what: &'static str,
    /// Median of the measured runs.
    seconds: f64,
    /// Fastest and slowest measured run. Equal to `seconds` when there is one run.
    low: f64,
    high: f64,
    /// Median processor time of the measured runs, in seconds, where it can be read.
    cpu: Option<f64>,
    peak_mb: Option<f64>,
    /// What the last run reported.
    detail: String,
    /// The time and report of every measured run, in order.
    each: Vec<(f64, String)>,
}

/// Peak resident memory in MB from the output of `/usr/bin/time -l` (macOS) or `-v` (GNU).
fn peak_mb(stderr: &str) -> Option<f64> {
    stderr.lines().find_map(|l| {
        let l = l.trim();
        if let Some(n) = l.strip_suffix("maximum resident set size") {
            return n.trim().parse::<f64>().ok().map(|b| b / MB as f64);
        }
        let n = l.strip_prefix("Maximum resident set size (kbytes):")?;
        n.trim().parse::<f64>().ok().map(|kb| kb / 1024.0)
    })
}

/// One measured process: its time, processor time and peak memory, and what it reported.
/// Warmup runs use the same path and are discarded by the caller.
fn run_once(w: &Workload) -> (f64, Option<f64>, Option<f64>, String) {
    let exe = std::env::current_exe().unwrap();
    let args = [
        "core::bench::workload",
        "--exact",
        "--ignored",
        "--nocapture",
    ];
    let time = Path::new("/usr/bin/time");
    let flag = if cfg!(target_os = "macos") {
        "-l"
    } else {
        "-v"
    };
    let mut cmd = if time.is_file() {
        let mut c = Command::new(time);
        c.arg(flag).arg(&exe);
        c
    } else {
        Command::new(&exe)
    };
    let out = cmd
        .args(args)
        .env("OXIDEMERGE_BENCH_RUN", w.name)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let line = stdout
        .lines()
        .find_map(|l| Some(l.split_once("BENCH ")?.1))
        .unwrap_or_else(|| panic!("{}: no result\n{stdout}\n{stderr}", w.name));
    let (secs, rest) = line.split_once(' ').unwrap();
    let (cpu, rest) = rest.split_once(' ').unwrap_or((rest, ""));
    (
        secs.parse::<f64>().unwrap(),
        cpu.parse::<f64>().ok(),
        peak_mb(&stderr),
        rest.to_string(),
    )
}

fn measure(w: &Workload, runs: usize, warmup: usize) -> Measured {
    for _ in 0..warmup {
        let _ = run_once(w);
    }
    let mut times = Vec::with_capacity(runs);
    let mut cpus = Vec::with_capacity(runs);
    let (mut peak, mut detail) = (None::<f64>, String::new());
    let mut each = Vec::with_capacity(runs);
    for _ in 0..runs.max(1) {
        let (secs, cpu, mb, rest) = run_once(w);
        times.push(secs);
        cpus.extend(cpu);
        each.push((secs, rest.clone()));
        detail = rest;
        if let Some(mb) = mb {
            peak = Some(peak.map_or(mb, |p| p.max(mb)));
        }
    }
    times.sort_by(f64::total_cmp);
    cpus.sort_by(f64::total_cmp);
    Measured {
        name: w.name,
        what: w.what,
        seconds: times[times.len() / 2],
        low: times[0],
        high: *times.last().unwrap(),
        cpu: cpus.get(cpus.len() / 2).copied(),
        peak_mb: peak,
        detail,
        each,
    }
}

/// Processor time, and the cores it kept busy on average over the median time: `0.412 s (2.9×)`.
fn format_cpu(m: &Measured) -> String {
    match m.cpu {
        Some(cpu) if m.seconds > 0.0 => format!("{cpu:.3} s ({:.1}×)", cpu / m.seconds),
        Some(cpu) => format!("{cpu:.3} s"),
        None => "-".into(),
    }
}

fn format_time(m: &Measured, runs: usize) -> String {
    if runs <= 1 {
        format!("{:.3} s", m.seconds)
    } else {
        format!("{:.3} s ({:.3}–{:.3})", m.seconds, m.low, m.high)
    }
}

fn command_line(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !s.is_empty()).then_some(s)
}

/// Stdout of a successful command, including an empty one. [`command_line`] drops empty
/// output, which is how a clean git tree reports itself.
fn command_ok(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn cpu_name() -> String {
    let raw = command_line("sysctl", &["-n", "machdep.cpu.brand_string"])
        .or_else(linux_cpu)
        .or_else(windows_cpu)
        .or_else(|| env("PROCESSOR_IDENTIFIER"))
        .unwrap_or_else(|| "unknown CPU".into());
    raw.replace("(R)", "")
        .replace("(TM)", "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn linux_cpu() -> Option<String> {
    std::fs::read_to_string("/proc/cpuinfo")
        .ok()?
        .lines()
        .find_map(|l| {
            Some(
                l.strip_prefix("model name")?
                    .split(':')
                    .nth(1)?
                    .trim()
                    .to_string(),
            )
        })
}

fn windows_cpu() -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    let out = command_line(
        "reg",
        &[
            "query",
            r"HKLM\HARDWARE\DESCRIPTION\System\CentralProcessor\0",
            "/v",
            "ProcessorNameString",
        ],
    )?;
    out.lines().find_map(|l| {
        let rest = l.trim().strip_prefix("ProcessorNameString")?.trim();
        let value = rest.strip_prefix("REG_SZ")?.trim();
        (!value.is_empty()).then(|| value.to_string())
    })
}

fn memory_bytes() -> Option<u64> {
    command_line("sysctl", &["-n", "hw.memsize"])
        .and_then(|b| b.parse().ok())
        .or_else(linux_memory)
        .or_else(windows_memory)
}

fn linux_memory() -> Option<u64> {
    std::fs::read_to_string("/proc/meminfo")
        .ok()?
        .lines()
        .find_map(|l| {
            let kb = l.strip_prefix("MemTotal:")?.trim().strip_suffix("kB")?;
            kb.trim().parse::<u64>().ok().map(|kb| kb * 1024)
        })
}

#[cfg(windows)]
fn windows_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::GetPhysicallyInstalledSystemMemory;
    let mut kb = 0u64;
    // SAFETY: `kb` is a live slot and the call only writes that integer.
    let ok = unsafe { GetPhysicallyInstalledSystemMemory(&mut kb) };
    (ok != 0 && kb > 0).then_some(kb.saturating_mul(1024))
}

#[cfg(not(windows))]
fn windows_memory() -> Option<u64> {
    None
}

fn memory_label() -> String {
    memory_bytes().map_or_else(|| "unknown".into(), |b| format!("{} GB", b >> 30))
}

fn build_name() -> String {
    env("OXIDEMERGE_BENCH_BUILD").unwrap_or_else(|| {
        if cfg!(debug_assertions) {
            "debug".into()
        } else {
            "release".into()
        }
    })
}

fn git_rev() -> String {
    command_line("git", &["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "unknown".into())
}

fn git_dirty() -> bool {
    command_ok("git", &["status", "--porcelain"]).is_some_and(|s| !s.is_empty())
}

fn rustc_short() -> String {
    let full = command_line("rustc", &["--version"]).unwrap_or_else(|| "unknown".into());
    full.split_whitespace()
        .nth(1)
        .unwrap_or("unknown")
        .to_string()
}

fn machine() -> String {
    let cpu = cpu_name();
    let memory = memory_label();
    let threads = std::thread::available_parallelism().map_or(0, |n| n.get());
    let rev = git_rev();
    let dirty = if git_dirty() {
        " with uncommitted changes"
    } else {
        ""
    };
    let rustc = command_line("rustc", &["--version"]).unwrap_or_else(|| "rustc unknown".into());
    let build = build_name();
    format!(
        "{} {}, {cpu}, {threads} threads, {memory} memory; OxideMerge {} ({rev}{dirty}), {build} build, {rustc}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        env!("CARGO_PKG_VERSION"),
    )
}

/// One `name seconds` line, or nothing when the line is a header note or blank.
fn baseline_sample(line: &str) -> Option<(&str, f64)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (name, secs) = line.split_once(' ')?;
    let secs = secs.trim().parse().ok()?;
    Some((name, secs))
}

struct BaselineHeader {
    cpu: String,
    os: &'static str,
    arch: &'static str,
    threads: usize,
    memory: String,
    build: String,
    date: String,
    version: &'static str,
    commit: String,
    dirty: bool,
    rustc: String,
    large: String,
    only: Option<String>,
    runs: usize,
    warmup: usize,
    path: String,
}

fn format_baseline(h: &BaselineHeader, rows: &[(&str, f64)]) -> String {
    let dirty = if h.dirty { ", dirty" } else { "" };
    let mut run = format!("LARGE={}, RUNS={}", h.large, h.runs);
    if h.warmup > 0 {
        let _ = write!(run, ", WARMUP={}", h.warmup);
    }
    if let Some(only) = h.only.as_deref().filter(|s| !s.is_empty()) {
        let _ = write!(run, ", ONLY={only}");
    }
    let path = h.path.replace('\\', "/");
    let mut out = format!(
        "# OxideMerge compare-engine baseline: {cpu}, {os} {arch}, {threads} threads, {memory} memory, {build}, {date}.\n\
         # OxideMerge {version} (commit {commit}{dirty}; rustc {rustc}; {run}).\n\
         # Compare: make bench BASELINE={path}\n\
         # That reads this file and does not rewrite it. To replace it: make bench SAVE={path}\n",
        cpu = h.cpu,
        os = h.os,
        arch = h.arch,
        threads = h.threads,
        memory = h.memory,
        build = h.build,
        date = h.date,
        version = h.version,
        commit = h.commit,
        rustc = h.rustc,
    );
    for (name, secs) in rows {
        let _ = writeln!(out, "{name} {secs:.4}");
    }
    out
}

fn baseline_header(path: &str, runs: usize, warmup: usize) -> BaselineHeader {
    BaselineHeader {
        cpu: cpu_name(),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        threads: std::thread::available_parallelism().map_or(0, |n| n.get()),
        memory: memory_label(),
        build: build_name(),
        date: chrono::Local::now().format("%Y-%m-%d").to_string(),
        version: env!("CARGO_PKG_VERSION"),
        commit: git_rev(),
        dirty: git_dirty(),
        rustc: rustc_short(),
        large: env("OXIDEMERGE_BENCH_LARGE").unwrap_or_else(|| "0".into()),
        only: env("OXIDEMERGE_BENCH_ONLY"),
        runs,
        warmup,
        path: path.to_string(),
    }
}

#[test]
#[ignore]
fn benchmarks() {
    if env("OXIDEMERGE_BENCH_RUN").is_some() {
        return;
    }
    let level: u8 = env("OXIDEMERGE_BENCH_LARGE").map_or(0, |l| l.parse().unwrap());
    let runs: usize = env("OXIDEMERGE_BENCH_RUNS").map_or(3, |r| r.parse().unwrap());
    let warmup: usize = env("OXIDEMERGE_BENCH_WARMUP").map_or(0, |w| w.parse().unwrap());
    let only = env("OXIDEMERGE_BENCH_ONLY");
    let picked = WORKLOADS.iter().filter(|w| {
        w.level <= level
            && only
                .as_deref()
                .is_none_or(|o| o.split(',').any(|p| w.name.contains(p.trim())))
    });
    if cfg!(debug_assertions) {
        eprintln!("note: a debug build; run with --release for meaningful numbers");
    }
    let mut results = Vec::new();
    for w in picked {
        let dir = data_dir(w);
        let done = dir.join(".complete");
        if !done.is_file() {
            eprintln!("bench: making the {} inputs", w.name);
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            (w.make)(&dir);
            std::fs::write(&done, "").unwrap();
        }
        let m = measure(w, runs, warmup);
        eprintln!(
            "bench: {} {}, CPU {}, {}",
            m.name,
            format_time(&m, runs),
            format_cpu(&m),
            m.detail
        );
        results.push(m);
    }

    let mut md = format!("Measured on {}.\n\n", machine());
    let _ = writeln!(
        md,
        "Median of {runs} run{}.{} The range in parentheses is the fastest and slowest measured run.",
        if runs == 1 { "" } else { "s" },
        if warmup == 0 {
            String::new()
        } else {
            format!(
                " {warmup} warmup run{} {} not counted.",
                if warmup == 1 { "" } else { "s" },
                if warmup == 1 { "was" } else { "were" }
            )
        }
    );
    md.push('\n');
    md.push_str(
        "| Workload | Input | Time (median, min–max) | CPU time (cores) | Peak memory | Result |\n",
    );
    md.push_str("| --- | --- | ---: | ---: | ---: | --- |\n");
    for m in &results {
        let peak = m.peak_mb.map_or("-".into(), |mb| format!("{mb:.0} MB"));
        let _ = writeln!(
            md,
            "| {} | {} | {} | {} | {peak} | {} |",
            m.name,
            m.what,
            format_time(m, runs),
            format_cpu(m),
            m.detail
        );
    }
    // The table has the last run's report; the times inside one are only as good as that run.
    if runs > 1 {
        md.push_str("\nWhat each measured run reported, in order:\n");
        for m in &results {
            let _ = writeln!(md, "\n- {}", m.name);
            for (secs, detail) in &m.each {
                let _ = writeln!(md, "  - {secs:.3} s: {detail}");
            }
        }
    }
    println!("\n{md}");
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/bench/results.md");
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    std::fs::write(&out, &md).unwrap();

    if let Some(path) = env("OXIDEMERGE_BENCH_BASELINE") {
        let tolerance: f64 = env("OXIDEMERGE_BENCH_TOLERANCE").map_or(1.5, |t| t.parse().unwrap());
        let baseline = std::fs::read_to_string(&path).unwrap();
        let slower: Vec<String> = baseline
            .lines()
            .filter_map(baseline_sample)
            .filter_map(|(name, before)| {
                let now = results.iter().find(|m| m.name == name)?.seconds;
                (before >= 0.05 && now > before * tolerance)
                    .then(|| format!("{name}: {before:.3} s -> {now:.3} s"))
            })
            .collect();
        assert!(
            slower.is_empty(),
            "slower than {path} by more than {tolerance}x:\n{}",
            slower.join("\n")
        );
    }
    if let Some(path) = env("OXIDEMERGE_BENCH_SAVE") {
        let rows: Vec<(&str, f64)> = results.iter().map(|m| (m.name, m.seconds)).collect();
        let text = format_baseline(&baseline_header(&path, runs, warmup), &rows);
        std::fs::write(path, text).unwrap();
    }
}

#[cfg(test)]
mod baseline_file {
    use super::{baseline_sample, format_baseline, BaselineHeader};

    fn header() -> BaselineHeader {
        BaselineHeader {
            cpu: "12th Gen Intel Core i9-12900KF".into(),
            os: "windows",
            arch: "x86_64",
            threads: 24,
            memory: "32 GB".into(),
            build: "release-size".into(),
            date: "2026-12-11".into(),
            version: "0.9.12",
            commit: "366dac5".into(),
            dirty: true,
            rustc: "1.100.1".into(),
            large: "0".into(),
            only: None,
            runs: 5,
            warmup: 1,
            path: "docs/bench-baseline-windows.txt".into(),
        }
    }

    #[test]
    fn baseline_header_names_the_machine_and_the_run() {
        let text = format_baseline(&header(), &[("text-10mb", 0.0926)]);
        assert_eq!(
            text,
            "\
# OxideMerge compare-engine baseline: 12th Gen Intel Core i9-12900KF, windows x86_64, 24 threads, 32 GB memory, release-size, 2026-12-11.
# OxideMerge 0.9.12 (commit 366dac5, dirty; rustc 1.100.1; LARGE=0, RUNS=5, WARMUP=1).
# Compare: make bench BASELINE=docs/bench-baseline-windows.txt
# That reads this file and does not rewrite it. To replace it: make bench SAVE=docs/bench-baseline-windows.txt
text-10mb 0.0926
"
        );
        let timings: Vec<_> = text.lines().filter_map(baseline_sample).collect();
        assert_eq!(timings, vec![("text-10mb", 0.0926)]);
    }

    #[test]
    fn baseline_header_records_a_partial_run_and_keeps_windows_paths() {
        let mut h = header();
        h.dirty = false;
        h.commit = "5f0c0e1".into();
        h.warmup = 0;
        h.runs = 3;
        h.only = Some("text".into());
        h.path = r"docs\bench-baseline-macos.txt".into();
        let text = format_baseline(&h, &[]);
        assert!(text.contains(
            "OxideMerge 0.9.12 (commit 5f0c0e1; rustc 1.100.1; LARGE=0, RUNS=3, ONLY=text)."
        ));
        assert!(!text.contains("WARMUP"));
        assert!(!text.contains("dirty"));
        assert!(text.contains("BASELINE=docs/bench-baseline-macos.txt"));
        assert!(text.contains("SAVE=docs/bench-baseline-macos.txt"));
        assert_eq!(baseline_sample("# note 1.5"), None);
        assert_eq!(baseline_sample("   "), None);
    }
}
