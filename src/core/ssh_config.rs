//! The parts of OpenSSH's client configuration (`~/.ssh/config`, then `/etc/ssh/ssh_config`)
//! that say how to reach a server and sign in to it, so that an SFTP connection to an alias
//! such as `prod` finds the same server, user, keys and jump hosts `ssh prod` does.
//!
//! Read as `ssh` reads it: the first value found for a keyword is the one used (each
//! `IdentityFile` adds a key instead), `Host` and `Match` blocks apply when they match, and
//! `Include` reads other files in place. A `Match` line with a criterion this program can't
//! evaluate (`exec`, which would run a command, among them) doesn't match, negated or not.
//! Other keywords are passed over.

use crate::i18n::trf;
use anyhow::{bail, Context, Result};
use std::cell::Cell;
use std::path::{Path, PathBuf};

/// Where an SSH connection goes and how it signs in, once the configuration had its say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Resolved {
    /// The name the connection was asked for, an alias perhaps.
    pub alias: String,
    /// The server's real name (`HostName`), or the alias.
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Private keys to try (`IdentityFile`), in order; `None` when none is named (the usual
    /// `~/.ssh/id_*` are tried then), an empty list when `none` turned them off.
    pub identity_files: Option<Vec<PathBuf>>,
    /// Whether only `identity_files` are tried, not every key `ssh-agent` holds.
    pub identities_only: bool,
    /// Jump hosts to go through, in order (`ProxyJump`).
    pub jumps: Vec<Jump>,
    /// A command whose input and output carry the connection (`ProxyCommand`).
    pub proxy_command: Option<String>,
    /// The name the server's key is looked up under instead of its own (`HostKeyAlias`).
    pub host_key_alias: Option<String>,
    /// Known hosts files to check instead of `~/.ssh/known_hosts` (`UserKnownHostsFile`).
    pub known_hosts_files: Option<Vec<PathBuf>>,
}

/// A jump host of `ProxyJump`: `[user@]host[:port]`, each looked up in the configuration too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Jump {
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
}

/// The values found so far, unexpanded.
#[derive(Default)]
struct Found {
    host_name: Option<String>,
    user: Option<String>,
    port: Option<String>,
    /// `None` until an `IdentityFile` is seen; `Some` then, empty after `none`.
    identity_files: Option<Vec<String>>,
    identities_only: Option<bool>,
    /// `ProxyJump` or `ProxyCommand`, whichever came first: either one, `none` included,
    /// turns the other off.
    proxy: Option<Proxied>,
    host_key_alias: Option<String>,
    known_hosts_files: Option<Vec<String>>,
}

enum Proxied {
    Jump(String),
    Command(String),
}

/// How deep `Include`s may nest, as in OpenSSH.
const MAX_INCLUDE_DEPTH: usize = 16;

/// The configuration files read, most important first: the path, the folder a relative
/// `Include` in it is in, and whether the file is the user's own (checked as `ssh` checks it).
#[cfg(not(test))]
fn files() -> Vec<(PathBuf, PathBuf, bool)> {
    let mut out = Vec::new();
    if let Some(home) = dirs::home_dir() {
        let ssh = home.join(".ssh");
        out.push((ssh.join("config"), ssh, true));
    }
    if cfg!(unix) {
        out.push((
            PathBuf::from("/etc/ssh/ssh_config"),
            PathBuf::from("/etc/ssh"),
            false,
        ));
    } else if let Some(data) = std::env::var_os("ProgramData") {
        // Checked as the user's own is: unlike `/etc/ssh`, `%ProgramData%` lets any user make
        // a folder in it, so where OpenSSH has not made `ssh` there, another user could, with a
        // `ProxyCommand` this user would run.
        let ssh = PathBuf::from(data).join("ssh");
        out.push((ssh.join("ssh_config"), ssh, true));
    }
    out
}

/// Only the file a test sets, never the user's own. Per-thread so parallel tests don't
/// overwrite one another's path.
#[cfg(test)]
fn files() -> Vec<(PathBuf, PathBuf, bool)> {
    CONFIG_PATH.with(|p| {
        p.borrow()
            .clone()
            .map(|p| {
                let dir = p.parent().map(Path::to_path_buf).unwrap_or_default();
                vec![(p, dir, true)]
            })
            .unwrap_or_default()
    })
}

// The configuration file this test thread reads instead.
#[cfg(test)]
thread_local! {
    pub(crate) static CONFIG_PATH: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// Create a test fixture with the same private permissions expected of real SSH configs.
#[cfg(test)]
pub(crate) fn write_test_config(path: &Path, contents: impl AsRef<[u8]>) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(contents.as_ref())
}

/// The local user's name, as `%u` and the user to sign in as when nothing else names one.
pub fn local_user() -> String {
    #[cfg(unix)]
    if let Some(name) = unix_login_name() {
        if !name.is_empty() {
            return name;
        }
    }
    ["USER", "USERNAME"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|u| !u.is_empty()))
        .unwrap_or_default()
}

/// The login name of this process's user, as `ssh` takes it from the password database.
#[cfg(unix)]
fn unix_login_name() -> Option<String> {
    // SAFETY: getuid cannot fail. getpwuid_r writes into `buf` and returns a pointer into it.
    unsafe {
        let uid = libc::getuid();
        let mut pwd = std::mem::MaybeUninit::<libc::passwd>::uninit();
        let mut buf = vec![0u8; 1024];
        let mut result = std::ptr::null_mut();
        loop {
            let rc = libc::getpwuid_r(
                uid,
                pwd.as_mut_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                &mut result,
            );
            if rc == libc::ERANGE {
                // No entry is this large; a library that keeps asking for more is refused
                // rather than growing the buffer without end.
                if buf.len() >= 1 << 20 {
                    return None;
                }
                buf.resize(buf.len() * 2, 0);
                continue;
            }
            if rc != 0 || result.is_null() {
                return None;
            }
            let name = std::ffi::CStr::from_ptr((*result).pw_name);
            return Some(name.to_string_lossy().into_owned());
        }
    }
}

