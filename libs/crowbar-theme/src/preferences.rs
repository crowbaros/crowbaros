// SPDX-License-Identifier: MIT
//! The desktop-wide preferences, the built-in wallpapers and the identity of the applied theme.

use crate::{
    ActiveTheme,
    cursor::{Cursor, CursorEdits},
    icons::{IconEdits, IconStyle},
    json::present,
    lock_layout::{CardReveal, CardTimeout, ClockDim, LockScreenLayout},
    style::{StyleEdits, StyleSettings},
    typography::{FontEdits, TextSize, Typography},
    wallpaper,
};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

pub use crate::names::InvalidName;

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

    /// The built-in artwork that a theme background of this filename shows.
    pub fn of_background(background: &str) -> Option<Self> {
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
            other => Err(InvalidName::new(format!(
                "Invalid wallpaper '{other}'. Expected one of: signal-feather, nightwatch, quiet-signal."
            ))),
        }
    }
}

/// The desktop-wide choices, which hold whichever theme is applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearancePreferences {
    pub visuals: StyleSettings,
    pub typography: Typography,
    pub text_size: TextSize,
    pub icons: IconStyle,
    pub cursor: Cursor,
    pub reduced_motion: bool,
    pub lock_layout: LockScreenLayout,
    pub lock_card_timeout: CardTimeout,
    pub lock_card_reveal: CardReveal,
    pub lock_clock_dim: ClockDim,
    pub lock_hide_clock: bool,
}

impl Default for AppearancePreferences {
    fn default() -> Self {
        Self {
            visuals: StyleSettings::default(),
            typography: Typography::default(),
            text_size: TextSize::DEFAULT,
            icons: IconStyle::default(),
            cursor: Cursor::default(),
            reduced_motion: true,
            lock_layout: LockScreenLayout::default(),
            lock_card_timeout: CardTimeout::default(),
            lock_card_reveal: CardReveal::default(),
            lock_clock_dim: ClockDim::default(),
            lock_hide_clock: false,
        }
    }
}

/// The preferences a change names. Every other choice stays as it is saved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PreferenceEdits {
    #[serde(skip_serializing_if = "StyleEdits::is_empty")]
    pub visuals: StyleEdits,
    #[serde(skip_serializing_if = "FontEdits::is_empty")]
    pub typography: FontEdits,
    #[serde(skip_serializing_if = "IconEdits::is_empty")]
    pub icons: IconEdits,
    #[serde(skip_serializing_if = "CursorEdits::is_empty")]
    pub cursor: CursorEdits,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub text_size: Option<TextSize>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub reduced_motion: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub lock_layout: Option<LockScreenLayout>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub lock_card_timeout: Option<CardTimeout>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub lock_card_reveal: Option<CardReveal>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub lock_clock_dim: Option<ClockDim>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub lock_hide_clock: Option<bool>,
}

impl PreferenceEdits {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// What turns the saved preferences into the wanted ones, and nothing else.
    pub fn between(saved: &AppearancePreferences, wanted: &AppearancePreferences) -> Self {
        fn change<T: PartialEq>(saved: T, wanted: T) -> Option<T> {
            (saved != wanted).then_some(wanted)
        }
        let (style, next) = (saved.visuals, wanted.visuals);
        Self {
            visuals: StyleEdits {
                style: change(style.style, next.style),
                density: change(style.density, next.density),
                corners: change(style.corners, next.corners),
                frame_border: change(style.frame_border, next.frame_border),
                bar_and_dock: change(style.bar_and_dock, next.bar_and_dock),
            },
            typography: FontEdits {
                interface: change(saved.typography.interface, wanted.typography.interface),
                monospace: change(saved.typography.monospace, wanted.typography.monospace),
            },
            icons: IconEdits {
                treatment: change(saved.icons.treatment, wanted.icons.treatment),
                folder: change(saved.icons.folder, wanted.icons.folder),
                apps: change(saved.icons.apps, wanted.icons.apps),
            },
            cursor: CursorEdits {
                family: change(saved.cursor.family, wanted.cursor.family),
                size: change(saved.cursor.size, wanted.cursor.size),
            },
            text_size: change(saved.text_size, wanted.text_size),
            reduced_motion: change(saved.reduced_motion, wanted.reduced_motion),
            lock_layout: change(saved.lock_layout, wanted.lock_layout),
            lock_card_timeout: change(saved.lock_card_timeout, wanted.lock_card_timeout),
            lock_card_reveal: change(saved.lock_card_reveal, wanted.lock_card_reveal),
            lock_clock_dim: change(saved.lock_clock_dim, wanted.lock_clock_dim),
            lock_hide_clock: change(saved.lock_hide_clock, wanted.lock_hide_clock),
        }
    }

    pub fn apply(&self, to: &mut AppearancePreferences) {
        self.visuals.apply(&mut to.visuals);
        self.typography.apply(&mut to.typography);
        self.icons.apply(&mut to.icons);
        self.cursor.apply(&mut to.cursor);
        if let Some(size) = self.text_size {
            to.text_size = size;
        }
        if let Some(reduced) = self.reduced_motion {
            to.reduced_motion = reduced;
        }
        to.lock_layout = self.lock_layout.unwrap_or(to.lock_layout);
        to.lock_card_timeout = self.lock_card_timeout.unwrap_or(to.lock_card_timeout);
        to.lock_card_reveal = self.lock_card_reveal.unwrap_or(to.lock_card_reveal);
        to.lock_clock_dim = self.lock_clock_dim.unwrap_or(to.lock_clock_dim);
        to.lock_hide_clock = self.lock_hide_clock.unwrap_or(to.lock_hide_clock);
    }
}

/// The applied theme and its background, even when a different image covers
/// that background.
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
    Plain(wallpaper::Plain),
    Pixels(wallpaper::Info),
}

impl AppearanceIdentity {
    /// The background to mark as selected in a list of theme backgrounds.
    pub fn selected_background(&self) -> Option<&str> {
        match &self.wallpaper {
            WallpaperSource::BuiltIn { choice, in_theme } => in_theme.then(|| choice.background_filename()),
            WallpaperSource::Plain(_) => None,
            WallpaperSource::Pixels(info) => match info.origin {
                wallpaper::Origin::Bundled if self.background_revision.as_ref() == Some(&info.revision) => {
                    self.background.as_deref()
                }
                _ => None,
            },
        }
    }
}

impl ActiveTheme {
    /// Combine the applied theme with the wallpaper the desktop draws.
    pub fn identity(&self, pixels: Option<&wallpaper::Info>, shipped_backgrounds: &[String]) -> AppearanceIdentity {
        let choice = self.builtin_wallpaper;
        AppearanceIdentity {
            theme_id: self.theme_id.clone(),
            background: self.background.clone(),
            background_revision: self.background_revision.clone(),
            wallpaper: match (pixels, self.wallpaper.plain) {
                (Some(info), _) => WallpaperSource::Pixels(info.clone()),
                (None, Some(plain)) => WallpaperSource::Plain(plain.kind),
                (None, None) => WallpaperSource::BuiltIn {
                    choice,
                    in_theme: shipped_backgrounds
                        .iter()
                        .any(|name| name == choice.background_filename()),
                },
            },
        }
    }
}
