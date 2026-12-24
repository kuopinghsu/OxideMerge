//! Benchmarks of the compare engines, run by hand on an otherwise idle machine:
//!
//! ```sh
//! cargo test --release --bin oxidemerge bench -- --ignored --nocapture --test-threads 1
//! ```
//!
//! Each workload runs several times, each time in a test process of its own, so that its peak
//! memory can be measured, which it reports itself. The median is reported,
//! with the fastest and slowest run beside it, and the median processor time the workload used
//! on all its threads, with how many cores that kept busy on average. Inputs are generated once
//! into `target/bench-data.noindex`; results are printed and written to `target/bench/results.md`.
//!
//! - `OXIDEMERGE_BENCH_LARGE=1` adds 100 MB inputs and the largest tables, images and folders,
//!   `=2` also 1 GB binary compares and a synchronization of 2 GB files, `=3` 500 MB and 1 GB
//!   text compares and 4 GB binary ones.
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
//!   (default 1.5) times, or one that took at least 100 MB takes more than 1.25 times that.
//!   It does not write the file. Baselines only compare runs on the same machine.
//!
//! Some workloads have a limit on the memory they may take, whatever the machine ([`BUDGETS`]):
//! above it, the run fails.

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

/// The most memory in MB that a workload may take, all of the process with it.
const BUDGETS: &[(&str, f64)] = &[
    ("text-parts-1gb", 640.0),
    ("text-parts-view-1gb", 640.0),
    ("binary-parts-4gb", 512.0),
    ("binary-parts-view-4gb", 512.0),
    ("table-1m", 1024.0),
    ("table-parts-1m", 512.0),
    ("table-parts-5m", 1024.0),
    ("folder-100k", 512.0),
    ("image-50mp", 1024.0),
    ("image-view-50mp", 1024.0),
    ("image-100mp", 1024.0),
];

