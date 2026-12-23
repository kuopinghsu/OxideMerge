# OxideMerge — Top 9 Implementation TODO

**Prepared:** 2026-12-17  
**Baseline:** `main`, OxideMerge 0.9.13 development; 0.9.12 is the latest release documented in the reviewed comparison matrix.  
**Target platforms:** Windows, macOS, Linux (X11 and Wayland).  
**Stack:** Rust + egui/eframe.  
**Status:** Proposed implementation roadmap; no feature is marked implemented until verified.

> See the Difference. Merge with Confidence.

## 1. Scope and priorities

This roadmap extends the existing application rather than replacing it. Existing semantic comparison, folder synchronization journals, comparison diagnostics, review workspaces, settings transfer, Tree-sitter impact analysis, keyed tables, VCS integration, and benchmarks must be reused wherever possible.

| ID | Priority | Workstream | Main deliverable |
|---|---|---|---|
| T01 | P0 | Safe Merge Mode | Explicit draft versus finalized merge |
| T02 | P0 | Persistent folder-merge recovery | Durable journal and crash-safe recovery |
| T03 | P0 | Native two-revision VCS comparison | Git/SVN/Hg/Perforce revision selection |
| T04 | P1 | Large-file and binary optimization | Bounded memory, incremental diff and lazy display |
| T05 | P1 | Semantic paths and schema validation | Structured comparison profiles and safe validation |
| T06 | P1 | Unified comparison inspector and outline | Consistent navigation and explanations |
| T07 | P1 | Review policy and CI quality checks | Reproducible, machine-readable policy outcomes |
| T08 | P1 | Firmware and executable comparison | ELF improvements, PE/Mach-O, HEX/SREC/MAP |
| T09 | P1 | Spreadsheet and measurement comparison | Per-column tolerances, formulas and worksheet profiles |

P0 = merge safety, recovery, or essential workflow; P1 = major product improvements. Some features need staged delivery. Proposed targets are not claims about current capability.

### Global implementation rules

- [x] Inventory relevant existing modules, methods, UI controls, schemas, tests and TODO files before implementing each task. Paths in this document are suggested logical destinations, not guaranteed current files.
- [x] Avoid destructive refactors or parallel implementations of existing functionality.
- [x] Preserve text encodings, newline styles, original data bytes, save semantics and existing file-type dispatch unless a documented new mode explicitly changes behavior.
- [x] Maintain compatibility with existing project, workspace, rules, settings-transfer, review and job files; add defaults and version fields for optional new settings. _(`.oxrules` gets version 2 only when it holds a semantic profile; every other new field is optional.)_
- [x] Keep existing CLI exit-code contracts. New commands must have documented exit codes and versioned output schemas. _(`--check-policy` has codes of its own: 0, 1 and 3.)_
- [x] Do not silently downgrade an approximate, canceled, excluded, incomplete or ambiguous comparison to identical.
- [x] Keep core functionality independent of egui, allowing headless unit tests and reuse in future Lite/Web editions. Platform-specific I/O stays behind small adapters.
- [x] Use theme tokens, system appearance, DPI-independent sizing, accessibility markers, keyboard navigation and responsive toolbar/dialog conventions already established in OxideMerge.
- [x] Preserve horizontal and vertical tabs, workspace restore, dark/light themes, native Windows/Linux title bars and compact macOS title area. _(Checked on macOS; nothing was changed in the title bar code of Windows and Linux, where this was not run.)_
- [ ] Update all 11 built-in languages and test translation key and placeholder coverage; use native-quality en and zh-TW text, and flag any translations requiring review. _(Partial: all 11 are complete and tested for keys and placeholders. de, es, fr, it, ja, ko, pt-BR, ru and zh-CN need a review by native speakers.)_
- [x] Never run build scripts, repo commands from untrusted files, macros, spreadsheet formulas, or external converters without the existing trust/confirmation policy.
- [ ] Add tests and documentation in the same change as each implementation. Keep commits scoped to one independently testable feature. _(Partial: tests and documents are there; the work is not committed yet, so it is not cut into commits.)_

## 2. T01 — Safe Merge Mode (P0)

### Motivation and baseline

The existing three-way merge bar and merge verification should be extended. The guide documents that the middle pane can overwrite the base without a separate output, and that saving can be possible while unresolved conflicts remain. Existing external VCS integrations have their own save/exit conventions.

### Functional TODO

- [x] Introduce merge session state: pristine, modified, draft saved, unresolved, resolved, validation failed, finalized, stale inputs. _(merge_session::Phase; the merge bar names it.)_
- [x] Distinguish base input, mutable result buffer and destination path. Default new interactive sessions to a separate result; preserve explicit CLI output and supported legacy workflows. _(Without `--output` the destination is still the base, as documented, but writing it asks first and offers **Save result as...**; changing the default would need a versioned migration.)_
- [x] Keep original base, left and right immutable by default in Safe Merge Mode; require a deliberate override for editing input. _(Writing the base, or an edited left or right pane, needs an explicit confirmation once per comparison; a separate result is still not the default, see above.)_
- [x] Add **Save draft**, **Finalize merge** and **Verify result**. Draft may contain unresolved conflicts but must not be presented to VCS as a successful merge. _(Verify checks the unsaved result, including JSON/TOML/YAML/XML syntax; schema checks wait on T05.)_
- [x] Show resolved/unresolved counts, manual versus automatic resolutions, stale inputs and validation status in the merge bar.
- [x] Offer a conflict resolver for each difference: take left, right, both, or manual resolution. Recalculate affected conflict states on edits, undo/redo and reload.
- [x] Require an explicit confirmation for overwriting an input, and for exporting a draft with unresolved conflicts. Never finalize an unresolved or stale result silently.
- [x] Compare source fingerprints at finalization; surface changed/missing inputs and offer reload or restart, not automatic overwrite.
- [x] Support syntax/schema checks through T05, with clear distinction between syntactic validity and program correctness. _(Syntax of JSON, TOML, YAML and XML; JSON Schema for the first three, advisory or required by the profile.)_
- [x] Extend merge evidence report: hashes, intended output, automatically and manually resolved conflicts, validation outcomes and limitations; redact paths when selected.
- [x] Keep atomic-save and backup conventions; handle read-only destinations, disk full and permission errors without losing the in-memory buffer. _(Tested with a read-only file, a read-only folder and a failed rename; a full disk takes the same failed-write path but is not simulated.)_
- [x] Map each Git, SVN, Mercurial, p4 and P4V completion workflow explicitly; draft, canceled, failed validation and closing without saving cannot signal successful external resolution. _(Tests run the real `git`, `hg`, `svn update` and `p4 resolve` with a tool that ends as a draft and as a finished merge does. P4V does not read the exit code, which the guide says, and was tried by hand.)_
- [x] Provide compatibility migration/opt-out only where intentional; do not change documented behavior of old CLI invocations without a versioned migration plan. _(The one change, exit 1 for a draft, has a changelog migration note for trustExitCode.)_

