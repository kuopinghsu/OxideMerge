//! Context menu integration with the system file manager.
//!
//! On Windows, `register` adds an "OxideMerge" submenu to Explorer for files, folders, drives and
//! folder backgrounds, for the current user:
//! - **Compare** compares the two or three selected items, or one item with the side or sides
//!   chosen earlier with Select Left and Select Middle. With nothing chosen, it opens the Open
//!   dialog with the item filled in.
//! - **Select Left** and **Select Middle** remember an item for a later Compare, whose label then
//!   names it.
//! - **Compare As** (files only) compares with the file type forced.
//!
//! Explorer starts one process per selected item; `gather` lets them find each other.
//!
//! On macOS `register` writes Finder Quick Actions to `~/Library/Services`, and on Linux it adds
//! entries for Nautilus, Nemo and Dolphin. Those file managers pass all selected items to one
//! process, which runs with `--compare-selected`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Paths remembered by Select Left and Select Middle. They are kept apart from the options,
/// which a window that is already open would overwrite when it closes.
#[derive(Default)]
pub struct Selection {
    pub left: Option<PathBuf>,
    pub middle: Option<PathBuf>,
}

fn selection_file() -> Option<PathBuf> {
    crate::config::config_path()?
        .parent()
        .map(|d| d.join("shell-selection.txt"))
}

impl Selection {
    pub fn load() -> Selection {
        let text = selection_file()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default();
        let mut lines = text
            .lines()
            .map(|l| (!l.is_empty()).then(|| PathBuf::from(l)));
        Selection {
            left: lines.next().flatten(),
            middle: lines.next().flatten(),
        }
    }

    pub fn save(&self) {
        if let Some(p) = selection_file() {
            if self.left.is_none() && self.middle.is_none() {
                let _ = std::fs::remove_file(p);
            } else {
                if let Some(d) = p.parent() {
                    let _ = std::fs::create_dir_all(d);
                }
                let line = |p: &Option<PathBuf>| p.as_ref().map(|p| p.display().to_string());
                let text = format!(
                    "{}\n{}\n",
                    line(&self.left).unwrap_or_default(),
                    line(&self.middle).unwrap_or_default()
                );
                let _ = std::fs::write(p, text);
            }
        }
        imp::update_labels(self);
    }

    /// Select Middle without a left side selects the left side.
    pub fn select(&mut self, path: PathBuf, middle: bool) {
        if middle && self.left.is_some() {
            self.middle = Some(path);
        } else {
            self.left = Some(path);
            self.middle = None;
        }
    }

    /// Label of the Compare entry, naming the remembered sides.
    #[cfg(windows)]
    pub fn compare_label(&self) -> String {
        use crate::i18n::{tr, trf};
        let name = |p: &PathBuf| {
            p.file_name()
                .map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into())
        };
        match (&self.left, &self.middle) {
            (Some(l), Some(m)) => trf(
                "shell.compare_to_both",
                &[("left", name(l)), ("middle", name(m))],
            ),
            (Some(l), None) => trf("shell.compare_to", &[("name", name(l))]),
            _ => tr("shell.compare").to_string(),
        }
    }
}

/// The paths a context menu Compare opens: the selected items, or a single item after the
/// remembered left (and middle) side, which are then forgotten.
pub fn compare_paths(mut items: Vec<PathBuf>) -> Vec<PathBuf> {
    items.truncate(3);
    if items.len() != 1 {
        return items;
    }
    let selection = Selection::load();
    let Some(left) = selection.left else {
        return items;
    };
    let mut paths = vec![left];
    paths.extend(selection.middle);
    paths.extend(items);
    Selection::default().save();
    paths
}

/// Repairs a path Explorer passed as `"%1"`: for a drive root, `"C:\"` reaches the program as
/// `C:"`, because a backslash before a quote escapes it.
pub fn clean_arg(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    let s = s.trim_end_matches('"');
    if s.len() == 2 && s.ends_with(':') {
        PathBuf::from(format!("{s}\\"))
    } else {
        PathBuf::from(s)
    }
}

/// Explorer starts one process per selected item. Each leaves its path in a spool folder; the
/// first becomes the leader, waits until no more paths arrive, and gets them all in the order
/// they came. The others get `None` and should exit.
pub fn gather(path: &Path) -> Option<Vec<PathBuf>> {
    gather_in(
        &std::env::temp_dir().join("oxidemerge-shell"),
        path,
        Duration::from_millis(400),
    )
}

const LOCK: &str = "leader.lock";
/// Paths and locks older than this were left behind by a process that did not finish.
const STALE: Duration = Duration::from_secs(20);

