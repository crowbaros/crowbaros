// SPDX-License-Identifier: MIT

mod favorites;
pub(super) mod files;
mod history;
mod personalization;
mod profiles;
mod remembered;
mod retention;

use super::{MAX_JSON_BYTES, ThemeStore};
use crate::{
    ActiveTheme, Appearance, SCHEMA_VERSION, ThemeColors,
    accessibility::DisplayColors,
    applications::Application,
    personalization::{Accent, Accents, Resolved},
    preferences::{AppearanceIdentity, AppearancePreferences, Wallpaper},
    style::StyleField,
    typography::TextSize,
    validate_filename, validate_slug, wallpaper,
};
pub use favorites::ThemeFavorite;
use files::invalid;
use history::Before;
pub use history::{ChangeSource, HistoryEntry, HistoryMatches, HistoryPlan, HistoryValues};
use personalization::StagedPersonalization;
pub use personalization::{
    AccentChange, CursorChange, DesignKey, FontChange, IconChange, Personalization, PersonalizationDraft,
};
pub use profiles::{AppearanceProfile, ProfilePlan};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppearanceField {
    Theme,
    Accent,
    InterfaceFont,
    MonospaceFont,
    IconTreatment,
    FolderColor,
    IconLock,
    CursorFamily,
    CursorSize,
    Wallpaper,
    Studio,
    ReducedMotion,
    HighContrast,
    TextSize,
    #[serde(untagged)]
    Visual(StyleField),
    #[serde(untagged)]
    App(Application),
}

impl AppearanceField {
    pub fn label(self) -> &'static str {
        match self {
            Self::Theme => "theme",
            Self::Accent => "accent",
            Self::InterfaceFont => "interface font",
            Self::MonospaceFont => "monospace font",
            Self::IconTreatment => "icon treatment",
            Self::FolderColor => "folder color",
            Self::IconLock => "icon lock",
            Self::CursorFamily => "cursor family",
            Self::CursorSize => "cursor size",
            Self::Wallpaper => "wallpaper",
            Self::Studio => "Studio Mode",
            Self::ReducedMotion => "reduced motion",
            Self::HighContrast => "high contrast",
            Self::TextSize => "text size",
            Self::Visual(field) => field.label(),
            Self::App(app) => app.label(),
        }
    }
}

