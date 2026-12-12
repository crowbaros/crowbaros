// SPDX-License-Identifier: MIT

use crate::{
    ActiveTheme, Theme, ThemeStore, builtin,
    preferences::{AppearanceIdentity, AppearancePreferences, Wallpaper, WallpaperSource},
    wallpaper::{self, Info, Origin},
};
use std::{fs, io};

pub struct Case {
    pub name: &'static str,
    pub active: ActiveTheme,
    pub preferences: AppearancePreferences,
    pub pixels: Option<Vec<u8>>,
    pub expected: AppearanceIdentity,
    pub selected: Option<&'static str>,
}

impl Case {
    fn new(
        name: &'static str,
        theme: Theme,
        background: &'static str,
        header: Option<(&[u8; 8], Origin)>,
        selected: Option<&'static str>,
    ) -> Self {
        let preferences = AppearancePreferences::default();
        let pixels = header.map(|(magic, _)| {
            [
                magic.as_slice(),
                &1_u32.to_le_bytes(),
                &1_u32.to_le_bytes(),
                &[0xab; 16],
                &[10, 100, 200, 255],
            ]
            .concat()
        });
        let wallpaper = match header {
            Some((_, origin)) => WallpaperSource::Pixels(Info {
                revision: "ab".repeat(16),
                width: 1,
                height: 1,
                origin,
            }),
            None => WallpaperSource::BuiltIn(Wallpaper::SignalFeather),
        };
        let expected = AppearanceIdentity {
            theme_id: theme.id.clone(),
            background: Some(background.into()),
            wallpaper,
        };
        let active = ActiveTheme::from_theme(theme, false, Some(background.into()));
        Self {
            name,
            active,
            preferences,
            pixels,
            expected,
            selected,
        }
    }

    pub fn install(&self, store: &ThemeStore) -> io::Result<()> {
        fs::create_dir_all(store.config_dir())?;
        fs::write(store.appearance_path(), serde_json::to_vec(&self.preferences)?)?;
        let mut current = self.active.clone();
        let private = store.config_dir().join("private.png");
        fs::write(&private, b"private fixture")?;
        current.background_path = Some(private);
        fs::write(store.current_theme_path(), serde_json::to_vec(&current)?)?;
        if let Some(bytes) = &self.pixels {
            fs::write(store.config_dir().join(wallpaper::FILE_NAME), bytes)?;
        }
        Ok(())
    }
}

pub fn cases() -> [Case; 6] {
    let bundle = Some((b"CBWPBG02", Origin::Bundled));
    [
        Case::new(
            "Nord",
            builtin::nord(),
            "signal-feather.png",
            bundle,
            Some("signal-feather.png"),
        ),
        Case::new(
            "Tokyo Night",
            builtin::tokyo_night(),
            "signal-feather.png",
            bundle,
            Some("signal-feather.png"),
        ),
        Case::new(
            "Second bundled background",
            builtin::nord(),
            "quiet-signal.png",
            bundle,
            Some("quiet-signal.png"),
        ),
        Case::new(
            "Personal picture",
            builtin::nord(),
            "quiet-signal.png",
            Some((b"CBWPPH02", Origin::Personal)),
            None,
        ),
        Case::new(
            "Unmarked pixels",
            builtin::nord(),
            "quiet-signal.png",
            Some((b"CBWPRG01", Origin::Ambiguous)),
            None,
        ),
        Case::new(
            "No pixel file",
            builtin::nord(),
            "quiet-signal.png",
            None,
            Some("signal-feather.png"),
        ),
    ]
}
