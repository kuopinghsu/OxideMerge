//! Project files: a saved comparison (paths, filter and options) to open again later.
//! OxideMerge writes `.oxmproj` files (JSON) and also reads WinMerge `.WinMerge` projects.

use super::folder::CompareMethod;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const EXT: &str = "oxmproj";
pub const WINMERGE_EXT: &str = "winmerge";

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct Project {
    /// 2 or 3 files, folders or URLs. Relative paths are relative to the project file.
    pub paths: Vec<String>,
    pub descriptions: Vec<Option<String>>,
    pub read_only: Vec<bool>,
    /// "text", "binary", "image" or "web" to force the compare type.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recursive: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method: Option<CompareMethod>,
    /// Compare rules file (a name or path, "" = none).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rules: Option<String>,
    /// How a table compare matches records (by position when absent).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table: Option<crate::core::table_match::TableMatch>,
    /// Relative left and right paths explicitly paired in a folder comparison.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub file_pairs: Vec<[String; 2]>,
    /// Compares the one path, a working file or folder, with this revision of it, read from its
    /// repository each time the project is opened (as `--rev` does).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rev: Option<String>,
    /// Compares two revisions of the one path, neither the working copy (see
    /// [`super::revisions`]), captured again each time the project is opened.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revisions: Option<ProjectRevisions>,
}

/// Two revisions of a project's path. The commits they resolved to when it was saved are
/// kept, and read again in their place, so the project compares the same revisions however
/// branches move since, unless `floating` asks for the names to be resolved again.
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct ProjectRevisions {
    pub left: String,
    pub right: String,
    /// The commit `left` resolved to (Git), or none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left_commit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right_commit: Option<String>,
    /// Resolve `left` and `right` again on opening rather than read the commits kept.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub floating: bool,
    /// Only the files that differ.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub changed_only: bool,
    /// From the common ancestor of `left` and `right`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub merge_base: bool,
    /// "git", "svn", "hg" or "p4"; found from the path when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vcs: Option<String>,
}

impl ProjectRevisions {
    /// What capture `req` compared, with the commits it resolved to.
    pub fn of(req: &super::revisions::Request, pins: &[Option<String>; 2]) -> ProjectRevisions {
        use super::revisions::{Provider, Scope};
        ProjectRevisions {
            left: req.left.clone(),
            right: req.right.clone(),
            left_commit: pins[0].clone(),
            right_commit: pins[1].clone(),
            floating: false,
            changed_only: req.scope == Scope::Changed,
            merge_base: req.merge_base,
            vcs: Some(req.provider)
                .filter(|p| *p != Provider::Auto)
                .map(|p| p.name().to_string()),
        }
    }

    /// The capture of `path` these name.
    pub fn request(&self, path: PathBuf) -> super::revisions::Request {
        use super::revisions::{Provider, Request, Scope};
        Request {
            path,
            left: self.left.clone(),
            right: self.right.clone(),
            scope: if self.changed_only {
                Scope::Changed
            } else {
                Scope::Full
            },
            merge_base: self.merge_base,
            provider: (self.vcs.as_deref())
                .and_then(Provider::parse)
                .unwrap_or_default(),
            pinned: if self.floating {
                [None, None]
            } else {
                [self.left_commit.clone(), self.right_commit.clone()]
            },
            ..Request::default()
        }
    }
}

pub fn is_project(path: &Path) -> bool {
    let ext = super::text::extension(path);
    (ext == EXT || ext == WINMERGE_EXT) && path.is_file()
}