/// How a connection to `alias` goes. A `port` or `user` given wins over the configuration's,
/// as one given to `ssh` on its command line does.
pub fn lookup(alias: &str, port: Option<u16>, user: Option<&str>) -> Result<Resolved> {
    if !valid_name(alias) {
        bail!(trf(
            "msg.ssh_bad_name",
            &[("name", alias.escape_debug().to_string())]
        ));
    }
    if let Some(user) = user {
        if !valid_user(user) {
            bail!(trf(
                "msg.ssh_bad_name",
                &[("name", user.escape_debug().to_string())]
            ));
        }
    }
    let mut found = Found::default();
    // A name from the password database or the environment that the shell would act on is not
    // put into a `ProxyCommand` or used as the default login.
    let local = local_user();
    let local = if valid_user(&local) {
        local
    } else {
        String::new()
    };
    let wants_final = Cell::new(false);
    for final_pass in [false, true] {
        if final_pass && !wants_final.get() {
            break;
        }
        for (path, dir, own) in files() {
            let text = match read_config_file(&path, own) {
                Ok(text) => text,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    return Err(e).context(trf(
                        "msg.ssh_config_unreadable",
                        &[("file", path.display().to_string())],
                    ))
                }
            };
            let at = Reading {
                alias,
                user,
                local: &local,
                dir: &dir,
                final_pass,
                wants_final: &wants_final,
            };
            read(&text, &path, &at, true, 0, &mut found)?;
        }
        if final_pass {
            break;
        }
    }
    resolve(alias, port, user, &local, found)
}

/// Who may own a user SSH config, or hold a write ACE on it, without the file being refused.
///
/// Used by the Windows ACL check. Other systems keep it for the policy test.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConfigOwner {
    User,
    Administrator,
    System,
    Other,
}

/// Whether a user config may be trusted: owned by the user, an administrator, or the system,
/// and not writable by anyone else. That is the Unix mode check (`owner is us or root`, and no
/// group or world write) and the Windows ACL check OpenSSH makes before running `ProxyCommand`.
#[cfg_attr(not(windows), allow(dead_code))]
fn config_is_private(owner: ConfigOwner, writers: &[ConfigOwner]) -> bool {
    matches!(
        owner,
        ConfigOwner::User | ConfigOwner::Administrator | ConfigOwner::System
    ) && writers.iter().all(|writer| {
        matches!(
            writer,
            ConfigOwner::User | ConfigOwner::Administrator | ConfigOwner::System
        )
    })
}

/// The text of the configuration file at `path`. One another user could have written is refused
/// when `own`, as `ssh` refuses it: it may name a command to run.
fn read_config_file(path: &Path, own: bool) -> std::io::Result<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    if own {
        reject_shared_config(&file)?;
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    // UTF-16 would decode lossily into ignored lines, and a BOM alone would drop the first
    // `Host` keyword so that block applied to every server.
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "UTF-16 configuration is not supported",
        ));
    }
    let text = String::from_utf8_lossy(&bytes);
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string())
}

fn reject_shared_config(file: &std::fs::File) -> std::io::Result<()> {
    let refused = || {
        std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "bad owner or permissions",
        )
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let md = file.metadata()?;
        // SAFETY: getuid cannot fail.
        let me = unsafe { libc::getuid() };
        if (md.uid() != 0 && md.uid() != me) || md.mode() & 0o022 != 0 {
            return Err(refused());
        }
    }
    #[cfg(windows)]
    {
        if !windows_config_is_private(file)? {
            return Err(refused());
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = file;
    }
    Ok(())
}

/// Whether `[ptr, ptr + n)` lies inside `[base, base + len)`.
#[cfg_attr(not(windows), allow(dead_code))]
fn range_in(base: usize, len: usize, ptr: usize, n: usize) -> bool {
    let Some(end) = ptr.checked_add(n) else {
        return false;
    };
    let Some(buf_end) = base.checked_add(len) else {
        return false;
    };
    ptr >= base && end <= buf_end
}

/// `AclSize` and `AceCount` from the eight-byte ACL header. `AclSize` includes that header
/// and must fit in the `available` bytes that follow it in the security descriptor.
#[cfg_attr(not(windows), allow(dead_code))]
fn acl_span(header: [u8; 8], available: usize) -> Option<(usize, u16)> {
    let acl_size = u16::from_le_bytes([header[2], header[3]]) as usize;
    let ace_count = u16::from_le_bytes([header[4], header[5]]);
    (acl_size >= 8 && acl_size <= available).then_some((acl_size, ace_count))
}

/// `AceType` and `AceSize` from the four-byte ACE header. `AceSize` includes that header
/// and must fit in the `available` bytes left in the ACL.
#[cfg_attr(not(windows), allow(dead_code))]
fn ace_span(header: [u8; 4], available: usize) -> Option<(u8, usize)> {
    let ace_size = u16::from_le_bytes([header[2], header[3]]) as usize;
    (ace_size >= 4 && ace_size <= available).then_some((header[0], ace_size))
}

