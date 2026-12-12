// SPDX-License-Identifier: MIT
//! The person's saved appearance, `appearance.json`: the one definition of
//! what the file holds, the built-in theme and background each choice stands
//! for, and the two ways the file is read.
//!
//! A save reads the file with the strict decoder, which is
//! [`AppearancePreferences`]'s own `Deserialize`, and refuses a file it
//! cannot take whole. A program that only shows what was saved reads it with
//! [`AppearancePreferences::read_lenient`], and says with a [`Leniency`] how
//! its reading differs.

use crate::{ActiveTheme, Appearance, SCHEMA_VERSION, builtin, wallpaper};
use serde::de::{self, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

const FIELDS: &[&str] = &["schema_version", "theme", "wallpaper", "studio", "reduced_motion"];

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

    fn of_background(background: &str) -> Option<Self> {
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

/// Strict schema-1 on-disk model for `$XDG_CONFIG_HOME/crowbaros/appearance.json`.
///
/// Its `Deserialize` is the strict decoder: it refuses a field the schema
/// does not name, a field given twice, a missing field other than the
/// wallpaper, and a theme or wallpaper that is none of the built-in names. It
/// does not check the schema version: the reader does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppearancePreferences {
    pub schema_version: u32,
    pub theme: Theme,
    #[serde(default)]
    pub wallpaper: Wallpaper,
    pub studio: bool,
    pub reduced_motion: bool,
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
        }
    }
}

/// What a lenient reader does with a field the schema does not name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnnamedFields {
    /// The file is not read, as the strict decoder has it.
    Refused,
    /// The field is passed over and the rest is read.
    PassedOver,
}

/// What a lenient reader takes as the wallpaper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WallpaperText {
    /// What the strict decoder takes: one of the built-in names.
    BuiltIn,
    /// Any text. One that is no built-in name reads as the default wallpaper.
    Any,
}

/// Where a lenient reader looks for the wallpaper in a file that is a JSON
/// array of the fields' values and not an object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrayOrder {
    /// Third, where the strict decoder looks: the version, the theme, the
    /// wallpaper, Studio Mode, reduced motion. All five must be there.
    WallpaperThird,
    /// Last, after reduced motion, and it may be left out.
    WallpaperLast,
}

/// How one lenient reader's reading differs from the strict decoder's. The
/// readers do not agree, so each says here what it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Leniency {
    pub unnamed_fields: UnnamedFields,
    pub wallpaper: WallpaperText,
    pub array: ArrayOrder,
}

impl AppearancePreferences {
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

    /// Reads a saved appearance from the file's bytes as a reader with
    /// `leniency` does. None for anything that reader does not take, a
    /// schema version other than [`SCHEMA_VERSION`] included.
    pub fn read_lenient(bytes: &[u8], leniency: Leniency) -> Option<Self> {
        let mut json = serde_json::Deserializer::from_slice(bytes);
        let saved = lenient(&mut json, leniency).ok()?;
        json.end().ok()?;
        saved.of_this_schema()
    }

    /// Reads a saved appearance as [`Self::read_lenient`] does, from the
    /// file's JSON as another program parsed it.
    pub fn read_lenient_value(json: serde_json::Value, leniency: Leniency) -> Option<Self> {
        lenient(json, leniency).ok()?.of_this_schema()
    }

    fn of_this_schema(self) -> Option<Self> {
        (self.schema_version == SCHEMA_VERSION).then_some(self)
    }

    /// The saved appearance that goes with `active`, written beside it when a
    /// theme is applied: its family as the theme, the built-in wallpaper its
    /// background is, and its Studio Mode. Reduced motion is `previous`'s,
    /// and so is the wallpaper where the background is no built-in one.
    pub(crate) fn beside(active: &ActiveTheme, previous: Option<&Self>) -> Self {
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
        }
    }
}

