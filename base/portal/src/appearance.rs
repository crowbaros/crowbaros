//! Saved colour scheme, contrast and text size for the Settings portal.

use crowbar_theme::{
    ActiveTheme, ThemeStore, ThemeSubscription, accessibility::ContrastMode, store::WatchHandle, typography::TextSize,
};

/// The portal's `color-scheme` values, from the Settings interface.
const PREFER_DARK: u32 = 1;
const PREFER_LIGHT: u32 = 2;

/// The colour scheme of a saved appearance. Studio mode draws in its own
/// neutral dark colours, so it is dark, as foot's theme takes it.
fn color_scheme(active: &ActiveTheme) -> u32 {
    if active.studio || active.appearance.is_dark() {
        PREFER_DARK
    } else {
        PREFER_LIGHT
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Appearance {
    pub(crate) scheme: u32,
    pub(crate) contrast: u32,
    pub(crate) text_size: TextSize,
}

impl From<&ActiveTheme> for Appearance {
    fn from(active: &ActiveTheme) -> Self {
        Self {
            scheme: color_scheme(active),
            contrast: u32::from(active.contrast == ContrastMode::High),
            text_size: active.text_size,
        }
    }
}

pub(crate) struct Watcher {
    changes: ThemeSubscription,
    current: Appearance,
}

impl Watcher {
    pub(crate) fn new(store: ThemeStore) -> Result<Self, String> {
        let changes = ThemeSubscription::new(store)
            .map_err(|error| format!("The backend could not watch the saved appearance: {error}"))?;
        let current = Appearance::from(&changes.current());
        Ok(Self { changes, current })
    }

    pub(crate) fn current(&self) -> Appearance {
        self.current
    }

    pub(crate) fn follow(self, mut announce: impl FnMut(Appearance) + Send + 'static) -> Result<WatchHandle, String> {
        let mut current = self.current;
        self.changes
            .spawn_with(move |active| {
                let next = Appearance::from(&active);
                if next != current {
                    current = next;
                    announce(next);
                }
                true
            })
            .map_err(|error| format!("The backend could not start the appearance watcher: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{self, Receiver};
    use std::time::Duration;

    const DEADLINE: Duration = Duration::from_secs(3);

    fn follow(dir: &TempDir) -> (WatchHandle, Receiver<u32>) {
        let (tx, rx) = mpsc::channel();
        let handle = Watcher::new(dir.store())
            .unwrap()
            .follow(move |current| tx.send(current.scheme).unwrap())
            .unwrap();
        (handle, rx)
    }

    use crowbar_theme::{
        preferences::{AppearancePreferences, Theme},
        store::WallpaperEdit,
    };

    struct TempDir(tempfile::TempDir);

    impl TempDir {
        fn new() -> Self {
            Self(tempfile::Builder::new().prefix("crowbar-portal-").tempdir().unwrap())
        }

        fn store(&self) -> ThemeStore {
            ThemeStore::new(self.0.path().join("crowbaros"), self.0.path().join("system"))
        }

        fn save(&self, theme: Theme, studio: bool) {
            let prefs = AppearancePreferences {
                theme,
                studio,
                ..AppearancePreferences::default()
            };
            self.store()
                .lock_appearance()
                .unwrap()
                .commit_builtin(&prefs, WallpaperEdit::Restore)
                .unwrap();
        }
    }

    fn scheme_of(dir: &TempDir) -> u32 {
        Watcher::new(dir.store()).unwrap().current().scheme
    }

    #[test]
    fn dark_is_dark_and_light_and_warm_paper_are_light() {
        for (theme, scheme) in [
            (Theme::Dark, PREFER_DARK),
            (Theme::Light, PREFER_LIGHT),
            (Theme::WarmPaper, PREFER_LIGHT),
        ] {
            let dir = TempDir::new();
            dir.save(theme, false);
            assert_eq!(scheme_of(&dir), scheme, "{theme}");
        }
    }

    #[test]
    fn studio_mode_is_dark_whatever_the_theme_beneath_it() {
        for theme in Theme::ALL {
            let dir = TempDir::new();
            dir.save(theme, true);
            assert_eq!(scheme_of(&dir), PREFER_DARK, "{theme}");
        }
    }

    #[test]
    fn catalog_themes_and_studio_mode_follow_the_same_revision() {
        let dir = TempDir::new();
        dir.store().apply_theme("nullkeel-light", None, Some(false)).unwrap();
        assert_eq!(scheme_of(&dir), PREFER_LIGHT);
        dir.store().apply_theme("tokyo-night", None, Some(false)).unwrap();
        assert_eq!(scheme_of(&dir), PREFER_DARK);
        dir.store().apply_theme("nullkeel-light", None, Some(true)).unwrap();
        assert_eq!(scheme_of(&dir), PREFER_DARK);
    }

    #[test]
    fn nothing_saved_is_the_default_dark() {
        let dir = TempDir::new();
        assert_eq!(scheme_of(&dir), PREFER_DARK);
        assert!(!dir.store().config_dir().exists());
    }

    #[test]
    fn a_corrupt_or_unsupported_reference_hides_the_previous_light_revision() {
        let dir = TempDir::new();
        dir.save(Theme::Light, false);
        let active = dir.store().active_path();
        let mut head: serde_json::Value = serde_json::from_slice(&std::fs::read(&active).unwrap()).unwrap();
        head["schema_version"] = 99.into();
        for text in ["{not json", "", &head.to_string()] {
            std::fs::write(&active, text).unwrap();
            assert_eq!(scheme_of(&dir), PREFER_DARK, "{text:?}");
        }
    }

    #[test]
    fn a_change_of_scheme_is_reported_once() {
        let dir = TempDir::new();
        dir.save(Theme::Dark, false);
        let (_watch, changes) = follow(&dir);
        assert_eq!(
            changes.recv_timeout(Duration::from_millis(160)),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        dir.save(Theme::Light, false);
        assert_eq!(changes.recv_timeout(DEADLINE).unwrap(), PREFER_LIGHT);
        assert_eq!(
            changes.recv_timeout(Duration::from_millis(160)),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        dir.save(Theme::Dark, false);
        assert_eq!(changes.recv_timeout(DEADLINE).unwrap(), PREFER_DARK);
    }

    #[test]
    fn replaying_an_old_revision_cannot_change_the_announced_scheme() {
        let dir = TempDir::new();
        dir.save(Theme::Dark, false);
        let path = dir.store().active_path();
        let stale = std::fs::read(&path).unwrap();
        dir.save(Theme::Light, false);
        let (_watch, changes) = follow(&dir);
        std::fs::write(&path, stale).unwrap();
        assert_eq!(
            changes.recv_timeout(Duration::from_millis(160)),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
    }

    #[test]
    fn a_changed_file_with_the_same_scheme_is_not_reported() {
        let dir = TempDir::new();
        dir.save(Theme::Light, false);
        let (_watch, changes) = follow(&dir);
        dir.save(Theme::WarmPaper, false);
        assert_eq!(
            changes.recv_timeout(Duration::from_millis(160)),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
    }

    #[test]
    fn a_save_during_startup_is_delivered_when_the_service_starts_listening() {
        let dir = TempDir::new();
        let watcher = Watcher::new(dir.store()).unwrap();
        assert_eq!(watcher.current().scheme, PREFER_DARK);
        dir.save(Theme::Light, false);
        let (tx, rx) = mpsc::channel();
        let _watch = watcher.follow(move |current| tx.send(current.scheme).unwrap()).unwrap();
        assert_eq!(rx.recv_timeout(DEADLINE).unwrap(), PREFER_LIGHT);
        dir.save(Theme::Light, true);
        assert_eq!(rx.recv_timeout(DEADLINE).unwrap(), PREFER_DARK);
        dir.save(Theme::Light, false);
        assert_eq!(rx.recv_timeout(DEADLINE).unwrap(), PREFER_LIGHT);
    }

    #[test]
    fn a_first_save_and_a_removed_file_are_followed() {
        let dir = TempDir::new();
        let (_watch, changes) = follow(&dir);
        dir.save(Theme::Light, false);
        assert_eq!(changes.recv_timeout(DEADLINE).unwrap(), PREFER_LIGHT);
        std::fs::remove_file(dir.store().active_path()).unwrap();
        assert_eq!(changes.recv_timeout(DEADLINE).unwrap(), PREFER_DARK);
    }
}