/// The open file's owner and DACL, as OpenSSH checks a user config on Windows: write access
/// for any SID other than the user, Administrators, or SYSTEM is refused, and so is a missing
/// DACL (which grants every access). The handle already opened is what is checked.
#[cfg(windows)]
fn windows_config_is_private(file: &std::fs::File) -> std::io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
    use windows_sys::Win32::Security::{
        AllocateAndInitializeSid, CopySid, EqualSid, FreeSid, GetAce, GetKernelObjectSecurity,
        GetLengthSid, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner, GetTokenInformation,
        TokenUser, ACL, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSID,
        SECURITY_NT_AUTHORITY, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_APPEND_DATA, FILE_DELETE_CHILD, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA,
        FILE_WRITE_EA, WRITE_DAC, WRITE_OWNER,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    const WRITE_BITS: u32 = FILE_WRITE_DATA
        | FILE_APPEND_DATA
        | FILE_WRITE_EA
        | FILE_WRITE_ATTRIBUTES
        | FILE_DELETE_CHILD
        | DELETE
        | WRITE_DAC
        | WRITE_OWNER
        | 0x1000_0000 // GENERIC_ALL
        | 0x4000_0000; // GENERIC_WRITE

    struct FreeSidGuard(PSID);
    impl Drop for FreeSidGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` is a SID from AllocateAndInitializeSid, which FreeSid releases.
                unsafe {
                    FreeSid(self.0);
                }
            }
        }
    }

    // SAFETY: each pointer below is filled by the Win32 call just above it and is used only
    // after that call succeeds. The buffers stay alive for every pointer into them.
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        struct CloseToken(windows_sys::Win32::Foundation::HANDLE);
        impl Drop for CloseToken {
            fn drop(&mut self) {
                // SAFETY: `self.0` is the process token OpenProcessToken opened.
                unsafe {
                    windows_sys::Win32::Foundation::CloseHandle(self.0);
                }
            }
        }
        let _token = CloseToken(token);
        let mut needed = 0u32;
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
        if needed == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut token_buf = vec![0u64; (needed as usize).div_ceil(8)];
        if GetTokenInformation(
            token,
            TokenUser,
            token_buf.as_mut_ptr().cast(),
            needed,
            &mut needed,
        ) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        let token_user = &*(token_buf.as_ptr() as *const TOKEN_USER);
        let sid_len = GetLengthSid(token_user.User.Sid);
        if sid_len == 0 {
            return Err(std::io::Error::other("user sid"));
        }
        // `u32` keeps the SID aligned: it holds 32-bit subauthorities.
        let mut user_sid = vec![0u32; (sid_len as usize).div_ceil(4)];
        if CopySid(sid_len, user_sid.as_mut_ptr().cast(), token_user.User.Sid) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let user_sid = user_sid.as_ptr() as PSID;

        let mut admin = std::ptr::null_mut();
        let mut system = std::ptr::null_mut();
        // S-1-5-32-544 Administrators, S-1-5-18 SYSTEM.
        if AllocateAndInitializeSid(
            &SECURITY_NT_AUTHORITY,
            2,
            32,
            544,
            0,
            0,
            0,
            0,
            0,
            0,
            &mut admin,
        ) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        let _admin = FreeSidGuard(admin);
        if AllocateAndInitializeSid(
            &SECURITY_NT_AUTHORITY,
            1,
            18,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            &mut system,
        ) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        let _system = FreeSidGuard(system);

        let classify = |sid: PSID| -> ConfigOwner {
            if EqualSid(sid, user_sid) != 0 {
                ConfigOwner::User
            } else if EqualSid(sid, admin) != 0 {
                ConfigOwner::Administrator
            } else if EqualSid(sid, system) != 0 {
                ConfigOwner::System
            } else {
                ConfigOwner::Other
            }
        };

        let info = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
        let mut needed = 0u32;
        if GetKernelObjectSecurity(
            file.as_raw_handle(),
            info,
            std::ptr::null_mut(),
            0,
            &mut needed,
        ) == 0
        {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) {
                return Err(err);
            }
        }
        // `length` is what this buffer allows the call to write. `needed` is overwritten
        // with the size the call reports, which is not a bound on the allocation.
        let length = needed;
        let mut descriptor = vec![0u32; (length as usize).div_ceil(4).max(1)];
        if GetKernelObjectSecurity(
            file.as_raw_handle(),
            info,
            descriptor.as_mut_ptr().cast(),
            length,
            &mut needed,
        ) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        let data = descriptor.as_mut_ptr().cast();
        let mut owner = std::ptr::null_mut();
        let mut defaulted = 0;
        if GetSecurityDescriptorOwner(data, &mut owner, &mut defaulted) == 0 || owner.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let owner = classify(owner);
        let mut present = 0;
        let mut dacl_defaulted = 0;
        let mut dacl: *mut ACL = std::ptr::null_mut();
        if GetSecurityDescriptorDacl(data, &mut present, &mut dacl, &mut dacl_defaulted) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        // No DACL, or a NULL DACL, grants access to everyone.
        if present == 0 || dacl.is_null() {
            return Ok(false);
        }
        // The ACL and each ACE are read only after their declared sizes are shown to lie
        // inside this buffer. A size that runs past it is the file not being private.
        let desc_base = descriptor.as_ptr() as usize;
        let desc_len = (descriptor.len() * 4).min(length as usize);
        let Some(desc_end) = desc_base.checked_add(desc_len) else {
            return Ok(false);
        };
        let acl_ptr = dacl as usize;
        if !range_in(desc_base, desc_len, acl_ptr, 8) {
            return Ok(false);
        }
        let mut acl_header = [0u8; 8];
        std::ptr::copy_nonoverlapping(acl_ptr as *const u8, acl_header.as_mut_ptr(), 8);
        let Some((acl_size, ace_count)) = acl_span(acl_header, desc_end - acl_ptr) else {
            return Ok(false);
        };
        let mut writers = Vec::new();
        for index in 0..u32::from(ace_count) {
            let mut ace = std::ptr::null_mut();
            if GetAce(dacl, index, &mut ace) == 0 || ace.is_null() {
                return Err(std::io::Error::other("acl"));
            }
            let ace_ptr = ace as usize;
            if !range_in(acl_ptr, acl_size, ace_ptr, 4) {
                return Ok(false);
            }
            let mut ace_header = [0u8; 4];
            std::ptr::copy_nonoverlapping(ace_ptr as *const u8, ace_header.as_mut_ptr(), 4);
            let Some((ace_type, ace_size)) = ace_span(ace_header, acl_ptr + acl_size - ace_ptr)
            else {
                return Ok(false);
            };
            // Allow ACEs. Deny, audit, and mandatory-label entries do not grant write.
            if !matches!(ace_type, 0 | 5 | 9 | 11) {
                continue;
            }
            // SAFETY: `ace_size` bytes at `ace_ptr` were just shown to lie inside the ACL,
            // which lies inside `descriptor`. This slice is the only reference to them.
            let ace = std::slice::from_raw_parts(ace_ptr as *const u8, ace_size);
            let Some((mask, sid)) = allow_ace_sid(ace, ace_type, ace_size as u16) else {
                return Ok(false);
            };
            if mask & WRITE_BITS != 0 {
                writers.push(classify(sid));
            }
        }
        Ok(config_is_private(owner, &writers))
    }
}

/// The access mask and SID of an allow ACE, or `None` when the ACE is too short to trust.
///
/// `ace` must be the `ace_size` bytes of one ACE, and `ace_type` its `AceType`. The returned
/// SID points into that slice.
#[cfg(windows)]
fn allow_ace_sid(
    ace: &[u8],
    ace_type: u8,
    ace_size: u16,
) -> Option<(u32, windows_sys::Win32::Security::PSID)> {
    use windows_sys::Win32::Security::{IsValidSid, PSID};
    let size = ace_size as usize;
    if size < 4 || ace.len() < size {
        return None;
    }
    let ace = &ace[..size];
    // ACCESS_ALLOWED_ACE and ACCESS_ALLOWED_CALLBACK_ACE are a 4-byte header, the mask,
    // then the SID. The object forms insert a flags word and up to two GUIDs before the SID.
    let mask = u32::from_le_bytes(ace.get(4..8)?.try_into().ok()?);
    let sid_at = match ace_type {
        0 | 9 => 8,
        5 | 11 => {
            let flags = u32::from_le_bytes(ace.get(8..12)?.try_into().ok()?);
            let mut at = 12usize;
            // ACE_OBJECT_TYPE_PRESENT, then ACE_INHERITED_OBJECT_TYPE_PRESENT.
            if flags & 1 != 0 {
                at += 16;
            }
            if flags & 2 != 0 {
                at += 16;
            }
            at
        }
        _ => return None,
    };
    let count = *ace.get(sid_at + 1)? as usize;
    let sid_len = 8 + 4 * count;
    let sid_bytes = ace.get(sid_at..sid_at + sid_len)?;
    let sid = sid_bytes.as_ptr() as PSID;
    // SAFETY: `sid` points at the in-bounds SID bytes above; IsValidSid only reads them.
    if unsafe { IsValidSid(sid) } == 0 {
        return None;
    }
    Some((mask, sid))
}

/// Whether `name`, a server name given to connect with, is safe to put into a `ProxyCommand`,
/// which the shell runs: as OpenSSH requires of the names given to it, nothing the shell treats
/// specially (nor, on Windows, what `cmd` does), no spaces, path separators or control
/// characters, no lone `..` (which would steer an `IdentityFile` path), and no leading `-`.
fn valid_name(name: &str) -> bool {
    let special = |c: char| "'`\"$\\/;&<>|(){}".contains(c) || cfg!(windows) && "%^!".contains(c);
    !name.is_empty()
        && name != ".."
        && !name.starts_with('-')
        && !name
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || special(c))
}

