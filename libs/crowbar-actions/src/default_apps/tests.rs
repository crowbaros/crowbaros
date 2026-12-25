// SPDX-License-Identifier: MIT

use super::*;
use crate::ErrorKind;
use proptest::prelude::*;
use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use tempfile::TempDir;

struct Desktop {
    _dir: TempDir,
    paths: FolderApps,
}

impl Desktop {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = FolderApps {
            home: dir.path().join("home"),
            uid: crowbar_ipc::peer::current_euid(),
            system_applications: vec![dir.path().join("applications")],
            system_mimeapps: dir.path().join("system.list"),
        };
        fs::create_dir(&paths.home).unwrap();
        fs::create_dir(&paths.system_applications[0]).unwrap();
        Self { _dir: dir, paths }
    }

    fn install(&self, id: &str, fields: &str) {
        fs::write(
            self.paths.system_applications[0].join(id),
            format!("[Desktop Entry]\nType=Application\nName=App\nExec=app %U\n{fields}\n"),
        )
        .unwrap();
    }

    fn personal(&self, contents: impl AsRef<[u8]>) {
        let path = self.paths.personal_mimeapps();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn choose(&self, category: AppCategory, id: &str) -> Result<DefaultApps, ActionError> {
        set(
            &self.paths,
            &DefaultAppsSetArgs {
                category,
                id: id.into(),
            },
        )
    }

    fn read(&self) -> String {
        fs::read_to_string(self.paths.personal_mimeapps()).unwrap()
    }
}

impl DefaultApps {
    fn row(&self, category: AppCategory) -> &CategoryState {
        self.categories.iter().find(|state| state.category == category).unwrap()
    }
}

#[test]
fn all_six_categories_offer_only_the_apps_they_can_save() {
    let desktop = Desktop::new();
    for (category, name) in AppCategory::ALL
        .into_iter()
        .zip(["browser", "term", "files", "editor", "viewer", "player"])
    {
        desktop.install(
            &format!("{name}.desktop"),
            &format!("Name={name}\nMimeType={};", category.mimes()[0]),
        );
    }
    let initial = get(&desktop.paths).unwrap();
    assert_eq!(initial.categories.len(), AppCategory::ALL.len());
    assert!(!desktop.paths.personal_mimeapps().exists());
    for state in &initial.categories {
        assert_eq!(state.candidates.len(), 1);
        assert!(state.current.is_none());
        assert!(!state.varies_by_type);
        for app in initial.categories.iter().flat_map(|row| &row.candidates) {
            if app == &state.candidates[0] {
                let saved = desktop.choose(state.category, &app.id).unwrap();
                assert_eq!(saved, get(&desktop.paths).unwrap());
                assert!(saved.row(state.category).selected(app));
            } else {
                let before = fs::read(desktop.paths.personal_mimeapps()).ok();
                let error = desktop.choose(state.category, &app.id).unwrap_err();
                assert_eq!(error.kind, ErrorKind::InvalidInput);
                assert!(error.message.contains(state.category.label()));
                assert_eq!(fs::read(desktop.paths.personal_mimeapps()).ok(), before);
            }
        }
    }
    let saved = desktop.read();
    for state in initial.categories {
        for mime in state.category.mimes() {
            assert_eq!(apps::default_apps_for(&saved, mime), [state.candidates[0].id.as_str()]);
        }
    }
}

