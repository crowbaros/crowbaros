use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::beneath;
use crate::leftovers::{resolved, resolved_above};
use crate::store::Home;

pub(crate) fn check(home: &Home, paths: &[String], trash: &Path) -> Result<(), String> {
    for path in paths {
        folder_of(home, path)?;
    }
    let (Some(data), Some(name)) = (trash.parent(), trash.file_name()) else {
        return Err(format!("{} is not a place for the Trash.", trash.display()));
    };
    let data = resolved(data);
    let real = data.join(name);
    let cannot = |why: String| format!("The Trash cannot be used: {why}");
    for folder in [&data, &real, &real.join("files"), &real.join("info")] {
        crowbar_fs::refuse_symlink_ancestors(folder).map_err(|e| cannot(e.to_string()))?;
        match std::fs::symlink_metadata(folder) {
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Ok(there) if there.is_dir() => {}
            _ => return Err(cannot(format!("{} is not a folder.", folder.display()))),
        }
    }
    for path in paths {
        let kept = resolved_above(&home.root().join(path));
        if real.starts_with(&kept) {
            return Err(cannot(format!("~/{path} holds the Trash.")));
        }
        if kept.starts_with(&real) {
            return Err(cannot(format!("~/{path} is in the Trash.")));
        }
    }
    Ok(())
}

fn folder_of<'p>(home: &Home, path: &'p str) -> Result<Option<(beneath::Dir, &'p std::ffi::OsStr)>, String> {
    let (folder, name) = home.in_home(path)?;
    let there = beneath::dir(home.root(), folder, false)?;
    Ok(there.filter(|dir| dir.kind(name).is_some()).map(|dir| (dir, name)))
}

pub(crate) fn move_all(home: &Home, paths: &[String], trash: &Path) -> Result<Vec<PathBuf>, String> {
    let mut moved: Vec<PathBuf> = Vec::new();
    let mut from = Vec::new();
    for path in paths {
        let gone = folder_of(home, path).and_then(|there| {
            there
                .map(|(dir, name)| crowbar_fs::move_to_trash_in(&dir.through(name), trash))
                .transpose()
        });
        match gone {
            Ok(None) => {}
            Ok(Some(to)) => {
                moved.push(to);
                from.push(home.root().join(path));
            }
            Err(why) => return Err(put_back(&moved, trash, why)),
        }
    }
    Ok(from)
}

