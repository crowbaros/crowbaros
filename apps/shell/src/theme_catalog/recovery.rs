// SPDX-License-Identifier: MIT

use super::{LauncherClient, LockReporter, Subscription, Update};
use crate::theme::{Appearance, Preferences, ThemeCatalog};
use crowbar_theme::ThemeColors;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

#[derive(Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Following,
    Pending,
    Unconfirmed,
}

#[derive(Default)]
struct State {
    watch: Weak<Subscription>,
    latest: u64,
    retired_through: Option<u64>,
    generation: u64,
    phase: Phase,
}

impl State {
    fn accepts(&self, revision: u64) -> bool {
        self.phase != Phase::Pending && self.retired_through.is_none_or(|cutoff| revision > cutoff)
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
        self.state().watch = Arc::downgrade(watch);
    }

    pub(super) fn start_read(&self, revision: u64) -> Option<u64> {
        let mut state = self.state();
        state.latest = state.latest.max(revision);
        (state.phase != Phase::Pending).then_some(state.generation)
    }

    pub(super) fn start_transfer(&self, generation: u64, revision: u64) -> bool {
        let mut state = self.state();
        state.latest = state.latest.max(revision);
        if state.generation != generation {
            if state.phase == Phase::Unconfirmed {
                state.retired_through = state.retired_through.max(Some(revision));
            }
            return false;
        }
        state.accepts(revision)
    }

    pub(super) fn frame(&self, revision: Option<u64>, colors: &ThemeColors) -> anyhow::Result<()> {
        if let Some(frames) = &self.frames {
            let mut write = frames.lock().unwrap_or_else(PoisonError::into_inner);
            if revision.is_none_or(|n| self.accepts(n)) {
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
        if state.phase == Phase::Pending {
            return false;
        }
        state.retired_through = Some(state.latest);
        state.generation = state.generation.wrapping_add(1);
        state.phase = Phase::Pending;
        true
    }

    fn finish(&self, revision: Option<u64>) {
        let watch = if revision.is_none() {
            self.state().watch.upgrade()
        } else {
            None
        };
        let mut inbox = watch
            .as_ref()
            .map(|watch| watch.reader.lock().unwrap_or_else(PoisonError::into_inner));
        let through = inbox.as_mut().map_or(0, |reader| reader.retire_pending());
        let mut state = self.state();
        state.latest = state.latest.max(through);
        if let Some(confirmed) = revision {
            state.latest = state.latest.max(confirmed);
            state.retired_through = state.retired_through.max(confirmed.checked_sub(1));
            state.phase = Phase::Following;
        } else {
            state.retired_through = Some(state.latest);
            state.phase = Phase::Unconfirmed;
        }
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
                let revision = match launcher.reset_appearance() {
                    Ok(saved) => {
                        if let Some(notice) = saved.notice {
                            log::warn!("Appearance recovery: {notice}");
                        }
                        Some(saved.revision)
                    }
                    Err(error) => {
                        log::warn!("Could not confirm appearance recovery: {error}");
                        None
                    }
                };
                if retry && let Err(error) = recovery.frame(None, &defaults) {
                    log::warn!("Restoring compositor colors: {error}");
                }
                recovery.finish(revision);
                if let Some(locks) = locks {
                    locks.refresh();
                }
            });
        if let Err(error) = worker {
            self.finish(None);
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
            gate.finish(confirmation);
            let generation = gate.start_read(6).unwrap();
            assert_eq!(gate.start_transfer(generation, 6), confirmation.is_some());
            assert_eq!(gate.accepts(6), confirmation.is_some());
            let next = gate.start_read(7).unwrap();
            assert!(gate.start_transfer(next, 7));
            assert!(gate.accepts(7));
        }
    }

    #[test]
    fn recovery_at_exhaustion_keeps_the_local_fallback() {
        let gate = Recovery::default();
        assert!(gate.accepts(u64::MAX));
        assert!(gate.begin());
        gate.finish(None);
        assert!(!gate.accepts(u64::MAX));
    }

    #[test]
    fn a_second_recovery_failure_cannot_revive_a_picture_before_the_first_reset() {
        let gate = Recovery::default();
        assert!(gate.accepts(7));
        assert!(gate.begin());
        gate.finish(Some(10));
        assert!(!gate.accepts(9));
        assert!(gate.begin());
        gate.finish(None);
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
        gate.finish(None);
        assert!(!gate.accepts(7));
        assert!(gate.accepts(8));
        assert!(gate.begin());
        gate.finish(Some(10));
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
