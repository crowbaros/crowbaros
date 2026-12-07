//! Person-owned state served to the shell: fixed preference files, bounded
//! wallpaper transfer, and ADR 0038 theme catalog operations.

use crate::sys::{self, Account};
use base64::Engine;
use crowbar_theme::wallpaper;
use serde_json::{Value, json};
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const MAX_PREFERENCES: usize = 64 << 10;

/// The person's saved appearance, ~/.config/crowbaros/appearance.json, or
/// None when there is none. No symbolic link is followed on the way, and the
/// file must be a regular one, the person's alone, of at most 64 KiB.
pub fn appearance(home: &Path, uid: u32) -> Result<Option<Value>, String> {
    preferences(home, uid, "appearance.json")
}

/// Reads one fixed preference filename with the same bounds and ownership
/// checks as appearance. Callers choose the filename, never a request.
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

/// The name the place of the Agent's surface is saved under.
const DRAWER_PLACE: &str = "drawer.json";

/// Where the person left the Agent's surface, for the shell: the drawer's
/// width as a part of its display's, and whether the surface is a window.
/// None when none is saved.
pub(super) fn drawer_place(home: &Path, uid: u32) -> Result<Option<Value>, String> {
    preferences(home, uid, DRAWER_PLACE)
}

/// Saves where the person left the Agent's surface, in the person's own
/// folder under a fixed name. The shell says only a width, as a part of the
/// display's from 0.05 to 1 or none, and whether the surface is a window:
/// nothing it says names a file. No symbolic link is followed on the way.
pub(super) fn save_drawer_place(person: &Account, fraction: Option<f64>, popped: bool) -> Result<Value, String> {
    if fraction.is_some_and(|part| !part.is_finite() || !(0.05..=1.0).contains(&part)) {
        return Err("The width must be a part of the display's from 0.05 to 1".into());
    }
    save(person, DRAWER_PLACE, &json!({"fraction": fraction, "popped": popped}))
}

/// The name the person's dock pins are saved under.
const DOCK_PINS: &str = "dock.json";
/// The most apps the dock keeps pinned.
pub(super) const MAX_PINS: usize = 32;
/// The longest launcher entry ID a pin may name, in bytes: a file name's.
const MAX_PIN_ID: usize = 255;

/// The apps the person keeps in the dock, by their launcher entries' IDs, in
/// order, for the shell. None when none are saved, and the dock keeps Base's.
pub(super) fn dock_pins(home: &Path, uid: u32) -> Result<Option<Value>, String> {
    preferences(home, uid, DOCK_PINS)
}

/// Saves the apps the person keeps in the dock, in the person's own folder
/// under a fixed name. The shell says only a list of launcher entry IDs, at
/// most [`MAX_PINS`], each a plain `.desktop` file name, none twice: nothing
/// it says names a path. No symbolic link is followed on the way.
pub(super) fn save_dock_pins(person: &Account, pins: &[String]) -> Result<Value, String> {
    if pins.len() > MAX_PINS {
        return Err(format!("The dock keeps at most {MAX_PINS} apps"));
    }
    for (at, pin) in pins.iter().enumerate() {
        if !is_desktop_id(pin) {
            return Err("Each pin is a launcher entry's ID".into());
        }
        if pins[..at].contains(pin) {
            return Err("An app is pinned once".into());
        }
    }
    save(person, DOCK_PINS, &json!({"pins": pins}))
}

/// A launcher entry's ID as the launcher lists one: a `.desktop` file name
/// that does not start with a `.`, of at most 255 bytes, with no `/` and no
/// control character.
pub(super) fn is_desktop_id(id: &str) -> bool {
    id.len() <= MAX_PIN_ID
        && id.len() > ".desktop".len()
        && id.ends_with(".desktop")
        && !id.starts_with('.')
        && !id.chars().any(|c| c == '/' || c.is_control())
}

/// Writes one of the person's settings files, `filename` fixed by the caller
/// and never by a request, through the folder's own descriptor so the file
/// lands in the folder that was opened and no other.
fn save(person: &Account, filename: &str, body: &Value) -> Result<Value, String> {
    std::fs::create_dir_all(person.dir.join(".config/crowbaros")).map_err(|e| e.to_string())?;
    let folder = person_folder(&person.dir).map_err(|e| e.to_string())?;
    let path = PathBuf::from(format!("/proc/self/fd/{}/{filename}", folder.as_raw_fd()));
    let options = crowbar_fs::WriteOptions {
        refuse_symlink_ancestors: false,
        ..crowbar_fs::WriteOptions::private()
    };
    crowbar_fs::write_atomic(&path, body.to_string().as_bytes(), options).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true}))
}

