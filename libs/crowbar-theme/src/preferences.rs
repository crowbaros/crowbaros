// SPDX-License-Identifier: MIT
//! The built-in choices and catalog identity of a saved appearance.

use crate::{
    ActiveTheme, Appearance, SCHEMA_VERSION, ThemeColors,
    accessibility::{ContrastMode, DisplayColors},
    builtin,
    personalization::{Accent, Field, Resolved},
    typography::TextSize,
    wallpaper,
};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// A name given for a theme or a wallpaper that is none of the built-in ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvalidName(String);

impl fmt::Display for InvalidName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InvalidName {}

/// Built-in Studio Settings appearance theme choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Theme {
    #[default]
    Dark,
    Light,
    WarmPaper,
}

impl Theme {
    pub const ALL: [Self; 3] = [Self::Dark, Self::Light, Self::WarmPaper];

    pub const fn slug(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::WarmPaper => "warm-paper",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
            Self::WarmPaper => "Warm Paper",
        }
    }

    /// Canonical built-in `crowbar-theme` ID for this theme choice.
    pub const fn theme_id(self) -> &'static str {
        match self {
            Self::Dark => "nullkeel-dark",
            Self::Light => "nullkeel-light",
            Self::WarmPaper => "warm-paper",
        }
    }

    /// The built-in theme this choice stands for, as `crowbar-theme` embeds
    /// it: the one [`Theme::theme_id`] names.
    pub fn builtin(self) -> crate::Theme {
        match self {
            Self::Dark => builtin::nullkeel_dark(),
            Self::Light => builtin::nullkeel_light(),
            Self::WarmPaper => builtin::warm_paper(),
        }
    }
}

impl From<Appearance> for Theme {
    fn from(appearance: Appearance) -> Self {
        match appearance {
            Appearance::Dark => Self::Dark,
            Appearance::Light => Self::Light,
            Appearance::WarmPaper => Self::WarmPaper,
        }
    }
}

impl fmt::Display for Theme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.slug())
    }
}

impl FromStr for Theme {
    type Err = InvalidName;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "dark" => Ok(Self::Dark),
            "light" => Ok(Self::Light),
            "warm-paper" => Ok(Self::WarmPaper),
            other => Err(InvalidName(format!(
                "Invalid theme '{other}'. Expected one of: dark, light, warm-paper."
            ))),
        }
    }
}

/// Built-in CrowbarOS wallpaper choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Wallpaper {
    #[default]
    SignalFeather,
    Nightwatch,
    QuietSignal,
}

impl Wallpaper {
    pub const ALL: [Self; 3] = [Self::SignalFeather, Self::Nightwatch, Self::QuietSignal];

    pub const fn slug(self) -> &'static str {
        match self {
            Self::SignalFeather => "signal-feather",
            Self::Nightwatch => "nightwatch",
            Self::QuietSignal => "quiet-signal",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::SignalFeather => "Signal Feather",
            Self::Nightwatch => "Nightwatch",
            Self::QuietSignal => "Quiet Signal",
        }
    }

    /// Filename under `/usr/share/crowbaros-shell/` and `apps/shell/assets/`.
    pub const fn asset_name(self) -> &'static str {
        match self {
            Self::SignalFeather => "wallpaper.png",
            Self::Nightwatch => "nightwatch.png",
            Self::QuietSignal => "quiet-signal.png",
        }
    }

    /// Canonical background filename inside `crowbar-theme` bundles.
    pub const fn background_filename(self) -> &'static str {
        match self {
            Self::SignalFeather => "signal-feather.png",
            Self::Nightwatch => "nightwatch.png",
            Self::QuietSignal => "quiet-signal.png",
        }
    }

    pub(crate) fn of_background(background: &str) -> Option<Self> {
        match background {
            "signal-feather.png" | "wallpaper.png" => Some(Self::SignalFeather),
            "nightwatch.png" => Some(Self::Nightwatch),
            "quiet-signal.png" | "quiet-signal-4k.png" => Some(Self::QuietSignal),
            _ => None,
        }
    }
}

impl fmt::Display for Wallpaper {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.slug())
    }
}

