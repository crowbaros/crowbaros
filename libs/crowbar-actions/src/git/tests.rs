use super::*;
use crate::ErrorKind;
use std::cell::Cell;
use std::os::unix::fs::{MetadataExt, symlink};
use tempfile::TempDir;

fn fixture(dir: &TempDir) -> GitCloneArgs {
    let source = dir.path().join("Source book");
    fs::create_dir(&source).unwrap();
    let git = |args: &[&str]| {
        assert!(
            Command::new(GIT)
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .current_dir(&source)
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    };
    git(&["init", "-q", "--template=", "-b", "main"]);
    fs::write(source.join("book.txt"), "the first page").unwrap();
    let action = source.join("setup");
    fs::write(&action, "#!/bin/sh\ntouch ran-setup\n").unwrap();
    fs::set_permissions(&action, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(source.join(".gitattributes"), "book.txt filter=book\n").unwrap();
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Books",
        "-c",
        "user.email=books@example.org",
        "commit",
        "-qm",
        "First page",
    ]);
    git(&["config", "filter.book.smudge", "./setup"]);
    git(&["config", "core.hooksPath", "."]);
    fs::copy(action, source.join("post-checkout")).unwrap();
    GitCloneArgs {
        remote: source.to_str().unwrap().into(),
        destination: dir.path().join("Read here").to_str().unwrap().into(),
    }
}

fn only_source(dir: &TempDir) {
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    assert!(dir.path().join("Source book/book.txt").exists());
}

#[test]
fn clone_checks_out_the_default_branch_without_running_its_actions() {
    let dir = tempfile::tempdir().unwrap();
    let args = fixture(&dir);
    let staged = Cell::new(None);
    let observe = || {
        if let Some(folder) = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .find(|item| item.file_name().as_encoded_bytes().starts_with(b".crowbar-clone-"))
        {
            staged.set(Some(DirectoryIdentity::from(&folder.metadata().unwrap())));
        }
        false
    };
    let result = clone_repository(&args, GitEnvironment::Caller, &observe).unwrap();
    assert_eq!(result.identity, staged.take().unwrap());
    assert!(!format!("{result:?}").contains(&result.identity.0));
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        serde_json::json!({"destination":args.destination})
    );
    let target = Path::new(&args.destination);
    assert_eq!(target.metadata().unwrap().mode() & 0o777, 0o700);
    assert_eq!(fs::read_to_string(target.join("book.txt")).unwrap(), "the first page");
    assert_eq!(
        fs::read_to_string(target.join(".git/HEAD")).unwrap().trim(),
        "ref: refs/heads/main"
    );
    assert!(target.join("setup").is_file());
    assert!(!target.join("ran-setup").exists());
    assert!(!Path::new(&args.remote).join("ran-setup").exists());
    assert_eq!(
        clone_repository(&args, GitEnvironment::Caller, &|| false)
            .unwrap_err()
            .error
            .kind,
        ErrorKind::Conflict
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn failed_clone_leaves_no_destination_or_staging_files_and_the_same_request_can_retry() {
    let dir = tempfile::tempdir().unwrap();
    let args = fixture(&dir);
    let config = Path::new(&args.remote).join(".git");
    let hidden = Path::new(&args.remote).join("hidden");
    fs::rename(&config, &hidden).unwrap();
    let error = clone_repository(&args, GitEnvironment::Caller, &|| false).unwrap_err();
    assert_eq!(error, clone_failed());
    only_source(&dir);
    fs::rename(hidden, config).unwrap();
    assert!(clone_repository(&args, GitEnvironment::Caller, &|| false).is_ok());
}

#[test]
fn cancel_before_start_or_while_git_is_running_cleans_only_the_staging_folder() {
    let dir = tempfile::tempdir().unwrap();
    let args = fixture(&dir);
    assert_eq!(
        clone_repository(&args, GitEnvironment::Caller, &|| true),
        Err(cancelled_error())
    );
    only_source(&dir);
    let polls = Cell::new(0);
    let cancel = || {
        polls.set(polls.get() + 1);
        polls.get() == 3
    };
    assert_eq!(
        clone_repository(&args, GitEnvironment::Caller, &cancel),
        Err(cancelled_error())
    );
    only_source(&dir);
    assert!(clone_repository(&args, GitEnvironment::Caller, &|| false).is_ok());
}

#[test]
fn occupied_file_empty_directory_and_broken_link_remain_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let mut args = fixture(&dir);
    let file = dir.path().join("keep.txt");
    let empty = dir.path().join("Empty");
    let link = dir.path().join("Link");
    fs::write(&file, "Keep").unwrap();
    fs::create_dir(&empty).unwrap();
    symlink("missing", &link).unwrap();
    for path in [&file, &empty, &link] {
        args.destination = path.to_str().unwrap().into();
        assert_eq!(
            clone_repository(&args, GitEnvironment::Caller, &|| false)
                .unwrap_err()
                .error
                .kind,
            ErrorKind::Conflict
        );
    }
    assert_eq!(fs::read_to_string(file).unwrap(), "Keep");
    assert_eq!(fs::read_dir(empty).unwrap().count(), 0);
    assert_eq!(link.read_link().unwrap(), Path::new("missing"));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 4);
}

