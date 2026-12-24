//! Copies of a folder in a revision that have only the files the working copy does not have as
//! that revision does: the rest need not be read from the repository, written and compared to be
//! told the same. The version control system says which those are, as it does for its own status.
//!
//! What may differ is noted beside the copy, so that the compare shows nothing else. A folder that
//! is compared again may have more files changed by then: they are added to the copy ([`shown`]).
//!
//! Where a system cannot tell, or not for all that is in the folder, making such a copy fails and
//! the whole revision is copied.

use super::*;
use git::Changed;
use std::collections::{BTreeSet, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// The note beside a copy that has only what changed: the revision it is of, how many files it is
/// without as they are the same, and what may not be.
const LIST: &str = "oxidemerge-changed-files.txt";
/// The names of those files, in a note of their own as they can be many and are seldom needed.
const SAME: &str = "oxidemerge-unchanged-files.txt";
/// What [`ignored`] said of the folder.
const IGNORED: &str = "oxidemerge-ignored-files.txt";
/// There once a compare used that list: the next one has to ask again what changed.
const USED: &str = "oxidemerge-changed-files-used";
/// Above this many files, the whole revision takes Subversion less time than each on its own.
pub(super) const MANY_SVN_FILES: usize = 200;

/// Folder `path` as [`export_folder`] copies it, but with only the files that are not as they are
/// in the working copy.
pub(super) fn export(
    vcs: Vcs,
    path: &Path,
    rev: &str,
    cancel: &AtomicBool,
) -> Result<(tempfile::TempDir, PathBuf)> {
    let rev = vcs.rev_or_default(rev);
    // Compared again, it is still the same revision.
    let rev = match vcs {
        Vcs::Git => git::resolve_commit(path, rev)?,
        _ => match pin(vcs, path, rev, cancel)? {
            Some(pin) => at_pin(rev, &pin),
            None => rev.to_owned(),
        },
    };
    let (copied, ignored) = std::thread::scope(|s| {
        // At the same time, as it takes Git as long as the rest.
        let ignored = s.spawn(|| ignored(path, cancel));
        let copied = match vcs {
            Vcs::Git => git::export_changed_since(path, &rev, cancel),
            Vcs::Subversion => svn(path, &rev, cancel),
            Vcs::Mercurial => hg(path, &rev, cancel),
        };
        (copied, ignored.join().unwrap_or_default())
    });
    let (temp, copy, changed) = copied?;
    std::fs::write(temp.path().join(IGNORED), ignored.join("\0"))?;
    let mut note = vec![rev, changed.unchanged.len().to_string()];
    note.extend(changed.paths);
    std::fs::write(temp.path().join(LIST), note.join("\0"))?;
    std::fs::write(temp.path().join(SAME), changed.unchanged.join("\0"))?;
    Ok((temp, copy))
}

/// How many files the copy `copy` is without as they did not change; nothing for a whole one.
pub(super) fn left_out(copy: &Path) -> Option<usize> {
    git::export_notes(copy, LIST).get(1)?.parse().ok()
}

/// Whether the copy `copy` is without file `rel` of the folder as it did not change.
pub(super) fn left_out_has(copy: &Path, rel: &Path) -> bool {
    let same = git::export_notes(copy, SAME);
    same.iter().any(|name| git::left_out_has(name, rel))
}

/// What to show of folder `path` compared with `copy`, made by [`export`], and what is [`ignored`]
/// in it; nothing for a copy of everything. From the second time on this looks for what else
/// changed, and adds it to the copy.
pub(super) fn shown(
    path: &Path,
    copy: &Path,
    cancel: &AtomicBool,
) -> Option<(Vec<String>, Vec<String>)> {
    // A compare that was started again may still be at it.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let known = || git::export_notes(copy, LIST);
    let rev = known().into_iter().next()?;
    let dir = git::export_dir(copy)?.to_path_buf();
    let paths = |note: Vec<String>| {
        let ignored = git::export_notes(copy, IGNORED);
        Some((note.into_iter().skip(2).collect(), ignored))
    };
    if !dir.join(USED).exists() {
        let _ = std::fs::write(dir.join(USED), "");
        return paths(known());
    }
    let vcs = Vcs::of(path);
    let again = export(vcs, path, &rev, cancel).or_else(|e| match cancel.load(Ordering::Relaxed) {
        true => Err(e),
        false => copy_revision(vcs, path, &rev, true, cancel),
    });
    let added = again.and_then(|(temp, more)| {
        move_into(&more, copy)?;
        let left_out = [git::UNEXPORTED_LIST, git::UNEXPORTED_LINKS];
        for name in [LIST, SAME, IGNORED].iter().chain(&left_out) {
            let _ = std::fs::remove_file(dir.join(name));
            let _ = std::fs::rename(temp.path().join(name), dir.join(name));
        }
        Ok(())
    });
    match added {
        Ok(()) => (!known().is_empty()).then(|| paths(known())).flatten(),
        // Stopped, or the repository cannot be read now: as it was.
        Err(_) => paths(known()),
    }
}

/// Moves the files and links in folder `from` to the same places in `to`, but for those that are
/// there already.
fn move_into(from: &Path, to: &Path) -> Result<()> {
    // All first: listing a folder that files are moved out of can miss some of them.
    let all: Result<Vec<_>, _> = walkdir::WalkDir::new(from)
        .min_depth(1)
        .into_iter()
        .collect();
    for entry in all? {
        let dest = to.join(entry.path().strip_prefix(from)?);
        if entry.file_type().is_dir() {
            std::fs::create_dir_all(&dest)?;
            continue;
        }
        if git::entry_present(&dest) {
            let never = AtomicBool::new(false);
            if content_of(entry.path(), &never)? == content_of(&dest, &never)? {
                continue;
            }
            std::fs::remove_file(&dest)?;
        }
        std::fs::rename(entry.path(), &dest)?;
    }
    Ok(())
}

/// The links in folder `copy` that lead to a place in it where nothing is: those places.
pub(in crate::core) fn missing_targets(copy: &Path) -> Vec<String> {
    let links = walkdir::WalkDir::new(copy).into_iter().flatten();
    let links = links.filter(|entry| entry.path_is_symlink());
    let mut missing: Vec<String> = links
        .filter_map(|link| git::missing_target(copy, link.path()))
        .collect();
    missing.sort();
    missing.dedup();
    missing
}

/// Refuses names of which some are the same to the file system of the temporary folder `temp`:
/// which one of them is in the working copy takes more than its status to tell.
pub(super) fn ensure_apart<'a>(temp: &Path, names: impl Iterator<Item = &'a str>) -> Result<()> {
    anyhow::ensure!(
        !git::fold_together(temp, names),
        "names that differ in case only"
    );
    Ok(())
}

