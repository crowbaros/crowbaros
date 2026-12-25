// SPDX-License-Identifier: MIT

use crowbar_actions::appearance::{AppearanceChange, WallpaperChange};
use crowbar_theme::wallpaper::Status;

pub(super) fn is_of_theme(wallpaper: Option<&WallpaperChange>) -> bool {
    matches!(
        wallpaper,
        Some(WallpaperChange::Background(_) | WallpaperChange::Follow)
    )
}

pub(super) fn sent(choice: &AppearanceChange, shown: Status) -> AppearanceChange {
    let about_the_wallpaper = choice.wallpaper.is_some() || choice.setup.keep.is_some();
    AppearanceChange {
        expected_revision: about_the_wallpaper.then_some(shown.revision),
        ..choice.clone()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Sending {
    Choice(Box<AppearanceChange>),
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
    pub(super) choice: AppearanceChange,
    pub(super) held: bool,
    pub(super) closing: bool,
}

impl Queue {
    pub(super) fn waiting(&self) -> bool {
        !self.choice.is_empty()
    }

    pub(super) fn unsaved(&self) -> bool {
        self.sending.is_some() || self.undo || self.waiting()
    }

    pub(super) fn drop_lone_wallpaper(&mut self) -> bool {
        let lone = self.choice.theme.is_none() && self.choice.wallpaper.take().is_some();
        if lone {
            self.choice.setup.keep = None;
        }
        lone
    }
}
