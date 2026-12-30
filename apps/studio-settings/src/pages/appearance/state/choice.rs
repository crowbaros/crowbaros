// SPDX-License-Identifier: MIT

use super::{
    AppLook, AppearanceState, Choice, Loaded, Step, Unreadable, WALLPAPER_REFUSED, Written,
    look::{Look, Picture},
    queue::{Queue, Reason, Sending, changes_lock_wallpaper, forget_lock_wallpaper, is_of_theme, sent},
};
use crowbar_actions::{
    ActionError, ErrorKind,
    appearance::{
        AppearanceChange, AppearancePreferences, LockWallpaperChange, PreferenceEdits, WallpaperChange, WallpaperTarget,
    },
};
use crowbar_theme::{
    lock_screen::ClockDim,
    wallpaper::{Dim, SetupEdits, Source},
};

const MOVED: &str = "The wallpaper was not applied. The desktop changed a moment ago, so choose it again.";
const KEEP_MOVED: &str =
    "Keep across theme changes stays as it was. The desktop changed a moment ago, so set it again.";
const NOT_UNDONE: &str = "The desktop changed a moment ago, so nothing was undone.";
const LEFT_BEHIND: &str = "The wallpaper you chose next was not applied.";
const LOCK_MOVED: &str =
    "The lock screen wallpaper stays as it was. The desktop changed a moment ago, so choose it again.";
const LOCK_LEFT_BEHIND: &str = "The lock screen wallpaper stays as it was.";

impl AppearanceState {
    pub(super) fn trim(&mut self) {
        let last = std::mem::take(&mut self.queue.choice);
        for choice in std::mem::take(&mut self.queue.ahead).into_iter().chain([last]) {
            self.queue.choice = choice;
            self.trim_choice();
            if !self.queue.choice.is_empty() {
                self.queue.start_another();
            }
        }
        self.queue.drop_last();
    }

    fn trim_choice(&mut self) {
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
        let automatic = self.after(&looks, &by_itself);
        let same_builtin = wanted.picture == Picture::Builtin && wanted.builtin == automatic.builtin;
        let follows = asked.wallpaper == Some(WallpaperChange::Follow) && (!wanted.keep || same_builtin);
        let keeps_wallpaper = (asked.theme.is_none() || follows)
            && automatic.shows_same_wallpaper(&wanted)
            && automatic.background == wanted.background;
        let wallpaper = match (&asked.wallpaper, &wanted.picture) {
            _ if keeps_wallpaper => None,
            (Some(WallpaperChange::Follow), Picture::Builtin) if asked.theme.is_none() && before.is_own() => None,
            (Some(WallpaperChange::Follow), Picture::Theme(name)) if asked.theme.is_none() && before.is_own() => {
                Some(WallpaperChange::Background((*name).to_owned()))
            }
            _ => asked.wallpaper.clone(),
        };
        let kept_by_itself = before.keep && !is_of_theme(wallpaper.as_ref());
        let trimmed = AppearanceChange {
            preferences: PreferenceEdits::between(&before.preferences, &wanted.preferences),
            wallpaper,
            setup: SetupEdits {
                keep: Some(wanted.keep).filter(|keep| *keep != kept_by_itself),
                ..setup
            },
            ..self.trimmed_lock_wallpaper(before, &wanted, &asked)
        };
        self.queue.choice = trimmed;
    }

    fn trimmed_lock_wallpaper(
        &self,
        before: &Look<'_>,
        wanted: &Look<'_>,
        asked: &AppearanceChange,
    ) -> AppearanceChange {
        let (lock_wallpaper, lock_setup) = match (&before.lock, &wanted.lock) {
            (None, None) => (None, SetupEdits::default()),
            (Some(_), None) => (Some(LockWallpaperChange::FollowDesktop), SetupEdits::default()),
            (own, Some(next)) => {
                let shown = own.as_ref().map_or_else(|| wanted.setup(), |own| own.setup());
                let lock_setup = SetupEdits {
                    keep: None,
                    ..SetupEdits::between(&shown, &next.setup())
                };
                let named = asked.lock_wallpaper.clone().or(Some(LockWallpaperChange::Own));
                (
                    named.filter(|_| before.lock_backdrop() != wanted.lock_backdrop()),
                    lock_setup,
                )
            }
        };
        AppearanceChange {
            lock_wallpaper,
            lock_setup,
            ..asked.clone()
        }
    }

    fn choose_for_desktop(&mut self, act: impl FnOnce(&mut AppearanceChange)) {
        self.part_from_lock_screen();
        self.choose(act);
    }

