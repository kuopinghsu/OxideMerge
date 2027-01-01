# Changelog

All notable changes to OxideMerge are listed here, newest first. Each release on GitHub uses its
section of this file as the release notes.

## [0.9.14] - Unreleased

### Added

- **Windows installer.** The x64 and Arm64 installers offer current-user and all-users installation
  and create a desktop shortcut for the selected scope. Portable ZIPs are also available.

### Security

- Update the Linux D-Bus dependency `zbus` (and `zbus_macros`) to 5.19.1 to fix RUSTSEC-2026-0724,
  which could interrupt file dialog and accessibility D-Bus connections.
- Update `zbus` (and `zbus_macros`) to 5.19.2 and `zvariant` to 5.15.2 to fix RUSTSEC-2026-0740
  and RUSTSEC-2026-0741, which could use up memory or interrupt those same D-Bus connections.
- Update `zbus` and `zbus_macros` to 5.19.3 to fix a D-Bus service deadlock (RUSTSEC-2026-0752).

## [0.9.13] - 2026-12-27

### Added

- **Folder change statistics.** An optional **Changes** column shows measured line or fixed-offset
  byte changes for supported two-way full-content comparisons, with an aggregate directory
  content-change percentage, tooltips, percentage/count sorting, magnitude filters and stacked bars.
  Existing scan workers reuse existing summaries, and the default calculation policy populates
  selected and visible changed files in bounded background batches. The column menu offers all-files
  scan-time and manual policies; right-click a file to calculate or recalculate. Supported images
  show exact RGBA pixel changes, and manual quick/binary calculations use fixed-offset bytes.
  Unavailable magnitudes remain unknown. Supported three-way text comparisons show independent
  side-to-base percentages with two side-colored visual bars and original-input conflicts. Folder
  rows independently aggregate both side magnitudes. Docked preview, All Differences and detailed
  HTML/PDF/slideshow reports reuse eligible native-text alignments when the original scan digests
  and options match; summary exports do not trigger additional file reads. Custom inclusive
  percentage filters include eligible initially hidden rows; independent statistics jobs are limited
  to four across tabs. New layouts show Name, Comparison result, Changes, side sizes and Extension;
  date columns are optional. Column options are grouped under **Change statistics**. Each dash
  explains why no value is shown (one-sided, metadata method, remote, size limit, not calculated, or
  how many of a folder's files are measured). Explicit requests for a folder, a selection or every
  changed file are queued rather than refused, with progress and Cancel above the list; Cancel keeps
  measured values and pauses automatic work until resumed. Automatic batches report in the status
  bar without shifting the list. Statistics always use the listed comparison's method and rules.
  Three-way folders sum conflict counts when every file's count is known; XML reports include the
  aligned-row breakdown. Folder totals can be turned off. The status bar repeats the cursor row's
  statistics for keyboard users, three-way labels drop the conflict count and spacing before a
  narrow column cuts them, and HTML, PDF, text and XML reports state how many changed files were
  measured. Text files up to 50,000 lines (1 MiB) are measured, up from 4,000 lines, and a file over
  a limit says which one in its tooltip. With moved-line detection on, the tooltip and XML report
  say how many changed rows hold a moved line, without counting them twice. Rows sorted by Changes
  hold still under the pointer while results land, for up to a second. A file added on both sides of
  a three-way folder says it has no Base to measure against. However narrow the window, the Changes
  column keeps its values whole. A large listing re-sorts at most four times a second while results
  land, and stepping from file to file no longer recounts the listing. Every value keeps the method,
  options and file identity it was measured under, and what measured it; a value from the preview or
  All Differences is kept only when they match the listing. Tooltips name the source, and XML
  reports give each value's origin, options digest and completeness. Benchmarks of the column,
  hidden and shown on 20,000 and 100,000 files, on macOS, Linux and Windows (Windows at 20,000 files
  only), are in `docs/benchmarks.md`. They also cover ten very large changed files, six tabs
  measuring at once, and the most rows queued and workers busy at once. In Korean and Chinese the
  column's options submenu no longer has the column's own name, which stands above it in the same
  menu. The statistics' words join a label and its value with each language's own colon, as
  "對齊行數：50%" in Chinese and "Lignes alignées : 50%" in French, in tooltips, the status bar and
  reports.
- **`oxidemerge.com` for Windows.** The Windows packages have a small second program that PowerShell
  and the `cmd` prompt wait for when you type `oxidemerge`: `$LASTEXITCODE` and `%errorlevel%` hold
  the exit code of a command such as `--cli` or `--report`, and its text goes into a file, a
  variable or the next command. A window that is opened gives the prompt back at once, as before,
  except a merge with `--output`. Keep it in one folder with `oxidemerge.exe`.
- A **▾** button at the right end of the folder list's headings opens the menu that picks its
  columns, which until now only right-clicking a heading or *View → Folder → Columns* opened. The
  pictures of the folder list in the user guides and the README show it.
- The benchmarks report each workload's processor time, and how many cores it kept busy on average,
  in a *CPU time (cores)* column.
- Benchmarks of an automatic folder merge with its journal, of capturing two Git revisions whole or
  changed files only, and of checking a merge result (`folder-merge-*`, `revision-*` and
  `merge-verify-*`). `target/bench/results.md` also lists what each run reported, not only the last.
- `OXIDEMERGE_SCREENSHOT_COMMAND` has a `hover:<name>` step: the pointer rests on the named control
  or text until the picture is taken, so that its tooltip, or a menu item's submenu, is in it. A
  `right-click:<name>` step opens a context menu. The user guides gain pictures of a *Changes*
  tooltip, of the column's options in its heading's menu, of the folder list in the narrowest
  window, and of the column in a three-way folder comparison (`changes-tooltip`, `changes-options`,
  `folder-narrow` and `folder-three` in `make update-snapshots`, whose recipes can now set their
  window's size).

- **Drafts and finalized merges.** In a three-way merge the save button reads **Save draft** while
  conflicts are left and **Finalize merge** when none are. A result is finalized only when it is
  saved with no open conflict, no conflict markers, and the left, base and right files unchanged
  since they were opened; anything else is a draft, saved only after the merge bar says why and you
  confirm. Saving the result over one of its inputs (the base, when no separate output was given)
  asks once per comparison first, and offers **Save result as...** to keep the result apart; saving
  an edited left or right pane asks too. When an input changes on disk, **Use changed inputs** takes
  the files as they are now. A JSON, TOML, YAML or XML result must parse to be finalized (JSON may
  have comments and trailing commas, as `tsconfig.json` does). The merge bar counts the conflicts
  resolved by hand and the changes applied automatically, and **Verify** checks the unsaved result,
  with **Export evidence...** writing a JSON report of input and result digests, the resolutions and
  the verification (paths can be hidden).
- **Interrupted folder merges can be undone.** An automatic three-way folder merge now writes a
  recovery journal to the `merge-recovery` folder of the settings folder, flushed to disk before
  each change. When OxideMerge ends during a merge, **Tools → Operation History** lists it, and
  **Recover** (or `--merge-recover` on the command line) puts back what the merge wrote, leaving any
  file changed since as it is. A merge whose journal cannot be written does not start, nor does one
  for which the destination's volume lacks the room for the merged files and the copies kept to undo
  it. The journal names the plan it carries out (a fingerprint and its number of steps), and the
  history shows how far it got. Recovering twice is harmless, a step that failed in a folder that
  could not be written leaves nothing to put back, and a link out of the merged folder is never
  written or recovered through.
- **Two-revision compare**, in *File → More comparisons → Compare two revisions...* and on the
  command line: `--rev-left`/`--rev-right` compare two revisions of a file or folder with each
  other, `--commit` compares a commit with its parent (`--parent` for a merge commit, an empty side
  for a root commit), `--merge-base` compares the common ancestor of two branches with one of them,
  and `--revision-scope changed` keeps only the files that differ and counts the rest. With Git both
  sides are resolved to commits first and labeled with them; both are read-only. Recent comparisons
  remember such a compare as the path and its two revisions, shown as `repo  v1 ↔ v2`, and capture
  them again when opened, rather than listing the temporary copies; choosing one whose tab is still
  open goes to that tab. With Git a side may be `INDEX` (what is staged) or `WORKTREE` (the working
  tree, untracked files counted), for the staged changes or those not yet staged. `--repo` names the
  working copy's top folder and `--vcs git|svn|hg|p4` the system, also chosen in the window. Changed
  files only now works with Subversion, Mercurial and Perforce too. Perforce revisions (`#3`,
  `@4512`, `@label`) of a depot or workspace path are read with `p4 print`, never syncing or opening
  a file in the workspace. A capture is stopped as failed after ten minutes. A compare of two
  revisions can be saved as a project or kept in a workspace, which compare the same commits when
  reopened however branches moved (`"floating": true` resolves the names again). **Compare
  revisions** is also on the start page.
- **View → Text compare → Change signs** turns the `~`, `+`, `−`, `↕` and `!` signs beside the line
  numbers of changed lines on or off. They are off by default, which gives the gutter its width
  back, and always on with High contrast, where the kind of change must not rest on color alone.
- The command palette also matches the English names of commands and settings when the interface is
  in another language: `import` finds 匯入設定, with the English name shown dimmed beside it.
- **Export Settings…** and **Import Settings…** under **File → Settings transfer** (also in the
  command palette, and behind the **Settings transfer** button in the Options title bar) move saved
  preferences, custom comparison rules, filters, themes, and language packs between machines in one
  `.oxsettings` file. Recent comparisons, server entries, and workspaces are optional. Import backs
  up the destination settings before applying the bundle, shows the backup path, replaces earlier
  successful-import backups, and keeps open tabs in place. Export includes the Options draft still
  on screen. Imported unpacker commands start disabled, and imported language packs load after a
  restart.
- **Semantic profiles.** A small JSON file, or the `semantic` field of a compare rules file, says
  what does not count in one kind of JSON, XML, TOML or YAML file: paths to ignore, the key and
  order of each array, and absolute or relative tolerances on exact decimal numbers. What is left
  out is listed with its reason, so files with ignored differences do not pass for identical ones.
  Use it in the Semantic view, in folder comparisons by structure and with `--semantic-profile`.
- **JSON Schema checks.** `--schema` checks JSON, YAML and TOML files, and the inputs or the result
  of an analysis. A schema named in a semantic profile is checked in the Semantic view and by
  *Verify result*, and can be required before a merge is finalized. Nothing is downloaded, and what
  cannot be evaluated makes the check incomplete, never valid.
- **JSON Patch files.** `--semantic` with `--json-patch` or `--merge-patch` writes the changes
  between two JSON files as RFC 6902 or RFC 7396, checked by applying them in memory first.
- **Arrays with a key merge further.** *Merge non-conflicting changes* also takes elements that one
  side added, removed or moved in an array whose matching key names every element. Whatever could be
  read in two ways is still left for review.
- **Firmware and programs by address, section and symbol.** `--firmware` compares two files by what
  they hold: Intel HEX, Motorola S-record and raw images by address, whichever way their records are
  cut; ELF, PE, COFF and Mach-O programs by header, section, symbol and library; and GNU `ld` or
  LLVM `lld` maps by section, symbol and object file. `--region` counts flash and RAM in use,
  `--address-left` and `--address-right` place a raw image, `--erased` says what erased memory reads
  as and `--arch` chooses the processor of a universal Mach-O file. The report is JSON, HTML or XML.
  A file with a wrong checksum is refused, and one without its end record is never identical. The
  text view of a dynamically linked ELF program lists the libraries it needs.
- **Measurements in tables.** A table matched by key can have a rule for each column: a tolerance in
  the column's unit or in percent, a factor between two units, date formats with time offsets, texts
  that mean no value, rounding, or no comparison at all. Columns with other names on the right are
  paired by an alias. **Measurements** above the table shows for each column how many values are
  within and outside the tolerance, the median, mean and largest difference, and where in the table
  they are, and changes the tolerance there. Rows can be sorted by the largest difference and
  filtered to those **Outside tolerance**. The rules are saved in projects and as table profile
  files.
- **Formulas and formats of workbooks.** **Formulas and Formats** above the table of an Excel
  workbook lists formulas that changed apart from results that changed, with merged ranges and
  number formats, and says which stored results are missing or may be out of date.
- **Tables on the command line.** `--table` compares two CSV or TSV files or two workbooks by
  record, with `--key` or a `--table-profile`, and writes JSON, Markdown or HTML with the decision
  on each changed value and figures for each column. With a key, CSV and TSV files can be of any
  size: large ones are compared in parts that are kept in temporary files.
- **Outline and Change inspector.** *View → Outline* (Alt+O) lists what differs in a comparison of
  text, tables, structured files, documents, binary files, images or folders, and in *All
  differences*, below the headings, sheets, keys or folders it is in, with a search and filters for
  conflicts, ambiguous, ignored and unreviewed differences. For ELF, PE, COFF and Mach-O programs it
  lists the sections and symbols that differ and goes to their bytes. *View → Change inspector*
  (Alt+I) tells what changed at the selected difference and why it counts or does not: the options
  that leave it out or would, how rows and elements were paired, numeric steps, and the rules and
  schema messages of a semantic profile. *Explain why different* in the context menus opens it. The
  open panels and their sizes are kept for each kind of comparison and in workspaces; *View → Reset
  panel layout* starts afresh.
- **SVG files as images.** *Compare as → Image*, also a button above the text, and `-t image` draw
  SVG files and compare the drawings, in every view mode of an image comparison. A small drawing is
  enlarged, so that changes to an icon show, by the same factor on both sides. The drawings are
  read-only: SVG files still open, and are edited and merged, as text. Nothing is fetched, and
  linked pictures that are not drawn are named.
- **Very large files.** Two text or binary files that would take more than about 2 GiB of memory are
  compared in parts: two logs of 1 GB in about 550 MB of memory instead of 5.6 GB, two disk images
  of 4 GB in about 120 MB. The read-only view shows its progress, steps through the differences,
  searches the whole files, finds moved blocks, and writes reports, patches and byte ranges. **Open
  this part** compares the surroundings of a difference with all options. *Options → General* and
  `--large-files` choose when files are compared this way.

- **Policy checks.** `--check-policy` checks two folders, two revisions or a merge against a JSON
  file that says what a release has to meet: no conflicts, no deleted license, limits for numbers
  and tables, a schema, an accepted review and more. It writes JSON, Markdown, JUnit or HTML, tells
  what failed from what could not be looked at, and has an exit code for each. **Check a policy...**
  in the release baselines and in merge verification does the same in the window. `samples/policy`
  has examples for GitHub Actions, GitLab CI and Jenkins, and jobs have the kind `check_policy`.
- **Tags and branches of Subversion as sides.** A compare of two revisions, *Compare with revision*
  and `--rev` take a place in the repository, such as `^/tags/1.0`, `^/branches/2.x@1234` or the
  whole URL, where they took revisions of the working copy's own path only. Places in other
  repositories are refused.
- **Two revisions in jobs.** A comparison of two revisions can be saved as a job, which compares the
  same commits each time or, on request, the branches and tags as they are then. In the job file,
  `revisions` stands in place of `left`.
- **Release baselines from every version control system.** `svn:REV:PATH`, `hg:REV:PATH` and
  `p4:REV:PATH` are sources beside `git:REV:PATH`.

### Changed

- **A folder is compared with a revision by its changed files.** `--rev` and *Compare with revision*
  read only the files from Git, Subversion or Mercurial that changed since that revision, list those
  with the new and the deleted ones, and say how many unchanged files were left out. The whole
  revision was written to a temporary folder and compared, however little had changed. With 20,000
  files and one of them changed, that takes 0.14 s instead of 1.6 s with Git, 0.64 s instead of 4.5
  s with Mercurial and 0.29 s instead of 4.8 s with Subversion. `--revision-scope full` lists every
  file as before. What the version control system does not count as a change, such as line endings
  that Git converts, is no longer listed. The `.svn` or `.hg` folder of the working copy is not
  listed as new either, as `.git` was not.
- **A merge no longer replaces its base by default.** The first save of a three-way merge opened in
  the window asks for a file for the result and leaves the base as it is. It saved over the base
  file, after asking. *Options → General → Save three-way merges over the base file* brings that
  back. Merges started from the command line or by a version control tool are as they were, so no
  script has to change.
- **Moving names of Subversion and Mercurial are resolved first.** `HEAD`, `tip` and the like become
  a revision number or a changeset ID before a compare reads anything; projects and workspaces keep
  those, as they did commits of Git.
- **Large tables and images take less memory.** Comparing two tables of 1,000,000 records takes
  about half as much memory as before, and so do two images of 50 megapixels.
- **Large folders take less than half the memory.** Comparing two folders of 1,000,000 files takes
  about 510 MB instead of 1.1 GB.

- **The list of changes is in the Outline.** The *Changes* tab of a text comparison's side panel is
  gone; the Outline lists the same differences and more. The side panel is offered while a file is
  reviewed and in a three-way merge.
- **Differences of the Semantic view.** Next, previous, first and last difference go through the
  changes the *Semantic* view shows, and the toolbar counts those. They moved through the text
  behind it.
- **Images on the command line.** `--cli` compares images by their pixels, as the window does, and
  prints how many pixels differ and where. It read their bytes as text, and with `-t image` compared
  the bytes. A script that compares image files now gets `0` for two files with the same pixels,
  even where their bytes differ (a note says so, as only the first frame of an animation is
  compared), and no `--report` or `--patch` file. `-t binary` compares the bytes and `-t text` does
  as before.
- **Plugins for images.** An unpacker plugin that reads images, such as `exiftool` for the camera
  data of photos, is now used when they open in a tab, as it was in folder comparisons, the file
  compare pane and on the command line. *Compare as → Image* compares the pixels. A merge with an
  output file works on the images themselves.
- **Open all in tabs limit.** *Options → Folder* sets how many different files *Open all in tabs*
  opens at once. The default is 30; *0* opens every listed file. The button tip names the limit and
  says it can be changed in *Options → Folder*. When the limit leaves files unopened, the message
  says so too. After every listed file has been opened and those tabs are closed, *Open all in tabs*
  opens them again.
- **Faster merges of structured files with many changes.** *Merge non-conflicting changes* on JSON,
  YAML, TOML and XML files puts all the changed values in at once. It read both files again for each
  of them: 1,000 changes in a test file took 28 times as long.
- **Faster merges of large files on Arm processors.** Files are checked by their SHA-256 with the
  processor's own instructions on Apple silicon and Arm Linux too, about 10 times as fast as before.
  On an M5 Max, a folder merge that replaces three files of 32 MB takes 0.48 s instead of 3.8 s and
  its plan 0.26 s instead of 2.3 s, *Verify* of a 10 MB merge result takes 15 ms instead of 152 ms,
  and a folder comparison with many mid-sized files is 1.7 times as fast. A merge of many small
  files waits for the drive and takes as long as before. Intel and AMD processors with these
  instructions already used them.
- **Faster two-revision compare.** Comparing two Git revisions with *Changed files only* now checks
  out every changed path in one `git checkout-index` per side, instead of two `git cat-file`
  processes per file. The Compare two revisions window starts with **Changed files only** on for
  folders, so a large repository is not copied in full unless you ask. With Subversion, Mercurial
  and Perforce only the changed files are read as well, where both revisions were copied whole. With
  20,000 files and 12 of them changed, that takes 0.7 s instead of 9.7 s with Mercurial and 0.3 s
  instead of 9.5 s with Subversion. With 1,000 files in Perforce, whose server was on the same
  computer, it takes 0.2 s instead of 50 s. When all files are compared, both sides are copied at
  the same time, and Perforce reads several files at once: 5.5 s for those 1,000.
- **Tab strip matches Chrome’s layout.** A downward pull-down on the left opens **Switch tab**
  (search, open comparisons with place/status/time and a close icon, and **Recently closed**;
  relative times freeze when the menu opens). The house button is gone; **+** after the tabs (and on
  the vertical tab sidebar) opens the start page in front of the open tabs with no Home tab on the
  strip. Choosing a tab comes back to it; Escape and Close tab do not close the comparison behind
  the start page.
- A merge started by Git, Subversion, Mercurial or Perforce, or a command-line merge with `-o`, now
  exits with code 0 only when its result was finalized. A draft saved with unresolved conflicts now
  exits with 1 and leaves the file unresolved. It used to exit with 0: a merge with `-o`, as Git
  starts one, always did, even when nothing was saved, and a Subversion or Perforce merge did
  whenever the file had changed. The Git setup in the user guide now uses
  `mergetool.oxidemerge.trustExitCode true`; with `false`, Git looks only at whether the file
  changed and takes a draft as resolved, so change an existing setting to `true`.
- Image compares can line up moved rows: **Line up moved rows**, in the compare options of an image
  compare and in **Options → Image / Binary**, compares two images of the same width row by row, as
  text is compared line by line, so content that only moved up or down, such as everything below a
  menu bar that changed height, is not marked. Each region is framed where it is on each image, and
  copying a region moves its pixels between those places. Off by default. OK in **Options** now
  compares open image compares again with its image settings, this one, the threshold and the block
  size; before, they reached only compares opened afterwards. Rows need not be the same to be lined
  up, only alike, so a screenshot taken again, its text drawn a little differently, is lined up too.
- The block size of an image compare is **Auto** by default: each comparison takes the smallest of
  4, 8, 16 and 32 pixels that makes no more than 150 regions, so neighboring changes on a screenshot
  are framed apart while changes everywhere, as text drawn again, are not split into more regions
  than can be told apart. A size set in **Options → Image / Binary** is kept.
- The window title names the active comparison on macOS, Linux and Windows alike — `old.c ↔ new.c —
  OxideMerge`, `main.rs — Three-Way Merge — OxideMerge` for a merge with a named output, or the
  workspace last opened when no comparison is shown — with a leading `*` while it has unsaved
  changes. Files with the same name add the folders that tell them apart (`old/main.rs ↔
  new/main.rs`). Titles never show credentials, URL queries or full paths, and follow the interface
  language. It shows in Alt+Tab, the taskbar and window switchers, and on macOS, where the title bar
  stays hidden, in Mission Control and the Dock's list of windows.
- Windows and Linux no longer repeat the logo and the name OxideMerge in the menu bar beside the
  native title: File starts the row. macOS keeps a compact logo there while every command fits, and
  leaves it out before any menu or icon. **Help → About OxideMerge** stays in every menu bar.
  Screenshots leave out the native title bar, so while one is taken (`--screenshot`,
  `OXIDEMERGE_SCREENSHOT`) Windows and Linux start the menu bar with that logo as well.
- Typing into the title bar's **Search commands** box, with the keyboard or the pointer on it, opens
  the command palette with what you typed, and typing goes on there; before, it took a click or
  Enter first. A text pane or field that has the keyboard keeps its typing. In a narrow window the
  box becomes a search icon in its own place, kept while other buttons give way, rather than a
  palette icon beside Help.
- The command palette no longer lists names whose letters only turn up scattered inside other words:
  after its first character, what you type matches right after the last match or at the start of a
  word. `image` finds Compare as: Image but no longer Ignore comment changes, while initials such as
  `nd` for Next Difference still work. Chinese and Japanese match any of their characters.
- Image comparisons keep the images in view: dragging, scrolling and zooming stop where a zoomed-in
  image's edge meets the view's edge, and an image smaller than the view stays centered in it.
- On Windows the interface and code text look the size and weight they do on macOS. The interface is
  Segoe UI at 9.75 pt (13 points, as San Francisco on macOS; was 10.5 pt). Code is Cascadia Mono at
  9 pt (12 points, as SF Mono on macOS; was 11 pt), drawn at weight 300 rather than regular, as SF
  Mono is: regular Cascadia Mono drew two thirds more ink than SF Mono, and at 300 it draws within a
  twentieth of it. Where Cascadia Mono is missing, Consolas takes its place, drawn a twelfth larger,
  as its letters are smaller, with its lines kept 16 points apart and its line gap above the letters
  so that they sit in the middle of their rows and highlights. The changes reach code text in
  dialogs and lists too (the theme editor's preview, shortcuts in Help, file names in Synchronize
  folders, numbers in tables). A code font chosen in Options is drawn as it is. The larger text cut
  off the hex view's character column at 1280 points wide, shortened folder results and tab titles
  further, and moved every layout down. A larger Windows message font still grows the interface in
  proportion, now by quarter points. Fonts chosen in Options keep their size. Options shows and
  takes quarter-point sizes as typed (9.75, not 9.8).
- On Linux and Windows the program allocates with mimalloc. A compare builds many small strings
  (lines, table cells, keys), and the system allocator is slow at that. In a 12-thread aarch64
  container, a release build compares 300,000 repeated lines in 0.015 s instead of 0.026 s, matches
  100,000 keyed rows in 0.100 s instead of 0.154 s, and stops a match of about two million records
  in 0.232 s instead of 0.472 s.
- A folder sync plan no longer opens every file to learn its size, time and volume. macOS reads the
  directory in one bulk listing. Windows reads the directory listing and takes the volume from one
  open of that directory. A symbolic link is still read on its own, and on Windows a junction is
  too. On the Intel Core i9-12900KF, the packaged build previews a sync of two trees of 20,000 files
  in 0.65 s instead of 1.55 s.
- A folder sync plan keeps what it read by each path's bytes, not by path components, and on Linux
  it lists the names of every folder ahead, in parallel, instead of one folder at a time while it
  checks spellings. Planning a mirror of two trees of 20,000 files takes 59 ms instead of 95 ms in a
  4-core Linux virtual machine, and 126 ms instead of 152 ms on an Apple M5 Max.
- An image comparison marks the blocks that differ as it compares the pixels again, instead of going
  over every pixel a second time for them, once for each block size it tries when the size is
  automatic, as the image view's is by default. On an Apple M5 Max, comparing two 3840 × 2160 images
  takes 38–42 ms instead of about 56 ms with the automatic size, and the image-4k benchmark, at a
  fixed size, 0.079–0.080 s instead of 0.082–0.084 s.
- `--help` wraps its descriptions to the console's width, at spaces, up to 100 columns, instead of
  writing each on one line for the console to break wherever the line reaches its edge.
- `--help` names what each option takes as the user guide does, such as `--report <FILE>`,
  `--context <N>`, `--lang <CODE>` and `--dl <TEXT>`, rather than the option's own name in capitals
  (`<REPORT>`, `<CONTEXT>`, `<LANG>`, `<DL>`). No option changes what it does.
- The language files no longer have `recovery.restore` and `recovery.discard`, which nothing showed.
- A table row's key is written directly, rather than by turning the row into JSON, and an unquoted
  CSV field is copied in one piece. On that machine, 100,000 rows compared by position take 0.27 s
  instead of 0.35 s, and stopping a comparison of about two million records takes 0.85 s instead of
  0.93 s.
- *All differences* names each side with a short color mark and the side label instead of a pill,
  leaves space under the folder bar before the first card, and rounds the bottom of an open card so
  it matches the top. Collapse all no longer draws a second line under a closed card.
- The dark theme's selected-row color is darker (`#232E5A`), and the light theme's dim text
  (`#616978`) and accent (`#455ADE`) are a little darker, so secondary lines and links on a selected
  row keep a 4.5:1 contrast in both themes. A test checks it.
- Corner radii and gaps that were written as numbers in each view now come from the theme's tokens:
  row bands, selection and cursor outlines and focus rings in the text, binary and XML views,
  thumbnails and swatches in the image view, and the Markdown view's blocks.
- Lists in dialogs (diagnostics, statistics, command palette, operation history, session recovery,
  workspaces, folder sync and merge verification) grow with the interface font, up to half the
  window, so they show as many rows before scrolling at a larger size.
- **User guides.** *Troubleshooting* starts with a table of symptoms and gains sections on merging
  and finalizing, servers and revisions, and settings; each entry gives the cause, how to check it,
  the solution and the limits. The guides now say what each folder *Comparison result* means, what a
  save keeps (encoding, permissions, links) and that it does not check the file again, and what a
  settings import checks and backs up. Corrected: the input a merge result replaces does not block
  finalizing, three files without `-o` always exit with code 0, SFTP refuses to save through a
  symbolic link rather than updating its target, and portable use leaves recovery journals and
  exported themes in the user's configuration folder. The steps for merging with Subversion,
  Mercurial and Perforce now start with *Auto merge*: without it, the result lacks the changes that
  do not conflict.
- **Step-by-step workflows.** A new chapter of both user guides takes 15 tasks from start to finish,
  among them resolving a Git conflict, comparing two releases, synchronizing folders, matching a CSV
  table by key and moving settings to another computer. Each says when to use it, what you need,
  what is written, the steps, the result and what to do when something goes wrong, with files from
  `samples`. *Choosing a workflow* links to them. The guides also gain pictures of a workbook and of
  two Word documents, and say that Git puts its own conflicted file back when a merge is not
  finalized, so that a draft is lost there. Corrected: *Moved blocks* of a binary comparison is on
  by default, and the changelog link at the top of the Traditional Chinese guide works.
- **Supported formats.** The page now gives, for each file type, what is compared, whether it can be
  edited, merged and saved, and which reports it has, with a sample of each to try. New samples in
  the `formats` folders of `samples/left` and `samples/right`: OpenDocument, Rich Text, JSON Lines,
  SVG, every kind of TAR, 7z, a ZIP with a password, and one picture as JPEG, GIF, BMP, ICO, TIFF,
  WebP, TGA and PGM. Their `programs` folders have a small program built for Windows and macOS, and
  their `firmware` folders one for a board, with the maps of GNU `ld` and LLVM `lld`. Tests hold the
  page to the program. Corrected there and in the user guides: the larger of two images of one shape
  is scaled down rather than the smaller one up, `.odt` and `.rtf` files keep footnotes in the
  comparison, and a merge with `-o` compares documents as bytes and writes no result for archives.
- **README.** Both READMEs are now an overview of about half the length: what OxideMerge is for, the
  downloads, a quick start with the built-in sample and one short example, the features by goal, and
  the limits to know first, each with a link to the chapter that has the details. Details that only
  the READMEs had, such as checking a download with `SHA256SUMS` and the packages Linux needs for
  the window, are now in the user guides. Corrected: the start page's button is *Sample*, not *Open
  a sample*.
- **Command-line, job and revision documentation.** The guides list each version control system's
  revision names, say what each two-revision example compares, map the native commands to `git
  difftool`, `svn diff`, `hg` and `p4` for 0.9.12 and earlier, and give the `--merge-recover` result
  and a tested POSIX script for continuous integration. Corrected: a report or patch does not change
  the exit code, a folder with an item in *Error* exits with `2`, one analysis *mode* (not option)
  per run, the options that need or exclude others, the WinMerge switches, what `--dry-run` checks,
  and that a job can only turn switches on. `SECURITY.md` now says that a repository's own Git
  filters are not run and that Git LFS downloads nothing. `docs/terminology.md` lists the English
  and Traditional Chinese terms, and the zh-TW guide's labels match the interface.
- **Feature comparison.** Every competitor rating was checked again against the vendors' current
  documentation, and no cell is left unchecked. 18 ratings changed, 11 of them in favor of another
  product, each with its reason and most with a link. 35 rows are new, among them settings export,
  recovery after a crash, two-way synchronization, reading the revisions of each version control
  system, very large files and policy checks. OxideMerge is rated for 0.9.13, and the revision notes
  say what 0.9.12 lacks. The notes are shorter, and there is a Traditional Chinese version, which a
  test keeps equal.
- **Pictures in the user guides.** All pictures of OxideMerge are new, and three are added: vertical
  tabs, the command palette and *Comparison diagnostics*. The picture of a conflict opened by `p4
  resolve` shows that conflict rather than the start page with an error. Paths in the pictures name
  a short neutral folder. Every picture has a caption, and a text for screen readers that says what
  it shows; in the English guide that text was cut at its first comma in nine places. The files are
  about a third smaller without a pixel changed. Both guides say how the window differs on Windows
  and Linux.
- **Taking the pictures.** `make update-snapshots` takes both languages at the same time, in about a
  minute on a Mac, and tries once more when a picture does not finish. The program no longer reacts
  to the keyboard meanwhile, and gives no picture of a window that shows an error.
  `docs/images/pictures.tsv` says which build and system each picture is from, and when it was
  taken.
- **Benchmarks page.** `docs/benchmarks.md` says how every figure was made and what none of them
  covers, and separates the comparison code, the views drawn off screen and the window. New, from
  one Mac: processor time and peak memory of every default workload, text files from 100 MB to 1 GB
  with the time to the first frame and to *Cancel*, and what the journal of a folder merge, a
  captured revision and a checked merge result cost. The guides name the large comparisons that open
  in the window itself, without *Cancel*.
- **Document checks.** `make docs-check` also checks that every JSON example in the documents is a
  job, rules or theme file the program reads, or output it writes; that every `--` option they name
  exists and that both guides describe each option `--help` shows, with the value name `--help`
  gives it and its default; that the guides' pictures are the ones `scripts/doc-screenshots.sh`
  takes, in both languages, each with a caption and a text for screen readers; that the `samples`
  files the guides name exist; that an address with a link text becomes a link; that the guides' CI
  script exits with `0`, `1` and `2`; that each row of the new feature evidence register,
  `docs/feature-evidence.md`, names source files and tests that exist, and that every row of the
  feature comparison has its evidence there; and which checks the daily CI run picks for each kind
  of change, now in `scripts/classify-changes.sh`. `make docs-html` renders the guides as HTML,
  failing on an Asciidoctor warning, as the CI *Documents* job now does; `make docs-links` checks
  the links to other sites by hand. `make release-check` fails while a document still calls the
  version unreleased. A pull request template lists the documents to update.
- **Keeping the documents true.** Three more checks: every menu path the documents name is one the
  interface shows, in both languages; the guides' shortcut tables have every key of the program and
  no other; and the samples are all described and compare as `samples/README.md` says. The
  development guides say when a person checks the rest, such as the other products in the feature
  comparison, and `make release-check` fails while the comparison does not rate the new version, and
  warns when the other products were last checked before the previous release.
- **Alt+F in the guides.** Both user guides describe *View → Focus on differences*, which has hidden
  the tabs and the location pane since 0.9.11.
- **Windows shells in the guides.** Both user guides say when PowerShell, `cmd` and Git Bash wait
  for OxideMerge, give the continuous integration script for PowerShell, and list what these shells
  change in arguments. They also show the window with the title bar of Windows.

### Fixed

- An image that is taller or wider than the graphics card can take, such as a picture of a whole web
  page, no longer ends OxideMerge when it is opened. It is drawn from smaller pieces, as are all
  images with a side of more than 4,096 pixels.
- *Open all in tabs* leaves the folder comparison in front also when an archive or a large file
  opens a moment later. Its tab came to the front, so a click meant for the folder comparison could
  go to the archive's.
- A wrong password for a ZIP archive with the original ZIP encryption is always asked for again. One
  in 256 passes that encryption's own check, and the archive was then said to be corrupt.
- PDF reports draw arrows such as → also on a computer without a font that has them. They were
  printed as `?`.
- `--report` and `--patch` never replace a compared file, a file that both compared folders have, or
  each other's file. A mistyped name wrote the report over one of the compared files.
- A Git release baseline (`git:REV:PATH`) whose folder is not in the revision is refused. It was
  read as an empty folder, so every file looked added or deleted.
- What a Git release baseline cannot copy, such as a link that leads out of the folder or a
  submodule that is not checked out, is listed as excluded. It was left out without a word.
- Comparing a folder with a Mercurial revision (`--rev`) leaves out the subrepositories in it and
  names them, and one that is at another revision counts as a difference. All their files, with
  those Mercurial keeps for itself, looked new.
- On macOS, a file of a Git revision whose name is not valid UTF-8 is left out and named. It ended
  the comparison of the whole folder with an error.
- On macOS, files and folders are found in a Git revision when Git has the accents in their names
  apart from the letters. Such a folder looked new, and such a file could not be compared with a
  revision. A link with such a name that leads out of the folder is no longer listed as new.
- Where file names ignore case, as on macOS and Windows, two files of a Mercurial or Subversion
  revision whose names differ only in case are left out and named, as with Git. One replaced the
  other, and a change in it could go unnoticed.
- Several command-line comparisons started at once on a new computer no longer say that the settings
  could not be written.
- After a crash or restart, a three-way merge marks the conflicts you had settled, and not others,
  also when lines were added or taken out before them.
- A file whose name is not valid Unicode can be given on the command line. The program ended with an
  error before it started.
- *Merge non-conflicting changes* on XML files no longer loses or doubles elements when one side put
  in or took out an element. Elements are compared by place, so all that follow looked changed, and
  only a part of those changes was taken. Such changes are now left for you to decide.
- *Merge non-conflicting changes* on JSON, YAML and TOML files no longer loses or doubles the
  elements of a list without a key. When one side moved the elements and one of the changes was a
  conflict, only the rest was taken. The same happened to an element that went into a new list, or
  came from one that was removed. When both sides moved the same element, each to another place, it
  was there twice.
- In a table matched by key, *Treat numbers as equal within* from the text options no longer counts.
  It overruled the tolerance set for the table.
- A table is the same as its copy when it is matched by key and has empty rows, or records that
  share a key. Those records always counted as a difference.
- The Semantic view and `--semantic` list the changes of a long list in its order. In two files,
  element 10 came before element 2.
- In a comparison of release baselines, a file is gone when a file took the place of its folder, and
  when a folder took its own place, also when the filter leaves that one out. Such files were not in
  the report, and the baselines could count as the same.
- The `.git` file of a submodule or a linked worktree is not compared in release baselines. A
  checkout without changes differed from its own commit.
- When two release baselines cannot be compared in full, the command line says which paths were not
  assessed and why. It only exited with code 2.
- Marking one conflict of a three-way merge as resolved also marked every other conflict with the
  same text on all sides, so a merge could be finalized with conflicts nobody had looked at.
- The side panel leaves the comparison its room. The buttons of *Merge verification* and long paths
  in the baselines made it so wide that in a window of 960 points the file names in the panes ran
  into the names of the sides, and the folder list showed two letters of each name. They take more
  lines now. Where the panel lies over the comparison for want of room, the toolbar with the button
  that closes it stays in view.
- In a narrow window the side panel lay over the comparison at its first width, not the width it had
  been dragged to.
- On GNOME with Wayland, the window has a title bar in GNOME's style: its title, the buttons set in
  GNOME, and light or dark like the program. It was a bare dark strip without a title. Characters
  that GNOME's title font lacks, such as Chinese, Japanese and Korean ones, are drawn with another
  font of the system.
- On Linux, Traditional Chinese, Simplified Chinese and Korean text is drawn with the shapes of its
  region from Noto Sans CJK. It had the Japanese ones, so `，` and `。` were at the lower left in
  Traditional Chinese.
- On Windows, `Ctrl+C` at the prompt that OxideMerge was started from, or closing that terminal, no
  longer ends OxideMerge while its window is open. It ended at once, without asking about changes
  that were not saved.
- On Windows, a folder given by a relative path is compared whole when the full path of a file in it
  is longer than 260 characters. Such a file could not be read.
- In the shell of Git for Windows, a path such as `/c/data/a;b.txt` names the file on that drive.
  The shell does not translate one that has a `;` or a `=` in it, and OxideMerge did not find the
  file.
- On Windows, a new file is written where its path is longer than the old 260-character limit: a
  report, a patch, a merged result saved under a new name, and a deleted file that undoing a folder
  merge brings back. Writing it failed, while comparing and synchronizing such folders worked.
- On Windows, a maximized window still fills the screen after the display scale goes down, for
  example from 200% to 100%. It ended a few pixels past the top left corner, with a strip of the
  desktop left at the right and the bottom.
- The captions of the toolbar's groups stand on one line. Those with a letter that reaches below it,
  such as **Compare**, **Merge** and **Copy**, sat a little higher than **Edit** and **View**.
- In a three-way merge, the text that says where the result is saved keeps clear of the **Finalize
  merge** button. It almost touched it.
- A long status line ends in an ellipsis before the interface language at its right, with the whole
  line in its tooltip, rather than running over it in a narrow window or with a large font.
- The title bar keeps its search icon in the narrowest window in German and Spanish too, whose menu
  titles took its room.
- On the start page the path fields start at one edge with a large font, however long the names of
  the sides are.
- An image that an unpacker plugin read opens from a saved folder review, and shows in the file
  compare pane there. A review keeps the text, and it was opened as an image, which failed.
- Tracked changes in `.odt` and `.rtf` files are read as accepted, as in Word files. Text shown as
  deleted was compared as if it were still there, and so were the names and dates of the changes of
  an `.odt` file.
- *Save* works in the tab that compares archives, or a folder fetched from a server, after you copy,
  delete or merge files there. It was greyed out and its key did nothing; only *Save all* wrote the
  changes.
- A changed JPEG image can be saved. Saving always failed with an error about the color type
  `Rgba8`. The file is written at the quality it had (at least 75) and keeps its color profile and
  its EXIF data, such as the rotation; a gray one stays gray, and what is transparent becomes white.
- A changed `.pbm`, `.pgm`, `.ppm` or `.pnm` image stays the kind of Netpbm file it was, plain text
  or binary, instead of becoming a PAM file that some programs do not open under these names.
- A screen reader names every field you type or choose in, by the caption beside it: the server
  connection form, *Select files or folders*, *Compare with revision*, *Compare two revisions*,
  *Save as job*, Options, the rules and theme editors, the find bars, and the small dialogs. It read
  out only what a field held, and nothing for an empty one, or read a long tooltip in place of the
  name, as for the fonts in Options. The path fields are named by their side, a line being edited by
  its side and number, and each color code in the theme editor by its color. The check boxes that
  turn a converter on in *Options → Plugins* and pick a comparison to restore have names too, and
  *Match case*, *Whole word* and *Regular expression* in the find bar go by those words rather than
  by `Aa`, `ab` and `.*`.
- In *Tools → Operation History...*, the list and the preview are as wide as their frames, so their
  scroll bars are at the right edge rather than where the longest line ends, and the dialog's help
  text names the unfinished automatic folder merges it lists too.
- The merge bar says *1 conflict not resolved* rather than *1 conflicts not resolved* when it
  explains why a result can only be saved as a draft, and a result with no file yet reads *Not saved
  · saving asks where to save* rather than naming a *Save result* button the bar does not have. The
  P4V steps in the user guides say *Finalize merge* for the same reason.
- *File → Projects and jobs → Save as job...* saves a folder opened with *Compare with revision* as
  a compare job that names the working folder and the revision (`right` and `rev`), rather than
  refusing it as a temporary copy. Two revisions, a web page or an archive are still refused, and
  the message now says which comparisons can be saved.
- In Traditional Chinese, the *Presets* submenu reads 預設集, no longer the same word as the
  *Defaults* label beside it (預設); *Reset to defaults* reads 還原預設值 in the compare options
  menu as it does in the Options dialog; and a working copy is 工作複本 everywhere.
- With *Use the KDE Plasma color scheme* on, a red, green or orange Plasma accent color no longer
  makes changed lines look removed, added or like search matches, and a grey accent no longer makes
  them look unchanged: changes keep Breeze's blue then, while the accent still colors the rest. The
  shipped *Oxygen*, *Oxygen Cold* and *Zion* themes, made from those schemes, gain the same blue for
  changes where their pale or grey focus color made changed lines nearly invisible.
- While the KDE Plasma color scheme decides light or dark, the toolbar's *Dark mode* button is
  turned off and its tooltip says why. A click changed the saved *Theme* without anything changing
  on screen, so the app was unexpectedly dark or light once the option was turned off.
- Folder merges on Windows no longer stop at the first file they change with *Access is denied* and
  undo themselves. Before writing a file, a merge keeps a copy for undo and flushes it to the disk,
  and Windows flushes a file only through a handle that may write to it, where the copy was opened
  only to read.
- The folder list's last column, usually Extension, no longer runs past the window, its heading
  uncut, on the frame after the list narrows: when the window gets narrower or the tabs' sidebar
  settles. It kept the width it had the frame before; it now takes what the other columns leave in
  the same frame, and so no longer has a resize handle at the window's edge.
- The folder list no longer cuts the Changes, Size or side Modified headings short while its last
  column has room to spare, as for *Änderungen* in German on Linux or *Modifications* in French at
  the larger fonts. The columns narrow in steps of an eighth, and the room a step left over all went
  to the last column; it now goes first to the headings that would be cut, Changes first and then
  the others from the left, the step staying as it was.
- An image compare region that covers a quarter of the image or more, as when everything below a
  change moved with it, is no longer framed from edge to edge, which marked nothing: side by side,
  its changed pixels are tinted, and the other regions keep their frames.
- Side by side, an image compare frames every difference on both images. Before, an image that
  showed only its background where the other image had something, such as a control that moved, had
  no frame there, so a difference could be framed on one side only.

- Titles and headings in Korean are semibold on macOS: Apple SD Gothic Neo names its faces only in
  Macintosh name records, which were not read. Titles in San Francisco, a variable font with no
  separate semibold file, keep their weight too.
- Help & Shortcuts no longer runs off the window: its list allowed a fixed 160 points for the rest
  of the dialog, which left the title and the Close button off the top and bottom edges at every
  interface font size. It now measures that room and keeps a margin above and below.
- *Synchronize folders* no longer runs off the window at a large interface font: its list of planned
  operations is kept short enough for the title and the Apply and Close buttons to stay on screen,
  with a margin above and below. Seen on Linux, where a point is 4/3 of a pixel and the same font
  size draws larger. In a window too short for even that, what is between the title and the buttons
  scrolls.
- The title bar's search button no longer draws its hint over the shortcut at a large interface font
  or with a long shortcut (*Ctrl+K* on Linux and Windows): the hint is cut short with an ellipsis,
  and the shortcut's box grows with its text.
- The image view's difference-region cards grow with the interface font, so their size and position
  line is no longer cut off at 1.1× and larger.
- The title bar's search button and the icons at its right end share the menus' line, instead of
  sitting 3 points lower, and the command search icon is the same 14 points as in other search
  fields.
- Rows that mix controls of different heights are centered on one line: the theme editor's header
  (the theme list beside Import, Export and Reset all), the operation history filters beside
  Refresh, and the table filters beside their toggles.
- Fields follow compact density. Path fields, search fields, and the search fields beside a
  segmented control (Help, theme editor) are as tall as the other fields and lists of the density
  instead of keeping their comfortable height.
- *Language* and *Theme* in Options share one width, so their labels line up when a language's name
  is long, as *Português (Brasil)*.
- An off switch in a drop-down list (such as the image view's options) is drawn with the outline
  color of an unchecked checkbox and a knob in the list's color; the dark knob on a dark track was
  hard to see in the dark theme. The session recovery dialog's checkboxes have the outline the other
  checkboxes have.
- Dialog spacing, field widths and labels are more even: the remote connect and sign-in fields end
  at one edge with their buttons in a column, a form label beside a multi-line control sits level
  with its first line, the compared paths in the save-job and sync dialogs start at one edge, the
  folder sync choices wrap into even columns in long languages, and empty lists show a centered note
  instead of a tall empty box.
- *Go to location* and *Select by name* have a close button in their title, as the other dialogs do,
  and the folder compare's note dialog is a modal dialog like the text view's.
- The find bar's fields in the text and binary views are as tall as the buttons beside them.
- The About dialog lists its features with bullets, and its section headings are one step smaller
  than its title.

- A folder sync plan that reused a compare's content hash no longer trusts size and modification
  time alone on Unix: a same-size rewrite that puts the modification time back is caught by the
  file's change time, so the file is read again and planned as a replace. A file that changed less
  than three seconds before the compare is read again too: a second edit in the same tick of the
  file system's clock (up to a second on HFS+) does not move the change time. Windows still has no
  change time from its directory listing and keeps the size and modification-time check.
- On Windows in Traditional Chinese, Cyrillic letters in menus, dialogs and lists are drawn with
  Segoe UI, as tall as the letters beside them. The system's interface font there, Microsoft
  JhengHei UI, has none, and they came from a thin built-in font. The same holds for any *Interface
  font* that lacks Cyrillic, Greek, Polish or Vietnamese letters, on each system with its usual
  font.
- In a narrow window or with a wide font such as DejaVu Sans, long page names in the *Options*
  dialog no longer run over the page beside them: they are shortened, with the whole name in a
  tooltip.
- *Finalize merge* no longer passes in silence over changes that do not conflict and are missing
  from the result, as when *Auto merge* was not used: it says how many there are and offers *Add
  them* and *Finalize anyway*. *Verify* and its report count them too.
- *Auto merge* chosen after a conflict was settled no longer replaces the decision with the other
  side. It adds only what the result still lacks and leaves what was decided or edited.
- A file with a line break in its name, which Unix systems allow, is no longer left out of a folder
  comparison by the filters `*` and `*.*`.
- The release report finds merge conflict markers in files whose lines end with CR alone.
- *Copy to right* and *Copy to left* copy only the difference gone to with *Next* or *Previous*, no
  longer also the lines from a selection made before up to it.
- In the *Formatted* view these two commands no longer copy a difference of the text that the view
  does not show; they are off there.
- In a table compared by key, a record that ends before a last column whose cell is empty on the
  other side is no longer different. Rows of a workbook end that way.
- On macOS, *Changed files only* no longer lists all files of a folder as new when two Git commits
  write the accents in its name in different ways.
- On Linux, one file whose name is not valid Unicode no longer keeps a folder from being compared
  between two Git revisions. The file is left out and named, as it is on macOS and Windows.
- With a wide interface font, the panel beside a comparison is as wide as its tabs. In Spanish and
  Russian its contents could lie over the edge that changes its width.
- With a wide interface font, the theme editor fits the smallest window in German. Its *Reset all*
  button did not go to the next line, and the dialog was wider than the window.
- Updated `rustix` to 1.1.7 to address RUSTSEC-2026-0486. OxideMerge does not call the affected
  functions.
- **Region cards of large images.** The list below an image comparison cut off the end of the
  figures of a region when they were long. Its cards are now as wide as they need to be.

## [0.9.12] - 2026-12-12

### Added

- `OXIDEMERGE_SCREENSHOT_COMMAND` takes several steps separated by `;`: commands, clicks on widgets
  found by name (`click:`), a file selected in a folder compare (`select:`), typed words (`type:`)
  and keys (`key:`), so documentation pictures can show panels and dialogs that no single command
  opens. `make update-snapshots` uses those steps to refresh English and Traditional Chinese user
  guide screenshots on macOS and Windows.
- Folder list columns can be chosen in *View → Folder list → Columns* or by right-clicking a column
  heading: *Comparison result*, *Modified*, *Modified on each side* (a date column per side, the
  newer side's date in its color), *Sizes* and *Extension*. *Short sizes* writes sizes as `1.2 KB`,
  with the exact number of bytes on hover. The choice is kept in the configuration.
- *Open all in tabs* on the folder compare's toolbar opens each different file the list shows (as
  its filters and search leave it) in a tab of its own, up to 30 at a time. Files already open in a
  tab from that comparison are not opened again, and the folder compare stays in front. That
  includes archives and large files, which open on another thread: a tab opened that way now knows
  which folder item it shows, so opening the item again, by this button or a double-click, goes to
  it instead of opening a second copy, and a large text file can step on to the next file.
- The file compare docked below a folder list has a header saying *Preview*, the file's name and
  *Read-only*, with *Open in tab* and *Maximize the preview* / *Show the list again*. Its share of
  the view is remembered, after a restart too, and kept when the window is resized. It also keeps
  its size from file to file: a document converted on loading, such as a .docx, no longer shrinks
  it. The pane previews text, binary and image files (the same kinds a tab would open), up to 8 MiB
  per side; a larger file, a one-sided file or a folder is not loaded there. Binary and image
  previews stay locked, with no unlock control.
- HTML reports filter differences by kind, show a difference-distribution bar under the summary
  cards when there are differences, and give each difference a stable `data-cid` fingerprint (path,
  kind and line ranges) beside the usual ordinal anchors. When a review workspace is present, the
  HTML includes aggregate review progress (*Remaining*, *Changed since review*, …) without reviewer
  names or decision text.
- Command palette entries *Show as text*, *Show as table*, *Show formatted*, *Show semantic report*
  and *Show as tree* switch a text compare to the views its files offer. They also work with
  `OXIDEMERGE_SCREENSHOT_COMMAND`, so documentation pictures can show those views.
- A panel below the Table view describes the selected cell: where it is on each side, its column,
  its record (by key when matching by key), whether it is modified, unchanged or on one side only,
  each side's whole value with what differs marked, and how much two numbers differ. It replaces the
  cell bar above the table.
- Recent comparisons can be pinned to the top of the start page, with their card's pin or a
  right-click, and given a name, which the start page, *File → Open recent* and the command palette
  show in place of the files' names. Pinned comparisons stay however many newer ones are opened, and
  when the others are cleared.
- The start page swaps its *Left* and *Right* paths with a button after the *Left* field.
- Tabs can be pinned from their right-click menu. A pinned tab stays first, shows a pin in place of
  its close button, is not closed by the middle mouse button, *Close others*, *Close tabs to the
  right* or *Close all*, and stays pinned in the next session and in saved workspaces.
- A text comparison's side drawer has a *Changes* tab that lists every difference, with its lines on
  each side and what changed; clicking one goes to it, and the list follows the current one.
- *Options → General → Editor* sets the width of the location pane's columns, the width of the band
  with the connectors between the panes, and extra space under each line of a text comparison.

- The merge bar names the file *Save result* writes to, with its whole path on hover, and says when
  the result is not saved, or that *Save result* will ask where to save it.
- *Tools → Comparison diagnostics...* shows how the current text comparison was read and matched
  (encodings, line endings, effective rules, ignored vs counted differences), with extra rows for
  Table and Tree matching when those views are open.
- *Tools → Operation History...* lists unfinished folder-sync journals and abandoned session
  snapshots so you can restore, undo or discard them while OxideMerge is already running.
- *All differences* has kind chips (*All*, *Modified*, *Added*, *Removed*, and *Conflict* in a
  three-way compare). Counts and navigation stay on differences that match the chip, including after
  copy and undo.
- *Edit → Copy change location* puts an `oxidemerge:v1:…` URI on the clipboard (`file:`, `hunk:`,
  `table:`, `tree:`, `binary:`). *Go to* (kbd:[Ctrl+G]) opens it; table and tree targets are kept
  across a loading view or a tab switch when needed.
- Job paths expand `${input:NAME}` as well as `${env:NAME}` (`OXIDEMERGE_INPUT_NAME`, then `NAME`).
- Compare-rule files (`.oxrules`) carry an optional `compare` section and a `schema_version` (newer
  versions are refused). The *Compare* chip's *Presets* submenu applies named profiles without
  changing the rules file.
- `--dry-run`, with `--job`, lists for each job the inputs, rules and outputs it would use,
  resolved, and whether it needs `--yes`, without running any of them. _Left out of these notes at
  the release; listed on December 20, 2026._

### Fixed

- The theme editor spaces its preview, section tabs and color filters more clearly, sizes preset
  rows with the interface font, and uses the type scale for color names and keys. Comparison samples
  share one row density and corner radius. *Name* / *Appearance* stay on one row without overlap,
  and Dark / Light sizing follows the segment labels. Semantic *modified* / *moved* / *unchanged*
  colors meet AA text contrast on the compare background; empty / error panels keep their actions in
  view in short panes.
- Horizontal and vertical tabs keep a short filename on the strip and list when tabs would share a
  name; *Open tabs* and the tooltip still add a short parent path. A few tabs keep natural width.
  The side drawer for *Changes*, review and verification overlays the comparison in a narrow window
  instead of squeezing the panes, and opens the hunk review panel when a reviewed file is opened
  from a folder review.
- The docked preview strip keeps Prev / Next / *Open in tab* usable when the relative path is long:
  trailing controls take their width first, and the path truncates into what remains.
- Arrow keys in a folder compare with the file pane open again move to the next or previous file
  when the docked preview is a binary file. The hex view no longer keeps Up/Down for its cursor;
  open the file in a tab to edit bytes.
- `make update-snapshots` on Windows no longer hangs after a 120-second capture timeout: Git Bash
  cannot `SIGKILL` a native `oxidemerge.exe`, so the script ends it with `taskkill`, and a
  documentation screenshot that cannot close the window still exits on a wall-clock deadline. MSYS
  no longer rewrites `OXIDEMERGE_SCREENSHOT_COMMAND` paths such as `select:src/...`.
- `make update-snapshots` also copies English captures into the top-level `images/` folder when that
  file is already used by the README (`start`, `folder`, `text`, `three`, `web`).
- Image comparison scales same-aspect images that differ only in size (for example a screenshot at
  another width) to one size before comparing, so difference markers line up on every side.
- `make update-snapshots` from PowerShell or cmd, where `bash` is WSL, now passes the screenshot
  settings through to `oxidemerge.exe` and writes the pictures on a Windows path. The window was
  opening as a normal session, saving nothing, and staying open.
- Saving a remote file in place over SFTP restores the original bytes through the same write handle
  when the upload fails after writing has started, and reports the file as only partly written when
  that restore fails. A symbolic link at the temporary path used for a parked copy is refused so the
  server's file is left unchanged.
- Folder synchronization after a Quick or Binary contents compare no longer re-reads every identical
  pair when both sides still match the size and time the compare saw and those times are old enough
  for the file system's clock (including a slow network share, probed when the sync plan is built).
  A same-size rewrite still inside the clock's resolution is hashed again. Ordinary compares do not
  write into the folders.
- Comparing a Git revision no longer runs the repository's hooks, askPass, credential helpers,
  fsmonitor, gpg helpers or custom filter drivers. The Git LFS filter is pinned to `git-lfs` when
  that program is installed, and cleared otherwise so pointer files are written as they are. LFS
  download URLs and custom transfer helpers are blocked for the export.
- Passwords and keyboard-interactive answers for SSH, and RAR archive passwords, are kept wiped from
  process memory once used, including answers left unread when a connection is cancelled.

### Changed

- `make` and `cargo build --release` reuse the previous compile, so a change does not optimize the
  whole program again. The packaged build (`make opt-size`) is unchanged: one codegen unit, fat LTO,
  and no reuse.
- The folder compare's docked preview strip shows only the relative path, difference counter,
  previous / next difference and *Open in tab*. View modes, edit toolbars and the three-way merge
  bar stay out of the preview so the list above stays dense for scanning; double-click the path to
  maximize, or open the file in a tab to merge or edit.
- The start page puts *Two-way* / *Three-way* on the compare form itself, keeps the path fields and
  *Compare* on the first screen, then a compact row of *Clipboard*, *Conflict*, *SFTP / FTP*,
  *Sample* and *Compare baselines*, with *Recent* below so a long history cannot bury those
  shortcuts.
- Screen readers name the *Important path fragments* field of the baseline panel by its caption.
- HTML reports have a cleaner summary: each card shows its total large with the label beneath, and
  the difference distribution is a row per kind of difference, its bar as long as its share of the
  largest. A folder report adds a *Change distribution*: the changed files counted by kind of file
  (source code, configuration, documentation, data, images, folders, other files), sorted by count
  with other files last.
- Whatever has the keyboard focus is outlined in the focus color, egui's own buttons, menu titles
  and check boxes too, which showed it only as faintly as the pointer over them. On macOS the title
  bar is no longer a stop for Tab.
- Small windows in long translations: the menu titles sit closer together rather than push the last
  one out of the window; the folder toolbar's chips cut their values shorter rather than take a
  second row; the merge bar shortens where the result is saved to (the full path is in its tooltip);
  the table's view toggles take a row of their own rather than lie over the filter chips; and a
  narrow pane's header shows whether it is read-only or writable as an icon when the words don't fit
  beside the side's name.
- With vertical tabs, the comparison's toolbars no longer run 8 points past the window's right edge.
- The docked file compare is a read-only preview throughout: it no longer shows the copy, merge and
  edit buttons disabled, nor the read-only locks or the line-ending choice; the line ending is shown
  as plain text. Asked to edit (a double-clicked cell, or a binary/image edit), it says the preview
  is read-only and that the file is edited in a tab, where before nothing happened.
- A spreadsheet or other table in a short pane, such as the folder compare's preview, no longer runs
  over its sheet tabs and cell details: the table takes only the room left, and the cell details
  step aside when there is no room for them and some rows. The folder list and the XML tree's
  collection table no longer run over a large preview below them either.
- The folder filter chips have a dot in the color of their kind (different, each side's only,
  identical), whether the chip is on or off.
- Selected rows of a folder list are outlined in the accent color, so they no longer look like the
  row under the pointer.
- Toolbar groups line up: every group, button, icon and label on a toolbar is centered on one line,
  in compact density too, where each group used to sit a little lower than the one before it. The
  image compare's mode switch is outlined and as tall as the groups beside it, with the same text
  size, and its *Highlight differences* toggle and comparison options are a group of their own. The
  folder compare's search field is as tall as the toolbar's buttons.
- Opening an image compare's *Comparison options* no longer stops a debug build.
- The start page's *More options* and *Clear* buttons line up with *Compare* and the *Recent*
  heading beside them, at the same compact size. A recent comparison's folders that don't fit its
  card lose their first parts (…/samples/left ↔ …/samples/right), so the ends that tell the sides
  apart stay in sight, and text that still doesn't fit ends with an ellipsis rather than being cut
  off. Rows that put a field or text beside a button center them on one line, where the button used
  to sit up to 3 pt lower: the path rows of the start page and the *Open* dialog, toasts, the
  SFTP/FTP dialog's fields, the font rows of *Options*, the *Compare with revision*, patch and
  workspace dialogs, the theme editor's colors and the semantic report's pages.
- Three-way comparisons of files and folders call their middle side *Base*, the common ancestor it
  is, in the window (header chips, the start page, folder filters and statuses such as *Base only*)
  and in reports; a conflict file without the base's text (diff2 style) still calls it *Middle*.
  Commands that name a position, such as *Copy from left to middle*, are unchanged.
- *Take left* and *Take right* in the merge bar are disabled, saying why, when the result already
  has that side's lines.
- The previous and next conflict buttons moved from the toolbar's *Merge* group to its *Differences*
  group, so that the *Merge* group only copies into the result.
- Whether a side of a text comparison can be edited (*Writable*, *Read-only*, *Read-only on disk* or
  *Compare only*) and *Modified* moved from the bar under it to its header, beside the lock, whose
  tooltip now says what a click does.

- A file dropped on a start page path field goes in that field, and one dropped elsewhere on the
  page (or anywhere on Linux, which does not say where) in the first empty field, rather than
  opening the *Select files or folders* dialog; filling the last empty field compares them. A line
  under the fields says which side still needs a path, or where nothing is found, or that they are
  ready and what kind of comparison they make. *Compare* is the main button only then.
- The start page's form no longer has a *3-way* switch of its own beside the *Start* row's: it is
  titled *3-way merge* when that is chosen, and says how it differs from *Conflict*.
- A text comparison's copy buttons that would copy into a read-only side are disabled, and say which
  side is read-only and how to unlock it. In a three-way merge, *Copy all from left to middle* and
  *Copy all from right to middle* show their keys in their tooltips.
- Recent comparison cards show the kind of comparison (files, folders, a 3-way merge, web pages,
  files on a server, or not found) before the folders the files are in.

- Optional panels are remembered per kind of view, across tabs and runs, rather than per tab: the
  side panel of folder and text comparisons (open or closed, and its width), the file compare pane
  below a folder list (its height), the file list of *All differences* (its width) and the cell
  details below a table (their height). The cell details also fold away to their heading and back,
  as the Tree view's details do.
- A toolbar too narrow for its tools keeps to one row: the groups that don't fit, from the end, go
  in a menu behind a *More tools* button at the end of the row instead of onto more rows. In a
  three-way merge, the buttons that take a side for the current difference go there before the
  conflicts left and *Save result*; in a folder comparison, the groups go there before the search
  field and the method, rules, filter and compare chips.
- Two toolbars of one view, such as a three-way merge's two, no longer share the widths each
  remembers for its groups, which could start a group on a new row when it fit.
- Compact and comfortable density each set the heights of the parts of a workspace: toolbar buttons
  26 and 32 points, tabs 30 and 36, folder rows 24 and 30, one-line table rows 24 and 32, tree rows
  22 and 28, and the status bar 22 and 28. The default, comfortable density is a little taller than
  before; compact toolbar buttons are a little lower.
- A changed line of a text comparison has a sign beside its line number, so its kind is told without
  its color: `~` changed, `+` only on the right and `−` only on the left of a two-way comparison,
  `↕` moved and `!` in an unresolved conflict, moved or not, as the Table view's records have.
- Themes have a `focus` color for the ring around the control that has the keyboard focus. It
  follows the accent unless set; the KDE Plasma colors take it from the scheme's focus decoration.
  Existing theme files are unchanged.
- The theme editor lists each color by a name in the language in use, with its theme-file key under
  it and what it is for on pointing at the name; the filter finds colors by name too. Keys and theme
  files are unchanged. *Changed* and *Low contrast* filters list only the colors set, or only those
  hard to read on what they are drawn on, each with how many there are; such a color has a warning
  giving its contrast, against what, and the least that reads well (WCAG AA). The preview shows a
  folder comparison or a table comparison as well as text.
- The Formatted view of PowerPoint presentations shows each slide as a page of its own: a card with
  the slide's heading on a band across its top, on a shaded backdrop, with room between slides. Each
  deck's slides stay whole on their own pages even where the other deck adds or removes a slide.
- The Tree view has one toolbar row: filters, search, a *Matching* menu with the key rules and what
  they paired, an *Expand* menu with the folding commands, and a *?* button with what the view pairs
  and counts. The text toolbar's counter counts tree changes there, without the line counts, and
  there is no second counter above the tree.
- The review panel of a folder comparison shows the review's progress first, with a bar and the
  files reviewed out of all of them; then the decision on the selected file; then *Next unreviewed*
  as its main button, with *Export review summary…* and *Update review inputs…* moved into a *More*
  menu. Each file counts once, as accepted, needing action or remaining, and the filters list
  exactly the files each count names. A file changed since its review counts as remaining, with a
  warning giving how many, and *Next unreviewed* now also visits files in review and those changed
  since review. The exported review summary keeps its counts and adds the panel's, under `standing`.
- The details of the selected row below the Tree view are in a pane whose top edge is dragged to
  make it taller or shorter, and whose *Details* heading folds it away and back, keeping its height.
  The height and the fold carry over to the next Tree view and the next run. It used to take a fixed
  share of the room.
- The Tree view leaves out the copy, merge and edit buttons, and those commands and keys do nothing
  there, as they would have changed the hidden text. The inline view and layout buttons are disabled
  there.
- The Table view matched by key no longer shows line counts beside its record counter, and its
  duplicate-key warnings sit on one line with *Next ambiguous row*.
- The Table view heads each pair of compared columns once, with *Left* and *Right* below the
  heading. Matched by key, the key columns come first and stay at the left edge, as they are, when
  the table is scrolled sideways; they used to be summed up in one narrow strip.
- Columns compared with each other share a width: resizing one resizes the other, and fitting gives
  both the wider width. Widths are kept when columns are hidden or shown again.
- The Table view's matching settings are two chips at the start of the row of chips, in place of
  three on a row of their own: *Match rows by*, which shows the keys and chooses them, and
  *Options*, there only when matching by key. Warnings and *Next ambiguous row* take a line only
  when there is something to say. The counter no longer shows the lines added and removed, which say
  nothing of records.
- Key columns are chosen from a list that fits in the window however many columns there are: typing
  filters it, the columns that tell every record apart are suggested, each column shows how many of
  its values are repeated or empty, and the arrow keys and Enter pick them. A column heading's
  right-click menu offers *Use as key*, *Add to keys* and *Remove from keys*. Choosing a first key
  takes the first row as the header only when it reads as names, so a file without a header keeps
  its first record; otherwise a line says so and offers *Use it as the header*.
- The AppImages are named for their machine only, as AppImages usually are:
  `oxidemerge-<version>-x86_64.AppImage` and `oxidemerge-<version>-aarch64.AppImage` instead of
  `…-linux-x64.AppImage` and `…-linux-arm64.AppImage`, and so are their `.zsync` files and the
  update information inside them. The `.tar.gz` names stay. AppImageUpdate does not find this
  release from an AppImage of an earlier release; download it once.

## [0.9.11] - 2026-12-09

### Added

- Compare PowerPoint (`.pptx`, `.pptm`, `.potx`) as extracted text or *Formatted* (slide headings,
  paragraphs, and image fingerprints), like Word. Legacy `.ppt` still needs a plugin.
- A *Compare* chip on text and folder toolbars opens a short menu of common compare options
  (whitespace, ignore case, blank lines, numbers, comments, line endings, code pages, Prettify
  JSON/XML, detect moved lines). The chip labels *Defaults*, one named change, or *Custom (N)*;
  *Reset to defaults* restores those menu fields only; *More…* opens the full Compare options. Edits
  apply to open text comparisons and to new ones, and other folder comparisons rescan with the same
  options while keeping the selected file and the docked compare when they can.
- The start page has a short *Start* row of tasks (*Files / folders*, *3-way*, *Conflict*, *SFTP /
  FTP*, *Clipboard*, *Sample*) so a common compare is one click away. Documentation screenshots of
  the start page are updated.
- *Switch tab…* (and the tab overflow control) searches and switches among open comparisons by
  basename. When tabs do not all fit, page controls bring more into view and *Show current tab*
  jumps to the active one.
- *Options → General* groups settings under *Appearance*, *Tabs*, *Editor* and *Session & safety*,
  and the Options search tip names what it searches.
- *View → Focus on differences* (`Alt+F`) hides the tabs and the location pane; `Esc` brings them
  back. _Left out of these notes at the release; listed on December 21, 2026._
- *Tab layout* (*View → Tab layout*, or *Options → General*) lists open comparisons in one
  horizontal row or in a vertical list on the left. Horizontal tabs stay as wide as their names and
  scroll sideways; *Open tabs* searches them. The vertical list can be resized or collapsed, and a
  narrow window uses the collapsed rail without changing the saved width. Switching layout keeps the
  open comparisons, their edits and their undo history. *Cancel* in Options restores the layout and
  width.
- In three-way Semantic view, preview and merge independent changes into the middle pane in one
  undoable edit. Conflicts and changes that could overwrite edits in the middle pane stay open for
  review.
- Open a worksheet from a multi-sheet workbook in its own read-only comparison and match its rows by
  key. Duplicate and empty keys are flagged, and reports include the key settings.
- Two-way synchronization for writable local folders uses a separate common ancestor folder. The
  preview shows the direction of each change and flags conflicting edits or deletions. One recovery
  journal covers changes to both folders.
- Pair a left-only file with a right-only file in a local folder comparison. The pair opens in a
  read-only comparison and can be saved with the project.
- A theme editor (*View → Theme → Edit theme colors...*, *Options → General*, or the command
  palette) changes the interface and compare-view colors of the light and dark themes in a dialog of
  its own. Each change shows in the whole application at once; *OK* saves the colors with the
  settings and *Cancel* puts back those in use before. Opened from Options, *Keep theme edits* takes
  the colors back to the options' draft. The editor closes only with its buttons, so a click beside
  it or Escape doesn't lose the edits, and quitting while it is open keeps its colors. It exports
  the light and dark colors together to one JSON theme file and imports one that has either or both,
  checking the whole file first and naming the key or color at fault when it refuses one. Theme
  files can set syntax colors by Zed's names (`comment`, `keyword`, `string`, `string.escape`,
  `type`, ...), which color highlighted code and the JSON, YAML and XML tree view, and
  `docs/theme.schema.json` lets editors complete and check theme files, and `docs/themes.md`
  describes what every color key paints.
- Thanks to [midvok](https://github.com/midvok) for recommending theme support in
  [issue #1](https://github.com/kuopinghsu/OxideMerge/issues/1).
- *Options → General* sets an *Interface font* for menus, dialogs, lists and toolbars and a *Code
  font* for the text, diff and binary views, each a family and a size in points. By default both
  follow the desktop's fonts (KDE Plasma, GNOME, fontconfig, San Francisco on macOS, and on Windows
  10.5 pt Segoe UI for the interface, Fluent's 14 px body text, larger or smaller in proportion to a
  changed message font, and 11 pt for code), found in the system and user font folders, so the
  application no longer falls back to its built-in fonts where the fonts sit at other paths, as on
  openSUSE. The family lists every installed font, fixed-width ones first for code. The size is
  typed in points, to a tenth of a point: 6 pt to 24 pt on macOS and 18 pt elsewhere for the
  interface, 6 to 40 pt for code. A *Scale* slider beside it sets the same size as 0.9×, 1×, 1.1×,
  1.3× or 1.5× the desktop's, leaving out stops that the range makes the same size. A reset button
  goes back to the desktop's font, and a sample line shows the code font. Controls, icons and the
  folder list's columns grow with a bigger interface font so its text isn't cut off, and so does the
  smallest window, up to what the screen holds. Fonts that follow the desktop follow its changes
  within a few seconds, and fonts installed while the app runs can be picked without a restart. PDF
  reports embed the same fonts where their licences allow.
- Thanks to [midvok](https://github.com/midvok) for recommending the system and custom fonts in
  [issue #2](https://github.com/kuopinghsu/OxideMerge/issues/2).
- *Themes* in the theme editor loads one of the ten themes built into OxideMerge, with both their
  light and dark colors: the two color-blind safe ones, Blue & Orange (red-green safe) and Teal &
  Rose (blue-yellow safe), and eight of distinct styles, Breeze (KDE Plasma's), Catppuccin Mocha,
  Dracula, Eldritch Cthulhu (the most colorful), GitHub, Paper (made for OxideMerge), Solarized and
  Tokyo Night. Or it loads a theme file of the `themes` folder in the settings folder, where themes
  are exported first. Each is listed with a strip of its colors, and *Themes folder* opens the
  folder. Color-blind friendly colors and high contrast still apply on top of the theme colors.
  Requested in issue #1.
- 26 theme files in `assets/themes`, each with a light and a dark appearance: four popular editor
  themes (Dracula, GitHub, Gruvbox and Atom's One), with their syntax colors; four made for
  OxideMerge (Paper, Slate, Ocean and Lavender), Paper with syntax colors in inks of its palette;
  two color-blind friendly ones, Blue & Orange for red-green and Teal & Rose for blue-yellow color
  blindness, checked under simulated color blindness; 11 converted from
  `sourcegit-org/sourcegit-theme` (MIT), with syntax colors from their own palettes added to
  Catppuccin Mocha, Eldritch Cthulhu, Nord, Solarized and Tokyo Night; and five from the KDE Plasma
  color schemes (Breeze, Breeze Classic, Oxygen, Oxygen Cold and Zion), with readability fixes to
  some diff colors, Breeze with the syntax colors of Kate's Breeze themes. `assets/themes/README.md`
  credits the sources, and its `themes.png` shows the colors of every theme, as does the user guide
  under *Theme files*. The release packages carry them, in a `themes` folder beside the program (the
  Windows .zip and Linux .tar.gz), the `Themes` folder of the macOS disk image, and
  `usr/share/oxidemerge/themes` in the AppImage (taken out with `--appimage-extract
  'usr/share/oxidemerge/themes/*'`). The .zip and .tar.gz that `make dist` builds carry the `themes`
  folder too.
- The theme editor imports SourceGit theme files, such as those of `sourcegit-org/sourcegit-theme`,
  into the light or dark appearance their window color calls for.
- *Use the KDE Plasma color scheme* (Options → General, on Linux or where `kdeglobals` exists) takes
  the colors and the light or dark appearance from the Plasma color scheme in use, and follows it
  when it changes. *Load KDE colors* in the theme editor copies the scheme to edit or export.
- The Linux AppImage carries AppStream metadata, with a description and screenshots for software
  centres and AppImageHub.
- The Linux AppImage carries update information, and each release publishes its `.AppImage.zsync`
  file beside it, so AppImageUpdate and similar tools can update it to the latest release,
  downloading only what changed.
- Side by side, the text selected with the text cursor, or without a selection the word the cursor
  is in, is highlighted wherever it appears in any pane of a text comparison. A whole word matches
  only whole words, and case matters. A word of one character, such as a single letter or a Chinese
  or Japanese character, or a number, fullwidth digits included, is highlighted only when selected.
  The highlight's color is `text_occurrence` under *Compare views* in the theme editor and theme
  files.
- The color behind selected text, columns and rows of a text comparison is `text_selection` under
  *Compare views* in the theme editor and theme files. The theme editor's preview shows both colors,
  and its filter finds the search colors by words such as "search" and "selection".
- So that the match a search is on and the other places of the same text are told at a glance from
  the lines and changed words of a compare, `text_selection` and `text_occurrence` are each plainly
  another color than all of those, than the other search matches and than each other. The built-in
  selection is violet, and the built-in highlight of the same text a soft amber. A theme that
  changes the compare views' text or background color without setting them, or whose line colors
  come close to them, gets colors made the same way: a selection from its accent, or else from
  violet or magenta, that keeps the text readable, and an amber tint of its background for the same
  text, or where its own colors are warm a shade between its background and text. Every shipped
  theme has both colors chosen this way.
- Thanks to [dmitry-ry](https://github.com/dmitry-ry) for the highlighting of matching text, the
  selection color, the find bar and dialog keyboard improvements and the combo-box pickers in [pull
  request #3](https://github.com/kuopinghsu/OxideMerge/pull/3).
- In a three-way semantic comparison, *Preview non-conflicting merge* counts the changes that can be
  applied together, and *Merge non-conflicting changes* applies them to the middle pane as one
  undoable edit. Conflicts, ambiguous matches, moves, insertions and removals at positions, and
  values already edited in the middle pane are left for review. _Left out of these notes at the
  release; listed on December 20, 2026._

### Changed

- Horizontal tabs start on the left of the row, with *Open tabs* and the new-tab controls on the
  right, so a short list does not sit in a blank band. Tabs stop shrinking once the name would
  disappear. Further comparisons scroll sideways, and each tab keeps room for a readable start of
  both sides of a comparison. A shortened name keeps most of the start of the file name and its
  extension, so two files that share an ending stay distinct, and a short end of the name when the
  width still has room. When the close control is hidden, the label uses that space so idle tabs are
  not sparse.
- The current horizontal tab uses the document surface, an accent line under it, and square bottom
  corners that meet the comparison. The others stay quiet until hovered. Dragging a tab outlines it.
  The sidebar and *Switch tab…* use the same document surface with a left accent edge, and the
  switcher names the comparison kind (text, folder, image, …). An unsaved comparison shows an accent
  dot beside the close control. The current tab, and a tab under the pointer or the keyboard, shows
  the round close control; the dot is not that control. While the row overflows, both scroll arrows
  stay in place and the one that cannot move is dimmed; when every tab fits, neither is shown. Both
  arrows always page with a single chevron. *Open tabs* always opens the switcher; when the current
  tab has left the row it is marked with the accent as a cue only. Edge fades are omitted so the
  arrows and *Open tabs* carry overflow. Both tab searches use the standard search field.
- Image comparison opens with *Highlight differences* off, so screenshots and photos keep their true
  colors until the mark is turned on.
- Refreshing a folder comparison after compare options change (the *Compare* chip, Options *Apply*,
  or F5) keeps the selection and the docked file when their paths are still in the list.
- Theme color names say what they color. *Interface*: `surface` is now `background`, `surface_alt`
  `frame_background`, `chrome` `bar_background`, `input` `view_background`, `on_accent`
  `accent_text`, `folder` `folder_icon`, `control_active` `control_pressed`, `accent_soft`
  `item_selected`, and `checker_1` and `checker_2` `transparency_checker_1` and
  `transparency_checker_2`. *Compare views*: the line colors end in `_line` (`changed_line`,
  formerly `diff`, `added_line`, `removed_line`, `missing_line`, `moved_line`, `conflict_line`,
  `ignored_line`) and those of the current difference in `_current` instead of `_sel`; the changed
  words are `changed_text`, `added_text` and `removed_text` (formerly `inline`, `inline_added` and
  `inline_removed`); `change_bar` and `conflict_bar` are `change_marker` and `conflict_marker`,
  `gutter_bg` and `text_bg` `gutter_background` and `text_background`, `cursor_row` `current_line`,
  `find_hit` `search_match`, `folder_error` `folder_error_row`, `location_bg` and `viewport`
  `overview_background` and `overview_viewport`, and `table_grid` `table_grid_line`. Theme files
  with the earlier names are not read, so rename their keys; colors changed in the theme editor
  under an earlier name go back to the theme's.
- Menus, frames, tooltips, striped rows and button groups have theme colors of their own, so a theme
  can tell them apart from the window: `menu_background` for menus, drop-down lists, the command
  palette and toasts; `frame_background` for grouped settings, pane and column headers and cards;
  `tooltip_background` and `tooltip_text`, with the hints in tooltips such as *Compact rows* in
  `tooltip_text` muted; `view_background_alt` for striped rows; and `control_group` for the track
  behind grouped buttons, darker than the window and the buttons on it. `control` now colors
  buttons, combo boxes, checkboxes, the selected segment, toggle buttons that are on and the active
  tab, toolbars and the status bar take `background`, and `bar_background` colors the title bar,
  menu bar and tab strip. A line in the `border` color parts the tab strip from the page below it.
  Around the files of a text or binary comparison, the gaps in the header and footer rows take
  `frame_background` instead of the window color, and the scroll bar tracks take the color of what
  they scroll: `text_background` under the text, `overview_background` beside the location pane.
  Side by side, the column between the files has a `border` line on both sides, and each file has
  its own horizontal scroll bar under its text; the bars move together, as the files always scroll
  together, and the line numbers' column runs down beside them. The location pane and the vertical
  scroll bar form one bordered column down to the footer, while the column between the files stays
  open to the header and footer rows. A binary comparison also has one horizontal scroll bar per
  file, moving together, and its location pane and scroll bar form one column. Formatted documents
  (PDF, Word, spreadsheets, Markdown and web pages) and the table view of CSV files and sheets are
  shown on `text_background`, as in the text comparison, and the folder comparison's list on
  `view_background` with alternate rows in `view_background_alt`, as in a file manager. Its column
  headings form one `frame_background` strip with a `border` line above and below, without gaps
  around the column lines. The folders' paths sit right above the column headings, below the filter
  chips. Selected rows and text selected in fields take the theme's `item_selected` instead of a
  fixed color. A `border` line parts the file headers of formatted documents and the cell bar of the
  table view from what is below them, and scroll areas no longer fade their ends into the window
  color, which showed as a pale haze over documents and lists.
- Hover and press colors follow the surface they are drawn on, so they show on every surface:
  `item_hover` and `item_pressed` for menu items, list rows, the menu bar's titles, inactive tabs
  and flat buttons on the window and the bars; `control_group_hover` and `control_group_pressed` for
  the buttons on the track of a button group and unselected segments; and `control_hover` and
  `control_pressed` for buttons, combo boxes and checkboxes, whose border also turns `accent` under
  the pointer, as in KDE Plasma. The built-in and shipped themes make the item and group colors a
  tint of the text (`#RRGGBBAA`), so they show on menus, lists, the bars and the darker track alike;
  a theme that leaves them out gets that tint too.
- Every difference marker has a theme color of its own: beside `change_marker` and
  `conflict_marker`, `added_marker` colors the bars of lines only one side has and of added lines in
  the inline view, and `removed_marker` those of removed lines; without them, they take `success`
  and `danger` as before. `text_selected` colors the text of selected rows and of the selected entry
  in lists instead of a fixed color; without it, `text`. The KDE import takes the markers from the
  scheme's positive and negative colors at the 3:1 contrast bars need, rather than the darker text
  colors, and the Solarized theme takes all its colors from the Solarized palette.
- *Use the KDE Plasma color scheme* follows Breeze more closely: the menu bar takes the Header
  color, or the window color in schemes without one; menus and frames are the window color moved 30
  % toward the view color; borders follow the *Frames and outlines* contrast (`[KDE]
  frameContrast`); hovered menu items and rows take the hover color at 30 % as a tint, hovered
  buttons lean 15 % toward it, flat buttons take a tint of the text, and selected rows take the
  accent at 50 %; tooltips take the Tooltip colors; and striped rows take the view's alternate
  color. `docs/themes.md` lists how every color is made.
- Thanks to [midvok](https://github.com/midvok) for organizing theme colors by surface and state and
  for following KDE Plasma more closely in [pull
  request #4](https://github.com/kuopinghsu/OxideMerge/pull/4).
- *View → Zoom* changes the code font by one point and saves it, and *Reset Zoom* goes back to the
  desktop's size rather than to 14. A *Font size* set in earlier versions becomes the code font's
  size. Text is drawn on whole pixels with light hinting, which looks sharper than before.
- The Options dialog no longer closes on a click beside it, which dropped every change made in it;
  it closes with Escape or its own buttons.
- CI checks `main` once a day, at 17:00 Taipei time (09:00 UTC), instead of on every push and pull
  request. The daily run runs only the checks that the changes since the last daily run that passed
  can affect: the Linux checks for code, the two document tests for the README and the guides, and
  nothing for files such as the PDFs or CHANGELOG.md. The dependency checks run every day, and a new
  advisory fails that run. Release tags and runs started by hand still run every check. Pull
  requests are no longer checked automatically.
- The window smoke test gives Xvfb a minute to start instead of ten seconds, says why when it does
  not start, and starts it once more before failing.
- `make user-guide-docs` is now `make user-guide-pdf`.
- The Linux AppImage no longer bundles libstdc++ or the base X11 and Wayland client libraries
  (`libX11`, `libX11-xcb`, `libxcb`, `libwayland-client`), which every system with a display has and
  which AppImage's excludelist says not to bundle. When a system lacks them and the window cannot
  open, the AppImage names the packages to install. Its desktop entry is listed under Development
  and Revision Control only, so it no longer appears twice in some menus.
- Side by side, *Find* (Ctrl+F, Cmd+F on macOS) takes the text selected within a line as the search
  text, escaped when *Regular expression* is on, and put back when it is turned off. A match of the
  search text, such as the one *Find next* selected, leaves the search as it is. The search text is
  selected in the field, in binary, folder and multi-file comparisons too, so typing replaces it.
- Side by side, *Find next* and *Find previous* select each match in turn, including several on one
  line, instead of going from line to line, and the current match shows the selection color, not the
  other matches', with an outline. *Replace* replaces the selected match, or else one on the
  cursor's line. A match is selected with the text cursor, so Copy copies it and the arrow keys move
  the cursor, but typing, pasting, Delete and Backspace leave it alone, and Tab takes the keyboard
  out of the text instead of indenting; *Replace* changes it, and a click in the text edits there.
  After closing the find bar, Esc goes back to moving from row to row. A pattern that matches
  nothing at every place, such as `x*`, finds nothing, blank lines included; `^$` finds the blank
  lines.
- The view switch (Text, Table, Formatted, Semantic, Tree) and its tips, the *All* chip of the
  folder filters and the *Release summary / Compare baselines* card on the start page are
  translated, as is the aligned tree's name for screen readers. Merge verification findings show in
  Traditional Chinese when that is the interface language, while saved reports and JSON keep them in
  English.
- Folder lists, the remote compare list and folder reports name size and date columns as each
  language does, such as *Tamanho (Esquerda)* rather than *Esquerda Tamanho*. Folder summaries say
  "1 different" in the singular where the language has one (*1 diferente*, *1 différent*), and
  Portuguese says *Somente em: Esquerda* for files on one side only.

### Fixed

- *Scroll tabs left* and *Scroll tabs right* move a page and stop on a whole tab. The mouse wheel
  and trackpad follow the gesture and then rest on a tab boundary. A tab at the incoming edge stays
  visible, and the scroll arrows stay put instead of appearing and disappearing as the row moves.
- A Word document, spreadsheet, PDF, notebook or ELF file is named on its tab by its file name, as
  other files are, rather than by the full path and a note of what it was read as.
- The current tab, once scrolled fully out of the horizontal row, no longer draws a pill over the
  neighboring tab. The scroll arrows keep paging; *Open tabs* is marked and opens the switcher
  (accent is a cue only). Switching to a tab keeps a whole tab against the left arrow, so the strip
  does not show a blank gap there. When a tab is still cut to a thin stub, a *…* mark stays inside
  that stub (with a soft fade) and does not cover the next tab’s close control; a wider slice stays
  a normal clipped tab. Clicking *…* pages, or jumps to the current tab when that tab is clipped
  that way. When the current tab is fully off a clean edge, a fade on that edge jumps back to it.
  *Open tabs* always opens the switcher (accent when the current tab is off-strip is a cue only) and
  shows how many tabs are fully outside the strip, never a bare *+N* beside Open. Each tab’s shrink
  floor follows its own name, and the active tab’s preferred width uses its semibold label so
  activating it does not truncate. Tab titles keep a stable close-reserved budget on hover. Disabled
  scroll arrows say when the strip is already at the first or last tab. *Open tabs* tip notes when
  the current tab is off-strip without promising a jump. *…* jumps only when that stub is the
  current tab (a neighbor stub pages); page tips match the scroll arrows. Mid stubs keep *…* until
  the close control can appear, and the fully-off edge fade is a bit easier to spot. Edge *…* and
  fade clicks win over a clipped tab face under them, and do not also activate that tab. When the
  current tab is fully off beside a neighbor stub, *…* still pages while the edge fade jumps back.
  An active stub’s *…* tip says *Show current tab*; the fade keeps the directional tip. The vertical
  tab list matches that model: overflow fades page or jump with an accent edge and no floating name
  chip, and the list snaps to whole rows after a flick. Vertical page/snap/reveal uses animated
  scrolling; horizontal programmatic jumps land without fighting kinetic rubber-band. Resizing the
  window no longer re-reveals the current tab on every frame. *Open tabs* uses a compact search slot
  until tabs are off-strip, then reserves a stable width for the hidden count so trackpad scrolling
  does not reflow the strip or yank the current tab back into view. Edge *…* / fade marks stay
  hidden while the strip is still coasting. Scrolling back to the start keeps a partially visible
  first tab instead of snapping onto the next tab and hiding it.
- Opening *More…* from the *Compare* chip after toggling options in the same menu no longer opens
  Options with the old settings; Apply keeps those chip edits instead of wiping them.
- Snapshot folder reviews keep a locked compare chip in the docked file view, so that view cannot
  change the saved options or rewrite global settings.
- Windows release ZIP packages (x64 and Arm64) include `LICENSE` beside the program and `themes`
  folder, as the Linux `.tar.gz` packages already do. Release packages no longer ship `README.md`.
- The five KDE-derived theme files (`breeze`, `breeze-classic`, `oxygen`, `oxygen-cold`, `zion`)
  match the current Plasma scheme importer again, including status-color and marker contrast lifts.
  Tests cover every official scheme those files come from.
- Three-way folder merge rollback verifies parent directories and leaves replacement files alone
  even when their contents and timestamps match the files written by the merge.
- A save that commits the file but cannot publish its backup reports a warning and keeps the
  original data in the staged backup.
- Worksheet key comparisons use a shared header, so reordering columns no longer pairs rows using
  different fields.
- Interrupted folder synchronization recovery can be retried after an earlier attempt removed a
  directory created by the synchronization.
- A menu of the menu bar keeps its title highlighted while it is open. The highlight went away as
  soon as the pointer moved into the menu, as egui draws the title as idle then.
- The Linux AppImage no longer crashes as it starts on a system that has `libxkbcommon` but not
  `libxkbcommon-x11`, such as a minimal Ubuntu with xdotool: it used the system's `libxkbcommon`
  with its own, older `libxkbcommon-x11`. The two now come from the same place.
- Search fields (Options, the command palette, folder and all-differences filters) draw their
  magnifier icon and clear button inside the field again, instead of outside its left and right
  edges, where the icon could overlap the control beside it.
- *Replace All* with a pattern that matches no text at every place, such as `x*`, replaces only
  where it matches some text, as the find highlights only those, instead of putting the replacement
  between every two characters of a line that also had a real match. A pattern that matches no text
  in one place, such as `^`, still replaces there, and is counted.
- Enter in the *Go to line*, *Go to offset* and *Select by name* dialogs does what *OK* does and
  closes the dialog, instead of doing nothing.
- *Go to line* moves the text cursor to the start of the line, instead of leaving it where it was.
- The message that another program changed a file wraps beside *Reload* and *Ignore*, instead of
  pushing both buttons out of the window when the path was long or the window narrow.
- In the *Go to line*, *Go to offset* and *Select by name* dialogs, Tab and Shift+Tab reach the
  buttons and go round the dialog, instead of staying in the field.
- *Go to line* is not offered in the *Formatted*, *Tree* and *Semantic* views, where it opened a
  dialog that was never shown; a dialog still open closes when one of these views is chosen.
- Keys pressed while a button or field has the keyboard no longer change the compared text: Tab from
  the find bar moved on and indented or replaced the selection as well, and Enter, Backspace or
  typing on a button edited the files. Tab in the text indents without also moving the keyboard to a
  button.
- At larger interface fonts the CSV table's column headings no longer spill out of their cells, and
  the Modified column of the folder list keeps the whole time and its *newer* badge.
- Column headings that are longer in other languages are no longer cut off: the record column of the
  CSV table (*Enregistrement*, *Datensatz*), the folder list's size columns and those of the remote
  compare list start wide enough for them.

## [0.9.10] - 2026-11-27

### Changed

- A folder fetched over SFTP or FTP is downloaded without what the comparison's filter leaves out:
  with *Exclude Source Control*, its `.git`, `.svn` and other version-control folders are no longer
  downloaded only to be hidden. The folder comparison stays limited to what that filter keeps,
  *Reload from server* uses it again, and saving never deletes on the server what was left out. The
  command line does the same with `--filter`.
- A folder compared without subfolders is fetched with its own files only, its subfolders created
  empty, instead of downloading everything in them. The comparison stays without subfolders and says
  why if *Include subfolders* is turned on afterwards; saving never removes those folders on the
  server. Synchronization, merge plans, baselines and release reports from the command line still
  fetch every subfolder.
- Copying a folder to a side fetched over SFTP or FTP with a filter copies only what that filter
  keeps, and copying to or from a folder fetched only as an empty one is refused, saying why.
- With OpenGL drawn in software (llvmpipe, softpipe or swrast), animations are off, as with *Reduce
  motion*, without changing that option: a jump to a difference far away is drawn in one frame
  instead of scrolling there over a dozen frames, each a whole window drawn by the processor.
- On an X11 display sent across the network, as `ssh -X` and `ssh -Y` set it up (a `DISPLAY` that
  names a host, such as `localhost:10.0`, under `sudo` too), frames are kept a tenth of a second
  apart and animations are off. Each frame is the whole window sent as pixels, megabytes with OpenGL
  drawn in software, so a key's press, its release and the change of the modifiers now share a
  frame, and *Next difference* sends fewer of them. Frames no input asks for, such as a spinner's
  while a folder loads, are a quarter of a second apart there (a key pressed meanwhile is drawn with
  the next frame, not after a further wait), and one 30 Hz frame apart with OpenGL drawn in
  software. Comparing the files over SFTP from OxideMerge on your own computer, or a remote desktop,
  is still much faster.

### Fixed

- Copying a difference between text files recalculates edit markers only for the file that changed
  and starts looking for the next difference at the merge position.
- Updated the URL parser to 2.5.9 to address RUSTSEC-2026-0592.
- On WSLg, OxideMerge uses XWayland when an X11 display is available to avoid a Wayland disconnect
  when resizing the window. Set `OXIDEMERGE_WSLG_WAYLAND=1` to use Wayland.
- On Windows, *OxideMerge → Compare* in File Explorer collects selected files into one comparison
  window even when Explorer starts the second process a little later.
- After copying or deleting folders, the status bar keeps saying what was done and why anything
  failed. Comparing the folders again used to clear it.
- Entries ticked in the SFTP/FTP chooser are compared with their subfolders even when *Include
  subfolders* is off, which showed only the top level and hid entries ticked inside folders.
- The Linux AppImage no longer crashes as its window opens on RHEL 8.4 and other systems with Mesa
  older than 21 when OpenGL is drawn in software, as in a virtual machine or over a remote desktop.
  The AppImage build patches glutin to set the swap interval through Mesa's own extension, which
  reports that the driver cannot set it; the window then opens without vsync. With OpenGL drawn in
  software, frames are kept one 60 Hz frame apart, so an animation without vsync does not keep the
  processor busy. The AppImage is now also tested on AlmaLinux 8.4, whose Mesa 20.3 had the crash.
- `make appimage` on Linux, WSL included, builds in the AlmaLinux 8 container whenever Docker
  answers, as it already did on Windows and macOS. Built on the host, the AppImage needed that
  host's glibc, and one from a newer distribution failed on RHEL 8 with "GLIBC_2.xx not found". When
  Docker is installed but its daemon does not answer, the build says so and runs on the host. The
  files the container writes to `dist/` are given back to the user, also when the build stops, and
  left as they are with rootless Docker or Podman. `make appimage-native` (or `APPIMAGE_DOCKER=0`)
  still builds on the host, and the packaging script now warns when the AppImage needs a glibc newer
  than 2.28, or that it cannot check without `objdump`.

## [0.9.9] - 2026-11-17

### Added

- The list of a server's folders and files in the SFTP/FTP connection dialog is a tree: the arrow
  before a folder shows what is in it, in place, listed when it is first opened. Each entry has a
  check box: tick any number of files and folders, and *OK* fetches only those, as a copy of the
  folder holding nothing else, to compare with another folder, local or on a server; the comparison
  shows only those entries, on both sides. Or select two or three files, or two or three folders,
  and *Compare selected* fetches them and compares them with each other; the list says why a
  selection cannot be. Clicking a folder now selects it; double-click it, or press Enter, to open
  it.
- SFTP can compare folders from directory listings, two or three at a time, then verify file
  contents on demand. Enable *List folders without downloading files* for local-to-remote or
  remote-to-remote comparisons. The default full download supports folder-wide copy, delete, and
  save operations.
- The remote connection dialog remembers the ten most recent servers across restarts. Select a
  recent server to restore its connection settings, with credentials entered separately.
- The Formatted web page compare shows each page's pictures under the blocks they are in, loaded in
  the background: files beside the page, pictures stored in it as `data:` URIs, and, for pages
  loaded from the web, pictures on public web addresses. Local pages never contact a web server for
  their pictures, and Reload loads them again.
- The sample web pages in `samples/web`, `samples/left/web` and `samples/right/web` show pictures:
  one changed under the same name, one added with only a `srcset`, one stored in the page, and a
  logo inside a link.
- Macro-enabled Word documents and templates (`.docm`, `.dotx`, `.dotm`) and Excel templates
  (`.xltx`, `.xltm`) are compared as the documents and workbooks they are laid out as.
- A `.csv` file's delimiter is detected from its first lines: a comma, semicolon, tab or `|`, or the
  one an Excel `sep=` line names, which is not read as a row. Each side keeps its own delimiter, so
  a `.tsv` can be compared with a `.csv`, and a value copied between them is written with the
  delimiter of the side it goes to.
- Compared with a revision (`--rev`), the window now takes the options given with it, as `--cli` and
  `--report` already did: `--filter`, `-r`, `--method`, `--kind`, `--wr`, and `--dl`/`--dr` or `-L`
  to name the sides; for a file, `-o` too. `--wr` keeps a working folder read-only as well.
- RAR archives open as folders, read-only, including password-protected ones, through the UnRAR
  library built into OxideMerge. _Left out of these notes at the release; listed on December 20,
  2026._
- An untagged PDF with selectable text opens in the Formatted view with its headings and paragraphs
  estimated from the position and size of its text, marked *Formatted (inferred)*. _Left out of
  these notes at the release; listed on December 20, 2026._

### Changed

- The release executable is smaller: 44.2 MB on Windows instead of 55.3 MB, built for size with fat
  LTO and stripped. Compare speed is unchanged within measurement noise, except a 4K image compare
  (0.11 s to 0.14 s).
- *Generate patch...* of a folder compare saves the patch of every file it can write as text, then
  names each file it left out and why: "not a text file" for a picture, PDF, document or workbook,
  or the encoding of a text file that is not UTF-8. It no longer saves nothing because of one such
  file. From the command line, `--patch` writes the patch and notes each file that is not text; a
  text file whose changes are missing from it is an error, and the run then exits with code 2.
- Find in the binary compare scrolls the side with the match into view, and while editing, editing
  moves to that side.
- In the binary compare, an edit that changes a file's length works out the differences again from
  the edit on, not for the whole file, so such edits in a large file are quicker.

- *Synchronize folders...* has its own toolbar and menu icon, two sides with an arrow between them,
  instead of the *Copy all* arrows. Its preview shows the share of folders to create, files to copy,
  files to replace and items to delete as one colored bar, with a matching dot on each filter, in
  place of a card for each count.
- Formatted comparisons of web pages, DOCX, XLSX, and PDF files use the Text Compare palette for
  changed blocks and the Table Compare palette for added, removed, and modified cells.
- The remote file chooser keeps a fixed size and supports breadcrumbs, keyboard navigation, and
  retrying failed listings. Remote connections show elapsed time, entry counts, or bytes transferred
  as they connect, list folders, and fetch files.
- Live SFTP comparisons show per-file results and verification progress. *Verify All* skips files
  already verified since the last refresh and selects the first difference when done. Opening a
  verified pair reuses its downloaded copies when they are still cached.
- On Windows, GNU Make can build both user guide PDFs through Docker Desktop in Linux container
  mode, using the same Asciidoctor versions as CI.
- SFTP folders with many files are fetched, listed, and verified over up to six connections at once,
  and each file is hashed as it downloads rather than read again afterwards. Comparing a folder of
  886 files on a local test server with its local copy from the command line went from 6.3 s to 1.3
  s. Extra connections never ask for a password or passphrase again: where signing in needs one, the
  first connection does the work alone.
- FTP and FTPS folders with many files are fetched over up to four connections at once; a server
  that allows fewer is used over as many as it takes. A server without `EPSV` is asked for it once,
  not before every file.
- An SFTP or FTP connection stays open for 30 seconds after its last use, and the next step on the
  same server takes it instead of signing in again: listing a folder, verifying its files and
  opening a pair no longer each wait for a new sign-in. One that an operation failed over is closed
  instead.
- *More options* on the start page chooses the compare rules for the comparison.
- Every text compare puts how the files are shown (Text, Table, Formatted, Semantic or Tree) on a
  toolbar row of its own, above the row of differences and tools, as the web page compare does; the
  headers of the Formatted view name each file as the Text view does, with its folder, the lock and
  the line under the active side.
- The Formatted web page compare compares a page's own pictures and links by their address relative
  to the page, so two copies of a site in different folders no longer differ on every picture, and a
  picture file beside a local page is compared by its content too, so one changed under the same
  name and alt text is a change. Pages on this computer or a private network show their pictures
  from there. Text mode shows a picture by its alt text, and the Resources tree saves pictures
  stored in the page under `_inline/`, so a changed one shows there.
- Archives open on another thread, with a *Cancel* button, instead of holding the window still while
  they are unpacked. Saving edits into a `.tar.gz`, `.tar.bz2`, `.tar.zst` or any archive of 64 MB
  or more also runs on another thread, as `.tar.xz` and `.7z` did.
- `--report` and `--cli` compare archives, or an archive and a folder, as the folders they unpack
  to, as the window does, and note any entries they could not unpack. The password of an encrypted
  archive is read from `OXIDEMERGE_ARCHIVE_PASSWORD`.
- Unpacking `.tar.xz` streams the data instead of writing the whole tar to a temporary file first,
  and is faster.

### Fixed

- Saving into an archive holding two entries whose names differ only in case (`A.txt` and `a.txt`)
  no longer gives one the contents of the other on Windows and macOS: the entry that could not be
  shown is kept as it was, and is named in the status line.
- A file or folder renamed only in case (`readme` to `README`) inside an archive is saved under its
  new name alone, not as a second entry beside the old one.
- A zip entry whose name is not stored as UTF-8 (one made by Windows in a code page such as Big5) is
  no longer renamed when it is edited; writing it back is refused instead. A zip holding two entries
  of the same name opens read-only, as only the last can be read.
- Entries an archive cannot unpack here (a name Windows does not allow, an unsafe name, a link that
  cannot be made) are named in the folder compare's status line instead of missing without a word. A
  7z with such an entry now opens instead of failing.
- Files unpacked from a zip, and empty files from a 7z, keep the times stored for them, so comparing
  by date works.
- A damaged or cut short `.tar.gz`, `.tar.bz2`, `.tar.xz` or `.tar.zst` fails to open instead of
  opening as if whole: its checksum is now read. Padding after the compressed data is still allowed.
- A disk-full or other write error while unpacking an encrypted 7z, or a damaged AES zip, is
  reported as such, not as a wrong password.
- Temporary folders left by a run that ended without removing them are removed by the next run.

- A file or folder on a server is remembered by its address among the recent comparisons and the
  recent paths, also when it was chosen with the remote file chooser or its folder is listed without
  downloading. It was left out, as its temporary copy is.
- Connecting to a server on `localhost` no longer waits 250 ms for the IPv6 address when only the
  IPv4 one answers: both are tried at once.
- SFTP and FTP connections send each request immediately (`TCP_NODELAY`). Requests could wait for
  the other end's delayed acknowledgement, which slowed signing in and every small transfer.
- The formatted comparison location pane marks individual added or removed table rows. Paired rows
  with text or formatting changes are marked on both sides.
- Live SFTP comparisons pair unambiguous case variants on Windows and macOS and apply remote scan
  limits only to remote folders. Changing comparison rules clears stale verification results, and
  saving or partially uploading a file invalidates its row.
- Tagged Linux AppImages report the release build date in About and `--version`, matching the Linux
  tarballs.
- Comparing a file with a saved revision opens the same views as comparing two files, including
  formatted documents and workbooks. The revision remains read-only.
- Formatted Compare explains why untagged PDFs cannot show headings, lists, and tables, and offers a
  return to Text view.
- Stepping to the next or previous file of a folder compare (Alt+Down, Alt+Up) passes over a file
  that cannot be opened, such as a picture on one side only, instead of stopping there for good.
- Web page pictures: `srcset` addresses holding commas (`data:` URIs, image service options) are
  read as browsers read them, character references in addresses are decoded, only the first `<base>`
  counts, and `<input type="image">` and `imagesrcset` pictures are listed in the Resources tree. In
  the Formatted view, a picture with only a `srcset` is shown, a linked picture without alt text is
  named by its file, file names are no longer percent-encoded, and alt text is no longer decoded
  twice.
- A quote inside a CSV field that does not start with one, as in `55" screen`, is part of the value
  instead of making the file unreadable as a table. A copy that would split a quoted cell with line
  breaks is refused, and a cell past the end of a short record can be edited, which lengthens the
  record.
- A workbook sheet whose name holds a comma or a quote still reads as one valid table, and sheet
  headings are recognised whichever language they were read in. In an `.ods` sheet, repeated spaces,
  tabs and line breaks in a cell are kept, and its paragraphs are its lines.
- Reports name the right rows and fields for records with a cell spanning several lines, and read a
  semicolon CSV with its own delimiter.
- Binary compare: the location pane stays quick with millions of differences; saving writes every
  side it can and keeps a half-typed byte; the *Copy all* message's Undo undoes only the copy; and a
  short shift late in a large file is found even after many overwritten bytes.
- Comparing a folder with a revision (`--rev`, *Compare with revision*):
  - A checked-out submodule's `.git` and its own ignored files, such as build output, are no longer
    listed as new.
  - A submodule whose recorded commit cannot be read, such as one never fetched, is left out of both
    sides and named, instead of looking empty, as if all its files were new.
  - Git LFS files, which are written larger than the pointers the export size limit counts before
    writing, are measured once written, and an export over the limit is then refused and deleted, as
    a Subversion or Mercurial export is. Git's own rules decide which files use LFS, wherever they
    are kept.

## [0.9.8] - 2026-11-12

### Added

- **The pixel under the pointer in the image compare:** the status bar shows the X and Y position of
  the pixel the pointer is over and its color in each image, as *RGB(10, 20, 30)*, or as RGBA when
  it is not opaque.
- **A table view that looks and works like a spreadsheet:** the table view of CSV, TSV and
  spreadsheet comparisons is now a grid with numbered rows and columns headed by their letters, or
  by their names with *First row is header*, whose row is no longer listed as a record. The columns
  that are compared with each other stand side by side instead of all left columns followed by all
  right ones, so a column paired by header name sits next to its counterpart. The selected cell is
  outlined, and a bar above the table shows where it is and what each side has there, with the part
  that differs marked. A record only one side has is coloured across its row, with the other side's
  cells hatched instead of filled with dashes; numbers are right-aligned; and the record number and
  key stay at the left edge when you scroll sideways.
- **Filters and column tools in the table view:** chips list all rows, the changed ones, or when
  matching by key the added, removed, modified, reordered or ambiguous ones, each with its count, in
  place of the summary line. *Changed columns* shows only the columns that hold a changed cell,
  *Hide column* takes a column and its counterpart out of view, and *Fit columns* sizes every column
  to its contents. The matching settings other than the keys are now under *Options*, so the bar
  stays on one line. When most rows differ by position but a column tells the records apart, the bar
  offers to match the rows by that column.
- **Workbooks with several sheets open as tables:** each sheet has a tab below the table that shows
  how many of its rows differ, instead of the workbook being compared as text. Sheets are paired by
  name, so a sheet only one side has is one whole difference, and the rows of such a workbook are
  matched by position. *Formatted values* shows the numbers and dates of a spreadsheet as its number
  formats do, or as stored when turned off.
- **Merged cells in workbook table comparisons:** Table view shows vertical spans and marks
  horizontal continuations in each pane for `.xlsx` and `.xlsm` files. Hover over a merged cell or
  select it to see its range. The comparison counts cell values, so a change to the merge range
  alone adds no difference. The sample budget workbooks have a *Merged Cells* sheet with matching,
  overlapping, disjoint and one-sided merges.
- **One switch for the views of a comparison:** the *Table view* button of the toolbar is now a
  *Text* / *Table* switch above the panes, where documents have *Text* / *Formatted*. A workbook has
  *Text*, *Table* and *Formatted* on the one switch.
- **One layout setting for text and binary comparisons:** *Text layout* is now *Layout*, in *View →
  Layout* instead of under *View → Text compare*, and both text and binary comparisons have the same
  *Compact rows* and *Aligned rows* buttons on their toolbar. The buttons change the setting for
  every comparison and are unavailable where it shows no difference: the inline and table views, and
  binary comparisons with *Moved blocks* off.
- **Aligned rows for binary moved blocks:** a binary comparison with *Moved blocks* on now follows
  *Layout*. *Aligned rows* puts each moved block on the same rows as its match, with blank cells
  opposite the bytes between the blocks and each side's own offset at the start of a row; of blocks
  that cross, the longest set in the same order on both sides is lined up. In a three-way comparison
  the left and right sides are each lined up with the middle one. The arrow keys move by the rows
  shown, the location pane marks each side's own rows, and the rows stay put while you edit until
  the blocks are found again. *Compact rows* keeps each byte at its own offset, as before. The user
  guide shows both layouts with the firmware samples.
- **Large comparisons open in the background:** text files that add up to 32 MB or more are read and
  compared on another thread. An *Opening* window names the file and counts the seconds while the
  rest of the window stays usable, and its *Cancel* button stops the work within a few milliseconds,
  even inside the line comparison of a 500 MB pair, without opening the tab.
- **Highlight limit:** *Options → General → Highlight files up to* (16 MB by default) sets the size
  above which a file is shown without syntax highlighting, as well as a file of more than 3,125
  lines for each of those MB. A message now says when that happens, and which of the two limits the
  file is past, instead of the colors silently missing; a script without an extension is recognized
  by its `#!` line for it. Changing only the limit no longer highlights again a file within both the
  old limit and the new.
- **Release checks:** every release now publishes `SHA256SUMS`, written after each package is
  checked as a whole file of its kind (archives list and decompress, AppImage and disk image marks,
  PDF start and end). The macOS app can be signed with a Developer ID, notarized and stapled once
  the project's five `MACOS_*` secrets are set; without them it is still signed ad hoc, as before.
  Releases stay ad hoc and not notarized for now.
- **Translation checks:** tests now fail when a language names other keys than English, gives a key
  twice, or leaves a warning about losing work untranslated; when the Traditional Chinese guides
  lose a section or anchor of the English ones; and when a dialog button of the recovery prompt or
  Options leaves an 800 × 600 window in any language, or when an item of a menu or a control of an
  Options tab reaches past an 800 × 600 window, its menu or another control in any language. On
  macOS, each disk image built is installed as a download would be, judged by Gatekeeper, run and
  removed again (`scripts/macos-install-check.sh`).
- **Recovering unsaved work:** with *Options → General → Keep unsaved work for recovery* turned on
  (off by default), OxideMerge keeps a snapshot of its open comparisons and the text of unsaved
  edits in a private `recovery` folder beside its settings file (next to the program in portable
  mode), every 5 seconds while there are edits. After a window that did not close normally, the next
  start offers *Restore*, *Show details*, *Discard* or *Later*. Restoring reopens the comparisons
  with the unsaved text back in their sides, still unsaved, and names the files that changed since;
  it never writes a compared file. The text cursor's line and the bookmarks come back too. A
  comparison of the same files already open as the same kind, unedited, takes the text instead of
  opening twice. Unsaved text whose files can no longer be opened comes back in a new text compare,
  kept in this window's snapshot until it is saved. A running window locks its snapshot, so no other
  window takes it for one left behind, however long it goes without writing; where the folder cannot
  be locked, a snapshot not written for 2 minutes is. Snapshots keep at most 32 MB of unsaved text,
  five snapshots at most are kept, and one written by a later version is not restored. Turning the
  option off, or starting with it off, deletes the snapshots left behind too. *Keep for recovery* in
  a tab's context menu leaves that one comparison out.
- **Compare over SFTP and FTP:** *File → Compare over SFTP/FTP...*, and a "Browse a server over
  SFTP/FTP" button beside every path on the start page and the *Open* dialog, connect to a server
  over SFTP, FTPS (explicit or implicit TLS) or plain FTP by host, port, user, and a password, a
  private key (with an optional passphrase) or, for SFTP, the keys `ssh-agent` holds, then fetch a
  file or folder to compare like any local path - open it twice to compare two remote locations, or
  once against a local one. The remote path can be typed or chosen from a list of the server's
  folders and files, opened from a button beside it: click a folder to open it or a file to choose
  it, or double-click a file to fetch it. The list keeps one connection open while it is shown. A
  later connection starts from the host, port, user and key path of the last one that succeeded, so
  fetching the other side of a compare from the same server does not need them retyped; the password
  or passphrase is never remembered this way. A fetched file is writable: *Save* re-uploads it to
  the server over a fresh connection, in the background with a *Cancel* button. Over SFTP it uploads
  a staged copy beside the file first, readable only by you and ending in the original's extension,
  so a web server never shows a script's source. It reads the copy back to check it, gives it the
  original's owner, group and permissions (set-user-ID and set-group-ID bits included), refuses it
  if another file or a link took its name meanwhile, and renames it into place only once complete,
  so an interrupted save leaves the server's file as it was. An original renamed aside that cannot
  be deleted afterwards does not fail the save, and a warning names it. *File → Save remote files in
  place* writes over the file directly instead, keeping access-control lists and hard links;
  command-line runs and jobs follow it too. FTP, a file owned by someone else, a folder no file can
  be created in, a server that does not tell owners and one that renames no files always use that
  in-place write. You can cancel before writing starts. An upload is refused when the file changed
  on the server since it was fetched, and the tab stays unsaved until an upload succeeds; closing it
  or quitting asks first. A fetched folder is writable too: *Save* uploads the files that are new or
  changed, creates new folders and deletes what was removed, but leaves alone and reports any file
  that changed on the server since the fetch; where the server gives no modified times (FTP without
  `MDTM`), a file's contents tell. An upload that stopped part way says so, and saving again
  finishes it. A local copy that is gone or cannot be read in full saves nothing, rather than
  deleting on the server what could not be read. Of names on the server this computer cannot keep
  apart (differing only in case, say), only the first is fetched, and no `.bak` backups are made
  inside a fetched copy. New files are created with the usual permissions (644, less the server's
  umask). *File → Reload from server* fetches the server's copy again, replacing the tab's unsaved
  edits of it once confirmed. A fetch is bounded to 4 GiB, 50,000 files and folders and 64 levels
  deep so a very large folder cannot be fetched by mistake. Plain FTP is marked in the dialog as
  sending the password and files unencrypted. An FTPS server's certificate must be vouched for by a
  certificate authority, or else its fingerprint is shown to confirm, as for an SSH host key, and
  the certificate is then pinned in a `known_certs` file next to the settings. The server's host key
  is checked before the password or key is sent: a server whose key matches your
  `~/.ssh/known_hosts` (host patterns and hashed names included) is trusted if it also matches any
  OxideMerge pin. A new server shows its fingerprint and is trusted only once you confirm it, and is
  then remembered in OxideMerge's own `known_hosts` file next to its settings (two windows trusting
  servers at once both keep theirs); a key that differs from the one remembered there, or from one
  of the same type in `~/.ssh/known_hosts`, or that is marked `@revoked`, stops the connection
  instead of silently trusting it, and so does a `known_hosts` file that can't be read. A host
  certificate is accepted from a server a `@cert-authority` line names an authority for (see below).
  The connection, including the password or passphrase, is kept only in memory for the tab's
  lifetime; it is never written to the settings file, and fetched tabs are left out of saved
  workspaces, the restored session and the recent paths.
- **Server paths on the command line and in jobs:** a path can be `sftp://[user@]host[:port]/path`,
  `ftp://`, `ftpes://` (explicit FTPS) or `ftps://` (implicit FTPS), with `/~/` for the home folder.
  SFTP signs in with `--ssh-key FILE`, a password, `ssh-agent`, or the keys `~/.ssh/config` names;
  the password or passphrase comes from the `OXIDEMERGE_REMOTE_PASSWORD` environment variable
  (removed at startup, so programs OxideMerge starts do not inherit it), and one written in the
  address is refused. A server not trusted yet is trusted with `--trust-fingerprint SHA256:...`.
  What a run changes in a fetched copy, such as a `sync` job's destination, is written back to the
  server afterwards, with the same checks as *Save*; a synchronization that stopped part way (exit
  code 5) is undone in the copy instead, and nothing is written back. A `--sync-plan` made for a
  folder on a server names it by its address, so `--sync-apply` applies it to the copy fetched then.
  Job files take `ssh_key` and `trust_fingerprint`.
- **SSH configuration, jump hosts, proxies and more ways to sign in:** an SFTP server is reached as
  `~/.ssh/config` (and `/etc/ssh/ssh_config`) says, the way `ssh` reaches it: a `Host` alias, with
  its `HostName`, `User`, `Port`, `IdentityFile`, `IdentitiesOnly`, `HostKeyAlias` and
  `UserKnownHostsFile`, `Include`, and `Match` blocks on `host`, `originalhost`, `user`, `localuser`
  or `all` (never `exec`, which would run a command). The user name is optional, as with `ssh`. A
  server behind `ProxyJump` jump hosts (up to 8, each signing in with the SSH agent's and the
  configuration's keys) or a `ProxyCommand` is reached through them; each jump host's key is checked
  like the server's. A server that asks questions while signing in (keyboard-interactive: a one-time
  code, a second factor, a password change) has them put to you in a window, or on the terminal for
  the command line, and an encrypted private key's passphrase is asked for when none was given; when
  the key's `.pub` file is beside it, only once the server has said it would take that key. A
  password the server refused is not sent again, what a server writes is shown without terminal
  control characters, and a hidden answer's terminal echo comes back if the command line is
  interrupted or stopped (Ctrl+C, Ctrl+Z, a closed terminal). A host or user name with characters a
  shell would act on (`` ` ``, `$`, `;`, `|`, quotes, spaces and the like), or starting with `-`, is
  refused before any `ProxyCommand` runs. A host certificate is checked against the
  `@cert-authority` lines of the known hosts files for the server: signed by that authority
  (Ed25519, ECDSA P-256/P-384 or RSA with SHA-2), naming the server, valid now, and with no critical
  options; an authority or key marked `@revoked` stops the connection. Under the connection dialog's
  *Advanced* settings, and with `--proxy URL` on the command line or `proxy` in a job, SFTP and FTP
  both connect through a SOCKS5 (`socks5://[user@]host:port`) or HTTP CONNECT
  (`http://[user@]host:port`) proxy, every FTP data connection included; a proxy password comes from
  the dialog or the `OXIDEMERGE_PROXY_PASSWORD` environment variable, never from the address on the
  command line. FTP can use active mode (*Active mode*, `--ftp-active`, `ftp_active`): `EPRT`, or
  `PORT` for a server without it, accepting the data connection only from the server's address; it
  cannot be used through a proxy or from behind NAT. FTPS can present a client certificate
  (`--client-cert FILE` and `--client-key FILE`, or `client_cert` and `client_key`) in PEM, key and
  certificate in one file or two. Checked on Linux with OpenSSH 10.5p1 and vsftpd 3.0.5: SFTP with a
  private key refuses an untrusted server until `--trust-fingerprint` confirms the fingerprint
  `ssh-keygen -lf` prints, then an identical file exits 0 and a different one exits 1, a folder
  compare names the changed file, and the window opens the file as writable. A sync job uploads a
  new file. Uploading a shorter file replaces it in place, and an upload is refused when the server
  file has changed since the fetch. Anonymous FTP used a vsftpd process running as the current user,
  with no chroot: an identical file exits 0, a different file exits 1, the window opens it as
  writable, a sync job uploads a file and a second run updates it, and `--ftp-active` compared an
  identical file (exit 0). An address that contains a password is refused.
- **Workspaces:** *File → Workspaces → Save as workspace...* saves the open tabs under a name, kept
  until deleted; *File → Workspaces* then lists every saved workspace to reopen all of its tabs at
  once, alongside whatever is open already, and *Manage workspaces...* lists them to open or delete.
  Unlike the one, unnamed session the app already reopens on its own at startup, a workspace is kept
  and reopened only by name, whenever asked. Saving over an existing name asks first, a workspace is
  never saved empty, a deleted one can be brought back with *Undo*, tabs whose files are gone are
  counted rather than reopened against an empty side, and tabs of temporary copies (SFTP, revisions,
  files inside an archive compare) are left out. Another OxideMerge window running at the same time
  no longer writes its older list of workspaces over one just saved.
- **Compare clipboard:** *File → Compare clipboard* opens a new text compare with the clipboard's
  current text on the left and a blank, writable right side: paste a second text into it (`Ctrl+V`)
  to compare the two right away, with no files needed. Both sides edit normally; *Save* works like
  any other unsaved comparison and asks where to write the text, since there is no file to write
  back to.
- **Jupyter notebooks (`.ipynb`) read as text:** a notebook is compared cell by cell, each one under
  a line naming it a code cell, a Markdown cell or a raw cell (unnumbered, so an added cell doesn't
  relabel the ones after it), with that cell's own source and nothing else; outputs, execution
  counts and other metadata a notebook carries from being run are left out, so re-running a notebook
  without changing it compares equal. nbformat 3 notebooks are read too; one that can't be read is
  compared as its JSON text. Read through the same `extract_documents` setting as the other built-in
  document readers, and read-only, like them; `git mergetool` (`-o`) still merges notebooks as the
  files they are, so the merged result stays valid. A saved review of a notebook shows it as changed
  once, since what it shows is now the cells. Sample: `samples/*/docs/report.ipynb`.
- **Archive sides are writable:** a file extracted from an archive compare (ZIP-based formats, TAR
  plain or compressed with gzip, bzip2 or xz, or 7z) can now be edited, copied to, merged into or
  deleted, like a plain folder. Saving a file, or *File → Save* / *Save All* on the folder compare,
  repacks the archive in place, keeping its permissions and every entry you didn't change exactly as
  it was (date, compression, order; in a 7z, every compressed block holding only such entries is
  copied as it was, and other blocks are compressed again with LZMA2, keeping their entries' dates
  and attributes); an archive with no changes is not rewritten. An archive inside another extracted
  archive can be edited too: saving it also writes the archive it came from, out to the outermost
  one, and an open compare of that archive is refreshed. A `.tar.xz` or 7z archive, slow to
  compress, is written in the background while a window shows it is being written; closing or
  quitting waits for it. Saving is refused when the archive was changed on disk since it was
  extracted, or is read-only, and no `.bak` backups are made inside it. An archive fetched over SFTP
  is uploaded again after it is saved. A review snapshot or a page tree compared from the web stays
  read-only, as before, since there is nowhere for its changes to go back to, and so do signed
  packages (`.apk`, `.ipa`, `.appx`, `.msix`, `.crx`, `.xpi`, or a zip with a `META-INF` signature)
  and archives inside them.
- **Password-protected archives, every ZIP compression method and `.tar.zst`:** a ZIP encrypted with
  ZipCrypto or WinZip AES, or a 7z encrypted with AES (its file names too or not), asks for its
  password in an *Archive password* window when it is opened, again if the password was wrong.
  Saving keeps it encrypted: changed and new entries are encrypted with the same password the way
  the archive was, unchanged AES entries and 7z blocks are copied as they were, and a 7z with
  encrypted names keeps them encrypted. The password is kept only in memory while the compare is
  open and is overwritten there afterwards. ZIP entries compressed with bzip2, LZMA, xz, Zstandard,
  PPMd or Deflate64 are now read, and a changed one keeps its method (Deflate for LZMA and
  Deflate64, which can only be read). `.tar.zst` / `.tzst` archives open and save like the other TAR
  formats, and `.xws` files open as ZIP archives.
- **Moved blocks in binary comparisons:** *Moved blocks* on the binary toolbar highlights identical
  bytes at different offsets, in the hexadecimal and text columns and in the location pane: data
  shifted up to 128 bytes by an insertion or deletion, and blocks of 16 bytes or more moved farther
  or swapped. The toolbar shows how many it found, and *Go to matching block* jumps from a selected
  byte to the same byte on the other side. Two and three files are supported. Detection runs in the
  background and again after edits, undo and redo; an edit or closing the comparison stops it at
  once. The differences, copying and saving are unchanged. The checkbox is remembered. Large files
  are sampled, with up to 1,024 blocks for each pair. Sample: `samples/*/bin/firmware.bin`.

- **Tab and Shift+Tab indent in the text cursor:** `Tab` indents the selected lines when the
  selection goes over more than one line or is a whole line, and otherwise still types a tab;
  `Shift+Tab` outdents the selected lines or the cursor's line, and `Ctrl+]` and `Ctrl+[` do the
  same with the cursor in a pane. Indenting uses a tab in files indented with tabs and the tab size
  in spaces otherwise, leaves blank lines alone, and skips a line the selection only reaches the
  start of. The selection moves with its text, so `Shift+Tab` right after `Tab` gives back the same
  text and selection, each as one undo step.
- **Triple-click selects a line:** a triple-click in the text selects the line with its line break
  (the last line to its end), as the keys `Home` and `Shift+↓` do.
- **Fast typing in large files:** typing within a line no longer compares the files again at every
  key when that takes long (over 8 ms; about 35 ms for 200,000 lines): it waits for a 0.3 s pause or
  for the next key, click or command that is not typing, so the keys of a burst take about 2 ms at
  any size. The first key of a burst also keeps the text for *Undo*, which takes longer in files of
  millions of lines, and skips moving bookmarks and the view, which a change within a line cannot
  move. A new line, a paste and undo still compare at once.
- **Several text cursors:** Ctrl+click (⌘-click on macOS) adds a text cursor in a pane or removes
  one, and `Ctrl+Alt+↑`/`Ctrl+Alt+↓` (`⌘⌥↑`/`⌘⌥↓`) add one on the line above or below. Typing,
  deleting, Enter, the arrow keys, Home and End act at every cursor, and cursors that meet merge.
  Each edit is one undo step, and undo puts the cursors back. Pasting as many lines as cursors puts
  one at each, copying gives the selections one per line, and Tab, Shift+Tab, *Duplicate lines* and
  *Move lines* act on every cursor's lines once. `Esc` first goes back to one cursor. The column
  selection stays as it was, separate from these cursors.
- **Duplicate and move lines:** `Ctrl+D` (`⌘D` on macOS) puts a copy of the selected lines, or the
  text cursor's line, under them and selects the copy; `Alt+Shift+↑` and `Alt+Shift+↓` move them up
  or down with their selection. They take the same lines as `Tab` (or, without a text cursor, the
  active pane's lines in the selected rows), are one undo step each, and are in the *Edit* menu and
  the command palette. `Alt+Shift+↓` and `Alt+Shift+↑` no longer also step through the differences;
  `Alt+↓` and `Alt+↑` still do.
- **Where typing goes:** the text cursor is a solid bar only where typing goes into the text; it is
  thin and faint in a read-only pane, while a field such as the search bar has the keyboard, and
  while the window is in the background. Typing into a read-only pane says which side it is and that
  the lock in its header unlocks it, or, for text read from a document, that it can only be
  compared.
- **Edit side by side from the inline view:** the inline view says at its top that it only shows the
  files, with an *Edit side by side* button; it, a double-click on a line, `Enter` or `F2` opens the
  side-by-side view with the text cursor at the start of that line. Switching views keeps every
  edit, the selected difference and the text cursor with its selection.
- **Word moves and word deletes in the text cursor:** `Ctrl+←` and `Ctrl+→` (`Option+←` and
  `Option+→` on macOS) move by word, with `Shift` to select by word, and `Ctrl+Backspace` and
  `Ctrl+Delete` (`Option+Backspace` and `Option+Delete`) delete the word before or after the cursor
  as one undo step, or the selection when there is one. Words follow Unicode word boundaries, so
  accents, emoji sequences and Chinese, Japanese and Korean characters stay whole; letters, digits
  and `_` make one word and a run of punctuation is its own. On macOS the cursor takes `Option+←`
  and `Option+→` while it is in the text, so they no longer copy the difference there; `Esc` leaves
  the text.
- **Tree view:** *Tree*, beside *Text* and *Semantic* for two JSON, YAML, TOML or XML files, shows
  both documents as one aligned tree: matching nodes share a row, a node on one side only has a
  placeholder, and `+ − ~ ↕ ?` mark added, removed, modified, moved and ambiguous rows. Object
  members and attributes are paired by key or name, so key order, flow or block style, quoting and
  number spelling (`8_080`, `0x1F90`) are not changes, and a change of type is shown as such. Array
  elements and XML siblings are aligned, so inserting one is one addition rather than a change at
  every later position, and a reorder is a move. Next/previous difference visits each change once in
  tree order and unfolds collapsed parents; folded rows count the changes inside them under the
  current filter. The details pane shows each side's path, pairing, line and column and the source
  lines as written, and *Show source* opens the Text view there. Objects of an array are paired by a
  unique `id`, `name` or `key` member when every element has one, and the toolbar says so; key rules
  (`servers@name`, `spec/ports@name`, `*@id`, `book@id+lang`, `catalog/book@id`) pair other repeated
  entries and report reorders as moves, and duplicate or missing keys warn and fall back
  conservatively. Search by key, name or value, by a `$.path` prefix or with an XPath subset, and
  *View as collection* tables arrays of objects and repeated elements. Read-only, built in the
  background with *Cancel*, within the semantic parsers' limits. Sample: `samples/xml`.
- **Documents, spreadsheets and programs read as text**, with no other program to install: PDF is
  compared as the text of its pages, read through the file's own tables and turned back into
  characters with the `ToUnicode` table it carries for each font, so a page reads as it does on
  screen; an encrypted file says so rather than coming out as nothing, and a file whose tables are
  damaged is still read by looking for the objects themselves. Word (`.docx`), OpenDocument text
  (`.odt`) and Rich Text (`.rtf`) are compared as the words of the document, with the cells of a
  table separated by tabs; Excel (`.xlsx`, `.xlsm`) and OpenDocument spreadsheets (`.ods`) as their
  sheets, which opens as a **table compare** with the columns and the key matching it offers (a
  workbook of several sheets is compared as text); and ELF programs, shared objects and object files
  as their header, program headers (type, offset, addresses, file and memory sizes, alignment, `RWE`
  flags and the interpreter), section table and the symbols of `.symtab` and `.dynsym` sorted by
  name, with address, size, type, binding, visibility and section, so two builds line up function by
  function. Assembler mapping symbols (`$x`, `$d`, …) are left out, and at most 100,000 symbols a
  table are listed. A folder compare by contents still compares programs by their bytes. Text a PDF
  draws through forms is read too, and a PDF whose streams or fonts cannot all be read ends with a
  line saying the text is incomplete. The file itself is never written back: a compare read this way
  is read-only, and the pane says what was read. A converter under *Options → Plugins* is used in
  preference, so a better one can always be put in front, and *Read documents, spreadsheets and ELF
  files as text* there turns this off to compare such files as the archive or the bytes they are.
- **Formatted documents:** *Formatted*, beside *Text* above the panes, shows two or three Word
  documents, Excel workbooks (`.xlsx`, `.xlsm`) or tagged PDF files as formatted Markdown, block by
  block side by side, each changed block highlighted with its changed words. Headings, paragraphs
  with their bold, slanted and struck-through words, numbered and nested lists, and links keep their
  form. Tables are drawn as tables, with merged cells spanning the rows and columns they cover, so a
  row added inside a merged cell shows where it is. Each sheet of a workbook is a heading and a
  table, its dates, amounts and percentages shown as their number formats show them, runs of empty
  rows shown as one, and the pictures placed on it listed with their cells. An image or figure is
  shown with its description and a fingerprint of its picture, so a changed picture shows as a
  change. A PDF is read from the tags that most word processors write, which name its headings,
  lists, tables and cell spans; its running headers and page numbers are left out, and an untagged
  PDF says so. Next and previous difference step through the changed blocks. Fills, fonts, borders,
  formulas and charts are not compared. Samples: `samples/*/docs`.
- **Merged cells in web pages:** the Formatted web mode draws a table cell that spans rows or
  columns (`rowspan`, `colspan`) across the cells it covers, instead of shifting the cells after it
  into the wrong columns. Sample: `samples/*/web/handbook.html`.
- **Italian** interface language (`--lang it`, or *Italiano* in *Options → General*).
- A toolbar button in folder compares, and `Alt+P`, show or hide the *File compare below the folder
  list*.
- **Clear recent comparisons:** *Clear* beside the start page's *Recent* heading and *File → Open
  recent → Clear recent comparisons* empty the list, with *Undo* in the message that follows.
- **Binary editing:** click a byte in a binary compare and type hexadecimal digits, or text in the
  text column. *Insert* (or the `Insert` key) inserts bytes instead of replacing them; `Delete` and
  `Backspace` delete bytes; the arrow, page, `Home` and `End` keys move the cursor; pasting writes
  hexadecimal bytes in the hexadecimal column and text in the text column. Typing until the cursor
  moves is one undo step, and read-only sides refuse edits.
- **Table rows matched by key:** in a two-way CSV or TSV table compare, *Match rows by → Key
  columns* pairs records by one or more key columns instead of by position, *Columns by → Header
  name* pairs reordered columns, and *Numeric tolerance* (`0.01` or `1%`) counts close numbers as
  equal. A summary counts added, removed, modified, reordered and ambiguous records; next and
  previous difference go through the differing records; copying a cell or record uses the matching
  record and paired column, and records with an empty or duplicate key are never copied. A missing
  key column falls back to matching by position and says why. *Rows in* lists the matched rows in
  left, right or key order. Tables of more than 100,000 records are matched in the background with
  progress and *Cancel*. HTML and XML reports record the keys, column pairing, row order, tolerance,
  counts and warnings (a `<table-match>` element in XML). Projects save the settings.
- **One way through the differences of a folder:** next and previous difference go through the file
  compare below the folder list and on to the first (or last) difference of the next (or previous)
  changed file, in the order of the list, and *All differences* opens at the difference selected
  there. The status bar shows *File 2 / 5 · Difference 3 / 7*. Keys pressed while a file loads are
  taken once it is shown, a file that cannot be read offers *Retry* and *Skip*, and there is no
  wrapping around at the ends. In three-way folder compares, next and previous conflict go on to the
  files changed on both sides, passing over those that merge without conflicts, also from a tab
  opened from the folder compare. The navigation buttons' tooltips say what they go through and that
  they stop at the end, and the message at the end says when the folder compare was stopped before
  it finished.
- **Folder synchronization:** *Synchronize folders...* in a two-way folder compare (toolbar and
  *Merge* menu) previews mirroring one folder into the other, or updating it without deleting. The
  read-only preview lists each copy, replacement, deletion, skip and conflict with its reason,
  groups a copy and a deletion of the same contents as a *Rename* and applies it by moving the file
  in the destination (through a temporary name the journal records, so even a crash part way is
  undone), also for a rename only in letter case or accents on file systems that ignore them; warns
  when the filter leaves items out, and exports the plan as versioned JSON with relative paths, the
  filter and a fingerprint of the folder paths, so it is applied only to those folders. Applying
  asks for confirmation (twice for large deletions), checks every file against its SHA-256
  fingerprint first, so a file edited after the preview is never overwritten, copies through a
  verified temporary file, shows the item being changed, and keeps replaced and deleted files in a
  recovery journal outside both folders. A failure or *Stop* undoes the changes, putting back a
  deleted folder with its permissions, and an empty one with its modified time; a synchronization
  cut short is offered for undoing at the next start. File/folder clashes, folders renamed only in
  case and other names that differ only in case or in how accents on Latin letters are written are
  left alone, and so are symbolic links unless *Copy symbolic links as links* (`--sync-links`,
  `"copy_links"` in a job; macOS and Linux) is on: a link is then made, replaced or deleted as the
  link itself, with its target text compared, never followed, and journaled like a file so undoing
  puts it back; a link facing a file or folder stays a conflict. Folders inside each other are
  refused. On the command line: `--sync-plan mirror|update`, `--sync-apply <PLAN> --yes` and
  `--sync-recover`, with exit codes 4 (undone) and 5 (recovery required). A plan whose files or
  journal copies do not fit in the free space of their drives is refused before anything changes (on
  macOS and Linux; Windows does not measure free space), and the JSON result has a `problem`
  (`stale`, `unsupported`, `read_failure`, `write_failure`, `canceled`, `recovery_needed`) when it
  is not a plain success.
- **Edit state in the status bars:** the bar under each text pane shows *Writable*, *Read-only* (the
  pane is locked), *Read-only on disk* (the file cannot be written; save it under another name) or
  *Compare only* (text read from a document, spreadsheet, PDF, program or web page, or a formatted
  copy), and *Modified* while it has unsaved changes. The window's status bar shows the same for the
  active pane, and *Compare only* for the Tree and Formatted views and web pages shown as Markdown.
  A compare-only pane can no longer be unlocked, so its text cannot be saved over the file it was
  read from.
- **Editing at a cursor:** the side-by-side panes edit like a text editor. Click to place the cursor
  and type; Enter splits the line (keeping its indentation), Backspace and Delete join lines, and
  paste puts any number of lines at the cursor. Drag, Shift+click, Shift+arrows, double-click (a
  word) and Ctrl+A select text, which typing replaces; copy and cut take the selection or the whole
  line. Input methods compose at the cursor. Alt+drag (Option+drag on macOS) makes a column
  selection: typing, Backspace, Delete, copy, cut and paste work on the same columns of every line.
  Each action is one undo step (typing in a line is one until the cursor moves), and saving keeps
  each file's line endings, encoding and byte order mark.
- **PDF reports and printing:** *File → Export → PDF report...* and `--report out.pdf` write the
  report of a text or folder compare as a PDF, with no browser: the compared files, rules, counts
  and every difference with its context, line numbers and changed words, side by side or in one
  column (the inline view, `--unified`), with a page header that carries the app icon, page numbers,
  a footer whose *OxideMerge* links to the project page, and a bookmark for each file and
  difference. A folder report lists the files, then with `--report-diffs` (always from the menu) the
  differences of each changed text file, review notes and the review summary. The fonts are embedded
  as subsets, so Chinese, Japanese and Korean print. A sign before each changed line, underlined
  words and hatched gaps keep the report readable in black and white; the color-blind colors apply.
  *File → Print...* (Ctrl+P) opens the PDF in the system's viewer. Options: `--page-size a4|letter`
  (or *US Letter pages* in the menu), `--portrait`, `--whole-file` and `--context`; job files take
  the same fields.
- **Jobs:** `--job <FILE>` runs the compares, reports, sync plans and syncs listed in a versioned
  JSON job file (`.oxjob`) in order, each as its command line would, and prints a JSON summary whose
  exit code is the worst of the jobs. A job without a `kind` is a compare. Paths are relative to the
  job file, `${env:NAME}` in paths is the only expansion, and no shell or other program is run.
  `--job` takes no other options but `--yes` and `--lang`: each job's options are in the file. A
  sync job needs `"apply": true` in the file and `--yes`, and a large deletion also
  `"allow_large_deletion": true`. A report or patch written outside the job file's folder also needs
  `--yes`, and a report never replaces a link or a special file. The jobs after a failure are
  skipped unless `"continue_on_error": true`; unknown fields and newer versions are refused. *File →
  Projects and jobs → Save as job...* saves a folder comparison as a compare, sync plan or sync job,
  with its folders, filter, method, rules and options, and paths absolute or relative to the job
  file; a comparison of a revision, an archive or a web page, whose folders are temporary, cannot be
  saved. *File → Projects and jobs → Run job...* runs a job file as `--job` does, with your saved
  settings rather than this window's changes, and lists each job's result, with the report and the
  compare a click away. Before it runs, it lists the folders a sync job changes, the files written
  outside the job file's folder and any large deletion the file allows, and runs only after you
  allow it, each time. *Stop* stops a synchronization being applied, undoing what it changed, and
  skips the jobs after it; while a job is synchronizing, OxideMerge waits for it before it quits.
- **Copy values in the semantic view:** *Copy value to left* and *Copy value to right* on each JSON,
  XML, TOML or YAML change replace, add or remove that one value on the other side. Only the value's
  text changes; comments and layout stay. The edited file is parsed again and the copy is kept only
  when it has exactly the expected structure; otherwise nothing changes and the view says why. Moves
  are not copied. Each copy is one undo step.
- **Three-way semantic comparison:** in a three-way compare, *Semantic* lists each path that the
  left or right file changed from the middle one as *Only left differs*, *Only right differs*, *Both
  differ the same way* or *Conflict*, with a filter for each. *Use left* and *Use right* copy that
  side's value into the middle pane. An array that both sides changed, where elements pair
  ambiguously, is one conflict for the whole array. `--semantic left base right` writes the same
  report, with `state` per path.
- **Structured files in folder compares:** *Treat JSON, XML, TOML and YAML files with the same
  structure as identical* in *Options → Folder* (or `--structured`) counts such files as identical
  in the *Full contents* method when only key order, layout or comments differ.
- **Subversion, Mercurial and Perforce:** `-L <title>` (`--label`) titles the sides in order, as
  `diff -L` does, and `-u` is accepted and ignored, so `svn diff --diff-cmd oxidemerge` shows
  revision names in the pane headers; `--dl`, `--dm` and `--dr` take precedence. Subversion's
  `merge-tool-cmd` and Perforce's `P4MERGE` can be `oxidemerge` itself. Five files whose merged file
  is the working copy are read as Subversion's order (base, theirs, mine, merged, working copy), and
  four whose base, theirs and result carry the names p4 gives its temporary files (`t1t2t3.tmp` on
  Windows, `tmp.1.2.3` on macOS and Linux) as Perforce's (base, theirs, yours, result). Any other
  four or five files are still refused as too many paths, so a pattern such as `*.txt` never starts
  a merge that would save over one of them. The left pane is mine or yours, the middle is the base
  and the right is theirs, and the middle pane is saved to the result. If that file is unchanged
  when the window closes, the program exits with code 1 and the conflict stays unresolved. Any other
  option, including `-o`, uses the arguments as written, so an existing wrapper still works. Checked
  on Windows with SlikSVN 1.14.2, Mercurial 7.1.2 and p4/p4d 2026.1, and on Linux with Git 2.55.0,
  Subversion 1.14.5, Mercurial 7.2.4 and p4/p4d 2026.1 (3089746): `git mergetool`, `svn update
  --accept launch`, `hg merge` and `p4 resolve` against local repositories and a local server, both
  saved and closed without saving. On Linux, closing a `p4 resolve` without saving is reported as
  *Execution Failed* and *No such file or directory*; that is exit code 1. P4V keeps its own
  argument string. On Linux, P4V 2026.1 (2933292) was checked with it: diff opens the depot revision
  on the left and the workspace file on the right, saving then Accept Merged resolves the file, and
  closing without saving leaves P4V's markers and the file unresolved. The same P4V diff, and
  accepting a merge after saving, were tried earlier on macOS with P4V 2026.3 and were not repeated
  on Windows.
- **Compare with revision in Subversion and Mercurial:** *File → Compare with revision...* (formerly
  *Compare with Git revision...*) and `--rev` (`--git-rev` still works) also take Subversion and
  Mercurial working copies: the nearest `.git`, `.svn` or `.hg` above the path decides. Subversion
  revisions are `BASE` (the default), `PREV`, `HEAD`, a number, `r1234` as `svn log` prints it, or a
  date; the dialog lists the recent revisions from `svn log --xml`. On Windows, that `svn` keeps
  only ASCII arguments, so for a path that is not ASCII it is started in the folder, whose name it
  receives whole: a folder is given to it there as `.`, and a file by its repository URL pinned at
  the working copy's revision, so an older revision is found even when the file had another name
  then, as for an ASCII path. `BASE` of such a file is the pristine copy with the line endings its
  committed `svn:eol-style` gives it, as `svn cat` does, or comes from the server when it was
  committed with `svn:keywords`. Mercurial revisions are `.` (the default), `.^`, `tip`, a number, a
  hash, a tag or another revset, read from the local repository. On Windows, Mercurial is left on
  the ANSI code page: forcing UTF-8 makes every name that code page can spell fail, and a name it
  cannot spell is one `hg` itself cannot open. The error messages that `svn` and `hg` print in that
  code page, in the language of Windows, are shown readably instead of garbled. The list of recent
  revisions, read while you type a path, skips the repository's own `.hg/hgrc`, so browsing to a
  downloaded repository runs none of its hooks; only *Compare* reads it. A Subversion server reached
  over `svn+ssh` that would ask for a password fails instead of waiting for an answer that cannot
  come. With Git and Mercurial, a file whose name is not valid UTF-8 is refused rather than read
  under a changed name. Checked on Windows with the same SlikSVN and Mercurial versions, including a
  Subversion file whose name is not ASCII, and on Linux with Git 2.55.0, Subversion 1.14.5 and
  Mercurial 7.2.4, including a Subversion path that is not ASCII (passed to `svn` as itself) and a
  Mercurial path with brackets.
- **Docker test environment for Linux:** `scripts/docker-test.sh` (`make docker-test`) checks Linux
  from any computer with Docker. It runs Clippy, the tests, a release build and the command-line and
  window checks. It also runs tests against real servers: OpenSSH (keys, passphrases, host
  certificates, jump hosts and keyboard-interactive sign-in through PAM), vsftpd and ProFTPD (FTP,
  FTPS, active mode and client certificates), and Dante and tinyproxy (SOCKS5 and HTTP CONNECT
  proxies). The tests are built for release, as continuous integration builds them. See the
  development guide.
- **Folder reports without folder paths:** *File → Export → Hide folder paths in reports*,
  `--report-hide-paths`, or `report_hide_paths` in a job file names the compared folders Left,
  Middle and Right in HTML, PDF, slideshow, CSV, text and XML folder reports, and keeps their paths
  out of the review notes and review summary the reports carry. HTML and PDF reports keep their
  paths out of their notes, filter and settings too, and warn that file names and the differences
  shown can still be sensitive.
- **HTML report detail:** *File → Export → HTML report detail* (`--report-detail`, and
  `report_detail` in job files) chooses *Summary*, *Standard* or *Full*. *Summary* lists where each
  difference is without its lines (up to 20,000 of them), and a folder report made with it reads no
  file and says each file's differences are left out for that detail; *Standard* keeps the limits
  reports had (20,000 rows in all, 400 per diff block, 2,000 characters per line); *Full* shows
  every row and whole lines, so the page grows with the differences. At any detail, a folder report
  stops showing differences once it holds 1 GiB of them, and does not read the files after that.
  Every HTML report, text reports included, now opens with a box that says whether it is complete or
  counts the files, diff blocks and rows it left out or shortened, and states the policy it was
  exported with. A text report cut by its limit counts the differences left out in its stat cards
  too. Reports stay a single self-contained file; the guide explains why and what each detail costs.

### Changed

- **PDF reports have a cleaner layout:** a report starts with its title, a panel naming the compared
  sides and the counts as a row of cards, beside the panel where the page is wide enough, and a line
  that explains the signs and backgrounds of the compared lines. The parts have headings, the
  settings of a folder report are a table of labels and values, and each file's part starts with its
  name beside a dot in the color of its status. The files of a folder report that show no
  differences, such as binary files, are listed in one *Summary only* table after the parts instead
  of each under a heading of its own. The list of all files has the sizes in a column with their
  ends in line and the dates in a column of their own. The bar above a difference has a stripe in
  the color of its kind, the line numbers of unchanged lines have a quiet background, the tables
  have a header band, and the header of each page names the compared sides. With *Color-blind
  friendly diff colors* on, the dots and counts of the file statuses use those colors too. The
  content of the report and the signs, underlines and hatching that keep it legible in black and
  white are unchanged.
- **All differences colors added lines as a file compare does:** in the *All differences* view of
  two folders, lines only one file has are now shown in the color of added lines and changed lines
  in that of changes, where both had the color of changes.
- **Image differences are marked pixel by pixel:** *Highlight differences* now colors only the
  pixels that differ instead of every block of pixels with a differing one in it. *Block size* still
  sets how near pixels must be to count as one difference to step to.
- **Faint image differences can be seen:** in the blink view the marks of the areas that differ now
  blink with the images, so an area whose colors are only a shade apart flashes instead of looking
  the same in both. The difference view shows the smallest difference in a clear red instead of one
  next to white. The sample `images/gradient.ppm` has such an area.
- **A clearer Formatted view:** a block that differs now has a stripe down its edge as well as its
  colour, and in a comparison of two files a block only the left one has is shown as removed instead
  of in the colour of an added one. The place of a block a file lacks is hatched instead of filled
  grey. The buttons that step through the differences sit on the row of the view switch, followed by
  where you are, such as *3 / 10*. The location pane is narrower and is the scroll bar too, stepping
  to a difference scrolls there smoothly (not with *Reduce motion*), and the block under the pointer
  is tinted. Tables are ruled more lightly with more room in their cells, blocks have more room
  around them, list bullets line up with their text, and the names of the files stand in a strip of
  their own. Tables that stand side by side, such as the sheets of two workbooks, now have columns
  of the same width, and a changed table is tinted lightly so its changed cells stand out. The
  location pane marks the rows of a table that differ instead of the whole table. For Word
  documents, workbooks and PDF files the toolbar counts and steps through the blocks of the
  Formatted view while it is shown, instead of a second row of buttons doing so.
- **Documents open in the Formatted view:** a comparison of Word documents or PDF files now opens in
  the *Formatted* view instead of *Text*; CSV, TSV and spreadsheet comparisons open in the *Table*
  view as before.
- **JSON numbers compare by value:** the Semantic and Tree views, and folder comparisons by
  structure, now treat `1`, `1.0` and `1e0` (or `-0` and `0`) as the same JSON number, as they
  already did for TOML and YAML. Before, a different spelling of the same number was reported as a
  modification.
- **Easier to read Tree and Semantic views:** in the Tree view of JSON, YAML and TOML, values are
  colored by type (strings, numbers, booleans and null, date-times), and faint guide lines mark each
  level of nesting. The change filters of both views are now chips with a colored dot and the number
  of changes of each kind; clicking a selected chip shows all changes again. In the Semantic view
  each change is titled in the color of its kind, and its old value is shown on a red background and
  its new one on a green background.
- **Large text comparisons use several threads:** numbering the lines, which took most of the time
  of a large comparison, is now shared among up to eight threads, with the same results. On an Intel
  Core i9-12900KF (Windows), two 100 MB files compare in 0.80 s instead of 1.66 s, and two 1 GiB
  files in 12.9 s instead of 24.0 s (in the text view, 23.0 s instead of 33.3 s). Comparisons
  running at once, as in a folder compare, share those eight threads rather than each starting its
  own. *Cancel* stops every thread. See `docs/benchmarks.md`.
- **Less memory for large text comparisons:** lines are numbered through a smaller table, loaded
  files give back their spare room, and the text view keeps less per line. Measured on an Apple M2
  Max: two 100 MB files peak at 561 MB instead of 620 MB and compare 7% faster; two 1 GiB files peak
  at 5.5 GB instead of 5.7 GB (engine) and 7.0 GB instead of 7.7 GB in the text view, with the same
  speed (22.9 s against 22.8 s for the 1 GiB view); see `docs/benchmarks.md`.
- **Focus after dialogs and menus:** closing a dialog or a menu with Esc or one of its buttons gives
  the keyboard focus back to the control that opened it, rather than leaving nothing focused; a menu
  command that moves the focus itself, such as *Find*, keeps it there.
- **Screen readers** now read out the difference counter, the merge status, the status bar and
  messages as they change (errors interrupt), and check boxes report whether they are on.
- **Memory of word-level differences** in the text view is now bounded (8,192 rows kept, those
  furthest from the view dropped first and worked out again when shown).
- **Report links:** a file's anchor in a folder report is now made from its path, as in
  `#f-3f9a0c12d4e7`, so a link to a file or one of its differences still works in the next report of
  the same folders; links copied from earlier reports (`#f7d0`) no longer resolve. Printed reports
  repeat the sides above a difference's rows on each page.
- **Menus in short windows:** a menu too tall for the window scrolls within it instead of being cut
  off. A menu of the menu bar stays under its button. Arrows at its top and bottom scroll it while
  the pointer rests on them, and the mouse wheel and the arrow keys scroll it too. *Open project*
  and *Save as project* moved to a new *File → Projects and jobs* submenu, with the new *Save as
  job* and *Run job*, so the File menu fits more windows whole.
- **HTML reports** are easier to read, search and share: - A folder report counts the files with
  different contents, the files on one side only and the differences exported apart. Its index lists
  every changed or one-sided file, and a file shown without its differences says *Summary only* and
  why.
  - Each file says how it was compared, such as *Text*, *Spreadsheet cells*, *Document text* or the
    converter program. Each difference gives its sheet and rows, its PDF pages, or its notebook
    cell, and a changed CSV, TSV or spreadsheet row lists the fields that changed, as in `Alice ·
    score · 90 → 95`. A spreadsheet value reads as the sheet shows it, with the value it stores when
    that differs, as in `741,700 (741700)`; a sheet's title rows above its header and rows ending in
    empty cells no longer keep its fields from being listed, and a header over two rows names a
    column by both, as in `Quarter Q3`.
  - A changed binary file that OxideMerge or a configured converter reads as text, such as an ELF
    program, shows the differences of that text in HTML, PDF and slideshow reports and in the tab of
    all the differences, rather than only that it is binary. When that text is the same, the report
    says the files differ in bytes it leaves out.
  - A *Comparison settings* section shows the method, filter, options and report limits, and a note
    says what the report leaves out or shortens.
  - *Previous* and *Next* buttons with a counter go through the differences across files, and a link
    to a difference opens its file and scrolls it below the header.
  - Search covers file names and paths, or the text of the differences, with a count of matches and
    a *Clear* button.
  - On a phone the index folds away and the page fits the screen.
  - The page carries its language, labels its controls and their states for screen readers, shows
    keyboard focus, and has more contrast in the light theme.
- **PDF folder reports** hold what the HTML folder report holds: - The summary counts the files with
  different contents, the files on one side only, the differences exported and those left out.
  - A *File differences* index lists every changed or one-sided file with its differences drawn, or
    *Summary only* and why, and how it was compared; each entry links to the file.
  - Every changed file has its own part, a file shown without differences included. Each difference
    gives its sheet and rows, PDF pages or notebook cell, and the fields of a changed CSV, TSV or
    spreadsheet row.
  - The *Comparison settings* section and the note of what the report leaves out or shortens follow
    the summary, and the PDF carries the language of its text.
- **About** shows just the build date for a release build, and the build date together with the
  commit it was built from for any other build, instead of one or the other.
- **File → Export** has three reports: *HTML report...*, *Slideshow report...* and *PDF report...*.
  *Generate report...* and *Generate report with file differences...* are gone: *HTML report...*
  does what both did (a folder report includes the differences of every changed text file), and its
  save dialog also offers XML, and for a folder CSV and plain text.
- **Slideshow reports** carry the OxideMerge icon in their header, embedded in the file; the icon
  and the last slide link to the project page.
- **Folder slideshows** hold what the HTML folder report holds: the title slide counts the files
  with different contents, the files on one side only and the exported diff blocks, and says what
  the slideshow leaves out. Each slide says how its file was compared and gives the sheet and rows,
  PDF pages, notebook cell or changed fields of its difference. The last slide lists every changed
  or one-sided file, linked to its first slide or saying *Summary only* and why, followed by the
  comparison settings. The slide buttons have names for screen readers, the slide count is
  announced, and a long closing slide scrolls from its top.
- **HTML reports** carry the OxideMerge icon in their header, embedded in the file (about 10 KB),
  and move: the sections and file cards fade in, the counts in the summary cards count up, cards
  lift under the pointer, opening a file slides its differences in, and the difference that N or P
  goes to pulses. A browser set to reduce motion, and printing, get a still page.
- The README shows the OxideMerge icon next to its title.
- The English and Traditional Chinese READMEs are reorganized for users and use simpler wording. The
  build, test, continuous integration and release instructions moved to a new development guide
  (`docs/development.md`, `docs/development.zh-TW.md`).
- **Semantic TOML and YAML:** numbers compare by value also between integers and decimals (`1`
  equals `1.0`, `1e23` equals `100000000000000000000000`) and exactly, not as 64-bit floats; YAML
  integers too large for 128 bits compare by their digits, and a TOML integer outside 64 bits is
  reported as out of range, as the TOML specification requires. TOML date-times with a time zone
  compare by the moment they name, and YAML keys by value (`0x10:` and `16:` are one key, so a
  mapping with both `0x10:` and `"16":` is refused). An empty YAML document is `null`; `!!int`,
  `!!float`, `!!bool` and `!!null` must fit their value; tags on keys other than `!!str`, and on
  mappings or sequences other than `!!map` and `!!seq`, are refused. TOML files are limited to 4 MiB
  like YAML.
- **Comparing with a revision:** exporting a revision's folder (Git, Subversion or Mercurial) is
  refused if it would come to more than 8 GB or 500,000 files, the same limit an archive extraction
  already had, so a mistaken or huge revision cannot fill the disk.
- **Release baselines:** a suspected rename with edits needs at least three shared lines, so two
  tiny files with one line in common are no longer paired. An important path also flags a move or
  rename from it. `--split-rename` and `--important-path` accept `\` between folders and a leading
  `./`; `--split-rename` reports a path that is not an added file, and both are refused outside
  baseline, release report and impact analysis.
- **Impact analysis:** Objective-C `#import "…"`, TypeScript `import x = require(…)` and `.js`
  imports of `.ts` sources are exact imports; a `.h` header that only reads as C++ is read as C++;
  only the `<script>` blocks of Vue and Svelte components are read; Rust attributes such as
  `#[derive(…)]` count as part of a definition, and a name defined twice changes with either
  definition. Several reasons for one line are one finding (rule `literal-reference-v2`, so name and
  path findings dismissed before need dismissing again), and lines with an exact finding are dropped
  before the 500 name and key findings are counted. Files of up to 1 MiB are indexed in parallel.
- Every interface language now translates the *Text layout* choices (*Aligned rows*, *Compact
  rows*).
- **User guides:** reorganized by task (text, merging, folders, binary, images, web pages, filters
  and rules, saving and reports, analysis tools, then the reference chapters), with the long
  paragraphs split into steps, lists and tables. The English guide uses short sentences in plain
  English for readers whose first language is not English; the Traditional Chinese guide uses
  Taiwanese terms and the program's own wording, without mixed-in English. The guides now describe
  the *Important path fragments* field of the baseline panel. All screenshots were taken again from
  the current version, and new ones show the *Select files or folders* dialog, the file compare
  below the folder list, the inline view, the CSV table view, the Formatted web mode, merge
  verification, semantic comparison, the review workspace and the release summary.
- **Web compare no longer uses a browser:** the Full page and Screenshot (visible area) modes are
  removed, with the Edge, Chrome, Chromium or Brave they started headless and the *Browser used to
  render pages*, *Screenshot width* and *Screenshot height* options (the options tab is now *Image /
  Binary*). The Formatted, Text, HTML source and Resource tree modes convert the HTML as downloaded,
  in the window and with `--cli`, so `samples/web/left.html` against `right.html` opens in a few
  milliseconds instead of about 2 seconds. Page scripts never run, so content they add is not
  compared. Settings saved with a screenshot mode open web pages in Formatted. The Text mode leaves
  out hidden elements, as the Formatted mode does, and no longer includes the page title. The
  *Render pages in the browser for text and HTML* option is removed.
- **Formatted web compare is faster:** a large table lays out only the rows in view, and measures
  its column widths once, so scrolling a page with a table of 1,500 rows takes about 2 ms a frame
  instead of 35 ms. The pages are converted, lined up and compared on the loading thread, so opening
  a large page no longer holds up the window.
- **About from the title bar:** clicking the name *OxideMerge* next to the logo opens the About
  dialog too, as clicking the logo does. Screen readers name the two as a button.
- **The About dialog shows the slogan:** "See the Difference. Merge with Confidence." replaces the
  tagline and the one-line description, in every language, and the Credits section is gone.

### Fixed

- **Headings are bold in Chinese, Japanese and Korean:** the semibold title font has no CJK glyphs,
  so headings in those languages, such as the ones in the About dialog, fell back to the regular
  face. A bold Han or Hangul face is now added to the title font: Microsoft JhengHei or YaHei Bold,
  Yu Gothic Bold or Malgun Gothic Bold on Windows, PingFang Semibold, Hiragino Sans W6 or Apple SD
  Gothic Neo on macOS, and Noto Sans CJK Bold or Nanum Gothic Bold on Linux. Other languages load no
  extra font.
- **The binary location pane shows where bytes changed:** after an insertion or deletion, the one
  difference that runs to the end of the file filled the whole location pane, and the moved-block
  marks drawn over it in a near-white color hid the real edits. Each side's column now shades its
  moved blocks lightly and marks with solid bars only the differing bytes that no moved block
  accounts for, so an inserted or overwritten byte stands out.
- **Paths that are not valid Unicode reopen:** a file whose name is not valid UTF-8 on Linux (or
  holds a lone UTF-16 surrogate on Windows) was saved in the session, a workspace or a recovery
  snapshot with its odd characters replaced, so it could not be opened again. Such a path is now
  kept exactly beside its readable text; older settings still load as before.
- **The Rules tab of Options fits a small window:** in French, Japanese, Russian, Spanish and
  Portuguese its row of buttons widened the dialog past an 800 × 600 window when no rules file
  existed yet, and in every language a rules file with a long name or description did the same. The
  row now wraps, and long names and descriptions are shortened (in full on hover).
- **Very large comparisons give the same result on every run:** files are split at lines found once
  on each side and compared gap by gap, and one 2-second limit used to cover all the gaps, so on a 1
  GiB pair the gaps compared after it were shown coarsely and the result depended on the machine's
  speed. Each gap now has 2 seconds of its own (20 for the whole file) when the comparison runs in
  the background, where *Cancel* can stop it between gaps. A comparison made again after an edit,
  which the window waits for, still has 2 seconds in all. A 1 GiB comparison takes about 1.5 s
  longer, for the finer result.
- **Undoing a synchronization the program ended in no longer fails on a folder it made:** when
  OxideMerge ended while a copy was still under its temporary name in a folder the synchronization
  had just created, the first attempt to undo it could not remove that folder ("Directory not
  empty"). Undoing now removes the synchronization's temporary files first. When something still
  cannot be undone, the message now says what to do next, and choosing *Undo those changes* again is
  safe.
- **An FTP upload no longer risks losing its end:** the data connection was closed while the server
  might still send on it (a TLS session ticket, say). That reset the connection, and the server
  could throw away the end of the file before reading it. OxideMerge now waits for the server to
  close its side first.
- **PDF reports keep code in one font on a system without the code fonts they look for:** a font
  found for Hebrew, Arabic or Thai came before the built-in code font, so it drew the digits and
  spaces between letters in the built-in font. The built-in font now comes first.
- **An interrupted synchronization is no longer missed while another program starts:** the check of
  whether a synchronization journal is still in use could see it as in use for a moment after the
  synchronization had let it go, when a process (`git`, say) was being started at the same time, and
  leave it out of the list to undo. It now tries again briefly.
- **In-line highlighting now follows the rules' substitutions and *Ignore numbers*:** a changed line
  no longer highlights text that a substitution replaces (a timestamp, an address) or digits ignored
  by *Ignore numbers*, in the text view and in reports; only the parts that still differ are marked.
- **Comparing with a revision no longer follows a symbolic link out of it:** a tracked symbolic link
  pointing outside the exported copy (in Git, Subversion or Mercurial) is dropped rather than
  checked out, the same protection an archive extraction already had. Without this, opening a
  revision containing such a link could show the content of an unrelated file elsewhere on disk as
  if it were part of the revision.
- **A Git revision's submodules now count against the same 8 GB / 500,000-file export budget as the
  rest of it**, instead of each submodule getting that budget again on its own; a revision with many
  or deeply nested submodules could otherwise come to a multiple of the stated limit before being
  refused.
- **Web pages that could fill memory or never finish:** a table's merged cells are laid out within
  one limit for the whole table, its row groups and padded rows included, and a span over the rest
  of a long table no longer takes minutes; quotes and lists nested more than 32 deep are read as
  their text, so a page of unclosed ones no longer grows with their number squared. *Stop* and
  changing the mode end the conversion of a page. A link opens only a web or mail address, or a file
  on this computer from a page on it, decided after the address is decoded, so `&#106;avascript:`
  and links to other computers' shares are plain text. A table whose first row is data with a merged
  cell gets an empty header row, so the rows that cell reaches are no longer drawn as header rows.
- **Folder synchronization in more unusual cases:** when links are copied, a folder that became a
  link after the compare is a conflict, and nothing in it is copied or deleted through the link. A
  renamed file is moved only when its old place is still inside the destination and its time and
  permissions match the source's; otherwise it is copied, so the destination gets the source's time
  and permissions. Files that are only moved no longer count against the free space. A name renamed
  only in case or accents is no longer deleted a second time under its other spelling. A file or
  link that appears at the target after the preview stops the synchronization instead of being
  overwritten.
- **PDF reports stay within their size and show every change they list:** a report draws at most
  20,000 lines of compared text, a wrapped line counting for each line it takes, with `--whole-file`
  too, so two large logs no longer fill memory. A difference that is cut keeps at most 100 unchanged
  lines above its change, so a large `--context` no longer hides the change. Code fonts no longer
  join `!=` or `->` into one sign, and changed-word marks stay under their characters. Each column
  is labeled with its side, a difference continued on a new page names its file, the folder file
  list repeats its header on each page, and a cell too tall for a page is cut. Hebrew and Arabic
  text reads right to left, with its numbers (dates, phone numbers, percentages and prices kept
  whole) and brackets in place and Arabic and Persian letters joined, and Hebrew, Arabic and Thai
  print with an installed font whose licence allows embedding a subset of it. Characters no font has
  are listed at the end of the report and on standard error. Color-blind colors show changes in
  purple and conflicts in yellow, as in the program. The temporary file for *Print* is readable only
  by you and deleted when OxideMerge closes. The review summary section and the font and page-size
  errors are translated.
- **Formatted Word, workbook and PDF views of crafted files stay within memory:** a table is cut to
  1,048,576 cells and 1,024 columns, including a merged area over a whole sheet or a Word row padded
  to the widest; a workbook's text is counted as it is read, number formats show at most 30
  decimals, and tagged PDF text is counted across all pages. A part of more than 3 million elements
  is reported instead of read, and elements share their namespace names. Like the Text mode, the
  Formatted mode now ends with a line when it leaves some of a file out. *Cancel* works while
  tables, pictures and PDF pages are read, and each picture is read and fingerprinted once. Large
  tables no longer freeze the window while their columns are measured.
- **Document reading details:** text moved with tracked changes is read once, where it was moved to,
  in the Text mode as well. A line break inside the words of a table cell or a PDF cell no longer
  splits the table, and a heading or list item with one stays one line. A paragraph or cell ending
  in a backslash, such as `C:\temp\`, keeps it. Rows of a table nested in a content-controlled row
  no longer show again as rows of the outer table.
- **Undo in large files no longer keeps a copy of the text for each step:** only the latest undo and
  redo steps hold the whole text; each older step keeps only the lines it changed, so editing a pair
  of large files no longer holds ten or more copies of them in memory, and more steps are kept.
- **Compare with revision stays responsive on slow repositories:** revision hints are detected in
  the background. Closing the dialog or replacing an obsolete revision request cancels its Git,
  Subversion or Mercurial log process instead of leaving the request running. The revision itself is
  also read in the background, with *Cancel* for a server that is slow or does not answer; an error
  brings the dialog back with the path and revision you entered.

- Multi-cursor word deletion merges overlapping deletion ranges before editing, preventing extra
  text from being removed. Copy and Cut read the original selections and copy each whole line once;
  multiple cursors on one line no longer cut subsequent lines. Undo restores all original cursors in
  one step.

- **The view and the text cursor stay with their text after an edit:** copying a difference, Undo,
  Redo, a paste or a file reloaded from disk that adds or removes rows above the view no longer
  slides other text into it; the line at the top, the cursor row, the column selection and the text
  cursor with its selection move with their lines. A cursor moved or typed just past the top or
  bottom edge scrolls one line rather than jumping to a third of the way down. Clicking one of the
  last two lines in view, or dragging a selection to the bottom edge, no longer jumps the view
  either: the drag scrolls smoothly with the selection's end at the edge. With word wrap on, an edit
  above the view keeps it on the same display line of a wrapped line rather than the first one.
- **An edit makes only the hunks it changed need a new review:** editing a reviewed file still puts
  the file's decision out of date, but a decision on a difference goes out of date only when the
  edit changed its lines or the two lines around them. Before, every difference's decision did.
- **Saving no longer replaces a file that is read-only on disk:** *Save* and *Save As* in a text
  compare, and *Save* in *All differences*, used to replace such a file whenever its folder could be
  written, although the pane said it could not be. They now refuse with a message and keep the
  edits, so the file can be saved under another name. Folder synchronization still replaces
  read-only files, as before.
- **High contrast in the dark theme:** the changed-word highlights were made lighter, which left the
  light text on them at as little as 2.6:1. The high-contrast look now keeps the text on every line
  color at 4.5:1 or more; a test checks that, and that the text cursor has 3:1 or more on every line
  color in every look.
- **One thing per Escape:** with the search bar open and text selected, one `Esc` closed the bar and
  also ended the selection, and with a context menu open it ended the selection too. Now each `Esc`
  does one thing, in order: a menu, a dialog or a field being typed in, the search bar, the
  selection, then the text cursor; only then does `Esc` close the tab.
- **Option+letter on macOS:** with the text cursor in the text, `Option+Z`, `Option+S`, `Option+C`
  and `Option+P` typed their character (Ω, ß, ç, π) and also switched wrapping, set a
  synchronization point, collapsed the matching lines or showed the file pane. They now only type;
  the commands stay in the menus, and the keys work again once the cursor leaves the text.
- **Right-click and the text selection:** a right-click in the selected text keeps it, and *Copy
  text* copies just that text rather than the whole line; a right-click elsewhere moves the cursor
  there first, so the menu acts where it was opened. A selection that ends at the start of a line no
  longer counts that line among the selected rows, so copying the rows of a whole selected line to
  the other side copies only that line.
- **Keys in the inline view:** a text cursor left in the side-by-side view no longer takes keys
  while the inline view is shown, so `Esc` and, on macOS, `Option+←` and `Option+→` work there
  again, and `Ctrl+]`, `Ctrl+[` and *Replace* no longer change text the inline view does not edit.
- **Undo steps and unsaved state:** a paste in the text cursor is an undo step of its own rather
  than joining the typing before it, and a save ends the typing step, so Undo stops at the saved
  text and shows it as saved. Undo and Redo never write a read-only pane: a step that would change
  only read-only panes is refused with a message, and other steps leave those panes as they are.
  Choosing another encoding for a writable file can be undone, and text from before a file was read
  again from disk comes back as unsaved. Undo and Redo mark a review as out of date, as other edits
  do.
- **Accents and emoji stay whole in the text cursor:** the arrow keys, Backspace and Delete move
  over and remove whole characters, so a letter with a combining accent, a flag, an emoji sequence
  such as 👩‍💻 or a Hangul syllable written as jamo is never split, and a click, Up or Down never
  puts the cursor inside one.
- **Clicks on wrapped lines:** with word wrap on, a click to the right of a wrapped display line
  puts the cursor at the end of that line instead of on a character of the next one.
- **The text cursor on wrapped lines:** with word wrap on, the up and down arrows, `PgUp` and `PgDn`
  move by display line, keeping the column, instead of jumping over the rest of a long line, and
  `Home` and `End` (`⌘←` and `⌘→` on macOS) go to the start or end of the display line first, then
  of the whole line. With `Shift` they extend one selection, and the view follows the cursor down a
  line longer than the window.
- **Translations:** the message about skipped web resources now gives the right reason in every
  language, and *Saved as* no longer reads as a future action. English counts read correctly for one
  item (`1 difference(s)`). German, French and Russian messages read correctly with the side names
  filled in, and Russian counts agree in number. Terms are more consistent within each language (for
  example *tab*, *merge*, *fold* and *only on one side*), and Simplified Chinese uses *访达* for
  Finder. Every kind of outcome a comparison or a synchronization can report — *another reading is
  as likely*, *no longer as it was*, *not supported*, *could not be read*, *could not be written*,
  *stopped* and *needs putting back* — now has one name in each language, used wherever a feature
  leads with the kind of problem before its detail.
- **Web page compare:** *Stop* also ends the download of the pages and their resources as data
  arrives, instead of letting it run on in the background; a server that sends nothing is still
  waited for until its 30-second timeout.
- **Impact analysis:** a style sheet ending inside an `@import` no longer stops the analysis; files
  with lone carriage-return line endings report the right lines; cancelling stops the symbol phase
  too; the index cache no longer mixes up files read by different grammars; the first use of an
  imported name is no longer a property or key of the same name.
- **Semantic TOML:** changes in a table point at the table's own lines.
- **Semantic paths inside paired arrays:** a change inside an array paired by key or reordered now
  names the element on each side; before, nested paths and the old place of a move used the second
  side's position. An XML attribute change points at the attribute, not the whole tag.
- **File compare below the folder list:** *Next difference* and *Previous difference*
  (`Alt+↓`/`Alt+↑`, the *Compare* menu) now work in it, and past the last or first difference, they
  and its arrow buttons move on to the next or previous file with differences; *First difference*
  and *Last difference* (`Alt+Home`/`Alt+End`) work there too. A key pressed while a file is still
  loading waits for it. Without the docked compare, they select the next, previous, first or last
  file with differences, and with a review filter only the files it lists.
- The *Diff algorithm* option shows *LCS* instead of *Lcs*, and `--help` lists TOML and YAML for
  `--semantic`.
- **Merge verification** reports a merged preview that no longer parses as a semantic document.
- **Folder merge undo:** the copies are kept next to the merged files, so a deleted file is only
  moved, and moved back on undo, and no room is needed on another disk; files are put back
  atomically, a new `.bak` is removed only after its file was put back, removed folders come back
  with their permissions, and when a file cannot be put back the copies folder is kept, named in the
  error, and lists in `index.txt` which file each copy was. Each file is checked again just before
  it is written.
- **Review workspace:** saving waits until the decisions were checked against the files, and a
  decision on files that changed is saved stale instead of renewed. A file that cannot be read for a
  moment no longer passes its decision to another file with the same content.
- **Saving on Windows** no longer fails while a background re-read of the file is running, and
  retries briefly when another program, such as a virus scanner, has the file open.
- **Formatted web pages:** a list item, definition or block element now ends a hidden paragraph as
  in a browser; a stray end tag no longer ends a hidden element early; the `<base href>` in the page
  head resolves links; very deep hidden markup no longer slows the conversion.
- The *Array matching key* field stays in place and keeps its focus while the report is made.
- Folder column headers tell screen readers the sort direction again.
- *Review* links from impact findings do nothing for a file that is not in the comparison, instead
  of selecting a missing file.
- **Windows:** folder synchronization copies into a folder whose path is just under the old
  260-character limit. The name of the temporary copy counts towards the limit as much as the folder
  does, so a folder of 224 to 259 characters was still refused with *The system cannot find the path
  specified*.
- **Formatted web pages:** the difference marks beside the pages stay where they are while the pages
  are scrolled. A row is measured only once it is drawn, so scrolling through a page of tables
  replaced each estimate with a real height and moved everything below it, taking the marks and the
  scroll thumb with it. The overview and the scroll bar now use a height worked out from each row's
  content, which drawing never changes; the pages themselves still scroll by their measured heights,
  and the viewport box is carried between the two.
- **HTML:** comparing pages as *HTML source* no longer offers the Semantic and Tree views. HTML is
  not XML, and a page that opens with an XML declaration, as an XHTML page does, was taken for an
  XML document; the views then had nothing useful to show.
- **Folder synchronization:** a synchronization that has just succeeded is no longer offered for
  undoing. A window looking for synchronizations that did not finish read each journal's header
  before taking its lock, so one that finished in between — removing its header and only then
  letting the lock go — was still listed, and undoing it would have taken back correct work. The
  header is now read again once the lock is held, and *Undo those changes* takes the lock before the
  header for the same reason. A journal that has gone by then is nothing to undo rather than a
  failure.
- **Windows:** folder synchronization copies and deletes files whose path is longer than the old
  260-character limit. Such a path was staged correctly but could not be renamed into place, so the
  file was refused with *The system cannot find the path specified* and the changes before it were
  undone. Paths are now handed to the system in their extended form where they are too long for the
  old one.
- **Folder synchronization:** a file another program holds open is reported as one that cannot be
  read, rather than as one that changed after the preview. Nothing is touched either way, but the
  advice the message leads to is different. Where several things are wrong at once, the kind of
  problem reported is the one named by the first message rather than the last.
- **Tree view:** `Tab` reaches the tree, which is one stop in the tab order as a tree should be: it
  draws a focus outline, the arrow keys then move through the rows without clicking a row first, and
  what holds the keyboard is named after the current row, so a screen reader reads out the row's
  state and both of its sides. Previously the tab order went past the rows and the arrow keys only
  worked after a click.

## [0.9.7] - 2026-11-01

### Added

- **Inline view** for 2-way text comparisons (the toolbar toggle next to word wrap, or *Inline view*
  in the command palette): one column with removed lines above the added lines that replace them,
  old and new line numbers, and unchanged runs folded. Moving between differences and copying them
  to the other side work as in the side-by-side view; the arrow keys move along the lines and Copy
  copies the current line. Editing and selecting lines stay in the side-by-side view.
- **Merge bar** for 3-way comparisons: how many conflicts are left, *Next conflict* (wrapping
  around), *Take left*, *Take both*, *Take right*, *Mark resolved* for a conflict edited by hand,
  and *Save result*, which turns into the main button once no conflicts are left.
- **Start page launcher:** type, paste or browse two (or, with *3-way*, three) paths and compare
  them without opening a dialog; *More options…* opens the full Open dialog. Recent comparisons are
  cards. The first start offers a sample comparison in a temporary folder, which is removed when its
  tab closes and is not added to the recent list.
- **Accessibility options** in *Options → General* and the command palette: color-blind friendly
  diff colors (blue, orange, purple and yellow instead of green and red), high contrast, reduce
  motion and compact density.
- **Search commands** field (⌘K / Ctrl+K) in the title bar, which opens the command palette; narrow
  windows keep the icon.
- **Formatted web page compare:** the new *Formatted* mode, the default for web pages and HTML files
  (a mode chosen before is still remembered), turns each page into Markdown and shows it formatted,
  side by side, with headings, emphasis, links, lists, quotes, code blocks and tables. Pages are
  compared block by block; changed blocks are highlighted and lined up with the changed block of the
  same kind on the other pages (a heading with one of the same level first), with the changed words
  highlighted within them as in the text compare (following *Inline differences*). Tables are drawn
  with lines around their cells; their rows are lined up, with the changed words in each cell
  highlighted, and cells of rows or columns only one page has highlighted whole. The difference
  buttons and keys step through them, and as in the text compare the current difference is
  highlighted more strongly and the blocks being compared are outlined on every page; clicking a
  block makes it the compared one, and stepping goes on from there. The pages scroll only when the
  difference is out of view, and a location pane gives an overview of the differences, as in the
  text compare. Content the browser does not show, also when a style sheet hides it, is left out,
  and images appear as links. Text that reads like a character reference, such as `&copy;` on a page
  about HTML, is shown as written. The console compare (`--cli -t web`) compares the Markdown when
  this mode is selected. Sample pages with complex text, headings and tables are in
  `samples/web/formatted`.
- **HTML files open in the web page compare** (`.html` and `.htm` on every side), so they show
  formatted by default; `-t text` or *Compare as → Text* compares their source, and a merge with an
  output file (`-o`) or a console `--patch` still uses the text compare.
- **TOML and YAML semantic compare:** the *Semantic* view and `--semantic` also read TOML and YAML
  (`--format toml` or `yaml`, or from the extension), comparing tables and mappings without regard
  to order and numbers by value. YAML is read by the YAML 1.2 core schema, one document of at most 4
  MiB without aliases, complex keys or custom tags, within the existing nesting and node limits.
- **Semantic changes as a path tree,** with a count on each branch, and a **Moved** kind for array
  elements that only changed place. *Array matching key* (`--array-key MEMBER`) pairs the object
  elements of arrays by a member such as `id` instead of by position.
- **Release summary:** the time each side was captured, category counts that filter the list, and a
  *High priority* list of changes with risk flags. A deleted and an added text file that share at
  least half of their lines are shown as a **suspected rename** with the share of matching lines;
  *Not a rename* (`--split-rename PATH`) keeps them apart.
- **Exact impact findings:** *Potential impact* recognizes JavaScript/TypeScript, Python, C/C++,
  CSS, Rust and JSON `$ref` imports of a changed file and labels them exact; changed nested JSON,
  TOML and YAML keys are also searched for as dotted paths. In a folder comparison, *Review* opens
  the file of a finding in the review workspace.
- **Merge plans warn** when both sides edit lines close together or change the same setting in
  different places.
- Review decisions follow files renamed without changes, and ambiguous renames are marked for review
  again; review bundles with unsafe or missing entries are refused.
- **Function and type impact:** for changed JavaScript/TypeScript, Python, C/C++ and Rust files,
  *Potential impact* compares the top-level functions, types and constants, and a file importing a
  changed or removed one by name (also under another name) gets an exact finding at its first use;
  the name's first use in other files of the same language is a heuristic finding. Matches of names
  and configuration keys stop at 500 with a note counting the rest, instead of failing the analysis
  when a broad change hits common words.
- **How sure a semantic change is:** each change says whether its array elements were paired by the
  array matching key, as a reordering or by position, and changes another reading explains as well,
  such as either element of a swap, are marked *ambiguous*. A note says when the array matching key
  cannot pair an array. Reports add `confidence`, `ambiguous` and `notes`.
- TOML and YAML samples: `config/service.toml` and `config/deploy.yaml` in `samples/left` and
  `samples/right` differ in layout almost everywhere but in only a few settings, and
  `samples/three/settings` holds the 3-way merge settings as TOML and YAML as well as INI.
- Saved JSON and XML semantic, release summary and impact reports in `tests/fixtures/reports`; the
  tests fail when a report of the same inputs differs from them.

### Changed

- **Folder auto merge is all or nothing:** every item is checked before anything is written, and if
  one changed since the plan nothing is merged. A *Stop* button ends a running merge, and stopping
  it or a failed change (a read-only folder, a full disk) undoes the changes made so far.
- *Potential impact* reads imports and definitions of JavaScript/TypeScript, Python, C/C++ and Rust
  files from their syntax trees, parsed with Tree-sitter, and imports of other files from the code's
  tokens, so imports spanning lines are found and imports inside comments and strings are not; Rust
  `use crate::…`, `super::…` and `self::…` paths and JavaScript re-exports count as imports. A file
  with code the parser could not read is listed as partly assessed. The application is about 10 MB
  larger for the grammars.

- The footer of HTML reports of folder and file comparisons links *OxideMerge* to the project page,
  https://github.com/kuopinghsu/OxideMerge.
- CI builds, tests and packages the macOS app, and runs the macOS benchmarks, on the macOS 15 runner
  image, since the macOS 14 image is retired on November 2, 2026. The app still runs on macOS 11 and
  later.
- Review, verification and baseline panels open in a side drawer, toggled by the button at the right
  end of the toolbar, instead of taking space below the comparison.
- **Folder comparison:** chips under the paths count *All*, *Different*, *Only in Left/Right* and
  *Identical* items and show or hide each kind with a click, replacing the counts in the status bar.
  Folder rows say how many items differ inside them; a colored bar at the left edge marks
  differences instead of tinting whole rows; one *Modified* column shows the newest date and which
  side is newer; the *Folder* column is left out in tree mode. In a 3-way comparison, an item
  missing from one side only is counted, shown and hidden with *Different* rather than with *Only
  in*, which now covers items on one side alone. Folders left uncompared by a comparison that is not
  recursive count only in *All*, as in the console comparison, and stay listed whichever kinds are
  hidden.
- The text comparison toolbar is grouped into Differences, Merge, Edit and View, with captions in
  wide windows. The status bar no longer repeats the difference count shown in the toolbar.
- The gutter between panes is calmer: the connector of the current difference stands out, the others
  are faded, and the copy arrows appear on the current or hovered difference.
- Tab titles name a file shared by both sides once, with the folders that differ as a subtitle. Tabs
  with unsaved changes show a dot in place of the close button until hovered.
- The user interface is built on egui and eframe 0.37 (from 0.31), which the formatted web page view
  needs. Menu items sit slightly inside their menu, and screen readers name menu items by their
  label alone, without the shortcut, and drop-downs by the caption beside them.
- Icons are drawn instead of taken from font symbols (sort arrows, tree arrows, warnings and the
  Help icon), so they look the same with every font, and colors, sizes, corners and spacing come
  from one set of theme values. The common icons (compare, folder, file, search, settings, theme,
  arrows, history, filter, export, image, binary, web page, add, check and side drawer) follow one
  outline set on a 24-unit grid, and all icons use its lighter line; *Options* now shows two sliders
  instead of a gear. Buttons, chips and toggles show distinct hover, pressed, selected, disabled and
  focus states in every theme and high contrast mode, and dialog buttons react to hover.
- Toolbars start a new row for a group that no longer fits instead of running past the window edge,
  and folder columns start narrower in narrow windows so every column stays in view. Narrow windows
  leave out the name next to the logo in the title bar.
- Screen readers name the tree arrows ("Expand …" / "Collapse …"), the Git revision picker, the
  scroll bars, the location pane and the comparison areas.

### Fixed

- The Formatted web page compare stops at every changed block when stepping through the differences.
  Changed blocks next to each other counted as one difference, so *Next difference* skipped all but
  the first, such as an item added after a changed one at the end of a list.
- Decisions on documents compared through a converter stay current when a review is reopened,
  instead of always being marked for review again.
- Merge plans no longer warn that an insertion on one side is a deletion.
- *Next unreviewed* and the links to a file in the review workspace open folders collapsed in the
  tree to show the file.
- The close button of the Help & Shortcuts dialog sits at the right edge of its title bar, as in the
  About dialog, instead of short of it: the dialog is now exactly as wide as its panels and scroll
  bar, and shortcuts too long for their column, such as `Shift+↑ ↓ / Shift+PgUp PgDn` on Windows and
  Linux, wrap instead of widening a panel.
- The close button of the About and Help & Shortcuts dialogs is announced as "Close" to screen
  readers.
- **Web page compare** no longer leaves out text inside `display: contents` elements, which hid it
  from the Text mode and the highlights altogether, nor the text of web components (open shadow
  roots, with their slotted content in place). Highlights are painted in shadow roots too.
- With *Render pages in the browser for text and HTML* off, the Text and HTML source modes show the
  pages as downloaded even after a screenshot mode has rendered them. Rendered pages are rendered
  again after the browser or the screenshot size changes in Options.
- **Web page compare** is sturdier with pages that misbehave: - A page that redirects after it
  loads, or opens an `alert`, `confirm`, `prompt` or print dialog, no longer fails the comparison or
  waits until the time limit: dialogs are dismissed and the page the redirect leads to is read.
  - A page that cannot be reached, does not load in time or crashes its tab is reported in its own
    pane header with a blank screenshot, and the other pages are still shown. Error pages with an
    empty body (such as an empty 404) show their status instead of failing.
  - The pages are asked for at the same time instead of one after the other, so slow pages no longer
    add up, and Stop or closing the tab ends the wait at once instead of after the time limit.
  - Text and highlights are read in a separate script context, so pages that redefine `Array`,
    `JSON` or other globals cannot break them, and a page whose highlights cannot be painted is
    still compared.
  - XHTML pages and text with unpaired surrogates are read correctly, and text hidden inside a
    closed `<details>` or `content-visibility: hidden` element is left out.
  - On macOS and Linux the browser no longer asks for keychain or password store access, its
    messages are limited in size, and its pipes are not passed on to other programs.
- The folder comparison toolbar no longer draws its filter, rules and method chips over *All
  differences* and *Export HTML* when they do not fit, and the image comparison toolbar no longer
  runs past the window edge in windows narrower than about 1200 points: both switch to icons and
  shorter chips. Title bar icons that no longer fit are left out rather than overlapping the menus.
- In 3-way text comparisons, windows narrower than about 780 points no longer push the panes, the
  pane footers and the scroll bar past the right edge.
- Very short panes no longer crash the custom scroll bars.
- In dark high contrast mode, hovered accent buttons are told apart from resting ones.

## [0.9.6] - 2026-10-30

### Added

- About and `--version` show a short Git revision for development builds, with `-dirty` for tracked
  source/index changes; clean optimized builds at the matching version tag retain the UTC build
  date. The copyright year always uses the calendar date.
- Escape closes the active comparison tab after open dialogs, search, previews and editors have
  handled it, retaining the existing unsaved-changes confirmation.
- Configurable compact/aligned text rows, including blank insertion/deletion spacing in aligned
  mode; text and binary location panes consistently appear on the right.
- Opt-in merge plans and saved-result byte verification using the existing merge engines, with
  explicit conflict, mechanical-check and heuristic-warning states; `--merge-plan` and
  `--validate-merge` provide versioned analysis reports without writing comparison inputs.
- Read-only JSON/XML semantic views and `--semantic`, with changed paths, decoded source spans,
  duplicate-key/entity/depth guards and textual fallback.
- Persistent file/hunk review decisions, comments, rationale, tags, stale-source detection and
  summaries in additive `.oxmreview` version 2 manifests; version 1 remains readable.
- Frozen folder/Git/snapshot baseline summaries, unique exact-content move detection, optional
  important-path flags and evidence-only potential-impact reports. All reference findings are
  heuristic and do not certify builds, tests or compatibility.
- **Document conversion throughout comparisons:** full-content folder scans, individual files,
  command-line comparisons, docked previews and folder reports share the same external converters.
  Options include presets for PDF text (pdftotext), Office/OpenDocument (Pandoc), and Apache Tika,
  with dependency hints. Converters are limited to 30 seconds and 16 MiB per output stream; stopping
  a folder scan cancels its running conversions. Failed conversions report errors even when they
  produced partial text. Extracted documents remain read-only.
- **CSV/TSV record editing:** table view handles quoted multiline records and escaped quotes, offers
  resizable columns, and lets you edit or copy individual cells through the context menu. Cell
  changes preserve untouched field quoting, encoding and line endings, with undo/redo.
- **Portable folder reviews:** save a folder comparison as `.oxmreview`, or right-click to save only
  selected files/folders. Bundles include captured contents, effective comparison settings, and
  folder bookmarks/comments, and reopen as read-only snapshots without the original files. Converted
  documents are captured as text; converter commands are not included or run on reopen. Folder
  comments are included in HTML, XML and text reports.

### Fixed

- Merge verification includes encoding/BOM/EOL conflicts and rejects matching base bytes while a
  format conflict remains unresolved; independent text/format changes remain mergeable.
- XML semantic parsing tracks child positions per parent, avoiding quadratic sibling scans on wide
  documents while preserving attribute, comment, mixed-content and reference semantics.
- Large UTF-8 text comparisons load incrementally, borrow unmodified comparison keys and use compact
  unique-line anchors with coalesced equal runs and in-place reconstruction. Alignment rows shrink
  from 64 to 16 bytes; pane display maps share rows. Release comparison dictionaries before
  alignment and avoid whole-document syntax-worker copies beyond 50,000 lines or 16 MiB.
- Folder merge confirmation rechecks SHA-256 content hashes so same-size edits with restored
  modification times are detected before overwriting a changed file.
- Merging a CSV/TSV difference preserves other changes in the same multiline record; partial merges
  that would break quoting are rejected without modifying the document.
- Table view supports record and column keyboard navigation, F2/Enter cell editing, clipboard
  copy/paste and Go to Line. Clicking a multiline record selects a difference within that record.
- Portable folder reviews retain captured line filters, substitutions and ignored blocks from the
  initial scan onward, including after refreshing on another machine.

## [0.9.5] - 2026-10-29

### Added

- **Synchronization points** (*Merge → Set synchronization point*, Alt+S, or right-click a line):
  line up lines the compare pairs wrongly. The text before and after each point is compared
  separately. Points are marked in the gutter, follow edits and are kept in saved comparisons.
- **XML reports** of text and folder compares, for other programs to read: choose the `.xml` type in
  *Generate report...*, or `--report <name>.xml`. Text reports list every difference with its lines
  and the bookmarks; folder reports list every item with its status, dates and sizes. The layout is
  described in the user guide.
- **HTML slideshow reports** (*File → Export → Generate slideshow report...*, or `--report
  <name>.html --slideshow`): one difference per slide, with a title slide, keyboard navigation, full
  screen, a link for each slide and one slide per printed page, as Araxis Merge makes them. Folder
  slideshows cover every changed text file.
- **Web page compare, full page:** a new *Full page* mode captures each whole page, top to bottom,
  instead of only the first screen (up to 16384 pixels tall).
- **Web page compare, highlighted differences:** the screenshot modes compare the pages' text and
  highlight what differs on the pages themselves (changed blocks in yellow, changed words in
  orange), so a change that moves the page down no longer marks everything below it. *Highlight
  differences* in the toolbar turns this off.

### Changed

- **Web page compare** drives the browser over the DevTools protocol, with all pages loading at the
  same time in one browser. Text and HTML source now come from the page as the browser shows it,
  after its scripts have run, when a browser is found (*Render pages in the browser for text and
  HTML* in the options). Text puts each heading, paragraph, list item, table cell and form value on
  its own line and leaves out hidden elements. Text is the default mode.
- **Menus:** every pull-down menu opens equally wide: the menu bar's menus, their submenus, the
  right-click menus and the folder compare's drop-downs (the widest menu of the menu bar, its
  submenus included, sets the width, at least 220 points). Options that turn on or off and choices
  of one show a check mark in a column of their own, so labels line up and an option that is off no
  longer looks disabled. Shortcuts keep clear of their labels. The tab's right-click menu shows the
  Close shortcut, and a file's right-click *Compare as* offers Web page like the Compare menu.
- **Web page compare:** when the browser fails, Text and HTML source fall back to the pages as
  downloaded and the status bar says why, instead of showing only an error. The console compare
  (`--cli -t web`) also renders the pages in the browser, so it matches the app. On macOS and Linux
  the browser is driven over a private pipe instead of a local port. Tests that need a real browser
  run only when `OXIDEMERGE_TEST_BROWSER` is set; CI sets it on the Windows and Linux x64 runners.
- **Release files:** a release now holds nine files: a `.zip` per Windows architecture holding only
  `oxidemerge.exe`, an AppImage and a `.tar.gz` per Linux architecture, the macOS `.dmg`, and the
  two PDF user guides. The separate Windows `.exe` downloads, the Linux `.deb` packages, the macOS
  `.zip` and `SHA256SUMS.txt` are no longer published; GitHub lists the SHA-256 digest of each file
  on the release page. The release fails if any file is missing or an unexpected one is present.

### Fixed

- **UTF-8 patches:** inserting or deleting lines at the start of a file with a byte order mark now
  keeps exactly one mark at the file's start, including when ignore rules match the line that moves
  across that boundary.
- **Windows CI:** the Git revision CLI test explicitly checks LF and CRLF checkout modes instead of
  assuming LF output, and isolates the subprocess Git configuration from the runner.
- **Mixed line endings:** automatic merge combines independent terminator edits on aligned lines,
  including around insertions and deletions, and keeps the merged endings on save.
- **Patch ignore rules:** anchored filters, substitutions and ignored blocks are evaluated against
  decoded text so BOMs and CRLF bytes cannot change which edits are exported.
- **Text formats and merging:** comparisons account for encodings, BOMs, line endings and final
  newlines. Copy All transfers selected formats across multiple differences, independent text and
  format edits merge together, and saving refreshes format differences.
- **Patches:** UTF-8 patches preserve BOMs, LF/CRLF endings and missing final newlines, including
  changes that move the last line. Unsupported encodings and lone-CR endings report an error.
- **Projects:** saved projects retain pane descriptions and read-only flags and use relative input
  paths where possible. The guides clarify save-shortcut scope, and the security document explains
  trusted Git filters and their possible command execution and network access.
- **Four or more paths:** opening four or more files or folders, from the command line, a drop or a
  file manager, no longer crashes the folder compare; it says that two or three paths are needed.
- **File safety:** saving and copying now report an error if a temporary file cannot be created or
  cannot replace the destination. They no longer fall back to overwriting the original file
  directly, which could truncate it if a subsequent write failed.

## [0.9.4] - 2026-10-27

### Added

- **Tests:** randomized diff, 3-way merge and patch tests that check every result against the inputs
  (`OXIDEMERGE_TEST_CASES` and `OXIDEMERGE_TEST_SEED` for longer runs or to repeat one), tests that
  draw the views without a window, and command line tests of the built program (`tests/cli.rs`).
  `OXIDEMERGE_CONFIG_DIR` points the program at another settings folder, window size and place
  included, so tests never touch the real one.
- **Window smoke test** (`make gui-smoke`, `scripts/gui-smoke.sh`): opens real windows with the
  release build, two files, three files, two folders, and checks what each tab shows. CI runs it on
  Windows (with Mesa's software renderer), Linux (Xvfb) and macOS and keeps the output of a failed
  test.
- **Benchmarks** of text, 3-way, binary, image and folder compares, timed with their peak memory
  (`OXIDEMERGE_BENCH_*`); `docs/benchmarks.md` has the method and a first baseline, and a CI run
  started by hand can run them on every platform.
- **Dependency checks** with `cargo deny` (`deny.toml`) for known vulnerabilities, licenses and
  sources, in CI and before every release, and `SECURITY.md` on reporting vulnerabilities and on
  which inputs OxideMerge treats as untrusted.
- **CI checks the packages:** the Windows `.zip` must hold the program and license; the Linux `.deb`
  is installed, run and removed, leaving the user's settings alone; the macOS app must hold both
  architectures. Before publishing, the release job checks that every package is there and that the
  version was not released before, and the release notes name the commit built.
- **Documentation:** a Quick start in the READMEs, a Compare types section and a longer
  Troubleshooting and limitations chapter in the user guides, and `docs/macos-signing.md` on
  Gatekeeper and notarization.

### Changed

- **Folder auto merge** checks each item again just before it changes it. Files are replaced through
  a temporary file, so a crash or a full disk leaves them whole, and are kept as `.bak` with backups
  on. Nothing is changed when the folders changed since they were compared. A file and a folder of
  the same name, symbolic links, special files and items the compare could not read are conflicts
  left alone; links are never followed, and names that would lead outside the middle folder are
  refused. A step that fails is reported and the others still run. Copies in the folder compare are
  made through a temporary file too, and keep the file's modification time.
- Reports, patches and saved comparisons are written through a temporary file, so a failed export
  never leaves half a file behind. Devices such as `/dev/stdout` are written directly.
- **Web page compare:** a web page may not load local files, and only a page on this computer or a
  private network may load resources from one or be redirected to one; such resources are skipped
  and counted. A page counts as local only when every address of its host is; IPv4 addresses inside
  IPv6 ones (mapped, NAT64, 6to4) are judged by the address they hold. Redirects are followed by
  OxideMerge itself, at most 10; a redirect without a target is shown as it is, and one to anything
  but a web address says so. A byte order mark now decides the encoding before the HTTP header and
  the `<meta>` charset.
- Language files in a `Languages` folder are checked: messages with other placeholders than the
  English ones, unknown keys and non-text values are left out, and English is shown instead.
- The menus of the menu bar all open as wide as the widest one, in every language.
- macOS instructions describe **Open Anyway** in System Settings, as Control-click → Open no longer
  bypasses Gatekeeper from macOS 15 on.

### Fixed

- Applying a patch made without context lines (`diff -U0`) put added lines one line too early, and
  in the wrong place when hunks before them were left out of the patch. A hunk found away from its
  stated line now moves the hunks after it by as much, as GNU patch does, so a line added after it
  no longer lands too early.
- A difference next to a moved insertion or deletion could point at the wrong line of the side where
  it is empty.
- A folder compare that broke off with an internal error showed the folders as identical; it now
  says it failed and counts as an error.
- A text compare whose syntax highlighting stopped with an error kept redrawing the window.
- Settings that could not be saved were dropped without a word; the error is now shown once, and
  saving is tried again until it works and when the program closes.
- Settings that could not be read were replaced by the defaults when settings were next saved. The
  file is now kept as `config.json.bad` (or `oxidemerge.json.bad`) and a message says so; a settings
  file that can't be opened at all is not saved over. An empty file still holds the defaults, as for
  portable use.
- With the Recycle Bin option on, a file or folder that could not be moved to the trash was deleted
  for good without a word; it is now left where it is and the error is shown.
- Folder auto merge could miss a file that changed while the merge was being planned.
- On Windows, copying a file over a read-only one in the folder compare or folder auto merge wrote
  into it in place; it is now replaced through a temporary file and stays whole if the copy fails.
- The Filters window opened folders with `xdg-open` on macOS; errors opening files and folders from
  the folder compare and the dialogs are now shown.
- On Windows, *Show in file manager* did not select files whose path has a space or a comma.
- Changing a file's line ending in a text compare could not be undone, and undoing an earlier change
  cleared the mark that the file was modified, so closing it lost the new line ending.
- Folder auto merge merged binary files as text, and dropped a change of encoding, byte order mark,
  line endings or final newline made on one side. Only text files that read back to the same bytes
  are merged now, the change of either side is kept, and different changes on both sides are a
  conflict. A side left without line breaks no longer counts as changing the line ending, and the
  encoding and byte order mark are merged together, so UTF-16 never loses its byte order mark.
- Folder auto merge with backups on could replace a compared file with another file's `.bak`; such a
  step is now left alone. A folder added on both sides is now made in the middle folder, even when
  it is empty, and its contents are merged item by item.
- A read-only `.bak` left from before stopped the next backup of that file. On Linux and macOS, a
  read-only file written in place is made writable for its owner only, and read-only again when the
  write fails.
- Files kept under `/dev/`, such as `/dev/shm`, were written in place and without a backup, like
  devices.
- Resources of a web page saved under one name were numbered `a~2`, `a~2~3`, ... until the name got
  too long; they are now `a~2`, `a~3`, ...
- On Windows, saving over a read-only file failed and left a temporary file next to it; the file is
  now replaced and stays read-only, as on Linux and macOS.
- Text copied into a new or empty file in a text compare got this computer's line endings; the file
  now takes the encoding and line endings of the file copied from, as in All differences. Take both
  and Auto merge into an empty middle file do the same, and undo puts back only what copying
  changed.

### Security

- Unpacker commands could run part of a file name as a command; the file path is now passed as an
  argument (`"$1"`) on Linux and macOS, and as an environment variable the command line quotes on
  Windows, where unpackers given the quoted path in the command line also failed to run. Quotes
  written around `${file}` are dropped, as they would leave the path unquoted.
- On Windows, *Open with* and opening a file from the folder compare went through `cmd start`, so a
  file name containing `&` could run a command; files are now opened by the shell directly.
- Resource tree downloads could write outside the chosen folder through an encoded `/` (`%2F`) in a
  resource address.
- The web size limit counted compressed bytes, so a small compressed response could unpack to fill
  memory; it now counts the bytes unpacked. A page of deeply nested `<head>` tags, or with a title
  tag left open in `<head>`, crashed the program.
- On Windows, a local page in a resource tree compare could load `file://host/share` resources,
  which opens a connection to that computer and hands it the user's credentials; files of other
  computers are now skipped.
- Archives that unpack to more than 8 GB or 500,000 files are refused, so a small archive can no
  longer fill the disk; `.tar.xz` archives are no longer unpacked into memory.
- Links in `.tar` archives that point outside the archive, directly or through other links, are no
  longer extracted.
- Web pages can no longer read local files or reach this computer and the private network through
  their resources or redirects (see Changed).

## [0.9.3] - 2026-10-26

### Added

- A user guide in AsciiDoc, in English (`docs/user-guide.adoc`) and Traditional Chinese
  (`docs/user-guide.zh-TW.adoc`), with screenshots of each view in both languages, linked from the
  READMEs. CI builds both as PDF files, attached to each GitHub release; `make user-guide` builds
  them locally.
- **All differences** (folder toolbar, Compare menu or command palette): every changed text file of
  a folder compare in one tab, with its differences side by side as in the HTML report, a file list
  with search, expand and collapse all, next and previous difference across files, copying a
  difference (or, with two sides, a whole file) to another side, undo and save (the folder compare
  then refreshes). The files are those the folder compare shows, its filters applied. Copying from a
  side where the file is missing deletes it when saved, with folders left empty (with backups on,
  the file is kept as `.bak`), a file changed on disk since it was read is never saved over and its
  card can discard the changes to read it again, text compares of saved files notice the change,
  opening the tab again lists files with differences found since, and the text of files far out of
  view is let go and read again when needed, keeping memory use down.
- **Numeric tolerance** (Options → Compare, or `--numeric-tolerance`): numbers at most a set amount
  apart count as equal, in text and folder compares.
- **Block filters** in compare rules files: ignore everything between a start line and an end line
  matching regular expressions.
- **Compare rules files**: lines to ignore, substitutions and blocks to ignore are kept in
  `.oxrules` files instead of the options. Options → Compare rules picks the default file and edits,
  creates or deletes them. A folder compare picks its own file from the toolbar, and Refresh (F5)
  reads it again. The context menu of a text compare adds a rule from the clicked or selected lines,
  and Compare → Compare rules switches the file of the active compare. Rules files are exported
  (one, or all to a folder, never replacing files already there) and imported in Options → Compare
  rules, or imported by dropping one `.oxrules` file on the window (or several on the options; two
  dropped on the window are compared). Renaming or deleting a rules file updates the compares using
  it, and restored session tabs keep their own file. A selected file that can't be read stays
  selected, with a message, and compares run without it. Projects and the `--rules` option name a
  file too (`--rules ""` for none). Rules set in the options of earlier versions move to a "Default"
  file.
- **Line detail pane** (View → Text compare): the current line of every side, one above the other
  and wrapped.
- **Edit markers** in the gutter for lines changed since the files were opened.
- **Statistics** (Tools menu): line counts per pair of sides for text compares, and file counts and
  sizes for folder compares.
- **Indent and unindent** the selected lines (`Ctrl+]` / `Ctrl+[`).
- **Bookmark comments**, shown when hovering the gutter, in the status bar and in HTML reports.
- **Save comparison** (File menu): every side's text with its bookmarks and comments in one
  `.oxmcmp` file, which opens again read-only.
- **Compare with a Git revision** (File menu, or `--git-rev`) for files and folders. The revision
  side is read-only and has the files as a checkout would, including Git LFS files and submodules.
- **File compare below the folder list** (View → Folder list): the selected file's differences
  without opening a tab.
- **Folder report with file differences** (File menu, or `--report-diffs`).
- **New HTML reports** for text and folder compares: one self-contained page listing every
  difference as a card with line numbers, context and highlighted words. Summary cards, an index of
  files and differences, side-by-side or unified view, light and dark themes, status filters,
  search, and `N` / `P` to jump between differences. Reports name the compare rules file used and
  count the differences it ignored. Folder reports with file differences list those files first,
  skip binary files and files over 16 MB, and cut lines after 2,000 characters; text reports stop
  after 20,000 rows and count the differences left out. Reports are made in the background. Printing
  opens every file and keeps the colors.
- **Export HTML** button on the toolbar of text and folder compares, also in the File menu and the
  command palette (`Ctrl+Shift+E`): saves the HTML report, with the differences of every changed
  file for a folder compare, under a name taken from the compared files (spaces written as `_`), and
  opens it in the browser (File → Export → Open reports in the browser after saving). The file
  compare docked below a folder compare exports its own report.
- **Copy to folder** and **select by name** in folder compares.
- **3-way folder auto merge** into the middle folder, merging text files changed on both sides when
  the changes don't overlap. Files hidden by the filter, and files changed after the merge was
  planned, are left alone.
- **Arm64 packages** for Windows (`.exe`, `.zip`) and Linux (AppImage, `.deb`, `.tar.gz`), built and
  tested on Arm machines, next to the x64 and macOS universal packages.

### Changed

- The sides of an archive compare are read-only: they are temporary copies, and changes to them were
  lost.
- **Menus regrouped** by what they act on. A new Compare menu holds stepping through differences,
  Compare as, Compare rules, the compare options and Refresh. File gains Open recent and Export
  (HTML report, reports, patch) submenus and takes Apply patch from Tools. Edit groups the bookmark
  commands in a submenu. View has the Folder list and Text compare submenus, Zoom, Theme, and
  next/previous tab. Commands that do nothing in the current tab are greyed out instead of hidden or
  silently ignored.
- Shortcuts in menus, the command palette and tooltips come from the same table as the keys
  themselves, and on macOS are written the macOS way (`⇧⌘S`, `⌥↓`, `⌘Q` for Exit) everywhere.
- Next and previous tab are `⌃Tab` and `⌃⇧Tab` on macOS, where `⌘Tab` switches applications.
- A key held with Alt no longer also runs the command of the key alone (`Alt+F4` no longer goes to
  the next bookmark first), and the command palette lists only what works in the current tab.

### Fixed

- `⌘Q` on macOS asks about unsaved changes like closing the window does, instead of quitting at
  once, also when the window is minimized or the app hidden and when quitting from the Dock, at
  logout or from a script.
- Saving text in a legacy encoding (Big5, Shift_JIS, ...) that can't hold some of its characters is
  refused with a message, instead of writing them as `&#...;` entities.
- A relative path given to `--rules` or in a project file is read from where it was given (the
  current folder, or the project's folder), and a missing rules file is reported.
- Rules files saved with a byte order mark are listed; a name ending in `.oxrules` is not doubled,
  names differing only in case (where file names keep case) are both listed, and names compare
  without case beyond ASCII. The rules editor shows the name a file will be saved under, takes `a
  =>` without a space after the arrow, marks lines with an empty side, refuses to save while lines
  are unclear, and asks before Cancel or closing the options throws edits away.
- Adding a rule to a rules file given by path that can't be read no longer writes another file.
- Close all, Close others and Close tabs to the right ask about each tab with unsaved changes in
  turn, not only the first; Esc cancels the close and exit prompts.
- New files are created with the usual permissions instead of readable only by their owner.
- Folder reports with file differences share one size limit across files, like text reports.
- Reports no longer name a compare rules file that could not be read, as the compare ran without it.
- Saving in All differences says which files had mixed line endings written as one kind, and a text
  compare stops showing "mixed" for a file once it is saved.
- A file with one difference says "1 difference" in All differences and in HTML reports.
- Three-way reports colour only the sides that changed. The CSV report starts with a byte order mark
  so spreadsheets read it as UTF-8, and keeps names like `-2+3+cmd|...` as text.
- Saving no longer empties a file when the disk is full or the disk quota is used up: a save that
  fails leaves the file as it was, and no empty file when it was new. The options are saved the same
  way.
- Compare options given on the command line (`--ignore-case`, `--lang`, ...) apply to that run only,
  instead of becoming the saved options the next time an option changed. Each one is kept only if it
  was changed in the program afterwards.
- Patches leave out the differences the compare options ignore, as `diff -B` does, except inside a
  hunk with other changes, where leaving them out would make the patch drop lines. The console
  compare of three binary files reads the third one, and its byte ranges end at the last byte that
  differs.
- Reports and patches of a folder compare wait until it has finished, and quitting waits for a
  report still being written. Report file names get `.html` when typed without it.
- Adding a rule to a typed name with a folder in it (`Team/Logs`) saves it in the rules folder (as
  `Team_Logs`) instead of a file without extension in the current folder. Importing a rules file
  named like one next to the program adds it under a free name instead of hiding that one, and a
  rules file dropped on the window updates the open compares. Renaming or deleting a rules file
  updates the compares using that very file, telling names apart by case where file names keep it. A
  project opened by a relative path reads its rules file from the project's folder. The Compare
  rules menus tick a rules file used by its path only when it is the one listed, not another file of
  the same name.
- The rules editor keeps the file of a rules file whose name is not a usual file name while the name
  is unchanged, renames it back when saving after a change of case fails, warns again about unsaved
  edits after further typing, and checks the patterns that will be saved.
- All differences reads files only as fast as the tab shows them and also lets go of their rows far
  out of view, keeping memory down; reads files changed on disk in the background, a few at a time;
  no longer replaces saved text with a reading made before the save; takes the line endings along
  with a whole-file copy; counts files saved rather than sides; says when files are still being
  compared, when an undo can't be applied, and drops the "stopped" note once the folder compare has
  finished.
- Closing several tabs and then quitting no longer goes back to asking about the other tabs, and
  files opened from an archive compare keep its extracted copy after the folder compare closes.
- The console compare exits with 2 when files could not be compared, and folders left uncompared
  (not recursive) no longer count as differences. `--numeric-tolerance` refuses NaN and infinity,
  and options that are ignored (`--patch` with three paths, `--report-diffs` without `--report` or
  for files, a text report not named `.html`) say so.
- Shortcuts of commands that do nothing in the current tab do nothing (`Ctrl+Shift+Z` no longer runs
  Undo where there is no Redo), F5 refreshes web pages shown as screenshots, the Filters window no
  longer turns the shortcuts off, files dropped while a dialog is open are ignored, and Enter in the
  command palette runs the command matching what was just typed.
- A text compare whose file changed on disk while one of its lines was being edited no longer says
  it reloaded it, and a file that could not be read when it changed is tried again instead of being
  reported as reloaded.
- `Ctrl+Tab` no longer leaves the keyboard focus on a button, which turned off the arrow keys and
  the other keys of the compare until it was clicked.
- `Ctrl+S`, closing a tab and quitting take in a line still being typed in place, instead of saving
  without it or closing without asking.
- Closing a tab left of the current one no longer switches to another tab.
- Keys no longer reach the compare behind the Add compare rule dialog.
- Copying a file or folder onto itself (both sides pointing at the same place) no longer empties the
  file; copying a folder into itself, or through a link back to itself, is refused.

## [0.9.2] - 2026-10-24

### Added

- **Command palette** (`Ctrl+K` or `Ctrl+Shift+P`): search commands, recent comparisons and settings
  in one place.
- **Find and replace** in text compares (`Ctrl+H`, `Cmd+Alt+F` on macOS), with match case, whole
  word and regular expression options. Replace all can be undone in one step.
- **Line selection** in text compares by dragging, Shift+click or Shift+arrow keys. `Ctrl+C` copies
  the selected lines, and `Alt+Right` / `Alt+Left` copies them to the other side.
- **Collapse unchanged lines** (`Alt+C`) to a clickable bar, keeping three lines of context around
  each difference, and **word wrap** (`Alt+Z`).
- **Merge arrows** on the divider between panes copy a difference in one click. The toolbar shows
  how many lines were added and removed.
- **Next file with differences:** in a file opened from a folder compare, `Alt+Down` past the last
  difference (or `Alt+Up` past the first) opens the next (or previous) file that differs, in the
  same tab.
- **Quick preview** in folder compares: press `Space` to see a colored diff of the selected file
  without opening a tab.
- **Find by name** in folder compares, with clear messages when nothing matches or every item is
  hidden by the View settings.
- **Results while comparing:** folder compares list differences and unique items as soon as they are
  found.
- A notification when a long comparison finishes while the window is in the background.
- **Binary compare:** find hex bytes (`DE AD BE EF`) or text, and go to an offset (`Ctrl+G`).
- **Image compare:** swipe mode with a draggable divider, and blink mode that alternates the images.
  Pinch to zoom and two-finger scrolling to pan.
- **Optional backup on save:** keep the previous contents as `<name>.bak` (Options → General).
- **Theme setting** with Light, Dark and Match system, and a search box in Options.
- **Reopen previous comparisons at startup** (Options → General).
- Recent comparisons on the start page can be edited or removed from their context menu.
- Dropping files on the window shows what will happen; dropping onto the Open dialog fills in the
  empty paths.
- **Windows Explorer context menu:** an OxideMerge submenu with Compare, Select Left, Select Middle
  and Compare As, also available from the command line as `--select-left`, `--select-middle` and
  `--compare-to`.
- **Finder Quick Actions and Linux file manager entries:** Tools → Add Finder Quick Actions on
  macOS, or Add to file manager context menu on Linux (Nautilus, Nemo and Dolphin), offers Compare,
  Select Left and Select Middle for the selected items.
- **New text compare** (`Ctrl+N`): two empty sides to paste (`Ctrl+V`) or type text into, saved
  wherever you choose.
- **Paste** (`Ctrl+V`) in text compares inserts the clipboard below the current line, or replaces
  the selected lines.
- **Bookmarks** in text compares: `Ctrl+F2` sets or removes one, `F4` / `Shift+F4` jump between
  them. They are marked in the gutter and the location pane, and move with their lines as you edit.
- **Take both sides** in 3-way merges: Merge → Take left, then right (or right, then left) puts both
  changes into the result.
- **Ignore comment changes** (Options → Compare): differences only in comments don't count, for
  C-like languages, scripts, SQL, HTML/XML, CSS, Lua, Haskell and more. Also in folder compares and
  as `--ignore-comments`.
- **Format JSON and XML before comparing** (Options → Compare): files are shown re-indented, with
  JSON keys sorted, so only real content changes remain. Also in folder compares and as
  `--prettify`.
- **Apply patch** (Tools → Apply patch): applies a unified diff (plain, `git diff` or `svn diff`)
  even when lines have moved, and opens each patched file next to its original for review before
  saving. Hunks that don't fit are reported.
- **HTML report for text compares:** File → Generate report saves a side-by-side colored report with
  word differences, also from the command line with `--report`.
- **Project files:** File → Save as project stores what a tab compares (paths, filter, subfolders,
  compare method) in a `.oxmproj` file; File → Open project, the command line and drag and drop open
  it again. WinMerge `.WinMerge` projects open too.
- **More archive formats compared as folders:** `.tar`, `.tar.gz` / `.tgz`, `.tar.bz2` / `.tbz2`,
  `.tar.xz` / `.txz` and `.7z`, besides zip-based formats.
- **Git integration** instructions for using OxideMerge as `git difftool` and `git mergetool`.
- `make appimage` builds the Linux AppImage locally.
- Traditional Chinese README (`README_zh-TW.md`).

### Changed

- Large text files with many differences compare up to a hundred times faster, and no comparison
  takes more than a few seconds.
- Folder compares read large files in chunks, so identical and binary files are never loaded whole,
  and files of different sizes are told apart without reading them.
- Saving is crash-safe: a crash or a full disk never leaves a half-written file. File permissions
  and symbolic links are kept.
- The Language menu was removed from the menu bar; choose the language in Options → General.
- The pattern and command fields in Options → Plugins are wider.

### Fixed

- When saving a merge result to another file with `-o` (as `git mergetool` does), the result is now
  always written there, even if it equals one of the inputs.
- The application icon no longer shows a white fringe on dark backgrounds.

## [0.9.1] - 2026-10-23

### Added

- **Web page compare** of two or three URLs or local HTML files, in four modes: Screenshot (rendered
  with Edge, Chrome, Chromium or Brave), HTML source, visible text, and the tree of downloaded
  resources.
- **Help & Shortcuts** dialog (`F1` or `?`) listing every keyboard shortcut and mouse action, and an
  About dialog with credits.
- Files changed by another program are detected when the window regains focus: unmodified files
  reload automatically, and files with unsaved edits offer to reload.
- Keyboard selection in folder compares: arrow keys, Page Up/Down, Home/End, Shift to extend and
  `Ctrl+A` to select all.
- Save all (`Ctrl+Shift+S`), redo with `Ctrl+Shift+Z`, `Esc` to close the find bar, and a tab
  context menu to close other tabs, tabs to the right, or all tabs.
- **Release packages:** Windows `.exe` and `.zip`; Linux AppImage, `.deb` and `.tar.gz`; a universal
  macOS app (Apple silicon and Intel) in a `.dmg` and a `.zip`; and `SHA256SUMS.txt`.
- The Windows executable has an icon and version details.

### Changed

- Linux file dialogs use the XDG desktop portal, and building on Linux no longer needs development
  packages.

## [0.9.0] - 2026-10-22

First release.

- **Folder compare and merge:** 2-way and 3-way, recursive or flat, as a tree or a flat list. Six
  compare methods, file filters (wildcard masks and WinMerge `.flt` files) with a Clear filter
  option, zip-based archives compared as folders, and HTML, CSV and text reports.
- **Text compare and merge:** 2-way and 3-way with Myers, Patience or LCS, inline word and character
  differences, moved blocks, a location pane, ignore options, copy and auto merge, undo and redo,
  in-place editing, conflict file resolution, syntax highlighting, find, go to line, CSV/TSV table
  mode, patches, and unpacker plugins.
- **Binary compare** in a side-by-side hex view.
- **Image compare** side by side, as an overlay or as a difference image, with highlighted
  difference blocks.
- Tabs, a start page with recent comparisons, drag and drop, light and dark themes, 10 languages,
  and the Windows Explorer context menu.
- Command-line compares, reports and patches without opening a window, and WinMerge-style switches
  on Windows.
- Chinese, Japanese and Korean fonts on Linux and WSL, and GPU acceleration under WSL2.

[0.9.14]: https://github.com/kuopinghsu/OxideMerge/compare/v0.9.13...HEAD
[0.9.13]: https://github.com/kuopinghsu/OxideMerge/compare/v0.9.12...v0.9.13
[0.9.12]: https://github.com/kuopinghsu/OxideMerge/compare/v0.9.11...v0.9.12
[0.9.11]: https://github.com/kuopinghsu/OxideMerge/compare/v0.9.10...v0.9.11
[0.9.10]: https://github.com/kuopinghsu/OxideMerge/compare/v0.9.9...v0.9.10
[0.9.9]: https://github.com/kuopinghsu/OxideMerge/compare/v0.9.8...v0.9.9
[0.9.8]: https://github.com/kuopinghsu/OxideMerge/compare/v0.9.7...v0.9.8
[0.9.7]: https://github.com/kuopinghsu/OxideMerge/compare/v0.9.6...v0.9.7
[0.9.6]: https://github.com/kuopinghsu/OxideMerge/compare/v0.9.5...v0.9.6
[0.9.5]: https://github.com/kuopinghsu/OxideMerge/compare/v0.9.4...v0.9.5
[0.9.4]: https://github.com/kuopinghsu/OxideMerge/compare/v0.9.3...v0.9.4
[0.9.3]: https://github.com/kuopinghsu/OxideMerge/compare/v0.9.2...v0.9.3
[0.9.2]: https://github.com/kuopinghsu/OxideMerge/compare/v0.9.1...v0.9.2
[0.9.1]: https://github.com/kuopinghsu/OxideMerge/compare/v0.9.0...v0.9.1
[0.9.0]: https://github.com/kuopinghsu/OxideMerge/releases/tag/v0.9.0
