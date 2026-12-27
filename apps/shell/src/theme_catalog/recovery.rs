// SPDX-License-Identifier: MIT

use super::previews::{Preview, Previews};
use super::{LauncherClient, LockReporter, Subscription, Update};
use crate::theme::{Appearance, Preferences, ThemeCatalog};
use crowbar_theme::{ActiveTheme, wallpaper::Info};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

enum Outcome {
    Saved(u64),
    Refused(u64),
    Unconfirmed,
}

#[derive(Clone, PartialEq)]
pub(crate) struct SavedLook {
    pub(crate) revision: u64,
    pub(crate) active: ActiveTheme,
    pub(crate) wallpaper: Option<Info>,
    pub(crate) lock_wallpaper: Option<Info>,
}

impl SavedLook {
    fn next(last: Option<&Self>, read: &Appearance) -> Option<Self> {
        let mut next = Self {
            revision: read.revision,
            active: read.catalog.active.clone(),
            wallpaper: read.wallpaper.clone(),
            lock_wallpaper: read.lock_wallpaper.clone(),
        };
        if read.trial_sequence.is_some() {
            let last = last?;
            next.active = last.active.clone();
            next.active.follow_saved(&read.catalog.active);
            next.wallpaper.clone_from(&last.wallpaper);
        }
        Some(next)
    }
}

#[derive(Default)]
struct State {
    watch: Option<Weak<Subscription>>,
    trials: Arc<Previews>,
    committed: Option<Update>,
    look: Option<SavedLook>,
    latest: u64,
    retired_through: Option<u64>,
    generation: u64,
    pending: bool,
}

impl State {
    fn accepts(&self, revision: u64) -> bool {
        !self.pending && self.retired_through.is_none_or(|cutoff| revision > cutoff)
    }
}

type FrameWriter = dyn FnMut(&ActiveTheme) -> anyhow::Result<()> + Send;

#[derive(Clone, Default)]
pub(crate) struct Recovery {
    state: Arc<Mutex<State>>,
    frames: Option<Arc<Mutex<FrameWriter>>>,
    locks: Option<LockReporter>,
}

impl gpui::Global for Recovery {}

