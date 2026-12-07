//! Parsing of version-control conflict files (`<<<<<<<`, `|||||||`, `=======`, `>>>>>>>`).

use std::path::Path;

/// Cheap test before decoding a whole file: whether some line starts with `<<<<<<<`.
/// Files over 64 MB are never treated as conflict files.
pub fn has_markers(path: &Path) -> bool {
    const LIMIT: u64 = 64 << 20;
    if std::fs::metadata(path).map_or(true, |m| m.len() > LIMIT) {
        return false;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    bytes
        .split(|&b| b == b'\n')
        .any(|line| marker_bytes(line, b'<'))
}

/// Whether `line` is a conflict marker of `c`: the character seven times, alone or followed
/// by a space and a label, as Git writes them. A longer run, such as a heading underline of
/// `=`, is text.
fn marker_bytes(line: &[u8], c: u8) -> bool {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    line.len() >= 7 && line[..7].iter().all(|&b| b == c) && line.get(7).is_none_or(|&b| b == b' ')
}

fn is_marker(line: &str, c: u8) -> bool {
    marker_bytes(line.as_bytes(), c)
}

pub struct ConflictParts {
    pub mine: Vec<String>,
    pub base: Vec<String>,
    pub theirs: Vec<String>,
    pub has_base: bool,
    pub conflicts: usize,
}

#[derive(PartialEq)]
enum State {
    Common,
    Mine,
    Base,
    Theirs,
}

/// Splits a conflict file into "mine", "base" and "theirs" versions.
/// When the file has no base sections (diff2 style), the base contains only the common lines,
/// which makes every conflict show up as a conflicting change in a 3-way compare.
pub fn parse(lines: &[String]) -> Option<ConflictParts> {
    let mut p = ConflictParts {
        mine: vec![],
        base: vec![],
        theirs: vec![],
        has_base: false,
        conflicts: 0,
    };
    let mut state = State::Common;
    for l in lines {
        if is_marker(l, b'<') && state == State::Common {
            state = State::Mine;
            p.conflicts += 1;
        } else if is_marker(l, b'|') && state == State::Mine {
            state = State::Base;
            p.has_base = true;
        } else if is_marker(l, b'=') && (state == State::Mine || state == State::Base) {
            state = State::Theirs;
        } else if is_marker(l, b'>') && state == State::Theirs {
            state = State::Common;
        } else {
            match state {
                State::Common => {
                    p.mine.push(l.clone());
                    p.base.push(l.clone());
                    p.theirs.push(l.clone());
                }
                State::Mine => p.mine.push(l.clone()),
                State::Base => p.base.push(l.clone()),
                State::Theirs => p.theirs.push(l.clone()),
            }
        }
    }
    if p.conflicts == 0 || state != State::Common {
        return None;
    }
    Some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_conflict() {
        let text = "a\n<<<<<<< HEAD\nmine\n=======\ntheirs\n>>>>>>> branch\nz";
        let lines: Vec<String> = text.lines().map(String::from).collect();
        let p = parse(&lines).unwrap();
        assert_eq!(p.mine, vec!["a", "mine", "z"]);
        assert_eq!(p.theirs, vec!["a", "theirs", "z"]);
        assert_eq!(p.base, vec!["a", "z"]);
        assert_eq!(p.conflicts, 1);
    }

    #[test]
    fn longer_runs_of_marker_characters_are_text() {
        let text = "Intro\n<<<<<<< HEAD\nTitle\n=========\nmine\n=======\nTitle\n=========\ntheirs\n>>>>>>> branch\r\n>>>>>>>>\n";
        let lines: Vec<String> = text.lines().map(String::from).collect();
        let p = parse(&lines).unwrap();
        assert_eq!(p.mine, ["Intro", "Title", "=========", "mine", ">>>>>>>>"]);
        assert_eq!(
            p.theirs,
            ["Intro", "Title", "=========", "theirs", ">>>>>>>>"]
        );
        assert_eq!(p.conflicts, 1);
        // An underline of `<` alone is not a conflict.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("u.txt");
        std::fs::write(&file, "Title\n<<<<<<<<<<\n").unwrap();
        assert!(!has_markers(&file));
        std::fs::write(&file, "a\r\n<<<<<<<\r\nb\r\n").unwrap();
        assert!(has_markers(&file));
    }

    #[test]
    fn finds_markers_in_files() {
        let dir = tempfile::tempdir().unwrap();
        let yes = dir.path().join("c.txt");
        let no = dir.path().join("n.txt");
        std::fs::write(&yes, "a\n<<<<<<< HEAD\nb\n=======\nc\n>>>>>>> x\n").unwrap();
        std::fs::write(&no, "a <<<<<<< not at line start\n").unwrap();
        assert!(has_markers(&yes));
        assert!(!has_markers(&no));
    }
}
