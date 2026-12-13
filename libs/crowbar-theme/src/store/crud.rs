// SPDX-License-Identifier: MIT

use super::{
    AppearanceLock, MAX_JSON_BYTES, ThemeStore, WallpaperEdit, atomic_write, backgrounds::copy_background_image,
    refuse_symlink_ancestors,
};
use crate::{
    ActiveTheme, Appearance, SCHEMA_VERSION, Theme, ThemeColors,
    builtin::is_builtin_id,
    generators::{render_foot_ini, render_ghostty, render_gtk_css, render_gtk_settings},
    preferences::AppearancePreferences,
    slugify, validate_filename, validate_slug,
};
use std::{
    fs,
    io::Read as _,
    path::{Path, PathBuf},
};

impl ThemeStore {
    /// Activate `theme_id` with optional `background` filename and `studio` override.
    ///
    /// Commits the design and retains any existing pixels. Writes managed
    /// application files after the revision is active.
    pub fn apply_theme(
        &self,
        theme_id: &str,
        background: Option<&str>,
        studio: Option<bool>,
    ) -> Result<ActiveTheme, String> {
        self.apply_with_wallpaper(theme_id, background, studio, None)
    }

    /// Activate a theme with the revision of a saved bundled image.
    /// A Studio Mode edit can retain the existing revision for the same selection.
    pub fn apply_with_wallpaper(
        &self,
        theme_id: &str,
        background: Option<&str>,
        studio: Option<bool>,
        revision: Option<String>,
    ) -> Result<ActiveTheme, String> {
        self.lock_appearance()
            .map_err(|e| e.to_string())?
            .apply_selection(theme_id, background, studio, revision)
    }

    /// Prepare a selection and its preferences for publication with staged pixels.
    pub fn prepare_selection(
        &self,
        theme_id: &str,
        background: Option<&str>,
        studio: Option<bool>,
        revision: Option<String>,
    ) -> Result<(ActiveTheme, AppearancePreferences), String> {
        if let Some(value) = &revision
            && (background.is_none() || !crate::wallpaper::valid_revision(value))
        {
            return Err("A wallpaper revision needs a named background and a valid revision.".into());
        }
        validate_slug(theme_id)?;
        if let Some(bg) = background {
            validate_filename(bg)?;
        }

        let theme = self
            .get_theme(theme_id)
            .ok_or_else(|| format!("Theme '{theme_id}' not found."))?;

        if background.is_some_and(|bg| !theme.backgrounds.iter().any(|b| b == bg)) {
            return Err("Background does not belong to this theme.".into());
        }
        let prior = self.display_appearance().map_err(|e| e.to_string())?;
        let prev_active = prior.active(self);
        let studio_enabled = studio.unwrap_or(prev_active.studio);

        let selected_bg: Option<String> = match background {
            Some(bg) => Some(bg.to_string()),
            None => {
                if prev_active.theme_id == theme.id
                    && let Some(curr_bg) = prev_active.background.as_ref()
                    && theme.backgrounds.iter().any(|b| b == curr_bg)
                {
                    Some(curr_bg.clone())
                } else {
                    theme.backgrounds.first().cloned()
                }
            }
        };

        let background_path = selected_bg
            .as_deref()
            .and_then(|bg| self.resolve_background_path(&theme, Some(bg)));

        let colors = if studio_enabled {
            ThemeColors::studio_neutral()
        } else {
            theme.colors.clone()
        };

        let generation = prev_active.generation.saturating_add(1);
        let background_revision = revision.or_else(|| {
            if prior.matches_theme(&theme) && prev_active.background == selected_bg {
                prev_active.background_revision
            } else {
                None
            }
        });
        let active = ActiveTheme {
            schema_version: SCHEMA_VERSION,
            theme_id: theme.id.clone(),
            theme_name: theme.name.clone(),
            appearance: theme.appearance,
            studio: studio_enabled,
            background: selected_bg,
            background_path,
            background_revision,
            colors,
            generation,
        };

        let saved = AppearancePreferences::beside(&active, Some(&prior.preferences()));
        Ok((active, saved))
    }

    /// Render the managed application files for a committed selection.
    pub fn write_app_files(&self, active: &ActiveTheme) -> Result<(), String> {
        let foot_ini = render_foot_ini(active);
        atomic_write(&self.xdg_config_dir.join("foot/theme.ini"), foot_ini.as_bytes())?;

        let foot_config = self.xdg_config_dir.join("foot/foot.ini");
        if !foot_config.exists() {
            let inherited = if Path::new("/etc/xdg/foot/foot.ini").is_file() {
                "include=/etc/xdg/foot/foot.ini\n"
            } else {
                ""
            };
            atomic_write(
                &foot_config,
                format!(
                    "{inherited}include={}\n",
                    self.xdg_config_dir.join("foot/theme.ini").display()
                )
                .as_bytes(),
            )?;
        }
        atomic_write(&self.config_dir.join("ghostty.conf"), render_ghostty(active).as_bytes())?;
        let gtk_css = render_gtk_css(active);
        atomic_write(&self.xdg_config_dir.join("gtk-3.0/colors.css"), gtk_css.as_bytes())?;
        atomic_write(&self.xdg_config_dir.join("gtk-4.0/colors.css"), gtk_css.as_bytes())?;

        for version in ["gtk-3.0", "gtk-4.0"] {
            let config = self.xdg_config_dir.join(version).join("gtk.css");
            if !config.exists() {
                atomic_write(&config, b"@import url(\"colors.css\");\n")?;
            }
        }
        self.write_gtk_settings(active.studio || active.appearance.is_dark())?;
        Ok(())
    }