#[test]
fn neither_an_unavailable_app_nor_an_existing_association_proves_eligibility() {
    let desktop = Desktop::new();
    desktop.install("editor.desktop", "MimeType=text/plain;");
    desktop.install("browser.desktop", "Categories=WebBrowser;");
    let personal = apps::personal_application_dir_in(&desktop.paths.home);
    fs::create_dir_all(&personal).unwrap();
    fs::write(personal.join("browser.desktop"), "[Desktop Entry]\nHidden=true\n").unwrap();
    for (id, fields) in [
        ("other.desktop", "OnlyShowIn=Other;"),
        ("hidden.desktop", "NoDisplay=true"),
        ("excluded.desktop", "NotShowIn=CrowbarOS;"),
        ("link.desktop", "Type=Link"),
        ("gone.desktop", "TryExec=missing/program"),
        ("blank.desktop", "Name="),
        ("empty.desktop", "Exec="),
        ("first.desktop", "MimeType=text/plain;\nCategories=Utility;"),
        ("bad;id.desktop", ""),
        ("bad\nid.desktop", ""),
    ] {
        desktop.install(id, &format!("MimeType=text/html;\nCategories=WebBrowser;\n{fields}"));
    }
    let args = AppCategory::Browser;
    assert_eq!(
        desktop.choose(args, "absent.desktop").unwrap_err().kind,
        ErrorKind::Unavailable
    );
    assert!(!desktop.paths.personal_mimeapps().parent().unwrap().exists());
    let original = "[Default Applications]\nx-scheme-handler/http=editor.desktop\n";
    desktop.personal(original);
    let state = get(&desktop.paths).unwrap();
    assert!(state.row(args).candidates.is_empty());
    assert!(state.row(args).varies_by_type);
    assert_eq!(state.row(args).current_label(), "No apps available");
    for id in [
        "absent.desktop",
        "browser.desktop",
        "gone.desktop",
        "editor.desktop",
        "../editor.desktop",
        "bad;id.desktop",
        "bad\nid.desktop",
    ] {
        assert!(desktop.choose(args, id).is_err(), "{id:?}");
        assert_eq!(desktop.read(), original);
    }
}

#[test]
fn a_terminal_category_and_a_handler_both_supply_choices_to_the_launcher() {
    let desktop = Desktop::new();
    desktop.install("ghostty.desktop", "Name=Ghostty\nCategories=System;TerminalEmulator;");
    desktop.install("other.desktop", "Name=Other\nMimeType=x-scheme-handler/terminal;");
    desktop.install(apps::FALLBACK_TERMINAL, "Name=Foot\nCategories=TerminalEmulator;");
    let apps = get(&desktop.paths).unwrap();
    let row = apps.row(AppCategory::Terminal);
    assert_eq!(row.current.as_deref(), Some(apps::FALLBACK_TERMINAL));
    assert_eq!(
        row.candidates.iter().map(|app| app.name.as_str()).collect::<Vec<_>>(),
        ["Foot", "Ghostty", "Other"]
    );
    for id in ["ghostty.desktop", "other.desktop"] {
        let saved = desktop.choose(AppCategory::Terminal, id).unwrap();
        assert_eq!(saved.row(AppCategory::Terminal).current.as_deref(), Some(id));
        assert_eq!(apps::default_apps_for(&desktop.read(), apps::TERMINAL_HANDLER), [id]);
        assert_eq!(
            desktop.paths.terminal("".as_ref(), "en").unwrap(),
            desktop.paths.system_applications[0].join(id)
        );
    }
}

#[test]
fn a_personal_terminal_mask_changes_both_the_choice_and_the_launchers_fallback() {
    let desktop = Desktop::new();
    let category = AppCategory::Terminal;
    desktop.install(apps::FALLBACK_TERMINAL, "Name=Foot\nCategories=TerminalEmulator;");
    desktop.install("term.desktop", "Name=System terminal\nCategories=TerminalEmulator;");
    let personal = apps::personal_application_dir_in(&desktop.paths.home);
    fs::create_dir_all(&personal).unwrap();
    let path = personal.join("term.desktop");
    fs::write(
        &path,
        "[Desktop Entry]\nType=Application\nName=My terminal\nExec=local\nCategories=System;TerminalEmulator;\n",
    )
    .unwrap();
    let saved = desktop.choose(category, "term.desktop").unwrap();
    assert_eq!(saved.row(category).current_label(), "My terminal");
    assert_eq!(desktop.paths.terminal("".as_ref(), "en").unwrap(), path);
    let before = desktop.read();
    fs::write(&path, "[Desktop Entry]\nHidden=true\n").unwrap();
    let masked = get(&desktop.paths).unwrap();
    let terminal = masked.row(category);
    assert_eq!(terminal.current_label(), "Foot");
    assert!(!terminal.has_alternatives());
    assert_eq!(
        desktop.paths.terminal("".as_ref(), "en").unwrap(),
        desktop.paths.system_applications[0].join(apps::FALLBACK_TERMINAL)
    );
    assert_eq!(
        desktop.choose(category, "term.desktop").unwrap_err().kind,
        ErrorKind::Unavailable
    );
    fs::write(personal.join(apps::FALLBACK_TERMINAL), "[Desktop Entry]\nHidden=true\n").unwrap();
    let hidden = get(&desktop.paths).unwrap();
    assert!(hidden.row(category).candidates.is_empty());
    assert_eq!(hidden.row(category).current_label(), "Foot");
    assert_eq!(hidden.row(category).current.as_deref(), Some(apps::FALLBACK_TERMINAL));
    assert_eq!(
        desktop.paths.terminal("".as_ref(), "en").unwrap(),
        desktop.paths.system_applications[0].join(apps::FALLBACK_TERMINAL)
    );
    assert_eq!(desktop.read(), before);
}

