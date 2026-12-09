#!/usr/bin/env bash
# Checks that a version is ready to be released from a tag: the tag names the version in
# Cargo.toml, and CHANGELOG.md has notes and a release date for it. CI runs it before
# packaging a tag; run it before you push one (make release-check). The packages themselves
# are checked after they are built, by scripts/check-release.sh.
#
#   scripts/check-version.sh VERSION [TAG] [CHANGELOG.md]
set -euo pipefail

version=${1:?usage: $0 VERSION [TAG] [CHANGELOG]}
tag=${2:-}
changelog=${3:-CHANGELOG.md}
here=$(dirname "$0")

fail() {
  if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::error::$1"; else echo "error: $1" >&2; fi
  exit 1
}

if [ -n "$tag" ] && [ "$tag" != "v$version" ]; then
  fail "Tag $tag does not match version $version in Cargo.toml"
fi
# The release notes come from CHANGELOG.md.
"$here/release-notes.sh" "$version" "$changelog" >/dev/null 2>&1 ||
  fail "$changelog has no section for $version"
grep -Eq "^## \[${version//./\\.}\] - [0-9]{4}-[0-9]{2}-[0-9]{2}\$" "$changelog" ||
  fail "$changelog gives no release date for $version"
