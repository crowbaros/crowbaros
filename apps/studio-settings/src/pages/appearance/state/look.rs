// SPDX-License-Identifier: MIT

use super::{
    AppearanceState, Choice, Desktop, Entry, NOTHING_SAVED, PictureFile,
    queue::{Sending, changes_lock_wallpaper, changes_own_lock_wallpaper},
    title,
};
use crowbar_actions::appearance::{
    AppearanceChange, AppearancePreferences, LockWallpaperChange, Wallpaper, WallpaperChange, WallpaperOrigin,
    WallpaperTarget,
};
use crowbar_theme::{
    Theme, ThemeColors,
    accessibility::{DisplayColors, display_colors},
    store::{LibraryTheme, SavedAppearance, ThemeOrigin},
    wallpaper::{Adjustments, Ground, Info, Plain, PlainWallpaper, Setup, Source},
};
use std::borrow::Cow;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Picture<'a> {
    Saved,
    SavedLock,
    Builtin,
    Theme(&'a str),
    Picked(Cow<'a, Source>),
    Plain(Plain),
}

#[derive(Clone)]
pub(super) struct Look<'a> {
    pub(super) desktop: Option<&'a Desktop>,
    saved: bool,
    pub(super) chosen: Option<&'a str>,
    pub(super) background: Option<&'a str>,
    pub(super) picture: Picture<'a>,
    pub(super) builtin: Wallpaper,
    listed_builtin: Option<&'static str>,
    pub(super) keep: bool,
    kept: Option<Ground>,
    adjustments: Adjustments,
    pub(super) preferences: AppearancePreferences,
    pub(super) lock: Option<Box<Look<'a>>>,
}

