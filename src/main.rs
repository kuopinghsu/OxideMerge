// The tests stay a console program: as a window program, each `git` they start would open a
// terminal window of its own.
#![cfg_attr(
    all(windows, not(debug_assertions), not(test)),
    windows_subsystem = "windows"
)]
#![warn(clippy::undocumented_unsafe_blocks, unsafe_op_in_unsafe_fn)]

mod config;
mod console;
mod core;
mod i18n;
mod large_cli;
mod perf_monitor;
mod policy_cli;
mod prompt;
mod settings_transfer;
mod shell;
mod ui;
mod ui_test;

use clap::{Parser, ValueEnum};
use config::Config;
use core::diff::WhitespaceMode;
use core::filter::FileFilter;
use core::folder::{CmpStatus, CompareMethod, Progress, Scanner};
use core::patch::PatchStyle;
use core::report::ReportFormat;
use core::text::FileKind;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use ui::app::{OpenRequest, OxideMergeApp};

// glibc and the Windows system allocator are slow for the many small strings a
// compare builds. Linux and Windows use mimalloc; macOS keeps its own.
#[cfg(any(target_os = "linux", target_os = "windows"))]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[derive(Clone, Copy, ValueEnum)]
enum MethodArg {
    Full,
    Quick,
    Binary,
    Date,
    Datesize,
    Size,
}

#[derive(Clone, Copy, ValueEnum)]
enum KindArg {
    Text,
    Binary,
    /// Images, by their pixels: files with image names are compared so by default
    Image,
    /// Web pages (URLs or HTML files, which are compared so by default); the console compare
    /// uses the pages as Markdown, or the web mode last chosen
    Web,
}

#[derive(Clone, Copy, ValueEnum)]
enum WsArg {
    Compare,
    Change,
    All,
}

#[derive(Clone, Copy, ValueEnum)]
enum SyncArg {
    /// Make the destination match the source, deleting what only it has
    Mirror,
    /// Copy new and changed files to the destination; delete nothing
    Update,
}

#[derive(Clone, Copy, ValueEnum)]
enum PageArg {
    A4,
    Letter,
}

/// How much of the differences an HTML report shows.
#[derive(Clone, Copy, ValueEnum)]
enum DetailArg {
    /// Counts and where each difference is, without lines; reads no file of a folder compare
    Summary,
    /// Up to 20,000 rows in all, 400 per difference and 2,000 characters per line
    Standard,
    /// Every row and whole lines; the report grows with the differences
    Full,
}

impl From<DetailArg> for core::report::ReportDetail {
    fn from(d: DetailArg) -> Self {
        match d {
            DetailArg::Summary => Self::Summary,
            DetailArg::Standard => Self::Standard,
            DetailArg::Full => Self::Full,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum ScopeArg {
    /// Every file of the folder in both revisions
    Full,
    /// Only the files that differ; the others are counted, not kept
    Changed,
}

#[derive(Clone, Copy, ValueEnum)]
enum PatchArg {
    Normal,
    Context,
    Unified,
}

/// OxideMerge - compare and merge files and folders on Windows, macOS and Linux.
///
/// WinMerge style switches (/r, /f, /dl, /wl, /o, /or ...) are accepted on Windows as well.
#[derive(Parser)]
#[command(
    name = "oxidemerge",
    // Not the name of the file: on Windows, `oxidemerge.exe` is not what to type (`launcher/`).
    bin_name = "oxidemerge",
    version = concat!(env!("CARGO_PKG_VERSION"), " (build ", env!("OXIDEMERGE_BUILD_ID"), ")"),
    about,
    long_about = None,
    // Help wraps to the console's width, but no wider than this: longer lines are hard to
    // read. Where the width is unknown, as written to a file, clap takes 100.
    max_term_width = 100,
    group(clap::ArgGroup::new("structured_files").multiple(true).args(["semantic", "schema"]))
)]
struct Cli {
    /// Files, folders or http(s) URLs to compare (2 or 3; a single conflict file is opened for
    /// resolution). A file or folder on a server is written sftp://[user@]host[:port]/path,
    /// ftp://, ftpes:// (explicit FTPS) or ftps:// (implicit FTPS); /~/path is in the user's
    /// home folder. The password, or the --ssh-key passphrase, is read from
    /// OXIDEMERGE_REMOTE_PASSWORD; SFTP signs in with ssh-agent's and ~/.ssh/config's keys
    /// without either, and follows ~/.ssh/config for host aliases, users, ports and jump hosts.
    /// Archives, or an archive and a folder, are compared as the folders they unpack to; the
    /// password of an encrypted one is read from OXIDEMERGE_ARCHIVE_PASSWORD
    paths: Vec<PathBuf>,
    /// Private key file to sign in to SFTP servers with
    #[arg(long, value_name = "FILE")]
    ssh_key: Option<PathBuf>,
    /// Trust a server not trusted yet when its key or certificate has this fingerprint
    /// (SHA256:…, as an unknown server's error shows it), and remember it
    #[arg(long, value_name = "FINGERPRINT")]
    trust_fingerprint: Option<String>,
    /// Connect to servers through this proxy: socks5://[user@]host[:port] or
    /// http://[user@]host[:port]; its password is read from OXIDEMERGE_PROXY_PASSWORD
    #[arg(long, value_name = "URL")]
    proxy: Option<String>,
    /// Use active-mode FTP, where the server connects back for each transfer
    #[arg(long)]
    ftp_active: bool,
    /// Client certificate (PEM) for FTPS servers that ask for one
    #[arg(long, value_name = "FILE")]
    client_cert: Option<PathBuf>,
    /// Private key (PEM) of --client-cert, when not in the same file
    #[arg(long, value_name = "FILE", requires = "client_cert")]
    client_key: Option<PathBuf>,
    /// Compare folders recursively
    #[arg(short = 'r', long)]
    recursive: bool,
    /// File filter: wildcard mask (e.g. "*.c;*.h;!*.bak") or "[F] <filter name>"
    #[arg(short = 'f', long, value_name = "MASK")]
    filter: Option<String>,
    /// Folder compare method
    #[arg(short = 'm', long, value_enum)]
    method: Option<MethodArg>,
    /// Force the file compare type
    #[arg(short = 't', long = "compare-as", value_enum)]
    kind: Option<KindArg>,
    /// Merge output file (middle pane in 3-way, right pane in 2-way)
    #[arg(short = 'o', long, value_name = "PATH")]
    output: Option<PathBuf>,
    /// Description of the left side
    #[arg(long, value_name = "TEXT")]
    dl: Option<String>,
    /// Description of the middle side
    #[arg(long, value_name = "TEXT")]
    dm: Option<String>,
    /// Description of the right side
    #[arg(long, value_name = "TEXT")]
    dr: Option<String>,
    /// Title of a side, given once per path in the same order (as diff -L, which Subversion and
    /// other version control systems pass); --dl, --dm and --dr take precedence
    #[arg(
        short = 'L',
        long = "label",
        value_name = "TITLE",
        allow_hyphen_values = true
    )]
    labels: Vec<String>,
    /// Accepted for diff compatibility (Subversion passes -u) and ignored
    #[allow(dead_code)]
    #[arg(short = 'u', hide = true)]
    diff_unified: bool,
    /// Open the left side read-only
    #[arg(long)]
    wl: bool,
    /// Open the middle side read-only
    #[arg(long)]
    wm: bool,
    /// Open the right side read-only
    #[arg(long)]
    wr: bool,
    /// Whitespace handling
    #[arg(long, value_name = "MODE", value_enum)]
    ignore_ws: Option<WsArg>,
    #[arg(long)]
    ignore_case: bool,
    #[arg(long)]
    ignore_blank: bool,
    #[arg(long)]
    ignore_eol: bool,
    #[arg(long)]
    ignore_numbers: bool,
    /// Ignore changes in comments (for languages whose comment syntax is known)
    #[arg(long)]
    ignore_comments: bool,
    /// Reformat JSON and XML files before comparing them
    #[arg(long)]
    prettify: bool,
    /// Folder compares: JSON, XML, TOML and YAML files that read as the same structure are
    /// identical (full contents method)
    #[arg(long)]
    structured: bool,
    /// Treat numbers at most this far apart as equal (for example 0.001)
    #[arg(long, value_name = "AMOUNT", value_parser = finite_number)]
    numeric_tolerance: Option<f64>,
    /// Compare rules file (lines to ignore, substitutions, blocks to ignore): the name of a file
    /// in the rules folder, or the path of an .oxrules file; "" for none
    #[arg(long, value_name = "NAME")]
    rules: Option<String>,
    /// Write a report without opening the GUI: folder compares as .html, .pdf, .csv, .txt or
    /// .xml, text compares as side-by-side .html, as .pdf or as .xml
    #[arg(long, value_name = "FILE")]
    report: Option<PathBuf>,
    /// Page size of a .pdf report
    #[arg(long, value_name = "SIZE", value_enum, default_value = "a4")]
    page_size: PageArg,
    /// Portrait pages in a .pdf report (landscape otherwise)
    #[arg(long)]
    portrait: bool,
    /// Show the lines of a two-way .pdf report in one column, removed above added
    #[arg(long)]
    unified: bool,
    /// Show the whole files in a .pdf report, not only the differences with --context lines
    #[arg(long)]
    whole_file: bool,
    /// Add the differences of every changed text file to an HTML or PDF folder report
    #[arg(long)]
    report_diffs: bool,
    /// Name the compared folders Left, Middle and Right in a folder report, not by their paths
    #[arg(long)]
    report_hide_paths: bool,
    /// How much of the differences an .html report shows [default: standard]
    #[arg(long, value_enum, value_name = "DETAIL")]
    report_detail: Option<DetailArg>,
    /// Write the .html report as a slideshow, one difference per slide
    #[arg(long)]
    slideshow: bool,
    /// Compare the single path given with how it was in this revision of its Git repository
    /// (HEAD, HEAD~1, a branch, tag or commit), Subversion working copy (BASE, PREV, HEAD or a
    /// number) or Mercurial repository (., .^, tip, a number or tag)
    #[arg(long, visible_alias = "rev", value_name = "REV")]
    git_rev: Option<String>,
    /// Compare two revisions, neither the working copy: this one on the left, --rev-right on
    /// the right, of the file or folder given (default: the current folder). With Git both are
    /// resolved to commits first and the panes are labeled with them; both sides are read-only
    #[arg(
        long,
        value_name = "REV",
        requires = "rev_right",
        conflicts_with_all = ["git_rev", "commit"]
    )]
    rev_left: Option<String>,
    /// The right-hand revision of --rev-left
    #[arg(long, value_name = "REV", requires = "rev_left")]
    rev_right: Option<String>,
    /// Compare this commit with its parent (an empty side for a root commit), of the file or
    /// folder given (default: the current folder)
    #[arg(long, value_name = "REV", conflicts_with = "git_rev")]
    commit: Option<String>,
    /// With --commit: which parent of a merge commit (1 = first)
    #[arg(long, value_name = "N", default_value_t = 1, requires = "commit")]
    parent: usize,
    /// With --rev-left/--rev-right: compare their common ancestor with --rev-right (Git)
    #[arg(long, requires = "rev_left")]
    merge_base: bool,
    /// Capture every file of a folder, or only the changed ones, counting the unchanged files
    /// left out [default: full with --rev-left/--rev-right or --commit, changed with --rev]
    #[arg(long, value_enum, value_name = "SCOPE")]
    revision_scope: Option<ScopeArg>,
    /// With --rev-left/--rev-right or --commit: the working copy's top folder. The file or
    /// folder given is taken inside it, and its version control system is used even when the
    /// path is in another one nested deeper
    #[arg(long, value_name = "DIR")]
    repo: Option<PathBuf>,
    /// With --rev-left/--rev-right or --commit: the version control system to read from
    /// (default: the one whose working copy holds the path; Perforce must be named, or a
    /// //depot path given)
    #[arg(long, value_enum, value_name = "VCS")]
    vcs: Option<VcsArg>,
    /// Write a patch file without opening the GUI
    #[arg(long, value_name = "FILE")]
    patch: Option<PathBuf>,
    #[arg(long, value_name = "STYLE", value_enum, default_value = "unified")]
    patch_style: PatchArg,
    /// Context lines for context/unified patches and .pdf reports
    #[arg(long, value_name = "N", default_value_t = 3)]
    context: usize,
    /// Compare in the console only: print differences, exit code 0 = identical, 1 = different, 2 = error
    #[arg(long)]
    cli: bool,
    /// When two files are read in parts instead of being held in memory: when they would need more
    /// than 2 GiB of it (auto), always or never. Files read in parts cannot be edited, and compare
    /// options that need more than a line at a time are named and left out (default: as set in the
    /// options, which is auto)
    #[arg(long, value_enum, value_name = "WHEN")]
    large_files: Option<core::large_file::Mode>,
    /// Read-only three-way merge plan (JSON on stdout, or --report)
    #[arg(long)]
    merge_plan: bool,
    /// Validate this existing result against the three input files (left, base, right)
    #[arg(long, value_name = "RESULT")]
    validate_merge: Option<PathBuf>,
    /// Read-only plan to synchronize two folders (source, destination): JSON on stdout, or
    /// --report; exit code 0 = nothing to do, 1 = changes or conflicts, 2 = error
    #[arg(long, value_enum, value_name = "MODE")]
    sync_plan: Option<SyncArg>,
    /// With --sync-plan: synchronize symbolic links as links, never following them (Unix);
    /// otherwise links are left alone
    #[arg(long, requires = "sync_plan")]
    sync_links: bool,
    /// Apply a --sync-plan file to the folders it was made for, given in the same order, after
    /// checking every file again; needs --yes. Exit code 0 = applied, 2 = nothing changed,
    /// 4 = failed or stopped and undone, 5 = partly applied, recovery required
    #[arg(long, value_name = "PLAN", requires = "yes")]
    sync_apply: Option<PathBuf>,
    /// Confirm that --sync-apply, or the sync jobs of --job, may change and delete files in the
    /// destination folder, and that the jobs of --job may write outside the job file's folder
    #[arg(long)]
    yes: bool,
    /// With --job: print resolved inputs, rules and outputs for each job without running them
    #[arg(long, requires = "job")]
    dry_run: bool,
    /// Run the jobs of a .oxjob file (JSON: compares, reports, sync plans and syncs) in order,
    /// stopping at the first that fails; prints a JSON summary. Sync jobs that apply changes, and
    /// reports or patches outside the job file's folder, need --yes. Exit code: the worst of the jobs (0 identical or applied, 1 different, 2 error,
    /// 4 undone, 5 recovery required)
    #[arg(long, value_name = "FILE")]
    job: Option<PathBuf>,
    /// Undo folder synchronizations that did not finish; exit code 0 = undone, 5 = not all
    #[arg(long)]
    sync_recover: bool,
    /// Undo automatic 3-way folder merges that did not finish (the program ended during one);
    /// prints a JSON summary. Exit code 0 = undone or none, 5 = not all could be undone
    #[arg(long)]
    merge_recover: bool,
    /// Read-only JSON/XML/TOML/YAML semantic comparison of two files, or of three (left, base,
    /// right) with conflicts by path
    #[arg(long)]
    semantic: bool,
    /// Semantic format: json, xml, toml or yaml (default: from the first file's extension)
    #[arg(long, value_name = "FORMAT", requires = "structured_files")]
    format: Option<String>,
    /// Pair object elements of arrays by this member's value instead of by position
    #[arg(long, value_name = "MEMBER", requires = "semantic")]
    array_key: Option<String>,
    /// Rules for some paths of the semantic comparison: ignored paths, array keys and order,
    /// and tolerances (a JSON file). Takes the place of those in --rules
    #[arg(long, value_name = "FILE", requires = "semantic")]
    semantic_profile: Option<PathBuf>,
    /// Check the files against this JSON Schema: exit code 0 = valid, 1 = not valid, 2 = could not
    /// be fully checked. With --semantic, also checks the compared files; with --merge-plan or
    /// --validate-merge, the merge result
    #[arg(long, value_name = "FILE")]
    schema: Option<PathBuf>,
    /// With --semantic and two JSON files: write the changes from the first to the second as a
    /// JSON Patch (RFC 6902)
    #[arg(long, value_name = "FILE", requires = "semantic")]
    json_patch: Option<PathBuf>,
    /// With --semantic and two JSON files: write the changes from the first to the second as a
    /// JSON Merge Patch (RFC 7396), which cannot set a member to null
    #[arg(long, value_name = "FILE", requires = "semantic")]
    merge_patch: Option<PathBuf>,
    /// Read-only comparison of two tables or workbooks by record: CSV and TSV files, and the
    /// sheets of XLSX and ODS files, whose formulas, merged ranges and number formats are
    /// compared apart from their values. Prints JSON, or writes a report with --report (.json,
    /// .md or .html). Exits with 0 when nothing differs, 1 when something does and 2 when the
    /// tables could not be compared as asked
    #[arg(long)]
    table: bool,
    /// With --table: the keys, columns, tolerances and sheets to compare by, a JSON file
    #[arg(long, value_name = "FILE", requires = "table")]
    table_profile: Option<PathBuf>,
    /// With --table: a column whose values tell the records apart, by its name in the first row
    /// or by its place, such as #2; repeatable. Columns are then paired by name
    #[arg(
        long,
        value_name = "COLUMN",
        requires = "table",
        conflicts_with = "table_profile"
    )]
    key: Vec<String>,
    /// Read-only comparison of two firmware files or programs by what they hold: Intel HEX,
    /// S-record and raw images by address; ELF, PE, COFF and Mach-O files and GNU ld or lld
    /// linker maps by section and symbol. JSON on stdout, or --report. Exit code 0 = identical,
    /// 1 = different, 2 = error or not everything could be compared
    #[arg(long)]
    firmware: bool,
    /// With --firmware: the left file is a raw image whose first byte is at this address
    #[arg(long, value_name = "ADDRESS", requires = "firmware", value_parser = number)]
    address_left: Option<u64>,
    /// With --firmware: the right file is a raw image whose first byte is at this address
    #[arg(long, value_name = "ADDRESS", requires = "firmware", value_parser = number)]
    address_right: Option<u64>,
    /// With --firmware: the value of erased memory, such as 0xFF; where only one image has
    /// bytes, those of this value are no difference
    #[arg(long, value_name = "BYTE", requires = "firmware", value_parser = byte)]
    erased: Option<u8>,
    /// With --firmware: the processor to compare of a universal Mach-O file, such as arm64
    #[arg(long, value_name = "NAME", requires = "firmware")]
    arch: Option<String>,
    /// With --firmware: memory whose use is counted, such as FLASH:0x08000000:512K; repeatable.
    /// A linker map brings its own
    #[arg(long, value_name = "NAME:ORIGIN:LENGTH", requires = "firmware", value_parser = core::firmware::parse_region)]
    region: Vec<core::firmware::program::Region>,
    /// Check two files or folders, or with --validate-merge what a merge has made, against a
    /// policy file (JSON). Prints a JSON report; --report also writes it as .json, .md, .xml
    /// (JUnit) or .html. The compare rules are those of the policy, and your settings are not
    /// used. Exit code 0 = met, also with warnings, 1 = not met, 2 = error, 3 = could not be
    /// fully evaluated
    #[arg(long, value_name = "FILE")]
    check_policy: Option<PathBuf>,
    /// With --check-policy: the folder review (.oxmreview) whose decisions count
    #[arg(long, value_name = "SNAPSHOT", requires = "check_policy")]
    review: Option<PathBuf>,
    /// Summarize annotations from this portable .oxmreview
    #[arg(long, value_name = "SNAPSHOT")]
    review_summary: Option<PathBuf>,
    /// Evidence-only potential references for the two selected folder baselines
    #[arg(long)]
    impact: bool,
    /// folder:PATH, git:REV:PATH, svn:REV:PATH, hg:REV:PATH, p4:REV:PATH or review:SIDE:PATH
    /// (zero-based snapshot side)
    #[arg(long, value_name = "SPEC", requires = "baseline_right")]
    baseline_left: Option<String>,
    #[arg(long, value_name = "SPEC", requires = "baseline_left")]
    baseline_right: Option<String>,
    /// Write an opt-in release baseline report (.json/.html/.xml)
    #[arg(long, value_name = "FILE")]
    release_report: Option<PathBuf>,
    /// Flag changed baseline paths containing this literal substring; repeatable
    #[arg(long, value_name = "TEXT")]
    important_path: Vec<String>,
    /// Keep this added baseline path added rather than a suspected rename with edits; repeatable
    #[arg(long, value_name = "PATH")]
    split_rename: Vec<String>,
    /// User interface language code (en, zh-TW, zh-CN, ja, ko, de, fr, es, ru, pt-BR, it, ...)
    #[arg(long, value_name = "CODE")]
    lang: Option<String>,
    /// List available languages
    #[arg(long)]
    list_languages: bool,
    /// Add "OxideMerge" entries to the file manager's context menu (Windows Explorer, Finder
    /// Quick Actions, Nautilus, Nemo or Dolphin)
    #[arg(long)]
    register_shell: bool,
    /// Remove the file manager context menu entries
    #[arg(long)]
    unregister_shell: bool,
    /// Remember a path as the left side for a later compare (Explorer integration)
    #[arg(long, value_name = "PATH")]
    select_left: Option<PathBuf>,
    /// Remember a path as the middle side for a later 3-way compare (Explorer integration)
    #[arg(long, value_name = "PATH")]
    select_middle: Option<PathBuf>,
    /// Compare a path with the side(s) remembered by --select-left and --select-middle
    #[arg(long, value_name = "PATH")]
    compare_to: Option<PathBuf>,
    /// Explorer's Compare entry: compares all items selected together, or one item like --compare-to
    #[arg(long, hide = true)]
    shell_compare: Option<PathBuf>,
    /// File manager entries (Finder, Nautilus, ...): compares the given items, or one item like
    /// --compare-to
    #[arg(long, hide = true)]
    compare_selected: bool,
    /// Developer UI harness: open a named sample scenario (see `--scenario`) with optional
    /// theme, window size and screenshot. Isolates settings under a temp `OXIDEMERGE_CONFIG_DIR`
    /// when that variable is unset.
    #[arg(long, requires = "scenario")]
    ui_test: bool,
    /// Scenario for `--ui-test`: start, text-compare, three-way, folder, identical, table,
    /// binary, xml, image
    #[arg(long, value_name = "NAME", requires = "ui_test")]
    scenario: Option<String>,
    /// Appearance for `--ui-test`: system, light or dark
    #[arg(long, value_enum, requires = "ui_test")]
    theme: Option<ThemeArg>,
    /// Logical window size for `--ui-test`, as WIDTHxHEIGHT (for example 1280x800).
    /// `--geometry` sets the size and the corner together.
    #[arg(long, value_name = "SIZE", requires = "ui_test")]
    window_size: Option<String>,
    /// X11-style window geometry: `WIDTHxHEIGHT`, `+X+Y`, or `WIDTHxHEIGHT+X+Y`.
    /// The size is the inner window. `+X+Y` is the outer corner from the top left,
    /// for example `1280x800+100+100`. `-geometry` is the same option.
    #[arg(long, value_name = "GEOM")]
    geometry: Option<String>,
    /// Save a window picture after the scenario settles, then exit (sets `OXIDEMERGE_SCREENSHOT`)
    #[arg(long, value_name = "FILE", requires = "ui_test")]
    screenshot: Option<PathBuf>,
    /// Compare two PNG screenshots without opening the GUI: ACTUAL then BASELINE.
    /// Exit 0 when within tolerance, 1 when different, 2 on error.
    #[arg(long, num_args = 2, value_names = ["ACTUAL", "BASELINE"])]
    diff_screenshots: Option<Vec<PathBuf>>,
    /// With `--diff-screenshots`: max fraction of pixels that may differ (default 0.002)
    #[arg(long, value_name = "RATIO", requires = "diff_screenshots")]
    diff_tolerance_ratio: Option<f64>,
    /// With `--diff-screenshots`: max mean absolute channel delta (default 3.0)
    #[arg(long, value_name = "DELTA", requires = "diff_screenshots")]
    diff_tolerance_mean: Option<f64>,
}

