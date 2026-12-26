//! Copies of a folder in two revisions that have only the files that are not the same in both. The
//! version control system says which those are, as it does for its own `diff`.
//!
//! What it says may be more than differs: files that turn out to be the same once they are copied
//! are left to the caller, as after two whole copies. Where the system cannot tell, or not for all
//! that is in the folder, making the copies fails and both revisions are copied whole.

use super::changed::*;
use super::*;
use std::collections::{BTreeSet, HashSet};

/// Folder `path` in each of two revisions, without the files that are the same in both.
pub struct Between {
    /// The temporary folder of each copy, and the copy.
    pub copies: [(tempfile::TempDir, PathBuf); 2],
    /// The files known to be the same. One of them is in a copy still when a link leads to it.
    pub unchanged: Vec<String>,
}

/// What two revisions have in a folder.
struct Found {
    /// The files of each.
    names: [Vec<String>; 2],
    /// Those that may not be the same, relative to the same folder, on either side.
    changed: HashSet<String>,
}

impl Found {
    /// `names`, of which `told` are not the same; nor are those that only one side has.
    fn new(names: [Vec<String>; 2], told: impl IntoIterator<Item = String>) -> Result<Found> {
        ensure_apart(
            &std::env::temp_dir(),
            names.iter().flatten().map(String::as_str),
        )?;
        let mut changed: HashSet<String> = told.into_iter().collect();
        {
            let [left, right] = names.each_ref().map(|side| side.iter().collect());
            let (left, right): (HashSet<_>, HashSet<_>) = (left, right);
            // Else a name was read in two ways, and the file would be missed.
            let listed = |name: &&String| left.contains(*name) || right.contains(*name);
            if let Some(name) = changed.iter().find(|name| !listed(name)) {
                bail!("{name} changed and is not listed");
            }
            changed.extend(left.symmetric_difference(&right).map(|&name| name.clone()));
        }
        Ok(Found { names, changed })
    }

    /// The files of the side `side` that may not be the same on the other.
    fn there(&self, side: usize) -> Vec<String> {
        let names = self.names[side].iter();
        let there = names.filter(|name| self.changed.contains(*name));
        there.cloned().collect()
    }

    fn unchanged(&self) -> impl Iterator<Item = &String> {
        let names = self.names[0].iter();
        names.filter(|name| !self.changed.contains(*name))
    }
}

/// Both of what `work` does for each side, at the same time.
pub(in crate::core) fn both<T: Send>(work: impl Fn(usize) -> Result<T> + Sync) -> Result<[T; 2]> {
    std::thread::scope(|s| {
        let left = s.spawn(|| work(0));
        let right = work(1);
        let left = left.join();
        let left = left.unwrap_or_else(|_| Err(anyhow::anyhow!("reading a revision failed")));
        Ok([left?, right?])
    })
}

/// Folder `path` in both of `revs`, which are numbers or ids or, with Subversion, a place at a
/// number or a word for what the working copy has.
pub fn copies(vcs: Vcs, path: &Path, revs: [&str; 2], cancel: &AtomicBool) -> Result<Between> {
    match vcs {
        Vcs::Git => bail!("Git compares two commits itself"),
        Vcs::Subversion => svn(path, revs, cancel),
        Vcs::Mercurial => hg(path, revs, cancel),
    }
}

fn hg(path: &Path, revs: [&str; 2], cancel: &AtomicBool) -> Result<Between> {
    let revs = [hg_rev(revs[0])?, hg_rev(revs[1])?];
    let (root, rel) = hg_locate(path, Repo::Trusted)?;
    let folder = (root.as_path(), rel.as_str());
    let (files, told) = std::thread::scope(|s| {
        let args = ["status", &revs[0], &revs[1], "-mar", "-n"];
        let told = s.spawn(move || hg_list(folder, &args, &[], cancel));
        let files = both(|side| hg_files(folder, &revs[side], cancel));
        (files, told.join().expect("Mercurial is only read"))
    });
    let [left, right] = files?;
    let subrepos = [left.1, right.1];
    let found = Found::new([left.0, right.0], told?)?;
    let copies = both(|side| {
        let files = (&found.names[side][..], subrepos[side]);
        hg_some(folder, &revs[side], files, found.there(side), cancel)
    })?;
    let unchanged = found.unchanged();
    Ok(Between {
        unchanged: unchanged
            .filter_map(|name| git::within_folder(&rel, name))
            .collect(),
        copies,
    })
}

