#!/usr/bin/env bash
# Checks that a version is ready to be released from a tag: the tag names the version in
# Cargo.toml, CHANGELOG.md has notes and a release date for it, and the documents no longer
# call it unreleased. CI runs it before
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

# While a version is only on main, the READMEs, the user guides, the supported formats pages and
# the header of the feature comparison say so ("0.9.13 (Unreleased)", "|0.9.13" then
# "|Unreleased" in a table, "0.9.13 版尚未發行"), in the same sentence and a few words apart.
# Those notes go before the release (see "Publish a release" in docs/development.md). The
# comparison's dated review notes below its header stay as they were written.
root=$here/..
docs=(README.md README_zh-TW.md docs/user-guide.adoc docs/user-guide.zh-TW.adoc
  docs/supported-formats.md docs/supported-formats.zh-TW.md docs/OxideMerge_Feature_Comparison.md)
notes=$(cd "$root" && perl -0777 -ne '
  BEGIN { $v = quotemeta shift @ARGV }
  my $text = $_;
  $text =~ s/\n## .*//s if $ARGV =~ /Feature_Comparison/;
  my $same = qr/(?:(?!\.\s|。)[^\n])/;
  while ($text =~ /(?<![\d.])$v(?!\d)$same{0,100}(?:\n\|$same{0,40})?(?:not released|unreleased|尚未發行)/gi) {
    my $line = 1 + (substr($text, 0, $-[0]) =~ tr/\n//);
    print "$ARGV:$line\n";
  }' "$version" "${docs[@]}")
[ -z "$notes" ] ||
  fail "These lines still call $version unreleased: ${notes//$'\n'/ }"
