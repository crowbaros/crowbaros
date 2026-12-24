// SPDX-License-Identifier: MIT
//! Reads what version 2 saved. Nothing else knows its shape.

use super::{
    Application, Loaded, MAX_JSON_BYTES, SavedAppearance, Source,
    backdrop::{Background, Picture, SavedWallpaper},
    desktop::{Desktop, ThemeSnapshot},
    earlier, files, invalid,
};
use crate::{
    Appearance, Theme, ThemeColors, builtin,
    color::Rgb,
    contrast_ratio,
    cursor::{self, Cursor},
    details::Details,
    ensure_contrast, from_rgb,
    icons::{FolderColor, IconStyle, Treatment},
    preferences::{AppearancePreferences, Wallpaper},
    style::{Shadow, Style, StyleSettings},
    typography::{Font, Interface, Monospace, TextSize, Typography, Weight},
};
use serde::Deserialize;
use std::{collections::BTreeMap, io, path::Path};

pub(super) const VERSION: u32 = 2;

const STUDIO: ThemeColors = ThemeColors {
    details: Details::LINKED,
    canvas: 0x111111,
    surface: 0x212121,
    surface_elevated: 0x2b2b2b,
    text: 0xe5e5e5,
    muted: 0xb8b8b8,
    line: 0x767676,
    accent: 0xe5e5e5,
    on_accent: 0x111111,
    focus: 0xe5e5e5,
    danger: 0xef9fa5,
    warning: 0xe5c07b,
    success: 0x98c379,
    ansi: [
        0x858585, 0xd46a6a, 0x7cb885, 0xd4b66a, 0x7a9ec2, 0xb084b8, 0x6fb3b8, 0xc8c8c8, 0x959595, 0xe88787, 0x98d1a1,
        0xe8cd87, 0x99bae0, 0xc9a0d1, 0x8fd1d6, 0xe5e5e5,
    ],
};

#[derive(Deserialize)]
struct Head {
    revision: u64,
    record: String,
}

#[derive(Deserialize)]
struct Record {
    revision: u64,
    last_reset: u64,
    from_agent: bool,
    design: Design,
    background: Option<OldBackground>,
    #[serde(default)]
    personalization: Personalization,
    artwork: Artwork,
    studio: bool,
    reduced_motion: bool,
    #[serde(default)]
    high_contrast: bool,
    #[serde(default)]
    text_size: TextSize,
}

#[derive(Deserialize)]
struct Design {
    theme_id: String,
    personal_theme: bool,
    theme_name: String,
    appearance: Appearance,
    colors: ThemeColors,
}

#[derive(Deserialize)]
struct OldBackground {
    filename: Option<String>,
    revision: Option<String>,
}

#[derive(Deserialize)]
struct Artwork {
    wallpaper: Wallpaper,
    picture: Option<Picture>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Personalization {
    apps: BTreeMap<String, AppSelection>,
    visuals: Visuals,
    fonts: BTreeMap<String, Fonts>,
    cursors: BTreeMap<String, Pointer>,
    icons: Icons,
    locked_accent: Option<Rgb>,
    accents: BTreeMap<String, Rgb>,
}

#[derive(Deserialize)]
struct AppSelection {
    choice: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Visuals {
    style: String,
    effects: String,
    #[serde(flatten)]
    kept: BTreeMap<String, serde_json::Value>,
}

#[derive(Default, Deserialize)]
struct Fonts {
    interface: Option<OldFont<Interface>>,
    monospace: Option<OldFont<Monospace>>,
}

#[derive(Clone, Copy, Deserialize)]
struct OldFont<F> {
    family: F,
    weight: Weight,
}

impl<F> From<OldFont<F>> for Font<F> {
    fn from(OldFont { family, weight }: OldFont<F>) -> Self {
        Self { family, weight }
    }
}

#[derive(Default, Deserialize)]
struct Pointer {
    family: Option<cursor::Family>,
    size: Option<cursor::Size>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Icons {
    locked: Option<IconStyle>,
    themes: BTreeMap<String, IconAdjustment>,
}

#[derive(Default, Deserialize)]
struct IconAdjustment {
    treatment: Option<Treatment>,
    folder: Option<FolderColor>,
}

pub(super) fn read(head: &[u8], dir: &Path) -> io::Result<Loaded> {
    let damaged = |_| invalid("The saved appearance is damaged.");
    let Head { revision, record } = serde_json::from_slice(head).map_err(damaged)?;
    if !files::valid_digest(&record) {
        return Err(invalid("Invalid appearance record ID."));
    }
    let bytes = files::checked(&dir.join(earlier::revision_name(&record)), &record, MAX_JSON_BYTES)?;
    let saved: Record = serde_json::from_slice(&bytes).map_err(damaged)?;
    if saved.revision != revision {
        return Err(invalid("The saved appearance does not match the active revision."));
    }
    Ok(Loaded {
        opted_out: saved.opted_out(),
        saved: saved.convert(),
        source: Source::Earlier(earlier::Record {
            head: head.to_vec(),
            id: record,
            bytes,
        }),
    })
}

pub(in crate::store) fn favorites(bytes: &[u8]) -> Option<Vec<String>> {
    #[derive(Deserialize)]
    struct Favorite {
        id: String,
    }

    let mut ids: Vec<String> = Vec::new();
    for Favorite { id } in serde_json::from_slice::<Vec<Favorite>>(bytes).ok()? {
        if crate::validate_slug(&id).is_ok() && !ids.contains(&id) {
            ids.push(id);
        }
    }
    Some(ids)
}

impl Record {
    fn opted_out(&self) -> Vec<Application> {
        [("foot", Application::Foot), ("ghostty", Application::Ghostty)]
            .into_iter()
            .filter(|(name, _)| {
                let selection = self.personalization.apps.get(*name);
                selection.is_some_and(|app| app.choice == "leave-unchanged")
            })
            .map(|(_, app)| app)
            .collect()
    }

