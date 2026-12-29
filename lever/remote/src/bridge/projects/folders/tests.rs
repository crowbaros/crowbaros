// SPDX-License-Identifier: MIT

use super::*;
use proptest::prelude::*;
use std::os::unix::fs::symlink;
use tempfile::TempDir;

const NAMES: [&str; 6] = ["books", "art", ".private", "out", "in", "up"];

fn home() -> (TempDir, PathBuf) {
    let dir = TempDir::new().unwrap();
    let home = dir.path().join("home");
    for path in [
        "home/books/art/in",
        "home/art/books",
        "home/.private/books/art",
        "other/books/art",
    ] {
        fs::create_dir_all(dir.path().join(path)).unwrap();
    }
    symlink("../other", home.join("out")).unwrap();
    symlink(dir.path().join("other/books"), home.join("books/out")).unwrap();
    symlink("../.private/books", home.join("art/in")).unwrap();
    symlink("books/art", home.join("in")).unwrap();
    symlink("..", home.join("up")).unwrap();
    symlink("..", home.join("books/up")).unwrap();
    fs::write(home.join("books/file"), "").unwrap();
    (dir, home)
}

fn part() -> impl Strategy<Value = String> {
    prop_oneof![
        12 => prop::sample::select(NAMES.to_vec()).prop_map(str::to_owned),
        1 => prop::sample::select(vec!["", ".", "..", "~", "file", "a\nb", "\\", "missing"]).prop_map(str::to_owned),
    ]
}

proptest! {
    #[test]
    fn a_path_is_accepted_exactly_when_it_stays_in_plain_sight_in_the_home(
        parts in prop::collection::vec(part(), 0..6), absolute in prop::bool::weighted(0.1)
    ) {
        let (_dir, home) = home();
        let path = format!("{}{}", if absolute { "/" } else { "" }, parts.join("/"));
        let named = path.is_empty() || !absolute && parts.iter().all(|part| {
            !part.is_empty() && !part.starts_with('.') && !part.contains(['\n', '\\'])
        });
        let real = home.join(&path).canonicalize().ok().filter(|real| real.is_dir());
        let root = home.canonicalize().unwrap();
        let safe = real.filter(|real| {
            real.strip_prefix(&root).is_ok_and(|rest| rest.iter().all(|part| !part.to_str().unwrap().starts_with('.')))
        });
        let found = find(&home, &path);
        prop_assert_eq!(found.is_some(), named && safe.is_some(), "{}", path);
        if let (Some(found), Some(safe)) = (found, safe) {
            prop_assert_eq!(&found.path, &safe);
            prop_assert_eq!(found.identity(), DirectoryIdentity::at(&safe).ok());
            prop_assert_eq!(root.join(found.shown), safe);
        }
    }

    #[test]
    fn a_new_folder_is_always_a_plain_child_of_a_folder_in_the_home(parent in part(), name in "[a-z./\\\\ \n~]{0,6}") {
        let (_dir, home) = home();
        if let Ok(Local::OpenProject { path, create, .. }) = creating(&home, &parent, &name) {
            let path = Path::new(&path);
            prop_assert!(create);
            prop_assert_eq!(path.file_name().unwrap().to_str(), Some(name.as_str()));
            prop_assert!(!name.starts_with('.'));
            prop_assert_eq!(path.parent().unwrap(), find(&home, &parent).unwrap().path);
        }
    }
}

#[test]
fn a_folder_swapped_after_it_was_found_no_longer_has_the_identity_lever_checks() {
    let (_dir, home) = home();
    let Ok(Local::OpenProject {
        path,
        expected_identity,
        ..
    }) = opening(&home, "books", None)
    else {
        panic!("expected a folder to open")
    };
    fs::rename(home.join("books"), home.join("moved")).unwrap();
    fs::create_dir(home.join("books")).unwrap();
    assert_ne!(expected_identity, DirectoryIdentity::at(Path::new(&path)).ok());
}

#[test]
fn a_thread_becomes_a_project_only_where_a_new_project_could_be_made() {
    let (dir, home) = home();
    let place = |home: &Path| match making(home, "t".into(), "garden".into()) {
        Ok(Local::MakeProject { place, .. }) => Ok(place),
        Ok(_) => panic!("expected a project"),
        Err(message) => Err(message),
    };
    assert_eq!(place(&home), Ok(None));
    let link = projects_dir(&home);
    for (target, allowed) in [
        ("books", true),
        ("../other", false),
        (".private", false),
        ("missing", false),
    ] {
        symlink(target, &link).unwrap();
        let expected = home
            .join(target)
            .canonicalize()
            .map(|path| path.to_str().unwrap().to_owned());
        assert_eq!(
            place(&home),
            if allowed { Ok(expected.ok()) } else { Err(UNAVAILABLE) },
            "{target}"
        );
        fs::remove_file(&link).unwrap();
    }
    drop(dir);
}
