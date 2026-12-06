// SPDX-License-Identifier: MIT
//! Reads and writes `~/.config/crowbaros/drawer.json`, shared with the launcher
//! service and the shell's Agent surface.

use crowbar_fs::{config, read};
use serde::{Deserialize, Serialize};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const DRAWER_FILE: &str = "drawer.json";
const MAX_DRAWER_BYTES: u64 = 64 * 1024;

pub const DEFAULT_FRACTION: f64 = 1.0 / 3.0;

pub const WIDTH_PRESETS: &[(&str, Option<f64>)] = &[
    ("Default (33%)", None),
    ("Narrow (28%)", Some(0.28)),
    ("Medium (38%)", Some(0.38)),
    ("Wide (48%)", Some(0.48)),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DrawerPlace {
    #[serde(default)]
    pub fraction: Option<f64>,
    #[serde(default)]
    pub popped: bool,
}

impl DrawerPlace {
    pub fn effective_fraction(&self) -> f64 {
        self.fraction
            .filter(|f| f.is_finite() && (0.05..=1.0).contains(f))
            .unwrap_or(DEFAULT_FRACTION)
    }

    pub fn width_percent(&self) -> u32 {
        (self.effective_fraction() * 100.0).round() as u32
    }

    pub fn preset_matches(&self, preset: Option<f64>) -> bool {
        match (self.fraction, preset) {
            (None, None) => true,
            (Some(a), Some(b)) => (a - b).abs() < 0.015,
            _ => false,
        }
    }
}

/// Matches Base's launcher service (`$HOME/.config/crowbaros/drawer.json`) so
/// Lever Settings and the shell always read and write the same file even when
/// `XDG_CONFIG_HOME` is overridden.
pub fn default_drawer_path() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        return Some(PathBuf::from(home).join(".config/crowbaros").join(DRAWER_FILE));
    }
    config::crowbar_config_path(DRAWER_FILE).ok()
}

pub fn read_drawer_place_at(path: &Path) -> DrawerPlace {
    let Ok(bytes) = read::read_regular_bounded(path, MAX_DRAWER_BYTES) else {
        return DrawerPlace::default();
    };
    let Ok(mut parsed) = serde_json::from_slice::<DrawerPlace>(&bytes) else {
        return DrawerPlace::default();
    };
    if let Some(f) = parsed.fraction
        && (!f.is_finite() || !(0.05..=1.0).contains(&f))
    {
        parsed.fraction = None;
    }
    parsed
}

pub fn write_drawer_place_at(path: &Path, place: DrawerPlace) -> Result<(), String> {
    if let Some(f) = place.fraction
        && (!f.is_finite() || !(0.05..=1.0).contains(&f))
    {
        return Err("Drawer width fraction must be between 0.05 and 1.0.".into());
    }
    let body = serde_json::to_vec(&place).map_err(|e| format!("Could not encode drawer settings: {e}"))?;
    config::write_private_atomic(path, &body).map_err(|e| format!("Could not save drawer settings: {e}"))
}

pub fn file_fingerprint(path: &Path) -> Option<(Option<SystemTime>, u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok(), meta.len(), meta.ino()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("crowbar-lever-settings-drawer-{}-{name}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        dir.join(DRAWER_FILE)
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
    fn missing_or_corrupt_drawer_file_returns_default() {
        let path = temp_path("missing");
        let _ = std::fs::remove_file(&path);
        assert_eq!(read_drawer_place_at(&path), DrawerPlace::default());

        std::fs::write(&path, b"{not json").unwrap();
        assert_eq!(read_drawer_place_at(&path), DrawerPlace::default());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
