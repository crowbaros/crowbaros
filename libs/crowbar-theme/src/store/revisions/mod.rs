// SPDX-License-Identifier: MIT

mod files;
mod retention;

use super::{MAX_JSON_BYTES, ThemeStore};
use crate::{
    ActiveTheme, Appearance, SCHEMA_VERSION, ThemeColors,
    preferences::{AppearanceIdentity, AppearancePreferences, Wallpaper},
    validate_filename, validate_slug, wallpaper,
};
use files::invalid;
use rustix::fs::{CWD, RenameFlags, renameat_with};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

const VERSION: u32 = 1;
pub const APPEARANCE_DIRECTORY: &str = "appearance";
pub const ACTIVE_FILE_NAME: &str = "active.json";
pub const APPEARANCE_LOCK: &str = "appearance.lock";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Head {
    schema_version: u32,
    revision: u64,
    record: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Picture {
    id: String,
    info: wallpaper::Info,
}

/// One committed choice, including the palette underneath Studio Mode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedAppearance {
    schema_version: u32,
    revision: u64,
    previous: Option<String>,
    theme_id: String,
    personal_theme: bool,
    theme_name: String,
    appearance: Appearance,
    colors: ThemeColors,
    generation: u64,
    background: Option<String>,
    background_revision: Option<String>,
    wallpaper: Wallpaper,
    picture: Option<Picture>,
    studio: bool,
    reduced_motion: bool,
}

fn valid_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn validate_selection(id: &str, name: &str, background: Option<&str>, revision: Option<&str>) -> io::Result<()> {
    validate_slug(id).map_err(invalid)?;
    if name.trim().is_empty() || name.len() > 128 {
        return Err(invalid("The saved theme has an invalid name."));
    }
    if let Some(bg) = background {
        validate_filename(bg).map_err(invalid)?;
    }
    if revision.is_some_and(|r| !wallpaper::valid_revision(r) || background.is_none()) {
        return Err(invalid("The saved background revision is invalid."));
    }
    Ok(())
}

impl Default for SavedAppearance {
    fn default() -> Self {
        Self::from_active(ActiveTheme::fallback(), &AppearancePreferences::default(), false)
    }
}

impl SavedAppearance {
    fn from_active(active: ActiveTheme, prefs: &AppearancePreferences, personal_theme: bool) -> Self {
        Self {
            schema_version: VERSION,
            revision: 0,
            previous: None,
            theme_id: active.theme_id,
            personal_theme,
            theme_name: active.theme_name,
            appearance: active.appearance,
            colors: active.colors,
            generation: active.generation,
            background: active.background,
            background_revision: active.background_revision,
            wallpaper: prefs.wallpaper,
            picture: None,
            studio: prefs.studio,
            reduced_motion: prefs.reduced_motion,
        }
    }