    fn part_from_lock_screen(&mut self) {
        if changes_lock_wallpaper(&self.queue.choice) {
            self.queue.start_another();
        }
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
        if another && stays && look.picture == Picture::Builtin && is_of_theme(self.queue.choice.wallpaper.as_ref()) {
            self.queue.start_another();
        }
        self.choose_for_desktop(|choice| {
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
        self.choose_for_desktop(|choice| {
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
        self.choose_for_desktop(|choice| {
            choice.wallpaper = Some(match wallpaper {
                Choice::Picture(source) => WallpaperChange::Picture(source.clone()),
                Choice::Plain(kind) => WallpaperChange::Plain(*kind),
            });
            choice.setup.keep = Some(keep);
        });
        true
    }

    pub(in crate::pages) fn choose_wallpaper_on(&mut self, target: WallpaperTarget, wallpaper: &Choice) -> bool {
        match target {
            WallpaperTarget::Desktop => self.choose_wallpaper(wallpaper),
            WallpaperTarget::Lock => self.choose_lock_wallpaper(wallpaper),
        }
    }

    fn choose_lock_wallpaper(&mut self, wallpaper: &Choice) -> bool {
        if !self.editable() {
            return false;
        }
        let chosen = match wallpaper {
            Choice::Picture(source) => LockWallpaperChange::Picture(source.clone()),
            Choice::Plain(kind) => LockWallpaperChange::Plain(*kind),
        };
        let on_show = !self.lock_screen_follows() && self.in_use(WallpaperTarget::Lock).as_ref() == Some(wallpaper);
        if !on_show {
            self.change_lock_wallpaper(chosen);
            return true;
        }
        if self.queue.unsaved() || matches!(wallpaper, Choice::Plain(_)) {
            return false;
        }
        self.clear_error();
        self.queue.choice.lock_wallpaper = Some(chosen);
        true
    }

    pub(in crate::pages) fn follow_desktop(&mut self, follows: bool) -> bool {
        if !self.editable() || self.lock_screen_follows() == follows {
            return false;
        }
        self.change_lock_wallpaper(if follows {
            LockWallpaperChange::FollowDesktop
        } else {
            LockWallpaperChange::Own
        });
        true
    }

    fn change_lock_wallpaper(&mut self, wallpaper: LockWallpaperChange) {
        if self.queue.choice.lock_wallpaper == Some(LockWallpaperChange::FollowDesktop) {
            self.queue.start_another();
        }
        self.choose(|choice| {
            if wallpaper == LockWallpaperChange::FollowDesktop {
                choice.lock_setup = SetupEdits::default();
            }
            choice.lock_wallpaper = Some(wallpaper);
        });
    }

    pub(in crate::pages) fn adjust_on(&mut self, target: WallpaperTarget, setup: SetupEdits) {
        match target {
            WallpaperTarget::Desktop => self.adjust(setup),
            WallpaperTarget::Lock if self.lock_screen_follows() => {}
            WallpaperTarget::Lock => self.choose(|choice| choice.lock_setup = choice.lock_setup.then(setup)),
        }
    }

    pub(in crate::pages) fn adjust(&mut self, setup: SetupEdits) {
        self.part_from_lock_screen();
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

    pub(in crate::pages) fn hold_dim(&mut self, target: WallpaperTarget, dim: Dim) {
        if target == WallpaperTarget::Lock && self.lock_screen_follows() {
            return;
        }
        self.adjust_on(
            target,
            SetupEdits {
                dim: Some(dim),
                ..SetupEdits::default()
            },
        );
        self.queue.held = true;
    }

    pub(in crate::pages) fn hold_clock_dim(&mut self, dim: ClockDim) {
        self.edit(|preferences| preferences.lock_clock_dim = dim);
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
        let needs = |choice: &AppearanceChange| {
            matches!(&choice.wallpaper, Some(WallpaperChange::Picture(chosen)) if chosen == source)
                || matches!(&choice.lock_wallpaper, Some(LockWallpaperChange::Picture(chosen)) if chosen == source)
        };
        let waiting = self.queue.ahead.iter().chain([&self.queue.choice]);
        waiting.chain(sending.map(Box::as_ref)).any(needs)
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
            self.queue.drop_last();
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
        } else {
            let held = self.queue.held || self.queue.choice.is_empty();
            let last = || std::mem::take(&mut self.queue.choice);
            let choice = self.queue.ahead.pop_front().or_else(|| (!held).then(last))?;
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
        let theme = |state: &Self| state.on_its_way().last().map(|look| look.theme().to_owned());
        let (promised, seen) = (theme(self), self.look().lock_backdrop());
        let Some(sent) = self.queue.sending.take() else { return };
        match result {
            Ok(written) => {
                let before = self.latest.as_ref().map(AppLook::of);
                let expected = self.saved().revision() + u64::from(written.changed);
                let alone = sent == Sending::Reset || written.desktop.revision.choice().revision() == expected;
                let nothing_to_undo = !written.changed && std::mem::take(&mut self.queue.undo);
                self.latest = Some(written.desktop);
                if !self.saved().can_undo() {
                    self.queue.undo = false;
                }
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
                if theme(self) != promised && self.queue.drop_wallpapers_of_the_theme() {
                    self.refuse(LEFT_BEHIND);
                }
                if error.kind == ErrorKind::Conflict {
                    self.leave_behind_the_unseen();
                } else {
                    if self.look().lock_backdrop() != seen && self.forget_lock_wallpapers() {
                        self.refuse(LOCK_LEFT_BEHIND);
                    }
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
        let (mut wallpaper, mut keep) = (false, false);
        for choice in self.queue.all() {
            keep |= choice.setup.keep.take().is_some();
            wallpaper |= choice.wallpaper.take().is_some();
        }
        if wallpaper {
            self.refuse(MOVED);
        } else if keep {
            self.refuse(KEEP_MOVED);
        }
        if self.forget_lock_wallpapers() {
            self.refuse(LOCK_MOVED);
        }
        self.queue.close_gaps();
    }

    fn forget_lock_wallpapers(&mut self) -> bool {
        let mut forgot = false;
        for choice in self.queue.all() {
            forgot |= forget_lock_wallpaper(choice);
        }
        forgot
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
