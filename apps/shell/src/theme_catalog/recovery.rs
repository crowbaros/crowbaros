// SPDX-License-Identifier: MIT

use super::{LauncherClient, LockReporter, Subscription, Update};
use crate::theme::{Appearance, Preferences, ThemeCatalog};
use crowbar_theme::ThemeColors;
use std::sync::{
    Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak,
    atomic::{AtomicU64, Ordering},
};

pub(crate) struct Preview {
    retired: Weak<AtomicU64>,
    receipt: Arc<OnceLock<Receipt>>,
}

struct Receipt {
    retired: Weak<AtomicU64>,
    sequence: u64,
}

impl Drop for Receipt {
    fn drop(&mut self) {
        if let Some(retired) = self.retired.upgrade() {
            retired.fetch_max(self.sequence, Ordering::AcqRel);
        }
    }
}

impl Preview {
    pub(crate) fn record(&self) -> impl FnOnce(u64) + Send + 'static + use<> {
        let retired = self.retired.clone();
        let receipt = Arc::downgrade(&self.receipt);
        move |sequence| {
            let Some(through) = retired.upgrade() else { return };
            through.fetch_max(sequence.saturating_sub(1), Ordering::AcqRel);
            let trial = Receipt { retired, sequence };
            if let Some(slot) = receipt.upgrade() {
                let _ = slot.set(trial);
            }
        }
    }

    pub(crate) fn current(&self) -> bool {
        self.retired.upgrade().is_some_and(|retired| {
            self.receipt
                .get()
                .is_none_or(|receipt| receipt.sequence > retired.load(Ordering::Acquire))
        })
    }
}

enum Outcome {
    Saved(u64),
    Refused(u64),
    Unconfirmed,
}

#[derive(Default)]
struct State {
    watch: Weak<Subscription>,
    retired_trials: Arc<AtomicU64>,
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

type FrameWriter = dyn FnMut(&ThemeColors) -> anyhow::Result<()> + Send;

#[derive(Clone, Default)]
pub(crate) struct Recovery {
    state: Arc<Mutex<State>>,
    frames: Option<Arc<Mutex<FrameWriter>>>,
}

impl gpui::Global for Recovery {}

impl Recovery {
    pub(super) fn new(set_theme: impl FnMut(&ThemeColors) -> anyhow::Result<()> + Send + 'static) -> Self {
        Self {
            frames: Some(Arc::new(Mutex::new(set_theme))),
            ..Self::default()
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn attach(&self, watch: &Arc<Subscription>) {
        let mut state = self.state();
        state.watch = Arc::downgrade(watch);
        state.retired_trials = Arc::default();
    }

    pub(crate) fn preview(&self) -> Preview {
        Preview {
            retired: Arc::downgrade(&self.state().retired_trials),
            receipt: Arc::default(),
        }
    }

    pub(crate) fn accepts_trial(&self, sequence: u64) -> bool {
        sequence > self.state().retired_trials.load(Ordering::Acquire)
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

    pub(super) fn accepts_snapshot(&self, saved: &Appearance) -> bool {
        self.accepts(saved.revision) && saved.trial_sequence.is_none_or(|sequence| self.accepts_trial(sequence))
    }

    pub(super) fn frame(&self, saved: Option<&Appearance>, colors: &ThemeColors) -> anyhow::Result<()> {
        if let Some(frames) = &self.frames {
            let mut write = frames.lock().unwrap_or_else(PoisonError::into_inner);
            if saved.is_none_or(|choice| self.accepts_snapshot(choice)) {
                write(colors)?;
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
        let watch = self.state().watch.upgrade();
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

    pub(crate) fn request(&self, launcher: LauncherClient, locks: Option<LockReporter>) {
        if !self.begin() {
            return;
        }
        let recovery = self.clone();
        let worker = std::thread::Builder::new()
            .name("shell-recover-appearance".into())
            .spawn(move || {
                let defaults = crowbar_theme::ActiveTheme::fallback().colors;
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

pub(crate) fn fallback(reduced_motion: bool, catalog: Option<&ThemeCatalog>) -> Update {
    let preferences = Preferences {
        reduced_motion,
        ..Preferences::default()
    };
    let active = crowbar_theme::ActiveTheme::fallback();
    Update {
        saved: Appearance {
            revision: 0,
            trial_sequence: None,
            wallpaper: None,
            catalog: ThemeCatalog {
                active_in_catalog: false,
                active,
                shipped_backgrounds: vec![preferences.wallpaper.background_filename().to_owned()],
                original_family: None,
                themes: catalog.map_or_default(|current| current.themes.clone()),
            },
            preferences,
        },
        image: None,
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
