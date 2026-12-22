// SPDX-License-Identifier: MIT

use super::{CatalogBackground, ChangeSource, Design, MAX_JSON_BYTES, SavedAppearance, ThemeStore, files, invalid};
use crate::{
    Appearance, Theme,
    cursor::{Choices, Cursor},
    icons::{Adjustments, Icons},
    personalization::Accent,
    preferences::Wallpaper,
    style::StyleSettings,
    typography::{FontPair, Typography},
    validate_filename, validate_label, validate_slug, wallpaper,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, io};

const FILE: &str = "appearance-profiles.json";
const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Profiles {
    schema_version: u32,
    profiles: Vec<AppearanceProfile>,
}

/// A named selection and the adjustments for just that design, underneath any global locks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppearanceProfile {
    pub name: String,
    pub theme_id: String,
    pub theme_name: String,
    pub personal_theme: bool,
    pub tone: Appearance,
    pub visuals: StyleSettings,
    pub accent: Option<Accent>,
    pub fonts: FontPair,
    pub icons: Adjustments,
    pub cursor: Choices,
    pub background: Option<String>,
    pub wallpaper: Option<Wallpaper>,
}

/// The choices a profile would publish on this desktop, before loading any new pixels.
#[derive(Debug, PartialEq, Eq)]
pub struct ProfilePlan {
    profile: AppearanceProfile,
    theme: Theme,
    next: SavedAppearance,
}

impl AppearanceProfile {
    pub const LIMIT: usize = 128;
    pub const NAME_LIMIT: usize = 64;

    fn valid_name(name: &str) -> bool {
        validate_label(name).is_ok()
            && name == name.trim()
            && !name.starts_with('-')
            && name.chars().count() <= Self::NAME_LIMIT
    }

    fn validate(&self) -> io::Result<()> {
        if !Self::valid_name(&self.name)
            || (self.wallpaper.is_none() && self.background.is_some())
            || validate_slug(&self.theme_id).is_err()
            || validate_label(&self.theme_name).is_err()
            || self
                .background
                .as_ref()
                .is_some_and(|file| validate_filename(file).is_err() || file.contains(char::is_control))
        {
            return Err(invalid("Invalid appearance profile."));
        }
        Ok(())
    }

    fn capture(name: String, saved: &SavedAppearance) -> Self {
        let artwork = saved.profile_wallpaper();
        Self {
            name,
            theme_id: saved.theme_id().to_owned(),
            theme_name: saved.design.theme_name.clone(),
            personal_theme: saved.personal_theme(),
            tone: saved.tone(),
            visuals: saved.personalization.visuals,
            accent: saved.accents().adjustment,
            fonts: saved.typography().adjustment,
            icons: saved.icons().adjustment,
            cursor: saved.cursor().adjustment,
            background: artwork.and_then(|(_, file)| file.map(str::to_owned)),
            wallpaper: artwork.map(|(wallpaper, _)| wallpaper),
        }
    }

    pub fn variant_label(&self) -> &'static str {
        super::super::collection::variant_label(&self.theme_id, self.tone, self.personal_theme)
    }

    /// Resolve a catalog ID and origin against the current edition and the person's current preferences.
    pub fn plan(&self, store: &ThemeStore, current: &SavedAppearance) -> io::Result<ProfilePlan> {
        let theme = store
            .theme_at_origin(&self.theme_id, self.personal_theme)
            .filter(|theme| theme.appearance == self.tone)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!(
                        "{} is unavailable. Restore the original theme and variant.",
                        self.theme_name
                    ),
                )
            })?;
        let mut next = current.clone();
        next.design = Design::from(&theme);
        next.generation = current.generation.saturating_add(1);
        next.source = ChangeSource::Profile;
        let choices = &mut next.personalization;
        choices.visuals = self.visuals;
        choices.set_accent(&theme, self.accent);
        choices.set_typography(
            &theme,
            Typography {
                adjustment: self.fonts,
                ..choices.typography(&theme)
            },
        );
        choices.set_icons(
            &theme,
            Icons {
                adjustment: self.icons,
                ..choices.icons(&theme)
            },
        );
        choices.set_cursor(
            &theme,
            Cursor {
                adjustment: self.cursor,
                ..choices.cursor(&theme)
            },
        );
        choices.check_capacity()?;
        choices.validate()?;
        let switched = !next.same_design(current);
        next.resolve_apps(store, &Default::default(), |_| switched)?;
        let keeps_catalog_wallpaper = !switched
            && self.background.is_some()
            && current
                .profile_wallpaper()
                .is_some_and(|(_, file)| file == self.background.as_deref());
        if let Some(wallpaper) = self.wallpaper {
            if !current.wallpaper_pinned() && !keeps_catalog_wallpaper {
                next.artwork.picture = None;
            }
            if !keeps_catalog_wallpaper {
                next.artwork.wallpaper = match self.background.as_deref() {
                    Some(file) => Wallpaper::of_background(file).unwrap_or(next.artwork.wallpaper),
                    None => wallpaper,
                };
            }
        }
        if (self.wallpaper.is_some() || switched) && !keeps_catalog_wallpaper {
            next.background = CatalogBackground {
                filename: self.background.clone().or_else(|| {
                    next.matches_theme(&next.preferences().theme.builtin())
                        .then(|| next.artwork.wallpaper.background_filename().to_owned())
                }),
                revision: None,
                bundled: current.wallpaper_pinned() && self.background.is_some(),
            };
        }
        Ok(ProfilePlan {
            profile: self.clone(),
            theme,
            next,
        })
    }
}

