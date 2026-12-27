// SPDX-License-Identifier: MIT

use crowbar_actions::appearance::{AppearanceChange, LockWallpaperChange, WallpaperChange};
use crowbar_theme::wallpaper::{SetupEdits, Status};
use std::collections::VecDeque;

pub(super) fn is_of_theme(wallpaper: Option<&WallpaperChange>) -> bool {
    matches!(
        wallpaper,
        Some(WallpaperChange::Background(_) | WallpaperChange::Follow)
    )
}

pub(super) fn changes_lock_wallpaper(choice: &AppearanceChange) -> bool {
    choice.lock_wallpaper.is_some() || !choice.lock_setup.is_empty()
}

pub(super) fn changes_own_lock_wallpaper(choice: &AppearanceChange) -> bool {
    changes_lock_wallpaper(choice) && choice.lock_wallpaper != Some(LockWallpaperChange::FollowDesktop)
}

pub(super) fn forget_lock_wallpaper(choice: &mut AppearanceChange) -> bool {
    let changed = changes_lock_wallpaper(choice);
    choice.lock_wallpaper = None;
    choice.lock_setup = SetupEdits::default();
    changed
}

pub(super) fn sent(choice: &AppearanceChange, shown: Status) -> AppearanceChange {
    let about_the_wallpaper =
        choice.wallpaper.is_some() || choice.setup.keep.is_some() || changes_lock_wallpaper(choice);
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
    pub(super) ahead: VecDeque<AppearanceChange>,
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

    pub(super) fn start_another(&mut self) {
        self.ahead.push_back(std::mem::take(&mut self.choice));
    }

    pub(super) fn close_gaps(&mut self) {
        self.ahead.retain(|choice| !choice.is_empty());
        if self.choice.is_empty() {
            self.drop_last();
        }
    }

    pub(super) fn drop_last(&mut self) {
        self.choice = self.ahead.pop_back().unwrap_or_default();
    }

    pub(super) fn all(&mut self) -> impl Iterator<Item = &mut AppearanceChange> {
        self.ahead.iter_mut().chain([&mut self.choice])
    }

    pub(super) fn drop_wallpapers_of_the_theme(&mut self) -> bool {
        let mut dropped = false;
        for choice in self.all().take_while(|choice| choice.theme.is_none()) {
            if is_of_theme(choice.wallpaper.as_ref()) {
                choice.wallpaper = None;
                choice.setup.keep = None;
                dropped = true;
            }
        }
        dropped
    }
}