/// What `svn status --xml` says of one path.
#[derive(Debug, Default, PartialEq)]
pub(super) struct SvnStatus {
    pub path: String,
    pub item: String,
    pub props: String,
    pub copied: bool,
    conflicted: bool,
    /// From another place in the repository than the folder it is in.
    pub switched: bool,
}

/// The entries of `svn status --xml`, or the paths of `svn diff --summarize --xml`, whose `kind` is
/// in the place of the properties when it is a folder.
pub(super) fn parse_svn_changes(xml: &str) -> Result<Vec<SvnStatus>> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(xml.trim_start_matches('\u{feff}'));
    reader.config_mut().expand_empty_elements = true;
    let mut found: Vec<SvnStatus> = Vec::new();
    let mut in_path = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let attr = |name| xml_attr(&e, name).unwrap_or_default();
                match e.name().as_ref() {
                    "entry" => found.push(SvnStatus {
                        path: attr("path"),
                        ..Default::default()
                    }),
                    "wc-status" => {
                        let last = found.last_mut().context("svn status: no entry")?;
                        last.item = attr("item");
                        last.props = attr("props");
                        last.copied = attr("copied") == "true";
                        last.conflicted = attr("tree-conflicted") == "true";
                        last.switched = attr("switched") == "true";
                    }
                    "path" => {
                        in_path = true;
                        found.push(SvnStatus {
                            item: attr("item"),
                            props: match &attr("kind")[..] {
                                "dir" => "dir".into(),
                                _ => attr("props"),
                            },
                            ..Default::default()
                        });
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(t)) if in_path => {
                if let Some(last) = found.last_mut() {
                    last.path.push_str(&t.xml10_content());
                }
            }
            Ok(Event::GeneralRef(r)) if in_path => {
                let text = quick_xml::escape::resolve_xml_entity(&r);
                if let (Some(last), Some(text)) = (found.last_mut(), text) {
                    last.path.push_str(text);
                }
            }
            Ok(Event::End(e)) if e.name().as_ref() == "path" => in_path = false,
            Ok(Event::Eof) => return Ok(found),
            Err(e) => bail!("svn status: {e}"),
            _ => {}
        }
    }
}

/// `url` with its `%` escapes read.
pub(super) fn decode_url_path(url: &str) -> Result<String> {
    let mut bytes = Vec::with_capacity(url.len());
    let mut rest = url.as_bytes();
    while let Some((&b, after)) = rest.split_first() {
        let hex = (after.get(..2).filter(|_| b == b'%'))
            .and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        bytes.push(hex.unwrap_or(b));
        rest = &after[if hex.is_some() { 2 } else { 0 }..];
    }
    String::from_utf8(bytes).context("svn: a name that is not UTF-8")
}

/// Where Subversion reads the files of the revision from.
#[derive(Debug, PartialEq)]
pub(super) enum SvnFrom {
    /// The working copy, which has `BASE`.
    Base,
    /// A folder of the repository, at a revision.
    Url(String, String),
}

/// What of the working copy in folder `cwd` is not as in `from`, and which of that may be there.
struct SvnChanges {
    changed: Changed,
    /// What the revision has of it, but for what is in a folder of them.
    there: Vec<String>,
}

