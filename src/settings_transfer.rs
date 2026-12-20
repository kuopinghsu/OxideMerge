use crate::config::{self, Config};
use crate::core::fsutil::write_atomic_with;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

const LIMIT: u64 = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
enum Folder {
    Rules,
    Filters,
    Themes,
    Languages,
}

impl Folder {
    const ALL: [Self; 4] = [Self::Rules, Self::Filters, Self::Themes, Self::Languages];

    fn directory(self) -> Result<PathBuf> {
        let root = config::config_dir().context("No settings directory")?;
        Ok(match self {
            Self::Rules => crate::core::rules::dir().context("No rules directory")?,
            Self::Filters => root.join("Filters"),
            Self::Themes => root.join("themes"),
            Self::Languages => root.join("Languages"),
        })
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Rules => "oxrules",
            Self::Filters => "flt",
            Self::Themes | Self::Languages => "json",
        }
    }
}

#[derive(Deserialize, Serialize)]
struct Asset {
    folder: Folder,
    name: String,
    #[serde(
        serialize_with = "serialize_bytes",
        deserialize_with = "deserialize_bytes"
    )]
    bytes: Vec<u8>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Bundle {
    version: u32,
    history: bool,
    settings: serde_json::Value,
    files: Vec<Asset>,
}

fn reserved_device_name(name: &str) -> bool {
    // Windows device names use the segment before the first dot (`CON.old.json` → `CON`).
    // Trailing spaces before the dot also count (`CON .json`).
    let Some(base) = name.split('.').next() else {
        return false;
    };
    matches!(
        base.trim_end().to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn valid_name(folder: Folder, name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.ends_with(['.', ' '])
        && !name.contains("..")
        && !name
            .chars()
            .any(|c| c.is_control() || "/\\:<>|\"?*".contains(c))
        && Path::new(name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(folder.extension()))
        && !reserved_device_name(name)
}

fn read(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= LIMIT, "Settings file exceeds 32 MiB");
    Ok(bytes)
}

fn clear_history(cfg: &mut Config) {
    cfg.recent_paths.clear();
    cfg.recent_compares.clear();
    cfg.pinned_compares.clear();
    cfg.recent_names.clear();
    cfg.recent_remotes.clear();
    cfg.recent_filters.clear();
    cfg.session.clear();
    cfg.session_active = 0;
    cfg.workspaces.clear();
}

/// Standard base64, as HTML reports use it.
fn encode_base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for &c in text.as_bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            c if c.is_ascii_whitespace() => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    // A leftover sextet means the input was truncated.
    (bits < 6).then_some(out)
}

fn serialize_bytes<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&encode_base64(bytes))
}

/// Base64 strings from current builds, or a JSON byte array from an early draft.
fn deserialize_bytes<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
    struct BytesVisitor;
    impl<'de> serde::de::Visitor<'de> for BytesVisitor {
        type Value = Vec<u8>;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a base64 string or a byte array")
        }

        fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Vec<u8>, E> {
            decode_base64(v).ok_or_else(|| E::custom("invalid base64"))
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<u8>, A::Error> {
            let mut out = Vec::new();
            while let Some(b) = seq.next_element::<u8>()? {
                out.push(b);
            }
            Ok(out)
        }
    }
    deserializer.deserialize_any(BytesVisitor)
}