fn gather_in(dir: &Path, path: &Path, quiet: Duration) -> Option<Vec<PathBuf>> {
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let alone = || Some(vec![path.to_path_buf()]);
    if std::fs::create_dir_all(dir).is_err() {
        return alone();
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let mine = dir.join(format!("{stamp:032}-{}-{seq}.path", std::process::id()));
    let incoming = mine.with_extension("incoming");
    if std::fs::write(&incoming, path.to_string_lossy().as_bytes())
        .and_then(|()| std::fs::rename(&incoming, &mine))
        .is_err()
    {
        let _ = std::fs::remove_file(&incoming);
        return alone();
    }
    let lock = dir.join(LOCK);
    if !take_lock(&lock) {
        return None;
    }
    let start = Instant::now();
    let mut seen = 0;
    let mut changed = Instant::now();
    // Allow more time for Explorer to launch the second process. Once multiple paths
    // have arrived, use the shorter quiet period to allow for a third selection.
    let first_item_wait = quiet * 3;
    while changed.elapsed() < if seen < 2 { first_item_wait } else { quiet }
        && start.elapsed() < Duration::from_secs(5)
    {
        std::thread::sleep(Duration::from_millis(40));
        let n = pending(dir).len();
        if n != seen {
            seen = n;
            changed = Instant::now();
        }
    }
    let _ = std::fs::remove_file(&lock);
    // A path that arrives after this is picked up by its own process, which finds no lock.
    // Renaming claims each path for exactly one leader.
    let mut paths = Vec::new();
    for file in pending(dir) {
        let claimed = file.with_extension(format!("claimed-{}-{seq}", std::process::id()));
        if std::fs::rename(&file, &claimed).is_ok() {
            if let Ok(text) = std::fs::read_to_string(&claimed) {
                paths.push(PathBuf::from(text));
            }
            let _ = std::fs::remove_file(&claimed);
        }
    }
    (!paths.is_empty()).then_some(paths)
}

fn take_lock(lock: &Path) -> bool {
    let create = || {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(lock)
            .is_ok()
    };
    if create() {
        return true;
    }
    let stale = std::fs::metadata(lock)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > STALE));
    stale && std::fs::remove_file(lock).is_ok() && create()
}

/// Waiting paths, oldest first. Stale ones are deleted.
fn pending(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "path"))
        .filter(|p| {
            let stale = std::fs::metadata(p)
                .and_then(|m| m.modified())
                .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > STALE));
            if stale {
                let _ = std::fs::remove_file(p);
            }
            !stale
        })
        .collect();
    files.sort();
    files
}

#[cfg(windows)]
mod imp {
    use super::Selection;
    use crate::i18n::tr;
    use anyhow::Result;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
    use winreg::RegKey;

    const KEY: &str = "OxideMerge";
    /// Flat entries written by earlier versions.
    const LEGACY: &[&str] = &[
        "OxideMerge.SelectLeft",
        "OxideMerge.CompareTo",
        "OxideMerge.Open",
    ];
    /// Where the submenu appears, the placeholder Explorer replaces with the item, and whether
    /// Compare As is offered.
    const ROOTS: &[(&str, &str, bool)] = &[
        ("Software\\Classes\\*\\shell", "%1", true),
        ("Software\\Classes\\Directory\\shell", "%1", false),
        ("Software\\Classes\\Drive\\shell", "%1", false),
        (
            "Software\\Classes\\Directory\\Background\\shell",
            "%V",
            false,
        ),
    ];
    const KINDS: &[(&str, &str)] = &[
        ("text", "kind.text"),
        ("binary", "kind.binary"),
        ("image", "kind.image"),
        ("web", "kind.web"),
    ];
    const SEPARATOR_BEFORE: u32 = 0x20;

    pub fn register() -> Result<()> {
        unregister()?;
        let exe = std::env::current_exe()?.display().to_string();
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let selection = Selection::load();
        for (root, item, kinds) in ROOTS {
            let (menu, _) = hkcu.create_subkey(format!("{root}\\{KEY}"))?;
            submenu(&menu, "OxideMerge", 0)?;
            menu.set_value("Icon", &exe)?;
            let verb = |parent: &RegKey, name: &str, label: &str, args: &str, flags: u32| {
                let (k, _) = parent.create_subkey(format!("shell\\{name}"))?;
                k.set_value("MUIVerb", &label)?;
                if flags != 0 {
                    k.set_value("CommandFlags", &flags)?;
                }
                let (cmd, _) = k.create_subkey("command")?;
                cmd.set_value("", &format!("\"{exe}\" {args} \"{item}\""))?;
                anyhow::Ok(())
            };
            verb(
                &menu,
                "1Compare",
                &selection.compare_label(),
                "--shell-compare",
                0,
            )?;
            verb(
                &menu,
                "2SelectLeft",
                tr("shell.select_left"),
                "--select-left",
                SEPARATOR_BEFORE,
            )?;
            verb(
                &menu,
                "3SelectMiddle",
                tr("shell.select_middle"),
                "--select-middle",
                0,
            )?;
            if *kinds {
                let (sub, _) = menu.create_subkey("shell\\4CompareAs")?;
                submenu(&sub, tr("cmd.compare_as"), SEPARATOR_BEFORE)?;
                for (i, (kind, label)) in KINDS.iter().enumerate() {
                    let name = format!("{}{kind}", i + 1);
                    let args = format!("--compare-as {kind} --shell-compare");
                    verb(&sub, &name, tr(label), &args, 0)?;
                }
            }
        }
        Ok(())
    }

    /// Makes `key` a cascading menu entry whose items are in its `shell` subkey.
    fn submenu(key: &RegKey, label: &str, flags: u32) -> Result<()> {
        key.set_value("MUIVerb", &label)?;
        key.set_value("SubCommands", &"")?;
        if flags != 0 {
            key.set_value("CommandFlags", &flags)?;
        }
        Ok(())
    }

