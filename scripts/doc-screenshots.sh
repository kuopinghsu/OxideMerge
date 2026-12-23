#!/usr/bin/env bash
# Takes the pictures of the user guides again, in English and Traditional Chinese, into
# docs/images/en and docs/images/zh-TW. English captures that already exist under images/
# (README.md / README_zh-TW.md) are copied there too:
#
#   scripts/doc-screenshots.sh [PATH/TO/oxidemerge] [NAME...]
#
# With names (start, text, folder, ...) only those pictures are taken. Run it from the project
# folder on macOS, Linux, or on Windows after `cargo build --release` using Git Bash or WSL.
# On Windows `make update-snapshots` uses Git Bash. The program captures the window and saves it at
# 1600 pixels wide (narrower for a narrower window). On Linux without a display, an Xvfb session
# is started (install `xvfb` / `xorg-x11-server-Xvfb`) with Mesa software rendering. A Windows build launched from WSL is
# given Windows paths and the OXIDEMERGE_* variables via WSLENV; otherwise the window opens as
# a normal session and never takes the picture or closes.
# Each run copies samples/ into a folder with a fixed, neutral name, /tmp/oxidemerge-doc or
# oxidemerge-doc in Windows' Public folder, with stamped mtimes (repo fixtures are never written),
# clears hover via OXIDEMERGE_SCREENSHOT (a `hover:` step rests the pointer on one widget instead,
# for its tooltip), and uses --geometry so captures stay identical across runs. The steps of
# OXIDEMERGE_SCREENSHOT_COMMAND set up what each picture shows; see "Window tests" in
# docs/development.md. The three P4V pictures are of Perforce's own program and are not taken here;
# nor are windows.png and linux.png, which show the title bars of Windows and of GNOME.
# docs/images/pictures.tsv says which build and system each picture came from, and on what day.
set -euo pipefail

exe=
case "$(uname -s)" in
  MINGW* | MSYS* | CYGWIN*) exe=.exe ;;
esac
bin=${1:-target/release/oxidemerge$exe}
[ $# -gt 0 ] && shift
[ -x "$bin" ] || { echo "no program at $bin: run cargo build --release" >&2; exit 2; }
[ -d samples/left ] || { echo "run this from the project folder" >&2; exit 2; }
output=${OXIDEMERGE_DOC_IMAGE_DIR:-docs/images}

# WSL launching the Windows build. uname is Linux, but oxidemerge.exe does not see
# OXIDEMERGE_* unless those names are listed in WSLENV, and it cannot write to /tmp.
wsl_windows=0
case "$(uname -s)" in
  Linux)
    if [ -n "${WSL_DISTRO_NAME:-}${WSL_INTEROP:-}" ] && [[ "$bin" == *.exe ]]; then
      wsl_windows=1
    fi
    ;;
esac

