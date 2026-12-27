// SPDX-License-Identifier: MIT

mod backdrop;
mod desktop;
pub(super) mod files;
mod receipts;
mod writer;

use super::{MAX_JSON_BYTES, ThemeStore, collection};
use crate::{
    ActiveTheme, Appearance, Theme, ThemeColors,
    accessibility::{self, DisplayColors},
    lock_screen::LockWallpaper,
    preferences::{AppearanceIdentity, AppearancePreferences, Wallpaper},
    validate_filename, validate_slug,
    wallpaper::{self, Source},
};
use backdrop::SavedWallpaper;
pub use backdrop::verify_picture;
use desktop::Desktop;
use files::invalid;
pub use receipts::Application;
pub(super) use receipts::Receipt;
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use std::{
    cmp::Ordering,
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};
pub use writer::{AppearanceLock, DesktopChange, LockEdit, WallpaperEdit};

const VERSION: u32 = 5;
const REVISION_LIMIT: u64 = 1 << 53;
const RECENT: usize = 16;
const BACKGROUNDS: usize = 128;
pub const APPEARANCE_DIRECTORY: &str = "appearance";
pub const ACTIVE_FILE_NAME: &str = "active.json";
pub const APPEARANCE_LOCK: &str = "appearance.lock";

/// The desktop and the lock screen as they were last saved, and those before them for Undo.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedAppearance {
    schema_version: u32,
    revision: u64,
    last_reset: u64,
    from_agent: bool,
    desktop: Desktop,
    #[serde(default, deserialize_with = "readable")]
    previous: Option<Desktop>,
    #[serde(default)]
    backgrounds: BTreeMap<String, String>,
    #[serde(default)]
    recent: Vec<String>,
}

fn readable<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Desktop>, D::Error> {
    usable(deserializer, Desktop::validate)
}

fn usable<'de, T: DeserializeOwned, D: Deserializer<'de>>(
    deserializer: D,
    check: impl FnOnce(&T) -> io::Result<()>,
) -> Result<Option<T>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok().filter(|value| check(value).is_ok()))
}

impl Default for SavedAppearance {
    fn default() -> Self {
        Self {
            schema_version: VERSION,
            revision: 0,
            last_reset: 0,
            from_agent: false,
            desktop: Desktop::default(),
            previous: None,
            backgrounds: BTreeMap::new(),
            recent: Vec::new(),
        }
    }
}

impl SavedAppearance {
    /// Zero denotes an empty account with no saved revision.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The most recent reset, retained across ordinary edits and Undo.
    pub fn last_reset(&self) -> u64 {
        self.last_reset
    }

    /// Whether recovery has paused automatic appearance changes.
    pub fn automation_paused(&self) -> bool {
        self.last_reset != 0
    }

    /// Whether an Agent's thread made the last change.
    pub fn from_agent(&self) -> bool {
        self.from_agent
    }

    pub fn can_undo(&self) -> bool {
        self.previous.is_some()
    }

    /// What an Undo of the last change saves, for a view that shows it before it is written.
    pub fn undone(&self) -> Option<Self> {
        let mut next = Self {
            revision: self.revision + 1,
            desktop: self.previous.clone()?,
            previous: Some(self.desktop.clone()),
            ..self.clone()
        };
        next.note_choice();
        Some(next)
    }

    pub fn preferences(&self) -> &AppearancePreferences {
        &self.desktop.preferences
    }

    pub fn theme_id(&self) -> &str {
        &self.desktop.theme.id
    }

    pub fn theme_name(&self) -> &str {
        &self.desktop.theme.name
    }

    pub fn appearance(&self) -> Appearance {
        self.desktop.theme.appearance
    }

    /// The applied theme's own palette, before any repair for display.
    pub fn colors(&self) -> &ThemeColors {
        &self.desktop.theme.colors
    }

    pub fn display_colors(&self) -> DisplayColors {
        accessibility::display_colors(self.appearance(), self.colors())
    }