fn svn_changes(
    cwd: &Path,
    rev: &str,
    from: &SvnFrom,
    place: bool,
    cancel: &AtomicBool,
) -> Result<SvnChanges> {
    let slashes = |name: &str| git::with_slashes(Path::new(name));
    let status = || {
        let args = ["status", "--xml", "-v", "--no-ignore", "--", ".@"];
        parse_svn_changes(&tool_text(&super::svn(cwd, &args, cancel)?))
    };
    let differ = || -> Result<Vec<SvnStatus>> {
        let SvnFrom::Url(url, at) = from else {
            return Ok(Vec::new());
        };
        let old = format!("{url}@{at}");
        let args = match place {
            true => vec!["--old", &old, "--new", "."],
            false => vec!["-r", rev, "--", ".@"],
        };
        let args = [&["diff", "--summarize", "--xml"], &args[..]].concat();
        let mut found = parse_svn_changes(&tool_text(&super::svn(cwd, &args, cancel)?))?;
        for one in found.iter_mut().filter(|_| place) {
            let name = one.path.strip_prefix(url.as_str());
            let name = name.with_context(|| format!("svn diff: {}", one.path))?;
            one.path = decode_url_path(name.trim_start_matches('/'))?;
        }
        Ok(found)
    };
    let (status, differ) = std::thread::scope(|s| {
        let differ = s.spawn(differ);
        (status(), differ.join().expect("svn is only read"))
    });
    let (status, differ) = (status?, differ?);

    let mut paths = BTreeSet::new();
    let mut there = BTreeSet::new();
    let mut versioned = Vec::new();
    let mut known = false;
    for one in &status {
        let name = slashes(&one.path);
        if name.is_empty() || name == "." {
            known = matches!(&one.item[..], "normal" | "added" | "replaced");
            continue;
        }
        let folder = || std::fs::symlink_metadata(cwd.join(&name)).is_ok_and(|m| m.is_dir());
        match &one.item[..] {
            "external" => bail!("the folder has externals"),
            "unversioned" | "ignored" => {
                paths.insert(name);
            }
            // Something else is in its place, or nothing. The other list does not have these.
            "missing" | "obstructed" | "incomplete" | "conflicted" => {
                there.insert(name.clone());
                paths.insert(name);
            }
            item => {
                let same = item == "normal"
                    && !one.conflicted
                    && !matches!(&one.props[..], "modified" | "conflicted");
                // What is in a folder is listed on its own.
                if item == "deleted" || !folder() {
                    if matches!(from, SvnFrom::Base) && !same {
                        if item != "added" || one.copied {
                            there.insert(name.clone());
                        }
                        paths.insert(name.clone());
                    }
                    if item != "deleted" {
                        versioned.push(name);
                    }
                }
            }
        }
    }
    // Of a folder that it does not have, Subversion does not list what is in it.
    anyhow::ensure!(known, "Subversion does not have the folder");
    for one in &differ {
        let name = slashes(&one.path);
        if name.is_empty() || name == "." {
            continue;
        }
        let folder = one.props == "dir";
        // Of a folder that is on both sides, only the properties are not the same.
        if folder && !matches!(&one.item[..], "added" | "deleted") {
            continue;
        }
        if one.item != "added" {
            there.insert(name.clone());
        }
        paths.insert(name);
    }
    let unchanged = versioned.iter().filter(|name| !paths.contains(*name));
    let unchanged = unchanged.cloned().collect();
    let all = versioned.iter().chain(&paths).map(String::as_str);
    ensure_apart(&std::env::temp_dir(), all)?;
    let inside = |name: &&String| {
        let mut above = name.match_indices('/').map(|(at, _)| &name[..at]);
        above.any(|folder| there.contains(folder))
    };
    Ok(SvnChanges {
        there: there.iter().filter(|name| !inside(name)).cloned().collect(),
        changed: Changed {
            paths: paths.into_iter().collect(),
            unchanged,
        },
    })
}

/// Copies `names`, files or folders of `from`, into the folder `copy`. One that is not there is
/// left out; so is one that links lead to (`led_to`) and Subversion knows nothing about. `temp` is
/// a folder for what is not whole yet.
fn svn_copy(
    cwd: &Path,
    from: &SvnFrom,
    (names, led_to): (&[String], bool),
    (temp, copy): (&Path, &Path),
    cancel: &AtomicBool,
) -> Result<()> {
    let one = |n: usize, name: &str| -> Result<()> {
        let (target, rev) = match from {
            SvnFrom::Url(url, rev) => (format!("{url}/{}@{rev}", encode_url_path(name)), &rev[..]),
            SvnFrom::Base => {
                // The names `svn` cannot be given are in the whole of it.
                anyhow::ensure!(!cfg!(windows) || name.is_ascii(), "{name}: not ASCII");
                (format!("{name}@"), "BASE")
            }
        };
        let staged = temp.join(format!("{SVN_EXPORT}-{n}"));
        let dest = format!("{}@", argv_path(&staged).display());
        let args = ["export", "-q", "-r", rev, "--", &target, &dest];
        match super::svn(cwd, &args, cancel) {
            Err(e) if cancel.load(Ordering::Relaxed) => return Err(e),
            Err(e) if says(&e, SVN_NOT_THERE) || says(&e, &[SVN_NO_URL]) => return Ok(()),
            Err(e) if led_to && says(&e, SVN_NO_INFO) => return Ok(()),
            done => done?,
        };
        if !git::entry_present(&staged) {
            return Ok(());
        }
        let at = copy.join(name);
        let folder = at.parent().unwrap_or(copy);
        let above = name.rfind('/').map_or("", |at| &name[..at]);
        if git::through_link(copy, above) || git::entry_present(&at) {
            return Ok(());
        }
        std::fs::create_dir_all(folder)?;
        std::fs::rename(&staged, &at).with_context(|| at.display().to_string())
    };
    // Each takes a program of its own, which mostly waits for the repository.
    let next = AtomicUsize::new(0);
    let work = || -> Result<()> {
        loop {
            let n = next.fetch_add(1, Ordering::Relaxed);
            match names.get(n) {
                Some(name) => one(n, name)?,
                None => return Ok(()),
            }
        }
    };
    std::thread::scope(|s| {
        let threads: Vec<_> = (0..names.len().min(8)).map(|_| s.spawn(work)).collect();
        for done in threads.into_iter().map(|t| t.join()) {
            done.map_err(|_| anyhow::anyhow!("svn export stopped"))??;
        }
        Ok(())
    })
}

