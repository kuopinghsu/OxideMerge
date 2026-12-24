//! Saving files without leaving them half-written.

use anyhow::{Context, Result};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static BACKUP: AtomicBool = AtomicBool::new(false);

/// Which extended attributes [`copy_linux_xattrs`] gives a file.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Xattrs {
    /// All of them: the file takes the place of the same file, with new contents.
    All,
    /// Who may use it, as the owner and group are: the security label of the file (SELinux,
    /// Smack) and the POSIX access lists. Not a label a program runs with (Smack's exec and
    /// mmap ones), which, like running as its owner, is not handed to other contents. For a
    /// copy that replaces another file. Asked for only on Unix.
    #[cfg_attr(not(unix), allow(dead_code))]
    Access,
}

/// Gives `to` the extended attributes of the file `from` names, which replacing a file by
/// renaming another over it leaves behind: its SELinux label, its POSIX access lists, and
/// those of the user. Never those that hold for its contents alone (its capabilities, its IMA
/// and EVM signatures), which new contents would not match. Done before its owner and
/// permissions are set, and with `to` writable by this user, as attributes of the user's own
/// need. Tells whether `to` was given an access list, whose mask its group permissions then
/// are. Nothing elsewhere, nor where the file system or this user may not set one.
pub(crate) fn copy_linux_xattrs(from: &Path, to: &std::fs::File, which: Xattrs) -> bool {
    LinuxXattrs::read(from, which).give_to(to)
}

/// Gives `to`, about to take the place of the file `from` names, the extended attributes that
/// renaming it over that file would leave behind: on Linux all [`copy_linux_xattrs`] gives,
/// on macOS its Finder tags and info, resource fork and the like. Tells whether `to` was
/// given an access list.
pub(crate) fn keep_xattrs(from: &Path, to: &std::fs::File) -> bool {
    #[cfg(target_os = "macos")]
    if let Ok(file) = std::fs::File::open(from) {
        copy_mac_metadata(&file, to);
    }
    copy_linux_xattrs(from, to, Xattrs::All)
}

/// [`copy_linux_xattrs`] from the open file `from`, which is read even should its name now
/// lead elsewhere.
pub(crate) fn copy_linux_xattrs_of(
    from: &std::fs::File,
    to: &std::fs::File,
    which: Xattrs,
) -> bool {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    return LinuxXattrs(linux_xattrs::read(linux_xattrs::Source::File(from), which)).give_to(to);
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let _ = (from, to, which);
        false
    }
}

/// Extended attributes read from a file or folder, to give it back later: names and values,
/// the access lists last, as setting one can take away the permission to set the others.
/// Empty on other systems.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
pub(crate) struct LinuxXattrs(Vec<(std::ffi::CString, Vec<u8>)>);

impl LinuxXattrs {
    /// Those of `path` itself, not of what a link there leads to.
    pub(crate) fn read(path: &Path, which: Xattrs) -> Self {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        return LinuxXattrs(linux_xattrs::read(linux_xattrs::Source::Path(path), which));
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            let _ = (path, which);
            LinuxXattrs::default()
        }
    }

    /// Sets them on `to`; whether it was given an access list.
    pub(crate) fn give_to(&self, to: &std::fs::File) -> bool {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        return linux_xattrs::write(&self.0, linux_xattrs::Target::File(to)).0;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            let _ = to;
            false
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Restores a journaled directory's access attributes, reporting any failed write.
    pub(crate) fn restore_to_path(&self, path: &Path) -> std::io::Result<()> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        if let Some(error) = linux_xattrs::write(&self.0, linux_xattrs::Target::Path(path)).1 {
            return Err(error);
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let _ = path;
        Ok(())
    }

    /// Sets them on `path` itself, a folder say, which is not opened.
    pub(crate) fn give_to_path(&self, path: &Path) {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        linux_xattrs::write(&self.0, linux_xattrs::Target::Path(path));
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let _ = path;
    }
}

/// Takes the POSIX access list off `file`, which then allows what its permissions do.
pub(crate) fn drop_linux_acl(file: &std::fs::File) {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: `file` is open, and the name is a nul-terminated string.
        unsafe { libc::fremovexattr(file.as_raw_fd(), c"system.posix_acl_access".as_ptr()) };
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let _ = file;
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod linux_xattrs {
    use super::Xattrs;
    use std::ffi::{CStr, CString};
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    /// Where the attributes are read.
    pub(super) enum Source<'a> {
        /// A name, not followed should it be a link.
        Path(&'a Path),
        File(&'a std::fs::File),
    }

    /// Where the attributes are set.
    pub(super) enum Target<'a> {
        /// A name, not followed should it be a link.
        Path(&'a Path),
        File(&'a std::fs::File),
    }

    /// What `read` fills in, asked for its size first: `None` where it fails, also when it
    /// keeps growing meanwhile.
    fn sized(read: impl Fn(*mut libc::c_void, usize) -> isize) -> Option<Vec<u8>> {
        for _ in 0..4 {
            let n = read(std::ptr::null_mut(), 0);
            if n < 0 {
                return None;
            }
            let mut buf = vec![0u8; n as usize];
            let got = read(buf.as_mut_ptr().cast(), buf.len());
            // A size of zero asks for the size again: a value grown from nothing meanwhile is
            // told by its size, not read, so it is asked for once more.
            if got >= 0 && got as usize <= buf.len() {
                buf.truncate(got as usize);
                return Some(buf);
            }
            if got >= 0 {
                continue;
            }
            if std::io::Error::last_os_error().raw_os_error() != Some(libc::ERANGE) {
                return None;
            }
        }
        None
    }

    /// Attributes that hold for a file's contents, which new contents would not match.
    const OF_CONTENTS: [&[u8]; 3] = [b"security.capability", b"security.ima", b"security.evm"];

    /// The labels of a file itself, which say who may use it.
    const LABELS: [&[u8]; 2] = [b"security.selinux", b"security.SMACK64"];

    pub(super) const ACCESS_ACL: &[u8] = b"system.posix_acl_access";

    pub(super) fn wanted(name: &[u8], which: Xattrs) -> bool {
        !OF_CONTENTS.contains(&name)
            && (which == Xattrs::All
                || LABELS.contains(&name)
                || name.starts_with(b"system.posix_acl_"))
    }

    /// The attributes of `from` that `which` names, the access lists last.
    pub(super) fn read(from: Source, which: Xattrs) -> Vec<(CString, Vec<u8>)> {
        let path = match from {
            Source::Path(p) => match CString::new(p.as_os_str().as_bytes()) {
                Ok(c) => Some(c),
                Err(_) => return Vec::new(),
            },
            Source::File(_) => None,
        };
        // The buffers given, when not null, hold `len` bytes; a name is not followed should it
        // be a link.
        let list = |buf: *mut libc::c_void, len: usize| match (&from, &path) {
            // SAFETY: the descriptor is open while `from` is borrowed.
            (Source::File(f), _) => unsafe { libc::flistxattr(f.as_raw_fd(), buf.cast(), len) },
            // SAFETY: `p` is a nul-terminated string.
            (_, Some(p)) => unsafe { libc::llistxattr(p.as_ptr(), buf.cast(), len) },
            _ => -1,
        };
        let get = |name: &CStr, buf: *mut libc::c_void, len: usize| match (&from, &path) {
            // SAFETY: the descriptor is open while `from` is borrowed; `name` ends in a nul.
            (Source::File(f), _) => unsafe {
                libc::fgetxattr(f.as_raw_fd(), name.as_ptr(), buf, len)
            },
            // SAFETY: `p` and `name` are nul-terminated strings.
            (_, Some(p)) => unsafe { libc::lgetxattr(p.as_ptr(), name.as_ptr(), buf, len) },
            _ => -1,
        };
        let Some(names) = sized(list) else {
            return Vec::new();
        };
        let mut found: Vec<(CString, Vec<u8>)> = names
            .split(|&b| b == 0)
            .filter(|n| !n.is_empty() && wanted(n, which))
            .filter_map(|n| {
                let name = CString::new(n).ok()?;
                let value = sized(|buf, len| get(&name, buf, len))?;
                Some((name, value))
            })
            .collect();
        found.sort_by_key(|(name, _)| name.as_bytes().starts_with(b"system.posix_acl_"));
        found
    }

    /// Keep the source's access ACL and security labels on a backup. An inherited ACL on
    /// the temporary file must be removed if the source has no access ACL.
    pub(super) fn copy_backup_access(
        from: &std::fs::File,
        to: &std::fs::File,
    ) -> std::io::Result<()> {
        let read = |file: &std::fs::File, name: &CStr| {
            let value = sized(|buf, len| {
                // SAFETY: the file is open and the output buffer holds len bytes.
                unsafe { libc::fgetxattr(file.as_raw_fd(), name.as_ptr(), buf, len) }
            });
            if let Some(value) = value {
                return Ok(Some(value));
            }
            let err = std::io::Error::last_os_error();
            match err.raw_os_error() {
                Some(libc::ENODATA | libc::EOPNOTSUPP) => Ok(None),
                _ => Err(err),
            }
        };
        for name in [
            c"security.selinux",
            c"security.SMACK64",
            c"system.posix_acl_access",
        ] {
            let original = read(from, name)?;
            if original == read(to, name)? {
                continue;
            }
            if let Some(value) = original {
                if let Some(err) = write(&[(name.to_owned(), value)], Target::File(to)).1 {
                    return Err(err);
                }
            } else {
                // SAFETY: the file is open and the name is nul terminated.
                if unsafe { libc::fremovexattr(to.as_raw_fd(), name.as_ptr()) } != 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
        }
        Ok(())
    }

    /// Sets `attrs` on `to`; whether it was given an access list.
    pub(super) fn write(
        attrs: &[(CString, Vec<u8>)],
        to: Target,
    ) -> (bool, Option<std::io::Error>) {
        let path = match to {
            Target::Path(p) => match CString::new(p.as_os_str().as_bytes()) {
                Ok(c) => Some(c),
                Err(e) => {
                    return (
                        false,
                        Some(std::io::Error::new(std::io::ErrorKind::InvalidInput, e)),
                    )
                }
            },
            Target::File(_) => None,
        };
        let mut acl = false;
        let mut error = None;
        for (name, value) in attrs {
            let set = match (&to, &path) {
                // SAFETY: the descriptor is open while `to` is borrowed, `name` ends in a nul,
                // and `value` holds the bytes given.
                (Target::File(f), _) => unsafe {
                    libc::fsetxattr(
                        f.as_raw_fd(),
                        name.as_ptr(),
                        value.as_ptr().cast(),
                        value.len(),
                        0,
                    )
                },
                // SAFETY: `p` and `name` are nul-terminated strings, and `value` holds the
                // bytes given.
                (_, Some(p)) => unsafe {
                    libc::lsetxattr(
                        p.as_ptr(),
                        name.as_ptr(),
                        value.as_ptr().cast(),
                        value.len(),
                        0,
                    )
                },
                _ => -1,
            };
            if set != 0 && error.is_none() {
                error = Some(std::io::Error::last_os_error());
            }
            acl |= set == 0 && name.as_bytes() == ACCESS_ACL;
        }
        (acl, error)
    }
}

/// Gives `to` the extended attributes of `from`, as copying a file in Finder does: its Finder
/// tags and info, resource fork and the like, which a copy of the contents alone leaves behind.
/// Done after `to` is written and its time set. Nothing elsewhere, nor where the file system
/// has no room for them. The access control list is not copied: one that denies deleting the
/// file would keep the program from replacing, deleting or undoing the copy it made.
pub(crate) fn copy_mac_metadata(from: &std::fs::File, to: &std::fs::File) {
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: both descriptors are open for as long as the borrowed files live; a null
        // state is allowed.
        unsafe {
            libc::fcopyfile(
                from.as_raw_fd(),
                to.as_raw_fd(),
                std::ptr::null_mut(),
                libc::COPYFILE_XATTR,
            );
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (from, to);
}

/// The access control list of `file` as text, for [`set_mac_acl`] to put back: `None` where it
/// has none, and on other systems.
pub(crate) fn mac_acl(file: &std::fs::File) -> Option<String> {
    #[cfg(target_os = "macos")]
    return mac::acl(file);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = file;
        None
    }
}

/// Gives the file at `path` the access control list `acl`, as [`mac_acl`] wrote it.
pub(crate) fn set_mac_acl(path: &Path, acl: &str) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    return mac::set_acl(path, acl);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (path, acl);
        Ok(())
    }
}

/// `s` in Unicode's composed form (NFC).
pub(crate) fn compose(s: &str) -> std::borrow::Cow<'_, str> {
    if s.is_ascii() {
        return std::borrow::Cow::Borrowed(s);
    }
    icu_normalizer::ComposingNormalizerBorrowed::new_nfc().normalize(s)
}

/// `s` in Unicode's decomposed form (NFD).
pub(crate) fn decompose(s: &str) -> std::borrow::Cow<'_, str> {
    if s.is_ascii() {
        return std::borrow::Cow::Borrowed(s);
    }
    icu_normalizer::DecomposingNormalizerBorrowed::new_nfd().normalize(s)
}

