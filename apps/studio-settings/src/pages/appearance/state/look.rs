// SPDX-License-Identifier: MIT

use super::{
    AppearanceState, Desktop, Entry, NOTHING_SAVED, PictureFile,
    queue::{Choice, ChosenWallpaper, Sending},
};
use crowbar_actions::appearance::{AppearancePreferences, AppearanceRevision, Wallpaper, WallpaperOrigin};
use crowbar_theme::{
    Theme,
    accessibility::{DisplayColors, display_colors},
    store::{LibraryTheme, SavedAppearance, ThemeOrigin},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Picture<'a> {
    Saved,
    Builtin,
    Picked(&'a PictureFile),
    Theme(&'a str),
}

#[derive(Clone, Copy)]
pub(super) struct Look<'a> {
    pub(super) desktop: Option<&'a Desktop>,
    saved: bool,
    pub(super) chosen: Option<&'a str>,
    background: Option<&'a str>,
    pub(super) picture: Picture<'a>,
    pub(super) builtin: Wallpaper,
    pub(super) preferences: AppearancePreferences,
}

fn first(theme: &Theme) -> Option<&str> {
    theme.backgrounds.first().map(String::as_str)
}

impl<'a> Look<'a> {
    fn of(desktop: Option<&'a Desktop>) -> Self {
        let mut look = Self {
            desktop,
            saved: false,
            chosen: None,
            background: None,
            picture: Picture::Saved,
            builtin: Wallpaper::default(),
            preferences: AppearancePreferences::default(),
        };
        look.saved = look.record().revision() != 0;
        look.background = look.record().background();
        look.builtin = look.record().builtin_wallpaper();
        look.preferences = *look.record().preferences();
        look
    }

    pub(super) fn record(&self) -> &'a SavedAppearance {
        self.desktop.map_or(&NOTHING_SAVED, |desktop| desktop.revision.choice())
    }

    pub(super) fn theme(&self) -> &'a str {
        self.chosen.unwrap_or_else(|| self.record().theme_id())
    }

    pub(super) fn pinned(&self) -> bool {
        match self.picture {
            Picture::Saved => self.record().wallpaper_pinned(),
            Picture::Picked(_) => true,
            Picture::Builtin | Picture::Theme(_) => false,
        }
    }

    pub(super) fn background(&self) -> Option<&'a str> {
        match self.picture {
            Picture::Theme(name) => Some(name),
            Picture::Saved => self
                .desktop
                .map(|desktop| &desktop.revision)
                .and_then(AppearanceRevision::selected_background),
            Picture::Builtin | Picture::Picked(_) => None,
        }
    }

    pub(super) fn shows(&self, theme: &Theme) -> bool {
        self.theme() == theme.id && (self.chosen.is_some() || (self.saved && self.record().shows_edition(theme)))
    }
}