#[test]
fn a_destination_that_appears_during_clone_wins_even_if_it_is_empty() {
    let dir = tempfile::tempdir().unwrap();
    let args = fixture(&dir);
    let target = Path::new(&args.destination);
    let racing_writer = || {
        if fs::read_dir(dir.path()).unwrap().count() == 2 {
            fs::create_dir(target).unwrap();
        }
        false
    };
    assert_eq!(
        clone_repository(&args, GitEnvironment::Caller, &racing_writer)
            .unwrap_err()
            .error
            .kind,
        ErrorKind::Conflict
    );
    assert_eq!(fs::read_dir(target).unwrap().count(), 0);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn a_moved_parent_cannot_redirect_the_clone_or_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let mut args = fixture(&dir);
    let parent = dir.path().join("Projects");
    let moved = dir.path().join("Original");
    fs::create_dir(&parent).unwrap();
    args.destination = parent.join("Book").to_str().unwrap().into();
    let move_parent = || {
        if !moved.exists() && fs::read_dir(&parent).unwrap().next().is_some() {
            fs::rename(&parent, &moved).unwrap();
            fs::create_dir(&parent).unwrap();
            fs::write(parent.join("file"), "Keep").unwrap();
        }
        false
    };
    assert_eq!(
        clone_repository(&args, GitEnvironment::Caller, &move_parent)
            .unwrap_err()
            .error
            .kind,
        ErrorKind::Unavailable
    );
    assert_eq!(fs::read_dir(moved).unwrap().count(), 0);
    assert_eq!(fs::read_to_string(parent.join("file")).unwrap(), "Keep");
    assert!(!Path::new(&args.destination).exists());
}

#[test]
fn only_supported_remotes_can_supply_a_name_and_errors_never_repeat_input() {
    for remote in [
        "https://example.org/team/Books.git",
        "https://example.org:4443/Books",
        "git@example.org:team/Books.git",
        "ssh://git@example.org:2222/team/Books.git/",
        "/work/Books",
        "file:///work/Books",
    ] {
        assert_eq!(repository_name(remote), Ok("Books"));
    }
    for remote in [
        "https://name@example.org/Books",
        "https://name:private@example.org/Books",
        "https://example.org/Books?key=private",
        "https://example.org/Books#private",
        "https://name%40example.org/Books",
        "ssh://git:private@example.org/Books",
        "git@-bad:team/Books",
        "https:///Books",
        "file://example.org/Books",
        "https://example.org/Books\nother",
        "--help",
        "other::Books",
    ] {
        let err = repository_name(remote).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
        assert!(!err.message.contains("private"));
        assert!(!err.message.contains(remote));
    }
    for destination in [
        "/",
        "",
        "Books",
        "/books/../Books",
        "/books/.",
        "/work/\nBooks",
        "/work/",
    ] {
        let args = GitCloneArgs {
            remote: "/books".into(),
            destination: destination.into(),
        };
        assert_eq!(validate_clone(&args).unwrap_err().error.kind, ErrorKind::InvalidInput);
    }
}

