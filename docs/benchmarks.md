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
| Machine | 12th Gen Intel Core i9-12900KF, 24 threads, 32 GB | Ubuntu 26.04 aarch64 in QEMU on this Apple M5 Max, 12 threads, 11 GB | Apple M5 Max, 18 threads, 64 GB |
| When | 2026-12-11 | 2026-12-12 | 2026-12-12 |
| Build | OxideMerge 0.9.12 at `366dac5`, dirty tree; rustc 1.100.1 | OxideMerge 0.9.12 at `678b648`, dirty tree; rustc 1.100.1 | OxideMerge 0.9.12 at `1bde91a`, dirty tree; rustc 1.100.1 |

Linux and macOS are this Apple M5 Max. Linux is Ubuntu 26.04 in a QEMU virtual machine on it,
given 12 threads and 11 GB. Windows is a separate PC. The commits differ, and each tree had
uncommitted changes. Compare a later run with the file from the same machine. The chart and
table below put the three saved runs next to each other.

## Comparison

![Grouped bars of median seconds for workloads of 0.1 s or more, Windows in blue, Linux in vermilion, macOS in green](images/bench-baseline-comparison.svg)

The chart is every workload that took at least 0.1 s on one machine, longest first. Shorter
workloads are in the table, on the same scale they would be a sliver. The table is every line
in the three files, in file order. *Slowest / fastest* divides the slower median by the faster
one. The time gate below ignores a workload that was under 50 ms in the baseline, so a large
ratio on a few-millisecond row is outside that check.

On the text, merge, table, XML, binary, and image workloads, the M5 Max run is fastest or tied
for fastest, and the i9-12900KF run is the slowest. Among workloads of 0.1 s or more, the widest
of those gaps are table-100k (0.1094 s on macOS, 0.2794 s on Windows) and table-cancel-1m
(0.3707 s and 0.9296 s).

sync-preview-20k, folder-small-files, folder-navigation-20k, and folder-mixed are fastest on
Linux. sync-preview-20k is 0.6292 s there, 1.2781 s on macOS, and 1.5539 s on Windows.
folder-small-files and folder-navigation-20k are slowest on macOS (0.3921 s and 0.4357 s).
folder-large-files, twenty 8 MB files, is fastest on macOS (0.0080 s).

text-view-10mb sleeps 250 ms after the frames to sample idle CPU, on every machine. That sleep
is part of the median.

| Workload | Windows (s) | Linux (s) | macOS (s) | Fastest | Slowest / fastest |
| --- | ---: | ---: | ---: | --- | ---: |
| text-10mb | 0.0922 | 0.0636 | 0.0469 | macOS | 1.97 |
| text-repeated | 0.0411 | 0.0327 | 0.0162 | macOS | 2.54 |
| text-view-10mb | 0.7120 | 0.5978 | 0.4763 | macOS | 1.49 |
| table-10k | 0.0195 | 0.0127 | 0.0075 | macOS | 2.60 |
| table-10k-position | 0.0246 | 0.0159 | 0.0110 | macOS | 2.24 |
| table-100k | 0.2794 | 0.1859 | 0.1094 | macOS | 2.55 |
| table-100k-position | 0.3486 | 0.2047 | 0.1534 | macOS | 2.27 |
| table-cancel-1m | 0.9296 | 0.6329 | 0.3707 | macOS | 2.51 |
| xml-tree-12k | 0.2331 | 0.1187 | 0.1024 | macOS | 2.28 |
| xml-tree-12k-keyed | 0.2636 | 0.1387 | 0.1176 | macOS | 2.24 |
| xml-tree-view-12k | 0.6300 | 0.3817 | 0.3376 | macOS | 1.87 |
| xml-semantic-12k | 0.1611 | 0.1247 | 0.1049 | macOS | 1.54 |
| merge3-10mb | 0.2844 | 0.1751 | 0.1445 | macOS | 1.97 |
| binary-10mb | 0.0068 | 0.0021 | 0.0021 | Linux, macOS | 3.24 |
| binary-moved-unrelated | 0.0485 | 0.0361 | 0.0294 | macOS | 1.65 |
| binary-moved-swap | 0.0139 | 0.0107 | 0.0092 | macOS | 1.51 |
| binary-moved-large | 0.1870 | 0.1331 | 0.1278 | macOS | 1.46 |
| binary-moved-short-shift | 0.0076 | 0.0058 | 0.0043 | macOS | 1.77 |
| binary-moved-wide-shift | 0.0025 | 0.0019 | 0.0015 | macOS | 1.67 |
| binary-moved-firmware | 0.0012 | 0.0008 | 0.0007 | macOS | 1.71 |
| image-4k | 0.1243 | 0.1032 | 0.0798 | macOS | 1.56 |
| folder-small-files | 0.3064 | 0.2455 | 0.3921 | Linux | 1.60 |
| sync-preview-20k | 1.5539 | 0.6292 | 1.2781 | Linux | 2.47 |
| folder-navigation-20k | 0.3970 | 0.3102 | 0.4357 | Linux | 1.40 |
| folder-large-files | 0.0318 | 0.0276 | 0.0080 | macOS | 3.98 |
| folder-mixed | 0.0486 | 0.0275 | 0.0408 | Linux | 1.77 |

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

`OXIDEMERGE_BENCH_LARGE=1` adds text-100mb, text-view-100mb, text-cancel-100mb, and
binary-100mb. `=2` adds binary-1gb and sync-apply-large. `=3` adds the 500 MB and 1 GB text
compares, their views, and text-cancel-500mb.