    /// Name the saved variant even if its catalog entry has disappeared.
    pub fn variant_label(&self) -> &'static str {
        collection::variant_label(self.theme_id(), self.appearance())
    }

    /// Whether this is the applied theme, whatever happened to its folder since.
    pub fn is_theme(&self, theme: &Theme) -> bool {
        self.theme_id() == theme.id
    }

    /// Whether the desktop shows this theme as it is now, with a pinned picture or any wallpaper the
    /// theme lists.
    pub fn shows_edition(&self, theme: &Theme) -> bool {
        let setup = self.wallpaper();
        let shows_its_picture = setup.keep
            || setup.plain.is_some()
            || setup.source.is_some()
            || self.background().map_or(theme.backgrounds.is_empty(), |name| {
                theme.backgrounds.iter().any(|entry| entry == name)
            });
        self.desktop.theme == theme.into() && shows_its_picture
    }

    /// Theme IDs from the one applied last to the one applied longest ago.
    pub fn recent(&self) -> &[String] {
        &self.recent
    }

    /// The applied theme's background, even while a personal picture covers it.
    pub fn background(&self) -> Option<&str> {
        self.desktop
            .wallpaper
            .background
            .as_ref()
            .map(|chosen| chosen.filename.as_str())
    }

    /// Every background of this theme that the desktop or the lock screen shows, with this theme or
    /// another one, showed before the last change or that the desktop last showed with the theme.
    pub fn shown_backgrounds(&self, id: &str) -> Vec<String> {
        let elsewhere = self.wallpaper_sources().filter_map(|source| match source {
            Source::Theme { id: theme, file } => (theme == id).then_some(file),
            _ => None,
        });
        [Some(&self.desktop), self.previous.as_ref()]
            .into_iter()
            .flatten()
            .filter(|desktop| desktop.theme.id == id)
            .filter_map(|desktop| Some(&desktop.wallpaper.background.as_ref()?.filename))
            .chain(self.backgrounds.get(id))
            .chain(elsewhere)
            .cloned()
            .collect()
    }

    /// The last background chosen for this theme, if it still lists that file.
    pub fn background_for<'a>(&self, theme: &'a Theme) -> Option<&'a str> {
        let name = if self.is_theme(theme) {
            self.background()?
        } else {
            self.backgrounds.get(&theme.id)?
        };
        theme
            .backgrounds
            .iter()
            .map(String::as_str)
            .find(|entry| *entry == name)
    }

    /// The picture to draw when there are no saved pixels.
    pub fn builtin_wallpaper(&self) -> Wallpaper {
        self.desktop.wallpaper.builtin
    }

    pub fn wallpaper_info(&self) -> Option<&wallpaper::Info> {
        self.desktop.wallpaper.info()
    }

    /// The lock screen's own wallpaper, or none while it follows the desktop.
    pub fn lock_wallpaper(&self) -> Option<LockWallpaper> {
        self.desktop.lock_wallpaper()
    }

    /// The header of the lock screen's own pixels. None while it follows the desktop, or shows
    /// built-in artwork or a plain color.
    pub fn lock_wallpaper_info(&self) -> Option<&wallpaper::Info> {
        self.desktop.lock_wallpaper.as_ref()?.info()
    }

    /// Whether the wallpaper stays when the theme changes.
    pub fn wallpaper_pinned(&self) -> bool {
        self.wallpaper().keep
    }

    /// What is shown besides saved pixels, where they came from and how they are shown.
    pub fn wallpaper(&self) -> &wallpaper::Setup {
        &self.desktop.wallpaper.setup
    }

    /// Identify the saved source without exposing a personal path or picture.
    pub fn wallpaper_status(&self) -> wallpaper::Status {
        wallpaper::Status {
            revision: self.revision(),
            origin: self.wallpaper_info().map(|info| info.origin),
            plain: self.wallpaper().plain.map(|plain| plain.kind),
            keep: self.wallpaper_pinned(),
            lock_origin: self.lock_wallpaper_info().map(|info| info.origin),
        }
    }

    /// Read and verify the exact header and pixels this revision references.
    pub fn wallpaper_bytes(&self, store: &ThemeStore) -> io::Result<Option<Vec<u8>>> {
        self.desktop.wallpaper.bytes(&store.appearance_directory())
    }

    /// Read and verify the lock screen's own header and pixels. An error here says nothing about the
    /// desktop, which loads and changes without them.
    pub fn lock_wallpaper_bytes(&self, store: &ThemeStore) -> io::Result<Option<Vec<u8>>> {
        self.desktop
            .lock_wallpaper
            .as_ref()
            .map_or(Ok(None), |own| own.bytes(&store.appearance_directory()))
    }

    /// The file of the pixels this revision references, without reading it.
    pub fn wallpaper_file(&self, store: &ThemeStore) -> Option<PathBuf> {
        self.desktop.wallpaper.file(&store.appearance_directory())
    }

    /// The file of the lock screen's own pixels, without reading it.
    pub fn lock_wallpaper_file(&self, store: &ThemeStore) -> Option<PathBuf> {
        self.desktop
            .lock_wallpaper
            .as_ref()?
            .file(&store.appearance_directory())
    }

    pub fn active(&self, store: &ThemeStore) -> ActiveTheme {
        let shown = match &self.wallpaper().source {
            Some(Source::Theme { id, file }) => Some((id.as_str(), file.as_str())),
            _ => self.background().map(|name| (self.theme_id(), name)),
        };
        let background_path = shown.filter(|_| !self.is_reset()).and_then(|(id, name)| {
            let theme = store.get_theme(id)?;
            let name = theme.backgrounds.iter().find(|entry| *entry == name)?;
            store
                .resolve_background_path(&theme, Some(name))
                .filter(|path| !path.starts_with(store.releases_dir()))
        });
        ActiveTheme {
            background_path,
            ..self.active_without_path()
        }
    }

    /// Project the saved desktop without looking up artwork on disk.
    pub fn active_without_path(&self) -> ActiveTheme {
        self.desktop.active(self.revision)
    }

    pub(in crate::store) fn previous_active(&self) -> Option<ActiveTheme> {
        self.previous.as_ref().map(|desktop| desktop.active(self.revision))
    }

    pub fn identity(&self, store: &ThemeStore) -> AppearanceIdentity {
        let shipped = if self.wallpaper_info().is_none() {
            self.shipped_backgrounds(store)
        } else {
            Vec::new()
        };
        self.active_without_path().identity(self.wallpaper_info(), &shipped)
    }

    /// Names eligible for a built-in wallpaper mark on the applied theme.
    pub fn shipped_backgrounds(&self, store: &ThemeStore) -> Vec<String> {
        if self.is_reset() {
            return vec![self.builtin_wallpaper().background_filename().to_owned()];
        }
        store
            .get_theme(self.theme_id())
            .map_or_else(Vec::new, |theme| store.shipped_backgrounds(&theme))
    }

    fn is_reset(&self) -> bool {
        self.revision != 0 && self.last_reset == self.revision
    }

    /// Where the wallpapers of this desktop and its lock screen, and of those Undo returns to, came from.
    pub fn wallpaper_sources(&self) -> impl Iterator<Item = &Source> {
        self.wallpapers().filter_map(|shown| shown.setup.source.as_ref())
    }

    fn wallpapers(&self) -> impl Iterator<Item = &SavedWallpaper> {
        [Some(&self.desktop), self.previous.as_ref()]
            .into_iter()
            .flatten()
            .flat_map(Desktop::wallpapers)
    }

    fn pictures(&self) -> Vec<String> {
        self.wallpapers()
            .filter_map(|shown| Some(shown.picture.as_ref()?.filename()))
            .collect()
    }

    fn note_choice(&mut self) {
        let id = self.theme_id().to_owned();
        self.recent.retain(|entry| *entry != id);
        self.recent.insert(0, id.clone());
        self.recent.truncate(RECENT);
        if let Some(name) = self.background().map(str::to_owned) {
            self.backgrounds.insert(id, name);
        }
        while self.backgrounds.len() > BACKGROUNDS {
            let Some(id) = self.backgrounds.keys().find(|id| !self.recent.contains(id)).cloned() else {
                break;
            };
            self.backgrounds.remove(&id);
        }
    }

    fn validate(&self) -> io::Result<()> {
        if self.schema_version != VERSION
            || !(1..REVISION_LIMIT).contains(&self.revision)
            || self.last_reset > self.revision
            || self.recent.len() > RECENT
            || self.backgrounds.len() > BACKGROUNDS
            || self
                .recent
                .iter()
                .chain(self.backgrounds.keys())
                .any(|id| validate_slug(id).is_err())
            || self.backgrounds.values().any(|name| validate_filename(name).is_err())
        {
            return Err(invalid("The saved appearance is invalid."));
        }
        self.desktop.validate()
    }
}

