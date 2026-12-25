// SPDX-License-Identifier: MIT

use super::*;
use crate::ErrorKind;
use crate::apps::StartFor;
use crate::test_scripts::write_script;
use proptest::prelude::*;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use tempfile::TempDir;

struct Desktop {
    dir: TempDir,
    paths: FolderApps,
}

impl Desktop {
    fn new() -> Self {
        let dir = tempfile::Builder::new().prefix("cb-with-").tempdir().unwrap();
        let share = dir.path().join("share");
        let paths = FolderApps {
            home: dir.path().join("home"),
            uid: crowbar_ipc::peer::current_euid(),
            system_applications: vec![share.join("applications")],
            system_mimeapps: dir.path().join("system.list"),
        };
        for folder in [
            dir.path().join("bin"),
            dir.path().join("files"),
            paths.home.join(".config"),
            paths.home.join(PERSONAL_APPLICATIONS),
            share.join("applications"),
            share.join("mime"),
            share.join("pixmaps"),
        ] {
            fs::create_dir_all(folder).unwrap();
        }
        let desktop = Self { dir, paths };
        desktop.write(
            "share/mime/subclasses",
            "text/x-shell text/x-runs\ntext/x-runs application/x-runs\n",
        );
        desktop.write("share/mime/aliases", "application/pkcs12 application/x-pkcs12\n");
        desktop.write("defaults", "");
        write_script(
            &desktop.dir.path().join("bin/mimetype"),
            "#!/bin/sh\n[ \"$1 $2 $3\" = '--brief --dereference --' ] || exit 9\nshift 3\n\
             for file; do case $file in\n*.txt) echo text/plain;;\n*.rs) echo text/rust;;\n*.sh) echo text/x-shell;;\n\
             *.png) echo image/png;;\n*.p12) echo application/x-pkcs12;;\n*) echo;;\nesac; done\n",
        );
        write_script(
            &desktop.dir.path().join("bin/xdg-mime"),
            &format!(
                "#!/bin/sh\n[ \"$1 $2\" = 'query default' ] || exit 9\nsed -n \"s|^$3=||p\" '{}'\n",
                desktop.dir.path().join("defaults").display()
            ),
        );
        desktop
    }

    fn write(&self, file: &str, text: &str) {
        fs::write(self.dir.path().join(file), text).unwrap();
    }

    fn entry(&self, folder: &str, id: &str, fields: &str) {
        self.write(
            &format!("{folder}/{id}.desktop"),
            &format!("[Desktop Entry]\nType=Application\nName={id}\nExec={id} %F\n{fields}\n"),
        );
    }

    fn install(&self, id: &str, fields: &str) {
        self.entry("share/applications", id, fields);
    }

    fn install_own(&self, id: &str, fields: &str) {
        self.entry("home/.local/share/applications", id, fields);
    }

    fn personal(&self, text: &str) {
        self.write("home/.config/mimeapps.list", text);
    }

    fn path(&self) -> OsString {
        std::env::join_paths([self.dir.path().join("bin"), "/usr/bin".into(), "/bin".into()]).unwrap()
    }

    fn find(&self, files: &[&str]) -> Result<FileApps, ActionError> {
        let files: Vec<_> = files
            .iter()
            .map(|file| {
                let file = self.dir.path().join("files").join(file);
                fs::write(&file, "").unwrap();
                file.to_str().unwrap().to_owned()
            })
            .collect();
        self.look_up(&files, LOOKUP_TIMEOUT)
    }

    fn look_up(&self, files: &[String], timeout: Duration) -> Result<FileApps, ActionError> {
        let lookup = Lookup {
            paths: &self.paths,
            path: &self.path(),
            locale: "en_US",
            deadline: Instant::now() + timeout,
        };
        lookup.apps_for(files)
    }

    fn replace_script(&self, name: &str, content: &str) {
        let script = self.dir.path().join("bin").join(name);
        fs::remove_file(&script).unwrap();
        write_script(&script, content);
    }

