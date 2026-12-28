# Feature Comparison: OxideMerge vs. WinMerge vs. Meld vs. Beyond Compare vs. Araxis Merge

English | [繁體中文](OxideMerge_Feature_Comparison.zh-TW.md)

**Review date:** December 21, 2026. Every rating was checked on that day (those of the rows added on December 22 and 23, on the day they were added), for these versions, against the documentation listed under [Sources](#sources). On December 27, 2026, the versions of the other products were still the current ones:

| Product | Version | Editions | Runs on |
|---|---|---|---|
| OxideMerge | 0.9.14 (not released yet) | One | Windows, macOS, Linux |
| WinMerge | 2.16.60.2 (November 27, 2026) | One | Windows |
| Meld | 3.24.1 (October 5, 2026) | One | Linux, Windows; semi-official builds for macOS |
| Beyond Compare | 5.2.8, build 33052 (November 10, 2026) | Standard, Pro | Windows, macOS, Linux |
| Araxis Merge | 2026.1 (September 23, 2026) | Standard, Professional | Windows 10 22H2 and 11, macOS 15 or later |

**Released and unreleased:** an OxideMerge rating describes version 0.9.14, which is not released yet. The last release is 0.9.13 (December 27, 2026), and every rating is the same for both. What 0.9.13 adds to 0.9.12 (December 12, 2026), with the rating that each of those rows had for 0.9.12, is in the [revision notes](#revision-notes) of December 23. The code and tests behind each rating are in the [feature evidence register](feature-evidence.md#feature-comparison-rows).

**Legend:**

| Mark | Meaning |
|:---:|---|
| ✅ | Documented by the vendor, in the base product |
| ◐ | Documented, but partial, limited to an edition (footnote), to one platform, to a plugin, or experimental |
| ❌ | Not found in the vendor's feature list or manual |
| ? | Not checked against the vendor's documentation (no cell is, at present) |

Footnotes in a cell: **ᴾ** Beyond Compare Pro or Araxis Merge Professional only (in part, in a ◐ cell) · **ᵂ** Windows only, in a product that also runs elsewhere · **ᴱ** documented as experimental.

> This is a documentation-based comparison, not hands-on feature or performance validation. ✅ does not imply equal depth, implementation quality, or usability. ❌ means the documentation reviewed did not establish a capability; it is not proof that the capability is impossible. Rows describing OxideMerge-specific features (journals, review decisions, impact analysis and similar) are ❌ for another product whenever its documentation describes nothing comparable.

## Revision notes

The newest notes come first. Older ones stay as they were written: the ratings and marks they name are those of their day.

**December 28, 2026**

- OxideMerge is rated for 0.9.14, which is not released yet. 0.9.13 was released on December 27, 2026. Nothing has changed since then, so every rating stays as it was. No other product was checked again.

**December 27, 2026**

- OxideMerge 0.9.13 is released, and no rating changed. The mark ᴺ is gone from the tables and the legend. It stood for what 0.9.13 has and 0.9.12 lacks, in whole or in part, in 19 rows: the 17 in the table of December 23, and the two that were new that day.
- These additions of 0.9.13 were not named here before. Each adds to a row that is ✅ already:
  - *Image comparison:* SVG files can be drawn and compared as images, read-only. They still open as text ([SVG files as images](user-guide.adoc#svg-images)).
  - *Compare Git revisions*, *Compare Subversion revisions* and *Compare Mercurial revisions:* comparing a folder with a revision reads only the files that changed since then. `--revision-scope full` lists every file, as 0.9.12 did.
  - *CSV / TSV comparison:* on the command line, `--table` with a key compares files of any size ([tables by record](user-guide.adoc#table-reports)).
- The versions of the other products were looked up again and are still the current ones. Their ratings were not checked again.

**December 23, 2026**

- OxideMerge is rated for 0.9.13, where it was rated for 0.9.12. These ratings changed, each because 0.9.13 adds the feature. *Was* is the rating of 0.9.12, the last release:

  | Row | Was | Now | What 0.9.13 does |
  |---|:---:|:---:|---|
  | Settings export and import | ❌ | ✅ | *File → Settings transfer* moves options, rules, filters, themes and language files in one file (note 10). |
  | List of a file's differences, with search | ◐ | ✅ | The *Outline* lists them for every kind of comparison but web pages. 0.9.12 lists those of text, without a search. |
  | Explanation of a selected difference | ❌ | ✅ | The *Change inspector* tells what changed and why it counts or does not. |
  | Files larger than memory, compared in parts | ❌ | ✅ | Two text or binary files, read-only (note 21). |
  | Lining up inserted or moved image rows | ❌ | ✅ | *Line up moved rows*, for two images of the same width (note 17). |
  | Tolerance for each table column | ❌ | ✅ | In two tables matched by key (note 22). |
  | Statistics of the differences in a table column | ❌ | ✅ | The *Measurements* of two tables matched by key (note 22). |
  | Workbook formulas compared apart from results | ❌ | ✅ | In Excel files (note 22). |
  | PE and Mach-O program structure comparison | ❌ | ✅ | By header, section, symbol and library (note 23). |
  | Firmware image comparison by address | ❌ | ✅ | Intel HEX, S-record and raw images, from the command line (note 23). |
  | Linker map comparison | ❌ | ✅ | Maps of GNU `ld` and LLVM `lld`, from the command line (note 23). |
  | Ignored paths, keys and tolerances by path | ❌ | ✅ | [Semantic profiles](user-guide.adoc#semantic-profiles). |
  | JSON Schema check | ❌ | ✅ | For JSON, YAML and TOML files and merge results ([schema check](user-guide.adoc#schema-check)). |
  | JSON Patch output | ❌ | ✅ | `--json-patch` and `--merge-patch`, from the command line. |
  | Policy check with exit codes for CI | ❌ | ✅ | `--check-policy`, and *Check a policy...* in the window (note 24). |
  | Compare two revisions with each other | ◐ | ✅ | Any two revisions. 0.9.12 compares only those that a version control system hands over (note 7). |
  | Compare Perforce revisions | ◐ | ✅ | Any revision, read with `p4 print` (note 7). |

- Two rows are new in section 3, with every product checked: *Number of changes in each file, in the folder list* and *Percentage changed of each file and folder* (note 25). OxideMerge 0.9.12 has neither.
- The other ratings of OxideMerge were looked at again for 0.9.13 and stay as they are. What 0.9.13 still lacks: custom keyboard shortcuts, cloud storage, folder snapshots without file contents, registry comparison, audio file tags, program version information and Office layout.
- No rating of another product changed. The versions in the table are still their current ones.
- Notes 6, 7, 10, 11, 17 and 21 to 24 describe 0.9.13, and note 25 is new.

**December 22, 2026**

- These rows are new, for what OxideMerge 0.9.13 adds, with every product checked. No other rating changed.
  - Section 2: *List of a file's differences, with search*, *Explanation of a selected difference* and *Files larger than memory, compared in parts* (note 21). OxideMerge 0.9.12 lists the differences of text only, without a search (◐).
  - Section 4: *Tolerance for each table column*, *Statistics of the differences in a table column*, *Workbook formulas compared apart from results*, *PE and Mach-O program structure comparison*, *Firmware image comparison by address* and *Linker map comparison* (notes 22 and 23).
  - Section 5: *Ignored paths, keys and tolerances by path*, *JSON Schema check* and *JSON Patch output* (note 18).
  - Section 6: *Policy check with exit codes for CI* (note 24).
- OxideMerge 0.9.13 (unreleased) keeps the result of a three-way merge opened in the window apart from the base file, names Subversion tags and branches as sides, and compares two revisions in jobs. No rating changed.

**December 21, 2026**

- Every product was checked again, row by row. The versions are those of December 7. For Araxis Merge, the Windows and the macOS manual were both read, and what only one of them describes is marked. These ratings changed:

  | Row | Product | Was | Now | Why |
  |---|---|:---:|:---:|---|
  | Color themes | Beyond Compare | ◐ | ✅ | *Theme, Colors, Fonts* can be [exported](https://www.scootersoftware.com/v5help/dlgexport.html) and imported by themselves, and the vendor offers [color schemes](https://www.scootersoftware.com/kb/morecolors) to download. Note 13 had said otherwise. |
  | Multiple languages | Araxis Merge | ◐ | ✅ | The interface comes in English and Japanese, on both systems ([features](https://www.araxis.com/merge/features.en)). |
  | Printing | Meld | ? | ❌ | Neither its help nor its [release notes](https://github.com/GNOME/meld/blob/main/NEWS) mention printing. |
  | Word wrap | Meld | ? | ✅ | The status bar turns text wrapping on and off ([release notes](https://github.com/GNOME/meld/blob/main/NEWS), 3.21.0). |
  | Aligned row layout | Araxis Merge | ✅ | ◐ᵂ | Only Merge for Windows can [pad the text](https://www.araxis.com/merge/windows/comparing-text-files.en) so that related blocks line up. |
  | Clipboard text comparison | Meld | ❌ | ◐ | A blank comparison takes pasted text ([release notes](https://github.com/GNOME/meld/blob/main/NEWS), 0.6.4 and 3.21.1); nothing reads the clipboard by itself. |
  | Image blink / swipe | WinMerge | ◐ | ✅ | *Alpha Blend Animation* fades between the images ([manual](https://manual.winmerge.org/en/Compare_images.html)), and a slider wipes from one to the other ([change log](https://github.com/WinMerge/winmerge/blob/master/Docs/Users/ChangeLog.md), 2.16.55). |
  | Image blink / swipe | Beyond Compare | ❌ | ◐ | *Blend Toggle* switches between the two pictures by hand ([commands](https://www.scootersoftware.com/v5help/commandspix.html)). |
  | Image blink / swipe | Araxis Merge | ? | ◐ | A slider blends the images, and on macOS goes all the way from one to the other ([macOS](https://www.araxis.com/merge/macos/comparing-image-files.en), [Windows](https://www.araxis.com/merge/windows/comparing-image-files.en)). |
  | Office layout fidelity | OxideMerge | ◐ | ❌ | Layout, fonts and charts are not compared, in 0.9.12 as now (note 3). The program did not change. |
  | Office layout fidelity | Beyond Compare | ◐ | ❌ | The help says that it cannot find differences in formatting or embedded images ([conversion](https://www.scootersoftware.com/v5help/formattextconversion.html)). |
  | Office layout fidelity | Araxis Merge | ◐ | ❌ | The manual says that it extracts text and not formatting ([text files](https://www.araxis.com/merge/windows/comparing-text-files.en)). |
  | Conversion through external programs | Meld | ? | ❌ | Nothing in its help or release notes. |
  | Conversion through external programs | Araxis Merge | ? | ✅ | A file type can name a filter program that converts the file, on [Windows](https://www.araxis.com/merge/windows/dialog-options-file-comparisons-file-types-edit.en) and [macOS](https://www.araxis.com/merge/macos/dialog-settings-file-comparisons-file-types.en). |
  | Password-protected archives | WinMerge | ? | ◐ | The [change log](https://github.com/WinMerge/winmerge/blob/master/Docs/Users/ChangeLog.md) has fixes for encrypted 7z archives (2.16.7 and 2.16.39); the manual does not describe them. |
  | Password-protected archives | Araxis Merge | ? | ❌ | The manual says that they are [not supported](https://www.araxis.com/merge/windows/dialog-options-folder-comparisons.en). |
  | JSON structural comparison | Araxis Merge | ❌ | ◐ᵂ | Its own [JSON formatter](https://www.araxis.com/merge/windows/dialog-options-text-comparisons-formatting.en) sorts the keys before the text is compared. |
  | Named multi-tab workspaces | Araxis Merge | ❌ | ◐ᵂ | Merge for Windows [saves the open comparisons](https://www.araxis.com/merge/windows/file-comparison-overview.en) as a workspace file. |

- These rows are new, with every product checked. OxideMerge 0.9.12 has six of them in no form and two in part:
  - Section 1: *Settings export and import*, *Customizable keyboard shortcuts*, *Command search*, *Vertical tab list*, *High-contrast and color-blind options* and *Recovery of open comparisons after a crash*.
  - Section 3: *Two-way synchronization*, *Compare two files with different names*, *File comparison docked in the folder comparison* and *Folder snapshots without file contents*.
  - Section 4: *Image color tolerance*, *Lining up inserted or moved image rows*, *Column matching by header name*, *Formatted document content*, *Audio file tags* and *Program version information*.
  - Section 7: *Compare Subversion revisions*, *Compare Mercurial revisions*, *Compare Perforce revisions* and *Compare two revisions with each other*. They split what the integration rows ran together: being started by a version control system is not the same as reading its revisions (note 7).
- The interpretation notes are shorter: how OxideMerge does something is in the user guide and in [Supported formats](supported-formats.md), and the notes link there. Older revision notes that cite a note describe it as it was then. Notes 10 and 14 were corrected (what portable use keeps beside the program, and where renamed files are found), and notes 15 to 20 are new.
- The file types behind the OxideMerge ratings of sections 4 and 5 were checked against the program, with a sample of each family. No rating changed. *Image comparison* is about comparing: up to 0.9.12 a changed JPEG image could not be saved, which `main` fixes ([Supported formats](supported-formats.md#images)).
- This page now has a [Traditional Chinese version](OxideMerge_Feature_Comparison.zh-TW.md). A test keeps its ratings equal to these.

**December 20, 2026**

- OxideMerge 0.9.13 (unreleased) notes, checked against the source; no rating changed, and no competitor cell was rechecked:
  - *Drafts and finalized merges.* A three-way text merge result is finalized only when saved with no open conflict, no conflict markers, the inputs it does not replace unchanged since they were opened and, for JSON, TOML, YAML or XML, a result that parses. A merge started by Git, Subversion, Mercurial or Perforce, or a command-line merge with `-o`, exits 0 only for a finalized result, where 0.9.12 exited 0 from every `-o` merge and from a Subversion or Perforce merge whose result file had changed. P4V does not read the exit code. *Verify* and *Export evidence...* record input and result SHA-256 digests and what was checked. This adds depth to *Three-way merge* and *Merge verification* (both ✅ already).
  - *Interrupted folder merges.* Automatic three-way folder merges write a durable journal in the settings folder before each change; *Operation History* or `--merge-recover` undoes what an interrupted merge wrote, leaving files changed since as they are. This is recovery, not an atomic transaction over the folder. *Recovery journal* and *Three-way folder merge* stay ✅.
  - *Compare two revisions* compares two revisions of a file or folder with Git, Subversion, Mercurial or Perforce (depot or workspace paths, read with `p4 print`), as read-only copies, with a changed-files-only scope. The Perforce path is covered by tests against a stand-in `p4`, and against a real server where `p4d` is installed. *Compare Git revisions* was ✅ already; see note 7 for Perforce.
  - *Settings transfer* (export and import of preferences, rules, filters, themes and language packs in one `.oxsettings` file) and *Line up moved rows* in image comparison have no row of their own. A row would need each competitor checked first.
- The header now separates the released 0.9.12 ratings from unreleased 0.9.13 notes.

**December 13, 2026**

- OxideMerge reference is 0.9.13 (unreleased). 0.9.12 was published on December 12, 2026. No competitor cell changed.

**December 11, 2026**

- OxideMerge 0.9.13 (unreleased): the optional folder Changes column reports supported measured content-change percentages, separate difference-block counts, aggregate directory content-change percentages, and independent three-way side-to-base metrics. Unsupported or metadata-only magnitudes remain unavailable; no competitor rating is changed by this note.
- OxideMerge 0.9.12 (unreleased): *Comparison diagnostics*, *Operation History*, All Differences kind filters, shareable `oxidemerge:v1:` change locations, job `${input:NAME}` placeholders, and RuleSet `schema_version` / compare presets are documented. No competitor cell changed (depth on existing ✅ rows such as reports, jobs and recovery).

**December 10, 2026**

- OxideMerge 0.9.12 (unreleased): the docked folder preview covers text, binary and image; HTML reports add kind filters, a distribution bar, stable change fingerprints and aggregate review progress. *HTML report* stays ✅ (depth increased, no new competitor gap). No competitor cell changed.

**December 7, 2026**

- OxideMerge: *Semantic three-way merge* moves from ◐ to ✅. The three-way Semantic view now previews and applies every non-conflicting change into the middle pane in one undoable edit (*Merge non-conflicting changes*), leaving conflicts, ambiguous matches, moves and changes that would overwrite edits in the middle pane for review (note 11). No competitor cell changed.
- OxideMerge's other 0.9.11 changes leave the ratings as they were: two-way synchronization of local folders with a common ancestor folder (*Folder synchronization* was already ✅), pairing a left-only file with a right-only file in a folder comparison, key-matched comparison of one worksheet of a workbook, a vertical tab list and a tab switcher, and a toolbar menu of common compare options.

**December 6, 2026**

- A row was added for **PowerPoint PPTX comparison** (section 4). OxideMerge reads `.pptx`, `.pptm` and `.potx` as extracted text or *Formatted* (slide headings, paragraphs and image fingerprints), without another program; legacy `.ppt` still needs a plugin (note 3). WinMerge is ◐: its `CompareMSPowerPointFiles` plugin extracts PowerPoint text and needs Microsoft PowerPoint installed. Beyond Compare is ◐: a downloadable *Microsoft PowerPoint documents* file format compares presentation text and typically needs PowerPoint on Windows. Araxis Merge is ◐: its filters document legacy `.ppt` and OpenDocument presentations, and its FAQ says `.pptx` is not extracted (save as `.ppt` first). Meld documents no PowerPoint comparison (❌).

**December 3, 2026**

- Product versions were rechecked. Beyond Compare 5.2.8 (build 33052, November 10, 2026) is the current release; its change log lists fixes and updated 7-Zip and UnRAR libraries, and no new feature that changes a cell. WinMerge 2.16.60.2 (November 27, 2026) is the current WinMerge release; its change log lists file-compare fixes, 7-Zip 26.06 and translation updates, and no new feature that changes a cell. Meld 3.24.1 and Araxis Merge 2026.1 are still the current releases.
- OxideMerge reads **RAR archives** (every version of the format up to RAR 7, solid and password-protected ones included, with encrypted file names), read-only because the UnRAR library's licence forbids writing RAR. The *ZIP / TAR / 7z / RAR comparison* and *Password-protected archives* rows cover RAR too; *Edit and save inside archives* stays ✅ for the formats that can be written (note 2). Beyond Compare's archive help lists RAR among its formats; WinMerge's and Araxis Merge's pages name 7-Zip support and ".zip, .tar, etc." without naming RAR, so their cells keep the ratings they had for the other formats.
- A row was added for **color themes** (section 1). OxideMerge has a theme editor, 26 shipped light-and-dark themes, JSON theme files with a published schema, SourceGit theme import and the KDE Plasma color scheme (note 13). Araxis Merge documents customizable fonts and colours but no theme files (◐). WinMerge is ✅: its manual's *Colors > Color Schemes* page picks a light and a dark scheme from built-in ones and those the user saved, *Save current scheme* writes the colors as an INI file in the `ColorSchemes` folder, and the *Colors > Differences*, *Syntax*, *Text*, *Folder Compare* and *System* pages change single colors. Meld is ◐: its preferences pick a GtkSourceView color scheme, Meld's own light and dark ones among them, but nothing documented edits single colors or adds scheme files. Beyond Compare is ◐: its options change the text and background color of each file-view element and some folder-view colors, and pick a light or dark theme, but it documents no named color schemes or files to save or import.
- OxideMerge's other changes since the November 10 review leave the ratings as they were:
  - SFTP folders can be compared from directory listings without downloading the files; the connection dialog lists the server as a tree with check boxes to fetch only some entries and remembers the ten most recent servers; a fetched folder leaves out what the comparison's filter excludes (note 1).
  - Macro-enabled Word documents and templates and Excel templates are compared as documents and workbooks, a CSV file's delimiter is detected, and the Formatted web page compare shows the pages' pictures.
  - The interface and code fonts can be chosen and follow the desktop's fonts, the selected text or the word at the caret is highlighted wherever it appears, and the Linux AppImage can update itself through `.zsync` files.

**November 10, 2026**

- The Beyond Compare column was rechecked against Scooter Software's [feature list by version](https://www.scootersoftware.com/kb/feature_compare) (BC5, which marks the Pro-only features) and the Beyond Compare 5 help, searched through its index. Beyond Compare 5.2.7 (build 32913, October 27, 2026) is still the current release. The feature list confirms the existing cells; these changed:
  - *Image blink / swipe* is ❌: the Picture Compare help describes tolerance, mismatch range and blend modes, and neither the help nor the feature list mentions blinking or swiping between the images.
  - *Password-protected archives* is ❌: the Archive Files help lists the formats and the packer plug-ins, and the help mentions passwords only for FTP profiles, scripting and administrator policies.
  - *Rename / move detection* is ◐ rather than ◐ᴾ: aligning file names that differ only in extension is in Standard, and only aligning them through wildcard masks is Pro. Neither detects a moved or renamed file by its content.
- Rows were added for features Beyond Compare's list names: *Backup copy when saving* (section 1), *Word wrap* (section 2) and *Registry comparison* (section 4, Pro and Windows only in Beyond Compare). OxideMerge has the first two (*View → Word wrap*, and *Keep a .bak copy when saving over a file* in the options) and no registry comparison. WinMerge documents word wrap and backup files, Araxis Merge documents line wrapping, and Meld's help covers neither; Meld's word-wrap cell stays ? because its help documents only some of its preferences.
- Meld's *Ignore line-ending differences* is ◐: its help says line-ending differences are ignored in folder comparisons when text filters are applied to them, and says nothing about file comparisons.
- The header now names the commit reviewed; the menu changes of November 9 are committed and change no rating.

**November 9, 2026**

- OxideMerge's notes were rechecked against the code: note 2 says unchanged ZipCrypto entries are encrypted again, note 6 says what a synchronization job needs (`"apply": true` and `--yes`), and note 7 describes how Windows Subversion reads a path that is not ASCII and that a Perforce server can ask for a sign-in too.
- OxideMerge on Linux was checked with OpenSSH 10.5p1 and vsftpd 3.0.5. SFTP with a private key refuses a server it has not been told to trust and shows the fingerprint `ssh-keygen -lf` prints; after `--trust-fingerprint`, an identical file exits 0, a different file exits 1, a folder compare names the changed file, and the window opens the file as writable. A sync job uploads a new file. Uploading a shorter file replaces it in place, and an upload is refused when the server file has changed since the fetch. Anonymous FTP used a vsftpd process running as the current user, with no chroot: an identical file exits 0, a different file exits 1, the window opens it as writable, a sync job uploads a file and a second run updates it, and `--ftp-active` compared an identical file (exit 0). An address that contains a password is refused. See note 1.
- OxideMerge on Linux was checked with Git 2.55.0, Subversion 1.14.5, Mercurial 7.2.4 and p4/p4d 2026.1 (3089746) against local repositories and a local p4d: *Compare with revision* for Git, Subversion and Mercurial, including a Subversion path containing `@` and letters that are not ASCII (passed to `svn` directly) and a Mercurial path with brackets, and merges from `git mergetool`, `svn update --accept launch`, `hg merge` and `p4 resolve`, both saved and closed without saving, with no wrapper. *Compare with revision* does not cover Perforce. On macOS and Linux, p4 names those temporary files like `tmp.1.2.3`, which the merge recognizer already accepts. Closing a `p4 resolve` without saving makes p4 report *Execution Failed* and *No such file or directory*; that is exit code 1, and the file stays unresolved. P4V 2026.1 (2933292) on Linux uses its own argument string: diff opens the depot revision on the left and the workspace file on the right, saving then Accept Merged resolves the file, and closing without saving leaves P4V's markers and the file unresolved. See note 7.
- OxideMerge: *Semantic three-way merge* moves from ✅ to ◐, because the three-way Semantic view resolves each path with *Use left* or *Use right* and has no apply-all; a new row, *Semantic three-way conflict resolution*, rates that as ✅ (note 11). Portable execution stays ✅ with a caveat (note 10).
- OxideMerge: rows were added for features the table left out: printing, ignoring line-ending differences, conversion through external programs (unpackers), OpenDocument and RTF documents, image blink and swipe, and password-protected archives. Their competitor cells are marked only where the vendor's pages say so.
- Competitor cells were rechecked against the current versions and the ? cells filled where the vendor's documentation decides them. Notable corrections:
  - WinMerge documents rename and move detection (folder compare options), an experimental patch-application plugin, and YAML only through pretty-print plugins; its version-control page names no Mercurial or Perforce integration, and its reports are printed, not written as PDF.
  - Meld does not align changes by inserting filler lines (its help says there is no option to), so *Aligned row layout* is ❌; Meld 3.23.0 added side-by-side image comparison (◐, no overlay or difference image). Its CSV, HTML and rename ratings were not backed by its documentation and are now ❌.
  - Araxis Merge 2026.1 removed its Perforce, Subversion and FTP file-system plugins; it remains an external diff and merge tool for Perforce and Subversion clients (note 12). Its folder synchronization copies files between hierarchies, as WinMerge's does, so both are ◐, and neither shows a synchronization preview.
  - Beyond Compare documents conversion of Word, PDF and RTF files, ignoring line-terminator style, and JSON and XML only as additional file formats that reformat the text (◐).

**November 8, 2026**

- Every competitor cell was rechecked against the vendor sources listed under [Sources](#sources), and the legend now separates "not documented" (❌) from "not checked" (?). Notable corrections:
  - WinMerge has no FTP/SFTP and no mirror or update-only synchronization (copy commands only); it does have XML folder reports, three-way file and folder comparison, three-way merge, editable table and binary views, synchronization points, and numeric differences only as *Ignore numbers*.
  - Meld does not support Perforce (Git, Mercurial, Bazaar and Subversion only), detects no moved blocks, writes no HTML reports, applies no patches and has no portable install; it does have synchronization points and three-way folder comparison.
  - Beyond Compare has no slideshow report and no moved-block detection; three-way text merge, three-way folder merge, SFTP and cloud storage are Pro-only; it does have editable table and hex views, XML reports, portable installs and Update/Mirror sync with a preview.
  - Araxis Merge documents HTML slideshow reports, numeric tolerance, read-only Git and Mercurial file-system plugins and Perforce integration in the Standard edition; it documents no FTP/SFTP, table comparison or multi-cursor editing.
- OxideMerge: **Subversion, Mercurial and Perforce** are supported (✅). On Windows this was checked with SlikSVN 1.14.2, Mercurial 7.1.2 and p4/p4d 2026.1: *Compare with revision* for Subversion and Mercurial, including a Subversion path Subversion itself cannot take as an argument, and merges from `svn update --accept launch`, `hg merge` and `p4 resolve` against a local p4d, both saved and closed without saving, with no wrapper. *Compare with revision* does not cover Perforce. P4V's own argument string was not rechecked on Windows. See note 7.
- OxideMerge: **saved automation jobs** are documented: job files (`--job`) run reports, patches and synchronizations in order and print a JSON summary.
- OxideMerge: **archive write-back** now covers `.tar.xz` and archives nested in other archives, and keeps a 7z's untouched compressed blocks as they were; a `.tar.xz` or 7z, slow to compress, is written in the background. Password-protected ZIP (ZipCrypto and WinZip AES) and 7z archives (encrypted names included) now open after asking for the password and are saved still encrypted with it; ZIP entries compressed with bzip2, LZMA, xz, Zstandard, PPMd or Deflate64 are read, a changed entry keeps its method (Deflate for LZMA and Deflate64, which can only be read), and `.tar.zst` was added. Edit and save inside archives moves from ◐ to ✅; signed packages stay read-only on purpose, since any change would break their signature, and RAR is not supported (see note 2).
- OxideMerge: **FTP and FTPS** (explicit and implicit TLS) were added alongside SFTP, SFTP can sign in through `ssh-agent`, the remote path can be chosen from a list of the server's folders and files instead of typed, and **remote folders are writable**: *Save* uploads new and changed files and deletes removed ones, refusing any file changed on the server meanwhile, and *Reload from server* fetches again. Server paths (`sftp://`, `ftp://`, `ftpes://`, `ftps://`) also work on the command line and in job files. SFTP follows `~/.ssh/config` (aliases, keys, `ProxyJump`, `ProxyCommand`, `Include`, `Match`), answers keyboard-interactive sign-in questions such as one-time codes, and accepts host certificates from a `@cert-authority`; SFTP and FTP can go through SOCKS5 or HTTP CONNECT proxies, FTP supports active mode, and FTPS can present a client certificate. FTP / SFTP and Remote folder comparison move from ◐ to ✅.
- OxideMerge: **word-level differences** now follow the comparison rules' substitutions and *Ignore numbers*, so text a rule treats as equal, such as a timestamp, is no longer highlighted inside a changed line. No rating changed.
- OxideMerge: the **Docker test environment** (`scripts/docker-test.sh`) now runs the remote tests against real servers on Linux:
  - OpenSSH: keys, passphrases, host certificates, jump hosts, `ProxyCommand` and keyboard-interactive sign-in.
  - vsftpd and ProFTPD: FTP, explicit and implicit FTPS, active mode and a client certificate.
  - Dante and tinyproxy: SFTP, FTP and FTPS through SOCKS5 and HTTP CONNECT proxies.

  The tests are built for release, as continuous integration builds them. One fix came out of this: an HTTP proxy that refuses a sign-in with `401` rather than `407`, as tinyproxy does, is now reported as a proxy sign-in failure. No rating changed.

**November 7, 2026**

- OxideMerge: SFTP file and folder comparisons, archive write-back for selected unsigned ZIP/TAR/7z formats, Jupyter notebook cell-by-cell text extraction, clipboard comparison, named workspaces and binary moved-block detection were added.
- Beyond Compare three-way merging (Pro) and Araxis three-way comparison and merging (Professional) were marked as edition-limited.

## Comparison tables

### 1. Platform and General Features

| Feature | OxideMerge | WinMerge | Meld | Beyond Compare | Araxis Merge |
|---|:---:|:---:|:---:|:---:|:---:|
| Windows | ✅ | ✅ | ✅ | ✅ | ✅ |
| macOS | ✅ | ❌ | ◐ | ✅ | ✅ |
| Linux | ✅ | ❌ | ✅ | ✅ | ❌ |
| Open source | ✅ | ✅ | ✅ | ❌ | ❌ |
| Free to use | ✅ | ✅ | ✅ | ❌ | ❌ |
| Portable execution | ✅ | ✅ | ❌ | ✅ | ❌ |
| Dark / Light theme | ✅ | ✅ | ✅ | ✅ | ✅ |
| Color themes (editor, theme files) | ✅ | ✅ | ◐ | ✅ | ◐ |
| High-contrast and color-blind options | ✅ | ❌ | ❌ | ❌ | ❌ |
| Multiple languages | ✅ | ✅ | ✅ | ◐ | ✅ |
| Settings export and import | ✅ | ✅ | ❌ | ✅ | ✅ |
| Customizable keyboard shortcuts | ❌ | ❌ | ❌ | ✅ | ◐ |
| Command search | ✅ | ❌ | ❌ | ❌ | ❌ |
| Vertical tab list | ✅ | ❌ | ❌ | ❌ | ❌ |
| Command-line interface | ✅ | ✅ | ✅ | ✅ | ✅ |
| File manager integration | ✅ | ✅ | ❌ | ✅ | ✅ |
| Printing | ✅ | ✅ | ❌ | ✅ | ✅ |
| Backup copy when saving | ✅ | ✅ | ❌ | ✅ | ❌ |
| Recovery of open comparisons after a crash | ✅ | ❌ | ❌ | ❌ | ◐ᵂ |

### 2. File and Text Comparison

| Feature | OxideMerge | WinMerge | Meld | Beyond Compare | Araxis Merge |
|---|:---:|:---:|:---:|:---:|:---:|
| Two-way file comparison | ✅ | ✅ | ✅ | ✅ | ✅ |
| Three-way file comparison | ✅ | ✅ | ✅ | ◐ᴾ | ◐ᴾ |
| Three-way merge | ✅ | ✅ | ✅ | ◐ᴾ | ◐ᴾ |
| Side-by-side comparison | ✅ | ✅ | ✅ | ✅ | ✅ |
| Inline / unified differences | ✅ | ◐ | ◐ | ◐ | ◐ |
| Word-level differences | ✅ | ✅ | ✅ | ✅ | ✅ |
| Moved block detection | ✅ | ✅ | ❌ | ❌ | ❌ |
| Syntax highlighting | ✅ | ✅ | ✅ | ✅ | ✅ |
| Inline editing | ✅ | ✅ | ✅ | ✅ | ✅ |
| Undo / Redo | ✅ | ✅ | ✅ | ✅ | ✅ |
| Search and replace | ✅ | ✅ | ✅ | ✅ | ✅ |
| Word wrap | ✅ | ✅ | ✅ | ✅ | ✅ |
| Ignore whitespace | ✅ | ✅ | ✅ | ✅ | ✅ |
| Ignore line-ending differences | ✅ | ✅ | ◐ | ✅ | ✅ |
| Ignore case | ✅ | ✅ | ◐ | ✅ | ✅ |
| Ignore comments | ✅ | ✅ | ◐ | ✅ | ✅ |
| Regex-based ignore rules | ✅ | ✅ | ✅ | ✅ | ✅ |
| Manual alignment points | ✅ | ✅ | ✅ | ✅ | ✅ |
| Synchronized scrolling | ✅ | ✅ | ✅ | ✅ | ✅ |
| Aligned row layout | ✅ | ✅ | ❌ | ✅ | ◐ᵂ |
| Bookmarks | ✅ | ✅ | ❌ | ✅ | ✅ |
| Conflict marker resolution | ✅ | ✅ | ◐ | ❌ | ❌ |
| Multi-cursor text editing | ✅ | ❌ | ❌ | ❌ | ❌ |
| Clipboard text comparison | ✅ | ✅ | ◐ | ✅ | ✅ |
| List of a file's differences, with search | ✅ | ❌ | ❌ | ❌ | ❌ |
| Explanation of a selected difference | ✅ | ❌ | ❌ | ❌ | ❌ |
| Files larger than memory, compared in parts | ✅ | ❌ | ❌ | ❌ | ❌ |

### 3. Folder Comparison and Synchronization

| Feature | OxideMerge | WinMerge | Meld | Beyond Compare | Araxis Merge |
|---|:---:|:---:|:---:|:---:|:---:|
| Two-way folder comparison | ✅ | ✅ | ✅ | ✅ | ✅ |
| Three-way folder comparison | ✅ | ✅ | ✅ | ◐ᴾ | ◐ᴾ |
| Recursive comparison | ✅ | ✅ | ✅ | ✅ | ✅ |
| Folder filters | ✅ | ✅ | ✅ | ✅ | ✅ |
| Content-based comparison | ✅ | ✅ | ✅ | ✅ | ✅ |
| Copy between folders | ✅ | ✅ | ✅ | ✅ | ✅ |
| Compare two files with different names | ✅ | ✅ | ❌ | ✅ | ◐ᵂ |
| File comparison docked in the folder comparison | ✅ | ❌ | ❌ | ❌ | ✅ |
| Folder snapshots without file contents | ❌ | ❌ | ❌ | ✅ | ❌ |
| Folder synchronization | ✅ | ◐ | ◐ | ✅ | ◐ |
| Mirror synchronization | ✅ | ❌ | ❌ | ✅ | ❌ |
| Update-only synchronization | ✅ | ❌ | ❌ | ✅ | ❌ |
| Two-way synchronization | ✅ | ❌ | ❌ | ✅ | ❌ |
| Synchronization preview | ✅ | ❌ | ❌ | ✅ | ❌ |
| Rename / move detection | ✅ | ✅ | ❌ | ◐ | ❌ |
| Number of changes in each file, in the folder list | ✅ | ✅ | ❌ | ❌ | ✅ |
| Percentage changed of each file and folder | ✅ | ❌ | ❌ | ❌ | ❌ |
| Stale-file revalidation | ✅ | ❌ | ❌ | ❌ | ❌ |
| Recovery journal | ✅ | ❌ | ❌ | ❌ | ❌ |
| Rollback on synchronization failure | ✅ | ❌ | ❌ | ❌ | ❌ |
| Three-way folder merge | ✅ | ◐ | ◐ | ◐ᴾ | ◐ᴾ |
| Remote folder comparison | ✅ | ❌ | ❌ | ✅ | ❌ |
| FTP / SFTP | ✅ | ❌ | ❌ | ◐ᴾ | ❌ |
| Cloud storage integration | ❌ | ❌ | ❌ | ◐ᴾ | ❌ |
| Remote file editing and upload (SFTP/FTP) | ✅ | ❌ | ❌ | ◐ᴾ | ❌ |

### 4. Specialized File Formats

What an OxideMerge rating covers here, and in the structured formats of section 5 (which extensions, what can be edited and saved, and the limits), is in [Supported formats](supported-formats.md).

| Feature | OxideMerge | WinMerge | Meld | Beyond Compare | Araxis Merge |
|---|:---:|:---:|:---:|:---:|:---:|
| Binary comparison | ✅ | ✅ | ❌ | ✅ | ✅ |
| Hex viewer | ✅ | ✅ | ❌ | ✅ | ✅ |
| Binary editing | ✅ | ✅ | ❌ | ✅ | ❌ |
| Binary moved-block detection | ✅ | ❌ | ❌ | ❌ | ❌ |
| Image comparison | ✅ | ✅ | ◐ | ✅ | ✅ |
| Image overlay | ✅ | ✅ | ❌ | ✅ | ✅ |
| Image blink / swipe | ✅ | ✅ | ❌ | ◐ | ◐ |
| Image difference view | ✅ | ✅ | ❌ | ✅ | ✅ |
| Image color tolerance | ✅ | ✅ | ❌ | ✅ | ❌ |
| Lining up inserted or moved image rows | ✅ | ✅ | ❌ | ◐ | ❌ |
| CSV / TSV comparison | ✅ | ✅ | ❌ | ✅ | ◐ |
| Table cell editing | ✅ | ✅ | ❌ | ✅ | ❌ |
| Key-based row matching | ✅ | ❌ | ❌ | ✅ | ◐ |
| Column matching by header name | ✅ | ❌ | ❌ | ✅ | ❌ |
| Numeric tolerance | ✅ | ◐ | ❌ | ✅ | ✅ |
| Tolerance for each table column | ✅ | ❌ | ❌ | ✅ | ❌ |
| Statistics of the differences in a table column | ✅ | ❌ | ❌ | ◐ | ❌ |
| PDF text comparison | ✅ | ◐ | ❌ | ✅ | ✅ |
| Word DOCX comparison | ✅ | ◐ | ❌ | ✅ | ✅ |
| PowerPoint PPTX comparison | ✅ | ◐ | ❌ | ◐ | ◐ |
| Excel XLSX comparison | ✅ | ◐ | ❌ | ✅ | ✅ |
| Workbook formulas compared apart from results | ✅ | ❌ | ❌ | ◐ᵂ | ❌ |
| OpenDocument and RTF comparison | ✅ | ◐ | ❌ | ◐ | ✅ |
| Formatted document content | ✅ | ◐ | ❌ | ❌ | ❌ |
| Office layout fidelity | ❌ | ◐ | ❌ | ❌ | ❌ |
| Conversion through external programs | ✅ | ✅ | ❌ | ✅ | ✅ |
| ELF binary structure comparison | ✅ | ❌ | ❌ | ❌ | ❌ |
| PE and Mach-O program structure comparison | ✅ | ◐ | ❌ | ❌ | ◐ |
| Firmware image comparison by address | ✅ | ❌ | ❌ | ❌ | ◐ |
| Linker map comparison | ✅ | ❌ | ❌ | ❌ | ❌ |
| HTML / web page comparison | ✅ | ◐ᴱ | ❌ | ✅ | ✅ |
| ZIP / TAR / 7z / RAR comparison | ✅ | ✅ | ❌ | ✅ | ◐ᵂ |
| Password-protected archives | ✅ | ◐ | ❌ | ❌ | ❌ |
| Edit and save inside archives | ✅ | ◐ | ❌ | ✅ | ❌ |
| Jupyter notebook cell-aware comparison | ✅ | ❌ | ❌ | ❌ | ❌ |
| Registry comparison | ❌ | ❌ | ❌ | ◐ᴾᵂ | ❌ |
| Audio file tags | ❌ | ❌ | ❌ | ✅ | ❌ |
| Program version information | ❌ | ✅ | ❌ | ◐ᵂ | ◐ᵂ |

### 5. Structured and Semantic Comparison

| Feature | OxideMerge | WinMerge | Meld | Beyond Compare | Araxis Merge |
|---|:---:|:---:|:---:|:---:|:---:|
| JSON structural comparison | ✅ | ◐ | ❌ | ◐ | ◐ᵂ |
| XML structural comparison | ✅ | ◐ | ❌ | ◐ | ◐ |
| YAML structural comparison | ✅ | ◐ | ❌ | ❌ | ❌ |
| TOML structural comparison | ✅ | ❌ | ❌ | ❌ | ❌ |
| Aligned tree viewer | ✅ | ❌ | ❌ | ❌ | ❌ |
| Key-based array matching | ✅ | ❌ | ❌ | ❌ | ❌ |
| Structural move detection | ✅ | ❌ | ❌ | ❌ | ❌ |
| XPath-style search | ✅ | ❌ | ❌ | ❌ | ❌ |
| Semantic three-way conflict resolution | ✅ | ❌ | ❌ | ❌ | ❌ |
| Semantic three-way merge | ✅ | ❌ | ❌ | ❌ | ❌ |
| Source-linked tree navigation | ✅ | ❌ | ❌ | ❌ | ❌ |
| Structure-aware folder comparison | ✅ | ❌ | ❌ | ❌ | ❌ |
| Ignored paths, keys and tolerances by path | ✅ | ◐ | ❌ | ❌ | ❌ |
| JSON Schema check | ✅ | ❌ | ❌ | ❌ | ❌ |
| JSON Patch output | ✅ | ❌ | ❌ | ❌ | ❌ |

### 6. Reports, Review, and Automation

| Feature | OxideMerge | WinMerge | Meld | Beyond Compare | Araxis Merge |
|---|:---:|:---:|:---:|:---:|:---:|
| HTML report | ✅ | ✅ | ❌ | ✅ | ✅ |
| PDF report | ✅ | ❌ | ❌ | ◐ | ◐ |
| XML report | ✅ | ✅ | ❌ | ✅ | ✅ |
| CSV summary | ✅ | ✅ | ❌ | ◐ | ❌ |
| Patch generation | ✅ | ✅ | ✅ | ✅ | ✅ |
| Patch application | ✅ | ◐ᴱ | ❌ | ◐ | ◐ᵂ |
| Saved comparison projects | ✅ | ✅ | ◐ | ✅ | ✅ |
| Review comments | ✅ | ❌ | ❌ | ❌ | ✅ |
| Per-change review decisions | ✅ | ❌ | ❌ | ❌ | ◐ |
| Portable review workspace | ✅ | ❌ | ❌ | ❌ | ✅ |
| Merge verification | ✅ | ❌ | ❌ | ❌ | ❌ |
| Policy check with exit codes for CI | ✅ | ❌ | ❌ | ❌ | ❌ |
| Release comparison summary | ✅ | ❌ | ❌ | ❌ | ❌ |
| Potential change-impact analysis | ✅ | ❌ | ❌ | ❌ | ❌ |
| Batch / scripted comparison | ✅ | ✅ | ❌ | ✅ | ✅ |
| Saved automation jobs | ✅ | ❌ | ❌ | ✅ | ◐ |
| Named multi-tab workspaces | ✅ | ◐ | ❌ | ✅ | ◐ᵂ |
| HTML difference slideshow | ✅ | ❌ | ❌ | ❌ | ✅ |

### 7. Version Control Integration

| Feature | OxideMerge | WinMerge | Meld | Beyond Compare | Araxis Merge |
|---|:---:|:---:|:---:|:---:|:---:|
| Git difftool | ✅ | ✅ | ✅ | ✅ | ✅ |
| Git mergetool | ✅ | ✅ | ✅ | ✅ | ✅ |
| Compare Git revisions | ✅ | ◐ | ◐ | ◐ | ✅ |
| Compare two revisions with each other | ✅ | ◐ | ◐ | ◐ | ✅ |
| Git folder comparison | ✅ | ✅ | ✅ | ✅ | ✅ |
| Subversion integration | ✅ | ✅ | ✅ | ✅ | ✅ |
| Compare Subversion revisions | ✅ | ◐ | ◐ | ◐ᴾ | ◐ |
| Mercurial integration | ✅ | ❌ | ✅ | ✅ | ✅ |
| Compare Mercurial revisions | ✅ | ❌ | ◐ | ◐ | ✅ |
| Perforce integration | ✅ | ❌ | ❌ | ✅ | ✅ |
| Compare Perforce revisions | ✅ | ❌ | ❌ | ◐ | ◐ |

## Interpretation notes

1. **Remote files:** OxideMerge fetches the file or folder over SFTP, FTPS or plain FTP and compares the copy. Saving writes the changes back, after checking that each file on the server is still the one it fetched. SFTP folders can also be compared from their listings, without downloading them. See [SFTP and FTP](user-guide.adoc#remote-sftp); the servers it was tested with are in the revision notes of November 8 and 9. Beyond Compare has FTP in Standard, and SFTP and FTPS in Pro. WinMerge reads web addresses through a plugin.
2. **Archives:** OxideMerge writes ZIP-based formats, TAR and 7z, with their passwords. RAR (up to RAR 7) is read-only, as the UnRAR library's licence forbids writing it, and so are signed packages, whose signature a change would break; split archives are not read. Revision notes older than December 3, 2026 that say RAR is not supported describe the program of their day. See [Supported formats](supported-formats.md#archives). WinMerge saves files edited inside an archive, but copies nothing into one. Araxis Merge opens archives on Windows only, `.rar` and `.7z` in part.
3. **Documents:** *Office layout fidelity* asks whether pages, fonts and charts are compared as the program that made the document shows them. No product here does. OxideMerge compares the text, or *Formatted*: headings, lists, tables and pictures, read-only. WinMerge is ◐ in both rows for one plugin option that compares Excel sheets as HTML; its other Office plugins strip the formatting. They need Microsoft Office installed, its PDF plugin uses Apache Tika, and it opens OpenDocument files as archives. Beyond Compare converts Word, PDF and RTF by itself; its PowerPoint and OpenDocument text formats are downloads, and the PowerPoint one needs PowerPoint. Araxis Merge extracts Word, Excel, OpenDocument, PDF, RTF and old `.ppt` text, and its FAQ says to save a newer PowerPoint file as `.ppt` first; OxideMerge reads the newer ones and not `.ppt`.
4. **Jupyter notebooks:** OxideMerge compares the cells and leaves out their outputs. This is not a notebook merge editor.
5. **Three-way features:** Beyond Compare requires Pro for three-way text and folder merging, and Araxis Merge requires Professional for any three-way comparison or merge. WinMerge and Meld include three-way file and folder comparison in the free product.
6. **Saved automation jobs:** an OxideMerge job file runs comparisons with their reports and patches, synchronizations and policy checks in order; anything that changes files needs `--yes` ([jobs](user-guide.adoc#jobs)). It has no scheduler. Beyond Compare's equivalent is its script files; Araxis Merge offers an automation API (Windows) and AppleScript (macOS).
7. **Version control:** the *integration* rows, *difftool* and *mergetool* ask whether the version control system can start the program to show a difference or merge. The *Compare … revisions* rows ask whether the program reads revisions itself: ✅ any revision you name, ◐ only the base of the working copy, one edition, or the revisions that the version control system hands over when it starts the program.
   - OxideMerge's *Compare with revision* covers Git, Subversion and Mercurial. *Compare two revisions* covers these and Perforce, which it reads with `p4 print` ([two revisions](user-guide.adoc#two-revisions)); the Perforce tests use a stand-in `p4`, and also a real server where `p4d` is installed, as on macOS with 2026.2 (3151160). Which exit code each tool takes for a draft, and P4V, which reads none, are under [Drafts and finalized merges](user-guide.adoc#safe-merge); the versions tried by hand are in the revision notes of November 8 and 9.
   - Meld's version control view compares the working copy with its base. Beyond Compare Pro opens a Subversion repository at a revision. Araxis Merge opens any Git or Mercurial revision through read-only plugins.
8. **Inline / unified differences:** OxideMerge has an inline view; WinMerge shows the current difference in a separate pane, Meld and Beyond Compare can save unified patches (Beyond Compare also has interleaved reports), and Araxis Merge has a line-over-line detail panel.
9. **Meld folder comparison:** do not conflate its three-way file and folder comparison with complete three-way folder merge and synchronization.
10. **Portable use and settings:** an `oxidemerge.json` next to the program keeps the options, the `Rules` folder, the snapshots of unsaved work and the trusted server keys and certificates with the program. Recovery journals and exported themes still go to the user's configuration folder, unless `OXIDEMERGE_CONFIG_DIR` names another ([portable use](user-guide.adoc#portable-configuration)). OxideMerge exports and imports the settings as one file, with the recent comparisons, servers and workspaces if you choose so ([settings transfer](user-guide.adoc#settings-transfer)). WinMerge, Beyond Compare and Araxis Merge save theirs to a file, and Beyond Compare lets you choose which kinds.
11. **Semantic three-way:** OxideMerge's three-way Semantic view lists each JSON, XML, TOML or YAML path that changed. *Use left* and *Use right* resolve one path; *Merge non-conflicting changes* applies all that changed on one side only, in one undoable edit. These include array elements that one side added, removed or moved, when a key names every element. Without such a key they are left for review, as are conflicts, ambiguous matches and added or removed XML elements ([semantic comparison](user-guide.adoc#semantic)).
12. **Araxis Merge 2026.1** removed its Perforce, Subversion and FTP plugins. It is still the external comparison and merge tool of Perforce and Subversion clients, which is what its ✅ in those integration rows reflects. Archives, patches, padded text, JSON formatting and workspaces are in Merge for Windows only.
13. **Color themes:** OxideMerge edits, exports and imports themes, ships 26 (two for color-blind readers) and can follow KDE Plasma's colors ([theme editor](user-guide.adoc#theme-editor)); *High contrast* is an option of its own. WinMerge picks a light and a dark scheme, saves the current colors as a scheme file and changes single colors. Beyond Compare changes the color of each element, and exports and imports the colors as settings. Meld chooses among GtkSourceView schemes and documents no editor. Araxis Merge changes fonts and colors, separately for light and dark, and documents no theme files.
14. **Renamed and moved files:** OxideMerge finds them by their contents in a synchronization preview, where a mirror moves them instead of copying and deleting, and in a release summary, which also suspects renames with edits. The folder list shows such a file as one item on each side, and an automatic folder merge has no renames.
15. **Files with different names:** all rated products open two files that you select. OxideMerge also keeps them as a pair in the folder comparison; Beyond Compare does so in Pro. The Araxis macOS manual does not describe it.
16. **Synchronization:** OxideMerge's two-way synchronization compares both folders with a common ancestor folder, so it can tell a deleted file from a new one. Beyond Compare's *Update Both* copies newer files and files on one side only to the other side; its Folder Merge (Pro) uses an ancestor. Beyond Compare's snapshots keep names, dates and sizes of a folder to compare with later; OxideMerge's saved folder reviews keep file contents, which is another thing.
17. **Images:** *Blink / swipe* asks whether the images can replace each other in place, by themselves or under a divider; switching by hand is ◐. OxideMerge's *Line up moved rows* is off by default, and leaves images of other widths, or from about 11,000 rows, as they are ([images](user-guide.adoc#image-comparison)). WinMerge's *Ins/Del Detection* looks for inserted rows or columns; its manual names the setting and does not explain it. Beyond Compare moves one image over the other by hand.
18. **JSON, XML and YAML in other products** are reformatted, and in part sorted, before a text comparison: WinMerge through plugins, Beyond Compare through downloadable formats, Araxis Merge by itself. That is ◐ here; ✅ is for comparing the structure. *Ignored paths, keys and tolerances by path*: WinMerge's `jq` and `yq` plugins can cut a part out of a file before it is compared (◐).
19. **Languages and shortcuts:** OxideMerge has eleven languages. Beyond Compare has five on Windows and macOS and English on Linux. Araxis Merge cannot change its shortcuts, and its macOS manual shows how to do so in the system's settings (◐).
20. **Recovery and Meld's ◐ cells:** OxideMerge restores unsaved edits after a crash when *Keep unsaved work for recovery* is on, which it is not by default ([recovery](user-guide.adoc#recovery)). Araxis Merge for Windows can save the workspace every few seconds and reopen it; its manual does not say that unsaved edits are kept. Meld ignores the case of file names, not of text.
21. **Very large files:** the row asks whether two files can be shown side by side without being held in memory. Beyond Compare [compares](https://www.scootersoftware.com/kb/maxfilev3) texts of up to 500 MB and bytes of up to 700 MB. Araxis Merge names files of 100 MB and more, with the memory they take. WinMerge can compare large files in a folder by their bytes, which tells only whether they are the same. OxideMerge compares two text or binary files this way, read-only; three-way comparisons, documents and workbooks are always loaded ([very large files](user-guide.adoc#large-files)).
22. **Tables:** OxideMerge has tolerances and statistics for each column of two tables matched by key ([table profiles](user-guide.adoc#table-profiles)), and compares the formulas of Excel files, not those of `.ods` files. Beyond Compare sets a tolerance for each column; its *Table Compare Info* "displays comparison statistics", without saying which (◐). For formulas it has a format to download, which needs Excel on Windows. Araxis Merge has one tolerance for all numbers of a file.
23. **Programs and firmware:** WinMerge can run `dumpbin` of Visual Studio on a program, and Araxis Merge for macOS `otool`, and compare what they print as text (◐). Araxis Merge pairs the records of Intel HEX files by their control data, so data cut into other records differs; it does not mention S-records (◐). OxideMerge compares the bytes at each address, and the sections and symbols of linker maps, from the command line only; its window lists the sections and symbols that differ in ELF, PE and Mach-O programs. Machine code is not disassembled ([firmware and programs](user-guide.adoc#firmware-comparison)).
24. **Policies:** the command lines of WinMerge and Beyond Compare return whether files are the same, and that of Araxis Merge the number of merge conflicts, which *Batch / scripted comparison* covers. This row asks for rules of your own on what a release has to meet, with a report ([policies](user-guide.adoc#policies)).
25. **Changes in the folder list:** WinMerge's *Differences* column and Araxis Merge's *Changes* column count the differences in each file; Araxis Merge shows *≥1* where it did not count them. Beyond Compare gives such figures in a report of the selected files, not in the list. OxideMerge's *Changes* column gives the share of the lines or bytes that changed, for folders too, and the number of differences. It measures text files of up to 50,000 lines and 1 MiB, and shows why a file has no value ([folder comparison](user-guide.adoc#folder-comparison)).

## Sources

OxideMerge:

- [OxideMerge README](https://github.com/kuopinghsu/OxideMerge/blob/main/README.md)
- [OxideMerge CHANGELOG](https://github.com/kuopinghsu/OxideMerge/blob/main/CHANGELOG.md)
- [OxideMerge User Guide](https://github.com/kuopinghsu/OxideMerge/blob/main/docs/user-guide.adoc)
- [OxideMerge Supported Formats](https://github.com/kuopinghsu/OxideMerge/blob/main/docs/supported-formats.md)
- [OxideMerge Analysis Guide](https://github.com/kuopinghsu/OxideMerge/blob/main/docs/analysis-guide.md)

WinMerge:

- [About WinMerge (feature list)](https://winmerge.org/about/)
- [WinMerge 2.16 Manual](https://manual.winmerge.org/en/): [Comparing and merging folders](https://manual.winmerge.org/en/Compare_dirs.html), [Comparing in table format](https://manual.winmerge.org/en/Compare_table.html), [Comparing images](https://manual.winmerge.org/en/Compare_images.html), [Comparing web pages](https://manual.winmerge.org/en/Compare_webpages.html), [Plugins](https://manual.winmerge.org/en/Plugins.html), [Configuration (rename/move detection, backup files, color schemes and colors)](https://manual.winmerge.org/en/Configuration.html), [Using WinMerge with other tools (version control)](https://manual.winmerge.org/en/Version_control.html), [FAQ (printing, patches, line endings, OpenOffice files)](https://manual.winmerge.org/en/Faq.html), [Command line](https://manual.winmerge.org/en/Command_line.html)
- [Quick start](https://manual.winmerge.org/en/Quick_start.html) and [Comparing files](https://manual.winmerge.org/en/Compare_files.html): selecting files to compare, merge results, conflict files
- [WinMerge change log](https://github.com/WinMerge/winmerge/blob/master/Docs/Users/ChangeLog.md): 2.16.60.2, November 27, 2026; dark mode since 2.16.51; *Compare Non-horizontally* (2.15.2), Excel sheets as HTML (2.16.26), encrypted 7z archives (2.16.7, 2.16.39), the wipe effect (2.16.55)
- [WinMerge color schemes shipped](https://github.com/WinMerge/winmerge/tree/master/ColorSchemes): Default, Midnight, Modern, Solarized Dark, Solarized Light, Twilight and VS Dark

Meld:

- [Meld home page (features, platforms, version control, current release)](https://meldmerge.org/)
- [Meld Help: Getting started comparing folders](https://help.gnome.org/meld/folder-mode.html)
- [Meld Help: Synchronization Points](https://help.gnome.org/meld/syncpoints.html)
- [Meld Help: Meld's preferences (line endings in folder comparisons)](https://help.gnome.org/meld/preferences.html)
- [Meld Help: Filtering out files (case of file names)](https://help.gnome.org/meld/file-filters.html) and [Viewing version-controlled files](https://help.gnome.org/meld/vc-mode.html)
- [Meld Help: Things that Meld doesn't do](https://help.gnome.org/meld/missing-functionality.html)
- [Meld 3.23.0 release notes (image comparison)](https://download.gnome.org/sources/meld/3.23/meld-3.23.0.news)
- [Meld NEWS (dark theme preference, style schemes, text wrapping, blank comparisons)](https://github.com/GNOME/meld/blob/main/NEWS) and [Meld's style schemes](https://github.com/GNOME/meld/tree/main/data/styles), from the GitHub mirror of its repository

Beyond Compare:

- [Standard vs. Pro](https://www.scootersoftware.com/kb/editions)
- [Feature list by version](https://www.scootersoftware.com/kb/feature_compare): BC5 to BC2, with the Pro-only features marked
- [Beyond Compare 5 Help](https://www.scootersoftware.com/v5help/index.html): the current manual, covering Standard and Pro
- [Beyond Compare 4 User Guide (PDF)](https://www.scootersoftware.com/BC4Help.pdf): Folder Sync, Table Compare, scripting reference (`folder-report layout:xml`, `text-report layout:patch`); version 4, so recheck these against the version 5 help
- [Running Beyond Compare from removable media](https://www.scootersoftware.com/kb/removablemedia)
- [Picture Compare: How to Compare (tolerance, mismatch range and blend modes)](https://www.scootersoftware.com/v5help/pix_how_to_compare.html)
- [Picture Compare commands (Blend Toggle)](https://www.scootersoftware.com/v5help/commandspix.html)
- [Understanding the Folder Compare display](https://www.scootersoftware.com/v5help/dir_understanding_the_display.html) and [Scripting reference (report layouts, among them statistics)](https://www.scootersoftware.com/v5help/scripting_reference.html)
- [Folder Compare commands (Compare To, Align With)](https://www.scootersoftware.com/v5help/commandsdir.html), [How to sync folders](https://www.scootersoftware.com/v5help/dir_sync_how_to_sync.html), [Saving snapshots](https://www.scootersoftware.com/v5help/dlgsnapshot.html) and [Subversion profiles](https://www.scootersoftware.com/v5help/profilesvn.html)
- [Text format conversion](https://www.scootersoftware.com/v5help/formattextconversion.html) and [Additional file formats](https://www.scootersoftware.com/kb/moreformats?version=5&platform=Windows): JSON, XML, HTML, PowerPoint, OpenDocument and Excel with formulas, as downloads
- [Table Compare: Column Handling (tolerance of a column)](https://www.scootersoftware.com/v5help/dlgtablecolhandling.html), [Table Compare commands](https://www.scootersoftware.com/v5help/commandstable.html), [Max File Size](https://www.scootersoftware.com/kb/maxfilev3) and [Command Line Reference](https://www.scootersoftware.com/v5help/command_line_reference.html)
- [Exporting settings](https://www.scootersoftware.com/v5help/dlgexport.html) and [Alternate color schemes](https://www.scootersoftware.com/kb/morecolors)
- [Archive Files](https://www.scootersoftware.com/v5help/archive_files.html): formats and packer plug-ins
- [Appearance Options](https://www.scootersoftware.com/v5help/optionscolor.html) (light or dark theme), [File View Color, Font Options](https://www.scootersoftware.com/v5help/optionsfilecolor.html) and [Folder View Color, Font Options](https://www.scootersoftware.com/v5help/optionsdircolor.html)
- [Beyond Compare 5 change log](https://www.scootersoftware.com/download/v5changelog): 5.2.8, build 33052; interface languages of each system on the [download page](https://www.scootersoftware.com/download)

Araxis Merge:

- [Feature summary and differences between editions](https://www.araxis.com/merge/features.en)
- Manual for Windows ([contents](https://www.araxis.com/merge/windows/index.en)): [text files](https://www.araxis.com/merge/windows/comparing-text-files.en), [images](https://www.araxis.com/merge/windows/comparing-image-files.en), [folders (the *Changes* column)](https://www.araxis.com/merge/windows/comparing-folders.en), [launching file comparisons](https://www.araxis.com/merge/windows/launching-file-comparisons.en), [saving options](https://www.araxis.com/merge/windows/dialog-options.en), [workspaces for recovery](https://www.araxis.com/merge/windows/dialog-options-application.en), [archives](https://www.araxis.com/merge/windows/dialog-options-folder-comparisons.en), [JSON formatting](https://www.araxis.com/merge/windows/dialog-options-text-comparisons-formatting.en), [filter programs](https://www.araxis.com/merge/windows/dialog-options-file-comparisons-file-types-edit.en), [Git plugin](https://www.araxis.com/merge/windows/plugin-git.en), [FAQ](https://www.araxis.com/merge/windows/frequently-asked-questions.en)
- Manual for macOS ([contents](https://www.araxis.com/merge/macos/index.en)): [text files](https://www.araxis.com/merge/macos/comparing-text-files.en), [images](https://www.araxis.com/merge/macos/comparing-image-files.en), [folders](https://www.araxis.com/merge/macos/comparing-folders.en), [saving settings](https://www.araxis.com/merge/macos/dialog-settings.en), [filter programs](https://www.araxis.com/merge/macos/dialog-settings-file-comparisons-file-types.en), [custom shortcuts](https://www.araxis.com/merge/macos/keyboard-shortcuts.en)
- [Release notes](https://www.araxis.com/merge/release-notes.en): 2026.1, including the removal of the Perforce, Subversion and FTP plugins

**Publication caution:** every competitor cell reflects that vendor's documentation on the review date above. Recheck product versions, editions and operating-system support against current official sources before publishing comparative marketing claims.
