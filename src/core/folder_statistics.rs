//! Compact, snapshot-scoped folder change metrics. Never used to decide a comparison verdict.
use super::diff::DiffResult;
use std::cmp::Ordering;

/// `label` and its `value` joined as the window's language writes them, "Lines: 50%" or
/// "行數：50%", for the statistics' words.
pub fn label_value(label: &str, value: &str) -> String {
    crate::i18n::trf(
        "folder.stats_label_value",
        &[("label", label.to_string()), ("value", value.to_string())],
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Lines,
    ExtractedLines,
    Bytes,
    Pixels,
    FolderMagnitude,
    VerifiedEqual,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Breakdown {
    pub unchanged: u64,
    pub modified: u64,
    pub added: u64,
    pub removed: u64,
    pub ignored: u64,
    /// Changed rows whose line the comparison found moved elsewhere, where it looked for
    /// moves and found some. Already among the changed rows: never added to them again.
    pub moved: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChangeStats {
    pub unit: Unit,
    pub changed: u64,
    pub total: u64,
    pub blocks: Option<u64>,
    pub breakdown: Option<Breakdown>,
}

/// What measured a file's statistics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The folder comparison, from the bytes it compared.
    Scan,
    /// A calculation after the folder comparison, in the background or on request.
    Calculation,
    /// The comparison the folder view's preview made of the file.
    Preview,
    /// The comparison All Differences made of the file.
    AllDifferences,
}

impl Origin {
    /// Its name in reports.
    pub fn key(self) -> &'static str {
        match self {
            Self::Scan => "scan",
            Self::Calculation => "calculation",
            Self::Preview => "preview",
            Self::AllDifferences => "all-differences",
        }
    }

    /// Its description, for the interface.
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Scan => "folder.stats_origin_scan",
            Self::Calculation => "folder.stats_origin_calculation",
            Self::Preview => "folder.stats_origin_preview",
            Self::AllDifferences => "folder.stats_origin_all_differences",
        }
    }
}

/// The comparison statistics are measured under: its method and the digest of its
/// effective options. One for each folder comparison, computed once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Basis {
    pub method: super::folder::CompareMethod,
    /// [`options_digest`] of the comparison's options.
    pub options: u64,
}

impl Basis {
    pub fn of(fopts: &super::folder::FolderOptions, dopts: &super::diff::DiffOptions) -> Self {
        Self {
            method: fopts.method,
            options: options_digest(fopts.structured, dopts),
        }
    }

    /// What a comparison of a file's text with `dopts` measures under, for a listing compared
    /// by `method`. The preview and All Differences compare text as it is, never by structure,
    /// and record the options they actually used: a value they read under other options than
    /// the listing's does not hold for it.
    pub fn of_text(method: super::folder::CompareMethod, dopts: &super::diff::DiffOptions) -> Self {
        Self {
            method,
            options: options_digest(false, dopts),
        }
    }

    /// `stats`, measured under this basis by `origin` from the sides `item` lists.
    pub fn measured(
        self,
        stats: FileStatistics,
        item: &super::folder::DirItem,
        origin: Origin,
    ) -> Measured {
        self.measured_from(stats, source_digest(item, &item.byte_sha256), origin)
    }

    pub(crate) fn measured_from(
        self,
        stats: FileStatistics,
        source: u64,
        origin: Origin,
    ) -> Measured {
        Measured {
            stats,
            provenance: Provenance {
                method: self.method,
                options: self.options,
                source,
                origin,
            },
        }
    }
}

/// What a file's statistics are valid for, kept with them: the comparison method and
/// effective options they were measured under, the sides they were measured from and what
/// measured them. The metric kind is each value's [`Unit`]. Every value is complete for its
/// unit, since a measurement cut short is a failure and never stored; a three-way side
/// left unmeasured is absent, see [`FileStatistics::complete`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Provenance {
    pub method: super::folder::CompareMethod,
    /// [`options_digest`] of the options they were measured with.
    pub options: u64,
    /// [`source_digest`] of the sides they were measured from.
    pub source: u64,
    pub origin: Origin,
}

/// A file's statistics with their provenance: what the folder list stores for a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Measured {
    pub stats: FileStatistics,
    pub provenance: Provenance,
}

impl Measured {
    /// Whether these statistics describe `item` as a comparison under `basis` lists it: the
    /// same method and options, measured from the sides the row lists.
    pub fn holds_for(&self, item: &super::folder::DirItem, basis: Basis) -> bool {
        let p = self.provenance;
        p.method == basis.method
            && p.options == basis.options
            && p.source == source_digest(item, &item.byte_sha256)
    }

    /// Statistics with a placeholder provenance, for tests that set a row's value directly.
    #[cfg(test)]
    pub(crate) fn test(stats: FileStatistics) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            stats,
            provenance: Provenance {
                method: super::folder::CompareMethod::FullContents,
                options: 0,
                source: 0,
                origin: Origin::Scan,
            },
        })
    }
}

/// The comparison's options as one value: every rule, structured comparison, document
/// extraction and the converters configured. It errs on the safe side: an option that does not
/// change the counts, such as inline highlighting or a filter switched off, still changes it.
/// Stable from run to run, so a report may print it: the first eight bytes of the SHA-256 of
/// their JSON.
pub fn options_digest(structured: bool, dopts: &super::diff::DiffOptions) -> u64 {
    use sha2::{Digest, Sha256};
    let json = serde_json::to_vec(&(structured, dopts, &dopts.unpackers))
        .expect("comparison options serialize");
    let hash = Sha256::digest(&json);
    u64::from_be_bytes(hash[..8].try_into().expect("eight bytes"))
}

/// The sides of `item` as listed, with the content hashes `sha`: each side's presence,
/// size, modification and change times and SHA-256. Only compared within a run: the hash
/// may differ between builds.
pub fn source_digest(item: &super::folder::DirItem, sha: &super::folder::Digests) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (item.exists, item.size, item.mtime, item.ctime, sha).hash(&mut hasher);
    hasher.finish()
}

/// Only changed files with supported magnitudes allocate a summary, along with its
/// [`Provenance`]; summaries never survive a rescan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileStatistics {
    TwoWay(ChangeStats),
    /// Boxed, so that the two-way value every measured file of a two-way folder holds,
    /// equal ones included, stays half the size.
    ThreeWay(Box<ThreeWayStats>),
}

/// Both sides measured against the Base of a three-way comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThreeWayStats {
    pub left: Option<ChangeStats>,
    pub right: Option<ChangeStats>,
    /// Conflict blocks in the original inputs, not the editable merge result.
    pub conflicts: Option<u64>,
}

impl FileStatistics {
    pub fn two_way(&self) -> Option<ChangeStats> {
        match self {
            Self::TwoWay(metric) => Some(*metric),
            _ => None,
        }
    }

    /// Whether every side has its value: a two-way file's always does; a three-way file's
    /// needs both sides measured against Base. Conflicts are counted where the comparison
    /// can count them, and do not make a file incomplete.
    pub fn complete(&self) -> bool {
        match self {
            Self::TwoWay(_) => true,
            Self::ThreeWay(t) => t.left.is_some() && t.right.is_some(),
        }
    }
}

/// Read the exact native text inputs from a completed two-way scan, reusing their
/// decoded documents in a comparison the user already requested. No extra engine
/// invocation or converter is needed. Require the scan's raw SHA-256 fingerprints
/// and bounded source sizes: a fresh-looking timestamp alone is not sufficient.
pub(crate) fn verified_plain_docs(
    item: &super::folder::DirItem,
    roots: &[std::path::PathBuf],
    opts: &super::diff::DiffOptions,
) -> Option<Vec<super::text::TextDoc>> {
    use super::folder::CmpStatus;
    use sha2::{Digest, Sha256};
    use std::io::Read;
    const LIMIT: u64 = 256 * 1024;
    if roots.len() != 2
        || item.is_dir
        || item.binary
        || item.status != CmpStatus::Different
        || opts.prettify
        || !item.exists[..2].iter().all(|&e| e)
        || !item.size[..2]
            .iter()
            .all(|size| size.is_some_and(|size| size <= LIMIT))
        || !(0..2).all(|side| item.byte_sha256.get(side).is_some())
    {
        return None;
    }
    let paths: Vec<_> = roots.iter().map(|root| item.path(root)).collect();
    if paths
        .iter()
        .any(|path| super::unpacker::find(opts, path).is_some() || super::text::is_image_path(path))
        || !super::folder::statistics_fresh(&paths, item)
    {
        return None;
    }
    let mut docs = Vec::with_capacity(2);
    for (i, path) in paths.iter().enumerate() {
        let file = super::fsutil::open_regular(path).ok()?;
        let mut bytes = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
        if item.size[i] != Some(bytes.len() as u64)
            || bytes.len() as u64 > LIMIT
            || item.byte_sha256.get(i) != Some(Sha256::digest(&bytes).into())
            || super::text::looks_binary(&bytes)
        {
            return None;
        }
        docs.push(super::text::doc_from_bytes(
            Some(path.clone()),
            &bytes,
            None,
        ));
    }
    super::folder::statistics_fresh(&paths, item).then_some(docs)
}