pub(super) type Backdrop = (Option<Choice>, Option<String>, bool, Option<Ground>);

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
            listed_builtin: None,
            keep: false,
            kept: None,
            adjustments: Adjustments::default(),
            preferences: AppearancePreferences::default(),
            lock: None,
        };
        let setup = look.record().wallpaper();
        if let Some(plain) = setup.plain {
            look.picture = Picture::Plain(plain.kind);
            look.kept = plain.kept;
        }
        look.keep = setup.keep;
        look.adjustments = setup.adjustments;
        look.saved = look.record().revision() != 0;
        look.background = look.record().background();
        look.builtin = look.record().builtin_wallpaper();
        look.preferences = *look.record().preferences();
        look.lock = look.record().lock_wallpaper().map(|own| {
            let plain = own.setup.plain;
            Box::new(Self {
                picture: plain.map_or(Picture::SavedLock, |plain| Picture::Plain(plain.kind)),
                kept: plain.map(|plain| plain.ground(&look.record().display_colors().colors)),
                keep: true,
                builtin: own.builtin,
                adjustments: own.setup.adjustments,
                ..look.clone()
            })
        });
        look
    }

    pub(super) fn record(&self) -> &'a SavedAppearance {
        self.desktop.map_or(&NOTHING_SAVED, |desktop| desktop.revision.choice())
    }

    pub(super) fn theme(&self) -> &'a str {
        self.chosen.unwrap_or_else(|| self.record().theme_id())
    }

    pub(super) fn plain(&self) -> Option<Plain> {
        match self.picture {
            Picture::Plain(kind) => Some(kind),
            _ => None,
        }
    }

    pub(super) fn is_own(&self) -> bool {
        let own = match self.picture {
            Picture::Theme(_) | Picture::Builtin => true,
            Picture::Picked(_) | Picture::Plain(_) | Picture::SavedLock => false,
            Picture::Saved => {
                let saved = self.record();
                let nameless_builtin = saved.wallpaper_info().is_none()
                    && self
                        .desktop
                        .is_none_or(|desktop| desktop.revision.selected_background().is_none());
                saved.wallpaper().source.is_none()
                    && (nameless_builtin
                        || self.theme() == saved.theme_id()
                            && saved
                                .wallpaper_info()
                                .is_none_or(|info| info.origin == WallpaperOrigin::Bundled))
            }
        };
        own && !self.keep
    }

    pub(super) fn source(&self) -> Option<Source> {
        match &self.picture {
            Picture::Saved => self
                .desktop?
                .revision
                .wallpaper_source()
                .or_else(|| self.named_builtin()),
            Picture::SavedLock => self.record().lock_wallpaper()?.setup.source,
            Picture::Theme(name) => Some(Source::Theme {
                id: self.theme().to_owned(),
                file: (*name).to_owned(),
            }),
            Picture::Picked(source) => Some(source.clone().into_owned()),
            Picture::Builtin => self.named_builtin(),
            Picture::Plain(_) => None,
        }
    }

    fn named_builtin(&self) -> Option<Source> {
        let has_pixels = self.picture == Picture::Saved && self.record().wallpaper_info().is_some();
        self.listed_builtin.filter(|_| !has_pixels).map(|file| Source::Theme {
            id: self.theme().to_owned(),
            file: file.to_owned(),
        })
    }

    pub(super) fn wallpaper(&self) -> Option<Choice> {
        let plain = self.plain().map(Choice::Plain);
        plain.or_else(|| self.source().map(Choice::Picture))
    }

    pub(super) fn info(&self) -> Option<&'a Info> {
        match self.picture {
            Picture::Saved => self.record().wallpaper_info(),
            Picture::SavedLock => self.record().lock_wallpaper_info(),
            _ => None,
        }
    }

    fn backdrop(&self) -> Backdrop {
        let nameless = self.info().filter(|_| self.source().is_none());
        let pixels = nameless.map(|info| info.revision.clone());
        (self.wallpaper(), pixels, self.keep, self.kept)
    }

    pub(super) fn shows_same_wallpaper(&self, other: &Self) -> bool {
        self.backdrop() == other.backdrop()
    }

    pub(super) fn lock_backdrop(&self) -> Option<Backdrop> {
        self.lock.as_ref().map(|own| own.backdrop())
    }

    pub(super) fn on(mut self, target: WallpaperTarget) -> Self {
        let own = self.lock.take().filter(|_| target == WallpaperTarget::Lock);
        own.map_or(self, |own| *own)
    }

    pub(super) fn background(&self) -> Option<String> {
        match self.source()? {
            Source::Theme { id, file } if id == self.theme() => Some(file),
            _ => None,
        }
    }

    pub(super) fn setup(&self) -> Setup {
        Setup {
            adjustments: self.adjustments,
            keep: self.keep,
            plain: self.plain().map(|kind| PlainWallpaper { kind, kept: self.kept }),
            source: None,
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

pub(in crate::pages) fn origin(entry: &LibraryTheme) -> &'static str {
    match (entry.origin, entry.modified) {
        (ThemeOrigin::Shipped, false) => "Shipped",
        (ThemeOrigin::Shipped, true) => "Shipped, edited",
        (ThemeOrigin::Installed, false) => "Installed",
        (ThemeOrigin::Installed, true) => "Installed, edited",
        (ThemeOrigin::Personal, _) => "Personal",
    }
}

impl AppearanceState {
    fn colors_of(&self, look: &Look<'_>) -> DisplayColors {
        match look.chosen.and_then(|id| self.entry(id)).map(Entry::theme) {
            Some(theme) => display_colors(theme.appearance, &theme.colors),
            None => look.record().display_colors(),
        }
    }

    fn settle(&self, look: &mut Look<'_>) {
        let plain = look.plain().filter(|_| look.keep);
        look.kept = plain.map(|kind| look.kept.unwrap_or_else(|| kind.ground(&self.colors_of(look).colors)));
    }

    fn joined(&self, look: &Look<'_>, recorded: Option<&Source>) -> Option<&str> {
        let source = match &look.picture {
            Picture::Saved => recorded.or(look.record().wallpaper().source.as_ref())?,
            Picture::Picked(source) => source.as_ref(),
            Picture::SavedLock | Picture::Builtin | Picture::Theme(_) | Picture::Plain(_) => return None,
        };
        let Source::Theme { id, file } = source else {
            return None;
        };
        let theme = self.entry(id).filter(|_| id == look.theme())?.theme();
        theme.backgrounds.iter().map(String::as_str).find(|name| name == file)
    }

    pub(super) fn after<'a>(&'a self, looks: &[Look<'a>], choice: &'a AppearanceChange) -> Look<'a> {
        let mut look = looks.last().cloned().unwrap_or_else(|| Look::of(None));
        look.saved |= !choice.is_empty();
        let another = choice.theme.as_deref().is_some_and(|id| id != look.theme());
        let recorded = look.desktop.and_then(|desktop| desktop.revision.wallpaper_source());
        let left_behind = match look.picture {
            Picture::Saved if recorded.is_some() => None,
            Picture::Saved | Picture::Theme(_) | Picture::Builtin => look.source(),
            Picture::SavedLock | Picture::Picked(_) | Picture::Plain(_) => None,
        };
        let own_before = look.is_own();
        if choice.theme.is_some() && choice.setup.keep == Some(true) {
            look.keep = true;
            self.settle(&mut look);
        }
        look.chosen = choice.theme.as_deref().or(look.chosen);
        let own = self
            .entry(look.theme())
            .and_then(|entry| last_used(entry.theme(), looks));
        let follow = own.map_or(Picture::Builtin, Picture::Theme);
        let kept = look.keep;
        let mut joins = false;
        if choice.theme.is_some() {
            look.background = own;
            if another && let Some(source) = left_behind {
                look.picture = Picture::Picked(Cow::Owned(source));
            }
            let stays = look.keep || look.plain().is_some() || (!another && !own_before);
            if !stays {
                look.picture = follow.clone();
            }
            if choice.wallpaper.is_none()
                && let Some(name) = self.joined(&look, recorded.as_ref().filter(|_| another))
            {
                look.background = Some(name);
                look.picture = Picture::Theme(name);
                joins = true;
            }
        }
        match &choice.wallpaper {
            Some(WallpaperChange::Background(name)) => {
                look.background = Some(name);
                look.picture = Picture::Theme(name);
                look.keep = false;
            }
            Some(WallpaperChange::Follow) => {
                look.background = own;
                look.picture = follow;
                look.keep = false;
            }
            Some(WallpaperChange::Picture(Source::Theme { id, file }))
                if id == look.theme()
                    && self
                        .entry(id)
                        .is_some_and(|entry| entry.theme().backgrounds.contains(file)) =>
            {
                look.background = Some(file);
                look.picture = Picture::Theme(file);
            }
            Some(WallpaperChange::Picture(source)) => look.picture = Picture::Picked(Cow::Borrowed(source)),
            Some(WallpaperChange::Plain(kind)) => {
                look.picture = Picture::Plain(*kind);
                look.kept = None;
            }
            Some(WallpaperChange::Next | WallpaperChange::Personal(_)) | None => {}
        }
        let chose_own = joins || choice.wallpaper.is_some() && matches!(look.picture, Picture::Theme(_));
        if chose_own || (choice.theme.is_some() && !kept) {
            let shipped = look.background.and_then(Wallpaper::of_background);
            look.builtin = shipped.unwrap_or(look.builtin);
        }
        if choice.theme.is_some() {
            let file = look.builtin.background_filename();
            let entry = self.entry(look.theme());
            let lists = |entry: &Entry| entry.theme().backgrounds.iter().any(|name| name == file);
            look.listed_builtin = entry.is_some_and(lists).then_some(file);
        }
        let mut setup = look.setup();
        choice.setup.apply(&mut setup);
        look.adjustments = setup.adjustments;
        look.keep = setup.keep;
        self.settle(&mut look);
        choice.preferences.apply(&mut look.preferences);
        self.change_lock_screen(&mut look, choice);
        look
    }

    fn change_lock_screen<'a>(&'a self, look: &mut Look<'a>, choice: &'a AppearanceChange) {
        if choice.lock_wallpaper == Some(LockWallpaperChange::FollowDesktop) {
            look.lock = None;
        }
        if !changes_own_lock_wallpaper(choice) {
            return;
        }
        let mut own = look.lock.take().unwrap_or_else(|| Box::new(look.clone()));
        own.keep = true;
        match &choice.lock_wallpaper {
            Some(LockWallpaperChange::Picture(source)) => own.picture = Picture::Picked(Cow::Borrowed(source)),
            Some(LockWallpaperChange::Plain(kind)) => {
                own.picture = Picture::Plain(*kind);
                own.kept = Some(kind.ground(&self.colors_of(look).colors));
            }
            _ => {}
        }
        self.settle(&mut own);
        let mut setup = own.setup();
        choice.lock_setup.apply(&mut setup);
        own.adjustments = setup.adjustments;
        look.lock = Some(own);
    }

    pub(super) fn on_its_way(&self) -> Vec<Look<'_>> {
        let saved = Look::of(self.latest.as_ref());
        let undone = || Look::of(self.latest.as_ref().and_then(|desktop| desktop.undone.as_deref()));
        let mut looks = vec![saved.clone()];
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

    pub(super) fn promised(&self) -> Vec<Look<'_>> {
        let mut looks = self.on_its_way();
        for choice in &self.queue.ahead {
            looks.push(self.after(&looks, choice));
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

    pub(in crate::pages) fn theme_colors(&self, place: &Source) -> Option<ThemeColors> {
        let Source::Theme { id, .. } = place else { return None };
        let theme = self.entry(id)?.theme();
        Some(display_colors(theme.appearance, &theme.colors).colors)
    }

    pub(in crate::pages) fn background_for<'a>(&'a self, theme: &'a Theme) -> Option<&'a str> {
        last_used(theme, &self.looks())
    }

    pub(in crate::pages) fn record(&self) -> &SavedAppearance {
        self.look().record()
    }

    pub(in crate::pages) fn entry_on_show(&self) -> Option<&Entry> {
        self.entry(self.look().theme())
    }

    pub(in crate::pages) fn theme(&self) -> Option<&Theme> {
        self.entry_on_show().map(Entry::theme)
    }

    pub(in crate::pages) fn theme_id(&self) -> &str {
        self.look().theme()
    }

    pub(in crate::pages) fn colors(&self) -> DisplayColors {
        let look = self.look();
        self.colors_of(&look)
    }

    pub(in crate::pages) fn preferences(&self) -> AppearancePreferences {
        self.look().preferences
    }

    pub(in crate::pages) fn edited_since_applied(&self) -> bool {
        let look = self.look();
        look.chosen.is_none()
            && look.record().revision() != 0
            && self
                .entry(look.theme())
                .is_some_and(|entry| !entry.listed.hidden && !look.shows(entry.theme()))
    }

    pub(in crate::pages) fn wallpaper(&self) -> Option<Choice> {
        self.wallpaper_on(WallpaperTarget::Desktop)
    }

    pub(in crate::pages) fn wallpaper_on(&self, target: WallpaperTarget) -> Option<Choice> {
        self.look().on(target).wallpaper()
    }

    pub(in crate::pages) fn setup(&self) -> Setup {
        self.setup_on(WallpaperTarget::Desktop)
    }

    pub(in crate::pages) fn setup_on(&self, target: WallpaperTarget) -> Setup {
        self.look().on(target).setup()
    }

    pub(in crate::pages) fn lock_screen_follows(&self) -> bool {
        self.look().lock.is_none()
    }

    pub(in crate::pages) fn in_use(&self, target: WallpaperTarget) -> Option<Choice> {
        let look = self.look();
        let colors = self.colors_of(&look).colors;
        let own = target == WallpaperTarget::Lock && look.lock.is_some();
        let shown = look.on(target);
        shown.wallpaper().filter(|choice| match choice {
            Choice::Plain(kind) => !own || shown.kept.is_none_or(|kept| kept == kind.ground(&colors)),
            Choice::Picture(_) => true,
        })
    }

    fn file_of(&self, source: &Source) -> Option<&PictureFile> {
        match source {
            Source::Theme { id, file } => self.entry(id)?.picture(file),
            Source::Added(_) | Source::Generated(_) => Some(&self.listed(source)?.picture),
        }
    }

    pub(in crate::pages) fn picture_file(&self) -> Option<&PictureFile> {
        self.picture_file_on(WallpaperTarget::Desktop)
    }

    pub(in crate::pages) fn picture_file_on(&self, target: WallpaperTarget) -> Option<&PictureFile> {
        let look = self.look().on(target);
        match look.picture {
            Picture::Saved => look.desktop?.picture.as_ref(),
            Picture::SavedLock => look.desktop?.lock_picture.as_ref(),
            Picture::Builtin => Self::builtin_file_of(&look),
            _ => self.file_of(&look.source()?),
        }
    }

    pub(in crate::pages) fn builtin_file(&self) -> Option<&PictureFile> {
        Self::builtin_file_of(&self.look())
    }

    fn builtin_file_of<'a>(look: &Look<'a>) -> Option<&'a PictureFile> {
        let index = Wallpaper::ALL.iter().position(|builtin| *builtin == look.builtin)?;
        look.desktop?.builtins.get(index)
    }

    pub(in crate::pages) fn listed_file_on(&self, target: WallpaperTarget) -> Option<&PictureFile> {
        self.file_of(&self.look().on(target).source()?)
    }

    pub(in crate::pages) fn pictures_before(&self) -> impl Iterator<Item = &PictureFile> {
        let undone = self.latest.as_ref().and_then(|latest| latest.undone.as_ref());
        undone
            .into_iter()
            .flat_map(|before| [before.picture.as_ref(), before.lock_picture.as_ref()])
            .flatten()
    }

    pub(in crate::pages) fn card_file<'a>(&'a self, entry: &'a Entry) -> Option<&'a PictureFile> {
        entry.picture(self.background_for(entry.theme())?)
    }

    pub(in crate::pages) fn selected_background(&self) -> Option<String> {
        self.look().background()
    }

    pub(in crate::pages) fn shows_own_wallpaper(&self) -> bool {
        self.look().is_own()
    }

    pub(in crate::pages) fn builtin(&self) -> &'static str {
        self.look().builtin.label()
    }

    pub(in crate::pages) fn wallpaper_name(&self) -> String {
        self.wallpaper_name_on(WallpaperTarget::Desktop)
    }

    pub(in crate::pages) fn wallpaper_origin_on(&self, target: WallpaperTarget) -> Option<WallpaperOrigin> {
        self.look().on(target).info().map(|info| info.origin)
    }

    pub(in crate::pages) fn wallpaper_name_on(&self, target: WallpaperTarget) -> String {
        let look = self.look().on(target);
        match look.wallpaper() {
            Some(Choice::Plain(kind)) => kind.label().into(),
            Some(Choice::Picture(source)) => title(&source),
            None => match look.info().map(|info| info.origin) {
                Some(WallpaperOrigin::Personal) => "Your picture".into(),
                Some(WallpaperOrigin::Ambiguous) => "Unverified picture".into(),
                Some(WallpaperOrigin::Bundled) => "Saved wallpaper".into(),
                None => look.builtin.label().into(),
            },
        }
    }

    pub(super) fn named(&self, choice: &AppearanceChange) -> String {
        let theme = choice.theme.as_ref().and_then(|id| self.entry(id));
        let what = match (theme, &choice.wallpaper) {
            (Some(entry), _) => self.name_of(entry.theme()),
            (None, Some(_)) => "The wallpaper".into(),
            (None, None) if changes_lock_wallpaper(choice) => return "The lock screen wallpaper was".into(),
            (None, None) => return "Your change was".into(),
        };
        let picture = theme.is_some() && !matches!(choice.wallpaper, None | Some(WallpaperChange::Follow));
        let alone = choice.preferences.is_empty() && choice.setup.is_empty() && !changes_lock_wallpaper(choice);
        match (picture, alone) {
            (false, true) => format!("{what} was"),
            (true, true) => format!("{what} and the wallpaper were"),
            (false, false) => format!("{what} and your other changes were"),
            (true, false) => format!("{what}, the wallpaper and your other changes were"),
        }
    }

    pub(in crate::pages) fn name_of(&self, theme: &Theme) -> String {
        let twin =
            |entry: &Entry| !entry.listed.hidden && entry.theme().name == theme.name && entry.theme().id != theme.id;
        match self.entry(&theme.id).filter(|_| self.library.iter().any(twin)) {
            Some(entry) => format!("{} ({} · {})", theme.name, origin(&entry.listed), theme.id),
            None => theme.name.clone(),
        }
    }

    pub(in crate::pages) fn title(&self) -> String {
        self.theme()
            .map_or_else(|| self.record().theme_name().to_owned(), |theme| self.name_of(theme))
    }
}
