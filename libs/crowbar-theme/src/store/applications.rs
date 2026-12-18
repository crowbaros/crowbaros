// SPDX-License-Identifier: MIT

mod terminal;

use super::{AppearanceLock, MAX_JSON_BYTES, SavedAppearance, ThemeStore};
use crate::applications::{AppChoice, Application};
use crate::generators::{render_gtk_css, render_gtk_settings};
use crowbar_fs::{ReadError, WriteOptions};
use serde::{Deserialize, Serialize};
use std::{
    fs::Permissions,
    io::{self, Read, Write},
    path::Path,
};
use terminal::Terminal;

const OPTIONS: WriteOptions = WriteOptions::private().with_refuse_symlink_ancestors(true);

/// Whether one application received its part of a committed revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileStatus {
    Unchanged,
    Written,
    NotConfigured,
    OptedOut,
    Personal,
    Failed,
}

/// What a saved palette can change in the program's current configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppSupport {
    Live,
    NewWindow,
    Reload,
    NotConfigured,
    PersonalConfig,
    Unavailable,
}

impl AppSupport {
    pub fn description(self) -> &'static str {
        match self {
            Self::Live => {
                "Editor updates live. Leave unchanged is unavailable because Editor has no separate color settings."
            }
            Self::NewWindow => "Open a new Foot window to see the colors.",
            Self::Reload => "Ghostty can reload its palette. Restart it if the reload fails.",
            Self::NotConfigured => {
                "Ghostty isn’t configured. Include the CrowbarOS palette in Ghostty to use these colors."
            }
            Self::PersonalConfig => {
                "Personal configuration detected. CrowbarOS will keep this choice but leave the files untouched."
            }
            Self::Unavailable => "The app’s configuration is unavailable. Check its files and try again.",
        }
    }

    pub fn inspect(store: &ThemeStore, saved: &SavedAppearance, app: Application) -> Self {
        match app {
            Application::Editor => AppSupport::Live,
            Application::Foot => Terminal::foot(store).support(saved),
            Application::Ghostty => Terminal::ghostty(store).support(saved),
        }
    }
}

/// Outcomes of the independent application writes under the appearance lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppFiles {
    pub revision: u64,
    pub foot: FileStatus,
    pub ghostty: FileStatus,
    pub gtk3: FileStatus,
    pub gtk4: FileStatus,
}

impl AppFiles {
    pub fn check_writes(self) -> Result<(), String> {
        let failed = [
            ("Foot", self.foot),
            ("Ghostty", self.ghostty),
            ("GTK 3", self.gtk3),
            ("GTK 4", self.gtk4),
        ]
        .into_iter()
        .filter_map(|(name, status)| (status == FileStatus::Failed).then_some(name))
        .collect::<Vec<_>>();
        if failed.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "Appearance saved. Could not update {}. Run crowbar appearance sync to retry.",
                failed.join(", ")
            ))
        }
    }
}

impl AppearanceLock {
    /// Project only the current committed choice. A retry never publishes a revision.
    pub fn project_app_files(&self) -> AppFiles {
        self.project(None)
    }

    /// Limit an app-only save to the programs the person edited.
    pub fn project_app_changes(&self) -> AppFiles {
        self.project(self.current().changed_apps_only())
    }

