// SPDX-License-Identifier: MIT
//! Murmuration idle-art preferences.

mod edition;

use crate::error::ActionError;
use crate::settings_store::{self, StoreSpec};
pub use edition::{EDITION, PACK, PLAYER, installed, verify_pair};

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const PLAYER_PATH: &str = "/usr/local/lib/murmuration/fjord";
pub const IDLE_ART_FILE_NAME: &str = "idle.json";
const CONFIG_DIR: &str = ".config/murmuration";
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
    #[serde(default = "on")]
    pub enabled: bool,
    #[serde(default = "on")]
    pub wake_on_mouse: bool,
    pub profile: Profile,
    pub fixed: bool,
    pub gentle: bool,
    pub dim: bool,
    pub natural: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdleArtSetArgs {
    pub wake_on_mouse: Option<bool>,
    pub profile: Option<Profile>,
    pub fixed: Option<bool>,
    pub gentle: Option<bool>,
    pub dim: Option<bool>,
    pub natural: Option<bool>,
}

impl IdleArtSetArgs {
    pub fn is_empty(&self) -> bool {
        self.wake_on_mouse.is_none() && !self.changes_playback()
    }

    fn changes_playback(&self) -> bool {
        self.profile.is_some()
            || self.fixed.is_some()
            || self.gentle.is_some()
            || self.dim.is_some()
            || self.natural.is_some()
    }

