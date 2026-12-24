//! A Subversion side given by its place in the repository rather than as a revision of the
//! working copy's own path: a tag or a branch, such as `^/tags/1.0`, `^/branches/2.x@1234` or the
//! whole URL.
//!
//! The place has to be in the repository of the working copy that is compared. A project file or a
//! job could otherwise send `svn`, and the sign-in it has stored, to any server it names.
use super::*;
use anyhow::ensure;

/// A file or folder in the repository, at a revision.
#[derive(Debug, PartialEq)]
pub(super) struct Place {
    /// A folder of the working copy, which `svn` is started in.
    cwd: PathBuf,
    /// Without a peg, and safe to give one.
    url: String,
    /// A number, a date in braces or `HEAD`.
    rev: String,
}

/// Whether `spec` names a place in the repository and not a revision.
pub(super) fn names_place(spec: &str) -> bool {
    let spec = spec.trim();
    spec.starts_with("^/") || spec.contains("://")
}

/// The place and the revision of `spec`: what is after the last `@` of its last step, if that can
/// be a revision. Subversion itself takes any last `@` for one.
fn split_peg(spec: &str) -> Result<(&str, &str)> {
    let name = spec.rfind('/').map_or(0, |i| i + 1);
    let Some(at) = spec[name..].rfind('@').map(|i| name + i) else {
        return Ok((spec, "HEAD"));
    };
    let (place, rev) = (&spec[..at], &spec[at + 1..]);
    let number = rev.strip_prefix('r').unwrap_or(rev);
    let is_number = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
    let is_date = rev.starts_with('{') && rev.ends_with('}');
    match rev {
        // As `svn` has it, a name with an `@` is written with another one after it.
        "" | "HEAD" => Ok((place, "HEAD")),
        _ if is_number => Ok((place, number)),
        _ if is_date => Ok((place, rev)),
        "BASE" | "COMMITTED" | "PREV" => bail!("{spec}: {rev} needs the working-copy path"),
        _ => bail!("{spec}: after @ comes a revision number, a date in braces or HEAD"),
    }
}

/// `place` in the repository at `root`, or an error for one outside it.
fn url_of(place: &str, root: &str) -> Result<String> {
    let root = url::Url::parse(root.trim()).with_context(|| format!("svn url {root}"))?;
    // Encoded as the place is below, or a root with an `@` would not be found in it.
    let base = encode_at_in_path(root.as_str().trim_end_matches('/'));
    // Reading it as a URL encodes what is not ASCII and takes out `..`, before it is looked at.
    let whole = match place.strip_prefix("^/") {
        Some(below) => format!("{base}/{}", below.replace('?', "%3F").replace('#', "%23")),
        None => place.replace('?', "%3F").replace('#', "%23"),
    };
    let url = url::Url::parse(&encode_at_in_path(&whole)).with_context(|| place.to_owned())?;
    let text = url.as_str().trim_end_matches('/');
    let below = text.strip_prefix(&base);
    ensure!(
        below.is_some_and(|rest| rest.is_empty() || rest.starts_with('/')),
        "{} is not in the repository of the working copy ({})",
        without_sign_in(place),
        without_sign_in(&base)
    );
    Ok(text.to_owned())
}

/// `url` without the name and password it may have before the server, for a message.
fn without_sign_in(url: &str) -> String {
    let start = url.find("://").map_or(0, |i| i + 3);
    let end = url[start..].find('/').map_or(url.len(), |i| start + i);
    match url[start..end].rfind('@') {
        Some(at) if start > 0 => format!("{}{}", &url[..start], &url[start + at + 1..]),
        _ => url.to_owned(),
    }
}

/// Whether `err` is of an `svn` before 1.9, which cannot give one fact alone.
fn too_old(err: &anyhow::Error) -> bool {
    format!("{err:#}").contains("--show-item")
}

