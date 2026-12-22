#!/usr/bin/env bash
# Decides which checks the daily CI run needs for the files changed since the last run that
# passed (the `changes` job of .github/workflows/ci.yml). Reads one path per line, both names of
# a renamed file included; lists them on standard error, and prints `code=true|false` and
# `docs=true|false` on standard output. code runs the build and the tests (the document tests
# among them), docs the document tests and the HTML render of the guides
# (`make docs-check`, scripts/docs-html.sh). i18n::tests::ci_runs_the_document_checks_for_each_kind_of_change
# checks the cases.
#
#   jq -r '.files[] | .filename, (.previous_filename // empty)' compare.json |
#     scripts/classify-changes.sh
set -euo pipefail

code=false docs=false
while IFS= read -r f; do
  [ -n "$f" ] || continue
  echo "$f" >&2
  case "$f" in
    .github/workflows/ci.yml | scripts/classify-changes.sh) code=true docs=true ;;
    Cargo.toml | Cargo.lock) code=true ;;
    deny.toml) ;;
    # Read by the document tests: the documents, the pictures and files they link to, and the
    # list of pictures the screenshot script takes. The PDFs and their theme are made from the
    # guides.
    docs/dist/* | docs/pdf/*) ;;
    README.md | README_zh-TW.md | CHANGELOG.md | SECURITY.md | samples/README.md | \
      samples/web/README.md | samples/jobs/README.md | \
      docs/* | scripts/doc-screenshots.sh | scripts/docs-html.sh) docs=true ;;
    scripts/gui-smoke.sh | scripts/release-latest.sh) code=true ;;
    # Notes on the test files; no test reads them.
    tests/fixtures/*/README.md) ;;
    # Used only by release-tag jobs, by hand, or not by a check at all.
    scripts/* | docker/* | .github/* | LICENSE | \
      Makefile | .gitignore | .gitattributes | .vscode/* | .claude/*) ;;
    *) code=true ;;
  esac
done
printf 'code=%s\ndocs=%s\n' "$code" "$docs"