    fn convert(self) -> SavedAppearance {
        let own = Desktop {
            preferences: self.preferences(),
            theme: self.theme(),
            wallpaper: SavedWallpaper {
                background: self.background.and_then(|chosen| {
                    Some(Background {
                        filename: chosen.filename?,
                        revision: chosen.revision,
                    })
                }),
                builtin: self.artwork.wallpaper,
                picture: self.artwork.picture,
            },
        };
        let replacement = match (self.high_contrast, self.studio) {
            (true, true) => Some(high_contrast_studio()),
            (true, false) if own.theme.appearance.is_dark() => Some(builtin::high_contrast_dark()),
            (true, false) => Some(builtin::high_contrast_light()),
            (false, true) => Some(Theme {
                colors: STUDIO,
                ..builtin::nullkeel_mono()
            }),
            (false, false) => None,
        };
        let mut saved = SavedAppearance {
            revision: self.revision,
            last_reset: self.last_reset,
            from_agent: self.from_agent,
            desktop: own,
            ..SavedAppearance::default()
        };
        saved.note_choice();
        if let Some(theme) = replacement {
            let own = saved.desktop.clone();
            saved.desktop.stand_in(&theme);
            saved.desktop.preferences.reduced_motion |= self.high_contrast;
            if self.studio {
                saved.desktop.preferences.icons.folder = FolderColor::Neutral;
            }
            saved.previous = Some(own);
            saved.note_choice();
        }
        saved
    }

    fn key(&self) -> String {
        let origin = if self.design.personal_theme {
            "personal"
        } else {
            "installed"
        };
        format!("{origin}:{}", self.design.theme_id)
    }

    fn theme(&self) -> ThemeSnapshot {
        let choices = &self.personalization;
        let mut colors = self.design.colors.clone();
        if let Some(choice) = choices
            .locked_accent
            .or_else(|| choices.accents.get(&self.key()).copied())
        {
            colors.accent = readable(choice.rgb(), &self.design.colors);
            if colors.accent != self.design.colors.accent {
                colors.on_accent = ensure_contrast(colors.on_accent, colors.accent, 4.5);
            }
        }
        ThemeSnapshot {
            id: self.design.theme_id.clone(),
            name: self.design.theme_name.clone(),
            appearance: self.design.appearance,
            colors,
        }
    }

    fn preferences(&self) -> AppearancePreferences {
        let choices = &self.personalization;
        let key = self.key();
        let fonts = [choices.fonts.get("locked"), choices.fonts.get(&key)];
        let pointers = [choices.cursors.get("locked"), choices.cursors.get(&key)];
        let icons = choices.icons.themes.get(&key);
        AppearancePreferences {
            visuals: choices.visuals.convert(),
            typography: Typography {
                interface: first(fonts, |pair| pair.interface).map_or_default(Font::from),
                monospace: first(fonts, |pair| pair.monospace).map_or_default(Font::from),
            },
            text_size: self.text_size,
            icons: choices.icons.locked.unwrap_or_else(|| IconStyle {
                treatment: icons.and_then(|own| own.treatment).unwrap_or_default(),
                folder: icons.and_then(|own| own.folder).unwrap_or_default(),
            }),
            cursor: Cursor {
                family: first(pointers, |pointer| pointer.family).unwrap_or_default(),
                size: first(pointers, |pointer| pointer.size).unwrap_or_default(),
            },
            reduced_motion: self.reduced_motion,
        }
    }
}

fn high_contrast_studio() -> Theme {
    let mut theme = builtin::high_contrast_dark();
    theme.colors.accent = theme.colors.text;
    theme.colors.focus = theme.colors.text;
    theme
}

fn first<S, T>(sources: [Option<&S>; 2], field: impl Fn(&S) -> Option<T>) -> Option<T> {
    sources.into_iter().flatten().find_map(field)
}

impl Visuals {
    fn convert(&self) -> StyleSettings {
        let kept = serde_json::Value::from_iter(self.kept.clone());
        let mut settings = serde_json::from_value::<StyleSettings>(kept).unwrap_or_default();
        settings.style = match self.style.as_str() {
            "sharp" | "classic" => Style::Sharp,
            "soft" => Style::Soft,
            "minimal" => Style::Minimal,
            _ => Style::Crowbar,
        };
        if self.effects == "minimal" {
            settings.shadow = Shadow::None;
        }
        settings
    }
}

fn readable(accent: u32, colors: &ThemeColors) -> u32 {
    let surfaces = [colors.canvas, colors.surface, colors.surface_elevated];
    let contrast = |ink| {
        surfaces
            .into_iter()
            .map(|ground| contrast_ratio(ink, ground))
            .fold(21., f64::min)
    };
    let repairs = surfaces.into_iter().map(|ground| ensure_contrast(accent, ground, 4.5));
    let grays = (0..=255).map(|v| from_rgb(v, v, v));
    let mut best = accent;
    for ink in [accent].into_iter().chain(repairs).chain([colors.accent]).chain(grays) {
        if contrast(ink) >= 4.5 {
            return ink;
        }
        if contrast(ink) > contrast(best) {
            best = ink;
        }
    }
    best
}

impl Desktop {
    fn stand_in(&mut self, theme: &Theme) {
        self.theme = theme.into();
        let builtin = self.wallpaper.builtin;
        self.wallpaper.choose(theme.backgrounds.first().map(String::as_str));
        self.wallpaper.builtin = builtin;
    }
}