#[test]
fn the_first_installed_choice_wins_and_distinct_names_survive_the_shared_reader() {
    let desktop = Desktop::new();
    for (id, name) in [
        ("a.desktop", "Éditeur"),
        ("b.desktop", "éditeur"),
        ("c.desktop", "Not set"),
    ] {
        desktop.install(id, &format!("Name={name}\nCategories=TextEditor;"));
    }
    fs::write(
        &desktop.paths.system_mimeapps,
        "[Default Applications]\ntext/markdown=b.desktop\n",
    )
    .unwrap();
    desktop.personal("[Default Applications]\ntext/plain=gone.desktop;b.desktop;a.desktop;\n");
    let result = get(&desktop.paths).unwrap();
    let row = result.row(AppCategory::TextEditor);
    assert_eq!(row.current_label(), "éditeur (b.desktop)");
    assert_eq!(
        row.candidates.iter().map(|app| app.name.as_str()).collect::<Vec<_>>(),
        ["Not set (c.desktop)", "Éditeur (a.desktop)", "éditeur (b.desktop)"]
    );
}

#[test]
fn the_current_browser_is_the_one_the_launcher_opens() {
    let list = |id: &str| {
        let entries: Vec<_> = AppCategory::Browser
            .mimes()
            .iter()
            .map(|mime| format!("{mime}={id}\n"))
            .collect();
        format!("[Default Applications]\n{}", entries.concat())
    };
    for (personal, system, current, label) in [
        ("gone.desktop", "chromium.desktop", "chromium.desktop", "Chromium"),
        ("custom.desktop;firefox.desktop;", "", "custom.desktop", "Custom"),
        ("custom.desktop", "firefox.desktop", "custom.desktop", "Custom"),
        ("gone.desktop", "missing.desktop", "gone.desktop", "gone (unavailable)"),
        ("", "missing.desktop", "missing.desktop", "missing (unavailable)"),
    ] {
        let desktop = Desktop::new();
        desktop.install("chromium.desktop", "Name=Chromium\nCategories=WebBrowser;");
        desktop.install("firefox.desktop", "Name=Firefox\nCategories=WebBrowser;");
        desktop.install("custom.desktop", "Name=Custom\nCategories=Utility;");
        fs::write(&desktop.paths.system_mimeapps, list(system)).unwrap();
        desktop.personal(list(personal));
        let state = get(&desktop.paths).unwrap();
        let row = state.row(AppCategory::Browser);
        assert_eq!(row.current.as_deref(), Some(current), "{personal} {system}");
        assert_eq!(row.current_label(), label, "{personal} {system}");
        assert_eq!(row.candidates.len(), 2);
        assert!(row.has_alternatives());
        let opened = desktop.paths.browser(&std::env::var_os("PATH").unwrap(), "C");
        assert_eq!(
            opened.ok().map(|app| app.id),
            (!label.contains("unavailable")).then(|| current.to_owned())
        );
        assert_eq!(
            desktop.choose(AppCategory::Browser, "custom.desktop").unwrap_err().kind,
            ErrorKind::InvalidInput
        );
    }
}

