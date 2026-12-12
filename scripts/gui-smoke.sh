#!/usr/bin/env bash
# Starts the program in a real window, opens each primary comparison mode, and checks what each
# window showed:
#
#   scripts/gui-smoke.sh PATH/TO/oxidemerge [ARTIFACT_DIR]
#
# Scenarios: start page, two-file text, three-way merge, folders, identical text, table (CSV),
# binary, XML (as text), and image — plus crash recovery on Linux/macOS. Repository samples under
# samples/ are used for table/binary/XML/image. The program writes what it shows to the file
# named by OXIDEMERGE_SMOKE_REPORT and closes itself. On Linux without a display, the checks run
# on an Xvfb display of their own when Xvfb is installed. A window that cannot be made for lack
# of a display or of OpenGL is reported as such and does not fail the checks, unless
# GUI_SMOKE_STRICT=1. Logs, reports and, when a window hangs, a screenshot are left in
# ARTIFACT_DIR (default: a temporary folder, removed on success).
set -euo pipefail

bin=${1:?usage: gui-smoke.sh PATH/TO/oxidemerge [ARTIFACT_DIR]}
bin=$(cd "$(dirname "$bin")" && pwd)/$(basename "$bin")
# Sample fixtures live in the repository; primary-mode smoke opens them by absolute path.
repo=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
artifacts=${2:-$work/artifacts}
mkdir -p "$artifacts"
artifacts=$(cd "$artifacts" && pwd)
failed=0
ok_n=0
fail_n=0
skip_n=0
summary=()
record() {
  # record STATUS NAME [DETAIL] — STATUS is ok, FAIL, or SKIP
  local status=$1 name=$2 detail=${3-}
  case "$status" in
    ok) ok_n=$((ok_n + 1)); summary+=("$name  ok${detail:+  ($detail)}") ;;
    FAIL) fail_n=$((fail_n + 1)); failed=1; summary+=("$name  FAIL${detail:+  $detail}") ;;
    SKIP) skip_n=$((skip_n + 1)); summary+=("$name  SKIP${detail:+  $detail}") ;;
  esac
}
xvfb=
cleanup() {
  local status=$?
  [ -z "$xvfb" ] || kill "$xvfb" 2>/dev/null || true
  [ "$failed$status" != 00 ] || rm -rf "$work"
}
trap cleanup EXIT

if [ "$(uname -s)" = Linux ] && [ -z "${DISPLAY:-}" ] && [ -z "${WAYLAND_DISPLAY:-}" ]; then
  if ! command -v Xvfb >/dev/null; then
    echo "gui-smoke: skipped, no display and no Xvfb"
    [ "${GUI_SMOKE_STRICT:-0}" = 1 ] && exit 1
    exit 0
  fi
  # A busy CI runner (arm64 ones especially) can take well over ten seconds to bring Xvfb up, so
  # it is given a minute, and started once more if it ends before it names its display.
  for attempt in 1 2; do
    : >"$work/display"
    Xvfb -displayfd 3 -screen 0 1600x1000x24 -nolisten tcp 3>"$work/display" 2>>"$artifacts/xvfb.log" &
    xvfb=$!
    for _ in $(seq 300); do
      [ -s "$work/display" ] && break
      kill -0 "$xvfb" 2>/dev/null || break
      sleep 0.2
    done
    [ -s "$work/display" ] && break
    if kill -0 "$xvfb" 2>/dev/null; then
      echo "gui-smoke: Xvfb named no display within a minute (attempt $attempt)"
      kill "$xvfb" 2>/dev/null || true
    else
      status=0
      wait "$xvfb" 2>/dev/null || status=$?
      echo "gui-smoke: Xvfb ended with status $status before naming a display (attempt $attempt)"
    fi
    xvfb=
  done
  [ -s "$work/display" ] || { echo "gui-smoke: Xvfb did not start"; cat "$artifacts/xvfb.log"; exit 1; }
  export DISPLAY=:$(cat "$work/display")
fi

cd "$work"
mkdir -p files left right
printf 'one\ntwo\nthree\n' > files/a.txt
printf 'one\n2\nthree\n' > files/b.txt
printf 'a\nleft\nc\n' > files/left.txt
printf 'a\nb\nc\n' > files/base.txt
printf 'a\nright\nc\n' > files/right.txt
printf 'same\n' > left/same.txt
printf 'same\n' > right/same.txt
printf 'left\n' > left/changed.txt
printf 'right\n' > right/changed.txt
export OXIDEMERGE_CONFIG_DIR=$work/config
# Same inner size as a normal launch, with a fixed outer corner. A window that
# opens somewhere else each time antialiases text differently.
geometry=(--geometry 1280x820+100+100)

