# Sample comparison jobs (`.oxjob`)

These recipes use the existing OxideMerge job format. Paths are relative to the job file’s folder.
The folders and files they name are not included, so every sample exits with code 2 as it is:
copy a sample beside your own files and change its paths first. `verify-config.oxjob` also names
the compare rules set `Default`, which a new installation does not have; create it, or change
`rules` to the name or path of your own rules (`""` for none).

| File | Scenario |
|---|---|
| `compare-releases.oxjob` | Compare two release trees and write an HTML report |
| `verify-config.oxjob` | Compare configuration with blank/EOL ignored |
| `measurement-files.oxjob` | Compare structured measurement data with numeric tolerance |

Preview without running. The preview checks only that each field belongs to its job's kind; a
missing input, a missing rules set or an unset variable is found when the job runs:

```sh
oxidemerge --job samples/jobs/compare-releases.oxjob --dry-run
```

Run (writes reports beside the job when paths resolve):

```sh
oxidemerge --job path/to/your-copy.oxjob
```

Sync jobs and reports outside the job folder still need `--yes`. Review evidence bundles use `.oxmreview` from the GUI or `--review-summary` on the CLI — see [export-review-evidence.md](export-review-evidence.md) (not a `.oxjob` kind). Job paths support `${env:NAME}` and `${input:NAME}` (`OXIDEMERGE_INPUT_NAME`, then `NAME`).
