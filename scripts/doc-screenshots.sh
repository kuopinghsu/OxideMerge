#!/usr/bin/env bash
# Takes the pictures of the user guides again, in English and Traditional Chinese, into
# docs/images/en and docs/images/zh-TW:
#
#   scripts/doc-screenshots.sh [PATH/TO/oxidemerge] [NAME...]
#
# With names (start, text, folder, ...) only those pictures are taken. Run it from the project
# folder on macOS or from Git Bash on Windows after `cargo build --release`. The program
# captures the window and saves it at 1600 pixels wide.
# The steps of OXIDEMERGE_SCREENSHOT_COMMAND set up what each picture shows; see "Window tests"
# in docs/development.md. The three P4V pictures are of Perforce's own program and are not
# taken here.
set -euo pipefail

exe=
case "$(uname -s)" in
  MINGW* | MSYS* | CYGWIN*) exe=.exe ;;
esac
bin=${1:-target/release/oxidemerge$exe}
[ $# -gt 0 ] && shift
[ -x "$bin" ] || { echo "no program at $bin: run cargo build --release" >&2; exit 2; }
[ -d samples/left ] || { echo "run this from the project folder" >&2; exit 2; }
only=" $* "
output=${OXIDEMERGE_DOC_IMAGE_DIR:-docs/images}

# Keep generated fixture paths out of the home folder shown in the screenshots.
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
native_work=$work
if [ -n "$exe" ]; then
  native_work=$(cygpath -am "$work")
  # The app receives native paths for absolute arguments and keeps the screenshot steps verbatim.
  export MSYS2_ARG_CONV_EXCL='*'
  export MSYS2_ENV_CONV_EXCL='OXIDEMERGE_CONFIG_DIR;OXIDEMERGE_SCREENSHOT'
fi
p4demo=$work/p4demo
mkdir -p "$p4demo"
printf '# Server settings\nhost = localhost\nport = 8080\ntimeout = 30\nlog_level = info\n' \
  > "$p4demo/tmp.4821.base.txt"
printf '# Server settings\nhost = localhost\nport = 9090\ntimeout = 30\nlog_level = warn\n' \
  > "$p4demo/tmp.4821.theirs.txt"
printf '# Server settings\nhost = localhost\nport = 8081\ntimeout = 60\nlog_level = info\n' \
  > "$p4demo/yours.txt"

recent='"recent_compares":[["samples/left","samples/right"],["samples/left/src/main.rs","samples/right/src/main.rs"],["samples/three/left.txt","samples/three/base.txt","samples/three/right.txt"],["samples/left/picture.png","samples/right/picture.png"]]'
remote='"recent_remotes":[{"protocol":"sftp","host":"build.example.com","port":"2222","user":"ann","sign_in":"password"}]'
failed=0
matched=()

# shot NAME SETTINGS STEPS [ARGS...]: SETTINGS are extra config.json fields, STEPS the steps of
# OXIDEMERGE_SCREENSHOT_COMMAND ("" for none). RULES=1 adds the Build logs rules file.
shot() {
  local name=$1 extra=$2 steps=$3
  shift 3
  case $only in "  ") ;; *" $name "*) ;; *) return 0 ;; esac
  matched+=("$name")
  for lang in en zh-TW; do
    local cfg=$work/$name-$lang log=$work/$name-$lang.log status=0
    mkdir -p "$cfg"
    if [ -n "${RULES:-}" ]; then
      mkdir -p "$cfg/Rules"
      cp "samples/rules/Build logs.oxrules" "$cfg/Rules/"
    fi
    echo "{\"language\":\"$lang\",\"theme\":\"Light\",\"recovery\":false,\"restore_session\":false${extra:+,$extra}}" \
      > "$cfg/config.json"
    # A merge closed without saving ends with 1, as p4 expects: the picture says how it went.
    OXIDEMERGE_CONFIG_DIR=$native_work/$name-$lang \
      OXIDEMERGE_SCREENSHOT=$native_work/$name-$lang.png OXIDEMERGE_SCREENSHOT_WIDTH=1600 \
      OXIDEMERGE_SCREENSHOT_COMMAND=$steps "$bin" "$@" >/dev/null 2>"$log" &
    local pid=$! deadline=$((SECONDS + 120))
    while kill -0 "$pid" 2>/dev/null && [ "$SECONDS" -lt "$deadline" ]; do
      sleep 0.25
    done
    if kill -0 "$pid" 2>/dev/null; then
      kill -KILL "$pid" 2>/dev/null || true
      wait "$pid" 2>/dev/null || true
      echo "FAILED $lang/$name: OxideMerge did not finish after 120 seconds. Check the desktop session." >&2
      cat "$log" >&2
      exit 1
    fi
    wait "$pid" || status=$?
    if [ "$status" -le 1 ] && [ -s "$work/$name-$lang.png" ]; then
      mkdir -p "$output/$lang"
      mv -f "$work/$name-$lang.png" "$output/$lang/$name.png"
      echo "$output/$lang/$name.png"
    else
      echo "FAILED $lang/$name (exit $status):" >&2
      cat "$log" >&2
      failed=1
    fi
  done
}

