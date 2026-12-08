//! Person-owned state served to the shell: fixed preference files, bounded
//! wallpaper transfer, and ADR 0038 theme catalog operations.

use crate::sys::Account;
use base64::Engine;
use crowbar_fs::{ReadError, open_dir_beneath_nofollow, open_regular_beneath_nofollow};
use crowbar_ipc::protocol::DrawerPlace;
use crowbar_theme::wallpaper;
use serde_json::{Value, json};
use std::fs::File;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const MAX_PREFERENCES: usize = 64 << 10;

/// The person's saved appearance, ~/.config/crowbaros/appearance.json, or
/// None when there is none. No symbolic link is followed on the way, and the
/// file must be a regular one, the person's alone, of at most 64 KiB.
pub(super) fn appearance(home: &Path, uid: u32) -> Result<Option<Value>, String> {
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

/// Where the person left the Agent's surface, for the shell: the drawer's
/// width as a part of its display's, and whether the surface is a window.
/// None when none is saved.
pub(super) fn drawer_place(home: &Path, uid: u32) -> Result<Option<Value>, String> {
    preferences(home, uid, DrawerPlace::FILE_NAME)
}

/// Saves where the person left the Agent's surface, in the person's own
/// folder under a fixed name. The shell says only a width, as a part of the
/// display's from 0.05 to 1 or none, and whether the surface is a window:
/// nothing it says names a file. No symbolic link is followed on the way.
pub(super) fn save_drawer_place(person: &Account, fraction: Option<f64>, popped: bool) -> Result<Value, String> {
    let place = DrawerPlace { fraction, popped };
    if place.validate().is_err() {
        return Err("The width must be a part of the display's from 0.05 to 1".into());
    }
    save(
        person,
        DrawerPlace::FILE_NAME,
        &json!({"fraction": place.fraction, "popped": place.popped}),
    )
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
fn is_desktop_id(id: &str) -> bool {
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
    let folder = open_dir_beneath_nofollow(&person.dir, Path::new(".config/crowbaros")).map_err(|e| e.to_string())?;
    let path = PathBuf::from(format!("/proc/self/fd/{}/{filename}", folder.as_raw_fd()));
    let options = crowbar_fs::WriteOptions {
        refuse_symlink_ancestors: false,
        ..crowbar_fs::WriteOptions::private()
    };
    crowbar_fs::write_atomic(&path, body.to_string().as_bytes(), options).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true}))
}

