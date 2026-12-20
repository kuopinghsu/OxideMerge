#!/usr/bin/env bash
# Fetches the addresses of other sites that the documents link to, which make docs-check does
# not: run it by hand before a release (make docs-links), not on every change. A site that is
# down, slow, rate limited or that refuses scripts says nothing about the link, so only an
# address that the site says does not exist (404 or 410) fails the check; the others are listed
# to look at in a browser.
#
#   scripts/check-links.sh [FILE...]   (default: the documents make docs-check reads)
#
# Placeholder hosts (localhost, a name without a dot) and example.com are left out. Links to this
# repository's own files (…/blob/main/…, …/tree/main/…, raw…/main/…) are left out:
# make docs-check checks them as local files, which may not be pushed yet. Needs curl.
set -euo pipefail

[ -f docs/user-guide.adoc ] || { echo "run this from the project folder" >&2; exit 2; }
command -v curl >/dev/null || { echo "check-links.sh needs curl" >&2; exit 2; }
if [ $# -gt 0 ]; then
  files=("$@")
else
  files=(README.md README_zh-TW.md CHANGELOG.md SECURITY.md samples/README.md docs/*.md docs/*.adoc)
fi

own='^https://(github\.com/kuopinghsu/OxideMerge/(blob|tree)/main/|raw\.githubusercontent\.com/kuopinghsu/OxideMerge/main/)'
# An address is ASCII (so 「網址）。」 ends it), ends at a character that ends it in Markdown,
# AsciiDoc or HTML, and does not end with the punctuation of the sentence around it.
urls=()
while IFS= read -r url; do urls+=("$url"); done < <(
  LC_ALL=C grep -ohE 'https?://[A-Za-z0-9._~:/?#@!$&*+,;=%-]+' "${files[@]}" |
    sed -E 's/[.,;:!?*_]+$//; s/#.*$//' |
    grep -vE "$own" |
    grep -E '^https?://[^/:]+\.[^/:]' |
    grep -vE '^https?://(127\.0\.0\.1|example\.(com|org|net))([:/]|$)' |
    sort -u
)
echo "${#urls[@]} addresses in ${#files[@]} files" >&2

# One line per address: the status (000 when no answer came), a tab, the address.
check() {
  local code
  code=$(curl -sS -o /dev/null -L --max-time 30 --retry 1 --retry-delay 2 \
    -A 'Mozilla/5.0 (compatible; documentation link check)' -w '%{http_code}' "$1" 2>/dev/null) ||
    true
  printf '%s\t%s\n' "${code:-000}" "$1"
}
export -f check

broken=0 unsure=0
while IFS=$'\t' read -r code url; do
  case "$code" in
    2??) ;;
    404 | 410)
      echo "broken ($code): $url"
      broken=$((broken + 1))
      ;;
    *)
      echo "not checked ($code, look in a browser): $url"
      unsure=$((unsure + 1))
      ;;
  esac
done < <(printf '%s\0' "${urls[@]}" | xargs -0 -n 1 -P 8 bash -c 'check "$0"' | sort -k2)

echo "${#urls[@]} addresses: $broken broken, $unsure not checked" >&2
[ "$broken" -eq 0 ]