const VERSION: u32 = 2;
pub const APPEARANCE_DIRECTORY: &str = "appearance";
pub const ACTIVE_FILE_NAME: &str = "active.json";
pub const APPEARANCE_LOCK: &str = "appearance.lock";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Head {
    schema_version: u32,
    revision: u64,
    record: String,
    pins: BTreeMap<u64, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    removed: BTreeMap<u64, Option<String>>,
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
    unix_seconds: u64,
    source: ChangeSource,
    last_reset: u64,
    from_agent: bool,
    before: Before,
    generation: u64,
    design: Design,
    background: CatalogBackground,
    #[serde(default)]
    remembered: Vec<remembered::Background>,
    #[serde(default, skip_serializing_if = "Personalization::is_empty")]
    personalization: Personalization,
    artwork: Artwork,
    studio: bool,
    reduced_motion: bool,
    #[serde(default)]
    high_contrast: bool,
    #[serde(default, skip_serializing_if = "TextSize::is_default")]
    text_size: TextSize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Design {
    theme_id: String,
    personal_theme: bool,
    theme_name: String,
    appearance: Appearance,
    colors: ThemeColors,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogBackground {
    filename: Option<String>,
    revision: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    bundled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Artwork {
    wallpaper: Wallpaper,
    picture: Option<Picture>,
}

fn valid_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Design {
    fn matches_theme(&self, theme: &crate::Theme) -> bool {
        self.personal_theme != theme.builtin
            && self.theme_id == theme.id
            && self.theme_name == theme.name
            && self.appearance == theme.appearance
            && self.colors == theme.colors
    }

    fn validate(&self) -> io::Result<()> {
        if validate_slug(&self.theme_id).is_err() || self.theme_name.trim().is_empty() || self.theme_name.len() > 128 {
            return Err(invalid("The saved theme has an invalid ID or name."));
        }
        Ok(())
    }
}

impl CatalogBackground {
    fn is_bundled(&self) -> bool {
        self.bundled || self.revision.is_some()
    }

    fn validate(&self) -> io::Result<()> {
        if self
            .filename
            .as_deref()
            .is_some_and(|name| validate_filename(name).is_err())
            || self
                .revision
                .as_deref()
                .is_some_and(|r| !wallpaper::valid_revision(r) || self.filename.is_none())
        {
            return Err(invalid("The saved background name or revision is invalid."));
        }
        Ok(())
    }
}

impl Artwork {
    fn validate(&self) -> io::Result<()> {
        if let Some(picture) = &self.picture
            && (!valid_id(&picture.id) || !wallpaper::valid_revision(&picture.info.revision))
        {
            return Err(invalid("Invalid saved wallpaper ID or revision."));
        }
        Ok(())
    }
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
            unix_seconds: 0,
            source: ChangeSource::Appearance,
            last_reset: 0,
            from_agent: false,
            before: Before::default(),
            generation: active.generation,
            design: Design {
                theme_id: active.theme_id,
                personal_theme,
                theme_name: active.theme_name,
                appearance: active.appearance,
                colors: active.colors,
            },
            remembered: Vec::new(),
            personalization: Personalization::default(),
            background: {
                let bundled = active.background_revision.is_some();
                CatalogBackground {
                    filename: active.background,
                    revision: active.background_revision,
                    bundled,
                }
            },
            artwork: Artwork {
                wallpaper: prefs.wallpaper,
                picture: None,
            },
            studio: prefs.studio,
            reduced_motion: prefs.reduced_motion,
            high_contrast: prefs.high_contrast,
            text_size: prefs.text_size,
        }
    }

    /// Zero denotes an empty account with no saved revision.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The most recent reset, retained across ordinary edits and history operations.
    pub fn last_reset(&self) -> u64 {
        self.last_reset
    }

    /// Whether recovery has paused automatic appearance changes.
    pub fn automation_paused(&self) -> bool {
        self.last_reset != 0
    }

    pub fn preferences(&self) -> AppearancePreferences {
        AppearancePreferences {
            schema_version: SCHEMA_VERSION,
            theme: self.design.appearance.into(),
            wallpaper: self.artwork.wallpaper,
            studio: self.studio,
            reduced_motion: self.reduced_motion,
            high_contrast: self.high_contrast,
            text_size: self.text_size,
        }
    }

    pub fn active(&self, store: &ThemeStore) -> ActiveTheme {
        let background_path = self.background.filename.as_deref().and_then(|name| {
            if self.source == ChangeSource::Reset {
                return None;
            }
            let theme = self.visible_theme(store)?;
            if store.release_id(&theme).is_some() {
                return None;
            }
            store.resolve_background_path(&theme, Some(name))
        });
        ActiveTheme {
            background_path,
            ..self.active_without_path()
        }
    }

    /// Resolve a committed palette and design without looking up artwork on disk.
    pub fn active_without_path(&self) -> ActiveTheme {
        let display = self.display_colors();
        ActiveTheme {
            schema_version: SCHEMA_VERSION,
            theme_id: self.design.theme_id.clone(),
            theme_name: self.design.theme_name.clone(),
            appearance: self.design.appearance,
            studio: self.studio,
            background: self.background.filename.clone(),
            background_path: None,
            background_revision: self.background.revision.clone(),
            colors: display.colors,
            contrast: display.contrast,
            visuals: self.personalization.visuals,
            typography: self.typography(),
            text_size: self.text_size,
            icons: self.icons(),
            cursor: self.cursor(),
            generation: self.generation,
        }
    }

    pub(crate) fn tone(&self) -> Appearance {
        self.design.appearance
    }

    pub fn theme_id(&self) -> &str {
        &self.design.theme_id
    }

    /// Name the saved variant even if its catalog entry has disappeared.
    pub fn variant_label(&self) -> &'static str {
        super::collection::variant_label(self.theme_id(), self.design.appearance, self.personal_theme())
    }

    /// Whether the person chose an entry from their own catalog.
    pub fn personal_theme(&self) -> bool {
        self.design.personal_theme
    }

    /// Compare the saved names, origins, tones and unmasked colors of two designs.
    pub fn same_design(&self, other: &Self) -> bool {
        self.design == other.design
    }

    /// Match the recorded design before attaching catalog artwork, even under Studio Mode.
    pub fn matches_theme(&self, theme: &crate::Theme) -> bool {
        self.design.matches_theme(theme)
    }

    fn visible_theme(&self, store: &ThemeStore) -> Option<crate::Theme> {
        store
            .get_theme(self.theme_id())
            .filter(|theme| self.matches_theme(theme))
    }

    /// Resolve the saved edition even when a personal theme has the same ID.
    pub fn selected_theme(&self, store: &ThemeStore) -> Option<crate::Theme> {
        store
            .theme_at_origin(self.theme_id(), self.personal_theme())
            .filter(|theme| self.matches_theme(theme))
    }

    pub fn background(&self) -> Option<&str> {
        self.background.filename.as_deref()
    }

    pub fn has_bundled_background(&self) -> bool {
        self.background.is_bundled()
    }

    /// The fallback and catalog file a profile can restore, or none for artwork kept from a different design.
    pub fn profile_wallpaper(&self) -> Option<(Wallpaper, Option<&str>)> {
        if self.wallpaper_info().is_some_and(|info| {
            info.origin == wallpaper::Origin::Bundled && self.background.revision.as_ref() != Some(&info.revision)
        }) {
            return None;
        }
        let wallpaper = self.artwork.wallpaper;
        let file = self.background().filter(|&name| {
            self.wallpaper_info().is_some()
                && (self.background.is_bundled()
                    || name != wallpaper.background_filename()
                    || !self.matches_theme(&self.preferences().theme.builtin()))
        });
        Some((wallpaper, file))
    }

    /// Personal and unidentified pixels stay pinned until an explicit wallpaper choice.
    pub fn wallpaper_pinned(&self) -> bool {
        self.wallpaper_status().pinned()
    }

    /// Identify the saved source without exposing a personal path or picture.
    pub fn wallpaper_status(&self) -> wallpaper::Status {
        wallpaper::Status {
            revision: self.revision(),
            origin: self.wallpaper_info().map(|info| info.origin),
        }
    }

    pub fn personalization(&self) -> &Personalization {
        &self.personalization
    }

    pub fn accents(&self) -> Accents {
        self.personalization.accents(self)
    }

    pub fn accent(&self) -> Resolved<Accent> {
        self.display_colors().accent
    }

    pub fn display_colors(&self) -> DisplayColors {
        self.preferences()
            .display_colors(self.design.appearance, self.colors(), self.accents().into())
    }

    /// The displayed palette, leaving the saved design intact.
    pub fn effective_colors(&self) -> ThemeColors {
        self.display_colors().colors
    }

    pub fn colors(&self) -> &ThemeColors {
        &self.design.colors
    }

    pub fn wallpaper_info(&self) -> Option<&wallpaper::Info> {
        self.artwork.picture.as_ref().map(|p| &p.info)
    }

    pub(super) fn matches_bundled(&self, theme: &crate::Theme, file: Option<&str>, revision: &str) -> bool {
        self.matches_theme(theme)
            && self.background.filename.as_deref() == file
            && self.background.revision.as_deref() == Some(revision)
            && self
                .wallpaper_info()
                .is_some_and(|info| info.origin == wallpaper::Origin::Bundled && info.revision == revision)
    }

    pub fn identity(&self, store: &ThemeStore) -> AppearanceIdentity {
        let shipped = if self.artwork.picture.is_none() {
            self.shipped_backgrounds(store)
        } else {
            Vec::new()
        };
        self.preferences()
            .identity(&self.active(store), self.wallpaper_info(), &shipped)
    }

    /// Names eligible for a built-in wallpaper mark on this saved design.
    pub fn shipped_backgrounds(&self, store: &ThemeStore) -> Vec<String> {
        if self.source == ChangeSource::Reset {
            return vec![self.artwork.wallpaper.background_filename().to_owned()];
        }
        self.visible_theme(store)
            .map_or_else(Vec::new, |theme| store.shipped_backgrounds(&theme))
    }

    /// Read and verify the exact header and pixels this revision references.
    pub fn wallpaper_bytes(&self, store: &ThemeStore) -> io::Result<Option<Vec<u8>>> {
        self.artwork
            .picture
            .as_ref()
            .map(|picture| picture.bytes(&store.appearance_directory()))
            .transpose()
    }

    fn validate(&self) -> io::Result<()> {
        if self.schema_version != VERSION
            || self.revision == 0
            || self.last_reset > self.revision
            || (self.last_reset == self.revision) != (self.source == ChangeSource::Reset)
            || self.previous.is_some() != (self.revision > 1)
            || self.previous.as_deref().is_some_and(|id| !valid_id(id))
        {
            return Err(invalid("Invalid or unsupported saved appearance revision."));
        }
        self.design.validate()?;
        self.background.validate()?;
        self.validate_backgrounds()?;
        self.personalization.validate()?;
        self.artwork.validate()?;
        self.before.validate()
    }

    fn stage(&self, dir: &Path, previous: Option<&Head>) -> io::Result<Head> {
        self.validate()?;
        let bytes = serde_json::to_vec(self)?;
        let record = files::digest(&bytes);
        files::immutable(&dir.join(format!("revision-{record}.json")), &bytes)?;
        let head = Head {
            schema_version: VERSION,
            revision: self.revision,
            record,
            pins: previous.map_or_default(|head| head.pins.clone()),
            removed: retention::removals(previous, self.revision),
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
        let saved = self.load_choice(dir)?;
        if let Some(picture) = &saved.artwork.picture {
            picture.verify_header(dir)?;
        }
        Ok(saved)
    }

    fn load_choice(&self, dir: &Path) -> io::Result<SavedAppearance> {
        if self.schema_version != VERSION
            || self.pins.len() > retention::MAX_PINS
            || !retention::valid_removals(self)
            || self
                .pins
                .iter()
                .any(|(&revision, record)| revision == 0 || revision > self.revision || !valid_id(record))
        {
            return Err(invalid(
                "Unsupported or invalid active appearance. Saved files left unchanged.",
            ));
        }
        Self::load_record(dir, self.revision, &self.record)
    }

    fn load_record(dir: &Path, revision: u64, record: &str) -> io::Result<SavedAppearance> {
        if !valid_id(record) {
            return Err(invalid("Invalid appearance record ID."));
        }
        let path = dir.join(format!("revision-{record}.json"));
        let data = files::checked(&path, record, MAX_JSON_BYTES)?;
        let saved: SavedAppearance =
            serde_json::from_slice(&data).map_err(|_| invalid("Invalid saved appearance record."))?;
        if saved.revision != revision {
            return Err(invalid("The saved appearance does not match the active revision."));
        }
        saved.validate()?;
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
    read_choice(dir, Head::load)
}

fn read_choice(
    dir: &Path,
    load: fn(&Head, &Path) -> io::Result<SavedAppearance>,
) -> io::Result<Option<(Head, SavedAppearance)>> {
    match fs::symlink_metadata(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
        Ok(meta) if !meta.is_dir() => return Err(invalid("Invalid appearance directory.")),
        Ok(_) => (),
    }
    let bytes = files::read(&dir.join(ACTIVE_FILE_NAME), MAX_JSON_BYTES)?
        .ok_or_else(|| invalid("The active appearance reference is missing."))?;
    let head: Head = serde_json::from_slice(&bytes).map_err(|_| invalid("Invalid active appearance."))?;
    let saved = load(&head, dir)?;
    Ok(Some((head, saved)))
}

/// A single writer for the person's appearance and catalog.
pub struct AppearanceLock {
    pub(super) store: ThemeStore,
    _lock: fs::File,
    from_agent: bool,
    current: SavedAppearance,
    staged: Option<StagedPersonalization>,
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
    saved.stage(staging.path(), None)?.publish(staging.path())?;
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
    pub(super) fn reset(store: &ThemeStore, from_agent: bool) -> io::Result<Self> {
        let lock = files::lock(&store.config_dir().join(APPEARANCE_LOCK))?;
        let current = read_choice(&store.appearance_directory(), Head::load_choice)?.map_or_default(|(_, saved)| saved);
        let mut next = SavedAppearance {
            reduced_motion: current.reduced_motion,
            high_contrast: current.high_contrast,
            generation: current.generation.saturating_add(1),
            ..SavedAppearance::default()
        };
        next.personalization.keep_opt_outs(&current.personalization);
        let mut writer = Self {
            store: store.clone(),
            _lock: lock,
            from_agent,
            current,
            staged: None,
        };
        writer.save(next, ChangeSource::Reset, None)?;
        Ok(writer)
    }

    pub(super) fn acquire(store: &ThemeStore) -> io::Result<Self> {
        let lock = files::lock(&store.config_dir().join(APPEARANCE_LOCK))?;
        Ok(Self {
            store: store.clone(),
            _lock: lock,
            from_agent: false,
            current: store.display_appearance()?,
            staged: None,
        })
    }

    /// Label edits requested by an Agent thread without recording its identity.
    pub fn with_agent_source(mut self, from_agent: bool) -> Self {
        self.from_agent = from_agent;
        self
    }

    pub fn current(&self) -> &SavedAppearance {
        &self.current
    }

    /// Capture one committed choice without publishing a new desktop revision.
    pub fn save_profile(&self, name: &str) -> io::Result<AppearanceProfile> {
        AppearanceProfile::save(&self.store, &self.current, name)
    }

    /// Publish a reviewed combination once, with its theme picture or the current personal pin.
    pub fn apply_profile(&mut self, plan: ProfilePlan, pixels: Option<&[u8]>) -> io::Result<()> {
        self.staged = None;
        let next = plan.checked_choice(&self.store, &self.current, pixels)?;
        self.save(next, ChangeSource::Profile, pixels)
    }

    pub(super) fn is_committed(&self) -> bool {
        matches!(self.verify_current(), Ok(Some(_)))
    }

    fn verify_current(&self) -> io::Result<Option<Head>> {
        self.verify_choice(Head::load)
    }

    fn next_personalization(&mut self) -> StagedPersonalization {
        self.staged.take().unwrap_or_else(|| StagedPersonalization {
            values: self.current.personalization.clone(),
            requested: Default::default(),
        })
    }

    fn apply_personalization(&self, next: &mut SavedAppearance, staged: StagedPersonalization) -> io::Result<()> {
        let switched = !next.same_design(&self.current);
        next.personalization = staged.values;
        next.resolve_apps(&self.store, &staged.requested, |_| switched)
    }

    fn verify_choice(&self, load: fn(&Head, &Path) -> io::Result<SavedAppearance>) -> io::Result<Option<Head>> {
        match read_choice(&self.store.appearance_directory(), load)? {
            None if self.current.revision == 0 => Ok(None),
            Some((head, saved)) if saved == self.current => Ok(Some(head)),
            _ => Err(invalid(
                "The active appearance changed during this edit. Reload before saving.",
            )),
        }
    }

    /// Select the embedded palette even if a catalog entry shares its ID.
    pub fn commit_builtin(&mut self, prefs: &AppearancePreferences, wallpaper: WallpaperEdit<'_>) -> io::Result<()> {
        self.select_builtin(prefs, wallpaper, None)
    }

    /// Remember the chosen preset background beneath a new personal picture.
    pub fn commit_builtin_pinned(
        &mut self,
        prefs: &AppearancePreferences,
        name: Option<&str>,
        pixels: &[u8],
    ) -> io::Result<()> {
        self.select_builtin(prefs, WallpaperEdit::Replace(pixels), name)
    }

    fn select_builtin(
        &mut self,
        prefs: &AppearancePreferences,
        wallpaper: WallpaperEdit<'_>,
        background: Option<&str>,
    ) -> io::Result<()> {
        let personalization = self.next_personalization();
        let builtin = prefs.theme.builtin();
        let keep = matches!(wallpaper, WallpaperEdit::Keep);
        let same = self.current.matches_theme(&builtin);
        let pinned = matches!(wallpaper, WallpaperEdit::Replace(_)) || (keep && self.current.wallpaper_pinned());
        let name = if let Some(name) = background {
            if !builtin.backgrounds.iter().any(|entry| entry == name) {
                return Err(invalid("This background does not belong to the selected theme."));
            }
            Some(name)
        } else if pinned && !same {
            self.current
                .background_for(&builtin)
                .or_else(|| builtin.backgrounds.first().map(String::as_str))
        } else if same && (keep || pinned) {
            self.current.background_for(&builtin)
        } else {
            None
        };
        let background_name = name.unwrap_or(prefs.wallpaper.background_filename()).to_owned();
        let mut active = ActiveTheme::from_theme(builtin, false, Some(background_name));
        active.generation = self.current.generation.saturating_add(1);
        if keep && same && self.current.background.filename == active.background {
            active.background_revision.clone_from(&self.current.background.revision);
        }
        self.publish(
            prefs,
            Some(SavedAppearance::from_active(active, prefs, false)),
            wallpaper,
            ChangeSource::Appearance,
            personalization,
        )
    }

    /// Select a background from the saved design without replacing that design.
    pub fn commit_background(&mut self, name: &str, pixels: &[u8]) -> io::Result<()> {
        self.commit_background_with_preferences(&self.current.preferences(), name, pixels)
    }

    /// Restore the saved design's wallpaper and apply the draft's display preferences in one revision.
    pub fn commit_background_with_preferences(
        &mut self,
        prefs: &AppearancePreferences,
        name: &str,
        pixels: &[u8],
    ) -> io::Result<()> {
        if prefs.schema_version != SCHEMA_VERSION || prefs.theme != self.current.preferences().theme {
            return Err(invalid("The preferences do not match the selected theme."));
        }
        let personalization = self.next_personalization();
        let theme = self.current.selected_theme(&self.store);
        let mut next = self.current.clone();
        next.studio = prefs.studio;
        next.reduced_motion = prefs.reduced_motion;
        next.high_contrast = prefs.high_contrast;
        next.text_size = prefs.text_size;
        self.publish_picture(next, theme.as_ref(), name, pixels, personalization)
    }

    /// Choose artwork from an explicit embedded preset even if a personal entry has the same ID.
    pub fn commit_builtin_picture(
        &mut self,
        prefs: &AppearancePreferences,
        name: &str,
        pixels: &[u8],
    ) -> io::Result<()> {
        let personalization = self.next_personalization();
        if prefs.schema_version != SCHEMA_VERSION {
            return Err(invalid("Unsupported appearance selection version."));
        }
        let builtin = prefs.theme.builtin();
        let active = ActiveTheme::from_theme(builtin.clone(), false, Some(name.to_owned()));
        self.publish_picture(
            SavedAppearance::from_active(active, prefs, false),
            Some(&builtin),
            name,
            pixels,
            personalization,
        )
    }

    fn publish_picture(
        &mut self,
        mut next: SavedAppearance,
        theme: Option<&crate::Theme>,
        name: &str,
        pixels: &[u8],
        personalization: StagedPersonalization,
    ) -> io::Result<()> {
        let (info, _) = wallpaper::decode(pixels).map_err(invalid)?;
        if info.origin != wallpaper::Origin::Bundled
            || !theme.is_some_and(|design| design.backgrounds.iter().any(|background| background == name))
        {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "The selected background is no longer available.",
            ));
        }
        self.apply_personalization(&mut next, personalization)?;
        next.generation = self.current.generation.saturating_add(1);
        next.background = CatalogBackground {
            filename: Some(name.to_owned()),
            revision: Some(info.revision),
            bundled: true,
        };
        if let Some(choice) = Wallpaper::of_background(name) {
            next.artwork.wallpaper = choice;
        }
        let source = if !next.same_design(&self.current) {
            ChangeSource::Theme
        } else if next.studio != self.current.studio
            || next.reduced_motion != self.current.reduced_motion
            || next.high_contrast != self.current.high_contrast
            || next.text_size != self.current.text_size
        {
            ChangeSource::Appearance
        } else {
            ChangeSource::Wallpaper
        };
        self.save(next, source, Some(pixels))
    }

    /// Publish a catalog selection. Passing no selection keeps the unmasked design.
    pub fn commit(
        &mut self,
        prefs: &AppearancePreferences,
        selection: Option<ActiveTheme>,
        wallpaper: WallpaperEdit<'_>,
    ) -> io::Result<()> {
        let personalization = self.next_personalization();
        let choice = if let Some(mut active) = selection {
            if active.schema_version != SCHEMA_VERSION {
                return Err(invalid("Unsupported appearance selection version."));
            }
            let theme = self.store.get_theme(&active.theme_id);
            let personal = theme.as_ref().is_some_and(|entry| !entry.builtin);
            if active.studio || active.contrast != crate::accessibility::ContrastMode::Standard {
                active.colors = theme.ok_or_else(|| invalid("The selected theme is missing."))?.colors;
            }
            Some(SavedAppearance::from_active(active, prefs, personal))
        } else {
            None
        };
        let source = match (&choice, &wallpaper) {
            (Some(_), _) => ChangeSource::Theme,
            (None, WallpaperEdit::Keep) => ChangeSource::Appearance,
            (None, _) => ChangeSource::Wallpaper,
        };
        self.publish(prefs, choice, wallpaper, source, personalization)
    }

    fn publish(
        &mut self,
        prefs: &AppearancePreferences,
        selection: Option<SavedAppearance>,
        wallpaper: WallpaperEdit<'_>,
        source: ChangeSource,
        personalization: StagedPersonalization,
    ) -> io::Result<()> {
        if prefs.schema_version != SCHEMA_VERSION {
            return Err(invalid("Unsupported appearance selection version."));
        }
        let mut next = if let Some(choice) = selection {
            choice
        } else {
            let mut next = self.current.clone();
            if prefs.studio != next.studio
                || prefs.high_contrast != next.high_contrast
                || prefs.text_size != next.text_size
            {
                next.generation = next.generation.saturating_add(1);
            }
            next.studio = prefs.studio;
            next.reduced_motion = prefs.reduced_motion;
            next.high_contrast = prefs.high_contrast;
            next.text_size = prefs.text_size;
            next
        };
        self.apply_personalization(&mut next, personalization)?;
        if next.personalization != self.current.personalization {
            next.generation = self.current.generation.saturating_add(1);
        }
        next.artwork.wallpaper = prefs.wallpaper;
        let replacement = match wallpaper {
            WallpaperEdit::Keep => {
                next.artwork.picture.clone_from(&self.current.artwork.picture);
                None
            }
            WallpaperEdit::Restore => {
                next.artwork.picture = None;
                None
            }
            WallpaperEdit::Replace(bytes) => Some(bytes),
        };
        self.save(next, source, replacement)
    }

    fn save(&mut self, mut next: SavedAppearance, source: ChangeSource, replacement: Option<&[u8]>) -> io::Result<()> {
        let load = if source == ChangeSource::Reset {
            Head::load_choice
        } else {
            Head::load
        };
        let previous = self.verify_choice(load)?;
        if source != ChangeSource::Reset {
            self.current.wallpaper_bytes(&self.store)?;
        }
        if replacement.is_none() && next.artwork.picture != self.current.artwork.picture {
            next.wallpaper_bytes(&self.store)?;
        }
        next.revision = self
            .current
            .revision
            .checked_add(1)
            .ok_or_else(|| invalid("Appearance revision exhausted."))?;
        next.previous = previous.as_ref().map(|head| head.record.clone());
        next.last_reset = if source == ChangeSource::Reset {
            next.revision
        } else {
            self.current.last_reset
        };
        next.remember_backgrounds(&self.current)?;
        next.source = if source == ChangeSource::Wallpaper && next.personalization != self.current.personalization {
            ChangeSource::Appearance
        } else {
            source
        };
        next.from_agent = self.from_agent;
        next.unix_seconds = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_secs();
        let prepare = |dir: &Path| {
            if let Some(bytes) = replacement {
                next.artwork.picture = Some(Picture::stage(dir, bytes)?);
            }
            next.before = Before::between(&self.current, &next);
            Ok(next)
        };
        let dir = self.store.appearance_directory();
        self.current = if let Some(previous) = previous {
            let next = prepare(&dir)?;
            let head = next.stage(&dir, Some(&previous))?;
            if self.verify_choice(load)?.as_ref() != Some(&previous) {
                return Err(invalid("The appearance changed before it could be saved."));
            }
            head.publish(&dir)?;
            let _ = retention::prune(&dir, &head);
            next
        } else {
            install(&self.store, prepare)?
        };
        Ok(())
    }
}