/// Whether file systems usually ignore case here, so that `A.txt` and `a.txt` are one file:
/// what [`ignores_case`] goes by when it cannot tell.
const CASE_INSENSITIVE: bool = cfg!(windows) || cfg!(target_os = "macos");

/// `name` in other case, for a name in ASCII with a letter. Other names are not used to tell:
/// Unicode's full mappings (`ß` to `SS`) are not those file systems fold names by.
fn other_case(name: &str) -> Option<String> {
    if !name.is_ascii() {
        return None;
    }
    let (upper, lower) = (name.to_ascii_uppercase(), name.to_ascii_lowercase());
    if upper == lower {
        None
    } else if name == upper {
        Some(lower)
    } else {
        Some(upper)
    }
}

/// Whether the file system holding `dir` finds its entries under the other spelling
/// `respell` gives their names: `None` when no entry tells. Links are passed over, and on
/// Unix files with other names too, as either may be the same file under another name.
fn finds_respelt(dir: &Path, respell: impl Fn(&str) -> Option<String>) -> Option<bool> {
    for entry in std::fs::read_dir(dir).ok()?.flatten().take(64) {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if !kind.is_dir() && entry.metadata().map_or(true, |m| m.nlink() > 1) {
                continue;
            }
        }
        let name = entry.file_name();
        let Some(other) = name.to_str().and_then(&respell) else {
            continue;
        };
        let (path, alias) = (entry.path(), dir.join(other));
        match std::fs::symlink_metadata(&alias) {
            // Not found, or found as an entry of its own: the names are told apart.
            // Unless the entry itself is gone meanwhile, which tells nothing.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if std::fs::symlink_metadata(&path).is_ok() {
                    return Some(false);
                }
                continue;
            }
            Ok(md) if md.file_type().is_symlink() => return Some(false),
            // Not looked up (a name too long in the other spelling, say): tells nothing.
            Err(_) => continue,
            Ok(_) => {}
        }
        if let Ok(same) = same_file::is_same_file(&path, &alias) {
            return Some(same);
        }
    }
    None
}

/// The longest path that Windows takes as it is, with room for a file name of the old kind: the
/// standard library gives longer ones in the form that has no limit, but only full ones.
const WINDOWS_PATH: usize = 247;

/// `path`, or its full form where Windows would not take it. A relative path is short enough by
/// itself and still too long together with the current folder. Elsewhere it is `path`.
pub fn reachable(path: PathBuf) -> PathBuf {
    if cfg!(windows) && path.is_relative() {
        let full = std::path::absolute(&path).ok();
        if let Some(full) = full.filter(|full| full.as_os_str().len() > WINDOWS_PATH) {
            return full;
        }
    }
    path
}

/// Whether two paths lead to the same file or folder, which is there: also through links, and on
/// Windows through this computer's own share of a drive. Neither is opened where that is not
/// needed: a pipe would wait for a program to write to it.
#[cfg(unix)]
pub fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let place = |p: &Path| std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
    place(a).is_some_and(|a| Some(a) == place(b))
}

#[cfg(not(unix))]
pub fn same_file(a: &Path, b: &Path) -> bool {
    if same_file::is_same_file(a, b).unwrap_or(false) {
        return true;
    }
    // Windows numbers a file otherwise when it is asked for over the network.
    let place = |p: &Path| p.canonicalize().ok().map(without_own_share);
    place(a).is_some_and(|a| Some(a) == place(b))
}

/// A full path on Windows, with this computer's own share of a drive as the drive.
pub fn without_own_share(path: PathBuf) -> PathBuf {
    if !cfg!(windows) {
        return path;
    }
    let computer = std::env::var("COMPUTERNAME").unwrap_or_default();
    match path.to_str().and_then(|p| own_share(p, &computer)) {
        Some(path) => path.into(),
        None => path,
    }
}

/// The drive that `path`, such as `\\?\UNC\localhost\C$\notes.txt`, leads to when it is a share
/// that Windows makes of each drive of this computer, whose name is `computer`.
fn own_share(path: &str, computer: &str) -> Option<String> {
    let rest = path
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| path.strip_prefix(r"\\"))?;
    let (host, rest) = rest.split_once('\\')?;
    let own = [computer, "localhost", "127.0.0.1"];
    if !own.iter().any(|own| host.eq_ignore_ascii_case(own)) {
        return None;
    }
    let (share, rest) = rest.split_once('\\').unwrap_or((rest, ""));
    let drive = share.strip_suffix('$').filter(|d| d.len() == 1)?;
    let letter = drive.starts_with(|c: char| c.is_ascii_alphabetic());
    letter.then(|| format!(r"\\?\{}:\{rest}", drive.to_ascii_uppercase()))
}

/// Whether the file system holding `dir` ignores case. On macOS the volume says so itself.
/// Elsewhere, and where it cannot tell, a case-sensitive folder on Windows and a case-folding
/// one on Linux are told by whether an entry of `dir` is found under its name in other case as
/// the same file, or, with no entry to tell by, whether `dir` itself is found so in its parent
/// (which may be another volume, when `dir` is where one is mounted).
pub fn ignores_case(dir: &Path) -> bool {
    #[cfg(target_os = "macos")]
    if let Some(sensitive) = mac::case_sensitive(dir) {
        return !sensitive;
    }
    if let Some(found) = finds_respelt(dir, other_case) {
        return found;
    }
    let Some(other) = dir
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(other_case)
    else {
        return CASE_INSENSITIVE;
    };
    same_file::is_same_file(dir, dir.with_file_name(other)).unwrap_or(false)
}

