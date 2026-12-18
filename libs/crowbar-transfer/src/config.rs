// SPDX-License-Identifier: MIT

use crowbar_fs::{
    ReadError, crowbar_config_path, ensure_dir, read_regular_bounded, refuse_symlink_ancestors, write_private_atomic,
};
use crowbar_protocol::transfer::{TransferConfig, valid_alias};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

const CONFIG_FILE: &str = "transfer.json";
const MAX_CONFIG: u64 = 512 * 1024;

#[derive(Debug)]
pub enum ConfigError {
    Io(io::Error),
    Json(serde_json::Error),
    Invalid(&'static str),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "Transfer settings I/O failed: {error}"),
            Self::Json(error) => write!(f, "Invalid transfer settings: {error}"),
            Self::Invalid(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for ConfigError {}

impl From<io::Error> for ConfigError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for ConfigError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

pub(crate) fn lock_directory(dir: &Path) -> io::Result<File> {
    refuse_symlink_ancestors(dir)?;
    ensure_dir(dir, 0o700)?;
    let directory = File::open(dir)?;
    directory.lock()?;
    Ok(directory)
}

pub struct ConfigStore {
    path: PathBuf,
}

impl ConfigStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn default_path() -> Result<PathBuf, ConfigError> {
        Ok(crowbar_config_path(CONFIG_FILE)?)
    }

    fn lock(&self) -> io::Result<File> {
        let parent = self
            .path
            .parent()
            .ok_or_else(|| io::Error::other("Missing settings directory."))?;
        let lock = lock_directory(parent)?;
        refuse_symlink_ancestors(&self.path)?;
        Ok(lock)
    }

    pub fn load(&self) -> Result<TransferConfig, ConfigError> {
        let _lock = self.lock()?;
        self.read()
    }

    pub fn save(&self, config: &TransferConfig) -> Result<(), ConfigError> {
        let _lock = self.lock()?;
        self.write(config)
    }

    pub fn update(
        &self,
        edit: impl FnOnce(&mut TransferConfig) -> Result<(), ConfigError>,
    ) -> Result<TransferConfig, ConfigError> {
        let _lock = self.lock()?;
        let mut config = self.read()?;
        edit(&mut config)?;
        self.write(&config)?;
        Ok(config)
    }

    fn read(&self) -> Result<TransferConfig, ConfigError> {
        let config = match read_regular_bounded(&self.path, MAX_CONFIG) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(ReadError::NotFound(_)) => TransferConfig::with_defaults(default_alias(), default_download_dir()),
            Err(error) => return Err(ConfigError::Io(io::Error::other(error))),
        };
        validate(&config)?;
        Ok(config)
    }

    fn write(&self, config: &TransferConfig) -> Result<(), ConfigError> {
        validate(config)?;
        let mut bytes = serde_json::to_vec_pretty(config)?;
        bytes.push(b'\n');
        if bytes.len() as u64 > MAX_CONFIG {
            return Err(ConfigError::Invalid("Transfer settings are too large."));
        }
        write_private_atomic(&self.path, &bytes)?;
        Ok(())
    }
}

fn validate(config: &TransferConfig) -> Result<(), ConfigError> {
    config.validate().map_err(ConfigError::Invalid)?;
    let mut seen = HashSet::new();
    for pin in &config.trusted_peers {
        if !seen.insert(pin.fingerprint.to_ascii_uppercase()) {
            return Err(ConfigError::Invalid("Duplicate trusted device fingerprint."));
        }
    }
    Ok(())
}

pub fn default_alias() -> String {
    ["/proc/sys/kernel/hostname", "/etc/hostname"]
        .into_iter()
        .filter_map(|path| fs::read_to_string(path).ok())
        .map(|name| name.trim().to_owned())
        .find(|name| valid_alias(name))
        .unwrap_or_else(|| "CrowbarOS".into())
}

pub fn default_download_dir() -> String {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .and_then(|home| home.join("Downloads").into_os_string().into_string().ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::transfer::TrustedPeer;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn defaults_are_off_and_writes_are_private_and_atomic() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("crowbaros").join(CONFIG_FILE);
        let store = ConfigStore::new(&path);
        let mut settings = store.load().unwrap();
        assert!(!settings.discoverable);
        assert_eq!(settings.schema, 1);
        assert!(valid_alias(&settings.alias));
        assert!(settings.download_dir.ends_with("/Downloads"));
        assert!(settings.trusted_peers.is_empty());
        store.save(&settings).unwrap();
        let before = File::open(&path).unwrap();
        settings.alias = "Desk".into();
        store.save(&settings).unwrap();
        assert_eq!(store.load().unwrap(), settings);
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(
            fs::metadata(path.parent().unwrap()).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            serde_json::from_reader::<_, TransferConfig>(before).unwrap().alias,
            default_alias()
        );
    }

    #[test]
    fn invalid_files_and_edits_cannot_silently_reset_trust_or_enable_discovery() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);
        let store = ConfigStore::new(&path);
        let settings = store.load().unwrap();
        for schema in [0, 2] {
            fs::write(
                &path,
                serde_json::to_vec(&TransferConfig {
                    schema,
                    ..settings.clone()
                })
                .unwrap(),
            )
            .unwrap();
            assert!(matches!(store.load(), Err(ConfigError::Invalid(_))));
        }
        fs::write(&path, vec![b' '; MAX_CONFIG as usize + 1]).unwrap();
        assert!(store.load().is_err());
        store.save(&settings).unwrap();
        let before = fs::read(&path).unwrap();
        for pair in [["bad".into(), "a".repeat(64)], ["a".repeat(64), "A".repeat(64)]] {
            assert!(
                store
                    .update(|config| {
                        config.discoverable = true;
                        config.trusted_peers.extend(pair.map(|fingerprint| TrustedPeer {
                            fingerprint,
                            ..TrustedPeer::default()
                        }));
                        Ok(())
                    })
                    .is_err()
            );
            assert_eq!(fs::read(&path).unwrap(), before);
        }
        fs::remove_file(&path).unwrap();
        symlink(dir.path().join("elsewhere"), &path).unwrap();
        assert!(store.load().is_err());
        assert!(store.save(&settings).is_err());
    }

    #[test]
    fn independent_stores_merge_concurrent_edits_under_one_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);
        std::thread::scope(|scope| {
            for i in 0..8 {
                let store = ConfigStore::new(&path);
                scope.spawn(move || {
                    store
                        .update(|config| {
                            config.trusted_peers.push(TrustedPeer {
                                fingerprint: format!("{i:064x}"),
                                ..TrustedPeer::default()
                            });
                            Ok(())
                        })
                        .unwrap();
                });
            }
        });
        assert_eq!(ConfigStore::new(path).load().unwrap().trusted_peers.len(), 8);
    }
}
