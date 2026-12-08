// SPDX-License-Identifier: MIT
//! Studio Settings UI palette resolution from `crowbar-actions` and `crowbar-theme`.

use crowbar_actions::appearance::{AppearancePreferences as Preferences, Theme};
use crowbar_theme::{ActiveTheme, builtin};
pub(crate) use crowbar_ui::UiPalette as Palette;

/// Resolve the [`Palette`] for a Studio Settings [`Preferences`] draft/preview.
pub(crate) fn palette_for_preferences(p: &Preferences) -> Palette {
    if p.studio {
        Palette::studio_neutral()
    } else {
        let theme = match p.theme {
            Theme::Dark => builtin::nullkeel_dark(),
            Theme::Light => builtin::nullkeel_light(),
            Theme::WarmPaper => builtin::warm_paper(),
        };
        Palette::from_theme(&theme)
    }
}

/// Choose the active window [`Palette`]: while the person is previewing an unsaved
/// appearance edit, show the preview palette; otherwise follow the live [`ActiveTheme`].
pub(crate) fn resolve_palette(live: &ActiveTheme, draft: &Preferences, previewing: bool) -> Palette {
    if previewing {
        palette_for_preferences(draft)
    } else {
        Palette::from_active(live)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_actions::appearance::AppearancePaths;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct SyncFixture {
        root: PathBuf,
        paths: AppearancePaths,
    }

    impl SyncFixture {
        fn new(label: &str) -> Self {
            let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "studio-theme-test-{label}-{}-{stamp}-{seq}",
                std::process::id()
            ));
            let config_dir = root.join("xdg/crowbaros");
            let system_dir = root.join("system-themes");
            fs::create_dir_all(&config_dir).unwrap();
            fs::create_dir_all(&system_dir).unwrap();
            Self {
                root,
                paths: AppearancePaths::in_dir(config_dir, system_dir),
            }
        }
    }

    impl Drop for SyncFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn palette_for_preferences_preserves_exact_nullkeel_and_studio_tokens() {
        let dark = palette_for_preferences(&Preferences {
            theme: Theme::Dark,
            studio: false,
            ..Preferences::default()
        });
        assert!(dark.is_dark);
        assert_eq!(dark.canvas, 0x080d12);
        assert_eq!(dark.surface, 0x17212b);
        assert_eq!(dark.text, 0xd8e5ec);
        assert_eq!(dark.muted, 0xa8bac7);
        assert_eq!(dark.line, 0x364957);
        assert_eq!(dark.accent, 0x49d7e8);
        assert_eq!(dark.on_accent, 0x080d12);
        assert_eq!(dark.focus, 0x49d7e8);

        let light = palette_for_preferences(&Preferences {
            theme: Theme::Light,
            studio: false,
            ..Preferences::default()
        });
        assert!(!light.is_dark);
        assert_eq!(light.canvas, 0xf4f7f9);
        assert_eq!(light.surface, 0xeaf0f3);
        assert_eq!(light.focus, 0x086a78);

        let paper = palette_for_preferences(&Preferences {
            theme: Theme::WarmPaper,
            studio: false,
            ..Preferences::default()
        });
        assert!(!paper.is_dark);
        assert_eq!(paper.canvas, 0xf7f2e8);
        assert_eq!(paper.surface, 0xeae3d7);
        assert_eq!(paper.focus, 0x526c6c);

        let studio = palette_for_preferences(&Preferences {
            theme: Theme::Light,
            studio: true,
            ..Preferences::default()
        });
        assert!(studio.is_dark);
        assert_eq!(studio.canvas, 0x111111);
        assert_eq!(studio.surface, 0x212121);
        assert_eq!(studio.accent, 0xe5e5e5);
        assert_eq!(studio.on_accent, 0x111111);
    }

    #[test]
    fn resolve_palette_follows_live_custom_theme_unless_previewing() {
        let fx = SyncFixture::new("live-vs-preview");
        let tokyo = fx
            .paths
            .theme_store()
            .apply_theme("tokyo-night", None, Some(false))
            .unwrap();
        let draft = Preferences {
            theme: Theme::WarmPaper,
            studio: false,
            ..Preferences::default()
        };

        let live_palette = resolve_palette(&tokyo, &draft, false);
        assert_eq!(live_palette.canvas, 0x1a1b26);
        assert_eq!(live_palette.accent, 0x7aa2f7);

        let preview_palette = resolve_palette(&tokyo, &draft, true);
        assert_eq!(preview_palette.canvas, 0xf7f2e8);
        assert_eq!(preview_palette.focus, 0x526c6c);
    }
}