#[test]
fn a_default_the_launcher_hides_is_shown_and_can_be_changed() {
    let desktop = Desktop::new();
    let category = AppCategory::Browser;
    let list = |id: &str| {
        let entries: String = category.mimes().iter().map(|mime| format!("{mime}={id}\n")).collect();
        format!("[Default Applications]\n{entries}")
    };
    desktop.install("chromium.desktop", "Name=Chromium\nCategories=WebBrowser;");
    fs::write(&desktop.paths.system_mimeapps, list("chromium.desktop")).unwrap();
    desktop.personal(list("hidden.desktop"));
    for (fields, label) in [
        ("Name=Firefox\nNoDisplay=true", "Firefox"),
        ("Name=Firefox\nHidden=true", "Firefox"),
        ("Name=Firefox\nOnlyShowIn=GNOME;", "Firefox"),
        ("Name=Firefox\nNotShowIn=CrowbarOS;", "Firefox"),
        ("Name=chromium\nNoDisplay=true", "chromium (hidden.desktop)"),
        ("Name=Not set\nNoDisplay=true", "Not set (hidden.desktop)"),
    ] {
        desktop.install("hidden.desktop", fields);
        let state = get(&desktop.paths).unwrap();
        let row = state.row(category);
        assert_eq!(row.current.as_deref(), Some("hidden.desktop"), "{fields}");
        assert_eq!(row.current_label(), label, "{fields}");
        assert!(row.has_alternatives(), "{fields}");
    }
    for fields in ["NoDisplay=true\nTryExec=missing/program", "Type=Link", "Exec="] {
        desktop.install("hidden.desktop", fields);
        let state = get(&desktop.paths).unwrap();
        assert_eq!(
            state.row(category).current.as_deref(),
            Some("chromium.desktop"),
            "{fields}"
        );
    }
    desktop.install("hidden.desktop", "Name=Firefox");
    let personal = apps::personal_application_dir_in(&desktop.paths.home);
    fs::create_dir_all(&personal).unwrap();
    for (entry, label) in [
        ("Hidden=true\n", "Firefox"),
        ("Type=Application\nName=Mine\nExec=mine\nHidden=true\n", "Mine"),
        ("Type=Application\nName=Mine\nExec=mine\nNoDisplay=true\n", "Mine"),
    ] {
        fs::write(personal.join("hidden.desktop"), format!("[Desktop Entry]\n{entry}")).unwrap();
        let state = get(&desktop.paths).unwrap();
        let row = state.row(category);
        assert_eq!(row.current_label(), label, "{entry}");
        assert_eq!(row.candidates.len(), 1, "{entry}");
        assert!(row.has_alternatives(), "{entry}");
        assert_eq!(
            desktop.choose(category, "hidden.desktop").unwrap_err().kind,
            ErrorKind::Unavailable
        );
    }
    let saved = desktop.choose(category, "chromium.desktop").unwrap();
    assert_eq!(saved.row(category).current_label(), "Chromium");
}

#[test]
fn a_hidden_terminal_that_nothing_can_start_is_unavailable() {
    let desktop = Desktop::new();
    desktop.install(
        "term.desktop",
        "Name=Term\nCategories=TerminalEmulator;\nNoDisplay=true",
    );
    desktop.personal(format!(
        "[Default Applications]\n{}=term.desktop\n",
        apps::TERMINAL_HANDLER
    ));
    let state = get(&desktop.paths).unwrap();
    assert_eq!(state.row(AppCategory::Terminal).current_label(), "term (unavailable)");
    assert!(desktop.paths.terminal("".as_ref(), "en").is_err());
}

#[test]
fn a_bad_or_oversized_list_is_never_replaced_and_a_success_keeps_permissions() {
    let desktop = Desktop::new();
    desktop.install("browser.desktop", "Categories=WebBrowser;");
    let path = desktop.paths.personal_mimeapps();
    let save = || desktop.choose(AppCategory::Browser, "browser.desktop");
    for bytes in [
        vec![0xff],
        vec![b'a'; apps::MAX_DESKTOP_ENTRY_BYTES as usize],
        vec![b'b'; apps::MAX_DESKTOP_ENTRY_BYTES as usize + 1],
    ] {
        desktop.personal(&bytes);
        assert_eq!(save().unwrap_err().kind, ErrorKind::CorruptState);
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
    desktop.personal("# note\n[Other]\nkey=value\n");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    let prior = fs::File::open(&path).unwrap();
    save().unwrap();
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o640);
    assert_eq!(std::io::read_to_string(prior).unwrap(), "# note\n[Other]\nkey=value\n");
    assert!(desktop.read().contains("# note\n[Other]\nkey=value\n"));
}

