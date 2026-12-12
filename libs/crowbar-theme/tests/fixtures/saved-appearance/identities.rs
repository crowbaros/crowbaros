// SPDX-License-Identifier: MIT

use crate::{
    ActiveTheme, Theme, ThemeStore, builtin,
    preferences::{AppearanceIdentity, AppearancePreferences, Wallpaper, WallpaperSource},
    wallpaper::{self, Info, Origin},
};
use std::{fs, io, path::Path};

pub struct Case {
    pub name: &'static str,
    pub active: ActiveTheme,
    pub preferences: AppearancePreferences,
    pub pixels: Option<Vec<u8>>,
    pub expected: AppearanceIdentity,
    pub selected: Option<&'static str>,
    pub shipped_backgrounds: Vec<String>,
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
            None => WallpaperSource::BuiltIn {
                choice: Wallpaper::SignalFeather,
                in_theme: selected.is_some(),
            },
        };
        let background_revision = matches!(header, Some((_, Origin::Bundled))).then(|| "ab".repeat(16));
        let expected = AppearanceIdentity {
            theme_id: theme.id.clone(),
            background: Some(background.into()),
            background_revision: background_revision.clone(),
            wallpaper,
        };
        let shipped_backgrounds = if theme.id == "harbor" {
            Vec::new()
        } else {
            theme.backgrounds.clone()
        };
        let mut active = ActiveTheme::from_theme(theme, false, Some(background.into()));
        active.background_revision = background_revision;
        Self {
            name,
            active,
            preferences,
            pixels,
            expected,
            selected,
            shipped_backgrounds,
        }
    }

    pub fn install(&self, store: &ThemeStore) -> io::Result<()> {
        fs::create_dir_all(store.config_dir())?;
        if self.active.theme_id == "harbor" {
            let mut theme = builtin::nord();
            theme.id = "harbor".into();
            theme.backgrounds = vec!["signal-feather.png".into()];
            let folder = store.user_themes_dir().join(&theme.id);
            fs::create_dir_all(folder.join("backgrounds"))?;
            fs::write(folder.join("theme.json"), serde_json::to_vec(&theme)?)?;
            fs::write(folder.join("backgrounds/signal-feather.png"), b"other artwork")?;
        }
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

pub fn cases() -> [Case; 8] {
    let bundle = Some((b"CBWPBG02", Origin::Bundled));
    let mut retained = Case::new(
        "Retained bundle from a different theme",
        builtin::nord(),
        "quiet-signal.png",
        bundle,
        None,
    );
    retained.active.background_revision = Some("cd".repeat(16));
    retained
        .expected
        .background_revision
        .clone_from(&retained.active.background_revision);
    let mut harbor = builtin::nord();
    harbor.id = "harbor".into();
    [
        Case::new(
            "Custom artwork with a built-in name",
            harbor,
            "signal-feather.png",
            None,
            None,
        ),
        retained,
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

pub fn normalize_revision(config: &Path, text: String) -> Result<String, String> {
    if !text.contains("\"background_revision\"") {
        return Ok(text);
    }
    let bytes = fs::read(config.join(wallpaper::FILE_NAME)).map_err(|e| e.to_string())?;
    let (info, _) = wallpaper::decode(&bytes)?;
    assert_eq!(info.origin, Origin::Bundled);
    assert!(text.contains(&info.revision));
    Ok(text.replace(&info.revision, &"00".repeat(16)))
}