#[derive(Clone, Copy, ValueEnum)]
enum ThemeArg {
    System,
    Light,
    Dark,
}

/// Translates WinMerge style "/switch" arguments into the equivalent long options.
fn winmerge_args() -> Vec<OsString> {
    normalize_launch_args(std::env::args_os())
}

/// `C:/folder/file` for `/c/folder/file`, as the shell that comes with Git for Windows writes it.
/// It mostly gives a program the first form itself, but not when the name has a `;` or a `=`, say.
fn drive_of_git_bash(arg: &str) -> Option<String> {
    let rest = arg.strip_prefix('/')?;
    let (drive, rest) = rest.split_once('/')?;
    let letter = drive.len() == 1 && drive.starts_with(|c: char| c.is_ascii_alphabetic());
    letter.then(|| format!("{}:/{rest}", drive.to_ascii_uppercase()))
}

/// The files and folders given as Git Bash writes them, by their drives, unless `there` tells that
/// the current drive has a folder of that name. Other options are left alone: `/a/` can be a part
/// of a path to look for.
fn name_drives(cli: &mut Cli, there: impl Fn(&str) -> bool) {
    let drive = |arg: &str| drive_of_git_bash(arg).filter(|_| !there(&arg[..2]));
    let options = [
        &mut cli.ssh_key,
        &mut cli.client_cert,
        &mut cli.client_key,
        &mut cli.output,
        &mut cli.report,
        &mut cli.repo,
        &mut cli.patch,
        &mut cli.validate_merge,
        &mut cli.sync_apply,
        &mut cli.job,
        &mut cli.semantic_profile,
        &mut cli.schema,
        &mut cli.json_patch,
        &mut cli.merge_patch,
        &mut cli.table_profile,
        &mut cli.check_policy,
        &mut cli.review,
        &mut cli.review_summary,
        &mut cli.release_report,
        &mut cli.select_left,
        &mut cli.select_middle,
        &mut cli.compare_to,
        &mut cli.shell_compare,
        &mut cli.screenshot,
    ];
    let screenshots = cli.diff_screenshots.iter_mut().flatten();
    let options = options.into_iter().flatten().chain(screenshots);
    for path in cli.paths.iter_mut().chain(options) {
        if let Some(named) = path.to_str().and_then(drive) {
            *path = named.into();
        }
    }
    // The name of a set of rules has no `/`, and a baseline that is no folder starts otherwise.
    let either = [
        &mut cli.rules,
        &mut cli.baseline_left,
        &mut cli.baseline_right,
    ];
    for text in either.into_iter().flatten() {
        if let Some(named) = drive(text) {
            *text = named;
        }
    }
}

/// The files and folders given in a form that the system takes, however long they are.
fn reach(cli: &mut Cli) {
    complete(cli, core::fsutil::reachable);
}

/// Has `full` complete the files and folders given that are in the current folder: not addresses,
/// nor what is in the folder of `--repo`.
fn complete(cli: &mut Cli, full: impl Fn(PathBuf) -> PathBuf) {
    let address = |text: &str| core::web::is_url(text) || core::remote_url::is_remote_url(text);
    let others = [&mut cli.output, &mut cli.report, &mut cli.patch];
    let compared = cli.paths.iter_mut().filter(|_| cli.repo.is_none());
    for path in compared.chain(others.into_iter().flatten()) {
        if !path.to_str().is_some_and(address) {
            *path = full(std::mem::take(path));
        }
    }
}

fn normalize_launch_args(args: impl IntoIterator<Item = OsString>) -> Vec<OsString> {
    let mut out: Vec<OsString> = Vec::new();
    for a in args {
        // A name that is not Unicode is a path, and no switch.
        let a = match a.into_string() {
            Ok(a) => a,
            Err(a) => {
                out.push(a);
                continue;
            }
        };
        if a == "-geometry" {
            out.push("--geometry".into());
            continue;
        }
        if let Some(value) = a.strip_prefix("-geometry=") {
            out.push("--geometry".into());
            out.push(value.into());
            continue;
        }
        if cfg!(windows) && a.starts_with('/') && a.len() > 1 && !a[1..].contains(['/', '\\', ':'])
        {
            let sw = a[1..].to_ascii_lowercase();
            let mapped = match sw.as_str() {
                "r" => Some("--recursive"),
                "f" => Some("--filter"),
                "o" => Some("--output"),
                "or" => Some("--report"),
                "dl" => Some("--dl"),
                "dm" => Some("--dm"),
                "dr" => Some("--dr"),
                "wl" => Some("--wl"),
                "wm" => Some("--wm"),
                "wr" => Some("--wr"),
                "t" => Some("--compare-as"),
                "m" => Some("--method"),
                "e" | "u" | "x" | "s" | "minimize" | "maximize" | "noninteractive" | "noprefs"
                | "ub" | "fl" | "fm" | "fr" => None,
                _ => {
                    out.push(a.into());
                    continue;
                }
            };
            if let Some(m) = mapped {
                out.push(m.into());
            }
            continue;
        }
        out.push(a.into());
    }
    out
}

fn apply_cli_options(cli: &Cli, cfg: &mut Config) {
    if let Some(ws) = cli.ignore_ws {
        cfg.diff.whitespace = match ws {
            WsArg::Compare => WhitespaceMode::Compare,
            WsArg::Change => WhitespaceMode::IgnoreChange,
            WsArg::All => WhitespaceMode::IgnoreAll,
        };
    }
    cfg.diff.ignore_case |= cli.ignore_case;
    cfg.diff.ignore_blank_lines |= cli.ignore_blank;
    cfg.diff.ignore_eol |= cli.ignore_eol;
    cfg.diff.ignore_numbers |= cli.ignore_numbers;
    cfg.diff.ignore_comments |= cli.ignore_comments;
    cfg.diff.prettify |= cli.prettify;
    if let Some(t) = cli.numeric_tolerance {
        cfg.diff.numeric_tolerance_enabled = true;
        cfg.diff.numeric_tolerance = t.abs();
    }
    if let Some(m) = cli.method {
        cfg.folder.method = method(m);
    }
    if cli.recursive {
        cfg.folder.recursive = true;
    }
    cfg.folder.structured |= cli.structured;
    if let Some(mode) = cli.large_files {
        cfg.large_files = mode;
    }
}

fn method(m: MethodArg) -> CompareMethod {
    match m {
        MethodArg::Full => CompareMethod::FullContents,
        MethodArg::Quick => CompareMethod::QuickContents,
        MethodArg::Binary => CompareMethod::BinaryContents,
        MethodArg::Date => CompareMethod::Date,
        MethodArg::Datesize => CompareMethod::DateSize,
        MethodArg::Size => CompareMethod::Size,
    }
}

fn file_kind(k: KindArg) -> FileKind {
    match k {
        KindArg::Text => FileKind::Text,
        KindArg::Binary => FileKind::Binary,
        KindArg::Image => FileKind::Image,
        KindArg::Web => FileKind::Web,
    }
}