/// Whether the file system holding `dir` finds names whatever Unicode form they are written in,
/// as APFS and HFS+ find `é` written as one character or as `e` and an accent. Other volumes
/// (SMB shares, exFAT) are told by an entry of `dir` with such a name, and with none are taken
/// to tell the forms apart, as matching them where they do not would look a file up under a
/// name it does not have. Only macOS volumes are known to ignore the form.
pub fn ignores_normalization(dir: &Path) -> bool {
    #[cfg(target_os = "macos")]
    if mac::file_system(dir).is_some_and(|t| t == "apfs" || t == "hfs") {
        return true;
    }
    let other_form = |name: &str| {
        let composed = compose(name);
        if composed != name {
            return Some(composed.into_owned());
        }
        let decomposed = decompose(name);
        (decomposed != name).then(|| decomposed.into_owned())
    };
    finds_respelt(dir, other_form).unwrap_or(false)
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    /// The POSIX.1e calls of the system library that read and write a file's access control
    /// list, which `libc` does not declare.
    #[allow(non_camel_case_types)]
    type acl_t = *mut c_void;
    extern "C" {
        fn acl_get_fd(fd: c_int) -> acl_t;
        fn acl_get_link_np(path: *const c_char, kind: c_int) -> acl_t;
        fn acl_set_link_np(path: *const c_char, kind: c_int, acl: acl_t) -> c_int;
        fn acl_to_text(acl: acl_t, len: *mut isize) -> *mut c_char;
        fn acl_from_text(text: *const c_char) -> acl_t;
        fn acl_free(obj: *mut c_void) -> c_int;
    }

    pub fn acl(file: &std::fs::File) -> Option<String> {
        read_acl(file).ok().flatten()
    }

    pub fn read_acl(file: &std::fs::File) -> std::io::Result<Option<String>> {
        // SAFETY: file stays open while acl_get_fd runs.
        let acl = unsafe { acl_get_fd(file.as_raw_fd()) };
        // SAFETY: acl is null on error or an owned ACL returned by the OS.
        unsafe { optional_acl(acl) }
    }

    pub fn acl_at(path: &Path) -> std::io::Result<Option<String>> {
        let path = c_path(path).ok_or_else(|| std::io::Error::other("path"))?;
        // SAFETY: path is nul terminated and any returned ACL is owned by optional_acl.
        unsafe { optional_acl(acl_get_link_np(path.as_ptr(), ACL_TYPE_EXTENDED)) }
    }

    // Accepts a null ACL immediately after a failed system call or a live ACL from the OS.
    unsafe fn optional_acl(acl: acl_t) -> std::io::Result<Option<String>> {
        if acl.is_null() {
            let e = std::io::Error::last_os_error();
            return match e.raw_os_error() {
                Some(libc::ENOENT | libc::ENOTSUP) => Ok(None),
                _ => Err(e),
            };
        }
        // SAFETY: acl is owned and valid.
        unsafe { acl_text(acl).map(Some) }
    }

    // The caller passes a live ACL that must be freed once.
    unsafe fn acl_text(acl: acl_t) -> std::io::Result<String> {
        // SAFETY: the caller passed a live ACL. acl_to_text returns an allocated,
        // nul-terminated string on success, and each allocation is freed once.
        unsafe {
            let text = acl_to_text(acl, std::ptr::null_mut());
            let result = if text.is_null() {
                Err(std::io::Error::last_os_error())
            } else {
                let value = CStr::from_ptr(text).to_string_lossy().into_owned();
                acl_free(text.cast());
                Ok(value)
            };
            acl_free(acl);
            result
        }
    }

    /// `ACL_TYPE_EXTENDED` of `<sys/acl.h>`, the only kind macOS has.
    const ACL_TYPE_EXTENDED: c_int = 0x100;

    /// By path, so that a file its permissions keep from being read still gets its list; a
    /// link put there meanwhile gets it itself, not what it points to.
    pub fn set_acl(path: &Path, text: &str) -> std::io::Result<()> {
        let text = CString::new(text).map_err(std::io::Error::other)?;
        let path = c_path(path).ok_or_else(|| std::io::Error::other("path"))?;
        // SAFETY: valid C strings; the list made is freed once.
        unsafe {
            let acl = acl_from_text(text.as_ptr());
            if acl.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let set = acl_set_link_np(path.as_ptr(), ACL_TYPE_EXTENDED, acl);
            let error = std::io::Error::last_os_error();
            acl_free(acl);
            if set == 0 {
                Ok(())
            } else {
                Err(error)
            }
        }
    }

    fn c_path(dir: &Path) -> Option<CString> {
        CString::new(dir.as_os_str().as_bytes()).ok()
    }

    /// Whether the volume holding `dir` tells names apart by case, as it says itself.
    pub fn case_sensitive(dir: &Path) -> Option<bool> {
        let path = c_path(dir)?;
        // SAFETY: a valid C string; pathconf only reads it.
        match unsafe { libc::pathconf(path.as_ptr(), libc::_PC_CASE_SENSITIVE) } {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    /// The kind of file system holding `dir`, as `mount` names it: `apfs`, `hfs`, `smbfs`.
    pub fn file_system(dir: &Path) -> Option<String> {
        let path = c_path(dir)?;
        // SAFETY: `buf` is plain data that statfs fills in on success; the path is a valid C
        // string.
        let buf = unsafe {
            let mut buf: libc::statfs = std::mem::zeroed();
            (libc::statfs(path.as_ptr(), &mut buf) == 0).then_some(buf)
        }?;
        let name: Vec<u8> = buf
            .f_fstypename
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c as u8)
            .collect();
        String::from_utf8(name).ok()
    }
}

/// Whether saving over an existing file first keeps its previous contents as `<name>.bak`.
pub fn set_backup(on: bool) {
    BACKUP.store(on, Ordering::Relaxed);
}

pub fn backup_on() -> bool {
    BACKUP.load(Ordering::Relaxed)
}

/// A journal file this program holds the lock of, let go of when it is dropped. Closing the
/// file alone is not enough: a program being started at that moment holds a copy of every
/// open file until it runs, and with it the lock, so a window listing the journals then would
/// find this one in use. Letting the lock go explicitly frees it for those copies too.
pub(crate) struct Locked(pub(crate) std::fs::File);

impl std::ops::Deref for Locked {
    type Target = std::fs::File;
    fn deref(&self) -> &std::fs::File {
        &self.0
    }
}

impl std::ops::DerefMut for Locked {
    fn deref_mut(&mut self) -> &mut std::fs::File {
        &mut self.0
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// `bytes` in lowercase hexadecimal, as digests are written.
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// The SHA-256 of everything `from` still has to read, without holding it in memory.
pub fn sha256_of(from: &mut impl std::io::Read) -> std::io::Result<[u8; 32]> {
    use sha2::Digest;
    let mut hasher = sha2::Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match from.read(&mut buffer) {
            Ok(0) => return Ok(hasher.finalize().into()),
            Ok(n) => hasher.update(&buffer[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// A path in the form Windows accepts however long it is, once it is longer than the old
/// 260-character limit. The standard library does this itself, but calls into the system from
/// elsewhere — the rename in `tempfile`, for one — are refused without it, for the file renamed
/// as for its new name: see [`staging_dir`]. Shorter paths, and every path on other systems, are
/// left exactly as they are.
pub fn long_path(path: &Path) -> std::borrow::Cow<'_, Path> {
    long_path_for(path, 0)
}

/// As [`long_path`], for a folder that a name of up to `room` characters will be made in: the
/// limit is on the whole path, so a folder just under it still cannot hold a file.
pub fn long_path_for(path: &Path, room: usize) -> std::borrow::Cow<'_, Path> {
    use std::borrow::Cow;
    #[cfg(not(windows))]
    {
        let _ = room;
        Cow::Borrowed(path)
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use std::path::{Component, Prefix};
        // 260 is the limit for a whole path; the separator before the name counts too.
        if path.as_os_str().len() + room + 1 < 255 {
            return Cow::Borrowed(path);
        }
        // `\\?\` turns off the rewriting of a path, so it has to be absolute and plain first.
        let Ok(full) = std::path::absolute(path) else {
            return Cow::Borrowed(path);
        };
        let wide: Vec<u16> = full.as_os_str().encode_wide().collect();
        let (prefix, rest) = match full.components().next() {
            Some(Component::Prefix(p)) => match p.kind() {
                Prefix::Verbatim(_) | Prefix::VerbatimUNC(..) | Prefix::VerbatimDisk(_) => {
                    return Cow::Owned(full)
                }
                Prefix::Disk(_) => (r"\\?\", &wide[..]),
                // `\\server\share` becomes `\\?\UNC\server\share`.
                Prefix::UNC(..) => (r"\\?\UNC", &wide[1..]),
                Prefix::DeviceNS(_) => return Cow::Owned(full),
            },
            _ => return Cow::Owned(full),
        };
        let joined: Vec<u16> = prefix.encode_utf16().chain(rest.iter().copied()).collect();
        Cow::Owned(PathBuf::from(std::ffi::OsString::from_wide(&joined)))
    }
}

/// How the name of a temporary file starts that a file is written to before it takes its place.
const STAGED: &str = ".oxidemerge-";

/// The folder `dir` as given to `tempfile` to make a file named [`STAGED`] in it, whose name it
/// ends with six characters of its own.
fn staging_dir(dir: &Path) -> std::borrow::Cow<'_, Path> {
    long_path_for(dir, STAGED.len() + 16)
}

fn writing(path: &Path) -> String {
    crate::i18n::trf("msg.cannot_write", &[("file", path.display().to_string())])
}

/// Whether a backup of `path` is made, with backups `on`: never inside an extracted archive,
/// where the `.bak` would be packed into the archive with the rest, nor inside a folder fetched
/// from a server, where saving the folder would upload it.
pub fn backs_up(path: &Path, on: bool) -> bool {
    on && !super::archive::inside_extraction(path) && !super::remote::inside_fetch(path)
}

pub fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".bak");
    path.with_file_name(name)
}

struct StagedBackup {
    temp: tempfile::NamedTempFile,
    target: PathBuf,
    permissions: std::fs::Permissions,
}

impl StagedBackup {
    fn prepare(path: &Path) -> Result<Self> {
        let target = backup_path(path);
        match std::fs::symlink_metadata(&target) {
            Ok(md) if md.is_dir() => anyhow::bail!("{}", writing(&target)),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| writing(&target)),
        }
        let src = open_regular(path).with_context(|| writing(&target))?;
        let (temp, md) = stage_copy(src, path, &target, true)?;
        Ok(Self {
            temp,
            target,
            permissions: md.permissions(),
        })
    }

    fn publish(self) -> std::io::Result<()> {
        let Self {
            temp,
            target,
            permissions,
        } = self;
        let old = std::fs::symlink_metadata(&target).map(|m| m.permissions());
        let unlocked = cfg!(windows) && make_writable(&target);
        let mut path = temp.into_temp_path();
        match rename_staged(&path, &target) {
            Ok(()) => {
                let _ = path.keep();
                #[cfg(windows)]
                std::fs::set_permissions(&target, permissions)?;
                #[cfg(not(windows))]
                let _ = permissions;
                Ok(())
            }
            Err(e) => {
                if let (true, Ok(p)) = (unlocked, old) {
                    let _ = std::fs::set_permissions(&target, p);
                }
                // The live file is already committed. Keep the original data available
                // under the temporary name if publishing the backup failed.
                path.disable_cleanup(true);
                Err(std::io::Error::new(
                    e.kind(),
                    format!("{}: {e}", writing(&path)),
                ))
            }
        }
    }
}

#[cfg(test)]
fn keep_backup(path: &Path) -> Result<()> {
    Ok(StagedBackup::prepare(path)?.publish()?)
}

/// A device, pipe or terminal (`/dev/stdout`), written straight to, as it can't be replaced.
/// Files kept under `/dev/` (`/dev/shm`) are not.
fn is_special(path: &Path) -> bool {
    let in_dev = cfg!(unix)
        && path.starts_with("/dev/")
        && !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file());
    in_dev || std::fs::metadata(path).is_ok_and(|m| !m.is_file() && !m.is_dir())
}

/// Writes `bytes` to a temporary file next to `path` and renames it over `path`, so a crash or
/// a full disk leaves either the old or the new contents. A symbolic link is followed, and the
/// file keeps its permissions. A file with other hard links is parted from them, which keep
/// the old contents: written in place, it would rewrite the copies that backups made with hard
/// links (rsnapshot, `cp -al`) and package stores (pnpm) share, and a crash would tear it.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<Option<std::io::Error>> {
    write_atomic_with_backup_warning(path, bytes, backup_on())
}

pub fn write_atomic_with(path: &Path, bytes: &[u8], backup: bool) -> Result<()> {
    write_atomic_with_backup_warning(path, bytes, backup)?.map_or(Ok(()), |e| Err(e.into()))
}

/// A backup publication error after the new contents have been committed.
pub fn write_atomic_with_backup_warning(
    path: &Path,
    bytes: &[u8],
    backup: bool,
) -> Result<Option<std::io::Error>> {
    write_atomic_by(path, &mut |out| out.write_all(bytes), backup)
}

/// Writes what `write` gives, as [`write_atomic_with`] without a backup, for contents that are
/// too large to hold.
pub fn write_atomic_stream(
    path: &Path,
    mut write: impl FnMut(&mut dyn Write) -> Result<()>,
) -> Result<()> {
    let mut write = |file: &mut std::fs::File| {
        let mut out = std::io::BufWriter::with_capacity(1 << 20, file);
        write(&mut out).map_err(std::io::Error::other)?;
        out.flush()
    };
    write_atomic_by(path, &mut write, false)?.map_or(Ok(()), |e| Err(e.into()))
}

/// Writes the contents of a file to be.
type Contents<'a> = &'a mut dyn FnMut(&mut std::fs::File) -> std::io::Result<()>;

fn write_atomic_by(path: &Path, write: Contents, backup: bool) -> Result<Option<std::io::Error>> {
    if is_special(path) {
        std::fs::File::create(path)
            .and_then(|mut file| write(&mut file))
            .with_context(|| writing(path))?;
        return Ok(None);
    }
    let target = match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => {
            link_destination(path).with_context(|| writing(path))?
        }
        _ => path.to_path_buf(),
    };
    let old = match std::fs::metadata(&target) {
        Ok(md) => Some(md),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).with_context(|| writing(path)),
    };
    let dir = match target.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    write_staged_with_backup(
        &target,
        dir,
        write,
        old.as_ref(),
        true,
        backs_up(&target, backup),
    )
    .with_context(|| writing(path))
}

/// The file the symbolic link `path` leads to, through any links after it. A link to a file
/// not there (yet) leads to the path it names, for the file to be made there, as an editor
/// writing through the link would.
fn link_destination(path: &Path) -> std::io::Result<PathBuf> {
    match std::fs::canonicalize(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        found => return found,
    }
    let mut at = path.to_path_buf();
    // As many links as Linux follows before giving up (`ELOOP`).
    for _ in 0..40 {
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() => {
                let to = std::fs::read_link(&at)?;
                // An absolute target replaces the path; a relative one is from the link's folder.
                at = at.parent().map_or_else(|| to.clone(), |dir| dir.join(&to));
            }
            // Nothing there, or something made there meanwhile: written to as it is.
            Ok(_) => return Ok(at),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(at),
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("too many levels of symbolic links"))
}

pub fn saved_status(file: String, backup_warning: Option<std::io::Error>) -> String {
    let saved = crate::i18n::trf("msg.saved", &[("file", file)]);
    let Some(warning) = backup_warning else {
        return saved;
    };
    let warning = crate::i18n::trf("msg.backup_warning", &[("error", warning.to_string())]);
    format!("{saved} · {warning}")
}

/// Analysis reports replace only the named directory entry; a symlink planted at the final
/// destination after validation must never redirect a report into an unrelated input file.
pub fn write_atomic_report(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .canonicalize()?;
    let target = dir.join(
        path.file_name()
            .ok_or_else(|| anyhow::anyhow!("Invalid report name"))?,
    );
    let old = match std::fs::symlink_metadata(&target) {
        Ok(m) if m.is_file() && !m.file_type().is_symlink() => Some(m),
        Ok(_) => anyhow::bail!("Report target is a link or special file"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    write_staged(&target, &dir, bytes, old.as_ref(), false).with_context(|| writing(path))
}

/// Writes `bytes` to a temporary file in `dir`, then renames it over `target`.
/// If staging or replacement fails, return the error without writing into the original.
fn write_staged(
    target: &Path,
    dir: &Path,
    bytes: &[u8],
    old: Option<&std::fs::Metadata>,
    ordinary_file: bool,
) -> std::io::Result<()> {
    let mut write = |file: &mut std::fs::File| file.write_all(bytes);
    write_staged_with_backup(target, dir, &mut write, old, ordinary_file, false).map(|_| ())
}

fn write_staged_with_backup(
    target: &Path,
    dir: &Path,
    write: Contents,
    old: Option<&std::fs::Metadata>,
    ordinary_file: bool,
    backup: bool,
) -> std::io::Result<Option<std::io::Error>> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(STAGED);
    #[cfg(unix)]
    if old.is_none() && ordinary_file {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o666));
    }
    #[cfg(not(unix))]
    let _ = ordinary_file;
    let mut tmp = builder.tempfile_in(staging_dir(dir))?;
    #[cfg(windows)]
    if old.is_some() {
        protect_windows_stage(target, tmp.path())?;
    }
    write(tmp.as_file_mut())?;
    if old.is_none() {
        tmp.as_file().sync_all()?;
        return tmp
            .persist_noclobber(long_path(target))
            .map(|_| None)
            .map_err(|e| e.error);
    }
    // The file replaced keeps its extended attributes, then its owner and group where this
    // user may give them (root, or a group the user is in); first, as a change of owner clears
    // the set-ID bits.
    #[cfg(unix)]
    let perm = old.map(|md| {
        use std::os::unix::fs::PermissionsExt;
        keep_xattrs(target, tmp.as_file());
        let (owner, group) = keep_owner(tmp.as_file(), md);
        std::fs::Permissions::from_mode(kept_mode(md.permissions().mode(), owner, group))
    });
    #[cfg(not(unix))]
    let perm = old.map(std::fs::Metadata::permissions);
    // Windows can neither remove a read-only temporary file nor rename over a read-only file,
    // so there a read-only file is made writable for the rename and read-only again after it.
    #[cfg(unix)]
    if let Some(p) = &perm {
        let _ = tmp.as_file().set_permissions(p.clone());
    }
    // On disk with all of the above before it takes the file's place.
    tmp.as_file().sync_all()?;
    let backup = backup
        .then(|| StagedBackup::prepare(target))
        .transpose()
        .map_err(std::io::Error::other)?;
    publish_staged_write(tmp, target, perm, backup)
}

