// SPDX-License-Identifier: MIT

use super::{AppearanceState, Entry, PictureFile};
use crowbar_actions::appearance::{PersonalPicture, WallpaperChange, WallpaperOrigin};
use crowbar_theme::{
    Theme,
    accessibility::{DisplayColors, display_colors},
    store::{LibraryTheme, ThemeOrigin},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Picture<'a> {
    Saved,
    Builtin,
    Picked,
    Theme(&'a str),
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
    pub(super) fn entry(&self, id: &str) -> Option<&Entry> {
        self.library.iter().find(|entry| entry.theme().id == id)
    }

    fn wanted_theme(&self) -> Option<&str> {
        let waiting = self.waiting.change.theme.as_deref();
        waiting.or_else(|| self.sent()?.theme.as_deref())
    }

    pub(in super::super) fn entry_on_show(&self) -> Option<&Entry> {
        self.entry(self.wanted_theme().unwrap_or(self.saved().theme_id()))
    }

    pub(in super::super) fn theme(&self) -> Option<&Theme> {
        self.entry_on_show().map(Entry::theme)
    }

    pub(super) fn wanted_look(&self) -> Option<&Theme> {
        self.theme().filter(|_| self.wanted_theme().is_some())
    }

    pub(in super::super) fn colors(&self) -> DisplayColors {
        self.wanted_look().map_or_else(
            || self.saved().display_colors(),
            |theme| display_colors(theme.appearance, &theme.colors),
        )
    }

    pub(in super::super) fn edited_since_applied(&self) -> bool {
        self.wanted_theme().is_none()
            && self.saved().revision() != 0
            && self
                .entry(self.saved().theme_id())
                .is_some_and(|entry| !entry.listed.hidden && !self.saved().shows_edition(entry.theme()))
    }

    fn wanted_wallpaper(&self) -> Option<&WallpaperChange> {
        let waiting = &self.waiting.change;
        waiting.wallpaper.as_ref().or_else(|| {
            let sent = self.sent()?.wallpaper.as_ref()?;
            let replaced = waiting.theme.is_some() && matches!(sent, WallpaperChange::Background(_));
            Some(if replaced { &WallpaperChange::Follow } else { sent })
        })
    }

    pub(in super::super) fn picture(&self) -> Picture<'_> {
        match self.wanted_wallpaper() {
            Some(WallpaperChange::Personal(_)) => return Picture::Picked,
            Some(WallpaperChange::Background(name)) => return Picture::Theme(name),
            None if self.wanted_theme().is_none() || self.saved().wallpaper_pinned() => return Picture::Saved,
            _ => {}
        }
        self.theme()
            .and_then(|theme| self.background_for(theme))
            .map_or(Picture::Builtin, Picture::Theme)
    }

    pub(in super::super) fn picture_file(&self) -> Option<&PictureFile> {
        match self.picture() {
            Picture::Saved => self.latest.as_ref().map(|desktop| &desktop.picture),
            Picture::Picked => self.picked.as_ref(),
            Picture::Theme(name) => self.entry_on_show()?.picture(name),
            Picture::Builtin => None,
        }
    }

    pub(in super::super) fn background_for<'a>(&self, theme: &'a Theme) -> Option<&'a str> {
        self.saved()
            .background_for(theme)
            .or_else(|| theme.backgrounds.first().map(String::as_str))
    }

    pub(in super::super) fn card_file<'a>(&self, entry: &'a Entry) -> Option<&'a PictureFile> {
        entry.picture(self.background_for(entry.theme())?)
    }

    pub(in super::super) fn selected_background(&self) -> Option<&str> {
        match self.picture() {
            Picture::Theme(name) => Some(name),
            Picture::Saved => self.latest()?.selected_background(),
            Picture::Builtin | Picture::Picked => None,
        }
    }

    pub(in super::super) fn pinned(&self) -> bool {
        match self.picture() {
            Picture::Saved => self.saved().wallpaper_pinned(),
            Picture::Picked => true,
            Picture::Builtin | Picture::Theme(_) => false,
        }
    }

    pub(in super::super) fn unidentified(&self) -> bool {
        self.picture() == Picture::Saved && self.saved().wallpaper_status().origin == Some(WallpaperOrigin::Ambiguous)
    }

    pub(in super::super) fn choose_theme(&mut self, index: usize) -> bool {
        if !self.editable() {
            return false;
        }
        let Some(theme) = self
            .library
            .get(index)
            .filter(|entry| !entry.listed.hidden)
            .map(Entry::theme)
        else {
            return false;
        };
        let shown = match self.wanted_theme() {
            Some(id) => id == theme.id,
            None => self.saved().revision() != 0 && self.saved().shows_edition(theme),
        };
        if shown {
            return false;
        }
        let id = theme.id.clone();
        let own = self.saved().wallpaper_pinned().then_some(WallpaperChange::Follow);
        let change = &mut self.waiting.change;
        change.theme = Some(id);
        if matches!(change.wallpaper, Some(WallpaperChange::Background(_))) {
            change.wallpaper = own;
        }
        self.error = None;
        true
    }

    pub(in super::super) fn choose_background(&mut self, index: usize) -> bool {
        let Some(name) = self.theme().and_then(|theme| theme.backgrounds.get(index)).cloned() else {
            return false;
        };
        if !self.editable() || self.selected_background() == Some(&name) {
            return false;
        }
        self.waiting.change.wallpaper = Some(WallpaperChange::Background(name));
        self.error = None;
        true
    }

    pub(in super::super) fn choose_picture(&mut self, picture: PersonalPicture, file: PictureFile) {
        if self.unreadable.is_some() {
            self.error = Some(super::PICTURE_REFUSED.into());
            return;
        }
        self.waiting.change.wallpaper = Some(WallpaperChange::Personal(picture));
        self.picked = Some(file);
        self.error = None;
    }

    pub(in super::super) fn follow_theme(&mut self) -> bool {
        if !self.editable() || !self.pinned() {
            return false;
        }
        self.waiting.change.wallpaper = Some(WallpaperChange::Follow);
        self.error = None;
        true
    }

    pub(in super::super) fn name_of(&self, theme: &Theme) -> String {
        let twin =
            |entry: &Entry| !entry.listed.hidden && entry.theme().name == theme.name && entry.theme().id != theme.id;
        match self.entry(&theme.id).filter(|_| self.library.iter().any(twin)) {
            Some(entry) => format!("{} ({} · {})", theme.name, origin(&entry.listed), theme.id),
            None => theme.name.clone(),
        }
    }

    pub(in super::super) fn title(&self) -> String {
        self.theme()
            .map_or_else(|| self.saved().theme_name().to_owned(), |theme| self.name_of(theme))
    }
}