impl FromStr for Wallpaper {
    type Err = InvalidName;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "signal-feather" => Ok(Self::SignalFeather),
            "nightwatch" => Ok(Self::Nightwatch),
            "quiet-signal" => Ok(Self::QuietSignal),
            other => Err(InvalidName(format!(
                "Invalid wallpaper '{other}'. Expected one of: signal-feather, nightwatch, quiet-signal."
            ))),
        }
    }
}

/// The preferences shared by Settings, the command line and the shell.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppearancePreferences {
    pub schema_version: u32,
    pub theme: Theme,
    pub wallpaper: Wallpaper,
    pub studio: bool,
    pub reduced_motion: bool,
    #[serde(default)]
    pub high_contrast: bool,
    #[serde(default, skip_serializing_if = "TextSize::is_default")]
    pub text_size: TextSize,
}

/// The selected catalog entry and background, even when a different image
/// covers that background or Studio Mode masks the selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppearanceIdentity {
    pub theme_id: String,
    pub background: Option<String>,
    pub background_revision: Option<String>,
    pub wallpaper: WallpaperSource,
}

/// The built-in selection applies when there is no separate pixel file.
/// A pixel file carries its own origin and revision, never a personal path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WallpaperSource {
    BuiltIn { choice: Wallpaper, in_theme: bool },
    Pixels(wallpaper::Info),
}

impl AppearanceIdentity {
    /// The background to mark as selected in a list of theme backgrounds.
    pub fn selected_background(&self) -> Option<&str> {
        match &self.wallpaper {
            WallpaperSource::BuiltIn { choice, in_theme } => in_theme.then(|| choice.background_filename()),
            WallpaperSource::Pixels(info) => match info.origin {
                wallpaper::Origin::Bundled if self.background_revision.as_ref() == Some(&info.revision) => {
                    self.background.as_deref()
                }
                _ => None,
            },
        }
    }
}

impl Default for AppearancePreferences {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            theme: Theme::Dark,
            wallpaper: Wallpaper::SignalFeather,
            studio: false,
            reduced_motion: true,
            high_contrast: false,
            text_size: TextSize::DEFAULT,
        }
    }
}

impl AppearancePreferences {
    /// Whether transitions are enabled. A mandatory system policy wins over every choice.
    pub fn motion(&self, mut enabled: Field<bool>) -> Resolved<bool> {
        if self.reduced_motion || self.high_contrast {
            enabled.accessibility = Some(false);
        }
        enabled.resolve(true)
    }

    pub fn skip_transitions(&self) -> bool {
        !self.motion(Field::default()).value
    }

    pub fn display_colors(&self, appearance: Appearance, colors: &ThemeColors, input: Field<Accent>) -> DisplayColors {
        DisplayColors::resolve(appearance, colors, input, self.studio, self.high_contrast)
    }

    /// Combine the active catalog selection with the wallpaper the desktop uses.
    pub fn identity(
        &self,
        active: &ActiveTheme,
        pixels: Option<&wallpaper::Info>,
        shipped_backgrounds: &[String],
    ) -> AppearanceIdentity {
        AppearanceIdentity {
            theme_id: active.theme_id.clone(),
            background: active.background.clone(),
            background_revision: active.background_revision.clone(),
            wallpaper: pixels.cloned().map_or_else(
                || WallpaperSource::BuiltIn {
                    choice: self.wallpaper,
                    in_theme: shipped_backgrounds
                        .iter()
                        .any(|name| name == self.wallpaper.background_filename()),
                },
                WallpaperSource::Pixels,
            ),
        }
    }

    /// Keep access preferences and the last built-in wallpaper when selecting a catalog design.
    pub fn beside(active: &ActiveTheme, previous: Option<&Self>) -> Self {
        let wallpaper = active
            .background
            .as_deref()
            .and_then(Wallpaper::of_background)
            .or(previous.map(|p| p.wallpaper))
            .unwrap_or_default();
        Self {
            schema_version: SCHEMA_VERSION,
            theme: active.appearance.into(),
            wallpaper,
            studio: active.studio,
            reduced_motion: previous.is_none_or(|p| p.reduced_motion),
            high_contrast: previous.map_or(active.contrast == ContrastMode::High, |p| p.high_contrast),
            text_size: previous.map_or(active.text_size, |p| p.text_size),
        }
    }
}
