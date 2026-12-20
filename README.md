# <img src="images/icon.png" alt="" width="40" align="top"> OxideMerge

English | [繁體中文](README_zh-TW.md)

OxideMerge is a free, open-source tool for comparing and merging files and folders on
Windows, macOS and Linux. It is built in Rust and named after iron oxide, a component of rust.
Use it to review changes, synchronize folders and resolve merge conflicts.

**See the Difference. Merge with Confidence.**

![OxideMerge on Windows, macOS and Linux](images/banner.jpg)

**[Download](https://github.com/kuopinghsu/OxideMerge/releases)** ·
[User guide](docs/user-guide.adoc) ([PDF](docs/dist/oxidemerge-user-guide.pdf)) ·
[Feature comparison](docs/OxideMerge_Feature_Comparison.md) ·
[Changelog](CHANGELOG.md)

This README and the guides describe the `main` branch. What the [changelog](CHANGELOG.md) lists
under **0.9.13 (Unreleased)**, such as drafts and finalized merges, two-revision compare, settings
transfer and undoing interrupted folder merges, is not in the 0.9.12 download yet.

![OxideMerge start page](images/start.png)

## Contents

- [Features](#features)
- [Screenshots](#screenshots)
- [Installation](#installation)
- [Quick start](#quick-start)
- [Command line](#command-line)
- [Git and file manager integration](#git-and-file-manager-integration)
- [Configuration](#configuration)
- [Documentation and help](#documentation-and-help)
- [Known limitations](#known-limitations)
- [Development](#development)
- [Contributing](#contributing)
- [Security](#security)
- [License](#license)

## Features

### Files and folders

- Compare two files or folders. You can also compare three,
  with the original version that both edited versions came from.
- Compare folders with their subfolders, filter items
  by name, and copy items from one folder to the other.
- Select one left-only file and one right-only file in a local folder comparison, then choose
  **Pair selected files** to compare them. Save the project to keep the pair.
- In folder comparisons, show a sortable **Changes** column with measured content-change percentages and aggregate directory content-change percentages. Each value records the method, options and files it was measured from, and what measured it; XML reports include them.
- See all changed text files of a folder comparison in one list with **All differences**.
- **Next difference** and **Previous difference** go through the file shown below the folder list
  (a read-only preview of text, binary or image) and then on to the next changed file. The status
  bar shows where you are, for example *File 2 / 5 · Difference 3 / 7*. In a three-way folder
  comparison, **Next conflict** and **Previous conflict** go on to the next file that both sides
  changed and that still has an open conflict.
- **Synchronize two folders:** preview how one folder would be made to match the
  other, or only brought up to date from it, then apply the changes after you
  confirm. If applying fails or you stop it, OxideMerge attempts to undo the changes made so far;
  if recovery is incomplete, it keeps the journal and reports which files need attention.
  For two local folders, **Two-way sync** detects changes on either side using a separate
  common ancestor folder.
- Open ZIP, TAR, 7z, RAR and other supported archives as folders, including password-protected
  ZIP, 7z and RAR archives and ZIP entries compressed with any common method. Edit, copy, merge or
  delete their files and save to write the changes back into the archive, which stays encrypted
  with the same password; a slow-to-compress `.tar.xz` or 7z is written in the background.
  RAR archives are read-only.
- Compare a file or folder with a Git, Subversion or Mercurial revision.
- **Compare two revisions** with each other (*File → More comparisons → Compare two
  revisions...*, or **Compare revisions** on the start page): two revisions with Git, Subversion,
  Mercurial or Perforce, such as two tags, branches or commits (in Subversion, one path at two
  revisions); a commit with its parent (Git and Mercurial); or what a branch changed since it
  branched (Git). Both sides are read-only copies; **Changed files only** keeps just the files
  that differ. See [Comparing two revisions](docs/user-guide.adoc#two-revisions).
- **Compare over SFTP and FTP:** download a file or folder from a server and compare it with
  a local path or another remote location. Enter a path or choose from the server's file list.
  Use a password, private key or SSH agent to sign in. *Save* uploads changes and deletes removed
  items, with checks to protect files changed on the server. *Reload from server* downloads again.
  Unknown host keys or self-signed certificates are shown for confirmation before credentials
  are sent. Passwords and passphrases stay in memory only while the tab is open.
  SFTP supports `~/.ssh/config`, jump hosts, sign-in questions and host certificates. Proxy
  connections, FTP active mode and FTPS client certificates are also supported.
  Command-line and job paths can use `sftp://`, `ftp://`, `ftpes://` or `ftps://`, with passwords
  from `OXIDEMERGE_REMOTE_PASSWORD`. See the [server comparison guide](docs/user-guide.adoc#remote-sftp).

### Text

- See the changes side by side or in one column. Changed words and moved blocks are marked.
- Copy changes from one side to the other, edit the text, and undo or redo your edits.
  Ctrl+click (⌘-click on macOS) adds a text cursor to edit several places at once.
- In a three-way comparison, merge all changes that do not conflict
  in one step. The merge bar shows how many conflicts are left.
- **Drafts and finalized merges:** the save button reads **Save draft** while conflicts are left
  and **Finalize merge** when none are. Only a result saved with no open conflict and no conflict
  markers, while the inputs it does not replace are unchanged (and, for JSON, TOML, YAML or XML,
  one that parses), is finalized, and only a finalized result tells Git, Subversion, Mercurial or
  `p4 resolve` that the conflict is resolved (P4V does not read the exit code). **Verify** checks the unsaved result and **Export evidence...** writes a JSON report.
  See [Drafts and finalized merges](docs/user-guide.adoc#safe-merge).
- Open a file with conflict markers from Git or another version
  control system, and resolve the conflicts side by side.
- **Compare clipboard:** *File → More comparisons → Compare clipboard* opens a text compare
  with the clipboard's text on the left and a blank, writable right side
  — paste a second text into it to compare the two, with no files needed.
- Ignore white space, comments or lines that match a pattern. Saved comparison
  rules and number tolerances help with generated files and measurement data.
- Use syntax highlighting, find and replace, and bookmarks. Side by side, the selected text,
  or the word at the text cursor, is highlighted wherever it appears, and **Find** takes the
  selection as its search text.
- **CSV and TSV files:** compare records in a table, including records with line breaks.
  Edit cells or copy cell values between sides. A CSV file's
  delimiter (comma, semicolon, tab or `|`, or an Excel `sep=` line) is detected from its first
  lines, and each side keeps its own, so a TSV can be compared with a CSV. Rows can be matched by
  key columns instead of by position, columns by their header names, and numbers within a tolerance
  count as equal. Matched rows are listed in left, right or key order. Large tables are matched
  in the background, with progress and **Cancel**, and reports record how the rows were matched.
- Add synchronization points to match lines that the comparison paired wrongly.
- Choose a row layout in **View → Layout** or **Options → General**:
  - **Compact rows** (the default) shows the text without gaps.
  - **Aligned rows** adds blank space opposite inserted and
    deleted lines, so that matching lines stay side by side.

### Other file types

- **Binary files:** see the changed bytes in a side-by-side hexadecimal view. Click a
  byte to change it: type hexadecimal digits or text, insert or delete bytes, and save.
  **Moved blocks** highlights matching bytes at different offsets, including blocks
  shifted by insertions or deletions. Select a highlighted byte and use **Go to matching
  block** to jump to its counterpart. Detection refreshes in the background after edits.
- **Images:** compare images side by side, or with the overlay, swipe, blink and difference views.
  **Line up moved rows** compares two images of the same width row by row, so content that only
  moved up or down, such as everything below a toolbar that changed height, is not marked.
- **Documents, spreadsheets and programs:** compare the text extracted from PDF, Word
  (`.docx`, `.docm`, `.dotx`, `.dotm`), PowerPoint (`.pptx`, `.pptm`, `.potx`), OpenDocument text
  (`.odt`), Rich Text (`.rtf`), Excel (`.xlsx`, `.xlsm`, `.xltx`, `.xltm`) and OpenDocument
  spreadsheets (`.ods`). ELF programs, shared libraries and object files are compared by their
  headers, sections and symbols. No extra software is needed. These comparisons are read-only.
  Workbooks open in **Table** view, with a tab for each sheet. To match rows by key in a
  multi-sheet workbook, choose **Compare this sheet by key** on the worksheet tab bar.
  Excel merged cells show their range, and differences depend on cell values.
- **Jupyter notebooks (`.ipynb`):** compared cell by cell, each one labeled
  as a code cell, a Markdown cell or a raw cell, with that cell's own source
  and nothing else; outputs, execution counts and other run metadata are
  left out, so re-running a notebook without changing it compares equal.
- **Formatted documents:** Word, PowerPoint and PDF comparisons open in **Formatted** view by
  default. Workbooks open in **Table** view; for Excel workbooks, choose **Formatted** above
  the panes for formatted content. Headings, bold and italic text, lists, links and tables appear side by side.
  Presentations show each slide as a heading with its paragraphs and pictures. Tables show merged
  cells, and workbook values use date, amount and percentage formats. Images show a description
  and a content fingerprint so changes to the image can be detected. Tagged PDFs use their
  structure tags; untagged PDFs with selectable text use inferred headings and paragraphs.
- **Web pages:** by default, both pages are converted to Markdown and shown formatted side by side,
  with changed blocks and words highlighted and each block's pictures shown under it. Pictures and
  links beside each page are compared by their address relative to it, so two copies of a site in
  different folders line up. A local page never contacts a web server for its pictures. Other
  modes show the visible text (a picture by its alt text), the HTML source, or the downloaded
  resources. No mode needs a web browser. Local `.html` files also open as web pages.

### Reports and saved work

- Export self-contained HTML reports (offline search, kind filters, light/dark themes, keyboard
  navigation and optional review progress), HTML slideshows with one difference per slide, and XML
  reports for other programs. Export folder summaries as CSV or plain text.
- Export PDF reports and print them, with the fonts embedded so Chinese, Japanese
  and Korean text prints too, and markers that still show in black and white.
- Create patches. Apply unified patches and review the result before you save it.
- Save comparison settings as project files. Save text comparisons with their bookmarks and notes.
  Save portable folder reviews with the file contents, settings, bookmarks and comments.
- **Workspaces:** *File → Workspaces → Save as workspace...* saves the open tabs that can
  be opened again from their files under a name, kept in your settings until deleted. *File →
  Workspaces* then lists the saved workspaces (the first 15; *Manage workspaces...* lists them all)
  to reopen all of a workspace's tabs at once, alongside whatever is open already.
- **Crash recovery:** with *Keep unsaved work for recovery* on, OxideMerge can restore
  unsaved text after a crash. *Tools → Operation History...* lists abandoned snapshots,
  unfinished folder synchronizations and unfinished automatic folder merges, and undoes the
  last two. It lists recovery material still on disk, not every operation that finished. See
  [Operation History](docs/user-guide.adoc#operation-history).
- **Settings transfer:** *File → Settings transfer → Export Settings...* writes your preferences,
  comparison rules, filters, themes and language packs to one `.oxsettings` file; recent
  comparisons, server entries and workspaces are optional. *Import Settings…* backs up the
  current settings first and shows where. See
  [Settings transfer](docs/user-guide.adoc#settings-transfer).
- **Shareable change locations:** *Edit → Copy change location* copies an `oxidemerge:v1:…`
  URI; *Go to* opens it in the matching compare.

### Review and analysis

Analyses run only when you open them and do not write to input files. In the Semantic view,
copy commands can change the text in a pane; those changes reach the file only when you save.

- **Merge verification:** in a three-way text or folder comparison, open the *Merge verification*
  tab of the side drawer. Preview the merge in memory, then check the saved result against it: the
  bytes of a file, or each planned copy, merge and deletion of a folder.
- **Semantic comparison:** **Text / Semantic** compares JSON, XML, TOML and YAML files by
  their structure. JSON, TOML and YAML numbers are compared by value, so `1` equals `1.0`.
  Changes appear in a tree of paths. Moved array items are marked, and you
  can choose a key that matches array items. Copy a single value to the other side without
  touching the rest of the file, or compare three files and take the left or right value
  for each conflict. **Preview non-conflicting merge** shows how many changes can be applied
  together, and **Merge non-conflicting changes** applies them to the middle pane as one undoable
  edit; conflicts, ambiguous matches, moves, insertions and removals in arrays matched by position,
  and values already edited in the middle pane are left for you. A folder option counts files with
  the same structure as identical.
- **Tree view:** **Tree** shows two JSON, YAML, TOML or XML files as one aligned tree, with matching
  nodes on the same row and placeholders where a node exists on one side only. Object members and
  attributes share a row whatever their order or style, an inserted array element or XML element
  is one addition, and an unchanged subtree or a keyed entry that changed place is a move. Changes inside folded nodes are counted and never
  skipped by next/previous difference; the selected node's source lines and *Show source* link back
  to the Text view. Arrays of objects are paired by an `id`, `name` or `key` member that every
  element has, each with its own value, and key rules such as `servers@name` or `book@id` pair other repeated entries. Search by `$.server.port`
  or a small XPath subset, and *View as collection* lists repeated entries as a table.
- **Review workspace:** in a folder comparison, record a decision for each file and each change.
  Add comments, reasons and tags, and go to the next item that is not reviewed yet.
  Save the review as an `.oxmreview` file to continue on another computer. When the files change,
  earlier decisions are marked as out of date. A changed block is never accepted automatically.
- **Release summary:** compare two folders, Git revisions or saved reviews as two releases.
  Moved and renamed files are listed separately from added and deleted files.
- **Potential impact:** find the code that the changes
  may affect, with the source lines as evidence:
  - imports of changed files, and uses of changed functions and types in the files that import
    them by name (marked *exact*);
  - places that name a changed path, name or configuration key (marked *heuristic*).

  These results do not prove how the program behaves when it runs. They also do not show
  that a build or its tests pass.

For the rules and limits of each tool, see the [analysis guide](docs/analysis-guide.md).

### Interface and integration

- Light and dark themes, and settings for high contrast, reduced motion and a compact layout.
- **Tab layout:** horizontal tabs above the comparison, or a resizable vertical list on the left.
  Choose either from *View → Tab layout* or *Options → General*.
- A theme editor: change the interface, diff and syntax colors of the light and dark themes, see
  each change at once, and export or import both appearances in one JSON theme file, with a
  [JSON Schema](docs/theme.schema.json) for editors. Ten themes (Blue & Orange, Teal & Rose,
  Breeze, Catppuccin Mocha, Dracula, Eldritch Cthulhu, GitHub, Paper, Solarized, Tokyo Night) are built into the editor, which
  also lists the theme files of the settings' `themes` folder to load with a click, and 26
  ready-made themes, each with light and dark, are in [`assets/themes`](assets/themes): popular
  editor themes, two color-blind friendly ones, and ones converted from SourceGit and KDE Plasma. SourceGit themes
  import too, and on KDE Plasma the colors can follow the Plasma color scheme.
- Command search: press ⌘K on macOS, or Ctrl+K on Windows and Linux.
- 11 built-in languages: English, Traditional Chinese, Simplified Chinese, Japanese, Korean, German,
  French, Spanish, Russian, Brazilian Portuguese and Italian. You can add more with language files.
- Use OxideMerge with Git, from the command line, or from your file manager.

## Screenshots

**Folder comparison**

![Folder comparison](images/folder.png)

**Text comparison**

![Text comparison](images/text.png)

**Three-way merge**

![Three-way merge with the merge bar](images/three.png)

**Web pages in the Formatted mode**

![Two web pages compared in the Formatted mode](images/web.png)

## Installation

Download the package for your system from
[GitHub Releases](https://github.com/kuopinghsu/OxideMerge/releases). Each release
also has PDF user guides in English and Traditional Chinese. The release page lists
the SHA-256 checksum of each file, and the `SHA256SUMS` file lists them all, so you
can check your download: `shasum -a 256 -c --ignore-missing SHA256SUMS` on macOS,
or `sha256sum -c --ignore-missing SHA256SUMS` on Linux, in the folder holding both.

| System | Supported versions | Package |
| --- | --- | --- |
| Windows | Windows 10 and 11, on x64 and Arm64 | `windows-x64.zip` or `windows-arm64.zip` |
| macOS | macOS 11 or later, on Apple silicon and Intel | `macos-universal.dmg` |
| Linux | x64 and Arm64, with X11 or Wayland | `.AppImage` or `.tar.gz` |

File names start with the version, for example `oxidemerge-<version>-windows-x64.zip`.

### Windows

Unzip the package and run `oxidemerge.exe`. You do not need an installer.

### macOS

Open the DMG file and drag **OxideMerge** to **Applications**.

The app has an ad hoc signature, and Apple has not notarized it. If macOS blocks the app
the first time, try to open it once. Then go to **System Settings → Privacy & Security**
and click **Open Anyway**. For more information, see [macOS signing](docs/macos-signing.md).

### Linux

- **AppImage:** runs on Ubuntu 20.04, RHEL 8, Debian 10 and newer.
  Make the file executable with `chmod +x <filename>.AppImage`, then run it.
  If FUSE is not available, start it with `--appimage-extract-and-run`.
  To update it to the latest release, run
  [AppImageUpdate](https://github.com/AppImageCommunity/AppImageUpdate) on it;
  it downloads only what changed.
- **TAR.GZ:** contains the program, a desktop file and an icon.

File dialogs use `xdg-desktop-portal`. Most desktop environments include it.
To show Chinese, Japanese and Korean text, install a font such as Noto Sans CJK.

## Quick start

When OxideMerge starts, it shows the start page. To start a comparison, do one of these:

- Enter or browse for the files or folders, and click **Compare**.
- Drag the files or folders onto the window.
- Click a recent comparison.

The first time, you can click **Open a sample** to try a small example.

### Compare two files

1. Open the two files. The differences are highlighted side by side.
2. Use the **Compare** menu to go to the next or previous difference.
3. Use the **Merge** menu to copy a change to the other side.
4. Save the file.

### Compare two folders

1. Open the two folders. Turn on subfolders if you need them.
2. Select an item to preview it, or open it in its own comparison tab.
3. Use **All differences** to review all changed text files together.

### Merge three files

Open the files in this order: **your version, the base version, the other version**. The base
version is the original version that the other two are based on. It appears in the middle pane.

1. Choose **Merge → Auto merge** to merge all changes that do not conflict.
2. The merge bar above the panes shows how many conflicts are left. For each conflict, take
   the left, right or both changes. Or edit the text and mark the conflict as resolved.
3. Choose **Finalize merge** once no conflict is left. With conflicts left, **Save draft** saves
   the result after you confirm, but a draft is not a resolved merge.

You can also open one file that contains conflict markers.

### Merge three folders

A three-way folder merge writes into the middle folder. **Merge → Auto merge folders...**
first shows the planned copies, deletions and merges. Nothing changes until you confirm.

OxideMerge checks the inputs and keeps copies so it can undo an interrupted merge:

- If an item changed after the plan was made, nothing is merged.
- If you stop the merge, or a change fails, OxideMerge attempts to undo all changes made so far.
  If a file cannot be restored, it keeps the recovery copies and shows their location for manual
  restoration.
- Each change is first written to a recovery journal in the settings folder. If OxideMerge ends
  during the merge (a crash, a forced quit, a power cut), the middle folder can be left partly
  merged: **Tools → Operation History** lists the merge, and **Recover** (or
  `oxidemerge --merge-recover`) undoes what it wrote, leaving files changed since as they are.
  This is not an all-or-nothing transaction. See
  [How the merge protects your files](docs/user-guide.adoc#folder-merge).

### Synchronize two folders

In a two-way folder comparison, choose **Synchronize folders...** in the toolbar
or the **Merge** menu. The comparison must include subfolders and must be finished.

1. Choose a mode: **Mirror left → right** (or right → left) makes the destination match the
   source and deletes what only the destination has. **Update right from left** (or left from
   right) copies new and changed files and deletes nothing.
   **Two-way sync** asks for a common ancestor folder and previews changes in both directions.
2. Review the preview. Nothing has changed yet. Each item shows what
   would happen and why. A file that was renamed or moved in the source
   is also listed under **Rename** in a mirror plan. You can export Mirror and Update plans as JSON.
3. Choose **Apply changes…** and confirm. Large deletions ask a second time.
   While the changes are applied, the dialog shows the file that is being changed.

Before each change, OxideMerge checks that the file is still the one in the preview, and a file
edited after the preview is not overwritten. Replaced or deleted files are kept in a recovery
journal until the synchronization finishes, so OxideMerge can offer to undo an interrupted run
the next time it starts. See the [user guide](docs/user-guide.adoc#folder-sync) for the recovery
journal and the free-space check that refuses a plan that would not fit before anything changes.

## Command line

The examples below assume that `oxidemerge` is in your `PATH`.
If it is not, use the full path to the program. On macOS, the program
is usually `/Applications/OxideMerge.app/Contents/MacOS/oxidemerge`.

```sh
# Compare two text files
oxidemerge old.txt new.txt

# Compare two folders and their subfolders
oxidemerge -r old-folder new-folder

# Merge three files and save the middle pane to another file
oxidemerge mine.txt base.txt theirs.txt -o merged.txt

# Open a file with merge conflict markers
oxidemerge conflict.txt

# Export a folder report with text differences, without opening a window
oxidemerge -r old-folder new-folder --report report.html --report-diffs
```

### Common options

| Option | Description |
| --- | --- |
| `-r` | Include subfolders. |
| `-f "*.rs;!target/"` | Filter the folder contents. |
| `-t text`, `-t binary`, `-t image`, `-t web` | Choose the comparison type. |
| `-o <file>` | Save the merge result to another file. |
| `--ignore-case`, `--ignore-eol`, `--ignore-comments` | Ignore letter case, line endings or comments. |
| `--structured` | In folder comparisons, count JSON, XML, TOML and YAML files with the same structure as identical. |
| `--rules <name-or-path>` | Use a comparison rules file. |
| `--rev <revision>` | Compare one file or folder with a Git, Subversion or Mercurial revision (also `--git-rev`). |
| `--rev-left <rev> --rev-right <rev>` | Compare two revisions of a file or folder; `--commit <rev>` compares a commit with its parent (Git and Mercurial), and `--revision-scope changed` keeps only the changed files. |
| `-L <title>` | Title the next side, as `diff -L` does (Subversion passes these). |
| `--report <file>` | Export a report as `.html`, `.pdf` or `.xml`. Folder comparisons can also use `.csv` or `.txt`. |
| `--report-diffs` | Add text differences to a folder HTML or PDF report. |
| `--report-hide-paths` | Name the folders Left, Middle and Right in a folder report, not by their paths. |
| `--page-size a4\|letter`, `--portrait`, `--unified`, `--whole-file` | Lay out a `.pdf` report: page size, portrait pages, one column for two files, or the whole files instead of the differences with `--context` lines. |
| `--slideshow` | Export an HTML slideshow with one difference per slide. |
| `--patch <file>` | Export a patch from a two-way file or folder comparison. |
| `--cli` | Compare without opening a window, for scripts. |

`--cli`, `--report` and `--patch` do not open a window. On Windows, OxideMerge also accepts the
supported WinMerge-style switches, such as `/r`, `/f` and `/o`. Run `oxidemerge --help` for all
options. For the full reference and script examples, see the [user guide](docs/user-guide.adoc).

### Exit codes for scripts

| Code | Meaning |
| --- | --- |
| `0` | The content is the same. |
| `1` | The content is different. |
| `2` | An error happened. |

A three-way merge started by a version control system, or with `-o`, exits with `0` only when the
result was finalized, and with `1` for a draft or when the window closes without finishing. The
analysis and synchronization commands below have codes of their own.

### Review and analysis commands

```sh
oxidemerge --merge-plan left.txt base.txt right.txt --report merge-plan.json
oxidemerge --validate-merge merged.txt left.txt base.txt right.txt --report validation.json
oxidemerge --semantic --format json old.json new.json --report semantic.html
oxidemerge --semantic left.yaml base.yaml right.yaml --report conflicts.json
oxidemerge --review-summary review.oxmreview --report review-summary.json
oxidemerge --baseline-left git:v1.0:/path/to/repo --baseline-right git:v1.1:/path/to/repo --release-report release.html
oxidemerge --impact old-folder new-folder --report impact.json
```

These commands write analysis reports as JSON, HTML or XML. The analysis reports
have their own format with a version number. The other reports do not change. These
commands never overwrite an input file, and never write a report inside an input folder.

| Code | Meaning |
| --- | --- |
| `0` | Success, or no differences. |
| `1` | Differences or warnings were found. |
| `2` | An error happened, for example a baseline path cannot be read. |
| `3` | `--validate-merge` found a problem. |

### Folder synchronization commands

```sh
# Plan a mirror of source into destination; nothing is changed
oxidemerge --sync-plan mirror source destination --report plan.json
# Apply the plan after checking every file again
oxidemerge --sync-apply plan.json --yes source destination
# Undo synchronizations that did not finish
oxidemerge --sync-recover
# Undo automatic three-way folder merges that did not finish
oxidemerge --merge-recover
```

`--sync-plan` takes `mirror` or `update`, and `--sync-links` to synchronize symbolic links
as links (macOS and Linux). The plan file holds relative paths only, with the filter and a
fingerprint of the two folder paths, not the paths themselves. `--sync-apply` compares the folders
again and refuses the plan when anything in it has changed, when the filter differs, or when it
was made for other folders. A file touched without changing its contents still fits the plan.

| Code | Meaning |
| --- | --- |
| `0` | Nothing to do (`--sync-plan`), every change was applied (`--sync-apply`), or everything was undone (`--sync-recover`). |
| `1` | `--sync-plan` found changes or conflicts. |
| `2` | An error happened, or the plan was refused and nothing was changed. |
| `4` | Applying failed or was stopped, and every change was undone. |
| `5` | Partly applied: some changes could not be undone, also by `--sync-recover`. The recovery journals named in the output are kept. |

`--merge-recover` prints the same kind of JSON summary and exits with `0` when everything was
undone or there was nothing to undo, or `5` when something could not be undone.

### Jobs

A job file (`.oxjob`, JSON) lists comparisons, reports and synchronization tasks to run in order:

```json
{
  "version": 1,
  "jobs": [
    { "name": "report", "left": "a", "right": "b", "recursive": true, "report": "report.html" },
    { "kind": "sync", "source": "a", "destination": "${env:BACKUP}", "mode": "mirror", "apply": true }
  ]
}
```

```sh
oxidemerge --job nightly.oxjob --yes
```

Each job runs like the corresponding command. Paths are relative to the job file's folder.
In paths, `${env:NAME}` and `${input:NAME}` are expanded (`${input:NAME}` reads
`OXIDEMERGE_INPUT_NAME`, then `NAME`); a job file names no command and no shell.
A sync job needs `"apply": true` in the file and `--yes` on the command line.
A report or patch outside the job file's folder also needs `--yes`.
The run stops at the first failed job unless `"continue_on_error": true` is set.
It prints a JSON summary and returns the highest exit code from its jobs; a file that fails its
checks before the first job prints only the error and exits with 2. `--dry-run` lists what each
job would read and write without running it. See the user guide for all fields.

In the program, *File → Projects and jobs → Save as job...* saves a folder
comparison as a job (folders on disk, or a folder compared with one of its revisions), and *File → Projects and jobs → Run job...* runs a job file
and lists the results; a file with a sync job, or one that writes outside its folder, runs there
only after you allow its changes.

## Git and file manager integration

### Git

OxideMerge can be Git's visual diff and merge tool. Put `oxidemerge` in your
`PATH`. Then run these commands in a POSIX shell, such as Bash or Git Bash:

```sh
git config --global diff.tool oxidemerge
git config --global difftool.oxidemerge.cmd 'oxidemerge "$LOCAL" "$REMOTE"'
git config --global merge.tool oxidemerge
git config --global mergetool.oxidemerge.cmd \
  'oxidemerge "$LOCAL" "$BASE" "$REMOTE" -o "$MERGED" --dl Local --dr Remote --wl --wr'
git config --global mergetool.oxidemerge.trustExitCode true
```

> [!IMPORTANT]
> Earlier versions of these instructions set `trustExitCode false`. With `false`, Git looks only at
> whether the merged file changed, so it takes a saved **draft** with conflicts left as resolved.
> From 0.9.13 OxideMerge exits with `0` only for a finalized result: set `trustExitCode true`
> as above. 0.9.12 and earlier always exit with `0` from a merge that Git starts, conflicts left or
> not and saved or not, so with them `true` takes even an untouched file as resolved, and `false`
> a saved draft. See
> [Git](docs/user-guide.adoc#git) in the user guide.

- `git difftool` compares single files. `git difftool --dir-diff` opens a folder comparison.
- `git mergetool` resolves conflicts. Review the three versions, merge into the middle
  pane, and choose **Finalize merge** once no conflict is left. The result goes to Git's merge output file. The base file does not change.

If the program is not in your `PATH`, use its full path in these commands.
For more details, see the [user guide](docs/user-guide.adoc).

### Subversion, Mercurial and Perforce

`svn diff --diff-cmd oxidemerge` works directly. OxideMerge accepts Subversion's `-u` option
and the titles passed with `-L`, so the panes show revision names. Mercurial (`extdiff` and `merge-tools`) and
Perforce (`P4DIFF`, `P4MERGE`, or P4V's *Diff* and *Merge* preferences) are set up in their own
configuration. Subversion's `merge-tool-cmd` and Perforce's `P4MERGE` can be `oxidemerge` itself:
the files are reordered, and unless the result was finalized OxideMerge exits with code 1, so the
conflict stays unresolved. P4V does not read the exit code: choose *Accept Merged* only once the
merge bar says *Finalized*.
See [Subversion, Mercurial and Perforce](docs/user-guide.adoc#other-vcs) in the user guide.

### File managers

To add OxideMerge to your file manager, use the **Tools** menu. Or run `oxidemerge --register-shell`
from the installed program. To remove it, run `oxidemerge --unregister-shell`.

- **Windows Explorer:** compare the selected files or folders from the
  context menu. On Windows 11, the commands are under **Show more options**.
- **macOS Finder:** use the OxideMerge Quick Actions and Services.
- **Linux:** use the menu commands in Nautilus, Nemo or Dolphin.

You can compare the selected items right away. Or mark one item with **Select Left**
or **Select Middle**, and choose the other item later. The commands start the program
from the place where you registered it. If you move the program, register it again.

## Configuration

Use **Options** to change the comparison settings, the appearance
and the language. OxideMerge saves the settings in this file:

| System | Settings file |
| --- | --- |
| Windows | `%APPDATA%\OxideMerge\config.json` |
| macOS | `~/Library/Application Support/OxideMerge/config.json` |
| Linux | `~/.config/OxideMerge/config.json` |

- **Portable use:** create an empty `oxidemerge.json` file next
  to the program. OxideMerge then keeps its settings there.
- **Separate settings:** set the `OXIDEMERGE_CONFIG_DIR` environment variable to another folder.

### Filters

File filters choose which items a folder comparison shows:

- Separate patterns with `;`.
- Start a pattern with `!` to exclude matching items.
- End a pattern with `/` or `\` to match folders.

For example, `*.rs;*.toml;!target/` shows Rust and TOML files and hides the `target` folder.
You can also use WinMerge `.flt` files. Put them in the `Filters` folder inside the settings folder.

### Compare rules

Compare rules choose which differences to ignore. Use **Options → Compare rules**
to manage `.oxrules` files. A rules file can ignore lines, replace text and
ignore blocks of text. You can import and export rules, so that other projects
or team members can use them. Each folder comparison can use its own rules file.

### Languages

The built-in translations are in [lang/](lang). To add or change a translation:

1. Copy `lang/en.json` to `<code>.json`, for example `nl.json`.
2. Set `_name` to the name of the language in that language,
   for example `Nederlands`. The language menu shows this name.
3. Translate the other values. Do not change the `{placeholder}` names.
4. Put the file in a `Languages` folder next to the program or inside the settings folder.

Missing messages, and translations with wrong placeholders, are shown in English.

## Documentation and help

- [User guide](docs/user-guide.adoc): how to compare and merge, comparison
  options, keyboard shortcuts, Git integration and troubleshooting.
- [User guide in Traditional Chinese](docs/user-guide.zh-TW.adoc).
- The user guide as PDF files, for the latest version on
  `main`: [English](docs/dist/oxidemerge-user-guide.pdf) and
  [Traditional Chinese](docs/dist/oxidemerge-user-guide.zh-TW.pdf).
  Each release also has the guides for that version.
- [Supported formats](docs/supported-formats.md): which file types are compared how, which
  can be edited and saved, and their limits.
- [Analysis guide](docs/analysis-guide.md): merge verification, semantic
  comparison, review workspaces, release summaries and potential impact, and what merge
  checks and folder-merge recovery do and do not guarantee.
- [Benchmarks](docs/benchmarks.md): performance results and how to measure them.
- [Feature comparison](docs/OxideMerge_Feature_Comparison.md): OxideMerge's features
  next to those documented for WinMerge, Meld, Beyond Compare and Araxis Merge.
- [Changelog](CHANGELOG.md): the changes in each version.
- [Development guide](docs/development.md): how to build, test and release OxideMerge.

In the app, press **F1** or click the **?** button to open **Help & Shortcuts**.
It lists the keyboard and mouse actions, and shows where your settings are saved. On macOS,
most shortcuts use Command instead of Ctrl. The app shows the right keys for your system.

## Known limitations

### Files and folders

- Saving an edited archive writes a new archive file in place of the original.
  A review snapshot or a web page tree kept as a folder stays read-only, and so
  does a signed package or a RAR archive. Archives split into parts are not supported.
- Unpacker plugins run external commands. They work the same way in file
  comparisons, folder comparisons of full contents, the command line and
  reports, and a plugin is always used in preference to what OxideMerge reads
  itself. The presets need conversion tools that you install separately.
- Folder synchronization changes files one at a time. Other programs may see some files
  already changed while others are still unchanged. It runs when you start it, without
  continuously watching for changes.
  A renamed or moved file is moved in the destination, also when only its letter case or the
  way its accents are written changed, but it is copied and deleted when the two places are
  on different drives. Folders renamed only in letter case, and other names that differ only
  in letter case or accents (composed or not), are left alone. So are symbolic links, unless
  *Copy symbolic links as links* (`--sync-links`) is on, which works on macOS and Linux only.

### Text

- The text panes are meant for reviewing and merging changes, not as a
  full editor. You can type at the cursor and select across lines, and
  Alt+drag selects columns, but the inline view is for viewing only.

### Other file types

- JSON and XML files are read-only when automatic
  formatting is on. Turn it off to edit or merge them.
- Web page compare does not run JavaScript, so it can miss content that a page's scripts add.
- Pages that need a login are not supported. They may show the login page instead.
- The documents, spreadsheets and programs that OxideMerge reads itself are compared as the
  text it reads from them, not as the files they are: layout, fonts, formulas and anything
  else the format holds are not compared, and the comparison is read-only. A PDF records
  where each glyph goes rather than words, so columns, tables and ligatures may not come out
  as they look. The older Word `.doc`, PowerPoint `.ppt` and Excel `.xls` are not read; use a
  plugin for those.
- Tagged PDFs provide structure for the **Formatted** view. For untagged PDFs with selectable
  text, OxideMerge estimates headings and paragraphs and shows **Formatted (inferred)**.
  This works best for single-column documents; columns and tables may appear in the wrong order.
  Scans without a text layer need OCR before text can be compared. Fills, fonts, borders,
  formulas and charts are not compared in the Formatted view.

### Linux

- The AppImage needs glibc 2.28 or newer. On RHEL 7 and CentOS 7 (glibc 2.17) it stops at
  once with `GLIBC_2.xx not found`.
- The AppImage's window uses the system's X11 or Wayland client libraries, which every desktop
  has. On a system without them, such as a server used over `ssh -X`, the window does not open;
  start the AppImage from a terminal, and it names the packages to install there:
  `libx11-6 libx11-xcb1 libxcb1 libwayland-client0` on Debian and Ubuntu, or
  `libX11 libX11-xcb libxcb libwayland-client` on RHEL and Fedora. The command line and reports
  need none of them.
- On RHEL 8.4 and other systems with Mesa older than 21, a program built from source can
  crash as its window opens when OpenGL is drawn in software (llvmpipe), as in a virtual
  machine or over a remote desktop: Mesa's `glXSwapIntervalEXT` calls a function its software
  renderer does not have. The AppImage from 0.9.10 on avoids that call (see
  [the development guide](docs/development.md#patch-glutin-for-mesa-before-21)); before
  0.9.10 it crashes too. The command line works. Otherwise update Mesa (RHEL 8.7 and newer
  are not affected), or use a Wayland session, where the window is drawn through EGL
  instead of GLX.

### Interface and integration

- WinMerge project files and filter files work. WinMerge plugin DLLs and scripts do not work.
- Perforce has no *Compare with revision* (one revision against the working copy), but *Compare
  two revisions* reads Perforce depot and workspace paths. On Windows, Mercurial can only open a file name the ANSI
  code page can spell, which is the same limit `hg` has. A Subversion or Perforce server can still
  ask for a sign-in that OxideMerge cannot give; sign in with `svn` or `p4` first. P4V uses its own
  argument string. In P4V, choose *Accept Merged* only once the merge bar says *Finalized*.
  Closing the comparison window does not confirm that the result was finalized.
- The translations were made with machine help. Native speakers have not reviewed them yet.

## Development

To build OxideMerge from source, install a Rust toolchain with [rustup](https://rustup.rs/).
Linux also needs a C and C++ compiler, and Windows and Linux need Perl to build
OpenSSL (see the [development guide](docs/development.md#build-from-source)).
Then run these commands in the repository folder:

```sh
cargo build --release --locked
cargo test --locked
```

The program is `target/release/oxidemerge`, or `target/release/oxidemerge.exe`
on Windows. Run `make demo` to open a sample folder comparison.

For the Make targets, tests, continuous integration and release
steps, see the [development guide](docs/development.md).

## Contributing

Bug reports, feature ideas, documentation fixes and translations are welcome.
Open an issue on [GitHub Issues](https://github.com/kuopinghsu/OxideMerge/issues),
or send a pull request. For code changes, follow the
[development guide](docs/development.md) and run the checks before you send a pull request.

## Security

To report a security problem, see [SECURITY.md](SECURITY.md). It also explains
how OxideMerge handles untrusted files and how the dependencies are checked.

## License

OxideMerge is released under the [MIT License](LICENSE).

Release builds also contain third-party code under its own permissive licenses,
listed in [`deny.toml`](deny.toml): the Rust crates in `Cargo.lock`, and, for
SFTP, the C libraries libssh2 (BSD 3-Clause) and OpenSSL (Apache 2.0), compiled in.

RAR archives are read with the UnRAR library by Alexander Roshal, also compiled in, which is
not open source: under the UnRAR license (`vendor/unrar/license.txt` in the `unrar_sys` crate),
its source code may be used in any software to handle RAR archives without limitations free of
charge, but cannot be used to develop RAR (WinRAR) compatible archiver and to re-create RAR
compression algorithm, which is proprietary.
