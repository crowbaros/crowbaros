// SPDX-License-Identifier: MIT
//! CrowbarOS native theming model, theme store, and per-app config generators.
//!
//! Pure Rust with zero GPUI or Wayland dependencies so it can be shared by
//! `crowbar-ui`, `apps/shell`, `apps/studio-settings`, `apps/files`, CLI tools, and tests.

pub mod accessibility;
mod agent;
pub mod builtin;
pub mod color;
pub mod cursor;
pub mod details;
pub mod editing;
pub mod extract;
pub mod fontconfig;
pub mod generators;
pub mod icons;
#[cfg(feature = "images")]
pub mod images;
mod json;
mod lock_layout;
pub mod lock_screen;
mod names;
pub mod preferences;
#[cfg(feature = "procedural")]
pub mod procedural;
pub mod review;
pub mod store;
pub mod style;
#[cfg(any(test, feature = "test-support"))]
pub mod test_fonts;
#[cfg(any(test, feature = "test-support"))]
mod test_support;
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
    GTK_FONT_KEY, GTK_INTERFACE_SETTINGS, GTK_MONOSPACE_FONT_KEY, GTK_TEXT_SCALING_KEY, gtk_font,
    gtk_text_scaling_factor, render_foot_ini, render_gtk_settings, render_gtk3_css, render_gtk4_css,
};
pub use store::{ThemeStore, ThemeSubscription, ThemeWatcher};

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Schema for standalone theme manifests and the built-in preference view.
pub const SCHEMA_VERSION: u32 = 1;

const fn default_schema_version() -> u32 {
    SCHEMA_VERSION
}

/// The one tone a theme is drawn in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Appearance {
    #[default]
    Dark,
    #[serde(alias = "warm-paper")]
    Light,
}

impl Appearance {
    pub const ALL: [Self; 2] = [Self::Dark, Self::Light];

    pub const fn is_dark(self) -> bool {
        matches!(self, Self::Dark)
    }

    pub const fn opposite(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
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
    /// Whether this folder is a shipped or installed one, rather than the person's own.
    #[serde(skip)]
    pub builtin: bool,
    /// The folder of the shipped or installed theme beneath an edited one, which still holds its pictures.
    #[serde(skip)]
    pub original: Option<PathBuf>,
}

impl Theme {
    /// Start a personal theme. Its ID comes from this name and stays when the name changes.
    pub fn named(name: &str, appearance: Appearance, colors: ThemeColors) -> Result<Self, String> {
        let name = name.trim();
        validate_name(name)?;
        let id = slugify(name);
        validate_slug(&id)?;
        Ok(Self {
            schema_version: SCHEMA_VERSION,
            id,
            name: name.to_owned(),
            author: "Custom".to_owned(),
            credits: None,
            appearance,
            colors,
            backgrounds: Vec::new(),
            root_dir: None,
            builtin: false,
            original: None,
        })
    }

    /// Identify this edition by its saved contents, so an edit can refuse a theme that changed since it was read.
    pub fn version(&self) -> String {
        let contents = serde_json::to_vec(self).unwrap_or_default();
        let mut digest = store::digest(&contents);
        digest.truncate(16);
        digest
    }
}

/// The theme, wallpaper and preferences the desktop shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveTheme {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub theme_id: String,
    pub theme_name: String,
    pub appearance: Appearance,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub background_path: Option<PathBuf>,
    /// Revision of the bundled pixels published for this theme and background.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_revision: Option<String>,
    /// The picture to draw when there are no saved pixels.
    #[serde(default)]
    pub builtin_wallpaper: preferences::Wallpaper,
    pub colors: ThemeColors,
    #[serde(default)]
    pub contrast: accessibility::ContrastMode,
    #[serde(default, skip_serializing_if = "style::StyleSettings::is_default")]
    pub visuals: style::StyleSettings,
    #[serde(default, skip_serializing_if = "typography::Typography::is_default")]
    pub typography: typography::Typography,
    #[serde(default, skip_serializing_if = "typography::TextSize::is_default")]
    pub text_size: typography::TextSize,
    #[serde(default, skip_serializing_if = "icons::IconStyle::is_default")]
    pub icons: icons::IconStyle,
    #[serde(default, skip_serializing_if = "cursor::Cursor::is_default")]
    pub cursor: cursor::Cursor,
    #[serde(default, skip_serializing_if = "wallpaper::Setup::is_default")]
    pub wallpaper: wallpaper::Setup,
    #[serde(default, skip_serializing_if = "lock_screen::LockScreen::is_default")]
    pub lock_screen: lock_screen::LockScreen,
    /// The saved revision this came from.
    #[serde(default)]
    pub generation: u64,
}

