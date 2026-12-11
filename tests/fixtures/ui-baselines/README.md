# UI screenshot baselines (R1)

Per-platform PNG baselines for `oxidemerge --ui-test` scenarios live under
`<platform>/<scenario>.png` (`macos`, `linux`, `windows`).

Capture or refresh:

```bash
make release
bash scripts/ui-test-baselines.sh target/release/oxidemerge --update text-compare
# or all scenarios:
bash scripts/ui-test-baselines.sh target/release/oxidemerge --update
```

Compare without updating (skips scenarios that have no baseline yet):

```bash
bash scripts/ui-test-baselines.sh target/release/oxidemerge
# or:
oxidemerge --diff-screenshots actual.png tests/fixtures/ui-baselines/macos/text-compare.png
```

Default tolerance: sizes must match; at most 0.2% of pixels may differ; mean absolute
channel delta ≤ 3. Override with `--diff-tolerance-ratio` / `--diff-tolerance-mean`.

Baselines are optional in git until a platform owner captures them; CI should only fail
on scenarios that already have a committed baseline.
