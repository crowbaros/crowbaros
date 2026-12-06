//! An app's launcher entry and icons in the person's home, where the
//! shell's launcher finds them: `~/.local/share/applications/<app>.desktop`,
//! and `~/.local/share/icons/hicolor/<size>/apps/<app>.<png|svg>`. Each file
//! is named for the app, so no two apps' files meet, and each is written
//! as the person and removed with the app. Nothing is asked of root.

use std::path::{Component, Path, PathBuf};

use crate::vendor_apps::beneath;
use crate::vendor_apps::format::appimage::Icon;
use crate::vendor_apps::store::Home;

/// The files an app's launcher needs, each by its path relative to the
/// home, with its bytes.
pub type Files = Vec<(PathBuf, Vec<u8>)>;

/// The entry and icons of `app`, at their places in the home.
pub fn files(home: &Home, app: &str, entry: String, icons: Vec<Icon>) -> Files {
    let relative = |path: PathBuf| home.relative(&path).expect("the launcher's folders are in the home");
    let mut files = vec![(
        relative(home.applications().join(format!("{app}.desktop"))),
        entry.into_bytes(),
    )];
    for icon in icons {
        let path = home
            .icons()
            .join(&icon.folder)
            .join(format!("{app}.{}", icon.extension));
        files.push((relative(path), icon.bytes));
    }
    files
}

/// Whether every file is free for the app: nothing is there, or the file
/// is one the app's record names. Anything else is the person's, or
/// another app's, and is left as it is.
/// A folder on the way that is a symbolic link is refused.
/// A file the record names counts as the app's only while it is a file: a
/// link or a folder put there since is someone's, and refuses the install
/// before anything is put in place.
pub fn check_free(home: &Home, files: &Files, ours: &[PathBuf]) -> Result<(), String> {
    for (relative, _) in files {
        let (folder, name) = split(relative);
        let there = beneath::dir(home.root(), folder, false)?.and_then(|dir| dir.kind(name));
        let shown = home.show(&home.join(relative));
        let why = match there {
            None => continue,
            Some(beneath::Kind::File) if ours.contains(relative) => continue,
            Some(beneath::Kind::File) => "is there already and is not this app's".to_string(),
            Some(kind) if ours.contains(relative) => {
                format!("is {} now, not the file this app put there", kind_name(kind))
            }
            Some(kind) => format!("is there already as {} and is not this app's", kind_name(kind)),
        };
        return Err(format!(
            "{shown} {why}, so it is left as it is, and nothing is installed"
        ));
    }
    Ok(())
}

/// What a kind of thing in a launcher file's place is called in a refusal.
fn kind_name(kind: beneath::Kind) -> &'static str {
    match kind {
        beneath::Kind::File => "a file",
        beneath::Kind::Dir => "a folder",
        beneath::Kind::Link => "a link",
        beneath::Kind::Other => "something other than a file",
    }
}

/// A launcher file's folder, from the home, and its name.
fn split(relative: &Path) -> (&Path, &std::ffi::OsStr) {
    let name = relative.file_name().expect("a launcher's file has a name");
    (relative.parent().unwrap_or(Path::new("")), name)
}

/// Writes each file, each in one step, in place of the app's own, with no
/// link followed on the way to it.
pub fn write(home: &Home, files: &Files) -> Result<(), String> {
    for (relative, bytes) in files {
        let (folder, name) = split(relative);
        let dir = beneath::dir(home.root(), folder, true)?.expect("made when missing");
        dir.write(name, bytes, 0o644)?;
    }
    Ok(())
}

/// Removes each file a record names, and returns how many there were. A
/// path outside the launcher's two folders is never touched, whatever the
/// record says, nor is a folder.
pub fn remove(home: &Home, recorded: &[PathBuf]) -> Result<usize, String> {
    let mut removed = 0;
    for relative in recorded {
        let path = home.join(relative);
        let plain = relative.components().all(|c| matches!(c, Component::Normal(_)));
        let inside = [home.applications(), home.icons()]
            .iter()
            .any(|folder| path.starts_with(folder) && path != *folder);
        if !plain || !inside {
            continue;
        }
        let (folder, name) = split(relative);
        let Some(dir) = beneath::dir(home.root(), folder, false)? else {
            continue;
        };
        // The app's file alone: a link or a folder put there since is someone's.
        if dir.kind(name) == Some(beneath::Kind::File) && dir.remove_file(name)? {
            removed += 1;
        }
    }
    Ok(removed)
}