    fn apps(&self, files: &[&str]) -> (Option<String>, Vec<String>, Vec<String>) {
        let names = |apps: Vec<FileApp>| apps.into_iter().map(|app| app.name).collect();
        let found = self.find(files).unwrap();
        (
            found.default.map(|app| app.name),
            names(found.handlers),
            names(found.others),
        )
    }

    fn open(
        &self,
        id: &str,
        files: &[&str],
        reply: Option<Value>,
    ) -> (Result<AppStartResult, ActionError>, Vec<Value>) {
        let socket = self.dir.path().join("launcher.sock");
        let _ = fs::remove_file(&socket);
        let server = reply.map(|reply| {
            let listener = UnixListener::bind(&socket).unwrap();
            std::thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                (&stream).write_all(format!("{reply}\n").as_bytes()).unwrap();
                serde_json::from_str(&line).unwrap()
            })
        });
        let files: Vec<_> = files.iter().map(|file| format!("/files/{file}")).collect();
        let result = open_in(
            &self.paths,
            &self.path(),
            id,
            &files,
            &Caller::Person,
            &Launch::at(&socket, &SocketWindows::disabled()),
        );
        (
            result,
            server.map(|server| server.join().unwrap()).into_iter().collect(),
        )
    }
}

fn listed(default: Option<&str>, handlers: &[&str], others: &[&str]) -> (Option<String>, Vec<String>, Vec<String>) {
    let names = |apps: &[&str]| apps.iter().map(|name| (*name).to_owned()).collect();
    (default.map(str::to_owned), names(handlers), names(others))
}

#[test]
fn the_apps_that_take_a_file_come_before_the_rest_with_its_default_apart() {
    let desktop = Desktop::new();
    desktop.install("editor", "MimeType=text/plain;");
    desktop.install("notes", "MimeType=text/html;text/plain;\nIcon=notes");
    desktop.install("viewer", "MimeType=image/png;");
    desktop.install("clock", "");
    desktop.write("defaults", "text/plain=editor.desktop\nimage/png=viewer.desktop\n");
    assert_eq!(
        desktop.apps(&["a.txt"]),
        listed(Some("editor"), &["notes"], &["clock", "viewer"])
    );
    let found = desktop.find(&["a.txt"]).unwrap();
    assert_eq!(found.handlers[0].id, "notes.desktop");
    assert_eq!(found.handlers[0].icon.as_deref(), Some("notes"));
    assert_eq!(found.default.unwrap().icon, None);
}

#[test]
fn several_files_keep_the_apps_that_take_them_all_and_a_default_they_share() {
    let desktop = Desktop::new();
    desktop.install("editor", "MimeType=text/plain;");
    desktop.install("studio", "MimeType=text/plain;image/png;");
    desktop.install("viewer", "MimeType=image/png;");
    desktop.write("defaults", "text/plain=editor.desktop\nimage/png=viewer.desktop\n");
    assert_eq!(
        desktop.apps(&["a.txt", "b.png", "c.txt"]),
        listed(None, &["studio"], &["editor", "viewer"])
    );
    assert_eq!(
        desktop.apps(&["a.txt", "c.txt"]),
        listed(Some("editor"), &["studio"], &["viewer"])
    );
    desktop.write("defaults", "text/plain=studio.desktop\nimage/png=studio.desktop\n");
    assert_eq!(
        desktop.apps(&["b.png", "a.txt"]),
        listed(Some("studio"), &[], &["editor", "viewer"])
    );
}

#[test]
fn a_file_no_app_takes_still_has_every_app_to_choose_from() {
    let desktop = Desktop::new();
    desktop.install("editor", "MimeType=text/plain;");
    desktop.install("clock", "");
    for file in ["a.unknown", "b.png"] {
        assert_eq!(desktop.apps(&[file]), listed(None, &[], &["clock", "editor"]), "{file}");
    }
    desktop.install("bytes", "MimeType=application/octet-stream;");
    assert_eq!(
        desktop.apps(&["a.unknown"]),
        listed(None, &["bytes"], &["clock", "editor"])
    );
}