#[test]
fn excessively_long_values_never_turn_into_a_different_remote_or_destination() {
    let long_name = "x".repeat(libc::NAME_MAX as usize + 1);
    let long_path = "/a".repeat(libc::PATH_MAX as usize / 2);
    assert!(repository_name(&long_path).is_err());
    for destination in [format!("/books/{long_name}"), format!("/{long_name}/Book"), long_path] {
        let args = GitCloneArgs {
            remote: "/source".into(),
            destination,
        };
        assert_eq!(validate_clone(&args).unwrap_err().error.kind, ErrorKind::InvalidInput);
    }
}

#[test]
fn a_clone_can_only_use_the_reviewed_transport_without_interactive_sign_in() {
    for (remote, protocol) in [
        ("https://example.org/team/Book.git", "https"),
        ("git@example.org:team/Book.git", "ssh"),
        ("ssh://git@example.org/team/Book.git", "ssh"),
        ("file:///work/Book", "file"),
        ("/work/Book", "file"),
    ] {
        let command = git_command(remote, Path::new("/work"), GitEnvironment::Caller);
        let setting = |name: &str| {
            command
                .get_envs()
                .find(|(key, _)| *key == name)
                .and_then(|(_, value)| value?.to_str())
        };
        assert_eq!(setting("GIT_ALLOW_PROTOCOL"), Some(protocol));
        assert_eq!(setting("GIT_TERMINAL_PROMPT"), Some("0"));
        assert_eq!(setting("GIT_CONFIG_GLOBAL"), Some("/dev/null"));
        if protocol == "https" {
            assert_eq!(setting("GIT_CONFIG_NOSYSTEM"), None);
            assert_eq!(setting("GH_PROMPT_DISABLED"), Some("1"));
        } else {
            assert_eq!(setting("GIT_CONFIG_NOSYSTEM"), Some("1"));
        }
        if protocol == "ssh" {
            assert!(
                setting("GIT_SSH_COMMAND")
                    .is_some_and(|ssh| ssh.contains("BatchMode=yes") && ssh.contains("StrictHostKeyChecking=yes"))
            );
        } else {
            assert!(setting("SSH_AUTH_SOCK").is_none());
        }
    }
}

#[test]
fn a_desktop_clone_gives_the_https_helper_only_the_persons_sign_in_environment() {
    let desktop = || GitEnvironment::Desktop {
        home: Path::new("/home/alex"),
        runtime_dir: "/run/user/1003",
        session_bus: "unix:path=/run/user/1003/bus",
    };
    let command = git_command("https://example.org/Book.git", Path::new("/work"), desktop());
    let env: std::collections::HashMap<_, _> = command
        .get_envs()
        .map(|(key, value)| (key.to_str().unwrap(), value.unwrap().to_str().unwrap()))
        .collect();
    assert_eq!(env["HOME"], "/home/alex");
    assert_eq!(env["XDG_RUNTIME_DIR"], "/run/user/1003");
    assert_eq!(env["DBUS_SESSION_BUS_ADDRESS"], "unix:path=/run/user/1003/bus");
    assert_eq!(env["GIT_CONFIG_GLOBAL"], "/dev/null");
    assert_eq!(env["GH_PROMPT_DISABLED"], "1");
    assert!(!env.contains_key("XDG_CONFIG_HOME"));
    for remote in ["git@example.org:Book.git", "/source/Book"] {
        let command = git_command(remote, Path::new("/work"), desktop());
        assert!(
            command
                .get_envs()
                .all(|(key, _)| key != "SSH_AUTH_SOCK" && key != "DBUS_SESSION_BUS_ADDRESS")
        );
    }
}

#[test]
fn the_default_parent_is_made_with_a_clone_and_leaves_with_a_failed_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut args = fixture(&dir);
    let home = dir.path().canonicalize().unwrap();
    let projects = home.join("Projects");
    args.destination = projects.join("Book").to_str().unwrap().into();
    let desktop = || GitEnvironment::Desktop {
        home: &home,
        runtime_dir: "/nonexistent",
        session_bus: "unix:path=/nonexistent",
    };
    let checked = check_clone_destination(&args, &home).unwrap();
    assert!(checked.makes_parent && checked.destination == args.destination);
    assert!(!projects.exists());
    let source = std::mem::replace(&mut args.remote, "/source/Missing.git".into());
    assert_eq!(
        clone_repository(&args, desktop(), &|| false).unwrap_err(),
        clone_failed()
    );
    assert!(!projects.exists());
    args.remote = source;
    assert!(clone_repository(&args, desktop(), &|| false).is_ok());
    assert!(projects.join("Book/book.txt").is_file());
    args.destination = home.join("Code/Book").to_str().unwrap().into();
    let missing = clone_repository(&args, desktop(), &|| false).unwrap_err();
    assert_eq!(missing, check_clone_destination(&args, &home).unwrap_err());
    assert_eq!(missing.error.kind, ErrorKind::Unavailable);
    assert!(!home.join("Code").exists());
}