    /// Save a custom theme under `<config_dir>/themes/<slug>/`, copying valid background images
    /// into `<config_dir>/themes/<slug>/backgrounds/`.
    pub fn save_custom_theme(
        &self,
        name: &str,
        colors: ThemeColors,
        appearance: Appearance,
        background_sources: &[PathBuf],
    ) -> Result<Theme, String> {
        if background_sources.len() > 16 {
            return Err("A theme can hold at most 16 backgrounds.".into());
        }
        let trimmed = name.trim();
        if trimmed.len() > 128 {
            return Err("Theme names must be at most 128 bytes.".into());
        }
        if trimmed.is_empty() {
            return Err("Theme name must not be empty.".into());
        }
        if trimmed.contains("..") || trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains('\0') {
            return Err(format!("Invalid theme name '{name}': path characters are not allowed."));
        }

        let slug = slugify(trimmed);
        validate_slug(&slug)?;
        if is_builtin_id(&slug) {
            return Err("Choose a name other than a built-in theme name.".into());
        }

        let theme_dir = self.user_themes_dir().join(&slug);
        let bg_dir = theme_dir.join("backgrounds");
        refuse_symlink_ancestors(&bg_dir)?;
        fs::create_dir_all(&bg_dir)
            .map_err(|e| format!("Failed to create theme directory '{}': {e}", bg_dir.display()))?;

        let mut backgrounds = Vec::with_capacity(background_sources.len());
        for src in background_sources {
            let copied_name = copy_background_image(src, &bg_dir, &backgrounds)?;
            backgrounds.push(copied_name);
        }

        let theme = Theme {
            schema_version: SCHEMA_VERSION,
            id: slug.clone(),
            name: trimmed.to_string(),
            author: "Custom".to_string(),
            appearance,
            colors,
            backgrounds,
            root_dir: Some(theme_dir.clone()),
            builtin: false,
        };

        write_theme_json(&theme_dir, &theme)?;
        Ok(theme)
    }

    /// Delete a user-created custom theme. Refuses to delete built-in themes.
    pub fn delete_custom_theme(&self, theme_id: &str) -> Result<(), String> {
        self.lock_appearance()
            .map_err(|e| e.to_string())?
            .delete_custom_theme(theme_id)
    }
}

impl AppearanceLock {
    fn apply_selection(
        &mut self,
        theme_id: &str,
        background: Option<&str>,
        studio: Option<bool>,
        revision: Option<String>,
    ) -> Result<ActiveTheme, String> {
        if let Some(value) = &revision
            && !self
                .store
                .get_theme(theme_id)
                .is_some_and(|theme| self.current().matches_bundled(&theme, background, value))
        {
            return Err("The saved pixels do not match the requested bundled wallpaper revision.".into());
        }
        let (active, saved) = self.store.prepare_selection(theme_id, background, studio, revision)?;
        self.commit(&saved, Some(active), WallpaperEdit::Keep)
            .map_err(|e| e.to_string())?;
        let active = self.current().active(&self.store);
        self.store.write_app_files(&active)?;
        Ok(active)
    }

    /// Remove a personal bundle under the appearance lock. Switch to the
    /// default before removing an active personal design.
    pub fn delete_custom_theme(&mut self, theme_id: &str) -> Result<(), String> {
        validate_slug(theme_id)?;
        let theme_dir = self.store.user_themes_dir().join(theme_id);
        if !self
            .store
            .get_theme(theme_id)
            .is_some_and(|theme| !theme.builtin && theme.root_dir.as_ref() == Some(&theme_dir))
        {
            return Err(format!("Custom theme '{theme_id}' not found."));
        }
        refuse_symlink_ancestors(&theme_dir)?;
        if self.current().personal_theme() && self.current().theme_id() == theme_id {
            if is_builtin_id(theme_id) {
                return Err("Switch away from the personal override before removing it.".into());
            }
            self.apply_selection("nullkeel-dark", None, None, None)?;
        }
        fs::remove_dir_all(&theme_dir).map_err(|e| format!("Failed to delete theme '{theme_id}': {e}"))
    }
}

impl ThemeStore {
    fn write_gtk_settings(&self, prefer_dark: bool) -> Result<(), String> {
        let relative = Path::new("gtk-3.0/settings.ini");
        let path = self.xdg_config_dir.join(relative);
        let existing =
            match crowbar_fs::open_regular_beneath_nofollow(&self.xdg_config_dir, relative, Some(MAX_JSON_BYTES)) {
                Ok((file, _)) => {
                    let mut text = String::new();
                    if file.take(MAX_JSON_BYTES + 1).read_to_string(&mut text).is_err()
                        || text.len() as u64 > MAX_JSON_BYTES
                    {
                        return Ok(());
                    }
                    text
                }
                Err(crowbar_fs::ReadError::NotFound(_)) => String::new(),
                Err(_) => return Ok(()),
            };
        crowbar_fs::write_atomic_preserving_mode(
            &path,
            render_gtk_settings(&existing, prefer_dark).as_bytes(),
            crowbar_fs::WriteOptions::private().with_refuse_symlink_ancestors(true),
        )
        .map_err(|e| format!("Failed to write '{}': {e}", path.display()))
    }
}

fn write_theme_json(theme_dir: &Path, theme: &Theme) -> Result<(), String> {
    let mut bytes =
        serde_json::to_vec_pretty(theme).map_err(|e| format!("Failed to serialize theme '{}': {e}", theme.id))?;
    bytes.push(b'\n');
    atomic_write(&theme_dir.join("theme.json"), &bytes)
}
