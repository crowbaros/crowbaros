// SPDX-License-Identifier: MIT

use super::PictureFile;
use crowbar_actions::appearance::{
    AppearanceChange, AppearancePreferences, PersonalPicture, PreferenceEdits, WallpaperChange,
};
use crowbar_theme::{
    cursor::CursorEdits, icons::IconEdits, style::StyleEdits, typography::FontEdits, wallpaper::Status,
};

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
            expected_revision: (self.theme.is_none() && wallpaper.is_some()).then_some(shown.revision),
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

    pub(super) fn drop_lone_wallpaper(&mut self) -> bool {
        self.theme.is_none() && self.wallpaper.take().is_some()
    }

    pub(super) fn drop_wallpaper_of_theme(&mut self) -> bool {
        !matches!(self.wallpaper, Some(ChosenWallpaper::Own(..))) && self.drop_lone_wallpaper()
    }
}

fn change<T: PartialEq>(from: T, wanted: T) -> Option<T> {
    (from != wanted).then_some(wanted)
}

pub(super) fn edits(from: &AppearancePreferences, wanted: &AppearancePreferences) -> PreferenceEdits {
    let (style, next) = (from.visuals, wanted.visuals);
    let (fonts, chosen) = (from.typography, wanted.typography);
    PreferenceEdits {
        visuals: StyleEdits {
            style: change(style.style, next.style),
            density: change(style.density, next.density),
            bar_height: change(style.bar_height, next.bar_height),
            dock_icons: change(style.dock_icons, next.dock_icons),
            frame_border: change(style.frame_border, next.frame_border),
            corners: change(style.corners, next.corners),
            shadow: change(style.shadow, next.shadow),
        },
        typography: FontEdits {
            pairing: None,
            interface_family: change(fonts.interface.family, chosen.interface.family),
            interface_weight: change(fonts.interface.weight, chosen.interface.weight),
            monospace_family: change(fonts.monospace.family, chosen.monospace.family),
            monospace_weight: change(fonts.monospace.weight, chosen.monospace.weight),
        },
        icons: IconEdits {
            treatment: change(from.icons.treatment, wanted.icons.treatment),
            folder: change(from.icons.folder, wanted.icons.folder),
        },
        cursor: CursorEdits {
            family: change(from.cursor.family, wanted.cursor.family),
            size: change(from.cursor.size, wanted.cursor.size),
        },
        text_size: change(from.text_size, wanted.text_size),
        reduced_motion: change(from.reduced_motion, wanted.reduced_motion),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Sending {
    Choice(Choice),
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