/// The person's folder for CrowbarOS's settings, opened through directory
/// descriptors, following no symlinks from the home down.
fn person_folder(home: &Path) -> io::Result<std::os::fd::OwnedFd> {
    let home = home.to_str().ok_or_else(|| io::Error::other("The home is not UTF-8"))?;
    let mut directory = sys::open_at(libc::AT_FDCWD, home, libc::O_RDONLY | libc::O_DIRECTORY)?;
    for name in [".config", "crowbaros"] {
        directory = sys::open_at(directory.as_raw_fd(), name, libc::O_RDONLY | libc::O_DIRECTORY)?;
    }
    Ok(directory)
}

/// Opens a fixed file through directory descriptors, following no symlinks.
/// A request never chooses this filename. O_NONBLOCK lets us reject a FIFO
/// without waiting for its writer.
fn person_file(home: &Path, uid: u32, filename: &str) -> Result<Option<File>, String> {
    let found = (|| -> io::Result<File> {
        let directory = person_folder(home)?;
        let file = sys::open_at(directory.as_raw_fd(), filename, libc::O_RDONLY | libc::O_NONBLOCK)?;
        Ok(File::from(file))
    })();
    let file = match found {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        found => found.map_err(|e| e.to_string())?,
    };
    let info = file.metadata().map_err(|e| e.to_string())?;
    if !info.file_type().is_file() || info.uid() != uid || info.nlink() != 1 {
        return Err("The saved file must be a regular file owned only by the person".into());
    }
    Ok(Some(file))
}

fn wallpaper_header(file: &mut File) -> Result<(wallpaper::Info, [u8; wallpaper::HEADER_LEN]), String> {
    let length = file.metadata().map_err(|e| e.to_string())?.len();
    if length > wallpaper::MAX_FILE_BYTES as u64 {
        return Err("Wallpaper exceeds its pixel limit".into());
    }
    let mut header = [0; wallpaper::HEADER_LEN];
    file.read_exact(&mut header).map_err(|e| e.to_string())?;
    Ok((wallpaper::read_header(&header, length)?, header))
}

/// Reads only the bounded header, so polling never copies an unchanged image.
pub(super) fn wallpaper_info(home: &Path, uid: u32) -> Result<Option<wallpaper::Info>, String> {
    let Some(mut file) = person_file(home, uid, wallpaper::FILE_NAME)? else {
        return Ok(None);
    };
    wallpaper_header(&mut file).map(|(info, _)| Some(info))
}

/// Reads the pixels only for the revision the shell observed. An atomic
/// replacement between the two requests asks the shell to poll again.
pub(super) fn wallpaper_data(home: &Path, uid: u32, revision: &str) -> Result<Value, String> {
    if !wallpaper::valid_revision(revision) {
        return Err("Wallpaper revision must be 32 lowercase hexadecimal characters".into());
    }
    let mut file = person_file(home, uid, wallpaper::FILE_NAME)?.ok_or("No custom wallpaper is saved")?;
    let (info, header) = wallpaper_header(&mut file)?;
    if info.revision != revision {
        return Err("Wallpaper changed; read its revision again".into());
    }
    let mut bytes = header.to_vec();
    file.take((wallpaper::MAX_FILE_BYTES - wallpaper::HEADER_LEN) as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    // Also checks the actual payload length if the file changed during reading.
    wallpaper::decode(&bytes)?;
    Ok(json!({
        "ok": true,
        "wallpaper": info,
        "data": base64::engine::general_purpose::STANDARD.encode(bytes),
    }))
}

fn theme_store(person: &Account) -> crowbar_theme::ThemeStore {
    crowbar_theme::ThemeStore::new(
        person.dir.join(".config/crowbaros"),
        PathBuf::from("/usr/share/crowbaros/themes"),
    )
}

/// Lists the person's active theme and theme catalog with filesystem paths stripped
/// (ADR 0038).
pub(super) fn list_themes(person: &Account) -> Value {
    let store = theme_store(person);
    let mut active = store.load_active();
    active.background_path = None;
    let themes: Vec<_> = store
        .list_themes()
        .into_iter()
        .take(128)
        .map(|mut theme| {
            theme.root_dir = None;
            theme
        })
        .collect();
    json!({"ok": true, "active": active, "themes": themes})
}

/// Applies a theme by validated slug and optional validated background filename
/// (ADR 0038).
pub(super) fn apply_theme(person: &Account, id: &str, background: Option<&str>) -> Result<Value, String> {
    crowbar_theme::validate_slug(id)?;
    if let Some(bg) = background {
        crowbar_theme::validate_filename(bg)?;
    }
    crowbar_theme::images::apply(&theme_store(person), id, background)?;
    Ok(json!({"ok": true}))
}

/// Cycles the active theme's background image.
pub(super) fn cycle_background(person: &Account) -> Result<Value, String> {
    crowbar_theme::images::cycle(&theme_store(person))?;
    Ok(json!({"ok": true}))
}
