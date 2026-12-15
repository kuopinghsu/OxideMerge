use crate::config::{self, Config};
use crate::core::fsutil::write_atomic_with;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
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
    bytes: Vec<u8>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Bundle {
    version: u32,
    history: bool,
    settings: serde_json::Value,
    files: Vec<Asset>,
}

fn valid_name(folder: Folder, name: &str) -> bool {
    !name.starts_with('.')
        && !name
            .chars()
            .any(|c| c.is_control() || "/\\:<>|\"?*".contains(c))
        && Path::new(name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(folder.extension()))
        && !matches!(
            name.split('.')
                .next()
                .unwrap_or_default()
                .trim_end()
                .to_ascii_uppercase()
                .as_str(),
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
                size += bytes.len() as u64;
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
    let bytes = serde_json::to_vec(&bundle)?;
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

    pub(crate) fn install(self, current: &Config) -> Result<Config> {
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
            for (path, _, previous) in writes[..written].iter().rev() {
                let restored = match previous {
                    Some(bytes) => write_atomic_with(path, bytes, false),
                    None => fs::remove_file(path).map_err(Into::into),
                };
                if let Err(rollback) = restored {
                    return Err(err.context(format!(
                        "Rollback failed: {rollback}. Backup: {}",
                        backup.display()
                    )));
                }
            }
            return Err(err);
        }
        Ok(cfg)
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
    }

    #[test]
    fn portable_preferences_round_trip_without_history() {
        let mut cfg = Config::default();
        cfg.word_wrap = true;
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
}
