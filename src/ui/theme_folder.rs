//! The themes folder, `themes` in the settings folder: where the theme editor exports themes
//! first, and whose theme files it lists with the ready-made themes, to load with a click.

use crate::ui::theme_file::{self, Imported};
use std::path::{Path, PathBuf};

/// The themes folder; none when there is no settings folder.
pub fn dir() -> Option<PathBuf> {
    Some(crate::config::config_dir()?.join("themes"))
}

/// A theme file of the folder.
#[derive(Clone, Debug)]
pub struct Entry {
    /// Its file name.
    pub file: String,
    /// Its colors and name.
    pub theme: Imported,
}

/// The theme files of `dir` that can be read, by name. Files that can't are left out: loading
/// one would only fail.
pub fn list(dir: &Path) -> Vec<Entry> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut all: Vec<Entry> = read
        .filter_map(|e| {
            let path = e.ok()?.path();
            if path.extension()? != theme_file::EXT {
                return None;
            }
            Some(Entry {
                file: path.file_name()?.to_string_lossy().into_owned(),
                theme: theme_file::read_file(&path).ok()?,
            })
        })
        .collect();
    all.sort_by(|a, b| {
        (a.theme.name().to_lowercase(), &a.file).cmp(&(b.theme.name().to_lowercase(), &b.file))
    });
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, file: &str, text: &str) {
        std::fs::write(dir.join(file), text).unwrap();
    }

    #[test]
    fn the_folder_lists_the_themes_it_can_read_by_name() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        write(
            d,
            "b.json",
            r##"{"name": "Zeta", "light": {}, "dark": {}}"##,
        );
        write(
            d,
            "a.json",
            r##"{"name": "alpha", "dark": {"ui": {"background": "#101010"}}}"##,
        );
        write(d, "broken.json", "{");
        write(d, "notes.txt", "not a theme");
        let all = list(d);
        let names: Vec<&str> = all.iter().map(|e| e.theme.name()).collect();
        assert_eq!(names, ["alpha", "Zeta"]);
        assert_eq!(all[0].file, "a.json");
        assert!(all[0].theme.dark.is_some() && all[0].theme.light.is_none());
        assert!(list(&d.join("none")).is_empty());
    }
}