impl Recovery {
    pub(super) fn new(
        locks: LockReporter,
        set_frames: impl FnMut(&ActiveTheme) -> anyhow::Result<()> + Send + 'static,
    ) -> Self {
        Self {
            frames: Some(Arc::new(Mutex::new(set_frames))),
            locks: Some(locks),
            ..Self::default()
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn attach(&self, watch: &Arc<Subscription>) {
        let mut state = self.state();
        state.watch = Some(Arc::downgrade(watch));
    }

    pub(super) fn detach(&self) {
        let mut state = self.state();
        if state.watch.take().is_some() {
            state.trials = Arc::default();
        }
    }

    pub(crate) fn preview(&self) -> Preview {
        Preview::new(&self.state().trials, self.locks.clone())
    }

    pub(crate) fn accepts_trial(&self, sequence: u64, requires_receipt: bool) -> bool {
        self.state().trials.accepts(sequence, requires_receipt)
    }

    pub(crate) fn learn(&self, read: &Appearance) -> bool {
        let mut state = self.state();
        let last = state.look.as_ref();
        let revision = last.map(|last| last.revision);
        if !state.accepts(read.revision) || revision.is_some_and(|last| read.revision != 0 && read.revision < last) {
            return false;
        }
        let Some(next) = SavedLook::next(last, read) else {
            return false;
        };
        let replaced = last.is_some_and(|last| *last != next);
        state.look = Some(next);
        replaced
    }

    pub(crate) fn saved_look(&self) -> Option<SavedLook> {
        self.state().look.clone()
    }

    pub(crate) fn remember(&self, update: &Update) {
        if update.saved.trial_sequence.is_some() {
            return;
        }
        let mut state = self.state();
        if state
            .committed
            .as_ref()
            .is_none_or(|last| last.saved.revision <= update.saved.revision)
        {
            state.committed = Some(update.clone());
        }
    }

    pub(crate) fn committed(&self, revision: u64, preferences: &Preferences, catalog: Option<&ThemeCatalog>) -> Update {
        if let Some(saved) = self
            .state()
            .committed
            .as_ref()
            .filter(|saved| saved.saved.revision >= revision)
        {
            return saved.clone();
        }
        let mut safe = reset(preferences, catalog);
        safe.saved.revision = revision;
        safe.saved.catalog.shipped_backgrounds.clear();
        safe
    }

    pub(super) fn track_picture(&self, sequence: u64, socket: &Arc<std::os::unix::net::UnixStream>) -> bool {
        self.state().trials.track(sequence, socket)
    }

    pub(super) fn published(&self, saved: &Appearance) -> bool {
        if let Some(sequence) = saved.trial_sequence
            && saved.requires_receipt
        {
            return self.state().trials.published(sequence);
        }
        self.accepts_snapshot(saved)
    }

    pub(super) fn start_read(&self, revision: u64) -> Option<u64> {
        let mut state = self.state();
        state.latest = state.latest.max(revision);
        (!state.pending).then_some(state.generation)
    }

    pub(super) fn start_transfer(&self, generation: u64, revision: u64) -> bool {
        let mut state = self.state();
        if state.generation != generation && !state.pending {
            return false;
        }
        state.latest = state.latest.max(revision);
        state.accepts(revision)
    }

    pub(crate) fn accepts_snapshot(&self, saved: &Appearance) -> bool {
        self.accepts(saved.revision)
            && match saved.trial_sequence {
                Some(sequence) => self.accepts_trial(sequence, saved.requires_receipt),
                None => !saved.requires_receipt,
            }
    }

    pub(super) fn frame(&self, saved: Option<&Appearance>, theme: &ActiveTheme) -> anyhow::Result<()> {
        if let Some(frames) = &self.frames {
            let mut write = frames.lock().unwrap_or_else(PoisonError::into_inner);
            if saved.is_none_or(|choice| self.accepts_snapshot(choice)) {
                write(theme)?;
            }
        }
        Ok(())
    }

    pub(super) fn accepts(&self, revision: u64) -> bool {
        let mut state = self.state();
        if !state.accepts(revision) {
            return false;
        }
        state.latest = state.latest.max(revision);
        true
    }

    fn begin(&self) -> bool {
        let mut state = self.state();
        if state.pending {
            return false;
        }
        state.retired_through = Some(state.latest);
        state.generation = state.generation.wrapping_add(1);
        state.pending = true;
        state.look = None;
        true
    }

    fn finish(&self, outcome: Outcome) {
        let mut state = self.state();
        let cutoff = match outcome {
            Outcome::Saved(revision) => {
                state.latest = state.latest.max(revision);
                revision.checked_sub(1)
            }
            Outcome::Refused(revision) => {
                state.latest = state.latest.max(revision);
                Some(revision)
            }
            Outcome::Unconfirmed => Some(state.latest),
        };
        state.retired_through = state.retired_through.max(cutoff);
        state.pending = false;
    }

    fn unconfirmed(&self) {
        let watch = self.state().watch.as_ref().and_then(Weak::upgrade);
        let mut inbox = watch
            .as_ref()
            .map(|watch| watch.reader.lock().unwrap_or_else(PoisonError::into_inner));
        if let Some(reader) = &mut inbox {
            let through = reader.retire_pending();
            let mut state = self.state();
            state.latest = state.latest.max(through);
        }
        self.finish(Outcome::Unconfirmed);
    }

    pub(crate) fn request(&self, defaults: ActiveTheme, launcher: LauncherClient, locks: Option<LockReporter>) {
        if !self.begin() {
            return;
        }
        let recovery = self.clone();
        let worker = std::thread::Builder::new()
            .name("shell-recover-appearance".into())
            .spawn(move || {
                let retry = recovery.frame(None, &defaults).is_err();
                let outcome = match launcher.reset_appearance() {
                    Ok(saved) => {
                        if let Some(notice) = saved.notice {
                            log::warn!("Appearance recovery: {notice}");
                        }
                        Outcome::Saved(saved.revision)
                    }
                    Err(error) => {
                        log::warn!("Could not confirm appearance recovery: {}", error.message);
                        error.revision.map_or(Outcome::Unconfirmed, Outcome::Refused)
                    }
                };
                if retry && let Err(error) = recovery.frame(None, &defaults) {
                    log::warn!("Restoring compositor colors: {error}");
                }
                match outcome {
                    Outcome::Unconfirmed => recovery.unconfirmed(),
                    known => recovery.finish(known),
                }
                if let Some(locks) = locks {
                    locks.refresh();
                }
            });
        if let Err(error) = worker {
            self.finish(Outcome::Unconfirmed);
            log::warn!("Could not start appearance recovery: {error}");
        }
    }
}

#[cfg(test)]
pub(crate) fn fallback(reduced_motion: bool, catalog: Option<&ThemeCatalog>) -> Update {
    reset(
        &Preferences {
            reduced_motion,
            ..Preferences::default()
        },
        catalog,
    )
}

#[cfg(test)]
pub(crate) fn showing(theme: &crowbar_theme::Theme) -> ThemeCatalog {
    let mut catalog = fallback(true, None).saved.catalog;
    catalog.active = ActiveTheme::from_theme(theme, None);
    catalog
}

pub(crate) fn reset(current: &Preferences, catalog: Option<&ThemeCatalog>) -> Update {
    let active = ActiveTheme::fallback();
    Update {
        saved: Appearance {
            revision: 0,
            trial_sequence: None,
            requires_receipt: false,
            wallpaper: None,
            catalog: ThemeCatalog {
                active_in_catalog: false,
                shipped_backgrounds: vec![active.builtin_wallpaper.background_filename().to_owned()],
                active,
                original_family: None,
                lock_original_family: None,
                themes: catalog.map_or_default(|current| current.themes.clone()),
            },
            preferences: Preferences {
                reduced_motion: current.reduced_motion,
                ..Preferences::default()
            },
            lock_wallpaper: None,
        },
        image: None,
        lock_image: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_observes_pending_notices_without_retiring_a_confirmed_reset() {
        for confirmation in [None, Some(6)] {
            let gate = Recovery::default();
            assert!(gate.accepts(5));
            assert!(gate.begin());
            assert!(gate.start_read(6).is_none());
            assert!(gate.start_read(5).is_none());
            gate.finish(confirmation.map_or(Outcome::Unconfirmed, Outcome::Saved));
            let generation = gate.start_read(6).unwrap();
            assert_eq!(gate.start_transfer(generation, 6), confirmation.is_some());
            assert_eq!(gate.accepts(6), confirmation.is_some());
            let next = gate.start_read(7).unwrap();
            assert!(gate.start_transfer(next, 7));
            assert!(gate.accepts(7));
        }
    }

    #[test]
    fn a_preview_or_an_older_read_never_hides_what_was_saved_last() {
        let info = |mark: u8| Info {
            revision: format!("{mark:02x}").repeat(16),
            width: 1,
            height: 1,
            origin: crowbar_theme::wallpaper::Origin::Personal,
            reduced_from: None,
        };
        let read = |revision, trial_sequence, desktop, own| {
            let mut read = fallback(true, None).saved;
            read.revision = revision;
            read.trial_sequence = trial_sequence;
            read.wallpaper = Some(info(desktop));
            read.lock_wallpaper = Some(info(own));
            read
        };
        let gate = Recovery::default();
        assert!(!gate.learn(&read(4, Some(1), 9, 9)));
        assert!(gate.saved_look().is_none());
        for (next, newer, desktop, own) in [
            (read(5, None, 1, 2), false, 1, 2),
            (read(5, Some(2), 9, 2), false, 1, 2),
            (read(6, Some(2), 9, 3), true, 1, 3),
            (read(5, None, 8, 8), false, 1, 3),
            (read(6, None, 1, 3), false, 1, 3),
            (read(7, Some(3), 9, 3), true, 1, 3),
            (read(7, None, 4, 3), true, 4, 3),
        ] {
            assert_eq!(gate.learn(&next), newer);
            let look = gate.saved_look().unwrap();
            assert_eq!(
                (look.wallpaper, look.lock_wallpaper),
                (Some(info(desktop)), Some(info(own)))
            );
        }
        assert!(gate.begin());
        assert!(!gate.learn(&read(8, None, 5, 5)));
        assert!(gate.saved_look().is_none());
        gate.finish(Outcome::Refused(8));
        assert!(!gate.learn(&read(8, None, 5, 5)));
        assert!(gate.saved_look().is_none());
        assert!(!gate.learn(&read(9, None, 6, 6)));
        assert_eq!(gate.saved_look().unwrap().wallpaper, Some(info(6)));
    }

    #[test]
    fn recovery_refusal_keeps_the_reported_boundary_when_a_later_save_races_the_reply() {
        for during_reset in [true, false] {
            let gate = Recovery::default();
            assert!(gate.accepts(5));
            let old = gate.start_read(5).unwrap();
            assert!(gate.begin());
            if during_reset {
                assert!(!gate.start_transfer(old, 7));
                assert_eq!(gate.start_read(7), None);
            }
            gate.finish(Outcome::Refused(6));
            assert!(!gate.start_transfer(old, 7));
            assert!(!gate.accepts(6));
            let current = gate.start_read(7).unwrap();
            assert!(gate.start_transfer(current, 7));
            assert!(gate.accepts(7));
        }
    }

    #[test]
    fn recovery_at_exhaustion_keeps_the_local_fallback() {
        let gate = Recovery::default();
        assert!(gate.accepts(u64::MAX));
        assert!(gate.begin());
        gate.finish(Outcome::Unconfirmed);
        assert!(!gate.accepts(u64::MAX));
    }

    #[test]
    fn a_second_recovery_failure_cannot_revive_a_picture_before_the_first_reset() {
        let gate = Recovery::default();
        assert!(gate.accepts(7));
        assert!(gate.begin());
        gate.finish(Outcome::Saved(10));
        assert!(!gate.accepts(9));
        assert!(gate.begin());
        gate.finish(Outcome::Unconfirmed);
        assert!(!gate.accepts(9));
        assert!(!gate.accepts(10));
        assert!(gate.accepts(11));
    }

    #[test]
    fn recovery_coalesces_requests_and_keeps_a_local_fallback_when_the_service_fails() {
        let gate = Recovery::default();
        assert!(gate.accepts(7));
        assert!(gate.begin());
        assert!(!gate.begin());
        assert!(!gate.accepts(8));
        gate.finish(Outcome::Unconfirmed);
        assert!(!gate.accepts(7));
        assert!(gate.accepts(8));
        assert!(gate.begin());
        gate.finish(Outcome::Saved(10));
        assert!(!gate.accepts(9));
        assert!(gate.accepts(10));
        assert!(gate.accepts(11));
        let safe = fallback(true, None);
        assert_eq!(safe.saved.catalog.active, crowbar_theme::ActiveTheme::fallback());
        assert!(safe.saved.preferences.reduced_motion);
        assert!(safe.image.is_none());
        assert!(safe.saved.wallpaper.is_none());
    }
}