fn publish_staged_write(
    tmp: tempfile::NamedTempFile,
    target: &Path,
    perm: Option<std::fs::Permissions>,
    backup: Option<StagedBackup>,
) -> std::io::Result<Option<std::io::Error>> {
    let unlocked =
        !cfg!(unix) && perm.as_ref().is_some_and(|p| p.readonly()) && make_writable(target);
    let written = persist(tmp, target);
    if unlocked {
        if let Some(p) = perm {
            let _ = std::fs::set_permissions(target, p);
        }
    }
    written?;
    Ok(backup.and_then(|backup| backup.publish().err()))
}

/// Gives `file` the owner and group in `md`, or the group alone where only that is allowed.
/// Tells whether it has that owner, and that group, after.
#[cfg(unix)]
fn keep_owner(file: &std::fs::File, md: &std::fs::Metadata) -> (bool, bool) {
    use std::os::unix::fs::MetadataExt;
    let Ok(now) = file.metadata() else {
        return (false, false);
    };
    give_owner((now.uid(), now.gid()), (md.uid(), md.gid()), |u, g| {
        std::os::unix::fs::fchown(file, u, g)
    })
}

/// Changes the owner and group `now` to `want` with `chown`, or the group alone where only
/// that is allowed. Tells whether the owner, and the group, are the ones wanted after.
#[cfg(unix)]
fn give_owner(
    now: (u32, u32),
    want: (u32, u32),
    chown: impl Fn(Option<u32>, Option<u32>) -> std::io::Result<()>,
) -> (bool, bool) {
    let owner = now.0 == want.0;
    let group = now.1 == want.1;
    if owner && group {
        return (true, true);
    }
    if chown(Some(want.0), Some(want.1)).is_ok() {
        return (true, true);
    }
    let group = group || chown(None, Some(want.1)).is_ok();
    (owner, group)
}

/// The mode a file takes from the one it replaces. Running as an owner or a group it could
/// not keep is not handed to the one it has instead, and the group it has instead gets what
/// everyone else gets: its members are held to the group's permissions alone, so with none
/// they would be shut out of a file all others may read.
#[cfg(unix)]
fn kept_mode(mode: u32, owner: bool, group: bool) -> u32 {
    let mode = set_id_kept(mode, owner, group);
    if group {
        mode
    } else {
        (mode & !0o070) | ((mode & 0o007) << 3)
    }
}

/// `mode` without running as an owner or a group the file does not have, as `cp` copies.
#[cfg(unix)]
fn set_id_kept(mode: u32, owner: bool, group: bool) -> u32 {
    let mut mode = mode;
    if !owner {
        mode &= !0o4000;
    }
    if !group {
        mode &= !0o2000;
    }
    mode
}

/// Gives `tmp`, about to take the place of the file `old` describes, that file's owner and
/// group where this user may give them, then its permissions, less any meant for an owner or
/// a group it could not keep. Set on the open file, as a name could lead elsewhere.
pub(crate) fn take_place_of(tmp: &std::fs::File, old: &std::fs::Metadata) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let (owner, group) = keep_owner(tmp, old);
        let mode = kept_mode(old.permissions().mode(), owner, group);
        tmp.set_permissions(std::fs::Permissions::from_mode(mode))
    }
    #[cfg(not(unix))]
    tmp.set_permissions(old.permissions())
}

/// Gives `tmp`, a copy of the file `from` describes, the owner and group of the file `owner`
/// describes where this user may give them (with none, it keeps those it was made with), then
/// the permissions of `from` as `cp` copies them: without running as an owner or a group of
/// `from` that the copy does not have.
///
/// With `acl`, `tmp` has the access list of the file `owner` describes, whose group
/// permissions are its mask: those are kept, as the source's would narrow or widen what the
/// list grants.
pub(crate) fn give_copy_access(
    tmp: &std::fs::File,
    from: &std::fs::Metadata,
    owner: Option<&std::fs::Metadata>,
    acl: bool,
) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if let Some(owner) = owner {
            keep_owner(tmp, owner);
        }
        let now = tmp.metadata()?;
        let mut mode = set_id_kept(
            from.mode(),
            now.uid() == from.uid(),
            now.gid() == from.gid(),
        );
        if let (true, Some(owner)) = (acl, owner) {
            mode = with_mask_of(mode, owner.mode());
        }
        tmp.set_permissions(std::fs::Permissions::from_mode(mode))
    }
    #[cfg(not(unix))]
    {
        let _ = (owner, acl);
        tmp.set_permissions(from.permissions())
    }
}

/// `mode` with the group permissions of `of`: the mask of the access list a file kept.
#[cfg(unix)]
fn with_mask_of(mode: u32, of: u32) -> u32 {
    (mode & !0o070) | (of & 0o070)
}

/// Who a file or folder belongs to and what it allows, to give it back later.
#[derive(Clone, Debug)]
pub struct Access {
    permissions: std::fs::Permissions,
    #[cfg(unix)]
    owner: (u32, u32),
}

impl Access {
    /// Whether a file with metadata `md` has this access: the same permissions and owner.
    pub(crate) fn same_as(&self, md: &std::fs::Metadata) -> bool {
        let now = Access::of(md);
        #[cfg(unix)]
        if now.owner != self.owner {
            return false;
        }
        now.permissions == self.permissions
    }

    pub fn of(md: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Access {
            permissions: md.permissions(),
            #[cfg(unix)]
            owner: (md.uid(), md.gid()),
        }
    }

    #[cfg(unix)]
    pub(crate) fn restore_unix(path: &Path, owner: (u32, u32), mode: u32) -> std::io::Result<()> {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let now = std::fs::symlink_metadata(path)?;
        if now.file_type().is_symlink() {
            return Err(std::io::Error::other(format!(
                "{} was replaced by a link",
                path.display()
            )));
        }
        let (owner, group) = give_owner((now.uid(), now.gid()), owner, |u, g| {
            std::os::unix::fs::lchown(path, u, g)
        });
        let mode = kept_mode(mode, owner, group);
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
    }

    /// Gives `path` this owner and group where this user may, and these permissions, less
    /// any meant for an owner or group it could not give. Only a file or folder is given
    /// them: a link put in its place is left alone, as setting permissions would follow it.
    pub fn restore(&self, path: &Path) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            Self::restore_unix(path, self.owner, self.permissions.mode())
        }
        #[cfg(not(unix))]
        std::fs::set_permissions(path, self.permissions.clone())
    }
}

#[cfg(windows)]
pub(super) fn windows_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    long_path(path)
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect()
}

/// Reads the DACL as SDDL so a journal can store and safely parse it on recovery.
#[cfg(windows)]
pub(super) fn windows_dacl(path: &Path) -> std::io::Result<Option<String>> {
    use windows_sys::Win32::Security::{GetFileSecurityW, DACL_SECURITY_INFORMATION};

    let path = windows_path(path);
    read_windows_dacl(|data, length, needed| {
        // SAFETY: path is nul terminated and the caller supplies valid output buffers.
        unsafe {
            GetFileSecurityW(
                path.as_ptr(),
                DACL_SECURITY_INFORMATION,
                data,
                length,
                needed,
            )
        }
    })
}

#[cfg(windows)]
fn windows_dacl_of(file: &std::fs::File) -> std::io::Result<Option<String>> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Security::{GetKernelObjectSecurity, DACL_SECURITY_INFORMATION};
    read_windows_dacl(|data, length, needed| {
        // SAFETY: file stays open while the API initializes the supplied buffers.
        unsafe {
            GetKernelObjectSecurity(
                file.as_raw_handle(),
                DACL_SECURITY_INFORMATION,
                data,
                length,
                needed,
            )
        }
    })
}

#[cfg(windows)]
fn read_windows_dacl(
    mut read: impl FnMut(windows_sys::Win32::Security::PSECURITY_DESCRIPTOR, u32, *mut u32) -> i32,
) -> std::io::Result<Option<String>> {
    use windows_sys::Win32::Foundation::{
        LocalFree, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED,
    };
    use windows_sys::Win32::Security::{
        Authorization::ConvertSecurityDescriptorToStringSecurityDescriptorW,
        DACL_SECURITY_INFORMATION,
    };
    let mut needed = 0;
    // SAFETY: the name is nul terminated, and Win32 writes only to the supplied buffers.
    unsafe {
        if read(std::ptr::null_mut(), 0, &mut needed) == 0 {
            let err = std::io::Error::last_os_error();
            match err.raw_os_error().map(|e| e as u32) {
                Some(ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED) => return Ok(None),
                Some(ERROR_INSUFFICIENT_BUFFER) => {}
                _ => return Err(err),
            }
        }
        // A descriptor is never empty: a size of zero would leave `data` dangling for the
        // conversion below.
        if needed == 0 {
            return Err(std::io::Error::other("empty security descriptor"));
        }
        let length = needed;
        let mut descriptor = vec![0u32; (length as usize).div_ceil(4)];
        let data = descriptor.as_mut_ptr().cast();
        if read(data, length, &mut needed) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let (mut text, mut length) = (std::ptr::null_mut(), 0);
        if ConvertSecurityDescriptorToStringSecurityDescriptorW(
            data,
            1,
            DACL_SECURITY_INFORMATION,
            &mut text,
            &mut length,
        ) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        let text_data = std::slice::from_raw_parts(text, length as usize);
        let result = String::from_utf16(text_data.strip_suffix(&[0]).unwrap_or(text_data))
            .map(|s| normalize_windows_dacl_sddl(&s));
        LocalFree(text.cast());
        result.map(Some).map_err(std::io::Error::other)
    }
}

/// SDDL that round-trips through [`set_windows_dacl`]. Setting a DACL clears the auto-inherit
/// control flags (`AI`, `AR`), and the converter can leave trailing NULs in the string.
#[cfg(windows)]
fn normalize_windows_dacl_sddl(text: &str) -> String {
    let text = text.trim_end_matches('\0');
    let Some(rest) = text.strip_prefix("D:") else {
        return text.to_string();
    };
    let Some((flags, aces)) = rest.split_once('(') else {
        return text.to_string();
    };
    let flags = flags.replace("AI", "").replace("AR", "");
    format!("D:{flags}({aces}")
}

#[cfg(windows)]
pub(super) fn set_windows_dacl(path: &Path, text: &str) -> std::io::Result<()> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::{
        Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
        GetSecurityDescriptorControl, SetFileSecurityW, DACL_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION, SE_DACL_PROTECTED,
        UNPROTECTED_DACL_SECURITY_INFORMATION,
    };

    let path = windows_path(path);
    let text: Vec<_> = text.encode_utf16().chain(Some(0)).collect();
    let mut data = std::ptr::null_mut();
    // SAFETY: Win32 parses a terminated string and owns the descriptor until LocalFree.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text.as_ptr(),
            1,
            &mut data,
            std::ptr::null_mut(),
        ) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        let (mut control, mut revision) = (0, 0);
        let result = if GetSecurityDescriptorControl(data, &mut control, &mut revision) == 0 {
            Err(std::io::Error::last_os_error())
        } else {
            let inheritance = if control & SE_DACL_PROTECTED != 0 {
                PROTECTED_DACL_SECURITY_INFORMATION
            } else {
                UNPROTECTED_DACL_SECURITY_INFORMATION
            };
            if SetFileSecurityW(path.as_ptr(), DACL_SECURITY_INFORMATION | inheritance, data) == 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        };
        LocalFree(data);
        result
    }
}

