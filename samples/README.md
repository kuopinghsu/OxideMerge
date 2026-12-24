# Sample comparisons

Files for trying OxideMerge's features without your own data. Run the commands from the
project folder: `cargo run --` runs the debug build; with OxideMerge installed, use
`oxidemerge` instead.

## Folder compare: `left` and `right`

    cargo run -- -r samples/left samples/right      # or: make demo

These folders demonstrate the main results of a folder comparison: changed text and binary files,
identical files (`same.txt`, `src/util/strings.rs`), and files and folders on one side
only (`only_left/`, `docs/README.md`). Select files by name with patterns such as
`*.log; *.py`, open the **All differences** view, or write a report or slideshow from the
**File** menu.

Four of the folders in them have sections of their own below: [`firmware`](#firmware-by-address-section-and-symbol-firmware),
[`formats`](#other-documents-and-archives-formats), [`policy`](#a-policy-for-releases-policy) and
[`programs`](#programs-for-windows-and-macos-programs).

Each pair below can also be opened on its own, for example
`cargo run -- samples/left/src/inventory.py samples/right/src/inventory.py`.

| Files | What to try |
|---|---|
| `src/main.rs` | A small text compare (`make demo-text`). |
| `src/inventory.py` | Changes within lines, added lines, and the `restock` function moved up: turn on **Detect moved lines** to see it as a move. Set a synchronization point (Alt+S on a line in each pane) to line up the two `restock` functions. |
| `src/queue.c` | Only comments and indentation changed (spaces against tabs). With **Ignore comment changes** and **Whitespace: Ignore all** the files compare equal. |
| `config/app.json` | Left is one line, right is formatted with its keys in another order. With **Format JSON and XML before comparing** (`--prettify`) only the two changed values remain. |
| `config/layout.xml` | The same for XML: formatted, only the added `<column>` remains. |
| `config/service.toml` | Tables and keys in another order, other comments and `8_080` written as `8080`, so the text differs almost everywhere. Choose **Semantic** (`--semantic`) and only the changed timeout, the new `audit` flag and the `[[workers]]` array remain. The workers are listed in a new order, so they differ at every position until you type `id` in **Array matching key** (`--array-key id`): then one is moved, one has more threads and one is added. |
| `config/deploy.yaml` | Flow style (`{name: http}`), keys in another order, `no` quoted as `"no"` and the port written as `0x1F90`. **Semantic** shows only the changed replica count and log level, and the two ports in a new order as a move: YAML 1.2 reads `no` as text and compares numbers by value. |
| `data/measurements.tsv` | Table view of tab-separated data, with a quoted note that spans two lines. With **Treat numbers as equal within** `0.001` (`--numeric-tolerance 0.001`), the readings that moved by less than that are ignored; the temperature that changed by 1, the edited note and the new sensor remain. |
| `logs/build.log` | Timestamps, a load address, a generated header and a license block that differ on every build. Compare with the rules file `samples/rules/Build logs.oxrules` (`--rules "samples/rules/Build logs.oxrules"`, or import it under **Options → Compare rules**) and only the changed test result remains. |
| `logs/large.log` | 2,000 lines with a few scattered changes: use the location pane and Next/Previous difference to move between them. |
| `notes/release-notes.md` | A longer document with several separate changes, for HTML reports and slideshows (`--report notes.html --slideshow`). |
| `text/case-and-numbers.txt` | Changes of letter case, numbers and blank lines only: equal with **Ignore case**, **Ignore numbers** and **Ignore blank lines**. |
| `text/line-endings.txt` | The same text with Windows (CRLF) and Unix (LF) line endings. It compares equal by default; turn off **Ignore carriage return differences** to see every line differ. |
| `text/encoding.txt` | The same text in ISO-8859-1 and in UTF-8 with a byte order mark. It compares equal by default; turn off **Ignore code page differences** to see the difference. |
| `images/chart.png` | A bar chart where one bar grew and two changed color. Try the side by side, overlay, swipe, blink and difference views. |
| `images/gradient.ppm`, `images/stamp.pbm` | Netpbm images (binary PPM and plain-text PBM) with a few changed areas. The square at the bottom right of the gradient is one shade greener, which the eye cannot tell: the blink and difference views mark it, and the status bar shows both colors under the pointer. Zoom in on the small stamp. |
| `bin/firmware.bin` | A mixed binary edit fixture. Insertions, deletions and overwritten bytes on the left shift matching data by offsets ranging from 1 byte behind to 21 bytes ahead. Enable **Moved blocks** to see 18 unchanged runs at shifted offsets. |
| `docs/report.docx`, `docs/report.pdf`, `docs/budget.xlsx`, `docs/slides.pptx` | Compare documents, workbooks and presentations with the built-in readers. Try Text, Table and Formatted views; see [Document and workbook samples](#document-and-workbook-samples). |
| `docs/report.ipynb` | A Jupyter notebook read cell by cell: the second code cell has the same source on each side but a different execution count and output, so it compares equal; the third has a line added, and the closing note's wording changed. Outputs, execution counts and other run metadata never show up in the comparison. |
| `prog/prog.elf` | Two 32-bit RISC-V programs for the same board, CoreMark on the left and Dhrystone on the right, read by the built-in ELF reader: the header, the program headers (segments with their addresses, sizes and flags), the section table, and the symbols sorted by name with their address, size, type, binding, visibility and section. The start-up code and memory map they share line up, the benchmark functions show as added and removed, and the shared functions show as moved to new addresses. |
| `web/handbook.html` | Compare formatted headings, text, lists, pictures and tables. See [Web handbook sample](#web-handbook-sample). |
| `archives/bundle.zip`, `archives/bundle.rar` | Open one from the folder compare to compare the archives as folders: changed files and one added file. Changes can be saved to the `.zip` files; `.rar` files are read only. |
| `blob.bin`, `picture.png`, `data.csv` | The original small binary, image and CSV samples. |

### Document and workbook samples

The built-in readers open these files without an external converter. These comparisons are
read-only; use the views to review content rather than edit the original documents.

**Reports: `docs/report.docx` and `docs/report.pdf`**

- Compare edited and added paragraphs, bullet lists, a header with a logo, a changed chart
  and an added map. Text view shows image changes through captions. **Formatted** view
  also uses an image fingerprint to detect changes to the picture itself.
- Review tables with merged cells across rows and columns. The samples include a new region
  inside a merged area, plus total and notes rows that span several columns.
- The PDF is a tagged export from LibreOffice. **Formatted** uses its tags to show headings,
  lists, merged cells and figures, as in the Word file.

**Workbook: `docs/budget.xlsx`**

- Compare six sheets with merged titles, headers and groups. Some rows and sheets are added,
  removed or reordered, and one new sheet has a Chinese name.
- Review changed formula results, dates, percentages, Boolean values, an error value and text
  containing commas, quotes or line breaks. The samples also include rich text, inline text,
  a hidden sheet and cells far apart on a sparse sheet.
- **Text** compares stored values; dates appear as serial numbers. **Table** opens one tab per
  sheet. **Formatted** shows merged cells and formatted dates, amounts and percentages.
- Pictures show their cell position and content fingerprint. The photo in the first staff row
  changes without a change to the cell values, so it still appears as a difference.
- A change to the Utilities Q2 fill color is ignored in all three views. To inspect the style
  change, open the workbook as an archive and compare `xl/worksheets/sheet2.xml`.

**Presentation: `docs/slides.pptx`**

- Three slides. The first has a changed sentence and a changed picture, the second nested
  bullet lists with changed items, and the third a table where North's Q4 and West's Q3 figures
  changed.
- **Formatted** shows each slide as a heading with its paragraphs, lists, tables and pictures.
  It finds the changed picture by its content fingerprint. **Text** compares the extracted text
  only, so the picture change does not show there.

### Web handbook sample

`web/handbook.html` opens in **Formatted** mode by default. Compare headings at three levels,
paragraphs with bold, italic and code text, nested and numbered lists, a quote, a definition list
and a code block. The samples also have an added section and a changed email link.

The pictures are stored in `web/images`:

- The logo has no alternative text, so Formatted uses its file name.
- The warning picture changes while keeping its name and alternative text. Formatted compares
  the local picture contents, and **Resources** shows the changed file.
- The right side adds a badge with only a `srcset` attribute.
- A status dot is stored as a `data:` URI. Its alternative text and color change. **Resources**
  saves it as `_inline/1.png`, where the color change can be compared.

Two tables use `rowspan` and `colspan`. Their headers, regions and footer rows include merged
cells. One region is added inside a merged area and another is replaced. Formatted displays
these merged cells. A note hidden by an inline `display: none` style also changes; only **HTML
source** shows that change, because Formatted and Text omit hidden content.

## Three-way compare: `three`

    cargo run -- samples/three/left.txt samples/three/base.txt samples/three/right.txt   # make demo-3way
    cargo run -- samples/three/settings/left.ini samples/three/settings/base.ini samples/three/settings/right.ini   # make demo-3way-merge
    cargo run -- samples/three/settings/left.toml samples/three/settings/base.toml samples/three/settings/right.toml
    cargo run -- samples/three/settings/left.yaml samples/three/settings/base.yaml samples/three/settings/right.yaml
    cargo run -- -r samples/three/folders/left samples/three/folders/base samples/three/folders/right   # make demo-3way-folder
    cargo run -- samples/three/conflict.txt                                              # make demo-conflict
    cargo run -- samples/three/diff3-conflict.py
    cargo run -- samples/three/left_conflict.txt samples/three/base.txt samples/three/right_conflict.txt

- `settings/*.ini`, `settings/*.toml`, `settings/*.yaml`: the same settings in three
  formats, with changes made on the left only, on the right only, the same change on both
  sides, and conflicting changes. **Auto merge** takes the first three kinds and leaves
  the conflicts for you to resolve. `--merge-plan` lists the same actions and warnings for
  each format.
- `folders/`: a 3-way folder compare with a file changed on one side, on the other, the
  same on both, in conflict, added on the left, and removed on the right. Use
  **Auto merge** on the folder compare too. **Next conflict** (Alt+PgDn) goes through the
  open conflicts of `conflict.txt` and `docs/install.md`, passing over `docs/guide.md`,
  which both sides changed without a merge conflict. Turn on
  **View → File compare below the folder list** to step through them without opening tabs.
- `conflict.txt` and `diff3-conflict.py`: files with version-control conflict markers. The
  second has two conflicts in Git's diff3 style, with the base version between `|||||||`
  and `=======`, so it opens as a 3-way merge.
- `left_conflict.txt` and `right_conflict.txt` change the same line of `base.txt` in two ways:
  the smallest merge with a conflict.

## Tables matched by key: `tables`

    cargo run -- samples/tables/orders.oxmproj

The project opens two order lists, `orders-left.csv` and `orders-right.csv`, matched by `order_id`, their columns paired by header
name and the rows shown in key order. The right list is in another order with `status`
before `amount`: order 1003 was returned, 1004 is gone, 1007 is new, and 1006 is listed
twice, which is reported as a duplicate key and left unmatched. Grace's amount of 75.505
equals 75.50 within the tolerance of 0.01. Change the key, the column pairing, the row
order or the tolerance above the table, and write a report from the **File** menu to
record how the records were matched.

## Measurements and workbooks: `measurements`

    cargo run -- --table --table-profile samples/measurements/readings.profile.json samples/measurements/left.csv samples/measurements/right.csv

`left.csv` and `right.csv` are the readings of two instruments. The right file has its columns in
another order under other names, separates them with semicolons, and writes widths in metres and
dates the other way round. `readings.profile.json` pairs the columns, gives the units and date
formats, and says how far apart two readings may be. Two stations agree. Station `A2` is 0.12 °C
warmer, which is more than the 0.1 °C allowed, `A6` is 0.6 mm wider and `A4` has a temperature on
one side only. The temperature of `A6` differs by exactly 0.1 °C and is within its tolerance.

`lab-left.xlsx` and `lab-right.xlsx` are workbooks, which `lab.profile.json` compares with a key for
each sheet:

- A new first sample moves all formulas down by a row. They are still the same formulas.
- The mean of `s2`, in cell `D3` on the left, has another formula with the same result.
- The mean of `s3` has the same formula with another result, and that of `s4` has no stored result.
- A merged range and a number format differ on the sheet *Limits*, and *Draft* is gone.

In the window, open `readings.oxmproj`, a project of the two files with the settings of that profile,
and choose *Measurements*; or open the two files and load the profile there. For the workbooks, *Formulas and Formats* lists what differs besides the values.

## Folder synchronization: `sync`

Synchronizing changes the files, so copy the folders first:

    cp -R samples/sync /tmp/sync-demo
    cargo run -- -r /tmp/sync-demo/source /tmp/sync-demo/destination

Choose **Synchronize folders...** in the folder compare, then **Mirror left → right**. The
preview lists a folder to create, a replaced `README.txt`, a copied `new.txt` and a
deleted `obsolete.txt`; `q3-report.txt` moved to `reports/2026-q3.txt` in the source, so
it shows under **Rename** too. **Update right from left** keeps `obsolete.txt` and
`q3-report.txt`. Nothing changes until you choose **Apply changes**. **Stop** attempts to undo completed changes.
If recovery is incomplete, the recovery journal is kept and the message lists the files that need attention.

## Other documents and archives: `formats`

    cargo run -- samples/left/formats/notes.odt samples/right/formats/notes.odt

One small pair, in `left/formats` and `right/formats`, for each format that OxideMerge reads itself and
the samples above do not have:

- `notes.odt` and `letter.rtf`: an OpenDocument and a Rich Text document, compared as text. A time,
  a number and a few lines changed.
- `stock.ods`: an OpenDocument workbook of two sheets, in the **Table** view. Stock figures changed on
  both, and one row is new.
- `events.jsonl`: a log with one JSON record on each line, compared as text. Two records changed and
  one is new.
- `gauge.jpg`, `gauge.gif`, `gauge.bmp`, `gauge.tif`, `gauge.webp`, `gauge.tga`, `gauge.ico` and
  `gauge.pgm`: one small picture in eight formats. A bar grew and a lamp turned from green to red, so
  each has two changed regions. JPEG also changes the pixels around them a little: with a **Color
  distance threshold** of 32 (**Options → Image / Binary**) it shows as few changed pixels as the others.
- `gauge.svg`: the same picture as SVG, which is XML and opens as text. **Compare as: Image**, above the
  text, compares the two drawings and finds the same two regions.
- `bundle.tar.gz`, `bundle.tar`, `bundle.tar.bz2`, `bundle.tar.xz`, `bundle.tar.zst` and `bundle.7z`:
  the same files in six kinds of archive, compared as folders: two files changed and one is new.
  Changes to them can be saved.
- `locked.zip`: the same files again, encrypted. The password is `sample`. On the command line,
  give it with `OXIDEMERGE_ARCHIVE_PASSWORD=sample`.

[Supported formats](../docs/supported-formats.md#samples-to-try) lists a sample for every family.

## What counts in a structured file: `structured`

    cargo run -- --semantic --semantic-profile samples/structured/sensors.profile.json \
        samples/structured/left.json samples/structured/right.json

Two weekly exports of the sensors of a site, `left.json` and `right.json`. Without a profile,
`--semantic` lists 14 changes, because the sensors are written in another order. The profile
`sensors.profile.json` pairs them by `id`, ignores the time of the export and the order of the tags,
and allows an offset to drift by 0.001. Three changes remain: a sensor that moved, a limit raised
from 40 to 45, and a limit that became a text. The three differences that the profile leaves out are
listed apart.

`sensors.schema.json` is the JSON Schema of these files. It finds the same mistake:

    cargo run -- --schema samples/structured/sensors.schema.json \
        samples/structured/left.json samples/structured/right.json

The left file is valid; in the right one, line 8 has a text where a number is expected.

## A policy for releases: `policy`

    cargo run -- --check-policy samples/policy/release.policy.json \
        samples/left/policy samples/right/policy

Two versions of the files of a pump controller, in `left/policy` and `right/policy`, and what a
release of them has to meet, in `samples/policy/release.policy.json`: nothing is left out or in
conflict, the notice in `legal` stays, the limits in `config/limits.json` move in small steps and
meet `limits.schema.json`, and the offsets in `calibration/offsets.csv` stay within the tolerance of
`calibration.profile.json`. Version 2 breaks one of them, the speed limit raised by 25 %, so the
command exits with `1` and its report says so. The changed line in `src/pump.c` and the reordered
table are allowed.

- `policy.schema.json` and `report.schema.json`: the JSON Schemas of a policy and of the report. Name the
  first in your editor's settings and it completes and checks the policy as you write it.
- `ci/github-actions.yml`, `ci/gitlab-ci.yml` and `ci/Jenkinsfile`: a check of every pull request on
  GitHub, GitLab and Jenkins. Each takes the policy from the branch that the change is for, asks for no
  right to write, and keeps the report alone. Write the digest of the release you use where the file
  says so. The file itself comes from the change, as every such file does: ask for the approval of its
  owners, or require the check in the settings of the branch.

## Firmware by address, section and symbol: `firmware`

    cargo run -- --firmware samples/left/firmware/board.elf samples/right/firmware/board.elf \
        --region FLASH:0x08000000:64K --region RAM:0x20000000:16K

Two versions of a small program for a RISC-V board, in `left/firmware` and `right/firmware`, built
from the sources beside them, `main.c` and `sensor.c`, with `start.S` and `board.ld` of
`samples/firmware`. Version 1.1 keeps 64 samples in place of 32 and has a new function,
`sensor_peak`. The same program is there as:

- `board.elf`: the report lists the sections and symbols that were added, changed or moved, and
  the flash and RAM in use: flash grows from 364 to 424 bytes and RAM from 80 to 144.
- `board.hex` and `board.srec`: Intel HEX and Motorola S-record files with records of different
  lengths. Compared with each other, or with `board.elf` of the same side, they are identical: the
  bytes are compared by their address, not by the lines of the file.
- `board.map`: the map of the GNU linker, which also names the object file each part came from.
- `board-lld.map`: the map of LLVM's linker, `lld`, from another build of the same sources, with a
  section `.version` that the linker script fills. It does not list the memory of the board, so give it
  with `--region` as above: flash grows from 344 to 392 bytes.

In the window all of them open as text, line by line. What is special about them is in the report of
`--firmware`.

## Programs for Windows and macOS: `programs`

    cargo run -- --firmware samples/left/programs/units.exe samples/right/programs/units.exe

Two versions of a small program that prints a table of pressures, in `left/programs` and
`right/programs`, built from `units.c` beside it. Version 1.1 adds kilopascals: in each pair the
function `to_kpa` and the text `kpa_end` are new, and what follows them moved. In the window they
open as bytes, and **View → Outline** lists the sections and symbols that differ.

- `units.exe`: a 64-bit program for Windows, which also lists what it imports from `KERNEL32.dll`.
- `units.obj`: the object file that `units.exe` was linked from.
- `units`: the same program for a Mac with Apple silicon.

## Image rows that moved: `moved-rows`

    cargo run -- samples/moved-rows/left.png samples/moved-rows/right.png

Two pictures of one settings window, of the same width. The right one has a banner below its
title bar, which moves everything under it down 40 rows, one switch turned on and one label
reworded. Compared where they are, every row below the banner is marked. Turn on **Line up
moved rows** under **Comparison options** (or in **Options → Image / Binary**) and only the
banner, the switch and the label remain.

## XML tree compare: `xml`

    cargo run -- samples/xml/catalog-left.xml samples/xml/catalog-right.xml

Choose **Tree**. The right catalog writes its namespace with another prefix (`c:` for
`cat:`) and an attribute of `b101` in another order, which do not count; it adds `b100` at
the top, moves `b103` up, changes its price and changes the title of `b102`. Without a key
rule the reordered books pair by name in order; type `book@id` in **Key rules** to pair
them by `id`: one addition, one move and two edits remain. Search
`//book[@id='b102']/title`, or select the catalog and choose **View as collection** to see
the books as a table.

## Web page compare: `web`

See [web/README.md](web/README.md): a release notes page in three versions, and pairs of
pages in `web/formatted` with complex text, headings and tables for the *Formatted* mode.
