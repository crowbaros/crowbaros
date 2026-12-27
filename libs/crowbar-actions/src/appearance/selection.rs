// SPDX-License-Identifier: MIT

use super::{AppearancePaths, PersonalPicture, SaveResult, pictures, revision, store::finish};
use crate::ActionError;
use crowbar_theme::{
    Theme, ThemeStore, images,
    preferences::PreferenceEdits,
    store::{AppearanceLock, DesktopChange, SavedAppearance, WallpaperEdit, releases::ReleaseRef},
    wallpaper::{self, Plain, SetupEdits, Source},
};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WallpaperChange {
    /// One of the theme's own backgrounds, by filename.
    Background(String),
    /// The background after this one in the theme's list. Refused while a wallpaper is pinned.
    Next,
    /// Return to the theme's own background and follow the theme again. Refused while it is on show.
    Follow,
    /// The person's own picture, which stays when the theme changes.
    Personal(PersonalPicture),
    /// Any wallpaper of [`wallpapers`](super::wallpapers()). The theme stays as it is, and so does whether
    /// the wallpaper stays when the theme changes.
    Picture(Source),
    /// The theme's colors, drawn without a picture.
    Plain(Plain),
}

impl From<String> for WallpaperChange {
    fn from(name: String) -> Self {
        match name.as_str() {
            "@solid" => Self::Plain(Plain::Solid),
            "@gradient" => Self::Plain(Plain::Gradient),
            _ => name.parse().map_or(Self::Background(name), Self::Picture),
        }
    }
}

/// One of a theme's backgrounds, read and encoded for the desktop.
pub(super) struct Background {
    pub(super) name: String,
    pub(super) digest: [u8; 32],
    pub(super) pixels: Vec<u8>,
    source: PathBuf,
}

impl Background {
    pub(super) fn stage(store: &ThemeStore, theme: &Theme, name: &str) -> Result<Self, ActionError> {
        if !theme.backgrounds.iter().any(|listed| listed == name) {
            return Err(ActionError::invalid_input(
                "This background does not belong to the theme.",
            ));
        }
        let source = store
            .resolve_background_path(theme, Some(name))
            .ok_or_else(|| ActionError::invalid_input("Theme background is missing."))?;
        let bytes = images::read(&source).map_err(ActionError::io)?;
        let (digest, pixels) = pictures::catalog_pixels(bytes)?;
        if source.starts_with(store.releases_dir()) {
            let accepted = |installed: crowbar_theme::store::releases::Installation| {
                source.starts_with(&installed.root)
                    && installed
                        .selection
                        .current
                        .is_none_or(|item| item.wallpapers.contains(&ReleaseRef::wallpaper_digest(name, &digest)))
            };
            let installed = store.release_id(theme).and_then(|id| store.installation(id));
            if !installed.is_some_and(accepted) {
                return Err(ActionError::conflict(
                    "The installed wallpaper changed. Restore the accepted release.",
                ));
            }
        }
        Ok(Self {
            name: name.to_owned(),
            digest,
            pixels,
            source,
        })
    }

    fn is_unchanged(&self, store: &ThemeStore, theme: &Theme) -> bool {
        store.resolve_background_path(theme, Some(&self.name)).as_ref() == Some(&self.source)
            && images::read(&self.source).is_ok_and(|bytes| <[u8; 32]>::from(Sha256::digest(bytes)) == self.digest)
    }
}

pub(super) enum Picture {
    Keep,
    Builtin,
    Background(Background),
    Personal(PersonalPicture),
    Listed(Box<Theme>, Source, Background),
    Own(Source, PersonalPicture),
    Plain(Plain),
}

pub(super) fn draws_its_picture(store: &ThemeStore, saved: &SavedAppearance, theme: &Theme) -> bool {
    saved.wallpaper_info().is_none()
        && saved.wallpaper().plain.is_none()
        && saved.shows_edition(theme)
        && saved
            .background()
            .is_none_or(|name| store.shipped_backgrounds(theme).iter().any(|shipped| shipped == name))
}

