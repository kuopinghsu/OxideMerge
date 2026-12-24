# Supported formats

English | [繁體中文](supported-formats.zh-TW.md)

This is the reference for which files OxideMerge compares, how it compares them, and which of
them it can edit and save. It describes the `main` branch, 0.9.13 (unreleased); it was checked
against the program on December 21, 2026. The [user guide](user-guide.adoc) explains how to use
each view; this page links to its chapters rather than repeating them. When this page and the
program disagree, the program is right and this page is a bug.

Reading a format is not the same as editing it. Most document formats are *extracted*:
OxideMerge compares the text, values or structure it reads from them, read-only, not the file
as the program that made it shows it.

The README, the user guide and the [feature comparison](OxideMerge_Feature_Comparison.md) take what
they say about a format from here. `make docs-check` compares the extensions on this page with the
program's own lists, and opens every pair in [Samples to try](#samples-to-try).

## How a file's compare type is chosen

When you open files in the window, the first rule that fits decides the compare type:

1. A URL, every side a local `.html` or `.htm` file, or *Compare as → Web page* (`-t web`):
   [web page](#web-pages).
2. Every side is a folder: folder comparison. When only some are, the file of the same name in each
   folder is compared.
3. Every side is an [archive](#archives) that no converter claims: the archives are unpacked and
   compared as folders.
4. Every side has an [image](#images) extension, and no [unpacker plugin](user-guide.adoc#unpackers)
   reads them all: image comparison.
5. A side that no converter claims has a NUL byte in its first 8 KiB, and no UTF-16 byte-order
   mark: [binary](#binary-files) comparison. A file with an image extension does not count, so an
   image and a text file are compared as text.
6. Everything else is compared as [text](#text). A file that a converter claims (an
   [unpacker plugin](user-guide.adoc#unpackers) first, then a format OxideMerge
   [extracts](#documents-workbooks-and-presentations) itself) is compared as the text the
   converter produces.

`-t text`, `-t binary`, `-t image` and `-t web` (also *Compare as* in the window) force a type.
Table, Formatted, Semantic and Tree are views of a text comparison, chosen above the panes; on the
command line, `--semantic` produces a structured report.

The command line without a window (`--cli`, `--report`, `--patch`) follows the same rules, with two
differences. An archive can also be compared with a folder. An image that cannot be read is compared by
its bytes, with a note, unless `-t image` asks for an image: that is an error.

A merge with a result file (`-o`, or one that a version control system starts) works on the files
themselves, because text read out of a document cannot be saved as a document. A document,
workbook, presentation or ELF program opens as bytes, a notebook as its JSON text, and a web page as
its HTML source. Archives still open as folders, and no result is written for them: the merge stays
unresolved.

## Format summary

OxideMerge reads everything in this table itself, without another program. Each row compares two
or three files.

| Files | Opens as | What is compared | Edit and save | Three-way merge | Reports |
|---|---|---|---|---|---|
| [Text](#text), source code and anything not listed below | Text | Lines, and the words in them | Yes | Automatic, then by hand | Text |
| [Tables](#tables): `.csv`, `.tsv`, `.tab` | Table | Rows and cells; by key with two files | Yes, cell by cell | As text | Text |
| [Structured data](#structured-data): JSON, XML, TOML, YAML | Text; *Semantic* and, with two files, *Tree* on request | Lines, or values by their path | Yes; *Semantic* copies values | As text, or the changes *Semantic* finds no conflict in | Text, analysis |
| [Documents](#documents-workbooks-and-presentations): Word, PDF | Formatted | Extracted text, or blocks | No | No | Text |
| [Documents](#documents-workbooks-and-presentations): OpenDocument text, RTF | Text | Extracted text | No | No | Text |
| [Workbooks](#documents-workbooks-and-presentations): Excel, OpenDocument | Table | Stored cell values | No | No | Text |
| [Presentations](#documents-workbooks-and-presentations): PowerPoint | Formatted | Extracted text, or blocks | No | No | Text |
| [Jupyter notebooks](#jupyter-notebooks) | Text | Cell sources, without outputs | No | As the JSON file, with `-o` | Text |
| [ELF programs](#elf-programs), libraries and objects | Text | Headers, sections and symbols | No | No | Text |
| [Binary files](#binary-files): any other | Hexadecimal | Bytes | Yes, byte by byte | By hand | None |
| [Images](#images): PNG, JPEG, GIF, BMP, ICO, TIFF, WebP, TGA, Netpbm | Image | Pixels | Copied regions; [JPEG with a slight loss](#images) | By hand | None |
| [Archives](#archives): ZIP-based, TAR, 7z | Folder | The files in them | Yes, written back | As folders, without `-o` | Folder |
| [Archives](#archives): RAR, signed packages | Folder | The files in them | No | No | Folder |
| [Web pages](#web-pages) | Web page | Blocks, visible text, source or downloaded files | No | As HTML source, with `-o` | Text or folder |

*Reports* names a row of [Reports by compare type](#reports-by-compare-type). Legacy Office files
(`.doc`, `.xls`, `.ppt`) and OpenDocument presentations (`.odp`) are not extracted; see
[Formats that need a plugin](#formats-that-need-a-plugin).

## Text

- **Detection:** the default for every file that no rule above claims.
- **Encodings:** a UTF-8, UTF-16LE or UTF-16BE byte-order mark is honored. Otherwise a file that
  is valid UTF-8 is read as UTF-8, and any other file's encoding is guessed. Choosing another
  encoding for a pane reads the file again in it. Saving keeps each file's line endings, encoding
  and byte-order mark.
- **Size:** there is no fixed limit. Opening 32 MiB or more in total loads in the background. Two files that
  would take more than about 2 GiB of memory, some 580 MB together, are compared in parts and
  read-only; see [Comparing very large files](user-guide.adoc#large-files).
- **Views:** side by side or inline; the inline view cannot be edited.
- **Merge:** three-way merge into the middle pane or a separate output; see
  [Merging files](user-guide.adoc#merging) and [Drafts and finalized merges](user-guide.adoc#safe-merge).
- **Guide:** [Comparing text](user-guide.adoc#text-comparison).

## Tables

- **Detection:** `.csv` (delimiter detected), `.tsv` and `.tab` (tab). For `.csv`, an Excel
  `sep=` first line decides; otherwise comma, semicolon, tab and `|` are scored over the first 20
  non-blank lines, and a comma wins a tie.
- **View:** the Table view opens by default. Two or three files are compared row by row; *key
  columns* match rows of two files by key, positionally above 2,000,000 records. `--table` on the
  command line matches larger ones by key too.
- **Rules for columns:** a [table profile](user-guide.adoc#table-profiles) sets tolerances, units,
  date formats and other column names. `--table` compares by record on the command line.
- **Edit:** cells of a CSV or TSV file can be edited and saved; the quotes and line endings outside
  the edited field stay as they were. Workbooks shown as tables are read-only.
- **Reports:** key-matching findings are added to HTML, slideshow and XML text reports.
- **Guide:** [Comparing tables](user-guide.adoc#table-compare) and
  [Key columns](user-guide.adoc#table-keys).

## Structured data

- **Detection:** by extension, and for JSON and XML also by content.
  - JSON: `.json`, `.geojson`, `.jsonl`, `.har`, `.ipynb` (when not extracted), `.webmanifest`, or
    text that starts with `{` or `[` and parses as JSON.
  - XML: `.xml`, `.xsd`, `.xsl`, `.xslt`, `.svg`, `.xaml`, `.csproj`, `.vbproj`, `.vcxproj`,
    `.props`, `.targets`, `.resx`, `.nuspec`, `.wsdl`, `.pom`, `.plist`, `.config`, `.manifest`,
    `.rss`, `.atom`, `.gpx`, `.kml`, or text that starts with `<?xml`. HTML is not treated as XML.
  - TOML: `.toml`. YAML: `.yaml`, `.yml`.
  - `--semantic` on the command line goes by the first file: `.xml`, `.toml`, `.yaml` and `.yml` are
    read as such, and any other file as JSON. `--format` names another format.
- **Views:** text by default. *Semantic* (two or three files) compares structure; *Tree* (two
  files) shows one aligned tree.
- **Edit:** the text view edits as text. The Semantic view copies one value, or in a three-way
  comparison merges the non-conflicting changes, only when the edited file parses to exactly the
  expected structure; conflicts and ambiguous matches are left for review, and so are added,
  removed and moved array elements without a matching key.
- **Rules and checks:** a [semantic profile](user-guide.adoc#semantic-profiles) sets ignored paths,
  array keys and tolerances. JSON, YAML and TOML can be checked against a
  [JSON Schema](user-guide.adoc#schema-check), also as a condition for finalizing a merge.
- **Limits:** 16 MiB per file (4 MiB for TOML and YAML), 100,000 nodes and 64 levels; one YAML
  document per file, without aliases, complex keys or custom tags; no XML DTDs, external entities
  or XML 1.1. A `.jsonl` file of more than one record is not one JSON document, so only its text is
  compared.
- **Guide:** [Semantic comparison](user-guide.adoc#semantic), [Tree view](user-guide.adoc#tree)
  and the [analysis guide](analysis-guide.md) for the exact rules.

## Documents, workbooks and presentations

Read without another program, through built-in readers. Every extracted view is read-only and
compare-only: the original file is never written.

| Format | Extensions | Default view | Formatted view |
|---|---|---|---|
| Word | `.docx`, `.docm`, `.dotx`, `.dotm` | Formatted | Yes |
| OpenDocument text | `.odt` | Text | No |
| Rich Text | `.rtf` | Text | No |
| PDF | `.pdf` | Formatted | Yes (tagged PDFs; *Formatted (inferred)* for untagged PDFs with text) |
| Excel | `.xlsx`, `.xlsm`, `.xltx`, `.xltm` | Table, a tab for each sheet | Yes |
| OpenDocument spreadsheet | `.ods` | Table, a tab for each sheet | No |
| PowerPoint | `.pptx`, `.pptm`, `.potx` | Formatted | Yes |

- **What is compared:** the text, cell values and structure the reader extracts, not page layout,
  fonts, fills, borders, charts or drawing order. Workbooks compare stored cell values; the formulas,
  merged ranges and number formats of Excel files are compared apart from them, in
  [*Formulas and Formats*](user-guide.adoc#table-profiles) and with `--table`. Macros and slide notes are not compared. The Formatted view shows headings, emphasis, lists,
  links, tables and pictures (as a description and content fingerprint) side by side, and needs
  every side to be the same kind.
- **Around the text:** the readers differ in what they take from around the text itself:

  | | Comments | Footnotes | Headers and footers | Deleted text of tracked changes |
  |---|---|---|---|---|
  | Word | Left out | Left out | Left out | Left out |
  | OpenDocument text | Compared | Compared | Left out | Left out |
  | Rich Text | Left out | Compared | Compared | Left out |
  | Excel | Left out | – | Left out | – |
  | OpenDocument spreadsheet | Compared, in their cell | – | Left out | – |

- **PDF:** a PDF records where glyphs go, not words, so columns, tables and ligatures may not come
  out as they look. Encrypted PDFs are refused. A scan without a text layer needs OCR first.
- **Merge:** none. A merge with `-o` compares the bytes, and an automatic folder merge takes such a
  file whole: one changed on both sides is a conflict.
- **Limits:** 16 MiB of extracted text (the rest is cut, with a note; a presentation is refused
  instead); 64 MiB for one part of a ZIP-based document; 256 MiB for a PDF or RTF file; for PDF also
  20,000 pages, 500,000 objects, 128 MiB per stream and 1 GiB decoded in all; for workbooks 16,384
  columns and 1,048,576 rows, and 100,000 rows and 1,024 columns per sheet in the Formatted view.
- **Turning it off:** *Read documents, presentations, spreadsheets and ELF files as text* in
  *Options → Plugins* leaves these files to the other rules: a ZIP-based document then opens as an
  [archive](#archives), and a notebook as JSON text.
- **Guide:** [Documents, spreadsheets and programs](user-guide.adoc#documents),
  [Formatted view](user-guide.adoc#documents-formatted) and
  [limits](user-guide.adoc#documents-limits).

## Jupyter notebooks

- **Detection:** `.ipynb`.
- **What is compared:** each cell's source, labeled as a code, Markdown or raw cell. Outputs,
  execution counts and other run metadata are left out, so a notebook run again unchanged compares
  equal. A notebook that cannot be extracted is compared as its JSON text.
- **Limits:** 20,000 cells. Read-only; it is not a notebook merge editor. `git mergetool` merges a
  notebook as the JSON file it is, so the result stays a valid notebook.

## ELF programs

- **Detection:** `.so`, `.o`, `.ko`, `.elf`, `.axf`, and a file with no extension that starts with
  the ELF magic bytes.
- **What is compared:** headers, sections and symbols, as text; not machine code. Two files whose
  extracted text is the same are not reported as identical for that reason alone.
- **Limits:** 4,096 sections and 100,000 symbols. Read-only; compare the bytes with
  *Compare as → Binary*.
- **By address, section and symbol:** `--firmware` compares ELF, PE, COFF and Mach-O programs, Intel
  HEX, Motorola S-record and raw images, and linker maps from the command line (0.9.13). See
  [Compare firmware and programs](user-guide.adoc#firmware-comparison).

## Binary files

- **Detection:** a NUL byte in the first 8,192 bytes, unless the file starts with a UTF-16
  byte-order mark, or *Compare as → Binary* (`-t binary`).
- **View:** side-by-side hexadecimal with a text column. *Moved blocks* marks equal bytes at different
  offsets: data shifted up to 128 bytes by an insertion or deletion, and blocks of at least 16
  bytes moved farther or swapped.
- **Edit:** overwrite or insert bytes, copy differences, and save.
- **Size:** the whole file is read into memory. Two files of more than 2 GiB together are compared in
  parts and read-only; see [Comparing very large files](user-guide.adoc#large-files).
- **Reports:** none, except HTML and JSON for files compared in parts; `--cli` prints up to 100
  differing ranges.
- **Guide:** [Comparing binary files](user-guide.adoc#binary-comparison).

## Images

- **Detection:** `.png`, `.jpg`, `.jpeg`, `.gif`, `.bmp`, `.ico`, `.tif`, `.tiff`, `.webp`, `.tga`,
  `.pnm`, `.ppm`, `.pgm`, `.pbm`, by extension only, and only when every side has one. SVG is XML
  and opens as text; see the next point.
- **SVG files as images:** *Compare as → Image*, also a button above the text, or `-t image` draws
  them and compares the drawings, which are read-only: an SVG file is edited and merged as text.
  - *Size:* a drawing whose longest side is under 2,048 pixels is enlarged by a whole number, at most
    128 times, and one over 4,096 pixels is made smaller, by the same factor on every side. The header
    shows both sizes, such as `96×64 → 2112×1408`. Compared with a picture of another format, a small
    drawing is not enlarged.
  - *Text* is drawn with the fonts installed on this computer, so another computer may show other pixels.
  - *Pictures in it* are drawn when they are inside the file, or are linked files in its folder or below.
    A link to anywhere else is not followed, and nothing is fetched. A message names what is not drawn.
  - *Left out:* scripts, animations and HTML inside the drawing.
- **Views:** side by side, overlay, swipe, blink and difference, for two or three images.
  *Line up moved rows* lines up rows of two images of the same width.
- **Command line:** `--cli` prints how many pixels differ and each region's size and place, with the
  threshold and the other settings of *Options → Image / Binary*. Images of two sizes always count as
  different there. Files with the same pixels and other bytes are identical, with a note: only what the
  next point names is compared. For the bytes, use `-t binary`.
- **What is compared:** pixels at 8 bits per channel, so smaller differences in a 16-bit image do
  not show. Only the first frame of an animation, the first page of a TIFF file and the largest picture
  of an icon are read. The file's metadata is not: an EXIF rotation is not applied.
- **Size:** an image is read whole, whatever its format, and takes 4 bytes of memory for each pixel. One that takes more than 512 MB as its file holds it, such as 178 megapixels of colors at
  8 bits, is refused. Two images of 100 megapixels take about 900 MB (0.9.13). An image with a side of
  more than 4,096 pixels is drawn from tiles, so it may be longer than the graphics card can take.
- **Edit:** copy the current difference or a region to the other side, then save. Saving encodes
  the whole image again in the format its extension names, at 8 bits per channel and with only the
  frame, page or picture that was read. Of its metadata only a JPEG file keeps any:

  | Format | Saving |
  |---|---|
  | `.png`, `.bmp`, `.tif`, `.tiff`, `.webp`, `.tga` | Without loss |
  | `.gif` | With at most 256 colors |
  | `.ico` | Up to 256 × 256 pixels; a larger one is refused |
  | `.pnm`, `.ppm`, `.pgm`, `.pbm` | Without loss, as the kind of Netpbm file it was, in plain text or binary (`P1` to `P7`). A gray or colored area copied into a bitmap, or a colored one into a graymap, makes it the kind that can hold it, under the same name |
  | `.jpg`, `.jpeg` | With a slight loss, at the quality the file had (at least 75). Keeps the color profile and the EXIF data, such as the rotation; the small preview in the EXIF data is not drawn again. A CMYK file becomes RGB |

  JPEG and Netpbm files other than PAM have no transparency: what is transparent becomes white.
  Every pixel of a saved JPEG file may differ a little from before, which *Color distance threshold*
  can leave out of the comparison.

- **Reports:** none.
- **Guide:** [Comparing images](user-guide.adoc#image-comparison).

## Archives

Archives open as folders. What can be written back:

| Format | Extensions | Write back |
|---|---|---|
| ZIP and ZIP-based | `.zip`, `.jar`, `.war`, `.ear`, `.aar`, `.epub`, `.nupkg`, `.vsix`, `.whl`, `.xws` | Yes |
| ZIP-based documents | `.docx`, `.xlsx`, `.pptx`, `.odt`, `.ods`, `.odp` | Yes, when not [extracted](#documents-workbooks-and-presentations) |
| Signed packages | `.apk`, `.ipa`, `.appx`, `.msix`, `.crx`, `.xpi`, and any ZIP that holds a signature (a signed JAR, NuGet, VSIX or wheel package, or a signed Office, OpenDocument or EPUB file) | No: a change would break the signature |
| TAR | `.tar`, `.tar.gz`, `.tgz`, `.tar.bz2`, `.tbz2`, `.tbz`, `.tar.xz`, `.txz`, `.tar.zst`, `.tzst` | Yes |
| 7z | `.7z` | Yes |
| RAR | `.rar` (up to RAR 7, solid archives included) | No: the UnRAR licence forbids writing RAR |

- **Detection:** by name, and by content for a renamed ZIP or gzip-compressed TAR. An archive
  recognized by content alone is read-only.
- **Passwords:** ZIP (ZipCrypto and WinZip AES), 7z and RAR. A written archive stays encrypted with
  the same password. On the command line, `OXIDEMERGE_ARCHIVE_PASSWORD` gives it.
- **Nesting:** an archive inside an archive is unpacked too, and can be written back only when every
  archive around it can.
- **Limits:** 8 GiB and 500,000 entries unpacked. Archives split into parts (`.zip.001`, `.7z.001`,
  `.part1.rar`) are not supported. A ZIP with two entries of the same name is read-only.
- **Merge:** three archives merge as three folders do, into the middle one, which is written when you
  save. A merge with `-o` writes no result.
- **Guide:** [Archives](user-guide.adoc#archives), [Saving archives](user-guide.adoc#archives-saving)
  and [Read-only archives](user-guide.adoc#archives-read-only).

## Web pages

- **Detection:** `http://` and `https://` URLs, local `.html` and `.htm` files, or *Compare as → Web
  page* (`-t web`). Two or three pages.
- **Modes:** *Formatted* (the default: each page as Markdown, shown formatted), *Text* (the visible
  text), *HTML source* and *Resource tree* (the downloaded files, compared as folders).
- **Not supported:** scripts do not run, so content they add is missing; cookies and logins are not
  supported; content inside frames is not compared. Pages on this computer or a private network are
  flagged.
- **Limits:** 50 MiB per page, 20 MiB per resource, 400 resources, a 30-second timeout.
- **Edit:** read-only.
- **Guide:** [Comparing web pages](user-guide.adoc#web-comparison).

## Reports by compare type

| Compare | Report formats |
|---|---|
| Text: text, tables, structured data, documents, notebooks and ELF programs (as text) | HTML, HTML slideshow, PDF, XML; patches |
| Folder: folders and archives | HTML (optionally with each file's differences), PDF, XML, CSV, plain text; patches |
| Web pages | In the window, as text in the *Text* and *HTML source* modes, as a folder in *Resource tree*, and none in *Formatted*; on the command line, as text |
| Analysis: `--semantic` and other analyses | JSON, HTML or XML analysis reports; JSON Patch and JSON Merge Patch for two JSON files |
| Two files compared in parts, text or binary | HTML, JSON; patches for text |
| None: other binary files, images | `--cli` lists the byte ranges, or the regions of an image, that differ: up to 100 |

See [Reports](user-guide.adoc#reports) and [Analysis commands](user-guide.adoc#analysis-command-line).

## Formats that need a plugin

These are not read built-in. An [unpacker plugin](user-guide.adoc#unpackers) can convert them to
text with a program you install yourself:

- Legacy Word `.doc`, Excel `.xls` and PowerPoint `.ppt`, OpenDocument presentations `.odp`, and
  other formats Apache Tika reads (the disabled *Apache Tika* preset).
- A PDF or Word file through your own converter (the *pdftotext* and *Pandoc* presets) instead of
  the built-in reader.

Without a plugin, `.odp` opens as a ZIP [archive](#archives), and a legacy Office file usually
opens as a [binary file](#binary-files).

## Samples to try

A pair of small files for each family, in [`samples`](../samples/README.md). Open both in the
window, or give both paths on the command line. Windows and macOS programs open as bytes, and
linker maps as text; `--firmware` compares them by section and symbol.

| Files | Left and right sample | Opens as |
|---|---|---|
| Source code | `left/src/inventory.py`, `right/src/inventory.py` | Text |
| CSV | `tables/orders-left.csv`, `tables/orders-right.csv` | Table |
| TSV | `left/data/measurements.tsv`, `right/data/measurements.tsv` | Table |
| JSON | `left/config/app.json`, `right/config/app.json` | Text |
| JSON Lines | `left/formats/events.jsonl`, `right/formats/events.jsonl` | Text |
| XML | `xml/catalog-left.xml`, `xml/catalog-right.xml` | Text |
| SVG | `left/formats/gauge.svg`, `right/formats/gauge.svg` | Text |
| TOML | `left/config/service.toml`, `right/config/service.toml` | Text |
| YAML | `left/config/deploy.yaml`, `right/config/deploy.yaml` | Text |
| Word | `left/docs/report.docx`, `right/docs/report.docx` | Formatted |
| PDF | `left/docs/report.pdf`, `right/docs/report.pdf` | Formatted |
| OpenDocument text | `left/formats/notes.odt`, `right/formats/notes.odt` | Text |
| Rich Text | `left/formats/letter.rtf`, `right/formats/letter.rtf` | Text |
| Excel | `left/docs/budget.xlsx`, `right/docs/budget.xlsx` | Table |
| OpenDocument spreadsheet | `left/formats/stock.ods`, `right/formats/stock.ods` | Table |
| PowerPoint | `left/docs/slides.pptx`, `right/docs/slides.pptx` | Formatted |
| Jupyter notebook | `left/docs/report.ipynb`, `right/docs/report.ipynb` | Text |
| ELF program | `left/prog/prog.elf`, `right/prog/prog.elf` | Text |
| Windows program (PE) | `left/programs/units.exe`, `right/programs/units.exe` | Hexadecimal |
| Windows object file (COFF) | `left/programs/units.obj`, `right/programs/units.obj` | Hexadecimal |
| macOS program (Mach-O) | `left/programs/units`, `right/programs/units` | Hexadecimal |
| Linker map of GNU ld | `left/firmware/board.map`, `right/firmware/board.map` | Text |
| Linker map of LLVM lld | `left/firmware/board-lld.map`, `right/firmware/board-lld.map` | Text |
| Binary | `left/bin/firmware.bin`, `right/bin/firmware.bin` | Hexadecimal |
| PNG | `left/images/chart.png`, `right/images/chart.png` | Image |
| JPEG | `left/formats/gauge.jpg`, `right/formats/gauge.jpg` | Image |
| GIF | `left/formats/gauge.gif`, `right/formats/gauge.gif` | Image |
| BMP | `left/formats/gauge.bmp`, `right/formats/gauge.bmp` | Image |
| ICO | `left/formats/gauge.ico`, `right/formats/gauge.ico` | Image |
| TIFF | `left/formats/gauge.tif`, `right/formats/gauge.tif` | Image |
| WebP | `left/formats/gauge.webp`, `right/formats/gauge.webp` | Image |
| TGA | `left/formats/gauge.tga`, `right/formats/gauge.tga` | Image |
| Netpbm, colored | `left/images/gradient.ppm`, `right/images/gradient.ppm` | Image |
| Netpbm, gray | `left/formats/gauge.pgm`, `right/formats/gauge.pgm` | Image |
| ZIP | `left/archives/bundle.zip`, `right/archives/bundle.zip` | Folder |
| ZIP with the password `sample` | `left/formats/locked.zip`, `right/formats/locked.zip` | Folder |
| TAR | `left/formats/bundle.tar`, `right/formats/bundle.tar` | Folder |
| TAR with gzip | `left/formats/bundle.tar.gz`, `right/formats/bundle.tar.gz` | Folder |
| TAR with bzip2 | `left/formats/bundle.tar.bz2`, `right/formats/bundle.tar.bz2` | Folder |
| TAR with xz | `left/formats/bundle.tar.xz`, `right/formats/bundle.tar.xz` | Folder |
| TAR with Zstandard | `left/formats/bundle.tar.zst`, `right/formats/bundle.tar.zst` | Folder |
| 7z | `left/formats/bundle.7z`, `right/formats/bundle.7z` | Folder |
| RAR | `left/archives/bundle.rar`, `right/archives/bundle.rar` | Folder |
| Web page | `web/left.html`, `web/right.html` | Web page |

## Where this list comes from

For maintainers updating this page, the facts above come from:

| Topic | Source |
|---|---|
| Compare type order | `src/ui/app.rs` (`try_open`), `src/main.rs` (`-t`, console compare) |
| Extracted formats | `src/core/extract/mod.rs` (`EXTENSIONS` and limits), `src/core/extract/pdf.rs` |
| Formatted view | `src/ui/text_view.rs` (`formatted_kind`) |
| Tables | `src/core/table.rs`, `src/core/table_match.rs` |
| Structured data | `src/core/prettify.rs` (`JSON_EXTS`, `XML_EXTS`), `src/core/semantic.rs`, `src/core/semantic/` |
| Binary files | `src/core/text.rs` (binary detection), `src/core/binary.rs` |
| Images | `src/core/text.rs` (`IMAGE_EXTS`), `src/ui/image_view.rs` |
| Archives | `src/core/archive.rs` (`ZIP_EXTS`, `SUFFIXES`, `SIGNED_EXTS`, `writable`, `LIMITS`) |
| Web pages | `src/core/web.rs`, `src/core/web_markdown.rs` |
| Plugins | `src/core/unpacker.rs` (presets) |

Update this page and [its Traditional Chinese counterpart](supported-formats.zh-TW.md) together
when one of these changes. Tests in `src/i18n.rs` and `src/ui/format_tests.rs` compare the extensions,
the samples, what each image format saves and what `-o` opens with the program; read the rest again
by hand.