    /// Zero denotes an empty account with no saved revision.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn preferences(&self) -> AppearancePreferences {
        AppearancePreferences {
            schema_version: SCHEMA_VERSION,
            theme: self.appearance.into(),
            wallpaper: self.wallpaper,
            studio: self.studio,
            reduced_motion: self.reduced_motion,
        }
    }

    pub fn active(&self, store: &ThemeStore) -> ActiveTheme {
        let background_path = self.background.as_deref().and_then(|name| {
            let theme = self.selected_theme(store)?;
            store.resolve_background_path(&theme, Some(name))
        });
        ActiveTheme {
            schema_version: SCHEMA_VERSION,
            theme_id: self.theme_id.clone(),
            theme_name: self.theme_name.clone(),
            appearance: self.appearance,
            studio: self.studio,
            background: self.background.clone(),
            background_path,
            background_revision: self.background_revision.clone(),
            colors: if self.studio {
                ThemeColors::studio_neutral()
            } else {
                self.colors.clone()
            },
            generation: self.generation,
        }
    }

    pub fn theme_id(&self) -> &str {
        &self.theme_id
    }

    /// Whether the person chose an entry from their own catalog.
    pub fn personal_theme(&self) -> bool {
        self.personal_theme
    }

    /// Match the recorded design before attaching catalog artwork, even under Studio Mode.
    pub fn matches_theme(&self, theme: &crate::Theme) -> bool {
        self.personal_theme != theme.builtin
            && self.theme_id == theme.id
            && self.theme_name == theme.name
            && self.appearance == theme.appearance
            && self.colors == theme.colors
    }

    fn selected_theme(&self, store: &ThemeStore) -> Option<crate::Theme> {
        store
            .get_theme(&self.theme_id)
            .filter(|theme| self.matches_theme(theme))
    }

    pub fn background(&self) -> Option<&str> {
        self.background.as_deref()
    }

    /// The saved background if this is still the same design and it still lists that file.
    pub fn background_for(&self, theme: &crate::Theme) -> Option<&str> {
        let name = self.background()?;
        (self.matches_theme(theme) && theme.backgrounds.iter().any(|entry| entry == name)).then_some(name)
    }

    pub fn colors(&self) -> &ThemeColors {
        &self.colors
    }

    pub fn wallpaper_info(&self) -> Option<&wallpaper::Info> {
        self.picture.as_ref().map(|p| &p.info)
    }

    pub(super) fn matches_bundled(&self, theme: &crate::Theme, file: Option<&str>, revision: &str) -> bool {
        self.matches_theme(theme)
            && self.background.as_deref() == file
            && self.background_revision.as_deref() == Some(revision)
            && self
                .wallpaper_info()
                .is_some_and(|info| info.origin == wallpaper::Origin::Bundled && info.revision == revision)
    }

    pub fn identity(&self, store: &ThemeStore) -> AppearanceIdentity {
        let shipped = if self.picture.is_none() {
            self.selected_theme(store)
                .map_or_else(Vec::new, |theme| store.shipped_backgrounds(&theme))
        } else {
            Vec::new()
        };
        self.preferences()
            .identity(&self.active(store), self.wallpaper_info(), &shipped)
    }

    /// Read and verify the exact header and pixels this revision references.
    pub fn wallpaper_bytes(&self, store: &ThemeStore) -> io::Result<Option<Vec<u8>>> {
        self.picture
            .as_ref()
            .map(|picture| picture.bytes(&store.appearance_directory()))
            .transpose()
    }

    fn validate(&self, dir: &Path) -> io::Result<()> {
        if self.schema_version != VERSION
            || self.revision == 0
            || self.previous.is_some() != (self.revision > 1)
            || self.previous.as_deref().is_some_and(|id| !valid_id(id))
        {
            return Err(invalid("Invalid or unsupported saved appearance revision."));
        }
        validate_selection(
            &self.theme_id,
            &self.theme_name,
            self.background.as_deref(),
            self.background_revision.as_deref(),
        )?;
        if let Some(picture) = &self.picture {
            picture.verify_header(dir)?;
        }
        Ok(())
    }

    fn stage(&self, dir: &Path) -> io::Result<Head> {
        self.validate(dir)?;
        let bytes = serde_json::to_vec(self)?;
        let record = files::digest(&bytes);
        files::immutable(&dir.join(format!("revision-{record}.json")), &bytes)?;
        let head = Head {
            schema_version: VERSION,
            revision: self.revision,
            record,
        };
        if head.load(dir)? != *self {
            return Err(invalid("The staged appearance could not be verified."));
        }
        Ok(head)
    }
}

impl Picture {
    fn path(&self, dir: &Path) -> PathBuf {
        dir.join(format!("wallpaper-{}.rgba", self.id))
    }

    fn stage(dir: &Path, bytes: &[u8]) -> io::Result<Self> {
        let (info, _) = wallpaper::decode(bytes).map_err(invalid)?;
        let picture = Self {
            id: files::digest(bytes),
            info,
        };
        files::immutable(&picture.path(dir), bytes)?;
        Ok(picture)
    }