    fn project(&self, apps: Option<&crate::applications::AppChoices>) -> AppFiles {
        let revision = self.current().revision();
        if !self.is_committed() {
            let status = if revision == 0 {
                FileStatus::Unchanged
            } else {
                FileStatus::Failed
            };
            return AppFiles {
                revision,
                foot: status,
                ghostty: status,
                gtk3: status,
                gtk4: status,
            };
        }
        let saved = self.current();
        let catalog = std::cell::LazyCell::new(|| self.store.list_themes());
        let terminal = |app, target: Terminal<'_>| {
            if apps.is_some_and(|edits| !edits.contains_key(&app)) {
                return FileStatus::Unchanged;
            }
            let active = match saved.personalization().app(app) {
                AppChoice::FollowDesktop => saved.active_without_path(),
                AppChoice::LeaveUnchanged => return FileStatus::OptedOut,
                _ => {
                    let Some(active) = saved.app_theme(app, &catalog) else {
                        return FileStatus::OptedOut;
                    };
                    active
                }
            };
            target.project(saved, &active).unwrap_or(FileStatus::Failed)
        };
        let mut files = AppFiles {
            revision,
            foot: terminal(Application::Foot, Terminal::foot(&self.store)),
            ghostty: terminal(Application::Ghostty, Terminal::ghostty(&self.store)),
            gtk3: FileStatus::Unchanged,
            gtk4: FileStatus::Unchanged,
        };
        if apps.is_none() {
            let active = saved.active_without_path();
            let css = render_gtk_css(&active);
            files.gtk3 = gtk(
                self.store.xdg_config_dir(),
                "gtk-3.0",
                &css,
                Some(active.studio || active.appearance.is_dark()),
            )
            .unwrap_or(FileStatus::Failed);
            files.gtk4 = gtk(self.store.xdg_config_dir(), "gtk-4.0", &css, None).unwrap_or(FileStatus::Failed);
        }
        files
    }
}

fn read(path: &Path) -> Result<Option<Vec<u8>>, ReadError> {
    let parent = path.parent().ok_or(ReadError::NotRegularFile)?;
    crowbar_fs::refuse_symlink_ancestors(parent)?;
    let name = path.file_name().ok_or(ReadError::NotRegularFile)?;
    match crowbar_fs::open_regular_beneath_nofollow(parent, Path::new(name), Some(MAX_JSON_BYTES)) {
        Ok((file, _)) => {
            let mut bytes = Vec::new();
            file.take(MAX_JSON_BYTES + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_JSON_BYTES {
                return Err(ReadError::TooLarge {
                    max_bytes: MAX_JSON_BYTES,
                });
            }
            Ok(Some(bytes))
        }
        Err(ReadError::NotFound(_)) => Ok(None),
        Err(err) => Err(err),
    }
}

fn generated(path: &Path, contents: &str) -> io::Result<FileStatus> {
    if read(path).map_err(io::Error::other)?.as_deref() == Some(contents.as_bytes()) {
        return Ok(FileStatus::Unchanged);
    }
    crowbar_fs::write_atomic_preserving_mode(path, contents.as_bytes(), OPTIONS)?;
    Ok(FileStatus::Written)
}

fn stage(path: &Path, bytes: &[u8], mode: Option<Permissions>) -> io::Result<tempfile::NamedTempFile> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    crowbar_fs::refuse_symlink_ancestors(parent)?;
    crowbar_fs::ensure_dir(parent, OPTIONS.dir_mode)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    if let Some(mode) = mode {
        file.as_file().set_permissions(mode)?;
    }
    file.as_file().sync_all()?;
    Ok(file)
}

fn create(path: &Path, bytes: &[u8]) -> io::Result<()> {
    stage(path, bytes, None)?.persist_noclobber(path)?;
    crowbar_fs::sync_parent_dir(path)
}

fn entry(path: &Path, initial: &str, include: &str) -> io::Result<FileStatus> {
    match read(path) {
        Ok(None) => {
            create(path, initial.as_bytes())?;
            Ok(FileStatus::Written)
        }
        Ok(Some(bytes))
            if String::from_utf8_lossy(&bytes)
                .lines()
                .any(|line| line.trim() == include) =>
        {
            Ok(FileStatus::Unchanged)
        }
        _ if path.symlink_metadata().is_ok_and(|m| m.is_dir()) => Err(io::ErrorKind::IsADirectory.into()),
        _ => Ok(FileStatus::Personal),
    }
}

fn combined(outcomes: &[FileStatus]) -> FileStatus {
    if outcomes.contains(&FileStatus::Personal) {
        FileStatus::Personal
    } else if outcomes.contains(&FileStatus::Written) {
        FileStatus::Written
    } else {
        FileStatus::Unchanged
    }
}

