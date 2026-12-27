// SPDX-License-Identifier: MIT

use super::{AppearancePaths, PersonalPicture, SaveResult, pictures, revision, store::finish};
use crate::ActionError;
use crowbar_theme::{
    Theme, ThemeStore, images,
    preferences::PreferenceEdits,
    store::{AppearanceLock, DesktopChange, LockEdit, SavedAppearance, WallpaperEdit, releases::ReleaseRef},
    wallpaper::{self, Plain, SetupEdits, Source},
};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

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

/// What the lock screen shows. A lock screen that followed the desktop starts from the desktop's fit,
/// dim and tint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockWallpaperChange {
    /// Show what the desktop shows, now and after each change of the desktop.
    FollowDesktop,
    /// Keep what is on show when the desktop changes. This starts from a copy of what the desktop
    /// shows, so nothing visible changes. A lock screen with its own wallpaper keeps it.
    Own,
    /// A background of the theme this change applies, or of the applied one, by filename.
    Background(String),
    /// The person's own picture, without a record of where it came from.
    Personal(PersonalPicture),
    /// Any wallpaper of [`wallpapers`](super::wallpapers()).
    Picture(Source),
    /// The applied theme's colors, drawn without a picture. They stay when the theme changes.
    Plain(Plain),
}

impl From<String> for LockWallpaperChange {
    fn from(name: String) -> Self {
        match name.as_str() {
            "@desktop" => Self::FollowDesktop,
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
            && has_digest(&self.source, &self.digest)
    }
}

fn has_digest(file: &Path, digest: &[u8; 32]) -> bool {
    images::read(file).is_ok_and(|bytes| <[u8; 32]>::from(Sha256::digest(bytes)) == *digest)
}

pub(super) enum Picture {
    Keep,
    Builtin,
    Background(Background),
    Chosen(Chosen),
}

pub(super) enum Chosen {
    Personal(PersonalPicture),
    Listed(Box<Theme>, Source, Background),
    Own(Source, PersonalPicture, [u8; 32]),
    Plain(Plain),
}

impl Chosen {
    fn read(paths: &AppearancePaths, store: &ThemeStore, source: &Source) -> Result<Self, ActionError> {
        let Source::Theme { id, file } = source else {
            let (picture, digest) = PersonalPicture::read_with_digest(&paths.own_wallpaper(source)?)?;
            return Ok(Self::Own(source.clone(), picture, digest));
        };
        Self::of_theme(store, listed(store, id)?, file)
    }

    fn of_theme(store: &ThemeStore, theme: Theme, file: &str) -> Result<Self, ActionError> {
        let background = Background::stage(store, &theme, file)?;
        let source = Source::Theme {
            id: theme.id.clone(),
            file: file.to_owned(),
        };
        Ok(Self::Listed(Box::new(theme), source, background))
    }

    fn is_unchanged(&self, paths: &AppearancePaths, store: &ThemeStore) -> bool {
        match self {
            Self::Listed(theme, _, background) => {
                store.get_theme(&theme.id).as_ref() == Some(theme.as_ref()) && background.is_unchanged(store, theme)
            }
            Self::Own(source, _, digest) => paths.own_wallpaper(source).is_ok_and(|file| has_digest(&file, digest)),
            Self::Personal(_) | Self::Plain(_) => true,
        }
    }
}

enum LockScreen {
    Keep,
    FollowDesktop,
    Own,
    Chosen(Chosen),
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

/// The choices of a change that need no preparation.
#[derive(Default)]
pub(super) struct Edits {
    pub(super) preferences: PreferenceEdits,
    pub(super) setup: SetupEdits,
    pub(super) lock_setup: SetupEdits,
}

/// What a change will show, prepared from the saved desktop before the writer is taken.
pub(super) struct Selection {
    pub(super) saved: SavedAppearance,
    /// The theme to apply, or none to leave the applied one.
    pub(super) theme: Option<Theme>,
    pub(super) picture: Picture,
    lock_screen: LockScreen,
    lock_background_of: Option<String>,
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
            (Some(WallpaperChange::Personal(picture)), _) => Picture::Chosen(Chosen::Personal(picture.clone())),
            (Some(WallpaperChange::Plain(kind)), _) => Picture::Chosen(Chosen::Plain(*kind)),
            (Some(WallpaperChange::Picture(source)), _) => Picture::Chosen(Chosen::read(paths, &store, source)?),
            (None, None) => Picture::Keep,
            (None, Some(theme)) if keep || stays(&saved, Some(&theme.id)) => Picture::Keep,
            (None, Some(theme)) if draws_its_picture(&store, &saved, theme) => Picture::Keep,
            (wallpaper, Some(theme)) => own_picture(&store, &saved, theme, wallpaper)?,
            (wallpaper, None) => {
                let applied = applied(&store, &saved)?;
                if matches!(wallpaper, Some(WallpaperChange::Follow)) && !stays(&saved, Some(&applied.id)) {
                    return Err(ActionError::invalid_input(
                        "The desktop shows the theme's own wallpaper already.",
                    ));
                }
                own_picture(&store, &saved, &applied, wallpaper)?
            }
        };
        Ok(Self {
            saved,
            theme,
            picture,
            lock_screen: LockScreen::Keep,
            lock_background_of: None,
        })
    }

