#!/usr/bin/env bash
# Capture or compare UI-test scenario screenshots against per-platform baselines.
#
# Usage:
#   scripts/ui-test-baselines.sh PATH/TO/oxidemerge [--update] [scenario...]
#
# Without --update, compares each capture to tests/fixtures/ui-baselines/<platform>/<scenario>.png
# (skips with a note when the baseline file is missing). With --update, writes/replaces baselines.
# Needs a display (or Xvfb on Linux).

set -euo pipefail

bin=${1:?usage: ui-test-baselines.sh PATH/TO/oxidemerge [--update] [scenario...]}
shift
update=0
scenarios=()
while [ $# -gt 0 ]; do
  case "$1" in
    --update) update=1 ;;
    -*) echo "unknown option: $1" >&2; exit 2 ;;
    *) scenarios+=("$1") ;;
  esac
  shift
done
if [ ${#scenarios[@]} -eq 0 ]; then
  scenarios=(start text-compare three-way folder identical table binary xml image)
fi

repo=$(cd "$(dirname "$0")/.." && pwd)
case "$(uname -s)" in
  Darwin) platform=macos ;;
  MINGW*|MSYS*|CYGWIN*) platform=windows ;;
  *) platform=linux ;;
esac

base_dir=$repo/tests/fixtures/ui-baselines/$platform
mkdir -p "$base_dir"
work=$(mktemp -d "${TMPDIR:-/tmp}/om-ui-base.XXXXXX")
trap 'rm -rf "$work"' EXIT

# Linux without a display: start Xvfb like gui-smoke.
if [ -z "${DISPLAY:-}" ] && [ "$(uname -s)" = Linux ]; then
  if ! command -v Xvfb >/dev/null; then
    echo "ui-test-baselines: no DISPLAY and no Xvfb" >&2
    exit 1
  fi
  xvfb_log=$work/xvfb.log
  Xvfb -displayfd 3 -screen 0 1600x1000x24 3>"$work/display" >"$xvfb_log" 2>&1 &
  xvfb_pid=$!
  for _ in $(seq 1 60); do
    [ -s "$work/display" ] && break
    kill -0 "$xvfb_pid" 2>/dev/null || break
    sleep 1
  done
  [ -s "$work/display" ] || { echo "ui-test-baselines: Xvfb failed"; cat "$xvfb_log"; exit 1; }
  export DISPLAY=:"$(tr -d '[:space:]' <"$work/display")"
  export LIBGL_ALWAYS_SOFTWARE="${LIBGL_ALWAYS_SOFTWARE:-1}"
  trap 'kill "$xvfb_pid" 2>/dev/null || true; rm -rf "$work"' EXIT
fi

failed=0
ok_n=0
fail_n=0
skip_n=0
wrote_n=0
summary=()
for scenario in "${scenarios[@]}"; do
  actual=$work/$scenario.png
  baseline=$base_dir/$scenario.png
  echo "ui-test-baselines: $platform/$scenario"
  if ! OXIDEMERGE_CONFIG_DIR=$work/cfg-$scenario \
    "$bin" --ui-test --scenario "$scenario" --theme light --lang en \
    --geometry 1280x800+100+100 --screenshot "$actual"; then
    echo "ui-test-baselines: $scenario: capture failed" >&2
    failed=1
    fail_n=$((fail_n + 1))
    summary+=("$scenario  FAIL  capture failed")
    continue
  fi
  if [ ! -f "$actual" ]; then
    echo "ui-test-baselines: $scenario: no screenshot written" >&2
    failed=1
    fail_n=$((fail_n + 1))
    summary+=("$scenario  FAIL  no screenshot written")
    continue
  fi
  if [ "$update" -eq 1 ]; then
    cp "$actual" "$baseline"
    echo "ui-test-baselines: $scenario: wrote $baseline"
    wrote_n=$((wrote_n + 1))
    summary+=("$scenario  wrote $baseline")
    continue
  fi
  if [ ! -f "$baseline" ]; then
    echo "ui-test-baselines: $scenario: no baseline at $baseline (run with --update)"
    skip_n=$((skip_n + 1))
    summary+=("$scenario  SKIP  no baseline (run with --update)")
    continue
  fi
  if ! "$bin" --diff-screenshots "$actual" "$baseline"; then
    echo "ui-test-baselines: $scenario: differs from baseline" >&2
    failed=1
    fail_n=$((fail_n + 1))
    summary+=("$scenario  FAIL  differs from baseline")
  else
    ok_n=$((ok_n + 1))
    summary+=("$scenario  ok")
  fi
done

echo
echo "ui-test-baselines: summary ($platform)"
if [ ${#summary[@]} -gt 0 ]; then
  for line in "${summary[@]}"; do
    printf '  %s\n' "$line"
  done
fi
if [ "$update" -eq 1 ]; then
  echo "ui-test-baselines: $wrote_n wrote, $fail_n failed"
else
  echo "ui-test-baselines: $ok_n ok, $fail_n failed, $skip_n skipped"
fi

if [ "$failed" -ne 0 ]; then
  echo "ui-test-baselines: failed" >&2
  exit 1
fi
echo "ui-test-baselines: ok ($platform)"