#[test]
fn source_code_opens_in_the_apps_that_take_what_it_is_a_kind_of() {
    let desktop = Desktop::new();
    desktop.install("editor", "MimeType=text/plain;");
    desktop.install("other", "MimeType=text/plain;");
    desktop.install("runner", "MimeType=application/x-runs;");
    desktop.write("defaults", "text/plain=editor.desktop\n");
    assert_eq!(desktop.apps(&["a.rs"]), listed(None, &["editor", "other"], &["runner"]));
    assert_eq!(
        desktop.apps(&["a.sh"]),
        listed(None, &["editor", "other", "runner"], &[])
    );
    desktop.write(
        "share/applications/mimeinfo.cache",
        "[MIME Cache]\ntext/plain=gone.desktop;other.desktop;editor.desktop;\n",
    );
    assert_eq!(desktop.apps(&["a.rs"]), listed(Some("other"), &["editor"], &["runner"]));
    desktop.personal("[Default Applications]\ntext/plain=gone.desktop;editor.desktop;\n");
    assert_eq!(
        desktop.apps(&["a.rs", "a.txt"]),
        listed(Some("editor"), &["other"], &["runner"])
    );
}

#[test]
fn the_lists_give_types_to_apps_and_take_them_away_the_persons_first() {
    let mimes = {
        let mut mimes = MimeTypes::default();
        mimes.add("image/x-png image/png\n", "");
        mimes
    };
    let group = |group: &str, mime: &str| format!("{group}\n{mime}=x.desktop;\n");
    let (added, removed) = ("[Added Associations]", "[Removed Associations]");
    for (personal, system, declared, taken) in [
        (String::new(), String::new(), "image/png", true),
        (String::new(), String::new(), "image/x-png", true),
        (String::new(), String::new(), "", false),
        (group(added, "image/x-png"), String::new(), "", true),
        (group(removed, "image/png"), String::new(), "image/png", false),
        (String::new(), group(added, "image/png"), "", true),
        (String::new(), group(removed, "image/png"), "image/png", false),
        (
            group(added, "image/png"),
            group(removed, "image/png"),
            "image/png",
            true,
        ),
        (group(removed, "image/png"), group(added, "image/png"), "", false),
        (group("[Default Applications]", "image/png"), String::new(), "", false),
        (
            group(removed, "image/png"),
            String::new(),
            "image/png;application/octet-stream",
            false,
        ),
        (
            group(removed, UNKNOWN_TYPE),
            String::new(),
            "image/png;application/octet-stream",
            true,
        ),
    ] {
        let text = format!("[Desktop Entry]\nType=Application\nName=X\nExec=x\nMimeType={declared};\n");
        let app = apps::parse_desktop_entry("x.desktop".into(), "/x.desktop".into(), &text, "en").unwrap();
        assert_eq!(
            Associations::read(&personal, &system, &mimes).handles(&app, &mimes.kinds("image/png"), &mimes),
            taken,
            "{personal:?} {system:?} {declared:?}"
        );
    }
}

#[test]
fn an_app_the_launcher_hides_is_offered_only_as_the_default() {
    let desktop = Desktop::new();
    desktop.install("keys", "MimeType=application/pkcs12;\nNoDisplay=true");
    desktop.install("safe", "MimeType=application/pkcs12;");
    desktop.install("masked", "MimeType=application/pkcs12;");
    desktop.install_own("masked", "Hidden=true");
    assert_eq!(desktop.apps(&["a.p12"]), listed(None, &["safe"], &[]));
    desktop.write("defaults", "application/x-pkcs12=keys.desktop\n");
    assert_eq!(desktop.apps(&["a.p12"]), listed(Some("keys"), &["safe"], &[]));
    let (started, requests) = desktop.open("keys.desktop", &["a.p12"], Some(json!({"ok": true})));
    assert_eq!(started.unwrap().name, "keys");
    assert_eq!(requests.len(), 1);
}