fn patch_style(p: PatchArg) -> PatchStyle {
    match p {
        PatchArg::Normal => PatchStyle::Normal,
        PatchArg::Context => PatchStyle::Context,
        PatchArg::Unified => PatchStyle::Unified,
    }
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum VcsArg {
    Git,
    Svn,
    Hg,
    P4,
}

/// With --rev-left/--rev-right or --commit, captures both revisions of the one path given
/// (or the current folder) and puts their copies in its place, read-only and labeled.
fn capture_revisions(
    cli: &mut Cli,
    paths: &mut Vec<PathBuf>,
    stop: &AtomicBool,
) -> anyhow::Result<Option<core::revisions::Capture>> {
    use core::revisions::{Request, Scope};
    if cli.rev_left.is_none() && cli.commit.is_none() {
        anyhow::ensure!(
            cli.repo.is_none() && cli.vcs.is_none(),
            "--repo and --vcs need --rev-left/--rev-right or --commit"
        );
        anyhow::ensure!(
            cli.revision_scope.is_none() || cli.git_rev.is_some(),
            "--revision-scope needs --rev, --rev-left/--rev-right or --commit"
        );
        return Ok(None);
    }
    anyhow::ensure!(
        paths.len() <= 1,
        "--rev-left/--rev-right and --commit compare one file or folder"
    );
    let path = paths.first().cloned().unwrap_or_else(|| PathBuf::from("."));
    let scope = match cli.revision_scope {
        Some(ScopeArg::Changed) => Scope::Changed,
        _ => Scope::Full,
    };
    let req = match (&cli.rev_left, &cli.rev_right, &cli.commit) {
        (Some(left), Some(right), _) => Request {
            path,
            left: left.clone(),
            right: right.clone(),
            scope,
            merge_base: cli.merge_base,
            ..Request::default()
        },
        (_, _, Some(commit)) => {
            anyhow::ensure!(cli.parent >= 1, "--parent counts from 1");
            Request::commit(path, commit, cli.parent, scope)
        }
        _ => unreachable!("clap requires both revisions"),
    };
    let req = Request {
        repo: cli.repo.clone(),
        provider: match cli.vcs {
            None => core::revisions::Provider::Auto,
            Some(VcsArg::Git) => core::revisions::Provider::Git,
            Some(VcsArg::Svn) => core::revisions::Provider::Subversion,
            Some(VcsArg::Hg) => core::revisions::Provider::Mercurial,
            Some(VcsArg::P4) => core::revisions::Provider::Perforce,
        },
        ..req
    };
    let capture = core::revisions::capture(&req, stop)?;
    let labels = capture.labels();
    if let Some(n) = capture.unchanged_omitted {
        let note = i18n::trf("revisions.unchanged_omitted", &[("n", n.to_string())]);
        eprintln!("note: {note}");
    }
    if !capture.skipped.is_empty() {
        eprintln!(
            "note: {}",
            i18n::trf(
                "revisions.skipped",
                &[
                    ("n", capture.skipped.len().to_string()),
                    ("paths", capture.skipped.join(", ")),
                ],
            )
        );
    }
    if !capture.skipped_differ.is_empty() {
        note_known_to_differ(&capture.skipped_differ);
    }
    // The file given, by whatever path. A file of the folder given is one of those compared when a
    // revision has it as well: a new file, such as an earlier report, is only in the working tree.
    let given = &capture.request.path;
    if core::perforce::is_depot_path(given) {
        for out in cli.report.iter().chain(&cli.patch) {
            let places = match std::fs::symlink_metadata(out) {
                Ok(there) if !there.is_dir() => core::perforce::places_in(given, out, stop),
                _ => Vec::new(),
            };
            let mut compared = false;
            for rel in places {
                compared |= rel.as_os_str().is_empty() || capture.has_file(&rel, stop)?;
            }
            anyhow::ensure!(!compared, replaces_compared(out));
        }
    } else {
        for out in cli.report.iter().chain(&cli.patch) {
            anyhow::ensure!(!same_output(given, out), replaces_compared(out));
        }
        refuse_outputs_in(cli, given, |rel| capture.has_file(rel, stop))?;
    }
    cli.dl.get_or_insert(labels[0].clone());
    cli.dr.get_or_insert(labels[1].clone());
    // Copies of revisions: never saved over.
    cli.wl = true;
    cli.wr = true;
    *paths = capture.paths.to_vec();
    Ok(Some(capture))
}

/// Says which of the paths that could not be copied are not the same on both sides.
fn note_known_to_differ(paths: &[String]) {
    let facts = [("n", paths.len().to_string()), ("paths", paths.join(", "))];
    eprintln!("note: {}", i18n::trf("revisions.skipped_differ", &facts));
}

/// The exit code of a compare of two revisions: they differ too when what does is in the paths
/// that could not be copied, such as a submodule at another commit.
fn with_left_out(code: u8, revisions: &Option<core::revisions::Capture>) -> u8 {
    let differ = revisions.as_ref().map(|c| !c.skipped_differ.is_empty());
    match (code, differ) {
        (0, Some(true)) => 1,
        _ => code,
    }
}

/// `path` as it was in revision `rev` of its Git repository, Subversion working copy or
/// Mercurial repository, in a temporary folder that lives as long as the returned guard.
/// Of a folder it is with the changed files alone, unless `scope` says otherwise.
fn git_copy(
    path: &std::path::Path,
    rev: &str,
    scope: core::revisions::Scope,
) -> anyhow::Result<(tempfile::TempDir, PathBuf)> {
    core::vcs::copy_to_compare(path, rev, scope, &AtomicBool::new(false))
}

/// What of a folder `--rev` compares: what changed, unless `--revision-scope full` is given.
fn rev_scope(cli: &Cli) -> core::revisions::Scope {
    match cli.revision_scope {
        Some(ScopeArg::Full) => core::revisions::Scope::Full,
        _ => core::revisions::Scope::Changed,
    }
}

/// Tells about the patterns of the rules that are not valid regular expressions: the compare
/// goes on without them.
fn warn_bad_patterns(d: &core::diff::DiffOptions) {
    let mut patterns: Vec<&str> = Vec::new();
    if d.line_filters_enabled {
        patterns.extend(d.line_filters.iter().map(String::as_str));
    }
    if d.substitutions_enabled {
        patterns.extend(d.substitutions.iter().map(|(f, _)| f.as_str()));
    }
    if d.block_filters_enabled {
        patterns.extend(
            d.block_filters
                .iter()
                .flat_map(|(s, e)| [s.as_str(), e.as_str()]),
        );
    }
    for p in patterns {
        if !p.is_empty() && regex::Regex::new(p).is_err() {
            let pattern = p.to_string();
            eprintln!(
                "note: {}",
                i18n::trf("opt.invalid_regex", &[("pattern", pattern)])
            );
        }
    }
}

/// An address or size: decimal or `0x…`.
fn number(s: &str) -> Result<u64, String> {
    core::firmware::parse_number(s).ok_or_else(|| "expected a number such as 0x08000000".into())
}

/// A byte: decimal or `0x…`.
fn byte(s: &str) -> Result<u8, String> {
    number(s)
        .ok()
        .and_then(|n| u8::try_from(n).ok())
        .ok_or_else(|| "expected a byte such as 0xFF".into())
}

fn finite_number(s: &str) -> Result<f64, String> {
    match s.parse::<f64>() {
        Ok(v) if v.is_finite() => Ok(v),
        Ok(_) => Err("expected a finite number".into()),
        Err(e) => Err(e.to_string()),
    }
}

thread_local! {
    /// Set while a job runs: its reports and patches never replace a link or special file.
    static JOB_OUTPUT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Writes a report or patch whole or not at all, so a failed run leaves no file that looks done.
fn export(path: &std::path::Path, text: &str) -> anyhow::Result<()> {
    write_output(path, text.as_bytes())
}

/// Where a file is or would be: its folder without links, and its name as given.
fn place_of(path: &std::path::Path) -> Option<PathBuf> {
    let path = std::path::absolute(path).ok()?;
    match (
        path.parent().map(std::path::Path::canonicalize),
        path.file_name(),
    ) {
        (Some(Ok(folder)), Some(name)) => Some(core::fsutil::without_own_share(folder).join(name)),
        _ => Some(path),
    }
}

/// Whether two paths are one file, that is there or is not yet. What is no regular file, such as
/// `/dev/null`, takes any number of outputs.
fn same_output(a: &std::path::Path, b: &std::path::Path) -> bool {
    let special = |p: &std::path::Path| {
        // `NUL` and the like, which Windows says nothing about
        let device = |p: PathBuf| cfg!(windows) && p.to_string_lossy().starts_with(r"\\.\");
        std::fs::metadata(p).is_ok_and(|m| !m.is_file() && !m.is_dir())
            || std::path::absolute(p).is_ok_and(device)
    };
    if special(a) && special(b) {
        return false;
    }
    let place = |p: &std::path::Path| {
        let place = place_of(p)?;
        // Two files that are not there yet are one in most folders of these systems.
        match cfg!(any(windows, target_os = "macos")) {
            true => Some(PathBuf::from(place.to_string_lossy().to_lowercase())),
            false => Some(place),
        }
    };
    core::fsutil::same_file(a, b) || (place(a).is_some() && place(a) == place(b))
}

fn replaces_compared(out: &std::path::Path) -> String {
    let out = out.display();
    format!("{out}: a report or patch cannot replace a compared file")
}

/// Refuses a report or patch that would take the place of a file in `folder` that what is
/// compared with it, or in its place, has as well, as `has` tells by the path in the folder.
fn refuse_outputs_in(
    cli: &Cli,
    folder: &std::path::Path,
    has: impl Fn(&std::path::Path) -> anyhow::Result<bool>,
) -> anyhow::Result<()> {
    let Ok(folder) = core::git::dunce_canonical(folder) else {
        return Ok(());
    };
    for out in cli.report.iter().chain(&cli.patch) {
        // A link in the folder is one of its files, wherever it leads.
        let places = [
            core::git::canonical_path(out),
            core::git::dunce_canonical(out),
        ];
        let mut compared = false;
        for place in places.into_iter().flatten() {
            let file = std::fs::symlink_metadata(&place).is_ok_and(|m| !m.is_dir());
            match place.strip_prefix(&folder) {
                Ok(rel) if file && !rel.as_os_str().is_empty() => compared |= has(rel)?,
                _ => {}
            }
        }
        anyhow::ensure!(!compared, replaces_compared(out));
    }
    Ok(())
}

/// Refuses a report or patch that would take the place of a compared file, or of the other one.
/// `paths` are those given, or what is compared in their place. A file of a compared folder is one
/// when another side has it too: an earlier report in a folder is on that side only.
fn check_outputs(cli: &Cli, paths: &[PathBuf]) -> anyhow::Result<()> {
    let outputs: Vec<&PathBuf> = cli.report.iter().chain(&cli.patch).collect();
    for out in &outputs {
        let compared = paths.iter().any(|input| same_output(input, out));
        anyhow::ensure!(!compared, replaces_compared(out));
    }
    for (i, folder) in paths.iter().enumerate() {
        let others = paths.iter().enumerate().filter(|(j, _)| *j != i);
        let others: Vec<&PathBuf> = others.map(|(_, other)| other).collect();
        refuse_outputs_in(cli, folder, |rel| {
            let file = |other: &&PathBuf| {
                let there = std::fs::symlink_metadata(other.join(rel));
                // The copy of a revision is without what could not be copied.
                there.is_ok_and(|m| !m.is_dir())
                    || core::git::unexported(other)
                        .iter()
                        .any(|name| core::git::left_out_has(name, rel))
                    || core::vcs::unchanged_has(other, rel)
            };
            Ok(others.iter().any(file))
        })?;
    }
    if let [report, patch] = outputs[..] {
        anyhow::ensure!(
            !same_output(report, patch),
            "{}: the report and the patch cannot be one file",
            report.display()
        );
    }
    Ok(())
}

fn write_output(path: &std::path::Path, bytes: &[u8]) -> anyhow::Result<()> {
    if JOB_OUTPUT.get() {
        core::fsutil::write_atomic_report(path, bytes)
    } else {
        core::fsutil::write_atomic_with(path, bytes, false)
    }
}

/// How much of the differences an HTML report shows, from the command line.
fn report_detail(cli: &Cli) -> core::report::ReportDetail {
    cli.report_detail.map(Into::into).unwrap_or_default()
}

/// Whether a report file is a PDF.
fn is_pdf(path: &std::path::Path) -> bool {
    core::text::extension(path) == "pdf"
}

/// How a .pdf report is laid out, from the command line.
fn pdf_options(cli: &Cli, cfg: &Config) -> core::pdf_report::PdfOptions {
    use core::pdf_report::{Layout, PageSize, PdfOptions};
    PdfOptions {
        page: match cli.page_size {
            PageArg::A4 => PageSize::A4,
            PageArg::Letter => PageSize::Letter,
        },
        portrait: cli.portrait,
        layout: if cli.unified {
            Layout::Unified
        } else {
            Layout::SideBySide
        },
        context: (!cli.whole_file).then_some(cli.context),
        theme: Some(ui::theme_import::shown_light(cfg)),
    }
}

/// Notes options that only apply to a .pdf report when no such report is written.
fn note_pdf_options(cli: &Cli) {
    if cli.report.as_deref().is_some_and(is_pdf) {
        return;
    }
    let set: Vec<&str> = [
        (cli.portrait, "--portrait"),
        (cli.unified, "--unified"),
        (cli.whole_file, "--whole-file"),
        (!matches!(cli.page_size, PageArg::A4), "--page-size"),
    ]
    .into_iter()
    .filter_map(|(on, name)| on.then_some(name))
    .collect();
    if !set.is_empty() {
        let verb = if set.len() == 1 { "applies" } else { "apply" };
        eprintln!("note: {} only {verb} to .pdf reports", set.join(", "));
    }
}

/// Non-interactive operations (console compare, report, patch). Returns the process exit code.
/// Where the command line reads the password of an encrypted archive from.
const ARCHIVE_PASSWORD_ENV: &str = "OXIDEMERGE_ARCHIVE_PASSWORD";

fn run_batch(cli: &Cli, cfg: &Config) -> anyhow::Result<u8> {
    if analysis_mode(cli) {
        return run_analysis(cli, cfg);
    }
    let mut cli_paths = cli.paths.clone();
    let mut _git_temp = None;
    let mut _git_work_temp = None;
    let mut git_desc = None;
    if let (Some(rev), [path]) = (&cli.git_rev, &cli.paths[..]) {
        let (temp, copy) = git_copy(path, rev, rev_scope(cli))?;
        let rev = core::vcs::rev_or_default(path, rev);
        git_desc = Some(format!("{} @ {rev}", path.display()));
        let (work_temp, work) = core::vcs::working_side_of_revision(path)?;
        cli_paths = vec![copy, work];
        _git_temp = Some(temp);
        if let Some(work_temp) = work_temp {
            _git_work_temp = Some(work_temp);
        }
    }
    check_outputs(cli, &cli_paths)?;
    // Archives are compared as the folders they unpack to, as the window compares them,
    // under their own names; so is an archive with a folder. An encrypted one is opened with
    // the password in `OXIDEMERGE_ARCHIVE_PASSWORD`, kept out of the command line, where other
    // users could read it.
    let mut _archive_temps = Vec::new();
    let mut archive_names = None;
    let unpacked = |p: &PathBuf| {
        core::archive::is_archive(p) && core::unpacker::find(&cfg.comparison_options(), p).is_none()
    };
    if cli.git_rev.is_none()
        && cli.kind.is_none()
        && cli_paths.iter().any(unpacked)
        && cli_paths.iter().all(|p| p.is_dir() || unpacked(p))
    {
        let password = std::env::var(ARCHIVE_PASSWORD_ENV).ok();
        let mut roots = Vec::new();
        for p in &cli_paths {
            if p.is_dir() {
                roots.push(p.clone());
                continue;
            }
            if let Some(pw) = &password {
                core::archive::give_password(p, zeroize::Zeroizing::new(pw.clone()));
            }
            let temp = core::archive::extract_to_temp(p);
            core::archive::forget_password(p);
            let temp =
                temp.map_err(|e| match e.downcast_ref::<core::archive::NeedsPassword>() {
                    Some(n) if !n.wrong => anyhow::anyhow!(
                        "{}: it is encrypted; give its password in {ARCHIVE_PASSWORD_ENV}",
                        p.display()
                    ),
                    Some(_) => anyhow::anyhow!(
                        "{}: the password in {ARCHIVE_PASSWORD_ENV} is wrong",
                        p.display()
                    ),
                    None => e,
                })?;
            let skipped = core::archive::skipped(temp.path());
            if !skipped.is_empty() {
                eprintln!(
                    "note: {} entries of {} not unpacked, so not compared: {}",
                    skipped.len(),
                    p.display(),
                    skipped.join(", ")
                );
            }
            roots.push(temp.path().to_path_buf());
            _archive_temps.push(temp);
        }
        // A file in an archive is known only now.
        check_outputs(cli, &roots)?;
        archive_names = Some(std::mem::replace(&mut cli_paths, roots));
    }
    let paths = &cli_paths;
    let cli_desc = |cli: &Cli, i: usize| match (i, &git_desc) {
        (0, Some(d)) if cli.dl.is_none() => Some(d.clone()),
        _ => cli_desc(cli, i),
    };
    if !(2..=3).contains(&paths.len()) {
        anyhow::bail!(
            "two or three paths are required, {} were given",
            paths.len()
        );
    }
    if cli.report_diffs && cli.report.is_none() {
        eprintln!("note: --report-diffs needs --report");
    }
    if cli.report_hide_paths && cli.report.is_none() {
        eprintln!("note: --report-hide-paths needs --report");
    }
    if cli.report_detail.is_some() {
        let html = cli.report.as_deref().map(ReportFormat::from_path) == Some(ReportFormat::Html);
        if cli.report.is_none() {
            eprintln!("note: --report-detail needs --report");
        } else if !html || cli.slideshow {
            eprintln!("note: --report-detail only applies to .html reports");
        }
    }
    if cli.slideshow && cli.report.is_none() {
        eprintln!("note: --slideshow needs --report");
    }
    note_pdf_options(cli);
    // A slideshow is an HTML report.
    let report_format = |r: &std::path::Path| match ReportFormat::from_path(r) {
        ReportFormat::Html if cli.slideshow => ReportFormat::Slideshow,
        f => {
            if cli.slideshow {
                eprintln!("note: --slideshow only applies to .html reports");
            }
            f
        }
    };
    let patch = match &cli.patch {
        Some(_) if paths.len() != 2 => {
            eprintln!("note: --patch needs two paths; no patch written");
            None
        }
        p => p.as_ref(),
    };
    if paths.iter().all(|p| p.is_dir()) {
        let filter_spec = cli.filter.clone().unwrap_or_else(|| cfg.filter.clone());
        let filter = FileFilter::resolve(&filter_spec, &core::filter::load_all_filters());
        // A folder compared with a revision leaves out what Git ignores in it, as the window
        // does: build output and the like are in no revision.
        let mut left_out_differs = false;
        let filter = match (&cli.git_rev, &cli.paths[..]) {
            (Some(rev), [work]) => {
                let never = std::sync::atomic::AtomicBool::new(false);
                if let Some(n) = core::vcs::unchanged_left_out(&paths[0]) {
                    let note = i18n::trf("revisions.unchanged_omitted", &[("n", n.to_string())]);
                    eprintln!("note: {note}");
                }
                let (left_out, differ) = core::vcs::left_out(work, rev, &paths[0], &never)?;
                if !left_out.is_empty() {
                    eprintln!(
                        "note: {}",
                        i18n::trf(
                            "msg.submodules_unexported",
                            &[("names", left_out.join(", "))]
                        )
                    );
                }
                if !differ.is_empty() {
                    note_known_to_differ(&differ);
                    left_out_differs = true;
                }
                core::vcs::without_ignored(filter, work, &paths[0], &never)
            }
            _ => filter,
        };
        let progress = Progress::default();
        let mut fopts = cfg.folder.clone();
        fopts.recursive = cli.recursive || fopts.recursive;
        let items = Scanner {
            roots: paths,
            filter: &filter,
            fopts: &fopts,
            dopts: &cfg.diff,
            progress: &progress,
        }
        .run();
        let mut shown: Vec<PathBuf> = archive_names.clone().unwrap_or_else(|| paths.clone());
        if let Some(d) = &git_desc {
            shown[0] = PathBuf::from(d);
        }
        let display: Vec<String> = shown.iter().map(|p| p.display().to_string()).collect();
        let files: Vec<&core::folder::DirItem> = items
            .iter()
            .filter(|i| !i.is_dir || i.children.is_empty())
            .collect();
        // Folders left uncompared (not recursive) say nothing about their files.
        let different = files.iter().any(|i| {
            i.status != CmpStatus::Identical && !(i.is_dir && i.status == CmpStatus::NotCompared)
        });
        let mut failed = files.iter().any(|i| i.status == CmpStatus::Error);
        // The names reports give the folders.
        let named = core::report::shown_roots(&shown, cli.report_hide_paths);
        let info = core::report::FolderReportInfo {
            change_statistics: false,
            reuse_statistics: false,
            method: Some(fopts.method),
            filter: filter_spec.clone(),
            scope: None,
            hide_paths: cli.report_hide_paths,
            detail: report_detail(cli),
        };
        if let Some(r) = cli.report.as_deref().filter(|r| is_pdf(r)) {
            if cli.slideshow {
                eprintln!("note: --slideshow only applies to .html reports");
            }
            let fonts = ui::fonts::document_fonts(i18n::current_language());
            let pdf = core::pdf_report::folder_pdf(
                &files,
                paths,
                &shown,
                cli.report_diffs.then_some(&cfg.diff),
                &cfg.rules,
                &info,
                &[],
                &fonts,
                &pdf_options(cli, cfg),
            )
            .map_err(anyhow::Error::msg)?;
            write_output(r, &pdf)?;
        } else if let Some(r) = &cli.report {
            let format = report_format(r);
            if cli.report_diffs {
                match format {
                    ReportFormat::Html => {}
                    ReportFormat::Slideshow => {
                        eprintln!("note: a slideshow shows the differences; --report-diffs ignored")
                    }
                    _ => eprintln!("note: --report-diffs only applies to .html and .pdf reports"),
                }
            }
            let text = match format {
                ReportFormat::Slideshow => core::report::folder_slideshow(
                    &files, paths, &shown, &cfg.diff, &cfg.rules, &info,
                ),
                ReportFormat::Html => core::report::folder_html(
                    &files,
                    paths,
                    &shown,
                    cli.report_diffs.then_some(&cfg.diff),
                    &cfg.rules,
                    &info,
                ),
                f => {
                    let redact =
                        core::html_report::Redact::new(cli.report_hide_paths, paths, &shown);
                    core::report::generate(&files, &named, f, &cfg.rules, &redact)
                }
            };
            export(r, &text)?;
        }
        if let Some(p) = patch {
            let patch = core::patch::folder_patch(
                paths,
                &display,
                &items,
                &cfg.diff,
                patch_style(cli.patch_style),
                cli.context,
            );
            // A file that is not text, such as a picture, is never in a text patch, as `diff`
            // says only that such files differ: a note. A text file whose changes could not be
            // written, such as one not in UTF-8, is an error.
            // These lines are in English whatever the window's language, as the rest of what
            // the command line prints is, so a script reads the same words on every system;
            // the reason for a text file is the patch writer's own, which is English too.
            for l in &patch.left_out {
                if l.binary {
                    eprintln!("note: {} left out of the patch: not a text file", l.file);
                } else {
                    eprintln!("error: {} left out of the patch: {}", l.file, l.why);
                }
            }
            export(p, &patch.text)?;
            // The patch is written so what it holds can be used, but the run fails: a script
            // applying it must not take it for all the text changes.
            if patch.lost_text() {
                let lost = patch.left_out.iter().filter(|l| !l.binary).count();
                let files = if lost == 1 { "file" } else { "files" };
                eprintln!("error: the patch leaves out the changes of {lost} text {files}");
                failed = true;
            }
        }
        if cli.cli {
            let changed: Vec<&core::folder::DirItem> = files
                .iter()
                .copied()
                .filter(|i| {
                    i.status != CmpStatus::Identical
                        && !(i.is_dir && i.status == CmpStatus::NotCompared)
                })
                .collect();
            print!(
                "{}",
                core::report::generate(
                    &changed,
                    &shown,
                    ReportFormat::Text,
                    &cfg.rules,
                    &core::html_report::Redact::new(false, &[], &[]),
                )
            );
        }
        return Ok(match failed {
            true => 2,
            false => u8::from(different || left_out_differs),
        });
    }
    if cli.report_diffs && cli.report.is_some() {
        eprintln!("note: --report-diffs only applies to folder compares");
    }
    if cli.report_hide_paths && cli.report.is_some() {
        eprintln!("note: --report-hide-paths only applies to folder compares");
    }
    let kind = match cli.kind {
        Some(k) => file_kind(k),
        None if paths
            .iter()
            .any(|p| core::web::is_url(&p.to_string_lossy()))
            || (cli.output.is_none()
                && cli.patch.is_none()
                && core::web::are_html_files(paths)) =>
        {
            FileKind::Web
        }
        None if core::unpacker::are_images(&cfg.comparison_options(), paths) => FileKind::Image,
        None => {
            if paths.iter().any(|p| {
                core::unpacker::find(&cfg.comparison_options(), p).is_none()
                    && core::text::detect_kind(p) == FileKind::Binary
            }) {
                FileKind::Binary
            } else {
                FileKind::Text
            }
        }
    };
    if let Some(code) = large_cli::compare(cli, cfg, paths, kind, patch)? {
        return Ok(code);
    }
    if matches!(kind, FileKind::Binary | FileKind::Image) {
        if cli.report.is_some() {
            eprintln!("note: --report is not written for binary or image files");
        }
        if patch.is_some() {
            eprintln!("note: --patch is not written for binary or image files");
        }
        let data = paths
            .iter()
            .map(|p| std::fs::read(p).map_err(|e| anyhow::anyhow!("{}: {e}", p.display())))
            .collect::<Result<Vec<_>, _>>()?;
        if kind == FileKind::Image {
            // The same bytes are the same image, whether it can be read or not.
            let same_bytes = data.windows(2).all(|d| d[0] == d[1]);
            let lines = if same_bytes {
                Ok(Vec::new())
            } else {
                ui::image_view::ImageView::load(paths.clone(), cfg).map(|v| {
                    if let Some(scale) = v.drawn_scale() {
                        eprintln!(
                            "note: SVG files are drawn {} times their own size to be compared: \
                             the pixels and places given are those of the drawings",
                            (f64::from(scale) * 1000.0).round() / 1000.0
                        );
                    }
                    for name in v.left_out() {
                        eprintln!("note: a picture that an SVG file links to is not drawn: {name}");
                    }
                    v.differences(100)
                })
            };
            match lines {
                Ok(lines) => {
                    // Such as metadata, or the later frames of an animation.
                    if lines.is_empty() && !same_bytes {
                        eprintln!(
                            "note: the pixels compared are the same, but the files are not; \
                             -t binary compares their bytes"
                        );
                    }
                    if cli.cli {
                        lines.iter().for_each(|line| println!("{line}"));
                        if lines.is_empty() {
                            println!("{}", i18n::tr("msg.images_identical"));
                        }
                    }
                    return Ok(u8::from(!lines.is_empty()));
                }
                // Only its name says that the file is an image.
                Err(e) if cli.kind.is_none() => eprintln!("note: {e}; comparing the bytes"),
                Err(e) => return Err(e),
            }
        }
        let ranges = core::binary::diff_ranges(&data.iter().map(Vec::as_slice).collect::<Vec<_>>());
        if cli.cli {
            for r in ranges.iter().take(100) {
                println!("0x{:08X}-0x{:08X} differ", r.start, r.end - 1);
            }
            if ranges.is_empty() {
                println!("{}", i18n::tr("msg.binary_identical"));
            }
        }
        return Ok(u8::from(!ranges.is_empty()));
    }
    let mut docs: Vec<core::text::TextDoc> = if kind == FileKind::Web {
        let urls = paths
            .iter()
            .map(|p| core::web::location(p))
            .collect::<Result<Vec<_>, _>>()?;
        core::web::fetch_pages(&urls, &Default::default())?
            .iter()
            .map(|p| core::web::page_text(p, cfg.web_mode))
            .map(|text| core::text::TextDoc::from_text(None, &text))
            .collect()
    } else {
        paths
            .iter()
            .map(|p| core::unpacker::load_doc(p, &cfg.comparison_options(), None))
            .collect::<Result<_, _>>()?
    };
    if cfg.diff.prettify {
        for d in &mut docs {
            let text = d.text();
            let pretty = core::prettify::detect(d.path.as_deref(), &text)
                .and_then(|f| core::prettify::format(&text, f));
            if let Some(p) = pretty {
                d.lines = core::text::split_lines(&p).0;
            }
        }
    }
    let syntax = paths.iter().find_map(|p| core::comments::for_path(p));
    let refs: Vec<&[String]> = docs.iter().map(|d| d.lines.as_slice()).collect();
    let mut result = core::diff::compute_with(&refs, &cfg.diff, syntax);
    core::diff::include_doc_formats(&mut result, &docs.iter().collect::<Vec<_>>(), &cfg.diff);
    if let Some(r) = cli.report.as_deref().filter(|r| is_pdf(r)) {
        if cli.slideshow {
            eprintln!("note: --slideshow only applies to .html reports");
        }
        let titles: Vec<String> = (0..docs.len())
            .map(|i| cli_desc(cli, i).unwrap_or_else(|| paths[i].display().to_string()))
            .collect();
        let fonts = ui::fonts::document_fonts(i18n::current_language());
        let pdf = core::pdf_report::text_pdf(
            &titles,
            &refs,
            &result,
            &cfg.diff,
            &[],
            &cfg.rules,
            &[],
            &fonts,
            &pdf_options(cli, cfg),
        )
        .map_err(anyhow::Error::msg)?;
        write_output(r, &pdf)?;
    } else if let Some(r) = &cli.report {
        // One note per problem: another type is written as HTML, a slideshow if asked for.
        let format = match ReportFormat::from_path(r) {
            ReportFormat::Html | ReportFormat::Xml => report_format(r),
            _ if cli.slideshow => {
                eprintln!(
                    "note: text compares are reported as .html or .xml; writing an HTML slideshow"
                );
                ReportFormat::Slideshow
            }
            _ => {
                eprintln!("note: text compares are reported as .html or .xml; writing HTML");
                ReportFormat::Html
            }
        };
        let titles: Vec<String> = (0..docs.len())
            .map(|i| cli_desc(cli, i).unwrap_or_else(|| paths[i].display().to_string()))
            .collect();
        export(
            r,
            &core::report::text_report(
                format,
                &titles,
                &refs,
                &result,
                &cfg.diff,
                &[],
                &cfg.rules,
                report_detail(cli),
            ),
        )?;
    }
    if docs.len() == 2 {
        let name = |i: usize| cli_desc(cli, i).unwrap_or_else(|| paths[i].display().to_string());
        let (na, nb) = (name(0), name(1));
        let date = |i: usize| {
            std::fs::metadata(&paths[i])
                .and_then(|m| m.modified())
                .map(|t| core::report::fmt_time(Some(t)))
                .unwrap_or_default()
        };
        let (da, db) = (date(0), date(1));
        let input = core::patch::PatchInput {
            name_a: &na,
            name_b: &nb,
            date_a: &da,
            date_b: &db,
            a: &docs[0].lines,
            b: &docs[1].lines,
            final_newline_a: docs[0].final_newline,
            final_newline_b: docs[1].final_newline,
        };
        let text = core::patch::make_doc_patch(
            &input,
            &[&docs[0], &docs[1]],
            &cfg.diff,
            patch_style(cli.patch_style),
            cli.context,
        );
        match text {
            Ok(text) => {
                if let Some(p) = patch {
                    export(p, &text)?;
                }
                if cli.cli {
                    print!("{text}");
                }
            }
            Err(e) if patch.is_some() => return Err(anyhow::anyhow!(e)),
            Err(e) if cli.cli => println!(
                "{}\n{e}",
                if result.is_identical() {
                    "Identical"
                } else {
                    "Different"
                }
            ),
            Err(_) => {}
        }
    } else if cli.cli {
        for b in result.blocks.iter().filter(|b| !b.ignored) {
            println!(
                "{:?}: left {}-{}, middle {}-{}, right {}-{}",
                b.kind,
                b.ranges[0].start + 1,
                b.ranges[0].end,
                b.ranges[1].start + 1,
                b.ranges[1].end,
                b.ranges[2].start + 1,
                b.ranges[2].end
            );
        }
    }
    Ok(u8::from(!result.is_identical()))
}

/// Whether `--schema` is what is asked for, and not a part of another analysis.
fn schema_alone(cli: &Cli) -> bool {
    let with = cli.semantic || cli.merge_plan || cli.validate_merge.is_some();
    cli.schema.is_some() && !with
}

/// The structured format of the files on the command line: as `--format` has it, or as the name
/// of the first file does.
fn structured_format(cli: &Cli) -> anyhow::Result<core::semantic::Format> {
    use core::semantic::Format;
    match cli.format.as_deref() {
        Some(name) => Format::of_extension(name).ok_or_else(|| {
            anyhow::anyhow!("Unsupported semantic format {name}; use json, xml, toml or yaml")
        }),
        None => Ok(cli
            .paths
            .first()
            .and_then(|path| Format::of_extension(&core::text::extension(path)))
            .unwrap_or(Format::Json)),
    }
}

fn analysis_mode(cli: &Cli) -> bool {
    cli.merge_plan
        || cli.sync_plan.is_some()
        || cli.sync_apply.is_some()
        || cli.sync_recover
        || cli.merge_recover
        || cli.validate_merge.is_some()
        || cli.semantic
        || cli.schema.is_some()
        || cli.firmware
        || cli.table
        || cli.check_policy.is_some()
        || cli.review_summary.is_some()
        || cli.impact
        || cli.baseline_left.is_some()
        || cli.release_report.is_some()
        || !cli.important_path.is_empty()
        || !cli.split_rename.is_empty()
}
fn analysis_output<T: serde::Serialize>(
    cli: &Cli,
    value: &T,
    mut inputs: Vec<PathBuf>,
) -> anyhow::Result<()> {
    inputs.extend(cli.paths.clone());
    if let Some(path) = cli.release_report.as_ref().or(cli.report.as_ref()) {
        core::analysis::report(value, path, &inputs)
    } else {
        println!("{}", core::analysis::json(value)?);
        Ok(())
    }
}
/// Plans the synchronization of the two folders of the command line, as of a fresh compare.
/// `probe_sides` selects which roots may receive a clock-probe temp file; pass `[false, false]`
/// for a read-only `--sync-plan` so nothing is written.
fn sync_plan(
    cli: &Cli,
    cfg: &Config,
    policy: core::folder_sync::SyncPolicy,
    copy_links: bool,
    probe_sides: [bool; 2],
) -> anyhow::Result<core::folder_sync::SyncPlan> {
    use std::sync::atomic::AtomicBool;
    anyhow::ensure!(
        cli.paths.len() == 2 && cli.paths.iter().all(|p| p.is_dir()),
        "Folder synchronization requires two folders: source, then destination"
    );
    let progress = Progress::default();
    let mut folder = cfg.folder.clone();
    folder.recursive = true;
    folder.include_unique_subfolders = true;
    let spec = cli.filter.as_deref().unwrap_or(&cfg.filter);
    let mask = FileFilter::resolve(spec, &core::filter::load_all_filters());
    let compared_at = std::time::SystemTime::now();
    let content_checked = folder.method.trusts_identical_bytes();
    let (root_clocks, root_devs) = if content_checked && probe_sides != [false, false] {
        core::folder_sync::probe_compare_roots(&cli.paths, probe_sides, compared_at)
    } else {
        ([None, None], [None, None])
    };
    let items = Scanner {
        roots: &cli.paths,
        filter: &mask,
        fopts: &folder,
        dopts: &cfg.diff,
        progress: &progress,
    }
    .run();
    let scope = core::folder_sync::Scope {
        complete: true,
        excluded: mask.excludes_anything() || folder.skip_hidden,
        filter: spec.to_string(),
        skip_hidden: folder.skip_hidden,
        copy_links,
        content_checked,
        compared_at: Some(compared_at),
        root_clocks,
        root_devs,
    };
    core::folder_sync::plan(&items, &cli.paths, policy, scope, &AtomicBool::new(false))
        .map_err(anyhow::Error::msg)
}

/// How `--sync-apply` and `--sync-recover` ended, printed as JSON.
#[derive(serde::Serialize)]
pub(crate) struct SyncReport {
    pub(crate) status: &'static str,
    /// Why it did not simply succeed, in the shared taxonomy.
    #[serde(skip_serializing_if = "Option::is_none")]
    problem: Option<core::problem::Problem>,
    pub(crate) changes: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) messages: Vec<String>,
    /// Recovery journals kept because something could not be undone.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    journals: Vec<PathBuf>,
}

fn run_sync(cli: &Cli, cfg: &Config) -> anyhow::Result<u8> {
    use core::folder_sync::{self, Side, SyncMode, SyncPlan, SyncPolicy};
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    if let Some(mode) = cli.sync_plan {
        let mode = match mode {
            SyncArg::Mirror => SyncMode::Mirror,
            SyncArg::Update => SyncMode::Update,
        };
        let plan = sync_plan(
            cli,
            cfg,
            SyncPolicy {
                mode,
                source: Side::Left,
            },
            cli.sync_links,
            [false, false],
        )?;
        let code = u8::from(plan.changes() > 0 || plan.estimate.conflicts > 0);
        let json = plan.to_json()?;
        match &cli.report {
            Some(path) => core::fsutil::write_atomic_report(path, json.as_bytes())?,
            None => println!("{json}"),
        }
        return Ok(code);
    }
    let journal_root =
        folder_sync::journal_root().ok_or_else(|| anyhow::anyhow!("No settings folder"))?;
    if cli.sync_recover {
        anyhow::ensure!(cli.paths.is_empty(), "--sync-recover takes no paths");
        let mut report = SyncReport {
            status: "recovered",
            problem: None,
            changes: 0,
            messages: Vec::new(),
            journals: Vec::new(),
        };
        for u in folder_sync::unfinished(&journal_root) {
            let r = folder_sync::recover(&u);
            report.changes += r.restored;
            if !r.complete() {
                report.status = "recovery_required";
                report.problem = Some(core::problem::Problem::RecoveryNeeded);
                report.journals.extend(r.journal);
                report
                    .messages
                    .extend(r.failed.into_iter().map(|(p, e)| format!("{p}: {e}")));
            }
        }
        println!("{}", core::analysis::json(&report)?);
        return Ok(if report.status == "recovered" { 0 } else { 5 });
    }
    let Some(path) = &cli.sync_apply else {
        unreachable!("a synchronization mode")
    };
    let text = String::from_utf8(core::analysis::read(path)?)?;
    let planned = SyncPlan::from_json(&text).map_err(anyhow::Error::msg)?;
    // Planned again as the plan was: copying links or not is the plan's, not the command's.
    // No clock probe: trust needs both sides, and the original --sync-plan was unprobed, so
    // identical pairs are hashed on this check either way.
    let fresh = sync_plan(cli, cfg, planned.policy, planned.copy_links, [false, false])?;
    anyhow::ensure!(
        (&planned.filter, planned.skip_hidden) == (&fresh.filter, fresh.skip_hidden),
        "The plan was made with another filter or hidden-file setting; use the same --filter and settings, or make a new plan with --sync-plan"
    );
    anyhow::ensure!(
        planned.agrees_with(&fresh),
        "The folders are no longer as planned; make a new plan with --sync-plan"
    );
    let (stop, done) = (AtomicBool::new(false), AtomicUsize::new(0));
    let outcome = folder_sync::apply(&planned, &cli.paths, &journal_root, &stop, &done);
    let (code, report) = sync_report(outcome);
    println!("{}", core::analysis::json(&report)?);
    Ok(code)
}

fn run_analysis(cli: &Cli, cfg: &Config) -> anyhow::Result<u8> {
    use core::semantic::{self, schema};
    use core::{analysis, baseline, merge_validation, review};
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    if let Some(policy) = &cli.check_policy {
        return policy_cli::run(cli, policy);
    }
    anyhow::ensure!(
        cli.patch.is_none()
            && cli.output.is_none()
            && cli.git_rev.is_none()
            && !cli.slideshow
            && !cli.report_diffs,
        "Analysis is read-only; do not combine it with output/patch/git-rev/slideshow/report-diffs"
    );
    let modes = usize::from(cli.merge_plan || cli.validate_merge.is_some())
        + usize::from(cli.sync_plan.is_some())
        + usize::from(cli.sync_apply.is_some())
        + usize::from(cli.sync_recover)
        + usize::from(cli.merge_recover)
        + usize::from(cli.semantic)
        + usize::from(schema_alone(cli))
        + usize::from(cli.firmware)
        + usize::from(cli.table)
        + usize::from(cli.review_summary.is_some())
        + usize::from(cli.impact || cli.baseline_left.is_some() || cli.release_report.is_some());
    anyhow::ensure!(
        cli.impact
            || cli.baseline_left.is_some()
            || cli.release_report.is_some()
            || (cli.important_path.is_empty() && cli.split_rename.is_empty()),
        "--important-path and --split-rename need --impact, --release-report or --baseline-left/--baseline-right"
    );
    anyhow::ensure!(modes == 1, "Choose one analysis mode per invocation");
    // A profile and a schema on the command line take the place of those of the compare rules.
    let mut own = cfg.clone();
    if let Some(path) = &cli.semantic_profile {
        own.diff.semantic = Some(Box::new(semantic::profile::Profile::load(path)?));
    }
    if let Some(file) = &cli.schema {
        let merge = cli.merge_plan || cli.validate_merge.is_some();
        let profile = own.diff.semantic.get_or_insert_default();
        profile.schema = Some(semantic::profile::SchemaRule {
            file: file.clone(),
            required: true,
            format: match merge && cli.format.is_some() {
                true => Some(structured_format(cli)?),
                false => None,
            },
        });
        if merge {
            // The check is never left out without a word.
            anyhow::ensure!(
                !cli.paths.iter().any(|p| p.is_dir()),
                "--schema checks the result of merging files, not folders"
            );
            let names = cli.validate_merge.iter().chain(&cli.paths);
            let known = core::merge_session::naming_format(names.map(PathBuf::as_path));
            anyhow::ensure!(
                cli.format.is_some() || known.is_some(),
                "--schema: the names do not tell what kind of files these are; give --format"
            );
            let format = match cli.format {
                Some(_) => Some(structured_format(cli)?),
                None => {
                    known.and_then(|p| semantic::Format::of_extension(&core::text::extension(p)))
                }
            };
            anyhow::ensure!(
                format != Some(semantic::Format::Xml),
                "--schema checks JSON, YAML and TOML files, not XML"
            );
        }
    }
    let cfg = &own;
    if cli.sync_plan.is_some() || cli.sync_apply.is_some() || cli.sync_recover {
        return run_sync(cli, cfg);
    }
    if cli.merge_recover {
        anyhow::ensure!(cli.paths.is_empty(), "--merge-recover takes no paths");
        let root =
            core::merge_journal::root().ok_or_else(|| anyhow::anyhow!("No settings folder"))?;
        let mut report = SyncReport {
            status: "recovered",
            problem: None,
            changes: 0,
            messages: Vec::new(),
            journals: Vec::new(),
        };
        for u in core::merge_journal::unfinished(&root) {
            let r = core::merge_journal::recover(&u);
            report.changes += r.restored;
            if !r.complete() {
                report.status = "recovery_required";
                report.problem = Some(core::problem::Problem::RecoveryNeeded);
                report.journals.extend(r.journal);
                report
                    .messages
                    .extend(r.failed.into_iter().map(|(p, e)| format!("{p}: {e}")));
            }
        }
        println!("{}", core::analysis::json(&report)?);
        return Ok(if report.status == "recovered" { 0 } else { 5 });
    }
    if let Some(path) = &cli.review_summary {
        anyhow::ensure!(
            cli.paths.is_empty(),
            "--review-summary takes its snapshot as its flag argument"
        );
        let r = review::load(path)?;
        let paths = r
            .manifest
            .entries
            .iter()
            .filter(|e| !e.directory)
            .map(|e| e.path.clone())
            .collect::<std::collections::BTreeSet<_>>();
        let summary = r.manifest.workspace.summary(paths);
        analysis_output(cli, &summary, vec![path.clone()])?;
        return Ok(u8::from(summary.stale > 0));
    }
    if cli.table {
        use core::table_report::{self, Outcome, TableProfile};
        let [left, right] = &cli.paths[..] else {
            anyhow::bail!("Table comparison requires two files");
        };
        let profile = match &cli.table_profile {
            Some(path) => TableProfile::load(path)?,
            None => table_report::keyed(&cli.key),
        };
        let report = table_report::compare([left, right], &profile, &cfg.diff)?;
        let mut inputs = cli.paths.clone();
        inputs.extend(cli.table_profile.clone());
        match &cli.report {
            Some(path) => table_report::write_report(&report, path, &inputs)?,
            None => println!("{}", analysis::json(&report)?),
        }
        return Ok(match report.outcome {
            Outcome::Identical => 0,
            Outcome::Different => 1,
            Outcome::Incomplete => 2,
        });
    }
    if cli.firmware {
        use core::firmware;
        let [left, right] = &cli.paths[..] else {
            anyhow::bail!("Firmware comparison requires two files");
        };
        let options = firmware::Options {
            base: [cli.address_left, cli.address_right],
            memory: firmware::memory::Options { erased: cli.erased },
            arch: cli.arch.clone(),
            regions: cli.region.clone(),
        };
        let report = firmware::compare([left, right], &options)?;
        match &cli.report {
            Some(path) => firmware::write_report(&report, path, &cli.paths)?,
            None => println!("{}", analysis::json(&report)?),
        }
        return Ok(match report.outcome {
            firmware::Outcome::Identical => 0,
            firmware::Outcome::Different => 1,
            firmware::Outcome::Incomplete => 2,
        });
    }
    if cli.semantic {
        anyhow::ensure!(
            matches!(cli.paths.len(), 2 | 3),
            "Semantic comparison requires two files, or three: left, base, right"
        );
        let format = structured_format(cli)?;
        let docs: Vec<_> = cli
            .paths
            .iter()
            .map(|p| analysis::read(p).map(|b| core::text::decode(&b, None).0))
            .collect::<anyhow::Result<_>>()?;
        let options = semantic::Options {
            array_key: cli.array_key.clone().filter(|k| !k.is_empty()),
            profile: cfg.diff.semantic.clone(),
        };
        let rule = options.profile.as_ref().and_then(|p| p.schema.as_ref());
        // The code for a side that does not meet a schema that it has to.
        let unmet = |report: &Option<schema::SchemaReport>| {
            let failed =
                |r: &schema::SchemaReport| r.schema.required && r.status() != schema::Status::Valid;
            report.as_ref().is_some_and(failed)
        };
        // Read as the compared files are, and no more to be written over by a report.
        let mut rules_files: Vec<_> = cli.semantic_profile.iter().cloned().collect();
        rules_files.extend(rule.map(|rule| rule.file.clone()));
        let patches = [&cli.json_patch, &cli.merge_patch];
        if patches.iter().any(|p| p.is_some()) {
            anyhow::ensure!(
                docs.len() == 2 && format == semantic::Format::Json,
                "--json-patch and --merge-patch need two JSON files"
            );
            let to = [&cli.json_patch, &cli.merge_patch, &cli.report];
            let to: Vec<_> = to.into_iter().flatten().collect();
            let shared = |(i, a): (usize, &&PathBuf)| to[..i].iter().any(|b| same_output(a, b));
            anyhow::ensure!(
                !to.iter().enumerate().any(shared),
                "--json-patch, --merge-patch and --report need a file each"
            );
        }
        if let [left, base, right] = &docs[..] {
            let mut report =
                semantic::three_way::compare_three(left, base, right, format, &options);
            let files = [("left", &**left), ("base", base), ("right", right)];
            report.schema = rule.map(|rule| schema::check(rule, &files, format));
            let code = if !report.errors.is_empty() || unmet(&report.schema) {
                2
            } else {
                u8::from(!report.identical())
            };
            analysis_output(cli, &report, rules_files)?;
            return Ok(code);
        }
        let mut report = semantic::compare_with(&docs[0], &docs[1], format, &options);
        let files = [("left", &*docs[0]), ("right", &docs[1])];
        report.schema = rule.map(|rule| schema::check(rule, &files, format));
        let code = if !report.errors.is_empty() || unmet(&report.schema) {
            2
        } else {
            u8::from(!report.identical())
        };
        // Both are made before either is written, and only from files that read.
        if report.errors.is_empty() {
            let mut made = Vec::new();
            if let Some(path) = &cli.json_patch {
                made.push((path, semantic::patch::json_patch(&docs[0], &docs[1])?));
            }
            if let Some(path) = &cli.merge_patch {
                made.push((path, semantic::patch::merge_patch(&docs[0], &docs[1])?));
            }
            let mut inputs = cli.paths.clone();
            inputs.extend(rules_files.clone());
            inputs.extend(cli.report.clone());
            for (path, patch) in made {
                let text = analysis::json(&patch)? + "\n";
                analysis::write_report_text(path, &text, &inputs)?;
                inputs.push(path.clone());
            }
        }
        analysis_output(cli, &report, rules_files)?;
        return Ok(code);
    }
    if schema_alone(cli) {
        anyhow::ensure!(!cli.paths.is_empty(), "--schema needs a file to check");
        let rule = cfg.diff.semantic.as_ref().and_then(|p| p.schema.as_ref());
        let rule = rule.expect("set from the command line");
        let mut report = schema::SchemaReport {
            schema: rule.clone(),
            files: Vec::new(),
        };
        for path in &cli.paths {
            let format = match cli.format {
                Some(_) => structured_format(cli)?,
                None => semantic::Format::of_extension(&core::text::extension(path))
                    .unwrap_or(semantic::Format::Json),
            };
            let text = core::text::decode(&analysis::read(path)?, None).0;
            let name = path.display().to_string();
            let checked = schema::check(rule, &[(&name, &text)], format);
            report.files.extend(checked.files);
        }
        let code = match report.status() {
            schema::Status::Valid => 0,
            schema::Status::Invalid => 1,
            schema::Status::Incomplete | schema::Status::NoSchema => 2,
        };
        analysis_output(cli, &report, vec![rule.file.clone()])?;
        return Ok(code);
    }
    if cli.merge_plan || cli.validate_merge.is_some() {
        anyhow::ensure!(
            cli.paths.len() == 3,
            "Merge analysis requires left, base, right paths"
        );
        let mask = FileFilter::resolve(
            cli.filter.as_deref().unwrap_or(&cfg.filter),
            &core::filter::load_all_filters(),
        );
        if let Some(path) = &cli.validate_merge {
            let report = merge_validation_of(&cli.paths, path, cfg, &mask)?;
            let code = match report.status {
                merge_validation::ValidationStatus::Failed => 3,
                merge_validation::ValidationStatus::Warning => 1,
                _ => 0,
            };
            analysis_output(cli, &report, vec![path.clone()])?;
            return Ok(code);
        }
        let plan = merge_plan_of(&cli.paths, cfg, &mask)?;
        if cli.paths.iter().all(|p| p.is_dir()) {
            let code = u8::from(
                plan.actions.iter().any(|a| a.operation == "conflict") || !plan.findings.is_empty(),
            );
            analysis_output(cli, &plan, Vec::new())?;
            return Ok(code);
        }
        let code = u8::from(
            plan.actions.iter().any(|a| a.operation == "conflict")
                || plan
                    .findings
                    .iter()
                    .any(|f| f.severity != merge_validation::ValidationSeverity::Info),
        );
        analysis_output(cli, &plan, Vec::new())?;
        return Ok(code);
    }
    let specs = match (&cli.baseline_left, &cli.baseline_right) {
        (Some(a), Some(b)) => {
            anyhow::ensure!(
                cli.paths.is_empty(),
                "Do not combine positional paths with baseline specifications"
            );
            [
                baseline::BaselineSpec::parse(a)?,
                baseline::BaselineSpec::parse(b)?,
            ]
        }
        _ => {
            anyhow::ensure!(
                cli.paths.len() == 2,
                "Baseline/impact analysis requires two folders or --baseline-left/--baseline-right"
            );
            [
                baseline::BaselineSpec::Folder {
                    path: cli.paths[0].clone(),
                },
                baseline::BaselineSpec::Folder {
                    path: cli.paths[1].clone(),
                },
            ]
        }
    };
    let cancel = AtomicBool::new(false);
    let progress = AtomicUsize::new(0);
    let filter = cli.filter.as_deref().unwrap_or(&cfg.filter);
    let left = baseline::capture(&specs[0], &cfg.diff, filter, &cancel, &progress)?;
    let right = baseline::capture(&specs[1], &cfg.diff, filter, &cancel, &progress)?;
    for report in cli.release_report.iter().chain(&cli.report) {
        baseline::check_report(report, [&left, &right])?;
    }
    // written as baseline paths are: with `/` between folders, from the top of the folder
    let baseline_path = |p: &String| {
        let p = p.replace('\\', "/");
        let mut rest = p.as_str();
        while let Some(r) = rest.strip_prefix("./") {
            rest = r;
        }
        rest.to_owned()
    };
    let split = cli.split_rename.iter().map(baseline_path).collect();
    let important: Vec<String> = cli.important_path.iter().map(baseline_path).collect();
    let summary = baseline::compare_with(&left, &right, &important, &split, &cancel)?;
    for path in &split {
        if !summary
            .changes
            .iter()
            .any(|c| &c.path == path && matches!(c.category, baseline::Category::Added))
        {
            eprintln!("--split-rename {path}: not an added path of this comparison");
        }
    }
    let inputs = specs.iter().filter_map(baseline::BaselineSpec::input);
    let inputs: Vec<PathBuf> = inputs.map(PathBuf::from).collect();
    if cli.impact {
        let report = core::impact::Index::default().analyze(&summary, &left, &right, &cancel)?;
        analysis_output(cli, &report, inputs)?;
    } else if let Some(path) = cli
        .release_report
        .as_ref()
        .or(cli.report.as_ref())
        .filter(|p| ["html", "htm"].contains(&core::text::extension(p).as_str()))
    {
        let html = baseline::html_report(&summary, &left, &right)?;
        analysis::write_report_text(path, &html, &inputs)?;
    } else {
        analysis_output(cli, &summary, inputs)?;
    }
    let unassessed: Vec<_> = summary
        .excluded
        .iter()
        .filter(|(_, _, reason)| !baseline::is_scope_exclusion(reason))
        .collect();
    if !unassessed.is_empty() {
        const SHOWN: usize = 10;
        eprintln!("incomplete: not assessed, so whether they differ is not known:");
        for (side, path, reason) in unassessed.iter().take(SHOWN) {
            eprintln!("  {side}: {path} ({reason})");
        }
        if let Some(more) = unassessed.len().checked_sub(SHOWN + 1) {
            eprintln!("  and {} more, in the report", more + 1);
        }
    }
    Ok(if !unassessed.is_empty() {
        2
    } else {
        u8::from(
            summary
                .changes
                .iter()
                .any(|c| !matches!(c.category, baseline::Category::Unchanged)),
        )
    })
}

/// What merging left, base and right, three folders or three files, does by itself.
fn merge_plan_of(
    paths: &[PathBuf],
    cfg: &Config,
    mask: &FileFilter,
) -> anyhow::Result<core::merge_validation::MergePlan> {
    if paths.iter().all(|p| p.is_dir()) {
        let progress = Progress::default();
        let mut folder = cfg.folder.clone();
        folder.recursive = true;
        let items = Scanner {
            roots: paths,
            filter: mask,
            fopts: &folder,
            dopts: &cfg.diff,
            progress: &progress,
        }
        .run();
        return Ok(core::merge_validation::folder_plan(
            &items, paths, &cfg.diff,
        ));
    }
    let docs: Vec<_> = paths
        .iter()
        .map(|p| {
            let bytes = core::analysis::read(p)?;
            Ok(core::text::doc_from_bytes(Some(p.clone()), &bytes, None))
        })
        .collect::<anyhow::Result<_>>()?;
    ui::text_view::TextView::new(docs, cfg).preview_merge(cfg)
}

/// Checks `result` as the outcome of merging left, base and right.
fn merge_validation_of(
    paths: &[PathBuf],
    result: &std::path::Path,
    cfg: &Config,
    mask: &FileFilter,
) -> anyhow::Result<core::merge_validation::MergeValidationReport> {
    let plan = merge_plan_of(paths, cfg, mask)?;
    if paths.iter().all(|p| p.is_dir()) {
        core::merge_validation::validate_folder(&plan, result)
    } else {
        core::merge_validation::validate_file(&plan, result)
    }
}

/// True when the command line named paths and no option. Defaults such as the page size do
/// not count: only an option the user typed does.
fn command_line_only_paths(matches: &clap::ArgMatches) -> bool {
    <Cli as clap::CommandFactory>::command()
        .get_arguments()
        .all(|arg| {
            let id = arg.get_id().as_str();
            id == "paths"
                || matches.value_source(id) != Some(clap::parser::ValueSource::CommandLine)
        })
}

fn cli_desc(cli: &Cli, i: usize) -> Option<String> {
    let desc = match (cli.paths.len(), i) {
        (_, 0) => cli.dl.clone(),
        (2, 1) => cli.dr.clone(),
        (3, 1) => cli.dm.clone(),
        _ => cli.dr.clone(),
    };
    desc.or_else(|| cli.labels.get(i).cloned())
}

fn app_icon() -> egui::IconData {
    match ui::widgets::logo_image() {
        Some(img) => egui::IconData {
            width: img.width(),
            height: img.height(),
            rgba: img.into_raw(),
        },
        None => egui::IconData::default(),
    }
}

/// WSLg accelerates OpenGL only through Mesa's d3d12 driver. Left to itself, Mesa probes the
/// DRM device and Vulkan (zink) first, prints errors for each, then settles on llvmpipe.
/// An unknown `GALLIUM_DRIVER` makes Mesa fail outright, so d3d12 is only selected when installed.
#[cfg(target_os = "linux")]
fn wsl_gl_defaults() {
    use std::path::Path;
    if !Path::new("/dev/dxg").exists() {
        return;
    }
    if std::env::var_os("GALLIUM_DRIVER").is_none() {
        let arch_dir = format!("/usr/lib/{}-linux-gnu/dri", std::env::consts::ARCH);
        let mut dirs: Vec<String> = std::env::var("LIBGL_DRIVERS_PATH")
            .unwrap_or_default()
            .split(':')
            .map(String::from)
            .collect();
        dirs.extend([arch_dir, "/usr/lib64/dri".into(), "/usr/lib/dri".into()]);
        if dirs
            .iter()
            .any(|d| !d.is_empty() && Path::new(d).join("d3d12_dri.so").exists())
        {
            std::env::set_var("GALLIUM_DRIVER", "d3d12");
        }
    }
    if std::env::var_os("EGL_LOG_LEVEL").is_none() {
        std::env::set_var("EGL_LOG_LEVEL", "fatal");
    }
}

/// The compare rules `--rules` names, relative to `base`: the spec, and the rules
/// (`Some(None)` for `--rules ''`, which turns the rules of the options off).
type CliRules = (Option<String>, Option<Option<core::rules::RuleSet>>);

fn resolve_rules(cli: &Cli, base: &std::path::Path) -> Result<CliRules, String> {
    let spec = cli
        .rules
        .as_deref()
        .map(|r| core::rules::absolute_spec(r, base));
    let rules = match spec.as_deref() {
        None => None,
        Some("") => Some(None),
        Some(name) => match core::rules::find(name) {
            Some(set) => Some(Some(set)),
            None => return Err(format!("no compare rules named {name:?}")),
        },
    };
    Ok((spec, rules))
}

/// Puts the rules of the command line, or else those of the settings while they exist, into
/// the options a console run compares with.
fn use_rules(
    cfg: &mut Config,
    spec: &Option<String>,
    rules: &Option<Option<core::rules::RuleSet>>,
) {
    if let (Some(set), Some(name)) = (rules, spec) {
        cfg.diff = core::rules::options_with(&cfg.diff, set.as_ref());
        cfg.rules = name.clone();
    } else if !cfg.rules.is_empty() && core::rules::find(&cfg.rules).is_none() {
        eprintln!(
            "note: the selected compare rules {:?} are missing; comparing without them",
            cfg.rules
        );
        cfg.rules.clear();
    }
    warn_bad_patterns(&cfg.diff);
}

/// How one job of `--job` ended, in its summary.
#[derive(serde::Serialize)]
pub(crate) struct JobReport {
    pub(crate) name: String,
    pub(crate) kind: &'static str,
    pub(crate) exit_code: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
    /// For a sync job, what applying did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) sync: Option<SyncReport>,
}

#[derive(serde::Serialize)]
pub(crate) struct JobsReport {
    pub(crate) exit_code: u8,
    pub(crate) jobs: Vec<JobReport>,
    /// Jobs not run because one before failed, or because the run was stopped.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) not_run: Vec<String>,
    /// Whether the run was stopped before its last job.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) stopped: bool,
}

/// Runs the jobs of `file` one after another, as their command lines would, and prints a JSON
/// summary. The exit code is the worst of the jobs'.
fn run_jobs(file: &std::path::Path, yes: bool, base: &Config) -> anyhow::Result<u8> {
    let jobs = core::job::JobFile::read(file).map_err(anyhow::Error::msg)?;
    core::remote::set_asker(Some(std::sync::Arc::new(prompt::ask)));
    let summary = job_summary(&jobs, &job_dir(file)?, yes, base, &AtomicBool::new(false));
    println!("{}", core::analysis::json(&summary)?);
    Ok(summary.exit_code)
}

/// Prints resolved job inputs and outputs without comparing or writing.
fn preview_jobs(file: &std::path::Path) -> anyhow::Result<()> {
    let jobs = core::job::JobFile::read(file).map_err(anyhow::Error::msg)?;
    let text = jobs.preview(&job_dir(file)?).map_err(anyhow::Error::msg)?;
    println!("{text}");
    Ok(())
}

/// Whether what `cli` does reads the subfolders of the folders it is given: a compare with
/// subfolders, and every synchronization, merge plan or check, baseline, release report and
/// impact analysis, which always read the whole tree. A folder on a server is fetched without its subfolders' contents
/// otherwise.
fn reads_subfolders(cli: &Cli, cfg: &Config) -> bool {
    cli.recursive
        || cfg.folder.recursive
        || cli.sync_plan.is_some()
        || cli.sync_apply.is_some()
        || cli.sync_recover
        || cli.baseline_left.is_some()
        || cli.release_report.is_some()
        || cli.impact
        || cli.merge_plan
        || cli.validate_merge.is_some()
}

/// Fetches the paths of `cli` that are on a server (see [`core::remote_url`]) to temporary
/// copies, which it then compares instead. `in_place` is the *Save remote files in place*
/// setting, for writing them back. What `filter`, the comparison's filter, leaves out of a
/// folder is not fetched, nor, without `subfolders`, what its subfolders hold.
fn stage_remote(
    cli: &mut Cli,
    in_place: bool,
    filter: &str,
    subfolders: bool,
    cancel: &AtomicBool,
) -> anyhow::Result<Vec<core::remote_url::Staged>> {
    let remote = |p: &PathBuf| p.to_str().is_some_and(core::remote_url::is_remote_url);
    let sides: Vec<usize> = (0..cli.paths.len())
        .filter(|&i| remote(&cli.paths[i]))
        .collect();
    if sides.is_empty() {
        return Ok(Vec::new());
    }
    let mut creds =
        core::remote_url::Credentials::from_env(cli.ssh_key.clone(), cli.trust_fingerprint.clone());
    creds.options = core::remote::ConnOptions {
        proxy: core::remote_url::proxy(cli.proxy.as_deref())?,
        active: cli.ftp_active,
        client_cert: cli.client_cert.clone(),
        client_key: cli.client_key.clone(),
        in_place,
        port_given: false,
    };
    let resolved = FileFilter::resolve(filter, &core::filter::load_all_filters());
    let leave_out = resolved.excludes_anything().then_some((filter, &resolved));
    let staged = core::remote_url::stage(&mut cli.paths, &creds, leave_out, subfolders, cancel)?;
    // A side is described by its address on the server, not by its temporary copy.
    for (&i, s) in sides.iter().zip(&staged) {
        if s.fetched.is_dir {
            core::folder_sync::name_folder(&s.fetched.local, &s.label());
        }
        if cli_desc(cli, i).is_none() {
            let desc = Some(s.label());
            match (cli.paths.len(), i) {
                (_, 0) => cli.dl = desc,
                (3, 1) => cli.dm = desc,
                _ => cli.dr = desc,
            }
        }
    }
    Ok(staged)
}

/// The folder of a job file, which its relative paths are in.
pub(crate) fn job_dir(file: &std::path::Path) -> anyhow::Result<std::path::PathBuf> {
    Ok(std::path::absolute(file)?
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_default())
}

/// Runs `jobs`, read from a job file in `dir`, one after another, as their command lines would,
/// and says how each ended. Sync jobs, and jobs writing outside `dir`, run only when `yes` is
/// given. `stop` stops a synchronization being applied and the jobs after it. Used by `--job` and
/// by *File → Projects and jobs → Run job…*.
pub(crate) fn job_summary(
    jobs: &core::job::JobFile,
    dir: &std::path::Path,
    yes: bool,
    base: &Config,
    stop: &AtomicBool,
) -> JobsReport {
    use core::job::{JobFile, JobKind};
    struct Strict(bool);
    impl Drop for Strict {
        fn drop(&mut self) {
            JOB_OUTPUT.set(self.0);
        }
    }
    let _strict = Strict(JOB_OUTPUT.replace(true));
    let mut summary = JobsReport {
        exit_code: 0,
        jobs: Vec::new(),
        not_run: Vec::new(),
        stopped: false,
    };
    for (i, job) in jobs.jobs.iter().enumerate() {
        let name = job.label(i);
        if stop.load(Ordering::Relaxed) {
            summary.stopped = true;
        }
        if summary.stopped || (summary.exit_code >= 2 && !jobs.continue_on_error) {
            summary.not_run.push(name);
            continue;
        }
        let mut report = JobReport {
            name,
            kind: job.kind.key(),
            exit_code: 2,
            error: None,
            sync: None,
        };
        type Ran = anyhow::Result<(u8, Option<SyncReport>)>;
        // What the job did, and what could not be written back to its servers afterwards.
        let run = || -> anyhow::Result<(Ran, Vec<String>)> {
            let prepared = job.prepare(dir).map_err(anyhow::Error::msg)?;
            let alone = JobFile::single(job.clone());
            if let (Some(out), false) = (alone.outputs_outside(dir).first(), yes) {
                anyhow::bail!(
                    "{}",
                    i18n::trf("job.err_outside", &[("path", out.display().to_string())])
                );
            }
            let argv = std::iter::once(std::ffi::OsString::from("oxidemerge")).chain(prepared.args);
            let mut cli = Cli::try_parse_from(argv).map_err(|e| {
                let text = e.to_string();
                anyhow::anyhow!("{}", text.lines().next().unwrap_or_default())
            })?;
            reach(&mut cli);
            let mut cfg = base.clone();
            apply_cli_options(&cli, &mut cfg);
            let (spec, rules) = resolve_rules(&cli, dir).map_err(anyhow::Error::msg)?;
            use_rules(&mut cfg, &spec, &rules);
            anyhow::ensure!(
                yes || job.kind != JobKind::Sync,
                "{}",
                i18n::trf(
                    "job.err_needs_yes",
                    &[(
                        "path",
                        core::remote_url::shown(&cli.paths[1].display().to_string())
                    )]
                )
            );
            // The two copies are there until the job is done.
            let mut paths = std::mem::take(&mut cli.paths);
            // Before copies take the place of what was given.
            check_outputs(&cli, &paths)?;
            let revisions = capture_revisions(&mut cli, &mut paths, stop)?;
            cli.paths = paths;
            let filter = cli.filter.clone().unwrap_or_else(|| cfg.filter.clone());
            let subfolders = job.kind == JobKind::Sync || reads_subfolders(&cli, &cfg);
            let staged = stage_remote(&mut cli, cfg.remote_in_place, &filter, subfolders, stop)?;
            let result = if job.kind == JobKind::Sync {
                sync_now(&cli, &cfg, prepared.allow_large_deletion, stop)
                    .map(|(code, report)| (code, Some(report)))
            } else {
                run_batch(&cli, &cfg).map(|code| (with_left_out(code, &revisions), None))
            };
            let code = result.as_ref().map_or(2, |(code, _)| *code);
            let journals = core::folder_sync::journal_root();
            let failed = core::remote_url::finish(&staged, code, journals.as_deref(), stop);
            Ok((result, failed))
        };
        let mut errors = Vec::new();
        match run() {
            Ok((result, failed)) => {
                match result {
                    Ok((code, sync)) => {
                        report.exit_code = code;
                        report.sync = sync;
                    }
                    Err(e) => errors.push(format!("{e:#}")),
                }
                if !failed.is_empty() {
                    report.exit_code = 2;
                    errors.extend(failed);
                }
            }
            Err(e) => errors.push(format!("{e:#}")),
        }
        if !errors.is_empty() {
            let text = errors.join("\n");
            eprintln!("error: {}: {text}", report.name);
            report.error = Some(text);
        }
        summary.exit_code = summary.exit_code.max(report.exit_code);
        summary.jobs.push(report);
    }
    summary
}

/// Plans the synchronization of the two folders of `cli` and applies it at once, as a sync job
/// does: refused when it would delete many files unless the job allows it.
fn sync_now(
    cli: &Cli,
    cfg: &Config,
    allow_large: bool,
    stop: &AtomicBool,
) -> anyhow::Result<(u8, SyncReport)> {
    use core::folder_sync::{self, Side, SyncMode, SyncPolicy};
    use std::sync::atomic::AtomicUsize;
    let mode = match cli.sync_plan {
        Some(SyncArg::Update) => SyncMode::Update,
        _ => SyncMode::Mirror,
    };
    // Jobs apply immediately; probe both roots so identical pairs can skip a second hash.
    let policy = SyncPolicy {
        mode,
        source: Side::Left,
    };
    let plan = sync_plan(cli, cfg, policy, cli.sync_links, [true, true])?;
    anyhow::ensure!(
        allow_large || !plan.large_deletion(),
        "{}",
        i18n::trf(
            "job.err_large_deletion",
            &[("n", plan.deletions().to_string())]
        )
    );
    let journal_root =
        folder_sync::journal_root().ok_or_else(|| anyhow::anyhow!("No settings folder"))?;
    let done = AtomicUsize::new(0);
    let outcome = folder_sync::apply(&plan, &cli.paths, &journal_root, stop, &done);
    Ok(sync_report(outcome))
}

/// The exit code and JSON report of a synchronization's outcome.
fn sync_report(outcome: core::folder_sync::SyncOutcome) -> (u8, SyncReport) {
    use core::folder_sync::SyncOutcome;
    let problem = outcome.problem();
    match outcome {
        SyncOutcome::Applied { changes, kept } => (
            0,
            SyncReport {
                problem,
                status: "applied",
                changes,
                messages: kept,
                journals: Vec::new(),
            },
        ),
        SyncOutcome::NotApplied(_, messages) => (
            2,
            SyncReport {
                problem,
                status: "not_applied",
                changes: 0,
                messages,
                journals: Vec::new(),
            },
        ),
        SyncOutcome::Stopped {
            reason, rollback, ..
        } => (
            if rollback.complete() { 4 } else { 5 },
            SyncReport {
                problem,
                status: if rollback.complete() {
                    "rolled_back"
                } else {
                    "recovery_required"
                },
                changes: rollback.restored,
                messages: reason
                    .into_iter()
                    .chain(
                        rollback
                            .failed
                            .into_iter()
                            .map(|(p, e)| format!("{p}: {e}")),
                    )
                    .collect(),
                journals: rollback.journal.into_iter().collect(),
            },
        ),
    }
}

fn main() -> ExitCode {
    core::remote_url::take_password_env();
    #[cfg(target_os = "linux")]
    wsl_gl_defaults();
    let console = console::join();
    let matches = <Cli as clap::CommandFactory>::command().get_matches_from(winmerge_args());
    let mut cli =
        <Cli as clap::FromArgMatches>::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    if cfg!(windows) {
        name_drives(&mut cli, |folder| std::path::Path::new(folder).exists());
    }
    reach(&mut cli);
    // Join the Explorer batch before loading configuration and comparison rules. A slower
    // startup in one of Explorer's processes can otherwise turn one selection into two windows.
    let mut paths = if let Some(path) = &cli.shell_compare {
        let Some(items) = shell::gather(&shell::clean_arg(path)) else {
            return ExitCode::SUCCESS;
        };
        items
    } else {
        cli.paths.clone()
    };
    // Before the settings are read: they have no part in it, and none are written.
    if let Some(policy) = &cli.check_policy {
        let command = <Cli as clap::CommandFactory>::command();
        let other = command.get_arguments().find(|arg| {
            let id = arg.get_id().as_str();
            !policy_cli::OPTIONS.contains(&id)
                && matches.value_source(id) == Some(clap::parser::ValueSource::CommandLine)
        });
        if let Some(name) = other.and_then(|arg| arg.get_long()) {
            eprintln!(
                "error: --{name} does not go with --check-policy: what is compared, and how, is in \
                 the policy file"
            );
            return ExitCode::from(2);
        }
        i18n::set_language(cli.lang.as_deref().unwrap_or_default());
        return match policy_cli::run(&cli, policy) {
            Ok(code) => ExitCode::from(code),
            Err(e) => {
                eprintln!("error: {e:#}");
                ExitCode::from(2)
            }
        };
    }
    let mut window_size = [1280.0_f32, 820.0];
    let mut window_pos = None;
    let mut geometry_set_size = false;
    if let Some(spec) = &cli.geometry {
        match ui_test::parse_geometry(spec) {
            Ok(geom) => {
                if let Some(size) = geom.size {
                    window_size = size;
                    geometry_set_size = true;
                }
                window_pos = geom.position;
            }
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        }
    }
    if cli.ui_test {
        if let Err(e) = ui_test::ensure_isolated_config_dir() {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
        if let Some(file) = &cli.screenshot {
            // SAFETY: startup before the window; mirrors OXIDEMERGE_SCREENSHOT usage.
            unsafe {
                std::env::set_var("OXIDEMERGE_SCREENSHOT", file);
            }
        }
        if let Some(size) = &cli.window_size {
            if geometry_set_size {
                eprintln!("error: --geometry and --window-size both set the window size");
                return ExitCode::from(2);
            }
            match ui_test::parse_window_size(size) {
                Ok(sz) => window_size = sz,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::from(2);
                }
            }
        }
        let scenario = match ui_test::Scenario::parse(cli.scenario.as_deref().unwrap_or("")) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        if paths.is_empty() {
            let root = match ui_test::find_repo_root() {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::from(2);
                }
            };
            // Copy into a private tree with fixed mtimes so captures do not depend on
            // checkout times or edits under samples/, and never write the repo fixtures.
            match scenario.materialize_paths(&root) {
                Ok(p) => paths = p,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::from(2);
                }
            }
        }
    }
    let mut cfg = Config::load();
    // Reports made from the command line embed the fonts the settings choose.
    ui::fonts::set_document_families(&cfg.chosen_families());
    cfg.diff = cfg.comparison_options();
    if core::rules::load_selected(&mut cfg) {
        if let Err(e) = cfg.save() {
            eprintln!("note: {e:#}");
        }
    }
    let stored = cfg.clone();
    if let Some(l) = &cli.lang {
        cfg.language = l.clone();
    }
    if cli.ui_test {
        if let Some(theme) = cli.theme {
            cfg.theme = match theme {
                ThemeArg::System => config::ThemeMode::System,
                ThemeArg::Light => config::ThemeMode::Light,
                ThemeArg::Dark => config::ThemeMode::Dark,
            };
            cfg.dark_mode = matches!(cfg.theme, config::ThemeMode::Dark);
        }
    }
    i18n::set_language(&cfg.language);

    if let Some(files) = &cli.diff_screenshots {
        let (actual, baseline) = (&files[0], &files[1]);
        match ui_test::diff_screenshot_files(actual, baseline) {
            Ok(diff) => {
                let ok = match (cli.diff_tolerance_ratio, cli.diff_tolerance_mean) {
                    (None, None) => diff.within_default_tolerance(),
                    (ratio, mean) => {
                        diff.within_tolerance(ratio.unwrap_or(0.002), mean.unwrap_or(3.0))
                    }
                };
                let ratio = cli.diff_tolerance_ratio.unwrap_or(0.002);
                let mean = cli.diff_tolerance_mean.unwrap_or(3.0);
                println!(
                    "screenshot diff: {}x{} vs {}x{}; mismatched {}/{} ({:.4}%); \
                     max|Δ|={}; mean|Δ|={:.3}; tolerance ratio={ratio} mean={mean}: {}",
                    diff.width_a,
                    diff.height_a,
                    diff.width_b,
                    diff.height_b,
                    diff.mismatched_pixels,
                    diff.total_pixels,
                    diff.mismatch_ratio() * 100.0,
                    diff.max_channel_delta,
                    diff.mean_abs_delta,
                    if ok { "ok" } else { "FAIL" }
                );
                return if ok {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(1)
                };
            }
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        }
    }

    if cli.list_languages {
        for l in i18n::languages() {
            println!("{:8} {}", l.code, l.name);
        }
        return ExitCode::SUCCESS;
    }
    if cli.register_shell {
        return match shell::register() {
            Ok(()) => {
                println!("{}", i18n::tr(ui::app::SHELL_KEYS[2]));
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(2)
            }
        };
    }
    if cli.unregister_shell {
        let _ = shell::unregister();
        println!("{}", i18n::tr(ui::app::SHELL_KEYS[3]));
        return ExitCode::SUCCESS;
    }
    let selected = [(&cli.select_left, false), (&cli.select_middle, true)];
    if let Some((Some(p), middle)) = selected.into_iter().find(|(p, _)| p.is_some()) {
        let mut selection = shell::Selection::load();
        selection.select(shell::clean_arg(p), middle);
        selection.save();
        return ExitCode::SUCCESS;
    }
    if cli.shell_compare.is_some() {
        paths = shell::compare_paths(paths);
    } else if let Some(p) = &cli.compare_to {
        paths = shell::compare_paths(vec![shell::clean_arg(p)]);
    } else if cli.compare_selected {
        paths = shell::compare_paths(paths);
    }

    // Subversion's merge-tool-cmd and Perforce's P4MERGE pass only files, in their own order.
    // Any other option means the arguments were written out, and stay as they are.
    let mut merge_result = None;
    if command_line_only_paths(&matches) {
        if let Some(merge) = core::vcs::external_merge(&paths) {
            cli.dl = Some(merge.labels[0].clone());
            cli.dm = Some(merge.labels[1].clone());
            cli.dr = Some(merge.labels[2].clone());
            cli.wl = merge.read_only[0];
            cli.wm = merge.read_only[1];
            cli.wr = merge.read_only[2];
            cli.output = Some(merge.output.clone());
            merge_result = Some(merge.output);
            paths = merge.paths;
        }
    }

    // A 3-way merge into a separate result (`git mergetool` passes --output) reports to its
    // caller whether the result was finalized, as the tools recognized above do.
    if merge_result.is_none() && paths.len() == 3 {
        merge_result = cli.output.clone();
    }

    // What each job of --job starts from: the settings, without this command line's options.
    let base_cfg = cfg.clone();
    apply_cli_options(&cli, &mut cfg);
    if let Some(file) = &cli.job {
        let command = <Cli as clap::CommandFactory>::command();
        let others = command.get_arguments().any(|arg| {
            let id = arg.get_id().as_str();
            !matches!(id, "job" | "yes" | "lang" | "dry_run")
                && matches.value_source(id) == Some(clap::parser::ValueSource::CommandLine)
        });
        if others {
            eprintln!(
                "error: --job takes no paths and no options but --yes, --dry-run and --lang; the \
                 options of each job are in the file"
            );
            return ExitCode::from(2);
        }
        if cli.dry_run {
            return match preview_jobs(file) {
                Ok(()) => ExitCode::from(0),
                Err(e) => {
                    eprintln!("error: {e:#}");
                    ExitCode::from(2)
                }
            };
        }
        return match run_jobs(file, cli.yes, &base_cfg) {
            Ok(code) => ExitCode::from(code),
            Err(e) => {
                eprintln!("error: {e:#}");
                ExitCode::from(2)
            }
        };
    }
    if cli.git_rev.is_some() && paths.len() != 1 {
        eprintln!("error: --git-rev compares exactly one file or folder with a revision");
        return ExitCode::from(2);
    }
    // Before copies take the place of what was given.
    if let Err(e) = check_outputs(&cli, &paths) {
        eprintln!("error: {e:#}");
        return ExitCode::from(2);
    }
    // Two revisions are captured before anything else, and kept until the program ends,
    // whichever compare, report or window then reads them.
    let _revisions = match capture_revisions(&mut cli, &mut paths, &AtomicBool::new(false)) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e:#}");
            return ExitCode::from(2);
        }
    };

    let never = AtomicBool::new(false);
    cli.paths = paths;
    core::remote::set_asker(Some(std::sync::Arc::new(prompt::ask)));
    let filter = cli.filter.clone().unwrap_or_else(|| cfg.filter.clone());
    let subfolders = reads_subfolders(&cli, &cfg);
    let staged = match stage_remote(&mut cli, cfg.remote_in_place, &filter, subfolders, &never) {
        Ok(staged) => staged,
        Err(e) => {
            eprintln!("error: {e:#}");
            return ExitCode::from(2);
        }
    };
    let paths = cli.paths.clone();

    let cwd = std::env::current_dir().unwrap_or_default();
    let (cli_rules, rules) = match resolve_rules(&cli, &cwd) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };

    if cli.yes && cli.sync_apply.is_none() {
        eprintln!("error: --yes only confirms --sync-apply or --job");
        return ExitCode::from(2);
    }

    if cli.cli || cli.report.is_some() || cli.patch.is_some() || analysis_mode(&cli) {
        use_rules(&mut cfg, &cli_rules, &rules);
        let mut code = match run_batch(&cli, &cfg) {
            Ok(code) => with_left_out(code, &_revisions),
            Err(e) => {
                eprintln!("error: {e:#}");
                2
            }
        };
        // What the command changed in a copy of a path on a server goes back to the server.
        let journals = core::folder_sync::journal_root();
        for e in core::remote_url::finish(&staged, code, journals.as_deref(), &never) {
            eprintln!("error: {e}");
            code = code.max(2);
        }
        return ExitCode::from(code);
    }
    let fetched: Vec<_> = staged
        .into_iter()
        .map(core::remote_url::Staged::into_parts)
        .collect();

    let initial = if let (Some(rev), [_]) = (&cli.git_rev, &paths[..]) {
        // The options a compare is opened with apply to one with a revision too, as they do
        // with --cli and --report. The revision is the left side and always read-only; the
        // path given is the right side, so --wr is its read-only flag, and --dl and --dr (or
        // -L) name the revision and the working copy.
        Some(OpenRequest {
            paths,
            git_rev: Some(rev.clone()),
            whole_revision: rev_scope(&cli) == core::revisions::Scope::Full,
            rules: cli_rules.clone(),
            descriptions: vec![cli_desc(&cli, 0), cli_desc(&cli, 1)],
            read_only: vec![cli.wr],
            kind: cli.kind.map(file_kind),
            recursive: if cli.recursive { Some(true) } else { None },
            filter: cli.filter.clone(),
            method: cli.method.map(method),
            output: cli.output.clone(),
            ..Default::default()
        })
    } else if paths.is_empty() {
        None
    } else {
        let n = paths.len();
        let descriptions = (0..n).map(|i| cli_desc(&cli, i)).collect();
        let read_only = (0..n)
            .map(|i| match (n, i) {
                (_, 0) => cli.wl,
                (2, 1) => cli.wr,
                (3, 1) => cli.wm,
                _ => cli.wr,
            })
            .collect();
        Some(OpenRequest {
            paths,
            descriptions,
            read_only,
            // Two revisions are remembered as what to capture, not as their copies.
            skip_recent: _revisions.is_some(),
            recent: _revisions.as_ref().map(|c| c.request.recent_entry()),
            pins: _revisions
                .as_ref()
                .map(|c| c.pins.clone())
                .unwrap_or([None, None]),
            kind: cli.kind.map(file_kind),
            recursive: if cli.recursive { Some(true) } else { None },
            filter: cli.filter.clone(),
            method: cli.method.map(method),
            output: cli.output.clone(),
            over_base: true,
            rules: cli_rules.clone(),
            ..Default::default()
        })
    };

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("OxideMerge")
        .with_app_id("oxidemerge")
        .with_inner_size(window_size)
        .with_min_inner_size(ui::theme::MIN_WINDOW)
        .with_drag_and_drop(true)
        .with_icon(std::sync::Arc::new(app_icon()));
    if cfg!(target_os = "macos") {
        // The menu bar draws into the title bar, next to the window buttons.
        viewport = viewport
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false);
    }
    if let Some(pos) = window_pos {
        viewport = viewport.with_position(pos);
    }
    let size_requested = geometry_set_size || cli.window_size.is_some();
    if window_pos.is_some() || size_requested {
        // A saved placement is restored as the window is created, and on Windows the
        // corner given at creation is sometimes ignored. The first frames put the
        // requested size and corner back. `--geometry` does not store them.
        ui::app::request_window_pin(window_pos, size_requested.then_some(window_size));
    }
    let options = eframe::NativeOptions {
        viewport,
        #[cfg(target_os = "linux")]
        event_loop_builder: wslg_event_loop_builder(),
        // Automated window checks, documentation pictures, and an explicit
        // --geometry leave the user's saved window placement alone.
        persist_window: cli.geometry.is_none()
            && std::env::var_os("OXIDEMERGE_SMOKE_REPORT").is_none()
            && std::env::var_os("OXIDEMERGE_SCREENSHOT").is_none(),
        // A settings folder of its own keeps the window state there too.
        persistence_path: config::config_dir_overridden()
            .then(config::config_dir)
            .flatten()
            .map(|d| d.join("app.ron")),
        ..Default::default()
    };
    // Only a finalized result resolves the conflict: saved with every conflict resolved, no
    // conflict markers, from inputs unchanged since they were opened, and not written to since.
    // An unchanged result, a draft, or one closed without saving leaves it unresolved, which
    // Subversion and Perforce take from an exit code of 1.
    // The installed fonts, read while the window opens.
    ui::system_fonts::warm();
    // An automated check and the performance log go on writing to the console.
    let writes = ["SMOKE_REPORT", "SCREENSHOT", "PERF_LOG"]
        .iter()
        .any(|name| std::env::var_os(format!("OXIDEMERGE_{name}")).is_some());
    let awaited = merge_result.is_some();
    let result = eframe::run_native(
        "OxideMerge",
        options,
        Box::new(move |cc| {
            if !writes {
                console.window_opened(awaited);
            }
            Ok(Box::new(OxideMergeApp::with_fetched(
                cc, cfg, stored, initial, fetched,
            )))
        }),
    );
    match result {
        Ok(()) if ui::app::screenshot_failed() => ExitCode::from(2),
        Ok(())
            if merge_result
                .as_ref()
                .is_some_and(|path| core::merge_session::external_exit_code(path) != 0) =>
        {
            ExitCode::from(1)
        }
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            if let Some(hint) = missing_display_libs_hint(
                std::env::var("OXIDEMERGE_MISSING_DISPLAY_LIBS")
                    .ok()
                    .as_deref(),
            ) {
                eprintln!("{hint}");
            }
            ExitCode::from(2)
        }
    }
}

