## What changes

<!-- What the change does, and why. -->

## Documents

See *When a feature changes* in [docs/development.md](https://github.com/kuopinghsu/OxideMerge/blob/main/docs/development.md#when-a-feature-changes).
Tick what this change needed, or write "none" and why.

- [ ] `CHANGELOG.md`, under the unreleased version
- [ ] Both user guides, English and Traditional Chinese, with the menu names from `lang/*.json`
- [ ] The README, in both languages, if a summary there is no longer true
- [ ] The supported formats pages, the analysis guide or `SECURITY.md`, if they own what changed
- [ ] A dated review note in the feature comparison, if a rating could change
- [ ] The row of each capability the README names that changed, in `docs/feature-evidence.md`
- [ ] The samples, and every result the documents give for them, if one changed
- [ ] The pictures the change makes wrong, in `docs/images/en/` and `docs/images/zh-TW/`
- [ ] Tests for the change

## Checks

- [ ] `make docs-check`
- [ ] `make fmt-check lint test`, if code changed
