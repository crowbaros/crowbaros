// SPDX-License-Identifier: MIT
//! Shared bounded load, flock, atomic stage, live apply, and rollback helpers for
//! persisted user settings (`appearance`, `input`, `power`, and `software` args).

use crate::error::ActionError;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub(crate) struct StoreSpec {
    pub title: &'static str,
    pub noun: &'static str,
    pub temp_prefix: &'static str,
    pub max_bytes: u64,
    pub expected_schema: u32,
    pub write_denied_hint: Option<&'static str>,
    pub save_failed_hint: Option<&'static str>,
    pub lock_conflict_msg: &'static str,
}

pub(crate) fn deserialize_some<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    T::deserialize(deserializer).map(Some)
}

pub(crate) fn user_crowbar_config_dir() -> Result<PathBuf, ActionError> {
    crowbar_fs::crowbar_config_dir()
        .map_err(|_| ActionError::unavailable("Cannot find your configuration directory."))
        .and_then(visible)
}

/// `~/.config/crowbaros`, whatever `XDG_CONFIG_HOME` a terminal sets: for a
/// setting that a service of Base's reads too, which a terminal's environment
/// never reaches.
pub(crate) fn home_crowbar_config_dir() -> Result<PathBuf, ActionError> {
    home_settings(crowbar_fs::PERSON_CONFIG_DIR)
}

/// The person's settings at `place` below their home.
pub(crate) fn home_settings(place: &str) -> Result<PathBuf, ActionError> {
    std::env::var_os("HOME")
        .filter(|home| Path::new(home).is_absolute())
        .map(|home| Path::new(&home).join(place))
        .ok_or_else(|| ActionError::unavailable("Cannot find your home directory."))
        .and_then(visible)
}

/// `settings`, a file or folder of the person's settings, or
/// [`ActionError::settings_hidden`] where a sandbox hides it from this process.
/// Take every such path through here before it is read or written, so that
/// hidden settings never pass for a new account's.
pub fn visible(settings: PathBuf) -> Result<PathBuf, ActionError> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if crowbar_fs::is_covered(&settings, home.as_deref()) {
        Err(ActionError::settings_hidden())
    } else {
        Ok(settings)
    }
}

pub(crate) fn write_error(spec: &StoreSpec, config_dir: &Path, error: std::io::Error) -> ActionError {
    let folder = config_dir.display();
    if error.kind() == std::io::ErrorKind::PermissionDenied {
        let mut msg = format!("Cannot write {} in {folder}", spec.noun);
        if let Some(hint) = spec.write_denied_hint {
            msg.push_str(". ");
            msg.push_str(hint);
        } else {
            let _ = write!(msg, ": {error}");
        }
        ActionError::permission_denied(msg)
    } else {
        let mut msg = format!("Cannot save {} in {folder}: {error}", spec.noun);
        if let Some(hint) = spec.save_failed_hint {
            msg.push_str(". ");
            msg.push_str(hint);
        }
        ActionError::io(msg)
    }
}

pub(crate) fn open_and_acquire_lock(
    spec: &StoreSpec,
    config_dir: &Path,
    lock_path: &Path,
) -> Result<File, ActionError> {
    crowbar_fs::ensure_dir(config_dir, 0o700).map_err(|e| write_error(spec, config_dir, e))?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(lock_path)
        .map_err(|e| write_error(spec, config_dir, e))?;
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(_) => return Err(ActionError::conflict(spec.lock_conflict_msg)),
        }
    }
}

pub(crate) fn load_bounded_json<T: DeserializeOwned>(
    spec: &StoreSpec,
    path: &Path,
    schema_version: impl Fn(&T) -> u32,
    validate: impl FnOnce(&T) -> Result<(), ActionError>,
) -> Result<Option<T>, ActionError> {
    let bytes = match crowbar_fs::read_regular_bounded(path, spec.max_bytes) {
        Ok(bytes) => bytes,
        Err(crowbar_fs::ReadError::NotFound(_)) => return Ok(None),
        Err(crowbar_fs::ReadError::TooLarge { .. }) => {
            return Err(ActionError::corrupt_state(format!(
                "{} exceed the {} KiB limit; file left unchanged.",
                spec.title,
                spec.max_bytes / 1024
            )));
        }
        Err(crowbar_fs::ReadError::Io(source)) if source.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err(ActionError::permission_denied(format!(
                "Cannot read {}: {source}",
                spec.noun
            )));
        }
        Err(e) => return Err(ActionError::io(format!("Cannot read {}: {e}", spec.noun))),
    };
    let parsed: T = serde_json::from_slice(&bytes)
        .map_err(|e| ActionError::corrupt_state(format!("{} are invalid; file left unchanged: {e}", spec.title)))?;
    let found_schema = schema_version(&parsed);
    if found_schema != spec.expected_schema {
        return Err(ActionError::corrupt_state(format!(
            "{} use schema {found_schema}. This version supports schema {}; file left unchanged.",
            spec.title, spec.expected_schema
        )));
    }
    validate(&parsed).map_err(|e| {
        ActionError::corrupt_state(format!(
            "{} contain an out-of-range value; file left unchanged: {}",
            spec.title, e.message
        ))
    })?;
    Ok(Some(parsed))
}

