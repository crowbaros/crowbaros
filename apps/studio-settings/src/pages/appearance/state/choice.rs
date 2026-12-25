// SPDX-License-Identifier: MIT

use super::{
    AppLook, AppearanceState, Loaded, PICTURE_REFUSED, PictureFile, Step, Unreadable, Written,
    look::Look,
    queue::{Choice, ChosenWallpaper, Queue, Reason, Sending},
};
use crowbar_actions::{
    ActionError, ErrorKind,
    appearance::{AppearancePreferences, PersonalPicture, PreferenceEdits},
};

const MOVED: &str = "The wallpaper was not applied. The desktop changed a moment ago, so choose it again.";
const NOT_UNDONE: &str = "The desktop changed a moment ago, so nothing was undone.";
const LEFT_BEHIND: &str = "The wallpaper you chose next was not applied.";

impl AppearanceState {
    pub(super) fn trim(&mut self) {
        let looks = self.promised();
        let Some(before) = looks.last() else { return };
        let choice = &self.queue.choice;
        let chosen = |id: &String| !self.entry(id).is_some_and(|entry| before.shows(entry.theme()));
        let theme = choice.theme.clone().filter(chosen);
        let shown = match &choice.wallpaper {
            Some(ChosenWallpaper::Follow) => !before.pinned(),
            _ if theme.is_some() => false,
            Some(ChosenWallpaper::Background(name)) => before.background() == Some(name),
            Some(ChosenWallpaper::Own(..)) | None => false,
        };
        let wallpaper = choice.wallpaper.clone().filter(|_| !shown);
        let mut wanted = before.preferences;
        choice.preferences.apply(&mut wanted);
        let preferences = PreferenceEdits::between(&before.preferences, &wanted);
        self.queue.choice = Choice {
            theme,
            wallpaper,
            preferences,
        };
    }

    fn choose(&mut self, act: impl FnOnce(&mut Choice)) {
        self.clear_error();
        act(&mut self.queue.choice);
        self.trim();
    }

    pub(in super::super) fn choose_theme(&mut self, id: &str) -> bool {
        let entry = self.entry(id).filter(|entry| !entry.listed.hidden);
        if !self.editable() || entry.is_none_or(|entry| self.look().shows(entry.theme())) {
            return false;
        }
        let pinned = self.promised().last().is_some_and(Look::pinned);
        let another = self.look().theme() != id;
        self.choose(|choice| {
            choice.theme = Some(id.to_owned());
            if another && !matches!(choice.wallpaper, None | Some(ChosenWallpaper::Own(..))) {
                choice.wallpaper = pinned.then_some(ChosenWallpaper::Follow);
            }
        });
        true
    }

    pub(in super::super) fn choose_background(&mut self, theme: &str, name: &str) -> bool {
        let look = self.look();
        let shown = look.theme() == theme && look.background() == Some(name);
        (!shown || self.opening_picture()) && self.choose_wallpaper(theme, ChosenWallpaper::Background(name.to_owned()))
    }

    pub(in super::super) fn follow_theme(&mut self, theme: &str) -> bool {
        (self.pinned() || self.opening_picture()) && self.choose_wallpaper(theme, ChosenWallpaper::Follow)
    }

    fn choose_wallpaper(&mut self, theme: &str, wallpaper: ChosenWallpaper) -> bool {
        if !self.editable() {
            return false;
        }
        if self.look().theme() != theme {
            self.clear_error();
            self.refuse(MOVED);
            return false;
        }
        self.queue.opening = None;
        self.choose(|choice| choice.wallpaper = Some(wallpaper));
        true
    }

    pub(in super::super) fn edit(&mut self, change: impl FnOnce(&mut AppearancePreferences)) {
        let mut wanted = self.preferences();
        change(&mut wanted);
        let before = self.promised().last().map_or_default(|look| look.preferences);
        self.choose(|choice| choice.preferences = PreferenceEdits::between(&before, &wanted));
    }

