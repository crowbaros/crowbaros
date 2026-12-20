// SPDX-License-Identifier: MIT
//! Murmuration idle-art preferences.

use crate::error::ActionError;
use crate::settings_store::{self, StoreSpec};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const IDLE_ART_FILE_NAME: &str = "idle.json";
pub const IDLE_ART_SCHEMA_VERSION: u32 = 1;

const IDLE_ART_SPEC: StoreSpec = StoreSpec {
    title: "Idle art settings",
    noun: "idle art settings",
    temp_prefix: "murmuration-idle",
    max_bytes: 1024,
    expected_schema: IDLE_ART_SCHEMA_VERSION,
    write_denied_hint: None,
    save_failed_hint: None,
    lock_conflict_msg: "Another idle art settings save is in progress. Try again.",
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Profile {
    #[default]
    Automatic,
    Eco,
    Balanced,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdleArtSettings {
    #[serde(default = "schema_version")]
    pub schema_version: u32,
    pub profile: Profile,
    pub fixed: bool,
    pub gentle: bool,
    pub dim: bool,
    pub natural: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdleArtSetArgs {
    pub profile: Option<Profile>,
    pub fixed: Option<bool>,
    pub gentle: Option<bool>,
    pub dim: Option<bool>,
    pub natural: Option<bool>,
}

impl IdleArtSetArgs {
    pub fn is_empty(&self) -> bool {
        self.profile.is_none()
            && self.fixed.is_none()
            && self.gentle.is_none()
            && self.dim.is_none()
            && self.natural.is_none()
    }

    pub fn validate(&self) -> Result<(), ActionError> {
        if self.is_empty() {
            return Err(ActionError::invalid_input(
                "Provide at least one setting to change: profile, fixed, gentle, dim or natural.",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdleArtGetArgs {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdleArtDisableArgs {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdleArtState {
    pub enabled: bool,
    #[serde(flatten)]
    pub settings: IdleArtSettings,
}

const fn schema_version() -> u32 {
    IDLE_ART_SCHEMA_VERSION
}

impl Default for IdleArtSettings {
    fn default() -> Self {
        Self {
            schema_version: IDLE_ART_SCHEMA_VERSION,
            profile: Profile::Automatic,
            fixed: false,
            gentle: false,
            dim: false,
            natural: false,
        }
    }
}

impl IdleArtSettings {
    pub fn validate(&self) -> Result<(), ActionError> {
        if self.schema_version != IDLE_ART_SCHEMA_VERSION {
            return Err(ActionError::invalid_input(format!(
                "Idle art settings use schema {}; this version supports schema {}.",
                self.schema_version, IDLE_ART_SCHEMA_VERSION
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdleArtPaths {
    config_dir: PathBuf,
}

impl IdleArtPaths {
    pub fn for_user() -> Result<Self, ActionError> {
        let home = std::env::var_os("HOME")
            .filter(|value| Path::new(value).is_absolute())
            .ok_or_else(|| ActionError::unavailable("Cannot find your home directory."))?;
        Ok(Self::in_home(Path::new(&home)))
    }

    pub fn in_home(home: &Path) -> Self {
        Self {
            config_dir: home.join(".config/murmuration"),
        }
    }

    pub fn in_dir(config_dir: PathBuf) -> Self {
        Self { config_dir }
    }

    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    pub fn idle_path(&self) -> PathBuf {
        self.config_dir.join(IDLE_ART_FILE_NAME)
    }

    pub fn lock_path(&self) -> PathBuf {
        self.config_dir.join("idle.lock")
    }
}

pub fn load_saved(paths: &IdleArtPaths) -> Result<Option<IdleArtSettings>, ActionError> {
    settings_store::load_bounded_json(
        &IDLE_ART_SPEC,
        &paths.idle_path(),
        |settings: &IdleArtSettings| settings.schema_version,
        IdleArtSettings::validate,
    )
}

pub fn get(paths: &IdleArtPaths) -> Result<IdleArtState, ActionError> {
    let settings = load_saved(paths)?.unwrap_or_default();
    Ok(IdleArtState {
        enabled: paths.idle_path().symlink_metadata().is_ok(),
        settings,
    })
}

pub fn set_with(paths: &IdleArtPaths, args: &IdleArtSetArgs) -> Result<IdleArtState, ActionError> {
    args.validate()?;
    let current = load_saved(paths)?.unwrap_or_default();
    let settings = IdleArtSettings {
        schema_version: IDLE_ART_SCHEMA_VERSION,
        profile: args.profile.unwrap_or(current.profile),
        fixed: args.fixed.unwrap_or(current.fixed),
        gentle: args.gentle.unwrap_or(current.gentle),
        dim: args.dim.unwrap_or(current.dim),
        natural: args.natural.unwrap_or(current.natural),
    };
    Ok(IdleArtState {
        settings: set(paths, &settings)?,
        enabled: true,
    })
}

pub fn set(paths: &IdleArtPaths, settings: &IdleArtSettings) -> Result<IdleArtSettings, ActionError> {
    settings.validate()?;
    let _lock = settings_store::open_and_acquire_lock(&IDLE_ART_SPEC, paths.config_dir(), &paths.lock_path())?;
    settings_store::commit_staged_json(
        &IDLE_ART_SPEC,
        paths.config_dir(),
        &paths.idle_path(),
        settings,
        || Ok(()),
        |_, error| ActionError::io(format!("Could not save idle art settings: {error}")),
    )?;
    Ok(settings.clone())
}

pub fn disable(paths: &IdleArtPaths) -> Result<(), ActionError> {
    let _lock = settings_store::open_and_acquire_lock(&IDLE_ART_SPEC, paths.config_dir(), &paths.lock_path())?;
    match fs::remove_file(paths.idle_path()) {
        Ok(()) => {
            let _ = crowbar_fs::sync_parent_dir(&paths.idle_path());
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(ActionError::io(format!("Could not disable idle art: {error}"))),
    }
}

pub fn installed() -> bool {
    Path::new("/usr/local/lib/murmuration/pair.sha256")
        .symlink_metadata()
        .is_ok_and(|meta| meta.is_file() && !meta.file_type().is_symlink())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use tempfile::tempdir;

    #[test]
    fn settings_are_atomic_bounded_and_missing_means_disabled() {
        let root = tempdir().unwrap();
        let paths = IdleArtPaths::in_home(root.path());
        assert_eq!(load_saved(&paths).unwrap(), None);
        let expected = IdleArtSettings {
            profile: Profile::Eco,
            fixed: true,
            dim: true,
            ..Default::default()
        };
        assert_eq!(set(&paths, &expected).unwrap(), expected);
        assert_eq!(load_saved(&paths).unwrap(), Some(expected.clone()));
        disable(&paths).unwrap();
        assert_eq!(load_saved(&paths).unwrap(), None);
    }

    #[test]
    fn linked_or_unknown_settings_are_rejected_without_following_the_link() {
        let root = tempdir().unwrap();
        let paths = IdleArtPaths::in_home(root.path());
        fs::create_dir_all(paths.config_dir()).unwrap();
        let outside = root.path().join("outside.json");
        fs::write(&outside, "{}").unwrap();
        symlink(&outside, paths.idle_path()).unwrap();
        assert!(load_saved(&paths).is_err());
    }

    #[test]
    fn action_set_keeps_unspecified_choices_and_get_reports_enabled() {
        let root = tempdir().unwrap();
        let paths = IdleArtPaths::in_home(root.path());
        let first = set_with(
            &paths,
            &IdleArtSetArgs {
                profile: Some(Profile::Eco),
                fixed: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(first.settings.profile, Profile::Eco);
        assert!(first.settings.fixed);
        let second = set_with(
            &paths,
            &IdleArtSetArgs {
                dim: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(second.settings.profile, Profile::Eco);
        assert!(second.settings.fixed && second.settings.dim);
        assert_eq!(get(&paths).unwrap(), second);
        disable(&paths).unwrap();
        assert!(!get(&paths).unwrap().enabled);
    }
}