/// The property that gives a folder of Subversion files from elsewhere.
const SVN_EXTERNALS: &str = "svn:externals";

fn svn(path: &Path, revs: [&str; 2], cancel: &AtomicBool) -> Result<Between> {
    let cwd = git::canonical_path(path)?;
    let from = both(|side| svn_from(path, &cwd, revs[side], cancel))?;
    let [left, right] = from.map(|(from, is_place)| {
        let of_folder = matches!(from, SvnFrom::Base);
        (from, is_place || of_folder)
    });
    let base = [&left.0, &right.0].map(|from| matches!(from, SvnFrom::Base));
    // What the working copy has is compared with a revision of the very folder only.
    let place = [(&left, base[1]), (&right, base[0])];
    anyhow::ensure!(
        base != [true, true] && !place.iter().any(|(side, other)| side.1 && *other),
        "Subversion compares no such two"
    );
    let from = [left.0, right.0];
    let names = |side: usize| match &from[side] {
        SvnFrom::Url(url, at) => svn_files(&cwd, url, at, cancel),
        SvnFrom::Base => svn_base_files(&cwd, cancel),
    };
    let (names, told, elsewhere) = std::thread::scope(|s| {
        let told = s.spawn(|| svn_diff(&cwd, &from, cancel));
        // The property of a folder can name others from where the folder is: the same in another
        // place, it can be of other files.
        let elsewhere = s.spawn(|| match &from {
            [SvnFrom::Url(left, _), SvnFrom::Url(right, _)] if left != right => both(|side| {
                let all = [String::new()];
                svn_has_externals(&cwd, &from[side], (&all, true), cancel)
            }),
            _ => Ok([false, false]),
        });
        let read = "svn is only read";
        (
            both(names),
            told.join().expect(read),
            elsewhere.join().expect(read),
        )
    });
    let (names, told) = (names?, told?);
    // Those of a folder that did not change are the same on both sides.
    let mut externals = elsewhere?.contains(&true);
    let folders = |of: &[&str]| -> Vec<String> {
        let folders = told.iter().filter(|one| one.props == "dir");
        let folders = folders.filter(|one| of.contains(&&one.item[..]));
        folders.map(|one| one.path.clone()).collect()
    };
    let inside = |name: &str, folder: &str| {
        let rest = name.strip_prefix(folder);
        rest.is_some_and(|rest| rest.starts_with('/'))
    };
    // Each folder that is new or gone, but for those in another one.
    let mut tops: Vec<String> = Vec::new();
    let mut sorted = folders(&["added", "deleted", "replaced"]);
    sorted.sort_by(|a, b| a.split('/').cmp(b.split('/')));
    for folder in sorted {
        let within = |top: &String| *top == folder || inside(&folder, top);
        if !tops.last().is_some_and(within) {
            tops.push(folder);
        }
    }
    let in_whole = |name: &str| {
        let mut above = name.match_indices('/').map(|(at, _)| &name[..at]);
        above.find_map(|folder| tops.iter().find(|top| *top == folder))
    };
    let files = told.iter().filter(|one| one.props != "dir");
    let mut changed: HashSet<String> = files.map(|one| one.path.clone()).collect();
    let all = names.iter().flatten();
    changed.extend(all.filter(|name| in_whole(name).is_some()).cloned());
    let found = Found::new(names, changed)?;

    // A folder that is on one side only is copied at once.
    let there = [0, 1].map(|side| {
        let there = found.there(side).into_iter();
        let there = there.map(|name| in_whole(&name).cloned().unwrap_or(name));
        there.collect::<BTreeSet<String>>().into_iter().collect()
    });
    let there: [Vec<String>; 2] = there;
    if !externals {
        externals = both(|side| {
            let whole = folders(&[["deleted", "added"][side], "replaced"]);
            // Of these, the properties are not the same.
            let other = folders(&["none", "modified"]);
            Ok(
                svn_has_externals(&cwd, &from[side], (&whole, true), cancel)?
                    || svn_has_externals(&cwd, &from[side], (&other, false), cancel)?,
            )
        })?
        .contains(&true);
    }
    anyhow::ensure!(!externals, "the folder has externals");
    let most = there.iter().map(Vec::len).max();
    anyhow::ensure!(most <= Some(MANY_SVN_FILES), "too many files for one each");
    Ok(Between {
        copies: both(|side| svn_some(&cwd, &from[side], &there[side], cancel))?,
        unchanged: found.unchanged().cloned().collect(),
    })
}