screenshot() {
  local png=$artifacts/$1.png
  case "$(uname -s)" in
    Darwin) screencapture -x "$png" 2>/dev/null || true ;;
    Linux) command -v import >/dev/null && import -window root "$png" 2>/dev/null || true ;;
    MINGW* | MSYS* | CYGWIN*)
      powershell -NoProfile -Command "
        Add-Type -AssemblyName System.Windows.Forms, System.Drawing
        \$b = [System.Windows.Forms.SystemInformation]::VirtualScreen
        \$i = New-Object System.Drawing.Bitmap \$b.Width, \$b.Height
        [System.Drawing.Graphics]::FromImage(\$i).CopyFromScreen(\$b.Left, \$b.Top, 0, 0, \$i.Size)
        \$i.Save('$(cygpath -w "$png" 2>/dev/null || echo "$png")')" 2>/dev/null || true ;;
  esac
}

# check NAME EXPECTED-LINE-PATTERN... -- ARGS...
check() {
  local name=$1
  shift
  local patterns=()
  while [ "$1" != -- ]; do
    patterns+=("$1")
    shift
  done
  shift
  local report=$artifacts/$name.report log=$artifacts/$name.log status=0
  rm -f "$report"
  OXIDEMERGE_SMOKE_REPORT=$report "$bin" "${geometry[@]}" --lang en "$@" >"$log" 2>&1 &
  local pid=$! waited=0
  while kill -0 "$pid" 2>/dev/null && [ "$waited" -lt 120 ]; do
    sleep 1
    waited=$((waited + 1))
  done
  if kill -0 "$pid" 2>/dev/null; then
    screenshot "$name"
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
    echo "gui-smoke: $name: no answer after ${waited}s"
    record FAIL "$name" "no answer after ${waited}s"
    return
  fi
  wait "$pid" || status=$?
  if [ ! -s "$report" ]; then
    if [ "$status" != 0 ] && [ "${GUI_SMOKE_STRICT:-0}" != 1 ] &&
      grep -qiE 'opengl|glutin|egl|wgl|glx|no suitable|display|winit' "$log"; then
      echo "::warning::gui-smoke: $name: no usable display or OpenGL here; the window was not checked"
      sed 's/^/    /' "$log"
      record SKIP "$name" "no usable display or OpenGL"
      return
    fi
    echo "gui-smoke: $name: exited with $status before showing anything"
    sed 's/^/    /' "$log"
    record FAIL "$name" "exited with $status before showing anything"
    return
  fi
  for p in "${patterns[@]}"; do
    if ! grep -qE -- "$p" "$report"; then
      echo "gui-smoke: $name: expected a line matching: $p"
      sed 's/^/    /' "$report"
      record FAIL "$name" "missing expected report line"
      return
    fi
  done
  if grep -q '^error ' "$report"; then
    echo "gui-smoke: $name: the window showed an error"
    sed 's/^/    /' "$report"
    record FAIL "$name" "window showed an error"
    return
  fi
  local detail
  detail=$(head -n 1 "$report")
  echo "gui-smoke: $name: ok ($detail)"
  record ok "$name" "$detail"
}

check start-page '^busy false' '^view start$' --
check two-files '^tab\* a\.txt ↔ b\.txt \| Some\(Different\)' -- files/a.txt files/b.txt
check three-files '^tab\* .*left\.txt.* \| Some\(Different\)' -- files/left.txt files/base.txt files/right.txt
check folders '^busy false' '^tab\* left ↔ right \| Some\(Different\)' -- left right
check identical '^tab\* a\.txt ↔ a\.txt \| Some\(Identical\)' -- files/a.txt files/a.txt
# Primary comparison modes beyond plain text (repository samples).
check table '^view table$' '^tab\* orders-left\.csv ↔ orders-right\.csv \| Some\(Different\)' \
  -- "$repo/samples/tables/orders-left.csv" "$repo/samples/tables/orders-right.csv"