fn put_back(moved: &[PathBuf], trash: &Path, why: String) -> String {
    let stuck: Vec<String> = moved
        .iter()
        .rev()
        .filter_map(|file| crowbar_fs::restore_from_trash_in(file, trash).err())
        .collect();
    if stuck.is_empty() {
        why
    } else {
        format!(
            "{why} Some of it is in the Trash and could not be put back: {}",
            stuck.join(" ")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::collections::BTreeMap;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    const PLACES: [&str; 6] = [
        ".one/kept",
        ".one/other",
        ".two",
        ".three/deep/kept",
        ".three/deep/work",
        ".four/kept",
    ];

    #[derive(Clone, Copy, Debug)]
    enum There {
        Nothing,
        File,
        Folder,
        LinkOut,
        BehindALink,
        InAFolderThatIsNotToBeChanged,
    }

    fn there() -> impl Strategy<Value = There> {
        prop_oneof![
            2 => Just(There::Nothing),
            3 => Just(There::File),
            3 => Just(There::Folder),
            2 => Just(There::LinkOut),
            1 => Just(There::BehindALink),
            1 => Just(There::InAFolderThatIsNotToBeChanged),
        ]
    }

    fn put(home: &Path, outside: &Path, path: &str, there: There) {
        let at = home.join(path);
        let above = at.parent().unwrap();
        let elsewhere = outside.join(path.replace('/', "-"));
        if matches!(there, There::BehindALink) && above != home && !above.exists() {
            fs::create_dir_all(&elsewhere).unwrap();
            fs::create_dir_all(above.parent().unwrap()).unwrap();
            symlink(&elsewhere, above).unwrap();
        }
        fs::create_dir_all(above).unwrap();
        match there {
            There::Nothing => {}
            There::File | There::BehindALink => fs::write(&at, path).unwrap(),
            There::Folder => {
                fs::create_dir(&at).unwrap();
                fs::write(at.join("inside"), path).unwrap();
            }
            There::LinkOut => {
                fs::write(&elsewhere, path).unwrap();
                symlink(&elsewhere, &at).unwrap();
            }
            There::InAFolderThatIsNotToBeChanged => {
                fs::write(&at, path).unwrap();
                fs::set_permissions(above, fs::Permissions::from_mode(0o555)).unwrap();
            }
        }
    }

    fn all_beneath(root: &Path, but: &Path) -> BTreeMap<PathBuf, String> {
        let mut found = BTreeMap::new();
        let mut folders = vec![root.to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap().map(Result::unwrap) {
                let (path, kind) = (entry.path(), entry.file_type().unwrap());
                if path == but {
                    continue;
                }
                let holds = if kind.is_dir() {
                    folders.push(path.clone());
                    "a folder".to_string()
                } else if kind.is_symlink() {
                    format!("to {}", fs::read_link(&path).unwrap().display())
                } else {
                    fs::read_to_string(&path).unwrap()
                };
                found.insert(path, holds);
            }
        }
        found
    }

    fn is_there(path: &Path) -> bool {
        fs::symlink_metadata(path).is_ok()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(192))]
        #[test]
        fn the_trash_takes_only_what_is_named_and_nothing_at_all_when_one_part_cannot_go(
            tree in prop::collection::vec(there(), PLACES.len()),
            named in prop::sample::subsequence(PLACES.to_vec(), 0..=PLACES.len()).prop_shuffle(),
        ) {
            let dir = tempfile::tempdir().unwrap();
            let (at, outside) = (dir.path().join("home"), dir.path().join("outside"));
            fs::create_dir_all(at.join(".local/share")).unwrap();
            fs::create_dir(&outside).unwrap();
            let mut closed = Vec::new();
            for (path, there) in PLACES.iter().zip(tree) {
                if at.join(path).parent().is_some_and(|above| above != at && is_there(above)) {
                    continue;
                }
                let there = match there {
                    There::InAFolderThatIsNotToBeChanged if !path.contains('/') => There::File,
                    there => there,
                };
                put(&at, &outside, path, there);
                if matches!(there, There::InAFolderThatIsNotToBeChanged) {
                    closed.push(at.join(path).parent().unwrap().to_path_buf());
                }
            }
            let trash = at.join(".local/share/Trash");
            let (before, before_outside) = (all_beneath(&at, &trash), all_beneath(&outside, &trash));
            let named: Vec<String> = named.iter().map(ToString::to_string).collect();

            let moved = move_all(&Home::at(&at), &named, &trash);

            let after = all_beneath(&at, &trash);
            let outside_after = all_beneath(&outside, &trash);
            for folder in closed {
                fs::set_permissions(folder, fs::Permissions::from_mode(0o755)).unwrap();
            }
            prop_assert_eq!(outside_after, before_outside, "outside the home");
            let in_the_trash = fs::read_dir(trash.join("files")).map_or(0, Iterator::count);
            match moved {
                Err(why) => {
                    prop_assert_eq!(after, before, "{}", why);
                    prop_assert_eq!(in_the_trash, 0);
                }
                Ok(moved) => {
                    let goes = |path: &Path| named.iter().any(|name| path.starts_with(at.join(name)));
                    let stays: BTreeMap<_, _> = before.into_iter().filter(|(path, _)| !goes(path)).collect();
                    prop_assert_eq!(after, stays);
                    prop_assert_eq!(in_the_trash, moved.len());
                    prop_assert!(moved.iter().all(|path| goes(path)));
                }
            }
        }
    }
}