#[test]
fn the_first_app_in_a_cache_is_the_default_or_none_is() {
    let desktop = Desktop::new();
    desktop.install("notes", "MimeType=text/plain;");
    desktop.write(
        "share/applications/mimeinfo.cache",
        "[MIME Cache]\ntext/plain=gone.desktop;broken.desktop;notes.desktop;\n",
    );
    assert_eq!(desktop.apps(&["a.rs"]), listed(Some("notes"), &[], &[]));
    desktop.install("broken", "MimeType=text/plain;\nTryExec=missing-program");
    assert_eq!(desktop.apps(&["a.rs"]), listed(None, &["notes"], &[]));
}

#[test]
fn the_older_personal_lists_come_before_the_newer_one_where_the_file_opens_that_way() {
    let desktop = Desktop::new();
    for app in ["editor", "notes", "writer"] {
        desktop.install(app, "MimeType=text/plain;");
    }
    let default = |app| format!("[Default Applications]\ntext/plain={app}.desktop\n");
    desktop.personal(&default("editor"));
    assert_eq!(
        desktop.apps(&["a.rs"]),
        listed(Some("editor"), &["notes", "writer"], &[])
    );
    desktop.write("home/.local/share/applications/mimeapps.list", &default("notes"));
    assert_eq!(
        desktop.apps(&["a.rs"]),
        listed(Some("notes"), &["editor", "writer"], &[])
    );
    desktop.write("home/.local/share/applications/defaults.list", &default("writer"));
    assert_eq!(
        desktop.apps(&["a.rs"]),
        listed(Some("writer"), &["editor", "notes"], &[])
    );
}

#[test]
fn a_masked_app_a_cache_names_is_the_default_when_the_system_has_it() {
    let desktop = Desktop::new();
    desktop.install("editor", "MimeType=text/plain;");
    desktop.install("notes", "MimeType=text/plain;");
    desktop.write(
        "home/.local/share/applications/editor.desktop",
        "[Desktop Entry]\nHidden=true\n",
    );
    desktop.write(
        "share/applications/mimeinfo.cache",
        "[MIME Cache]\ntext/plain=../editor.desktop;editor.desktop;notes.desktop;\n",
    );
    assert_eq!(desktop.apps(&["a.rs"]), listed(Some("editor"), &["notes"], &[]));
    let (started, _) = desktop.open("editor.desktop", &["a.rs"], Some(json!({"ok": true})));
    assert_eq!(started.unwrap().name, "editor");
}

#[test]
fn a_masked_app_is_offered_only_where_it_is_the_app_the_file_opens_in() {
    let full = "MimeType=text/plain;\nHidden=true";
    for (own, chosen, default, source_default) in [
        (Some(full), true, Some("editor"), Some("editor")),
        (Some(full), false, Some("editor"), None),
        (None, true, Some("editor"), None),
        (None, false, Some("editor"), None),
    ] {
        let desktop = Desktop::new();
        desktop.install("editor", "MimeType=text/plain;");
        desktop.install("notes", "MimeType=text/plain;");
        match own {
            Some(fields) => desktop.install_own("editor", fields),
            None => desktop.write(
                "home/.local/share/applications/editor.desktop",
                "[Desktop Entry]\nHidden=true\n",
            ),
        }
        assert_eq!(desktop.apps(&["a.txt"]), listed(None, &["notes"], &[]));
        if chosen {
            desktop.personal("[Default Applications]\ntext/plain=editor.desktop\n");
        }
        desktop.write("defaults", "text/plain=editor.desktop\n");
        assert_eq!(
            desktop.apps(&["a.txt"]),
            listed(default, &["notes"], &[]),
            "{own:?} {chosen}"
        );
        assert_eq!(
            desktop.apps(&["a.rs"]),
            listed(source_default, &["notes"], &[]),
            "{own:?} {chosen}"
        );
        let (started, requests) = desktop.open("editor.desktop", &["a.txt"], Some(json!({"ok": true})));
        started.unwrap();
        let folder = own.map_or(desktop.paths.system_applications[0].clone(), |_| {
            desktop.paths.home.join(PERSONAL_APPLICATIONS)
        });
        assert_eq!(requests[0]["desktop"], json!(folder.join("editor.desktop")));
    }
}

