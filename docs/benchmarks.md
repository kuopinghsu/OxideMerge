# Benchmarks

The numbers below are the default compare-engine runs (`LARGE=0`) saved from the benchmark
test. Each figure is the median of five measured runs after one warmup run. Each run is a
process of its own, and the inputs are already in the file cache. The build is `release-size`,
the profile the packages use. These files record times only.

- [Windows](bench-baseline-windows.txt)
- [Linux](bench-baseline-linux.txt)
- [macOS](bench-baseline-macos.txt)

## Machines

| | Windows | Linux | macOS |
| --- | --- | --- | --- |
| Machine | 12th Gen Intel Core i9-12900KF, 24 threads, 32 GB | aarch64, CPU model unrecorded, 12 threads, 11 GB | Apple M5 Max, 18 threads, 64 GB |
| When | 2026-12-13 | 2026-12-13 | 2026-12-13 |
| Build | OxideMerge 0.9.13 at `7b12d7d`; rustc 1.100.1 | OxideMerge 0.9.13 at `7b12d7d`; rustc 1.100.1 | OxideMerge 0.9.13 at `033779b`, dirty tree; rustc 1.100.1 |

Windows is a 12th Gen Intel Core i9-12900KF. The Linux file records an unknown CPU, aarch64,
12 threads and 11 GB. macOS is an Apple M5 Max. Windows and Linux are commit `7b12d7d`. macOS
is `033779b`, and that tree had uncommitted changes. Compare a later run with the file from
the same machine. The chart and table below put the three saved runs next to each other.

## Comparison

![Grouped bars of median seconds for workloads of 0.1 s or more, Windows in blue, Linux in vermilion, macOS in green](images/bench-baseline-comparison.svg)

The chart is every workload that took at least 0.1 s on one machine, longest first. Shorter
workloads are in the table, on the same scale they would be a sliver. The table is every line
in the three files, in file order. *Slowest / fastest* divides the slower median by the faster
one. The time gate below ignores a workload that was under 50 ms in the baseline, so a large
ratio on a few-millisecond row is outside that check.

On binary and image workloads, the M5 Max run is fastest, tied with Linux on
binary-moved-firmware, and the i9-12900KF run is the slowest. On the text, table, XML, and
merge workloads Linux is fastest, except text-repeated, text-view-10mb, and table-10k-position,
where macOS is fastest. Windows is the slowest on every one of those workloads. Among workloads of 0.1 s or more, the
widest gaps are folder-small-files (0.1363 s on Linux, 0.3768 s on macOS) and sync-preview-20k
(0.2318 s and 0.6286 s).

sync-preview-20k, folder-small-files, and folder-navigation-20k are fastest on Linux.
sync-preview-20k is 0.2318 s there, 0.5248 s on macOS, and 0.6286 s on Windows.
folder-small-files and folder-navigation-20k are slowest on macOS (0.3768 s and 0.4114 s).
folder-large-files, twenty 8 MB files, is fastest on macOS (0.0077 s). folder-mixed is fastest
on Windows (0.0441 s).

text-view-10mb sleeps 250 ms after the frames to sample idle CPU, on every machine. That sleep
is part of the median.

