// SPDX-License-Identifier: MIT

use std::{fs::Metadata, os::unix::fs::MetadataExt, path::Path, time::SystemTime};

pub(crate) const THEME_STUDIO: &str = "com.crowbaros.ThemeStudio.desktop";
const THEME_STUDIO_PICTURES: [&str; 8] = ["png", "jpg", "jpeg", "webp", "bmp", "gif", "tif", "tiff"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fingerprint {
    device: u64,
    inode: u64,
    size: u64,
    modified: Option<SystemTime>,
    changed: (i64, i64),
}

impl Fingerprint {
    pub(crate) fn of(metadata: &Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            size: metadata.len(),
            modified: metadata.modified().ok(),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }

    pub(crate) fn read(path: &Path) -> Option<Self> {
        std::fs::symlink_metadata(path)
            .ok()
            .filter(Metadata::is_file)
            .map(|metadata| Self::of(&metadata))
    }
}

pub(crate) fn accepts_original(path: &Path, picture: &crate::LoadedImage) -> bool {
    theme_studio_accepts(path)
        && picture
            .native_format
            .is_some_and(|format| image::ImageFormat::from_path(path).ok() == Some(format))
}

fn theme_studio_accepts(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| THEME_STUDIO_PICTURES.contains(&ext.to_ascii_lowercase().as_str()))
}

pub(crate) fn theme_studio_args(
    path: &Path,
    opened: Option<Fingerprint>,
) -> Result<crowbar_actions::apps::AppsStartArgs, String> {
    if !theme_studio_accepts(path) {
        return Err("Theme Studio opens PNG, JPEG, WebP, BMP, GIF and TIFF pictures.".into());
    }
    let changed = "The picture changed on disk. Open it again before creating a theme.";
    if opened.is_none() || Fingerprint::read(path) != opened {
        return Err(changed.into());
    }
    let file = path
        .to_str()
        .ok_or("Open this picture with the picker in Theme Studio.")?;
    Ok(crowbar_actions::apps::AppsStartArgs {
        id: THEME_STUDIO.into(),
        files: vec![file.to_owned()],
        link: None,
        start_for: None,
    })
}

pub(crate) fn open_saved_picture(saved: &crowbar_fs::FileTarget) -> Result<(), String> {
    let path = saved.path();
    let opened = Fingerprint::read(path);
    saved.verify().map_err(|error| error.to_string())?;
    open_in_theme_studio(path, opened)
}

pub(crate) fn open_in_theme_studio(path: &Path, opened: Option<Fingerprint>) -> Result<(), String> {
    let args = theme_studio_args(path, opened)?;
    crowbar_actions::apps::start(&args)
        .map(|_| ())
        .map_err(|error| error.message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn theme_studio_receives_the_unchanged_picture_that_was_opened() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Caldera.PNG");
        std::fs::write(&path, b"first").unwrap();
        let opened = Fingerprint::read(&path);
        let args = theme_studio_args(&path, opened).unwrap();
        assert_eq!(args.id, THEME_STUDIO);
        assert_eq!(args.files, vec![path.to_str().unwrap().to_owned()]);
        assert!(args.link.is_none() && args.start_for.is_none());

        std::fs::write(&path, b"second, longer").unwrap();
        assert!(theme_studio_args(&path, opened).unwrap_err().contains("changed"));
        assert!(theme_studio_args(&path, None).is_err());
        std::fs::remove_file(&path).unwrap();
        assert!(theme_studio_args(&path, opened).is_err());
    }

    #[test]
    fn only_artwork_formats_and_displayable_paths_go_to_theme_studio() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "vector.svg",
            "photo.heic",
            "photo.avif",
            "photo.jxl",
            "notes.pdf",
            "noext",
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, b"x").unwrap();
            assert!(theme_studio_args(&path, Fingerprint::read(&path)).is_err(), "{name}");
        }
        for name in [
            "a.png", "b.JPG", "c.jpeg", "d.webp", "e.bmp", "f.gif", "g.tif", "h.TIFF",
        ] {
            assert!(theme_studio_accepts(Path::new(name)), "{name}");
        }
        let raw = dir.path().join(std::ffi::OsStr::from_bytes(b"caf\xe9.png"));
        std::fs::write(&raw, b"x").unwrap();
        assert!(
            theme_studio_args(&raw, Fingerprint::read(&raw))
                .unwrap_err()
                .contains("picker")
        );
    }

    #[test]
    fn a_link_or_folder_is_not_a_fingerprinted_picture() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("real.png");
        std::fs::write(&target, b"x").unwrap();
        let link = dir.path().join("link.png");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(Fingerprint::read(&link).is_none());
        std::fs::create_dir(dir.path().join("folder.png")).unwrap();
        assert!(Fingerprint::read(&dir.path().join("folder.png")).is_none());
    }
}
