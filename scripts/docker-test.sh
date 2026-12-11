#!/usr/bin/env bash
# Checks OxideMerge on Linux in a Docker container, from any machine with Docker:
#
#   scripts/docker-test.sh
#
# Clippy, the test suite, the tests against real servers (OpenSSH with public keys, host
# certificates, jump hosts and keyboard-interactive through PAM; vsftpd and ProFTPD with FTP,
# FTPS and active mode; Dante and tinyproxy), a release build, and the command line and window
# checks on Xvfb. The tests are built for release, as continuous integration builds them.
#
# Cargo runs offline, from the crates already downloaded into $CARGO_HOME/registry (run
# `cargo fetch --locked` first on a new machine); only building the image needs the network.
# Build output is kept in Docker volumes between runs. Logs go to out/docker/linux/.
# Set CARGO_BUILD_JOBS to build with fewer jobs when Docker has little memory.
#
# Git Bash uses the Windows Docker CLI and Windows bind-mount sources. Direct runs under WSL
# can still use Linux Docker, or fall back to the Windows CLI when integration is disabled.
set -euo pipefail

cd "$(dirname "$0")/.."

# Convert a path for Docker bind mounts when the CLI is the Windows binary.
host_path() {
  local p=$1
  if [[ -z ${DOCKER_WIN_PATHS:-} ]]; then
    printf '%s\n' "$p"
    return
  fi
  if command -v wslpath >/dev/null 2>&1 && [[ "$(uname -r)" == *[Mm]icrosoft* ]]; then
    wslpath -w "$p"
  elif command -v cygpath >/dev/null 2>&1; then
    cygpath -am "$p"
  else
    printf '%s\n' "$p"
  fi
}

# Windows %USERPROFILE% as a Unix path (WSL /mnt/c/..., or Git Bash /c/...).
windows_userprofile() {
  local up
  if [[ -n ${USERPROFILE:-} ]]; then
    up=$USERPROFILE
  elif command -v cmd.exe >/dev/null 2>&1; then
    up=$(cmd.exe /c 'echo %USERPROFILE%' 2>/dev/null | tr -d '\r')
  elif command -v powershell.exe >/dev/null 2>&1; then
    up=$(powershell.exe -NoProfile -Command '$env:USERPROFILE' 2>/dev/null | tr -d '\r')
  else
    return 1
  fi
  [[ -n $up ]] || return 1
  if command -v wslpath >/dev/null 2>&1 && [[ "$(uname -r)" == *[Mm]icrosoft* ]]; then
    wslpath -u "$up"
  elif command -v cygpath >/dev/null 2>&1; then
    cygpath -u "$up"
  else
    return 1
  fi
}

DOCKER=(docker)
DOCKER_WIN_PATHS=
case "$(uname -s)" in
  MINGW* | MSYS* | CYGWIN*)
    DOCKER=(docker.exe)
    DOCKER_WIN_PATHS=1
    # Preserve Linux container paths and volume names when invoking the Windows CLI.
    export MSYS2_ARG_CONV_EXCL='*'
    ;;
esac
if "${DOCKER[@]}" info >/dev/null 2>&1; then
  :
elif [[ -z $DOCKER_WIN_PATHS ]] && command -v docker.exe >/dev/null 2>&1 && docker.exe info >/dev/null 2>&1; then
  # WSL without Docker Desktop WSL integration (or a broken shim): use the Windows CLI.
  DOCKER=(docker.exe)
  DOCKER_WIN_PATHS=1
else
  echo "docker-test: Docker is not available (is Docker Desktop running?)" >&2
  exit 1
fi

registry=${CARGO_HOME:-$HOME/.cargo}/registry
if [[ -n $DOCKER_WIN_PATHS ]]; then
  # Prefer the Windows host registry so mounts do not need the WSL distro share.
  if win_home=$(windows_userprofile 2>/dev/null); then
    registry=${CARGO_HOME:-$win_home/.cargo}/registry
  fi
fi
if [ ! -d "$registry/index" ] || [ ! -d "$registry/cache" ]; then
  echo "docker-test: no downloaded crates in $registry; run cargo fetch --locked first" >&2
  exit 1
fi

rm -rf out/docker/linux
mkdir -p out/docker/linux

src_mount=$(host_path "$PWD")
out_mount=$(host_path "$PWD/out/docker/linux")
reg_mount=$(host_path "$registry")

"${DOCKER[@]}" build -f docker/Dockerfile -t oxidemerge-test-linux docker
status=0
"${DOCKER[@]}" run --rm --init -e CARGO_BUILD_JOBS \
  -v "${src_mount}:/src:ro" -v "${out_mount}:/out" \
  -v "${reg_mount}:/hostreg:ro" -v oxidemerge-test-cargo:/usr/local/cargo/registry \
  -v oxidemerge-test-linux-target:/build \
  oxidemerge-test-linux bash /src/docker/linux.sh || status=1
[ "$status" = 0 ] && echo "=== docker-test passed" || echo "=== docker-test failed; logs in out/docker/linux"
exit "$status"