impl Project {
    pub fn load(path: &Path) -> Result<Project> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let project = if super::text::extension(path) == WINMERGE_EXT {
            parse_winmerge(&text)?
        } else {
            serde_json::from_str(&text).with_context(|| format!("{}", path.display()))?
        };
        if project.rev.is_some() || project.revisions.is_some() {
            if project.paths.len() != 1 {
                bail!(
                    "{}: a project with a revision needs exactly 1 path",
                    path.display()
                );
            }
        } else if !(2..=3).contains(&project.paths.len()) {
            bail!("{}: a project needs 2 or 3 paths", path.display());
        }
        Ok(project)
    }

    pub fn save(&self, path: &Path) -> Result<Option<std::io::Error>> {
        let text = serde_json::to_string_pretty(self)? + "\n";
        super::fsutil::write_atomic(path, text.as_bytes())
    }

    /// A portable copy of this live comparison, whose input paths are relative to the
    /// process working directory. URLs and paths on another Windows drive stay unchanged.
    pub fn relative_to(&self, project_file: &Path) -> Result<Project> {
        let project_file = std::path::absolute(project_file)?;
        let base = project_file.parent().unwrap_or(Path::new(""));
        let relative = |value: &str| relative_path(value, base);
        let mut copy = self.clone();
        copy.paths = self
            .paths
            .iter()
            .map(|p| relative(p))
            .collect::<Result<_>>()?;
        if let Some(r) = &self.rules {
            if Path::new(r).is_absolute() {
                copy.rules = Some(relative(r)?);
            }
        }
        Ok(copy)
    }

    /// The paths, with relative ones resolved against the folder of the project file.
    pub fn resolved_paths(&self, project_file: &Path) -> Vec<PathBuf> {
        let base = project_file.parent().unwrap_or(Path::new(""));
        self.paths
            .iter()
            .map(|p| {
                let path = PathBuf::from(p);
                if path.is_relative() && !super::web::is_url(p) {
                    base.join(path)
                } else {
                    path
                }
            })
            .collect()
    }
}

/// Reads the paths, descriptions, read-only flags, filter and subfolder setting of a WinMerge
/// project; its other settings have no counterpart here.
fn parse_winmerge(text: &str) -> Result<Project> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(text.trim_start_matches('\u{feff}'));
    let mut sides: [Option<String>; 3] = Default::default();
    let mut descs: [Option<String>; 3] = Default::default();
    let mut read_only = [false; 3];
    let mut project = Project::default();
    let mut tag = String::new();
    let mut value = String::new();
    let mut in_first_paths = false;
    let mut seen_paths = false;
    loop {
        match reader.read_event()? {
            Event::Eof => break,
            Event::Start(e) => {
                tag = e.name().as_ref().to_ascii_lowercase();
                value.clear();
                if tag == "paths" && !seen_paths {
                    in_first_paths = true;
                    seen_paths = true;
                }
            }
            Event::Text(t) => value.push_str(&t),
            Event::GeneralRef(r) => value.push_str(&entity(&r)),
            Event::End(e) => {
                if e.name().as_ref().eq_ignore_ascii_case("paths") {
                    in_first_paths = false;
                }
                if !in_first_paths {
                    continue;
                }
                let value = std::mem::take(&mut value).trim().to_string();
                let side = |name: &str| match name {
                    "left" => Some(0),
                    "middle" => Some(1),
                    "right" => Some(2),
                    _ => None,
                };
                if let Some(s) = side(&tag) {
                    sides[s] = Some(value);
                } else if let Some(s) = tag.strip_suffix("-desc").and_then(side) {
                    descs[s] = Some(value);
                } else if let Some(s) = tag.strip_suffix("-readonly").and_then(side) {
                    read_only[s] = value.trim() == "1";
                } else if tag == "filter" {
                    project.filter = Some(value);
                } else if tag == "subfolders" {
                    project.recursive = Some(value.trim() == "1");
                }
                tag.clear();
            }
            _ => {}
        }
    }
    for s in 0..3 {
        if let Some(p) = sides[s].take() {
            project.paths.push(p);
            project.descriptions.push(descs[s].take());
            project.read_only.push(read_only[s]);
        }
    }
    Ok(project)
}

/// The text of an XML entity or character reference, given without `&` and `;`.
fn entity(name: &str) -> String {
    let code = match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => name.strip_prefix('#').and_then(|n| {
            let n = match n.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => n.parse().ok()?,
            };
            char::from_u32(n)
        }),
    };
    code.map_or_else(|| format!("&{name};"), String::from)
}