    pub fn unregister() -> Result<()> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        for (root, _, _) in ROOTS {
            let _ = hkcu.delete_subkey_all(format!("{root}\\{KEY}"));
            for key in LEGACY {
                let _ = hkcu.delete_subkey_all(format!("{root}\\{key}"));
            }
        }
        Ok(())
    }

    pub fn is_registered() -> bool {
        RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(format!("{}\\{KEY}", ROOTS[0].0))
            .is_ok()
    }

    /// Renames the Compare entries after the remembered sides, when the menu is registered.
    pub fn update_labels(selection: &Selection) {
        let label = selection.compare_label();
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        for (root, _, _) in ROOTS {
            if let Ok(k) = hkcu
                .open_subkey_with_flags(format!("{root}\\{KEY}\\shell\\1Compare"), KEY_SET_VALUE)
            {
                let _ = k.set_value("MUIVerb", &label);
            }
        }
    }
}

/// The entries offered by file managers other than Explorer: name, label key, option, and
/// whether the option takes all selected items (else only the first).
#[cfg(not(windows))]
const ENTRIES: &[(&str, &str, &str, bool)] = &[
    ("Compare", "shell.compare", "--compare-selected", true),
    ("Select Left", "shell.select_left", "--select-left", false),
    (
        "Select Middle",
        "shell.select_middle",
        "--select-middle",
        false,
    ),
];

/// Quotes `s` for a POSIX shell.
#[cfg(not(windows))]
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn write_executable(path: &Path, text: &str) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, text)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

/// Finder Quick Actions: one Automator workflow per entry in `~/Library/Services`.
#[cfg(target_os = "macos")]
mod imp {
    use super::{sh_quote, Selection, ENTRIES};
    use crate::i18n::tr;
    use anyhow::{bail, Context, Result};
    use std::path::{Path, PathBuf};

    fn services_dir() -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/Services"))
    }

    fn bundle(dir: &Path, name: &str) -> PathBuf {
        dir.join(format!("OxideMerge - {name}.workflow"))
    }

    fn xml(s: &str) -> String {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }

    pub fn register() -> Result<()> {
        let dir = services_dir().context("HOME is not set")?;
        register_in(&dir, &std::env::current_exe()?)?;
        // Makes the new entries show up without logging out.
        let _ = std::process::Command::new("/System/Library/CoreServices/pbs")
            .arg("-update")
            .status();
        Ok(())
    }

    /// Gatekeeper runs an app opened where it was downloaded to from a random read-only copy
    /// (App Translocation), which is gone once it quits.
    fn translocated(exe: &Path) -> bool {
        exe.components()
            .any(|c| c.as_os_str() == "AppTranslocation")
    }

    pub(super) fn register_in(dir: &Path, exe: &Path) -> Result<()> {
        if translocated(exe) {
            bail!(
                "OxideMerge is running from a temporary copy macOS made of it; move \
                 OxideMerge.app to the Applications folder, open it from there and try again"
            );
        }
        unregister_in(dir);
        for (i, (name, label, option, all)) in ENTRIES.iter().enumerate() {
            let contents = bundle(dir, name).join("Contents");
            std::fs::create_dir_all(&contents)?;
            let label = format!("OxideMerge: {}", tr(label));
            std::fs::write(contents.join("Info.plist"), info_plist(&label))?;
            let items = if *all { "\"$@\"" } else { "\"$1\"" };
            let command = format!(
                "nohup {} {option} {items} >/dev/null 2>&1 &",
                sh_quote(&exe.display().to_string())
            );
            std::fs::write(contents.join("document.wflow"), workflow(&command, i))?;
        }
        Ok(())
    }

    fn unregister_in(dir: &Path) {
        for (name, ..) in ENTRIES {
            let _ = std::fs::remove_dir_all(bundle(dir, name));
        }
    }

    pub fn unregister() -> Result<()> {
        if let Some(dir) = services_dir() {
            unregister_in(&dir);
        }
        Ok(())
    }

    pub fn is_registered() -> bool {
        services_dir().is_some_and(|d| bundle(&d, ENTRIES[0].0).exists())
    }

    pub fn update_labels(_: &Selection) {}

    fn info_plist(label: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>NSServices</key>
	<array>
		<dict>
			<key>NSIconName</key>
			<string>NSActionTemplate</string>
			<key>NSMenuItem</key>
			<dict>
				<key>default</key>
				<string>{}</string>
			</dict>
			<key>NSMessage</key>
			<string>runWorkflowAsService</string>
			<key>NSRequiredContext</key>
			<dict>
				<key>NSApplicationIdentifier</key>
				<string>com.apple.finder</string>
			</dict>
			<key>NSSendFileTypes</key>
			<array>
				<string>public.item</string>
			</array>
		</dict>
	</array>
</dict>
</plist>
"#,
            xml(label)
        )
    }

    /// A workflow with one "Run Shell Script" action that gets the selected items as arguments.
    fn workflow(command: &str, n: usize) -> String {
        let uuid = |k: usize| format!("7F3C9A10-0D2B-4E5A-9C1D-{:012X}", n * 3 + k);
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>AMApplicationBuild</key>
	<string>523</string>
	<key>AMApplicationVersion</key>
	<string>2.10</string>
	<key>AMDocumentVersion</key>
	<string>2</string>
	<key>actions</key>
	<array>
		<dict>
			<key>action</key>
			<dict>
				<key>AMAccepts</key>
				<dict>
					<key>Container</key>
					<string>List</string>
					<key>Optional</key>
					<true/>
					<key>Types</key>
					<array>
						<string>com.apple.cocoa.string</string>
					</array>
				</dict>
				<key>AMActionVersion</key>
				<string>2.0.3</string>
				<key>AMApplication</key>
				<array>
					<string>Automator</string>
				</array>
				<key>AMParameterProperties</key>
				<dict>
					<key>COMMAND_STRING</key>
					<dict/>
					<key>CheckedForUserDefaultShell</key>
					<dict/>
					<key>inputMethod</key>
					<dict/>
					<key>shell</key>
					<dict/>
					<key>source</key>
					<dict/>
				</dict>
				<key>AMProvides</key>
				<dict>
					<key>Container</key>
					<string>List</string>
					<key>Types</key>
					<array>
						<string>com.apple.cocoa.string</string>
					</array>
				</dict>
				<key>ActionBundlePath</key>
				<string>/System/Library/Automator/Run Shell Script.action</string>
				<key>ActionName</key>
				<string>Run Shell Script</string>
				<key>ActionParameters</key>
				<dict>
					<key>COMMAND_STRING</key>
					<string>{command}</string>
					<key>CheckedForUserDefaultShell</key>
					<true/>
					<key>inputMethod</key>
					<integer>1</integer>
					<key>shell</key>
					<string>/bin/sh</string>
					<key>source</key>
					<string></string>
				</dict>
				<key>BundleIdentifier</key>
				<string>com.apple.RunShellScript</string>
				<key>CFBundleVersion</key>
				<string>2.0.3</string>
				<key>CanShowSelectedItemsWhenRun</key>
				<false/>
				<key>CanShowWhenRun</key>
				<true/>
				<key>Category</key>
				<array>
					<string>AMCategoryUtilities</string>
				</array>
				<key>Class Name</key>
				<string>RunShellScriptAction</string>
				<key>InputUUID</key>
				<string>{input}</string>
				<key>Keywords</key>
				<array>
					<string>Shell</string>
					<string>Script</string>
				</array>
				<key>OutputUUID</key>
				<string>{output}</string>
				<key>UUID</key>
				<string>{id}</string>
				<key>UnlocalizedApplications</key>
				<array>
					<string>Automator</string>
				</array>
				<key>isViewVisible</key>
				<integer>1</integer>
				<key>location</key>
				<string>309.000000:253.000000</string>
				<key>nibPath</key>
				<string>/System/Library/Automator/Run Shell Script.action/Contents/Resources/Base.lproj/main.nib</string>
			</dict>
			<key>isViewVisible</key>
			<integer>1</integer>
		</dict>
	</array>
	<key>connectors</key>
	<dict/>
	<key>workflowMetaData</key>
	<dict>
		<key>applicationBundleIDsByPath</key>
		<dict/>
		<key>applicationPaths</key>
		<array/>
		<key>inputTypeIdentifier</key>
		<string>com.apple.Automator.fileSystemObject</string>
		<key>outputTypeIdentifier</key>
		<string>com.apple.Automator.nothing</string>
		<key>presentationMode</key>
		<integer>15</integer>
		<key>processesInput</key>
		<false/>
		<key>serviceInputTypeIdentifier</key>
		<string>com.apple.Automator.fileSystemObject</string>
		<key>serviceOutputTypeIdentifier</key>
		<string>com.apple.Automator.nothing</string>
		<key>serviceProcessesInput</key>
		<false/>
		<key>systemImageName</key>
		<string>NSActionTemplate</string>
		<key>useAutomaticInputType</key>
		<false/>
		<key>workflowTypeIdentifier</key>
		<string>com.apple.Automator.servicesMenu</string>
	</dict>
</dict>
</plist>
"#,
            command = xml(command),
            input = uuid(0),
            output = uuid(1),
            id = uuid(2),
        )
    }
}