    pub fn validate(&self) -> Result<(), ActionError> {
        if self.is_empty() {
            return Err(ActionError::invalid_input(
                "Choose at least one of profile, fixed, gentle, dim, natural or wake_on_mouse.",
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
    pub installed: bool,
    #[serde(flatten)]
    pub settings: IdleArtSettings,
}

const fn schema_version() -> u32 {
    IDLE_ART_SCHEMA_VERSION
}

const fn on() -> bool {
    true
}

impl Default for IdleArtSettings {
    fn default() -> Self {
        Self {
            schema_version: IDLE_ART_SCHEMA_VERSION,
            enabled: true,
            wake_on_mouse: true,
            profile: Profile::Automatic,
            fixed: false,
            gentle: false,
            dim: false,
            natural: false,
        }
    }
}

impl IdleArtSettings {
    pub fn manual() -> Self {
        Self {
            enabled: false,
            ..Self::default()
        }
    }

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
        Ok(Self::in_dir(settings_store::home_settings(CONFIG_DIR)?))
    }

    pub fn in_home(home: &Path) -> Self {
        Self::in_dir(home.join(CONFIG_DIR))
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
    check_path(paths.config_dir())?;
    settings_store::load_bounded_json(
        &IDLE_ART_SPEC,
        &paths.idle_path(),
        |settings: &IdleArtSettings| settings.schema_version,
        IdleArtSettings::validate,
    )
}

fn check_path(path: &Path) -> Result<(), ActionError> {
    crowbar_fs::refuse_symlink_ancestors(path).map_err(|error| ActionError::io(error.to_string()))
}

fn lock(paths: &IdleArtPaths) -> Result<fs::File, ActionError> {
    check_path(&paths.lock_path())?;
    settings_store::open_and_acquire_lock(&IDLE_ART_SPEC, paths.config_dir(), &paths.lock_path())
}

fn state(settings: IdleArtSettings) -> IdleArtState {
    IdleArtState {
        installed: installed(),
        settings,
    }
}

pub fn get(paths: &IdleArtPaths) -> Result<IdleArtState, ActionError> {
    Ok(state(load_saved(paths)?.unwrap_or_else(IdleArtSettings::manual)))
}

pub fn set_with(paths: &IdleArtPaths, args: &IdleArtSetArgs) -> Result<IdleArtState, ActionError> {
    args.validate()?;
    let guard = lock(paths)?;
    let current = load_saved(paths)?.unwrap_or_else(IdleArtSettings::manual);
    let settings = IdleArtSettings {
        schema_version: IDLE_ART_SCHEMA_VERSION,
        enabled: current.enabled || args.changes_playback(),
        wake_on_mouse: args.wake_on_mouse.unwrap_or(current.wake_on_mouse),
        profile: args.profile.unwrap_or(current.profile),
        fixed: args.fixed.unwrap_or(current.fixed),
        gentle: args.gentle.unwrap_or(current.gentle),
        dim: args.dim.unwrap_or(current.dim),
        natural: args.natural.unwrap_or(current.natural),
    };
    commit(paths, &settings)?;
    drop(guard);
    Ok(state(settings))
}

pub fn save_if_unchanged(
    paths: &IdleArtPaths,
    expected: &IdleArtState,
    next: &IdleArtSettings,
) -> Result<IdleArtState, ActionError> {
    let guard = lock(paths)?;
    if load_saved(paths)?.unwrap_or_else(IdleArtSettings::manual) != expected.settings {
        return Err(ActionError::conflict(
            "Idle art settings changed. Review the latest choices and try again.",
        ));
    }
    commit(paths, next)?;
    drop(guard);
    Ok(state(next.clone()))
}

pub fn set(paths: &IdleArtPaths, settings: &IdleArtSettings) -> Result<IdleArtSettings, ActionError> {
    let _guard = lock(paths)?;
    commit(paths, settings)?;
    Ok(settings.clone())
}

fn commit(paths: &IdleArtPaths, settings: &IdleArtSettings) -> Result<(), ActionError> {
    settings.validate()?;
    if settings == &IdleArtSettings::manual() {
        return remove(paths);
    }
    settings_store::commit_staged_json(
        &IDLE_ART_SPEC,
        paths.config_dir(),
        &paths.idle_path(),
        settings,
        || Ok(()),
        |_, error| ActionError::io(format!("Could not save idle art settings: {error}")),
    )
}

pub fn disable(paths: &IdleArtPaths) -> Result<(), ActionError> {
    let _guard = lock(paths)?;
    match load_saved(paths) {
        Ok(Some(mut settings)) => {
            settings.enabled = false;
            commit(paths, &settings)
        }
        Ok(None) => Ok(()),
        Err(error) if error.kind == crate::error::ErrorKind::CorruptState => remove(paths),
        Err(error) => Err(error),
    }
}

fn remove(paths: &IdleArtPaths) -> Result<(), ActionError> {
    match fs::remove_file(paths.idle_path()) {
        Ok(()) => {
            let _ = crowbar_fs::sync_parent_dir(&paths.idle_path());
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(ActionError::io(format!("Could not disable idle art: {error}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::time::{Duration, Instant};
    use tempfile::tempdir;

    #[test]
    fn settings_are_atomic_bounded_and_missing_means_disabled() {
        let root = tempdir().unwrap();
        let paths = IdleArtPaths::in_home(root.path());
        assert_eq!(load_saved(&paths).unwrap(), None);
        set(&paths, &IdleArtSettings::default()).unwrap();
        disable(&paths).unwrap();
        assert!(!paths.idle_path().exists());
        let expected = IdleArtSettings {
            profile: Profile::Eco,
            fixed: true,
            dim: true,
            ..Default::default()
        };
        assert_eq!(set(&paths, &expected).unwrap(), expected);
        assert_eq!(load_saved(&paths).unwrap(), Some(expected.clone()));
        disable(&paths).unwrap();
        assert_eq!(
            load_saved(&paths).unwrap(),
            Some(IdleArtSettings {
                enabled: false,
                ..expected
            })
        );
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
        assert!(!get(&paths).unwrap().settings.enabled);
    }

    #[test]
    fn independent_writers_merge_their_choices_under_the_save_lock() {
        let root = tempdir().unwrap();
        let paths = IdleArtPaths::in_home(root.path());
        let edits = [
            IdleArtSetArgs {
                profile: Some(Profile::Eco),
                ..Default::default()
            },
            IdleArtSetArgs {
                fixed: Some(true),
                ..Default::default()
            },
            IdleArtSetArgs {
                dim: Some(true),
                ..Default::default()
            },
            IdleArtSetArgs {
                gentle: Some(true),
                ..Default::default()
            },
            IdleArtSetArgs {
                natural: Some(true),
                ..Default::default()
            },
            IdleArtSetArgs {
                wake_on_mouse: Some(false),
                ..Default::default()
            },
        ];
        let start = std::sync::Barrier::new(edits.len());
        std::thread::scope(|scope| {
            for edit in &edits {
                scope.spawn(|| {
                    start.wait();
                    let deadline = Instant::now() + Duration::from_secs(30);
                    while let Err(error) = set_with(&paths, edit) {
                        assert_eq!(error.kind, crate::error::ErrorKind::Conflict, "{error}");
                        assert!(Instant::now() < deadline, "the choice was never saved: {error}");
                    }
                });
            }
        });
        let merged = load_saved(&paths).unwrap().unwrap();
        assert_eq!(merged.profile, Profile::Eco);
        assert!(merged.fixed && merged.dim && merged.gentle && merged.natural);
        assert!(merged.enabled && !merged.wake_on_mouse);
    }

    #[test]
    fn a_stale_edit_cannot_overwrite_a_new_choice_or_restore_a_disabled_visit() {
        let root = tempdir().unwrap();
        let paths = IdleArtPaths::in_home(root.path());
        let off = get(&paths).unwrap();
        let enabled = save_if_unchanged(&paths, &off, &IdleArtSettings::default()).unwrap();
        let external = set_with(
            &paths,
            &IdleArtSetArgs {
                dim: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        for stale in [&off, &enabled] {
            for next in [&off.settings, &enabled.settings] {
                assert!(save_if_unchanged(&paths, stale, next).is_err());
                assert_eq!(get(&paths).unwrap(), external);
            }
        }
        assert_eq!(save_if_unchanged(&paths, &external, &off.settings).unwrap(), off);
        assert!(save_if_unchanged(&paths, &external, &external.settings).is_err());
        assert_eq!(get(&paths).unwrap(), off);
    }

    #[test]
    fn preference_reads_writes_and_removal_reject_a_linked_config_root() {
        let home = tempdir().unwrap();
        let other = tempdir().unwrap();
        symlink(other.path(), home.path().join(".config")).unwrap();
        let paths = IdleArtPaths::in_home(home.path());
        assert!(get(&paths).is_err());
        assert!(set(&paths, &IdleArtSettings::default()).is_err());
        assert!(disable(&paths).is_err());
        assert!(other.path().read_dir().unwrap().next().is_none());
    }

    #[test]
    fn the_limit_in_the_diagnostic_matches_the_limit_on_disk() {
        let root = tempdir().unwrap();
        let paths = IdleArtPaths::in_home(root.path());
        fs::create_dir_all(paths.config_dir()).unwrap();
        fs::write(paths.idle_path(), vec![b' '; 1025]).unwrap();
        assert!(get(&paths).unwrap_err().message.contains("1 KiB"));
    }
}