/// The access list stored separately from a merge's recovery copy.
pub(super) struct NativeAcl {
    #[cfg(any(windows, target_os = "macos"))]
    text: Option<String>,
}

impl NativeAcl {
    pub(super) fn read(path: &Path) -> std::io::Result<Self> {
        #[cfg(windows)]
        let text = windows_dacl(path)?;
        #[cfg(target_os = "macos")]
        let text = mac::acl_at(path)?;
        #[cfg(not(any(windows, target_os = "macos")))]
        let _ = path;
        Ok(Self {
            #[cfg(any(windows, target_os = "macos"))]
            text,
        })
    }

    pub(super) fn restore(&self, path: &Path) -> std::io::Result<()> {
        #[cfg(windows)]
        if let Some(acl) = &self.text {
            set_windows_dacl(path, acl)?;
        }
        #[cfg(target_os = "macos")]
        match self.text.as_deref() {
            Some(acl) => set_mac_acl(path, acl)?,
            None if mac::acl_at(path)?.is_some() => set_mac_acl(path, "!#acl 1\n")?,
            None => {}
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        let _ = path;
        Ok(())
    }
}

/// Apply an existing Windows file's DACL before the staging file receives any data.
#[cfg(windows)]
pub(super) fn protect_windows_stage(target: &Path, staging: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(target) {
        Ok(md) if md.is_file() => {
            if let Some(acl) = windows_dacl(target)? {
                set_windows_dacl(staging, &acl)?;
            }
            Ok(())
        }
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Renames the temporary file `tmp` over `target`, or removes it. Windows refuses while
/// another program, such as a virus scanner or the search indexer, has `target` open without
/// sharing it, so there the rename is tried again for about a second.
pub(crate) fn persist(tmp: tempfile::NamedTempFile, target: &Path) -> std::io::Result<()> {
    persist_with_acl(tmp, target, true)
}

pub(super) fn persist_with_acl(
    tmp: tempfile::NamedTempFile,
    target: &Path,
    preserve_destination_acl: bool,
) -> std::io::Result<()> {
    #[cfg(any(windows, target_os = "macos"))]
    if preserve_destination_acl {
        match std::fs::symlink_metadata(target) {
            Ok(md) if md.is_file() => {
                #[cfg(windows)]
                if let Some(acl) = windows_dacl(target)? {
                    set_windows_dacl(tmp.path(), &acl)?;
                }
                #[cfg(target_os = "macos")]
                if let Some(acl) = mac::acl_at(target)? {
                    set_mac_acl(tmp.path(), &acl)?;
                }
                tmp.as_file().sync_all()?;
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = preserve_destination_acl;
    let path = tmp.into_temp_path();
    rename_staged(&path, target)?;
    let _ = path.keep();
    Ok(())
}

fn rename_staged(path: &Path, target: &Path) -> std::io::Result<()> {
    let mut waits = [10, 20, 50, 100, 200, 300, 400].into_iter();
    loop {
        match std::fs::rename(path, target) {
            Ok(()) => return Ok(()),
            // access denied, sharing violation, lock violation; a folder is denied for good
            Err(e)
                if cfg!(windows)
                    && matches!(e.raw_os_error(), Some(5 | 32 | 33))
                    && !target.is_dir() =>
            {
                match waits.next() {
                    Some(ms) => std::thread::sleep(std::time::Duration::from_millis(ms)),
                    None => return Err(e),
                }
            }
            Err(e) => return Err(e),
        }
    }
}

/// Clears the read-only flag of the file `path`; whether it was set and is now cleared.
pub(crate) fn make_writable(path: &Path) -> bool {
    let Ok(md) = std::fs::symlink_metadata(path) else {
        return false;
    };
    let mut perm = md.permissions();
    if !md.is_file() || !perm.readonly() {
        return false;
    }
    // For the owner only: clearing read-only on Unix would let everyone write.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        perm.set_mode(perm.mode() | 0o200);
    }
    #[cfg(not(unix))]
    {
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
    }
    std::fs::set_permissions(path, perm).is_ok()
}

/// Lets the owner of the file `path` write it, as setting its time or its user attributes
/// needs: on Unix whenever the owner may not, whoever else may; elsewhere as
/// [`make_writable`]. Its permissions are put back after.
pub(crate) fn writable_for_owner(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let Ok(md) = std::fs::symlink_metadata(path) else {
            return;
        };
        let mode = md.permissions().mode();
        if md.is_file() && mode & 0o200 == 0 {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode | 0o200));
        }
    }
    #[cfg(not(unix))]
    make_writable(path);
}

/// Opens a regular input without waiting on a pipe if its type changed before the open.
pub(crate) fn open_regular(path: &Path) -> std::io::Result<std::fs::File> {
    let not_file = || std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a regular file");
    if !std::fs::metadata(path)?.is_file() {
        return Err(not_file());
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(not_file());
    }
    Ok(file)
}

/// Copies the file `from` over `to` as [`write_atomic`] writes, so a crash or a full disk
/// leaves `to` whole. `to` gets the permissions and modification time of `from`, as `cp`
/// copies: a file replaced keeps its owner and group where this user may give them, and its
/// security label and access lists; a new one has the group new files get there (this user's,
/// or the folder's where it is set-group-ID, and on macOS); and running as the owner or group
/// of `from` is dropped where the copy has another. With `backup`, the file it replaces is
/// kept as `<name>.bak`. `to` itself is replaced, not a file a symbolic link there points to.
pub fn copy_atomic(from: &Path, to: &Path, backup: bool) -> Result<()> {
    copy_atomic_with_backup_warning(from, to, backup)?.map_or(Ok(()), |e| Err(e.into()))
}

/// [`copy_atomic`]. A backup that cannot be published after the copy is committed is
/// `Ok(Some(error))`, and the original bytes stay in the staged backup.
pub(super) fn copy_atomic_with_backup_warning(
    from: &Path,
    to: &Path,
    backup: bool,
) -> Result<Option<std::io::Error>> {
    copy_file_atomic(from, to, backup, CopyPlacement::Replace)
}

pub(super) fn copy_atomic_new(from: &Path, to: &Path) -> Result<()> {
    copy_file_atomic(from, to, false, CopyPlacement::New).map(|_| ())
}

enum CopyPlacement {
    Replace,
    New,
}

fn copy_file_atomic(
    from: &Path,
    to: &Path,
    backup: bool,
    place: CopyPlacement,
) -> Result<Option<std::io::Error>> {
    let copying = || format!("copy {} -> {}", from.display(), to.display());
    let src = open_regular(from).with_context(copying)?;
    let (tmp, md) = stage_copy(src, from, to, false)?;
    #[cfg(unix)]
    let _ = md;
    let backup = (backs_up(to, backup) && to.is_file())
        .then(|| StagedBackup::prepare(to))
        .transpose()?;
    if matches!(place, CopyPlacement::New) {
        let placed = tmp
            .persist_noclobber(long_path(to))
            .map_err(|e| e.error)
            .with_context(copying)?;
        #[cfg(windows)]
        placed
            .set_permissions(md.permissions())
            .with_context(copying)?;
        #[cfg(not(windows))]
        let _ = placed;
        return Ok(None);
    }
    // Windows can neither remove a read-only temporary file nor rename over a read-only
    // file, so there the permissions are set after the rename, with a read-only file made
    // writable for it.
    #[cfg(not(unix))]
    let placed = {
        let old = std::fs::symlink_metadata(to).map(|m| m.permissions());
        let unlocked = make_writable(to);
        match persist(tmp, to) {
            Ok(()) => {
                let _ = std::fs::set_permissions(to, md.permissions());
                Ok(())
            }
            Err(e) => {
                if let (true, Ok(p)) = (unlocked, old) {
                    let _ = std::fs::set_permissions(to, p);
                }
                Err(e)
            }
        }
    };
    #[cfg(unix)]
    let placed = persist(tmp, to);
    placed.with_context(copying)?;
    if let Some(backup) = backup {
        if let Err(e) = backup.publish() {
            return Ok(Some(std::io::Error::other(format!("{}: {e}", copying()))));
        }
    }
    Ok(None)
}

fn stage_copy(
    mut src: std::fs::File,
    from: &Path,
    to: &Path,
    source_access: bool,
) -> Result<(tempfile::NamedTempFile, std::fs::Metadata)> {
    let copying = || format!("copy {} -> {}", from.display(), to.display());
    let dir = match to.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    std::fs::create_dir_all(dir).with_context(copying)?;
    let md = src.metadata().with_context(copying)?;
    let modified = md.modified().ok();
    let mut tmp = tempfile::Builder::new()
        .prefix(STAGED)
        .tempfile_in(staging_dir(dir))
        .with_context(copying)?;
    #[cfg(windows)]
    if source_access {
        if let Some(acl) = windows_dacl_of(&src).with_context(copying)? {
            set_windows_dacl(tmp.path(), &acl).with_context(copying)?;
        }
    } else {
        protect_windows_stage(to, tmp.path()).with_context(copying)?;
    }
    std::io::copy(&mut src, tmp.as_file_mut()).with_context(copying)?;
    if let Some(t) = modified {
        let _ = tmp.as_file().set_modified(t);
    }
    copy_mac_metadata(&src, tmp.as_file());
    // `to` itself is replaced, so a file there keeps its owner and group where this user may
    // give them, and who may use it; a new one has the group new files get there. The copy
    // does not run as an owner or a group other than `from`'s. Set before the rename: after
    // it, the name could lead elsewhere.
    #[cfg(unix)]
    {
        if source_access {
            // A backup of a file owned by someone else still goes through: keep the owner and
            // group where allowed, and drop set-id bits that would apply to the wrong user.
            use std::os::unix::fs::PermissionsExt;
            let (owner, group) = keep_owner(tmp.as_file(), &md);
            let mode = kept_mode(md.permissions().mode(), owner, group);
            tmp.as_file()
                .set_permissions(std::fs::Permissions::from_mode(mode))
                .with_context(copying)?;
            #[cfg(any(target_os = "linux", target_os = "android"))]
            linux_xattrs::copy_backup_access(&src, tmp.as_file()).with_context(copying)?;
            #[cfg(target_os = "macos")]
            match mac::read_acl(&src).with_context(copying)? {
                Some(acl) => set_mac_acl(tmp.path(), &acl).with_context(copying)?,
                None if mac::acl_at(tmp.path()).with_context(copying)?.is_some() => {
                    set_mac_acl(tmp.path(), "!#acl 1\n").with_context(copying)?;
                }
                None => {}
            }
        } else {
            let old = std::fs::symlink_metadata(to).ok().filter(|m| m.is_file());
            let acl = old.is_some() && copy_linux_xattrs(to, tmp.as_file(), Xattrs::Access);
            // Some drives, such as FAT ones, refuse to change them.
            let _ = give_copy_access(tmp.as_file(), &md, old.as_ref(), acl);
        }
    }
    tmp.as_file().sync_all().with_context(copying)?;
    Ok((tmp, md))
}

/// Deletes a file, or with backups on, renames it to `<name>.bak`.
pub fn remove(path: &Path) -> Result<()> {
    remove_with(path, BACKUP.load(Ordering::Relaxed))
}

fn remove_with(path: &Path, backup: bool) -> Result<()> {
    if backs_up(path, backup) {
        std::fs::symlink_metadata(path).with_context(|| writing(path))?;
        let bak = backup_path(path);
        let permissions = std::fs::symlink_metadata(&bak).map(|m| m.permissions());
        let unlocked = cfg!(windows) && make_writable(&bak);
        let renamed = std::fs::rename(path, &bak);
        if let (true, Err(_), Ok(p)) = (unlocked, &renamed, permissions) {
            let _ = std::fs::set_permissions(&bak, p);
        }
        renamed.with_context(|| writing(&bak))
    } else {
        std::fs::remove_file(path).with_context(|| {
            crate::i18n::trf("msg.cannot_delete", &[("file", path.display().to_string())])
        })
    }
}

/// Deletes `dir` and the folders holding it while they are empty, up to `root` (kept).
pub fn remove_empty_dirs(dir: &Path, root: &Path) {
    let mut dir = dir;
    while dir != root && dir.starts_with(root) && std::fs::remove_dir(dir).is_ok() {
        match dir.parent() {
            Some(p) => dir = p,
            None => break,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The published digests of the standard, of data read in pieces and past the size of the
    /// buffer, with a read that a signal interrupts.
    #[test]
    fn this_computers_own_share_of_a_drive_is_the_drive() {
        let own = |path: &str| own_share(path, "DESK-1");
        for path in [
            r"\\?\UNC\localhost\C$\a\b.txt",
            r"\\localhost\c$\a\b.txt",
            r"\\desk-1\C$\a\b.txt",
            r"\\?\UNC\127.0.0.1\c$\a\b.txt",
        ] {
            assert_eq!(own(path).as_deref(), Some(r"\\?\C:\a\b.txt"), "{path}");
        }
        assert_eq!(own(r"\\localhost\D$").as_deref(), Some(r"\\?\D:\"));
        for other in [
            r"\\desk-2\C$\a.txt",
            r"\\localhost\files\a.txt",
            r"\\localhost\ADMIN$\a.txt",
            r"\\localhost\$\a.txt",
            r"\\localhost",
            r"\\?\C:\a.txt",
            r"C:\a.txt",
            "/a",
        ] {
            assert_eq!(own(other), None, "{other}");
        }
    }

    #[test]
    fn a_path_stays_as_it_is_unless_windows_would_not_take_it() {
        let short = PathBuf::from("left/file.txt");
        assert_eq!(reachable(short.clone()), short);
        // Just short enough by itself, so too long in any folder.
        let long = PathBuf::from("left").join("x".repeat(WINDOWS_PATH - "left/".len()));
        let full = std::path::absolute(&long).unwrap();
        assert!(full.as_os_str().len() > WINDOWS_PATH);
        assert_eq!(
            reachable(long.clone()),
            if cfg!(windows) { &full } else { &long }.clone()
        );
        assert_eq!(reachable(full.clone()), full);
    }

    #[test]
    fn sha256_of_a_reader_gives_the_published_digests() {
        struct Pieces<'a>(&'a [u8], usize);
        impl std::io::Read for Pieces<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.1 += 1;
                if self.1 == 2 {
                    return Err(std::io::ErrorKind::Interrupted.into());
                }
                let n = buf.len().min(self.0.len()).min(50_001);
                buf[..n].copy_from_slice(&self.0[..n]);
                self.0 = &self.0[n..];
                Ok(n)
            }
        }
        for (data, digest) in [
            (
                Vec::new(),
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            ),
            (
                b"abc".to_vec(),
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
            (
                vec![b'a'; 1_000_000],
                "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0",
            ),
        ] {
            assert_eq!(hex(&sha256_of(&mut Pieces(&data, 0)).unwrap()), digest);
        }
    }

    /// Saving a file keeps its group, here one of the user's other groups where there is one.
    #[cfg(unix)]
    #[test]
    fn saving_keeps_the_group() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("shared.txt");
        std::fs::write(&file, b"old").unwrap();
        let mine = std::fs::metadata(&file).unwrap().gid();
        let Some(other) = other_group(mine) else {
            eprintln!("skipped: this user is in no group but the file's");
            return;
        };
        let f = std::fs::File::open(&file).unwrap();
        std::os::unix::fs::fchown(&f, None, Some(other)).unwrap();
        drop(f);
        write_atomic_with(&file, b"new", false).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
        assert_eq!(std::fs::metadata(&file).unwrap().gid(), other);
    }

    /// A copy that replaces a file keeps that file's group; a new one has this user's, not
    /// the group of the file it is copied from, and does not run as that group.
    #[cfg(unix)]
    #[test]
    fn copies_keep_the_group_of_where_they_go() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("from.txt");
        std::fs::write(&from, b"new").unwrap();
        let mine = std::fs::metadata(&from).unwrap().gid();
        let Some(other) = other_group(mine) else {
            eprintln!("skipped: this user is in no group but the file's");
            return;
        };
        let replaced = dir.path().join("replaced.txt");
        std::fs::write(&replaced, b"old").unwrap();
        std::os::unix::fs::chown(&replaced, None, Some(other)).unwrap();
        copy_atomic(&from, &replaced, false).unwrap();
        assert_eq!(std::fs::read(&replaced).unwrap(), b"new");
        assert_eq!(std::fs::metadata(&replaced).unwrap().gid(), other);

        std::os::unix::fs::chown(&from, None, Some(other)).unwrap();
        std::fs::set_permissions(&from, std::fs::Permissions::from_mode(0o2775)).unwrap();
        let added = dir.path().join("added.txt");
        copy_atomic(&from, &added, false).unwrap();
        let md = std::fs::metadata(&added).unwrap();
        assert_eq!(md.gid(), mine);
        assert_eq!(md.permissions().mode() & 0o7777, 0o0775);
    }

    /// One of this user's groups other than `mine`, or for root any other.
    #[cfg(unix)]
    pub(crate) fn other_group(mine: u32) -> Option<u32> {
        // SAFETY: `geteuid` takes nothing and cannot fail.
        if unsafe { libc::geteuid() } == 0 {
            return Some(mine ^ 1);
        }
        // SAFETY: the first call only counts the groups, the second fills in at most that many.
        let groups = unsafe {
            let n = libc::getgroups(0, std::ptr::null_mut());
            let mut list = vec![0; n.max(0) as usize];
            let n = libc::getgroups(n, list.as_mut_ptr());
            list.truncate(n.max(0) as usize);
            list
        };
        groups.into_iter().find(|&g| g != mine)
    }

    /// Saving a file with another name leaves the other one as it was, as a backup made with
    /// hard links needs.
    #[cfg(unix)]
    #[test]
    fn saving_leaves_other_hard_links_alone() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.txt"), dir.path().join("b.txt"));
        std::fs::write(&a, b"old\n").unwrap();
        std::fs::hard_link(&a, &b).unwrap();
        write_atomic_with(&a, b"new\n", false).unwrap();
        assert_eq!(std::fs::read(&a).unwrap(), b"new\n");
        assert_eq!(std::fs::read(&b).unwrap(), b"old\n");
        assert_eq!(std::fs::metadata(&b).unwrap().nlink(), 1);
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub(crate) fn set_xattr(path: &Path, name: &str, value: &[u8]) -> bool {
        use std::os::unix::ffi::OsStrExt;
        let p = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        let n = std::ffi::CString::new(name).unwrap();
        // SAFETY: both strings end in a nul, and `value` holds the bytes given.
        unsafe {
            libc::setxattr(
                p.as_ptr(),
                n.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
            ) == 0
        }
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub(crate) fn get_xattr(path: &Path, name: &str) -> Option<Vec<u8>> {
        use std::os::unix::ffi::OsStrExt;
        let p = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        let n = std::ffi::CString::new(name).unwrap();
        let mut buf = vec![0u8; 256];
        // SAFETY: both strings end in a nul, and `buf` holds the bytes given.
        let got =
            unsafe { libc::getxattr(p.as_ptr(), n.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
        (got >= 0).then(|| {
            buf.truncate(got as usize);
            buf
        })
    }

    /// A POSIX access list as the kernel stores it in `system.posix_acl_access`: a version,
    /// then each entry's tag, permissions and id.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub(crate) fn raw_acl(entries: &[(u16, u16, u32)]) -> Vec<u8> {
        let mut out = 2u32.to_le_bytes().to_vec();
        for (tag, perm, id) in entries {
            out.extend(tag.to_le_bytes());
            out.extend(perm.to_le_bytes());
            out.extend(id.to_le_bytes());
        }
        out
    }

    /// An access list granting the user with id 4242 reading and writing, as `setfacl -m
    /// u:4242:rw` on a file of mode 0664 leaves it.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub(crate) fn acl_for_4242() -> Vec<u8> {
        const ANY: u32 = u32::MAX;
        raw_acl(&[
            (0x01, 6, ANY),
            (0x02, 6, 4242),
            (0x04, 4, ANY),
            (0x10, 6, ANY),
            (0x20, 4, ANY),
        ])
    }

    /// A copy over a file with an access list keeps the list and its mask, not the group
    /// permissions of the file copied, which would take writing away from the user it names.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn a_copy_keeps_the_access_list_and_its_mask() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("from.txt"), dir.path().join("to.txt"));
        std::fs::write(&from, b"new").unwrap();
        std::fs::set_permissions(&from, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::write(&to, b"old").unwrap();
        if !set_xattr(&to, "system.posix_acl_access", &acl_for_4242()) {
            eprintln!("skipped: this file system takes no access lists");
            return;
        }
        copy_atomic(&from, &to, false).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"new");
        assert_eq!(
            get_xattr(&to, "system.posix_acl_access").as_deref(),
            Some(&acl_for_4242()[..])
        );
        let mode = std::fs::metadata(&to).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o664);
    }

    /// Saving keeps a file's extended attributes; a copy over it keeps only who may use it.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn saving_keeps_extended_attributes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tagged.txt");
        std::fs::write(&file, b"old").unwrap();
        if !set_xattr(&file, "user.oxidemerge.test", b"kept") {
            eprintln!("skipped: this file system takes no user attributes");
            return;
        }
        write_atomic_with(&file, b"new", false).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
        assert_eq!(get_xattr(&file, "user.oxidemerge.test").unwrap(), b"kept");

        let from = dir.path().join("from.txt");
        std::fs::write(&from, b"copied").unwrap();
        copy_atomic(&from, &file, false).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"copied");
        assert_eq!(get_xattr(&file, "user.oxidemerge.test"), None);
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn copies_take_only_the_attributes_of_who_may_use_them() {
        use linux_xattrs::wanted;
        for name in [
            "security.selinux",
            "security.SMACK64",
            "system.posix_acl_access",
        ] {
            assert!(wanted(name.as_bytes(), Xattrs::Access), "{name}");
            assert!(wanted(name.as_bytes(), Xattrs::All), "{name}");
        }
        // Labels a program runs with go only with the same file.
        for name in ["security.SMACK64EXEC", "security.SMACK64MMAP"] {
            assert!(!wanted(name.as_bytes(), Xattrs::Access), "{name}");
            assert!(wanted(name.as_bytes(), Xattrs::All), "{name}");
        }
        assert!(!wanted(b"user.xdg.origin.url", Xattrs::Access));
        assert!(wanted(b"user.xdg.origin.url", Xattrs::All));
        for name in ["security.capability", "security.ima", "security.evm"] {
            assert!(!wanted(name.as_bytes(), Xattrs::All), "{name}");
            assert!(!wanted(name.as_bytes(), Xattrs::Access), "{name}");
        }
    }