/// Linux and BSD desktops: Nautilus scripts, Nemo actions and a Dolphin service menu, for the
/// file managers that are installed.
#[cfg(all(not(windows), not(target_os = "macos")))]
mod imp {
    use super::{sh_quote, write_executable, Selection, ENTRIES};
    use crate::i18n::tr;
    use anyhow::{bail, Context, Result};
    use std::path::{Path, PathBuf};

    #[derive(Clone, Copy, PartialEq, Debug)]
    pub(super) enum Manager {
        Nautilus,
        Nemo,
        Dolphin,
    }

    const MANAGERS: &[(Manager, &str)] = &[
        (Manager::Nautilus, "nautilus"),
        (Manager::Nemo, "nemo"),
        (Manager::Dolphin, "dolphin"),
    ];

    fn data_dir() -> Option<PathBuf> {
        match std::env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty()) {
            Some(d) => Some(PathBuf::from(d)),
            None => Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")),
        }
    }

    fn installed() -> Vec<Manager> {
        installed_on(&std::env::var_os("PATH").unwrap_or_default())
    }

    /// The file managers with a program on `path`: a file this user may run, as the shell finds.
    pub(super) fn installed_on(path: &std::ffi::OsStr) -> Vec<Manager> {
        use std::os::unix::ffi::OsStrExt;
        let runnable = |p: PathBuf| {
            std::fs::metadata(&p).is_ok_and(|m| m.is_file())
                && std::ffi::CString::new(p.as_os_str().as_bytes()).is_ok_and(|c| {
                    // SAFETY: `c` is a string ending in a nul, alive for the call.
                    unsafe { libc::access(c.as_ptr(), libc::X_OK) == 0 }
                })
        };
        MANAGERS
            .iter()
            .filter(|(_, bin)| std::env::split_paths(path).any(|d| runnable(d.join(bin))))
            .map(|(m, _)| *m)
            .collect()
    }

    fn nautilus_dir(data: &Path) -> PathBuf {
        data.join("nautilus/scripts/OxideMerge")
    }

    fn nemo_action(data: &Path, i: usize) -> PathBuf {
        data.join(format!("nemo/actions/oxidemerge-{i}.nemo_action"))
    }

    fn dolphin_menu(data: &Path) -> PathBuf {
        data.join("kio/servicemenus/oxidemerge.desktop")
    }

    /// The icon the entries name, in the user's icon theme: an AppImage or a program built
    /// with `cargo install` puts none in the system's.
    fn icon(data: &Path) -> PathBuf {
        data.join("icons/hicolor/256x256/apps/oxidemerge.png")
    }

    /// Quotes an argument of an `Exec` key, for desktop entries and Nemo actions alike. The key
    /// file's own escapes are undone before the quotes are read, so each backslash of the
    /// quoting is itself written as two, and a line break is written as an escape that keeps
    /// the key on one line. Both take `%` as the start of a field code, written `%%` for itself.
    fn exec_quote(s: &str) -> String {
        let mut out = String::from("\"");
        for c in s.chars() {
            match c {
                '"' | '`' | '$' => out.push_str(r"\\"),
                '\\' => out.push_str(r"\\\"),
                '%' => out.push('%'),
                '\n' => {
                    out.push_str(r"\n");
                    continue;
                }
                '\r' => {
                    out.push_str(r"\r");
                    continue;
                }
                _ => {}
            }
            out.push(c);
        }
        out.push('"');
        out
    }

    /// The program the entries start: the AppImage itself when run from one, as the folder it
    /// runs from (`appdir`) is mounted only while it runs. `APPIMAGE` alone is no sign of that:
    /// a program started from another AppImage inherits that one's.
    pub(super) fn program(
        appimage: Option<std::ffi::OsString>,
        appdir: Option<std::ffi::OsString>,
        exe: PathBuf,
    ) -> PathBuf {
        // The running program's path has its links resolved, so the folder's are too.
        let inside = appdir
            .map(PathBuf::from)
            .filter(|d| d.is_absolute())
            .is_some_and(|d| exe.starts_with(std::fs::canonicalize(&d).unwrap_or(d)));
        match appimage.map(PathBuf::from) {
            Some(p) if inside && p.is_absolute() && p.is_file() => p,
            _ => exe,
        }
    }

    pub fn register() -> Result<()> {
        let managers = installed();
        if managers.is_empty() {
            bail!("no supported file manager (Nautilus, Nemo or Dolphin) was found");
        }
        let data = data_dir().context("HOME is not set")?;
        let exe = program(
            std::env::var_os("APPIMAGE"),
            std::env::var_os("APPDIR"),
            std::env::current_exe()?,
        );
        register_in(&data, &exe, &managers)
    }

    pub(super) fn register_in(data: &Path, exe: &Path, managers: &[Manager]) -> Result<()> {
        remove_entries(data);
        let exe = exe.display().to_string();
        for m in managers {
            match m {
                Manager::Nautilus => {
                    for (_, label, option, all) in ENTRIES {
                        let items = if *all { "\"$@\"" } else { "\"$1\"" };
                        let script =
                            format!("#!/bin/sh\nexec {} {option} {items}\n", sh_quote(&exe));
                        let name = tr(label).replace('/', "-");
                        write_executable(&nautilus_dir(data).join(name), &script)?;
                    }
                }
                Manager::Nemo => {
                    for (i, (_, label, option, all)) in ENTRIES.iter().enumerate() {
                        let selection = if *all { "notnone" } else { "s" };
                        let text = format!(
                            "[Nemo Action]\nName=OxideMerge: {}\nExec={} {option} %F\n\
                             Icon-Name=oxidemerge\nSelection={selection}\nExtensions=any;\n",
                            tr(label),
                            exec_quote(&exe)
                        );
                        let path = nemo_action(data, i);
                        std::fs::create_dir_all(path.parent().unwrap())?;
                        std::fs::write(path, text)?;
                    }
                }
                Manager::Dolphin => {
                    let ids: Vec<String> = (0..ENTRIES.len()).map(|i| format!("om{i}")).collect();
                    let mut text = format!(
                        "[Desktop Entry]\nType=Service\nMimeType=all/all;\n\
                         X-KDE-ServiceTypes=KonqPopupMenu/Plugin\nX-KDE-Submenu=OxideMerge\n\
                         Actions={};\n",
                        ids.join(";")
                    );
                    for (id, (_, label, option, all)) in ids.iter().zip(ENTRIES) {
                        let code = if *all { "%F" } else { "%f" };
                        text.push_str(&format!(
                            "\n[Desktop Action {id}]\nName={}\nIcon=oxidemerge\nExec={} {option} {code}\n",
                            tr(label),
                            exec_quote(&exe)
                        ));
                    }
                    write_executable(&dolphin_menu(data), &text)?;
                }
            }
        }
        // Only for looks: the entries work without it.
        let _ = install_icon(data);
        Ok(())
    }

    fn remove_entries(data: &Path) {
        let _ = std::fs::remove_dir_all(nautilus_dir(data));
        for i in 0..ENTRIES.len() {
            let _ = std::fs::remove_file(nemo_action(data, i));
        }
        let _ = std::fs::remove_file(dolphin_menu(data));
    }

    pub(super) fn unregister_in(data: &Path) {
        remove_entries(data);
        remove_icon(data);
    }

    /// Where registering notes the digest of the icon it wrote, so that it replaces and
    /// removes that icon alone: not one the user put there, nor a copy of the same logo that
    /// something else installed.
    fn icon_mark(data: &Path) -> PathBuf {
        data.join("oxidemerge/shell-icon.sha256")
    }

    fn digest(bytes: &[u8]) -> String {
        use sha2::Digest;
        crate::core::fsutil::hex(&sha2::Sha256::digest(bytes))
    }

    /// Whether the icon is one registering wrote, or is gone since. The mark holds a digest a
    /// line; while one icon is replaced by another, it holds both. Registering writes only
    /// plain files, so a link there is the user's, even one that leads nowhere.
    fn icon_is_ours(data: &Path) -> bool {
        let Ok(mark) = std::fs::read_to_string(icon_mark(data)) else {
            return false;
        };
        let icon = icon(data);
        match std::fs::symlink_metadata(&icon) {
            Ok(m) if !m.is_file() => false,
            Ok(_) => std::fs::read(&icon).is_ok_and(|bytes| {
                let d = digest(&bytes);
                mark.lines().any(|l| l.trim() == d)
            }),
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        }
    }

    /// Writes `bytes` to `path` whole or not at all, making its folder: a part written would
    /// not match its digest, so it would be neither replaced nor removed later.
    fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        let dir = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
        std::fs::create_dir_all(dir)?;
        let mut tmp = tempfile::Builder::new()
            .prefix(".oxidemerge-")
            .tempfile_in(dir)?;
        std::io::Write::write_all(&mut tmp, bytes)?;
        // On disk before the rename, or a crash could leave it empty under its name.
        tmp.as_file().sync_all()?;
        tmp.persist(path).map_err(|e| e.error)?;
        Ok(())
    }

    /// Puts this version's logo in place, unless an icon registering did not write is there.
    fn install_icon(data: &Path) -> std::io::Result<()> {
        let icon = icon(data);
        let logo = crate::ui::widgets::LOGO_PNG;
        if std::fs::symlink_metadata(&icon).is_ok() && !icon_is_ours(data) {
            return Ok(());
        }
        let mark = icon_mark(data);
        let new = digest(logo);
        let old = std::fs::read_to_string(&mark).unwrap_or_default();
        if std::fs::read(&icon).is_ok_and(|b| b == logo) {
            // A replacing that stopped short leaves the old digest in the mark too.
            if old.trim() != new {
                let _ = write_whole(&mark, format!("{new}\n").as_bytes());
            }
            return Ok(());
        }
        // Marked before it is written, for the icon there now as well as this one, so that
        // whenever the writing stops, the icon left is known as ours.
        write_whole(
            &mark,
            format!("{}\n{new}\n", old.trim()).trim_start().as_bytes(),
        )?;
        if let Err(e) = write_whole(&icon, logo) {
            // The icon there is as it was, and so is its mark.
            let _ = if old.is_empty() {
                std::fs::remove_file(&mark)
            } else {
                write_whole(&mark, old.as_bytes())
            };
            return Err(e);
        }
        let _ = write_whole(&mark, format!("{new}\n").as_bytes());
        refresh_icon_cache(data);
        Ok(())
    }

    fn remove_icon(data: &Path) {
        if icon_is_ours(data) {
            match std::fs::remove_file(icon(data)) {
                Ok(()) => refresh_icon_cache(data),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                // Still there: its mark is kept, or it would never be removed nor replaced.
                Err(_) => return,
            }
        }
        let mark = icon_mark(data);
        let _ = std::fs::remove_file(&mark);
        if let Some(dir) = mark.parent() {
            let _ = std::fs::remove_dir(dir);
        }
    }

    /// GTK reads a theme folder's icons from its cache when it has one, so that is brought up
    /// to date; without a cache it reads the folder itself. A system with GTK 4 alone has the
    /// tool under the name GTK 4 gives it.
    fn refresh_icon_cache(data: &Path) {
        let theme = data.join("icons/hicolor");
        if !theme.join("icon-theme.cache").is_file() {
            return;
        }
        for tool in ["gtk-update-icon-cache", "gtk4-update-icon-cache"] {
            let ran = std::process::Command::new(tool)
                .args(["-f", "-t", "-q"])
                .arg(&theme)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
            if ran.is_ok_and(|s| s.success()) {
                return;
            }
        }
    }

    pub fn unregister() -> Result<()> {
        if let Some(data) = data_dir() {
            unregister_in(&data);
        }
        Ok(())
    }

    pub fn is_registered() -> bool {
        data_dir().is_some_and(|d| {
            nautilus_dir(&d).exists() || nemo_action(&d, 0).exists() || dolphin_menu(&d).exists()
        })
    }

    pub fn update_labels(_: &Selection) {}
}