check binary '^view binary$' '^tab\* blob\.bin ↔ blob\.bin \| Some\(Different\)' \
  -- "$repo/samples/left/blob.bin" "$repo/samples/right/blob.bin"
check xml '^tab\* catalog-left\.xml ↔ catalog-right\.xml \| Some\(Different\)' \
  -- "$repo/samples/xml/catalog-left.xml" "$repo/samples/xml/catalog-right.xml"
check image '^view image$' '^tab\* picture\.png ↔ picture\.png \| Some\(Different\)' \
  -- "$repo/samples/left/picture.png" "$repo/samples/right/picture.png"

# A crash and the next start, with recovery on: a window killed outright leaves its snapshot
# behind, and the next start offers it. Not on Windows, where Git Bash cannot kill the native
# program outright.
crash_recovery() {
  local config=$work/crash-config log=$artifacts/crash.log report=$artifacts/crash.report
  mkdir -p "$config"
  echo '{"recovery": true}' >"$config/config.json"
  OXIDEMERGE_CONFIG_DIR=$config "$bin" "${geometry[@]}" --lang en files/a.txt files/b.txt >"$log" 2>&1 &
  local pid=$! waited=0 snapshot=
  while [ "$waited" -lt 60 ] && kill -0 "$pid" 2>/dev/null; do
    snapshot=$(ls "$config"/recovery/session-*.json 2>/dev/null | head -n 1 || true)
    [ -n "$snapshot" ] && break
    sleep 1
    waited=$((waited + 1))
  done
  if ! kill -0 "$pid" 2>/dev/null; then
    wait "$pid" 2>/dev/null || true
    if [ "${GUI_SMOKE_STRICT:-0}" != 1 ] && grep -qiE 'opengl|glutin|egl|wgl|glx|no suitable|display|winit' "$log"; then
      echo "::warning::gui-smoke: crash: no usable display or OpenGL here; not checked"
      record SKIP crash "no usable display or OpenGL"
      return
    fi
    echo "gui-smoke: crash: the program ended before it was killed"
    sed 's/^/    /' "$log"
    record FAIL crash "program ended before it was killed"
    return
  fi
  kill -9 "$pid"
  wait "$pid" 2>/dev/null || true
  if [ -z "$snapshot" ] || ! grep -q 'a\.txt' "$snapshot" || ! grep -q 'b\.txt' "$snapshot"; then
    echo "gui-smoke: crash: no snapshot naming a.txt and b.txt after ${waited}s"
    ls -la "$config" "$config/recovery" 2>/dev/null | sed 's/^/    /'
    record FAIL crash "no snapshot naming a.txt and b.txt after ${waited}s"
    return
  fi
  # As if the crash were minutes ago, so no running program could still be writing it.
  perl -e 'my $t = time - 600; utime($t, $t, @ARGV) or die' "$snapshot"
  OXIDEMERGE_CONFIG_DIR=$config OXIDEMERGE_SMOKE_REPORT=$report "$bin" "${geometry[@]}" --lang en >>"$log" 2>&1 || true
  if ! grep -qE '^recovery offered \| .*a\.txt ↔ .*b\.txt' "$report" 2>/dev/null; then
    echo "gui-smoke: crash: the next start did not offer the snapshot"
    sed 's/^/    /' "$report" 2>/dev/null || true
    record FAIL crash "next start did not offer the snapshot"
    return
  fi
  if [ ! -f "$snapshot" ]; then
    echo "gui-smoke: crash: the snapshot went before it was answered"
    record FAIL crash "snapshot went before it was answered"
    return
  fi
  echo "gui-smoke: crash: ok (snapshot after ${waited}s, offered at the next start)"
  record ok crash "snapshot after ${waited}s, offered at the next start"
}

case "$(uname -s)" in
  MINGW* | MSYS* | CYGWIN*)
    echo "gui-smoke: crash: skipped on Windows"
    record SKIP crash "Windows"
    ;;
  *) crash_recovery ;;
esac

echo
echo "gui-smoke: summary"
if [ ${#summary[@]} -gt 0 ]; then
  for line in "${summary[@]}"; do
    printf '  %s\n' "$line"
  done
fi
echo "gui-smoke: $ok_n ok, $fail_n failed, $skip_n skipped"

if [ "$failed" != 0 ]; then
  echo "gui-smoke: failed; logs and reports in $artifacts"
  exit 1
fi
echo "gui-smoke: ok"
