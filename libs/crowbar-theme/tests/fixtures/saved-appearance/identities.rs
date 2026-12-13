// SPDX-License-Identifier: MIT

use crate::{
    ActiveTheme, Theme, ThemeStore, builtin,
    preferences::{AppearanceIdentity, AppearancePreferences, Wallpaper, WallpaperSource},
    store::WallpaperEdit,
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
            let theme = harbor();
            let folder = store.user_themes_dir().join(&theme.id);
            fs::create_dir_all(folder.join("backgrounds"))?;
            fs::write(folder.join("theme.json"), serde_json::to_vec(&theme)?)?;
            fs::write(folder.join("backgrounds/signal-feather.png"), b"other artwork")?;
        }
        let mut current = self.active.clone();
        current.background_path = Some(store.config_dir().join("private.png"));
        let picture = self
            .pixels
            .as_deref()
            .map_or(WallpaperEdit::Restore, WallpaperEdit::Replace);
        store
            .lock_appearance()?
            .commit(&self.preferences, Some(current), picture)
    }
}

fn harbor() -> Theme {
    Theme {
        id: "harbor".into(),
        name: "Harbor".into(),
        backgrounds: vec!["signal-feather.png".into()],
        ..builtin::nord()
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
    [
        Case::new(
            "Custom artwork with a built-in name",
            harbor(),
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
    let store = ThemeStore::new(config.to_owned(), config.join("system"));
    let info = store
        .wallpaper_info()
        .map_err(|e| e.to_string())?
        .ok_or("Missing wallpaper")?;
    assert_eq!(info.origin, Origin::Bundled);
    assert!(text.contains(&info.revision));
    Ok(text.replace(&info.revision, &"00".repeat(16)))
}

pub fn normalized_choice(store: &ThemeStore) -> io::Result<Vec<u8>> {
    let saved = store.display_appearance()?;
    let mut active = saved.active(store);
    active.background_path = None;
    if active.background_revision.is_some() {
        assert_eq!(
            active.background_revision.as_deref(),
            saved.wallpaper_info().map(|i| i.revision.as_str())
        );
        active.background_revision = Some("00".repeat(16));
    }
    let mut result = serde_json::to_vec(&(
        saved.revision(),
        saved.preferences(),
        saved.personal_theme(),
        saved.colors(),
        active,
    ))?;
    if let Some(bytes) = saved.wallpaper_bytes(store)? {
        let (info, pixels) = wallpaper::decode(&bytes).map_err(io::Error::other)?;
        result.extend(serde_json::to_vec(&(info.origin, info.width, info.height))?);
        result.extend_from_slice(pixels);
    }
    Ok(result)
}

#[cfg(feature = "images")]
pub fn expect_selection(store: &ThemeStore, id: &str, background: Option<&str>) -> Result<ActiveTheme, String> {
    let mut lock = store.lock_appearance().map_err(|e| e.to_string())?;
    let (active, prefs) = store.prepare_selection(id, background, None, background.map(|_| "00".repeat(16)))?;
    let bytes = if let Some(path) = &active.background_path {
        let image = crate::images::load(path)?;
        Some(Origin::Bundled.encode(image.width(), image.height(), [0; 16], image.as_raw())?)
    } else {
        None
    };
    let picture = bytes.as_deref().map_or(WallpaperEdit::Restore, WallpaperEdit::Replace);
    lock.commit(&prefs, Some(active.clone()), picture)
        .map_err(|e| e.to_string())?;
    lock.project_app_files().check_writes()?;
    Ok(active)
}

/// Join the private account and synchronization socket created by journey.py.
pub fn journey_account() -> io::Result<(std::path::PathBuf, std::os::unix::net::UnixStream)> {
    let root = std::env::current_dir()?;
    let home = root.join("home");
    let store = ThemeStore::for_user().map_err(io::Error::other)?;
    if std::env::var_os("HOME").as_deref() != Some(home.as_os_str())
        || store.config_dir() != home.join(".config/crowbaros")
        || store.uses_account_config()
    {
        return Err(io::Error::other("Run the appearance journey in its temporary account."));
    }
    let socket = std::os::unix::net::UnixStream::connect(root.join("driver"))?;
    let timeout = Some(std::time::Duration::from_secs(60));
    socket.set_read_timeout(timeout)?;
    socket.set_write_timeout(timeout)?;
    Ok((home, socket))
}