/// The entry's path, as the person reads it, from the app's files.
pub fn shown_entry(home: &Home, files: &[PathBuf]) -> Option<String> {
    files
        .iter()
        .find(|p| p.extension().is_some_and(|e| e == "desktop"))
        .map(|p| home.show(&home.join(p)))
}

/// Whether a path, relative to the home, is one of the app's icons.
pub fn is_icon(home: &Home, relative: &Path) -> bool {
    home.join(relative).starts_with(home.icons())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vendor_apps::testdir::TestDir;
    use std::fs;

    fn icon(folder: &str) -> Icon {
        Icon {
            folder: folder.into(),
            extension: "png",
            bytes: b"png".to_vec(),
        }
    }

    #[test]
    fn the_entry_and_icons_are_named_for_the_app_where_the_launcher_reads_them() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        let files = files(
            &home,
            "t3-code",
            "[Desktop Entry]\n".into(),
            vec![icon("hicolor/64x64/apps")],
        );
        let paths: Vec<_> = files.iter().map(|(p, _)| p.clone()).collect();
        assert_eq!(
            paths,
            [
                PathBuf::from(".local/share/applications/t3-code.desktop"),
                PathBuf::from(".local/share/icons/hicolor/64x64/apps/t3-code.png")
            ]
        );
        check_free(&home, &files, &[]).unwrap();
        write(&home, &files).unwrap();
        // A PNG of a size hicolor has no folder for goes at the icons' top.
        let top = super::files(&home, "t3-code", String::new(), vec![icon("")]);
        assert_eq!(top[1].0, PathBuf::from(".local/share/icons/t3-code.png"));
        assert_eq!(
            fs::read(dir.path().join(".local/share/icons/hicolor/64x64/apps/t3-code.png")).unwrap(),
            b"png"
        );
        // Its own files are free for it again, and for no one else.
        check_free(&home, &files, &paths).unwrap();
        assert!(
            check_free(&home, &files, &[])
                .unwrap_err()
                .contains("is not this app's")
        );
        assert_eq!(remove(&home, &paths).unwrap(), 2);
        assert_eq!(remove(&home, &paths).unwrap(), 0);
    }

    #[test]
    fn an_icons_folder_that_is_a_link_to_storage_elsewhere_is_refused_on_write_and_remove() {
        let dir = TestDir::new();
        let home = Home::at(&dir.path().join("home"));
        let shared = dir.path().join("shared-icons");
        fs::create_dir_all(shared.join("hicolor/64x64/apps")).unwrap();
        fs::write(shared.join("hicolor/64x64/apps/t3-code.png"), "someone else's").unwrap();
        fs::create_dir_all(dir.path().join("home/.local/share")).unwrap();
        std::os::unix::fs::symlink(&shared, home.icons()).unwrap();
        let files = files(
            &home,
            "t3-code",
            "[Desktop Entry]\n".into(),
            vec![icon("hicolor/64x64/apps")],
        );
        let recorded: Vec<_> = files.iter().map(|(p, _)| p.clone()).collect();
        for error in [
            write(&home, &files).unwrap_err(),
            remove(&home, &recorded).unwrap_err(),
            check_free(&home, &files, &recorded).unwrap_err(),
        ] {
            assert!(error.contains("is a symbolic link"), "{error}");
        }
        assert_eq!(
            fs::read_to_string(shared.join("hicolor/64x64/apps/t3-code.png")).unwrap(),
            "someone else's"
        );
    }

    #[test]
    fn a_record_cannot_remove_anything_outside_the_launcher_s_folders() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        fs::create_dir_all(dir.path().join(".local/share/applications")).unwrap();
        fs::write(dir.path().join(".bashrc"), "mine").unwrap();
        let recorded = [
            PathBuf::from(".bashrc"),
            PathBuf::from(".local/share/applications/../../../.bashrc"),
            PathBuf::from(".local/share/applications"),
            dir.path().join(".bashrc"),
        ];
        assert_eq!(remove(&home, &recorded).unwrap(), 0);
        assert!(dir.path().join(".bashrc").exists());
        assert!(dir.path().join(".local/share/applications").is_dir());
    }
}
