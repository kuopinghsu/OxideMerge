//! Read-only summaries of durable recovery material: unfinished folder synchronizations and
//! abandoned session snapshots. Completed operations are not stored here — only work that can
//! still be recovered or inspected.

use crate::core::folder_sync::{self, Unfinished};
use crate::core::merge_journal;
use crate::core::recovery::{self, Found};
use crate::core::remote_url;
use crate::i18n::trf;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What kind of recoverable work this row describes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpKind {
    FolderSync,
    /// An automatic 3-way folder merge the program did not finish.
    FolderMerge,
    Session,
}

/// Status for filters and labels. Completed successful work is never listed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpState {
    /// Valid recovery data; undo/restore is available.
    Recoverable,
    /// A journal or snapshot that could not be read.
    Failed,
}

/// One row in Tools → Operation History.
#[derive(Clone, Debug)]
pub struct OperationSummary {
    pub kind: OpKind,
    pub state: OpState,
    /// Short label: source → destination or comparison title.
    pub title: String,
    /// Counts, saved time, or the read error.
    pub detail: String,
    /// Journal or snapshot path on disk (credentials stripped for display).
    pub location: PathBuf,
    pub location_display: String,
    /// When true, Recover/Restore may be offered.
    pub recoverable: bool,
    /// Folder sync journal, when `kind` is [`OpKind::FolderSync`] and readable.
    pub sync: Option<Unfinished>,
    /// Folder merge journal, when `kind` is [`OpKind::FolderMerge`].
    pub merge: Option<merge_journal::Unfinished>,
    /// Session snapshot path, when `kind` is [`OpKind::Session`].
    pub session_path: Option<PathBuf>,
    /// Session payload when readable (for restore without re-reading).
    pub session: Option<Found>,
}

/// Builds the current history from the settings-folder journals and recovery snapshots.
pub fn list() -> Vec<OperationSummary> {
    let mut out = Vec::new();
    if let Some(root) = folder_sync::journal_root() {
        for u in folder_sync::unfinished(&root) {
            out.push(sync_summary(u));
        }
    }
    if let Some(root) = merge_journal::root() {
        for u in merge_journal::unfinished(&root) {
            out.push(merge_summary(u));
        }
    }
    if let Some(dir) = recovery::dir() {
        let own = ""; // list every abandoned snapshot; none is "ours" in this read-only view
        for found in recovery::abandoned(&dir, own, SystemTime::now()) {
            out.push(session_summary(found));
        }
    }
    out
}

fn redact_path(path: &Path) -> String {
    let s = path.display().to_string();
    if s.contains("://") {
        remote_url::without_password(&s)
    } else {
        s
    }
}

fn sync_summary(u: Unfinished) -> OperationSummary {
    let src = redact_path(&u.roots[0]);
    let dst = redact_path(&u.roots[1]);
    let title = if u.two_way {
        format!("{src} ↔ {dst}")
    } else if u.destination == 0 {
        format!("{dst} → {src}")
    } else {
        format!("{src} → {dst}")
    };
    let detail = trf("op_history.sync_detail", &[("n", u.changes.to_string())]);
    let location = u.dir.clone();
    let location_display = redact_path(&location);
    OperationSummary {
        kind: OpKind::FolderSync,
        state: OpState::Recoverable,
        title,
        detail,
        location,
        location_display,
        recoverable: true,
        sync: Some(u),
        merge: None,
        session_path: None,
        session: None,
    }
}