/// A complete native two-way result can supply the line magnitude without a second alignment.
pub(crate) fn reused_plain_metric(result: &DiffResult) -> Option<FileStatistics> {
    let metric = ChangeStats::from_diff(result, Unit::Lines)?;
    (metric.changed > 0).then_some(FileStatistics::TwoWay(metric))
}

/// A verified equal content comparison can establish zero without a detailed denominator.
/// Metadata comparisons cannot. Reports consume this scan snapshot without rereading inputs.
pub fn snapshot_statistics(
    item: &super::folder::DirItem,
    method: super::folder::CompareMethod,
    panes: usize,
) -> Option<FileStatistics> {
    use super::folder::{CmpStatus, CompareMethod};
    if item.is_dir
        || !matches!(
            method,
            CompareMethod::FullContents
                | CompareMethod::QuickContents
                | CompareMethod::BinaryContents
        )
    {
        return None;
    }
    // A three-way deletion: the Base pair measured on request, the other side absent.
    if super::folder::three_way_partial(item, panes) {
        return item.statistics().cloned();
    }
    if !item.exists[..panes].iter().all(|&e| e) {
        return None;
    }
    match item.status {
        CmpStatus::Different => item.statistics().cloned(),
        CmpStatus::Identical => item.statistics().cloned().or_else(|| {
            let equal = ChangeStats::verified_equal();
            Some(if panes == 2 {
                FileStatistics::TwoWay(equal)
            } else {
                FileStatistics::ThreeWay(Box::new(ThreeWayStats {
                    left: Some(equal),
                    right: Some(equal),
                    conflicts: None,
                }))
            })
        }),
        _ => None,
    }
}

/// Whether a report states how much `item` changed: a changed file both or all sides of
/// which were compared, or what a three-way deletion left of the Base pair.
pub fn changed_file(item: &super::folder::DirItem, panes: usize) -> bool {
    !item.is_dir
        && (item.status == super::folder::CmpStatus::Different
            && item.exists[..panes].iter().all(|&e| e)
            || super::folder::three_way_partial(item, panes))
}

/// Whether a report shows a value for `item`: a measured pair, as its row does. A three-way
/// row with one side unknown shows the other.
pub fn shows_value(stats: &FileStatistics) -> bool {
    match stats {
        FileStatistics::TwoWay(_) => true,
        FileStatistics::ThreeWay(t) => t.left.is_some() || t.right.is_some(),
    }
}

/// The changed files of `items`, and how many of them a report measures: from the listing,
/// or, where `reused` says so, from the differences the report read itself.
pub fn report_counts(
    items: &[&super::folder::DirItem],
    method: super::folder::CompareMethod,
    panes: usize,
    reused: impl Fn(&super::folder::DirItem) -> bool,
) -> (usize, usize) {
    let mut counts = (0, 0);
    for it in items.iter().filter(|it| changed_file(it, panes)) {
        counts.0 += 1;
        if reused(it)
            || snapshot_statistics(it, method, panes).is_some_and(|stats| shows_value(&stats))
        {
            counts.1 += 1;
        }
    }
    counts
}

/// [`report_counts`] in words: "3 of 5 changed files measured".
pub fn report_counts_label((changed, measured): (usize, usize)) -> String {
    crate::i18n::trf(
        "report.stats_measured_of",
        &[("n", measured.to_string()), ("total", changed.to_string())],
    )
}

pub fn report_summary(
    item: &super::folder::DirItem,
    method: super::folder::CompareMethod,
    panes: usize,
) -> Option<String> {
    report_summary_with_reused(item, method, panes, None)
}

pub(crate) fn report_summary_with_reused(
    item: &super::folder::DirItem,
    method: super::folder::CompareMethod,
    panes: usize,
    reused: Option<&FileStatistics>,
) -> Option<String> {
    use crate::i18n::{tr, trf};
    let describe = |metric: ChangeStats| {
        let mut text = metric.description();
        if let Some(n) = metric.blocks {
            text.push_str(&format!(
                " · {}",
                trf("folder.stats_blocks", &[("n", n.to_string())])
            ));
        }
        text
    };
    let text = match snapshot_statistics(item, method, panes).or_else(|| {
        (method == super::folder::CompareMethod::FullContents
            && panes == 2
            && !item.is_dir
            && item.status == super::folder::CmpStatus::Different
            && item.exists[..2].iter().all(|&e| e))
        .then(|| reused.cloned())
        .flatten()
    })? {
        FileStatistics::TwoWay(metric) => describe(metric),
        FileStatistics::ThreeWay(t) => {
            let ThreeWayStats {
                left,
                right,
                conflicts,
            } = *t;
            let side = |to: usize, metric: Option<ChangeStats>| {
                label_value(
                    &format!(
                        "{} → {}",
                        super::report::side_name(1, 3),
                        super::report::side_name(to, 3)
                    ),
                    &metric.map_or_else(|| "—".into(), describe),
                )
            };
            let mut text = format!("{} · {}", side(0, left), side(2, right));
            if let Some(n) = conflicts {
                text.push_str(" · ");
                text.push_str(&label_value(tr("folder.stats_conflicts"), &n.to_string()));
            }
            text
        }
    };
    Some(format!(
        "{}: {} · {}",
        tr("col.changes"),
        text,
        tr(method.key())
    ))
}