#[test]
fn an_app_that_does_not_say_it_takes_files_is_neither_offered_nor_started_with_one() {
    for (fields, taken) in [
        ("Exec=app", false),
        ("Exec=app %%f", false),
        ("Exec=app %i %c", false),
        ("Exec=app %u", false),
        ("Exec=app %U\nMimeType=x-scheme-handler/app;", false),
        ("Exec=app %U\nMimeType=inode/directory;", false),
        ("Exec=app\nDBusActivatable=true", false),
        ("Exec=app %f", true),
        ("Exec=app --open=%F\nMimeType=x-scheme-handler/app;", true),
        ("Exec=app %U\nMimeType=x-scheme-handler/app;image/png;", true),
        ("Exec=app\nMimeType=image/png;", true),
        ("Exec=app\nDBusActivatable=true\nMimeType=image/png;", true),
    ] {
        let desktop = Desktop::new();
        desktop.install("app", fields);
        let others: &[&str] = if taken { &["app"] } else { &[] };
        assert_eq!(desktop.apps(&["a.txt"]), listed(None, &[], others), "{fields}");
        desktop.write("defaults", "text/plain=app.desktop\n");
        let default = taken.then_some("app");
        assert_eq!(desktop.apps(&["a.txt"]), listed(default, &[], &[]), "{fields}");
        desktop.write("defaults", "");
        desktop.personal("[Added Associations]\ntext/plain=app.desktop;\n");
        assert_eq!(desktop.apps(&["a.txt"]), listed(default, &[], &[]), "{fields}");
        let (started, requests) = desktop.open("app.desktop", &["a.txt"], taken.then(|| json!({"ok": true})));
        assert_eq!(requests.len(), usize::from(taken), "{fields}");
        match started {
            Ok(_) => assert!(taken, "{fields}"),
            Err(error) => assert_eq!(
                (taken, error.message.as_str()),
                (false, "The app does not open files. Choose another app."),
                "{fields}"
            ),
        }
    }
}

#[test]
fn the_apps_crowbaros_ships_are_offered_where_they_open_files() {
    let expected = [
        ("apps/calc/packaging", false),
        ("apps/editor/packaging", true),
        ("apps/files/packaging", true),
        ("apps/lever-settings/packaging", false),
        ("apps/monitor/packaging", false),
        ("apps/software/packaging", false),
        ("apps/studio-settings/packaging", false),
        ("apps/theme-studio/packaging", true),
        ("apps/transfer/packaging", true),
        ("apps/viewer/packaging", true),
    ];
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut shipped = Vec::new();
    for app in fs::read_dir(root.join("apps")).unwrap() {
        let folder = Path::new("apps").join(app.unwrap().file_name()).join("packaging");
        for file in fs::read_dir(root.join(&folder)).into_iter().flatten() {
            let file = file.unwrap().path();
            if file.extension().is_some_and(|extension| extension == "desktop") {
                let text = fs::read_to_string(&file).unwrap();
                let entry = apps::parse_desktop_entry_with("x.desktop".into(), file, &text, "en", |_| true).unwrap();
                shipped.push((folder.to_str().unwrap().to_owned(), entry.takes_files));
            }
        }
    }
    shipped.sort();
    assert_eq!(shipped, expected.map(|(folder, taken)| (folder.to_owned(), taken)));
}