pub(crate) fn commit_staged_json<T: Serialize, R>(
    spec: &StoreSpec,
    config_dir: &Path,
    target_path: &Path,
    value: &T,
    apply_live: impl FnOnce() -> Result<R, ActionError>,
    on_rename_error: impl FnOnce(R, std::io::Error) -> ActionError,
) -> Result<R, ActionError> {
    let (temp, mut file) = crowbar_fs::create_private_temp(config_dir, spec.temp_prefix, 0o600)
        .map_err(|e| write_error(spec, config_dir, e))?;
    let res = (|| -> Result<R, ActionError> {
        let bytes = serde_json::to_vec_pretty(value).map_err(|e| ActionError::internal(e.to_string()))?;
        if bytes.len() as u64 >= spec.max_bytes {
            return Err(ActionError::invalid_input(format!(
                "{} exceed the file size limit.",
                spec.title
            )));
        }
        file.write_all(&bytes)
            .and_then(|()| file.write_all(b"\n"))
            .and_then(|()| file.sync_all())
            .map_err(|e| write_error(spec, config_dir, e))?;
        drop(file);

        let live = apply_live()?;
        if let Err(err) = fs::rename(&temp, target_path) {
            return Err(on_rename_error(live, err));
        }
        let _ = crowbar_fs::sync_parent_dir(target_path);
        Ok(live)
    })();
    let _ = fs::remove_file(temp);
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct Dummy {
        schema_version: u32,
        value: i32,
    }

    const TEST_SPEC: StoreSpec = StoreSpec {
        title: "Dummy settings",
        noun: "dummy settings",
        temp_prefix: "dummy",
        max_bytes: 128,
        expected_schema: 1,
        write_denied_hint: None,
        save_failed_hint: None,
        lock_conflict_msg: "Another dummy save is in progress.",
    };

    fn temp_dir(label: &str) -> PathBuf {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("cb-settings-store-{label}-{}-{stamp}-{id}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn load_bounded_json_checks_missing_size_schema_and_validation() {
        let dir = temp_dir("load");
        let path = dir.join("dummy.json");
        assert_eq!(
            load_bounded_json::<Dummy>(&TEST_SPEC, &path, |d| d.schema_version, |_| Ok(())).unwrap(),
            None
        );

        fs::write(&path, vec![b'a'; 200]).unwrap();
        let err = load_bounded_json::<Dummy>(&TEST_SPEC, &path, |d| d.schema_version, |_| Ok(())).unwrap_err();
        assert_eq!(err.kind, ErrorKind::CorruptState);

        fs::write(&path, br#"{"schema_version":2,"value":1}"#).unwrap();
        let err = load_bounded_json::<Dummy>(&TEST_SPEC, &path, |d| d.schema_version, |_| Ok(())).unwrap_err();
        assert_eq!(err.kind, ErrorKind::CorruptState);

        fs::write(&path, br#"{"schema_version":1,"value":9}"#).unwrap();
        let err = load_bounded_json::<Dummy>(
            &TEST_SPEC,
            &path,
            |d| d.schema_version,
            |_| Err(ActionError::invalid_input("too high")),
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::CorruptState);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_size_limit_includes_the_trailing_newline_and_runs_before_live_apply() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("dummy.json");
        let save = |size| {
            commit_staged_json(
                &TEST_SPEC,
                dir.path(),
                &target,
                &"x".repeat(size),
                || Ok(()),
                |_, _| panic!("unexpected rename failure"),
            )
        };
        save(125).unwrap();
        let full = fs::read(&target).unwrap();
        assert_eq!(full.len() as u64, TEST_SPEC.max_bytes);
        assert_eq!(save(126).unwrap_err().kind, ErrorKind::InvalidInput);
        assert_eq!(fs::read(&target).unwrap(), full);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn commit_staged_json_cleans_temp_and_invokes_rename_rollback() {
        let dir = temp_dir("commit");
        let target = dir.join("dummy.json");
        fs::create_dir(&target).unwrap();

        let err = commit_staged_json(
            &TEST_SPEC,
            &dir,
            &target,
            &Dummy {
                schema_version: 1,
                value: 7,
            },
            || Ok("live"),
            |live, e| ActionError::io(format!("rolled back {live}: {e}")),
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::IoError);
        assert!(err.message.starts_with("rolled back live:"));

        let entries: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["dummy.json"]);
        let _ = fs::remove_dir_all(&dir);
    }
}