impl ProfilePlan {
    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    pub fn choice(&self) -> &SavedAppearance {
        &self.next
    }
}

impl ThemeStore {
    /// Read named combinations independently of revision retention, without creating a store.
    pub fn appearance_profiles(&self) -> io::Result<Vec<AppearanceProfile>> {
        let Some(bytes) = files::read(&self.config_dir().join(FILE), MAX_JSON_BYTES)? else {
            return Ok(Vec::new());
        };
        let Profiles {
            schema_version,
            profiles,
        } = serde_json::from_slice(&bytes).map_err(|_| invalid("Cannot read the saved appearance profiles."))?;
        if schema_version != VERSION || profiles.len() > AppearanceProfile::LIMIT {
            return Err(invalid("Invalid or unsupported appearance profiles."));
        }
        let mut names = BTreeSet::new();
        for profile in &profiles {
            profile.validate()?;
            if !names.insert(profile.name.to_lowercase()) {
                return Err(invalid("Duplicate appearance profile names."));
            }
        }
        Ok(profiles)
    }
}

impl AppearanceProfile {
    pub(super) fn save(store: &ThemeStore, current: &SavedAppearance, name: &str) -> io::Result<Self> {
        if !AppearanceProfile::valid_name(name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Choose a name of 1 to 64 characters without a leading dash, outer spaces or control characters.",
            ));
        }
        let mut profiles = store.appearance_profiles()?;
        let key = name.to_lowercase();
        if profiles.iter().any(|item| item.name.to_lowercase() == key) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "That profile name is taken. Choose another name.",
            ));
        }
        if profiles.len() >= AppearanceProfile::LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The profile library is full.",
            ));
        }
        let profile = Self::capture(name.to_owned(), current);
        profile.validate()?;
        profiles.push(profile.clone());
        let bytes = serde_json::to_vec(&Profiles {
            schema_version: VERSION,
            profiles,
        })?;
        if bytes.len() as u64 > MAX_JSON_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The profile library is full.",
            ));
        }
        files::replace(&store.config_dir().join(FILE), &bytes)?;
        Ok(profile)
    }
}

impl ProfilePlan {
    pub(super) fn checked_choice(
        self,
        store: &ThemeStore,
        current: &SavedAppearance,
        pixels: Option<&[u8]>,
    ) -> io::Result<SavedAppearance> {
        if current.revision() != self.next.revision()
            || !store.appearance_profiles()?.contains(&self.profile)
            || self.profile.plan(store, current)? != self
        {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "The desktop, profile or theme changed. Compare again before applying.",
            ));
        }
        let ProfilePlan {
            profile,
            theme,
            mut next,
        } = self;
        if pixels.is_some() != (profile.background.is_some() && !current.wallpaper_pinned()) {
            let keeps_current_wallpaper = pixels.is_none()
                && profile.background.is_some()
                && !current.wallpaper_pinned()
                && next.profile_wallpaper() == current.profile_wallpaper();
            if !keeps_current_wallpaper {
                return Err(invalid("The selected profile and its wallpaper do not match."));
            }
        }
        if let Some(bytes) = pixels {
            let (info, _) = wallpaper::decode(bytes).map_err(invalid)?;
            if info.origin != wallpaper::Origin::Bundled
                || !profile
                    .background
                    .as_ref()
                    .is_some_and(|file| theme.backgrounds.contains(file))
            {
                return Err(invalid("This profile needs the selected theme wallpaper."));
            }
            next.background.revision = Some(info.revision);
            next.background.bundled = true;
        }
        Ok(next)
    }
}
