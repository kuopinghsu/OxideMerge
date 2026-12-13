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

`OXIDEMERGE_BENCH_LARGE=1` adds text-100mb, text-view-100mb, text-cancel-100mb, and
binary-100mb. `=2` adds binary-1gb and sync-apply-large. `=3` adds the 500 MB and 1 GB text
compares, their views, and text-cancel-500mb.