    /// Saving a file on macOS keeps its extended attributes, such as Finder tags.
    #[cfg(target_os = "macos")]
    #[test]
    fn saving_keeps_mac_extended_attributes() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tagged.txt");
        std::fs::write(&file, b"old").unwrap();
        let path = std::ffi::CString::new(file.as_os_str().as_bytes()).unwrap();
        let name = c"com.oxidemerge.test";
        // SAFETY: both strings end in a nul, and the value holds the bytes given.
        let set = unsafe {
            libc::setxattr(
                path.as_ptr(),
                name.as_ptr(),
                b"kept".as_ptr().cast(),
                4,
                0,
                0,
            )
        };
        assert_eq!(set, 0);
        write_atomic_with(&file, b"new", false).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
        let mut buf = [0u8; 16];
        // SAFETY: both strings end in a nul, and `buf` holds the bytes given.
        let got = unsafe {
            libc::getxattr(
                path.as_ptr(),
                name.as_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                0,
                0,
            )
        };
        assert_eq!(&buf[..got.max(0) as usize], b"kept");
    }

    #[cfg(unix)]
    #[test]
    fn bits_for_an_owner_or_group_not_kept_are_dropped() {
        assert_eq!(kept_mode(0o6754, true, true), 0o6754);
        assert_eq!(kept_mode(0o6754, false, true), 0o2754);
        assert_eq!(kept_mode(0o6754, true, false), 0o4744);
        assert_eq!(kept_mode(0o6754, false, false), 0o0744);
        assert_eq!(kept_mode(0o0660, true, false), 0o0600);
    }

    /// Permissions put back on a path a link has taken are not put on what it leads to.
    #[cfg(unix)]
    #[test]
    fn restoring_leaves_a_link_alone() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        std::fs::write(&target, b"x").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
        let access = Access::of(&std::fs::metadata(&target).unwrap());
        let wide = Access {
            permissions: std::fs::Permissions::from_mode(0o777),
            ..access
        };
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(wide.restore(&link).is_err());
        let mode = std::fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o600);
        wide.restore(&target).unwrap();
        let mode = std::fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o777);
    }

    #[cfg(unix)]
    #[test]
    fn a_kept_access_list_keeps_its_mask() {
        assert_eq!(with_mask_of(0o4644, 0o0664), 0o4664);
        assert_eq!(with_mask_of(0o0775, 0o0640), 0o0745);
    }

    #[cfg(unix)]
    #[test]
    fn copies_drop_only_the_set_id_bits_they_cannot_keep() {
        assert_eq!(set_id_kept(0o6775, true, true), 0o6775);
        assert_eq!(set_id_kept(0o6775, false, true), 0o2775);
        assert_eq!(set_id_kept(0o6775, true, false), 0o4775);
        assert_eq!(set_id_kept(0o6775, false, false), 0o0775);
    }

    #[test]
    fn an_entry_gone_while_it_is_looked_at_tells_nothing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Gone.txt"), "").unwrap();
        // The entry goes before its other spelling is looked up.
        let respell = |name: &str| {
            std::fs::remove_file(dir.path().join(name)).unwrap();
            Some("never-there".to_string())
        };
        assert_eq!(finds_respelt(dir.path(), respell), None);
    }

    #[test]
    fn ignores_case_tells_by_the_folders_entries() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Probe.txt"), "").unwrap();
        // Told by an entry, whatever the folder's own name says.
        assert_eq!(
            finds_respelt(dir.path(), other_case),
            Some(dir.path().join("PROBE.TXT").exists())
        );
    }

    #[test]
    fn names_case_maps_change_the_length_of_are_not_used_to_tell() {
        assert_eq!(other_case("stra\u{df}e.txt"), None);
        assert_eq!(other_case("\u{fb01}le.txt"), None);
        assert_eq!(other_case("123"), None);
        assert_eq!(other_case("Read.me").as_deref(), Some("READ.ME"));
        assert_eq!(other_case("READ.ME").as_deref(), Some("read.me"));
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("stra\u{df}e.txt"), "").unwrap();
        assert_eq!(finds_respelt(dir.path(), other_case), None);
    }

    #[cfg(unix)]
    #[test]
    fn links_and_hard_links_are_passed_over() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join("target"), "").unwrap();
        std::os::unix::fs::symlink("target", d.join("link")).unwrap();
        std::fs::hard_link(d.join("target"), d.join("other")).unwrap();
        // Each name "found" under another name that is the same file: not a sign of case.
        let respell = |name: &str| match name {
            "link" => Some("target".to_string()),
            "target" => Some("other".to_string()),
            "other" => Some("target".to_string()),
            _ => None,
        };
        assert_eq!(finds_respelt(d, respell), None);
    }

    #[test]
    fn unicode_form_is_told_by_an_entry_written_in_one() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("caf\u{e9}.txt"), "").unwrap();
        let found = dir.path().join("cafe\u{301}.txt").exists()
            && same_file::is_same_file(
                dir.path().join("caf\u{e9}.txt"),
                dir.path().join("cafe\u{301}.txt"),
            )
            .unwrap_or(false);
        assert_eq!(ignores_normalization(dir.path()), found);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_copy_of_a_file_that_denies_deleting_it_can_be_replaced_and_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("a.txt"), dir.path().join("b.txt"));
        std::fs::write(&from, "x").unwrap();
        let chmod = |args: &[&str], path: &Path| {
            std::process::Command::new("/bin/chmod")
                .args(args)
                .arg(path)
                .status()
                .unwrap()
                .success()
        };
        assert!(chmod(&["+a", "everyone deny delete"], &from));
        let first = copy_atomic(&from, &to, false);
        let again = copy_atomic(&from, &to, false);
        let removed = std::fs::remove_file(&to);
        // Lets the temporary folder be removed.
        chmod(&["-N"], &from);
        let _ = chmod(&["-N"], &to);
        first.unwrap();
        again.unwrap();
        removed.unwrap();
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".oxidemerge-"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_acl_is_read_and_put_back() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::write(&a, "").unwrap();
        std::fs::write(&b, "").unwrap();
        assert_eq!(mac_acl(&std::fs::File::open(&a).unwrap()), None);
        let ok = std::process::Command::new("/bin/chmod")
            .args(["+a", "everyone deny delete"])
            .arg(&a)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let acl = mac_acl(&std::fs::File::open(&a).unwrap()).unwrap();
        // Even onto a file that may not be read.
        std::fs::set_permissions(&b, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
        set_mac_acl(&b, &acl).unwrap();
        let removed = std::fs::remove_file(&b);
        for p in [&a, &b] {
            let _ = std::process::Command::new("/bin/chmod")
                .arg("-N")
                .arg(p)
                .status();
        }
        assert!(removed.is_err(), "the deny entry was put back");
        assert!(acl.contains("deny"), "{acl}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_volumes_say_how_they_match_names() {
        let dir = tempfile::tempdir().unwrap();
        let kind = mac::file_system(dir.path()).unwrap();
        assert!(!kind.is_empty());
        let sensitive = mac::case_sensitive(dir.path()).unwrap();
        std::fs::write(dir.path().join("Probe.txt"), "").unwrap();
        assert_eq!(!sensitive, dir.path().join("PROBE.TXT").exists());
        assert_eq!(ignores_case(dir.path()), !sensitive);
        if kind == "apfs" || kind == "hfs" {
            assert!(ignores_normalization(dir.path()));
        }
    }

    // Windows may report a name too long as not found.
    #[cfg(unix)]
    #[test]
    fn an_other_spelling_not_looked_up_tells_nothing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a"), "").unwrap();
        // Longer than any file system takes: the lookup fails, but not as "not found".
        let long = |_: &str| Some("x".repeat(4096));
        assert_eq!(finds_respelt(dir.path(), long), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_copy_keeps_extended_attributes_on_macos() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("a.txt"), dir.path().join("b.txt"));
        std::fs::write(&from, "x").unwrap();
        let name = CString::new("com.example.oxidemerge-test").unwrap();
        let path = |p: &Path| CString::new(p.as_os_str().as_bytes()).unwrap();
        let value = b"tagged";
        // SAFETY: valid C strings and a buffer of the length given.
        let set = unsafe {
            libc::setxattr(
                path(&from).as_ptr(),
                name.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
                0,
            )
        };
        assert_eq!(set, 0);
        copy_atomic(&from, &to, false).unwrap();
        let mut buf = [0u8; 16];
        // SAFETY: as above, into a buffer of the length given.
        let n = unsafe {
            libc::getxattr(
                path(&to).as_ptr(),
                name.as_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                0,
                0,
            )
        };
        assert_eq!(&buf[..n.max(0) as usize], value);
    }

    #[test]
    fn a_short_path_is_left_alone_and_a_long_one_is_given_its_extended_form() {
        let short = Path::new("a.txt");
        assert_eq!(long_path(short).as_ref(), short);
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join(
            (0..10)
                .map(|i| format!("a-directory-with-a-rather-long-name-{i:02}"))
                .collect::<Vec<_>>()
                .join(std::path::MAIN_SEPARATOR_STR),
        );
        assert!(deep.as_os_str().len() > 260);
        let long = long_path(&deep);
        if cfg!(windows) {
            let text = long.to_string_lossy();
            assert!(text.starts_with(r"\\?\"), "{text}");
            assert!(
                text.ends_with("a-directory-with-a-rather-long-name-09"),
                "{text}"
            );
            // A path already given that way is not given it twice.
            assert_eq!(long_path(&long).as_ref(), long.as_ref());
            // Still the same place: it can be made and found again.
            std::fs::create_dir_all(&long).unwrap();
            assert!(long.is_dir() && deep.is_dir());
        } else {
            assert_eq!(long.as_ref(), deep.as_path());
        }
    }

    /// New files are made, replaced, copied and backed up below a folder whose path alone is
    /// longer than Windows' old limit, as they are elsewhere.
    #[test]
    fn files_are_written_and_copied_where_the_path_is_very_long() {
        let dir = tempfile::tempdir().unwrap();
        let deep = (0..8).fold(dir.path().to_path_buf(), |at, i| {
            at.join(format!("a-directory-with-a-rather-long-name-{i:02}"))
        });
        std::fs::create_dir_all(&deep).unwrap();
        assert!(deep.as_os_str().len() > 260);
        let read = |name: &str| std::fs::read_to_string(deep.join(name)).unwrap();

        write_atomic_with(&deep.join("new.txt"), b"one", false).unwrap();
        assert_eq!(read("new.txt"), "one");
        write_atomic_with(&deep.join("new.txt"), b"two", true).unwrap();
        assert_eq!(
            (read("new.txt"), read("new.txt.bak")),
            ("two".into(), "one".into())
        );
        write_atomic_report(&deep.join("report.html"), b"report").unwrap();
        assert_eq!(read("report.html"), "report");
        copy_atomic_new(&deep.join("new.txt"), &deep.join("copy.txt")).unwrap();
        assert_eq!(read("copy.txt"), "two");
        copy_atomic(&deep.join("report.html"), &deep.join("copy.txt"), true).unwrap();
        assert_eq!(
            (read("copy.txt"), read("copy.txt.bak")),
            ("report".into(), "two".into())
        );
        // Nothing is left of the files they were staged in.
        assert_eq!(std::fs::read_dir(&deep).unwrap().count(), 5);
    }

    /// A link to a file not there yet makes that file, through a chain of relative links,
    /// and leaves the links as they are. A missing folder on the way is told with the name.
    #[cfg(unix)]
    #[test]
    fn saving_through_a_dangling_link_makes_its_target() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("drafts")).unwrap();
        let first = dir.path().join("notes.md");
        std::os::unix::fs::symlink("hop.md", &first).unwrap();
        std::os::unix::fs::symlink("drafts/notes.md", dir.path().join("hop.md")).unwrap();
        write_atomic(&first, b"text").unwrap();
        assert!(std::fs::symlink_metadata(&first)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("drafts/notes.md")).unwrap(),
            "text"
        );

        let nowhere = dir.path().join("nowhere.md");
        std::os::unix::fs::symlink("gone/x.md", &nowhere).unwrap();
        let e = write_atomic(&nowhere, b"text").unwrap_err();
        assert!(format!("{e:#}").contains("nowhere.md"), "{e:#}");

        let looped = dir.path().join("loop.md");
        std::os::unix::fs::symlink("loop.md", &looped).unwrap();
        assert!(write_atomic(&looped, b"text").is_err());
    }

    #[test]
    fn replaces_contents_keeps_permissions_and_follows_links() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "old").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
        }
        write_atomic(&file, b"new").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "new");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o640);
            let link = dir.path().join("link.txt");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            write_atomic(&link, b"via link").unwrap();
            assert!(std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "via link");
        }
        let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().collect();
        assert!(names
            .iter()
            .all(|e| !e.file_name().to_string_lossy().starts_with(".oxidemerge-")));

        write_atomic(&dir.path().join("new.txt"), b"fresh").unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("new.txt")).unwrap(),
            "fresh"
        );
    }

    #[cfg(unix)]
    #[test]
    fn recovery_copy_requires_a_vacant_destination() {
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("copy");
        let target = dir.path().join("target");
        std::fs::write(&copy, "saved").unwrap();
        std::fs::write(&target, "another writer").unwrap();
        assert!(copy_atomic_new(&copy, &target).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "another writer");
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "saved");
    }

    #[test]
    fn a_new_save_keeps_a_file_created_after_it_checked_the_destination() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("result.txt");
        std::fs::write(&target, "other writer").unwrap();
        let e = write_staged(&target, dir.path(), b"new contents", None, true).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(target).unwrap(), "other writer");
    }

    #[cfg(unix)]
    #[test]
    fn new_files_are_not_made_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("new.txt");
        write_atomic(&file, b"x").unwrap();
        let usual = {
            let probe = dir.path().join("probe");
            std::fs::write(&probe, "").unwrap();
            std::fs::metadata(probe).unwrap().permissions().mode() & 0o777
        };
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, usual);
        assert_eq!(std::fs::read(&file).unwrap(), b"x");
    }

    #[test]
    fn keeps_a_backup_when_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("b.txt");
        std::fs::write(&file, "first").unwrap();
        write_atomic_with(&file, b"second", true).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "second");
        assert_eq!(
            std::fs::read_to_string(backup_path(&file)).unwrap(),
            "first"
        );
        // a read-only file leaves a read-only backup, which the next backup replaces
        let mut perm = std::fs::metadata(&file).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(&file, perm).unwrap();
        write_atomic_with(&file, b"third", true).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "third");
        assert!(std::fs::metadata(&file).unwrap().permissions().readonly());
        assert_eq!(
            std::fs::read_to_string(backup_path(&file)).unwrap(),
            "second"
        );
        let source = dir.path().join("source.txt");
        std::fs::write(&source, "fourth").unwrap();
        let mut perm = std::fs::metadata(&source).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(&source, perm).unwrap();
        for _ in 0..2 {
            copy_atomic(&source, &file, true).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "fourth");
        assert_eq!(
            std::fs::read_to_string(backup_path(&file)).unwrap(),
            "fourth"
        );
        remove_with(&file, true).unwrap();
        assert_eq!(
            std::fs::read_to_string(backup_path(&file)).unwrap(),
            "fourth"
        );
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .filter(|n| n.to_string_lossy().starts_with(".oxidemerge-"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[cfg(unix)]
    #[test]
    fn devices_are_written_in_place() {
        write_atomic_with(Path::new("/dev/null"), b"x", true).unwrap();
        assert!(!Path::new("/dev/null.bak").exists());
        assert!(is_special(Path::new("/dev/stdout")));
    }

    #[cfg(unix)]
    #[test]
    fn read_only_files_become_writable_for_their_owner_alone() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ro.txt");
        std::fs::write(&file, "x").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).unwrap();
        assert!(make_writable(&file));
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o644);
    }

    #[test]
    fn copies_whole_files_with_their_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("from.txt"), dir.path().join("sub/to.txt"));
        std::fs::write(&from, "new").unwrap();
        let old_time = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1 << 30);
        std::fs::File::options()
            .write(true)
            .open(&from)
            .unwrap()
            .set_modified(old_time)
            .unwrap();
        copy_atomic(&from, &to, true).unwrap();
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "new");
        assert_eq!(
            std::fs::metadata(&to).unwrap().modified().unwrap(),
            old_time
        );
        assert!(!backup_path(&to).exists());
        std::fs::write(&to, "old").unwrap();
        let mut perm = std::fs::metadata(&to).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(&to, perm).unwrap();
        copy_atomic(&from, &to, true).unwrap();
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(backup_path(&to)).unwrap(), "old");
        assert!(!std::fs::metadata(&to).unwrap().permissions().readonly());
        // A read-only file is replaced, not written into: a link to it keeps the old content.
        std::fs::write(&to, "old").unwrap();
        let alias = dir.path().join("alias.txt");
        std::fs::hard_link(&to, &alias).unwrap();
        let mut perm = std::fs::metadata(&to).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(&to, perm).unwrap();
        copy_atomic(&from, &to, false).unwrap();
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(&alias).unwrap(), "old");
        make_writable(&alias);
        #[cfg(unix)]
        {
            let elsewhere = dir.path().join("elsewhere.txt");
            std::fs::write(&elsewhere, "untouched").unwrap();
            let link = dir.path().join("link.txt");
            std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
            copy_atomic(&from, &link, false).unwrap();
            assert!(!std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink());
            assert_eq!(std::fs::read_to_string(&link).unwrap(), "new");
            assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "untouched");
        }
        assert!(copy_atomic(&dir.path().join("missing"), &to, false).is_err());
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "new");
    }

    #[cfg(unix)]
    #[test]
    fn staging_and_replacement_failures_preserve_existing_files() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let protected = dir.path().join("protected");
        std::fs::create_dir(&protected).unwrap();
        let target = protected.join("target.txt");
        let source = dir.path().join("source.txt");
        std::fs::write(&target, b"original").unwrap();
        std::fs::write(&source, b"replacement").unwrap();
        let old = std::fs::metadata(&target).unwrap();
        std::fs::set_permissions(&protected, std::fs::Permissions::from_mode(0o555)).unwrap();

        // Privileged users can bypass directory permissions, so they cannot exercise this case.
        let probe = protected.join("probe");
        if std::fs::write(&probe, b"").is_ok() {
            std::fs::set_permissions(&protected, std::fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }

        // The file is writable, but its directory prevents staging and replacement.
        let staging = write_atomic_with(&target, b"replacement", false);
        let after_staging = std::fs::read(&target).unwrap();
        let copying = copy_atomic(&source, &target, false);
        let after_copying = std::fs::read(&target).unwrap();
        // Stage outside the protected directory to reach the failed rename independently.
        let replacing = write_staged(&target, dir.path(), b"replacement", Some(&old), true);
        let after_replacing = std::fs::read(&target).unwrap();
        std::fs::set_permissions(&protected, std::fs::Permissions::from_mode(0o755)).unwrap();

        assert!(staging.is_err());
        assert_eq!(after_staging, b"original");
        assert!(copying.is_err());
        assert_eq!(after_copying, b"original");
        assert!(replacing.is_err());
        assert_eq!(after_replacing, b"original");
        assert!(std::fs::read_dir(dir.path()).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".oxidemerge-")));
    }

    #[test]
    fn removes_a_file_or_keeps_it_as_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("c.txt");
        std::fs::write(&file, "gone").unwrap();
        remove_with(&file, false).unwrap();
        assert!(!file.exists() && !backup_path(&file).exists());
        std::fs::write(&file, "kept").unwrap();
        remove_with(&file, true).unwrap();
        assert!(!file.exists());
        assert_eq!(std::fs::read_to_string(backup_path(&file)).unwrap(), "kept");
        assert!(remove_with(&file, false).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn backups_keep_the_original_acl_even_when_replacing_an_older_backup() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("restricted.txt");
        let backup = backup_path(&file);
        std::fs::write(&file, "private").unwrap();
        std::fs::write(&backup, "earlier").unwrap();
        assert!(std::process::Command::new("/bin/chmod")
            .args(["+a", "everyone deny write"])
            .arg(&file)
            .status()
            .unwrap()
            .success());
        assert!(std::process::Command::new("/bin/chmod")
            .args(["+a", "everyone allow read"])
            .arg(&backup)
            .status()
            .unwrap()
            .success());
        let original = mac::acl_at(&file).unwrap().unwrap();
        keep_backup(&file).unwrap();
        assert_eq!(mac::acl_at(&backup).unwrap(), Some(original));
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "private");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn backups_keep_the_original_posix_access_acl() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("restricted.txt");
        std::fs::write(&file, "private").unwrap();
        let name = "system.posix_acl_access";
        let acl = acl_for_4242();
        if !set_xattr(&file, name, &acl) {
            return; // The test directory's filesystem does not support POSIX ACLs.
        }
        keep_backup(&file).unwrap();
        assert_eq!(get_xattr(&backup_path(&file), name), Some(acl));
    }

    #[test]
    fn a_backup_publication_failure_reports_a_committed_save_and_keeps_the_original() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("result.txt");
        std::fs::write(&target, b"original").unwrap();
        let backup = StagedBackup::prepare(&target).unwrap();
        let kept = backup.temp.path().to_owned();
        let mut staged = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        staged.write_all(b"new contents").unwrap();
        std::fs::create_dir(backup_path(&target)).unwrap();

        let warning = publish_staged_write(staged, &target, None, Some(backup)).unwrap();
        assert!(warning
            .as_ref()
            .unwrap()
            .to_string()
            .contains(kept.to_str().unwrap()));
        assert_eq!(std::fs::read(&target).unwrap(), b"new contents");
        assert_eq!(std::fs::read(&kept).unwrap(), b"original");
        assert!(backup_path(&target).is_dir());
    }

    #[test]
    fn a_failed_save_keeps_the_previous_backup() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("result.txt");
        std::fs::write(&target, "current").unwrap();
        let backup = backup_path(&target);
        std::fs::write(&backup, "previous revision").unwrap();
        let staged_backup = StagedBackup::prepare(&target).unwrap();

        let mut staged = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        staged.write_all(b"new contents").unwrap();
        let old = std::fs::metadata(&target).unwrap().permissions();
        let current = dir.path().join("moved.txt");
        std::fs::rename(&target, &current).unwrap();
        std::fs::create_dir(&target).unwrap();
        assert!(publish_staged_write(staged, &target, Some(old), Some(staged_backup)).is_err());
        assert_eq!(std::fs::read_to_string(&current).unwrap(), "current");
        assert_eq!(
            std::fs::read_to_string(&backup).unwrap(),
            "previous revision"
        );
    }

    #[test]
    fn a_missing_source_does_not_remove_the_existing_backup() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("gone.txt");
        let backup = backup_path(&missing);
        std::fs::write(&backup, "last copy").unwrap();
        assert!(remove_with(&missing, true).is_err());
        assert!(keep_backup(&missing).is_err());
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "last copy");
    }

    #[cfg(windows)]
    #[test]
    fn windows_dacl_sddl_drops_auto_inherit_flags_and_trailing_nuls() {
        assert_eq!(
            normalize_windows_dacl_sddl("D:PAI(A;;FR;;;BU)\0\0"),
            "D:P(A;;FR;;;BU)"
        );
        assert_eq!(
            normalize_windows_dacl_sddl("D:AI(A;;FA;;;BA)"),
            "D:(A;;FA;;;BA)"
        );
        assert_eq!(
            normalize_windows_dacl_sddl("D:P(A;;FA;;;SY)"),
            "D:P(A;;FA;;;SY)"
        );
    }

    #[cfg(windows)]
    #[test]
    fn replacing_a_file_preserves_explicit_access_rules() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rules.txt");
        std::fs::write(&path, "old").unwrap();
        let acl = |args: &[&str]| {
            let out = std::process::Command::new("icacls")
                .arg(&path)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            out.stdout
        };
        // Convert inherited rules to explicit rules and add a distinct read grant.
        acl(&["/inheritance:d"]);
        acl(&["/grant", "*S-1-5-32-545:(R)"]);
        let before = acl(&[]);
        write_atomic_with(&path, b"new", false).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(acl(&[]), before);
    }

    #[test]
    fn removes_emptied_folders_up_to_the_root() {
        let root = tempfile::tempdir().unwrap();
        let deep = root.path().join("a/b/c");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(root.path().join("a/keep.txt"), "x").unwrap();
        remove_empty_dirs(&deep, root.path());
        assert!(!root.path().join("a/b").exists());
        assert!(root.path().join("a/keep.txt").exists());
        std::fs::remove_file(root.path().join("a/keep.txt")).unwrap();
        remove_empty_dirs(&root.path().join("a"), root.path());
        assert!(!root.path().join("a").exists() && root.path().exists());
        let outside = tempfile::tempdir().unwrap();
        remove_empty_dirs(outside.path(), root.path());
        assert!(outside.path().exists());
    }
}