/// Where `rev` of the folder at `path`, which is `cwd`, is read from, and whether it names a place
/// in the repository rather than a revision of the folder.
pub(super) fn svn_from(
    path: &Path,
    cwd: &Path,
    rev: &str,
    cancel: &AtomicBool,
) -> Result<(SvnFrom, bool)> {
    if let Some(place) = svn_place::find(path, rev, cancel)? {
        let (url, at) = place.parts();
        return Ok((SvnFrom::Url(url, at), true));
    }
    let rev = svn_rev(rev)?;
    if rev == "BASE" {
        return Ok((SvnFrom::Base, false));
    }
    let of_folder = |item: &str| {
        let info = |at: &str| {
            let info = ["info", "--show-item", item, "-r", &rev, "--", at];
            super::svn(cwd, &info, cancel)
        };
        let told = match info(".@") {
            // Another folder that had this name then, as a whole export finds it.
            Err(e) if super::says(&e, SVN_NOT_THERE) => info(&format!(".@{rev}")),
            told => told,
        };
        anyhow::Ok(tool_text(&told?).trim().to_owned())
    };
    let (url, at) = std::thread::scope(|s| {
        let at = s.spawn(|| match is_svn_number(&rev) {
            true => Ok(rev.clone()),
            false => of_folder("revision"),
        });
        (of_folder("url"), at.join().expect("svn is only read"))
    });
    Ok((SvnFrom::Url(encode_at_in_path(&url?), at?), false))
}

/// A copy of the folder `cwd` with only `there`, files or folders of `from`, and what links among
/// them lead to.
pub(super) fn svn_some(
    cwd: &Path,
    from: &SvnFrom,
    there: &[String],
    cancel: &AtomicBool,
) -> Result<(tempfile::TempDir, PathBuf)> {
    let temp = tempfile::Builder::new()
        .prefix("oxidemerge-svn-")
        .tempdir()?;
    let copy = temp.path().join(match cwd.file_name() {
        Some(name) => name.to_owned(),
        None => "files".into(),
    });
    std::fs::create_dir_all(&copy)?;
    svn_copy(cwd, from, (there, false), (temp.path(), &copy), cancel)?;
    // A compare follows a link to what it leads to, which may not have changed itself.
    let mut tried = HashSet::new();
    loop {
        let mut more = missing_targets(&copy);
        more.retain(|name| tried.insert(name.clone()));
        // A link to the folder itself has something there.
        more.retain(|name| !name.is_empty());
        if more.is_empty() {
            break;
        }
        svn_copy(cwd, from, (&more, true), (temp.path(), &copy), cancel)?;
    }
    let gone = archive::remove_links_outside(&copy)?;
    note_links(temp.path(), &gone, "", Vec::new())?;
    bound_exported_folder(&copy)?;
    Ok((temp, copy))
}

fn svn(
    path: &Path,
    rev: &str,
    cancel: &AtomicBool,
) -> Result<(tempfile::TempDir, PathBuf, Changed)> {
    let cwd = git::canonical_path(path)?;
    let (from, is_place) = svn_from(path, &cwd, rev, cancel)?;
    let rev = match &from {
        SvnFrom::Url(_, at) if is_place => at.clone(),
        _ => svn_rev(rev)?,
    };
    let SvnChanges { changed, there } = svn_changes(&cwd, &rev, &from, is_place, cancel)?;
    let (temp, copy) = if there.len() > MANY_SVN_FILES {
        let spec = match &from {
            SvnFrom::Url(url, at) if is_place => format!("{url}@{at}"),
            _ => rev,
        };
        svn_export(path, &spec, cancel)?
    } else {
        svn_some(&cwd, &from, &there, cancel)?
    };
    Ok((temp, copy, changed))
}

fn hg(
    path: &Path,
    rev: &str,
    cancel: &AtomicBool,
) -> Result<(tempfile::TempDir, PathBuf, Changed)> {
    let rev = hg_rev(rev)?;
    let (root, rel) = hg_locate(path, Repo::Trusted)?;
    let folder = (root.as_path(), rel.as_str());
    let within = |name: &str| git::within_folder(&rel, name);
    // Mercurial starts slowly, so all at once.
    let (status, removed, files) = std::thread::scope(|s| {
        let files = s.spawn(|| hg_files(folder, &rev, cancel));
        let removed = s.spawn(|| hg_list(folder, &["status", "-r", "-n"], &[], cancel));
        let status = hg_list(folder, &["status", &rev, "-mardui", "-n"], &[], cancel);
        let read = "Mercurial is only read";
        (
            status,
            removed.join().expect(read),
            files.join().expect(read),
        )
    });
    let (files, has_subrepos) = files?;
    let mut status: BTreeSet<String> = status?.into_iter().collect();
    // Of a file that it was told to forget, and that `rev` does not have, it says nothing.
    let removed = removed?.into_iter();
    status.extend(removed.filter(|name| git::entry_present(&root.join(name))));
    status.retain(|name| within(name).is_some());

    let all = status.iter().chain(&files).map(String::as_str);
    ensure_apart(&std::env::temp_dir(), all)?;
    let (there, same): (Vec<String>, Vec<String>) =
        (files.iter().cloned()).partition(|name| status.contains(name));
    let changed = Changed {
        paths: status.iter().filter_map(|name| within(name)).collect(),
        unchanged: same.iter().filter_map(|name| within(name)).collect(),
    };
    let (temp, copy) = hg_some((&root, &rel), &rev, (&files, has_subrepos), there, cancel)?;
    Ok((temp, copy, changed))
}

/// Which subrepositories there are, which are not in an archive.
const HG_SUBREPOS: &str = ".hgsubstate";

