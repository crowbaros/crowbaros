// SPDX-License-Identifier: MIT

use super::{
    AppLook, AppearanceState, Choice, Loaded, Step, Unreadable, WALLPAPER_REFUSED, Written,
    look::Picture,
    queue::{Queue, Reason, Sending, is_of_theme, sent},
};
use crowbar_actions::{
    ActionError, ErrorKind,
    appearance::{AppearanceChange, AppearancePreferences, PreferenceEdits, WallpaperChange},
};
use crowbar_theme::wallpaper::{Dim, SetupEdits, Source};

const MOVED: &str = "The wallpaper was not applied. The desktop changed a moment ago, so choose it again.";
const KEEP_MOVED: &str =
    "Keep across theme changes stays as it was. The desktop changed a moment ago, so set it again.";
const NOT_UNDONE: &str = "The desktop changed a moment ago, so nothing was undone.";
const LEFT_BEHIND: &str = "The wallpaper you chose next was not applied.";

impl AppearanceState {
    pub(super) fn trim(&mut self) {
        let looks = self.promised();
        let Some(before) = looks.last() else { return };
        let choice = &self.queue.choice;
        let chosen = |id: &String| !self.entry(id).is_some_and(|entry| before.shows(entry.theme()));
        let asked = AppearanceChange {
            theme: choice.theme.clone().filter(chosen),
            ..choice.clone()
        };
        let wanted = self.after(&looks, &asked);
        let setup = SetupEdits::between(&before.setup(), &wanted.setup());
        let by_itself = AppearanceChange {
            theme: asked.theme.clone(),
            setup,
            ..AppearanceChange::default()
        };
        let follows = asked.wallpaper == Some(WallpaperChange::Follow) && !wanted.keep;
        let keeps_wallpaper =
            (asked.theme.is_none() || follows) && self.after(&looks, &by_itself).shows_same_wallpaper(&wanted);
        let wallpaper = asked.wallpaper.clone().filter(|_| !keeps_wallpaper);
        let kept_by_itself = before.keep && !is_of_theme(wallpaper.as_ref());
        let trimmed = AppearanceChange {
            preferences: PreferenceEdits::between(&before.preferences, &wanted.preferences),
            wallpaper,
            setup: SetupEdits {
                keep: Some(wanted.keep).filter(|keep| *keep != kept_by_itself),
                ..setup
            },
            ..asked.clone()
        };
        self.queue.choice = trimmed;
    }

    fn choose(&mut self, act: impl FnOnce(&mut AppearanceChange)) {
        self.clear_error();
        self.queue.held = false;
        act(&mut self.queue.choice);
        self.trim();
    }

    pub(in crate::pages) fn choose_theme(&mut self, id: &str) -> bool {
        let entry = self.entry(id).filter(|entry| !entry.listed.hidden);
        let look = self.look();
        if !self.editable() || entry.is_none_or(|entry| look.shows(entry.theme())) {
            return false;
        }
        let another = look.theme() != id;
        let stays = look.keep || look.plain().is_some();
        let left = match look.picture {
            Picture::Theme(name) => Some(Source::Theme {
                id: look.theme().to_owned(),
                file: name.to_owned(),
            }),
            _ => None,
        };
        self.choose(|choice| {
            choice.theme = Some(id.to_owned());
            if another && !stays {
                choice.wallpaper = Some(WallpaperChange::Follow);
            } else if another
                && is_of_theme(choice.wallpaper.as_ref())
                && let Some(source) = left
            {
                choice.wallpaper = Some(WallpaperChange::Picture(source));
            }
        });
        true
    }

    pub(in crate::pages) fn choose_background(&mut self, theme: &str, name: &str) -> bool {
        let look = self.look();
        let shown = look.theme() == theme && look.background().as_deref() == Some(name);
        !shown && self.choose_of_theme(theme, WallpaperChange::Background(name.to_owned()))
    }

    pub(in crate::pages) fn follow_theme(&mut self, theme: &str) -> bool {
        !self.look().is_own() && self.choose_of_theme(theme, WallpaperChange::Follow)
    }

    fn choose_of_theme(&mut self, theme: &str, wallpaper: WallpaperChange) -> bool {
        if !self.editable() {
            return false;
        }
        if self.look().theme() != theme {
            self.clear_error();
            self.refuse(MOVED);
            return false;
        }
        self.choose(|choice| {
            choice.wallpaper = Some(wallpaper);
            choice.setup.keep = None;
        });
        true
    }