#[test]
fn a_finished_save_never_holds_up_the_next_while_programs_start() {
    let desktop = Desktop::new();
    desktop.install("one.desktop", "Categories=TextEditor;");
    desktop.install("two.desktop", "Categories=TextEditor;");
    let finished = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while !finished.load(std::sync::atomic::Ordering::Relaxed) {
                    std::process::Command::new("/bin/true").status().unwrap();
                }
            });
        }
        let saves: Vec<_> = (0..200)
            .map(|save| ["one.desktop", "two.desktop"][save % 2])
            .map(|app| desktop.choose(AppCategory::TextEditor, app))
            .collect();
        finished.store(true, std::sync::atomic::Ordering::Relaxed);
        for saved in saves {
            saved.unwrap();
        }
    });
}

#[test]
fn an_overlapping_save_reports_a_conflict_and_a_retry_keeps_the_other_edit() {
    let desktop = Desktop::new();
    desktop.install("editor.desktop", "Categories=TextEditor;");
    let save = || desktop.choose(AppCategory::TextEditor, "editor.desktop");
    let original = "[Default Applications]\ninode/directory=one.desktop\n";
    desktop.personal(original);
    let path = desktop.paths.personal_mimeapps();
    let lock = fs::File::open(path.parent().unwrap()).unwrap();
    lock.try_lock().unwrap();
    assert_eq!(save().unwrap_err().kind, ErrorKind::Conflict);
    assert_eq!(desktop.read(), original);
    desktop.personal("[Default Applications]\ninode/directory=two.desktop\n# keep this edit\n");
    lock.unlock().unwrap();
    let saved = save().unwrap();
    assert_eq!(
        saved.row(AppCategory::FileManager).current.as_deref(),
        Some("two.desktop")
    );
    assert!(
        desktop
            .read()
            .ends_with("inode/directory=two.desktop\n# keep this edit\n")
    );
    assert_eq!(get(&desktop.paths).unwrap(), saved);
}

#[test]
fn a_read_error_names_the_list_that_needs_attention_and_leaves_the_other_alone() {
    let desktop = Desktop::new();
    desktop.install("editor.desktop", "Categories=TextEditor;");
    let original = "[Default Applications]\ninode/directory=files.desktop\n";
    desktop.personal(original);
    fs::write(&desktop.paths.system_mimeapps, [0xff]).unwrap();
    for action in [
        get(&desktop.paths),
        desktop.choose(AppCategory::TextEditor, "editor.desktop"),
    ] {
        let error = action.unwrap_err();
        assert_eq!(error.kind, ErrorKind::CorruptState);
        assert!(error.message.contains(apps::SYSTEM_MIMEAPPS));
    }
    assert_eq!(desktop.read(), original);
    fs::remove_file(&desktop.paths.system_mimeapps).unwrap();
    desktop.personal([0xff]);
    let error = get(&desktop.paths).unwrap_err();
    assert!(error.message.contains("~/.config/mimeapps.list"));
}

#[test]
fn a_link_or_a_special_file_cannot_redirect_a_save() {
    let desktop = Desktop::new();
    desktop.install("editor.desktop", "Categories=TextEditor;");
    let target = desktop.paths.personal_mimeapps();
    let config = target.parent().unwrap();
    let other = desktop.paths.system_mimeapps.clone();
    fs::create_dir(config).unwrap();
    fs::write(&other, "unchanged").unwrap();
    let refuse = || {
        assert!(get(&desktop.paths).is_err());
        assert!(desktop.choose(AppCategory::TextEditor, "editor.desktop").is_err());
        assert_eq!(fs::read_to_string(&other).unwrap(), "unchanged");
    };
    symlink(&other, &target).unwrap();
    refuse();
    assert!(target.is_symlink());
    fs::remove_file(&target).unwrap();
    fs::hard_link(&other, &target).unwrap();
    refuse();
    fs::remove_file(&target).unwrap();
    rustix::fs::mkfifoat(rustix::fs::CWD, &target, rustix::fs::Mode::RUSR).unwrap();
    refuse();
    fs::remove_file(&target).unwrap();
    fs::remove_dir(config).unwrap();
    symlink(other.parent().unwrap(), config).unwrap();
    refuse();
    assert!(!other.parent().unwrap().join("mimeapps.list").exists());
}

