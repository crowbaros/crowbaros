// SPDX-License-Identifier: MIT
//! Reads `~/.config/crowbaros/drawer.json`, where the Agent's surface shows.
//! Base's launcher service alone writes it, for the shell and for Lever
//! Settings.

use crowbar_fs::{config, read};
pub(crate) use crowbar_protocol::lever::DrawerPlace;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub(crate) const WIDTH_PRESETS: &[(&str, Option<f64>)] = &[
    ("Default (33%)", None),
    ("Narrow (28%)", Some(0.28)),
    ("Medium (38%)", Some(0.38)),
    ("Wide (48%)", Some(0.48)),
];

pub(crate) fn preset_matches(place: DrawerPlace, preset: Option<f64>) -> bool {
    match (place.fraction, preset) {
        (None, None) => true,
        (Some(a), Some(b)) => (a - b).abs() < 0.015,
        _ => false,
    }
}

/// Where Lever Settings reads the drawer's place: the file Base's launcher
/// service writes (`$HOME/.config/crowbaros/drawer.json`), even when
/// `XDG_CONFIG_HOME` is overridden.
pub(crate) fn default_drawer_path() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        return Some(config::person_config_dir(Path::new(&home)).join(DrawerPlace::FILE_NAME));
    }
    config::crowbar_config_path(DrawerPlace::FILE_NAME).ok()
}

pub(crate) fn read_drawer_place_at(path: &Path) -> DrawerPlace {
    let Ok(bytes) = read::read_regular_bounded(path, DrawerPlace::MAX_FILE_BYTES) else {
        return DrawerPlace::default();
    };
    DrawerPlace::from_slice_lenient(&bytes).unwrap_or_default()
}

pub(crate) fn file_fingerprint(path: &Path) -> Option<(Option<SystemTime>, u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok(), meta.len(), meta.ino()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("crowbar-lever-settings-drawer-{}-{name}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        dir.join(DrawerPlace::FILE_NAME)
    }

    #[test]
    fn a_place_is_read_the_same_as_the_launcher_writes_it_and_as_lever_settings_once_wrote_it() {
        let path = temp_path("both-forms");
        for (file, place) in [
            (
                r#"{"fraction":null,"popped":false}"#,
                DrawerPlace {
                    fraction: None,
                    popped: false,
                },
            ),
            (
                r#"{"popped":false}"#,
                DrawerPlace {
                    fraction: None,
                    popped: false,
                },
            ),
            (
                r#"{"fraction":null,"popped":true}"#,
                DrawerPlace {
                    fraction: None,
                    popped: true,
                },
            ),
            (
                r#"{"popped":true}"#,
                DrawerPlace {
                    fraction: None,
                    popped: true,
                },
            ),
            (
                r#"{"fraction":0.38,"popped":true}"#,
                DrawerPlace {
                    fraction: Some(0.38),
                    popped: true,
                },
            ),
            (
                r#"{"fraction":1.0,"popped":false}"#,
                DrawerPlace {
                    fraction: Some(1.0),
                    popped: false,
                },
            ),
        ] {
            std::fs::write(&path, file).unwrap();
            assert_eq!(read_drawer_place_at(&path), place, "{file}");
        }
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn missing_or_corrupt_drawer_file_returns_default() {
        let path = temp_path("missing");
        let _ = std::fs::remove_file(&path);
        assert_eq!(read_drawer_place_at(&path), DrawerPlace::default());

        std::fs::write(&path, b"{not json").unwrap();
        assert_eq!(read_drawer_place_at(&path), DrawerPlace::default());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