    pub(in crate::pages) fn choose_wallpaper(&mut self, wallpaper: &Choice) -> bool {
        let look = self.look();
        let keep = look.keep;
        let on_show = look.wallpaper().as_ref() == Some(wallpaper);
        if !self.editable() || (on_show && (self.queue.unsaved() || matches!(wallpaper, Choice::Plain(_)))) {
            return false;
        }
        if on_show && let Choice::Picture(source) = wallpaper {
            self.clear_error();
            self.queue.choice.wallpaper = Some(WallpaperChange::Picture(source.clone()));
            return true;
        }
        self.choose(|choice| {
            choice.wallpaper = Some(match wallpaper {
                Choice::Picture(source) => WallpaperChange::Picture(source.clone()),
                Choice::Plain(kind) => WallpaperChange::Plain(*kind),
            });
            choice.setup.keep = Some(keep);
        });
        true
    }

    pub(in crate::pages) fn adjust(&mut self, setup: SetupEdits) {
        let look = self.look();
        let kept_before = self.promised().last().is_some_and(|look| look.keep);
        let can_be_chosen = |source: &Source| !source.is_own() || self.listed(source).is_some();
        let restated = match (setup.keep, &look.picture) {
            (Some(true), Picture::Plain(kind)) if !look.keep => Some(WallpaperChange::Plain(*kind)),
            (Some(true), Picture::Theme(_) | Picture::Builtin) if !look.keep && !kept_before => {
                Some(WallpaperChange::Follow)
            }
            (Some(false), _) if !kept_before => look.source().filter(can_be_chosen).map(WallpaperChange::Picture),
            _ => None,
        };
        self.choose(|choice| {
            if choice.theme.is_some() && choice.wallpaper.is_none() {
                choice.wallpaper = restated;
            }
            choice.setup = choice.setup.then(setup);
        });
    }

    pub(in crate::pages) fn hold_dim(&mut self, dim: Dim) {
        self.adjust(SetupEdits {
            dim: Some(dim),
            ..SetupEdits::default()
        });
        self.queue.held = true;
    }

    pub(in crate::pages) fn release(&mut self) {
        self.queue.held = false;
    }

    pub(in crate::pages) fn edit(&mut self, change: impl FnOnce(&mut AppearancePreferences)) {
        let mut wanted = self.preferences();
        change(&mut wanted);
        let before = self.promised().last().map_or_default(|look| look.preferences);
        self.choose(|choice| choice.preferences = PreferenceEdits::between(&before, &wanted));
    }

    pub(in crate::pages) fn needs(&self, source: &Source) -> bool {
        let sending = match &self.queue.sending {
            Some(Sending::Choice(choice)) => Some(choice),
            _ => None,
        };
        let needs = |choice: &AppearanceChange| match &choice.wallpaper {
            Some(WallpaperChange::Picture(chosen)) => chosen == source,
            _ => false,
        };
        needs(&self.queue.choice) || sending.is_some_and(|choice| needs(choice))
    }

    pub(in crate::pages) fn reload(&mut self) -> bool {
        !self.loading && !self.sending() && {
            self.loading = true;
            true
        }
    }

    pub(in crate::pages) fn sending(&self) -> bool {
        self.queue.sending.is_some()
    }

    pub(in crate::pages) fn offers_undo(&self) -> bool {
        self.editable() && (self.queue.unsaved() || self.saved().can_undo())
    }

    pub(in crate::pages) fn undo(&mut self) -> bool {
        if !self.offers_undo() {
            return false;
        }
        self.clear_error();
        self.queue.held = false;
        if self.queue.waiting() {
            self.queue.choice = AppearanceChange::default();
        } else {
            self.queue.undo ^= true;
        }
        true
    }

    pub(in crate::pages) fn next(&mut self) -> Option<Step> {
        if self.sending() || !self.editable() {
            return None;
        }
        let shown = self.saved().wallpaper_status();
        let (sending, step) = if std::mem::take(&mut self.queue.undo) && self.saved().can_undo() {
            (Sending::Undo, Step::Undo(shown.revision))
        } else if self.queue.choice.is_empty() || self.queue.held {
            return None;
        } else {
            let choice = std::mem::take(&mut self.queue.choice);
            let step = Step::Apply(Box::new(sent(&choice, shown)), shown);
            (Sending::Choice(Box::new(choice)), step)
        };
        self.queue.sending = Some(sending);
        Some(step)
    }

    pub(in crate::pages) fn reset(&mut self) -> Option<Step> {
        if self.sending() || !self.unreadable.as_ref().is_some_and(|problem| problem.resets) {
            return None;
        }
        self.clear_error();
        self.queue = Queue {
            sending: Some(Sending::Reset),
            ..Queue::default()
        };
        Some(Step::Reset)
    }