/// `value` relative to the folder `base`, with `..` where needed. The result uses `/`, so a
/// job or project file saved on Windows still opens elsewhere. URLs, and paths that share
/// nothing with `base` (another Windows drive), stay unchanged.
pub fn relative_path(value: &str, base: &Path) -> Result<String> {
    if super::web::is_url(value) {
        return Ok(value.to_string());
    }
    let path = std::path::absolute(value)?;
    // Through links (`/var` to `/private/var` on macOS, say) both by their real names, as `..`
    // from the project's folder climbs the real folders, not the link's.
    let real = |p: &Path| super::git::dunce_canonical(p).ok();
    let (path, base) = match (real(&path), real(base)) {
        (Some(p), Some(b)) => (p, b),
        _ => (path, base.to_path_buf()),
    };
    let a: Vec<_> = path.components().collect();
    let b: Vec<_> = base.components().collect();
    let common = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
    if common == 0 {
        return Ok(path.display().to_string());
    }
    let mut parts = Vec::new();
    for _ in &b[common..] {
        parts.push("..".to_string());
    }
    for c in &a[common..] {
        parts.push(c.as_os_str().to_string_lossy().into_owned());
    }
    if parts.is_empty() {
        parts.push(".".to_string());
    }
    Ok(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_loads_and_reads_winmerge_projects() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("p.oxmproj");
        let abs = std::env::temp_dir().join("abs").join("right");
        let p = Project {
            paths: vec!["left".into(), abs.to_string_lossy().into_owned()],
            descriptions: vec![Some("Old".into()), None],
            read_only: vec![true, false],
            filter: Some("*.rs".into()),
            recursive: Some(true),
            method: Some(CompareMethod::Size),
            rules: Some("Logs".into()),
            file_pairs: vec![["old/report.txt".into(), "new/report.txt".into()]],
            ..Default::default()
        };
        p.save(&file).unwrap();
        let back = Project::load(&file).unwrap();
        assert_eq!(back, p);
        let paths = back.resolved_paths(&file);
        assert_eq!(paths[0], dir.path().join("left"));
        assert_eq!(paths[1], abs);

        let wm = dir.path().join("x.WinMerge");
        std::fs::write(
            &wm,
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<project><paths>\
             <left>C:\\a</left><left-desc>Mine &amp; yours</left-desc><right>C:\\b</right>\
             <right-readonly>1</right-readonly><filter>*.c;*.h</filter><subfolders>1</subfolders>\
             </paths></project>",
        )
        .unwrap();
        assert!(is_project(&wm));
        let w = Project::load(&wm).unwrap();
        assert_eq!(w.paths, ["C:\\a", "C:\\b"]);
        assert_eq!(w.descriptions, [Some("Mine & yours".into()), None]);
        assert_eq!(w.read_only, [false, true]);
        assert_eq!(w.filter.as_deref(), Some("*.c;*.h"));
        assert!(w.file_pairs.is_empty());
        assert_eq!(w.recursive, Some(true));
    }

    #[test]
    fn table_matching_is_kept_and_older_projects_match_by_position() {
        use crate::core::table_match::{KeyColumn, TableMatch};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("t.oxmproj");
        let p = Project {
            paths: vec!["a.csv".into(), "b.csv".into()],
            table: Some(TableMatch {
                header: true,
                keys: vec![KeyColumn::Name("id".into()), KeyColumn::Index(2)],
                ignore_order: true,
                rel_tolerance: 0.01,
                ..Default::default()
            }),
            ..Default::default()
        };
        p.save(&file).unwrap();
        assert_eq!(Project::load(&file).unwrap(), p);

        std::fs::write(&file, r#"{"paths":["a.csv","b.csv"],"kind":"text"}"#).unwrap();
        let old = Project::load(&file).unwrap();
        assert!(old.table.is_none());
        let saved = serde_json::to_string(&old).unwrap();
        assert!(!saved.contains("table"));
    }

    #[test]
    fn a_project_with_a_revision_names_one_path() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rev.oxmproj");
        let p = Project {
            paths: vec!["work".into()],
            rev: Some("HEAD~1".into()),
            filter: Some("*.rs".into()),
            recursive: Some(true),
            ..Default::default()
        };
        p.save(&file).unwrap();
        let back = Project::load(&file).unwrap();
        assert_eq!(back, p);
        assert_eq!(back.resolved_paths(&file), [dir.path().join("work")]);

        // Two paths with a revision, or one without, is not a project.
        std::fs::write(&file, r#"{"paths":["a","b"],"rev":"HEAD"}"#).unwrap();
        assert!(Project::load(&file).is_err());
        std::fs::write(&file, r#"{"paths":["a"]}"#).unwrap();
        assert!(Project::load(&file).is_err());
        // Older projects have no revision.
        std::fs::write(&file, r#"{"paths":["a","b"]}"#).unwrap();
        assert!(Project::load(&file).unwrap().rev.is_none());
    }

    #[test]
    fn relative_paths_use_slashes() {
        let dir = tempfile::tempdir().unwrap();
        let jobs = dir.path().join("jobs");
        std::fs::create_dir(&jobs).unwrap();
        let rel = relative_path(&dir.path().join("left").to_string_lossy(), &jobs).unwrap();
        assert_eq!(rel, "../left");
        assert!(!rel.contains('\\'));
    }
}