    fn verify_header(&self, dir: &Path) -> io::Result<()> {
        if !valid_id(&self.id) {
            return Err(invalid("Invalid saved wallpaper ID."));
        }
        let (mut file, meta) = files::open(&self.path(dir), wallpaper::MAX_FILE_BYTES as u64)?
            .ok_or_else(|| invalid("The saved wallpaper is missing."))?;
        let mut header = [0; wallpaper::HEADER_LEN];
        file.read_exact(&mut header)?;
        if wallpaper::read_header(&header, meta.len()).map_err(invalid)? != self.info {
            return Err(invalid("The saved wallpaper header has changed."));
        }
        Ok(())
    }

    fn bytes(&self, dir: &Path) -> io::Result<Vec<u8>> {
        let bytes = files::checked(&self.path(dir), &self.id, wallpaper::MAX_FILE_BYTES as u64)?;
        if wallpaper::decode(&bytes).map_err(invalid)?.0 != self.info {
            return Err(invalid("The saved wallpaper does not match this revision."));
        }
        Ok(bytes)
    }
}

impl Head {
    fn load(&self, dir: &Path) -> io::Result<SavedAppearance> {
        if self.schema_version != VERSION || !valid_id(&self.record) {
            return Err(invalid(
                "Unsupported or invalid active appearance. Saved files left unchanged.",
            ));
        }
        let path = dir.join(format!("revision-{}.json", self.record));
        let data = files::checked(&path, &self.record, MAX_JSON_BYTES)?;
        let saved: SavedAppearance = serde_json::from_slice(&data).map_err(|e| invalid(e.to_string()))?;
        if saved.revision != self.revision {
            return Err(invalid("The saved appearance does not match the active revision."));
        }
        saved.validate(dir)?;
        Ok(saved)
    }

    fn publish(&self, dir: &Path) -> io::Result<()> {
        files::replace(&dir.join(ACTIVE_FILE_NAME), &files::json_bytes(self)?)
    }
}

pub(super) fn read(dir: &Path) -> io::Result<Option<SavedAppearance>> {
    Ok(committed(dir)?.map(|(_, saved)| saved))
}

fn committed(dir: &Path) -> io::Result<Option<(Head, SavedAppearance)>> {
    match fs::symlink_metadata(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
        Ok(meta) if !meta.is_dir() => return Err(invalid("Invalid appearance directory.")),
        Ok(_) => (),
    }
    let bytes = files::read(&dir.join(ACTIVE_FILE_NAME), MAX_JSON_BYTES)?
        .ok_or_else(|| invalid("The active appearance reference is missing."))?;
    let head: Head = serde_json::from_slice(&bytes).map_err(|e| invalid(format!("Invalid active appearance: {e}")))?;
    let saved = head.load(dir)?;
    Ok(Some((head, saved)))
}

/// A single writer for the person's appearance and catalog.
pub struct AppearanceLock {
    pub(super) store: ThemeStore,
    _lock: fs::File,
    current: SavedAppearance,
}

/// How an edit affects the displayed wallpaper.
pub enum WallpaperEdit<'a> {
    Keep,
    Restore,
    Replace(&'a [u8]),
}

