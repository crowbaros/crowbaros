//! The person's saved appearance, as the portal's colour scheme.

use crowbar_theme::{ActiveTheme, ThemeStore};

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

/// Follows the saved appearance: reads it once, and then again only when its
/// file has changed. With no saved appearance, or one that cannot be read,
/// the store gives CrowbarOS's default, Nullkeel Dark, as the shell and the
/// apps draw then.
pub(crate) struct Watcher {
    store: ThemeStore,
    fingerprint: Option<(u64, u64)>,
    scheme: u32,
}

impl Watcher {
    pub(crate) fn new(store: ThemeStore) -> Self {
        let fingerprint = store.active_fingerprint();
        let scheme = color_scheme(&store.load_active());
        Self {
            store,
            fingerprint,
            scheme,
        }
    }

    /// The colour scheme as last read.
    pub(crate) fn scheme(&self) -> u32 {
        self.scheme
    }

    /// Looks at the saved appearance again, and gives the new colour scheme
    /// when it differs from the last one. A file that changed while its
    /// scheme did not, as with a new background, gives nothing.
    pub(crate) fn poll(&mut self) -> Option<u32> {
        let fingerprint = self.store.active_fingerprint();
        if fingerprint == self.fingerprint {
            return None;
        }
        self.fingerprint = fingerprint;
        let scheme = color_scheme(&self.store.load_active());
        if scheme == self.scheme {
            return None;
        }
        self.scheme = scheme;
        Some(scheme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        Watcher::new(dir.store()).scheme()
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
        let mut watcher = Watcher::new(dir.store());
        assert_eq!(watcher.poll(), None);
        dir.save(Theme::Light, false);
        assert_eq!(watcher.poll(), Some(PREFER_LIGHT));
        assert_eq!(watcher.poll(), None);
        assert_eq!(watcher.scheme(), PREFER_LIGHT);
        dir.save(Theme::Dark, false);
        assert_eq!(watcher.poll(), Some(PREFER_DARK));
    }

    #[test]
    fn a_changed_file_with_the_same_scheme_is_not_reported() {
        let dir = TempDir::new();
        dir.save(Theme::Light, false);
        let mut watcher = Watcher::new(dir.store());
        dir.save(Theme::WarmPaper, false);
        assert_eq!(watcher.poll(), None);
        assert_eq!(watcher.scheme(), PREFER_LIGHT);
    }

    #[test]
    fn a_first_save_and_a_removed_file_are_followed() {
        let dir = TempDir::new();
        let mut watcher = Watcher::new(dir.store());
        assert_eq!(watcher.scheme(), PREFER_DARK);
        dir.save(Theme::Light, false);
        assert_eq!(watcher.poll(), Some(PREFER_LIGHT));
        std::fs::remove_file(dir.store().active_path()).unwrap();
        assert_eq!(watcher.poll(), Some(PREFER_DARK));
    }
}
