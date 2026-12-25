// SPDX-License-Identifier: MIT

use crate::{
    ActiveTheme, Theme, ThemeStore, builtin,
    preferences::{AppearanceIdentity, AppearancePreferences, Wallpaper, WallpaperSource},
    store::{DesktopChange, WallpaperEdit},
    wallpaper::{self, Info, Origin, Source},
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
    theme: Theme,
    background: &'static str,
    from: Option<Theme>,
}

fn pixels(magic: &[u8; 8]) -> Vec<u8> {
    [
        magic.as_slice(),
        &1_u32.to_le_bytes(),
        &1_u32.to_le_bytes(),
        &[0xab; 16],
        &[10, 100, 200, 255],
    ]
    .concat()
}

impl Case {
    fn new(
        name: &'static str,
        theme: Theme,
        background: &'static str,
        header: Option<(&[u8; 8], Origin)>,
        selected: Option<&'static str>,
    ) -> Self {
        let mut active = ActiveTheme::from_theme(&theme, Some(background));
        active.background_revision = header.is_some().then(|| "ab".repeat(16));
        active.wallpaper.keep = header.is_some_and(|(_, origin)| origin != Origin::Bundled);
        let wallpaper = match header {
            Some((_, origin)) => WallpaperSource::Pixels(Info {
                revision: "ab".repeat(16),
                width: 1,
                height: 1,
                origin,
                reduced_from: None,
            }),
            None => WallpaperSource::BuiltIn {
                choice: active.builtin_wallpaper,
                in_theme: selected.is_some(),
            },
        };
        Self {
            name,
            preferences: AppearancePreferences::default(),
            pixels: header.map(|(magic, _)| pixels(magic)),
            expected: AppearanceIdentity {
                theme_id: theme.id.clone(),
                background: Some(background.into()),
                background_revision: active.background_revision.clone(),
                wallpaper,
            },
            selected,
            shipped_backgrounds: if theme.id == "harbor" {
                Vec::new()
            } else {
                theme.backgrounds.clone()
            },
            active,
            theme,
            background,
            from: None,
        }
    }

    fn after(mut self, from: Theme) -> Self {
        self.active.background_revision = None;
        self.expected.background_revision = None;
        self.active.wallpaper.source = Some(Source::Theme {
            id: from.id.clone(),
            file: self.background.into(),
        });
        self.from = Some(from);
        self
    }

    pub fn install(&self, store: &ThemeStore) -> io::Result<()> {
        fs::create_dir_all(store.config_dir())?;
        if self.theme.id == "harbor" {
            let folder = store.user_themes_dir().join(&self.theme.id);
            fs::create_dir_all(folder.join("backgrounds"))?;
            fs::write(folder.join("theme.json"), serde_json::to_vec(&self.theme)?)?;
            fs::write(folder.join("backgrounds/signal-feather.png"), b"other artwork")?;
        }
        let mut lock = store.lock_appearance()?;
        let mut publish = |theme, wallpaper| {
            lock.publish(DesktopChange {
                theme: Some(theme),
                wallpaper,
                preferences: Some(self.preferences),
                ..DesktopChange::default()
            })
        };
        let bundled = pixels(b"CBWPBG02");
        publish(
            self.from.as_ref().unwrap_or(&self.theme),
            WallpaperEdit::Background {
                name: self.background,
                pixels: &bundled,
            },
        )?;
        let then = match &self.pixels {
            None => WallpaperEdit::Builtin,
            Some(own) if *own != bundled => WallpaperEdit::Personal(own),
            Some(_) => WallpaperEdit::Keep,
        };
        publish(&self.theme, then)?;
        Ok(())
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
    let retained = Case::new(
        "Retained bundle from a different theme",
        builtin::nord(),
        "signal-feather.png",
        bundle,
        None,
    )
    .after(builtin::tokyo_night());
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
            Some(Wallpaper::QuietSignal.background_filename()),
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
    let mut result = serde_json::to_vec(&(saved.revision(), saved.preferences(), saved.colors(), active))?;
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
    let theme = store.get_theme(id).ok_or("Theme not found.")?;
    let name = background
        .or_else(|| lock.current().background_for(&theme))
        .or_else(|| theme.backgrounds.first().map(String::as_str))
        .map(str::to_owned);
    let path = store.resolve_background_path(&theme, name.as_deref());
    let bytes = path
        .map(|path| {
            let image = crate::images::load(&path)?;
            Origin::Bundled.encode(image.width(), image.height(), [0; 16], image.as_raw())
        })
        .transpose()?;
    let wallpaper = match (&name, &bytes) {
        (Some(name), Some(pixels)) => WallpaperEdit::Background { name, pixels },
        _ => WallpaperEdit::Builtin,
    };
    lock.publish(DesktopChange {
        theme: Some(&theme),
        wallpaper,
        ..DesktopChange::default()
    })
    .map_err(|e| e.to_string())?;
    lock.project_app_files().check_writes()?;
    Ok(lock.current().active(store))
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