fn install(
    store: &ThemeStore,
    prepare: impl FnOnce(&Path) -> io::Result<SavedAppearance>,
) -> io::Result<SavedAppearance> {
    let staging = tempfile::Builder::new()
        .prefix(".appearance-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(store.config_dir())?;
    let saved = prepare(staging.path())?;
    saved.stage(staging.path())?.publish(staging.path())?;
    if read(staging.path())?.as_ref() != Some(&saved) {
        return Err(invalid("The staged appearance could not be verified."));
    }
    fs::File::open(staging.path())?.sync_all()?;
    renameat_with(
        CWD,
        staging.path(),
        CWD,
        store.appearance_directory(),
        RenameFlags::NOREPLACE,
    )?;
    let _ = staging.keep();
    let _ = crowbar_fs::sync_parent_dir(&store.appearance_directory());
    Ok(saved)
}

impl AppearanceLock {
    pub(super) fn acquire(store: &ThemeStore) -> io::Result<Self> {
        let lock = files::lock(&store.config_dir().join(APPEARANCE_LOCK))?;
        Ok(Self {
            store: store.clone(),
            _lock: lock,
            current: store.display_appearance()?,
        })
    }

    pub fn current(&self) -> &SavedAppearance {
        &self.current
    }

    pub(super) fn verify_current(&self) -> io::Result<Option<String>> {
        match committed(&self.store.appearance_directory())? {
            None if self.current.revision == 0 => Ok(None),
            Some((head, saved)) if saved == self.current => Ok(Some(head.record)),
            _ => Err(invalid(
                "The active appearance changed during this edit. Reload before saving.",
            )),
        }
    }

    /// Select the embedded palette even if a catalog entry shares its ID.
    pub fn commit_builtin(&mut self, prefs: &AppearancePreferences, wallpaper: WallpaperEdit<'_>) -> io::Result<()> {
        let builtin = prefs.theme.builtin();
        let keep = matches!(wallpaper, WallpaperEdit::Keep) && self.current.matches_theme(&builtin);
        let mut active = ActiveTheme::from_theme(builtin, false, Some(prefs.wallpaper.background_filename().into()));
        active.generation = self.current.generation.saturating_add(1);
        if keep && self.current.background == active.background {
            active.background_revision.clone_from(&self.current.background_revision);
        }
        self.publish(
            prefs,
            Some(SavedAppearance::from_active(active, prefs, false)),
            wallpaper,
        )
    }

    /// Publish a catalog selection. Passing no selection keeps the unmasked design.
    pub fn commit(
        &mut self,
        prefs: &AppearancePreferences,
        selection: Option<ActiveTheme>,
        wallpaper: WallpaperEdit<'_>,
    ) -> io::Result<()> {
        let choice = if let Some(mut active) = selection {
            if active.schema_version != SCHEMA_VERSION {
                return Err(invalid("Unsupported appearance selection version."));
            }
            let theme = self.store.get_theme(&active.theme_id);
            let personal = theme.as_ref().is_some_and(|entry| !entry.builtin);
            if active.studio {
                active.colors = theme.ok_or_else(|| invalid("The selected theme is missing."))?.colors;
            }
            Some(SavedAppearance::from_active(active, prefs, personal))
        } else {
            None
        };
        self.publish(prefs, choice, wallpaper)
    }

    fn publish(
        &mut self,
        prefs: &AppearancePreferences,
        selection: Option<SavedAppearance>,
        wallpaper: WallpaperEdit<'_>,
    ) -> io::Result<()> {
        if prefs.schema_version != SCHEMA_VERSION {
            return Err(invalid("Unsupported appearance selection version."));
        }
        let previous = self.verify_current()?;
        self.current.wallpaper_bytes(&self.store)?;
        let mut next = if let Some(choice) = selection {
            choice
        } else {
            let mut next = self.current.clone();
            if prefs.studio != next.studio {
                next.generation = next.generation.saturating_add(1);
            }
            next.studio = prefs.studio;
            next.reduced_motion = prefs.reduced_motion;
            next
        };
        next.wallpaper = prefs.wallpaper;
        next.revision = self
            .current
            .revision
            .checked_add(1)
            .ok_or_else(|| invalid("Appearance revision exhausted."))?;
        let first = self.current.revision == 0;
        next.previous = previous;
        let prepare = |dir: &Path| {
            next.picture = match wallpaper {
                WallpaperEdit::Keep => self.current.picture.clone(),
                WallpaperEdit::Restore => None,
                WallpaperEdit::Replace(bytes) => Some(Picture::stage(dir, bytes)?),
            };
            Ok(next)
        };
        let dir = self.store.appearance_directory();
        self.current = if first {
            install(&self.store, prepare)?
        } else {
            let next = prepare(&dir)?;
            let head = next.stage(&dir)?;
            if self.verify_current()? != next.previous {
                return Err(invalid("The appearance changed before it could be saved."));
            }
            head.publish(&dir)?;
            let _ = retention::prune(&dir, head);
            next
        };
        Ok(())
    }
}