/// Whether `name` is a user name SSH accepts: as [`valid_name`], but a Windows domain user
/// (`CORP\\alice`) is allowed; a trailing `\\` is not, as it would escape the next character
/// in a shell. A `/` is refused so `%r` can't leave the intended folder of an `IdentityFile`.
fn valid_user(name: &str) -> bool {
    let special = |c: char| "'`\"$/;&<>|(){}".contains(c) || cfg!(windows) && "%^!".contains(c);
    !name.is_empty()
        && name != ".."
        && !name.starts_with('-')
        && !name.ends_with('\\')
        && !name
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || special(c))
}

/// What a line is read against.
struct Reading<'a> {
    alias: &'a str,
    user: Option<&'a str>,
    local: &'a str,
    /// The folder a relative `Include` is in.
    dir: &'a Path,
    /// Whether this reading is the second pass OpenSSH makes for `Match final`.
    final_pass: bool,
    /// Set when a `Match final` line is seen, so a second pass is made.
    wants_final: &'a Cell<bool>,
}

/// The keyword of `line` (lowercase) and its arguments, as OpenSSH splits them: `keyword
/// value`, or `keyword=value`, with double quotes around an argument holding spaces.
fn split(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let end = line
        .find(|c: char| c.is_whitespace() || c == '=')
        .unwrap_or(line.len());
    let (keyword, rest) = line.split_at(end);
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest).trim();
    Some((keyword.to_ascii_lowercase(), rest.to_string()))
}

/// The arguments of `rest`, split as OpenSSH 8.7 and later splits them: spaces outside quotes,
/// single or double quotes, and `\\`, `\\"`, `\\'` or `\\ ` outside quotes; an unquoted `#`
/// starts a comment. An unterminated quote fails.
fn args(rest: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut any = false;
    let mut chars = rest.chars().peekable();
    while let Some(c) = chars.next() {
        if quote.is_none() && c == '#' && !any {
            break;
        }
        if quote.is_none() && c == '\\' {
            if let Some(&next) = chars.peek() {
                if matches!(next, '"' | '\'' | '\\' | ' ') {
                    current.push(chars.next().expect("peeked"));
                    any = true;
                    continue;
                }
            }
        }
        match quote {
            Some(q) if c == q => {
                quote = None;
                any = true;
            }
            Some(_) => {
                current.push(c);
                any = true;
            }
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                any = true;
            }
            None if c.is_whitespace() => {
                if any {
                    out.push(std::mem::take(&mut current));
                    any = false;
                }
            }
            None => {
                current.push(c);
                any = true;
            }
        }
    }
    if quote.is_some() {
        bail!(trf(
            "msg.ssh_config_unreadable",
            &[("file", "unterminated quote".into())]
        ));
    }
    if any {
        out.push(current);
    }
    Ok(out)
}

/// Whether `name` matches a comma-separated list of patterns: one of them matching, and none
/// negated with `!` matching. Host names are matched without regard to case; user names as
/// written when `fold` is false.
fn matches_list(name: &str, list: &str, fold: bool) -> bool {
    let name = if fold {
        name.to_ascii_lowercase()
    } else {
        name.to_string()
    };
    let mut matched = false;
    for pattern in list.split(',').filter(|p| !p.is_empty()) {
        let (negated, pattern) = match pattern.strip_prefix('!') {
            Some(p) => (true, p),
            None => (false, pattern),
        };
        let pattern = if fold {
            pattern.to_ascii_lowercase()
        } else {
            pattern.to_string()
        };
        if super::remote::glob_match(name.as_bytes(), pattern.as_bytes()) {
            if negated {
                return false;
            }
            matched = true;
        }
    }
    matched
}

/// Whether a `Match` line's criteria all hold.
fn match_holds(criteria: &[String], at: &Reading, found: &Found) -> bool {
    let mut i = 0;
    while i < criteria.len() {
        let (negated, name) = match criteria[i].strip_prefix('!') {
            Some(n) => (true, n.to_ascii_lowercase()),
            None => (false, criteria[i].to_ascii_lowercase()),
        };
        i += 1;
        let holds = match name.as_str() {
            "all" => true,
            // OpenSSH skips these on the first pass, then re-reads every file with them true.
            "final" => {
                at.wants_final.set(true);
                at.final_pass
            }
            "canonical" => false,
            "host" | "originalhost" | "user" | "localuser" => {
                let Some(list) = criteria.get(i) else {
                    return false;
                };
                i += 1;
                let fold = matches!(name.as_str(), "host" | "originalhost");
                let value = match name.as_str() {
                    "host" => found
                        .host_name
                        .as_deref()
                        .filter(|n| !n.is_empty())
                        .map_or_else(|| at.alias.to_string(), |n| host_name(n, at.alias)),
                    "originalhost" => at.alias.to_string(),
                    "user" => at
                        .user
                        .map(str::to_string)
                        .or_else(|| found.user.clone())
                        .unwrap_or_else(|| at.local.to_string()),
                    _ => at.local.to_string(),
                };
                matches_list(&value, list, fold)
            }
            // No tags are set here.
            "tagged" => {
                i += 1;
                false
            }
            // `exec` would run a command, and the others need what isn't known here: the line
            // can't be told to hold, whatever its other criteria or a `!` say.
            _ => return false,
        };
        if holds == negated {
            return false;
        }
    }
    true
}