/// Opens a fixed file through directory descriptors, following no symlinks.
/// A request never chooses this filename. O_NONBLOCK lets us reject a FIFO
/// without waiting for its writer.
fn person_file(home: &Path, uid: u32, filename: &str) -> Result<Option<File>, String> {
    let relative = Path::new(".config/crowbaros").join(filename);
    let (file, info) = match open_regular_beneath_nofollow(home, &relative, None) {
        Ok(found) => found,
        Err(ReadError::NotFound(_)) => return Ok(None),
        Err(err) => return Err(err.to_string()),
    };
    if info.uid() != uid || info.nlink() != 1 {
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

pub(super) fn cycle_background(person: &Account) -> Result<Value, String> {
    crowbar_theme::images::cycle(&theme_store(person))?;
    Ok(json!({"ok": true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::tests::TempDir;

    struct Home {
        dir: TempDir,
    }

    impl Home {
        fn new() -> Self {
            let dir = TempDir::new();
            std::fs::create_dir_all(dir.0.join(".config/crowbaros")).unwrap();
            Self { dir }
        }

        fn path(&self) -> &Path {
            &self.dir.0
        }

        fn folder(&self) -> PathBuf {
            self.dir.0.join(".config/crowbaros")
        }

        fn read(&self, uid: u32) -> Result<Option<Value>, String> {
            appearance(self.path(), uid)
        }
    }

    fn save_wallpaper(home: &Home, revision: [u8; 16]) -> Vec<u8> {
        let bytes = wallpaper::encode(2, 1, revision, &[255, 0, 0, 255, 0, 255, 0, 128]).unwrap();
        std::fs::write(home.folder().join(wallpaper::FILE_NAME), &bytes).unwrap();
        bytes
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
        assert_eq!(home.read(crate::sys::uid()), Ok(None));
        std::fs::write(home.folder().join("appearance.json"), r#"{"theme":"light"}"#).unwrap();
        assert_eq!(home.read(crate::sys::uid()), Ok(Some(json!({"theme": "light"}))));
    }

    #[test]
    fn a_replaced_or_removed_wallpaper_is_not_returned_under_an_old_revision() {
        let home = Home::new();
        let original = save_wallpaper(&home, [0xab; 16]);
        let (old, _) = wallpaper::decode(&original).unwrap();
        save_wallpaper(&home, [0xcd; 16]);
        assert!(wallpaper_data(home.path(), crate::sys::uid(), &old.revision).is_err());
        std::fs::remove_file(home.folder().join(wallpaper::FILE_NAME)).unwrap();
        assert!(wallpaper_data(home.path(), crate::sys::uid(), &old.revision).is_err());
    }

    #[test]
    fn wallpaper_rejects_symlinks_in_the_file_and_both_config_directories() {
        let home = Home::new();
        let file = home.folder().join(wallpaper::FILE_NAME);
        let outside = home.path().join("unrelated.rgba");
        std::fs::write(&outside, wallpaper::encode(1, 1, [0; 16], &[0; 4]).unwrap()).unwrap();
        std::os::unix::fs::symlink(&outside, &file).unwrap();
        assert!(wallpaper_info(home.path(), crate::sys::uid()).is_err());
        assert!(wallpaper_data(home.path(), crate::sys::uid(), &"00".repeat(16)).is_err());
        std::fs::remove_file(&file).unwrap();
        for directory in [home.folder(), home.path().join(".config")] {
            let moved = home.path().join("moved");
            std::fs::rename(&directory, &moved).unwrap();
            std::os::unix::fs::symlink(&moved, &directory).unwrap();
            assert!(wallpaper_info(home.path(), crate::sys::uid()).is_err());
            std::fs::remove_file(&directory).unwrap();
            std::fs::rename(&moved, &directory).unwrap();
        }
    }

    #[test]
    fn wallpaper_rejects_special_files_wrong_owners_and_hard_links() {
        let home = Home::new();
        let file = home.folder().join(wallpaper::FILE_NAME);
        crate::sys::tests::mkfifo(&file);
        assert!(wallpaper_info(home.path(), crate::sys::uid()).is_err());
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(wallpaper_info(home.path(), crate::sys::uid()).is_err());
        std::fs::remove_dir(&file).unwrap();
        save_wallpaper(&home, [0; 16]);
        assert!(wallpaper_info(home.path(), crate::sys::uid() + 1).is_err());
        std::fs::hard_link(&file, home.path().join("second.rgba")).unwrap();
        assert!(wallpaper_info(home.path(), crate::sys::uid()).is_err());
    }

    #[test]
    fn wallpaper_rejects_malformed_and_oversized_files_before_returning_pixels() {
        let home = Home::new();
        let file = home.folder().join(wallpaper::FILE_NAME);
        let bytes = save_wallpaper(&home, [0; 16]);
        for bad in [
            bytes[..31].to_vec(),
            bytes[..bytes.len() - 1].to_vec(),
            [bytes.clone(), vec![0]].concat(),
            vec![0; bytes.len()],
        ] {
            std::fs::write(&file, bad).unwrap();
            assert!(wallpaper_info(home.path(), crate::sys::uid()).is_err());
            assert!(wallpaper_data(home.path(), crate::sys::uid(), &"00".repeat(16)).is_err());
        }
        File::create(&file)
            .unwrap()
            .set_len(wallpaper::MAX_FILE_BYTES as u64 + 1)
            .unwrap();
        assert!(wallpaper_info(home.path(), crate::sys::uid()).is_err());
        assert!(wallpaper_data(home.path(), crate::sys::uid(), &"00".repeat(16)).is_err());
    }

    #[test]
    fn the_largest_wallpaper_fits_the_separate_data_reply_bound() {
        let home = Home::new();
        let bytes = wallpaper::encode(2048, 2048, [0; 16], &vec![0; wallpaper::MAX_PIXELS as usize * 4]).unwrap();
        std::fs::write(home.folder().join(wallpaper::FILE_NAME), bytes).unwrap();
        let reply = wallpaper_data(home.path(), crate::sys::uid(), &"00".repeat(16)).unwrap();
        assert_eq!(reply["data"].as_str().unwrap().len(), wallpaper::MAX_BASE64_BYTES);
        assert!(reply.to_string().len() + 1 < wallpaper::MAX_DATA_REPLY_BYTES);
    }

    #[test]
    fn a_file_symlink_cannot_make_the_launcher_read_another_file() {
        let home = Home::new();
        let secret = home.path().join("unrelated.json");
        std::fs::write(&secret, r#"{"secret":"must not escape"}"#).unwrap();
        std::os::unix::fs::symlink(&secret, home.folder().join("appearance.json")).unwrap();
        assert!(home.read(crate::sys::uid()).is_err());
    }

    #[test]
    fn a_directory_symlink_cannot_escape_the_preferences_directory() {
        let home = Home::new();
        std::fs::remove_dir(home.folder()).unwrap();
        let outside = home.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("appearance.json"), "{}").unwrap();
        std::os::unix::fs::symlink(&outside, home.folder()).unwrap();
        assert!(home.read(crate::sys::uid()).is_err());
    }

    #[test]
    fn a_fifo_or_an_oversized_file_is_refused_without_blocking() {
        let home = Home::new();
        let file = home.folder().join("appearance.json");
        crate::sys::tests::mkfifo(&file);
        assert!(home.read(crate::sys::uid()).is_err());
        std::fs::remove_file(&file).unwrap();
        std::fs::write(&file, " ".repeat(65537)).unwrap();
        assert!(home.read(crate::sys::uid()).is_err());
    }

    #[test]
    fn preferences_cannot_be_a_different_owners_file_or_a_hard_link() {
        let home = Home::new();
        let file = home.folder().join("appearance.json");
        std::fs::write(&file, "{}").unwrap();
        assert!(home.read(crate::sys::uid() + 1).is_err());
        std::fs::hard_link(&file, home.path().join("second-link.json")).unwrap();
        assert!(home.read(crate::sys::uid()).is_err());
    }
}