pub(crate) fn export(path: &Path, mut cfg: Config, history: bool) -> Result<()> {
    ensure!(
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("oxsettings")),
        "Use the .oxsettings extension for settings bundles"
    );
    if !history {
        clear_history(&mut cfg);
    }
    cfg.session.clear();
    cfg.session_active = 0;
    let mut bundle = Bundle {
        version: 1,
        history,
        settings: serde_json::to_value(cfg)?,
        files: Vec::new(),
    };
    let mut size = 0;
    for folder in Folder::ALL {
        let dir = folder.directory()?;
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err.into()),
        };
        for entry in entries {
            let entry = entry?;
            let Some(name) = entry.file_name().into_string().ok() else {
                continue;
            };
            if entry.file_type()?.is_file() && valid_name(folder, &name) {
                let bytes = read(&entry.path())?;
                // Base64 expands ~4/3; reject early before serializing the whole bundle.
                size += (bytes.len() as u64).div_ceil(3) * 4;
                ensure!(size <= LIMIT, "Settings bundle exceeds 32 MiB");
                bundle.files.push(Asset {
                    folder,
                    name,
                    bytes,
                });
            }
        }
    }
    bundle.validate()?;
    let mut bytes = serde_json::to_vec_pretty(&bundle)?;
    bytes.push(b'\n');
    ensure!(
        bytes.len() as u64 <= LIMIT,
        "Settings bundle exceeds 32 MiB"
    );
    write_atomic_with(path, &bytes, false)
}

impl Bundle {
    fn validate(&self) -> Result<()> {
        ensure!(self.version == 1, "Unsupported settings bundle version");
        ensure!(self.settings.is_object(), "Invalid settings");
        let mut seen = HashSet::new();
        for file in &self.files {
            ensure!(
                valid_name(file.folder, &file.name),
                "Invalid settings filename: {}",
                file.name
            );
            ensure!(
                file.bytes.len() as u64 <= LIMIT,
                "Settings file exceeds 32 MiB: {}",
                file.name
            );
            ensure!(
                seen.insert((file.folder, file.name.to_lowercase())),
                "Duplicate settings filename: {}",
                file.name
            );
        }
        Ok(())
    }

    pub(crate) fn open(path: &Path) -> Result<Self> {
        let bundle: Self = serde_json::from_slice(&read(path)?)?;
        bundle.validate()?;
        Config::parse(&bundle.settings.to_string()).context("Invalid settings")?;
        Ok(bundle)
    }

    pub(crate) fn file_count(&self) -> usize {
        self.files.len()
    }

    pub(crate) fn install(self, current: &Config) -> Result<Installed> {
        let mut cfg = Config::parse(&self.settings.to_string()).context("Invalid settings")?;
        // Keep destination history when the bundle excludes it.
        if !self.history {
            cfg.recent_paths = current.recent_paths.clone();
            cfg.recent_compares = current.recent_compares.clone();
            cfg.pinned_compares = current.pinned_compares.clone();
            cfg.recent_names = current.recent_names.clone();
            cfg.recent_remotes = current.recent_remotes.clone();
            cfg.recent_filters = current.recent_filters.clone();
            cfg.workspaces = current.workspaces.clone();
        }
        cfg.session = current.session.clone();
        cfg.session_active = current.session_active;
        for unpacker in &mut cfg.unpackers {
            unpacker.enabled = false;
        }
        let settings = config::config_path().context("No settings file")?;
        let root = settings.parent().context("No settings directory")?;
        fs::create_dir_all(root)?;
        let mut writes = Vec::new();
        for file in self.files {
            let dir = file.folder.directory()?;
            fs::create_dir_all(&dir)?;
            let path = dir.join(&file.name);
            let previous = match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_file() => Some(read(&path)?),
                Ok(_) => anyhow::bail!("Cannot replace {}", path.display()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
                Err(err) => return Err(err.into()),
            };
            writes.push((path, file.bytes, previous));
        }

        let backup = tempfile::Builder::new()
            .prefix("settings-backup-")
            .tempdir_in(root)?;
        fs::write(
            backup.path().join("config.json"),
            serde_json::to_vec_pretty(current)?,
        )?;
        for (index, (_, _, previous)) in writes.iter().enumerate() {
            if let Some(previous) = previous {
                fs::write(backup.path().join(index.to_string()), previous)?;
            }
        }
        fs::write(
            backup.path().join("files.json"),
            serde_json::to_vec_pretty(&writes.iter().map(|(path, _, _)| path).collect::<Vec<_>>())?,
        )?;
        let backup = backup.keep();
        let mut written = 0;
        let result = (|| {
            for (path, bytes, _) in &writes {
                write_atomic_with(path, bytes, false)?;
                written += 1;
            }
            cfg.save()
        })();
        if let Err(err) = result {
            // Restore every file that was written; stop only after trying all of them.
            let mut rollback = Vec::new();
            for (path, _, previous) in writes[..written].iter().rev() {
                let restored = match previous {
                    Some(bytes) => write_atomic_with(path, bytes, false),
                    None => fs::remove_file(path).map_err(Into::into),
                };
                if let Err(e) = restored {
                    rollback.push(format!("{}: {e}", path.display()));
                }
            }
            return Err(if rollback.is_empty() {
                // Disk matches the previous settings again; the backup is not needed.
                let _ = fs::remove_dir_all(&backup);
                err
            } else {
                // Keep under a different prefix so a later successful import does not prune it.
                let retained = retain_failed_backup(&backup);
                err.context(format!(
                    "Rollback failed: {}. Backup: {}",
                    rollback.join("; "),
                    retained.display()
                ))
            });
        }
        prune_old_backups(root, &backup);
        Ok(Installed { cfg, backup })
    }
}

