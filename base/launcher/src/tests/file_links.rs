// SPDX-License-Identifier: MIT
use super::*;
use crowbar_protocol::launcher::{FILES_DESKTOP, FILES_REVEAL_ENV, MAX_LAUNCH_ARG_BYTES};
use std::{
    fs,
    os::unix::{fs::symlink, net::UnixListener},
};

fn opened(home: &Home, path: &Path, show: bool) -> RecordedCommand {
    let mut runner = FakeRunner::new();
    let mut request = json!({"op":"open_file", "path":path});
    if show {
        request["show_in_files"] = json!(true);
    }
    let reply = ask_with(request, &person(home.path()), home.path(), &mut runner);
    assert_eq!(reply, json!({"ok":true}), "{path:?}");
    assert_eq!(runner.launch_output, [app::LaunchOutput::Discard]);
    assert!(runner.outputs_ran.is_empty());
    let [command] = runner
        .launched
        .try_into()
        .unwrap_or_else(|_| panic!("expected one launch for {path:?}"));
    assert_eq!(command.program, "/usr/bin/gio");
    assert_eq!(command.cwd.as_deref(), Some(home.path()));
    command
}

fn shown(home: &Home, path: &Path, show: bool) {
    let command = opened(home, path, show);
    assert_eq!(command.args, ["launch", "--", FILES_DESKTOP, path.to_str().unwrap()]);
    assert!(command.env.contains(&(FILES_REVEAL_ENV.into(), Some("1".into()))));
}

#[test]
fn a_file_link_never_hands_a_program_or_a_disguised_launcher_to_the_default_app() {
    let home = Home::new();
    let hidden = format!("\u{feff}#{}\n[Desktop Entry]\nType=Application\n", "x".repeat(8186));
    for (name, mode, bytes) in [
        ("build", 0o755, "program"),
        ("run.rs", 0o755, "#![forbid(unsafe_code)]"),
        (
            "readme.rs",
            0o644,
            "#![allow(unused)]\n[Desktop Entry]\nType=Application\n",
        ),
        ("script.rs", 0o644, "#!/usr/bin/env rust-script"),
        ("run.sh", 0o701, "#!/bin/sh"),
        ("notes.txt", 0o610, "executable"),
        ("app.desktop", 0o644, "entry"),
        ("legacy.kdelnk", 0o644, "entry"),
        ("hidden.DeSkToP", 0o644, "entry"),
        (".desktop", 0o644, "entry"),
        ("trailing.desktop ", 0o644, "entry"),
        ("chapter.zip", 0o644, "#!/bin/sh\n"),
        ("book.pdf", 0o644, "\u{7f}ELF"),
        ("report.doc", 0o644, "MZ\0"),
        (
            "shortcut",
            0o644,
            "\u{feff}# title\n\n [Desktop Entry]\nType=Application\n",
        ),
        ("notes.md", 0o644, &hidden),
        ("legacy.txt", 0o644, "[KDE Desktop Entry]\r\nExec=example"),
    ] {
        let file = home.path().join(name);
        fs::write(&file, bytes).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
        let alias = home.path().join(format!("alias-{name}.txt"));
        symlink(name, &alias).unwrap();
        for path in [&file, &alias] {
            shown(&home, path, false);
        }
    }
}

#[test]
fn a_document_opens_as_one_path_and_files_can_show_it_or_a_folder_without_opening_it() {
    let home = Home::new();
    let folder = home.path().join("A folder");
    fs::create_dir(&folder).unwrap();
    shown(&home, &folder, false);
    shown(&home, &folder, true);
    for name in ["-file ; & ' # %20.txt", "one.zip", "résumé.pdf"] {
        let file = folder.join(name);
        fs::write(&file, "# A title\nNotes").unwrap();
        let alias = home.path().join(name);
        symlink(&file, &alias).unwrap();
        for path in [&file, &alias] {
            let command = opened(&home, path, false);
            assert_eq!(command.args, ["open", "--", file.to_str().unwrap()]);
            assert!(!command.env.iter().any(|(key, _)| key == FILES_REVEAL_ENV));
            shown(&home, path, true);
        }
        let desktop = home.path().join(format!("{name}.desktop"));
        symlink(&file, &desktop).unwrap();
        shown(&home, &desktop, false);
    }
}