/// The files in the folder `url` of the repository at revision `at`.
fn svn_files(cwd: &Path, url: &str, at: &str, cancel: &AtomicBool) -> Result<Vec<String>> {
    let target = format!("{url}@{at}");
    if !cfg!(windows) {
        let args = ["list", "-R", "-r", at, "--", &target];
        let told = tool_text(&super::svn(cwd, &args, cancel)?);
        // Letters that it could not write are written as numbers.
        if !told.contains("{U+") && !told.contains("?\\") {
            let files = told.lines().filter(|name| !name.ends_with('/'));
            return Ok(files.map(str::to_owned).collect());
        }
    }
    // Says more of each file, which takes longer.
    let args = ["list", "-R", "--xml", "-r", at, "--", &target];
    svn_listed(&tool_text(&super::svn(cwd, &args, cancel)?))
}

/// The files of `svn list --xml`.
fn svn_listed(xml: &str) -> Result<Vec<String>> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(xml.trim_start_matches('\u{feff}'));
    let (mut files, mut name) = (Vec::new(), None);
    let mut is_file = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => match e.name().as_ref() {
                "entry" => is_file = xml_attr(&e, "kind").as_deref() == Some("file"),
                "name" => name = Some(String::new()),
                _ => {}
            },
            Ok(Event::Text(t)) => {
                if let Some(name) = &mut name {
                    name.push_str(&t.xml10_content());
                }
            }
            Ok(Event::GeneralRef(r)) => {
                let text = quick_xml::escape::resolve_xml_entity(&r);
                if let Some(name) = &mut name {
                    name.push_str(text.context("svn list: a name has a character by number")?);
                }
            }
            Ok(Event::End(e)) if e.name().as_ref() == "name" => {
                files.extend(name.take().filter(|_| is_file));
            }
            Ok(Event::Eof) => return Ok(files),
            Err(e) => bail!("svn list: {e}"),
            _ => {}
        }
    }
}

/// The files that the working copy `cwd` has from the repository, whatever was done to them since.
fn svn_base_files(cwd: &Path, cancel: &AtomicBool) -> Result<Vec<String>> {
    let args = ["status", "--xml", "-v", "--", ".@"];
    let status = parse_svn_changes(&tool_text(&super::svn(cwd, &args, cancel)?))?;
    let mut names = Vec::new();
    for one in status {
        let known = !matches!(&one.item[..], "external" | "replaced" | "incomplete");
        // What was copied here and not committed yet counts as there in an export of `BASE`.
        let known = known && !one.switched && !one.copied;
        anyhow::ensure!(known, "{}: {}", one.path, one.item);
        if matches!(&one.item[..], "added" | "unversioned" | "ignored" | "none") {
            continue;
        }
        let name = git::with_slashes(Path::new(&one.path));
        let folder = std::fs::symlink_metadata(cwd.join(&name)).is_ok_and(|m| m.is_dir());
        // Another thing in its place says nothing of what it was.
        if name != "." && !name.is_empty() && !(folder && one.item != "obstructed") {
            names.push(name);
        }
    }
    // A folder that is not there any more is one by what is in it.
    let folders: HashSet<String> = names
        .iter()
        .flat_map(|name| name.match_indices('/').map(|(at, _)| name[..at].to_owned()))
        .collect();
    names.retain(|name| !folders.contains(name));
    Ok(names)
}

