// SPDX-License-Identifier: MIT

use super::{SYSTEM_THEMES_DIR, ThemeStore, atomic_write, contained, read_bounded};
use crate::{Theme, slugify, validate_filename, validate_slug};
use std::{
    fs,
    path::{Path, PathBuf},
};

const SUPPORTED_IMAGE_EXTS: [&str; 8] = ["png", "jpg", "jpeg", "webp", "bmp", "gif", "tif", "tiff"];

impl ThemeStore {
    /// Resolve a background filename for `theme` to an existing file on disk, if available.
    ///
    /// Search order:
    /// 1. `theme.root_dir/backgrounds/<bg>`
    /// 2. `<system_dir>/<theme.id>/backgrounds/<bg>`
    /// 3. `/usr/share/crowbaros/themes/<theme.id>/backgrounds/<bg>`
    /// 4. `/usr/share/crowbaros-shell/<bg>` (mapping `signal-feather.png` -> `wallpaper.png`)
    /// 5. Repo fallback `apps/shell/assets/<bg>` (and brand-kit wallpapers)
    pub fn resolve_background_path(&self, theme: &Theme, bg: Option<&str>) -> Option<PathBuf> {
        validate_slug(&theme.id).ok()?;
        let filename = match bg {
            Some(name) => {
                validate_filename(name).ok()?;
                name
            }
            None => theme.backgrounds.first().map(String::as_str)?,
        };
        if validate_filename(filename).is_err() {
            return None;
        }

        if let Some(root) = &theme.root_dir {
            let candidate = root.join("backgrounds").join(filename);
            if candidate.is_file() && contained(&candidate, root) {
                return Some(candidate);
            }
        }

        let sys_candidate = self.system_dir.join(&theme.id).join("backgrounds").join(filename);
        if sys_candidate.is_file() {
            return Some(sys_candidate);
        }

        let installed_theme_bg = PathBuf::from(SYSTEM_THEMES_DIR)
            .join(&theme.id)
            .join("backgrounds")
            .join(filename);
        if installed_theme_bg.is_file() {
            return Some(installed_theme_bg);
        }

        let shell_dir = Path::new("/usr/share/crowbaros-shell");
        if let Some(found) = check_shell_asset_dir(shell_dir, filename) {
            return Some(found);
        }

        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_shell_assets = manifest_dir.join("../../apps/shell/assets");
        if let Some(found) = check_shell_asset_dir(&repo_shell_assets, filename) {
            return Some(found);
        }

        let brand_kit_dir = manifest_dir.join("../../docs/branding/crowbaros-brand-kit/wallpapers");
        let brand_name = match filename {
            "quiet-signal.png" => "quiet-signal-4k.png",
            other => other,
        };
        let brand_candidate = brand_kit_dir.join(brand_name);
        if brand_candidate.is_file() {
            return Some(brand_candidate);
        }

        None
    }
}

fn check_shell_asset_dir(dir: &Path, filename: &str) -> Option<PathBuf> {
    let direct = dir.join(filename);
    if direct.is_file() {
        return Some(direct);
    }
    if filename == "signal-feather.png" {
        let mapped = dir.join("wallpaper.png");
        if mapped.is_file() {
            return Some(mapped);
        }
    }
    None
}

pub(super) fn copy_background_image(src: &Path, dest_dir: &Path, existing: &[String]) -> Result<String, String> {
    if !src.is_file() {
        return Err(format!(
            "Background image '{}' does not exist or is not a file.",
            src.display()
        ));
    }
    let ext = src
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|e| SUPPORTED_IMAGE_EXTS.contains(&e.as_str()))
        .ok_or_else(|| {
            format!(
                "Unsupported background image format '{}': expected png, jpg, jpeg, webp, bmp, gif, tif, or tiff.",
                src.display()
            )
        })?;

    let meta = fs::metadata(src).map_err(|e| format!("Cannot inspect background image '{}': {e}", src.display()))?;
    if meta.len() == 0 {
        return Err(format!("Background image '{}' is empty.", src.display()));
    }

    let raw_stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("background");
    let clean_stem = {
        let s = slugify(raw_stem);
        if s.is_empty() { "background".to_string() } else { s }
    };

    let mut candidate = format!("{clean_stem}.{ext}");
    let mut suffix = 2u32;
    while existing.iter().any(|n| n == &candidate) || dest_dir.join(&candidate).exists() {
        candidate = format!("{clean_stem}-{suffix}.{ext}");
        suffix += 1;
    }
    validate_filename(&candidate)?;

    let bytes = read_bounded(src, 64 * 1024 * 1024)?;
    atomic_write(&dest_dir.join(&candidate), &bytes)?;
    Ok(candidate)
}