#[test]
fn a_linked_parent_is_shown_as_the_folder_the_clone_will_use() {
    let dir = tempfile::tempdir().unwrap();
    let mut args = fixture(&dir);
    let home = dir.path().canonicalize().unwrap();
    fs::create_dir(home.join(".shelf")).unwrap();
    symlink(home.join(".shelf"), home.join("Code")).unwrap();
    args.destination = home.join("Code/Book").to_str().unwrap().into();
    let checked = check_clone_destination(&args, &home).unwrap();
    assert_eq!(Path::new(&checked.destination), home.join(".shelf/Book"));
    assert!(clone_repository(&args, GitEnvironment::Caller, &|| false).is_err());
    args.destination = checked.destination;
    assert!(clone_repository(&args, GitEnvironment::Caller, &|| false).is_ok());
    assert_eq!(
        check_clone_destination(&args, &home).unwrap_err().error.kind,
        ErrorKind::Conflict
    );
    let reversed = home.join("shelf\u{202e}");
    fs::create_dir_all(reversed.join("Book")).unwrap();
    symlink(&reversed, home.join("Shelf")).unwrap();
    for name in ["Book", "New"] {
        args.destination = home.join("Shelf").join(name).to_str().unwrap().into();
        let refused = check_clone_destination(&args, &home).unwrap_err();
        assert_eq!(refused.error.message, "Choose a parent folder with a displayable path.");
    }
}

#[test]
fn a_failed_clone_leaves_a_folder_that_replaced_the_parent_it_made() {
    let dir = tempfile::tempdir().unwrap();
    let mut args = fixture(&dir);
    let home = dir.path().canonicalize().unwrap();
    let projects = home.join("Projects");
    args.destination = projects.join("Book").to_str().unwrap().into();
    let swapped = Cell::new(false);
    let swap = || {
        if projects.exists() && !swapped.replace(true) {
            fs::rename(&projects, home.join("Moved")).unwrap();
            fs::create_dir(&projects).unwrap();
        }
        swapped.get()
    };
    let desktop = GitEnvironment::Desktop {
        home: &home,
        runtime_dir: "/nonexistent",
        session_bus: "unix:path=/nonexistent",
    };
    assert!(clone_repository(&args, desktop, &swap).is_err());
    assert!(swapped.get() && projects.is_dir());
    assert_eq!(fs::read_dir(home.join("Moved")).unwrap().count(), 0);
}

#[test]
fn a_refusal_names_the_part_of_the_request_to_change() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    fs::create_dir(home.join("Taken")).unwrap();
    let at = |path: &str| home.join(path).to_str().unwrap().to_owned();
    for (remote, destination, field) in [
        (
            "https://name:private@example.org/Book",
            "Book".into(),
            CloneField::Remote,
        ),
        ("/source", "Book".into(), CloneField::Parent),
        ("/source", String::new(), CloneField::Parent),
        ("/source", at("../Book"), CloneField::Parent),
        ("/source", at("Missing/Book"), CloneField::Parent),
        ("/source", at(".."), CloneField::Name),
        ("/source", at("Book\u{202e}"), CloneField::Name),
        ("/source", at("Taken"), CloneField::Name),
    ] {
        let args = GitCloneArgs {
            remote: remote.into(),
            destination,
        };
        let refused = check_clone_destination(&args, &home).unwrap_err();
        assert_eq!(refused.field, field, "{}", args.destination);
        let sent = serde_json::to_value(&refused).unwrap();
        assert_eq!(serde_json::from_value::<CloneRefusal>(sent).unwrap(), refused);
    }
}
