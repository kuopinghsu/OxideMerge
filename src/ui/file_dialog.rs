//! The system's file dialogs, which tests never open.

use crate::i18n::tr;
use std::path::{Path, PathBuf};

#[cfg(test)]
thread_local! {
    static ASKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static SAVE_AS: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// The file that the next dialog of this thread that asks where to save is answered with.
#[cfg(test)]
pub fn answer_save(path: &Path) {
    SAVE_AS.with(|answer| *answer.borrow_mut() = Some(path.to_path_buf()));
}

/// Where the result of a three-way merge goes instead of over its base, `input`: a file beside
/// it by default.
pub fn ask_result(input: Option<&Path>) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new().set_title(tr("merge.save_result_as"));
    if let Some(path) = input {
        if let Some(dir) = path.parent() {
            dialog = dialog.set_directory(dir);
        }
        dialog = dialog.set_file_name(merged_name(path));
    }
    dialog.ask_save()
}

/// The name offered for a merge result kept apart from its inputs: `name.merged.ext`.
fn merged_name(path: &Path) -> String {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "result".into());
    match path.extension() {
        Some(ext) => format!("{stem}.merged.{}", ext.to_string_lossy()),
        None => format!("{stem}.merged"),
    }
}

/// How many file dialogs this thread has asked for, which tests check: none opens.
#[cfg(test)]
pub fn asked() -> usize {
    ASKED.with(std::cell::Cell::get)
}

/// Whether to open one: never under test, where it is counted instead.
fn opens() -> bool {
    #[cfg(test)]
    ASKED.with(|n| n.set(n.get() + 1));
    !cfg!(test)
}

/// Asks with a system file dialog. Under test nothing opens and nothing is picked, so a test
/// that reaches a button that asks, such as *Export HTML*, neither waits on a dialog nor writes
/// where one would point.
pub trait Ask {
    /// Where to save a new file.
    fn ask_save(self) -> Option<PathBuf>;
    /// A file to open.
    fn ask_file(self) -> Option<PathBuf>;
    /// Files to open.
    fn ask_files(self) -> Option<Vec<PathBuf>>;
    /// A folder.
    fn ask_folder(self) -> Option<PathBuf>;
}

impl Ask for rfd::FileDialog {
    fn ask_save(self) -> Option<PathBuf> {
        if !opens() {
            #[cfg(test)]
            return SAVE_AS.with(|answer| answer.borrow_mut().take());
            #[cfg(not(test))]
            return None;
        }
        self.save_file()
    }

    fn ask_file(self) -> Option<PathBuf> {
        if !opens() {
            return None;
        }
        self.pick_file()
    }

    fn ask_files(self) -> Option<Vec<PathBuf>> {
        if !opens() {
            return None;
        }
        self.pick_files()
    }

    fn ask_folder(self) -> Option<PathBuf> {
        if !opens() {
            return None;
        }
        self.pick_folder()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_asking_for_a_file_gets_none_and_is_counted() {
        let before = asked();
        assert_eq!(
            rfd::FileDialog::new().set_file_name("x.html").ask_save(),
            None
        );
        assert_eq!(rfd::FileDialog::new().ask_folder(), None);
        assert_eq!(asked(), before + 2);
    }
}
