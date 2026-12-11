#!/usr/bin/env bash
# Runs the OxideMerge compare-engine benchmarks and writes host metadata plus results under
# target/bench/. Prefer `make bench` (release-size, as packages ship) or `make bench-quick`
# (--release, faster to build). See docs/benchmarks.md.
#
#   scripts/bench-baseline.sh [--quick] [--large N] [--only LIST] [--runs N] [--warmup N] [--save PATH] [--baseline PATH]
#
# Defaults are 5 measured runs after 1 warmup run, which is not counted. Pass --runs 3 --warmup 0
# for the older single-median-of-three timing.
#
# --save PATH writes a baseline, including the machine, commit and run. --baseline PATH compares and does not change that file.
# Environment: OXIDEMERGE_BENCH_* as documented in docs/benchmarks.md. Arguments override.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

profile=release-size
build_name=release-size
large=
only=
runs=
warmup=
save=
baseline=

while [ $# -gt 0 ]; do
  case "$1" in
    --quick) profile=release; build_name=release; shift ;;
    --large) large=$2; shift 2 ;;
    --only) only=$2; shift 2 ;;
    --runs) runs=$2; shift 2 ;;
    --warmup) warmup=$2; shift 2 ;;
    --save) save=$2; shift 2 ;;
    --baseline) baseline=$2; shift 2 ;;
    -h|--help)
      sed -n '2,12p' "$0"
      exit 0
      ;;
    *)
      echo "unknown option: $1" >&2
      exit 2
      ;;
  esac
done

out=$root/target/bench
mkdir -p "$out"
stamp=$(date -u +%Y-%m-%dT%H%M%SZ 2>/dev/null || date +%Y-%m-%dT%H%M%SZ)
meta=$out/host-$stamp.txt
# Resolved here, not in the pipeline below: that brace runs in a subshell.
runs=${runs:-${OXIDEMERGE_BENCH_RUNS:-5}}
warmup=${warmup:-${OXIDEMERGE_BENCH_WARMUP:-1}}

{
  echo "timestamp_utc=$stamp"
  echo "hostname=$(uname -n 2>/dev/null || echo unknown)"
  echo "os=$(uname -s) $(uname -r) $(uname -m)"
  if command -v sw_vers >/dev/null 2>&1; then
    echo "macos=$(sw_vers -productVersion 2>/dev/null || true)"
  fi
  if [ -r /etc/os-release ]; then
    # shellcheck disable=SC1091
    . /etc/os-release
    echo "distro=${PRETTY_NAME:-$NAME}"
  fi
  echo "rustc=$(rustc --version 2>/dev/null || echo missing)"
  echo "cargo=$(cargo --version 2>/dev/null || echo missing)"
  echo "commit=$(git rev-parse HEAD 2>/dev/null || echo unknown)"
  echo "commit_short=$(git rev-parse --short HEAD 2>/dev/null || echo unknown)"
  if [ -n "$(git status --porcelain 2>/dev/null)" ]; then
    echo "dirty=1"
  else
    echo "dirty=0"
  fi
  echo "profile=$build_name"
  echo "large=${large:-${OXIDEMERGE_BENCH_LARGE:-0}}"
  echo "only=${only:-${OXIDEMERGE_BENCH_ONLY:-}}"
  echo "runs=$runs"
  echo "warmup=$warmup"
} | tee "$meta"

export OXIDEMERGE_BENCH_BUILD=$build_name
[ -n "$large" ] && export OXIDEMERGE_BENCH_LARGE=$large
[ -n "$only" ] && export OXIDEMERGE_BENCH_ONLY=$only
export OXIDEMERGE_BENCH_RUNS=$runs
export OXIDEMERGE_BENCH_WARMUP=$warmup
[ -n "$save" ] && export OXIDEMERGE_BENCH_SAVE=$save
[ -n "$baseline" ] && export OXIDEMERGE_BENCH_BASELINE=$baseline

echo "bench-baseline: building and running with --profile $profile (see docs/benchmarks.md)" >&2
cargo_cmd=(cargo)
case "$(uname -s)" in
  MINGW* | MSYS* | CYGWIN*)
    # MSVC dependencies run NMake, which cannot parse GNU Make's flags and overrides.
    cargo_cmd=(env -u MAKEFLAGS -u MFLAGS -u MAKEOVERRIDES cargo)
    ;;
esac
set +e
"${cargo_cmd[@]}" test --profile "$profile" --locked --bin oxidemerge bench -- --ignored --nocapture --test-threads 1
status=$?
set -e

results=$root/target/bench/results.md
if [ "$status" -ne 0 ]; then
  echo "bench-baseline: benchmark failed (exit $status)" >&2
elif [ -f "$results" ]; then
  cp "$results" "$out/results-$stamp.md"
  {
    echo
    echo "---"
    echo "Host metadata: $meta"
    cat "$meta"
  } >>"$out/results-$stamp.md"
  echo "bench-baseline: wrote $out/results-$stamp.md and $meta" >&2
  echo "bench-baseline: latest also at $results" >&2
else
  echo "bench-baseline: no target/bench/results.md (tests failed before writing?)" >&2
fi

exit "$status"