/// What `hg` prints, separated by NUL, of folder `rel` of the repository at `root`, and of the files
/// `more`, for `args`.
pub(super) fn hg_list(
    (root, rel): (&Path, &str),
    args: &[&str],
    more: &[&str],
    cancel: &AtomicBool,
) -> Result<Vec<String>> {
    let pattern = format!("path:{rel}");
    let mut args = [args, &["--template", "{path}\\0"]].concat();
    if !rel.is_empty() {
        args.extend(["--", &pattern]);
        args.extend(more);
    }
    let out = git::run_cancellable(hg_command(root, &args, Repo::Trusted), cancel)?;
    let names = tool_text(&out);
    let names = names.split('\0').filter(|name| !name.is_empty());
    Ok(names.map(str::to_owned).collect())
}

/// The files in folder `rel` of `rev`, relative to the repository at `root`, and whether it has
/// subrepositories.
pub(super) fn hg_files(
    (root, rel): (&Path, &str),
    rev: &str,
    cancel: &AtomicBool,
) -> Result<(Vec<String>, bool)> {
    let state = format!("path:{HG_SUBREPOS}");
    let mut files = match hg_list((root, rel), &["files", rev], &[&state], cancel) {
        // The folder is new.
        Err(e) if !cancel.load(Ordering::Relaxed) && e.to_string().contains("no such file") => {
            Vec::new()
        }
        files => files?,
    };
    let has_subrepos = files.iter().any(|name| name == HG_SUBREPOS);
    files.retain(|name| git::within_folder(rel, name).is_some());
    Ok((files, has_subrepos))
}

/// A copy of folder `rel` with only `there`, some of the `files` that it has in `rev`, and what links
/// among them lead to.
pub(super) fn hg_some(
    (root, rel): (&Path, &str),
    rev: &str,
    (files, has_subrepos): (&[String], bool),
    mut there: Vec<String>,
    cancel: &AtomicBool,
) -> Result<(tempfile::TempDir, PathBuf)> {
    let temp = tempfile::Builder::new()
        .prefix("oxidemerge-hg-")
        .tempdir()?;
    let dest = temp.path().join("files");
    let copy = dest.join(rel);
    if has_subrepos && !there.iter().any(|name| name == HG_SUBREPOS) {
        there.push(HG_SUBREPOS.into());
    }
    if !there.is_empty() {
        hg_archive(root, rev, (rel, &there, false), &dest, cancel)?;
    }
    std::fs::create_dir_all(&copy)?;
    // A compare follows a link to what it leads to, which may not have changed itself.
    let mut had: HashSet<String> = there.into_iter().collect();
    loop {
        let missing = missing_targets(&copy);
        let led = |name: &&String| {
            let inner = git::within_folder(rel, name);
            let inner = inner.as_deref().filter(|_| !had.contains(*name));
            inner.is_some_and(|inner| missing.iter().any(|to| git::leads_through(to, inner)))
        };
        let more: Vec<String> = files.iter().filter(led).cloned().collect();
        if more.is_empty() {
            break;
        }
        let some = temp.path().join("some");
        hg_archive(root, rev, (rel, &more, false), &some, cancel)?;
        move_into(&some, &dest)?;
        let _ = std::fs::remove_dir_all(&some);
        had.extend(more);
    }
    let gone = archive::remove_links_outside(&dest)?;
    note_links(temp.path(), &gone, rel, hg_subrepos(&dest, rel))?;
    bound_exported_folder(&dest)?;
    Ok((temp, copy))
}

#[cfg(test)]
pub(in crate::core) mod tests {
    use super::*;
    use crate::core::folder::{CmpStatus, FolderOptions, Progress, Scanner};
    use std::collections::BTreeMap;
    use std::process::Command;

    /// Runs `program` in `dir`; whether it could be, and it worked.
    pub(in crate::core::vcs) fn ran(dir: &Path, program: &str, args: &[&str]) -> Option<bool> {
        let mut cmd = Command::new(program);
        cmd.args(args).current_dir(dir).env("HGRCPATH", "");
        for who in ["AUTHOR", "COMMITTER"] {
            cmd.env(format!("GIT_{who}_NAME"), "T");
            cmd.env(format!("GIT_{who}_EMAIL"), "t@example.com");
        }
        cmd.output().ok().map(|out| out.status.success())
    }

    /// An empty working copy of `vcs` in the folder `dir`; none where that is not installed.
    pub(in crate::core::vcs) fn working_copy(vcs: Vcs, dir: &Path) -> Option<PathBuf> {
        let wc = dir.join("wc");
        let program = match vcs {
            Vcs::Git => "git",
            Vcs::Mercurial => "hg",
            Vcs::Subversion => return super::super::tests::svn_checkout(dir),
        };
        std::fs::create_dir(&wc).unwrap();
        let made = ran(&wc, program, &["init", "-q"]);
        if made.is_none() {
            eprintln!("{program} is not installed; skipped");
        } else if vcs == Vcs::Git {
            // The tests compare what is copied out, which gets the line endings a `core.autocrlf`
            // of the machine's own settings gives a checkout.
            ran(&wc, program, &["config", "core.autocrlf", "false"]);
        }
        made.map(|_| wc)
    }