fn merge_summary(u: merge_journal::Unfinished) -> OperationSummary {
    let title = u
        .roots
        .iter()
        .map(|r| redact_path(r))
        .collect::<Vec<_>>()
        .join(" → ");
    let newer = u.version > merge_journal::VERSION;
    let broken = newer || u.error.is_some();
    let detail = match &u.error {
        Some(e) => e.clone(),
        None => match u.steps {
            Some(total) => trf(
                "op_history.merge_detail_of",
                &[("n", u.changes.to_string()), ("total", total.to_string())],
            ),
            None => trf("op_history.merge_detail", &[("n", u.changes.to_string())]),
        },
    };
    // Which plan it carried out, by the start of its fingerprint.
    let detail = match u.plan.as_deref().filter(|_| u.error.is_none()) {
        Some(plan) => format!("{detail} · {}", &plan[..plan.len().min(12)]),
        None => detail,
    };
    let location = u.dir.clone();
    let location_display = redact_path(&location);
    OperationSummary {
        kind: OpKind::FolderMerge,
        state: if broken {
            OpState::Failed
        } else {
            OpState::Recoverable
        },
        title,
        detail,
        location,
        location_display,
        recoverable: !broken,
        sync: None,
        merge: Some(u),
        session_path: None,
        session: None,
    }
}

fn session_summary(found: Found) -> OperationSummary {
    let location = found.path.clone();
    let location_display = redact_path(&location);
    match &found.snapshot {
        Ok(s) => {
            let tabs: usize = s.tabs.len();
            let unsaved = s.unsaved_sides();
            let title = s
                .tabs
                .first()
                .map(|t| {
                    t.tab
                        .paths
                        .iter()
                        .map(|p| redact_path(Path::new(p)))
                        .collect::<Vec<_>>()
                        .join(" ↔ ")
                })
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "session".into());
            let more = if tabs > 1 {
                format!(" (+{} more)", tabs - 1)
            } else {
                String::new()
            };
            OperationSummary {
                kind: OpKind::Session,
                state: OpState::Recoverable,
                title: format!("{title}{more}"),
                detail: trf(
                    "op_history.session_detail",
                    &[
                        ("saved", s.saved.clone()),
                        ("tabs", tabs.to_string()),
                        ("unsaved", unsaved.to_string()),
                    ],
                ),
                location,
                location_display,
                recoverable: true,
                sync: None,
                merge: None,
                session_path: Some(found.path.clone()),
                session: Some(found),
            }
        }
        Err(e) => OperationSummary {
            kind: OpKind::Session,
            state: OpState::Failed,
            title: location
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "session".into()),
            detail: e.clone(),
            location,
            location_display,
            recoverable: false,
            sync: None,
            merge: None,
            session_path: Some(found.path.clone()),
            session: Some(found),
        },
    }
}

/// Lines describing what restoring a session would reopen, including changed sources.
pub fn session_preview(found: &Found) -> Vec<String> {
    let Ok(snapshot) = &found.snapshot else {
        return vec![found.snapshot.as_ref().err().cloned().unwrap_or_default()];
    };
    let mut lines = Vec::new();
    for (i, tab) in snapshot.tabs.iter().enumerate() {
        let name = tab
            .tab
            .paths
            .iter()
            .map(|p| redact_path(Path::new(p)))
            .collect::<Vec<_>>()
            .join(" ↔ ");
        let unsaved = tab.unsaved.iter().flatten().count();
        let changed: Vec<String> = tab
            .changed_sources()
            .into_iter()
            .zip(tab.tab.paths.iter())
            .filter(|(c, _)| *c)
            .map(|(_, p)| redact_path(Path::new(p)))
            .collect();
        let mut line = format!("{}. {name}", i + 1);
        if unsaved > 0 {
            line.push_str(&format!(" — {unsaved} unsaved"));
        }
        if !changed.is_empty() {
            line.push_str(&format!(" — changed: {}", changed.join(", ")));
        }
        lines.push(line);
    }
    if lines.is_empty() {
        lines.push("—".into());
    }
    lines
}