| Workload | Windows (s) | Linux (s) | macOS (s) | Fastest | Slowest / fastest |
| --- | ---: | ---: | ---: | --- | ---: |
| text-10mb | 0.0586 | 0.0414 | 0.0475 | Linux | 1.42 |
| text-repeated | 0.0240 | 0.0167 | 0.0162 | macOS | 1.48 |
| text-view-10mb | 0.5916 | 0.5498 | 0.4716 | macOS | 1.25 |
| table-10k | 0.0121 | 0.0072 | 0.0075 | Linux | 1.68 |
| table-10k-position | 0.0124 | 0.0081 | 0.0079 | macOS | 1.57 |
| table-100k | 0.1738 | 0.0983 | 0.1079 | Linux | 1.77 |
| table-100k-position | 0.1958 | 0.1143 | 0.1215 | Linux | 1.71 |
| table-cancel-1m | 0.4322 | 0.2298 | 0.3327 | Linux | 1.88 |
| xml-tree-12k | 0.1500 | 0.0885 | 0.1008 | Linux | 1.69 |
| xml-tree-12k-keyed | 0.1702 | 0.1026 | 0.1178 | Linux | 1.66 |
| xml-tree-view-12k | 0.4799 | 0.3229 | 0.3325 | Linux | 1.49 |
| xml-semantic-12k | 0.1077 | 0.0902 | 0.1051 | Linux | 1.19 |
| merge3-10mb | 0.1726 | 0.1286 | 0.1467 | Linux | 1.34 |
| binary-10mb | 0.0061 | 0.0026 | 0.0021 | macOS | 2.90 |
| binary-moved-unrelated | 0.0421 | 0.0336 | 0.0289 | macOS | 1.46 |
| binary-moved-swap | 0.0129 | 0.0102 | 0.0085 | macOS | 1.52 |
| binary-moved-large | 0.1804 | 0.1369 | 0.1256 | macOS | 1.44 |
| binary-moved-short-shift | 0.0071 | 0.0055 | 0.0047 | macOS | 1.51 |
| binary-moved-wide-shift | 0.0024 | 0.0017 | 0.0016 | macOS | 1.50 |
| binary-moved-firmware | 0.0011 | 0.0008 | 0.0008 | Linux, macOS | 1.38 |
| image-4k | 0.1149 | 0.0825 | 0.0787 | macOS | 1.46 |
| folder-small-files | 0.2999 | 0.1363 | 0.3768 | Linux | 2.76 |
| sync-preview-20k | 0.6286 | 0.2318 | 0.5248 | Linux | 2.71 |
| folder-navigation-20k | 0.3329 | 0.1840 | 0.4114 | Linux | 2.24 |
| folder-large-files | 0.0241 | 0.0095 | 0.0077 | macOS | 3.13 |
| folder-mixed | 0.0441 | 0.0594 | 0.0683 | Windows | 1.55 |

## Time gate

A release candidate on the same machine passes the time gate when every workload that took at
least 50 ms in that machine's baseline is at most 1.25 times as slow. The harness default for
`OXIDEMERGE_BENCH_TOLERANCE` is 1.5, so set it to 1.25 for that check. A comparison reads the
file and leaves it unchanged.

```sh
make bench BASELINE=docs/bench-baseline-windows.txt
make bench BASELINE=docs/bench-baseline-linux.txt
make bench BASELINE=docs/bench-baseline-macos.txt
```

`OXIDEMERGE_BENCH_LARGE` still runs the 100 MB and larger inputs, cancel of a large text open,
a 1 GB binary compare, and a sync of 2 GB files. Those runs are separate from the three files
on this page.

## Running the benchmarks

Run them on an idle machine, from the repository:

```sh
make bench              # release-size, the profile the packages use
make bench-quick        # --release, faster to build for a local check
make bench LARGE=1 ONLY=text RUNS=5
make bench SAVE=docs/bench-baseline-linux.txt
make bench BASELINE=docs/bench-baseline-linux.txt
make bench RUNS=3 WARMUP=0
```

`make bench-quick` uses `--release`. That profile reuses the previous compile and splits the
crate into 256 codegen units. The saved runs above use `release-size`: one codegen unit and
fat LTO.

`SAVE` replaces the file, after the comparison when both are set, and only when the comparison
passes. A line that starts with `#` is a note. Pass both to compare first and write only when
the run stays within the limit.

Or call the script or cargo test directly:

```sh
bash scripts/bench-baseline.sh
bash scripts/bench-baseline.sh --quick --large 1
cargo test --release --locked --bin oxidemerge bench -- --ignored --nocapture --test-threads 1
```

`make bench` runs each workload once to warm the file cache, then five times, and reports the
median with the fastest and slowest run. `cargo test` without the variables uses three measured
runs and no warmup. Results go to `target/bench/results.md`. The script also copies a stamped
`results-*.md` and `host-*.txt` under `target/bench/`.

The inputs are written once into `target/bench-data`: about 1 GB on disk, 1.3 GB with
`OXIDEMERGE_BENCH_LARGE=1`, and about 14 GB with `=2` (the five 2 GB files of sync-apply-large,
which also needs about 10 GB free while it runs). `=3` adds the 500 MB and 1 GB text pairs.