impl ChangeStats {
    pub fn unit_label(self) -> &'static str {
        crate::i18n::tr(match self.unit {
            Unit::Lines => "folder.stats_lines",
            Unit::ExtractedLines => "folder.stats_extracted",
            Unit::Bytes => "folder.stats_bytes",
            Unit::Pixels => "folder.stats_pixels",
            Unit::FolderMagnitude => "folder.stats_folder_magnitude",
            Unit::VerifiedEqual => "folder.stats_equal",
        })
    }

    pub fn description(self) -> String {
        if self.unit == Unit::VerifiedEqual {
            format!("0% ({})", self.unit_label())
        } else if self.unit == Unit::FolderMagnitude {
            format!("{} ({})", self.percent(), self.unit_label())
        } else {
            format!(
                "{} ({}/{}, {})",
                self.percent(),
                self.changed,
                self.total,
                self.unit_label()
            )
        }
    }

    pub fn verified_equal() -> Self {
        Self {
            unit: Unit::VerifiedEqual,
            changed: 0,
            total: 0,
            blocks: Some(0),
            breakdown: None,
        }
    }

    pub fn from_diff(result: &DiffResult, unit: Unit) -> Option<Self> {
        if result.panes != 2
            || result
                .rows
                .iter()
                .any(|row| row.line(0).is_none() && row.line(1).is_none())
        {
            return None;
        }
        let s = result.stats();
        let changed = (s.changed as u64)
            .checked_add(s.added as u64)?
            .checked_add(s.removed as u64)?;
        // A significant format-only block may have no logical lines. Do not claim zero.
        if changed == 0 && !result.is_identical() {
            return None;
        }
        let moved = (!result.moved.iter().all(std::collections::HashSet::is_empty)).then(|| {
            result
                .rows
                .iter()
                .filter(|row| {
                    (0..2).any(|p| row.line(p).is_some_and(|l| result.moved[p].contains(&l)))
                })
                .count() as u64
        });
        Some(Self {
            unit,
            changed,
            total: result.rows.len() as u64,
            blocks: Some(s.differences as u64),
            breakdown: Some(Breakdown {
                unchanged: s.identical as u64,
                modified: s.changed as u64,
                added: s.added as u64,
                removed: s.removed as u64,
                ignored: s.ignored as u64,
                moved,
            }),
        })
    }

    /// Fixed-offset comparison, including the bytes outside the shorter file.
    pub fn from_bytes(a: &[u8], b: &[u8]) -> Self {
        let mut changed = 0;
        let mut regions = 0;
        let mut in_region = false;
        for i in 0..a.len().max(b.len()) {
            let different = a.get(i) != b.get(i);
            if different {
                changed += 1;
                regions += u64::from(!in_region);
            }
            in_region = different;
        }
        Self {
            unit: Unit::Bytes,
            changed,
            total: a.len().max(b.len()) as u64,
            blocks: Some(regions),
            breakdown: None,
        }
    }

    pub fn fraction(self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            self.changed as f64 / self.total as f64
        }
    }

    pub fn percent(self) -> String {
        if self.changed > 0 && self.fraction() < 0.01 {
            "<1%".into()
        } else if self.changed < self.total && self.fraction() > 0.99 {
            ">99%".into()
        } else {
            format!("{:.0}%", self.fraction() * 100.0)
        }
    }

    pub fn cmp_ratio(self, other: Self) -> Ordering {
        (u128::from(self.changed) * u128::from(other.total.max(1)))
            .cmp(&(u128::from(other.changed) * u128::from(self.total.max(1))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::diff::{compute, DiffOptions};

    /// A small deterministic generator, so that a failing case can be replayed.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self, below: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % below.max(1)
        }

        /// Lines of a small alphabet, so that matches and moves are common.
        fn lines(&mut self) -> Vec<String> {
            (0..self.next(40))
                .map(|_| ["a", "b", "c", "d", "e", ""][self.next(6) as usize].to_string())
                .collect()
        }

        /// `lines` with random replacements, insertions and deletions.
        fn edit(&mut self, lines: &[String]) -> Vec<String> {
            let mut out = Vec::new();
            for line in lines {
                match self.next(10) {
                    0 => {}
                    1 => out.push(format!("{line}x")),
                    2 => {
                        out.push(line.clone());
                        out.push("new".into());
                    }
                    _ => out.push(line.clone()),
                }
            }
            out
        }

        fn bytes(&mut self) -> Vec<u8> {
            (0..self.next(64)).map(|_| self.next(4) as u8).collect()
        }
    }

    #[test]
    fn moved_lines_are_counted_apart_and_never_twice() {
        let lines = |l: &[&str]| -> Vec<String> { l.iter().map(|s| s.to_string()).collect() };
        let stats = |a: &[String], b: &[String], opts: &DiffOptions| {
            ChangeStats::from_diff(&compute(&[a, b], opts), Unit::Lines).unwrap()
        };
        let without_moves = DiffOptions {
            detect_moved: false,
            ..DiffOptions::default()
        };
        // Two lines that swapped places: each changed row holds a moved line on both sides,
        // and is one row, not two lines.
        let (a, b) = (
            lines(&["p", "a", "b", "c", "q"]),
            lines(&["q", "a", "b", "c", "p"]),
        );
        let with = stats(&a, &b, &DiffOptions::default());
        let without = stats(&a, &b, &without_moves);
        assert_eq!(
            (with.changed, with.total, with.blocks),
            (without.changed, without.total, without.blocks),
            "the same changed rows and ratio whether or not moves are looked for"
        );
        assert_eq!(with.breakdown.unwrap().moved, Some(2));
        assert_eq!(without.breakdown.unwrap().moved, None);
        // A line that went from the top to the bottom, beside a new one and an old one: the
        // moved count stays among the changed rows.
        let (a, b) = (
            lines(&["moved", "a", "b", "c", "x"]),
            lines(&["y", "a", "b", "c", "moved"]),
        );
        let with = stats(&a, &b, &DiffOptions::default());
        assert_eq!(with.breakdown.unwrap().moved, Some(2));
        assert!(with.breakdown.unwrap().moved.unwrap() <= with.changed);
        // A difference the options ignore is no move, nor a change.
        let ignoring = DiffOptions {
            whitespace: crate::core::diff::WhitespaceMode::IgnoreAll,
            ..DiffOptions::default()
        };
        let (a, b) = (
            lines(&["p", "a", "b", "c", "q", "k l"]),
            lines(&["q", "a", "b", "c", "p", "kl"]),
        );
        let with = stats(&a, &b, &ignoring);
        let moved = with.breakdown.unwrap().moved.unwrap();
        assert_eq!(moved, 2);
        assert!(moved <= with.changed);
        // Nothing moved: no count to report.
        let (c, d) = (lines(&["a", "b", "c", "z"]), lines(&["a", "b", "c", "w"]));
        let none = stats(&c, &d, &DiffOptions::default());
        assert_eq!(none.breakdown.unwrap().moved, None);
    }

    #[test]
    fn moved_lines_reach_the_listing_the_calculation_and_the_xml_report() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::{
            calculate_statistics, CompareMethod, FolderOptions, Progress, Scanner,
        };
        use crate::core::html_report::Redact;
        use crate::core::report::{self, ReportFormat};
        use std::sync::atomic::AtomicBool;
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("left"), dir.path().join("right")];
        for (root, text) in roots.iter().zip(["p\na\nb\nc\nq\n", "q\na\nb\nc\np\n"]) {
            std::fs::create_dir(root).unwrap();
            std::fs::write(root.join("a.txt"), text).unwrap();
        }
        let fopts = FolderOptions::default();
        let dopts = DiffOptions::default();
        assert!(dopts.detect_moved);
        let mut progress = Progress::default();
        progress.statistics = true;
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &fopts,
            dopts: &dopts,
            progress: &progress,
        }
        .run();
        let item = items.iter().find(|it| it.name == "a.txt").unwrap();
        let moved = |stats: &FileStatistics| stats.two_way().unwrap().breakdown.unwrap().moved;
        assert_eq!(moved(item.statistics().unwrap()), Some(2));
        let stop = AtomicBool::new(false);
        let calculated = calculate_statistics(&roots, item, &fopts, &dopts, true, &stop).unwrap();
        assert_eq!(moved(&calculated), Some(2));
        let refs: Vec<_> = items.iter().collect();
        let xml = report::generate_with_statistics(
            &refs,
            &roots,
            ReportFormat::Xml,
            "",
            &Redact::new(false, &roots, &roots),
            Some(CompareMethod::FullContents),
        );
        assert!(xml.contains(" moved=\"2\""), "{xml}");
    }

    #[test]
    fn every_value_records_the_method_options_and_sides_it_was_measured_under() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::{CompareMethod, FolderOptions, Progress, Scanner};
        use crate::core::html_report::Redact;
        use crate::core::report::{self, ReportFormat};
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("left"), dir.path().join("right")];
        for (root, changed) in roots.iter().zip(["old", "new"]) {
            std::fs::create_dir(root).unwrap();
            std::fs::write(root.join("a.txt"), format!("same\n{changed}\n")).unwrap();
            std::fs::write(root.join("same.txt"), "equal\n").unwrap();
        }
        let fopts = FolderOptions::default();
        let dopts = DiffOptions::default();
        let basis = Basis::of(&fopts, &dopts);
        let mut progress = Progress::default();
        progress.statistics = true;
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &fopts,
            dopts: &dopts,
            progress: &progress,
        }
        .run();
        let item = |name: &str| items.iter().find(|it| it.name == name).unwrap();
        for name in ["a.txt", "same.txt"] {
            let measured = item(name).change_stats.as_deref().unwrap();
            assert_eq!(measured.provenance.origin, Origin::Scan, "{name}");
            assert_eq!(measured.provenance.method, CompareMethod::FullContents);
            // From the sides the row lists, with the content hashes it keeps.
            assert!((0..2).all(|side| item(name).byte_sha256.get(side).is_some()));
            assert!(measured.holds_for(item(name), basis), "{name}");
        }
        let a = item("a.txt");
        let measured = a.change_stats.as_deref().unwrap();
        // Not for other options, another method or other sides.
        let mut case = dopts.clone();
        case.ignore_case = !case.ignore_case;
        assert!(!measured.holds_for(a, Basis::of(&fopts, &case)));
        let quick = FolderOptions {
            method: CompareMethod::QuickContents,
            ..fopts.clone()
        };
        assert!(!measured.holds_for(a, Basis::of(&quick, &dopts)));
        let mut grown = a.clone();
        grown.size[1] = grown.size[1].map(|n| n + 1);
        assert!(!measured.holds_for(&grown, basis));
        let mut rehashed = a.clone();
        rehashed.byte_sha256 =
            crate::core::folder::Digests::new([Some([0; 32]), a.byte_sha256.get(1), None]);
        assert!(!measured.holds_for(&rehashed, basis));
        // The digest follows every option that decides what is counted, and nothing else.
        let digest = |structured, dopts: &DiffOptions| options_digest(structured, dopts);
        assert_eq!(digest(false, &dopts), digest(false, &dopts.clone()));
        assert_ne!(digest(false, &dopts), digest(true, &dopts));
        let mut converted = dopts.clone();
        converted.unpackers.push(crate::core::unpacker::Unpacker {
            enabled: true,
            pattern: "*.txt".into(),
            command: "cat ${file}".into(),
        });
        assert_ne!(digest(false, &dopts), digest(false, &converted));
        let extracted = DiffOptions {
            extract_documents: !dopts.extract_documents,
            ..dopts.clone()
        };
        assert_ne!(digest(false, &dopts), digest(false, &extracted));
        let threads = FolderOptions {
            threads: 3,
            time_tolerance_secs: 0,
            ..fopts.clone()
        };
        assert_eq!(Basis::of(&threads, &dopts), basis);
        // Every side has its value; a three-way side left unmeasured is not complete.
        assert!(measured.stats.complete());
        let half = FileStatistics::ThreeWay(Box::new(ThreeWayStats {
            left: Some(ChangeStats::verified_equal()),
            right: None,
            conflicts: Some(0),
        }));
        assert!(!half.complete());
        // The XML report says what measured each value, and under which options.
        let refs: Vec<_> = items.iter().collect();
        let xml = report::generate_with_statistics(
            &refs,
            &roots,
            ReportFormat::Xml,
            "",
            &Redact::new(false, &roots, &roots),
            Some(CompareMethod::FullContents),
        );
        let options = format!(" options=\"{:016x}\"", basis.options);
        assert_eq!(xml.matches(&*options).count(), 2, "{xml}");
        assert_eq!(xml.matches(" origin=\"scan\"").count(), 2, "{xml}");
        assert_eq!(xml.matches(" complete=\"true\"").count(), 2, "{xml}");
        // A zero the verdict gives, with nothing measured, says so.
        let mut unmeasured = item("same.txt").clone();
        unmeasured.change_stats = None;
        let xml = report::generate_with_statistics(
            &[&unmeasured],
            &roots,
            ReportFormat::Xml,
            "",
            &Redact::new(false, &roots, &roots),
            Some(CompareMethod::FullContents),
        );
        assert!(
            xml.contains(" origin=\"verdict\" complete=\"true\">"),
            "{xml}"
        );
        assert!(!xml.contains(" options="), "{xml}");
    }

    #[test]
    fn line_statistics_hold_their_invariants_for_any_edit() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let opts = DiffOptions::default();
        let mut symmetric = 0;
        for case in 0..500 {
            let a = rng.lines();
            let b = if case % 3 == 0 {
                rng.lines()
            } else {
                rng.edit(&a)
            };
            let forward = compute(&[&a, &b], &opts);
            let Some(m) = ChangeStats::from_diff(&forward, Unit::Lines) else {
                panic!("case {case}: {a:?} → {b:?} has no metric");
            };
            let d = m.breakdown.unwrap();
            assert!(m.changed <= m.total, "case {case}: {m:?}");
            assert_eq!(d.modified + d.added + d.removed, m.changed, "case {case}");
            assert_eq!(
                d.unchanged + d.modified + d.added + d.removed + d.ignored,
                m.total,
                "case {case}: every row is counted once"
            );
            assert_eq!(m.changed == 0, a == b, "case {case}: {a:?} → {b:?}");
            assert!(m.blocks.unwrap() <= m.changed, "case {case}");
            assert!((0.0..=1.0).contains(&m.fraction()), "case {case}");
            // Every line of each side is in exactly one row.
            assert_eq!(d.ignored, 0, "case {case}: nothing is ignored by default");
            assert_eq!(
                d.unchanged + d.modified + d.removed,
                a.len() as u64,
                "case {case}"
            );
            assert_eq!(
                d.unchanged + d.modified + d.added,
                b.len() as u64,
                "case {case}"
            );
            // Swapping the sides swaps what was added and removed and keeps how much
            // changed, where both directions pair the lines alike: with equal matches the
            // engine may pick another alignment of the same quality.
            let back = ChangeStats::from_diff(&compute(&[&b, &a], &opts), Unit::Lines).unwrap();
            let r = back.breakdown.unwrap();
            assert_eq!(
                r.unchanged + r.modified + r.added,
                a.len() as u64,
                "case {case}"
            );
            if (r.unchanged, r.modified) == (d.unchanged, d.modified) {
                symmetric += 1;
                assert_eq!(back.changed, m.changed, "case {case}: {a:?} ⇄ {b:?}");
                assert_eq!(back.total, m.total, "case {case}");
                assert_eq!((r.added, r.removed), (d.removed, d.added), "case {case}");
                assert_eq!(back.cmp_ratio(m), Ordering::Equal, "case {case}");
            }
        }
        assert!(
            symmetric > 250,
            "only {symmetric} of 500 cases align alike both ways"
        );
    }

    #[test]
    fn byte_statistics_hold_their_invariants_for_any_input() {
        let mut rng = Rng(0x2545_f491_4f6c_dd1d);
        for case in 0..500 {
            let (a, b) = (rng.bytes(), rng.bytes());
            let m = ChangeStats::from_bytes(&a, &b);
            assert!(m.changed <= m.total, "case {case}: {m:?}");
            assert_eq!(m.total, a.len().max(b.len()) as u64, "case {case}");
            assert_eq!(m.changed == 0, a == b, "case {case}");
            assert!(m.blocks.unwrap() <= m.changed, "case {case}");
            assert_eq!(ChangeStats::from_bytes(&b, &a), m, "case {case}: symmetric");
        }
    }

    #[test]
    fn ratio_order_is_exact_total_and_consistent() {
        let mut rng = Rng(0xdead_beef_cafe_f00d);
        let metric = |changed, total| ChangeStats {
            unit: Unit::Lines,
            changed,
            total,
            blocks: None,
            breakdown: None,
        };
        // Floating point would call these equal.
        let third = metric(1, 3);
        let near = metric(333_333_333_333_333_333, 1_000_000_000_000_000_000);
        assert_eq!(third.cmp_ratio(near), Ordering::Greater);
        assert_eq!(
            metric(u64::MAX, u64::MAX).cmp_ratio(metric(1, 1)),
            Ordering::Equal
        );
        for _ in 0..1000 {
            let total = |rng: &mut Rng| 1 + rng.next(1000);
            let (ta, tb, tc) = (total(&mut rng), total(&mut rng), total(&mut rng));
            let (a, b, c) = (
                metric(rng.next(ta + 1), ta),
                metric(rng.next(tb + 1), tb),
                metric(rng.next(tc + 1), tc),
            );
            assert_eq!(a.cmp_ratio(b), b.cmp_ratio(a).reverse());
            if a.cmp_ratio(b) != Ordering::Greater && b.cmp_ratio(c) != Ordering::Greater {
                assert_ne!(a.cmp_ratio(c), Ordering::Greater, "{a:?} {b:?} {c:?}");
            }
        }
    }

    #[test]
    fn scanner_collects_only_when_enabled_and_never_upgrades_metadata_modes() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::{CmpStatus, CompareMethod, FolderOptions, Progress, Scanner};
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("left"), dir.path().join("right")];
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        std::fs::write(roots[0].join("a.txt"), "same\nold\n").unwrap();
        std::fs::write(roots[1].join("a.txt"), "same\nnew\n").unwrap();
        for (method, enabled) in [
            (CompareMethod::FullContents, true),
            (CompareMethod::FullContents, false),
            (CompareMethod::QuickContents, true),
            (CompareMethod::Size, true),
        ] {
            let mut progress = Progress::live();
            progress.statistics = enabled;
            let items = Scanner {
                roots: &roots,
                progress: &progress,
                filter: &FileFilter::default(),
                fopts: &FolderOptions {
                    method,
                    ..Default::default()
                },
                dopts: &DiffOptions::default(),
            }
            .run();
            assert_eq!(items.len(), 1);
            let item = &items[0];
            if method == CompareMethod::FullContents && enabled {
                let metric = item.statistics().unwrap().two_way().unwrap();
                assert_eq!(
                    (metric.changed, metric.total, metric.blocks),
                    (1, 2, Some(1))
                );
                let updates = progress.take_updates();
                assert_eq!(updates.results[0].change_stats, item.change_stats);
            } else {
                assert!(item.change_stats.is_none());
            }
            assert_eq!(
                item.status,
                if method == CompareMethod::Size {
                    CmpStatus::Identical
                } else {
                    CmpStatus::Different
                }
            );
        }
    }

    #[test]
    fn on_demand_statistics_respect_policy_budget_and_snapshot() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::{
            calculate_statistics, CompareMethod, FolderOptions, Progress, Scanner,
            StatisticsFailure,
        };
        use std::sync::atomic::AtomicBool;
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("left"), dir.path().join("right")];
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        std::fs::write(roots[0].join("a.txt"), "same\nold\n").unwrap();
        std::fs::write(roots[1].join("a.txt"), "same\nnew\n").unwrap();
        let dopts = DiffOptions::default();
        let stop = AtomicBool::new(false);
        for method in [
            CompareMethod::FullContents,
            CompareMethod::QuickContents,
            CompareMethod::Size,
        ] {
            let fopts = FolderOptions {
                method,
                ..Default::default()
            };
            let items = Scanner {
                roots: &roots,
                filter: &FileFilter::default(),
                fopts: &fopts,
                dopts: &dopts,
                progress: &Progress::default(),
            }
            .run();
            let item = &items[0];
            assert!(item.change_stats.is_none());
            let automatic = calculate_statistics(&roots, item, &fopts, &dopts, false, &stop);
            let manual = calculate_statistics(&roots, item, &fopts, &dopts, true, &stop);
            match method {
                CompareMethod::FullContents => {
                    assert_eq!(automatic.unwrap().two_way().unwrap().percent(), "50%");
                    assert_eq!(manual.unwrap().two_way().unwrap().unit, Unit::Lines);
                }
                CompareMethod::QuickContents => {
                    assert!(automatic.is_err());
                    assert_eq!(manual.unwrap().two_way().unwrap().unit, Unit::Bytes);
                }
                _ => assert!(manual.is_err()),
            }
        }
        let fopts = FolderOptions::default();
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &fopts,
            dopts: &dopts,
            progress: &Progress::default(),
        }
        .run();
        let canceled = AtomicBool::new(true);
        assert_eq!(
            calculate_statistics(&roots, &items[0], &fopts, &dopts, true, &canceled),
            Err(StatisticsFailure::Canceled)
        );
        std::fs::write(roots[1].join("a.txt"), "longer new\n").unwrap();
        assert_eq!(
            calculate_statistics(&roots, &items[0], &fopts, &dopts, true, &stop),
            Err(StatisticsFailure::Stale)
        );
    }

    #[test]
    fn long_source_files_are_measured_and_limits_are_named() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::{
            calculate_statistics, statistics_failure_text, statistics_limits, CompareMethod,
            FolderOptions, Progress, Scanner, StatisticsFailure,
        };
        use crate::i18n::tr;
        use std::sync::atomic::AtomicBool;
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("left"), dir.path().join("right")];
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        // A 6,000-line module with an edited and an added function: once over the old limit.
        let module = |edited: bool| {
            let mut text = String::new();
            for i in 0..6000 {
                if edited && i == 3000 {
                    text.push_str("def added():\n    return 1\n");
                }
                let value = if edited && i % 1000 == 7 { i + 1 } else { i };
                text.push_str(&format!("value_{i} = compute({value})\n"));
            }
            text
        };
        std::fs::write(roots[0].join("tools.py"), module(false)).unwrap();
        std::fs::write(roots[1].join("tools.py"), module(true)).unwrap();
        // Past the line limit, within the byte limit: short lines.
        let short = |c: char| format!("{c}\n").repeat(60_000);
        std::fs::write(roots[0].join("short.txt"), short('a')).unwrap();
        std::fs::write(roots[1].join("short.txt"), short('b')).unwrap();
        let fopts = FolderOptions::default();
        let dopts = DiffOptions::default();
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &fopts,
            dopts: &dopts,
            progress: &Progress::default(),
        }
        .run();
        let item = |name: &str| items.iter().find(|it| it.name == name).unwrap();
        let stop = AtomicBool::new(false);
        let tools = item("tools.py");
        for manual in [false, true] {
            let metric = calculate_statistics(&roots, tools, &fopts, &dopts, manual, &stop)
                .unwrap()
                .two_way()
                .unwrap();
            let b = metric.breakdown.unwrap();
            assert_eq!(
                (metric.unit, b.modified, b.added),
                (Unit::Lines, 6, 2),
                "{metric:?}"
            );
            assert_eq!(metric.total, 6002);
        }
        let short = item("short.txt");
        assert_eq!(
            calculate_statistics(&roots, short, &fopts, &dopts, true, &stop),
            Err(StatisticsFailure::Limit)
        );
        let limits = statistics_limits(short, 2, CompareMethod::FullContents, true).unwrap();
        assert_eq!((limits.bytes, limits.lines), (1024 * 1024, Some(50_000)));
        let text = statistics_failure_text(
            StatisticsFailure::Limit,
            short,
            2,
            CompareMethod::FullContents,
        );
        assert!(text.contains("50000") && text.contains("1.0 MB"), "{text}");
        let slow = statistics_failure_text(
            StatisticsFailure::Slow,
            short,
            2,
            CompareMethod::FullContents,
        );
        assert!(slow.contains('2'), "{slow}");
        assert_eq!(
            statistics_failure_text(
                StatisticsFailure::Unsupported,
                short,
                2,
                CompareMethod::FullContents
            ),
            tr("folder.stats_unsupported")
        );
        // Bytes only where the file is measured in bytes.
        let mut binary = short.clone();
        binary.binary = true;
        let limits = statistics_limits(&binary, 2, CompareMethod::FullContents, true).unwrap();
        assert_eq!((limits.bytes, limits.lines), (16 * 1024 * 1024, None));
        let mut image = short.clone();
        image.name = "photo.png".into();
        image.binary = true;
        let limits = statistics_limits(&image, 2, CompareMethod::FullContents, true).unwrap();
        assert_eq!((limits.lines, limits.image_side), (None, Some(2048)));
        assert!(statistics_limits(short, 2, CompareMethod::Size, true).is_none());
    }

    #[test]
    #[cfg(unix)]
    fn unreadable_files_fail_as_unreadable_and_metadata_methods_read_nothing() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::{
            calculate_statistics, CompareMethod, FolderOptions, Progress, Scanner,
            StatisticsFailure,
        };
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::AtomicBool;
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("left"), dir.path().join("right")];
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        std::fs::write(roots[0].join("a.txt"), "same\nold\n").unwrap();
        std::fs::write(roots[1].join("a.txt"), "same\nnew!\n").unwrap();
        let dopts = DiffOptions::default();
        let stop = AtomicBool::new(false);
        let scan = |method| {
            let fopts = FolderOptions {
                method,
                ..Default::default()
            };
            let items = Scanner {
                roots: &roots,
                filter: &FileFilter::default(),
                fopts: &fopts,
                dopts: &dopts,
                progress: &Progress::default(),
            }
            .run();
            (fopts, items)
        };
        let locked = roots[1].join("a.txt");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Running as root reads it anyway: nothing to check then.
        if std::fs::read(&locked).is_err() {
            let (full, items) = scan(CompareMethod::FullContents);
            assert_eq!(items[0].status, crate::core::folder::CmpStatus::Error);
            assert!(calculate_statistics(&roots, &items[0], &full, &dopts, true, &stop).is_err());
            // A metadata comparison is never upgraded to a read, so an unreadable file
            // cannot fail it as one.
            let (size, by_size) = scan(CompareMethod::Size);
            assert_eq!(by_size[0].status, crate::core::folder::CmpStatus::Different);
            assert_eq!(
                calculate_statistics(&roots, &by_size[0], &size, &dopts, true, &stop),
                Err(StatisticsFailure::Limit)
            );
        }
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
    }

    #[test]
    fn image_statistics_measure_pixels_not_encoded_bytes() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::{calculate_statistics, FolderOptions, Progress, Scanner};
        use std::sync::atomic::AtomicBool;
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("left"), dir.path().join("right")];
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        let a = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, 255]));
        let mut b = a.clone();
        b.put_pixel(1, 1, image::Rgba([255, 0, 0, 255]));
        a.save(roots[0].join("a.png")).unwrap();
        b.save(roots[1].join("a.png")).unwrap();
        let fopts = FolderOptions::default();
        let dopts = DiffOptions::default();
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &fopts,
            dopts: &dopts,
            progress: &Progress::default(),
        }
        .run();
        let stop = AtomicBool::new(false);
        let auto = calculate_statistics(&roots, &items[0], &fopts, &dopts, false, &stop).unwrap();
        assert_eq!(auto.two_way().unwrap().unit, Unit::Pixels);
        let metric = calculate_statistics(&roots, &items[0], &fopts, &dopts, true, &stop)
            .unwrap()
            .two_way()
            .unwrap();
        assert_eq!(
            (metric.unit, metric.changed, metric.total, metric.percent()),
            (Unit::Pixels, 1, 4, "25%".into())
        );
    }

    /// Every kind of picture that opens as one has a figure in pixels, also a TGA, whose first
    /// bytes do not say what it is.
    #[test]
    fn image_statistics_are_there_for_every_picture_format() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::{calculate_statistics, CmpStatus, FolderOptions, Progress};
        use crate::core::folder::{DirItem, Scanner};
        use crate::core::text::{extension, is_image_path, IMAGE_EXTS};
        use std::sync::atomic::AtomicBool;
        let samples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
        let roots = ["left", "right"].map(|side| samples.join(side));
        let fopts = FolderOptions::default();
        let dopts = DiffOptions::default();
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &fopts,
            dopts: &dopts,
            progress: &Progress::default(),
        }
        .run();
        let stop = AtomicBool::new(false);
        let measure = |it: &DirItem| {
            let m = calculate_statistics(&roots, it, &fopts, &dopts, false, &stop)
                .unwrap_or_else(|e| panic!("{}: {e:?}", it.rel_path()));
            let m = m.two_way().unwrap();
            assert_eq!(m.unit, Unit::Pixels, "{}", it.rel_path());
            (m.changed, m.total)
        };
        let mut seen = std::collections::BTreeMap::new();
        for it in &items {
            let path = std::path::Path::new(&it.name);
            if it.status == CmpStatus::Different && !it.is_dir && is_image_path(path) {
                seen.insert(it.name.clone(), measure(it));
            }
        }
        for ext in IMAGE_EXTS {
            // Other spellings of `jpg` and `tif`, and the common name of the other three.
            if !["jpeg", "tiff", "pnm"].contains(ext) {
                let found = seen.keys().any(|n| extension(n.as_ref()) == *ext);
                assert!(found, "no sample with a figure for .{ext}: {seen:?}");
            }
        }
        // One picture, kept without loss in each of these.
        for name in ["gauge.tga", "gauge.tif", "gauge.webp"] {
            assert_eq!(seen[name], seen["gauge.bmp"], "{name}");
        }
    }

    #[test]
    fn image_statistics_count_what_only_one_image_has_on_the_shared_canvas() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::{calculate_statistics, FolderOptions, Progress, Scanner};
        use std::sync::atomic::AtomicBool;
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("left"), dir.path().join("right")];
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        let black = image::Rgba([0, 0, 0, 255]);
        // Same 2 × 2 at the top left; the right one is a column wider.
        image::RgbaImage::from_pixel(2, 2, black)
            .save(roots[0].join("a.png"))
            .unwrap();
        image::RgbaImage::from_pixel(3, 2, black)
            .save(roots[1].join("a.png"))
            .unwrap();
        // 3 × 1 against 1 × 3: the canvas corner neither image has is unchanged.
        image::RgbaImage::from_pixel(3, 1, black)
            .save(roots[0].join("b.png"))
            .unwrap();
        image::RgbaImage::from_pixel(1, 3, black)
            .save(roots[1].join("b.png"))
            .unwrap();
        // One step of a channel is a change: the threshold is zero.
        image::RgbaImage::from_pixel(2, 1, black)
            .save(roots[0].join("c.png"))
            .unwrap();
        let mut faint = image::RgbaImage::from_pixel(2, 1, black);
        faint.put_pixel(0, 0, image::Rgba([1, 0, 0, 255]));
        faint.save(roots[1].join("c.png")).unwrap();
        let fopts = FolderOptions::default();
        let dopts = DiffOptions::default();
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &fopts,
            dopts: &dopts,
            progress: &Progress::default(),
        }
        .run();
        let stop = AtomicBool::new(false);
        let measure = |name: &str| {
            let it = items.iter().find(|it| it.name == name).unwrap();
            let m = calculate_statistics(&roots, it, &fopts, &dopts, true, &stop)
                .unwrap()
                .two_way()
                .unwrap();
            (m.unit, m.changed, m.total)
        };
        assert_eq!(measure("a.png"), (Unit::Pixels, 2, 6));
        assert_eq!(measure("b.png"), (Unit::Pixels, 4, 9));
        assert_eq!(measure("c.png"), (Unit::Pixels, 1, 2));
    }

    #[cfg(unix)]
    #[test]
    fn extracted_text_is_measured_by_the_scan_and_a_failed_extractor_measures_nothing() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::CmpStatus;
        use crate::core::folder::{
            calculate_statistics, FolderOptions, Progress, Scanner, StatisticsFailure,
        };
        use crate::core::unpacker::Unpacker;
        use std::sync::atomic::AtomicBool;
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("left"), dir.path().join("right")];
        for (root, text) in roots.iter().zip(["same\nold\n", "same\nnew\n"]) {
            std::fs::create_dir(root).unwrap();
            std::fs::write(root.join("a.conv"), text).unwrap();
        }
        let fopts = FolderOptions::default();
        let stop = AtomicBool::new(false);
        let scan = |command: &str| {
            let dopts = DiffOptions {
                unpackers: vec![Unpacker {
                    enabled: true,
                    pattern: "*.conv".into(),
                    command: command.into(),
                }],
                ..DiffOptions::default()
            };
            let mut progress = Progress::default();
            progress.statistics = true;
            let items = Scanner {
                roots: &roots,
                filter: &FileFilter::default(),
                fopts: &fopts,
                dopts: &dopts,
                progress: &progress,
            }
            .run();
            let item = items.into_iter().find(|it| it.name == "a.conv").unwrap();
            (item, dopts)
        };
        let (converted, dopts) = scan("cat ${file}");
        assert_eq!(converted.status, CmpStatus::Different);
        let m = converted.statistics().unwrap().two_way().unwrap();
        assert_eq!((m.unit, m.changed, m.total), (Unit::ExtractedLines, 1, 2));
        // An explicit request does not run the extractor again: it says so.
        assert_eq!(
            calculate_statistics(&roots, &converted, &fopts, &dopts, true, &stop).err(),
            Some(StatisticsFailure::Unsupported)
        );
        let (failed, dopts) = scan("false ${file}");
        assert!(failed.change_stats.is_none(), "{:?}", failed.status);
        assert!(calculate_statistics(&roots, &failed, &fopts, &dopts, true, &stop).is_err());
    }

    #[test]
    fn statistics_measure_a_file_as_its_file_tab_compares_it() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::{calculate_statistics, FolderOptions, Progress, Scanner};
        use crate::core::text::{detect_kind, FileKind};
        use std::sync::atomic::AtomicBool;
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("left"), dir.path().join("right")];
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        // The same PNG pair, named as an image and as a data file.
        let a = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, 255]));
        let mut b = a.clone();
        b.put_pixel(1, 1, image::Rgba([255, 0, 0, 255]));
        for (root, img) in roots.iter().zip([&a, &b]) {
            img.save(root.join("pic.png")).unwrap();
            std::fs::copy(root.join("pic.png"), root.join("pic.dat")).unwrap();
        }
        let fopts = FolderOptions::default();
        let dopts = DiffOptions::default();
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &fopts,
            dopts: &dopts,
            progress: &Progress::default(),
        }
        .run();
        let stop = AtomicBool::new(false);
        let unit = |name: &str| {
            let it = items.iter().find(|it| it.name == name).unwrap();
            calculate_statistics(&roots, it, &fopts, &dopts, true, &stop)
                .unwrap()
                .two_way()
                .unwrap()
                .unit
        };
        let kind = |name: &str| detect_kind(&roots[0].join(name));
        assert_eq!(
            (kind("pic.png"), unit("pic.png")),
            (FileKind::Image, Unit::Pixels)
        );
        assert_eq!(
            (kind("pic.dat"), unit("pic.dat")),
            (FileKind::Binary, Unit::Bytes)
        );
    }

    #[test]
    fn folder_statistics_reuse_requires_verified_scan_bytes_and_native_options() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::{CompareMethod, FolderOptions, Progress, Scanner};
        use crate::core::html_report;
        use crate::core::report;
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("left"), dir.path().join("right")];
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        std::fs::write(roots[0].join("a.txt"), "same\nold\n").unwrap();
        std::fs::write(roots[1].join("a.txt"), "same\nnew\n").unwrap();
        let opts = DiffOptions::default();
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &FolderOptions::default(),
            dopts: &opts,
            progress: &Progress::default(),
        }
        .run();
        let item = &items[0];
        assert!(item.change_stats.is_none());
        assert!(verified_plain_docs(item, &roots, &opts).is_some());
        let (_, reused) = html_report::file_diffs_with_statistics(item, &roots, &opts, true);
        let reused = reused.unwrap();
        assert_eq!(reused.two_way().unwrap().percent(), "50%");
        let expected = crate::core::folder::calculate_statistics(
            &roots,
            item,
            &FolderOptions::default(),
            &opts,
            false,
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(reused, expected);
        assert!(report_summary_with_reused(item, CompareMethod::Size, 2, Some(&reused)).is_none());
        let refs = vec![item];
        let info = report::FolderReportInfo {
            method: Some(CompareMethod::FullContents),
            change_statistics: true,
            reuse_statistics: true,
            ..Default::default()
        };
        let html = report::folder_html(&refs, &roots, &roots, None, "", &info);
        assert!(!html.contains("50% (1/2"), "summary must not read files");
        let html = report::folder_html_with_diffs(&refs, &roots, &roots, &opts, "", &info);
        assert!(
            html.contains("50% (1/2"),
            "detailed report reuses its exact alignment"
        );
        let slides = report::folder_slideshow(&refs, &roots, &roots, &opts, "", &info);
        assert!(
            slides.contains("50% (1/2"),
            "slideshow index reuses the alignment"
        );
        let mut missing_hash = item.clone();
        missing_hash.byte_sha256 =
            crate::core::folder::Digests::new([None, item.byte_sha256.get(1), None]);
        assert!(verified_plain_docs(&missing_hash, &roots, &opts).is_none());
        let mut pretty = opts.clone();
        pretty.prettify = true;
        assert!(verified_plain_docs(item, &roots, &pretty).is_none());
        // Preserve the original length, but change the actual bytes. It cannot be reused.
        std::fs::write(roots[1].join("a.txt"), "same\nbad\n").unwrap();
        assert!(verified_plain_docs(item, &roots, &opts).is_none());
        let new_items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &FolderOptions::default(),
            dopts: &opts,
            progress: &Progress::default(),
        }
        .run();
        let mut forged_stamp = new_items[0].clone();
        forged_stamp.byte_sha256 = item.byte_sha256.clone();
        assert!(
            verified_plain_docs(&forged_stamp, &roots, &opts).is_none(),
            "fresh timestamps cannot replace the original digest"
        );
        let (_, stale) = html_report::file_diffs_with_statistics(item, &roots, &opts, true);
        assert!(stale.is_none());
    }

    #[test]
    fn report_statistics_are_optional_and_preserve_unknowns() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::{CompareMethod, FolderOptions, Progress, Scanner};
        use crate::core::html_report::Redact;
        use crate::core::report::{self, ReportFormat};
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("left"), dir.path().join("right")];
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        std::fs::write(roots[0].join("a.txt"), "same\nold\n").unwrap();
        std::fs::write(roots[1].join("a.txt"), "same\nnew\n").unwrap();
        std::fs::write(roots[0].join("only.txt"), "").unwrap();
        let mut progress = Progress::default();
        progress.statistics = true;
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &FolderOptions::default(),
            dopts: &DiffOptions::default(),
            progress: &progress,
        }
        .run();
        let refs: Vec<_> = items.iter().collect();
        let redact = Redact::new(false, &roots, &roots);
        let original = report::generate(&refs, &roots, ReportFormat::Xml, "", &redact);
        assert!(!original.contains("<change-statistics"));
        let xml = report::generate_with_statistics(
            &refs,
            &roots,
            ReportFormat::Xml,
            "",
            &redact,
            Some(CompareMethod::FullContents),
        );
        assert_eq!(xml.matches("<change-statistics ").count(), 1);
        assert!(xml.contains("changed=\"1\" total=\"2\" blocks=\"1\""));
        assert!(xml.contains(
            "<change-statistics-summary method=\"method.full\" changed-files=\"1\" measured=\"1\" unavailable=\"0\"/>"
        ));
        assert!(xml.contains("unchanged=\"1\" modified=\"1\" added=\"0\" removed=\"0\""));
        let csv = report::generate_with_statistics(
            &refs,
            &roots,
            ReportFormat::Csv,
            "",
            &redact,
            Some(CompareMethod::FullContents),
        );
        assert!(csv.contains("50% (1/2"));
        let text = report::generate_with_statistics(
            &refs,
            &roots,
            ReportFormat::Text,
            "",
            &redact,
            Some(CompareMethod::FullContents),
        );
        assert!(text.contains("50% (1/2"));
        assert!(text.contains(&report_counts_label((1, 1))), "{text}");
        let html = report::folder_html(
            &refs,
            &roots,
            &roots,
            None,
            "",
            &report::FolderReportInfo {
                method: Some(CompareMethod::FullContents),
                change_statistics: true,
                ..Default::default()
            },
        );
        assert!(html.contains("50% (1/2"));
        assert!(html.contains(crate::i18n::tr("report.stats_measured")));
        assert!(html.contains(">1/1<"), "the card's value");

        // A changed file not yet measured is counted as unavailable, never as unchanged.
        let mut unmeasured = items.clone();
        for it in &mut unmeasured {
            it.change_stats = None;
        }
        let refs: Vec<_> = unmeasured.iter().collect();
        assert_eq!(
            report_counts(&refs, CompareMethod::FullContents, 2, |_| false),
            (1, 0)
        );
        let xml = report::generate_with_statistics(
            &refs,
            &roots,
            ReportFormat::Xml,
            "",
            &redact,
            Some(CompareMethod::FullContents),
        );
        assert!(xml.contains("changed-files=\"1\" measured=\"0\" unavailable=\"1\""));
        assert_eq!(
            report_counts(&refs, CompareMethod::FullContents, 2, |it| it.name
                == "a.txt"),
            (1, 1)
        );
    }

    #[test]
    fn three_way_cases_tell_identical_independent_and_conflicting_edits_apart() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::{calculate_statistics, FolderOptions, Progress, Scanner};
        use std::sync::atomic::AtomicBool;
        let dir = tempfile::tempdir().unwrap();
        let roots = [
            dir.path().join("left"),
            dir.path().join("base"),
            dir.path().join("right"),
        ];
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        let base = "1\n2\n3\n4\n5\n6\n7\n8\n";
        let files: [(&str, [Option<&str>; 3]); 4] = [
            // Both sides made the same change.
            (
                "same.txt",
                [
                    Some("1\nX\n3\n4\n5\n6\n7\n8\n"),
                    Some(base),
                    Some("1\nX\n3\n4\n5\n6\n7\n8\n"),
                ],
            ),
            // Each side changed a different place.
            (
                "apart.txt",
                [
                    Some("L\n2\n3\n4\n5\n6\n7\n8\n"),
                    Some(base),
                    Some("1\n2\n3\n4\n5\n6\n7\nR\n"),
                ],
            ),
            // Both sides changed the same place differently.
            (
                "clash.txt",
                [
                    Some("1\n2\n3\nL\n5\n6\n7\n8\n"),
                    Some(base),
                    Some("1\n2\n3\nR\n5\n6\n7\n8\n"),
                ],
            ),
            // Added on both sides: no Base to measure from.
            ("added.txt", [Some("new\n"), None, Some("other\n")]),
        ];
        for (name, sides) in files {
            for (root, text) in roots.iter().zip(sides) {
                if let Some(text) = text {
                    std::fs::write(root.join(name), text).unwrap();
                }
            }
        }
        let fopts = FolderOptions::default();
        let dopts = DiffOptions::default();
        let mut progress = Progress::default();
        progress.statistics = true;
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &fopts,
            dopts: &dopts,
            progress: &progress,
        }
        .run();
        let stop = AtomicBool::new(false);
        let three = |name: &str| {
            let it = items.iter().find(|it| it.name == name).unwrap();
            // The scan's summary and an explicit calculation agree.
            let calculated = calculate_statistics(&roots, it, &fopts, &dopts, true, &stop).ok();
            assert_eq!(it.statistics().cloned(), calculated, "{name}");
            match calculated {
                Some(FileStatistics::ThreeWay(t)) => Some((
                    t.left.map(|m| (m.changed, m.total)),
                    t.right.map(|m| (m.changed, m.total)),
                    t.conflicts,
                )),
                _ => None,
            }
        };
        let one = Some((1, 8));
        assert_eq!(three("same.txt"), Some((one, one, Some(0))));
        assert_eq!(three("apart.txt"), Some((one, one, Some(0))));
        assert_eq!(three("clash.txt"), Some((one, one, Some(1))));
        assert_eq!(three("added.txt"), None);
    }

    #[test]
    fn three_way_scan_measures_each_side_and_real_conflicts() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::{FolderOptions, Progress, Scanner};
        let dir = tempfile::tempdir().unwrap();
        let roots = [
            dir.path().join("left"),
            dir.path().join("base"),
            dir.path().join("right"),
        ];
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        for (root, content) in roots
            .iter()
            .zip(["left\nkeep\n", "base\nkeep\n", "right\nkeep\n"])
        {
            std::fs::write(root.join("a.txt"), content).unwrap();
        }
        for (root, content) in roots
            .iter()
            .zip(["left\nkeep\n", "base\nkeep\n", "base\nkeep\n"])
        {
            std::fs::write(root.join("b.txt"), content).unwrap();
        }
        let mut progress = Progress::default();
        progress.statistics = true;
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &FolderOptions::default(),
            dopts: &DiffOptions::default(),
            progress: &progress,
        }
        .run();
        let metric = |name: &str| {
            items
                .iter()
                .find(|it| it.name == name)
                .unwrap()
                .statistics()
                .unwrap()
        };
        let FileStatistics::ThreeWay(t) = metric("a.txt") else {
            panic!()
        };
        let ThreeWayStats {
            left,
            right,
            conflicts,
        } = **t;
        assert_eq!(
            (left.unwrap().percent(), right.unwrap().percent(), conflicts),
            ("50%".into(), "50%".into(), Some(1))
        );
        let FileStatistics::ThreeWay(t) = metric("b.txt") else {
            panic!()
        };
        let ThreeWayStats {
            left,
            right,
            conflicts,
        } = **t;
        assert_eq!(
            (left.unwrap().percent(), right.unwrap().percent(), conflicts),
            ("50%".into(), "0%".into(), Some(0))
        );
    }

    #[test]
    fn three_way_deletion_measures_the_remaining_base_pair() {
        use crate::core::filter::FileFilter;
        use crate::core::folder::{
            calculate_statistics, statistics_candidate, CmpStatus, FolderOptions, Progress, Scanner,
        };
        use std::sync::atomic::AtomicBool;
        let dir = tempfile::tempdir().unwrap();
        let roots = [
            dir.path().join("left"),
            dir.path().join("base"),
            dir.path().join("right"),
        ];
        for root in &roots {
            std::fs::create_dir(root).unwrap();
        }
        std::fs::write(roots[0].join("a.txt"), "left\nkeep\n").unwrap();
        std::fs::write(roots[1].join("a.txt"), "base\nkeep\n").unwrap();
        let (fopts, dopts) = (FolderOptions::default(), DiffOptions::default());
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &fopts,
            dopts: &dopts,
            progress: &Progress::default(),
        }
        .run();
        let item = &items[0];
        assert_eq!(item.status, CmpStatus::Unique);
        assert!(statistics_candidate(item, 3, fopts.method, false));
        let stop = AtomicBool::new(false);
        let FileStatistics::ThreeWay(t) =
            calculate_statistics(&roots, item, &fopts, &dopts, false, &stop).unwrap()
        else {
            panic!()
        };
        let ThreeWayStats {
            left,
            right,
            conflicts,
        } = *t;
        assert_eq!(left.unwrap().percent(), "50%");
        assert!(right.is_none() && conflicts.is_none());
        // Reports carry the measured pair of a deletion too.
        let mut measured = item.clone();
        measured.change_stats = Some(Measured::test(
            calculate_statistics(&roots, item, &fopts, &dopts, false, &stop).unwrap(),
        ));
        assert!(report_summary(&measured, fopts.method, 3).is_some_and(|text| text.contains("50%")));
        // A folder of the same name on the deleted side is another row, not a change.
        std::fs::create_dir(roots[2].join("a.txt")).unwrap();
        assert!(calculate_statistics(&roots, item, &fopts, &dopts, false, &stop).is_ok());
        std::fs::remove_dir(roots[2].join("a.txt")).unwrap();
        // The surviving copy unchanged: an exact zero, not unavailable.
        std::fs::write(roots[0].join("a.txt"), "base\nkeep\n").unwrap();
        let items = Scanner {
            roots: &roots,
            filter: &FileFilter::default(),
            fopts: &fopts,
            dopts: &dopts,
            progress: &Progress::default(),
        }
        .run();
        let FileStatistics::ThreeWay(t) =
            calculate_statistics(&roots, &items[0], &fopts, &dopts, false, &stop).unwrap()
        else {
            panic!()
        };
        let left = t.left;
        // In lines, so a folder total stays exact rather than size-weighted.
        assert_eq!(
            left.map(|m| (m.unit, m.changed, m.total)),
            Some((Unit::Lines, 0, 2))
        );
        // The missing side appearing since the scan makes the listing stale.
        std::fs::write(roots[2].join("a.txt"), "new\n").unwrap();
        assert_eq!(
            calculate_statistics(&roots, item, &fopts, &dopts, false, &stop),
            Err(crate::core::folder::StatisticsFailure::Stale)
        );
    }

    #[test]
    fn ignored_changes_are_not_counted() {
        let a = vec!["same".into(), "word".into()];
        let b = vec!["same".into(), "WORD".into()];
        let opts = DiffOptions {
            ignore_case: true,
            ..Default::default()
        };
        let s = ChangeStats::from_diff(&compute(&[&a, &b], &opts), Unit::Lines).unwrap();
        assert_eq!((s.changed, s.total, s.blocks), (0, 2, Some(0)));
        // Normalized equal rows need not carry an explicit ignored block.
        let b = s.breakdown.unwrap();
        assert_eq!(b.unchanged + b.ignored, 2);
    }

    #[test]
    fn alignment_and_blocks_are_independent() {
        let a = vec!["same".into(), "old".into(), "end".into()];
        let b = vec!["same".into(), "new".into(), "extra".into(), "end".into()];
        let s = ChangeStats::from_diff(&compute(&[&a, &b], &DiffOptions::default()), Unit::Lines)
            .unwrap();
        assert_eq!((s.changed, s.total, s.blocks), (2, 4, Some(1)));
        assert_eq!(s.percent(), "50%");
        assert_eq!(s.breakdown.unwrap().added, 1);
    }

    #[test]
    fn empty_and_small_nonzero_ratios() {
        let mut s = ChangeStats::from_bytes(&[], &[]);
        assert_eq!(s.percent(), "0%");
        s.total = u64::MAX;
        s.changed = 1;
        assert_eq!(s.percent(), "<1%");
        assert_eq!(
            s.cmp_ratio(ChangeStats::from_bytes(&[], &[1])),
            Ordering::Less
        );
    }

    #[test]
    fn fixed_offset_regions_include_tail() {
        let s = ChangeStats::from_bytes(&[1, 2, 3], &[0, 2, 4, 5]);
        assert_eq!((s.changed, s.total, s.blocks), (3, 4, Some(2)));
    }
}