/// Reads the configuration `text` (from `path`) into `found`, starting inside a block that
/// applies or not as `active` says.
fn read(
    text: &str,
    path: &Path,
    at: &Reading,
    mut active: bool,
    depth: usize,
    found: &mut Found,
) -> Result<()> {
    for line in text.lines() {
        let Some((keyword, rest)) = split(line) else {
            continue;
        };
        match keyword.as_str() {
            "host" => {
                // Each argument is one pattern, as in OpenSSH: commas are literal.
                let patterns = args(&rest)?;
                let mut matched = false;
                active = true;
                let alias = at.alias.to_ascii_lowercase();
                for p in &patterns {
                    match p.strip_prefix('!') {
                        Some(n)
                            if super::remote::glob_match(
                                alias.as_bytes(),
                                n.to_ascii_lowercase().as_bytes(),
                            ) =>
                        {
                            active = false;
                        }
                        Some(_) => {}
                        None => {
                            matched |= super::remote::glob_match(
                                alias.as_bytes(),
                                p.to_ascii_lowercase().as_bytes(),
                            );
                        }
                    }
                }
                active &= matched;
                continue;
            }
            "match" => {
                let criteria = args(&rest)?;
                // OpenSSH rejects a `Match` with no criteria; treating it as always true would
                // apply its block to every server.
                active = !criteria.is_empty() && match_holds(&criteria, at, found);
                continue;
            }
            _ if !active => continue,
            "include" => {
                if depth >= MAX_INCLUDE_DEPTH {
                    bail!(trf(
                        "msg.ssh_config_unreadable",
                        &[("file", path.display().to_string())],
                    ));
                }
                for pattern in args(&rest)? {
                    for file in include_files(&pattern, at.dir) {
                        // Included files are the user's to write: checked as the user file is.
                        let text = match read_config_file(&file, true) {
                            Ok(text) => text,
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                            Err(e) => {
                                return Err(e).context(trf(
                                    "msg.ssh_config_unreadable",
                                    &[("file", file.display().to_string())],
                                ))
                            }
                        };
                        read(&text, &file, at, true, depth + 1, found)?;
                    }
                }
                continue;
            }
            _ => {}
        }
        let first = args(&rest)?.into_iter().next();
        match keyword.as_str() {
            "hostname" => set(&mut found.host_name, first),
            "user" => set(&mut found.user, first),
            "port" => set(&mut found.port, first),
            "identityfile" => {
                if let Some(v) = first {
                    if v.eq_ignore_ascii_case("none") {
                        // Clears every earlier key, as OpenSSH does; a later `IdentityFile`
                        // may add again.
                        found.identity_files = Some(Vec::new());
                    } else {
                        found.identity_files.get_or_insert_with(Vec::new).push(v);
                    }
                }
            }
            "identitiesonly" if found.identities_only.is_none() => {
                found.identities_only =
                    first.map(|v| ["yes", "true"].iter().any(|y| v.eq_ignore_ascii_case(y)));
            }
            "proxyjump" if found.proxy.is_none() => {
                found.proxy = first.map(Proxied::Jump);
            }
            // A command line, kept as written.
            "proxycommand" if found.proxy.is_none() => {
                found.proxy = Some(Proxied::Command(rest.clone()));
            }
            "hostkeyalias" => set(&mut found.host_key_alias, first),
            "userknownhostsfile" if found.known_hosts_files.is_none() => {
                found.known_hosts_files = Some(args(&rest)?);
            }
            _ => {}
        }
    }
    Ok(())
}

/// Keeps the first value found.
fn set(slot: &mut Option<String>, value: Option<String>) {
    if slot.is_none() {
        *slot = value;
    }
}

/// The files an `Include` of `pattern` names, relative to `dir` unless absolute, a `*` or `?`
/// in any part of the path matching any name there, in order of name. As for `glob`, a name
/// starting with `.` matches only a part starting with `.` too.
fn include_files(pattern: &str, dir: &Path) -> Vec<PathBuf> {
    let Some(path) = tilde(pattern) else {
        return Vec::new();
    };
    let path = if path.is_absolute() {
        path
    } else {
        dir.join(path)
    };
    if !path.to_string_lossy().contains(['*', '?']) {
        return vec![path];
    }
    let mut found = vec![PathBuf::new()];
    for part in path.components() {
        let name = part.as_os_str().to_string_lossy();
        if !name.contains(['*', '?']) {
            found.iter_mut().for_each(|p| p.push(part));
            continue;
        }
        let mut next = Vec::new();
        for parent in &found {
            let mut here: Vec<PathBuf> = std::fs::read_dir(parent)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| {
                    let file = e.file_name().to_string_lossy().into_owned();
                    (!file.starts_with('.') || name.starts_with('.'))
                        && super::remote::glob_match(file.as_bytes(), name.as_bytes())
                })
                .map(|e| e.path())
                .collect();
            here.sort();
            next.extend(here);
        }
        found = next;
    }
    found.retain(|p| p.is_file());
    found
}

/// `path` with a leading `~` standing for the home folder; `None` when a home is needed and
/// none is known, so the entry is not resolved relative to an untrusted working directory.
fn tilde(path: &str) -> Option<PathBuf> {
    match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            let home = dirs::home_dir()?;
            Some(home.join(rest.trim_start_matches(['/', '\\'])))
        }
        _ => Some(PathBuf::from(path)),
    }
}

/// `text` with `%` tokens expanded: `%h` the server's name, `%n` the alias, `%p` the port,
/// `%r` the user signed in as, `%u` the local user, `%d` the home folder, `%%` a `%`. Others
/// are kept as written.
fn expand(text: &str, r: &Resolved, local: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('h') => out.push_str(&r.host),
            Some('n') => out.push_str(&r.alias),
            Some('p') => out.push_str(&r.port.to_string()),
            Some('r') => out.push_str(&r.user),
            Some('u') => out.push_str(local),
            Some('d') => {
                if let Some(home) = dirs::home_dir() {
                    out.push_str(&home.to_string_lossy());
                }
            }
            Some('%') => out.push('%'),
            Some(other) => {
                out.push('%');
                out.push(other);
            }
            None => out.push('%'),
        }
    }
    out
}

/// A `HostName` value with its tokens expanded, the only two it may hold: `%h` the alias,
/// `%%` a `%`.
fn host_name(text: &str, alias: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('h') => out.push_str(alias),
            Some('%') => out.push('%'),
            Some(other) => {
                out.push('%');
                out.push(other);
            }
            None => out.push('%'),
        }
    }
    out
}