/// The background a theme is shown with unless another is chosen: the one the person last had with
/// it, or its first.
pub(super) fn usual_background<'a>(saved: &SavedAppearance, theme: &'a Theme) -> Option<&'a str> {
    let first = || theme.backgrounds.first().map(String::as_str);
    saved.background_for(theme).or_else(first)
}

/// The background an open theme starts from: its usual one, or none while the desktop has another
/// wallpaper that applying the theme leaves alone. Under a pinned wallpaper it is the usual one.
pub(super) fn own_background<'a>(saved: &SavedAppearance, theme: &'a Theme) -> Option<&'a str> {
    let left_alone = !saved.wallpaper_pinned() && stays(saved, Some(&theme.id));
    usual_background(saved, theme).filter(|_| !left_alone)
}

/// What a change will show, prepared from the saved desktop before the writer is taken.
pub(super) struct Selection {
    pub(super) saved: SavedAppearance,
    /// The theme to apply, or none to leave the applied one.
    pub(super) theme: Option<Theme>,
    pub(super) picture: Picture,
}

impl Selection {
    pub(super) fn stage(
        paths: &AppearancePaths,
        theme: Option<&str>,
        wallpaper: Option<&WallpaperChange>,
        keep: bool,
    ) -> Result<Self, ActionError> {
        let store = paths.theme_store();
        let saved = store.display_appearance().map_err(revision::store_error)?;
        let theme = theme.map(|id| listed(&store, id)).transpose()?;
        let picture = match (wallpaper, &theme) {
            (Some(WallpaperChange::Personal(picture)), _) => Picture::Personal(picture.clone()),
            (Some(WallpaperChange::Plain(kind)), _) => Picture::Plain(*kind),
            (Some(WallpaperChange::Picture(source)), _) => chosen(paths, &store, source)?,
            (None, None) => Picture::Keep,
            (None, Some(theme)) if keep || stays(&saved, Some(&theme.id)) => Picture::Keep,
            (None, Some(theme)) if draws_its_picture(&store, &saved, theme) => Picture::Keep,
            (wallpaper, Some(theme)) => own_picture(&store, &saved, theme, wallpaper)?,
            (wallpaper, None) => {
                let applied = store.get_theme(saved.theme_id()).ok_or_else(|| {
                    ActionError::conflict("The applied theme is no longer in the library. Choose a theme first.")
                })?;
                if matches!(wallpaper, Some(WallpaperChange::Follow)) && !stays(&saved, Some(&applied.id)) {
                    return Err(ActionError::invalid_input(
                        "The desktop shows the theme's own wallpaper already.",
                    ));
                }
                own_picture(&store, &saved, &applied, wallpaper)?
            }
        };
        Ok(Self { saved, theme, picture })
    }

    /// Whether the saved desktop and the theme's files are still those this was prepared from.
    pub(super) fn is_current(&self, store: &ThemeStore, lock: &AppearanceLock) -> bool {
        if let Picture::Listed(theme, _, background) = &self.picture
            && (store.get_theme(&theme.id).as_ref() != Some(theme.as_ref()) || !background.is_unchanged(store, theme))
        {
            return false;
        }
        if self.theme.is_none() && !matches!(self.picture, Picture::Builtin | Picture::Background(_)) {
            return true;
        }
        let id = self.theme.as_ref().map_or(self.saved.theme_id(), |theme| &theme.id);
        let Some(entry) = store.library_theme(id) else {
            return false;
        };
        let current = entry.theme;
        revision::same_look(&self.saved, lock.current())
            && self
                .theme
                .as_ref()
                .is_none_or(|theme| !entry.hidden && *theme == current)
            && match &self.picture {
                Picture::Background(background) => background.is_unchanged(store, &current),
                _ => true,
            }
    }