/// What Subversion lists as changed between two sides, relative to the folder.
fn svn_diff(cwd: &Path, from: &[SvnFrom; 2], cancel: &AtomicBool) -> Result<Vec<SvnStatus>> {
    let number = |from: &SvnFrom| match from {
        SvnFrom::Url(_, at) => at.clone(),
        SvnFrom::Base => "BASE".into(),
    };
    let revs = format!("{}:{}", number(&from[0]), number(&from[1]));
    let places = from.each_ref().map(|from| match from {
        SvnFrom::Url(url, at) => Some((url, format!("{url}@{at}"))),
        SvnFrom::Base => None,
    });
    let args = match &places {
        [Some((_, old)), Some((_, new))] => vec!["--old", old, "--new", new],
        _ => vec!["-r", &revs, "--", ".@"],
    };
    let args = [&["diff", "--summarize", "--xml"], &args[..]].concat();
    let mut told = parse_svn_changes(&tool_text(&super::svn(cwd, &args, cancel)?))?;
    for one in &mut told {
        one.path = match &places {
            [Some((url, _)), Some(_)] => {
                let name = one.path.strip_prefix(url.as_str());
                let name = name.with_context(|| format!("svn diff: {}", one.path))?;
                decode_url_path(name.trim_start_matches('/'))?
            }
            _ => git::with_slashes(Path::new(&one.path)),
        };
        if one.path == "." {
            one.path.clear();
        }
    }
    Ok(told)
}