fn lenient<'de, D: Deserializer<'de>>(json: D, leniency: Leniency) -> Result<AppearancePreferences, D::Error> {
    json.deserialize_struct("AppearancePreferences", FIELDS, Lenient(leniency))
}

struct Lenient(Leniency);

impl Lenient {
    fn wallpaper_in_object<'de, A: MapAccess<'de>>(&self, object: &mut A) -> Result<Wallpaper, A::Error> {
        match self.0.wallpaper {
            WallpaperText::BuiltIn => object.next_value(),
            WallpaperText::Any => Ok(object.next_value::<String>()?.parse().unwrap_or_default()),
        }
    }

    fn wallpaper_in_array<'de, A: SeqAccess<'de>>(&self, array: &mut A) -> Result<Wallpaper, A::Error> {
        Ok(match self.0.wallpaper {
            WallpaperText::BuiltIn => array.next_element()?,
            WallpaperText::Any => array
                .next_element::<String>()?
                .map(|text| text.parse().unwrap_or_default()),
        }
        .unwrap_or_default())
    }
}

fn once<T, E: de::Error>(slot: &mut Option<T>, name: &'static str, value: T) -> Result<(), E> {
    match slot.replace(value) {
        Some(_) => Err(E::duplicate_field(name)),
        None => Ok(()),
    }
}

fn held<'de, T: Deserialize<'de>, A: SeqAccess<'de>>(array: &mut A, place: usize) -> Result<T, A::Error> {
    array
        .next_element()?
        .ok_or_else(|| de::Error::invalid_length(place, &"struct AppearancePreferences with 5 elements"))
}

impl<'de> Visitor<'de> for Lenient {
    type Value = AppearancePreferences;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("struct AppearancePreferences")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut object: A) -> Result<Self::Value, A::Error> {
        let (mut schema_version, mut theme, mut wallpaper, mut studio, mut reduced_motion) =
            (None, None, None, None, None);
        while let Some(name) = object.next_key::<String>()? {
            match name.as_str() {
                "schema_version" => once(&mut schema_version, "schema_version", object.next_value()?)?,
                "theme" => once(&mut theme, "theme", object.next_value()?)?,
                "wallpaper" => once(&mut wallpaper, "wallpaper", self.wallpaper_in_object(&mut object)?)?,
                "studio" => once(&mut studio, "studio", object.next_value()?)?,
                "reduced_motion" => once(&mut reduced_motion, "reduced_motion", object.next_value()?)?,
                _ if self.0.unnamed_fields == UnnamedFields::PassedOver => {
                    object.next_value::<IgnoredAny>()?;
                }
                unnamed => return Err(de::Error::unknown_field(unnamed, FIELDS)),
            }
        }
        Ok(AppearancePreferences {
            schema_version: schema_version.ok_or_else(|| de::Error::missing_field("schema_version"))?,
            theme: theme.ok_or_else(|| de::Error::missing_field("theme"))?,
            wallpaper: wallpaper.unwrap_or_default(),
            studio: studio.ok_or_else(|| de::Error::missing_field("studio"))?,
            reduced_motion: reduced_motion.ok_or_else(|| de::Error::missing_field("reduced_motion"))?,
        })
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut array: A) -> Result<Self::Value, A::Error> {
        let schema_version = held(&mut array, 0)?;
        let theme = held(&mut array, 1)?;
        let (wallpaper, studio, reduced_motion) = match self.0.array {
            ArrayOrder::WallpaperThird => {
                let wallpaper = self.wallpaper_in_array(&mut array)?;
                (wallpaper, held(&mut array, 3)?, held(&mut array, 4)?)
            }
            ArrayOrder::WallpaperLast => {
                let (studio, reduced_motion) = (held(&mut array, 2)?, held(&mut array, 3)?);
                (self.wallpaper_in_array(&mut array)?, studio, reduced_motion)
            }
        };
        Ok(AppearancePreferences {
            schema_version,
            theme,
            wallpaper,
            studio,
            reduced_motion,
        })
    }
}
