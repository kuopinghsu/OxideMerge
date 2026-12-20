#!/usr/bin/env bash
# Renders both user guides as HTML pages, with their pictures, so that the headings, tables and
# pictures can be looked at in a browser before a release. Any Asciidoctor warning (a broken
# table, a missing attribute, a cross reference to no anchor) fails it. The PDF files are made by
# scripts/build-user-guide.sh instead; nothing here is committed.
#
#   scripts/docs-html.sh [OUTPUT]      (default target/docs-html; make docs-html)
#
# Needs asciidoctor (gem install asciidoctor). The CI Documents job runs it with the version
# the PDF build pins.
set -euo pipefail

out=${1:-target/docs-html}
[ -f docs/user-guide.adoc ] || { echo "run this from the project folder" >&2; exit 2; }
command -v asciidoctor >/dev/null ||
  { echo "docs-html needs asciidoctor: gem install asciidoctor" >&2; exit 2; }

# The pages keep the guides' own relative paths: images/en/... and, for the theme picture,
# ../../../assets/themes/... from there.
rm -rf "$out"
mkdir -p "$out/docs" "$out/assets"
cp -R docs/images "$out/docs/images"
cp -R assets/themes "$out/assets/themes"
asciidoctor --failure-level WARN -D "$out/docs" docs/user-guide.adoc docs/user-guide.zh-TW.adoc
echo "$out/docs/user-guide.html"
echo "$out/docs/user-guide.zh-TW.html"
