//! The path patterns of a policy: `*` and `?` within one name, `**` for any number of folders.
//! Letters count as they are written on every system, so that a check gives the same answer on
//! each.
use crate::core::fsutil::compose;
use anyhow::{ensure, Context, Result};

type Name = Vec<char>;

/// One pattern, by the names between its `/`.
#[derive(Clone, Debug)]
pub struct Pattern {
    pub text: String,
    parts: Vec<Name>,
}

const ANY: [char; 2] = ['*', '*'];
/// Each `**` multiplies the ways to try.
const MAX_ANY: usize = 3;

fn names(path: &str) -> Vec<Name> {
    let name = |name| compose(name).chars().collect();
    path.split('/').map(name).collect()
}

impl Pattern {
    pub fn new(text: &str) -> Result<Pattern> {
        let read = || -> Result<Vec<Name>> {
            ensure!(!text.is_empty(), "it is empty");
            ensure!(!text.contains('\\'), "folders are separated by /");
            ensure!(
                !text.starts_with('/'),
                "it starts at the top of the compared folders, without a /"
            );
            // `docs/` is all that is in the folder.
            let folder = text.strip_suffix('/');
            let mut parts = names(folder.unwrap_or(text));
            if folder.is_some() {
                parts.push(ANY.to_vec());
            }
            for part in &parts {
                ensure!(!part.is_empty(), "it has // in it");
                ensure!(
                    *part != ['.'] && *part != ['.', '.'],
                    "it has . or .. in it"
                );
                ensure!(
                    *part == ANY || !part.windows(2).any(|w| w == ANY),
                    "** stands alone between two /"
                );
            }
            ensure!(parts.len() <= 64, "it has more than 64 names");
            ensure!(
                parts.iter().filter(|p| **p == ANY).count() <= MAX_ANY,
                "it has more than {MAX_ANY} times **"
            );
            Ok(parts)
        };
        let parts = read().with_context(|| format!("path {text:?}"))?;
        Ok(Pattern {
            text: text.to_owned(),
            parts,
        })
    }

    pub fn matches(&self, path: &str) -> bool {
        matches(&self.parts, &names(path))
    }

    /// Whether something in `folder` could match.
    fn reaches_into(&self, folder: &str) -> bool {
        let names = names(folder);
        for (n, name) in names.iter().enumerate() {
            match self.parts.get(n) {
                None => return false,
                Some(part) if *part == ANY => return true,
                Some(part) if !like(name, part) => return false,
                Some(_) => {}
            }
        }
        self.parts.len() > names.len()
    }

    /// Whether everything in `folder` matches.
    fn covers(&self, folder: &str) -> bool {
        let names = names(folder);
        self.parts
            .split_last()
            .is_some_and(|(last, front)| *last == ANY && matches(front, &names))
            || (self.parts.last().is_some_and(|last| *last == ANY) && matches(&self.parts, &names))
    }
}

fn matches(parts: &[Name], names: &[Name]) -> bool {
    match parts.split_first() {
        None => names.is_empty(),
        // At the end it is what is in a folder, not the folder.
        Some((part, [])) if *part == ANY => !names.is_empty(),
        Some((part, rest)) if *part == ANY => {
            (0..=names.len()).any(|skipped| matches(rest, &names[skipped..]))
        }
        Some((part, rest)) => names
            .split_first()
            .is_some_and(|(name, below)| like(name, part) && matches(rest, below)),
    }
}

/// Whether `name` is like `pattern`, with `*` for any letters and `?` for one.
fn like(name: &[char], pattern: &[char]) -> bool {
    let (mut n, mut p) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&c) if c == '?' || c == name[n] => {
                n += 1;
                p += 1;
            }
            _ => {
                let Some((at, from)) = star else {
                    return false;
                };
                p = at + 1;
                n = from + 1;
                star = Some((at, from + 1));
            }
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

/// The files a check is about: those of `paths`, or all when there are none, but for `except`.
#[derive(Clone, Debug, Default)]
pub struct Scope {
    pub paths: Vec<Pattern>,
    except: Vec<Pattern>,
}

impl Scope {
    pub fn new(paths: &[String], except: &[String]) -> Result<Scope> {
        let read = |list: &[String]| -> Result<Vec<Pattern>> {
            list.iter().map(|text| Pattern::new(text)).collect()
        };
        Ok(Scope {
            paths: read(paths)?,
            except: read(except)?,
        })
    }

    pub fn has(&self, path: &str) -> bool {
        (self.paths.is_empty() || self.paths.iter().any(|p| p.matches(path)))
            && !self.except.iter().any(|p| p.matches(path))
    }

    /// Whether `folder` is one that has in it only what this is about.
    pub fn covers(&self, folder: &str) -> bool {
        self.paths.iter().any(|p| p.covers(folder))
    }

    /// Whether `path`, a `folder` that was not looked into or what may be one, such as a link, is or
    /// may have in it a file this is about.
    pub fn may_have(&self, path: &str, folder: bool) -> bool {
        // The top of a side that could not be read.
        if path.is_empty() {
            return true;
        }
        // `s*` leaves out a file `sub`, but not what is in a folder of that name. A link is left out
        // by its own name.
        let left_out = |p: &Pattern| !folder && p.text == path || p.covers(path);
        let about = |p: &Pattern| p.matches(path) || p.reaches_into(path);
        !self.except.iter().any(left_out) && (self.paths.is_empty() || self.paths.iter().any(about))
    }
}