/// Reads a `ProxyJump` value: jump hosts separated by commas, each `[user@]host[:port]` or
/// `ssh://[user@]host[:port]`.
fn jumps(text: &str) -> Result<Vec<Jump>> {
    let bad = || trf("msg.ssh_config_bad_jump", &[("value", text.to_string())]);
    let mut out = Vec::new();
    for part in text.split(',') {
        let part = part.trim();
        let part = part.strip_prefix("ssh://").unwrap_or(part);
        let (user, host_port) = match part.rsplit_once('@') {
            Some((u, h)) => (Some(u.to_string()), h),
            None => (None, part),
        };
        let (host, port) = match host_port.strip_prefix('[') {
            Some(v6) => {
                let (host, after) = v6.split_once(']').with_context(bad)?;
                let port = match after {
                    "" => None,
                    a => Some(a.strip_prefix(':').with_context(bad)?),
                };
                (host, port)
            }
            // An unbracketed IPv6 address has more than one `:`; OpenSSH rejects it here.
            None if host_port.matches(':').count() > 1 => bail!(bad()),
            None => match host_port.rsplit_once(':') {
                Some((h, p)) => (h, Some(p)),
                None => (host_port, None),
            },
        };
        if host.is_empty() {
            bail!(bad());
        }
        let port = port
            .map(|p| p.parse().ok().filter(|&p: &u16| p > 0).with_context(bad))
            .transpose()?;
        out.push(Jump {
            user,
            host: host.to_string(),
            port,
        });
    }
    Ok(out)
}