#[test]
fn an_id_that_names_no_entry_of_its_own_starts_nothing() {
    let desktop = Desktop::new();
    let text = "[Desktop Entry]\nType=Application\nName=X\nExec=x %F\n";
    fs::create_dir(desktop.paths.home.join(PERSONAL_APPLICATIONS).join("maker")).unwrap();
    for file in ["maker/x.desktop", "x", " x.desktop", "../x.desktop"] {
        desktop.write(&format!("home/{PERSONAL_APPLICATIONS}/{file}"), text);
    }
    assert_eq!(desktop.apps(&["a.txt"]), listed(None, &[], &[]));
    for id in ["maker/x.desktop", "x", " x.desktop", "../x.desktop", "x.desktop\0", ""] {
        let (started, _) = desktop.open(id, &["a.txt"], None);
        assert_eq!(
            started.unwrap_err().message,
            "The app is no longer installed. Choose another app.",
            "{id:?}"
        );
    }
}

#[test]
fn finding_the_apps_ends_in_time_however_many_types_there_are() {
    let desktop = Desktop::new();
    desktop.install("app", "");
    desktop.replace_script(
        "mimetype",
        "#!/bin/sh\nshift 3\nfor file; do echo \"text/x-${file##*.}\"; done\n",
    );
    let asked = desktop.dir.path().join("asked");
    desktop.replace_script(
        "xdg-mime",
        &format!(
            "#!/bin/sh\necho >> '{}'\nsleep 0.2\necho app.desktop\n",
            asked.display()
        ),
    );
    let files: Vec<_> = (0..20).map(|n| format!("/files/a.{n}")).collect();
    let error = desktop.look_up(&files, Duration::from_millis(500)).unwrap_err();
    assert_eq!(error.message, "Finding the apps took too long. Try again.");
    assert!(fs::read_to_string(&asked).unwrap_or_default().lines().count() < files.len());
}

#[test]
fn apps_that_share_a_name_are_told_apart_by_their_ids() {
    let desktop = Desktop::new();
    desktop.install("one", "Name=Player\nMimeType=image/png;");
    desktop.install("two", "Name=player");
    desktop.install("three", "Name=Paint");
    assert_eq!(
        desktop.apps(&["a.png"]),
        listed(None, &["Player (one.desktop)"], &["Paint", "player (two.desktop)"])
    );
}

#[test]
fn a_type_that_cannot_be_read_and_too_many_files_are_refused() {
    let desktop = Desktop::new();
    desktop.install("editor", "MimeType=text/plain;");
    assert_eq!(desktop.find(&[]).unwrap_err().kind, ErrorKind::InvalidInput);
    let error = desktop.find(&["a.txt"; MAX_START_ARGS + 1]).unwrap_err();
    assert_eq!(
        error.message,
        "At most 64 files can be opened at once. Choose fewer files."
    );
    assert!(desktop.find(&["a.txt"; MAX_START_ARGS]).is_ok());
    for script in ["#!/bin/sh\nexit 1\n", "#!/bin/sh\n"] {
        desktop.replace_script("mimetype", script);
        assert_eq!(
            desktop.find(&["a.txt"]).unwrap_err().message,
            "Could not find out what kind of file this is. Try again."
        );
        let gone = [desktop.dir.path().join("files/gone").to_str().unwrap().to_owned()];
        assert_eq!(
            desktop.look_up(&gone, LOOKUP_TIMEOUT).unwrap_err().message,
            "Cannot find “gone”. It may have been moved or deleted."
        );
    }
}

