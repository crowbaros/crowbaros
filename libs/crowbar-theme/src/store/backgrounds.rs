// SPDX-License-Identifier: MIT

use super::{ThemeStore, atomic_write, contained, read_bounded, refuse_symlink_ancestors};
use crate::{ActiveTheme, Theme, slugify, validate_filename, validate_slug};
use std::{
    collections::HashSet,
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

        let installed_theme_bg = PathBuf::from("/usr/share/crowbaros/themes")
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

    /// Return all resolvable `(filename, path)` background entries for `theme`.
    pub fn list_background_paths(&self, theme: &Theme) -> Vec<(String, PathBuf)> {
        let mut seen = HashSet::new();
        let mut names: Vec<String> = Vec::new();

        for bg in &theme.backgrounds {
            if validate_filename(bg).is_ok() && seen.insert(bg.clone()) {
                names.push(bg.clone());
            }
        }

        if let Some(root) = &theme.root_dir {
            let bg_dir = root.join("backgrounds");
            if let Ok(entries) = fs::read_dir(bg_dir) {
                let mut extra: Vec<String> = entries
                    .flatten()
                    .filter(|e| e.path().is_file())
                    .filter_map(|e| e.file_name().into_string().ok())
                    .filter(|n| validate_filename(n).is_ok() && has_supported_image_ext(Path::new(n)))
                    .collect();
                extra.sort();
                for name in extra {
                    if seen.insert(name.clone()) {
                        names.push(name);
                    }
                }
            }
        }

        names
            .into_iter()
            .filter_map(|name| {
                self.resolve_background_path(theme, Some(&name))
                    .map(|path| (name, path))
            })
            .collect()
    }

    /// Advance to the next background in the active theme's `backgrounds` list and reapply.
    pub fn cycle_background(&self) -> Result<ActiveTheme, String> {
        let active = self.load_active();
        let theme = self
            .get_theme(&active.theme_id)
            .ok_or_else(|| format!("Active theme '{}' no longer exists.", active.theme_id))?;

        if theme.backgrounds.is_empty() {
            return Err(format!("Theme '{}' has no backgrounds to cycle.", theme.id));
        }

        let next_idx = active
            .background
            .as_deref()
            .and_then(|curr| theme.backgrounds.iter().position(|b| b == curr))
            .map(|i| (i + 1) % theme.backgrounds.len())
            .unwrap_or(0);
        let next_bg = &theme.backgrounds[next_idx];

        self.apply_theme(&theme.id, Some(next_bg), Some(active.studio))
    }

    /// Add a background image to an existing theme (creating a user override directory if needed).
    pub fn add_background(&self, theme_id: &str, image_path: &Path) -> Result<Theme, String> {
        validate_slug(theme_id)?;
        let mut theme = self
            .get_theme(theme_id)
            .ok_or_else(|| format!("Theme '{theme_id}' not found."))?;

        if theme.backgrounds.len() >= 16 {
            return Err("A theme can hold at most 16 backgrounds.".into());
        }
        let theme_dir = self.user_themes_dir().join(theme_id);
        let bg_dir = theme_dir.join("backgrounds");
        refuse_symlink_ancestors(&bg_dir)?;
        fs::create_dir_all(&bg_dir)
            .map_err(|e| format!("Failed to create backgrounds directory '{}': {e}", bg_dir.display()))?;

        let filename = copy_background_image(image_path, &bg_dir, &theme.backgrounds)?;
        theme.backgrounds.push(filename);
        theme.root_dir = Some(theme_dir.clone());
        super::crud::write_theme_json(&theme_dir, &theme)?;
        Ok(theme)
    }

    /// Remove a background filename from a theme and delete its copied file from the user theme
    /// directory if present.
    pub fn remove_background(&self, theme_id: &str, filename: &str) -> Result<Theme, String> {
        validate_slug(theme_id)?;
        validate_filename(filename)?;

        let mut theme = self
            .get_theme(theme_id)
            .ok_or_else(|| format!("Theme '{theme_id}' not found."))?;

        let pos = theme
            .backgrounds
            .iter()
            .position(|b| b == filename)
            .ok_or_else(|| format!("Background '{filename}' not found in theme '{theme_id}'."))?;
        theme.backgrounds.remove(pos);

        let theme_dir = self.user_themes_dir().join(theme_id);
        refuse_symlink_ancestors(&theme_dir)?;
        let bg_file = theme_dir.join("backgrounds").join(filename);
        if bg_file.is_file() {
            let _ = fs::remove_file(&bg_file);
        }

        theme.root_dir = Some(theme_dir.clone());
        super::crud::write_theme_json(&theme_dir, &theme)?;
        Ok(theme)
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

fn has_supported_image_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| SUPPORTED_IMAGE_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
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