    pub(in crate::pages) fn finish(&mut self, result: Result<Written, ActionError>) {
        let promised = self.promised().last().map(|look| look.theme().to_owned());
        let Some(sent) = self.queue.sending.take() else { return };
        match result {
            Ok(written) => {
                let before = self.latest.as_ref().map(AppLook::of);
                let expected = self.saved().revision() + u64::from(written.changed);
                let alone = sent == Sending::Reset || written.desktop.revision.choice().revision() == expected;
                let nothing_to_undo = !written.changed && std::mem::take(&mut self.queue.undo);
                self.latest = Some(written.desktop);
                self.unreadable = None;
                self.note_apps(before, written.apps);
                if let Some(warning) = written.warning {
                    self.tell(&warning);
                }
                if nothing_to_undo && !alone {
                    self.refuse(NOT_UNDONE);
                }
                if !alone {
                    self.leave_behind_the_unseen();
                }
                self.trim();
            }
            Err(error) => {
                self.queue.undo = false;
                let refusal = self.refusal(&sent, &error);
                self.refuse(&refusal);
                let now = self.promised().last().map(|look| look.theme().to_owned());
                let of_theme = is_of_theme(self.queue.choice.wallpaper.as_ref());
                if now != promised && of_theme && self.queue.drop_lone_wallpaper() {
                    self.refuse(LEFT_BEHIND);
                }
                if error.kind == ErrorKind::Conflict {
                    self.leave_behind_the_unseen();
                } else {
                    self.trim();
                }
            }
        }
    }

    pub(in crate::pages) fn observe(&mut self, read: Loaded) {
        self.loading = false;
        self.library = read.library;
        self.favorites = read.favorites;
        if read.wallpapers.is_some() {
            self.wallpapers = read.wallpapers;
        }
        match read.latest {
            Ok(latest) => {
                let revision = latest.revision.choice().revision();
                let seen = self.latest.is_none() || self.saved().revision() == revision;
                self.latest = Some(latest);
                self.unreadable = None;
                self.forget_reopened();
                if !seen {
                    self.leave_behind_the_unseen();
                }
                self.trim();
            }
            Err(error) => {
                if self.queue.waiting() {
                    self.refuse(WALLPAPER_REFUSED);
                }
                self.queue = Queue::default();
                self.unreadable = Some(Unreadable {
                    resets: error.kind == ErrorKind::CorruptState,
                    message: error.message,
                });
            }
        }
    }

    fn leave_behind_the_unseen(&mut self) {
        let keep = self.queue.choice.setup.keep.take();
        if self.queue.choice.wallpaper.take().is_some() {
            self.refuse(MOVED);
        } else if keep.is_some() {
            self.refuse(KEEP_MOVED);
        }
    }

    fn refusal(&self, sent: &Sending, error: &ActionError) -> String {
        match sent {
            Sending::Undo if error.kind == ErrorKind::Conflict => NOT_UNDONE.into(),
            Sending::Undo => format!("Nothing was undone. {}", error.message),
            Sending::Reset => format!("The appearance was not reset. {}", error.message),
            Sending::Choice(choice) => format!("{} not applied. {}", self.named(choice), error.message),
        }
    }

    fn tell(&mut self, message: &str) {
        let told = self.error.get_or_insert_default();
        if !told.contains(message) {
            if !told.is_empty() {
                told.push(' ');
            }
            told.push_str(message);
        }
    }

    pub(in crate::pages) fn refuse(&mut self, message: &str) {
        if std::mem::take(&mut self.queue.closing) {
            self.reason = Reason::CallsBack;
        } else if self.reason == Reason::Read {
            self.reason = Reason::Unread;
        }
        self.tell(message);
    }

    pub(in crate::pages) fn clear_error(&mut self) {
        self.error = None;
        self.reason = Reason::Read;
    }

    pub(in crate::pages) fn drawn(&mut self) {
        if self.reason == Reason::Unread {
            self.reason = Reason::Read;
        }
    }

    pub(crate) fn calls_back(&mut self) -> bool {
        let called = self.reason == Reason::CallsBack;
        if called {
            self.reason = Reason::Read;
        }
        called
    }

    pub(in crate::pages) fn close_once_saved(&mut self, busy: bool) -> bool {
        if self.reason != Reason::Read {
            self.reason = Reason::CallsBack;
            return true;
        }
        self.queue.held = false;
        self.queue.closing = busy || self.queue.unsaved();
        self.queue.closing
    }

    pub(in crate::pages) fn closing(&self) -> bool {
        self.queue.closing
    }

    pub(in crate::pages) fn closes(&self, busy: bool) -> bool {
        self.queue.closing && !busy && !self.queue.unsaved()
    }
}