    pub(crate) fn open_picture(&mut self) -> u64 {
        self.clear_error();
        self.opened += 1;
        self.queue.opening = Some(self.opened);
        self.opened
    }

    pub(in super::super) fn opening_picture(&self) -> bool {
        self.queue.opening.is_some()
    }

    pub(in super::super) fn picture_opened(
        &mut self,
        opening: u64,
        read: Result<(PersonalPicture, PictureFile), ActionError>,
    ) {
        if self.queue.opening != Some(opening) {
            return;
        }
        self.queue.opening = None;
        match read {
            Ok(_) if self.unreadable.is_some() => self.refuse(PICTURE_REFUSED),
            Ok((picture, file)) => {
                self.queue.choice.wallpaper = Some(ChosenWallpaper::Own(picture, file));
            }
            Err(error) => self.refuse(&error.message),
        }
    }

    pub(in super::super) fn reload(&mut self) -> bool {
        !self.loading && !self.sending() && {
            self.loading = true;
            true
        }
    }

    pub(in super::super) fn sending(&self) -> bool {
        self.queue.sending.is_some()
    }

    pub(in super::super) fn picture_sent(&self) -> Option<&PictureFile> {
        match &self.queue.sending {
            Some(Sending::Choice(choice)) => choice.picture(),
            _ => None,
        }
    }

    pub(in super::super) fn offers_undo(&self) -> bool {
        self.editable() && (self.queue.unsaved() || self.saved().can_undo())
    }

    pub(in super::super) fn undo(&mut self) -> bool {
        if !self.offers_undo() {
            return false;
        }
        self.clear_error();
        if self.queue.waiting() {
            self.queue.choice = Choice::default();
            self.queue.opening = None;
        } else {
            self.queue.undo ^= true;
        }
        true
    }

    pub(in super::super) fn next(&mut self) -> Option<Step> {
        if self.sending() || !self.editable() {
            return None;
        }
        let shown = self.saved().wallpaper_status();
        let (sending, step) = if std::mem::take(&mut self.queue.undo) && self.saved().can_undo() {
            (Sending::Undo, Step::Undo(shown.revision))
        } else if self.queue.choice.is_empty() {
            return None;
        } else {
            let choice = std::mem::take(&mut self.queue.choice);
            let step = Step::Apply(Box::new(choice.change(shown)), shown);
            (Sending::Choice(Box::new(choice)), step)
        };
        self.queue.sending = Some(sending);
        Some(step)
    }

    pub(in super::super) fn reset(&mut self) -> Option<Step> {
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

    pub(in super::super) fn finish(&mut self, result: Result<Written, ActionError>) {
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
                if now != promised && self.queue.choice.drop_wallpaper_of_theme() {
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

    pub(in super::super) fn observe(&mut self, read: Loaded) {
        self.loading = false;
        self.library = read.library;
        self.favorites = read.favorites;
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
                    self.refuse(PICTURE_REFUSED);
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
        if self.queue.choice.drop_wallpaper() | self.queue.opening.take().is_some() {
            self.refuse(MOVED);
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

    pub(in super::super) fn refuse(&mut self, message: &str) {
        if std::mem::take(&mut self.queue.closing) {
            self.reason = Reason::CallsBack;
        } else if self.reason == Reason::Read {
            self.reason = Reason::Unread;
        }
        self.tell(message);
    }

    pub(in super::super) fn clear_error(&mut self) {
        self.error = None;
        self.reason = Reason::Read;
    }

    pub(in super::super) fn drawn(&mut self) {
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

    pub(in super::super) fn close_once_saved(&mut self) -> bool {
        if self.reason != Reason::Read {
            self.reason = Reason::CallsBack;
            return true;
        }
        self.queue.closing = self.queue.unsaved();
        self.queue.closing
    }

    pub(in super::super) fn closes(&self) -> bool {
        self.queue.closing && !self.queue.unsaved()
    }
}
