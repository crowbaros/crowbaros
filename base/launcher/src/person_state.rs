//! Person-owned state served to the shell: fixed preference files, bounded
//! wallpaper transfer, and theme catalog operations.

mod browse;
pub(super) mod usage;
pub(super) use browse::{browse_themes, favorite_theme, theme_thumbnail};

use crate::sys::Account;
use crowbar_actions::{
    ActionError, ErrorKind,
    appearance::{self, AppearanceChange, AppearancePaths, SaveResult, ThemeTrial},
    packs::{FontRefusal, Packs},
};
use crowbar_fs::{
    PERSON_CONFIG_DIR, ReadError, open_dir_beneath_nofollow, open_regular_beneath_nofollow, person_config_dir,
};
use crowbar_protocol::launcher::{
    AppearanceSnapshot, MAX_APPEARANCE_REPLY_BYTES, MAX_DOCK_PINS, OriginalArtwork, Reply, ThemeApplied, Themes,
    WallpaperPixels, is_dock_pin_id,
};
use crowbar_protocol::lever::{DrawerColumns, DrawerPlace};
use crowbar_theme::{
    ActiveTheme, Theme, ThemeStore,
    preferences::{AppearancePreferences, PreferenceEdits},
    store::SavedAppearance,
    typography::{FontName, InvalidTextSize, TextSize},
    wallpaper,
};
use serde_json::{Value, json};
use std::fs::File;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MAX_PREFERENCES: usize = 64 << 10;

pub(crate) fn theme_store(home: &Path) -> ThemeStore {
    ThemeStore::new(
        person_config_dir(home),
        PathBuf::from(crowbar_theme::store::SYSTEM_THEMES_DIR),
    )
}

pub(crate) fn read_appearance(store: &ThemeStore, uid: u32) -> Result<SavedAppearance, String> {
    if uid != crate::sys::uid() {
        return Err("The saved appearance must belong to the person.".into());
    }
    store
        .display_appearance()
        .map_err(|_| "Cannot read the saved appearance revision.".into())
}

pub(super) struct Overlay {
    pub sequence: u64,
    pub requires_receipt: bool,
    pub choice: Arc<ThemeTrial>,
}

type Snapshot = AppearanceSnapshot<AppearancePreferences, Themes<ActiveTheme, Theme>, wallpaper::Info>;

pub(super) fn snapshot(home: &Path, uid: u32, trial: Option<Overlay>) -> Result<Snapshot, String> {
    snapshot_in(&theme_store(home), uid, trial)
}

