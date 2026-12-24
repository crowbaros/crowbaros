// SPDX-License-Identifier: MIT

use super::{AppearanceState, PREVIEW_ENDED};
use crowbar_actions::{
    ActionError,
    appearance::{PersonalPicture, WallpaperChange, WallpaperOrigin},
};
use crowbar_theme::{
    Theme,
    store::{LibraryTheme, ThemeOrigin},
    wallpaper::Status,
};

pub(super) const CHOICE_GONE: &str = "That theme or wallpaper is no longer available. Choose again.";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum Picture<'a> {
    Saved,
    Builtin,
    Personal(&'a PersonalPicture),
    Theme(&'a Theme, &'a str),
}

pub(in super::super) fn origin(entry: &LibraryTheme) -> &'static str {
    match (entry.origin, entry.modified) {
        (ThemeOrigin::Shipped, false) => "Shipped",
        (ThemeOrigin::Shipped, true) => "Shipped, edited",
        (ThemeOrigin::Installed, false) => "Installed",
        (ThemeOrigin::Installed, true) => "Installed, edited",
        (ThemeOrigin::Personal, _) => "Personal",
    }
}

impl AppearanceState {
    fn entry(&self, id: &str) -> Option<&LibraryTheme> {
        self.library.iter().find(|entry| entry.theme.id == id)
    }

    pub(in super::super) fn entry_on_show(&self) -> Option<&LibraryTheme> {
        self.entry(self.pending.theme.as_deref().unwrap_or(self.saved().theme_id()))
    }

    pub(in super::super) fn theme(&self) -> Option<&Theme> {
        self.entry_on_show().map(|entry| &entry.theme)
    }

    pub(super) fn pending_theme(&self) -> Option<&Theme> {
        self.theme().filter(|_| self.pending.theme.is_some())
    }

    pub(in super::super) fn edited_since_applied(&self) -> bool {
        self.saved().revision() != 0
            && self
                .entry(self.saved().theme_id())
                .is_some_and(|entry| !self.saved().shows_edition(&entry.theme))
    }

    pub(in super::super) fn picture(&self) -> Picture<'_> {
        let own = match &self.pending.wallpaper {
            Some(WallpaperChange::Personal(picture)) => return Picture::Personal(picture),
            None if self.pending.theme.is_none() || self.saved().wallpaper_pinned() => return Picture::Saved,
            Some(WallpaperChange::Background(name)) => Some(name.as_str()),
            _ => None,
        };
        let Some(theme) = self.theme() else {
            return Picture::Saved;
        };
        own.or(self.background_for(theme))
            .map_or(Picture::Builtin, |name| Picture::Theme(theme, name))
    }

    pub(in super::super) fn background_for<'a>(&self, theme: &'a Theme) -> Option<&'a str> {
        self.saved()
            .background_for(theme)
            .or_else(|| theme.backgrounds.first().map(String::as_str))
    }

    pub(in super::super) fn selected_background(&self) -> Option<&str> {
        match self.picture() {
            Picture::Theme(_, name) => Some(name),
            Picture::Saved => self.latest()?.selected_background(),
            Picture::Builtin | Picture::Personal(_) => None,
        }
    }

    pub(in super::super) fn wallpaper_status(&self) -> Status {
        let saved = self.saved().wallpaper_status();
        Status {
            origin: match self.picture() {
                Picture::Saved => saved.origin,
                Picture::Builtin => None,
                Picture::Personal(_) => Some(WallpaperOrigin::Personal),
                Picture::Theme(..) => Some(WallpaperOrigin::Bundled),
            },
            ..saved
        }
    }

    pub(in super::super) fn pinned(&self) -> bool {
        self.wallpaper_status().pinned()
    }

    pub(in super::super) fn choose_theme(&mut self, index: usize) -> bool {
        let Some(theme) = self
            .library
            .get(index)
            .map(|entry| &entry.theme)
            .filter(|_| self.editable())
        else {
            return false;
        };
        let applied = self.saved().revision() != 0 && self.saved().shows_edition(theme);
        let wanted = (!applied).then(|| theme.id.clone());
        if self.pending.theme == wanted {
            return false;
        }
        self.pending.theme = wanted;
        if matches!(self.pending.wallpaper, Some(WallpaperChange::Background(_))) {
            self.pending.wallpaper = self.saved().wallpaper_pinned().then_some(WallpaperChange::Follow);
        }
        self.changed();
        true
    }

    pub(in super::super) fn choose_background(&mut self, index: usize) -> bool {
        if !self.editable() {
            return false;
        }
        if self.pinned() {
            self.status = "Unpin your picture to choose a theme wallpaper.".into();
            return false;
        }
        let Some(name) = self.theme().and_then(|theme| theme.backgrounds.get(index)).cloned() else {
            return false;
        };
        self.pending.wallpaper = Some(WallpaperChange::Background(name));
        self.settle();
        self.changed();
        true
    }

    pub(in super::super) fn picked(&mut self, result: Option<Result<PersonalPicture, ActionError>>) {
        self.busy = false;
        self.status.clear();
        match result {
            Some(Ok(picture)) => {
                let editing = self.has_unsaved_edits();
                self.pending.wallpaper = Some(WallpaperChange::Personal(picture));
                self.changed();
                if self.interrupted {
                    self.preview_paused = true;
                    if editing {
                        self.status = PREVIEW_ENDED.into();
                    }
                }
            }
            Some(Err(error)) => self.error = Some(error.message),
            None => {}
        }
    }

    pub(in super::super) fn unpin(&mut self) {
        self.pending.wallpaper = Some(WallpaperChange::Follow);
        self.settle();
        self.changed();
    }

    pub(super) fn settle(&mut self) {
        let mut gone = false;
        self.pending.preferences = super::edits(self.saved().preferences(), &self.preferences());
        if self.pending.theme.is_some() {
            let theme = self.theme();
            gone = theme.is_none();
            if theme.is_none_or(|theme| self.saved().revision() != 0 && self.saved().shows_edition(theme)) {
                self.pending.theme = None;
            }
        }
        let listed = |name: &String| self.theme().is_some_and(|theme| theme.backgrounds.contains(name));
        let settled = match &self.pending.wallpaper {
            Some(WallpaperChange::Background(name)) if !listed(name) => {
                gone = true;
                true
            }
            Some(WallpaperChange::Background(name)) => {
                self.pending.theme.is_none()
                    && self.latest().and_then(|latest| latest.selected_background()) == Some(name)
            }
            Some(WallpaperChange::Follow) => !self.saved().wallpaper_pinned(),
            _ => false,
        };
        if settled {
            self.pending.wallpaper = None;
        }
        if gone {
            self.error = Some(CHOICE_GONE.into());
        }
    }

    pub(in super::super) fn name_of(&self, theme: &Theme) -> String {
        let twin = |entry: &LibraryTheme| entry.theme.name == theme.name && entry.theme.id != theme.id;
        match self.entry(&theme.id).filter(|_| self.library.iter().any(twin)) {
            Some(entry) => format!("{} ({} · {})", theme.name, origin(entry), theme.id),
            None => theme.name.clone(),
        }
    }

    pub(in super::super) fn saved_name(&self) -> String {
        self.entry(self.saved().theme_id()).map_or_else(
            || self.saved().theme_name().to_owned(),
            |entry| self.name_of(&entry.theme),
        )
    }

    pub(in super::super) fn title(&self) -> String {
        self.theme()
            .map_or_else(|| self.saved_name(), |theme| self.name_of(theme))
    }
}
