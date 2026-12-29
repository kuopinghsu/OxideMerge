# OxideMerge development guide

English | [繁體中文](development.zh-TW.md)

This guide is for people who build, test or release OxideMerge. To install and use the program, see
the [README](../README.md) and the [user guide](user-guide.adoc).

## Contents

- [Build from source](#build-from-source)
- [Make targets](#make-targets)
- [How outcomes are named](#how-outcomes-are-named)
- [Testing](#testing)
- [Continuous integration](#continuous-integration)
- [Documentation](#documentation)
- [Releases](#releases)

## Build from source

You need a Rust toolchain from [rustup](https://rustup.rs/). On Linux, you also need a C and C++
compiler (`gcc` and `g++`, or `gcc-c++` on Fedora and its relatives): the UnRAR library that reads
RAR archives is written in C++. OxideMerge loads the X11, Wayland, keyboard and OpenGL libraries
when it starts, so you do not need their development packages to build it.

The SFTP support builds OpenSSL from source, which needs Perl:

- **Windows:** install [Strawberry Perl](https://strawberryperl.com/), for example with
  `winget install StrawberryPerl.StrawberryPerl`, and open a new terminal. To use a Perl that is not
  on `PATH`, set `OPENSSL_SRC_PERL` to its `perl.exe`. The Perl that comes with Git for Windows does
  not work.
- **Linux:** `perl` with its `IPC::Cmd` module (`perl-IPC-Cmd` on Fedora).
- **macOS:** the Perl that comes with the system is enough.

Run these commands in the repository folder:

```sh
cargo build --release --locked
cargo test --locked
```

The program is `target/release/oxidemerge` on macOS and Linux, and `target/release/oxidemerge.exe`
on Windows. To open the sample folder comparison, run `make demo`.

### Version information

**About** and `--version` show which build you are running:

- A development build shows its short Git revision. If tracked files have changes that are not
  committed, `-dirty` follows the revision.
- A clean optimized build of a `vVERSION` tag shows its build date in UTC. To get the same date in
  every build (a reproducible build), set `SOURCE_DATE_EPOCH`.
- Without Git information, the build uses `GITHUB_SHA` if it is valid. Otherwise it shows `unknown`.

## Make targets

The [Makefile](../Makefile) has short commands for common tasks. It requires GNU Make. Run
`make help` to list all targets.

### Build and run

| Command | What it does |
| --- | --- |
| `make` or `make release` | Builds an optimized program into `target/release/oxidemerge`. A later build reuses the previous compile instead of optimizing the whole program again. |
| `make opt-size` | Builds the program tuned for size, as CI packages it (the `release-size` profile: `opt-level = "s"`, fat LTO, one codegen unit), into `target/release-size/`. It takes much longer. |
| `make build` | Builds a debug program. |
| `make run ARGS="a.txt b.txt"`, `make run-release ARGS="a.txt b.txt"` | Runs the debug or the release build with the given paths. |
| `make demo`, `make demo-text`, `make demo-3way`, `make demo-3way-merge`, `make demo-3way-folder`, `make demo-conflict` | Opens sample comparisons. |
| `make demo-web`, `make demo-web-text`, `make demo-web-headings`, `make demo-web-tables` | Opens sample web page comparisons. The last three show the *Formatted* mode. |
| `make install`, `make uninstall` | Installs the program into Cargo's program folder (`~/.cargo/bin` by default), or removes it. |
| `make shell-register`, `make shell-unregister` | Installs the program and registers the file manager integration, or removes the file manager entries. |
| `make languages` | Lists the available interface languages. |
| `make clean` | Removes build output and local packages. |

[samples/README.md](../samples/README.md) lists every sample and the feature that it shows. For the
web page samples, see [samples/web/README.md](../samples/web/README.md).

### Check the code

| Command | What it does |
| --- | --- |
| `make fmt-check` | Checks the Rust code format. `make fmt` fixes the format. |
| `make check` | Type-checks all targets in the current build configuration. |
| `make lint` | Runs Clippy and treats warnings as errors. |
| `make test` | Runs the unit, interface and command-line tests. |
| `make docs-check` | Runs only the tests that read the documents: structure, local links, anchors and pictures, versions, JSON examples, options. See [Document checks](#document-checks). |
| `make docs-html` | Renders both user guides as HTML pages to look at, and fails on an Asciidoctor warning. |
| `make docs-links` | Fetches the other sites that the documents link to. Run it by hand, before a release. |
| `make deny` | Runs the CI dependency check: licenses, bans, sources and advisories (`cargo deny check`). It first refreshes Cargo's copy of the crates.io index, as cargo-deny finds yanked versions there and never refreshes it. |
| `make release-check` | Runs the check CI makes before it packages a tag: the tag names the version in `Cargo.toml`, `CHANGELOG.md` has notes and a release date for it, and the documents no longer call it unreleased. |
| `make ci` | Runs `check`, `lint`, `test` and `deny`, and `release-check` when `HEAD` carries the tag of the version in `Cargo.toml`. |
| `make gui-smoke` | Builds a release, opens real windows and checks their comparison results. |
| `make docker-test` | Runs the Linux checks in a Docker container, with real test servers. See [Docker test environment](#docker-test-environment). |
| `make check-platforms` | Type-checks the Windows, macOS and Linux targets that the Makefile lists. First install their standard libraries with `rustup target add`. |

### Build packages

| Command | What it does |
| --- | --- |
| `make dist` | Builds with `make opt-size` and creates a package in `dist/`: a ZIP file on Windows, or a TAR.GZ file on macOS and Linux. |
| `make appimage` | Creates a Linux AppImage for this computer's processor (x86_64 or aarch64). Where Docker answers (always on Windows and macOS, and on Linux and WSL when `docker info` succeeds; when it does not, the build says so and runs on the host), it builds in an AlmaLinux 8 container with glibc 2.28, as CI does, so the AppImage runs on RHEL 8. `make appimage-native` (or `APPIMAGE_DOCKER=0`) builds on the Linux host instead: that needs the X11, Wayland and keyboard libraries, and the AppImage needs the host's glibc or newer. Both download `appimagetool`. |
| `make user-guide` | Creates the English and Traditional Chinese PDF guides in `dist/`. |
| `make user-guide-pdf` | Creates the same guides in `docs/dist/`, as `oxidemerge-user-guide.pdf` and `oxidemerge-user-guide.zh-TW.pdf`. These files are committed, and each build replaces them. |

After you change a user guide or its images, run `make user-guide-pdf` and commit the PDF files
with the change, so that `docs/dist/` always has the latest guides.

On Windows and macOS, both targets run in Docker: start Docker Desktop (on Windows, in Linux
container mode) and run either target with GNU Make. The targets build a reusable image with the
same Asciidoctor versions as CI and write the PDFs back into the checkout.

On Linux, both targets run `scripts/build-user-guide.sh` directly. Running this script directly
on Linux or macOS requires Asciidoctor PDF, `curl`, `shasum`, Python 3 with `fontTools`, fontconfig
and the DejaVu Sans font. The script downloads the Noto Sans CJK fonts that it needs. The Docker
targets provide these dependencies inside the container.

### The Windows launcher

A release build for Windows opens windows, and PowerShell and the `cmd` prompt do not wait for such a
program. `oxidemerge.com`, from the package `oxidemerge-launcher` in `launcher/`, is a console program
that they find first (`.COM` stands before `.EXE` in `PATHEXT`) and wait for. It starts
`oxidemerge.exe` beside it with the same arguments and ends with its exit code.

Cargo cannot name a program `.com`, so on Windows `make release`, `make opt-size`, `make install` and
`make dist` build `oxidemerge-launcher.exe` and copy it to that name; `cargo build` alone does not. A
debug build has a console and needs no launcher.

- `oxidemerge.exe` reads the arguments, so the launcher needs no change for a new option. Once its
  window is open, it sets the event that the launcher named in `OXIDEMERGE_LAUNCHER`
  (`src/console.rs`), but not for a merge, whose caller reads the exit code.
- The launcher then ends only where the shell would not have waited for `oxidemerge.exe`: PowerShell
  started it, or `cmd` shows this command, not the name of a batch file, at the end of its console's
  title. When in doubt it waits: a batch file or another program may go on to read or delete the files.
- Once its window is open, `oxidemerge.exe` leaves the console, so that neither `Ctrl+C` at the
  prompt nor closing the terminal ends it.

`cargo test -p oxidemerge-launcher` runs the tests, most of them on Windows only. After
`make release`, this runs OxideMerge from PowerShell and `cmd`; CI runs both for the Windows packages:

```powershell
powershell -ExecutionPolicy Bypass -File scripts/launcher-smoke.ps1 target/release
```

## How outcomes are named

Every feature that can end in something other than plain success reports which of seven outcomes it
was. `core::problem::Problem` is that taxonomy, and nothing else should invent a parallel one:

| Outcome | What it means | Where it comes from |
| --- | --- | --- |
| `ambiguous` | Another reading of the input is as likely; the result stands but is to be checked by hand | Repeated items that cannot be told apart: the semantic and Tree views mark such rows themselves |
| `stale` | The input is no longer as it was when the result or the plan was made | A file changed after a synchronization preview |
| `unsupported` | The input or the request is of a kind this feature refuses | A format, version or file type it does not handle; a key column that is missing or repeated; a table past the record limit |
| `read_failure` | Reading failed, or would | No permission; a file another program holds open without sharing it |
| `write_failure` | Writing failed, or would | No permission; no room on the drive |
| `canceled` | The user stopped it | *Stop* or *Cancel* |
| `recovery_needed` | A change was cut short and could not be wholly undone; a recovery journal is kept | A rollback that could not put everything back |

A feature with outcomes of its own maps them onto these rather than replacing them: `Problem::of_io`
for an I/O error (which differs by whether it was reading or writing) and `Problem::of_table` for a
key or table that cannot be used as asked. Add a mapping function beside those rather than a new
enum.

The names reach users two ways. `--sync-apply` and `--sync-recover` put the outcome in their JSON as
`problem`, which is the serialized name in the table above, so scripts can branch on it; this is a
compatibility surface, so do not rename a variant without a release note. `Problem::label()` gives
the translated short name (`problem.*` in `lang/*.json`) for a view that leads with the kind of
problem before the detail of what went wrong. The detail stays the feature's own wording: the
taxonomy says what kind of thing happened, not what happened.

## Testing

`cargo test` checks three areas:

- **Core behavior:** comparing, merging, patches, folders and file operations. Random tests in
  `src/core/regress.rs` also check generated diff, merge and patch cases.
- **Interface behavior:** the tests use the real views without a display. They cover menus, editing,
  dropped files and saved results. When a window test fails, it writes details to
  `target/gui-tests/<test>.txt`. Every window test also fails if a field, list or check box on
  screen has no name for screen readers: use `labelled_by` with the caption beside it, or
  `accessible_name` when there is none. A field's contents, hint or tooltip do not count as a name.
  A check box without a caption is a `widgets::bare_checkbox`, which takes a name.
- **Command-line behavior:** the tests in `tests/cli.rs` run the program and check exit codes,
  reports, patches and error messages.

The tests use their own settings folder, so they do not change your settings. For other test runs
that must not touch your settings, set `OXIDEMERGE_CONFIG_DIR` to a separate folder. Some web tests
start a local HTTP server, so the test system must allow programs to listen on local network ports.

The version-control tests use the real programs: Git, `svn` and `svnadmin` from Subversion, and `hg`
from Mercurial. When Subversion or Mercurial is missing, its tests print that they were skipped and
pass, so install both to run them. The CI workflow does not install Subversion or Mercurial, so
there these tests run only where the runner already has them; the
[Docker test environment](#docker-test-environment) installs both. Perforce is tested with a stand-in
for `p4` everywhere. Where `p4` and `p4d` are installed, on Linux and macOS, more tests run a real server
in a temporary folder, which `p4` starts by itself for each command.

### Saved reports

The semantic, release summary, impact and policy reports of fixed inputs must match the reports in
`tests/fixtures/reports`. Only the capture times may differ. If you change a report on purpose,
update the saved reports with this command, then review their changes:

```sh
OXIDEMERGE_UPDATE_REPORTS=1 cargo test --test cli reports_match
```

### Format checks

This command runs the format checks only:

```sh
cargo test --release --locked format_regression -- --nocapture
```

They check that patches keep the byte order mark (BOM) and line endings, that ignored text changes
stay ignored, and that merging, saving and undoing work with mixed line endings. They also check
that the results work with Git checkout and Git patches, so Git must be installed. Continuous
integration runs these checks on Windows, Linux and macOS as part of the full test suite.

### Translation checks

The `i18n` tests fail the build when a language file in `lang/` lacks a key of `lang/en.json`, has a
key English does not, gives a key twice, drops or adds a `{placeholder}`, names other keys than
English (`Ctrl+V`, `F5`; German *Strg* counts as *Ctrl*), or leaves a warning about deleting,
replacing or losing work in English. They also check that `docs/user-guide.zh-TW.adoc`,
`docs/development.zh-TW.md`, `docs/supported-formats.zh-TW.md` and `README_zh-TW.md` have the same
headings, at the same levels, and the same anchors as their English documents, and that every
`<<anchor>>` in a user guide exists (see [Document checks](#document-checks)). A
window test opens the recovery prompt and the Options dialog in every language on an 800 × 600
window and fails when a button is outside it or covers another.

```sh
cargo test --locked i18n::
```

They cannot tell whether a translation reads naturally; that still needs a native speaker.

### Document checks

`make docs-check` runs only the tests that read the documents, the same ones the CI *Documents*
job runs. They take seconds once the tests are built, and need no network:

- the English and Traditional Chinese pairs keep the same structure (above);
- every local link, picture and `include::` in the READMEs, `CHANGELOG.md`, `SECURITY.md`,
  `samples/README.md` and each Markdown and AsciiDoc file directly in `docs/` leads to a file
  that exists with exactly that letter case, and every `#fragment` to a heading or anchor there
  (GitHub's heading fragments for Markdown, explicit anchors for AsciiDoc). A link to
  `{repo-url}/blob/main/…` or `https://github.com/kuopinghsu/OxideMerge/blob/main/…` is checked as
  the local file it names. An AsciiDoc document defines each anchor once, and has a space or ASCII
  punctuation before an address with a link text: after a full-width character, the page shows the
  address instead of a link;
- both user guides name the version in `Cargo.toml` in `:revnumber:`, and `CHANGELOG.md` has a
  section for it;
- every JSON example is what it shows: a job or rules file that the program reads without error, a
  theme file it imports, or output of `--job` or `--merge-recover` with no key the program does
  not write. An example said to be a file of the samples (`` `samples/…` `` just before it) is that
  file, and the job and rules files in `samples/` are read too;
- every `--` option the documents name is the program's own, or another program's that the test
  lists (Git, Subversion, cargo and others), and both user guides describe each option that
  `--help` shows. Of the changelog, only the section for the version in `Cargo.toml` is read: the
  older sections name options as they were then;
- in the user guides' option tables, each option takes the value `--help` names (`--report
  <FILE>`), a switch takes none, and the description of an option with a default gives it;
- the supported formats pages list exactly the extensions the program goes by, and which have a
  Formatted view or are signed packages; every pair in their *Samples to try* opens as they say; each
  image format saves, and each document takes in comments and notes, as they say. The READMEs, the
  feature comparison and the guides' chapters on file types name no other extension;
- both user guides show the same pictures in the same order, each from its own language's folder;
  every picture in `docs/images/en/` and `docs/images/zh-TW/` is shown, and is one that
  `scripts/doc-screenshots.sh` takes or one of the five taken by hand: three of P4V, `windows.png` and
  `linux.png`;
  each has a caption, a text for screen readers (in quotes when it has a comma, or AsciiDoc takes
  the rest for a width) and one line in `docs/images/pictures.tsv`; both READMEs show the same
  pictures;
- each `samples/…` path that the user guides name exists, and the sections of *Step-by-step
  workflows* name the same samples in both languages. What the steps say that the samples show, such
  as the number of differences, is checked by the tests in `src/ui/guide_workflow_tests.rs` and
  `src/core/folder_sync.rs`, which `cargo test` runs: when a sample changes, change the steps too;
- a README in `samples/` names every sample, or the folder it is in, and the samples compare on the
  command line as `samples/README.md` says;
- every menu path the documents name, such as *View → Word wrap*, is written as the interface of that
  language writes it. The menus of other programs are listed in the test;
- the shortcut tables of both user guides have every key of the program and no other;
- the user guides' script for continuous integration, run with `/bin/sh` and the program the tests
  built, exits with `0`, `1` (with its report) and `2`; on Windows, the one for PowerShell does, in
  Windows PowerShell 5.1;
- the daily CI run picks the document checks for documents alone, pictures alone, the feature
  comparison alone, a rename and a change with code (`scripts/classify-changes.sh`);
- each row of the [feature evidence register](feature-evidence.md) has a known status, names
  source files and tests that exist, and links to its description; a row without a test is marked
  *unverified*; and every row of the feature comparison has its evidence in the register. A row
  marked ᴺ (added in a version not released yet) rests on something unreleased, and every other row
  on something released;
- both feature comparisons rate the same rows alike, for the same versions, with the same notes;
- the README's job example runs as a job.

```sh
make docs-check
```

The script and CI tests run on Linux and macOS only. These tests do not fetch other sites, and
cannot tell whether a picture still shows the program as it is. A failure names the file, the
line and what is wrong: fix the document, or the heading or anchor a link names. When you rename
a heading that something links to, add an explicit anchor rather than breaking the links. When a
document shows another program's option, or a picture that is taken by hand, add it to the list
in the test that names it.

Two more checks are run by hand, before a release:

- `make docs-html` renders both user guides as HTML pages, with their pictures, in
  `target/docs-html/docs/`, and fails on any Asciidoctor warning, such as a broken table or a
  cross reference to no anchor. Open the pages to look at long headings, wide tables and pictures,
  also in a narrow window. It needs `asciidoctor` (`gem install asciidoctor`). The CI *Documents*
  job runs it whenever a document changed.
- `make docs-links` fetches the other sites that the documents link to. Only a page the site says
  does not exist (404 or 410) fails it. An address that times out, is rate limited or refuses
  scripts is listed as not checked: open it in a browser. Links to this repository's own files are
  left to `make docs-check`, as they may not be pushed yet.

### Random tests

When a random test fails, it prints a seed. Use the seed to run the same case again, or run more
cases:

```sh
OXIDEMERGE_TEST_SEED=<seed> cargo test regress
OXIDEMERGE_TEST_CASES=20000 cargo test --release regress
```

### Window tests

To test with real program windows, run `make gui-smoke` or
`scripts/gui-smoke.sh path/to/oxidemerge`. The script checks the start page, two-file text,
three-file merge, folders, identical text, table (CSV), binary, XML and image comparisons (plus
crash recovery on Linux and macOS). Headless coverage of the same primary modes is in
`primary_comparison_modes_open_with_a_clear_outcome` and runs as part of `cargo test` / `make ci`.
On Linux without a display, the script starts Xvfb. If you set
`OXIDEMERGE_SMOKE_REPORT=<file>`, the program writes its tabs and messages to that file after the
comparison, and then closes. These checks, `--ui-test` (including `make ui-baselines`) and
`make update-snapshots` pass `--geometry` so the window opens at the same size and outer
corner every run. A window that opens in a different place each time sits on a different
pixel grid, and the same text is antialiased differently. `--geometry` takes an X11-style
value: `1280x800` sets the inner size, `+100+100` sets the outer corner from the top left,
and `1280x800+100+100` sets both. `-geometry` and `-geometry=WIDTHxHEIGHT+X+Y` are the
same option. Without it, a launch restores the saved position. With it, that size and
corner are used for this run, over the saved placement, and are not stored for the next
launch. `--window-size` may be combined with a position-only value such as `+100+100`;
when both set a size, the program stops. The scripts use `1280x820+100+100`, except UI
baselines, which keep `1280x800+100+100`.

For a single named sample scenario with a fixed theme, locale and window size (developer harness),
use `--ui-test`. It isolates settings under a temporary `OXIDEMERGE_CONFIG_DIR` when unset, copies
scenario fixtures into a private tree under a fixed name (`oxidemerge-ui-fixtures/<scenario>/…`)
with fixed modification times (the repo `samples/` tree is never written), clears mouse hover for
captures, and can save a picture via `--screenshot` (the same path as `OXIDEMERGE_SCREENSHOT`):

```bash
oxidemerge --ui-test --scenario text-compare --theme light \
  --lang en --geometry 1280x800+100+100 --screenshot /tmp/text.png
```

Scenarios: `start`, `text-compare`, `three-way`, `folder`, `identical`, `table`, `binary`, `xml`,
`image`. Extra paths on the command line replace the scenario fixtures and skip that private copy
(so those runs use the paths you pass, including live `samples/` if you point there).

To compare a capture against a per-platform baseline (without opening the GUI):

```bash
oxidemerge --diff-screenshots actual.png tests/fixtures/ui-baselines/macos/text-compare.png
```

`make ui-baselines` runs every scenario (or `ARGS="text-compare folder"`) and compares;  
`make ui-baselines UPDATE=1` writes `tests/fixtures/ui-baselines/<platform>/<scenario>.png`.
Default tolerance is tight (sizes must match; ≤0.2% differing pixels; mean |Δ| ≤ 3). See
`tests/fixtures/ui-baselines/README.md`.

On Linux and macOS the script also checks crash recovery with a real process: it starts the program
with recovery turned on, waits for the first snapshot, ends the program with `kill -9`, and checks
that the next start offers the two files for recovery and keeps the snapshot until the user chooses.

For documentation pictures, `OXIDEMERGE_SCREENSHOT=<file.png>` saves the window as the program draws
it, without a screen grab, once the comparison is done, and then closes. Set
`OXIDEMERGE_SCREENSHOT_COMMAND` to a command's label key, such as `cmd.sync_folders`, to run it
first; `cmd.view_tree`, `cmd.view_semantic`, `cmd.view_table`, `cmd.view_formatted` and
`cmd.view_text` show a text compare in that view. Use `OXIDEMERGE_CONFIG_DIR` with a
`config.json` that sets `language` to take a picture in another language, and `"theme": "Light"`
for the light pictures of the guide, whatever the system's appearance. Hand-run examples that open
live `samples/` paths (as below) are fine for a one-off picture; they are not mtime-stamped the way
`make update-snapshots` and `--ui-test` are. For example:

```bash
OXIDEMERGE_CONFIG_DIR=/tmp/shots OXIDEMERGE_SCREENSHOT=xml-tree.png \
  OXIDEMERGE_SCREENSHOT_COMMAND=cmd.view_tree \
  target/release/oxidemerge --geometry 1280x820+100+100 \
  samples/xml/catalog-left.xml samples/xml/catalog-right.xml
```

`OXIDEMERGE_SCREENSHOT_COMMAND` can also hold several steps separated by `;`, run in order, each
once the window has settled after the one before:

- a command's label key, as above;
- `click:<name>`: a click on the topmost enabled control of that name, found in the
  accessibility tree. The name is a label key, such as `drawer.toggle` or `btn.edit`, read in the
  window's language, or the words themselves. A widget whose name only starts with or contains
  them is clicked when none has exactly that name, as a tree row named `<cat:catalog>`;
- `right-click:<name>`: the same with the secondary button, which opens a context menu, such as
  `right-click:col.changes` on the *Changes* heading;
- `select:<path>`: the file or folder at that path, relative to the compared folders, made the
  folder compare's current item if it passes the active filters;
- `type:<text>`: the words typed into the field a click went into;
- `key:<name>`: a key pressed, named as egui names keys, such as `Escape` or `Enter`;
- `hover:<name>`: the pointer rested on the topmost control or text of that name, named as for
  `click:`, until the picture is taken, so that its tooltip is in the picture, or a menu item's
  submenu opens. Text that takes no clicks, such as a value of the *Changes* column, counts. A
  later `click:` moves the pointer.

A step that cannot be done within about two seconds ends the program without a picture and
lists the names the window shows. For example, the review workspace of a folder compare, and the
tooltip of a value in the *Changes* column:

```bash
OXIDEMERGE_SCREENSHOT=review.png \
  OXIDEMERGE_SCREENSHOT_COMMAND='select:src/main.rs;click:drawer.toggle' \
  target/release/oxidemerge --geometry 1280x820+100+100 samples/left samples/right

OXIDEMERGE_SCREENSHOT=changes-tooltip.png \
  OXIDEMERGE_SCREENSHOT_COMMAND='select:src/main.rs;hover:50%' \
  target/release/oxidemerge --geometry 1280x820+100+100 samples/left samples/right
```

Run `make update-snapshots` from the repository root on macOS, Linux, or on Windows (Git Bash, or
PowerShell or cmd, where `bash` is often WSL) with GNU Make installed. It builds the release binary
and refreshes the English and Traditional Chinese user guide screenshots. As with `--ui-test`, the
script copies `samples/` into a folder with a fixed name (`/tmp/oxidemerge-doc`, or
`oxidemerge-doc` in Windows' `Public` folder, separate from the ui-test tree) with stamped mtimes,
clears hover (except where a `hover:` step rests the pointer), and uses `--geometry`, so
consecutive runs match aside from normal OS font/GPU variance. The pictures show the paths of that
folder, which name neither the user nor a home folder. A recipe with `GEOMETRY=none` leaves
`--geometry` out: the four files of `p4 resolve` are taken for a merge only when they come alone.
English captures that also appear in the top-level `images/` folder
(the README screenshots) are copied there too. Run `make update-snapshots ARGS="start text"` to
refresh selected images in both languages. The command validates the requested names before
capturing and replaces the guide images after all requested captures succeed.

Both languages are taken at the same time, and all pictures take about a minute on a Mac. While a
picture is taken the program behaves as if its window had the keyboard and ignores keys from the
system, so you can keep working, but leave the windows in view: macOS does not draw a covered one.
A capture that does not finish is tried once more. A window that shows an error message gives no
picture: the program prints the message and ends with 2. The PNG files are packed without losing a
pixel.

`docs/images/pictures.tsv` has one line for each picture: the program and system it was taken with,
the day, and what was compared (the steps are in the script). A picture that comes out the same
keeps its line. Update the lines of the pictures taken by hand yourself. A build with uncommitted changes is
recorded as `-dirty`, so take the pictures of a release from its commit when you want the exact
source.

On Linux without a
display, the script starts Xvfb (install `xvfb` or `xorg-x11-server-Xvfb`) and uses Mesa software
rendering. On Windows without GNU Make, run `cargo build --release`, then
`bash scripts/doc-screenshots.sh target/release/oxidemerge.exe`. From WSL that command runs the
Windows build: the script shares `OXIDEMERGE_SCREENSHOT` and the other capture settings through
`WSLENV` and uses a Windows path, so the window takes the picture and closes. A capture that does
not finish within about two minutes is ended with `taskkill` on Windows (Git Bash cannot `SIGKILL`
a native `.exe`; WSL's process id is not a Win32 pid either) and with `kill -KILL` elsewhere; the
program also ends itself after a wall-clock deadline if the window close is ignored. The three P4V
pictures are taken by hand in Perforce. `windows.png` is taken by hand on Windows, and `linux.png` on
Ubuntu with GNOME and Wayland, in each language, because the script's pictures leave out the title
bar: use `--geometry 1280x820+100+60`, the light theme and `samples/left/src/main.rs` with
`samples/right/src/main.rs`, and scale the picture to 1600 pixels wide.

Before a release, also look at the main views and dialogs in the narrowest window (640 × 400) and
with fonts at 1.5×, in German or another language with long words: no button may be cut off and no
text may cover another. Set `ui_font` and `code_font` in the `config.json` of an
`OXIDEMERGE_CONFIG_DIR` and pass `--geometry 640x400+100+100` to a direct capture.

OxideMerge saves guide screenshots at 1600 pixels wide while preserving their aspect ratio.
Direct captures with `OXIDEMERGE_SCREENSHOT` use the window's rendered size unless
`OXIDEMERGE_SCREENSHOT_WIDTH` is set.

On macOS the window buttons (close, minimize, zoom) are drawn by the system, not by the program, so
they are drawn into the picture's empty top-left corner as it is saved. For pictures taken before
that, `cargo test --bin oxidemerge window_buttons_for_doc_pictures -- --ignored` adds them to the
full-window pictures in `docs/images` and `images`, leaving any that have them already.

On Windows and Linux the window's title bar, with the app's icon and name, is the system's and is
not in the picture either, so while a picture is taken the menu bar starts with the compact logo
that macOS shows there, and pictures from all three systems name the app the same way. As on
macOS, a window too narrow for every command leaves the logo out.

To see where time goes, build with `PERF_LOG=1` (`make release PERF_LOG=1`, `make opt-size PERF_LOG=1`,
or `make appimage PERF_LOG=1`) and set `OXIDEMERGE_PERF_LOG=1` (stderr) or
`OXIDEMERGE_PERF_LOG=/path/to/file` (append). The log is left out of the program unless `PERF_LOG=1`
was set for that build. `0` / `false` / `no` also stay off at run time. About once a second the program
writes `perf frame_ms avg=… min=… max=… p50=… p95=… p99=… fps=… n=…` and, for each kind of work,
`perf section=… avg_ms=… max_ms=… n=… bytes=…`. Anything that takes 20ms or more is also written
on its own line, `perf op=… ms=… bytes=… mib_s=…`, with the fields that explain it. A line with
`total=1` is a whole step. The section summary and the other lines are the parts of those steps,
and those are the ones to add. A merge of a file on a remote server logs the connection
(`remote.connect`, `total=1`: TCP, handshake, sign-in, SFTP, or a reused connection), the download
(`open_ms`, `read_ms`, `write_ms`, `reads`), the diff and the merge (`lines`, `rows`, `merged`,
`conflicts`), the local save (`encode_ms`), and the upload (`remote.upload`, `total=1`: `send_ms`,
`read_ms`, `fsync`, `verify`, `rename`). `read_ms` against `send_ms`, or a long `verify`, says
whether the wait is the link, the local disk, or the server reading the file back. `remote.connect.tcp`
is the direct connection or the channel a jump host opens, and a jump host's own sign-in is its own
lines. A compare of files already on this machine logs `compare.open` (`total=1`, `panes`, `lines`,
`rows`) when the open takes 20ms or more.
A step of 20ms or more is its own line: `diff.prepare`, `diff.intern`, `diff.anchors`,
`diff.align` (`anchors`), `diff.moved`, then `compare.formats`, `compare.columns`,
`compare.table`, `compare.layout`, and `compare.prettify`. `diff.compute` (`total=1`) is those diff
steps together, and `diff.rediff` (`total=1`) is the compute plus the work after it. Auto-merge logs
`merge.auto` (`total=1`) for the command, `merge.missing` for finding the changes the result lacks, and
`merge.apply` (`blocks`) for writing them. A folder compare logs `folder.compare` (`total=1`,
`roots`, `items`) for the scan, and `folder.compare.file` (`total=1`, `path`, `method`, `bytes`)
for each file that takes 20ms or more. Those file lines overlap when several workers run. A folder
merge logs `folder.merge` (`total=1`, `steps`, `done`). A frame's time spans every egui layout pass
in that visual frame. Switching away from a tab drops recomputable layout, inline/highlight,
texture and mark caches on the inactive tab so large multi-tab sessions stay lighter; documents,
diffs, undo and navigation state stay. Tools → Comparison diagnostics explains raw bytes,
encodings, line endings, effective rules and ignored vs effective differences for a text
compare, with optional Table/Tree/source rows (`src/core/diagnostics.rs`; see the user guide
section *Comparison diagnostics*). Tools → Operation History lists unfinished sync journals and
abandoned session snapshots (`src/core/operation_history.rs`). See `src/perf_monitor.rs`.

### Docker test environment

To check Linux from any computer with Docker, including a Mac, run `scripts/docker-test.sh` (or
`make docker-test`). [docker/Dockerfile](../docker/Dockerfile) defines the container. It runs
Clippy (`-D warnings`), the full test suite, a release build, and the command-line and window checks
on Xvfb, building the tests for **release** as continuous integration does. That is not the same as
`make test` on a host desktop: `make test` is a **debug** build and does not run Clippy, and a Plasma
or GNOME session can use different fonts, DPI and scaling than the container's Debian Bookworm +
Noto + Xvfb setup, so layout-sensitive GUI tests can fail on one and pass on the other. The tests
run as an ordinary user. The container also starts real servers
([docker/servers.sh](../docker/servers.sh)), has Subversion and Mercurial installed, and runs the
tests that a normal `cargo test` run skips:

- OpenSSH: sign-in with keys, passphrases, host certificates, jump hosts and a `ProxyCommand`, and
  keyboard-interactive sign-in through PAM.
- vsftpd and ProFTPD: FTP, explicit and implicit FTPS, active mode, and a client certificate.
- Dante and tinyproxy: SFTP, FTP and FTPS through SOCKS5 and HTTP CONNECT proxies, with and without
  sign-in.
- Subversion and Mercurial: comparing real working copies with their revisions.

Cargo runs offline. It uses the crates already downloaded to `~/.cargo/registry`, so on a new
computer, run `cargo fetch --locked` first. Building the container the first time needs the network.
Build output stays in Docker volumes (`oxidemerge-test-*`), so later runs are faster. Each check
writes its log to `out/docker/linux`. If Docker has little memory, set `CARGO_BUILD_JOBS` to a small
number.

### Benchmarks

Benchmarks are not part of `cargo test`. Run `make bench` (package `release-size` profile) or
`make bench-quick` (`--release`), or see [Benchmarks](benchmarks.md) for the method, variables and
reference results. Output lands in `target/bench/`. `SAVE=path` writes a baseline, including the
machine, commit and run; `BASELINE=path` compares with one and does not change that file.
The table in `target/bench/results.md` has the medians, and the list under it what each run
reported. Text-view workloads include an idle-CPU sample after the timed stages, and the
folder-merge and merge-verify workloads write and flush files, so they also measure the drive.

## Continuous integration

The [CI workflow](../.github/workflows/ci.yml) does not run for each push or pull request. It
checks `main` once a day, and runs every check for release tags and when started by hand.

| Event | What runs |
| --- | --- |
| Daily on `main`, at 17:00 Taipei time (09:00 UTC) | The checks that the changes since the last daily run that passed can affect (see the next table), and the dependency checks. |
| Push of a release tag | Clippy, the full test suite, release builds, and command-line and window checks on Windows x64 and Arm64, Linux x64 and Arm64, and macOS, plus all packages and their checks. Then the release is published. |
| Manual run | The same checks as a release tag, on the branch you choose. With `packages` on (the default), it also builds and checks all packages, and publishes nothing. Turn on `stress_cases` or `benchmarks` for more random test cases or benchmarks. |

Pull requests are not checked automatically. To check a branch, start a run by hand from the
Actions tab, or with the GitHub CLI:

```sh
gh workflow run ci.yml --ref <branch>
```

The daily run compares `main` with the commit of the last daily run that passed. A day that fails is
checked again the next day, together with the commits after it. The `changes` job sorts the changed
files with `scripts/classify-changes.sh`, whose cases a document test checks:

| Changed files | What runs |
| --- | --- |
| Code: `src/`, `tests/`, `lang/`, `samples/`, `assets/`, `images/`, `build.rs`, `build_info.rs`, `Cargo.toml`, `Cargo.lock`, `scripts/gui-smoke.sh`, and any file that is not listed in the last row | Clippy, the full test suite, a release build, and the command-line and window checks on Linux x64. |
| `README.md`, `README_zh-TW.md`, `CHANGELOG.md`, `SECURITY.md`, `samples/README.md`, files in `docs/` other than `docs/dist/` and `docs/pdf/` (pictures too), `scripts/doc-screenshots.sh` or `scripts/docs-html.sh` | The HTML render of the user guides, and the tests that read the documents ([Document checks](#document-checks)); with code too, the Linux job runs those tests with the others. |
| `.github/workflows/ci.yml`, `scripts/classify-changes.sh` | Both of the above. |
| `docs/dist/` and `docs/pdf/` (the PDFs and their theme), `LICENSE`, `Makefile`, `docker/`, other files in `scripts/` and `.github/`, `samples/web/README.md` and the READMEs in `tests/fixtures/` | Nothing besides the dependency checks. |

Without new commits, only the dependency checks run. When the changed files cannot be listed (no
daily run has passed yet, a force push removed that run's commit, or 300 files or more changed),
every check of the daily run runs.

Some more details:

- The Windows and Linux window checks use Mesa's software renderer. Linux also uses Xvfb.
- When a test fails, its output is kept in a `test-output-*` file of the workflow run.
- A separate `cargo deny` job checks the dependencies. A new advisory only warns in a manual run,
  and fails a release tag or the daily run. `make deny` runs the same check. See [SECURITY.md](../SECURITY.md).
- The extra random tests and benchmarks are optional. Releases do not depend on them.

### Packages

Release tags and manual runs with `packages` build and check these packages:

- **Windows x64 and Arm64:** portable ZIPs and Inno Setup installers with `oxidemerge.exe`,
  `oxidemerge.com` ([the launcher](#the-windows-launcher)), `LICENSE` and the theme files of
  `assets/themes` in a `themes` folder. CI checks both programs' processor architecture and runs
  them. It also checks the installed files, desktop shortcut, and uninstall for each install scope.
- **Linux x64 and Arm64:** TAR.GZ packages built on Ubuntu 22.04. The program is started, and the
  check confirms that it does not change the settings.
- **Linux AppImage:** packages built on AlmaLinux 8 with glibc 2.28. They include the X11 extension,
  Wayland cursor and keyboard libraries and use them when the system does not have them;
  `libxkbcommon` and `libxkbcommon-x11` are used together, both from the system or both bundled.
  Following AppImage's excludelist, they leave out glibc, libstdc++ and the base X11 and Wayland
  client libraries (`libX11`, `libX11-xcb`, `libxcb`, `libwayland-client`), which every system with
  a display has. Each carries AppStream metadata (`assets/oxidemerge.appdata.xml`) for software
  centres and AppImageHub; when the window cannot open because the system lacks the base libraries,
  OxideMerge names the packages to install (AppRun tells it which are missing). Both processor types
  are checked on Ubuntu 22.04, AlmaLinux 8 and AlmaLinux 8.4: first, without the base libraries,
  that the window start names the packages to install and the command line does not; then library
  loading and command-line behavior with only those base libraries installed, then window start with
  Xvfb and Mesa added. On Ubuntu, the window start is checked again with the system's `libxkbcommon`
  but not `libxkbcommon-x11`, and the desktop file and AppStream metadata are validated. AlmaLinux
  8.4, from its vault, has Mesa 20.3, so the window start there checks the glutin patch below with
  the software renderer; the job fails if its Mesa is 21 or newer. Each AppImage carries update
  information for GitHub releases, and its `.AppImage.zsync` file is published beside it, so
  AppImageUpdate can update it; the test checks both. A release follows `latest`, the release GitHub
  marks as latest; the release job marks a release as latest only when it is the highest stable
  version (`scripts/release-latest.sh`, whose cases `scripts/release-latest.sh --test` checks), so a
  patch for an older line never moves users down. After publishing, each release job sets the mark
  again to the highest stable version, so two release jobs at the same time end with it right; this
  also replaces a mark set by hand on GitHub. If that step still fails after its retries, set the
  mark by hand, with the repository and the highest stable tag:

  ```sh
  repo=kuopinghsu/OxideMerge tag=v0.9.14
  id=$(gh api "repos/$repo/releases/tags/$tag" --jq .id)
  gh api -X PATCH "repos/$repo/releases/$id" -f make_latest=true
  ```

  A prerelease or untagged build, whose version has a `-`, follows `latest-all`, the most
  recently published release, stable or prerelease. It moves to the next prerelease or to the
  stable release, whichever comes out first, but also to a patch for an older line published
  after it.
  `scripts/package-appimage.sh` names the repository in `GITHUB_REPOSITORY`
  (`kuopinghsu/OxideMerge` outside CI), `UPDATE_INFORMATION` replaces the information, and an
  empty `UPDATE_INFORMATION` leaves it out.
- **macOS:** a universal app in a DMG package, signed by `scripts/macos-sign.sh`: ad hoc without
  signing secrets, or with a Developer ID, notarized and stapled when all five `MACOS_*` secrets are
  set (see [macOS signing](macos-signing.md)). Both Apple silicon and Intel code are checked. The
  Intel program is tested with Rosetta. `scripts/macos-install-check.sh` then installs the app from
  the DMG as a download would arrive (into an Applications folder of its own, with the quarantine
  flag), checks Gatekeeper's verdict (rejected when ad hoc, accepted as notarized with a Developer
  ID), clears the flag as the README says, runs the program, and removes it again, checking that it
  left nothing behind. Where Gatekeeper is turned off it only warns; in CI it turns Gatekeeper on
  first and fails if it cannot (`INSTALL_CHECK_GATEKEEPER=require`).
- **Documentation:** the English and Traditional Chinese PDF guides. The build fails if a font is
  missing characters.

The Windows and Linux Arm64 packages are built and tested on Arm computers, not emulated.

Before publishing, the release job checks each downloaded package with `scripts/check-release.sh`:
archives must list and decompress, the AppImage and DMG must carry their format marks, each
`.zsync` file must point to the AppImage beside it and give its size and SHA-1, and the PDFs must
be whole. It then publishes `SHA256SUMS` with the packages.

### Patch glutin for Mesa before 21

On Mesa older than 21 (RHEL 8.4) with the software renderer, glutin's call to `glXSwapIntervalEXT`
reaches a function the renderer does not have, and the window crashes as it opens. glutin's `master`
branch still had the problem in November 2026. The repository does not keep a copy of glutin: the
AppImage job runs `scripts/patch-glutin.sh` before it builds, and the script applies
`scripts/patches/glutin-<version>-mesa-swap-interval.patch` to the glutin that Cargo has downloaded.

- The patch changes `set_swap_interval` in `src/api/glx/surface.rs`. When `GLX_MESA_swap_control` is
  listed, which only Mesa does, glutin uses only `glXSwapIntervalMESA`. Mesa returns an error from
  it where the driver cannot set the interval; eframe logs a warning and the window opens without
  vsync. Other drivers, such as NVIDIA's, still use `glXSwapIntervalEXT`.
- The script patches `$CARGO_HOME/registry/src`, so `Cargo.toml` and `Cargo.lock` stay as committed
  and a tagged build still gets its release label. That copy is shared by every project built with
  the same `CARGO_HOME`: run the script only in CI and in the AppImage container, which has a
  registry volume of its own. `make appimage` runs it there whenever it builds in Docker.
- Cargo does not rebuild a downloaded crate whose files change, so the script also removes glutin's
  build output for `PROFILE` (default `release-size`). Running it again does nothing more.
- The TAR.GZ packages are not patched. They need a newer glibc than RHEL 8 has, so they do not run
  there. A program built with plain `cargo build` is not patched either.
- Where the swap interval cannot be set, the window has no vsync. With OpenGL drawn in software
  (`GL_RENDERER` llvmpipe, softpipe or swrast), OxideMerge keeps its frames one 60 Hz frame apart,
  and frames no input asks for, such as a spinner's, one 30 Hz frame apart, so an animation does
  not draw as fast as the processor allows. It also turns
  off animations there, as the Reduce motion option does, without changing that option: each frame
  is a whole window drawn by the processor, and over a remote desktop also sent across the network,
  so a jump to a difference far away, which scrolls over a dozen frames, could take seconds.
- On an X11 display sent across the network, as `ssh -X` and `ssh -Y` set it up (a `DISPLAY` that
  names a host, such as `localhost:10.0`, and no `WAYLAND_DISPLAY`; under `sudo` too, which drops
  `SSH_CONNECTION`; in WSL only in an SSH session, as an X server on Windows such as VcXsrv is
  named by its address), frames are kept a tenth of a second apart and animations are off. Frames
  no input asks for, such as a spinner's or a check on work in progress, are a quarter of a second
  apart; a frame that answers input waits only for the last such frame, so a key pressed while a
  spinner's frame waits is drawn right after it. Each frame is the whole window, megabytes of pixels with OpenGL drawn in software, so a
  key's press, its release and the change of the modifiers then share a frame. `ssh -C` (or
  `Compression yes`) helps a lot: the mostly flat colors of a frame compress well. Comparing the files over SFTP from OxideMerge
  on the user's own computer, or a remote desktop such as NoMachine, X2Go or VNC, is much faster.

When `Cargo.lock` moves to another glutin version, the script stops with "No patch for glutin
<version>", and when the patch no longer applies, with "does not apply". To make the patch for a
new version:

1. Unpack that version outside the repository and keep a copy of the file:

   ```sh
   cargo fetch --locked
   mkdir -p /tmp/glutin && cd /tmp/glutin
   cp -r ~/.cargo/registry/src/index.crates.io-*/glutin-<version> a
   cp -r a b
   ```

2. In `b/src/api/glx/surface.rs`, make the change described above: in `set_swap_interval`, put this
   block before the `GLX_EXT_swap_control` one, and remove the old `GLX_MESA_swap_control` block
   after it:

   ```rust
   if self.display.inner.client_extensions.contains("GLX_MESA_swap_control") {
       unsafe {
           applied = extra.SwapIntervalMESA(interval as _) != glx::BAD_CONTEXT as _;
       }
       return if applied { Ok(()) } else { Err(ErrorKind::BadContext.into()) };
   }
   ```

3. Write the patch with paths that start at the crate, and remove the old one:

   ```sh
   diff -u a/src/api/glx/surface.rs b/src/api/glx/surface.rs |
       sed '1,2s/\t.*//' > <repository>/scripts/patches/glutin-<version>-mesa-swap-interval.patch
   ```

4. Check it with the window on Mesa 20.3, or on RHEL 8.4 itself, with the software renderer forced.
   Unpatched, the window ends in a segmentation fault as it opens; patched, it opens:

   ```sh
   WAYLAND_DISPLAY= LIBGL_ALWAYS_SOFTWARE=1 GALLIUM_DRIVER=llvmpipe ./oxidemerge-*.AppImage
   ```

If glutin fixes the problem itself, remove the patch, the script and the step that runs it in
`.github/workflows/ci.yml` and `docker/appimage.Dockerfile`.

### Patched title bar library

GNOME gives a Wayland window no title bar, so winit draws one with the crate sctk-adwaita. The
original writes the title with GNOME's title font alone: Chinese, Japanese and Korean names, and the
`↔` between names on Ubuntu, show as empty boxes. `vendor/sctk-adwaita` is a copy of version 0.10.1
that asks Fontconfig's `fc-match` for a font for each character the title font lacks.
`[patch.crates-io]` in `Cargo.toml` puts it in every build, so all packages have it.

- The crate's own `crossfont` feature shows these names too, but links Fontconfig: without that
  library not even the command line starts, which the packages must do (see
  [Packages](#packages)).
- The change is in `src/title/ab_glyph_renderer.rs`. `src/lib.rs` turns off the copy's warnings, which
  every Linux build would show, as Cargo hides only those of downloaded crates. The copy leaves out
  the crate's examples and change log and has a README of its own. To see every difference from the
  original:

  ```sh
  mkdir -p /tmp/sctk && cd /tmp/sctk
  curl -fsSL https://static.crates.io/crates/sctk-adwaita/sctk-adwaita-0.10.1.crate | tar -xz
  diff -ru sctk-adwaita-0.10.1 <repository>/vendor/sctk-adwaita
  ```

- Later versions of the crate can find other fonts themselves (`cosmic-text`, since 0.11.1), but winit
  0.30 uses 0.10. When winit moves to one of them, Cargo stops using the copy without an error, and
  the test `the_title_bar_is_drawn_by_the_patched_library` fails. Then turn on the crate's own way and
  remove `vendor/sctk-adwaita`, `[patch.crates-io]` and the test, or bring the change to that version.
- After a change here, look at the title bar on GNOME with Wayland, with Chinese, Japanese and Korean
  file names, in the light and dark themes, at 100% and 200%. No test draws it.

## Documentation

### Which document says what

Each fact has one document that owns it. The others give a short summary and link there, so
that a change is made in one place.

| Document | Owns |
|---|---|
| `docs/user-guide.adoc`, `docs/user-guide.zh-TW.adoc` | How to use every view, menu command and option; exit codes; integration with version control systems; known limitations |
| `docs/supported-formats.md`, `docs/supported-formats.zh-TW.md` | Which file types are compared how, which can be edited and saved, and their limits |
| `docs/analysis-guide.md` | The exact rules and limits of the analysis tools, merge checks and folder-merge recovery |
| `docs/OxideMerge_Feature_Comparison.md`, `docs/OxideMerge_Feature_Comparison.zh-TW.md` | Ratings against other products; the English page also has the dated evidence for each change and the sources |
| `docs/benchmarks.md` | Measured performance, with the machine, build and method of each run |
| `CHANGELOG.md` | What changed in each version, and what is not released yet |
| `README.md`, `README_zh-TW.md` | A short overview with links; no detail found nowhere else |
| `docs/development.md`, `docs/development.zh-TW.md` | Building, testing, continuous integration and releases |
| `SECURITY.md` | Trusted external programs, credentials and how to report a vulnerability |
| `docs/terminology.md` | The English and Traditional Chinese terms used around interface labels |
| `docs/feature-evidence.md` | For each capability the README or the feature comparison names: whether it is released, the code and tests behind it, the section that describes it, and open documentation issues |

### When a feature changes

In the same change as the code:

1. Add the entry under `Unreleased` in `CHANGELOG.md`.
2. Update the user guide chapter that owns it, in English and Traditional Chinese together, with
   the menu names as each language's interface shows them (`lang/*.json`).
3. If a file type, a view or what can be saved changed, update the supported formats pages, and give
   a new file type a pair of samples in their *Samples to try*.
4. If a guarantee or a limit changed (verification, recovery, analysis rules), update the analysis
   guide and the limitations in both user guides, and check that the README still agrees.
5. If a rating could change, add a dated revision note to the feature comparison. Change another
   product's cell only after checking its current documentation, and record the version checked.
   A rating describes the version in the table of products: the one on `main`, which the page's
   header calls unreleased until it is published. Mark with ᴺ what the last release lacks, in whole
   or in part, and give its rating in the revision note. Make the same change to the Chinese page;
   the full revision notes and the sources are in English only.
6. If a capability the README or the feature comparison names was added, changed or removed, update its row in the
   [feature evidence register](feature-evidence.md): status, code, tests and where it is described.
7. Update the pictures the change makes wrong (see [Window tests](#window-tests) for
   `make update-snapshots`), with the same file names in `docs/images/en/` and
   `docs/images/zh-TW/`.
8. Run `make docs-check`. If the user guides changed, `make docs-html` shows how they render.

A pull request lists these steps ([pull request template](../.github/pull_request_template.md)).

The README and the guides describe `main`. Say so where a difference matters, rather than leaving a
claim a user of the last release cannot reproduce: in the READMEs, mark a feature that the last
release lacks with the version, as *(0.9.14)*, which the note at their top explains.

The README names what OxideMerge does by the reader's goal, in a line or two each, and links to the
chapter with the details. Put a new option, table or limit in the guide, not there.

### Keep the documents true

The tests of `make docs-check` find what a program can find. A person looks at the rest, at these
times:

| What | When | How |
|---|---|---|
| Samples, and the results the documents give for them | When a sample, or a result for it, changes | Leave the samples as they are: workflows, pictures and other people's notes rely on them. For a new feature add a sample, with a line in `samples/README.md`. When the program now gives another result, change the sentence in every document that states it and the expected result in the test, in the same commit, and say so in the changelog |
| Other products in the feature comparison | Before a release, unless it only fixes errors. `make release-check` warns when the last review is older than the release before | Read what each product changed since the version in the table of products, on the pages under *Sources*, and check the rows it touches. Record the version, the date and, for each changed cell, a line in *Revision notes* with the old and the new rating and the page that says so. Keep the older notes. Rate what no page settles with `?`, never by guessing |
| First steps and *Troubleshooting* | Before a release | Follow the README's quick start and the guide's *Your first comparison* as a new user of the package would. Read the issues and discussions opened since the last release, and label those the documents could have answered `documentation`. Correct the place where the reader looked first. Add an entry to *Troubleshooting* only for a symptom that somebody met, or for a message the program shows |
| Benchmarks | When a change makes a workload clearly faster or slower | Run both programs in turn on one machine (see the [benchmarks](benchmarks.md#time-gate)), and give the date, commit and build |
| Statuses in the [feature evidence register](feature-evidence.md) | At each release | Set what the release brings to *released*, and check that each test named still tests what its row says |

**Tables that stand in more than one document** are written by hand and compared by a test, not
generated: the two feature comparisons, the two supported formats pages, and the options and
shortcuts in both guides. Their notes are sentences in two languages, GitHub shows the source files as
they are, and a test already names the cell that differs. Think of generating one only if the same
facts are needed in a third place.

### Style

- Write short, direct sentences, and state each exception where the rule is.
- Describe what the program does, not that it is better than another.
- Leave command-line options, paths, file formats, JSON keys and code as they are in every language.
- Use the terms in [Terminology](terminology.md) in both languages, and copy menu, button and
  option names from `lang/*.json` word for word.
- Use examples with synthetic files only: no home folders, user names, servers, credentials or
  private repositories, in text or in pictures.
- Say what a check does not establish: a merge that parses is not a merge that builds, and an empty
  impact report is not proof that nothing is affected.

## Releases

### Release rules

- Pushing a tag such as `v0.9.14` publishes the packages on GitHub Releases.
- The tag must match the version in `Cargo.toml`, and be `v` with dotted numbers, such as
  `v1.2.3`, with an optional prerelease part such as `-rc1`. The first CI job checks this, so
  a tag such as `v1.2.3+build1` fails before any package is built.
- `CHANGELOG.md` must have a section for that version.
- A tag that contains `-`, such as `v1.0.0-rc1`, is published as a pre-release.

The release notes are the matching changelog section, followed by download instructions. The
workflow reads the changelog but does not change it.

Before publishing, the workflow checks that the release does not exist yet. It also checks that all
expected packages exist, and no other files. Each release names the source commit that it was built
from, and GitHub lists the SHA-256 checksum of every file. For version 0.9.14, a release has exactly
these files, with `SHA256SUMS` listing the digests of the others:

```text
oxidemerge-0.9.14-aarch64.AppImage
oxidemerge-0.9.14-aarch64.AppImage.zsync
oxidemerge-0.9.14-linux-arm64.tar.gz
oxidemerge-0.9.14-linux-x64.tar.gz
oxidemerge-0.9.14-macos-universal.dmg
oxidemerge-0.9.14-user-guide.pdf
oxidemerge-0.9.14-user-guide.zh-TW.pdf
oxidemerge-0.9.14-windows-arm64-setup.exe
oxidemerge-0.9.14-windows-arm64.zip
oxidemerge-0.9.14-windows-x64-setup.exe
oxidemerge-0.9.14-windows-x64.zip
oxidemerge-0.9.14-x86_64.AppImage
oxidemerge-0.9.14-x86_64.AppImage.zsync
SHA256SUMS
```

An AppImage is named for its machine only (`x86_64` or `aarch64`), as AppImages are, since it is
always for Linux; the `.tar.gz` keeps `linux-x64` and `linux-arm64`.

### Publish a release

These steps use version `0.9.14` as an example. Use the version that you want to release.

1. Change `version` in `Cargo.toml`. Run `cargo build` to update `Cargo.lock`.
2. Check the `0.9.14` section in `CHANGELOG.md`. In its heading, replace `Unreleased` with the
   release date in the form `YYYY-MM-DD`. Set `:revnumber:` and `:revdate:` at the top of both user
   guides to the version and that date, as GitHub shows them there.
3. Run `make fmt-check ci`. Check the release notes with `scripts/release-notes.sh 0.9.14`. Then
   check the documents (see [Documentation](#documentation)):
   - Remove the notes that call 0.9.14 unreleased from both READMEs (with the *(0.9.14)* marks beside
     features), both user guides (with the 0.9.14 row of their revision history), the supported formats pages and the header of the
     feature comparisons (with the ᴺ marks, in the tables and the legend: the ratings stay as they are).
     Put the release date beside the version in the comparisons' table of products.
     `make release-check` lists what is left.
   - Look at the pictures of what changed since the last release, and take again with
     `make update-snapshots` those that no longer show the program as it is.
   - Add a dated review note to the feature comparison for each rating that this release changes.
   - Check the other products, the first steps and *Troubleshooting*, as
     [Keep the documents true](#keep-the-documents-true) says.
   - Run `make docs-html` and look at the pages, and `make docs-links`.
   - Run `make user-guide-pdf`, so that the guides in `docs/dist/` show the new version.
4. Commit, and push to `main`. Start a manual run of the CI workflow on `main`, which checks all
   platforms and packages, and wait until it passes:

   ```sh
   gh workflow run ci.yml --ref main
   ```

5. Tag the checked commit and push the tag. First make sure with `git log -1 --oneline` that `HEAD`
   is the commit that passed the checks.

   ```sh
   git tag -a v0.9.14 -m "OxideMerge 0.9.14"
   make release-check
   git push origin v0.9.14
   ```

   `make release-check` runs the check that CI runs before it packages a tag: the tag names the
   version in `Cargo.toml`, `CHANGELOG.md` has notes and a release date for it, the documents no
   longer call it unreleased, and the feature comparisons rate it. It warns, without failing, when
   the other products were last checked before the previous release. Once `HEAD` carries the tag, `make ci` runs it too.

6. When the workflow finishes, check the new GitHub release. Make sure that all packages and PDF
   guides are there.
7. Add an `Unreleased` section for the next version to `CHANGELOG.md`. Record later changes there.

### Fix a failed release build

The workflow publishes a release only after all build and test jobs pass. So if one of these jobs
fails for a release tag, nothing is published, and you can publish the same version again from a
fixed commit. These steps use `v0.9.14` as an example. Use the version whose build failed.

1. Make sure that GitHub has no `v0.9.14` release:

   ```sh
   gh release view v0.9.14
   ```

   This command needs the GitHub CLI, signed in. It must answer `release not found`. You can also
   look for the release on the [Releases page](https://github.com/kuopinghsu/OxideMerge/releases).
   If the release exists, even with only some files, do not move the tag. See
   [Fix a published release](#fix-a-published-release) instead.

2. Fix the problem on `main`. Keep the version `0.9.14` in `Cargo.toml` and in the changelog. If the
   release date changes, update it in the changelog heading. Run `make fmt-check ci`, and check the
   release notes with `scripts/release-notes.sh 0.9.14`. Commit, and push to `main`. Start a
   manual run of the CI workflow on `main` (`gh workflow run ci.yml --ref main`), and wait until it
   passes.

3. Move the tag to the fixed commit, and push it again:

   ```sh
   git switch main
   git pull --ff-only origin main
   git log -1 --oneline
   git tag -a -f v0.9.14 -m "OxideMerge 0.9.14"
   git push --force origin v0.9.14
   ```

   `git log` must show the commit that passed the checks. The tag push starts a new workflow run for
   the fixed commit.

   Do not use **Re-run jobs** on the failed run of the old tag. That run builds the old commit, and
   it could publish the old packages under the moved tag.

4. When the workflow finishes, check the new GitHub release. Make sure that all packages and PDF
   guides are there.

If the build fails again, repeat steps 2 to 4. Other clones still have the old tag. To update it
there, run `git fetch --tags --force`.

### Fix a published release

Never change a release after it is published. Packages that people have downloaded must always match
the published checksums. The workflow also refuses to publish a version that already has a release.
Instead, publish a new patch version:

1. Fix the problem on `main`.
2. Follow the steps in [Publish a release](#publish-a-release) with the next patch version, for
   example `0.9.14` after `0.9.13`. Describe the fix in the changelog section of the new version.

Keep the old tag and the files of the old release.