#[test]
fn a_file_that_cannot_be_read_is_not_taken_for_one_no_app_opens() {
    let desktop = Desktop::new();
    desktop.install("bytes", "MimeType=application/octet-stream;");
    desktop.write("home/odd", "\u{1}");
    desktop.write("home/locked", "\u{1}");
    let at = |name: &str| desktop.paths.home.join(name).to_str().unwrap().to_owned();
    std::os::unix::fs::symlink(at("missing"), at("broken")).unwrap();
    fs::set_permissions(at("locked"), fs::Permissions::from_mode(0o000)).unwrap();
    let find = |files: &[&str]| {
        let files: Vec<_> = files.iter().map(|name| at(name)).collect();
        desktop.look_up(&files, LOOKUP_TIMEOUT)
    };
    assert_eq!(find(&["odd"]).unwrap().handlers.len(), 1);
    for name in ["gone", "broken"] {
        let error = find(&["odd", name]).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Unavailable);
        assert_eq!(
            error.message,
            format!("Cannot find “{name}”. It may have been moved or deleted.")
        );
    }
    if fs::File::open(at("locked")).is_err() {
        let error = find(&["a.txt", "locked"]).unwrap_err();
        assert_eq!(error.kind, ErrorKind::PermissionDenied);
        assert_eq!(
            error.message,
            "Cannot read “locked”. Check its permissions and try again."
        );
    }
}

#[test]
fn chosen_files_open_together_on_the_persons_workspace_and_the_default_stays() {
    let desktop = Desktop::new();
    desktop.install("editor", "MimeType=text/plain;");
    desktop.install("notes", "MimeType=text/plain;");
    let list = "[Default Applications]\ntext/plain=editor.desktop\n";
    desktop.personal(list);
    let (started, requests) = desktop.open("notes.desktop", &["a.txt", "b c.txt"], Some(json!({"ok": true})));
    let started = started.unwrap();
    assert_eq!(
        (started.name.as_str(), started.started_for),
        ("notes", StartFor::Person)
    );
    assert_eq!(
        requests,
        [json!({
            "op": "launch",
            "desktop": desktop.dir.path().join("share/applications/notes.desktop"),
            "args": ["/files/a.txt", "/files/b c.txt"],
        })]
    );
    assert_eq!(fs::read_to_string(desktop.paths.personal_mimeapps()).unwrap(), list);
}

#[test]
fn an_app_that_does_not_start_says_why() {
    let desktop = Desktop::new();
    desktop.install("editor", "MimeType=text/plain;");
    let refusal = "The application failed to launch.";
    let (result, _) = desktop.open(
        "editor.desktop",
        &["a.txt"],
        Some(json!({"ok": false, "error": refusal})),
    );
    assert_eq!(result.unwrap_err().message, refusal);
    let (result, _) = desktop.open("gone.desktop", &["a.txt"], None);
    assert_eq!(
        result.unwrap_err().message,
        "The app is no longer installed. Choose another app."
    );
    let (result, _) = desktop.open("editor.desktop", &["a.txt"], None);
    assert_eq!(result.unwrap_err().kind, ErrorKind::Unavailable);
}

proptest! {
    #[test]
    fn every_type_has_each_of_its_kinds_once_whatever_the_database_says(
        aliases in proptest::collection::vec((0..8_u8, 0..8_u8), 0..12),
        subclasses in proptest::collection::vec((0..8_u8, 0..8_u8), 0..24),
        mime in 0..8_u8,
    ) {
        let name = |n: u8| if n < 4 { format!("text/t{n}") } else { format!("application/t{n}") };
        let lines = |pairs: &[(u8, u8)]| {
            pairs.iter().map(|(a, b)| format!("{} {}\n", name(*a), name(*b))).collect::<String>()
        };
        let mut mimes = MimeTypes::default();
        mimes.add(&lines(&aliases), &lines(&subclasses));
        let mime = name(mime);
        let kinds = mimes.kinds(&mime);
        prop_assert_eq!(kinds[0], mimes.canonical(&mime));
        prop_assert_eq!(kinds.iter().collect::<BTreeSet<_>>().len(), kinds.len());
        prop_assert!(kinds.contains(&UNKNOWN_TYPE));
        for kind in &kinds {
            for parent in mimes.parents(kind) {
                prop_assert!(kinds.contains(&parent), "{} is a {}", kind, parent);
            }
        }
    }
}
