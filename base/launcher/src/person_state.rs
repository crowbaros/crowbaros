//! Person-owned state served to the shell: fixed preference files, bounded
//! wallpaper transfer, and theme catalog operations.

use crate::sys::Account;
use base64::Engine;
use crowbar_actions::appearance::AppearancePaths;
use crowbar_fs::{
    PERSON_CONFIG_DIR, ReadError, open_dir_beneath_nofollow, open_regular_beneath_nofollow, person_config_dir,
};
use crowbar_protocol::launcher::{MAX_DOCK_PINS, OriginalArtwork, Reply, Themes, WallpaperData, is_dock_pin_id};
use crowbar_protocol::lever::DrawerPlace;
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
    preferences(home, uid, crowbar_theme::store::APPEARANCE_FILE_NAME)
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
    save(
        person,
        DrawerPlace::FILE_NAME,
        &json!({"fraction": place.fraction, "popped": place.popped}),
    )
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
fn save(person: &Account, filename: &str, body: &Value) -> Result<Value, String> {
    std::fs::create_dir_all(person_config_dir(&person.dir)).map_err(|e| e.to_string())?;
    let folder = open_dir_beneath_nofollow(&person.dir, Path::new(PERSON_CONFIG_DIR)).map_err(|e| e.to_string())?;
    let path = PathBuf::from(format!("/proc/self/fd/{}/{filename}", folder.as_raw_fd()));
    let options = crowbar_fs::WriteOptions {
        refuse_symlink_ancestors: false,
        ..crowbar_fs::WriteOptions::private()
    };
    crowbar_fs::write_atomic(&path, body.to_string().as_bytes(), options).map_err(|e| e.to_string())?;
    Ok(crate::done())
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
    wallpaper_data_in(home, uid, revision, Path::new(crowbar_theme::store::SYSTEM_THEMES_DIR))
}

fn wallpaper_data_in(home: &Path, uid: u32, revision: &str, system: &Path) -> Result<Value, String> {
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
    let (_, rgba) = wallpaper::decode(&bytes)?;
    let original = if info.origin == wallpaper::Origin::Bundled {
        let store = crowbar_theme::ThemeStore::new(person_config_dir(home), system.to_owned());
        let active = store.load_active();
        store.original_family(&active, &info, rgba).and_then(|family| {
            Some(OriginalArtwork {
                family,
                file: active.background?,
                theme_id: active.theme_id,
            })
        })
    } else {
        None
    };
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(Reply::Accepted(WallpaperData {
        original,
        ..WallpaperData::of(info, data)
    })
    .to_value())
}

fn appearance_paths(person: &Account) -> AppearancePaths {
    AppearancePaths::in_dir(
        person_config_dir(&person.dir),
        PathBuf::from(crowbar_theme::store::SYSTEM_THEMES_DIR),
    )
}

/// Lists the person's active theme and theme catalog with filesystem paths stripped.
pub(super) fn list_themes(person: &Account) -> Value {
    let store = appearance_paths(person).theme_store();
    list_themes_in(&store)
}

fn list_themes_in(store: &crowbar_theme::ThemeStore) -> Value {
    let mut active = store.load_active();
    active.background_path = None;
    let catalog = store.list_themes();
    let selected = catalog.iter().find(|theme| theme.id == active.theme_id);
    let shipped_backgrounds = selected.map_or_else(Vec::new, |theme| store.shipped_backgrounds(theme));
    let original_family = selected
        .and_then(|theme| store.collection_family(theme, active.background.as_deref()?))
        .map(str::to_owned);
    let themes: Vec<_> = catalog
        .into_iter()
        .take(128)
        .map(|mut theme| {
            theme.root_dir = None;
            theme
        })
        .collect();
    Reply::Accepted(Themes {
        active,
        themes,
        shipped_backgrounds,
        original_family,
    })
    .to_value()
}

/// Applies a theme the shell names, through the appearance
/// actions' library. The shell's `id` must be a theme ID and its
/// `background` a plain file name: either in another form is refused here,
/// the ID first, before the library reads anything.
pub(super) fn apply_theme(person: &Account, id: &str, background: Option<&str>) -> Result<Value, String> {
    crowbar_theme::validate_slug(id)?;
    if let Some(background) = background {
        crowbar_theme::validate_filename(background)?;
    }
    crowbar_actions::appearance::apply_theme(&appearance_paths(person), id, background).map_err(|e| e.to_string())?;
    Ok(crate::done())
}