#[test]
fn a_parent_after_a_symlink_means_the_targets_parent_and_files_still_selects_the_link() {
    let home = Home::new();
    let folder = home.path().join("library");
    let nested = folder.join("section");
    fs::create_dir_all(&nested).unwrap();
    symlink(&nested, home.path().join("current")).unwrap();
    let book = folder.join("book.pdf");
    fs::write(&book, "book").unwrap();
    let alias = folder.join("draft.pdf");
    symlink(&book, &alias).unwrap();
    let path = home.path().join("current/../draft.pdf");
    assert_eq!(opened(&home, &path, false).args, ["open", "--", book.to_str().unwrap()]);
    assert_eq!(
        opened(&home, &path, true).args,
        ["launch", "--", FILES_DESKTOP, alias.to_str().unwrap()]
    );
}

#[test]
fn missing_links_are_distinct_from_unsafe_paths_and_failed_launches_and_neither_runs_a_fallback() {
    let home = Home::new();
    let alex = person(home.path());
    let missing = home.path().join("missing");
    let broken = home.path().join("broken");
    symlink(&missing, &broken).unwrap();
    let socket = home.path().join("socket");
    let _service = UnixListener::bind(&socket).unwrap();
    let cycle = home.path().join("cycle");
    symlink(&cycle, &cycle).unwrap();
    for (path, reason) in [
        (missing, "missing"),
        (broken, "missing"),
        (socket, "unavailable"),
        (cycle, "unavailable"),
        ("relative".into(), "unavailable"),
        ("/bad\0path".into(), "unavailable"),
        ("/bad\npath".into(), "unavailable"),
    ] {
        for show in [false, true] {
            let line = format!("{}\n", json!({"op":"open_file","path":path,"show_in_files":show}));
            let (reply, ran) = ask(line.as_bytes(), SHELL_UID, &alex);
            assert!(ran.is_empty());
            assert_eq!(reply, json!({"ok":false,"error":reason}));
        }
    }
    let long = format!("/{}", "x".repeat(MAX_LAUNCH_ARG_BYTES));
    let mut runner = FakeRunner::new();
    assert_eq!(
        open_file::open(&long, false, &alex, &mut runner),
        Err(crowbar_protocol::launcher::FileRefusal::Unavailable)
    );
    assert!(runner.launched.is_empty());
    let line = format!("{}\n", json!({"op":"open_file","path":long}));
    let (reply, ran) = ask(line.as_bytes(), SHELL_UID, &alex);
    assert_eq!(reply["ok"], false);
    assert!(ran.is_empty());
    let file = home.path().join("letter.md");
    fs::write(&file, "Hi").unwrap();
    let mut runner = FakeRunner::new();
    runner.launch_result = Err("private diagnostic".into());
    let reply = ask_with(json!({"op":"open_file","path":file}), &alex, home.path(), &mut runner);
    assert_eq!(reply, json!({"ok":false,"error":"unavailable"}));
    assert_eq!(runner.launched.len(), 1);
    assert!(runner.outputs_ran.is_empty());
}

#[test]
fn a_rust_inner_attribute_does_not_make_source_code_a_program() {
    let home = Home::new();
    let file = home.path().join("probe.rs");
    fs::write(&file, "#![forbid(unsafe_code)]\nfn main() {}\n").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    let alias = home.path().join("source.txt");
    symlink(&file, &alias).unwrap();
    for path in [&file, &alias] {
        assert_eq!(opened(&home, path, false).args, ["open", "--", file.to_str().unwrap()]);
        shown(&home, path, true);
    }
}

#[test]
fn a_text_document_named_for_its_author_opens_in_the_default_app() {
    let home = Home::new();
    let file = home.path().join("minutes.txt");
    fs::write(&file, "MZ: follow up on budget\n").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(opened(&home, &file, false).args, ["open", "--", file.to_str().unwrap()]);
}

#[test]
fn a_desktop_action_before_the_main_group_still_identifies_a_desktop_entry() {
    let home = Home::new();
    let file = home.path().join("shortcut.txt");
    fs::write(
        &file,
        "[Desktop Action run]\nName=Run\n\n[Desktop Entry]\nType=Application\n",
    )
    .unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    shown(&home, &file, false);
}