    pub(super) fn publish(
        &self,
        paths: &AppearancePaths,
        mut lock: AppearanceLock,
        edits: &PreferenceEdits,
        setup: SetupEdits,
    ) -> Result<SaveResult, ActionError> {
        let preferences = (!edits.is_empty()).then(|| {
            let mut preferences = *lock.current().preferences();
            edits.apply(&mut preferences);
            preferences
        });
        let wallpaper = match &self.picture {
            Picture::Keep => WallpaperEdit::Keep,
            Picture::Builtin => WallpaperEdit::Builtin,
            Picture::Background(background) => WallpaperEdit::Background {
                name: &background.name,
                pixels: &background.pixels,
            },
            Picture::Personal(picture) => WallpaperEdit::Personal(&picture.0),
            Picture::Listed(_, source, background) => WallpaperEdit::Picture {
                source,
                pixels: &background.pixels,
            },
            Picture::Own(source, picture) => WallpaperEdit::Picture {
                source,
                pixels: &picture.0,
            },
            Picture::Plain(kind) => WallpaperEdit::Plain(*kind),
        };
        let changed = lock
            .publish(DesktopChange {
                theme: self.theme.as_ref(),
                wallpaper,
                setup,
                preferences,
                ..DesktopChange::default()
            })
            .map_err(revision::store_error)?;
        Ok(finish(paths, lock, changed, false))
    }
}

pub(super) fn stays(saved: &SavedAppearance, theme: Option<&str>) -> bool {
    let shown = saved.wallpaper();
    let bundled = |info: &wallpaper::Info| info.origin == wallpaper::Origin::Bundled;
    let is_own = shown.source.is_none() && saved.wallpaper_info().is_none_or(bundled);
    shown.keep || shown.plain.is_some() || (theme == Some(saved.theme_id()) && !is_own)
}

fn chosen(paths: &AppearancePaths, store: &ThemeStore, source: &Source) -> Result<Picture, ActionError> {
    let Source::Theme { id, file } = source else {
        return Ok(Picture::Own(
            source.clone(),
            PersonalPicture::read(&paths.own_wallpaper(source)?)?,
        ));
    };
    let theme = listed(store, id)?;
    let background = Background::stage(store, &theme, file)?;
    Ok(Picture::Listed(Box::new(theme), source.clone(), background))
}

fn listed(store: &ThemeStore, id: &str) -> Result<Theme, ActionError> {
    let entry = store
        .library_theme(id)
        .ok_or_else(|| ActionError::invalid_input("Theme not found."))?;
    if entry.hidden {
        return Err(ActionError::invalid_input(
            "This theme was deleted. Restore it before applying it.",
        ));
    }
    Ok(entry.theme)
}

fn own_picture(
    store: &ThemeStore,
    saved: &SavedAppearance,
    theme: &Theme,
    wallpaper: Option<&WallpaperChange>,
) -> Result<Picture, ActionError> {
    let shown = saved.background_for(theme);
    let first = theme.backgrounds.first().map(String::as_str);
    let name = match wallpaper {
        Some(WallpaperChange::Background(name)) => Some(name.as_str()),
        Some(WallpaperChange::Next) => {
            if saved.wallpaper_pinned() {
                return Err(ActionError::conflict(
                    "The wallpaper is pinned. Follow the theme wallpaper before choosing the next one.",
                ));
            }
            let after = shown.and_then(|name| theme.backgrounds.iter().position(|listed| listed == name));
            let next = after
                .and_then(|index| theme.backgrounds.get(index + 1))
                .map(String::as_str);
            Some(
                next.or(first)
                    .ok_or_else(|| ActionError::invalid_input("This theme has no backgrounds."))?,
            )
        }
        _ => usual_background(saved, theme),
    };
    name.map_or(Ok(Picture::Builtin), |name| {
        Background::stage(store, theme, name).map(Picture::Background)
    })
}