/// Whether `folders` of a side, or with `deep` the folders in them as well, have files from
/// elsewhere. An empty name is the folder compared.
fn svn_has_externals(
    cwd: &Path,
    from: &SvnFrom,
    (folders, deep): (&[String], bool),
    cancel: &AtomicBool,
) -> Result<bool> {
    // Those of the working copy are in its status.
    let SvnFrom::Url(url, at) = from else {
        return Ok(false);
    };
    let targets: Vec<String> = (folders.iter())
        .map(|name| match &name[..] {
            "" => format!("{url}@{at}"),
            name => format!("{url}/{}@{at}", encode_url_path(name)),
        })
        .collect();
    // A command takes only so much.
    for targets in targets.chunks(50) {
        let mut args = match deep {
            true => vec!["propget", "-R", "--xml", SVN_EXTERNALS, "--"],
            // Asked for a property that a folder does not have, it fails.
            false => vec!["proplist", "--xml", "--"],
        };
        args.extend(targets.iter().map(String::as_str));
        let told = tool_text(&super::svn(cwd, &args, cancel)?);
        if told.contains(&format!("name=\"{SVN_EXTERNALS}\"")) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
pub(in crate::core) mod tests {
    use super::super::changed::tests::*;
    use super::*;
    use crate::core::revisions::{capture, Capture, Provider, Request, Scope};
    use std::collections::BTreeMap;

    static NEVER: AtomicBool = AtomicBool::new(false);

    /// The files and links in folder `dir`, with what each holds or leads to.
    fn held(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        let names = files_in(dir).into_iter();
        let read = |name: &String| {
            let at = dir.join(name);
            match std::fs::read_link(&at) {
                Ok(to) => format!("link to {}", to.display()).into_bytes(),
                Err(_) => std::fs::read(&at).unwrap(),
            }
        };
        names.map(|name| (name.clone(), read(&name))).collect()
    }

    fn captured(
        (provider, path): (Provider, &Path),
        [left, right]: [&str; 2],
        scope: Scope,
    ) -> Result<Capture> {
        let request = Request {
            provider,
            path: path.to_path_buf(),
            left: left.into(),
            right: right.into(),
            scope,
            ..Request::default()
        };
        capture(&request, &NEVER)
    }

    /// Compares folder `path` in `revs` with the changed files only, and says what is not as with
    /// all of them. Without the folder on both sides there is nothing to tell.
    fn check(path: &Path, revs: [&str; 2], about: &str) -> Option<Capture> {
        check_in((Provider::Auto, path), revs, about)
    }

    /// [`check`] for a folder of the system named.
    pub(in crate::core) fn check_in(
        place: (Provider, &Path),
        revs: [&str; 2],
        about: &str,
    ) -> Option<Capture> {
        let about = format!("{about} {revs:?} {}", place.1.display());
        let some = captured(place, revs, Scope::Changed);
        let all = match captured(place, revs, Scope::Full) {
            Ok(all) => all,
            Err(e) => {
                assert!(some.is_err(), "{about}: only all files fail: {e:#}");
                return None;
            }
        };
        let some = some.unwrap_or_else(|e| panic!("{about}: {e:#}"));
        assert_eq!(some.pins, all.pins, "{about}");
        let label = |of: &Capture| of.sides.each_ref().map(|side| side.label.clone());
        assert_eq!(label(&some), label(&all), "{about}");
        // A link that did not change can lead out by way of one that did, which is told itself.
        let mut skipped_differ = all.skipped_differ.clone();
        skipped_differ.retain(|name| !some.unchanged().contains(name));
        assert_eq!(some.skipped_differ, skipped_differ, "{about}");
        if !all.paths.iter().all(|copy| copy.is_dir()) {
            return None;
        }
        let whole = all.paths.each_ref().map(|copy| held(copy));
        let copied = some.paths.each_ref().map(|copy| held(copy));
        let names: BTreeSet<&String> = whole.iter().flat_map(BTreeMap::keys).collect();
        let (mut differ, mut links) = (0, 0);
        let mut same = BTreeSet::new();
        for name in &names {
            let [left, right] = whole.each_ref().map(|side| side.get(*name));
            if left == right {
                same.insert(name.as_str());
                continue;
            }
            differ += 1;
            let is_link = |held: Option<&Vec<u8>>| held.is_some_and(|h| h.starts_with(b"link to"));
            links += usize::from(is_link(left) || is_link(right));
            for (copied, whole) in copied.iter().zip([left, right]) {
                assert_eq!(copied.get(*name), whole, "{about}: {name}");
            }
        }
        // What is there besides is what a link leads to, and is on both sides as it was.
        let unchanged: BTreeSet<&str> = some.unchanged().iter().map(String::as_str).collect();
        for (copied, whole) in copied.iter().zip(&whole) {
            for (name, held) in copied {
                assert_eq!(whole.get(name), Some(held), "{about}: {name}");
                assert!(!unchanged.contains(name.as_str()), "{about}: {name}");
                let extra = same.contains(name.as_str());
                assert!(!extra || links > 0, "{about}: {name} is the same");
            }
        }
        for name in &same {
            let there = copied.each_ref().map(|side| side.contains_key(*name));
            let told = unchanged.contains(name);
            assert!(there == [!told; 2], "{about}: {name} {there:?} {told}");
        }
        // Links that lead out are told when they changed, else counted.
        for name in &some.skipped {
            assert!(all.skipped.contains(name), "{about}: {name}");
        }
        for name in unchanged.iter().filter(|name| !same.contains(*name)) {
            assert!(all.skipped.iter().any(|s| s == name), "{about}: {name}");
        }
        for name in &all.skipped {
            let told = some.skipped.contains(name) || unchanged.contains(name.as_str());
            assert!(told, "{about}: {name}");
        }
        let omitted = some.unchanged_omitted;
        assert_eq!(omitted, Some(some.unchanged().len()), "{about}");
        assert!(differ > 0 || links == 0, "{about}");
        Some(some)
    }

    fn each_vcs(test: fn(Vcs, &Path)) {
        std::thread::scope(|s| {
            for vcs in [Vcs::Subversion, Vcs::Mercurial] {
                s.spawn(move || {
                    let d = tempfile::tempdir().unwrap();
                    if let Some(wc) = working_copy(vcs, d.path()) {
                        test(vcs, &wc);
                    }
                });
            }
        });
    }

    /// Whatever two revisions have, copies with the changed files only are the same as whole ones
    /// without those that did not change.
    #[test]
    fn the_changed_files_of_two_revisions_are_all_that_differ() {
        each_vcs(|vcs, wc| {
            let count = |name: &str| std::env::var(name).ok().and_then(|n| n.parse().ok());
            let first: Option<u64> = count("OXIDEMERGE_TEST_SEED");
            let cases = first.map_or(count("OXIDEMERGE_TEST_CASES").unwrap_or(2), |_| 1);
            let folder = |path: &Path, rev: &str| {
                matches!(revision_node(vcs, path, rev, &NEVER), Ok(Some(true)))
            };
            for case in 0..cases {
                let seed = first.unwrap_or(1) + case;
                let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
                let mut revs = Vec::new();
                for step in 0..3 {
                    for _ in 0..[12, 4, 7][step] {
                        change(&mut rng, vcs, wc, true);
                    }
                    if vcs == Vcs::Subversion && step > 0 {
                        // Another property of a file, or of a folder.
                        let name = ["a.txt", "x/a.txt", "x", "."][rng.below(4)];
                        let value = rng.below(9).to_string();
                        ran(wc, "svn", &["propset", "-q", "some:thing", &value, name]);
                    }
                    commit(vcs, wc);
                    let last = ["HEAD", "."][usize::from(vcs == Vcs::Mercurial)];
                    revs.push(pin(vcs, wc, last, &NEVER).unwrap());
                }
                let revs: Vec<String> = revs.into_iter().flatten().collect();
                let about = format!("{vcs:?} seed {seed}");
                let deep = wc.join("x");
                for (path, left, right) in [
                    (wc, 0, 1),
                    (wc, 2, 0),
                    (wc, 1, 1),
                    (&deep, 1, 2),
                    (&deep, 2, 0),
                ] {
                    let pair = [&revs[left][..], &revs[right]];
                    check(path, pair, &about);
                    // Not by way of two whole copies.
                    if pair.iter().all(|rev| folder(path, rev)) {
                        let direct = copies(vcs, path, pair, &NEVER);
                        assert!(
                            direct.is_ok(),
                            "{about} {pair:?}: {:#}",
                            direct.err().unwrap()
                        );
                    }
                }
                if vcs == Vcs::Subversion {
                    for _ in 0..4 {
                        change(&mut rng, vcs, wc, true);
                    }
                    for pair in [["BASE", &revs[0]], [&revs[1], "BASE"], ["BASE", "HEAD"]] {
                        check(wc, pair, &about);
                    }
                }
            }
        });
    }

    /// Writes `text` to file `name` of the working copy.
    fn write(wc: &Path, name: &str, text: &str) {
        let file = wc.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    /// The first two revisions, as each system calls them.
    fn first_two(vcs: Vcs) -> [&'static str; 2] {
        match vcs {
            Vcs::Mercurial => ["0", "1"],
            _ => ["1", "2"],
        }
    }

    /// Only what changed is taken out of the repository.
    #[test]
    fn files_that_did_not_change_are_not_copied() {
        each_vcs(|vcs, wc| {
            // Mercurial takes no name on Windows that the code page of the system cannot spell, and
            // which that is depends on the machine. It then commits none of the files.
            let odd = match vcs {
                Vcs::Mercurial if cfg!(windows) => "x y.txt",
                _ => "é 中.txt",
            };
            for name in ["same.txt", "in/same.txt", "in/a.txt", "gone.txt", odd] {
                write(wc, name, "old\n");
            }
            commit(vcs, wc);
            for name in ["in/a.txt", odd, "new/b.txt"] {
                write(wc, name, "new\n");
            }
            std::fs::remove_file(wc.join("gone.txt")).unwrap();
            commit(vcs, wc);
            let revs = first_two(vcs);
            let between = copies(vcs, wc, revs, &NEVER).unwrap();
            let there = between.copies.each_ref().map(|(_, copy)| files_in(copy));
            let left = ["gone.txt", "in/a.txt", odd];
            let right = ["in/a.txt", "new/b.txt", odd];
            assert_eq!(
                there,
                [left, right].map(|names| names.map(String::from).to_vec())
            );
            let mut unchanged = between.unchanged;
            unchanged.sort();
            assert_eq!(unchanged, ["in/same.txt", "same.txt"], "{vcs:?}");
            check(wc, revs, "").unwrap();
            // The folder alone, whose own name is not part of the paths.
            let inner = check(&wc.join("in"), revs, "").unwrap();
            assert_eq!(inner.unchanged(), ["same.txt"], "{vcs:?}");
        });
    }

    /// The two ways to list the files of a revision give the same names.
    #[test]
    fn subversion_files_are_listed_as_they_are_named() {
        let d = tempfile::tempdir().unwrap();
        let Some(wc) = working_copy(Vcs::Subversion, d.path()) else {
            return;
        };
        let names = [
            "a & b.txt",
            "in/c@2 %41.txt",
            "in/deep/it's.txt",
            "é 中.txt",
        ];
        for name in names {
            write(&wc, name, "1\n");
        }
        commit(Vcs::Subversion, &wc);
        let (from, _) = svn_from(&wc, &wc, "1", &NEVER).unwrap();
        let SvnFrom::Url(url, at) = from else {
            panic!("{from:?}");
        };
        let sorted = |mut names: Vec<String>| {
            names.sort();
            names
        };
        let target = format!("{url}@{at}");
        let args = ["list", "-R", "--xml", "-r", &at, "--", &target];
        let xml = svn_listed(&tool_text(&super::super::svn(&wc, &args, &NEVER).unwrap()));
        assert_eq!(sorted(xml.unwrap()), names);
        assert_eq!(sorted(svn_files(&wc, &url, &at, &NEVER).unwrap()), names);
        assert_eq!(sorted(svn_base_files(&wc, &NEVER).unwrap()), names);
        assert!(
            svn_listed("<list><entry kind=\"file\"><name>a&#13;</name></entry></list>").is_err()
        );
    }

    /// A compare follows a link that changed to a file that did not.
    #[cfg(unix)]
    #[test]
    fn what_a_changed_link_leads_to_is_copied() {
        use std::os::unix::fs::symlink;
        each_vcs(|vcs, wc| {
            for name in ["a.txt", "b.txt", "in/c.txt", "same.txt"] {
                write(wc, name, name);
            }
            symlink("c.txt", wc.join("in/by-way")).unwrap();
            symlink("a.txt", wc.join("l")).unwrap();
            symlink("same.txt", wc.join("unchanged")).unwrap();
            commit(vcs, wc);
            std::fs::remove_file(wc.join("l")).unwrap();
            symlink("in/by-way", wc.join("l")).unwrap();
            commit(vcs, wc);
            let got = check(wc, first_two(vcs), "").unwrap();
            // The same files on both sides, else they were shown as being on one side only.
            for copy in &got.paths {
                assert_eq!(files_in(copy), ["a.txt", "in/by-way", "in/c.txt", "l"]);
            }
            let read = got
                .paths
                .each_ref()
                .map(|copy| std::fs::read_to_string(copy.join("l")));
            assert_eq!(read.map(Result::unwrap), ["a.txt", "in/c.txt"], "{vcs:?}");
            assert_eq!(
                got.unchanged(),
                ["b.txt", "same.txt", "unchanged"],
                "{vcs:?}"
            );
        });
    }

    /// What Subversion does not list, or not all at once, is found by way of whole copies.
    #[test]
    fn subversion_folders_with_more_than_their_own_files_are_compared_whole() {
        let d = tempfile::tempdir().unwrap();
        let Some(wc) = working_copy(Vcs::Subversion, d.path()) else {
            return;
        };
        let svn_ok = super::super::tests::svn_ok;
        write(&wc, "lib/one.txt", "1\n");
        write(&wc, "main/a.txt", "1\n");
        write(&wc, "main/deep/b.txt", "1\n");
        commit(Vcs::Subversion, &wc);
        let set = |value: &str, at: &str| svn_ok(&wc, &["propset", "-q", SVN_EXTERNALS, value, at]);
        // Files from elsewhere that come with a revision, and those of another one of them.
        set("^/lib@1 from", "main/deep");
        svn_ok(&wc, &["commit", "-q", "-m", "message"]);
        write(&wc, "lib/one.txt", "2\n");
        svn_ok(&wc, &["commit", "-q", "-m", "message"]);
        set("^/lib@3 from", "main/deep");
        svn_ok(&wc, &["commit", "-q", "-m", "message"]);
        svn_ok(&wc, &["update", "-q"]);
        let main = wc.join("main");
        for pair in [["1", "2"], ["2", "4"], ["4", "2"], ["3", "BASE"]] {
            check(&main, pair, "externals");
        }
        let told = copies(Vcs::Subversion, &main, ["2", "4"], &NEVER)
            .err()
            .unwrap();
        assert!(told.to_string().contains("externals"), "{told:#}");
        // Nothing is said of a property that did not change, whose files may not have either.
        assert!(copies(Vcs::Subversion, &main, ["2", "3"], &NEVER).is_ok());

        // Two places, where one can be a copy of the other.
        svn_ok(&wc, &["copy", "-q", "main", "branch"]);
        svn_ok(
            &wc,
            &["propdel", "-q", SVN_EXTERNALS, "main/deep", "branch/deep"],
        );
        write(&wc, "branch/a.txt", "2\n");
        write(&wc, "branch/new @ %41.txt", "2\n");
        svn_ok(&wc, &["add", "-q", "branch/new @ %41.txt@"]);
        svn_ok(&wc, &["commit", "-q", "-m", "message"]);
        svn_ok(&wc, &["update", "-q"]);
        let places = ["^/main@5", "^/branch@5"];
        let got = check(&main, places, "places").unwrap();
        assert_eq!(got.unchanged(), ["deep/b.txt"]);
        assert!(copies(Vcs::Subversion, &main, places, &NEVER).is_ok());

        // Each one by itself would take longer than all of them.
        for i in 0..=MANY_SVN_FILES {
            write(&wc, &format!("main/many/{}/{i}.txt", i % 3), "1\n");
            write(&wc, &format!("branch/{i}.txt"), "1\n");
        }
        commit(Vcs::Subversion, &wc);
        let got = check(&main, ["5", "6"], "a new folder").unwrap();
        assert!(got.unchanged().len() == 2, "{:?}", got.unchanged());
        assert!(copies(Vcs::Subversion, &main, ["5", "6"], &NEVER).is_ok());
        let branch = wc.join("branch");
        check(&branch, ["5", "6"], "many").unwrap();
        assert!(copies(Vcs::Subversion, &branch, ["5", "6"], &NEVER).is_err());
    }

    /// A subrepository is not in a copy, and is told when it changed or not.
    #[test]
    fn mercurial_subrepositories_are_told_as_with_all_files() {
        let d = tempfile::tempdir().unwrap();
        let Some(wc) = working_copy(Vcs::Mercurial, d.path()) else {
            return;
        };
        let hg = |dir: &Path, args: &[&str]| assert_eq!(ran(dir, "hg", args), Some(true));
        let sub = wc.join("in/sub");
        std::fs::create_dir_all(&sub).unwrap();
        hg(&sub, &["init"]);
        write(&sub, "s.txt", "1\n");
        hg(&sub, &["commit", "-q", "-A", "-u", "t", "-m", "message"]);
        write(&wc, ".hgsub", "in/sub = in/sub\n");
        write(&wc, "in/a.txt", "1\n");
        commit(Vcs::Mercurial, &wc);
        write(&wc, "in/a.txt", "2\n");
        commit(Vcs::Mercurial, &wc);
        write(&sub, "s.txt", "2\n");
        hg(&sub, &["commit", "-q", "-u", "t", "-m", "message"]);
        commit(Vcs::Mercurial, &wc);
        for path in [wc.clone(), wc.join("in")] {
            for (pair, differ) in [(["0", "1"], 0), (["1", "2"], 1), (["0", "2"], 1)] {
                let Some(got) = check(&path, pair, "subrepository") else {
                    panic!("{pair:?}");
                };
                assert_eq!(got.skipped.len(), 1, "{pair:?} {:?}", got.skipped);
                assert_eq!(got.skipped_differ.len(), differ, "{pair:?}");
                assert!(copies(Vcs::Mercurial, &path, pair, &NEVER).is_ok());
            }
        }
    }
}