proptest! {
    #[test]
    fn an_edit_is_idempotent_and_changes_only_its_own_default_keys(
        index in 0..AppCategory::ALL.len(),
        name in "[a-zA-Z0-9_-]{1,45}",
        data in "[^\\n\\r]{0,70}",
        crlf in any::<bool>(),
    ) {
        let category = AppCategory::ALL[index];
        let id = format!("{name}.desktop");
        let newline = if crlf { "\r\n" } else { "\n" };
        let mut original = format!("# {data}\n[Default Applications]\n");
        let mut untouched = vec![format!("# {data}"), "[Default Applications]".into()];
        for other in AppCategory::ALL {
            for mime in other.mimes() {
                let entry = format!("  {mime} = {data}");
                writeln!(original, "{entry}").unwrap();
                if category != other {
                    untouched.push(entry);
                }
            }
        }
        let tail = format!(
            "\n[Added Associations]\n{}={data}\n[Removed Associations]\n{}=keep.desktop;\n[Default Applications]\n",
            category.mimes()[0], category.mimes()[0],
        );
        untouched.extend(tail.lines().map(str::to_owned));
        original.push_str(&tail);
        write!(original, "{}=old.desktop", category.mimes()[0]).unwrap();
        let original = original.replace('\n', newline);
        let edited = apps::set_defaults(&original, category.mimes(), &id);
        prop_assert_eq!(apps::set_defaults(&edited, category.mimes(), &id), edited.as_str());
        for mime in category.mimes() {
            prop_assert_eq!(apps::default_apps_for(&edited, mime), [id.as_str()]);
        }
        let managed: String = category.mimes().iter().map(|mime| format!("{mime}={id}{newline}")).collect();
        let expected = format!("{}{newline}", untouched.join(newline));
        prop_assert_eq!(edited.replacen(&managed, "", 1), expected);
    }
}

#[test]
fn a_watcher_follows_creation_external_replacement_and_removal_of_each_list() {
    use crate::watch::DefaultAppsWatcher;
    use std::sync::mpsc;
    use std::time::Duration;

    let desktop = Desktop::new();
    desktop.install("one.desktop", "Categories=TextEditor;");
    desktop.install("two.desktop", "Categories=TextEditor;");
    let (tx, rx) = mpsc::channel();
    let handle = DefaultAppsWatcher::spawn_with(&desktop.paths, move || tx.send(()).is_ok()).unwrap();
    let receive = |id: Option<&str>| {
        rx.recv_timeout(Duration::from_secs(20)).unwrap();
        let state = get(&desktop.paths).unwrap();
        assert_eq!(state.row(AppCategory::TextEditor).current.as_deref(), id);
    };
    let list = |id| format!("[Default Applications]\ntext/plain={id}\ntext/markdown={id}\n");
    fs::write(&desktop.paths.system_mimeapps, list("one.desktop")).unwrap();
    receive(Some("one.desktop"));
    desktop.personal(list("two.desktop"));
    receive(Some("two.desktop"));
    let replacement = desktop.paths.home.join("replacement");
    fs::write(&replacement, list("one.desktop")).unwrap();
    fs::rename(replacement, desktop.paths.personal_mimeapps()).unwrap();
    receive(Some("one.desktop"));
    desktop.choose(AppCategory::TextEditor, "two.desktop").unwrap();
    receive(Some("two.desktop"));
    fs::remove_file(desktop.paths.personal_mimeapps()).unwrap();
    receive(Some("one.desktop"));
    fs::remove_file(&desktop.paths.system_mimeapps).unwrap();
    receive(None);
    drop(handle);
}