    /// Makes the working copy `wc` as it is a new revision.
    pub(in crate::core::vcs) fn commit(vcs: Vcs, wc: &Path) {
        match vcs {
            Vcs::Git => {
                assert_eq!(ran(wc, "git", &["add", "-A"]), Some(true));
                let args = [
                    "-c",
                    "commit.gpgSign=false",
                    "commit",
                    "-q",
                    "-m",
                    "message",
                ];
                ran(wc, "git", &[&args[..], &["--allow-empty"]].concat());
            }
            Vcs::Mercurial => {
                ran(wc, "hg", &["addremove", "-q"]);
                ran(wc, "hg", &["commit", "-q", "-u", "t", "-m", "message"]);
            }
            Vcs::Subversion => {
                let never = AtomicBool::new(false);
                // In UTF-8, whatever the locale of the tests: else it takes no `é.txt`.
                let svn = |args: &[&str]| super::super::svn(wc, args, &never);
                // What is gone, or is a folder where a file was, or the other way around.
                let xml = svn(&["status", "--xml"]).unwrap();
                for one in parse_svn_changes(&tool_text(&xml)).unwrap() {
                    if matches!(&one.item[..], "missing" | "obstructed") {
                        let args = ["delete", "-q", "--force", "--keep-local", "--"];
                        let name = format!("{}@", one.path);
                        let _ = svn(&[&args[..], &[&name]].concat());
                    }
                }
                let _ = svn(&["add", "-q", "--force", "."]);
                svn(&["commit", "-q", "-m", "message"]).unwrap();
                assert_eq!(ran(wc, "svn", &["update", "-q"]), Some(true));
            }
        }
    }

    /// What is not the same in folder `work` and in `copy`, a copy of it in a revision, as a
    /// compare of the two lists it.
    fn differing(work: &Path, copy: &Path) -> BTreeMap<String, CmpStatus> {
        let never = AtomicBool::new(false);
        let filter = without_ignored(Default::default(), work, copy, &never);
        let items = Scanner {
            roots: &[copy.to_path_buf(), work.to_path_buf()],
            filter: &filter,
            fopts: &FolderOptions {
                recursive: true,
                ..Default::default()
            },
            dopts: &Default::default(),
            progress: &Progress::default(),
        }
        .run();
        let files = items.iter().filter(|item| !item.is_dir);
        let files = files.filter(|item| item.status != CmpStatus::Identical);
        files.map(|item| (item.rel_path(), item.status)).collect()
    }

    /// The files and links in folder `dir`.
    pub(in crate::core) fn files_in(dir: &Path) -> Vec<String> {
        let all = walkdir::WalkDir::new(dir).into_iter().flatten();
        let files = all.filter(|entry| !entry.file_type().is_dir());
        let mut names: Vec<String> = files
            .map(|file| git::with_slashes(file.path().strip_prefix(dir).unwrap()))
            .collect();
        names.sort();
        names
    }

    const ALL: [Vcs; 3] = [Vcs::Git, Vcs::Subversion, Vcs::Mercurial];

    fn each_vcs(test: fn(Vcs, &Path)) {
        std::thread::scope(|s| {
            for vcs in ALL {
                s.spawn(move || {
                    let d = tempfile::tempdir().unwrap();
                    if let Some(wc) = working_copy(vcs, d.path()) {
                        test(vcs, &wc);
                    }
                });
            }
        });
    }