/// What to install when the window fails to open, given the base display libraries the AppImage's
/// AppRun found missing (OXIDEMERGE_MISSING_DISPLAY_LIBS, separated by spaces). The AppImage does
/// not bundle them, so a minimal system or a server used over `ssh -X` may lack them.
fn missing_display_libs_hint(missing: Option<&str>) -> Option<String> {
    let missing = missing?.split_whitespace().collect::<Vec<_>>();
    if missing.is_empty() {
        return None;
    }
    Some(format!(
        "The window needs the system's X11 or Wayland client libraries, \
         and this system lacks {}. Install libx11-6 libx11-xcb1 libxcb1 libwayland-client0 \
         (Debian, Ubuntu) or libX11 libX11-xcb libxcb libwayland-client (RHEL, Fedora).",
        missing.join(", ")
    ))
}

/// Use WSLg's XWayland display to avoid resize-time Wayland disconnects.
#[cfg(target_os = "linux")]
fn wslg_event_loop_builder() -> Option<eframe::EventLoopBuilderHook> {
    use winit::platform::x11::EventLoopBuilderExtX11;

    if std::path::Path::new("/mnt/wslg/versions.txt").is_file()
        && std::env::var_os("DISPLAY").is_some_and(|display| !display.is_empty())
        && std::env::var_os("OXIDEMERGE_WSLG_WAYLAND").as_deref() != Some(std::ffi::OsStr::new("1"))
    {
        Some(Box::new(|builder| {
            builder.with_x11();
        }))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On an 80-column console, -h and --help wrap their descriptions themselves, at
    /// spaces, so the console never breaks a line in the middle of a word.
    #[test]
    fn help_fits_an_80_column_console() {
        let command = <Cli as clap::CommandFactory>::command().term_width(80);
        for (name, help) in [
            ("-h", command.clone().render_help()),
            ("--help", command.clone().render_long_help()),
        ] {
            let help = help.to_string();
            let wide: Vec<&str> = help.lines().filter(|l| l.chars().count() > 80).collect();
            assert!(wide.is_empty(), "{name} lines over 80 columns: {wide:#?}");
            assert!(
                help.contains("OXIDEMERGE_REMOTE_PASSWORD"),
                "{name}: {help}"
            );
        }
    }

    #[test]
    fn paths_as_git_bash_writes_them_name_a_drive() {
        let drive = |arg: &str| drive_of_git_bash(arg);
        assert_eq!(
            drive("/c/a b/x;y=1.txt").as_deref(),
            Some("C:/a b/x;y=1.txt")
        );
        assert_eq!(drive("/D/").as_deref(), Some("D:/"));
        for other in ["/c", "/cc/x", "c/x", "//c/x", "/1/x", "/é/x", "", "/", "-r"] {
            assert_eq!(drive(other), None, "{other}");
        }
    }

    /// Only what takes a file or folder is a path of Git Bash: `/a/` is also a part of one that is
    /// looked for, or the title of a side.
    #[test]
    fn only_options_that_take_a_path_are_read_as_git_bash_writes_them() {
        let text = [
            "--important-path",
            "/a/",
            "--key",
            "/b/c",
            "--dl",
            "/d/e",
            "-f",
            "/f/*",
        ];
        let given = [
            "--report",
            "/c/a;b.html",
            "--rules",
            "/c/x=1.oxrules",
            "/c/l",
            "/t/r",
        ];
        let args = ["oxidemerge", "--table"].iter().chain(&text).chain(&given);
        let mut cli = Cli::try_parse_from(args).unwrap();
        name_drives(&mut cli, |folder| folder == "/t");
        assert_eq!(cli.important_path, ["/a/"]);
        assert_eq!(cli.key, ["/b/c"]);
        assert_eq!(cli.dl.as_deref(), Some("/d/e"));
        assert_eq!(cli.filter.as_deref(), Some("/f/*"));
        assert_eq!(cli.report, Some("C:/a;b.html".into()));
        assert_eq!(cli.rules.as_deref(), Some("C:/x=1.oxrules"));
        // There is a folder `t` on the current drive.
        assert_eq!(cli.paths, [PathBuf::from("C:/l"), "/t/r".into()]);

        let baselines = [
            "--baseline-left",
            "/c/a;1",
            "--baseline-right",
            "git:v1:/c/a;2",
        ];
        let args = ["oxidemerge"].iter().chain(&baselines);
        let mut cli = Cli::try_parse_from(args).unwrap();
        name_drives(&mut cli, |_| false);
        assert_eq!(cli.baseline_left.as_deref(), Some("C:/a;1"));
        assert_eq!(cli.baseline_right.as_deref(), Some("git:v1:/c/a;2"));

        // Every option that takes a path is among them. What else an option needs is left out.
        let command = <Cli as clap::CommandFactory>::command().ignore_errors(true);
        let path = clap::builder::ValueParser::path_buf().type_id();
        let takes_path = |arg: &&clap::Arg| arg.get_value_parser().type_id() == path;
        let mut options = 0;
        for arg in command.get_arguments().filter(takes_path) {
            let values = if arg.get_id() == "diff_screenshots" {
                2
            } else {
                1
            };
            let option = arg.get_long().map(|name| format!("--{name}"));
            let values_given = vec!["/c/x;y".to_owned(); values];
            let args = ["oxidemerge".to_owned()].into_iter().chain(option);
            let matches = command
                .clone()
                .try_get_matches_from(args.chain(values_given));
            let mut cli =
                <Cli as clap::FromArgMatches>::from_arg_matches(&matches.unwrap()).unwrap();
            let asked = std::cell::Cell::new(0);
            name_drives(&mut cli, |_| {
                asked.set(asked.get() + 1);
                false
            });
            assert_eq!(asked.get(), values, "{}", arg.get_id());
            options += 1;
        }
        assert!(options > 20);
    }

    /// An address is no path in the current folder, however long it is, and with `--repo` what is
    /// compared is in that folder.
    #[test]
    fn addresses_and_paths_in_a_repository_are_not_completed() {
        let full = |path: PathBuf| PathBuf::from("full").join(path);
        let of = |args: &[&str]| {
            let args = ["oxidemerge"].iter().chain(args);
            let mut cli = Cli::try_parse_from(args).unwrap();
            complete(&mut cli, full);
            cli
        };
        let url = format!("https://bucket.example/a.txt?signature={}", "x".repeat(300));
        let cli = of(&["--report", "r.html", &url, "sftp://host/a.txt", "b.txt"]);
        assert_eq!(cli.report, Some("full/r.html".into()));
        let want = [&url, "sftp://host/a.txt", "full/b.txt"].map(PathBuf::from);
        assert_eq!(cli.paths, want);
        let revisions = ["--rev-left", "a", "--rev-right", "b"];
        let cli = of(&[&revisions[..], &["--repo", "repo", "--patch", "p", "f.c"]].concat());
        assert_eq!(cli.paths, [PathBuf::from("f.c")]);
        assert_eq!(cli.patch, Some("full/p".into()));
        assert_eq!(
            of(&[&revisions[..], &["f.c"]].concat()).paths,
            [PathBuf::from("full/f.c")]
        );
    }

    #[test]
    fn geometry_flag_accepts_one_dash_and_an_equals_value() {
        let args = normalize_launch_args([
            "oxidemerge".into(),
            "-geometry=1280x800+100+100".into(),
            "left".into(),
        ]);
        assert_eq!(
            args,
            ["oxidemerge", "--geometry", "1280x800+100+100", "left"]
        );
    }

    /// A file may have a name that is not Unicode.
    #[cfg(unix)]
    #[test]
    fn a_name_that_is_not_unicode_is_kept() {
        use std::os::unix::ffi::OsStringExt;
        let name = OsString::from_vec(b"caf\xe9.txt".to_vec());
        let args = normalize_launch_args(["oxidemerge".into(), "--cli".into(), name.clone()]);
        assert_eq!(args[2], name);
        let cli = Cli::try_parse_from(args).unwrap();
        assert_eq!(cli.paths, [PathBuf::from(name)]);
    }

    #[test]
    fn missing_display_libs_hint_names_the_libraries_and_packages() {
        assert_eq!(missing_display_libs_hint(None), None);
        assert_eq!(missing_display_libs_hint(Some(" ")), None);
        let hint = missing_display_libs_hint(Some("libX11.so.6 libxcb.so.1")).unwrap();
        assert!(
            hint.contains("this system lacks libX11.so.6, libxcb.so.1."),
            "{hint}"
        );
        assert!(
            hint.contains("libx11-6 libx11-xcb1 libxcb1 libwayland-client0"),
            "{hint}"
        );
    }

    #[test]
    fn files_alone_are_the_only_command_a_merge_tool_is_recognized_in() {
        let plain = <Cli as clap::CommandFactory>::command().get_matches_from([
            "oxidemerge",
            "base",
            "theirs",
            "mine",
            "merged",
        ]);
        assert!(command_line_only_paths(&plain));
        let flagged = <Cli as clap::CommandFactory>::command().get_matches_from([
            "oxidemerge",
            "--wl",
            "base",
            "theirs",
            "mine",
            "merged",
        ]);
        assert!(!command_line_only_paths(&flagged));
    }
}
