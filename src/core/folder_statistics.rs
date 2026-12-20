//! Compact, snapshot-scoped folder change metrics. Never used to decide a comparison verdict.
use super::diff::DiffResult;
use std::cmp::Ordering;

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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChangeStats {
    pub unit: Unit,
    pub changed: u64,
    pub total: u64,
    pub blocks: Option<u64>,
    pub breakdown: Option<Breakdown>,
}

/// Only changed files with supported magnitudes allocate a summary. The scan's immutable
/// row identity and effective options supply provenance; summaries never survive a rescan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileStatistics {
    TwoWay(ChangeStats),
    ThreeWay {
        left: Option<ChangeStats>,
        right: Option<ChangeStats>,
        /// Conflict blocks in the original inputs, not the editable merge result.
        conflicts: Option<u64>,
    },
}

impl FileStatistics {
    pub fn two_way(&self) -> Option<ChangeStats> {
        match self {
            Self::TwoWay(metric) => Some(*metric),
            _ => None,
        }
    }
}

/// A verified equal content comparison can establish zero without a detailed denominator.
/// Metadata comparisons cannot. Reports consume this scan snapshot without rereading inputs.
pub fn snapshot_statistics(
    item: &super::folder::DirItem,
    method: super::folder::CompareMethod,
    panes: usize,
) -> Option<FileStatistics> {
    use super::folder::{CmpStatus, CompareMethod};
    if item.is_dir || !item.exists[..panes].iter().all(|&e| e) {
        return None;
    }
    if !matches!(
        method,
        CompareMethod::FullContents | CompareMethod::QuickContents | CompareMethod::BinaryContents
    ) {
        return None;
    }
    match item.status {
        CmpStatus::Different => item.change_stats.as_deref().cloned(),
        CmpStatus::Identical => item.change_stats.as_deref().cloned().or_else(|| {
            let equal = ChangeStats::verified_equal();
            Some(if panes == 2 {
                FileStatistics::TwoWay(equal)
            } else {
                FileStatistics::ThreeWay {
                    left: Some(equal),
                    right: Some(equal),
                    conflicts: None,
                }
            })
        }),
        _ => None,
    }
}

pub fn report_summary(
    item: &super::folder::DirItem,
    method: super::folder::CompareMethod,
    panes: usize,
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
    let text = match snapshot_statistics(item, method, panes)? {
        FileStatistics::TwoWay(metric) => describe(metric),
        FileStatistics::ThreeWay {
            left,
            right,
            conflicts,
        } => {
            let mut text = format!(
                "{} → {}: {} · {} → {}: {}",
                super::report::side_name(1, 3),
                super::report::side_name(0, 3),
                left.map_or_else(|| "—".into(), describe),
                super::report::side_name(1, 3),
                super::report::side_name(2, 3),
                right.map_or_else(|| "—".into(), describe)
            );
            if let Some(n) = conflicts {
                text.push_str(&format!(" · {}: {n}", tr("folder.stats_conflicts")));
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
                let metric = item.change_stats.as_deref().unwrap().two_way().unwrap();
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
        assert_eq!(xml.matches("<change-statistics").count(), 1);
        assert!(xml.contains("changed=\"1\" total=\"2\" blocks=\"1\""));
        let csv = report::generate_with_statistics(
            &refs,
            &roots,
            ReportFormat::Csv,
            "",
            &redact,
            Some(CompareMethod::FullContents),
        );
        assert!(csv.contains("50% (1/2"));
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
                .change_stats
                .as_deref()
                .unwrap()
        };
        let FileStatistics::ThreeWay {
            left,
            right,
            conflicts,
        } = metric("a.txt")
        else {
            panic!()
        };
        assert_eq!(
            (
                left.unwrap().percent(),
                right.unwrap().percent(),
                *conflicts
            ),
            ("50%".into(), "50%".into(), Some(1))
        );
        let FileStatistics::ThreeWay {
            left,
            right,
            conflicts,
        } = metric("b.txt")
        else {
            panic!()
        };
        assert_eq!(
            (
                left.unwrap().percent(),
                right.unwrap().percent(),
                *conflicts
            ),
            ("50%".into(), "0%".into(), Some(0))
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
