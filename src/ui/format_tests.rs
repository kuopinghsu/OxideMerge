//! `docs/supported-formats.md` and the program: how the sample of each format opens, what a merge
//! with a result file does with it, and what each image format can be saved as. A change that
//! makes that page wrong fails here; `i18n::tests` compares the extensions it lists.

use super::*;
use crate::ui::image_view::ImageView;
use crate::ui::text_view::ViewMode;

const PAGE: &str = "docs/supported-formats.md";

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// The cells of each table row below `heading` of a page, up to the next heading.
fn rows(page: &str, heading: &str) -> Vec<Vec<String>> {
    let text = std::fs::read_to_string(root().join(page)).unwrap();
    let section = text
        .split("\n## ")
        .find_map(|s| s.strip_prefix(heading))
        .unwrap_or_else(|| panic!("{page} has no section {heading:?}"));
    section
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with('|') && !l.starts_with("|--"))
        .skip(1)
        .map(|l| {
            let cells = l.trim_matches('|').split('|');
            cells.map(|c| c.trim().to_string()).collect()
        })
        .collect()
}

/// The text between backquotes.
fn code(cell: &str) -> Vec<String> {
    cell.split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

/// The view the active tab opened in, in the page's words.
fn opened_as(gui: &Gui) -> &'static str {
    let Some(tab) = gui.app.tabs.get(gui.app.active) else {
        return "nothing";
    };
    match &tab.content {
        Content::Web(_) => "Web page",
        Content::Folder(_) => "Folder",
        Content::Binary(_) => "Hexadecimal",
        Content::Image(_) => "Image",
        Content::Text(v) => match v.view_mode() {
            ViewMode::Text => "Text",
            ViewMode::Table => "Table",
            ViewMode::Formatted => "Formatted",
            ViewMode::Semantic | ViewMode::Tree => "Semantic or Tree",
        },
        _ => "another view",
    }
}

