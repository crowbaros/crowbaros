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
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let path = std::env::temp_dir().join(format!("crowbar-portal-{}-{unique}", std::process::id()));
            std::fs::create_dir_all(path.join("crowbaros")).unwrap();
            Self(path)
        }

        fn store(&self) -> ThemeStore {
            ThemeStore::new(self.0.join("crowbaros"), self.0.join("system"))
        }

        fn appearance(&self) -> PathBuf {
            self.0.join("crowbaros/appearance.json")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// `appearance.json` as Studio Settings writes it.
    fn studio_settings_saves(path: &Path, theme: &str, studio: bool) {
        let text = format!(
            r#"{{"schema_version":1,"theme":"{theme}","wallpaper":"signal-feather","studio":{studio},"reduced_motion":true}}"#
        );
        std::fs::write(path, text).unwrap();
    }

    fn scheme_of(dir: &TempDir) -> u32 {
        Watcher::new(dir.store()).scheme()
    }

    #[test]
    fn dark_is_dark_and_light_and_warm_paper_are_light() {
        for (theme, scheme) in [
            ("dark", PREFER_DARK),
            ("light", PREFER_LIGHT),
            ("warm-paper", PREFER_LIGHT),
        ] {
            let dir = TempDir::new();
            studio_settings_saves(&dir.appearance(), theme, false);
            assert_eq!(scheme_of(&dir), scheme, "{theme}");
        }
    }

    #[test]
    fn studio_mode_is_dark_whatever_the_theme_beneath_it() {
        for theme in ["dark", "light", "warm-paper"] {
            let dir = TempDir::new();
            studio_settings_saves(&dir.appearance(), theme, true);
            assert_eq!(scheme_of(&dir), PREFER_DARK, "{theme}");
        }
    }

    #[test]
    fn the_theme_store_s_own_saved_theme_is_read_too() {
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
    }

    #[test]
    fn a_corrupt_or_unknown_file_is_the_default_dark() {
        for text in [
            "{not json",
            "",
            r#"{"schema_version":99,"theme":"light","studio":false,"reduced_motion":true}"#,
        ] {
            let dir = TempDir::new();
            std::fs::write(dir.appearance(), text).unwrap();
            assert_eq!(scheme_of(&dir), PREFER_DARK, "{text:?}");
        }
    }

    /// Writes the file so its fingerprint differs from the last write's, on
    /// a file system whose times are coarse.
    fn save_later(path: &Path, theme: &str, studio: bool) {
        std::thread::sleep(Duration::from_millis(20));
        studio_settings_saves(path, theme, studio);
    }

    #[test]
    fn a_change_of_scheme_is_reported_once() {
        let dir = TempDir::new();
        studio_settings_saves(&dir.appearance(), "dark", false);
        let mut watcher = Watcher::new(dir.store());
        assert_eq!(watcher.poll(), None);
        save_later(&dir.appearance(), "light", false);
        assert_eq!(watcher.poll(), Some(PREFER_LIGHT));
        assert_eq!(watcher.poll(), None);
        assert_eq!(watcher.scheme(), PREFER_LIGHT);
        save_later(&dir.appearance(), "dark", false);
        assert_eq!(watcher.poll(), Some(PREFER_DARK));
    }

    #[test]
    fn a_changed_file_with_the_same_scheme_is_not_reported() {
        let dir = TempDir::new();
        studio_settings_saves(&dir.appearance(), "light", false);
        let mut watcher = Watcher::new(dir.store());
        save_later(&dir.appearance(), "warm-paper", false);
        assert_eq!(watcher.poll(), None);
        assert_eq!(watcher.scheme(), PREFER_LIGHT);
    }

    #[test]
    fn a_first_save_and_a_removed_file_are_followed() {
        let dir = TempDir::new();
        let mut watcher = Watcher::new(dir.store());
        assert_eq!(watcher.scheme(), PREFER_DARK);
        studio_settings_saves(&dir.appearance(), "light", false);
        assert_eq!(watcher.poll(), Some(PREFER_LIGHT));
        std::fs::remove_file(dir.appearance()).unwrap();
        assert_eq!(watcher.poll(), Some(PREFER_DARK));
    }
}
