# Export folder review evidence

OxideMerge does not define a separate `.oxjob` kind for review bundles. Portable folder review
evidence is a **`.oxmreview`** ZIP archive (saved from the GUI or summarized on the CLI).

## Save a review bundle (GUI)

1. Finish the folder comparison.
2. Record review decisions in the review workspace.
3. Use **File → Save folder review…** (or **Save selected folder review…** on a selection).

The save dialog title includes an estimated uncompressed capture size when the comparison is ready.

## Summarize an existing bundle (CLI)

```sh
oxidemerge --review-summary path/to/review.oxmreview --report review-summary.json
```

## Compare jobs stay separate

Use `.oxjob` recipes under this folder for repeatable **compare** and **sync** workflows. Pair them
with a saved `.oxmreview` when you need both automation and review evidence.

Path placeholders in `.oxjob` files support `${env:NAME}` and `${input:NAME}`.
`${input:NAME}` reads `OXIDEMERGE_INPUT_NAME` first, then `NAME`:

```sh
export OXIDEMERGE_INPUT_LEFT=/builds/left
export OXIDEMERGE_INPUT_RIGHT=/builds/right
# or: export RELEASE_LEFT=… with ${env:RELEASE_LEFT} / ${input:RELEASE_LEFT}
oxidemerge --job samples/jobs/compare-releases.oxjob
```