    /// Only what changed is taken out of the repository, and what changes later as well once the
    /// folder is compared again.
    #[test]
    fn only_the_changed_files_are_copied() {
        each_vcs(|vcs, wc| {
            let write = |name: &str, text: &str| {
                let file = wc.join(name);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, text).unwrap();
            };
            for name in ["a.txt", "b.txt", "sub/c.txt", "sub/d@1 %41.txt", "gone.txt"] {
                write(name, "old\n");
            }
            commit(vcs, wc);
            let never = AtomicBool::new(false);
            let to_compare =
                |path: &Path| copy_to_compare(path, "", Scope::Changed, &never).unwrap();
            let names = |found: BTreeMap<String, CmpStatus>| found.into_keys().collect::<Vec<_>>();

            let (_temp, copy) = to_compare(wc);
            assert_eq!(files_in(&copy), [""; 0], "{vcs:?}");
            assert_eq!(unchanged_left_out(&copy), Some(5), "{vcs:?}");
            assert!(differing(wc, &copy).is_empty(), "{vcs:?}");

            write("sub/d@1 %41.txt", "new\n");
            let (_temp, copy) = to_compare(wc);
            assert_eq!(files_in(&copy), ["sub/d@1 %41.txt"], "{vcs:?}");
            assert_eq!(unchanged_left_out(&copy), Some(4), "{vcs:?}");
            assert!(unchanged_has(&copy, Path::new("a.txt")));
            assert!(!unchanged_has(&copy, Path::new("sub/d@1 %41.txt")));
            assert!(!unchanged_has(&copy, Path::new("new.txt")));
            assert_eq!(names(differing(wc, &copy)), ["sub/d@1 %41.txt"]);
            let (_temp, inner) = to_compare(&wc.join("sub"));
            assert_eq!(files_in(&inner), ["d@1 %41.txt"], "{vcs:?}");
            assert_eq!(unchanged_left_out(&inner), Some(1), "{vcs:?}");

            // The same copy, of the same revision, once more has changed.
            write("a.txt", "new\n");
            write("new.txt", "new\n");
            std::fs::remove_file(wc.join("gone.txt")).unwrap();
            let all = ["a.txt", "gone.txt", "new.txt", "sub/d@1 %41.txt"];
            assert_eq!(names(differing(wc, &copy)), all, "{vcs:?}");
            let old = std::fs::read_to_string(copy.join("a.txt")).unwrap();
            assert_eq!(old, "old\n", "{vcs:?}");
            assert_eq!(unchanged_left_out(&copy), Some(2), "{vcs:?}");
            write("sub/d@1 %41.txt", "old\n");
            assert_eq!(names(differing(wc, &copy)), all[..3], "{vcs:?}");

            // Every file, on request.
            let (_temp, whole) = copy_to_compare(wc, "", Scope::Full, &never).unwrap();
            assert_eq!(files_in(&whole).len(), 5, "{vcs:?}");
            assert_eq!(unchanged_left_out(&whole), None, "{vcs:?}");
            assert_eq!(names(differing(wc, &whole)), all[..3], "{vcs:?}");
        });
    }

    /// Files that changed in a submodule are found in it, with the commit it is at; what is in a
    /// repository inside the folder that Git knows nothing about is new.
    #[test]
    fn changed_files_in_submodules_are_copied() {
        let d = tempfile::tempdir().unwrap();
        let Some(wc) = working_copy(Vcs::Git, d.path()) else {
            return;
        };
        let write = |name: &str, text: &str| std::fs::write(wc.join(name), text).unwrap();
        let git = |dir: &Path, args: &[&str]| assert_eq!(ran(dir, "git", args), Some(true));
        let other = d.path().join("other");
        std::fs::create_dir(&other).unwrap();
        git(&other, &["init", "-q"]);
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(other.join(name), "old\n").unwrap();
        }
        commit(Vcs::Git, &other);
        write("top.txt", "old\n");
        let from = other.to_str().unwrap();
        let add = ["submodule", "--quiet", "add", from, "in/sub"];
        git(
            &wc,
            &[&["-c", "protocol.file.allow=always"], &add[..]].concat(),
        );
        commit(Vcs::Git, &wc);

        let never = AtomicBool::new(false);
        let found = |path: &Path, scope| {
            let (_temp, copy) = copy_to_compare(path, "HEAD", scope, &never).unwrap();
            (differing(path, &copy), files_in(&copy))
        };
        let same = |path: &Path, changed: &[&str], copied: &[&str]| {
            let (names, files) = found(path, Scope::Changed);
            assert_eq!(names.keys().collect::<Vec<_>>(), changed);
            assert_eq!(files, copied);
            assert_eq!(found(path, Scope::Full).0, names);
        };
        same(&wc, &[], &[]);
        write("in/sub/a.txt", "new\n");
        same(&wc, &["in/sub/a.txt"], &["in/sub/a.txt"]);
        same(&wc.join("in"), &["sub/a.txt"], &["sub/a.txt"]);
        // Committed there, but not in the repository around it.
        commit(Vcs::Git, &wc.join("in/sub"));
        write("in/sub/b.txt", "new\n");
        write("in/sub/new.txt", "new\n");
        let both = ["in/sub/a.txt", "in/sub/b.txt"];
        same(&wc, &[&both[..], &["in/sub/new.txt"]].concat(), &both);

        let nested = wc.join("nested");
        std::fs::create_dir(&nested).unwrap();
        git(&nested, &["init", "-q"]);
        write("nested/.gitignore", "*.o\n");
        write("nested/x.o", "built\n");
        let (names, _) = found(&wc, Scope::Changed);
        assert!(names.contains_key("nested/.gitignore"), "{names:?}");
        assert_eq!(found(&wc, Scope::Full).0, names);
    }

    /// The files that a sparse checkout is without did not change.
    #[test]
    fn a_sparse_checkout_is_without_nothing() {
        let d = tempfile::tempdir().unwrap();
        let Some(wc) = working_copy(Vcs::Git, d.path()) else {
            return;
        };
        for name in ["in/a.txt", "out/b.txt"] {
            std::fs::create_dir_all(wc.join(name).parent().unwrap()).unwrap();
            std::fs::write(wc.join(name), "old\n").unwrap();
        }
        commit(Vcs::Git, &wc);
        if ran(&wc, "git", &["sparse-checkout", "set", "in"]) != Some(true) {
            return;
        }
        assert!(!wc.join("out").exists());
        let never = AtomicBool::new(false);
        let (_temp, copy) = copy_to_compare(&wc, "HEAD", Scope::Changed, &never).unwrap();
        assert_eq!(unchanged_left_out(&copy), Some(2));
        assert!(differing(&wc, &copy).is_empty());
    }

    /// xorshift64*: the same changes on every run and platform.
    pub(in crate::core) struct Rng(pub u64);

    impl Rng {
        pub fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
        }
    }

    /// Changes something in the working copy `wc`, or with `tell` what its version control system
    /// knows of it.
    pub(in crate::core) fn change(rng: &mut Rng, vcs: Vcs, wc: &Path, tell: bool) {
        const NAMES: [&str; 12] = [
            "a.txt",
            "b b.txt",
            "c@2.txt",
            "d%20.txt",
            "é.txt",
            "out.o",
            "x/a.txt",
            "x/y/b.txt",
            "x/y/out.o",
            "z/a.txt",
            "x/f",
            "f",
        ];
        let name = NAMES[rng.below(NAMES.len())];
        let at = wc.join(name);
        let clear = |at: &Path| {
            let _ = std::fs::remove_file(at);
            let _ = std::fs::remove_dir_all(at);
        };
        match rng.below(if tell { 12 } else { 10 }) {
            0..=4 => {
                clear(&at);
                std::fs::create_dir_all(at.parent().unwrap()).unwrap();
                std::fs::write(&at, format!("{}\n", rng.below(4))).unwrap();
            }
            5 | 6 => clear(&at),
            7 => clear(&wc.join(["x", "x/y", "z"][rng.below(3)])),
            // A folder in the place of a file.
            8 => {
                clear(&at);
                std::fs::create_dir_all(&at).unwrap();
                std::fs::write(at.join("in.txt"), "in\n").unwrap();
                std::fs::write(at.join("in.o"), "in\n").unwrap();
            }
            9 => {
                clear(&at);
                std::fs::create_dir_all(at.parent().unwrap()).unwrap();
                #[cfg(unix)]
                {
                    let up = "../".repeat(name.matches('/').count());
                    let to = ["b b.txt", "x", "nowhere", "../out"][rng.below(4)];
                    std::os::unix::fs::symlink(format!("{up}{to}"), &at).unwrap();
                }
            }
            // Something the system knows about and a compare does not see, or the other way.
            _ => {
                let (program, args): (_, &[&str]) = match (vcs, rng.below(3)) {
                    (Vcs::Git, 0) => ("git", &["add", "-A"]),
                    (Vcs::Git, 1) => ("git", &["rm", "-q", "-r", "-f", "--cached", "--", name]),
                    (Vcs::Git, _) => ("git", &["update-index", "--assume-unchanged", name]),
                    (Vcs::Mercurial, 0) => ("hg", &["addremove", "-q"]),
                    (Vcs::Mercurial, 1) => ("hg", &["forget", "-q", name]),
                    (Vcs::Mercurial, _) => ("hg", &["copy", "-q", "a.txt", "copied.txt"]),
                    (Vcs::Subversion, 0) => ("svn", &["add", "-q", "--force", "."]),
                    (Vcs::Subversion, 1) => ("svn", &["copy", "-q", "x", "copied"]),
                    (Vcs::Subversion, _) => ("svn", &["move", "-q", "a.txt", "moved.txt"]),
                };
                ran(wc, program, args);
            }
        }
    }

    /// Whatever was changed, committed and told to the version control system, a copy with the
    /// changed files only shows the same differences as a whole one, the first time and later on.
    #[test]
    fn the_changed_files_are_all_that_differ() {
        const DEEP: &str = "x/y";
        each_vcs(|vcs, wc| {
            let count = |name: &str| std::env::var(name).ok().and_then(|n| n.parse().ok());
            let first = count("OXIDEMERGE_TEST_SEED");
            let cases = first.map_or(count("OXIDEMERGE_TEST_CASES").unwrap_or(2), |_| 1);
            let never = AtomicBool::new(false);
            if vcs != Vcs::Subversion {
                let name = [".gitignore", ".hgignore"][usize::from(vcs == Vcs::Mercurial)];
                let syntax = ["", "syntax: glob\n"][usize::from(vcs == Vcs::Mercurial)];
                std::fs::write(wc.join(name), format!("{syntax}*.o\n")).unwrap();
            }
            commit(vcs, wc);
            for case in 0..cases {
                let seed: u64 = first.unwrap_or(1) + case;
                let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
                for _ in 0..12 {
                    change(&mut rng, vcs, wc, true);
                }
                commit(vcs, wc);
                let check = |path: &Path, rev: &str, copy: &Path, when: &str| {
                    let changed = differing(path, copy);
                    let whole = copy_to_compare(path, rev, Scope::Full, &never);
                    // A folder that is only added is an error there, and all new here.
                    if vcs == Vcs::Subversion && whole.is_err() {
                        let names: Vec<_> = changed.into_keys().collect();
                        assert_eq!(names, files_in(path), "seed {seed} {rev:?}");
                        return;
                    }
                    let whole = whole.unwrap();
                    let whole = differing(path, &whole.1);
                    // A link that did not change can lead to what did, which is listed itself.
                    let told =
                        |name: &String| changed.contains_key(name) || path.join(name).is_symlink();
                    let missing: Vec<_> = whole.keys().filter(|name| !told(name)).collect();
                    let more: Vec<_> = (changed.iter())
                        .filter(|(name, status)| whole.get(*name) != Some(status))
                        .collect();
                    let about = format!("{vcs:?} seed {seed} {when} {rev:?} {}", path.display());
                    assert!(
                        missing.is_empty(),
                        "{about}: without {missing:?} of {whole:?}"
                    );
                    assert!(more.is_empty(), "{about}: {more:?}, not {whole:?}");
                };
                for _ in 0..5 {
                    change(&mut rng, vcs, wc, true);
                }
                let revs: &[&str] = match vcs {
                    Vcs::Git => &["HEAD", "HEAD~1"],
                    Vcs::Mercurial => &[".", ".^"],
                    Vcs::Subversion => &["BASE", "PREV"],
                };
                let deep = wc.join(DEEP);
                let mut kept = Vec::new();
                for rev in revs {
                    // `PREV` is the one before a file changed; that of the folder is a number.
                    let rev = match *rev {
                        "PREV" => (1 + case).to_string(),
                        rev => rev.to_owned(),
                    };
                    for path in [wc, &deep] {
                        let copied = copy_to_compare(path, &rev, Scope::Changed, &never);
                        let Ok((temp, copy)) = copied else {
                            // Not there, or a file, on one side or on both.
                            let whole = copy_to_compare(path, &rev, Scope::Full, &never);
                            assert!(whole.is_err(), "{vcs:?} seed {seed} {rev}");
                            continue;
                        };
                        if path.is_dir() {
                            check(path, &rev, &copy, "first");
                            kept.push((path.to_path_buf(), rev.clone(), temp, copy));
                        }
                    }
                }
                for _ in 0..3 {
                    // To copy or move files with `svn` changes what `BASE` is.
                    change(&mut rng, vcs, wc, vcs != Vcs::Subversion);
                }
                for (path, rev, _temp, copy) in &kept {
                    if path.is_dir() {
                        // A name that moves stays at the revision that was copied.
                        check(path, rev, copy, "again");
                    }
                }
            }
        });
    }
}