pub(super) fn preferences(home: &Path, uid: u32, filename: &str) -> Result<Option<Value>, String> {
    let Some(file) = person_file(home, uid, filename)? else {
        return Ok(None);
    };
    let mut data = Vec::new();
    file.take(MAX_PREFERENCES as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() > MAX_PREFERENCES {
        return Err("Preferences exceed 64 KiB".into());
    }
    serde_json::from_slice(&data).map(Some).map_err(|e| e.to_string())
}

/// Where the person left the Agent's surface, for the shell: the drawer's
/// width as a part of its display's, and whether the surface is a window.
/// None when none is saved.
pub(super) fn drawer_place(home: &Path, uid: u32) -> Result<Option<Value>, String> {
    preferences(home, uid, DrawerPlace::FILE_NAME)
}

/// Saves where the person left the Agent's surface, in the person's own
/// folder under a fixed name, for the shell on its socket and for the
/// person's apps on theirs: the one writer of that file. A request says only
/// a width, as a part of the display's from 0.05 to 1 or none, and whether
/// the surface is a window: nothing it says names a file. No symbolic link
/// is followed on the way.
pub(super) fn save_drawer_place(person: &Account, fraction: Option<f64>, popped: bool) -> Result<Value, String> {
    let place = DrawerPlace { fraction, popped };
    if place.validate().is_err() {
        return Err("The width must be a part of the display's from 0.05 to 1".into());
    }
    let columns = DrawerColumns::from_value(&saved_drawer(person));
    save(person, DrawerPlace::FILE_NAME, &place.with_columns(columns))
}

pub(super) fn save_drawer_columns(person: &Account, columns: DrawerColumns) -> Result<Value, String> {
    let place = DrawerPlace::from_value(&saved_drawer(person));
    save(person, DrawerPlace::FILE_NAME, &place.with_columns(columns))
}

fn saved_drawer(person: &Account) -> Value {
    drawer_place(&person.dir, person.uid).ok().flatten().unwrap_or_default()
}

/// The name the person's dock pins are saved under.
const DOCK_PINS: &str = "dock.json";

/// The apps the person keeps in the dock, by their launcher entries' IDs, in
/// order, for the shell. None when none are saved, and the dock keeps Base's.
pub(super) fn dock_pins(home: &Path, uid: u32) -> Result<Option<Value>, String> {
    preferences(home, uid, DOCK_PINS)
}

/// Saves the apps the person keeps in the dock, in the person's own folder
/// under a fixed name. The shell says only a list of launcher entry IDs, at
/// most [`MAX_DOCK_PINS`], each a plain `.desktop` file name, none twice: nothing
/// it says names a path. No symbolic link is followed on the way.
pub(super) fn save_dock_pins(person: &Account, pins: &[String]) -> Result<Value, String> {
    if pins.len() > MAX_DOCK_PINS {
        return Err(format!("The dock keeps at most {MAX_DOCK_PINS} apps"));
    }
    for (at, pin) in pins.iter().enumerate() {
        if !is_dock_pin_id(pin) {
            return Err("Each pin is a launcher entry's ID".into());
        }
        if pins[..at].contains(pin) {
            return Err("An app is pinned once".into());
        }
    }
    save(person, DOCK_PINS, &json!({"pins": pins}))
}

/// Writes one of the person's settings files, `filename` fixed by the caller
/// and never by a request, through the folder's own descriptor so the file
/// lands in the folder that was opened and no other.
pub(super) fn save(person: &Account, filename: &str, body: &Value) -> Result<Value, String> {
    std::fs::create_dir_all(person_config_dir(&person.dir)).map_err(|e| e.to_string())?;
    let folder = open_dir_beneath_nofollow(&person.dir, Path::new(PERSON_CONFIG_DIR)).map_err(|e| e.to_string())?;
    save_in(&folder, filename, body.to_string().as_bytes())?;
    Ok(crate::done())
}

fn save_in(folder: &File, filename: &str, body: &[u8]) -> Result<(), String> {
    let path = PathBuf::from(format!("/proc/self/fd/{}/{filename}", folder.as_raw_fd()));
    crowbar_fs::write_private_atomic(&path, body).map_err(|e| e.to_string())
}

const PERSON_FILE_REPLACE_RETRIES: usize = 8;

/// Opens a fixed file through directory descriptors, following no symlinks.
/// A request never chooses this filename. O_NONBLOCK lets us reject a FIFO
/// without waiting for its writer.
fn person_file(home: &Path, uid: u32, filename: &str) -> Result<Option<File>, String> {
    let relative = Path::new(PERSON_CONFIG_DIR).join(filename);
    person_file_with(uid, || open_regular_beneath_nofollow(home, &relative, None))
}

fn person_file_with(
    uid: u32,
    mut open: impl FnMut() -> Result<(File, std::fs::Metadata), ReadError>,
) -> Result<Option<File>, String> {
    for _ in 0..PERSON_FILE_REPLACE_RETRIES {
        let (file, info) = match open() {
            Ok(found) => found,
            Err(ReadError::NotFound(_)) => return Ok(None),
            Err(err) => return Err(err.to_string()),
        };
        if info.uid() != uid {
            return Err("The saved file must be a regular file owned only by the person".into());
        }
        if info.nlink() == 0 {
            continue;
        }
        if info.nlink() > 1 {
            return Err("The saved file must be a regular file owned only by the person".into());
        }
        return Ok(Some(file));
    }
    Err("The saved file changed while being read".into())
}

pub(super) fn wallpaper_picture<T>(
    home: &Path,
    uid: u32,
    revision: &str,
    trial: Option<Overlay>,
    send: impl FnOnce(WallpaperPixels, &[u8]) -> T,
) -> Result<T, String> {
    let store = theme_store(home);
    let saved = read_appearance(&store, uid)?;
    let on_lock_screen = saved
        .lock_wallpaper_info()
        .is_some_and(|info| info.revision == revision);
    let Some(Overlay { choice, .. }) =
        trial.filter(|shown| !on_lock_screen && !shown.choice.keeps_photo() && shown.choice.applies_to(&saved))
    else {
        return saved_picture(&store, &saved, revision, send);
    };
    let info = choice
        .wallpaper()
        .filter(|info| info.revision == revision)
        .ok_or("The preview changed. Read the wallpaper again.")?;
    let bytes = choice.pixels().ok_or("No wallpaper in this preview.")?;
    picture(&store, None, info, bytes, send)
}

pub(super) fn desktop_font(person: &Account, family: &str) -> Result<Result<Vec<Vec<u8>>, FontRefusal>, String> {
    let wanted = FontName::new(family).map_err(|error| error.to_string())?;
    let fonts = snapshot(&person.dir, person.uid, None)?.catalog.active.typography;
    if ![fonts.interface, fonts.monospace].contains(&wanted) {
        return Err("The desktop does not use this font.".into());
    }
    Ok(Packs::in_home(person.dir.clone()).font_files(wanted))
}

fn saved_picture<T>(
    store: &ThemeStore,
    saved: &SavedAppearance,
    revision: &str,
    send: impl FnOnce(WallpaperPixels, &[u8]) -> T,
) -> Result<T, String> {
    if !wallpaper::valid_revision(revision) {
        return Err("Wallpaper revision must be 32 lowercase hexadecimal characters".into());
    }
    let wanted = |info: &&wallpaper::Info| info.revision == revision;
    let (desktop, lock_screen) = (saved.active_without_path(), saved.lock_wallpaper().unwrap_or_default());
    let (info, artwork, bytes) = if let Some(info) = saved.wallpaper_info().filter(wanted) {
        (info, desktop.artwork(info), saved.wallpaper_bytes(store))
    } else if let Some(info) = saved.lock_wallpaper_info().filter(wanted) {
        (info, lock_screen.artwork(info), saved.lock_wallpaper_bytes(store))
    } else if saved.wallpaper_info().or(saved.lock_wallpaper_info()).is_none() {
        return Err("No custom wallpaper is saved".into());
    } else {
        return Err("Wallpaper changed; read its revision again".into());
    };
    let bytes = bytes
        .map_err(|_| "The saved wallpaper is missing or damaged.")?
        .ok_or("No custom wallpaper is saved")?;
    picture(store, artwork, info, &bytes, send)
}

fn picture<T>(
    store: &ThemeStore,
    artwork: Option<(&str, &str)>,
    info: &wallpaper::Info,
    bytes: &[u8],
    send: impl FnOnce(WallpaperPixels, &[u8]) -> T,
) -> Result<T, String> {
    let (_, rgba) = wallpaper::decode(bytes)?;
    let original = artwork.and_then(|(theme_id, file)| {
        Some(OriginalArtwork {
            family: store.original_family(theme_id, file, info, rgba)?,
            file: file.to_owned(),
            theme_id: theme_id.to_owned(),
        })
    });
    Ok(send(
        WallpaperPixels {
            bytes: bytes.len(),
            original,
        },
        bytes,
    ))
}

pub(crate) fn appearance_paths(person: &Account) -> AppearancePaths {
    AppearancePaths::from(&theme_store(&person.dir)).with_session_bus(crate::session_bus::address(person.uid))
}

pub(super) fn recover_applications(person: &Account) {
    match appearance::sync_apps(&appearance_paths(person)) {
        Ok(report) => {
            if let Some(message) = report.warning() {
                eprintln!("Application settings need attention. {message}");
            }
        }
        Err(_) => eprintln!("Could not read the saved appearance for application settings."),
    }
}

fn snapshot_in(store: &ThemeStore, uid: u32, trial: Option<Overlay>) -> Result<Snapshot, String> {
    let saved = read_appearance(store, uid)?;
    let trial = trial.filter(|shown| shown.choice.applies_to(&saved));
    let mut wallpaper = saved.wallpaper_info().cloned();
    let mut active = if let Some(Overlay { choice, .. }) = &trial {
        let mut active = choice.active();
        active.follow_saved(&saved.active_without_path());
        if !choice.keeps_photo() {
            wallpaper = choice.wallpaper().cloned();
        }
        active
    } else {
        saved.active(store)
    };
    active.background_path = None;
    let catalog = store.list_themes();
    let selected = catalog
        .iter()
        .filter(|_| trial.as_ref().is_none_or(|shown| !shown.choice.is_edit()))
        .find(|theme| theme.id == active.theme_id);
    let shipped_backgrounds = if trial.is_some() {
        selected.map_or_else(Vec::new, |theme| store.shipped_backgrounds(theme))
    } else {
        saved.shipped_backgrounds(store)
    };
    let lock_wallpaper = saved.lock_wallpaper_info().cloned();
    let family = |(id, file): (&str, &str)| {
        let theme = catalog.iter().find(|theme| theme.id == id)?;
        store.collection_family(theme, file).map(str::to_owned)
    };
    let original_family = wallpaper
        .as_ref()
        .and_then(|info| active.artwork(info))
        .and_then(family);
    let lock_original_family = lock_wallpaper
        .as_ref()
        .zip(active.lock_screen.wallpaper.as_ref())
        .and_then(|(info, own)| own.artwork(info))
        .and_then(family);
    let mut snapshot = AppearanceSnapshot {
        trial_sequence: trial.as_ref().map(|shown| shown.sequence),
        requires_receipt: trial.as_ref().is_some_and(|shown| shown.requires_receipt),
        revision: saved.revision(),
        preferences: *saved.preferences(),
        catalog: Themes {
            active,
            active_in_catalog: selected.is_some(),
            themes: Vec::new(),
            shipped_backgrounds,
            original_family,
            lock_original_family,
        },
        wallpaper,
        lock_wallpaper,
    };
    let mut bytes = Reply::Accepted(&snapshot).to_value().to_string().len() + 1;
    if bytes > MAX_APPEARANCE_REPLY_BYTES {
        return Err("The saved appearance exceeds its transfer limit.".into());
    }
    for mut theme in catalog.into_iter().take(128) {
        theme.root_dir = None;
        bytes += usize::from(!snapshot.catalog.themes.is_empty());
        bytes += serde_json::to_vec(&theme)
            .map_err(|_| "Cannot encode the theme catalog.")?
            .len();
        if bytes > MAX_APPEARANCE_REPLY_BYTES {
            break;
        }
        snapshot.catalog.themes.push(theme);
    }
    Ok(snapshot)
}

pub(crate) fn theme_error(error: ActionError) -> String {
    match error.kind {
        ErrorKind::InvalidInput | ErrorKind::Conflict if !error.message.contains(['/', '\\']) => error.message,
        ErrorKind::CorruptState => "Cannot read the saved appearance revision.".into(),
        _ => "Could not change the appearance.".into(),
    }
}

pub(super) fn theme_applied(result: Result<SaveResult, ActionError>) -> Result<Value, String> {
    let saved = result.map_err(theme_error)?;
    Ok(Reply::Accepted(ThemeApplied {
        theme_id: saved.appearance.theme_id,
        revision: saved.appearance.revision,
        notice: saved.theme_sync_warning,
    })
    .to_value())
}

/// Applies a theme the shell names, through the appearance
/// actions' library. The shell's `id` must be a theme ID and its
/// `background` a plain file name: either in another form is refused here,
/// the ID first, before the library reads anything.
pub(super) fn apply_theme(person: &Account, id: &str, background: Option<&str>) -> Result<Value, String> {
    crowbar_theme::validate_slug(id).map_err(|_| "Invalid theme ID.")?;
    if let Some(background) = background {
        crowbar_theme::validate_filename(background).map_err(|_| "Invalid background filename.")?;
    }
    theme_applied(ThemeTrial::apply_fresh(
        &appearance_paths(person),
        id,
        background,
        false,
    ))
}

pub(super) fn set_background(person: &Account, id: &str, background: &str) -> Result<Value, String> {
    crowbar_theme::validate_slug(id).map_err(|_| "Invalid theme ID.")?;
    crowbar_theme::validate_filename(background).map_err(|_| "Invalid background filename.")?;
    let paths = appearance_paths(person);
    let choice = ThemeTrial::stage_background(&paths, id, background).map_err(theme_error)?;
    if choice.replaces_pin() {
        return Err("The wallpaper is pinned. Follow the theme wallpaper before choosing another.".into());
    }
    theme_applied(choice.apply(&paths, false, || true))
}

pub(super) fn follow_theme_wallpaper(
    person: &Account,
    id: &str,
    appearance_revision: u64,
    wallpaper_revision: Option<&str>,
) -> Result<Value, String> {
    crowbar_theme::validate_slug(id).map_err(|_| "Invalid theme ID.")?;
    if !wallpaper_revision.is_none_or(crowbar_theme::wallpaper::valid_revision) {
        return Err("Invalid wallpaper revision.".into());
    }
    let paths = appearance_paths(person);
    let (shown, _) = appearance::load_for_edit(&paths).map_err(theme_error)?;
    if shown.choice().revision() != appearance_revision
        || shown.choice().theme_id() != id
        || !shown.choice().wallpaper_pinned()
        || shown.choice().wallpaper_info().map(|info| info.revision.as_str()) != wallpaper_revision
    {
        return Err("The wallpaper or theme changed. Check the desktop and try again.".into());
    }
    theme_applied(appearance::follow_theme_wallpaper(&paths, &shown))
}

pub(super) fn set_text_size(person: &Account, px: u8) -> Result<Value, String> {
    let size = TextSize::new(px).ok_or_else(|| InvalidTextSize.to_string())?;
    let change = AppearanceChange {
        preferences: PreferenceEdits {
            text_size: Some(size),
            ..Default::default()
        },
        ..Default::default()
    };
    theme_applied(appearance::apply(&appearance_paths(person), &change))
}

pub(super) fn cycle_background(person: &Account) -> Result<Value, String> {
    theme_applied(appearance::cycle_background_result(&appearance_paths(person)))
}

#[cfg(test)]
mod tests {
    fn wallpaper_data(home: &Path, uid: u32, revision: &str) -> Result<WallpaperPixels, String> {
        wallpaper_picture(home, uid, revision, None, |header, _| header)
    }

    use super::*;
    use crate::{INPUT_FILE_NAME, tests::Home};
    use crowbar_theme::store::{DesktopChange, LockEdit, WallpaperEdit};
    use tempfile::TempDir;

    fn read_input(home: &Home, uid: u32) -> Result<Option<Value>, String> {
        preferences(home.path(), uid, INPUT_FILE_NAME)
    }

    fn picture_file(home: &Home) -> PathBuf {
        let files: Vec<_> = std::fs::read_dir(home.store().appearance_directory())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "rgba"))
            .collect();
        assert_eq!(files.len(), 1);
        files.into_iter().next().unwrap()
    }

    fn person(home: &Home) -> Account {
        Account {
            name: "alex".into(),
            uid: crate::sys::uid(),
            gid: 0,
            dir: home.path().into(),
            shell: "/bin/bash".into(),
        }
    }

    #[test]
    fn the_drawers_place_is_saved_as_these_bytes() {
        let home = Home::new();
        let person = person(&home);
        let file = home.folder().join(DrawerPlace::FILE_NAME);
        assert_eq!(DrawerPlace::FILE_NAME, "drawer.json");
        for (fraction, popped, bytes) in [
            (None, false, r#"{"fraction":null,"popped":false}"#),
            (None, true, r#"{"fraction":null,"popped":true}"#),
            (Some(0.05), false, r#"{"fraction":0.05,"popped":false}"#),
            (Some(1.0), true, r#"{"fraction":1.0,"popped":true}"#),
            (Some(0.4), true, r#"{"fraction":0.4,"popped":true}"#),
            (Some(0.5), true, r#"{"fraction":0.5,"popped":true}"#),
            (Some(0.7), true, r#"{"fraction":0.7,"popped":true}"#),
            (
                Some(1.0 / 3.0),
                false,
                r#"{"fraction":0.3333333333333333,"popped":false}"#,
            ),
        ] {
            assert_eq!(save_drawer_place(&person, fraction, popped), Ok(json!({"ok": true})));
            assert_eq!(std::fs::read_to_string(&file).unwrap(), bytes);
            assert_eq!(
                drawer_place(home.path(), person.uid),
                Ok(Some(json!({"fraction": fraction, "popped": popped})))
            );
        }
    }

    #[test]
    fn a_width_outside_the_drawers_range_is_refused_with_one_reply_and_saves_nothing() {
        let home = Home::new();
        let person = person(&home);
        for width in [
            0.0,
            0.049,
            1.0001,
            40.0,
            -0.5,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ] {
            assert_eq!(
                save_drawer_place(&person, Some(width), true),
                Err("The width must be a part of the display's from 0.05 to 1".to_string()),
                "{width}"
            );
            assert!(!home.folder().join("drawer.json").exists());
        }
    }

    #[test]
    fn absent_and_regular_preferences() {
        let home = Home::new();
        assert_eq!(read_input(&home, crate::sys::uid()), Ok(None));
        std::fs::write(home.folder().join(INPUT_FILE_NAME), r#"{"layout":"gb"}"#).unwrap();
        assert_eq!(read_input(&home, crate::sys::uid()), Ok(Some(json!({"layout": "gb"}))));
    }

    #[test]
    fn only_the_installed_original_matching_the_published_pixels_gets_a_render_hint() {
        use std::fs;

        let home = Home::new();
        let system = home.path().join("system");
        let family = system.join("collection/ember");
        let art = family.join("wallpapers/ash-isle.webp");
        fs::create_dir_all(art.parent().unwrap()).unwrap();
        fs::write(
            family.join("theme.json"),
            include_bytes!("../../../libs/crowbar-theme/collection/ember/theme.json"),
        )
        .unwrap();
        image::RgbaImage::from_pixel(2, 1, image::Rgba([99, 80, 100, 255]))
            .save_with_format(&art, image::ImageFormat::Png)
            .unwrap();
        let paths = AppearancePaths::in_dir(home.folder(), system.clone());
        let apply = |id: &str| {
            let saved = ThemeTrial::apply_fresh(&paths, id, None, false).unwrap();
            saved.active_theme.background_revision.unwrap()
        };
        let revision = apply("ember-daylight");
        let uid = crate::sys::uid();
        let store = paths.theme_store();
        let original = |revision: &str| {
            let saved = read_appearance(&store, uid).unwrap();
            saved_picture(&store, &saved, revision, |header, _| json!(header.original)).unwrap()
        };
        assert_eq!(
            original(&revision),
            json!({"family":"ember", "file":"ash-isle.webp", "theme_id":"ember-daylight"})
        );
        let saved = store.saved_appearance().unwrap().unwrap();
        let mut bytes = saved.wallpaper_bytes(&store).unwrap().unwrap();
        let publish = |wallpaper: WallpaperEdit<'_>| {
            let mut writer = store.lock_appearance().unwrap();
            let change = DesktopChange {
                wallpaper,
                ..Default::default()
            };
            assert!(writer.publish(change).unwrap());
            original(&snapshot(home.path(), uid, None).unwrap().wallpaper.unwrap().revision)
        };
        fn bundled(pixels: &[u8]) -> WallpaperEdit<'_> {
            WallpaperEdit::Background {
                name: "ash-isle.webp",
                pixels,
            }
        }
        for origin in [wallpaper::Origin::Personal, wallpaper::Origin::Ambiguous] {
            let mut copy = bytes.clone();
            copy[..8].copy_from_slice(&origin.encode(1, 1, [1; 16], &[0; 4]).unwrap()[..8]);
            assert!(publish(WallpaperEdit::Personal(&copy)).is_null());
        }
        bytes[wallpaper::HEADER_LEN] ^= 1;
        assert!(publish(bundled(&bytes)).is_null());
        bytes[wallpaper::HEADER_LEN] ^= 1;
        assert_eq!(publish(bundled(&bytes))["family"], "ember");
        let theme = store.get_theme("ember-daylight").unwrap();
        assert_eq!(
            snapshot_in(&store, uid, None)
                .unwrap()
                .catalog
                .original_family
                .as_deref(),
            Some("ember")
        );
        for root in [store.user_themes_dir(), system.clone()] {
            let folder = root.join("ember-daylight");
            fs::create_dir_all(folder.join("backgrounds")).unwrap();
            fs::copy(&art, folder.join("backgrounds/ash-isle.webp")).unwrap();
            fs::write(folder.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();
            assert!(original(&revision).is_null());
            assert!(
                snapshot_in(&store, uid, None)
                    .unwrap()
                    .catalog
                    .original_family
                    .is_none()
            );
            fs::remove_dir_all(folder).unwrap();
            assert_eq!(
                snapshot_in(&store, uid, None)
                    .unwrap()
                    .catalog
                    .original_family
                    .as_deref(),
                Some("ember")
            );
        }
        let revision = apply(&theme.id);
        assert_eq!(original(&revision)["family"], "ember");
        home.commit_lock_screen(&store, LockEdit::Own);
        apply("nord");
        assert_eq!(
            original(&revision),
            json!({"family":"ember", "file":"ash-isle.webp", "theme_id":"ember-daylight"})
        );
        let families = || {
            let Themes {
                original_family,
                lock_original_family,
                ..
            } = snapshot_in(&store, uid, None).unwrap().catalog;
            (original_family, lock_original_family)
        };
        assert_eq!(families(), (None, Some("ember".into())));
        let folder = store.user_themes_dir().join("ember-daylight");
        fs::create_dir_all(folder.join("backgrounds")).unwrap();
        fs::copy(&art, folder.join("backgrounds/ash-isle.webp")).unwrap();
        fs::write(folder.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();
        assert_eq!(families(), (None, None));
        fs::remove_dir_all(folder).unwrap();
        assert_eq!(families(), (None, Some("ember".into())));
        apply(&theme.id);
        fs::remove_file(art).unwrap();
        assert!(original(&revision).is_null());
        assert!(
            snapshot_in(&store, uid, None)
                .unwrap()
                .catalog
                .original_family
                .is_none()
        );
    }

    #[test]
    fn a_replaced_or_removed_wallpaper_is_not_returned_under_an_old_revision() {
        let home = Home::new();
        let uid = crate::sys::uid();
        home.save_wallpaper([0xab; 16]);
        let old = snapshot(home.path(), uid, None).unwrap().wallpaper.unwrap();
        home.save_wallpaper([0xcd; 16]);
        assert!(wallpaper_data(home.path(), uid, &old.revision).is_err());
        let next = snapshot(home.path(), uid, None).unwrap().wallpaper.unwrap();
        home.commit_wallpaper(WallpaperEdit::Builtin);
        assert_eq!(snapshot(home.path(), uid, None).unwrap().wallpaper, None);
        assert!(wallpaper_data(home.path(), uid, &next.revision).is_err());
    }

    #[test]
    fn a_lock_screen_picture_is_checked_like_the_desktops_and_a_bad_one_leaves_the_desktop_alone() {
        let home = Home::new();
        let uid = crate::sys::uid();
        let store = home.store();
        assert_eq!(snapshot(home.path(), uid, None).unwrap().lock_wallpaper, None);
        home.save_wallpaper([0xab; 16]);
        let bytes = wallpaper::encode(1, 2, [0xcd; 16], &[7; 8]).unwrap();
        home.commit_lock_screen(&store, LockEdit::Personal(&bytes));
        let shown = snapshot(home.path(), uid, None).unwrap();
        let (desktop, own) = (shown.wallpaper.unwrap(), shown.lock_wallpaper.unwrap());
        assert_eq!(own, wallpaper::decode(&bytes).unwrap().0);
        assert_eq!(
            wallpaper_data(home.path(), uid, &own.revision).unwrap().bytes,
            bytes.len()
        );
        assert!(wallpaper_data(home.path(), uid + 1, &own.revision).is_err());
        let file = store.display_appearance().unwrap().lock_wallpaper_file(&store).unwrap();
        let mut tampered = bytes.clone();
        tampered[wallpaper::HEADER_LEN] ^= 1;
        for bad in [
            bytes[..wallpaper::HEADER_LEN - 1].to_vec(),
            bytes[..bytes.len() - 1].to_vec(),
            [bytes.clone(), vec![0]].concat(),
            vec![0; wallpaper::MAX_FILE_BYTES + 1],
            tampered,
        ] {
            std::fs::write(&file, bad).unwrap();
            assert_eq!(
                wallpaper_data(home.path(), uid, &own.revision),
                Err("The saved wallpaper is missing or damaged.".to_string())
            );
            let after = snapshot(home.path(), uid, None).unwrap();
            assert_eq!(after.wallpaper.as_ref(), Some(&desktop));
            assert_eq!(after.lock_wallpaper.as_ref(), Some(&own));
            assert!(wallpaper_data(home.path(), uid, &desktop.revision).is_ok());
        }
        home.commit_lock_screen(&store, LockEdit::Personal(&bytes));
        assert!(wallpaper_data(home.path(), uid, &own.revision).is_ok());
        home.commit_lock_screen(&store, LockEdit::FollowDesktop);
        assert_eq!(snapshot(home.path(), uid, None).unwrap().lock_wallpaper, None);
        assert!(wallpaper_data(home.path(), uid, &own.revision).is_err());
    }

    fn assert_refused(home: &Home, uid: u32) {
        assert!(snapshot(home.path(), uid, None).is_err());
        assert!(wallpaper_data(home.path(), uid, &"00".repeat(16)).is_err());
    }

    #[test]
    fn neither_the_revision_nor_its_picture_can_be_read_through_links() {
        let home = Home::new();
        home.save_wallpaper([0; 16]);
        let folder = home.store().appearance_directory();
        let mut targets: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        targets.extend([folder, home.folder(), home.path().join(".config")]);
        for target in targets {
            let moved = home.path().join("moved");
            std::fs::rename(&target, &moved).unwrap();
            std::os::unix::fs::symlink(&moved, &target).unwrap();
            assert_refused(&home, crate::sys::uid());
            std::fs::remove_file(&target).unwrap();
            std::fs::rename(&moved, &target).unwrap();
            if target.is_file() {
                std::fs::hard_link(&target, &moved).unwrap();
                assert_refused(&home, crate::sys::uid());
                std::fs::remove_file(&moved).unwrap();
            }
        }
    }

    #[test]
    fn wallpaper_rejects_special_files_and_wrong_owners() {
        let home = Home::new();
        home.save_wallpaper([0; 16]);
        assert_refused(&home, crate::sys::uid() + 1);
        let file = picture_file(&home);
        std::fs::remove_file(&file).unwrap();
        crate::sys::tests::mkfifo(&file);
        assert_refused(&home, crate::sys::uid());
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert_refused(&home, crate::sys::uid());
    }

    #[test]
    fn wallpaper_rejects_malformed_and_oversized_files_before_returning_pixels() {
        let home = Home::new();
        let bytes = home.save_wallpaper([0; 16]);
        let file = picture_file(&home);
        for bad in [
            bytes[..wallpaper::HEADER_LEN - 1].to_vec(),
            bytes[..bytes.len() - 1].to_vec(),
            [bytes.clone(), vec![0]].concat(),
            vec![0; bytes.len()],
        ] {
            std::fs::write(&file, bad).unwrap();
            assert_refused(&home, crate::sys::uid());
        }
        File::create(&file)
            .unwrap()
            .set_len(wallpaper::MAX_FILE_BYTES as u64 + 1)
            .unwrap();
        assert_refused(&home, crate::sys::uid());
    }

    #[test]
    fn the_snapshot_reads_the_header_but_only_verified_pixels_can_be_transferred() {
        let home = Home::new();
        let uid = crate::sys::uid();
        let mut bytes = home.save_wallpaper([0; 16]);
        let info = snapshot(home.path(), uid, None).unwrap().wallpaper.unwrap();
        bytes[wallpaper::HEADER_LEN] ^= 1;
        std::fs::write(picture_file(&home), bytes).unwrap();
        assert_eq!(snapshot(home.path(), uid, None).unwrap().wallpaper.unwrap(), info);
        assert_eq!(
            wallpaper_data(home.path(), uid, &info.revision),
            Err("The saved wallpaper is missing or damaged.".to_string())
        );
    }

    #[test]
    fn the_largest_wallpaper_fits_the_separate_data_reply_bound() {
        let home = Home::new();
        let bytes = wallpaper::encode(2048, 2048, [0; 16], &vec![0; wallpaper::MAX_PIXELS as usize * 4]).unwrap();
        home.commit_wallpaper(WallpaperEdit::Personal(&bytes));
        let mut reply = wallpaper_data(home.path(), crate::sys::uid(), &"00".repeat(16)).unwrap();
        reply.original = Some(OriginalArtwork {
            family: "f".repeat(64),
            theme_id: "t".repeat(64),
            file: "a".repeat(255),
        });
        assert_eq!(reply.bytes, wallpaper::MAX_FILE_BYTES);
        let line = serde_json::to_vec(&Reply::Accepted(reply)).unwrap();
        assert!(line.len() < crowbar_protocol::launcher::MAX_WALLPAPER_HEADER_BYTES);
    }

    #[test]
    fn a_file_symlink_cannot_make_the_launcher_read_another_file() {
        let home = Home::new();
        let secret = home.path().join("unrelated.json");
        std::fs::write(&secret, r#"{"secret":"must not escape"}"#).unwrap();
        std::os::unix::fs::symlink(&secret, home.folder().join(INPUT_FILE_NAME)).unwrap();
        assert!(read_input(&home, crate::sys::uid()).is_err());
    }

    #[test]
    fn a_directory_symlink_cannot_escape_the_preferences_directory() {
        let home = Home::new();
        std::fs::remove_dir(home.folder()).unwrap();
        let outside = home.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join(INPUT_FILE_NAME), "{}").unwrap();
        std::os::unix::fs::symlink(&outside, home.folder()).unwrap();
        assert!(read_input(&home, crate::sys::uid()).is_err());
    }

    #[test]
    fn a_fifo_or_an_oversized_file_is_refused_without_blocking() {
        let home = Home::new();
        let file = home.folder().join(INPUT_FILE_NAME);
        crate::sys::tests::mkfifo(&file);
        assert!(read_input(&home, crate::sys::uid()).is_err());
        std::fs::remove_file(&file).unwrap();
        std::fs::write(&file, " ".repeat(65537)).unwrap();
        assert!(read_input(&home, crate::sys::uid()).is_err());
    }

    #[test]
    fn preferences_cannot_be_a_different_owners_file_or_a_hard_link() {
        let home = Home::new();
        let file = home.folder().join(INPUT_FILE_NAME);
        std::fs::write(&file, "{}").unwrap();
        assert!(read_input(&home, crate::sys::uid() + 1).is_err());
        std::fs::hard_link(&file, home.path().join("second-link.json")).unwrap();
        assert!(read_input(&home, crate::sys::uid()).is_err());
    }

    #[test]
    fn person_file_retries_unlinked_inode_after_atomic_replacement() {
        let home = Home::new();
        let uid = crate::sys::uid();
        let old_path = home.folder().join("old.json");
        let new_path = home.folder().join("new.json");
        std::fs::write(&old_path, r#"{"version":1}"#).unwrap();
        std::fs::write(&new_path, r#"{"version":2}"#).unwrap();

        let mut attempts = 0;
        let mut opened = person_file_with(uid, || {
            attempts += 1;
            if attempts == 1 {
                let file = File::open(&old_path).unwrap();
                std::fs::remove_file(&old_path).unwrap();
                let info = file.metadata().unwrap();
                assert_eq!(info.nlink(), 0);
                Ok((file, info))
            } else {
                let file = File::open(&new_path).unwrap();
                let info = file.metadata().unwrap();
                Ok((file, info))
            }
        })
        .unwrap()
        .unwrap();
        let mut text = String::new();
        opened.read_to_string(&mut text).unwrap();
        assert_eq!(attempts, 2);
        assert_eq!(text, r#"{"version":2}"#);

        let hard_linked = home.folder().join("linked.json");
        std::fs::write(&hard_linked, "{}").unwrap();
        std::fs::hard_link(&hard_linked, home.path().join("linked-copy.json")).unwrap();
        let mut hard_link_attempts = 0;
        assert!(
            person_file_with(uid, || {
                hard_link_attempts += 1;
                let file = File::open(&hard_linked).unwrap();
                let info = file.metadata().unwrap();
                Ok((file, info))
            })
            .is_err()
        );
        assert_eq!(hard_link_attempts, 1);

        let mut churn_attempts = 0;
        assert!(
            person_file_with(uid, || {
                churn_attempts += 1;
                let p = home.folder().join(format!("churn-{churn_attempts}.json"));
                std::fs::write(&p, "{}").unwrap();
                let file = File::open(&p).unwrap();
                std::fs::remove_file(&p).unwrap();
                let info = file.metadata().unwrap();
                Ok((file, info))
            })
            .is_err()
        );
        assert_eq!(churn_attempts, PERSON_FILE_REPLACE_RETRIES);
    }

    const BACKGROUNDS: [(&str, [u8; 4]); 2] = [("first.png", [10, 100, 200, 255]), ("second.png", [200, 100, 10, 255])];

    fn save_themes(home: &Home, images: &Path) {
        let backgrounds: Vec<PathBuf> = BACKGROUNDS
            .into_iter()
            .map(|(name, color)| {
                let path = images.join(name);
                image::RgbaImage::from_pixel(4, 3, image::Rgba(color))
                    .save(&path)
                    .unwrap();
                path
            })
            .collect();
        let colors = crowbar_theme::builtin::nord().colors;
        let dark = crowbar_theme::Appearance::Dark;
        let store = home.store();
        store
            .save_custom_theme("Fixture", colors.clone(), dark, &backgrounds)
            .unwrap();
        store.save_custom_theme("Plain", colors.clone(), dark, &[]).unwrap();
        store.save_custom_theme("Gone", colors, dark, &[]).unwrap();
    }

    fn files(home: &Home) -> std::collections::BTreeMap<String, Vec<u8>> {
        fn walk(folder: &Path, home: &Home, files: &mut std::collections::BTreeMap<String, Vec<u8>>) {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path == home.store().appearance_directory() {
                    let choice = crowbar_theme::saved_appearance_fixtures::normalized_choice(&home.store()).unwrap();
                    files.insert("active revision".into(), choice);
                    continue;
                }
                if path.is_dir() {
                    walk(&path, home, files);
                    continue;
                }
                let name = path.strip_prefix(home.path()).unwrap().to_str().unwrap().to_owned();
                let bytes = std::fs::read(&path).unwrap();
                let bytes = match String::from_utf8(bytes) {
                    Ok(text) => {
                        let text = text.replace(&format!("{}/", home.path().display()), "HOME/");
                        crowbar_theme::saved_appearance_fixtures::normalize_revision(&home.folder(), text)
                            .unwrap()
                            .into_bytes()
                    }
                    Err(binary) => binary.into_bytes(),
                };
                files.insert(name, bytes);
            }
        }
        let mut found = std::collections::BTreeMap::new();
        walk(home.path(), home, &mut found);
        found
    }

    #[test]
    fn a_theme_the_shell_asks_for_is_applied_with_its_background_as_the_wallpaper() {
        let images = TempDir::new().unwrap();
        let (asked, expected) = (Home::new(), Home::new());
        save_themes(&asked, images.path());
        save_themes(&expected, images.path());
        let person = person(&asked);
        assert_eq!(files(&asked), files(&expected));

        for (id, background, reply, theme_after, background_after) in [
            (Some("fixture"), None, Ok(()), "fixture", Some("first.png")),
            (None, None, Ok(()), "fixture", Some("second.png")),
            (None, None, Ok(()), "fixture", Some("first.png")),
            (
                Some("fixture"),
                Some("second.png"),
                Ok(()),
                "fixture",
                Some("second.png"),
            ),
            (Some("fixture"), None, Ok(()), "fixture", Some("second.png")),
            (
                Some("fixture"),
                Some("third.png"),
                Err("This background does not belong to the theme."),
                "fixture",
                Some("second.png"),
            ),
            (
                Some("missing"),
                None,
                Err("Theme not found."),
                "fixture",
                Some("second.png"),
            ),
            (Some("plain"), None, Ok(()), "plain", None),
            (None, None, Err("This theme has no backgrounds."), "plain", None),
            (Some("fixture"), Some("first.png"), Ok(()), "fixture", Some("first.png")),
        ] {
            let got = match id {
                Some(id) => apply_theme(&person, id, background),
                None => cycle_background(&person),
            };
            if reply.is_ok() {
                crowbar_theme::saved_appearance_fixtures::expect_selection(
                    &expected.store(),
                    theme_after,
                    background_after,
                )
                .unwrap();
            }
            assert_eq!(
                got,
                reply
                    .map(|()| json!({
                        "ok": true, "theme_id": theme_after,
                        "revision": expected.store().display_appearance().unwrap().revision()
                    }))
                    .map_err(str::to_owned),
                "{id:?} {background:?}"
            );
            assert_eq!(files(&asked), files(&expected), "{id:?} {background:?}");
            let store = asked.store();
            let saved = store.saved_appearance().unwrap().unwrap();
            let active = saved.active(&store);
            assert_eq!(active.theme_id, theme_after, "{id:?} {background:?}");
            assert_eq!(active.background.as_deref(), background_after, "{id:?} {background:?}");
            let bytes = saved.wallpaper_bytes(&store).unwrap();
            assert_eq!(bytes.is_some(), background_after.is_some());
            if let Some(name) = background_after {
                let (_, color) = BACKGROUNDS.into_iter().find(|(bg, _)| *bg == name).unwrap();
                assert_eq!(wallpaper::decode(&bytes.unwrap()).unwrap().1, color.repeat(12));
            }
            assert!(asked.folder().join("appearance.lock").is_file());
        }
    }

    #[test]
    fn session_start_repairs_an_interrupted_save_without_publishing_another_revision() {
        use std::fs;
        use std::os::unix::fs::MetadataExt;

        let home = Home::new();
        let person = person(&home);
        let store = home.store();
        let xdg = home.path().join(".config");
        fs::remove_dir(home.folder()).unwrap();
        recover_applications(&person);
        assert_eq!(fs::read_dir(&xdg).unwrap().count(), 0);

        for (revision, theme) in [
            (1, crowbar_theme::builtin::nullkeel_dark()),
            (2, crowbar_theme::builtin::nullkeel_light()),
        ] {
            let change = DesktopChange {
                theme: Some(&theme),
                wallpaper: WallpaperEdit::Builtin,
                ..DesktopChange::default()
            };
            assert!(store.lock_appearance().unwrap().publish(change).unwrap());
            let saved = store.display_appearance().unwrap();
            let active = saved.active(&store);
            let before = fs::read(store.active_path()).unwrap();
            let foot = xdg.join("foot/theme.ini");
            let colors = crowbar_theme::render_foot_ini(&active);
            if revision == 2 {
                fs::write(&foot, &colors).unwrap();
                fs::remove_file(xdg.join("gtk-3.0/colors.css")).unwrap();
            }
            let existing = fs::metadata(&foot).ok().map(|info| info.ino());
            recover_applications(&person);
            assert_eq!(fs::read_to_string(&foot).unwrap(), colors);
            if let Some(inode) = existing {
                assert_eq!(fs::metadata(&foot).unwrap().ino(), inode);
            }
            for (dir, css) in [
                ("gtk-3.0", crowbar_theme::render_gtk3_css(&active)),
                ("gtk-4.0", crowbar_theme::render_gtk4_css(&active)),
            ] {
                assert_eq!(fs::read_to_string(xdg.join(dir).join("colors.css")).unwrap(), css);
            }
            assert!(home.folder().join("ghostty.conf").is_file());
            assert_eq!(saved.revision(), revision);
            assert_eq!(fs::read(store.active_path()).unwrap(), before);
        }
    }

    #[test]
    fn shell_theme_errors_report_publication_without_revealing_private_paths() {
        let images = TempDir::new().unwrap();
        for file in ["foot/theme.ini", "gtk-4.0/colors.css"] {
            let home = Home::new();
            save_themes(&home, images.path());
            let person = person(&home);
            std::fs::create_dir_all(home.path().join(".config").join(file)).unwrap();
            for (revision, name) in [(1, "first.png"), (2, "second.png")] {
                let reply = if revision == 1 {
                    apply_theme(&person, "fixture", None)
                } else {
                    cycle_background(&person)
                };
                let reply = reply.unwrap();
                assert_eq!(reply["ok"], true);
                assert_eq!(reply["theme_id"], "fixture");
                assert_eq!(reply["revision"], revision);
                let error = reply["notice"].as_str().unwrap();
                assert!(error.contains("Appearance saved"));
                assert!(error.contains(if file.starts_with("foot") { "Foot" } else { "GTK 4" }));
                assert!(error.contains("appearance sync"));
                assert!(!error.contains('/') && !error.contains(file));
                let saved = home.store().display_appearance().unwrap();
                assert_eq!(saved.revision(), revision);
                assert_eq!(saved.background(), Some(name));
            }
            std::fs::write(home.store().active_path(), b"broken").unwrap();
            for result in [apply_theme(&person, "fixture", None), cycle_background(&person)] {
                let error = result.unwrap_err();
                assert!(!error.contains('/') && !error.contains("Appearance saved"));
            }
        }
    }

    #[test]
    fn a_linked_settings_directory_cannot_disclose_the_persons_path_to_the_shell() {
        let images = TempDir::new().unwrap();
        let home = Home::new();
        save_themes(&home, images.path());
        let person = person(&home);
        let original = home.path().join("private");
        std::fs::rename(home.folder(), &original).unwrap();
        std::os::unix::fs::symlink(&original, home.folder()).unwrap();
        let listed = || {
            let entries = std::fs::read_dir(&original).unwrap().map(|entry| entry.unwrap());
            entries
                .map(|entry| (entry.file_name(), entry.metadata().unwrap().modified().unwrap()))
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        let before = listed();
        let error = apply_theme(&person, "plain", None).unwrap_err();
        assert_eq!(error, "Could not change the appearance.");
        assert_eq!(listed(), before);
        assert!(!original.join("appearance").exists());
    }

    #[test]
    fn a_theme_request_the_launcher_refuses_gets_these_replies_and_changes_nothing() {
        let images = TempDir::new().unwrap();
        let home = Home::new();
        save_themes(&home, images.path());
        let person = person(&home);
        let before = files(&home);
        for (id, background, reply) in [
            ("../escape", None, "Invalid theme ID."),
            ("", None, "Invalid theme ID."),
            ("-a", None, "Invalid theme ID."),
            ("../escape", Some("../escape.png"), "Invalid theme ID."),
            ("fixture", Some("../escape.png"), "Invalid background filename."),
            ("fixture", Some(""), "Invalid background filename."),
            ("missing", None, "Theme not found."),
            ("missing", Some("../escape.png"), "Invalid background filename."),
            (
                "fixture",
                Some("third.png"),
                "This background does not belong to the theme.",
            ),
            (
                "plain",
                Some("first.png"),
                "This background does not belong to the theme.",
            ),
        ] {
            assert_eq!(
                apply_theme(&person, id, background),
                Err(reply.to_string()),
                "{id:?} {background:?}"
            );
            assert_eq!(files(&home), before, "{id:?} {background:?}");
        }

        assert_eq!(
            apply_theme(&person, "plain", None),
            Ok(json!({"ok": true, "theme_id":"plain", "revision":1}))
        );
        let plain = files(&home);
        assert_eq!(
            cycle_background(&person),
            Err("This theme has no backgrounds.".to_string())
        );
        assert_eq!(files(&home), plain);

        assert_eq!(
            apply_theme(&person, "gone", None),
            Ok(json!({"ok": true, "theme_id":"gone", "revision":2}))
        );
        std::fs::remove_dir_all(home.folder().join("themes/gone")).unwrap();
        let gone = files(&home);
        assert_eq!(
            cycle_background(&person),
            Err("The applied theme is no longer in the library. Choose a theme first.".to_string())
        );
        assert_eq!(files(&home), gone);
    }
}