/// Times of frames or steps: the median, and what 95 of 100 stay below.
pub fn spread(times: &mut [Duration]) -> String {
    times.sort();
    let at = |part: usize| times.get((times.len().max(1) - 1) * part / 100).copied();
    match (at(50), at(95)) {
        (Some(median), Some(slow)) => format!(
            "{:.2} ms (95% within {:.2} ms)",
            median.as_secs_f64() * 1000.0,
            slow.as_secs_f64() * 1000.0
        ),
        _ => "none".into(),
    }
}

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
        name: "text-parts-100mb",
        what: "the files of text-100mb compared in parts",
        level: 1,
        make: |d| text_pair(d, 100 * MB, 200),
        run: |d| compare_parts(d, ["a.txt", "b.txt"]),
    },
    Workload {
        name: "text-parts-1gb",
        what: "the files of text-1gb compared in parts",
        level: 3,
        make: |d| text_pair(d, 1024 * MB, 200),
        run: |d| compare_parts(d, ["a.txt", "b.txt"]),
    },
    Workload {
        name: "text-parts-view-1gb",
        what: "the files of text-1gb opened in the view for large files: compare, first frame, scrolling and stepping",
        level: 3,
        make: |d| text_pair(d, 1024 * MB, 200),
        run: |d| crate::ui::large_view::render_bench([d.join("a.txt"), d.join("b.txt")], false),
    },
    Workload {
        name: "text-parts-cancel-1gb",
        what: "the files of text-1gb compared in parts, cancelled at 10% to 90% of the way",
        level: 3,
        make: |d| text_pair(d, 1024 * MB, 200),
        run: |d| cancel_parts(d, ["a.txt", "b.txt"]),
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
        name: "table-1m",
        what: "2 CSV tables of 1,000,000 records in another order, matched by key, 1% changed",
        level: 1,
        make: |d| table_pair(d, 1_000_000),
        run: match_tables,
    },
    Workload {
        name: "table-2m",
        what: "2 CSV tables of 1,990,000 records in another order, matched by key, 1% changed",
        level: 3,
        // Just below the 2,000,000 records that are matched by key at most.
        make: |d| table_pair(d, 1_990_000),
        run: match_tables,
    },
    Workload {
        name: "table-5m-position",
        what: "2 CSV tables of 5,000,000 records in another order, compared row by row",
        level: 3,
        make: |d| table_pair(d, 5_000_000),
        run: table_by_position,
    },
    Workload {
        name: "table-parts-1m",
        what: "the tables of table-1m matched by key in parts, from their files to the report",
        level: 1,
        make: |d| table_pair(d, 1_000_000),
        run: join_tables,
    },
    Workload {
        name: "table-parts-5m",
        what: "2 CSV tables of 5,000,000 records in another order, matched by key in parts, from their files to the report",
        level: 3,
        make: |d| table_pair(d, 5_000_000),
        run: join_tables,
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
        name: "binary-parts-1gb",
        what: "the files of binary-1gb compared in parts, then searched for moved blocks",
        level: 2,
        make: |d| binary_pair(d, 1024 * MB),
        run: |d| compare_parts(d, ["a.bin", "b.bin"]),
    },
    Workload {
        name: "binary-parts-4gb",
        what: "2 binary files of 4 GB, the second with 64 KB put in near the start, compared in parts, then searched for moved blocks",
        level: 3,
        make: |d| binary_shifted(d, 4096),
        run: |d| compare_parts(d, ["a.bin", "b.bin"]),
    },
    Workload {
        name: "binary-parts-view-4gb",
        what: "the files of binary-parts-4gb opened in the view for large files: compare, first frame, scrolling and stepping",
        level: 3,
        make: |d| binary_shifted(d, 4096),
        run: |d| crate::ui::large_view::render_bench([d.join("a.bin"), d.join("b.bin")], true),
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
        make: |d| image_pair(d, 3840, 2160),
        run: diff_images,
    },
    Workload {
        name: "image-50mp",
        what: "2 PNG images of 8660 x 5774, 1% of the pixels changed",
        level: 1,
        make: |d| image_pair(d, 8660, 5774),
        run: diff_images,
    },
    Workload {
        name: "image-100mp",
        what: "2 PNG images of 11547 x 8660, 1% of the pixels changed",
        level: 3,
        make: |d| image_pair(d, 11_547, 8_660),
        run: diff_images,
    },
    Workload {
        name: "image-view-50mp",
        what: "the images of image-50mp opened in the image view: load and compare, first frame, zooming",
        level: 1,
        make: |d| image_pair(d, 8660, 5774),
        run: crate::ui::image_view::render_bench,
    },
    Workload {
        name: "image-view-4k",
        what: "the images of image-4k opened in the image view: load and compare, first frame, zooming",
        level: 0,
        make: |d| image_pair(d, 3840, 2160),
        run: crate::ui::image_view::render_bench,
    },
    Workload {
        name: "folder-small-files",
        what: "2 folders of 20,000 files of about 400 bytes, 8 levels deep, 1% changed",
        level: 0,
        make: small_files,
        run: compare_folders,
    },
    Workload {
        name: "folder-100k",
        what: "2 folders of 100,000 files of about 400 bytes, 8 levels deep, 1% changed",
        level: 1,
        make: |d| small_files_n(d, 100_000),
        run: compare_folders,
    },
    Workload {
        name: "folder-1m",
        what: "2 folders of 1,000,000 files of about 400 bytes, 8 levels deep, 1% changed",
        level: 3,
        make: |d| small_files_n(d, 1_000_000),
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

/// `size` MB of random bytes, and the same with 64 KB put in after the first 4 MB, written a part
/// at a time.
fn binary_shifted(dir: &Path, size: usize) {
    use std::io::Write;
    std::fs::create_dir_all(dir).unwrap();
    let mut files = ["a.bin", "b.bin"].map(|n| std::fs::File::create(dir.join(n)).unwrap());
    let mut rng = Rng(29);
    let mut part = vec![0u8; MB];
    for n in 0..size {
        for chunk in part.as_chunks_mut::<8>().0 {
            *chunk = rng.next().to_le_bytes();
        }
        if n == 4 {
            files[1].write_all(&[0x5a; 64 << 10]).unwrap();
        }
        for file in &mut files {
            file.write_all(&part).unwrap();
        }
    }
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

fn image_pair(dir: &Path, w: u32, h: u32) {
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

/// The resident memory of this process in MiB, as `ps` or Windows reports it.
#[cfg(windows)]
pub fn rss_mib() -> Option<f64> {
    memory_counters().map(|m| m.WorkingSetSize as f64 / MB as f64)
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

/// The most memory this process has had resident at once, in MB, where the system says.
fn peak_mb() -> Option<f64> {
    #[cfg(target_os = "linux")]
    {
        // What `getrusage` says here also counts the process that started this one.
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let line = status.lines().find_map(|l| l.strip_prefix("VmHWM:"))?;
        let kib: f64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
        Some(kib / 1024.0)
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
        // SAFETY: usage points to writable storage for a rusage.
        let ok = unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
        // SAFETY: getrusage initializes the output on success.
        let most = (ok == 0).then(|| unsafe { usage.assume_init() }.ru_maxrss)?;
        // Bytes on macOS, KiB elsewhere.
        let unit = if cfg!(target_os = "macos") {
            1.0
        } else {
            1024.0
        };
        Some(most as f64 * unit / MB as f64)
    }
    #[cfg(windows)]
    {
        memory_counters().map(|m| m.PeakWorkingSetSize as f64 / MB as f64)
    }
}

/// What Windows says of the memory of this process.
#[cfg(windows)]
fn memory_counters() -> Option<windows_sys::Win32::System::ProcessStatus::PROCESS_MEMORY_COUNTERS> {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: a structure of numbers, for which zeros are values.
    let mut out: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    out.cb = size;
    // SAFETY: the pseudo handle of this process, and a structure of the size given to write to.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut out, size) };
    (ok != 0).then_some(out)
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

fn join_tables(dir: &Path) -> String {
    use super::table_match::{KeyColumn, TableMatch};
    let settings = TableMatch {
        header: true,
        keys: vec![KeyColumn::Name("id".into())],
        ..Default::default()
    };
    let (a, b) = (dir.join("a.csv"), dir.join("b.csv"));
    let found = super::table_join::compare([&a, &b], &settings, &DiffOptions::default());
    let (n, _) = found.unwrap().unwrap();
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

/// The files compared a part at a time, as files too large to be held are.
fn compare_parts(dir: &Path, names: [&str; 2]) -> String {
    use super::large_file::{binary, source::Source, text, Progress};
    let sources = names.map(|n| Source::open(&dir.join(n)).unwrap());
    let both = [&sources[0], &sources[1]];
    let progress = Progress::default();
    if names[0].ends_with(".txt") {
        let d = text::compare(both, &DiffOptions::default(), [None, None], &progress).unwrap();
        let kind = if d.exact { "exact" } else { "coarse" };
        return format!("{} differences, {kind}", d.significant());
    }
    let started = Instant::now();
    let d = binary::compare(both, &progress).unwrap();
    let compared = started.elapsed();
    let moves = binary::moved(both, &d, &progress).unwrap();
    format!(
        "{} ranges in {}, {} moved blocks",
        d.runs.len(),
        ms(compared),
        moves.blocks.len()
    )
}

/// [`compare_parts`] stopped at nine points of the way: how long after it was asked to.
fn cancel_parts(dir: &Path, names: [&'static str; 2]) -> String {
    use std::sync::{atomic::AtomicBool, atomic::Ordering, Arc};
    let started = Instant::now();
    compare_parts(dir, names);
    let whole = started.elapsed();
    let (mut stopped, mut finished) = (Vec::new(), 0);
    for tenth in 1..10 {
        let stop = Arc::new(AtomicBool::new(false));
        let (flag, dir) = (stop.clone(), dir.to_path_buf());
        let job = std::thread::spawn(move || {
            super::cancel::run(flag, move || compare_parts(&dir, names)).is_none()
        });
        std::thread::sleep(whole * tenth / 10);
        let asked = Instant::now();
        stop.store(true, Ordering::Relaxed);
        if job.join().unwrap() {
            stopped.push(asked.elapsed());
        } else {
            finished += 1;
        }
    }
    stopped.sort();
    let worst = stopped.last().copied().unwrap_or_default();
    let median = stopped.get(stopped.len() / 2).copied().unwrap_or_default();
    format!(
        "whole {}; stopped and freed in {} median, {} at worst; {finished} of 9 finished first",
        ms(whole),
        ms(median),
        ms(worst)
    )
}

fn diff_images(dir: &Path) -> String {
    let load = |n| super::image_open::open(&dir.join(n)).unwrap();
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
        timed(|| merge_session::verify(0, &doc.lines, &bytes, &text, Some(&base), &sources, None));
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
    let (checked, _, blockers) = timed(|| {
        merge_session::blockers_for(1, &doc.lines, &doc.text(), Some(&draft), &sources, None)
    });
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
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let items = std::thread::scope(|s| {
        let progress = &progress;
        // Takes and keeps what there is to show while it runs, as the folder view does.
        let view = s.spawn(move || {
            let (mut first, mut rows) = (None, Vec::new());
            loop {
                // Ends with the scan: a sleep would add up to its whole length to the time.
                let wait = Duration::from_millis(if first.is_none() { 2 } else { 50 });
                let last = !matches!(
                    stopped.recv_timeout(wait),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                );
                let updates = progress.take_updates();
                if !updates.is_empty() {
                    first.get_or_insert_with(|| started.elapsed());
                }
                rows.extend(updates.items);
                for result in updates.results {
                    result.apply(&mut rows);
                }
                if last {
                    return (first, rows.len());
                }
            }
        });
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::parse_mask("*.*"),
            fopts: &FolderOptions::default(),
            dopts: &DiffOptions::default(),
            progress,
        }
        .run();
        drop(stop);
        (items, view.join().unwrap())
    });
    let (items, (first, shown)) = items;
    assert_eq!(items.len(), shown);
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

/// Where the inputs of a workload are. Spotlight on macOS leaves a folder of such a name alone, and
/// would otherwise read millions of files while the next workloads are measured.
fn data_dir(w: &Workload) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/bench-data.noindex")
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
    // Only an uncounted run looks at its folder for temporary files, as looking takes time too.
    let named = env("OXIDEMERGE_BENCH_TEMP").map(|dir| {
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let watch = std::thread::spawn(move || {
            let mut most = 0;
            loop {
                most = tree_size(Path::new(&dir)).1.max(most);
                let wait = stopped.recv_timeout(Duration::from_millis(20));
                if !matches!(wait, Err(std::sync::mpsc::RecvTimeoutError::Timeout)) {
                    return most;
                }
            }
        });
        (stop, watch)
    });
    let cpu = process_cpu_ms();
    let started = Instant::now();
    let detail = (w.run)(&data_dir(w));
    let secs = started.elapsed().as_secs_f64();
    let named = named.map_or(0, |(stop, watch)| {
        drop(stop);
        watch.join().unwrap()
    });
    let unnamed = super::large_file::spill::MOST.load(std::sync::atomic::Ordering::Relaxed);
    let temporary = (named + unnamed) as f64 / MB as f64;
    // The processor time of the workload alone, every thread it ran: not the test harness's.
    let cpu = match (cpu, process_cpu_ms()) {
        (Some(before), Some(after)) => format!("{:.4}", (after - before) / 1000.0),
        _ => "-".into(),
    };
    let peak = peak_mb().map_or("-".into(), |mb| format!("{mb:.1}"));
    println!("BENCH {secs:.4} {cpu} {temporary:.1} {peak} {detail}");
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
    /// The most that its temporary files took at once.
    temporary_mb: f64,
    /// What the last run reported.
    detail: String,
    /// The time and report of every measured run, in order.
    each: Vec<(f64, String)>,
}

/// What one process measured and reported.
struct Run {
    secs: f64,
    cpu: Option<f64>,
    peak_mb: Option<f64>,
    temporary_mb: f64,
    detail: String,
}

/// Runs `w` in a process of its own. An uncounted run also watches how much its temporary files
/// take; the caller discards the rest of it.
fn run_once(w: &Workload, counted: bool) -> Run {
    let exe = std::env::current_exe().unwrap();
    let args = [
        "core::bench::workload",
        "--exact",
        "--ignored",
        "--nocapture",
    ];
    let mut cmd = Command::new(&exe);
    cmd.args(args).env("OXIDEMERGE_BENCH_RUN", w.name);
    let temp = tempfile::tempdir_in(data_dir(w)).unwrap();
    if !counted {
        for name in ["TMPDIR", "TMP", "TEMP", "OXIDEMERGE_BENCH_TEMP"] {
            cmd.env(name, temp.path());
        }
    }
    let out = cmd.output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let line = stdout
        .lines()
        .find_map(|l| Some(l.split_once("BENCH ")?.1))
        .unwrap_or_else(|| panic!("{}: no result\n{stdout}\n{stderr}", w.name));
    let (secs, rest) = line.split_once(' ').unwrap();
    let (cpu, rest) = rest.split_once(' ').unwrap_or((rest, ""));
    let (temporary, rest) = rest.split_once(' ').unwrap_or((rest, ""));
    let (peak, rest) = rest.split_once(' ').unwrap_or((rest, ""));
    Run {
        secs: secs.parse().unwrap(),
        cpu: cpu.parse().ok(),
        peak_mb: peak.parse().ok(),
        temporary_mb: temporary.parse().unwrap(),
        detail: rest.to_string(),
    }
}

fn measure(w: &Workload, runs: usize, warmup: usize) -> Measured {
    let mut temporary = 0.0_f64;
    for _ in 0..warmup {
        temporary = temporary.max(run_once(w, false).temporary_mb);
    }
    let mut times = Vec::with_capacity(runs);
    let mut cpus = Vec::with_capacity(runs);
    let (mut peak, mut detail) = (None::<f64>, String::new());
    let mut each = Vec::with_capacity(runs);
    for _ in 0..runs.max(1) {
        let run = run_once(w, true);
        times.push(run.secs);
        cpus.extend(run.cpu);
        each.push((run.secs, run.detail.clone()));
        detail = run.detail;
        temporary = temporary.max(run.temporary_mb);
        if let Some(mb) = run.peak_mb {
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
        temporary_mb: temporary,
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

/// One line of a baseline: a workload, its seconds, and its peak memory in MB, which files saved
/// before 2026-12-22 do not have.
type Sample<'a> = (&'a str, f64, Option<f64>);

/// The sample of a line, or nothing when the line is a header note or blank.
fn baseline_sample(line: &str) -> Option<Sample<'_>> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let mut words = line.split_whitespace();
    let name = words.next()?;
    let secs = words.next()?.parse().ok()?;
    Some((name, secs, words.next().and_then(|mb| mb.parse().ok())))
}

/// What of `now` is worse than `before` allows: slower by more than `tolerance` times, or with
/// more than 1.25 times the memory. Short and small workloads vary too much to tell.
fn worse(before: Sample, now: Sample, tolerance: f64) -> Vec<String> {
    let mut out = Vec::new();
    if before.1 >= 0.05 && now.1 > before.1 * tolerance {
        out.push(format!("{}: {:.3} s -> {:.3} s", before.0, before.1, now.1));
    }
    if let (Some(was), Some(is)) = (before.2, now.2) {
        if was >= 100.0 && is > was * 1.25 {
            out.push(format!("{}: {was:.0} MB -> {is:.0} MB", before.0));
        }
    }
    out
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

fn format_baseline(h: &BaselineHeader, rows: &[Sample]) -> String {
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
    for (name, secs, peak) in rows {
        let peak = peak.map_or(String::new(), |mb| format!(" {mb:.0}"));
        let _ = writeln!(out, "{name} {secs:.4}{peak}");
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
        "| Workload | Input | Time (median, min–max) | CPU time (cores) | Peak memory | Temporary files | Result |\n",
    );
    md.push_str("| --- | --- | ---: | ---: | ---: | ---: | --- |\n");
    for m in &results {
        let peak = m.peak_mb.map_or("-".into(), |mb| format!("{mb:.0} MB"));
        let _ = writeln!(
            md,
            "| {} | {} | {} | {} | {peak} | {:.1} MB | {} |",
            m.name,
            m.what,
            format_time(m, runs),
            format_cpu(m),
            m.temporary_mb,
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
        let mut found = Vec::new();
        for before in baseline.lines().filter_map(baseline_sample) {
            if let Some(m) = results.iter().find(|m| m.name == before.0) {
                found.extend(worse(before, (m.name, m.seconds, m.peak_mb), tolerance));
            }
        }
        assert!(
            found.is_empty(),
            "slower than {path} by more than {tolerance}x, or more memory than 1.25x:\n{}",
            found.join("\n")
        );
    }
    let over: Vec<String> = BUDGETS
        .iter()
        .filter_map(|(name, most)| {
            let peak = results.iter().find(|m| m.name == *name)?.peak_mb?;
            (peak > *most).then(|| format!("{name}: {peak:.0} MB of {most:.0} MB"))
        })
        .collect();
    assert!(over.is_empty(), "too much memory:\n{}", over.join("\n"));
    if let Some(path) = env("OXIDEMERGE_BENCH_SAVE") {
        let rows: Vec<Sample> = results
            .iter()
            .map(|m| (m.name, m.seconds, m.peak_mb))
            .collect();
        let text = format_baseline(&baseline_header(&path, runs, warmup), &rows);
        std::fs::write(path, text).unwrap();
    }
}

#[cfg(test)]
mod baseline_file {
    use super::{baseline_sample, format_baseline, worse, BaselineHeader};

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
        let rows = [("text-10mb", 0.0926, Some(71.4)), ("text-1gb", 5.0, None)];
        let text = format_baseline(&header(), &rows);
        assert_eq!(
            text,
            "\
# OxideMerge compare-engine baseline: 12th Gen Intel Core i9-12900KF, windows x86_64, 24 threads, 32 GB memory, release-size, 2026-12-11.
# OxideMerge 0.9.12 (commit 366dac5, dirty; rustc 1.100.1; LARGE=0, RUNS=5, WARMUP=1).
# Compare: make bench BASELINE=docs/bench-baseline-windows.txt
# That reads this file and does not rewrite it. To replace it: make bench SAVE=docs/bench-baseline-windows.txt
text-10mb 0.0926 71
text-1gb 5.0000
"
        );
        let timings: Vec<_> = text.lines().filter_map(baseline_sample).collect();
        let read = [("text-10mb", 0.0926, Some(71.0)), ("text-1gb", 5.0, None)];
        assert_eq!(timings, read);
    }

    #[test]
    fn a_baseline_limits_time_and_memory() {
        let before = ("w", 1.0, Some(200.0));
        assert!(worse(before, ("w", 1.4, Some(249.0)), 1.5).is_empty());
        assert_eq!(
            worse(before, ("w", 1.6, Some(251.0)), 1.5),
            ["w: 1.000 s -> 1.600 s", "w: 200 MB -> 251 MB"]
        );
        // Files saved earlier have no memory, and Windows has none to tell.
        assert!(worse(("w", 1.0, None), ("w", 1.0, Some(900.0)), 1.5).is_empty());
        assert!(worse(before, ("w", 1.0, None), 1.5).is_empty());
        // Too short and too small to tell.
        assert!(worse(("w", 0.04, Some(90.0)), ("w", 0.4, Some(400.0)), 1.5).is_empty());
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