pub(super) fn cycle_background(person: &Account) -> Result<Value, String> {
    crowbar_actions::appearance::cycle_background(&appearance_paths(person)).map_err(|e| e.to_string())?;
    Ok(crate::done())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    struct Home {
        dir: TempDir,
    }

    impl Home {
        fn new() -> Self {
            let dir = TempDir::new().unwrap();
            std::fs::create_dir_all(dir.path().join(".config/crowbaros")).unwrap();
            Self { dir }
        }

        fn path(&self) -> &Path {
            self.dir.path()
        }

        fn folder(&self) -> PathBuf {
            self.dir.path().join(".config/crowbaros")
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
    fn only_the_installed_original_matching_the_published_pixels_gets_a_render_hint() {
        use crowbar_actions::appearance::apply_theme;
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
        let active = apply_theme(&paths, "ember-daylight", None).unwrap();
        let uid = crate::sys::uid();
        let revision = active.background_revision.unwrap();
        let original =
            |revision: &str| wallpaper_data_in(home.path(), uid, revision, &system).unwrap()["original"].clone();
        assert_eq!(
            original(&revision),
            json!({"family":"ember", "file":"ash-isle.webp", "theme_id":"ember-daylight"})
        );
        let path = paths.custom_wallpaper_path();
        let mut bytes = fs::read(&path).unwrap();
        let change = |data| {
            fs::write(&path, data).unwrap();
            assert!(original(&wallpaper_info(home.path(), uid).unwrap().unwrap().revision).is_null());
        };
        for origin in [wallpaper::Origin::Personal, wallpaper::Origin::Ambiguous] {
            let mut copy = bytes.clone();
            copy[..8].copy_from_slice(&origin.encode(1, 1, [1; 16], &[0; 4]).unwrap()[..8]);
            change(copy);
        }
        for index in [wallpaper::HEADER_LEN - 1, wallpaper::HEADER_LEN] {
            bytes[index] ^= 1;
            change(bytes.clone());
            bytes[index] ^= 1;
        }
        fs::write(&path, bytes).unwrap();
        let store = paths.theme_store();
        let theme = store.get_theme("ember-daylight").unwrap();
        assert_eq!(list_themes_in(&store)["original_family"], "ember");
        for root in [store.user_themes_dir(), system.clone()] {
            let folder = root.join("ember-daylight");
            fs::create_dir_all(folder.join("backgrounds")).unwrap();
            fs::copy(&art, folder.join("backgrounds/ash-isle.webp")).unwrap();
            fs::write(folder.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();
            assert!(original(&revision).is_null());
            assert!(list_themes_in(&store)["original_family"].is_null());
            fs::remove_dir_all(folder).unwrap();
            assert_eq!(list_themes_in(&store)["original_family"], "ember");
        }
        fs::remove_file(art).unwrap();
        assert!(original(&revision).is_null());
        assert!(list_themes_in(&store)["original_family"].is_null());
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
        let mut reply = wallpaper_data(home.path(), crate::sys::uid(), &"00".repeat(16)).unwrap();
        reply["original"] = json!(OriginalArtwork {
            family: "f".repeat(64),
            theme_id: "t".repeat(64),
            file: "a".repeat(255),
        });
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

    fn catalog(home: &Home) -> crowbar_theme::ThemeStore {
        crowbar_theme::ThemeStore::new(home.folder(), PathBuf::from(crowbar_theme::store::SYSTEM_THEMES_DIR))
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
        let store = catalog(home);
        store
            .save_custom_theme("Fixture", colors.clone(), dark, &backgrounds)
            .unwrap();
        store.save_custom_theme("Plain", colors.clone(), dark, &[]).unwrap();
        store.save_custom_theme("Gone", colors, dark, &[]).unwrap();
    }

    fn files(home: &Home) -> std::collections::BTreeMap<String, Vec<u8>> {
        fn walk(folder: &Path, home: &Path, files: &mut std::collections::BTreeMap<String, Vec<u8>>) {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, home, files);
                    continue;
                }
                let name = path.strip_prefix(home).unwrap().to_str().unwrap().to_owned();
                let bytes = std::fs::read(&path).unwrap();
                let bytes = if path.file_name().unwrap() == wallpaper::FILE_NAME {
                    let (info, pixels) = wallpaper::decode(&bytes).unwrap();
                    format!("{}x{} {pixels:?}", info.width, info.height).into_bytes()
                } else {
                    match String::from_utf8(bytes) {
                        Ok(text) => {
                            let text = text.replace(&format!("{}/", home.display()), "HOME/");
                            crowbar_theme::saved_appearance_fixtures::normalize_revision(&person_config_dir(home), text)
                                .unwrap()
                                .into_bytes()
                        }
                        Err(binary) => binary.into_bytes(),
                    }
                };
                files.insert(name, bytes);
            }
        }
        let mut found = std::collections::BTreeMap::new();
        walk(home.path(), home.path(), &mut found);
        found
    }

    fn holds(home: &Home, id: &str, background: Option<&str>) {
        std::fs::write(home.folder().join("appearance.lock"), []).unwrap();
        catalog(home)
            .apply_with_wallpaper(id, background, None, background.map(|_| "00".repeat(16)))
            .unwrap();
        let file = home.folder().join(wallpaper::FILE_NAME);
        if let Some(background) = background {
            let (_, color) = BACKGROUNDS.into_iter().find(|(name, _)| *name == background).unwrap();
            std::fs::write(
                file,
                wallpaper::Origin::Bundled
                    .encode(4, 3, [0; 16], &color.repeat(12))
                    .unwrap(),
            )
            .unwrap();
        } else {
            let _ = std::fs::remove_file(file);
        }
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
                holds(&expected, theme_after, background_after);
            }
            assert_eq!(
                got,
                reply.map(|()| json!({"ok": true})).map_err(str::to_owned),
                "{id:?} {background:?}"
            );
            assert_eq!(files(&asked), files(&expected), "{id:?} {background:?}");
            let active = catalog(&asked).load_active();
            assert_eq!(active.theme_id, theme_after, "{id:?} {background:?}");
            assert_eq!(active.background.as_deref(), background_after, "{id:?} {background:?}");
            assert_eq!(
                asked.folder().join(wallpaper::FILE_NAME).exists(),
                background_after.is_some()
            );
            assert!(asked.folder().join("appearance.lock").is_file());
        }
    }

    #[test]
    fn a_theme_request_the_launcher_refuses_gets_these_replies_and_changes_nothing() {
        let images = TempDir::new().unwrap();
        let home = Home::new();
        save_themes(&home, images.path());
        let person = person(&home);
        let before = files(&home);
        for (id, background, reply) in [
            (
                "../escape",
                None,
                "Invalid theme id '../escape': only lowercase ASCII letters, digits, and '-' are allowed.",
            ),
            ("", None, "Invalid theme id '': must be 1..=64 lowercase characters."),
            ("-a", None, "Invalid theme id '-a': must not start or end with '-'."),
            (
                "../escape",
                Some("../escape.png"),
                "Invalid theme id '../escape': only lowercase ASCII letters, digits, and '-' are allowed.",
            ),
            (
                "fixture",
                Some("../escape.png"),
                "Invalid filename '../escape.png': path traversal or separator characters are forbidden.",
            ),
            ("fixture", Some(""), "Invalid filename '': must be 1..=255 bytes."),
            ("missing", None, "Theme not found."),
            (
                "missing",
                Some("../escape.png"),
                "Invalid filename '../escape.png': path traversal or separator characters are forbidden.",
            ),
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

        assert_eq!(apply_theme(&person, "plain", None), Ok(json!({"ok": true})));
        let plain = files(&home);
        assert_eq!(
            cycle_background(&person),
            Err("This theme has no backgrounds.".to_string())
        );
        assert_eq!(files(&home), plain);

        assert_eq!(apply_theme(&person, "gone", None), Ok(json!({"ok": true})));
        std::fs::remove_dir_all(home.folder().join("themes/gone")).unwrap();
        let gone = files(&home);
        assert_eq!(cycle_background(&person), Err("Active theme is missing.".to_string()));
        assert_eq!(files(&home), gone);
    }
}
