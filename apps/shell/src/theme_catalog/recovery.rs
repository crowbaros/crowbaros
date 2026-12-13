// SPDX-License-Identifier: MIT

use super::{LauncherClient, LockReporter, Update};
use crate::theme::{Appearance, Preferences, ThemeCatalog};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[derive(Default)]
struct State {
    latest: u64,
    minimum: u64,
    pending: bool,
}

#[derive(Clone, Default)]
pub(crate) struct Recovery(Arc<Mutex<State>>);

impl gpui::Global for Recovery {}

impl Recovery {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn accepts(&self, revision: u64) -> bool {
        let mut state = self.state();
        if state.pending || revision < state.minimum {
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
        state.minimum = state.latest.saturating_add(1);
        state.pending = true;
        true
    }

    fn finish(&self, revision: Option<u64>) {
        let mut state = self.state();
        if let Some(confirmed) = revision {
            state.latest = state.latest.max(confirmed);
            state.minimum = state.minimum.max(confirmed);
        }
        state.pending = false;
    }

    pub(crate) fn request(&self, launcher: LauncherClient, locks: Option<LockReporter>) {
        if !self.begin() {
            return;
        }
        let recovery = self.clone();
        let worker = std::thread::Builder::new()
            .name("shell-recover-appearance".into())
            .spawn(move || {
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
