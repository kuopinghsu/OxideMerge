# <img src="images/icon.png" alt="" width="40" align="top"> OxideMerge

English | [繁體中文](README_zh-TW.md)

**See the Difference. Merge with Confidence.**

OxideMerge is a free, open-source desktop program for comparing and merging files and folders on
Windows, macOS and Linux. It is written in Rust with the [egui](https://github.com/emilk/egui)
toolkit, released under the [MIT License](LICENSE), and named after iron oxide, a component of rust.

<img src="images/banner.jpg" alt="OxideMerge on Windows, macOS and Linux" width="560">

**[Download the latest release](https://github.com/kuopinghsu/OxideMerge/releases/latest)** ·
[User guide](docs/user-guide.adoc) ([PDF](docs/dist/oxidemerge-user-guide.pdf)) ·
[Supported formats](docs/supported-formats.md) ·
[Changelog](CHANGELOG.md)

This README and the guides describe the `main` branch. What is marked *(0.9.13)* below, and listed
in the [changelog](CHANGELOG.md) under **0.9.13 (Unreleased)**, is not in the 0.9.12 download yet.

**Where to start**

- **New to OxideMerge:** [install it](#installation), try the [quick start](#quick-start), then
  [choose a workflow](docs/user-guide.adoc#workflows).
- **Scripts, continuous integration and version control:** the [command line](#command-line),
  [Git and other systems](#git-and-file-manager-integration),
  [exit codes](docs/user-guide.adoc#scripting) and [job files](docs/user-guide.adoc#jobs).
- **Developers:** [build it from source](#development), the
  [development guide](docs/development.md) and [contributing](#contributing).

## Contents

- [Why OxideMerge](#why-oxidemerge)
- [Installation](#installation)
- [Quick start](#quick-start)
- [Features](#features)
- [Screenshots](#screenshots)
- [Command line](#command-line)
- [Git and file manager integration](#git-and-file-manager-integration)
- [Configuration](#configuration)
- [Known limitations](#known-limitations)
- [Documentation and help](#documentation-and-help)
- [Development](#development)
- [Contributing](#contributing)
- [Security](#security)
- [License](#license)

## Why OxideMerge

Use it when you want to:

- **Know that a conflict is really resolved.** A three-way merge is *finalized* only when no
  conflict and no conflict marker is left, and only then is Git told that the file is resolved. Until
  then it is a draft. See
  [Drafts and finalized merges](docs/user-guide.adoc#safe-merge) *(0.9.13)*.
- **Change a whole folder without surprises.** A synchronization or folder merge shows its plan
  first, checks each file again before it changes it, and tries to undo what it did when it fails or
  you stop it. See [Synchronizing two folders](docs/user-guide.adoc#folder-sync).
- **See the change, not the formatting.** JSON, XML, TOML and YAML files compare by structure, so
  reordered keys and new indentation do not hide the one value that changed. See
  [Semantic comparison](docs/user-guide.adoc#semantic).
- **Compare more than text.** Office documents, PDF files, notebooks, images, archives, web pages and
  ELF programs open without other software. See
  [Supported formats](docs/supported-formats.md).
- **Review a release, not only a diff.** Record a decision for each file and change, compare two
  releases, and look for the code a change may affect. See
  [Review workspace](docs/user-guide.adoc#review-workspace).
- **Repeat it from a script.** The command line and job files run the same comparisons, reports and
  synchronizations without a window. See [Command line](docs/user-guide.adoc#command-line).

How this compares with WinMerge, Meld, Beyond Compare and Araxis Merge, according to each product's
documentation, is in the [feature comparison](docs/OxideMerge_Feature_Comparison.md).

## Installation

Download the package for your system from the
[latest release](https://github.com/kuopinghsu/OxideMerge/releases/latest):

- **Windows 10 or 11, x64 or Arm64:** extract `windows-x64.zip` or `windows-arm64.zip`, and run
  `oxidemerge.exe`. Keep `oxidemerge.com` beside it *(0.9.13)*: PowerShell and `cmd` use it when you
  type `oxidemerge`.
- **macOS 11 or later, Apple silicon or Intel:** open `macos-universal.dmg` and drag **OxideMerge** to
  **Applications**. macOS may block the app the first time, because it has an ad hoc signature and is
  not notarized by Apple. Try to open it once, then choose **Open Anyway** in **System Settings →
  Privacy & Security**. See [macOS signing](docs/macos-signing.md).
- **Linux with X11 or Wayland, x64 or Arm64:** run `chmod +x` on the `.AppImage`, then start it, or
  extract the `.tar.gz`. The AppImage runs on Ubuntu 20.04, RHEL 8, Debian 10 and newer.

To check a download, use the `SHA256SUMS` file of the release.

The user guide has the details for each system, such as
[checking a download, updating the AppImage and the fonts Linux needs](docs/user-guide.adoc#installation),
and what to do when [the program does not start](docs/user-guide.adoc#ts-install).

## Quick start

Try it with the built-in sample, a temporary copy that you can change freely:

1. Start OxideMerge and choose **Sample** on the start page. Two small folders open side by side,
   with the files that differ and those on one side only marked.
2. Double-click `README.md`. The added words are highlighted.
3. Press Alt+↓ to go to the difference, and choose **Merge → Copy to right** to copy it.

For your own files, enter or drop two files or folders on the start page and choose **Compare**.

To see what a structural comparison adds, run this in a POSIX shell, with `oxidemerge` in your
`PATH`:

```sh
printf 'host = "a.example"\nport = 8080\ntimeout = 30\n' > old.toml
printf 'port = 8_080\nhost = "a.example"\ntimeout = 60\n' > new.toml
oxidemerge old.toml new.toml
```

As text, the moved and rewritten `port` line differs too. Choose **Semantic** above the panes, and
only the changed `timeout` is left.

Next steps:

- **Merge three files:** open them in this order: **your version, the base version, the other
  version**. **Merge → Auto merge** takes every change that does not conflict; resolve the rest, then
  choose **Finalize merge**. See [Three-way merge](docs/user-guide.adoc#three-way-merge).
- **Merge three folders:** **Merge → Auto merge folders...** writes into the middle folder after you
  confirm its plan. See [Merging folders](docs/user-guide.adoc#folder-merge).
- **Synchronize two folders:** compare them with their subfolders, then choose **Merge → Synchronize
  folders...**. A mirror deletes what only the destination has. See
  [Synchronizing two folders](docs/user-guide.adoc#folder-sync).

## Features

### See what changed

- **Files:** side by side or in one column, with changed words and moved blocks marked, syntax
  colors, search and bookmarks. Rows can be compact or aligned, and
  [synchronization points](docs/user-guide.adoc#sync-points) correct a wrong match. See
  [Comparing text files](docs/user-guide.adoc#text-comparison).
- **Folders:** with subfolders and [name filters](docs/user-guide.adoc#filters), all changed text files
  in one list with [All differences](docs/user-guide.adoc#all-differences), a preview that
  [goes on to the next changed file](docs/user-guide.adoc#folder-navigation), and a **Changes**
  column that shows how much of each file changed *(0.9.13)*. **Pair selected files** compares two
  files with different names. See [Comparing folders](docs/user-guide.adoc#folder-comparison).
- **An overview** *(0.9.13)*: the [Outline](docs/user-guide.adoc#outline) lists every difference below its
  heading, key or folder, and the **Change inspector** says why the selected one counts.
- **Very large files** *(0.9.13)*: logs and disk images of several gigabytes are compared
  [in parts](docs/user-guide.adoc#large-files), read-only, in little memory.
- **Only the differences that matter:** ignore white space, letter case, line endings, comments or
  lines that match a pattern, and allow a tolerance for numbers. Keep the choice in a
  [rules file](docs/user-guide.adoc#compare-rules) to share it.
- **Revisions:** compare a file or folder with a
  [Git, Subversion or Mercurial revision](docs/user-guide.adoc#git-revision), or
  [two revisions](docs/user-guide.adoc#two-revisions) with each other, also with Perforce *(0.9.13)*.
- **Servers and archives:** compare over [SFTP and FTP](docs/user-guide.adoc#remote-sftp), and open
  ZIP, TAR, 7z and RAR [archives](docs/user-guide.adoc#archives) as folders. Saving writes the changes
  back, except to RAR archives, which are read-only.
- **The clipboard:** **Compare clipboard** needs no files at all.

### Merge without losing work

- **Copy, type and undo:** copy changes from side to side, edit the text with one or
  [several cursors](docs/user-guide.adoc#multiple-cursors), and undo any step. An option keeps a `.bak`
  copy of each file you save over.
- **Three-way merge:** one step takes every change that does not conflict, and the merge bar counts
  the conflicts that are left. [Files with conflict markers](docs/user-guide.adoc#conflict-files) open
  in the same view.
- **Drafts and finalized merges** *(0.9.13)*: the save button reads **Save draft** or **Finalize
  merge**, so you always know which one you are saving, and the result is kept apart from the base file.
  **Verify** checks the unsaved result, and
  **Export evidence...** writes what was checked to a file.
- **Merge verification** compares a saved result with the merge that was planned. It checks bytes, not
  meaning: it never shows that a merge is correct. See
  [Merge verification](docs/user-guide.adoc#merge-verification).
- **Recovery:** unsaved text can be [restored after a crash](docs/user-guide.adoc#recovery), and
  [Operation History](docs/user-guide.adoc#operation-history) undoes a synchronization, or a folder
  merge *(0.9.13)*, that was interrupted.

### Keep two folders in step

- **Mirror, update or two-way:** make one folder match another, only bring it up to date, or take the
  changes of both sides, judged by a common ancestor folder.
- **Preview first:** the plan says what will happen to each item and why, and large deletions ask a
  second time. In a mirror, a renamed file is moved instead of copied again when both places are on
  the same drive.
- **Protected changes:** a file edited after the preview is never overwritten. When applying fails or
  you stop it, OxideMerge tries to undo what it did; if it cannot undo everything, it keeps the
  recovery copies and names the files.

### Look inside structured data and documents

- **JSON, XML, TOML and YAML:** the **Semantic** view compares values by path and
  [merges the changes that do not conflict](docs/user-guide.adoc#semantic); the
  [Tree view](docs/user-guide.adoc#tree) shows both files as one aligned tree, with search by path. A
  [semantic profile](docs/user-guide.adoc#semantic-profiles) says what does not count, and a
  [JSON Schema](docs/user-guide.adoc#schema-check) what is allowed *(0.9.13)*.
- **CSV and TSV tables:** compare and edit cells, match rows by
  [key columns](docs/user-guide.adoc#table-keys), and treat close numbers as equal. Each column can have
  [its own tolerance, unit and date format](docs/user-guide.adoc#table-profiles) *(0.9.13)*.
- **Word, Excel, PowerPoint, OpenDocument, RTF and PDF files:** compare the text and tables they hold,
  read-only. Word, Excel, PowerPoint and PDF files also have a
  [Formatted view](docs/user-guide.adoc#documents-formatted) with headings, lists and pictures. Page
  layout is not compared.
- **Notebooks and programs:** Jupyter notebooks cell by cell, without outputs, and ELF programs by
  headers, sections and symbols.
- **[Firmware](docs/user-guide.adoc#firmware-comparison)** *(0.9.13)*: Intel HEX, S-record and raw images by
  address, ELF, PE and Mach-O programs by section and symbol, and linker maps, on the command line.
- **Images, binary files and web pages:** [images](docs/user-guide.adoc#image-comparison) by overlay,
  swipe, blink or difference, with moved rows lined up *(0.9.13)*;
  [bytes](docs/user-guide.adoc#binary-comparison) that you can edit, with moved blocks marked; and
  [web pages](docs/user-guide.adoc#web-comparison) without a browser.

For each file type, [Supported formats](docs/supported-formats.md) says what is compared, what can be
edited and saved, and the limits.

### Review and share changes

- **Reports:** HTML, PDF and XML [reports](docs/user-guide.adoc#reports), an HTML slideshow, CSV and
  text summaries, and printing. Patches can be created and applied.
- **Review workspace:** record a decision, comment and tag for each file and change, and save them as
  one file to go on elsewhere. When a file changes, its earlier decisions are marked as out of date.
- **[Release summary](docs/user-guide.adoc#baselines):** compare two folders, revisions or saved
  reviews as releases, with moved and renamed files listed on their own.
- **[Policy checks](docs/user-guide.adoc#policies)** *(0.9.13)*: a file says what a release has to meet, and
  a build server or you check it, with a report and an exit code.
- **[Potential impact](docs/user-guide.adoc#impact):** find the code that names what changed, with its
  source lines. It is a list of places to look at, not proof of how the program behaves.
- **Come back later:** save [projects](docs/user-guide.adoc#projects), comparisons with their notes,
  folder reviews and [named workspaces](docs/user-guide.adoc#workspaces), or copy the location of one
  change to share it.

The [analysis guide](docs/analysis-guide.md) has the exact rules and limits of these tools.

### Make it yours

- **Appearance:** light and dark themes, high contrast, color-blind friendly colors, reduced motion, a
  compact layout, and a [theme editor](docs/user-guide.adoc#theme-editor). 26 ready-made theme files are
  in [`assets/themes`](assets/themes).
- **Language:** English, Traditional Chinese, Simplified Chinese, Japanese, Korean, German, French,
  Spanish, Russian, Brazilian Portuguese and Italian, or
  [one you add](docs/user-guide.adoc#adding-language). The translations were made with machine help.
- **Working style:** horizontal or vertical tabs, and a command search (⌘K on macOS, Ctrl+K on Windows
  and Linux).
- **Another computer:** [move your settings](docs/user-guide.adoc#settings-transfer) in one file
  *(0.9.13)*.

## Screenshots

**Three-way merge**

![Three-way merge with the merge bar](images/three.png)

**Folder comparison**

![Folder comparison](images/folder.png)

More: [start page](images/start.png), [text comparison](images/text.png) and
[web pages in the Formatted mode](images/web.png). The [user guide](docs/user-guide.adoc) shows every
view.

## Command line

The examples assume that `oxidemerge` is in your `PATH`. On macOS, the program is usually
`/Applications/OxideMerge.app/Contents/MacOS/oxidemerge`.

```sh
# Compare two files, or two folders with their subfolders
oxidemerge old.txt new.txt
oxidemerge -r old-folder new-folder

# Compare a folder with a revision of it
oxidemerge --rev HEAD~1 src

# Merge three files and save the middle pane to another file
oxidemerge mine.txt base.txt theirs.txt -o merged.txt

# Without a window: print the differences, or write a report
oxidemerge --cli old.txt new.txt
oxidemerge -r old-folder new-folder --report report.html --report-diffs
```

`--cli`, `--report` and `--patch` compare without a window, and exit with:

| Code | Meaning |
| --- | --- |
| `0` | The content is the same. |
| `1` | The content is different. |
| `2` | An error happened. |

A three-way merge started by a version control system, or with `-o`, exits with `0` only when the
result was finalized *(0.9.13)*. The analysis and synchronization commands have codes of their own.

A job file runs several comparisons, reports and synchronizations in order:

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
oxidemerge --job nightly.oxjob --dry-run  # list what each job would read and write
oxidemerge --job nightly.oxjob --yes      # run it; a synchronization needs --yes
```

More in the user guide:

- [Every option](docs/user-guide.adoc#command-line), also shown by `oxidemerge --help`.
- [Exit codes, and a script for continuous integration](docs/user-guide.adoc#scripting).
- [Job files](docs/user-guide.adoc#jobs), and running them [in the program](docs/user-guide.adoc#jobs-in-the-program).
- [Synchronizing from a checked plan](docs/user-guide.adoc#folder-sync) with `--sync-plan` and
  `--sync-apply`.
- [Analysis reports](docs/user-guide.adoc#analysis-command-line): merge checks, semantic comparison,
  release summaries and potential impact as JSON, HTML or XML.

## Git and file manager integration

### Git

To make OxideMerge Git's visual diff and merge tool, put `oxidemerge` in your `PATH`, or use its full
path, and run these commands in a POSIX shell, such as Bash or Git Bash:

```sh
git config --global diff.tool oxidemerge
git config --global difftool.oxidemerge.cmd 'oxidemerge "$LOCAL" "$REMOTE"'
git config --global merge.tool oxidemerge
git config --global mergetool.oxidemerge.cmd \
  'oxidemerge "$LOCAL" "$BASE" "$REMOTE" -o "$MERGED" --dl Local --dr Remote --wl --wr'
git config --global mergetool.oxidemerge.trustExitCode true
```

`git difftool` then compares single files, `git difftool --dir-diff` compares folders, and
`git mergetool` resolves conflicts: choose **Finalize merge** once none is left.

> [!IMPORTANT]
> Earlier versions of these instructions set `trustExitCode false`, with which Git takes a saved
> **draft** with conflicts left as resolved: change it to `true`. OxideMerge 0.9.12 and earlier always
> exit with `0` from a merge that Git starts, so with them check the file before you commit it, also
> when you closed the window without saving. See [Git](docs/user-guide.adoc#git) in the user guide.

### Subversion, Mercurial and Perforce

`svn diff --diff-cmd oxidemerge` works directly. Merging with Subversion, and comparing and merging
with Mercurial, Perforce and P4V, are set up in each system's own configuration: see
[Subversion, Mercurial and Perforce](docs/user-guide.adoc#other-vcs). P4V does not read the exit code,
so choose *Accept Merged* there only once the merge bar says *Finalized*.

### File managers

Use the **Tools** menu, or run `oxidemerge --register-shell`, to compare from Windows Explorer, macOS
Finder, Nautilus, Nemo or Dolphin. On Windows 11, the commands are under **Show more options**. If you
move the program, register it again. See [File manager](docs/user-guide.adoc#file-manager).

## Configuration

**Options** holds the comparison settings, the appearance and the language. They are saved in:

- **Windows:** `%APPDATA%\OxideMerge\config.json`
- **macOS:** `~/Library/Application Support/OxideMerge/config.json`
- **Linux:** `~/.config/OxideMerge/config.json`

You can change where they are kept, and what a folder comparison shows:

- **Portable use:** create an empty `oxidemerge.json` file next to the program. OxideMerge then keeps
  its settings there, but not its recovery journals and exported themes. See
  [Portable and separate configurations](docs/user-guide.adoc#portable-configuration).
- **Separate settings:** set the `OXIDEMERGE_CONFIG_DIR` environment variable to another folder.
- **Filters:** `*.rs;*.toml;!target/` shows Rust and TOML files and hides the `target` folder. WinMerge
  `.flt` files work too. See [Filters](docs/user-guide.adoc#filters).

## Known limitations

Check these before you rely on OxideMerge for them. The user guide has the
[full list](docs/user-guide.adoc#limitations), and [Supported formats](docs/supported-formats.md) the
limits of each file type.

- **Folder changes are not all-or-nothing.** Synchronizations and folder merges change files one at a
  time, so other programs may see some files already changed. They run when you start them and do not
  watch for changes.
- **Documents are compared as the text read from them,** not as pages: layout, fonts, formulas and
  charts are left out, and the comparison is read-only. The order of columns and tables in a PDF can be
  wrong, a scan needs OCR first, and `.doc`, `.xls` and `.ppt` files need a
  [converter that you install](docs/user-guide.adoc#unpackers).
- **Web pages** are compared without running their scripts and without signing in.
- **The text panes are for reviewing and merging,** not a full editor, and the one-column view cannot be
  edited. JSON and XML files are read-only while they are formatted automatically.
- **Archives:** RAR archives and signed packages are read-only, and archives split into parts are not
  supported.
- **Version control:** *Compare with revision* does not cover Perforce, and OxideMerge cannot answer a
  sign-in question of Subversion or Perforce: sign in with `svn` or `p4` first.
- **WinMerge** project and filter files work; its plugins do not.
- **Linux:** the AppImage needs glibc 2.28 or newer.
- **Translations** were made with machine help and not reviewed by native speakers.

## Documentation and help

- [User guide](docs/user-guide.adoc) ([Traditional Chinese](docs/user-guide.zh-TW.adoc)): every view and
  option, keyboard shortcuts and [troubleshooting](docs/user-guide.adoc#troubleshooting).
- The user guide as PDF files, for the latest version on `main`:
  [English](docs/dist/oxidemerge-user-guide.pdf) and
  [Traditional Chinese](docs/dist/oxidemerge-user-guide.zh-TW.pdf). Each release also has the guides
  for that version.
- [Supported formats](docs/supported-formats.md): which file types are compared how, which can be edited
  and saved, and their limits.
- [Analysis guide](docs/analysis-guide.md): the rules of the analysis tools, and what merge checks and
  folder-merge recovery do and do not guarantee.
- [Feature comparison](docs/OxideMerge_Feature_Comparison.md): OxideMerge's features next to those
  documented for other products.
- [Benchmarks](docs/benchmarks.md): performance results and how to measure them.
- [Changelog](CHANGELOG.md): the changes in each version.

In the program, press **F1** or the **?** button for **Help & Shortcuts**.

## Development

To build OxideMerge, install a Rust toolchain with [rustup](https://rustup.rs/). Linux also needs a C
and C++ compiler, and Windows and Linux need Perl. Then run these commands in the repository folder:

```sh
cargo build --release --locked
cargo test --locked
```

The program is `target/release/oxidemerge` (`oxidemerge.exe` on Windows). Run `make demo` to open a
sample folder comparison. The [development guide](docs/development.md) has the requirements, Make
targets, tests and release steps.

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