| Variable | Effect |
| --- | --- |
| `OXIDEMERGE_BENCH_LARGE=1` | Adds the 100 MB text and binary compares. `=2` also a 1 GB binary compare and the sync of 2 GB files. `=3` also the 500 MB and 1 GB text inputs |
| `OXIDEMERGE_BENCH_ONLY=text,folder` | Runs workloads whose names contain one of these |
| `OXIDEMERGE_BENCH_RUNS=5` | Measured runs. The harness default is 3; `make bench` passes 5 |
| `OXIDEMERGE_BENCH_WARMUP=1` | Uncounted runs before the measured ones. `make bench` passes 1; the harness default is 0 |
| `OXIDEMERGE_BENCH_SAVE=base.txt` | Writes a baseline. `make bench SAVE=path` sets it |
| `OXIDEMERGE_BENCH_BASELINE=base.txt` | Compares and does not write. `make bench BASELINE=path` sets it |
| `OXIDEMERGE_BENCH_TOLERANCE=1.25` | Fail when a workload of at least 50 ms is slower than this multiple. Default 1.5 |
| `OXIDEMERGE_BENCH_PROFILE=file.log` | Records line lengths, capacities, and resident memory at each stage. Leave it off for timing |

On WSL, run a pass again if the virtual machine has been sitting idle: the page cache can be
dropped, and the first runs then read from the virtual disk. On Windows, peak memory is absent
(`ps` and `/usr/bin/time` are how the other hosts sample it). Build from PowerShell, whose
Perl can build OpenSSL for libssh2, and keep `CARGO_TARGET_DIR` short.

To compare two commits, build both as release test executables first (for example from a
`git worktree`), then run them one after the other on the same inputs.

In CI, start the workflow by hand with *Run benchmarks* checked. The results are kept as
artifacts. Hosted runners vary too much for a fixed limit, so CI reports the numbers and does
not fail on them.

Remote folder and FTP timings are separate ignored tests, `bench_remote_folder_compare` and
`bench_ftp_folder_fetch`. They are outside the three baseline files. Name the server folder,
the local copy, and the password for the first; `OXIDEMERGE_BENCH_DELAY_MS` sets the per-command
delay for the second (default 2).

## Workloads

The names in the table, as the harness builds them:

- **text-10mb**: two text files of 10 MB, one line in 20 changed.
- **text-repeated**: 300,000 equal lines with 300 inserted.
- **text-view-10mb**: those 10 MB files opened in the text view, off screen: load, compare,
  first frame, a scrolled frame, a step, then a 250 ms idle-CPU sample. The baseline stores
  the whole of that.
- **table-10k**, **table-100k**: CSV tables of 10,000 or 100,000 records, matched by key, 1%
  changed. The **-position** workloads compare the same tables row by row.
- **table-cancel-1m**: 1,000,000 records matched on another thread and stopped half way.
- **xml-tree-12k**: two XML files of 12,000 elements, 1% changed, 0.5% inserted and removed,
  aligned as the Tree view does. **-keyed** pairs them by `item@id`. **-view** draws that
  comparison: first rows, scrolling, folding, and stepping. **xml-semantic-12k** compares the
  same files path by path.
- **merge3-10mb**: three 10 MB text files, compared and merged.
- **binary-10mb**: two binary files of 10 MB, 100 bytes changed.
- **binary-moved-unrelated**: three unrelated 5 MiB panes. **swap**: two 4 MiB files with two
  swapped 64 KiB blocks. **large**: two 64 MiB files with two swapped 1 MiB blocks.
  **short-shift**, **wide-shift**, and **firmware**: a short shifted run, a wide shifted tail,
  and mixed firmware edits.
- **image-4k**: two 3840 × 2160 PNG images, 1% of the pixels changed.
- **folder-small-files**: 20,000 small files. **folder-large-files**: 20 files of 8 MB.
  **folder-mixed**: 2,000 files of mixed sizes. **folder-navigation-20k**: step through the
  small-file tree. **sync-preview-20k**: a mirror plan for that tree.
