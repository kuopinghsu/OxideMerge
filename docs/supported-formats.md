# Supported formats

English | [繁體中文](supported-formats.zh-TW.md)

This is the reference for which files OxideMerge compares, how it compares them, and which of
them it can edit and save. It describes the `main` branch, 0.9.13 (unreleased); it was checked
against the source on December 20, 2026. The [user guide](user-guide.adoc) explains how to use
each view; this page links to its chapters rather than repeating them. When this page and the
program disagree, the program is right and this page is a bug.

Reading a format is not the same as editing it. Most document formats are *extracted*:
OxideMerge compares the text, values or structure it reads from them, read-only, not the file
as the program that made it shows it.

## How a file's compare type is chosen

When you open files in the window, the first rule that fits decides the compare type:

1. A URL, every side a local `.html` or `.htm` file, or *Compare as → Web page* (`-t web`):
   [web page](#web-pages).
2. Every side is a folder: folder comparison.
3. Every side is an [archive](#archives) that no converter claims: the archives are unpacked and
   compared as folders.
4. Every side has an [image](#images) extension: image comparison.
5. A side that no converter claims has a NUL byte in its first 8 KiB, and no UTF-16 byte-order
   mark: [binary](#binary-files) comparison.
6. Everything else is compared as [text](#text). A file that a converter claims (an
   [unpacker plugin](user-guide.adoc#unpackers) first, then a format OxideMerge
   [extracts](#documents-workbooks-and-presentations) itself) is compared as the text the
   converter produces.

`-t text`, `-t binary`, `-t image` and `-t web` (also *Compare as* in the window) force a type.
Table, Formatted, Semantic and Tree are views of a text comparison, chosen above the panes; on the
command line, `--semantic` produces a structured report. The command line without a window
(`--cli`, `--report`, `--patch`) compares as web, binary or text; it does not choose an image
comparison by itself.

## Format summary

| Family | Opens as | Two / three files | Edit and save | Section |
|---|---|---|---|---|
| Plain text, source code, anything not listed below | Text | Both | Yes | [Text](#text) |
| `.csv`, `.tsv`, `.tab` | Text, in the Table view | Both; key matching two | Yes, cell by cell | [Tables](#tables) |
| JSON, XML, TOML, YAML | Text; Semantic and Tree on request | Both; Tree two | Text yes; Semantic copies values | [Structured data](#structured-data) |
| Word, OpenDocument text, RTF, PDF | Extracted text; Formatted for Word and PDF | Both | No (read-only) | [Documents](#documents-workbooks-and-presentations) |
| Excel and OpenDocument workbooks | Table view of the extracted sheets | Both | No (read-only) | [Documents](#documents-workbooks-and-presentations) |
| PowerPoint | Extracted text; Formatted | Both | No (read-only) | [Documents](#documents-workbooks-and-presentations) |
| Jupyter notebooks | Extracted cell sources | Both | No (read-only) | [Jupyter notebooks](#jupyter-notebooks) |
| ELF programs, libraries, objects | Extracted headers, sections and symbols | Both | No (read-only) | [ELF programs](#elf-programs) |
| Other binary files | Hexadecimal view | Both | Yes, byte by byte | [Binary files](#binary-files) |
| PNG, JPEG, GIF, BMP, ICO, TIFF, WebP, TGA, PNM | Image comparison | Both | Copy regions, then save | [Images](#images) |
| ZIP-based, TAR, 7z | Folder comparison of the contents | Both | Yes, written back into the archive | [Archives](#archives) |
| RAR, signed packages | Folder comparison of the contents | Both | No (read-only) | [Archives](#archives) |
| Web pages (`http://`, `https://`, `.html`, `.htm`) | Formatted page | Both | No (read-only) | [Web pages](#web-pages) |

"Both" means two-file and three-file comparisons. Legacy Office files (`.doc`, `.xls`, `.ppt`) and
OpenDocument presentations (`.odp`) are not extracted; see
[Formats that need a plugin](#formats-that-need-a-plugin).

## Text

- **Detection:** the default for every file that no rule above claims.
- **Encodings:** a UTF-8, UTF-16LE or UTF-16BE byte-order mark is honored. Otherwise a file that
  is valid UTF-8 is read as UTF-8, and any other file's encoding is guessed. Choosing another
  encoding for a pane reads the file again in it. Saving keeps each file's line endings, encoding
  and byte-order mark.
- **Size:** there is no fixed limit. Opening 32 MiB or more in total loads in the background.
- **Views:** side by side or inline; the inline view cannot be edited.
- **Merge:** three-way merge into the middle pane or a separate output; see
  [Merging files](user-guide.adoc#merging) and [Drafts and finalized merges](user-guide.adoc#safe-merge).
- **Guide:** [Comparing text](user-guide.adoc#text-comparison).

## Tables

- **Detection:** `.csv` (delimiter detected), `.tsv` and `.tab` (tab). For `.csv`, an Excel
  `sep=` first line decides; otherwise comma, semicolon, tab and `|` are scored over the first 20
  non-blank lines, and a comma wins a tie.
- **View:** the Table view opens by default. Two or three files are compared row by row; *key
  columns* match rows of two files by key, positionally above 2,000,000 records.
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
  - `--semantic` on the command line takes `.json`, `.xml`, `.toml`, `.yaml` and `.yml`, or the
    format given with `--format`.
- **Views:** text by default. *Semantic* (two or three files) compares structure; *Tree* (two
  files) shows one aligned tree.
- **Edit:** the text view edits as text. The Semantic view copies one value, or in a three-way
  comparison merges the non-conflicting changes, only when the edited file parses to exactly the
  expected structure; conflicts, ambiguous matches and moves are left for review.
- **Limits:** 16 MiB per file (4 MiB for TOML and YAML), 100,000 nodes and 64 levels; one YAML
  document per file, without aliases, complex keys or custom tags; no XML DTDs, external entities
  or XML 1.1.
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
  fonts, fills, borders, charts or drawing order. Formulas are not compared; workbooks compare
  stored cell values. Macros are not compared. The Formatted view shows headings, emphasis, lists,
  links, tables and pictures (as a description and content fingerprint) side by side, and needs
  every side to be the same kind.
- **PDF:** a PDF records where glyphs go, not words, so columns, tables and ligatures may not come
  out as they look. Encrypted PDFs are refused. A scan without a text layer needs OCR first.
- **Limits:** 16 MiB of extracted text (the rest is cut, with a note); 64 MiB for one part of a
  ZIP-based document; 256 MiB for a PDF or RTF file; for PDF also 20,000 pages, 500,000 objects and
  128 MiB per stream; for workbooks 16,384 columns and 1,048,576 rows, and 100,000 rows and 1,024
  columns per sheet in the Formatted view.
- **Turning it off:** *Read documents, presentations, spreadsheets and ELF files as text* in
  *Options → Plugins* leaves these files to the other rules: a ZIP-based document then opens as an
  [archive](#archives).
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

## Binary files

- **Detection:** a NUL byte in the first 8,192 bytes, unless the file starts with a UTF-16
  byte-order mark, or *Compare as → Binary* (`-t binary`).
- **View:** side-by-side hexadecimal with a text column. *Moved blocks* marks equal bytes at different
  offsets: data shifted up to 128 bytes by an insertion or deletion, and blocks of at least 16
  bytes moved farther or swapped.
- **Edit:** overwrite or insert bytes, copy differences, and save.
- **Size:** the whole file is read into memory.
- **Reports:** none; `--cli` prints up to 100 differing ranges.
- **Guide:** [Comparing binary files](user-guide.adoc#binary-comparison).

## Images

- **Detection:** `.png`, `.jpg`, `.jpeg`, `.gif`, `.bmp`, `.ico`, `.tif`, `.tiff`, `.webp`, `.tga`,
  `.pnm`, `.ppm`, `.pgm`, `.pbm`, by extension only, and only when every side has one. SVG is XML
  and opens as text.
- **Views:** side by side, overlay, swipe, blink and difference, for two or three images.
  *Line up moved rows* lines up rows of two images of the same width.
- **Edit:** copy the current difference or a region to the other side, then save. Saving encodes
  the whole image again in the format its extension names, so a JPEG loses quality each time it is
  saved; the automated tests save PNG.
- **Reports:** none.
- **Guide:** [Comparing images](user-guide.adoc#image-comparison).

## Archives

Archives open as folders. What can be written back:

| Format | Extensions | Write back |
|---|---|---|
| ZIP and ZIP-based | `.zip`, `.jar`, `.war`, `.ear`, `.aar`, `.epub`, `.nupkg`, `.vsix`, `.whl`, `.xws` | Yes |
| ZIP-based documents | `.docx`, `.xlsx`, `.pptx`, `.odt`, `.ods`, `.odp` | Yes, when not [extracted](#documents-workbooks-and-presentations) |
| Signed packages | `.apk`, `.ipa`, `.appx`, `.msix`, `.crx`, `.xpi`, and any ZIP that holds a signature (a signed JAR, NuGet or wheel package, a signed OpenDocument or EPUB file) | No: a change would break the signature |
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
| Text, tables, documents (as text) | HTML, HTML slideshow, PDF, XML; patches |
| Folders and archives | HTML (optionally with each file's differences), PDF, XML, CSV, plain text; patches |
| `--semantic` and other analyses | JSON, HTML or XML analysis reports |
| Binary, images | None |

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

## Where this list comes from

For maintainers updating this page, the facts above come from:

| Topic | Source |
|---|---|
| Compare type order | `src/ui/app.rs` (`try_open`), `src/main.rs` (`-t`, console compare) |
| Extracted formats | `src/core/extract/mod.rs` (`Kind::of` and limits), `src/core/extract/pdf.rs` |
| Formatted view | `src/ui/text_view.rs` (`formatted_kind`) |
| Tables | `src/core/table.rs`, `src/core/table_match.rs` |
| Structured data | `src/core/prettify.rs`, `src/core/semantic.rs`, `src/core/semantic/` |
| Binary files | `src/core/text.rs` (binary detection), `src/core/binary.rs` |
| Images | `src/core/text.rs` (`IMAGE_EXTS`), `src/ui/image_view.rs` |
| Archives | `src/core/archive.rs` (`ZIP_EXTS`, `SUFFIXES`, `writable`, `LIMITS`) |
| Web pages | `src/core/web.rs`, `src/core/web_markdown.rs` |
| Plugins | `src/core/unpacker.rs` (presets) |

Update this page and [its Traditional Chinese counterpart](supported-formats.zh-TW.md) together
when one of these changes.