/// Preferences after a successful import, and the backup of what they replaced.
pub(crate) struct Installed {
    pub cfg: Config,
    pub backup: PathBuf,
}

const BACKUP_PREFIX: &str = "settings-backup-";
const FAILED_BACKUP_PREFIX: &str = "settings-restore-";

/// Renames an incomplete-rollback backup so successful imports will not delete it.
fn retain_failed_backup(backup: &Path) -> PathBuf {
    let Some(name) = backup.file_name().and_then(|n| n.to_str()) else {
        return backup.to_path_buf();
    };
    if !name.starts_with(BACKUP_PREFIX) {
        return backup.to_path_buf();
    }
    let renamed = backup.with_file_name(format!(
        "{FAILED_BACKUP_PREFIX}{}",
        &name[BACKUP_PREFIX.len()..]
    ));
    if fs::rename(backup, &renamed).is_ok() {
        renamed
    } else {
        backup.to_path_buf()
    }
}

/// Removes earlier successful-import backups in `root`, keeping `keep`.
/// Incomplete rollbacks use [`FAILED_BACKUP_PREFIX`] and are left alone.
fn prune_old_backups(root: &Path, keep: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == keep {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(BACKUP_PREFIX) && path.is_dir() {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_rejects_path_traversal_and_case_collisions() {
        let mut bundle = Bundle {
            version: 1,
            history: false,
            settings: serde_json::to_value(Config::default()).unwrap(),
            files: vec![Asset {
                folder: Folder::Themes,
                name: "../theme.json".into(),
                bytes: vec![],
            }],
        };
        assert!(bundle.validate().is_err());
        bundle.files[0].name = "Theme.json".into();
        assert!(bundle.validate().is_ok());
        bundle.files.push(Asset {
            folder: Folder::Themes,
            name: "theme.json".into(),
            bytes: vec![],
        });
        assert!(bundle.validate().is_err());
        bundle.files.truncate(1);
        bundle.files[0].name = "theme.json.".into();
        assert!(bundle.validate().is_err());
        bundle.files[0].name = "CON.json".into();
        assert!(bundle.validate().is_err());
        bundle.files[0].name = "CON.old.json".into();
        assert!(bundle.validate().is_err());
        bundle.files[0].name = "CON .json".into();
        assert!(bundle.validate().is_err());
        bundle.files[0].name = "NUL.backup.flt".into();
        bundle.files[0].folder = Folder::Filters;
        assert!(bundle.validate().is_err());
    }

    #[test]
    fn portable_preferences_round_trip_without_history() {
        let mut cfg = Config {
            word_wrap: true,
            ..Config::default()
        };
        cfg.recent_paths.push("/old/machine/file.txt".into());
        clear_history(&mut cfg);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.oxsettings");
        let bundle = Bundle {
            version: 1,
            history: false,
            settings: serde_json::to_value(cfg).unwrap(),
            files: vec![],
        };
        fs::write(&path, serde_json::to_vec(&bundle).unwrap()).unwrap();
        let loaded = Bundle::open(&path).unwrap();
        let prefs = Config::parse(&loaded.settings.to_string()).unwrap();
        assert!(prefs.word_wrap);
        assert!(prefs.recent_paths.is_empty());
        assert!(!loaded.history);
    }

    #[test]
    fn change_statistics_preferences_round_trip_and_default_when_missing() {
        use crate::config::{ChangeFilter, StatisticsPolicy};
        let mut cfg = Config::default();
        let c = &mut cfg.folder_columns;
        c.changes = true;
        c.change_counts = false;
        c.stacked_changes = true;
        c.directory_changes = false;
        c.statistics_policy = StatisticsPolicy::Manual;
        c.change_filter = ChangeFilter::Range { min: 5, max: 40 };
        let bundle = Bundle {
            version: 1,
            history: false,
            settings: serde_json::to_value(&cfg).unwrap(),
            files: vec![],
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.oxsettings");
        fs::write(&path, serde_json::to_vec(&bundle).unwrap()).unwrap();
        let loaded = Bundle::open(&path).unwrap();
        let prefs = Config::parse(&loaded.settings.to_string()).unwrap();
        assert_eq!(prefs.folder_columns, cfg.folder_columns);
        // A bundle from before the statistics options keeps their defaults.
        let mut older = serde_json::to_value(&cfg).unwrap();
        let columns = older["folder_columns"].as_object_mut().unwrap();
        for key in [
            "change_counts",
            "stacked_changes",
            "directory_changes",
            "statistics_policy",
            "change_filter",
        ] {
            columns.remove(key).unwrap();
        }
        let prefs = Config::parse(&older.to_string()).unwrap();
        let defaults = Config::default().folder_columns;
        assert!(prefs.folder_columns.directory_changes);
        assert_eq!(prefs.folder_columns.change_counts, defaults.change_counts);
        assert_eq!(
            prefs.folder_columns.statistics_policy,
            defaults.statistics_policy
        );
        assert_eq!(prefs.folder_columns.change_filter, defaults.change_filter);
        assert_eq!(
            prefs.folder_columns.stacked_changes,
            defaults.stacked_changes
        );
    }

    #[test]
    fn asset_bytes_round_trip_as_base64_and_accept_legacy_arrays() {
        let asset = Asset {
            folder: Folder::Filters,
            name: "Mine.flt".into(),
            bytes: b"name: Mine\n".to_vec(),
        };
        let json = serde_json::to_value(&asset).unwrap();
        assert_eq!(
            json["bytes"],
            serde_json::Value::String(encode_base64(b"name: Mine\n"))
        );
        let back: Asset = serde_json::from_value(json).unwrap();
        assert_eq!(back.bytes, b"name: Mine\n");

        let legacy = serde_json::json!({
            "folder": "Filters",
            "name": "Mine.flt",
            "bytes": [110, 97, 109, 101, 58, 32, 77, 105, 110, 101, 10],
        });
        let old: Asset = serde_json::from_value(legacy).unwrap();
        assert_eq!(old.bytes, b"name: Mine\n");
    }

    #[test]
    fn older_import_backups_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let keep = root.join("settings-backup-keep");
        let old = root.join("settings-backup-old");
        let failed = root.join("settings-restore-failed");
        fs::create_dir_all(&keep).unwrap();
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&failed).unwrap();
        fs::write(old.join("config.json"), b"{}").unwrap();
        fs::write(failed.join("config.json"), b"{}").unwrap();
        prune_old_backups(root, &keep);
        assert!(keep.is_dir());
        assert!(!old.exists());
        assert!(failed.is_dir());
    }

    #[test]
    fn failed_rollback_backup_is_renamed() {
        let dir = tempfile::tempdir().unwrap();
        let backup = dir.path().join("settings-backup-abc");
        fs::create_dir_all(&backup).unwrap();
        let retained = retain_failed_backup(&backup);
        assert!(retained
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with(FAILED_BACKUP_PREFIX));
        assert!(retained.is_dir());
        assert!(!backup.exists());
    }
}