# The pictures show the paths of the compared files, so the copies of the samples go to a short
# folder with a fixed name that says nothing about who takes them: neither a home folder nor a
# personal temporary one, which on macOS and Windows is the user's own. Settings, logs and PNGs
# go under a disposable work dir. On WSL both are on the Windows drive, so the .exe gets drive
# paths rather than \\wsl$.
if [ "$wsl_windows" = 1 ]; then
  win_temp=$(cmd.exe /c 'echo %TEMP%')
  win_temp=${win_temp//$'\r'/}
  win_temp=${win_temp//$'\n'/}
  win_temp=${win_temp%"${win_temp##*[![:space:]]}"}
  win_temp=${win_temp%\\}
  [ -n "$win_temp" ] || { echo "could not find the Windows TEMP folder" >&2; exit 2; }
  win_temp_u=$(wslpath -u "$win_temp" | tr -d '\r\n')
  work=$(mktemp -d "$win_temp_u/oxidemerge-shots.XXXXXX")
  shared=$(cmd.exe /c 'echo %PUBLIC%' | tr -d '\r\n')
  shared=$(wslpath -u "$shared" | tr -d '\r\n')
elif [ -n "$exe" ]; then
  work=$(mktemp -d)
  shared=$(cygpath -u "${PUBLIC:-C:/Users/Public}")
else
  work=$(mktemp -d)
  shared=/tmp
fi
fixtures=$shared/oxidemerge-doc
xvfb=
cleanup() {
  [ -z "$xvfb" ] || kill "$xvfb" 2>/dev/null || true
  rm -rf "$work" "$fixtures"
}
trap cleanup EXIT

# Headless Linux: own X display, software GL (same approach as gui-smoke / CI).
# A Windows .exe shows on the Windows desktop; it does not use this display.
if [ "$wsl_windows" = 0 ] && [ "$(uname -s)" = Linux ] && [ -z "${DISPLAY:-}" ] && [ -z "${WAYLAND_DISPLAY:-}" ]; then
  if ! command -v Xvfb >/dev/null; then
    echo "no DISPLAY/WAYLAND_DISPLAY and no Xvfb: install xvfb (Debian/Ubuntu) or xorg-x11-server-Xvfb (Fedora/RHEL)" >&2
    exit 2
  fi
  for attempt in 1 2; do
    : >"$work/display"
    Xvfb -displayfd 3 -screen 0 1600x1000x24 -nolisten tcp 3>"$work/display" 2>>"$work/xvfb.log" &
    xvfb=$!
    for _ in $(seq 300); do
      [ -s "$work/display" ] && break
      kill -0 "$xvfb" 2>/dev/null || break
      sleep 0.2
    done
    [ -s "$work/display" ] && break
    if kill -0 "$xvfb" 2>/dev/null; then
      echo "Xvfb named no display within a minute (attempt $attempt)" >&2
      kill "$xvfb" 2>/dev/null || true
    else
      status=0
      wait "$xvfb" 2>/dev/null || status=$?
      echo "Xvfb ended with status $status before naming a display (attempt $attempt)" >&2
    fi
    xvfb=
  done
  if [ ! -s "$work/display" ]; then
    echo "Xvfb did not start" >&2
    cat "$work/xvfb.log" >&2 || true
    exit 1
  fi
  export DISPLAY=:$(tr -d '[:space:]' <"$work/display")
  export LIBGL_ALWAYS_SOFTWARE="${LIBGL_ALWAYS_SOFTWARE:-1}"
  export GALLIUM_DRIVER="${GALLIUM_DRIVER:-llvmpipe}"
fi

native_work=$work
native_fixtures=$fixtures
if [ -n "$exe" ]; then
  native_work=$(cygpath -am "$work")
  native_fixtures=$(cygpath -am "$fixtures")
  # The app receives native paths for absolute arguments and keeps the screenshot steps verbatim
  # (including `select:src/...` and `click:...` values that look like Unix paths to MSYS).
  export MSYS2_ARG_CONV_EXCL='*'
  export MSYS2_ENV_CONV_EXCL='OXIDEMERGE_CONFIG_DIR;OXIDEMERGE_SCREENSHOT;OXIDEMERGE_SCREENSHOT_COMMAND;OXIDEMERGE_SCREENSHOT_WIDTH'
elif [ "$wsl_windows" = 1 ]; then
  native_work=$(wslpath -w "$work" | tr -d '\r\n')
  native_fixtures=$(wslpath -w "$fixtures" | tr -d '\r\n')
  # Already Windows paths. A /p flag would translate them a second time.
  # Screenshot steps stay verbatim: `select:src/...` must not be rewritten as a path.
  spec="OXIDEMERGE_CONFIG_DIR:OXIDEMERGE_SCREENSHOT:OXIDEMERGE_SCREENSHOT_WIDTH:OXIDEMERGE_SCREENSHOT_COMMAND"
  rest=
  if [ -n "${WSLENV:-}" ]; then
    IFS=: read -ra items <<< "${WSLENV}"
    for item in "${items[@]}"; do
      name=${item%%/*}
      case "$name" in
        OXIDEMERGE_CONFIG_DIR|OXIDEMERGE_SCREENSHOT|OXIDEMERGE_SCREENSHOT_WIDTH|OXIDEMERGE_SCREENSHOT_COMMAND) ;;
        "") ;;
        *) rest=${rest:+$rest:}$item ;;
      esac
    done
  fi
  export WSLENV="$spec${rest:+:$rest}"
fi

# Private copies of samples/ with fixed mtimes (matches ui-test: 2023-11-14 22:13:20 UTC).
# Repo samples are never written; Modified-column chrome stays identical across runs.
rm -rf "$fixtures"
mkdir -p "$fixtures"
for tree in samples/left samples/right samples/three samples/tables samples/sync \
  samples/web samples/xml samples/rules samples/moved-rows samples/measurements; do
  mkdir -p "$fixtures/$(dirname "$tree")"
  cp -R "$tree" "$fixtures/$tree"
done
p4demo=$fixtures/p4demo
mkdir -p "$p4demo"
printf '# Server settings\nhost = localhost\nport = 8080\ntimeout = 30\nlog_level = info\n' \
  > "$p4demo/tmp.4821.base.txt"
printf '# Server settings\nhost = localhost\nport = 9090\ntimeout = 30\nlog_level = warn\n' \
  > "$p4demo/tmp.4821.theirs.txt"
printf '# Server settings\nhost = localhost\nport = 8081\ntimeout = 60\nlog_level = info\n' \
  > "$p4demo/yours.txt"
stamp_mtime() {
  local path=$1
  if touch -d '@1700000000' "$path" 2>/dev/null; then
    return 0
  fi
  TZ=UTC touch -t 202311142213.20 "$path"
}
# Directories first so files keep the stamp after parent updates on some platforms.
find "$fixtures" \( -type d -o -type f \) -print | awk '{ print length, $0 }' | sort -nr | while read -r _ path; do
  stamp_mtime "$path"
done

# Whether a background OxideMerge started from this shell is still alive.
pid_alive() {
  kill -0 "$1" 2>/dev/null
}

# End a hung capture. Git Bash cannot SIGKILL a native Win32 process; taskkill can.
# Use single-slash options: MSYS2_ARG_CONV_EXCL='*' is set for the whole script, so
# `//F` is not rewritten to `/F` and taskkill would reject it. WSL's $! is not a Win32
# PID either; the capture still running is the recent oxidemerge.exe.
stop_pid() {
  local pid=$1 winpid=
  if [ -n "$exe" ] || [ "$wsl_windows" = 1 ]; then
    if [ -r "/proc/$pid/winpid" ]; then
      winpid=$(tr -d '[:space:]' <"/proc/$pid/winpid")
    elif [ -n "$exe" ]; then
      winpid=$(ps -p "$pid" -o winpid= 2>/dev/null | tr -d '[:space:]')
    else
      winpid=$(powershell.exe -NoProfile -Command '(Get-Process oxidemerge -ErrorAction SilentlyContinue | Where-Object { $_.StartTime -gt (Get-Date).AddMinutes(-3) } | Sort-Object StartTime | Select-Object -Last 1).Id' | tr -d '[:space:]')
    fi
    # Only the Windows PID: the shell's $! value is not a Win32 PID and must not be
    # passed to taskkill (/T would kill an unrelated process tree if one matched).
    if [ -n "$winpid" ]; then
      if [ "$wsl_windows" = 1 ]; then
        taskkill.exe /F /T /PID "$winpid" >/dev/null 2>&1 || true
      else
        taskkill /F /T /PID "$winpid" >/dev/null 2>&1 || true
      fi
    fi
    if [ "$wsl_windows" = 1 ]; then
      kill -KILL "$pid" 2>/dev/null || true
    fi
  else
    kill -KILL "$pid" 2>/dev/null || true
  fi
  # Reap without blocking forever if the kill did not take (seen on Windows).
  local i
  for i in $(seq 20); do
    pid_alive "$pid" || break
    sleep 0.25
  done
  if pid_alive "$pid"; then
    return 1
  fi
  wait "$pid" 2>/dev/null || true
  return 0
}
# A Git repository for the two-revisions picture: the config and src samples of left, then
# those of right in three commits. Fixed names and dates, and no global or system Git settings,
# keep the commits the same on every run.
repo=$fixtures/repo/inventory
make_repo() {
  (
    export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 \
      GIT_AUTHOR_NAME='Ann Example' GIT_AUTHOR_EMAIL=ann@example.com \
      GIT_COMMITTER_NAME='Ann Example' GIT_COMMITTER_EMAIL=ann@example.com
    local here=$PWD
    mkdir -p "$repo/config" "$repo/src"
    cd "$repo"
    git init -q .
    git symbolic-ref HEAD refs/heads/main
    commit() {
      GIT_AUTHOR_DATE=$1 GIT_COMMITTER_DATE=$1 git add -A
      GIT_AUTHOR_DATE=$1 GIT_COMMITTER_DATE=$1 git -c commit.gpgsign=false commit -q -m "$2"
    }
    cp "$here"/samples/left/config/{service.toml,deploy.yaml,app.json,layout.xml} config/
    cp "$here"/samples/left/src/{main.rs,queue.c,inventory.py} src/
    commit 2023-11-10T09:00:00Z 'Import the inventory service'
    git tag v1.0
    cp "$here"/samples/right/config/{service.toml,deploy.yaml} config/
    commit 2023-11-12T10:30:00Z 'Add report workers and a third replica'
    cp "$here"/samples/right/config/{app.json,layout.xml} config/
    commit 2023-11-13T14:15:00Z 'Add the location column to the list'
    cp "$here"/samples/right/src/{main.rs,queue.c,inventory.py} src/
    commit 2023-11-14T16:45:00Z 'Log restocks and document the queue'
  )
}

# A path as a JSON string's contents (WSL gives Windows paths with backslashes).
json_path() {
  local p=${1//\\/\\\\}
  printf '%s' "${p//\"/\\\"}"
}

sha256() {
  if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}

# What an automatic merge of samples/three/folders, copied to the top of the fixtures, leaves in the
# settings folder when the program ends partway: the journal of four of its six changes, the
# last not yet made, for Operation History to list. SEED functions get the settings folder.
seed_merge_journal() {
  local F=$fixtures nF=$native_fixtures sep=/ dir=$1/merge-recovery/merge-Q7f3kD9xL2pW8nB4
  [ "$wsl_windows" = 0 ] || sep='\'
  rm -rf "$F/left" "$F/base" "$F/right"
  mkdir -p "$F"
  cp -R "$fixtures/samples/three/folders/." "$F/"
  mkdir -p "$dir"
  printf '{"version":1,"roots":["%s","%s","%s"],"started":1700000000000,"plan":"%s","steps":6}' \
    "$(json_path "$nF${sep}left")" "$(json_path "$nF${sep}base")" "$(json_path "$nF${sep}right")" \
    5c1e9a07d3b24f6880e1c2a9b7d4f03e6a1b5c8d9e2f7a4b3c6d0e1f2a3b4c5d > "$dir/header.json"
  {
    printf '{"op":"copies","dir":"%s"}\n' "$(json_path "$nF${sep}base${sep}.oxidemerge-undo-Xa81kQ")"
    printf '{"op":"change","path":"added-on-left.txt","before":{"kind":"missing"},"intended":{"kind":"file","sha256":"%s"}}\n' \
      "$(sha256 "$F/left/added-on-left.txt")"
    printf '{"op":"written","entry":0,"after":{"kind":"file","sha256":"%s"}}\n' \
      "$(sha256 "$F/left/added-on-left.txt")"
    printf '{"op":"change","path":"docs/guide.md","before":{"kind":"file","copy":"1","sha256":"%s"}}\n' \
      "$(sha256 "$F/base/docs/guide.md")"
    printf '{"op":"written","entry":1,"after":{"kind":"file","sha256":"%s"}}\n' \
      "$(sha256 "$F/right/docs/guide.md")"
    printf '{"op":"change","path":"left-only-change.txt","before":{"kind":"file","copy":"2","sha256":"%s"},"intended":{"kind":"file","sha256":"%s"}}\n' \
      "$(sha256 "$F/base/left-only-change.txt")" "$(sha256 "$F/left/left-only-change.txt")"
    printf '{"op":"written","entry":2,"after":{"kind":"file","sha256":"%s"}}\n' \
      "$(sha256 "$F/left/left-only-change.txt")"
    printf '{"op":"change","path":"removed-on-right.txt","before":{"kind":"file","copy":"3","sha256":"%s"},"intended":{"kind":"missing"}}\n' \
      "$(sha256 "$F/base/removed-on-right.txt")"
  } > "$dir/journal.jsonl"
}

recent='"recent_compares":[["samples/left","samples/right"],["samples/left/src/main.rs","samples/right/src/main.rs"],["samples/three/left.txt","samples/three/base.txt","samples/three/right.txt"],["samples/left/picture.png","samples/right/picture.png"]]'
remote='"recent_remotes":[{"protocol":"sftp","host":"build.example.com","port":"2222","user":"ann","sign_in":"password"}]'
failed=0

# shot NAME SETTINGS STEPS [ARGS...]: SETTINGS are extra config.json fields, STEPS the steps of
# OXIDEMERGE_SCREENSHOT_COMMAND ("" for none). RULES=1 adds the Build logs rules file. SEED=FUNC
# runs FUNC with the settings folder first, which is then a fixed one, as the picture shows it.
# GEOMETRY=WxH sizes the window (1280x820 by default); the picture keeps the others' scale, so a
# narrower window gives a narrower picture. GEOMETRY=none gives the program no --geometry, only
# ARGS, and leaves the window at its own 1280x820: p4's four files are known for a merge only
# when they come alone. Both languages are taken at the same time where nothing is shared. One that
# does not finish is tried once more, alone: a window covered meanwhile, or left on another
# desktop, is not drawn on macOS.
shot() {
  local name=$1 lang pid status at=0 pids=() stuck=()
  contains_name "$name" "${selected[@]}" || return 0
  for lang in en zh-TW; do
    if [ -n "${SEED:-}" ] || [ "$wsl_windows" = 1 ]; then
      status=0
      capture "$lang" "$@" || status=$?
      if [ "$status" -eq 3 ]; then stuck+=("$lang"); elif [ "$status" -ne 0 ]; then failed=1; fi
    else
      capture "$lang" "$@" &
      pids+=("$!")
    fi
  done
  for pid in ${pids[@]+"${pids[@]}"}; do
    lang=en
    [ "$at" -eq 0 ] || lang=zh-TW
    at=$((at + 1))
    status=0
    wait "$pid" || status=$?
    if [ "$status" -eq 3 ]; then stuck+=("$lang"); elif [ "$status" -ne 0 ]; then failed=1; fi
  done
  for lang in ${stuck[@]+"${stuck[@]}"}; do
    echo "Trying $lang/$name once more" >&2
    status=0
    capture "$lang" "$@" || status=$?
    [ "$status" -ne 3 ] || exit 1
    [ "$status" -eq 0 ] || failed=1
  done
}

# capture LANG NAME SETTINGS STEPS [ARGS...]: one picture of shot. Ends with 1 when the program
# gave none, or one that shows an error, and with 3 when it did not finish.
capture() {
  local lang=$1 name=$2 extra=$3 steps=$4 size=${GEOMETRY:-1280x820} corner=+100+100
  shift 4
  # For the list of the pictures: what was compared, without the folder of the copies.
  local compared="$*" folder=${native_fixtures//\\//}/
  compared=${compared//\\//}
  compared=${compared//"$folder"/}
  [ "$lang" = zh-TW ] || printf '%s' "$compared" > "$work/$name.compared"
  # A window that another one covers whole is drawn late or not at all on macOS.
  [ "$lang" = en ] || corner=+160+140
  local place=(--geometry "$size$corner")
  if [ "$size" = none ]; then
    size=1280x820
    place=()
  fi
  local width=$((1600 * ${size%x*} / 1280))
  local cfg=$work/$name-$lang ncfg=$native_work/$name-$lang log=$work/$name-$lang.log status=0
  if [ -n "${SEED:-}" ]; then
    cfg=$fixtures/settings ncfg=$native_fixtures/settings
    rm -rf "$cfg"
  fi
  mkdir -p "$cfg"
  if [ -n "${RULES:-}" ]; then
    mkdir -p "$cfg/Rules"
    cp "samples/rules/Build logs.oxrules" "$cfg/Rules/"
  fi
  echo "{\"language\":\"$lang\",\"theme\":\"Light\",\"recovery\":false,\"restore_session\":false${extra:+,$extra}}" \
    > "$cfg/config.json"
  [ -z "${SEED:-}" ] || "$SEED" "$cfg"
  # A merge closed without saving ends with 1, as p4 expects: the picture says how it went.
  OXIDEMERGE_CONFIG_DIR="$ncfg" \
    OXIDEMERGE_SCREENSHOT="$native_work/$name-$lang.png" OXIDEMERGE_SCREENSHOT_WIDTH="$width" \
    OXIDEMERGE_SCREENSHOT_COMMAND="$steps" "$bin" ${place[@]+"${place[@]}"} "$@" >/dev/null 2>"$log" &
  local pid=$! deadline=$((SECONDS + 120))
  while pid_alive "$pid" && [ "$SECONDS" -lt "$deadline" ]; do
    sleep 0.25
  done
  if pid_alive "$pid"; then
    echo "FAILED $lang/$name: OxideMerge did not finish after 120 seconds. Check the desktop session." >&2
    cat "$log" >&2
    if ! stop_pid "$pid"; then
      echo "FAILED $lang/$name: process $pid is still running after kill; end oxidemerge.exe in Task Manager if needed." >&2
    fi
    return 3
  fi
  wait "$pid" || status=$?
  if [ "$status" -gt 1 ] || [ ! -s "$work/$name-$lang.png" ]; then
    echo "FAILED $lang/$name (exit $status):" >&2
    cat "$log" >&2
    return 1
  fi
}

# Use the same recipes to validate requests and to take the pictures.
# Paths point at the stamped fixture copies (absolute), not the live samples/ tree.
guide_shots() {
  local recipe=$1
  local L=$native_fixtures/samples/left R=$native_fixtures/samples/right
  local three=$native_fixtures/samples/three tables=$native_fixtures/samples/tables
  local sync=$native_fixtures/samples/sync web=$native_fixtures/samples/web
  local xml=$native_fixtures/samples/xml p4=$native_fixtures/p4demo
  local moved=$native_fixtures/samples/moved-rows measures=$native_fixtures/samples/measurements
  local revisions="\"recent_compares\":[[\"oxidemerge-revisions:$(json_path "$native_fixtures/repo/inventory")\",\"v1.0\",\"main\",\"changed\"],${recent#*:[}"
  # The tabs of the session before, opened again: a pinned folder, three texts, a merge and an image.
  local j
  j=$(json_path "$native_fixtures/samples")
  local tabs="\"restore_session\":true,\"session_active\":1,\"session\":[
    {\"paths\":[\"$j/left\",\"$j/right\"],\"pinned\":true},
    {\"paths\":[\"$j/left/src/queue.c\",\"$j/right/src/queue.c\"],\"kind\":\"text\"},
    {\"paths\":[\"$j/left/src/main.rs\",\"$j/right/src/main.rs\"],\"kind\":\"text\"},
    {\"paths\":[\"$j/three/left.txt\",\"$j/three/base.txt\",\"$j/three/right.txt\"],\"kind\":\"text\"},
    {\"paths\":[\"$j/left/config/service.toml\",\"$j/right/config/service.toml\"],\"kind\":\"text\"},
    {\"paths\":[\"$j/left/picture.png\",\"$j/right/picture.png\"],\"kind\":\"image\"}]"
  "$recipe" start "$recent" ""
  "$recipe" dialog "$recent" "menu.open"
  "$recipe" sftp-connect "$recent,$remote" "menu.open_remote"
  "$recipe" vertical-tabs "\"tab_layout\":\"vertical\",$tabs" ""
  "$recipe" command-palette "$recent" "click:palette.title;type:theme" "$L/src/main.rs" "$R/src/main.rs"
  "$recipe" text "" "" "$L/src/main.rs" "$R/src/main.rs"
  "$recipe" inline "" "click:cmd.inline_view" "$L/src/main.rs" "$R/src/main.rs"
  "$recipe" p4-diff "" "" --dl Depot --dr Workspace "$L/src/main.rs" "$R/src/main.rs"
  "$recipe" theme-editor "" "theme.edit" "$L/src/main.rs" "$R/src/main.rs"
  "$recipe" csv "" "cmd.next_diff" "$tables/orders.oxmproj"
  "$recipe" measurements "" "click:table.measure" "$measures/readings.oxmproj"
  "$recipe" outline "" "outline.title;inspector.title;cmd.next_diff" \
    "$L/notes/release-notes.md" "$R/notes/release-notes.md"
  "$recipe" large-files '"large_files":"always"' "cmd.next_diff" "$L/logs/large.log" "$R/logs/large.log"
  "$recipe" three "" "" "$three/left.txt" "$three/base.txt" "$three/right.txt"
  "$recipe" verify "" "click:drawer.toggle;click:analysis.preview_merge" \
    "$three/left.txt" "$three/base.txt" "$three/right.txt"
  "$recipe" merge-draft "" "cmd.auto_merge;click:btn.close;click:merge.save_draft" \
    "$three/settings/left.ini" "$three/settings/base.ini" "$three/settings/right.ini" \
    -o "$three/settings/merged.ini"
  "$recipe" conflict "" "" "$three/conflict.txt"
  GEOMETRY=none "$recipe" p4-merge "" "" "$p4/tmp.4821.base.txt" "$p4/tmp.4821.theirs.txt" \
    "$p4/yours.txt" "$p4/tmp.4821.result.txt"
  "$recipe" folder "" "" "$L" "$R"
  "$recipe" docked '"folder_file_pane":true' "select:src/main.rs" "$L" "$R"
  "$recipe" changes-tooltip "" "select:src/main.rs;hover:50%" "$L" "$R"
  "$recipe" changes-options "" "right-click:col.changes;hover:folder.stats_options" "$L" "$R"
  GEOMETRY=640x820 "$recipe" folder-narrow "" "select:src/main.rs" "$L" "$R"
  "$recipe" folder-three "" "select:conflict.txt" "$three/folders/left" "$three/folders/base" \
    "$three/folders/right"
  "$recipe" review "" "select:src/main.rs;click:drawer.toggle" "$L" "$R"
  "$recipe" baseline "" "select:src/main.rs;click:drawer.toggle;click:baseline.title;click:impact.title;click:baseline.important;type:config;click:baseline.compare" "$L" "$R"
  "$recipe" alldiffs "" "cmd.all_diffs" -r "$L" "$R"
  "$recipe" sync "" "cmd.sync_folders" "$sync/source" "$sync/destination"
  "$recipe" two-revisions "$revisions" \
    "right-click:inventory  v1.0;click:start.recent_edit;click:label.recent_commits"
  SEED=seed_merge_journal "$recipe" operation-history "" \
    "menu.operation_history;click:op_history.kind_merge"
  "$recipe" settings-transfer "" "menu.options;click:opt.settings_transfer"
  "$recipe" binary-compact '"text_layout":"Compact"' "" "$L/bin/firmware.bin" "$R/bin/firmware.bin"
  "$recipe" binary-aligned '"text_layout":"Aligned"' "" "$L/bin/firmware.bin" "$R/bin/firmware.bin"
  "$recipe" workbook "" "" "$L/docs/budget.xlsx" "$R/docs/budget.xlsx"
  "$recipe" document "" "" "$L/docs/report.docx" "$R/docs/report.docx"
  "$recipe" image "" "" "$L/picture.png" "$R/picture.png"
  "$recipe" image-rows-off '"image_align_rows":false' "" "$moved/left.png" "$moved/right.png"
  "$recipe" image-rows-on '"image_align_rows":true' "" "$moved/left.png" "$moved/right.png"
  "$recipe" web "" "" "$web/left.html" "$web/right.html"
  "$recipe" rules-off "" "" "$L/logs/build.log" "$R/logs/build.log"
  RULES=1 "$recipe" rules-on '"rules":"Build logs"' "" "$L/logs/build.log" "$R/logs/build.log"
  RULES=1 "$recipe" diagnostics '"rules":"Build logs"' "menu.comparison_diagnostics" \
    "$L/logs/build.log" "$R/logs/build.log"
  RULES=1 "$recipe" rules '"rules":"Build logs"' "cmd.edit_rules" "$L/logs/build.log" "$R/logs/build.log"
  RULES=1 "$recipe" rules-editor '"rules":"Build logs"' "cmd.edit_rules;click:btn.edit" \
    "$L/logs/build.log" "$R/logs/build.log"
  "$recipe" semantic "" "cmd.view_semantic" "$L/config/app.json" "$R/config/app.json"
  "$recipe" xml-tree "" "cmd.view_tree" "$xml/catalog-left.xml" "$xml/catalog-right.xml"
  "$recipe" xml-collection "" "cmd.view_tree;click:analysis.tree_matching;click:analysis.tree_keys;type:book@id;key:Escape;click:<cat:catalog>;click:analysis.tree_collection" \
    "$xml/catalog-left.xml" "$xml/catalog-right.xml"
}

contains_name() {
  local requested=$1 name
  shift
  for name in "$@"; do
    if [ "$requested" = "$name" ]; then
      return 0
    fi
  done
  return 1
}

register_shot() {
  available+=("$1")
}

available=()
guide_shots register_shot
for requested in "$@"; do
  if ! contains_name "$requested" "${available[@]}"; then
    echo "Unknown guide screenshot: $requested" >&2
    failed=1
  fi
done
[ "$failed" -eq 0 ] || exit 1
selected=("$@")
if [ "$#" -eq 0 ]; then
  selected=("${available[@]}")
fi
if contains_name two-revisions "${selected[@]}"; then
  command -v git >/dev/null || { echo "two-revisions needs git to make its repository" >&2; exit 2; }
  make_repo
fi
guide_shots shot
[ "$failed" -eq 0 ] || exit 1

# The system the pictures are taken on, for the list of the pictures.
system_name() {
  if [ -n "$exe" ] || [ "$wsl_windows" = 1 ]; then
    echo Windows
  elif [ "$(uname -s)" = Darwin ]; then
    echo "macOS $(sw_vers -productVersion)"
  else
    (. /etc/os-release 2>/dev/null && echo "${PRETTY_NAME:-Linux}") || echo Linux
  fi
}

# Keep the existing guides intact until every requested image has been captured.
readme_images=${OXIDEMERGE_README_IMAGE_DIR:-images}
mkdir -p "$output/en" "$output/zh-TW"
list=$output/pictures.tsv
[ -f "$list" ] || printf 'picture\tprogram\tsystem\ttaken\tcompared\n' > "$list"
program=$("$bin" --version | tr -d '\r')
system=$(system_name)
today=$(date +%Y-%m-%d)
for name in "${available[@]}"; do
  contains_name "$name" "${selected[@]}" || continue
  changed=0
  for lang in en zh-TW; do
    cmp -s "$work/$name-$lang.png" "$output/$lang/$name.png" || changed=1
    mv -f "$work/$name-$lang.png" "$output/$lang/$name.png"
    echo "$output/$lang/$name.png"
  done
  # A picture that came out the same keeps its line: it was right all along.
  if [ "$changed" = 1 ] || ! cut -f1 "$list" | grep -qx "$name"; then
    {
      head -n 1 "$list"
      {
        tail -n +2 "$list" | awk -F'\t' -v name="$name" '$1 != name'
        printf '%s\t%s\t%s\t%s\t%s\n' "$name" "$program" "$system" "$today" \
          "$(cat "$work/$name.compared")"
      } | LC_ALL=C sort
    } > "$work/pictures.tsv"
    cp -f "$work/pictures.tsv" "$list"
  fi
  # README screenshots live in images/ (English only); refresh those that are already there.
  if [ -f "$readme_images/$name.png" ]; then
    cp -f "$output/en/$name.png" "$readme_images/$name.png"
    echo "$readme_images/$name.png"
  fi
done