pub use imp::{is_registered, register, unregister};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gathers_the_items_of_one_selection() {
        let dir = tempfile::tempdir().unwrap();
        let quiet = Duration::from_millis(300);
        let results: Vec<_> = std::thread::scope(|s| {
            let handles: Vec<_> = ["a.txt", "b.txt", "c.txt"]
                .iter()
                .enumerate()
                .map(|(i, name)| {
                    let dir = dir.path();
                    s.spawn(move || {
                        if i != 0 {
                            std::thread::sleep(Duration::from_millis(450 + 30 * i as u64));
                        }
                        gather_in(dir, Path::new(name), quiet)
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        // One leader gathers them all; a busy machine may start the threads in another order.
        let mut leaders: Vec<_> = results.into_iter().flatten().collect();
        leaders.iter_mut().for_each(|paths| paths.sort());
        assert_eq!(
            leaders,
            vec![vec![
                PathBuf::from("a.txt"),
                PathBuf::from("b.txt"),
                PathBuf::from("c.txt")
            ]]
        );
        // A later selection starts afresh.
        assert_eq!(
            gather_in(dir.path(), Path::new("d.txt"), quiet),
            Some(vec![PathBuf::from("d.txt")])
        );
    }

    #[test]
    fn repairs_drive_roots() {
        assert_eq!(clean_arg(Path::new("C:\"")), PathBuf::from("C:\\"));
        assert_eq!(
            clean_arg(Path::new("C:\\dir\\file.txt")),
            PathBuf::from("C:\\dir\\file.txt")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn writes_finder_quick_actions() {
        let dir = tempfile::tempdir().unwrap();
        imp::register_in(dir.path(), Path::new("/Apps/It's here/oxidemerge")).unwrap();
        let wf = dir.path().join("OxideMerge - Compare.workflow/Contents");
        let doc = std::fs::read_to_string(wf.join("document.wflow")).unwrap();
        assert!(doc.contains(
            r#"nohup '/Apps/It'\''s here/oxidemerge' --compare-selected "$@" &gt;/dev/null 2&gt;&amp;1 &amp;"#
        ));
        assert!(std::fs::read_to_string(wf.join("Info.plist"))
            .unwrap()
            .contains("com.apple.finder"));
        assert!(dir
            .path()
            .join("OxideMerge - Select Left.workflow/Contents/document.wflow")
            .exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn refuses_a_translocated_app() {
        let dir = tempfile::tempdir().unwrap();
        imp::register_in(dir.path(), Path::new("/Apps/oxidemerge")).unwrap();
        let exe = Path::new(
            "/private/var/folders/x/T/AppTranslocation/1234/d/OxideMerge.app/Contents/MacOS/oxidemerge",
        );
        assert!(imp::register_in(dir.path(), exe).is_err());
        // The entries already there are left alone.
        assert!(dir
            .path()
            .join("OxideMerge - Compare.workflow/Contents/document.wflow")
            .exists());
    }

    #[cfg(all(not(windows), not(target_os = "macos")))]
    #[test]
    fn writes_linux_file_manager_entries() {
        use imp::Manager;
        let dir = tempfile::tempdir().unwrap();
        let all = [Manager::Nautilus, Manager::Nemo, Manager::Dolphin];
        imp::register_in(dir.path(), Path::new("/opt/om/oxidemerge"), &all).unwrap();
        let d = dir.path();
        let script =
            std::fs::read_to_string(d.join("nautilus/scripts/OxideMerge/Compare")).unwrap();
        assert!(script.contains("exec '/opt/om/oxidemerge' --compare-selected \"$@\""));
        let nemo =
            std::fs::read_to_string(d.join("nemo/actions/oxidemerge-1.nemo_action")).unwrap();
        assert!(
            nemo.contains("Exec=\"/opt/om/oxidemerge\" --select-left %F")
                && nemo.contains("Selection=s")
        );
        let kde = std::fs::read_to_string(d.join("kio/servicemenus/oxidemerge.desktop")).unwrap();
        assert!(kde.contains("Actions=om0;om1;om2;") && kde.contains("--compare-selected %F"));
    }

    #[cfg(all(not(windows), not(target_os = "macos")))]
    #[test]
    fn installs_the_icon_the_entries_name() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let icon = d.join("icons/hicolor/256x256/apps/oxidemerge.png");
        let logo = crate::ui::widgets::LOGO_PNG;
        let register =
            || imp::register_in(d, Path::new("/opt/om/oxidemerge"), &[imp::Manager::Nemo]).unwrap();
        register();
        assert_eq!(std::fs::read(&icon).unwrap(), logo);
        imp::unregister_in(d);
        assert!(!icon.exists() && !d.join("oxidemerge").exists());

        // An earlier version's logo, which it wrote, is replaced and then removed.
        register();
        std::fs::write(&icon, b"old logo").unwrap();
        std::fs::write(
            d.join("oxidemerge/shell-icon.sha256"),
            crate::core::fsutil::hex(&<sha2::Sha256 as sha2::Digest>::digest(b"old logo")),
        )
        .unwrap();
        register();
        assert_eq!(std::fs::read(&icon).unwrap(), logo);
        imp::unregister_in(d);
        assert!(!icon.exists());

        // One the user put there stays, even when it is the same logo.
        for theirs in [&b"mine"[..], logo] {
            std::fs::write(&icon, theirs).unwrap();
            register();
            imp::unregister_in(d);
            assert_eq!(std::fs::read(&icon).unwrap(), theirs);
        }
        std::fs::remove_file(&icon).unwrap();

        // Stopped between marking and writing, or before the mark lost the old digest.
        let mark = d.join("oxidemerge/shell-icon.sha256");
        let old = crate::core::fsutil::hex(&<sha2::Sha256 as sha2::Digest>::digest(b"old logo"));
        let new = crate::core::fsutil::hex(&<sha2::Sha256 as sha2::Digest>::digest(logo));
        for left in [&b"old logo"[..], logo] {
            std::fs::create_dir_all(icon.parent().unwrap()).unwrap();
            std::fs::create_dir_all(mark.parent().unwrap()).unwrap();
            std::fs::write(&icon, left).unwrap();
            std::fs::write(&mark, format!("{old}\n{new}\n")).unwrap();
            register();
            assert_eq!(std::fs::read(&icon).unwrap(), logo);
            assert_eq!(std::fs::read_to_string(&mark).unwrap(), format!("{new}\n"));
            imp::unregister_in(d);
            assert!(!icon.exists());
        }

        // A link the user put there stays, even one that leads nowhere.
        std::os::unix::fs::symlink(d.join("gone.png"), &icon).unwrap();
        register();
        imp::unregister_in(d);
        assert!(std::fs::symlink_metadata(&icon).unwrap().is_symlink());
        std::fs::remove_file(&icon).unwrap();

        // An icon that cannot be written leaves the entries in place.
        std::fs::remove_dir_all(d.join("icons")).unwrap();
        std::fs::create_dir_all(d.join("icons")).unwrap();
        std::fs::write(d.join("icons/hicolor"), b"not a folder").unwrap();
        register();
        assert!(d.join("nemo/actions/oxidemerge-0.nemo_action").exists());
        assert!(!d.join("oxidemerge/shell-icon.sha256").exists());
    }

    #[cfg(all(not(windows), not(target_os = "macos")))]
    #[test]
    fn finds_only_file_managers_that_can_run() {
        use std::os::unix::fs::PermissionsExt;
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let file = |dir: &Path, name: &str, mode: u32| {
            let p = dir.join(name);
            std::fs::write(&p, b"").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        file(a.path(), "nautilus", 0o644);
        file(a.path(), "dolphin", 0o755);
        file(b.path(), "nautilus", 0o755);
        std::fs::create_dir(b.path().join("nemo")).unwrap();
        let path = std::env::join_paths([a.path(), b.path()]).unwrap();
        assert_eq!(
            imp::installed_on(&path),
            vec![imp::Manager::Nautilus, imp::Manager::Dolphin]
        );
        let path = std::env::join_paths([a.path()]).unwrap();
        assert_eq!(imp::installed_on(&path), vec![imp::Manager::Dolphin]);
    }

    #[cfg(all(not(windows), not(target_os = "macos")))]
    #[test]
    fn exec_keys_quote_odd_program_paths() {
        use imp::Manager;
        let dir = tempfile::tempdir().unwrap();
        let exe = Path::new("/opt/a%Pb/$x\"q\\y/new\nline/oxidemerge");
        imp::register_in(dir.path(), exe, &[Manager::Nemo, Manager::Dolphin]).unwrap();
        let d = dir.path();
        let quoted =
            r#"Exec="/opt/a%%Pb/\\$x\\"q\\\\y/new\nline/oxidemerge" --compare-selected %F"#;
        let nemo =
            std::fs::read_to_string(d.join("nemo/actions/oxidemerge-0.nemo_action")).unwrap();
        assert!(nemo.contains(&format!("{quoted}\n")), "{nemo}");
        let kde = std::fs::read_to_string(d.join("kio/servicemenus/oxidemerge.desktop")).unwrap();
        assert!(kde.contains(&format!("{quoted}\n")), "{kde}");
    }

    #[cfg(all(not(windows), not(target_os = "macos")))]
    #[test]
    fn entries_start_the_appimage_rather_than_its_mount() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let image = || Some(file.path().as_os_str().to_owned());
        let mount = || Some(std::ffi::OsString::from("/tmp/.mount_abc"));
        let inside = PathBuf::from("/tmp/.mount_abc/usr/bin/oxidemerge");
        let native = PathBuf::from("/usr/bin/oxidemerge");
        // Run from its own AppImage.
        assert_eq!(
            imp::program(image(), mount(), inside.clone()),
            file.path().to_path_buf()
        );
        // Started from another AppImage, whose variables it inherits.
        assert_eq!(imp::program(image(), mount(), native.clone()), native);
        assert_eq!(imp::program(image(), None, native.clone()), native);
        assert_eq!(imp::program(None, None, native.clone()), native);
        // An AppImage that is not there, or not named in full.
        assert_eq!(
            imp::program(Some("/no/such.AppImage".into()), mount(), inside.clone()),
            inside
        );
        assert_eq!(
            imp::program(Some("rel.AppImage".into()), mount(), inside.clone()),
            inside
        );
        // A mount folder reached through a link.
        let real = tempfile::tempdir().unwrap();
        let link = tempfile::tempdir().unwrap();
        let linked = link.path().join("mount");
        std::os::unix::fs::symlink(real.path(), &linked).unwrap();
        let exe = real
            .path()
            .canonicalize()
            .unwrap()
            .join("usr/bin/oxidemerge");
        assert_eq!(
            imp::program(image(), Some(linked.into_os_string()), exe),
            file.path().to_path_buf()
        );
    }

    #[test]
    fn select_middle_needs_a_left_side() {
        let mut s = Selection::default();
        s.select(PathBuf::from("m"), true);
        assert_eq!(s.left, Some(PathBuf::from("m")));
        s.select(PathBuf::from("n"), true);
        assert_eq!(s.middle, Some(PathBuf::from("n")));
        s.select(PathBuf::from("l"), false);
        assert_eq!((s.left, s.middle), (Some(PathBuf::from("l")), None));
    }
}