L=samples/left R=samples/right
shot start "$recent" ""
shot dialog "$recent" "menu.open"
shot sftp-connect "$recent,$remote" "menu.open_remote"
shot text "" "" $L/src/main.rs $R/src/main.rs
shot inline "" "click:cmd.inline_view" $L/src/main.rs $R/src/main.rs
shot p4-diff "" "" --dl Depot --dr Workspace $L/src/main.rs $R/src/main.rs
shot theme-editor "" "theme.edit" $L/src/main.rs $R/src/main.rs
shot csv "" "cmd.next_diff" samples/tables/orders.oxmproj
shot three "" "" samples/three/left.txt samples/three/base.txt samples/three/right.txt
shot verify "" "click:drawer.toggle;click:analysis.merge_verification;click:analysis.preview_merge" \
  samples/three/left.txt samples/three/base.txt samples/three/right.txt
shot conflict "" "" samples/three/conflict.txt
shot p4-merge "" "" "$native_work/p4demo/tmp.4821.base.txt" "$native_work/p4demo/tmp.4821.theirs.txt" \
  "$native_work/p4demo/yours.txt" "$native_work/p4demo/tmp.4821.result.txt"
shot folder "" "" $L $R
shot docked '"folder_file_pane":true' "select:src/main.rs" $L $R
shot review "" "select:src/main.rs;click:drawer.toggle" $L $R
shot baseline "" "select:src/main.rs;click:drawer.toggle;click:baseline.title;click:impact.title;click:baseline.important;type:config;click:baseline.compare" $L $R
shot alldiffs "" "cmd.all_diffs" -r $L $R
shot sync "" "cmd.sync_folders" samples/sync/source samples/sync/destination
shot binary-compact '"text_layout":"Compact"' "" $L/bin/firmware.bin $R/bin/firmware.bin
shot binary-aligned '"text_layout":"Aligned"' "" $L/bin/firmware.bin $R/bin/firmware.bin
shot image "" "" $L/picture.png $R/picture.png
shot web "" "" samples/web/left.html samples/web/right.html
shot rules-off "" "" $L/logs/build.log $R/logs/build.log
RULES=1 shot rules-on '"rules":"Build logs"' "" $L/logs/build.log $R/logs/build.log
RULES=1 shot rules '"rules":"Build logs"' "cmd.edit_rules" $L/logs/build.log $R/logs/build.log
RULES=1 shot rules-editor '"rules":"Build logs"' "cmd.edit_rules;click:btn.edit" \
  $L/logs/build.log $R/logs/build.log
shot semantic "" "cmd.view_semantic" $L/config/app.json $R/config/app.json
shot xml-tree "" "cmd.view_tree" samples/xml/catalog-left.xml samples/xml/catalog-right.xml
shot xml-collection "" "cmd.view_tree;click:analysis.tree_matching;click:analysis.tree_keys;type:book@id;key:Escape;click:<cat:catalog>;click:analysis.tree_collection" \
  samples/xml/catalog-left.xml samples/xml/catalog-right.xml
for requested in "$@"; do
  case " ${matched[*]:-} " in
    *" $requested "*) ;;
    *) echo "Unknown guide screenshot: $requested" >&2; failed=1 ;;
  esac
done
exit $failed