/// The place `spec` names, for a compare of `path`; nothing when it is a revision.
pub(super) fn find(path: &Path, spec: &str, cancel: &AtomicBool) -> Result<Option<Place>> {
    if !names_place(spec) {
        return Ok(None);
    }
    let (place, rev) = split_peg(git::check_rev(spec)?)?;
    let cwd = svn_cwd(&git::canonical_path(path)?);
    let info = ["info", "--show-item", "repos-root-url", "--", "."];
    let root = tool_text(&svn(&cwd, &info, cancel)?);
    Ok(Some(Place {
        url: url_of(place, &root)?,
        rev: rev.to_owned(),
        cwd,
    }))
}

/// `spec` at the revision `number` in place of its own.
pub(super) fn at(spec: &str, number: &str) -> String {
    let place = split_peg(spec.trim()).map_or(spec.trim(), |(place, _)| place);
    format!("{place}@{number}")
}

/// The number that `rev` stands for now (see [`super::pin`]); nothing when `svn` is too old to
/// say.
pub(super) fn pin(path: &Path, rev: &str, cancel: &AtomicBool) -> Result<Option<String>> {
    let place = find(path, rev, cancel)?;
    let given = place.is_some();
    let (cwd, target, rev) = match place {
        Some(place) => (place.cwd.clone(), place.target(), place.rev),
        None => {
            let rev = svn_rev(rev)?;
            if svn_wc_keyword(&rev) {
                return Ok(None);
            }
            // The path itself may be gone from the newest revision; its repository is not.
            let cwd = svn_cwd(&git::canonical_path(path)?);
            let info = ["info", "--show-item", "repos-root-url", "--", "."];
            let root = match svn(&cwd, &info, cancel) {
                Ok(root) => tool_text(&root).to_string(),
                Err(e) if too_old(&e) => return Ok(None),
                Err(e) => return Err(e),
            };
            (cwd, format!("{}@", encode_at_in_path(root.trim())), rev)
        }
    };
    let is_number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if is_number(&rev) {
        return Ok(Some(rev));
    }
    let info = ["info", "--show-item", "revision", "-r", &rev, "--", &target];
    let number = match svn(&cwd, &info, cancel) {
        Ok(number) => tool_text(&number).trim().to_owned(),
        // Who may read a part of a repository only is not told of its top: the path is read at
        // the revision as it was given.
        Err(e)
            if !given
                && !cancel.load(std::sync::atomic::Ordering::Relaxed)
                && says(&e, SVN_FORBIDDEN) =>
        {
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    Ok(is_number(&number).then_some(number))
}

impl Place {
    fn target(&self) -> String {
        format!("{}@{}", self.url, self.rev)
    }

    /// Its URL, without a peg, and its revision.
    pub(super) fn parts(self) -> (String, String) {
        (self.url, self.rev)
    }

    /// `dir`, `file`, or nothing when it is not there.
    pub(super) fn kind(&self, cancel: &AtomicBool) -> Result<Option<String>> {
        svn_url_info_kind(&self.cwd, &self.target(), &self.rev, cancel)
    }

    pub(super) fn save_file(&self, dest: &Path, cancel: &AtomicBool) -> Result<()> {
        let args = ["cat", "-r", &self.rev, "--", &self.target()];
        let cmd = svn_command(&self.cwd, &args);
        git::run_to_file(cmd, dest, MAX_EXPORTED_BYTES, cancel)
    }

    /// The folder and the copy of it, under the name of the folder that is compared.
    pub(super) fn export(
        &self,
        path: &Path,
        cancel: &AtomicBool,
    ) -> Result<(tempfile::TempDir, PathBuf)> {
        let temp = tempfile::Builder::new()
            .prefix("oxidemerge-svn-")
            .tempdir()?;
        // `svn` on Windows takes ASCII names only, so it writes to one and that is renamed.
        let staging = temp.path().join(SVN_EXPORT);
        let dest = format!("{}@", argv_path(&staging).display());
        let target = self.target();
        let args = ["export", "-r", &self.rev, "--", &target, &dest];
        let told = svn(&self.cwd, &args, cancel)?;
        std::fs::create_dir_all(&staging)?;
        let of = (&self.rev[..], &target[..]);
        let folded = take_out_svn_folded(&self.cwd, of, &told, &staging, cancel)?;
        let path = git::canonical_path(path)?;
        let copy = temp.path().join(match path.file_name() {
            Some(name) if name != SVN_EXPORT => name.to_owned(),
            _ => "files".into(),
        });
        std::fs::rename(&staging, &copy)?;
        note_links(
            temp.path(),
            &archive::remove_links_outside(&copy)?,
            "",
            folded,
        )?;
        bound_exported_folder(&copy)?;
        Ok((temp, copy))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_does_not_give_a_password_away() {
        for (url, shown) in [
            ("https://ann:pw@h/r/tags/1.0", "https://h/r/tags/1.0"),
            ("svn+ssh://ann@h/r", "svn+ssh://h/r"),
            ("https://h/r/a@b", "https://h/r/a@b"),
            ("^/tags/a@b", "^/tags/a@b"),
        ] {
            assert_eq!(without_sign_in(url), shown);
        }
        let e = url_of("https://ann:pw@other/r/x", "https://h/r").unwrap_err();
        let e = format!("{e:#}");
        assert!(e.contains("other/r/x") && !e.contains("pw"), "{e}");
    }

    #[test]
    fn a_place_is_told_from_a_revision_and_keeps_its_peg() {
        for spec in ["^/tags/1.0", "https://h/r/tags/1.0@12", " ^/trunk"] {
            assert!(names_place(spec), "{spec}");
        }
        for spec in ["HEAD", "1234", "BASE", "r12", "{2026-01-01}", "^", ""] {
            assert!(!names_place(spec), "{spec}");
        }
        let split = |s| split_peg(s).map_err(|e| e.to_string());
        assert_eq!(split("^/tags/1.0"), Ok(("^/tags/1.0", "HEAD")));
        assert_eq!(split("^/tags/1.0@r12"), Ok(("^/tags/1.0", "12")));
        assert_eq!(split("^/tags/a@b@"), Ok(("^/tags/a@b", "HEAD")));
        assert_eq!(split("^/t/x@{2026-01-01}"), Ok(("^/t/x", "{2026-01-01}")));
        assert_eq!(at("^/tags/1.0@HEAD", "7"), "^/tags/1.0@7");
        assert_eq!(super::super::at_pin("^/tags/1.0", "7"), "^/tags/1.0@7");
        assert_eq!(super::super::at_pin("HEAD", "7"), "7");
        // The name of the user is no peg.
        let user = "svn+ssh://me@host/repo/tags";
        assert_eq!(split(user), Ok((user, "HEAD")));
        assert!(split("^/tags/1.0@BASE").unwrap_err().contains("BASE"));
        assert!(split("^/tags/me@home").unwrap_err().contains("revision"));
    }

    #[test]
    fn a_place_outside_the_repository_is_refused() {
        let root = "https://svn.example.com/repo\n";
        let url = |place: &str| url_of(place, root).map_err(|e| format!("{e:#}"));
        let tag = Ok("https://svn.example.com/repo/tags/1.0".to_owned());
        assert_eq!(url("^/tags/1.0"), tag);
        assert_eq!(url("^/tags/1.0/"), tag);
        assert_eq!(url("https://svn.example.com/repo/tags/1.0"), tag);
        assert_eq!(url("^/"), Ok("https://svn.example.com/repo".into()));
        let named = "https://svn.example.com/repo/tags/%C3%A9%20a%40b%23c";
        assert_eq!(url("^/tags/é a@b#c"), Ok(named.into()));
        // The address of the repository may have an `@` itself.
        for root in ["file:///home/me@work/repo", "https://me@h/svn/team@x/repo"] {
            let whole = root
                .replace("team@x", "team%40x")
                .replace("me@work", "me%40work");
            let tag = Ok(format!("{whole}/tags/1.0"));
            let url = |place: &str| url_of(place, root).map_err(|e| format!("{e:#}"));
            assert_eq!(url("^/tags/1.0"), tag);
            assert_eq!(url(&format!("{root}/tags/1.0")), tag);
        }
        for other in [
            "https://svn.example.com/repo2/tags",
            "https://evil.example/repo/tags/1.0",
            "https://svn.example.com@evil.example/repo/tags",
            "http://svn.example.com/repo/tags/1.0",
            "file:///etc/passwd",
            "^/../other/tags",
            "https://svn.example.com/repo/../other",
        ] {
            let error = url(other).unwrap_err();
            assert!(error.contains("not in the repository"), "{other}: {error}");
        }
    }

    /// With the real `svn`, where it is installed.
    #[test]
    fn a_tag_is_compared_with_the_working_copy_and_with_another_tag() {
        let d = tempfile::tempdir().unwrap();
        let Some(all) = super::super::tests::svn_checkout(d.path()) else {
            return;
        };
        let ok = super::super::tests::svn_ok;
        let slashes = d.path().join("repo").to_str().unwrap().replace('\\', "/");
        let url = format!("file:///{}", slashes.trim_start_matches('/'));
        std::fs::create_dir_all(all.join("trunk/src")).unwrap();
        std::fs::create_dir(all.join("tags")).unwrap();
        std::fs::write(all.join("trunk/src/a.txt"), "one\n").unwrap();
        ok(&all, &["add", "-q", "trunk", "tags"]);
        ok(&all, &["commit", "-q", "-m", "first"]);
        ok(&all, &["copy", "-q", "-m", "tag", "^/trunk", "^/tags/1.0"]);
        std::fs::write(all.join("trunk/src/a.txt"), "two\n").unwrap();
        ok(&all, &["commit", "-q", "-m", "second"]);
        ok(&all, &["copy", "-q", "-m", "tag", "^/trunk", "^/tags/2 é"]);

        let never = AtomicBool::new(false);
        let trunk = all.join("trunk");
        let read = |path: &Path, spec: &str| -> Result<String> {
            let (_temp, copy) = copy_of(path, spec, &never)?;
            let file = if copy.is_dir() {
                assert_eq!(copy.file_name(), path.file_name());
                copy.join("src/a.txt")
            } else {
                copy
            };
            Ok(std::fs::read_to_string(file)?)
        };
        assert_eq!(read(&trunk, "^/tags/1.0").unwrap(), "one\n");
        assert_eq!(read(&trunk, "^/tags/2 é").unwrap(), "two\n");
        assert_eq!(read(&trunk, &format!("{url}/tags/1.0")).unwrap(), "one\n");
        assert_eq!(read(&trunk, "^/trunk@1").unwrap(), "one\n");
        // Only what is not as it is there.
        for (spec, copied) in [
            ("^/tags/1.0", true),
            ("^/tags/2 é", false),
            ("^/trunk@1", true),
        ] {
            let scope = super::super::Scope::Changed;
            let (_temp, copy) = copy_to_compare(&trunk, spec, scope, &never).unwrap();
            assert_eq!(copy.join("src/a.txt").exists(), copied, "{spec}");
            let same = usize::from(!copied);
            assert_eq!(unchanged_left_out(&copy), Some(same), "{spec}");
        }
        let file = trunk.join("src/a.txt");
        assert_eq!(read(&file, "^/tags/1.0/src/a.txt").unwrap(), "one\n");
        // A name that moves is read at the number it stands for.
        let pinned = |spec| pin(&trunk, spec, &never).unwrap();
        assert_eq!(pinned("HEAD").as_deref(), Some("4"));
        assert_eq!(pinned("^/tags/1.0").as_deref(), Some("4"));
        assert_eq!(pinned("^/trunk@1").as_deref(), Some("1"));
        assert_eq!(pinned("BASE"), None);
        let missing = read(&trunk, "^/tags/9").unwrap_err().to_string();
        assert!(!missing.is_empty());
        assert!(read(&trunk, "^/tags/1.0/src/a.txt").is_err(), "a file");
    }
}
