// SPDX-License-Identifier: MIT
//! CrowbarOS native theming model, theme store, and per-app config generators.
//!
//! Pure Rust with zero GPUI or Wayland dependencies so it can be shared by
//! `crowbar-ui`, `apps/shell`, `apps/studio-settings`, `apps/files`, CLI tools, and tests.

pub mod accessibility;
mod agent;
pub mod applications;
pub mod artwork;
pub mod builtin;
pub mod color;
pub mod cursor;
pub mod details;
pub mod editing;
pub mod extract;
pub mod generators;
pub mod icons;
#[cfg(feature = "images")]
pub mod images;
mod json;
pub mod personalization;
pub mod preferences;
#[cfg(feature = "procedural")]
pub mod procedural;
pub mod review;
pub mod store;
pub mod style;
pub mod typography;
#[cfg(feature = "validation")]
pub mod validation;
pub mod wallpaper;

#[cfg(any(test, feature = "test-support"))]
#[path = "../tests/fixtures/saved-appearance/identities.rs"]
pub mod saved_appearance_fixtures;

pub use builtin::{BUILTIN_THEME_IDS, builtin_theme, builtin_themes, is_builtin_id};
pub use color::{
    contrast_fg, contrast_ratio, ensure_contrast, from_rgb, hex, hex_bare, hsl_to_rgb, mix, parse_hex,
    relative_luminance, rgb_components, rgb_to_hsl,
};
pub use generators::{
    GTK_INTERFACE_SETTINGS, GTK_TEXT_SCALING_KEY, gtk_text_scaling_factor, render_foot_ini, render_gtk_css,
    render_gtk_settings,
};
pub use store::{ThemeStore, ThemeSubscription, ThemeWatcher};

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Schema for standalone theme manifests and the built-in preference view.
pub const SCHEMA_VERSION: u32 = 1;

const fn default_schema_version() -> u32 {
    SCHEMA_VERSION
}

/// Broad tonal appearance family of a theme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Appearance {
    #[default]
    Dark,
    Light,
    WarmPaper,
}

impl Appearance {
    pub const ALL: [Self; 3] = [Self::Dark, Self::Light, Self::WarmPaper];

    pub const fn is_dark(self) -> bool {
        matches!(self, Self::Dark)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
            Self::WarmPaper => "Warm Paper",
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::WarmPaper => "warm-paper",
        }
    }
}

/// Complete CrowbarOS semantic + 16-color terminal ANSI palette.
///
/// Colors are stored in-memory as 24-bit `0xRRGGBB` integers and serialized
/// in JSON as `"#rrggbb"` strings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeColors {
    #[serde(with = "color::hex_rgb")]
    pub canvas: u32,
    #[serde(with = "color::hex_rgb")]
    pub surface: u32,
    #[serde(with = "color::hex_rgb")]
    pub surface_elevated: u32,
    #[serde(with = "color::hex_rgb")]
    pub text: u32,
    #[serde(with = "color::hex_rgb")]
    pub muted: u32,
    #[serde(with = "color::hex_rgb")]
    pub line: u32,
    #[serde(with = "color::hex_rgb")]
    pub accent: u32,
    #[serde(with = "color::hex_rgb")]
    pub on_accent: u32,
    #[serde(with = "color::hex_rgb")]
    pub focus: u32,
    #[serde(with = "color::hex_rgb")]
    pub danger: u32,
    #[serde(with = "color::hex_rgb")]
    pub warning: u32,
    #[serde(with = "color::hex_rgb")]
    pub success: u32,
    #[serde(with = "color::hex_ansi")]
    pub ansi: [u32; 16],
    #[serde(default, skip_serializing_if = "details::Details::is_empty")]
    pub details: details::Details,
}

impl ThemeColors {
    /// Selection ink for terminal text on the palette's control boundary.
    pub fn terminal_selection_text(&self) -> u32 {
        ensure_contrast(self.text, self.line, 4.5)
    }

    /// The color kept for what belongs to the Agent, such as the frame of a
    /// window a thread opened, or a gray where the accent and focus are gray.
    /// It is readable on the canvas at 4.5:1. Where the palette leaves room it
    /// is also readable on both surfaces at 3:1, and then apart from the
    /// accent, the focus ink and the line.
    pub fn agent(&self) -> u32 {
        agent::color(self)
    }

    /// The desktop palette for high contrast, including the neutral Studio Mode treatment.
    pub fn high_contrast(appearance: Appearance, studio: bool) -> Self {
        builtin::high_contrast_colors(appearance, studio)
    }

    /// CrowbarOS neutral palette with muted status and terminal hues used when Studio Mode is enabled.
    pub const fn studio_neutral() -> Self {
        builtin::studio_neutral_colors()
    }
}

/// A discoverable CrowbarOS theme bundle (`theme.json` + optional `backgrounds/`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Theme {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub author: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credits: Option<String>,
    pub appearance: Appearance,
    pub colors: ThemeColors,
    #[serde(default)]
    pub backgrounds: Vec<String>,
    #[serde(skip)]
    pub root_dir: Option<PathBuf>,
    #[serde(skip)]
    pub builtin: bool,
}