/// The connection `found` describes, with what was given winning.
fn resolve(
    alias: &str,
    port: Option<u16>,
    user: Option<&str>,
    local: &str,
    found: Found,
) -> Result<Resolved> {
    let mut r = Resolved {
        alias: alias.to_string(),
        host: alias.to_string(),
        port: 22,
        user: local.to_string(),
        ..Resolved::default()
    };
    if let Some(name) = found.host_name.filter(|n| !n.is_empty()) {
        r.host = host_name(&name, alias);
    }
    r.port = match (port, found.port) {
        (Some(p), _) => p,
        (None, Some(p)) => p
            .parse()
            .ok()
            .filter(|&p: &u16| p > 0)
            .with_context(|| trf("msg.ssh_config_bad_port", &[("value", p.clone())]))?,
        (None, None) => 22,
    };
    if let Some(u) = user.map(str::to_string).or(found.user) {
        r.user = u;
    }
    r.identity_files = found.identity_files.map(|files| {
        files
            .iter()
            .filter_map(|f| tilde(&expand(f, &r, local)))
            .collect()
    });
    r.identities_only = found.identities_only.unwrap_or(false);
    match found.proxy {
        Some(Proxied::Jump(j)) if !j.eq_ignore_ascii_case("none") => r.jumps = jumps(&j)?,
        Some(Proxied::Command(c)) if !c.eq_ignore_ascii_case("none") && !c.is_empty() => {
            r.proxy_command = Some(expand(&c, &r, local));
        }
        _ => {}
    }
    r.host_key_alias = found.host_key_alias;
    r.known_hosts_files = found.known_hosts_files.map(|files| {
        files
            .iter()
            .filter(|f| !f.eq_ignore_ascii_case("none"))
            .filter_map(|f| tilde(&expand(f, &r, local)))
            .collect()
    });
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_str(text: &str, alias: &str, user: Option<&str>) -> Resolved {
        let dir = tempfile::tempdir().unwrap();
        let wants_final = Cell::new(false);
        let mut found = Found::default();
        for final_pass in [false, true] {
            if final_pass && !wants_final.get() {
                break;
            }
            let at = Reading {
                alias,
                user,
                local: "me",
                dir: dir.path(),
                final_pass,
                wants_final: &wants_final,
            };
            read(text, Path::new("config"), &at, true, 0, &mut found).unwrap();
        }
        resolve(alias, None, user, "me", found).unwrap()
    }

    #[test]
    fn the_first_value_found_for_a_host_is_the_one_used() {
        let text = "\
# a comment
Host prod prod-*
    HostName = prod.example.com
    User deploy
    Port 2200
    IdentityFile ~/.ssh/prod_%r_%h
    IdentitiesOnly yes

Host !prod-old *
    User fallback
    IdentityFile \"/keys/with space\"
    HostKeyAlias shared
    ProxyCommand nc -X 5 %h %p
";
        let r = read_str(text, "prod", None);
        assert_eq!((r.host.as_str(), r.port), ("prod.example.com", 2200));
        assert_eq!(r.user, "deploy");
        let home = dirs::home_dir().unwrap();
        assert_eq!(
            r.identity_files.as_deref().unwrap(),
            [
                home.join(".ssh/prod_deploy_prod.example.com"),
                PathBuf::from("/keys/with space")
            ]
        );
        assert!(r.identities_only);
        assert_eq!(r.host_key_alias.as_deref(), Some("shared"));
        assert_eq!(
            r.proxy_command.as_deref(),
            Some("nc -X 5 prod.example.com 2200")
        );

        let r = read_str(text, "other", Some("given"));
        assert_eq!(
            (r.host.as_str(), r.port, r.user.as_str()),
            ("other", 22, "given")
        );
        let r = read_str(text, "prod-old", None);
        assert_eq!(r.user, "deploy", "the negated block is passed over");
        assert_eq!(r.proxy_command, None);
    }

    #[test]
    fn match_blocks_apply_by_host_and_user_and_never_run_commands() {
        let text = "\
Match host *.corp user ann
    ProxyJump ann@bastion.corp:2222,jump2
Match exec \"true\"
    Port 1
Match originalhost box !user root
    HostName box.internal
Match all
    Port 2022
";
        let r = read_str(text, "db.corp", Some("ann"));
        assert_eq!(
            r.jumps,
            [
                Jump {
                    user: Some("ann".into()),
                    host: "bastion.corp".into(),
                    port: Some(2222)
                },
                Jump {
                    user: None,
                    host: "jump2".into(),
                    port: None
                }
            ]
        );
        assert_eq!(r.port, 2022);
        assert!(read_str(text, "db.corp", Some("bob")).jumps.is_empty());
        assert_eq!(read_str(text, "box", Some("ann")).host, "box.internal");
        assert_eq!(read_str(text, "box", Some("root")).host, "box");

        // `Match host` sees a `HostName` found before it with its `%h` expanded.
        let text = "\
Host db
    HostName %h.corp
Match host db.corp
    Port 2200
";
        assert_eq!(read_str(text, "db", None).port, 2200);
    }

    #[test]
    fn a_hash_starting_an_argument_ends_the_line() {
        let text = "\
Host prod # main db
    User deploy # the release user
    ProxyCommand nc %h %p # kept as written
";
        assert!(read_str(text, "main", None).user != "deploy");
        let r = read_str(text, "prod", None);
        assert_eq!(r.user, "deploy");
        assert_eq!(
            r.proxy_command.as_deref(),
            Some("nc prod 22 # kept as written")
        );
        assert_eq!(args("a \"#b\" c#d # e").unwrap(), ["a", "#b", "c#d"]);
        assert_eq!(args(r"~/.ssh/my\ key").unwrap(), [r"~/.ssh/my key"]);
        assert_eq!(args(r"'~/.ssh/my key'").unwrap(), ["~/.ssh/my key"]);
        assert!(args("\"unterminated").is_err());
    }

    #[test]
    fn includes_are_read_in_place_and_none_turns_a_value_off() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("conf.d")).unwrap();
        write_test_config(&dir.path().join("conf.d/b.conf"), "Host *\n  Port 2\n").unwrap();
        write_test_config(
            &dir.path().join("conf.d/a.conf"),
            "Host web\n  HostName web.example\n  ProxyJump none\n",
        )
        .unwrap();
        let config = dir.path().join("config");
        write_test_config(
            &config,
            "Host web\n  Include conf.d/*.conf\nHost *\n  ProxyJump jump\n  Port 3\n",
        )
        .unwrap();
        CONFIG_PATH.with(|p| *p.borrow_mut() = Some(config));
        let r = lookup("web", None, Some("ann")).unwrap();
        let other = lookup("other", Some(2222), None).unwrap();
        CONFIG_PATH.with(|p| *p.borrow_mut() = None);
        assert_eq!((r.host.as_str(), r.port), ("web.example", 2));
        assert!(r.jumps.is_empty(), "ProxyJump none came first");
        assert_eq!(other.port, 2222, "a port given wins");
        assert_eq!(other.jumps.len(), 1);
    }

    #[test]
    fn the_first_of_proxy_jump_and_proxy_command_turns_the_other_off() {
        let text = "\
Host *.corp
    ProxyJump bastion
Host internal
    ProxyCommand none
Host *
    ProxyCommand corp-connect %h %p
    ProxyJump other
";
        let r = read_str(text, "db.corp", None);
        assert_eq!(r.jumps.len(), 1);
        assert_eq!(r.proxy_command, None);
        let r = read_str(text, "internal", None);
        assert!(r.jumps.is_empty() && r.proxy_command.is_none(), "{r:?}");
        let r = read_str(text, "web", None);
        assert!(r.jumps.is_empty());
        assert_eq!(r.proxy_command.as_deref(), Some("corp-connect web 22"));
    }

    #[test]
    fn a_match_line_that_cant_be_told_to_hold_never_does_negated_or_not() {
        let text = "\
Match !exec \"on-vpn\"
    ProxyJump bastion
Match host web !localnetwork 10.0.0.0/8
    Port 1
Match !tagged x
    User tagless
Match !canonical
    HostName %h.example%%
";
        let r = read_str(text, "web", None);
        assert!(r.jumps.is_empty());
        assert_eq!(r.port, 22);
        assert_eq!(r.user, "tagless");
        assert_eq!(r.host, "web.example%");
        assert_eq!(host_name("a%%hb%h", "x"), "a%hbx");
    }

    #[test]
    fn a_config_someone_else_can_write_is_not_private() {
        let trusted = [
            ConfigOwner::User,
            ConfigOwner::Administrator,
            ConfigOwner::System,
        ];
        for owner in trusted {
            assert!(config_is_private(owner, &trusted));
            assert!(config_is_private(owner, &[]));
            assert!(!config_is_private(owner, &[ConfigOwner::Other]));
        }
        assert!(!config_is_private(ConfigOwner::Other, &[ConfigOwner::User]));
    }

    /// An ACL or ACE whose declared size runs past the buffer that holds it is not readable.
    #[test]
    fn an_ace_that_runs_past_its_buffer_is_refused() {
        assert!(range_in(100, 40, 100, 40));
        assert!(range_in(100, 40, 130, 10));
        assert!(!range_in(100, 40, 100, 41));
        assert!(!range_in(100, 40, 99, 1));
        assert!(!range_in(usize::MAX - 4, 8, usize::MAX - 2, 8));

        assert_eq!(acl_span([2, 0, 8, 0, 0, 0, 0, 0], 8), Some((8, 0)));
        assert_eq!(acl_span([2, 0, 28, 0, 1, 0, 0, 0], 28), Some((28, 1)));
        assert_eq!(acl_span([2, 0, 7, 0, 0, 0, 0, 0], 8), None);
        assert_eq!(acl_span([2, 0, 9, 0, 0, 0, 0, 0], 8), None);

        assert_eq!(ace_span([0, 0, 20, 0], 20), Some((0, 20)));
        assert_eq!(ace_span([5, 0, 4, 0], 4), Some((5, 4)));
        assert_eq!(ace_span([0, 0, 3, 0], 20), None);
        assert_eq!(ace_span([0, 0, 20, 0], 19), None);
    }

    /// ACCESS_ALLOWED_ACE layout: header, mask, then the SID (Everyone = S-1-1-0).
    #[cfg(windows)]
    #[test]
    fn allow_ace_sid_reads_the_mask_and_sid_of_an_access_allowed_ace() {
        use windows_sys::Win32::Security::IsValidSid;
        let ace = [
            0u8, 0, 20, 0, // ACCESS_ALLOWED_ACE, AceSize 20
            0x02, 0, 0, 0, // FILE_WRITE_DATA
            1, 1, 0, 0, 0, 0, 0, 1, // S-1-1-0
            0, 0, 0, 0,
        ];
        let (mask, sid) = allow_ace_sid(&ace, 0, 20).expect("allow ACE");
        assert_eq!(mask, 0x02);
        // SAFETY: `sid` points into `ace` for the duration of this call.
        assert_ne!(unsafe { IsValidSid(sid) }, 0);
        // A declared size past the buffer, or a buffer shorter than AceSize, is refused.
        assert!(allow_ace_sid(&ace[..12], 0, 20).is_none());
        assert!(allow_ace_sid(&ace[..12], 0, 12).is_none());
    }

    /// ACCESS_ALLOWED_OBJECT_ACE without object GUIDs: header, mask, flags, then the SID.
    #[cfg(windows)]
    #[test]
    fn allow_ace_sid_skips_object_ace_flags_before_the_sid() {
        use windows_sys::Win32::Security::IsValidSid;
        let ace = [
            5u8, 0, 24, 0, // ACCESS_ALLOWED_OBJECT_ACE, AceSize 24
            0x02, 0, 0, 0, // FILE_WRITE_DATA
            0, 0, 0, 0, // no object-type GUIDs
            1, 1, 0, 0, 0, 0, 0, 1, // S-1-1-0
            0, 0, 0, 0,
        ];
        let (mask, sid) = allow_ace_sid(&ace, 5, 24).expect("object allow ACE");
        assert_eq!(mask, 0x02);
        // SAFETY: `sid` points into `ace` for the duration of this call.
        assert_ne!(unsafe { IsValidSid(sid) }, 0);
    }

    #[cfg(windows)]
    #[test]
    fn a_user_owned_config_file_passes_the_windows_privacy_check() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        write_test_config(&config, "Host *\n  Port 22\n").unwrap();
        assert!(
            read_config_file(&config, true).is_ok(),
            "a normal user-owned config must not be refused"
        );
    }

    #[test]
    fn names_the_shell_would_act_on_are_refused_before_any_command_runs() {
        for name in [
            "x;touch /tmp/p",
            "a`id`",
            "$(id)",
            "h|nc",
            "-oProxyCommand=x",
            "a b",
            "a{b,c}",
            "../x",
            "a/b",
        ] {
            assert!(lookup(name, None, None).is_err(), "{name}");
            assert!(lookup("h", None, Some(name)).is_err(), "{name}");
        }
        assert!(lookup("h", None, Some("a\nb")).is_err());
        assert!(lookup("..", None, None).is_err());
        assert!(lookup("h", None, Some("..")).is_err());
        assert!(lookup("h", None, Some("a/b")).is_err());
        assert!(valid_name("host-1.example.com") && valid_name("[::1]") && valid_name("ann_b"));
        // A Windows domain user is accepted; a trailing backslash is not.
        assert!(valid_user(r"CORP\alice"));
        assert!(!valid_user(r"alice\"));
        assert!(lookup("h", None, Some(r"CORP\alice")).is_ok());
    }

    #[test]
    fn includes_may_have_wildcards_in_folder_names_too() {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in [("a/config", "1"), ("b/config", "2"), ("b/other", "3")] {
            std::fs::create_dir_all(dir.path().join(path).parent().unwrap()).unwrap();
            std::fs::write(dir.path().join(path), text).unwrap();
        }
        assert_eq!(
            include_files("*/config", dir.path()),
            [dir.path().join("a/config"), dir.path().join("b/config")]
        );
        assert_eq!(include_files("b/*", dir.path()).len(), 2);
        assert!(include_files("c*/config", dir.path()).is_empty());
        // As for `glob`, hidden files (an editor's swap file, say) only by name.
        std::fs::write(dir.path().join("b/.config.swp"), "4").unwrap();
        assert_eq!(include_files("b/*", dir.path()).len(), 2);
        assert_eq!(include_files("b/.*", dir.path()).len(), 1);
    }

    #[test]
    fn bad_jump_hosts_and_ports_are_refused() {
        assert!(jumps("user@:22").is_err());
        assert!(jumps("h:0").is_err());
        assert!(jumps("[::1]junk").is_err());
        assert!(jumps("::1").is_err());
        assert_eq!(
            jumps("ssh://[::1]:2200").unwrap(),
            [Jump {
                user: None,
                host: "::1".into(),
                port: Some(2200)
            }]
        );
        let dir = tempfile::tempdir().unwrap();
        let wants_final = Cell::new(false);
        let at = Reading {
            alias: "h",
            user: None,
            local: "me",
            dir: dir.path(),
            final_pass: false,
            wants_final: &wants_final,
        };
        let mut found = Found::default();
        read("Port nope", Path::new("c"), &at, true, 0, &mut found).unwrap();
        assert!(resolve("h", None, None, "me", found).is_err());
    }

    #[test]
    fn identity_file_none_turns_default_keys_off_and_true_means_yes() {
        let r = read_str("Host *\n  IdentityFile none\n", "h", None);
        assert_eq!(r.identity_files.as_deref(), Some([].as_slice()));
        // `none` clears earlier keys; a later file is kept alone.
        let r = read_str(
            "Host *\n  IdentityFile /tmp/a\n  IdentityFile none\n  IdentityFile /tmp/b\n",
            "h",
            None,
        );
        assert_eq!(
            r.identity_files.as_deref(),
            Some([PathBuf::from("/tmp/b")].as_slice())
        );
        let r = read_str("Host *\n  IdentitiesOnly true\n", "h", None);
        assert!(r.identities_only);
        let r = read_str("Host *\n  IdentitiesOnly false\n", "h", None);
        assert!(!r.identities_only);
    }

    #[test]
    fn match_final_fills_only_what_earlier_blocks_left_unset() {
        let text = "\
Match final
    User from-final
Host *
    User from-host
";
        assert_eq!(read_str(text, "h", None).user, "from-host");
        let text = "\
Match final
    Port 2200
Host *
    User ann
";
        let r = read_str(text, "h", None);
        assert_eq!((r.user.as_str(), r.port), ("ann", 2200));
    }

    #[test]
    fn host_patterns_keep_commas_literal_and_empty_match_never_holds() {
        let text = "\
Host a,b
    Port 1
Host *
    Port 2
Match
    Port 3
";
        assert_eq!(read_str(text, "a", None).port, 2);
        assert_eq!(read_str(text, "a,b", None).port, 1);
    }

    #[test]
    fn a_byte_order_mark_does_not_drop_the_first_host_block() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend(b"Host prod\n  HostName prod.example.com\nHost *\n  HostName other\n");
        write_test_config(&config, bytes).unwrap();
        CONFIG_PATH.with(|p| *p.borrow_mut() = Some(config));
        let r = lookup("prod", None, Some("ann")).unwrap();
        CONFIG_PATH.with(|p| *p.borrow_mut() = None);
        assert_eq!(r.host, "prod.example.com");
    }

    #[test]
    fn match_user_keeps_case() {
        let text = "\
Match user ADMIN
    Port 1
Host *
    Port 2
";
        assert_eq!(read_str(text, "h", Some("admin")).port, 2);
        assert_eq!(read_str(text, "h", Some("ADMIN")).port, 1);
    }
}