fn last_used<'a>(theme: &'a Theme, looks: &[Look<'a>]) -> Option<&'a str> {
    let listed = |name: &str| {
        theme
            .backgrounds
            .iter()
            .map(String::as_str)
            .find(|entry| *entry == name)
    };
    let name = match looks.iter().rev().find(|look| look.theme() == theme.id) {
        Some(look) => look.background.and_then(listed),
        None => looks.first().and_then(|look| look.record().background_for(theme)),
    };
    name.or_else(|| first(theme))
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
    fn after<'a>(&'a self, looks: &[Look<'a>], choice: &'a Choice) -> Look<'a> {
        let mut look = looks.last().copied().unwrap_or_else(|| Look::of(None));
        look.saved |= !choice.is_empty();
        look.chosen = choice.theme.as_deref().or(look.chosen);
        let own = self
            .entry(look.theme())
            .and_then(|entry| last_used(entry.theme(), looks));
        let follow = own.map_or(Picture::Builtin, Picture::Theme);
        if choice.theme.is_some() {
            look.background = own;
            if !look.pinned() {
                look.picture = follow;
            }
        }
        match &choice.wallpaper {
            Some(ChosenWallpaper::Background(name)) => {
                look.background = Some(name);
                look.picture = Picture::Theme(name);
            }
            Some(ChosenWallpaper::Follow) => {
                look.background = own;
                look.picture = follow;
            }
            Some(ChosenWallpaper::Own(_, file)) => look.picture = Picture::Picked(file),
            None => {}
        }
        let shipped = look.background.and_then(Wallpaper::of_background);
        look.builtin = shipped.unwrap_or(look.builtin);
        choice.preferences.apply(&mut look.preferences);
        look
    }

    pub(super) fn promised(&self) -> Vec<Look<'_>> {
        let saved = Look::of(self.latest.as_ref());
        let undone = || Look::of(self.latest.as_ref().and_then(|desktop| desktop.undone.as_deref()));
        let mut looks = vec![saved];
        match &self.queue.sending {
            Some(Sending::Choice(choice)) => looks.push(self.after(&looks, choice)),
            Some(Sending::Undo) => looks.push(undone()),
            Some(Sending::Reset) | None => {}
        }
        if self.queue.undo {
            let back = if looks.len() > 1 { saved } else { undone() };
            looks.push(Look { saved: true, ..back });
        }
        looks
    }

    fn looks(&self) -> Vec<Look<'_>> {
        let mut looks = self.promised();
        looks.push(self.after(&looks, &self.queue.choice));
        looks
    }

    pub(super) fn look(&self) -> Look<'_> {
        self.after(&self.promised(), &self.queue.choice)
    }

    pub(in super::super) fn background_for<'a>(&'a self, theme: &'a Theme) -> Option<&'a str> {
        last_used(theme, &self.looks())
    }

    pub(in super::super) fn record(&self) -> &SavedAppearance {
        self.look().record()
    }

    pub(in super::super) fn entry_on_show(&self) -> Option<&Entry> {
        self.entry(self.look().theme())
    }

    pub(in super::super) fn theme(&self) -> Option<&Theme> {
        self.entry_on_show().map(Entry::theme)
    }

    pub(in super::super) fn colors(&self) -> DisplayColors {
        let look = self.look();
        match look.chosen.and_then(|id| self.entry(id)).map(Entry::theme) {
            Some(theme) => display_colors(theme.appearance, &theme.colors),
            None => look.record().display_colors(),
        }
    }

    pub(in super::super) fn preferences(&self) -> AppearancePreferences {
        self.look().preferences
    }

    pub(in super::super) fn edited_since_applied(&self) -> bool {
        let look = self.look();
        look.chosen.is_none()
            && look.record().revision() != 0
            && self
                .entry(look.theme())
                .is_some_and(|entry| !entry.listed.hidden && !look.shows(entry.theme()))
    }

    pub(in super::super) fn picture(&self) -> Picture<'_> {
        self.look().picture
    }

    pub(in super::super) fn picture_file(&self) -> Option<&PictureFile> {
        let look = self.look();
        match look.picture {
            Picture::Saved => look.desktop.map(|desktop| &desktop.picture),
            Picture::Picked(file) => Some(file),
            Picture::Theme(name) => self.entry(look.theme())?.picture(name),
            Picture::Builtin => None,
        }
    }

    pub(in super::super) fn picture_before(&self) -> Option<&PictureFile> {
        Some(&self.latest.as_ref()?.undone.as_ref()?.picture)
    }

    pub(in super::super) fn card_file<'a>(&'a self, entry: &'a Entry) -> Option<&'a PictureFile> {
        entry.picture(self.background_for(entry.theme())?)
    }

    pub(in super::super) fn selected_background(&self) -> Option<&str> {
        self.look().background()
    }

    pub(in super::super) fn pinned(&self) -> bool {
        self.look().pinned()
    }

    pub(in super::super) fn builtin(&self) -> &'static str {
        self.look().builtin.label()
    }

    pub(in super::super) fn unidentified(&self) -> bool {
        let look = self.look();
        look.picture == Picture::Saved && look.record().wallpaper_status().origin == Some(WallpaperOrigin::Ambiguous)
    }

    pub(super) fn named(&self, choice: &Choice) -> String {
        let theme = choice.theme.as_ref().and_then(|id| self.entry(id));
        let what = match (theme, &choice.wallpaper) {
            (Some(entry), _) => self.name_of(entry.theme()),
            (None, Some(_)) => "The wallpaper".into(),
            (None, None) => return "Your change was".into(),
        };
        let picture = theme.is_some() && choice.picture().is_some();
        match (picture, choice.preferences.is_empty()) {
            (false, true) => format!("{what} was"),
            (true, true) => format!("{what} and your picture were"),
            (false, false) => format!("{what} and your other changes were"),
            (true, false) => format!("{what}, your picture and your other changes were"),
        }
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
            .map_or_else(|| self.record().theme_name().to_owned(), |theme| self.name_of(theme))
    }
}