impl ActiveTheme {
    /// Show a theme with the default preferences. [`Self::follow_saved`] adds the person's own.
    pub fn from_theme(theme: &Theme, background: Option<&str>) -> Self {
        let background = background.or_else(|| theme.backgrounds.first().map(String::as_str));
        let display = accessibility::display_colors(theme.appearance, &theme.colors);
        let preferences = preferences::AppearancePreferences::default();
        Self {
            schema_version: SCHEMA_VERSION,
            theme_id: theme.id.clone(),
            theme_name: theme.name.clone(),
            appearance: theme.appearance,
            background: background.map(str::to_owned),
            background_path: None,
            background_revision: None,
            builtin_wallpaper: background
                .and_then(preferences::Wallpaper::of_background)
                .unwrap_or_default(),
            colors: display.colors,
            contrast: display.contrast,
            visuals: preferences.visuals,
            typography: preferences.typography,
            text_size: preferences.text_size,
            icons: preferences.icons,
            cursor: preferences.cursor,
            wallpaper: wallpaper::Setup::default(),
            lock_screen: lock_screen::LockScreen::default(),
            generation: 0,
        }
    }

    /// Check a path-free palette before displaying it. Its colors must already be the readable
    /// ones, and it cannot claim or hide a high contrast that they decide.
    pub fn valid_preview(&self) -> bool {
        let display = accessibility::display_colors(self.appearance, &self.colors);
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
            && display.colors == self.colors
            && (display.contrast == accessibility::ContrastMode::High)
                == (self.contrast == accessibility::ContrastMode::High)
    }

    /// The theme and file whose pixels these are, or none for a picture of the person's.
    pub fn artwork(&self, info: &wallpaper::Info) -> Option<(&str, &str)> {
        if info.origin != wallpaper::Origin::Bundled {
            return None;
        }
        match &self.wallpaper.source {
            Some(wallpaper::Source::Theme { id, file }) => Some((id, file)),
            Some(_) => None,
            None => (self.background_revision.as_ref() == Some(&info.revision))
                .then_some((self.theme_id.as_str(), self.background.as_deref()?)),
        }
    }

    /// The colors to draw instead of a picture, if the wallpaper is a plain one.
    pub fn ground(&self) -> Option<wallpaper::Ground> {
        Some(self.wallpaper.plain?.ground(&self.colors))
    }

    /// The one layer that tints and dims the wallpaper of this theme.
    pub fn veil(&self) -> Option<wallpaper::Veil> {
        self.wallpaper.veil(&self.colors)
    }

    /// Show this theme with every desktop-wide preference of the saved one, and its wallpaper
    /// adjustments. The wallpaper itself stays this theme's.
    pub fn follow_saved(&mut self, saved: &Self) {
        self.wallpaper.adjustments = saved.wallpaper.adjustments;
        self.wallpaper.keep = saved.wallpaper.keep;
        self.visuals = saved.visuals;
        self.typography = saved.typography;
        self.text_size = saved.text_size;
        self.icons = saved.icons;
        self.cursor = saved.cursor;
        self.lock_screen.clone_from(&saved.lock_screen);
    }

    /// Built-in Nullkeel Dark, for when the person's own choice is unavailable.
    pub fn fallback() -> Self {
        Self::from_theme(&builtin::nullkeel_dark(), None)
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

fn validate_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() || name.len() > 128 || name.contains(char::is_control) {
        return Err("Choose a theme name of 1 to 128 bytes, without control characters.".into());
    }
    if name.contains("..") || name.contains(['/', '\\']) {
        return Err(format!("Invalid theme name '{name}': path characters are not allowed."));
    }
    Ok(())
}

fn is_plain(text: &str, limit: usize) -> bool {
    !text.trim().is_empty() && text.chars().count() <= limit && !text.contains(char::is_control)
}

fn validate_label(text: &str) -> Result<(), &'static str> {
    is_plain(text, 128)
        .then_some(())
        .ok_or("expected a nonblank label of at most 128 characters without controls")
}

/// The most characters of a theme's credits, enough for the longest GitHub project, its commit and
/// a license.
pub const MAX_CREDITS: usize = 256;

fn validate_credits(text: &str) -> Result<(), &'static str> {
    is_plain(text, MAX_CREDITS)
        .then_some(())
        .ok_or("expected nonblank credits of at most 256 characters without controls")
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