/// Lines describing what undoing a folder sync would reverse.
pub fn sync_preview(u: &Unfinished) -> Vec<String> {
    let src = redact_path(&u.roots[0]);
    let dst = redact_path(&u.roots[1]);
    let direction = if u.two_way {
        format!("{src} ↔ {dst}")
    } else if u.destination == 0 {
        format!("{dst} → {src}")
    } else {
        format!("{src} → {dst}")
    };
    vec![
        direction,
        trf(
            "op_history.sync_preview_changes",
            &[("n", u.changes.to_string())],
        ),
        crate::i18n::tr("op_history.sync_preview_note").to_string(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SessionTab;
    use crate::core::folder_sync;
    use crate::core::recovery;

    #[test]
    fn list_includes_unfinished_sync_and_abandoned_session() {
        let dir = tempfile::tempdir().unwrap();
        let left = dir.path().join("left");
        let right = dir.path().join("right");
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(&right).unwrap();
        std::fs::write(left.join("a.txt"), "a\n").unwrap();
        std::fs::write(right.join("a.txt"), "b\n").unwrap();
        let journal = dir.path().join("sync-recovery");
        std::fs::create_dir_all(&journal).unwrap();
        let roots = [left, right];
        let outcome = folder_sync::mirror_then_crash(&roots, &journal);
        assert!(
            matches!(outcome, folder_sync::SyncOutcome::Stopped { .. }),
            "{outcome:?}"
        );

        let snaps = dir.path().join("recovery");
        std::fs::create_dir_all(&snaps).unwrap();
        let snapshot = recovery::Snapshot::new(
            vec![recovery::RecoveredTab {
                tab: SessionTab {
                    paths: vec![
                        roots[0].join("a.txt").display().to_string(),
                        roots[1].join("a.txt").display().to_string(),
                    ],
                    ..Default::default()
                },
                unsaved: vec![None, Some("edited\n".into())],
                ..Default::default()
            }],
            0,
            0,
        );
        recovery::write(&snaps, "session-1-1.json", snapshot).unwrap();
        let later = SystemTime::now() + recovery::ABANDONED_AFTER;

        // Point helpers at our temp dirs by listing through the builders directly.
        let mut rows = Vec::new();
        for u in folder_sync::unfinished(&journal) {
            rows.push(sync_summary(u));
        }
        for found in recovery::abandoned(&snaps, "session-2-2.json", later) {
            rows.push(session_summary(found));
        }
        assert!(
            rows.iter()
                .any(|r| r.kind == OpKind::FolderSync && r.recoverable),
            "{rows:?}"
        );
        assert!(
            rows.iter()
                .any(|r| r.kind == OpKind::Session && r.recoverable),
            "{rows:?}"
        );
        assert!(rows
            .iter()
            .all(|r| r.state != OpState::Failed || !r.recoverable));
    }

    #[test]
    fn passwords_are_stripped_from_displayed_locations() {
        let s = remote_url::without_password("sftp://ann:secret@host/path");
        assert!(!s.contains("secret"), "{s}");
        assert!(s.contains("ann@host"), "{s}");
    }

    #[test]
    fn session_preview_lists_unsaved_and_changed_sources() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a.txt"), d.path().join("b.txt"));
        std::fs::write(&a, "one\n").unwrap();
        std::fs::write(&b, "two\n").unwrap();
        let tab = recovery::RecoveredTab {
            tab: SessionTab {
                paths: vec![a.display().to_string(), b.display().to_string()],
                ..Default::default()
            },
            sources: vec![recovery::Fingerprint::of(&a), recovery::Fingerprint::of(&b)],
            unsaved: vec![None, Some("edited\n".into())],
            ..Default::default()
        };
        std::fs::write(&b, "changed\n").unwrap();
        let found = recovery::Found {
            path: d.path().join("session.json"),
            snapshot: Ok(recovery::Snapshot::new(vec![tab.clone()], 0, 0)),
        };
        let lines = session_preview(&found);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("unsaved"), "{lines:?}");
        assert!(lines[0].contains("changed"), "{lines:?}");
        assert_eq!(tab.changed_sources(), [false, true]);
    }
}