- **folder-stats-scan-20k**: the small-file tree compared with the scan measuring every
  changed file. **folder-stats-hidden-20k**, **-visible-20k** and **-all-20k** open it in the
  folder view with the Changes column hidden, shown with the default Visible policy, or shown
  with every changed file requested, and draw frames until the statistics work is done. See
  [Folder change statistics](#folder-change-statistics).

`OXIDEMERGE_BENCH_LARGE=1` adds text-100mb, text-view-100mb, text-cancel-100mb,
binary-100mb, folder-small-files-100k (100,000 small files, level one), and the three
folder-stats workloads on that tree. `=2` adds binary-1gb and sync-apply-large. `=3` adds the 500 MB and 1 GB text
compares, their views, and text-cancel-500mb.

## Folder change statistics

The Changes column of the folder list, measured on the macOS machine above (Apple M5 Max) on
2026-12-20. The build is `--release` (`make bench-quick`), the working tree on top of
`ecd7c9b`, rustc 1.100.1. Each figure is the median of five runs after one warmup. HEAD is
`ecd7c9b` built from a clean extract, with its runs alternating with the working tree's. The
first round, run straight after the test suite, varied by up to 25% and is left out.

```sh
make bench-quick ONLY=folder-stats
make bench-quick ONLY=folder-stats LARGE=1   # adds the 100,000-file workloads
make bench-quick ONLY=folder-small-files,folder-navigation,folder-mixed
```

**20,000 small files** (220 changed, 198 on one side only). Two rounds:

| Workload | Working tree | HEAD `ecd7c9b` | Peak RSS (tree / HEAD) |
| --- | ---: | ---: | ---: |
| folder-small-files (scan, no statistics) | 0.372 s, 0.372 s | 0.412 s, 0.414 s | 47–48 MB / 48–50 MB |
| folder-mixed | 0.052 s, 0.051 s | 0.053 s, 0.054 s | 32–37 MB / 33–35 MB |
| folder-navigation-20k: scan and view | 0.402 s, 0.395 s | 0.445 s, 0.444 s | 60–61 MB / 52 MB |
| folder-navigation-20k: a step | 0.11 ms, 0.10 ms | 0.15 ms, 0.15 ms | |
| folder-stats-scan-20k (scan measures) | 0.374 s, 0.369 s | | 52–53 MB |
| folder-stats-hidden-20k | 0.379 s, 0.374 s | | 60–61 MB |
| folder-stats-visible-20k | 0.411 s, 0.404 s | | 64–65 MB |
| folder-stats-all-20k | 0.402 s, 0.400 s | | 61–64 MB |

| 20,000 files, column shown | Visible policy | Every changed file |
| --- | ---: | ---: |
| 220 changed files measured in | 29 ms, 28 ms | 23 ms, 23 ms |
| Frames while measuring: count, median, p95 | 14, 0.88 / 0.73 ms, 1.19 / 1.03 ms | 14, 0.22 / 0.24 ms, 1.66 / 0.80 ms |
| Frames after: median, p95 | 0.11 ms, 0.39 / 0.15 ms | 0.11 / 0.10 ms, 0.12 / 0.11 ms |

**100,000 small files** (1,015 changed, 995 on one side only). HEAD has no workload of this
size. Hidden and every-changed-file alternated, three rounds of three runs; the Visible row is
one round of five:

| 100,000 files | Comparison | Measuring | Frames while measuring | Frames after | Peak RSS |
| --- | ---: | ---: | --- | --- | ---: |
| folder-small-files-100k | 1.68 s | | | | 176 MB |
| Column hidden | 1.97–2.02 s | | | 0.10 ms, p95 0.15–0.21 ms | 218–220 MB |
| Column shown, Visible | 2.02 s | 238 ms | 71, median 1.80 ms, p95 4.25 ms | 0.11 ms, p95 0.12 ms | 244 MB |
| Column shown, every changed file | 1.98–2.05 s | 106–131 ms | 64–78, median 0.25–0.27 ms, p95 0.30–0.61 ms | 0.11 ms, p95 0.13–0.14 ms | 225–240 MB |

What the runs show:

- **Column hidden:** the comparison does no statistics work. folder-small-files ran faster
  than HEAD in these rounds. In an earlier set of alternating rounds the same day, the working
  tree was 5% slower, so read both as within this machine's variation between builds: no
  regression found against the 5% aim.
- **Column shown:** at 20,000 files the comparison takes the same time as with the column
  hidden. At 100,000 files, alternated, the two are within 2% of each other. The scan
  measures what it has already read and records an exact zero for files it found equal. Other
  changed files are measured afterwards in bounded batches, off the drawing thread.
- **Frames:** a frame stays under 2 ms at the median and 4.3 ms at p95 while 100,000 rows are
  measured, and back to 0.1 ms once done. The Visible policy costs more a frame than measuring
  every changed file: a folder row's total needs its files, so each frame walks the visible
  folders' files for the next ones to measure. Results are taken into the list at most four
  times a second.
- **Memory:** the folder view uses about 8–9 MB more than HEAD at 20,000 files with the column
  shown, because it keeps one compact summary per measured file, equal files included. Each
  summary carries its provenance: 24 bytes for the method, options digest, source digest and
  origin.
- **Navigation:** stepping from file to file is faster than at HEAD, 0.10–0.11 ms against
  0.15 ms, because a step reorders the list without recounting it.

Not measured here: a few very large files, several folder tabs measuring at once (the four
workers are shared app-wide), CPU time and the request queue's length. Windows and Linux are
below.

### Windows and Linux

The same workloads on 2026-12-20, in two virtual machines on the macOS machine above, each
given 4 cores and 8 GB and run one at a time with the Mac otherwise idle: Ubuntu 26.04.1 LTS
(kernel 7.0.0-48) and Windows 11 Pro (build 26300), both native arm64 builds by rustc 1.100.1,
`--release`. Each figure is the median of five runs after one warmup. HEAD `ecd7c9b` is a clean
extract built in its own target folder, its runs alternating with the working tree's. The
working tree's figures that read as one value per round come from two rounds.

The Windows machine's file system is far slower than a native one, so its figures compare
the two builds with each other, not Windows with the other systems. Windows performance is
still to be measured on native hardware.

Build HEAD apart: in one target folder, both builds give the test binary the same name, and
cargo can keep the one built last and run it for both.

Peak memory comes from `/usr/bin/time`, which Windows does not have. On Linux it is about
twice the macOS figure for the same workload, HEAD included, so compare it within one system.

**20,000 small files**, as above:

| Workload | Linux, working tree | Linux, HEAD | Windows, working tree | Windows, HEAD |
| --- | ---: | ---: | ---: | ---: |
| folder-small-files (scan, no statistics) | 0.064 s, 0.072 s | 0.069 s, 0.073 s | 0.953 s, 1.034 s | 1.107 s, 1.227 s |
| folder-mixed | 0.056 s, 0.056 s | 0.054 s, 0.055 s | 0.123 s, 0.174 s | 0.167 s, 0.199 s |
| folder-navigation-20k: scan and view | 0.091 s, 0.092 s | 0.103 s, 0.107 s | 0.941 s, 0.998 s | 1.205 s, 1.320 s |
| folder-navigation-20k: a step | 0.10 ms, 0.10 ms | 0.16 ms, 0.15 ms | 0.10 ms, 0.11 ms | 0.16 ms, 0.16 ms |
| folder-stats-scan-20k (scan measures) | 0.076 s, 0.075 s | | 1.178 s, 0.948 s | |
| folder-stats-hidden-20k | 0.078 s, 0.081 s | | 0.926 s, 0.939 s | |
| folder-stats-visible-20k | 0.118 s, 0.106 s | | 1.245 s, 1.056 s | |
| folder-stats-all-20k | 0.101 s, 0.101 s | | 1.262 s, 1.048 s | |

Linux peak memory, working tree / HEAD: folder-small-files 105–107 / 106–108 MB, folder-mixed
93–95 / 87–91 MB, folder-navigation-20k 121–123 / 107–119 MB; the statistics workloads
108–130 MB.

| 20,000 files, column shown | Linux, Visible | Linux, every changed file | Windows, Visible | Windows, every changed file |
| --- | ---: | ---: | ---: | ---: |
| 220 changed files measured in | 27 ms, 27 ms | 23 ms, 22 ms | 61 ms, 60 ms | 112 ms, 50 ms |
| Frames while measuring: count, median, p95 | 14, 0.80 / 0.70 ms, 1.13 / 0.90 ms | 14, 0.23 ms, 0.84 / 0.75 ms | 29 / 28, 0.29 / 0.67 ms, 1.19 / 1.48 ms | 28 / 25, 0.54 / 0.49 ms, 1.53 / 1.31 ms |
| Frames after: median, p95 | 0.11 ms, 0.12 ms | 0.11 ms, 0.12 ms | 0.13 / 0.12 ms, 0.21 / 0.15 ms | 0.13 ms, 0.19 / 0.14 ms |

**100,000 small files**, Linux only. The inputs were made first, then Hidden and
every-changed-file alternated, three rounds of three runs; Visible and folder-small-files-100k
are one round of five. Comparison is the time to the end of the scan:

| 100,000 files, Linux | Comparison | Measuring | Frames while measuring | Frames after | Peak RSS |
| --- | ---: | ---: | --- | --- | ---: |
| folder-small-files-100k | 0.47 s | | | | 265 MB |
| Column hidden | 0.33–0.37 s | | | 0.09–0.10 ms, p95 0.14–0.16 ms | 305–321 MB |
| Column shown, Visible | 0.38 s | 228 ms | 64, median 1.83 ms, p95 3.91 ms | 0.11 ms, p95 0.14 ms | 318 MB |
| Column shown, every changed file | 0.35–0.37 s | 106–108 ms | 64, median 0.24 ms, p95 0.30 ms | 0.11–0.12 ms, p95 0.14–0.15 ms | 304–330 MB |

What the runs show:

- **Column hidden:** no regression against HEAD on either system. On Linux the two are within
  the runs' variation; on Windows the working tree was faster in both rounds, whichever ran
  first, though Windows varies more between runs (see below).
- **Column shown:** the scan takes as long as with the column hidden on both systems: on Linux
  72–87 ms at 20,000 files and 0.33–0.38 s at 100,000. Measuring the changed files afterwards
  adds 22–27 ms at 20,000 files on Linux and 50–112 ms on Windows.
- **Frames:** on Linux, as on macOS, a frame stays under 2 ms at the median and 4 ms at p95
  while 100,000 rows are measured, and the Visible policy costs more a frame than measuring
  every changed file. On Windows at 20,000 files, frames while measuring stay under 0.7 ms at
  the median and 1.6 ms at p95, with neither policy clearly costlier.
- **Memory:** on Linux, folder-navigation-20k peaks 2–16 MB above HEAD's.
- **Navigation:** a step takes 0.10–0.11 ms against HEAD's 0.15–0.16 ms on both, as on macOS.

Two things in the virtual machines are not OxideMerge's:

- **The page cache.** Each 100,000-file workload has its own copy of the input, 803 MB on
  disk, and the 8 GB machine does not keep all of them cached. In the first rounds, Visible's
  copy kept being evicted: its scan read the virtual disk and took 2.0–2.1 s against 0.35 s.
  Swapping the names of Visible's and Hidden's input folders, whose files are the same, moved
  the 2.5 s to Hidden, and the table gives Visible's run with its copy cached.
- **Windows Defender.** Real-time protection is on and scans files as they are opened. At
  20,000 files Windows was 10–15 times slower than Linux on the same host at folder-small-files
  and folder-navigation-20k, and its runs spread more. At 100,000 files `MsMpEng` used about
  two of the four cores while the comparison used a fifth of one: single runs took 6.5–116 s,
  and the round was stopped. Windows at that size is left to native hardware.

## Folder change statistics aggregation

The in-memory directory aggregation benchmark isolates the bottom-up content-magnitude
calculation from file reads, comparison, rendering and background task scheduling. Run it with:

```sh
cargo test --offline folder_statistics_benchmark_large_tree -- --ignored --nocapture
```

The macOS debug build measured on 2026-12-19 (ten samples, working tree) produced:

| Files | Median | Max | Aggregate arrays |
| ---: | ---: | ---: | ---: |
| 10,000 | 1.179 ms | 1.254 ms | 1,292,928 bytes |
| 100,000 | 12.830 ms | 13.283 ms | 12,928,128 bytes |

Array bytes include the intermediate and result arrays, not process RSS or the file listing.
These results are not a scan regression gate or a measurement of interactive latency.