fn gtk(xdg: &Path, version: &str, css: &str, dark: Option<bool>) -> io::Result<FileStatus> {
    let dir = xdg.join(version);
    let colors = generated(&dir.join("colors.css"), css)?;
    let include = "@import url(\"colors.css\");";
    let config = entry(&dir.join("gtk.css"), &format!("{include}\n"), include)?;
    let preference = match dark {
        Some(prefer_dark) => gtk_settings(&dir.join("settings.ini"), prefer_dark)?,
        None => FileStatus::Unchanged,
    };
    Ok(combined(&[colors, config, preference]))
}

fn gtk_settings(path: &Path, dark: bool) -> io::Result<FileStatus> {
    let existing = match read(path) {
        Ok(Some(bytes)) => match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(_) => return Ok(FileStatus::Personal),
        },
        Ok(None) => {
            create(path, render_gtk_settings("", dark).as_bytes())?;
            return Ok(FileStatus::Written);
        }
        Err(_) if path.symlink_metadata().is_ok_and(|m| m.is_dir()) => return Err(io::ErrorKind::IsADirectory.into()),
        Err(_) => return Ok(FileStatus::Personal),
    };
    let contents = render_gtk_settings(&existing, dark);
    if contents == existing {
        return Ok(FileStatus::Unchanged);
    }
    if contents.len() as u64 > MAX_JSON_BYTES {
        return Ok(FileStatus::Personal);
    }
    let metadata = path.symlink_metadata()?;
    if !metadata.is_file() {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    let file = stage(path, contents.as_bytes(), Some(metadata.permissions()))?;
    publish_settings(path, &existing, file)
}

fn publish_settings(path: &Path, existing: &str, file: tempfile::NamedTempFile) -> io::Result<FileStatus> {
    if path.symlink_metadata()?.permissions() != file.as_file().metadata()?.permissions()
        || read(path).map_err(io::Error::other)?.as_deref() != Some(existing.as_bytes())
    {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    file.persist(path)?;
    crowbar_fs::sync_parent_dir(path)?;
    Ok(FileStatus::Written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn gtk_preserves_an_edit_made_while_the_merged_file_is_staged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.ini");
        let original = "[Settings]\ngtk-font-name=Inter 11\n";
        let edited = "[Settings]\ngtk-font-name=Inter 15\n";
        fs::write(&path, original).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o640)).unwrap();
        let merged = render_gtk_settings(original, true);
        let staged = stage(&path, merged.as_bytes(), Some(path.metadata().unwrap().permissions())).unwrap();
        fs::write(&path, edited).unwrap();
        let outcome = publish_settings(&path, original, staged);
        assert_eq!(fs::read_to_string(&path).unwrap(), edited);
        assert_eq!(outcome.unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        assert_eq!(gtk_settings(&path, true).unwrap(), FileStatus::Written);
        assert_eq!(fs::read_to_string(&path).unwrap(), render_gtk_settings(edited, true));
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o640);
    }

    #[test]
    fn gtk_respects_a_tighter_mode_set_while_the_merge_was_staged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.ini");
        let original = "[Settings]\n";
        fs::write(&path, original).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o640)).unwrap();
        let merged = render_gtk_settings(original, true);
        let staged = stage(&path, merged.as_bytes(), Some(path.metadata().unwrap().permissions())).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
        let result = publish_settings(&path, original, staged);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn gtk_never_writes_a_file_too_large_for_the_next_retry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.ini");
        let original = format!("#{}\n", "x".repeat(MAX_JSON_BYTES as usize - 2));
        fs::write(&path, &original).unwrap();
        assert_eq!(gtk_settings(&path, true).unwrap(), FileStatus::Personal);
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn gtk_reports_a_directory_in_place_of_settings_as_a_write_failure() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            gtk_settings(dir.path(), false).unwrap_err().kind(),
            io::ErrorKind::IsADirectory
        );
    }
}