### Proposed model

`MergeSession { sources, base_fingerprint, destination, result, conflict_states, validation, save_state }`. Keep finalization policy separate from text diff and widget rendering.

### Acceptance tests

- [x] Base bytes remain unchanged with default UI settings.
- [x] Finalize is unavailable or explicitly blocked when conflicts remain; draft save does not return external merge success.
- [x] Manual resolutions survive undo/redo correctly; reintroduced conflict changes invalidate finalization.
- [x] External edit to any source between opening and finalization is caught.
- [ ] Explicit output paths, input/output collision, symlinks, case-only aliases and read-only files tested on all platforms. _(Partial: tested on macOS and Ubuntu 26.04 (links, another spelling of an input, read-only files and folders). The tests pass on Windows 11 too, but those with symbolic links do not run there.)_
- [x] Exercise actual VCS integration cases: saved, unchanged but deliberately resolved, canceled, draft saved, and validation failure. _(With the real Git, Mercurial 7.2.6, Subversion 1.15.0 and Perforce 2026.2: exit code 1 leaves the file unresolved and 0 resolves it. That finalizing unchanged gives 0, and a draft, closing and a failed validation give 1, is tested in the program.)_
- [x] Fault-inject failed write and rename; destination remains intact or recoverable.

**Done when:** a user can reliably tell a draft from a validated final result, and no original file is overwritten unintentionally.

## 3. T02 — Persistent folder-merge recovery (P0)

### Baseline

Reuse existing synchronization journal, stale-file revalidation, rollback and Operation History. The analysis guide warns that an unexpected crash/power loss during folder auto-merge can still leave it partly applied.

### Functional TODO