/// Live theme with Studio Mode applied.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveTheme {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub theme_id: String,
    pub theme_name: String,
    pub appearance: Appearance,
    #[serde(default)]
    pub studio: bool,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub background_path: Option<PathBuf>,
    /// Revision of the bundled pixels published for this theme and background.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_revision: Option<String>,
    pub colors: ThemeColors,
    #[serde(default)]
    pub contrast: accessibility::ContrastMode,
    #[serde(default, skip_serializing_if = "style::StyleSettings::is_default")]
    pub visuals: style::StyleSettings,
    #[serde(default, skip_serializing_if = "typography::Typography::is_default")]
    pub typography: typography::Typography,
    #[serde(default, skip_serializing_if = "typography::TextSize::is_default")]
    pub text_size: typography::TextSize,
    #[serde(default, skip_serializing_if = "icons::Icons::is_default")]
    pub icons: icons::Icons,
    #[serde(default, skip_serializing_if = "cursor::Cursor::is_default")]
    pub cursor: cursor::Cursor,
    #[serde(default)]
    pub generation: u64,
}

impl ActiveTheme {
    /// Construct an in-memory [`ActiveTheme`] from a [`Theme`] bundle with optional Studio Mode
    /// override and explicit background filename.
    pub fn from_theme(theme: Theme, studio: bool, background: Option<String>) -> Self {
        let colors = if studio {
            ThemeColors::studio_neutral()
        } else {
            theme.colors
        };
        let background = background.or_else(|| theme.backgrounds.into_iter().next());
        Self {
            schema_version: SCHEMA_VERSION,
            theme_id: theme.id,
            theme_name: theme.name,
            appearance: theme.appearance,
            studio,
            background,
            background_path: None,
            background_revision: None,
            colors,
            contrast: accessibility::ContrastMode::Standard,
            visuals: style::StyleSettings::default(),
            typography: typography::Typography::default(),
            text_size: typography::TextSize::DEFAULT,
            icons: icons::Icons::default(),
            cursor: cursor::Cursor::default(),
            generation: 0,
        }
    }

    /// Check the path-free palette and the accessibility adjustments before displaying a preview.
    pub fn valid_preview(&self) -> bool {
        self.schema_version == SCHEMA_VERSION
            && self.background_path.is_none()
            && validate_slug(&self.theme_id).is_ok()
            && validate_label(&self.theme_name).is_ok()
            && self
                .background
                .as_ref()
                .is_none_or(|name| validate_filename(name).is_ok())
            && self
                .background_revision
                .as_ref()
                .is_none_or(|revision| wallpaper::valid_revision(revision))
            && preferences::AppearancePreferences {
                studio: self.studio,
                high_contrast: self.contrast == accessibility::ContrastMode::High,
                ..Default::default()
            }
            .display_colors(self.appearance, &self.colors, Default::default())
            .colors
                == self.colors
    }

    /// Keep the preview's local choices while following global settings during a desktop trial.
    pub fn follow_saved(&mut self, saved: &Self) {
        self.visuals = saved.visuals;
        self.typography.locked = saved.typography.locked;
        self.text_size = saved.text_size;
        self.icons.locked = saved.icons.locked;
        self.cursor.locked = saved.cursor.locked;
        self.studio = saved.studio;
        if saved.contrast == accessibility::ContrastMode::High {
            self.contrast = saved.contrast;
            self.colors = ThemeColors::high_contrast(self.appearance, self.studio);
        } else if saved.studio {
            self.contrast = accessibility::ContrastMode::Standard;
            self.colors = ThemeColors::studio_neutral();
        }
    }

    /// Built-in Nullkeel Dark fallback used when user theme configuration is unavailable.
    pub fn fallback() -> Self {
        Self::from_theme(builtin::nullkeel_dark(), false, None)
    }
}

/// Convert a human-readable theme name into a clean lowercase `[a-z0-9-]` slug.
pub fn slugify(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut last_dash = true;
    for ch in input.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
            out.push(lower);
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.len() > 64 {
        out.truncate(64);
        while out.ends_with('-') {
            out.pop();
        }
    }
    out
}

fn validate_label(text: &str) -> Result<(), &'static str> {
    if text.trim().is_empty() || text.chars().count() > 128 || text.contains(char::is_control) {
        return Err("expected a nonblank label of at most 128 characters without controls");
    }
    Ok(())
}

/// Validate a theme ID slug: non-empty, <= 64 chars, only ASCII `[a-z0-9-]`,
/// no leading/trailing hyphens, and no path separators or `.` traversal characters.
pub fn validate_slug(slug: &str) -> Result<(), String> {
    if slug.is_empty() || slug.len() > 64 {
        return Err(format!(
            "Invalid theme id '{slug}': must be 1..=64 lowercase characters."
        ));
    }
    if slug.starts_with('-') || slug.ends_with('-') {
        return Err(format!("Invalid theme id '{slug}': must not start or end with '-'."));
    }
    if !slug
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(format!(
            "Invalid theme id '{slug}': only lowercase ASCII letters, digits, and '-' are allowed."
        ));
    }
    Ok(())
}

/// Validate a background filename: single relative filename with no path traversal,
/// separators, NUL bytes, or leading dot.
pub fn validate_filename(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 255 {
        return Err(format!("Invalid filename '{name}': must be 1..=255 bytes."));
    }
    if name == "."
        || name == ".."
        || name.starts_with('.')
        || name.contains("..")
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
    {
        return Err(format!(
            "Invalid filename '{name}': path traversal or separator characters are forbidden."
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