pub(super) fn read(dir: &Path) -> io::Result<Option<SavedAppearance>> {
    Ok(load(dir, |saved| saved.desktop.wallpaper.verify(dir))?.and_then(|(_, saved)| saved))
}

type Record = (Vec<u8>, Option<SavedAppearance>);

fn load(dir: &Path, check: impl Fn(&SavedAppearance) -> io::Result<()>) -> io::Result<Option<Record>> {
    let mut found = active_bytes(dir)?;
    for _ in 0..8 {
        let Some(bytes) = found else { return Ok(None) };
        match parse(&bytes).and_then(|saved| saved.as_ref().map_or(Ok(()), &check).map(|()| saved)) {
            Ok(saved) => return Ok(Some((bytes, saved))),
            Err(error) => {
                let latest = active_bytes(dir)?;
                if latest.as_ref() == Some(&bytes) {
                    return Err(error);
                }
                found = latest;
            }
        }
    }
    Err(io::Error::other("Appearance changed while being read."))
}

fn active_bytes(dir: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
        Ok(meta) if !meta.is_dir() => Err(invalid("Invalid appearance directory.")),
        Ok(_) => files::read(&dir.join(ACTIVE_FILE_NAME), MAX_JSON_BYTES)?
            .ok_or_else(|| invalid("The saved appearance is missing."))
            .map(Some),
    }
}

fn parse(bytes: &[u8]) -> io::Result<Option<SavedAppearance>> {
    #[derive(Deserialize)]
    struct Schema {
        schema_version: u32,
    }

    let damaged = |_| invalid("The saved appearance is damaged.");
    let Schema { schema_version } = serde_json::from_slice(bytes).map_err(damaged)?;
    match schema_version.cmp(&VERSION) {
        Ordering::Less => return Ok(None),
        Ordering::Equal => (),
        Ordering::Greater => {
            return Err(invalid(
                "A newer version of CrowbarOS saved this appearance. Its files are unchanged.",
            ));
        }
    }
    let saved: SavedAppearance = serde_json::from_slice(bytes).map_err(damaged)?;
    saved.validate()?;
    Ok(Some(saved))
}