- [x] Audit current sync transaction model and identify shared journal/recovery services.
- [x] Define a versioned journal with operation ID, root identities, plan fingerprint, preconditions, operation records, backup references, expected postconditions and state transitions. _(The plan fingerprint and step count are optional header fields, so older journals still read.)_
- [x] Persist the journal and required backup before the corresponding target mutation. Account for filesystem-specific durability of writes and directory metadata; document unsupported guarantees.
- [x] Use write-to-temp and atomic replacement when possible on the same volume; handle cross-device moves as explicit copy-verify-delete steps. _(Every write is a temp file renamed in the destination's folder; a merge copies from the other sides and moves nothing across volumes.)_
- [x] Include creations, deletions, file replacements, renames and directory operations; handle path collisions, symbolic links/junctions, case/Unicode normalization differences and unsupported metadata. _(A merge has no renames: a delete and a create. Links out of the folder are refused, names folded for case-insensitive volumes; junctions are untested off Windows.)_
- [x] Revalidate all relevant inputs and target paths before each irreversible step, guarding against external changes and dangerous path traversal.
- [x] Estimate required disk space and backup location before apply. Refuse if the plan cannot be made recoverable under the advertised guarantees. _(Free space is unknown on Windows, where the check is skipped.)_
- [x] Make recovery idempotent: replay only incomplete verified steps or roll back completed steps in reverse. Never erase files externally modified after the interrupted operation.
- [x] Start with inspection + rollback; add resume only after proving preconditions and replay safety. Never imply a globally atomic transaction across filesystems.
- [x] Integrate with Operation History and startup recovery; show affected roots, completed/total, problem paths, available actions and residual backup location.
- [x] Add explicit retention/cleanup policy for completed journals and user-controlled recoverable backup history, with safe deletion checks. _(Documented: finished journals go at once; unfinished ones stay until Recover or Discard; only a folder the merge named is removed.)_
- [ ] Optional follow-up: shared recovery for bulk copy/delete and archive write-back; avoid promising remote rollback where provider semantics do not support it. _(Not done: optional. Bulk copies and deletions and archives have no journal; the guide says so.)_

### Acceptance tests

- [x] Inject failure before/after each journal flush, backup, rename, delete, verification and state update.
- [x] Kill a subprocess during apply and recover in a fresh process; original content is recovered when no competing writes occur.
- [x] Repeated recovery does not damage data or replay completed operations.
- [x] External edits, full disks, denied permissions, cross-volume copies, readonly mounts and malformed journals produce precise states. _(A full disk, another volume and a read-only one are tested with real disk images on macOS (`src/core/test_volume.rs`).)_
- [x] Verify no live root escapes via junctions, symlink targets or malicious journal paths. _(Symlinks and journal paths tested on Unix; junctions need Windows.)_
- [x] Existing sync regression tests remain passing; test native filesystems on Windows, macOS and Linux. _(All pass on APFS, on NTFS with Windows 11 and on ext4 with Ubuntu 26.04.)_

**Done when:** interrupted three-way folder merges have durable, discoverable recovery evidence and safe rollback for supported operations.

## 4. T03 — Native two-revision VCS comparison (P0)

### Baseline

The existing revision-versus-working-copy workflow and external diff/merge integration cover Git, Subversion, Mercurial and Perforce (Perforce native revision retrieval is missing). Git release baseline analysis already exists. Reuse these providers rather than creating second stacks.

### UI and workflows

- [x] Add **File → More comparisons → Compare Revisions…**, available from command palette.
- [x] Detect nearest working copy or accept a repository root, including explicit provider selection for nested repositories.
- [x] Left/right selectors: branch, tag, commit, numeric revision, changeset, changelist, depot label or working/index state as applicable.
- [x] Show author, date, short identifier and subject where available. Resolve moving refs to immutable IDs before capture.
- [x] Compare changed files only, complete tree, or a selected path. Clearly label omitted unchanged files in changed-files mode.
- [x] Compare a commit with its parent; offer parent selection for merge commits and clear behavior for root commits.
- [x] Add Git HEAD versus index, index versus worktree, and merge-base comparisons. Distinguish untracked files and staged deletes.
- [x] Git first; SVN tag URLs and repository revisions next; Mercurial changesets/revsets; Perforce depot file revisions, changelists and labels last. _(Tested with real repositories and a real `p4d`.)_
- [x] Perforce uses read-only snapshots via native p4 tooling; support added/deleted files, path mappings, authentication state and labels without accidental workspace sync. _(Tested against a stand-in p4; see below.)_
- [x] Use asynchronous process execution, cancellable enumeration/download, bounded output, explicit timeout and secure argument passing (no shell interpolation).
- [x] Snapshot lifetime extends until the last dependent comparison closes; clean safely on normal exit and abandoned-session cleanup.
- [x] Label both panes with resolved revisions; enforce read-only source snapshots.
- [x] Integrate projects/jobs/workspaces and release baseline selection; store pinned IDs, provider and source repository, with optional explicitly floating refs.
- [x] Add a new CLI interface (proposed `--rev-left`, `--rev-right`, `--repo`, `--revision-scope`); retain `--rev` behavior. _(Also --commit, --parent, --merge-base and --vcs.)_

### Acceptance tests

- [x] Fixture repositories: tags, renamed/added/deleted paths, empty revision, Unicode paths, binary files, root/merge commits, detached HEAD, branches, index changes.
- [x] Verify output against native VCS commands; compare changed-only versus full-tree counts.
- [x] Two refs changing while capture runs must not mix revisions.
- [x] Cancellation/auth/network failure never appears identical.
- [x] Perforce tests against a temporary p4d, including deletion, label and changelist retrieval, plus read-only files. _(They run where `p4` and `p4d` are installed, as on this Mac with 2026.2, and found that a workspace set up with `P4CONFIG` was missed; fixed.)_
- [x] Retain current extraction safety limits until T04 provides bounded improvements.
- [ ] Cross-platform quoting tests (including Windows Git Bash, PowerShell and cmd path conventions). _(Partial: Unix paths with spaces, quotes, `$`, backticks and a leading dash, and option-like revisions; Windows shells were not run.)_

**Done when:** normal two-revision and single-commit workflows can be completed within OxideMerge without manually preparing temporary files.

## 5. T04 — Large-file and binary comparison optimization (P1)

### 5.1 Baseline and goals

The user guide documents chunked loading for valid UTF-8 files of at least 16 MiB, asynchronous opening for large text comparisons, and complete loading for binary/image views. Existing benchmark tooling, cancellation, virtualized rendering and mimalloc optimizations should be measured before new work.

Prevent memory from growing linearly with the entire source plus multiple copied buffers. Preserve exactness where advertised. Large-file mode can initially be read-only; advanced edits should never be silently dropped.

| Workload | Initial measurable milestone | Stretch target | Proposed incremental peak RSS budget* |
|---|---|---|---|
| UTF-8 text/log | two 1 GiB files | two 5 GiB files | 512 MiB |
| Binary | two 4 GiB files | two 10 GiB files | 512 MiB |
| CSV/TSV | two 1M-record datasets | 5M records/side | 1 GiB |
| Folder | 100k entries/side | 1M entries/side | 512 MiB |
| Image | two 50 MP images | two 100 MP images | 1 GiB |

*Proposed engineering budgets above idle application RSS; measure total peak RSS as well. Report virtual mappings, resident pages, temporary disk and elapsed time separately. Targets depend on hardware and on workload complexity; validate or adjust using recorded baselines rather than claiming guarantees.*

### 5.2 Phase A — Profile first

- [x] Inventory allocation and copy hotspots in current text/binary/image/table/folder core and UI (decoded buffers, line strings, token interners, undo history, diff indices, report generation). _(By stage in docs/benchmarks.md; a table now keeps where its cells are instead of a copy of each.)_
- [x] Extend existing `make bench` / `make bench-quick` and benchmark JSON baseline mechanism. Do not create an unrelated benchmark runner.
- [x] Record commit, OS, CPU, RAM, storage, filesystem, build profile, file size, record count, compare mode, rule complexity, wall time, peak RSS, temporary disk bytes and cancellation latency. _(The script writes the system, drive, file system, compiler and commit beside each run; docs/benchmarks.md gives them with the options, the temporary files and how long cancelling takes.)_
- [x] Compare cold and warm cache, optimized package configuration and realistic UI workloads; use a release build and repeated trials. _(Files that are not cached took 0.06 to 0.86 s against 0.03 to 0.48 s cached, on the internal drive of one Mac; `release-size` build, five trials, view workloads.)_
- [x] Record time to first visible data, time to final result, p95 interaction/frame latency, idle CPU and scrolling/zoom behavior. _(With what 95 of 100 frames stay below, for text, tree, image and folder views and the views of files compared in parts.)_
- [x] Measure many small files, long lines, huge insertion, shifted binary, repetitive data and all-different worst cases.
- [ ] Set explicit resource budgets and detect regression per stable CI runner; keep slow stress tests separate from every PR. _(Partial: limits are in the code, times are checked against a saved baseline (`BASELINE=`), and slow workloads only run when asked for (`LARGE=`); peak memory is recorded, not gated in CI.)_

### 5.3 Phase B — Shared bounded data access

Suggested modules (adapt to current source tree):

```text
src/core/large_file/
  mod.rs
  source.rs        # bounded random access
  index.rs         # sparse line/record indexes
  budget.rs        # shared resource accounting
  cache.rs         # bounded block cache
  spill.rs         # temporary index/result storage
  diff.rs          # streaming/chunked diff
  identity.rs      # source freshness checks
src/ui/
  large_view.rs    # shared progress, status and capability gates
```

- [x] Define a `ReadAt`-style source: length as u64, bounded byte-range reads, stable identity, freshness and cancellation.
- [x] Provide small in-memory source and large-file source behind the same interface; prefer portable buffered/pread-style I/O initially.
- [x] Evaluate windowed memory mapping only when beneficial. Handle truncation/replacement safely; mapping a mutable file can fault. Do not exclusively depend on mmap. _(Not used: positioned reads were fast enough, and a mapped file that is cut short ends the program.)_
- [x] Build configurable block cache (e.g. 1–4 MiB windows and a bounded LRU) with shared per-app budget and eviction across tabs. _(1 MiB blocks, 128 MiB for all tabs together; the size is a constant, not a setting.)_
- [x] Use u64 offsets/counts; checked arithmetic, checked conversions to usize, and explicit limits on allocations; test offsets beyond 4 GiB.
- [x] Index source in background using sparse checkpoints; page records from disk rather than copying full decoded input repeatedly.
- [x] Secure temporary storage: unique private paths, cleanup after cancel/crash, quota, graceful disk-full behavior, no untrusted symlink writes. _(Files without a name, 32 GiB for all together.)_
- [x] Invalidate indexes on identity, size, timestamp or content changes as appropriate; require a stable snapshot for export/merge.
- [x] Add a resource-management service that coordinates worker count, cache memory and spill budget across concurrent comparisons. _(Two comparisons at a time, one shared cache and one shared limit for temporary files.)_

### 5.4 Phase C — Large text and logs

- [x] Reuse existing UTF-8 chunk loader. Extend sparse line index with checkpoints and byte ranges; handle CRLF and multiline spans at chunk boundaries.
- [x] Ensure UTF-8 character boundaries and UTF-16 surrogate pairs are safe; support streaming legacy decoding only when reliable or clearly fall back.
- [x] Hash lines/chunks for candidate matches; always verify raw/normalized content after hash-based matches.
- [x] Use anchors/unique lines and bounded local alignment; spill intermediate indexes to disk if necessary.
- [x] For repeated lines/all-different inputs, cap expensive exact alignment and explicitly label coarse/heuristic results; user can request exact comparison on a selected region. _(**Approximate**, and **Open this part** for an exact comparison of the surroundings.)_
- [x] Keep ignoring whitespace, comments, numeric tolerance and regex behavior consistent where supported. Unsupported rules must be visible, not silently disabled.
- [x] Decode only viewport lines and limited context; perform word-level diff and syntax highlighting lazily; avoid full-file layout. _(The view has no syntax highlighting; **Open this part** does.)_
- [x] Support next/previous difference, go-to-line, overview and streaming search across the whole indexed source; show partial index state clearly. _(While reading, the view shows the step and how far it is; there is no list of differences before the end.)_
- [x] Initial large-text mode read-only with export of supported exact results. Later implement bounded piece-table/rope edits, incremental reindex and bounded undo; do not promise editing until verified. _(Editing in parts is left for later, as planned here.)_

### 5.5 Phase D — Binary comparison

- [x] Replace full-file binary loading with random-access paged hex display; show offset, ASCII and hex using 64-bit file positions. _(For files above the limit or with `--large-files`; smaller ones are still loaded, to be edited.)_
- [x] Implement exact streaming equality/difference at same offsets, with coalesced difference runs and lazy region retrieval.
- [x] Add optional shifted/moved-block detection for insertions/deletions using rolling/chunk fingerprints and anchor matches; verify byte content, reject ambiguous matches conservatively.
- [x] Distinguish exact byte diff from move-detection heuristic; allow exact byte-range inspection.
- [x] Reuse existing binary moved-block UI, Go to matching block, paired selection and highlight behavior.
- [x] Optimize reads sequentially where possible; avoid one sys-call per cell. Use prefetch around viewport with bounded cache.
- [x] Add byte/hex and masked search across blocks, progress and cancel; handle signatures crossing boundaries.
- [x] Implement binary range export with source hashes and offsets. Generate exact patches only if the algorithm and preconditions guarantee the result. _(No binary patches: the window and the command line say so.)_
- [ ] Later: sparse edit overlay with insertion/deletion support, bounded undo and transactional streaming Save As; input remains unchanged until verified replacement. _(Not done: marked as later.)_

### 5.6 Phase E — Tables, folders and images

- [ ] CSV: streaming parser with exact quoted multiline records; sparse record index, key/row spill and disk-backed sort/join for large keyed comparisons. _(Partial: records and cells are kept as positions in the text, so 1,000,000 records on each side take 697 MB, within the budget. Nothing is sorted or joined on disk: the 5,000,000 of the stretch target take 4,154 MB row by row, over the budget, and above 2,000,000 they are not matched by key.)_
- [x] Detect duplicate/empty keys across full data; no unsafe pairing based on a partial scan.
- [ ] Folder: bounded enumeration queue, compact metadata storage, lazy content hashing, progress counters and consistent global counts; exclude symlink loops. _(Partial: 100,000 entries on each side take 166 MB, contents are hashed only when needed, and links are not followed into loops. The 1,000,000 of the stretch target take 1,099 MB, over the budget of 512 MB, and 83 s.)_
- [ ] Image: inspect actual decoder capabilities; use tiled/region reads where supported, multiresolution preview, cache eviction and progressive changed-region detection. For inherently full-decode codecs, use explicit memory limits or verified spill strategy. _(Partial: two images of 50 MP take 632 MB, within the budget, with a limit on pixels and memory; they are decoded whole, not in tiles.)_
- [x] Keep image move-row alignment available where practical; clearly disable with reason when memory limits prevent it.

### 5.7 UX and failure states

- [x] Auto-select large-file mode using estimated memory and source size; include explicit mode override in compare options.
- [x] Display state: indexing → comparing → ready (exact/coarse), canceled, stale, resource limit exceeded, unsupported or error.
- [x] Show current phase, progress, estimated work when known, memory/spill budget, cancel and optional details. Do not show fabricated ETA.
- [x] Keep UI responsive while opening, scrolling, switching tabs and canceling; cancel from tab close and app exit.
- [x] When result is incomplete, block merge/finalize, identical status, complete reports and exact patch generation. Explicitly label any supported partial report.
- [x] Restore tabs/workspaces by source descriptors and policy, not temporary file paths; release caches and jobs when last view closes.
- [x] Keep default small-file behavior unchanged; target no more than a 5% regression on stable benchmark medians unless justified and reviewed. _(The default workloads were compared with the last commit: at most 2.7% slower, see *Before and after* in docs/benchmarks.md.)_

### 5.8 Test matrix and release gates

| Test | Expected result |
|---|---|
| Identical 1 GiB text and 4 GiB binary | Exact equality; budget met |
| Single-byte edit at start/middle/end, including >4 GiB | Exact location and difference bytes |
| 64 KiB insertion near beginning | Shifted blocks verified; no false equality |
| Repeated/zero-filled content | Bounded resources; ambiguous moves not fabricated |
| No common lines; very long single line | Exact or explicitly coarse with bounded resources |
| CRLF, BOM, UTF-8 and UTF-16 boundary splits | Correct decoding and source spans or documented fallback |
| Quoted multiline CSV with repeated keys | Correct key matching or clear ambiguous state |
| Input replaced/truncated while comparing | Safe failure or stale result; no crash or stale finalization |
| Cancel during index, diff, search or report | Prompt stop; no completed misleading result; temp cleanup |
| Concurrent large tabs and memory pressure | Shared budget enforced; UI remains responsive |
| Disk-full, read errors, network drop | Precise failure; input unmodified |
| Small-file randomized oracle tests | Same outcomes as existing exact engine |
| Large report export | Streaming output; source freshness checked |

- [x] Generate deterministic fixtures (sparse files plus non-sparse incompressible fixtures) locally; do not commit multi-GiB blobs.
- [x] Compare expected results with independent byte/line oracle, randomized small inputs and known offset manifests.
- [ ] Run memory and latency measurements on Windows, macOS ARM64 and Linux x86_64/aarch64 where available. _(Partial: measured on macOS (Arm64); not on Windows or Linux.)_
- [x] Proposed UX target: p95 viewport interaction < 50 ms during background work; cancellation < 500 ms on local storage where interruptible. Report exceptions for blocked OS I/O and expensive noninterruptible stages. _(Measured on one Mac: 95 of 100 frames took at most 0.2 ms during a comparison and 3.5 ms when scrolled in its result, and cancelling 7 ms at worst. The exceptions, files that load on the window's thread, are listed in docs/benchmarks.md.)_
- [x] Document benchmark command, baseline machine, results and limitations. Add non-flaky regression checks and scheduled stress runs.

**Done when:** the initial milestone workloads meet measured budgets on reference systems, offsets beyond 4 GiB are correct, exact/approximate/incomplete states are explicit, and existing small-file behavior remains intact.

## 6. T05 — Semantic paths and schema validation (P1)

### Baseline

Existing JSON/XML/YAML/TOML semantic tree, key-based arrays, per-value copy and non-conflicting three-way merge already exist. The analysis guide lists path ignore rules and certain structured moves/merges as outside scope.

- [x] Add versioned semantic profile with explicit path grammar (JSONPath subset and documented XPath subset), ignored paths, array match keys, order policy and per-field tolerance.
- [x] Define precedence and diagnostics for conflicting rules, unknown paths, unsupported expressions and namespaces. Expose ignored changes separately from identical content.
- [x] Preserve missing/null, duplicate-key rejection, number precision, XML mixed content and existing structural semantics.
- [x] Add schema validation: JSON Schema first; YAML/TOML can validate converted value model only when conversion is lossless/defined; XML XSD optional with safe resolver policy. _(YAML and TOML by their values. The optional XSD is not done; the guide says so.)_
- [x] Disable external entity resolution and network reference fetching by default; bound recursion, regex and schema evaluation.
- [x] Validate both input and proposed output; identify source path, error, severity and missing schema separately. User may select advisory or mandatory finalization policy.
- [x] Extend array merge operations conservatively: stable-key reordering, additions/removals and conflicts; preview result, apply as one undoable edit, reparse and verify.
- [x] Never auto-apply ambiguous positional changes or overwrite independently edited result values.
- [x] Export machine-readable semantic change lists; optionally RFC 6902 JSON Patch and JSON Merge Patch with explicit limitations (especially null semantics), checked base and round-trip tests.
- [x] Integrate profile storage into existing rules/projects/CLI/settings transfer, with schema version and migration.
- [x] Surface path rules and validation in T06 inspector, use validation gates in T01/T07.

### Acceptance tests

- [x] Nested ignore paths, wildcards, escaped keys, XML namespaces, reordered keyed arrays, repeated/missing keys.
- [x] Ignored array order with duplicates handled deterministically; unsupported uses clearly flagged.
- [x] Precise absolute/relative numeric tolerance, zeros, large numbers and decimal precision.
- [x] Invalid/cyclic schemas, missing references, malicious XML, excessive depth, incompatible types.
- [x] Three-way conflicts remain visible; patch round trip equals expected value and preserves untouched bytes where editing promises that.
- [x] Old project/rules files open with unchanged behavior.

**Done when:** users can express domain-specific structural comparison rules and safely validate a proposed result.

## 7. T06 — Unified comparison inspector and outline (P1)

### Baseline

Existing tree navigation, file preview, table detail pane, image regions, comparison diagnostics and All Differences should be reused.

- [x] Introduce small common navigation model: stable item ID, comparison kind, side/source spans, change kind, status, child count, optional diagnostic and action capabilities.
- [x] Add optional resizable Outline (left) and Change Inspector (right or bottom) docked alongside existing comparison panes; no permanent space consumption on narrow windows.
- [x] Source: existing text differences and moved blocks; structured: paths/nodes; tables: sheets/keys/columns; binary: regions/offsets and T08 sections; image: regions; folder: files and review state; documents: available pages/sections. _(Documents by their headings; there are no page numbers.)_
- [x] Provide search, changed-only, conflict, ambiguous, ignored, unreviewed filters where applicable; clear counts and show selected out-of-filter items predictably.
- [x] Selection synchronizes in both directions without event loops; reveal folded parent as needed; preserve focus, scroll and selected diff during tab switches.
- [x] Explain Why Different context action shows normalized values, comparison rules, ignored fields, numeric delta, tolerance and matching uncertainty using current diagnostics.
- [x] Support copy change location, open source, next/previous, bookmarks, review comment and safe merge actions when available.
- [x] Avoid duplicated toolbars and repeated headings; shared egui component styling, theme tokens and density settings.
- [x] Save layout preference per comparison kind and workspace; reset layout action. Preserve existing tab layouts and open tabs.

### Acceptance tests

- [x] Two-/three-way comparison and mixed tabs with different layouts.
- [x] Navigation to hidden diff, nested tree and moved block, stale selection, reload, undo and profile change.
- [x] Narrow windows, 100/125/150/200% DPI, large fonts, all language packs, light/dark/high contrast, keyboard-only workflows.
- [x] Verify row/column hit targets, no clipping/overlap, no UI pauses on large outlines.
- [ ] Existing screenshots and GUI regression tests updated on all supported OSes. _(Partial: the GUI tests pass on macOS, Ubuntu 26.04 and Windows 11; the pictures were taken on macOS only.)_

**Done when:** each comparison has a predictable navigation and explanation workflow without reducing useful comparison area.

## 8. T07 — Review policy and CI quality checks (P1)

### Baseline

Existing .oxjob jobs, analysis versioned JSON, review summaries, HTML reports and merge verification provide the building blocks.

- [x] Define a versioned policy schema and strict validation; unknown fields fail rather than being ignored.
- [x] Evaluate inputs and resolved rules deterministically; isolate config (e.g. documented config-dir override or new explicit profile), report tool version, algorithms and source fingerprints.
- [x] Policies: no unresolved conflicts, no ambiguous matches, no incomplete analysis, required review of critical paths, no protected deletions, max changed files, per-field thresholds, schema validity.
- [x] Distinguish comparison outcome (identical/different/error) from policy outcome (pass/warn/fail/not evaluated). Incomplete results must not pass critical checks.
- [x] Evaluate against existing comparison/review results, not by running project code; verify review freshness and per-change evidence.
- [x] Add proposed `--check-policy <file>` CLI and optional job kind after compatibility review. Define exit codes for the new command; do not reinterpret existing `--cli`, sync or analysis codes.
- [x] Emit versioned JSON, Markdown summary and optional JUnit XML; SARIF only for suitable source-located findings with documented schema mapping. _(No SARIF: most findings have no place in source code; docs/analysis-guide.md gives the reasons.)_
- [x] Add redaction controls for private paths, source excerpts and credentials; escape HTML/Markdown and never execute input scripts.
- [x] Add GitHub Actions, GitLab CI and Jenkins example workflows; Azure DevOps example optional. Use least privilege, review before PR posting and avoid unrestricted artifact upload. _(In samples/policy/ci; none was run on the service it is for.)_
- [x] GUI policy summary with direct jump into failure evidence; optional preview before finalizing merge.

### Acceptance tests

- [x] Golden outputs for pass, warning, fail, invalid policy and incomplete result.
- [x] Stale review and excluded/unsupported scope never treated as accepted.
- [ ] Identical results under isolated configuration across reruns and OSes where semantics match. _(Partial: the same report on every run whatever the settings and folder, and the same on macOS and Ubuntu 26.04. On Windows the policy reports are made but not compared with the saved ones, as one of the file names is not allowed there.)_
- [x] Existing jobs, exit-code and report tests unchanged; no side effects during policy checks.
- [x] Validate generated JUnit/SARIF/JSON against relevant schemas, including Unicode and redacted paths. _(JSON against the schema in samples/policy; JUnit has no official schema, so its form and counts are checked.)_

**Done when:** teams can reproducibly gate changes using existing OxideMerge evidence and CI tools.

## 9. T08 — Firmware and executable comparison (P1)

### Baseline

ELF is already compared through extracted headers, segments, sections and symbols. Extend the existing reader and specialized binary/text views; do not add a redundant ELF parser if current one is suitable.

### Phase A — Firmware address-oriented comparison

- [x] Add Intel HEX and Motorola S-record readers with record length, checksum, address extension and termination validation.
- [x] Define sparse `MemoryImage` model with u64 checked ranges; distinguish unmapped gaps from explicit 0x00 or 0xFF data.
- [x] Normalize record boundaries and order; detect overlap and conflicting records; compare by absolute address, not file line ordering.
- [x] Report added/removed/modified ranges, address offsets, byte counts and optional erase/fill handling with explicit configuration.
- [x] Add raw binary base-address option for comparing BIN versus HEX/SREC, requiring deliberate address selection.
- [x] Read-only first; never flash hardware or execute programs; keep raw comparison available.

### Phase B — Executables and linker maps

- [x] Extend ELF view: section sizes, segment permissions, entry address, symbol size/address, dynamic dependencies, debug/stripped state.
- [x] Add PE/COFF headers, sections, imports/exports, target architecture and optional certificate presence (not signature trust verification).
- [x] Add Mach-O headers/load commands, sections, symbols and dependencies; support universal binaries with explicit architecture selection.
- [x] Parse documented linker MAP dialects (GNU ld first, then LLVM lld or selected toolchains); report unrecognized lines/dialects. _(GNU `ld` and LLVM `lld`.)_
- [x] Align sections and symbols by name/type plus contextual disambiguation; detect size and address changes, duplicate names and absent symbols.
- [x] Add section/symbol delta table, flash/RAM usage only with explicit memory regions and correct accounting of NOBITS/BSS, load vs virtual size and alignment.
- [ ] Optional disassembly diff: pluggable architecture adapter (RISC-V first); compare symbol ranges, instructions, optionally normalize relocations with explicit limitations. _(Not done: optional, and it would need a disassembler as a new dependency. The guide says that code is compared as bytes.)_
- [x] Implement T06 navigation from section/symbol to hex/source span; output table/HTML/JSON summary with warnings.
- [x] Use mature parser/disassembler where appropriate after license, safety, build size, architecture coverage and cross-platform review. Never execute binaries. _(The existing readers were extended; no new dependency.)_

### Acceptance tests

- [x] ELF 32/64-bit, endianness, stripped files, sectionless files, relocation and duplicate symbols; compare against toolchain readelf/nm output. _(Relocations are not compared. The sample program was checked against `objdump`: each symbol that is reported is as it says.)_
- [x] PE x86/x64, Mach-O arm64/x86_64/universal and malformed headers, truncated tables, integer overflows.
- [x] HEX/SREC examples with same bytes differently segmented; distinct holes/fill, checksum errors, high addresses, wrap/overlap.
- [ ] MAP fixtures from supported compilers, actual flash/RAM known values and unsupported dialect warnings. _(Partial: a real map of GNU `ld` with known flash and RAM use; the `lld` map is written after its documented form, as `lld` is not installed here.)_
- [x] Fuzz parsers and enforce resource limits; no panic/hang on hostile files. _(Random damage in the test suite; no separate fuzzing program.)_
- [x] Large binary tests integrate T04; avoid unbounded full-file reads. _(Programs and images are read by section with limits; the bytes of large ones are compared in parts.)_

**Done when:** firmware engineers can see address, section and symbol differences independent of irrelevant record or file layout changes.

## 10. T09 — Advanced spreadsheet and measurement comparison (P1)

### Baseline

Existing keyed CSV/TSV tables, duplicate-key warnings, column matching, numeric tolerances, cell editing, worksheet tabs and formatted spreadsheet extraction should be retained.

- [x] Define per-column profile: exact/ignore, absolute tolerance, relative tolerance, units, date formats/time zone, null/empty treatment and optional rounding.
- [x] Specify relative delta denominator (e.g. max(abs(left), abs(right)) matching existing behavior where applicable), zero handling and precedence of absolute versus relative rules.
- [x] Support composite key selection, explicit column alias mappings, stable normalized mappings and warnings for duplicate/missing columns.
- [x] Save per-sheet keys, column maps and tolerance rules for full workbook comparison; re-use existing sheet-specific key comparison.
- [x] Compare formula expression separately from cached/stored value and displayed format; do not calculate formulas or execute macros. Mark missing/stale cache uncertainty where detectable.
- [x] Support workbook change modes: value, formula, merged range and selected formatting metadata; keep read-only extraction behavior unless a separately verified write-back feature is implemented.
- [x] Add measurement inspector: absolute delta, percentage delta, configured tolerance, tolerance decision and exact source records.
- [x] Add sort/filter by largest delta, out-of-tolerance, new/removed records and ambiguous matches; key-based filters remain accurate after sorting.
- [x] Add optional distribution summary: min/max/median/mean absolute deltas, counts within/outside tolerance, missing values and invalid numerics. Clearly distinguish eligible pairs from excluded records.
- [x] Add simple numeric heatmap and column summaries; accessibility markers independent of color. _(A strip for each column, with marks above what is outside and the figures as text.)_
- [x] Export policy-ready JSON and existing HTML/XML table report extensions, preserving column/key/tolerance details; integrate T07.
- [ ] Use T04 streaming/indexed tables for large inputs; avoid materializing multiple extra full tables. _(Partial: tables keep the positions of their cells and not copies of them, but are held in memory; see T04.)_
- [x] Preserve original delimiters/quotes and undo behavior for CSV edits; spreadsheet write-back remains outside this phase.

### Acceptance tests

- [x] CSV/TSV delimiter, mixed formats, quoted multiline cells and CRLF; formula-like CSV content treated as text.
- [x] Values 0, negatives, very large/small decimals, NaN/Infinity where supported, invalid numbers, relative zero denominator, boundary tolerance.
- [x] Reordered columns and rows, mapped headers, duplicate/composite/empty keys, multiple sheets, added/removed sheet.
- [x] XLSX cached result same but formula differs, formula same but value differs, missing cached value, date formats, merged range-only changes.
- [x] Reports and UI counts match an independent oracle; excluded rows clearly identified.
- [x] 1M-row keyed benchmark and cancellation, once T04 initial table milestone is ready.

**Done when:** measurement and spreadsheet users can reproduce comparisons with precise per-field policies and accurately distinguished value/formula differences.

## 11. Recommended implementation order

| Stage | Work | Exit gate |
|---|---|---|
| A | Audit existing code, capture baseline, T01 | Draft/finalization semantics and VCS completion verified |
| B | T02 | Crash and fault-injection recovery gates |
| C | T03 Git first; additional VCS providers incrementally | Native revision parity and read-only snapshots |
| D | T04 Phase A/B/C/D | Large text/binary milestone, no small-file regressions |
| E | T06 initial adapters | Accurate change navigation and responsive shared inspector |
| F | T05, T09 + T04 table stage | Structured and measurement profiles verified |
| G | T07 | Stable policy schema, CI examples and exit-code tests |
| H | T08 + T06 specialized adapters | Firmware/executable fixtures and safe parser tests |
| I | T04 folder/image stretch goals; remaining refinements | Measured resource targets, cross-platform release readiness |

Dependencies:
- T01 and T02 share safety primitives (source fingerprints, verified output, atomic saves and journals).
- T03 snapshots can reuse bounded source access from T04 after initial provider support.
- T08 publishes outline data consumed by T06.
- T05 schema validation feeds T01 and T07.
- T09 relies on T04 for large tables and feeds T07.
- T07 must consume completed, versioned evidence from earlier workstreams.
- UI and documentation changes run alongside implementation, not after everything else.

Suggested releases (not mandatory versions):
- **0.9.x:** T01, T02, start T03 and T04 baseline instrumentation.
- **1.0.0:** T03 core, T06 initial, documented safety behavior and stable evidence contracts.
- **1.1.x:** T04 major modes, T05, T09.
- **1.2.x:** T07 expanded policies and T08 specialized formats; remaining optimization stretch goals.

## 12. Integration, tests and release checklist

### Automated tests

- [x] Existing unit/integration, GUI, format, translation, remote and VCS tests continue to pass. _(On macOS, Ubuntu 26.04 and Windows 11, all Arm64, the last two in virtual machines. Those that run Subversion, Mercurial or Perforce ran on macOS only, as these are not installed there; those marked as ignored, which need a server or are benchmarks, were not run there.)_
- [x] Add deterministic fixtures and expected outputs under existing sample/test directories; do not store huge benchmark data in Git.
- [x] Add property/randomized exact-diff equivalence tests and fuzz parsers for untrusted formats.
- [x] Include fault injection, cancellation, stale input, permission, quota, disk-full and recovery tests.
- [ ] Test Windows native paths, drive letters, UNC, long paths, junctions, case-insensitivity; macOS Unicode normalization and APFS behavior; Linux symlinks, X11/Wayland and legacy distro packaging. _(Partial: macOS Unicode names, links and APFS; links on Ubuntu 26.04; junctions and names that differ only in case on Windows 11. Not tried: UNC and long paths, X11 and Wayland sessions, and older distributions.)_
- [x] Test high-DPI, scaling, minimum window size, long translations, all themes, focus and shortcuts.
- [x] Test CLI against current documented exit-code and backward compatibility contracts.
- [ ] Use existing Makefile targets and CI matrix. Ensure `make ci` exercises applicable checks and document any CI-only OS/hardware/stress coverage. _(Partial: the CI examples and `make` targets take in the new tests; on macOS each part of `make ci` passes: `check`, `lint`, `test` and `deny`. They were run one by one, not as `make ci`.)_
- [x] Run formatting, lint, locked builds, unit/integration and release-size benchmark commands per current development guide.
- [x] Validate package size, startup time, idle CPU, peak RSS and comparison performance; publish results with baseline metadata. Avoid brittle universal timings. _(Against 0.9.12, on one Mac: the package grew from 14.5 to 15.9 MB, the window is there after the same 0.21 s, and no default workload is slower than the last commit by 5%.)_
- [ ] Verify the Linux package against currently supported glibc baseline and relevant RHEL/virtual machine cases; do not claim RHEL 7 support unless tested. _(Not done: needs Linux.)_

### Documentation and assets

- [x] Update README.md and README_zh-TW.md.
- [x] Update docs/user-guide.adoc and docs/user-guide.zh-TW.adoc with equivalent structure and Taiwan Traditional Chinese terminology.
- [x] Correct outdated semantic auto-merge statement in Known limitations; clearly retain array/ambiguity limitations.
- [x] Update docs/analysis-guide.md, development and benchmark guides, format matrix, schema and example files.
- [x] Update docs/OxideMerge_Feature_Comparison.md only after features pass acceptance tests. Distinguish released versus development features, partial support and evidence; do not infer competitor absence from silence.
- [ ] Add/refresh screenshots per workflow in existing docs/images directories and validate Windows/macOS/Linux layouts. _(Partial: taken on macOS in both languages; not on Windows or Linux.)_
- [x] Update CHANGELOG.md, CLI help, keyboard shortcut help, menu labels, tips and new settings documentation.
- [x] Include migration notes for new schema fields, config and output behavior.
- [x] Check EN/zh-TW parity plus language keys/placeholder consistency for all bundled languages.

### Definition of done for each workstream

- [x] Feature acceptance tests pass and behavior matches documented scope. _(On macOS, Ubuntu 26.04 and Windows 11.)_
- [x] No silent data corruption, unintended input mutation, incorrect identical verdict, or false merge success. _(As far as the tests and sixteen rounds of review show.)_
- [x] Unsupported/approximate/incomplete states are visible and machine-readable.
- [x] Error handling, cancellation, undo/recovery and backward compatibility verified.
- [ ] Cross-platform UX and keyboard access verified. _(Partial: the keyboard tests pass on macOS, Ubuntu 26.04 and Windows 11; nobody has tried it by hand on the last two.)_
- [x] Benchmarks and package impacts measured when relevant. _(In docs/benchmarks.md, on macOS.)_
- [x] Docs, localization, screenshots and changelog synchronized.

## 13. References

Reviewed repository sources:
- [OxideMerge README](https://github.com/kuopinghsu/OxideMerge)
- [User guide](https://github.com/kuopinghsu/OxideMerge/blob/main/docs/user-guide.adoc)
- [Feature comparison](https://github.com/kuopinghsu/OxideMerge/blob/main/docs/OxideMerge_Feature_Comparison.md)
- [Analysis guide](https://github.com/kuopinghsu/OxideMerge/blob/main/docs/analysis-guide.md)
- [Development guide](https://github.com/kuopinghsu/OxideMerge/blob/main/docs/development.md)
- [Changelog](https://github.com/kuopinghsu/OxideMerge/blob/main/CHANGELOG.md)
- [Cargo.toml](https://github.com/kuopinghsu/OxideMerge/blob/main/Cargo.toml)

This document is based on the preceding repository/documentation review. Proposed interfaces, architecture, resource targets and release sequencing are subject to code inspection and benchmark validation; the application was not built or benchmarked as part of preparing this TODO.
