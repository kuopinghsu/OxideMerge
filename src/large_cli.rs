//! Comparing two large files on the command line, read in parts instead of being held.
use crate::config::Config;
use crate::core::large_file::{binary, report, source::Source, text, wanted, Mode, Progress};
use crate::core::patch::PatchStyle;
use crate::core::text::FileKind;
use crate::{cli_desc, export, i18n, is_pdf, patch_style, Cli, JOB_OUTPUT};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Differences printed, as for files that are held.
const PRINTED: usize = 100;

/// Compares two files in parts where the options ask for it and the files allow it, and gives the
/// exit code; `None` for files that are to be compared as a whole.
pub fn compare(
    cli: &Cli,
    cfg: &Config,
    paths: &[PathBuf],
    kind: FileKind,
    patch: Option<&PathBuf>,
) -> anyhow::Result<Option<u8>> {
    let is_binary = kind == FileKind::Binary;
    let whole = |why: &str| {
        // Said only to who asked for it here, not for a setting that stands for all compares.
        if cli.large_files == Some(Mode::Always) {
            eprintln!("note: --large-files always does not apply: {why}");
        }
        Ok(None)
    };
    if !(is_binary || kind == FileKind::Text) {
        return whole("only text and binary files are compared in parts");
    }
    if paths.len() != 2 {
        return whole("only two files are compared in parts");
    }
    if !wanted(cfg.large_files, paths, is_binary) {
        return Ok(None);
    }
    let options = cfg.comparison_options();
    // Text that a converter makes of a file is not in the file.
    let converted = |p: &PathBuf| crate::core::unpacker::find(&options, p).is_some();
    if !is_binary && paths.iter().any(converted) {
        return whole("the text of these files is made by a converter");
    }
    if cli.slideshow {
        eprintln!("note: --slideshow does not apply to files compared in parts");
    }
    if let Some(to) = cli.report.as_deref().filter(|r| is_pdf(r) || is_xml(r)) {
        anyhow::bail!(
            "{}: files compared in parts are reported as .html or .json",
            to.display()
        );
    }
    let sources = [Source::open(&paths[0])?, Source::open(&paths[1])?];
    let both = [&sources[0], &sources[1]];
    let progress = Progress::default();
    let (identical, told) = if is_binary {
        if patch.is_some() {
            eprintln!("note: --patch is not written for binary or image files");
        }
        let diff = binary::compare(both, &progress)?;
        if cli.cli {
            print_runs(&diff);
        }
        (diff.identical(), report::Report::binary(both, &diff, None))
    } else {
        let diff = text::compare(both, &options, [None, None], &progress)?;
        for skipped in &diff.skipped {
            // Moved lines are told only in a report: without one, nothing is left out.
            if *skipped == text::Skipped::MovedLines && cli.report.is_none() {
                continue;
            }
            eprintln!(
                "note: the files are compared in parts, without {}",
                skipped.name()
            );
        }
        let names = [0, 1].map(|i| cli_desc(cli, i).unwrap_or(paths[i].display().to_string()));
        let names = [names[0].as_str(), names[1].as_str()];
        write_patch(cli, both, names, &diff, patch)?;
        (diff.identical(), report::Report::text(both, &diff))
    };
    if let Some(to) = &cli.report {
        if !["html", "htm", "json"].contains(&crate::core::text::extension(to).as_str()) {
            eprintln!("note: files compared in parts are reported as .html or .json; writing HTML");
        }
        export(to, &told.render(to)?)?;
    }
    Ok(Some(u8::from(!identical)))
}

fn is_xml(path: &Path) -> bool {
    crate::core::text::extension(path) == "xml"
}

fn print_runs(diff: &binary::BinaryDiff) {
    for r in diff.runs.iter().take(PRINTED) {
        println!("0x{:08X}-0x{:08X} differ", r.start, r.end - 1);
    }
    if diff.identical() {
        println!("{}", i18n::tr("msg.binary_identical"));
    }
}

/// Writes the patch to the file asked for and, with `--cli`, to the standard output, where the
/// places of the differences stand in for a patch that cannot be made.
fn write_patch(
    cli: &Cli,
    sources: [&Source; 2],
    names: [&str; 2],
    diff: &text::TextDiff,
    to: Option<&PathBuf>,
) -> anyhow::Result<()> {
    let style = patch_style(cli.patch_style);
    let why = match style {
        PatchStyle::Unified => report::no_patch(diff).map(|why| why.reason()),
        _ => Some("files compared in parts only have unified patches"),
    };
    let context = cli.context as u64;
    let write = |out: &mut dyn Write| report::patch(sources, names, diff, context, out);
    if let Some(to) = to {
        anyhow::ensure!(why.is_none(), "no patch written: {}", why.unwrap_or(""));
        let inputs = sources.map(|s| s.path().to_path_buf());
        // As the patch is written while they are read, it cannot go over one of them.
        anyhow::ensure!(
            !inputs
                .iter()
                .any(|p| same_file::is_same_file(p, to).unwrap_or(false)),
            "{}: a patch cannot replace a compared file",
            to.display()
        );
        if JOB_OUTPUT.get() {
            crate::core::analysis::check_output(to, &inputs)?;
        }
        crate::core::fsutil::write_atomic_stream(to, write)?;
    }
    if !cli.cli {
        return Ok(());
    }
    let Some(why) = why else {
        let mut out = std::io::BufWriter::new(std::io::stdout().lock());
        write(&mut out)?;
        out.flush()?;
        return Ok(());
    };
    println!(
        "{}\n{why}",
        if diff.identical() {
            "Identical"
        } else {
            "Different"
        }
    );
    for hunk in diff.hunks.iter().filter(|h| !h.ignored).take(PRINTED) {
        let (l, r) = (&hunk.left, &hunk.right);
        println!(
            "left {}-{}, right {}-{}",
            l.start + 1,
            l.end,
            r.start + 1,
            r.end
        );
    }
    Ok(())
}
