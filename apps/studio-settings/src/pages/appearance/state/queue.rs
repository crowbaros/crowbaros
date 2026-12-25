// SPDX-License-Identifier: MIT

use super::PictureFile;
use crowbar_actions::appearance::{AppearanceChange, PersonalPicture, PreferenceEdits, WallpaperChange};
use crowbar_theme::wallpaper::Status;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ChosenWallpaper {
    Background(String),
    Follow,
    Own(PersonalPicture, PictureFile),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Choice {
    pub(super) theme: Option<String>,
    pub(super) wallpaper: Option<ChosenWallpaper>,
    pub(super) preferences: PreferenceEdits,
}

impl Choice {
    pub(super) fn is_empty(&self) -> bool {
        self.theme.is_none() && self.wallpaper.is_none() && self.preferences.is_empty()
    }

    pub(super) fn change(&self, shown: Status) -> AppearanceChange {
        let wallpaper = self.wallpaper.as_ref().map(|wallpaper| match wallpaper {
            ChosenWallpaper::Background(name) => WallpaperChange::Background(name.clone()),
            ChosenWallpaper::Follow => WallpaperChange::Follow,
            ChosenWallpaper::Own(picture, _) => WallpaperChange::Personal(picture.clone()),
        });
        AppearanceChange {
            theme: self.theme.clone(),
            expected_revision: wallpaper.is_some().then_some(shown.revision),
            wallpaper,
            preferences: self.preferences,
        }
    }

    pub(super) fn picture(&self) -> Option<&PictureFile> {
        match &self.wallpaper {
            Some(ChosenWallpaper::Own(_, file)) => Some(file),
            _ => None,
        }
    }

    pub(super) fn drop_wallpaper(&mut self) -> bool {
        self.wallpaper.take().is_some()
    }

    pub(super) fn drop_wallpaper_of_theme(&mut self) -> bool {
        self.theme.is_none() && !matches!(self.wallpaper, Some(ChosenWallpaper::Own(..))) && self.drop_wallpaper()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Sending {
    Choice(Box<Choice>),
    Undo,
    Reset,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Reason {
    #[default]
    Read,
    Unread,
    CallsBack,
}

#[derive(Default)]
pub(super) struct Queue {
    pub(super) sending: Option<Sending>,
    pub(super) undo: bool,
    pub(super) choice: Choice,
    pub(super) opening: Option<u64>,
    pub(super) closing: bool,
}

impl Queue {
    pub(super) fn waiting(&self) -> bool {
        self.opening.is_some() || !self.choice.is_empty()
    }

    pub(super) fn unsaved(&self) -> bool {
        self.sending.is_some() || self.undo || self.waiting()
    }
}