#[test]
fn the_samples_of_the_formats_page_open_as_it_says() {
    let samples = rows(PAGE, "Samples to try");
    assert!(samples.len() > 20, "{samples:?}");
    let translated = rows("docs/supported-formats.zh-TW.md", "可試用的範例");
    let pairs = |rows: &[Vec<String>]| rows.iter().map(|r| code(&r[1])).collect::<Vec<_>>();
    assert_eq!(pairs(&samples), pairs(&translated));
    let mut wrong = Vec::new();
    for row in &samples {
        let files: Vec<PathBuf> = code(&row[1])
            .iter()
            .map(|f| root().join("samples").join(f))
            .collect();
        let [left, right] = &files[..] else {
            panic!("{}: not two files", row[0]);
        };
        assert_ne!(
            std::fs::read(left).unwrap(),
            std::fs::read(right).unwrap(),
            "{}",
            row[0]
        );
        for paths in [vec![left, right], vec![left, left, right]] {
            let paths: Vec<PathBuf> = paths.into_iter().cloned().collect();
            // The first cell names the password of an encrypted one.
            for password in code(&row[0]) {
                for path in [left, right] {
                    crate::core::archive::give_password(path, password.clone().into());
                }
            }
            let gui = Gui::start("formats_page", compare(&paths));
            let found = opened_as(&gui);
            if found != row[2] {
                let n = paths.len();
                wrong.push(format!("{}, {n} files: {found}, not {}", row[0], row[2]));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_merge_with_a_result_file_works_on_the_files_themselves() {
    let dir = tempfile::tempdir().unwrap();
    for (name, view) in [
        ("docs/report.docx", "Hexadecimal"),
        ("docs/report.pdf", "Hexadecimal"),
        ("docs/budget.xlsx", "Hexadecimal"),
        ("docs/slides.pptx", "Hexadecimal"),
        ("prog/prog.elf", "Hexadecimal"),
        ("docs/report.ipynb", "Text"),
        ("web/handbook.html", "Text"),
        ("images/chart.png", "Image"),
        ("archives/bundle.zip", "Folder"),
    ] {
        let [left, right] =
            ["left", "right"].map(|side| root().join("samples").join(side).join(name));
        let output = dir.path().join(left.file_name().unwrap());
        let gui = Gui::start(
            "formats_merge",
            Some(OpenRequest {
                paths: vec![left.clone(), left, right],
                output: Some(output.clone()),
                ..Default::default()
            }),
        );
        assert_eq!(opened_as(&gui), view, "{name}");
        if let Content::Text(v) = &gui.app.tabs[0].content {
            assert!(v.panes.iter().all(|p| !p.doc.read_only), "{name}");
        }
        // Only an archive has nowhere to put the result.
        let has_result = match &gui.app.tabs[0].content {
            Content::Text(v) => v.merge_output,
            Content::Binary(v) => v.merge_output,
            Content::Image(v) => v.merge_output,
            _ => false,
        };
        assert_eq!(has_result, view != "Folder", "{name}");
        assert!(!output.exists(), "{name}: written without a merge");
    }
}

#[test]
fn three_archives_merge_into_the_middle_one() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let files = [
        ("left.zip", "one: left\n", "same\n"),
        ("base.zip", "one\n", "same\n"),
        ("right.zip", "one\n", "right\n"),
    ]
    .map(|(name, one, two)| {
        let path = dir.path().join(name);
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        for (entry, text) in [("one.txt", one), ("two.txt", two)] {
            zip.start_file(entry, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        path
    });
    let sides = files.each_ref().map(|p| std::fs::read(p).unwrap());
    let mut gui = Gui::start("formats_archives", compare(&files));
    let ctx = gui.ctx.clone();
    gui.app.run(crate::ui::commands::Cmd::AutoMerge, &ctx);
    gui.settle();
    gui.click(tr("btn.merge"));
    gui.settle();
    assert_eq!(
        std::fs::read(&files[1]).unwrap(),
        sides[1],
        "written unsaved"
    );
    gui.key(CMD, Key::S);
    gui.settle();
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&files[1]).unwrap()).unwrap();
    let mut entry = |name: &str| std::io::read_to_string(zip.by_name(name).unwrap()).unwrap();
    assert_eq!(entry("one.txt"), "one: left\n", "{}", gui.describe());
    assert_eq!(entry("two.txt"), "right\n");
    assert_eq!(std::fs::read(&files[0]).unwrap(), sides[0]);
    assert_eq!(std::fs::read(&files[2]).unwrap(), sides[2]);
}

/// Two images of `size` with these colors and extension.
fn image_pair(dir: &Path, ext: &str, size: u32) -> Vec<PathBuf> {
    use image::codecs::pnm::{PnmEncoder, PnmSubtype, SampleEncoding::Binary};
    let colors: [[u8; 3]; 2] = match ext {
        "pbm" => [[0; 3], [255; 3]],
        "pgm" => [[40; 3], [230; 3]],
        _ => [[10, 40, 200], [240, 230, 20]],
    };
    ["a", "b"]
        .iter()
        .zip(colors)
        .map(|(name, color)| {
            let path = dir.join(format!("{name}.{ext}"));
            let picture = image::RgbImage::from_pixel(size, size, image::Rgb(color));
            let picture = image::DynamicImage::from(picture);
            let (kind, picture) = match ext {
                // A bitmap is written from ones and zeros.
                "pbm" => {
                    let bit = image::Luma([color[0].min(1)]);
                    let bits = image::GrayImage::from_pixel(size, size, bit);
                    (PnmSubtype::Bitmap(Binary), bits.into())
                }
                "pgm" => (PnmSubtype::Graymap(Binary), picture.into_luma8().into()),
                "ppm" | "pnm" => (PnmSubtype::Pixmap(Binary), picture),
                // Converts to what the format can hold, as other programs that write it do.
                _ => {
                    let picture = image::DynamicImage::from(picture.into_rgba8());
                    picture.save(&path).unwrap();
                    return path;
                }
            };
            let encoder = PnmEncoder::new(std::fs::File::create(&path).unwrap());
            picture
                .write_with_encoder(encoder.with_subtype(kind))
                .unwrap();
            path
        })
        .collect()
}

/// Copies the first difference of two images to the right one, and saves it.
fn copy_and_save(files: &[PathBuf]) -> anyhow::Result<()> {
    let mut v = ImageView::load(files.to_vec(), &config()).unwrap();
    v.first_diff();
    v.copy_current(true);
    assert!(v.is_modified(), "{files:?}");
    v.save()
}

#[test]
fn each_image_format_is_saved_as_the_formats_page_says() {
    let page = rows(PAGE, "Images");
    let mut listed = Vec::new();
    for row in &page {
        for ext in code(&row[0]) {
            let ext = ext.trim_start_matches('.').to_string();
            let dir = tempfile::tempdir().unwrap();
            let files = image_pair(dir.path(), &ext, 16);
            let start = |path: &Path| std::fs::read(path).unwrap()[..2].to_vec();
            let before = start(&files[1]);
            let pixel = |path: &Path| image::open(path).unwrap().to_rgba8().get_pixel(8, 8).0;
            let copied = pixel(&files[0]);
            copy_and_save(&files).unwrap_or_else(|e| panic!("{ext}: {e}"));
            // The same kind of file as before: of Netpbm files, of the same letter and digit.
            assert_eq!(start(&files[1]), before, "{ext}");
            let apart = |(a, b): (u8, u8)| a.abs_diff(b);
            let most = pixel(&files[1]).into_iter().zip(copied).map(apart).max();
            if row[1].starts_with("With a slight loss") {
                assert!(most <= Some(3), "{ext}: {most:?}");
            } else {
                assert_eq!(most, Some(0), "{ext}");
            }
            if ext == "ico" {
                assert!(row[1].contains("256 × 256"), "{row:?}");
                let files = image_pair(dir.path(), "png", 257);
                let large = dir.path().join("large.ico");
                let mut v = ImageView::load(files, &config()).unwrap();
                v.first_diff();
                v.copy_current(true);
                v.paths[1] = large.clone();
                assert!(v.save().is_err() && !large.exists());
            }
            listed.push(ext);
        }
    }
    listed.sort();
    let mut known = crate::core::text::IMAGE_EXTS.to_vec();
    known.sort_unstable();
    assert_eq!(listed, known);
}

#[test]
fn a_merged_jpeg_keeps_the_camera_data_of_the_base() {
    use image::{ImageDecoder, ImageEncoder};
    let dir = tempfile::tempdir().unwrap();
    let files = ["left", "base", "right"].map(|name| {
        let path = dir.path().join(format!("{name}.jpg"));
        let file = std::fs::File::create(&path).unwrap();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(file);
        encoder.set_exif_metadata(name.into()).unwrap();
        let color = if name == "left" { 40 } else { 200 };
        let picture = image::RgbImage::from_pixel(16, 16, image::Rgb([color, 90, 90]));
        encoder.encode_image(&picture).unwrap();
        path
    });
    let out = dir.path().join("out.jpg");
    let mut v = ImageView::load(files.to_vec(), &config()).unwrap();
    v.redirect_output(&out);
    v.first_diff();
    v.copy_current(true);
    v.save().unwrap();
    let reader = std::io::BufReader::new(std::fs::File::open(&out).unwrap());
    let mut decoder = image::codecs::jpeg::JpegDecoder::new(reader).unwrap();
    assert_eq!(decoder.exif_metadata().unwrap().unwrap(), b"base");
    let red = image::open(&out).unwrap().to_rgb8().get_pixel(8, 8)[0];
    assert!(red.abs_diff(40) <= 3, "{red}");
}

#[test]
fn images_are_compared_by_their_first_frame_at_eight_bits() {
    let dir = tempfile::tempdir().unwrap();
    let regions = |files: Vec<PathBuf>| {
        let v = ImageView::load(files, &config()).unwrap();
        v.diff_position().1
    };
    let animation = |name: &str, colors: [u8; 2]| {
        let path = dir.path().join(name);
        let mut gif = image::codecs::gif::GifEncoder::new(std::fs::File::create(&path).unwrap());
        let frames = colors.map(|c| {
            image::Frame::new(image::RgbaImage::from_pixel(
                8,
                8,
                image::Rgba([c, 0, 0, 255]),
            ))
        });
        gif.encode_frames(frames).unwrap();
        path
    };
    let first = animation("a.gif", [10, 200]);
    assert_eq!(
        regions(vec![first.clone(), animation("b.gif", [10, 90])]),
        0
    );
    assert_eq!(regions(vec![first, animation("c.gif", [90, 200])]), 1);
    let deep = |name: &str, red: u16| {
        let path = dir.path().join(name);
        let picture = image::ImageBuffer::from_pixel(8, 8, image::Rgb([red, 0u16, 0]));
        picture.save(&path).unwrap();
        path
    };
    let first = deep("a.png", 1000);
    assert_eq!(regions(vec![first.clone(), deep("b.png", 1030)]), 0);
    assert_eq!(regions(vec![first, deep("c.png", 60000)]), 1);
}

#[test]
fn documents_take_in_what_the_formats_page_says_around_their_text() {
    use crate::core::extract::Kind;
    let dir = tempfile::tempdir().unwrap();
    let read = |path: &Path| Kind::of(path).unwrap().read(path, None).unwrap();
    // Which of a comment, a footnote, a header and deleted text the page says is compared.
    let page = rows(PAGE, "Documents, workbooks and presentations");
    let says = |format: &str| {
        let row = page
            .iter()
            .find(|r| r.len() == 5 && r[0] == format)
            .unwrap();
        [1, 2, 3, 4].map(|i| row[i].starts_with("Compared"))
    };
    let has =
        |text: &str| ["COMMENT", "FOOTNOTE", "HEADER", "DELETED"].map(|word| text.contains(word));

    let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let word = dir.path().join("a.docx");
    let part = |tag: &str, text: &str| {
        format!(r#"<w:{tag} xmlns:w="{w}"><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:{tag}>"#)
    };
    let body = "<w:p><w:r><w:t>Text</w:t></w:r><w:del><w:r><w:delText>DELETED</w:delText></w:r></w:del></w:p>";
    zipped_document(
        &word,
        &[
            (
                "word/document.xml",
                format!(r#"<w:document xmlns:w="{w}"><w:body>{body}</w:body></w:document>"#),
            ),
            ("word/comments.xml", part("comments", "COMMENT")),
            ("word/footnotes.xml", part("footnotes", "FOOTNOTE")),
            ("word/header1.xml", part("hdr", "HEADER")),
        ],
    );
    assert_eq!(has(&read(&word)), says("Word"));

    let odf = |name: &str, body: &str| {
        let path = dir.path().join(name);
        let ns = ["office", "text", "table"]
            .map(|n| format!(r#"xmlns:{n}="urn:oasis:names:tc:opendocument:xmlns:{n}:1.0""#))
            .join(" ");
        let note = "<text:p>HEADER</text:p>";
        zipped_document(
            &path,
            &[
                (
                    "content.xml",
                    format!("<office:document-content {ns}><office:body>{body}</office:body></office:document-content>"),
                ),
                (
                    "styles.xml",
                    format!("<office:document-styles {ns}>{note}</office:document-styles>"),
                ),
            ],
        );
        path
    };
    let comment = "<office:annotation><text:p>COMMENT</text:p></office:annotation>";
    let text = odf(
        "a.odt",
        &format!(
            "<office:text><text:tracked-changes><text:changed-region><text:deletion>\
             <text:p>DELETED</text:p></text:deletion></text:changed-region></text:tracked-changes>\
             <text:p>Text{comment}<text:note><text:note-body><text:p>FOOTNOTE</text:p>\
             </text:note-body></text:note></text:p></office:text>"
        ),
    );
    assert_eq!(has(&read(&text)), says("OpenDocument text"));
    let sheet = odf(
        "a.ods",
        &format!(
            "<office:spreadsheet><table:table table:name=\"S\"><table:table-row><table:table-cell>\
             {comment}<text:p>Cell</text:p></table:table-cell></table:table-row></table:table>\
             </office:spreadsheet>"
        ),
    );
    assert_eq!(has(&read(&sheet)), says("OpenDocument spreadsheet"));

    let rich = dir.path().join("a.rtf");
    let source = r"{\rtf1\ansi{\header HEADER\par}Text{\deleted DELETED}{\footnote FOOTNOTE}{\*\annotation COMMENT}\par}";
    std::fs::write(&rich, source).unwrap();
    assert_eq!(has(&read(&rich)), says("Rich Text"));
}