    pub(super) fn with_lock_screen(
        mut self,
        paths: &AppearancePaths,
        change: Option<&LockWallpaperChange>,
    ) -> Result<Self, ActionError> {
        let store = paths.theme_store();
        self.lock_screen = match change {
            None => LockScreen::Keep,
            Some(LockWallpaperChange::FollowDesktop) => LockScreen::FollowDesktop,
            Some(LockWallpaperChange::Own) => LockScreen::Own,
            Some(LockWallpaperChange::Personal(picture)) => LockScreen::Chosen(Chosen::Personal(picture.clone())),
            Some(LockWallpaperChange::Plain(kind)) => LockScreen::Chosen(Chosen::Plain(*kind)),
            Some(LockWallpaperChange::Picture(source)) => LockScreen::Chosen(Chosen::read(paths, &store, source)?),
            Some(LockWallpaperChange::Background(file)) => {
                let theme = match &self.theme {
                    Some(theme) => theme.clone(),
                    None => {
                        let applied = applied(&store, &self.saved)?;
                        self.lock_background_of = Some(applied.id.clone());
                        applied
                    }
                };
                LockScreen::Chosen(Chosen::of_theme(&store, theme, file)?)
            }
        };
        Ok(self)
    }

    /// Whether the saved desktop and the files of the theme and the pictures are still those this was
    /// prepared from.
    pub(super) fn is_current(&self, paths: &AppearancePaths, lock: &AppearanceLock) -> bool {
        let store = &paths.theme_store();
        let is_unchanged = |chosen: &Chosen| chosen.is_unchanged(paths, store);
        if matches!(&self.picture, Picture::Chosen(chosen) if !is_unchanged(chosen))
            || matches!(&self.lock_screen, LockScreen::Chosen(chosen) if !is_unchanged(chosen))
            || self
                .lock_background_of
                .as_ref()
                .is_some_and(|id| id != lock.current().theme_id())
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
        edits: Edits,
    ) -> Result<SaveResult, ActionError> {
        let preferences = (!edits.preferences.is_empty()).then(|| {
            let mut preferences = *lock.current().preferences();
            edits.preferences.apply(&mut preferences);
            preferences
        });
        let wallpaper = match &self.picture {
            Picture::Keep => WallpaperEdit::Keep,
            Picture::Builtin => WallpaperEdit::Builtin,
            Picture::Background(background) => WallpaperEdit::Background {
                name: &background.name,
                pixels: &background.pixels,
            },
            Picture::Chosen(chosen) => match chosen {
                Chosen::Personal(picture) => WallpaperEdit::Personal(&picture.0),
                Chosen::Listed(_, source, background) => WallpaperEdit::Picture {
                    source,
                    pixels: &background.pixels,
                },
                Chosen::Own(source, picture, _) => WallpaperEdit::Picture {
                    source,
                    pixels: &picture.0,
                },
                Chosen::Plain(kind) => WallpaperEdit::Plain(*kind),
            },
        };
        let lock_screen = match &self.lock_screen {
            LockScreen::Keep => LockEdit::Keep,
            LockScreen::FollowDesktop => LockEdit::FollowDesktop,
            LockScreen::Own => LockEdit::Own,
            LockScreen::Chosen(chosen) => match chosen {
                Chosen::Personal(picture) => LockEdit::Personal(&picture.0),
                Chosen::Listed(_, source, background) => LockEdit::Picture {
                    source,
                    pixels: &background.pixels,
                },
                Chosen::Own(source, picture, _) => LockEdit::Picture {
                    source,
                    pixels: &picture.0,
                },
                Chosen::Plain(kind) => LockEdit::Plain(*kind),
            },
        };
        let changed = lock
            .publish(DesktopChange {
                theme: self.theme.as_ref(),
                wallpaper,
                setup: edits.setup,
                preferences,
                lock: lock_screen,
                lock_setup: edits.lock_setup,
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

fn applied(store: &ThemeStore, saved: &SavedAppearance) -> Result<Theme, ActionError> {
    store
        .get_theme(saved.theme_id())
        .ok_or_else(|| ActionError::conflict("The applied theme is no longer in the library. Choose a theme first."))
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
