// SPDX-License-Identifier: MIT
//! Reads and writes `~/.config/crowbaros/drawer.json`, shared with the launcher
//! service and the shell's Agent surface.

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

/// Matches Base's launcher service (`$HOME/.config/crowbaros/drawer.json`) so
/// Lever Settings and the shell always read and write the same file even when
/// `XDG_CONFIG_HOME` is overridden.
pub(crate) fn default_drawer_path() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        return Some(
            PathBuf::from(home)
                .join(".config/crowbaros")
                .join(DrawerPlace::FILE_NAME),
        );
    }
    config::crowbar_config_path(DrawerPlace::FILE_NAME).ok()
}

pub(crate) fn read_drawer_place_at(path: &Path) -> DrawerPlace {
    let Ok(bytes) = read::read_regular_bounded(path, DrawerPlace::MAX_FILE_BYTES) else {
        return DrawerPlace::default();
    };
    DrawerPlace::from_slice_lenient(&bytes).unwrap_or_default()
}

pub(crate) fn write_drawer_place_at(path: &Path, place: DrawerPlace) -> Result<(), String> {
    place.validate()?;
    let body = serde_json::to_vec(&place).map_err(|e| format!("Could not encode drawer settings: {e}"))?;
    config::write_private_atomic(path, &body).map_err(|e| format!("Could not save drawer settings: {e}"))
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
    fn round_trips_drawer_place_atomically() {
        let path = temp_path("roundtrip");
        let place = DrawerPlace {
            fraction: Some(0.38),
            popped: true,
        };
        write_drawer_place_at(&path, place).expect("write");
        assert_eq!(read_drawer_place_at(&path), place);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn the_drawers_place_is_saved_as_these_bytes_with_no_width_left_out() {
        let path = temp_path("bytes");
        for (fraction, popped, bytes) in [
            (None, false, r#"{"popped":false}"#),
            (None, true, r#"{"popped":true}"#),
            (Some(0.05), false, r#"{"fraction":0.05,"popped":false}"#),
            (Some(0.38), true, r#"{"fraction":0.38,"popped":true}"#),
            (Some(1.0), true, r#"{"fraction":1.0,"popped":true}"#),
        ] {
            write_drawer_place_at(&path, DrawerPlace { fraction, popped }).expect("write");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), bytes);
        }
        assert_eq!(
            write_drawer_place_at(
                &path,
                DrawerPlace {
                    fraction: Some(0.0),
                    popped: true
                }
            ),
            Err("drawer width fraction must be between 0.05 and 1".to_string())
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            r#"{"fraction":1.0,"popped":true}"#
        );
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
