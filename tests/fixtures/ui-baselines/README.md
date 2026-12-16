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

The capture script passes `--geometry 1280x800+100+100`, so the window size and outer
corner stay the same and text antialiasing does not change between runs. `--ui-test`
also copies scenario fixtures into a private tree with fixed modification times (the
repo `samples/` tree is never written) and clears mouse hover so captures stay stable.

Linux and Windows captures are taken at 100% display scaling (1280×800 pixels); macOS ones
on a Retina display, at twice that (2560×1600). On Windows, set Settings → System → Display →
Scale to 100% before capturing or comparing; at 200% every capture is 2560×1600 and fails on
size alone.

Default tolerance: sizes must match; at most 0.2% of pixels may differ; mean absolute
channel delta ≤ 3. Override with `--diff-tolerance-ratio` / `--diff-tolerance-mean`.

Baselines are optional in git until a platform owner captures them; CI should only fail
on scenarios that already have a committed baseline.
