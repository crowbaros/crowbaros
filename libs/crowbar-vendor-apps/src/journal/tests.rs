use super::*;
use std::collections::BTreeMap;
use std::fs;
use tempfile::TempDir;

impl Home {
    pub(crate) fn lock(&self) -> Result<Lock, String> {
        lock(self, &Output::Discard)
    }
}

pub(crate) fn record(version: &str) -> Record {
    Record {
        recipe: "/r/codex.toml".into(),
        origin: "o".into(),
        taken_from: None,
        release: None,
        revision: None,
        web: None,
        void: None,
        asset: format!("codex-{version}"),
        sha256: "0".repeat(64),
        sha512: None,
        links: BTreeMap::from([("codex".to_string(), format!("codex-{version}"))]),
        version: vec!["codex".into()],
        version_env: BTreeMap::new(),
        creates: Vec::new(),
        install_id: String::new(),
        appimage: None,
        desktop: Vec::new(),
        deb_version: None,
        root_remove: Vec::new(),
        system: None,
        packages: Vec::new(),
        removal: None,
    }
}

/// Installs codex of `version` as an install does, linking `codex` to
/// `codex-<version>`, and returns the journal, not yet committed.
fn install<'a>(home: &'a Home, lock: &Lock, version: &str, out: &'a Output<'static>) -> Journal<'a, 'static> {
    let mut journal = Journal::begin(home, "codex", lock, out).unwrap();
    let staging = home.staging("codex", lock).unwrap();
    let staged = staging.path.join("app");
    fs::create_dir_all(&staged).unwrap();
    fs::write(staged.join(format!("codex-{version}")), version).unwrap();
    journal.swap(&staged).unwrap();
    journal.take(".local/bin/codex").unwrap();
    home.link("codex", "codex", &format!("codex-{version}")).unwrap();
    std::mem::forget(staging);
    journal
}

fn installed(home: &Home) -> (String, std::path::PathBuf) {
    (
        home.record("codex").unwrap().unwrap().asset,
        fs::read_link(home.bin().join("codex")).unwrap(),
    )
}

#[test]
fn a_step_can_register_a_linked_or_nested_launcher_entry() {
    for (taken, relative, id) in [
        ("codex.desktop", "codex.desktop", "codex.desktop"),
        ("maker/codex.desktop", "maker/codex.desktop", "maker-codex.desktop"),
        ("maker", "maker/codex.desktop", "maker-codex.desktop"),
    ] {
        let dir = TempDir::new().unwrap();
        let home = Home::at(dir.path());
        let lock = home.lock().unwrap();
        let mut journal = install(&home, &lock, "1", &Output::Discard);
        journal
            .take_for_step(&format!(".local/share/applications/{taken}"))
            .unwrap();
        let entry = home.applications().join(relative);
        fs::create_dir_all(entry.parent().unwrap()).unwrap();
        let source = home.app("codex").join("codex.desktop");
        fs::write(
            &source,
            "[Desktop Entry]\nType=Application\nName=Codex\nExec=codex %u\nMimeType=x-scheme-handler/codex;\n",
        )
        .unwrap();
        std::os::unix::fs::symlink(source, entry).unwrap();
        journal.commit(&mut record("1")).unwrap();
        let cache = fs::read_to_string(home.applications().join("mimeinfo.cache")).unwrap();
        assert!(cache.contains(&format!("x-scheme-handler/codex={id};")), "{cache}");
    }
}

#[test]
fn a_committed_install_keeps_no_journal_nor_anything_set_aside() {
    let dir = TempDir::new().unwrap();
    let home = Home::at(dir.path());
    let lock = home.lock().unwrap();
    let out1 = Output::Discard;
    install(&home, &lock, "1", &out1).commit(&mut record("1")).unwrap();
    let out2 = Output::Discard;
    install(&home, &lock, "2", &out2).commit(&mut record("2")).unwrap();
    assert_eq!(installed(&home), ("codex-2".into(), home.app("codex").join("codex-2")));
    let mut names: Vec<_> = fs::read_dir(home.apps())
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    names.retain(|n| !n.to_string_lossy().starts_with(".staging-"));
    names.sort();
    assert_eq!(names, [".lock", "codex"]);
    let bin: Vec<_> = fs::read_dir(home.bin())
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(bin, ["codex"]);
}

#[test]
fn an_update_that_drops_the_launcher_unregisters_its_links() {
    let dir = TempDir::new().unwrap();
    let home = Home::at(dir.path());
    let lock = home.lock().unwrap();
    let out = Output::Discard;
    let entry = "[Desktop Entry]\nType=Application\nName=Codex\nExec=codex %u\nMimeType=x-scheme-handler/codex;\n";
    let files = crate::launcher::files(&home, "codex", entry.into(), vec![]);
    let mut first = install(&home, &lock, "1", &out);
    first.take(".local/share/applications/codex.desktop").unwrap();
    crate::launcher::write(&home, &files).unwrap();
    first.commit(&mut record("1")).unwrap();
    let registered = || {
        fs::read_to_string(home.applications().join("mimeinfo.cache"))
            .unwrap()
            .contains("codex.desktop")
    };
    assert!(registered());
    let mut journal = install(&home, &lock, "2", &out);
    journal.take(".local/share/applications/codex.desktop").unwrap();
    journal.commit(&mut record("2")).unwrap();
    assert!(!registered());
}

#[test]
fn an_install_dropped_before_its_record_puts_back_the_folder_and_the_link() {
    let dir = TempDir::new().unwrap();
    let home = Home::at(dir.path());
    let lock = home.lock().unwrap();
    let out1 = Output::Discard;
    install(&home, &lock, "1", &out1).commit(&mut record("1")).unwrap();
    let out2 = Output::Discard;
    drop(install(&home, &lock, "2", &out2));
    assert_eq!(installed(&home), ("codex-1".into(), home.app("codex").join("codex-1")));
    assert!(home.app("codex").join("codex-1").is_file());
}

#[test]
fn an_install_stopped_after_its_link_changed_is_put_back_by_the_next_lock() {
    let dir = TempDir::new().unwrap();
    let home = Home::at(dir.path());
    let out1 = Output::Discard;
    let out2 = Output::Discard;
    {
        let lock = home.lock().unwrap();
        install(&home, &lock, "1", &out1).commit(&mut record("1")).unwrap();
        std::mem::forget(install(&home, &lock, "2", &out2));
    }
    drop(home.lock().unwrap());
    assert_eq!(installed(&home), ("codex-1".into(), home.app("codex").join("codex-1")));
    assert!(home.app("codex").join("codex-1").is_file());
    assert!(!home.bin().join(".codex.crowbar-install-backup").exists());
    let other = dir.path().join("other");
    fs::create_dir_all(&other).unwrap();
    let home = Home::at(&other);
    let out3 = Output::Discard;
    {
        let lock = home.lock().unwrap();
        std::mem::forget(install(&home, &lock, "1", &out3));
    }
    drop(home.lock().unwrap());
    assert!(!home.app("codex").exists());
    assert!(fs::symlink_metadata(home.bin().join("codex")).is_err());
}

#[test]
fn an_install_stopped_after_its_record_keeps_it_and_clears_what_was_set_aside() {
    let dir = TempDir::new().unwrap();
    let home = Home::at(dir.path());
    {
        let lock = home.lock().unwrap();
        let out1 = Output::Discard;
        install(&home, &lock, "1", &out1).commit(&mut record("1")).unwrap();
        let out2 = Output::Discard;
        let mut journal = install(&home, &lock, "2", &out2);
        journal.state.clean_up_fails = true;
        journal.commit(&mut record("2")).unwrap();
        assert!(home.apps().join(".backup-codex").exists());
    }
    drop(home.lock().unwrap());
    assert_eq!(installed(&home), ("codex-2".into(), home.app("codex").join("codex-2")));
    assert!(!home.apps().join(".backup-codex").exists());
    assert!(!home.bin().join(".codex.crowbar-install-backup").exists());
    assert!(!home.apps().join(".journal-codex.json").exists());
}

#[test]
fn a_journal_that_names_a_path_no_install_takes_is_not_followed() {
    let dir = TempDir::new().unwrap();
    let home = Home::at(dir.path());
    fs::write(dir.path().join(".bashrc"), "mine").unwrap();
    let lock = home.lock().unwrap();
    let out = Output::Discard;
    let mut journal = Journal::begin(&home, "codex", &lock, &out).unwrap();
    assert!(journal.take(".bashrc").is_err());
    assert!(journal.take(".local/bin/../../.bashrc").is_err());
    drop(journal);
    let written = Written {
        step: None,
        id: "x".into(),
        entries: vec![Entry {
            path: ".bashrc".into(),
            had: false,
            by_step: false,
        }],
    };
    fs::write(
        home.apps().join(".journal-codex.json"),
        serde_json::to_string(&written).unwrap(),
    )
    .unwrap();
    drop(lock);
    drop(home.lock().unwrap());
    assert_eq!(fs::read_to_string(dir.path().join(".bashrc")).unwrap(), "mine");
}

/// Writes a journal by hand, as a run stopped partway would leave it.
fn left(home: &Home, id: &str, entries: &[(&str, bool)]) {
    let written = Written {
        step: None,
        id: id.into(),
        entries: entries
            .iter()
            .map(|(path, had)| Entry {
                path: path.to_string(),
                had: *had,
                by_step: false,
            })
            .collect(),
    };
    fs::create_dir_all(home.apps()).unwrap();
    fs::write(
        home.apps().join(".journal-codex.json"),
        serde_json::to_string(&written).unwrap(),
    )
    .unwrap();
}

#[test]
fn a_path_with_a_dot_part_or_at_another_depth_is_not_taken() {
    for path in [
        ".local/bin/.",
        ".local/bin/..",
        ".local/bin",
        ".local//bin/x",
        ".local/bin/x/y",
        ".local/./bin/x",
    ] {
        assert!(taken(path, false).is_none(), "{path}");
    }
    assert!(taken(".local/bin/codex", false).is_some());
    let dir = TempDir::new().unwrap();
    let home = Home::at(dir.path());
    fs::create_dir_all(home.bin()).unwrap();
    fs::write(home.bin().join("other"), "someone's").unwrap();
    left(&home, "x", &[(".local/bin/.", false), (".local/bin/..", false)]);
    drop(home.lock().unwrap());
    assert_eq!(fs::read_to_string(home.bin().join("other")).unwrap(), "someone's");
}

#[test]
fn a_stale_set_aside_copy_goes_before_the_journal_names_the_path() {
    let dir = TempDir::new().unwrap();
    let home = Home::at(dir.path());
    fs::create_dir_all(home.bin()).unwrap();
    std::os::unix::fs::symlink("current", home.bin().join("codex")).unwrap();
    std::os::unix::fs::symlink("stale", home.bin().join(".codex.crowbar-install-backup")).unwrap();
    let out = Output::Discard;
    {
        let lock = home.lock().unwrap();
        let mut journal = Journal::begin(&home, "codex", &lock, &out).unwrap();
        journal.state.stop_after_naming = true;
        assert!(journal.take(".local/bin/codex").is_err());
        std::mem::forget(journal);
    }
    drop(home.lock().unwrap());
    assert_eq!(fs::read_link(home.bin().join("codex")).unwrap(), Path::new("current"));
    assert!(fs::symlink_metadata(home.bin().join(".codex.crowbar-install-backup")).is_err());
}

#[test]
fn a_journal_with_no_id_is_undone_even_beside_a_record_with_none() {
    let dir = TempDir::new().unwrap();
    let home = Home::at(dir.path());
    {
        let lock = home.lock().unwrap();
        let out = Output::Discard;
        install(&home, &lock, "1", &out).commit(&mut record("1")).unwrap();
    }
    let mut old = record("1");
    old.install_id = String::new();
    home.write_record("codex", &old).unwrap();
    std::os::unix::fs::symlink(
        home.app("codex").join("codex-1"),
        home.bin().join(".codex.crowbar-install-backup"),
    )
    .unwrap();
    fs::remove_file(home.bin().join("codex")).unwrap();
    std::os::unix::fs::symlink(home.app("codex").join("codex-2"), home.bin().join("codex")).unwrap();
    left(&home, "", &[(".local/bin/codex", true)]);
    drop(home.lock().unwrap());
    assert_eq!(
        fs::read_link(home.bin().join("codex")).unwrap(),
        home.app("codex").join("codex-1")
    );
}

#[test]
fn a_command_of_the_person_s_own_put_where_a_stopped_install_linked_stays() {
    let dir = TempDir::new().unwrap();
    let home = Home::at(dir.path());
    fs::create_dir_all(home.bin()).unwrap();
    fs::write(home.bin().join("codex"), "the person's own").unwrap();
    left(&home, "x", &[(".local/bin/codex", false)]);
    drop(home.lock().unwrap());
    assert_eq!(
        fs::read_to_string(home.bin().join("codex")).unwrap(),
        "the person's own"
    );
}

#[test]
fn what_cannot_be_put_back_keeps_the_journal_and_the_next_lock_finishes() {
    let dir = TempDir::new().unwrap();
    let home = Home::at(dir.path());
    let out1 = Output::Discard;
    let out2 = Output::Discard;
    {
        let lock = home.lock().unwrap();
        install(&home, &lock, "1", &out1).commit(&mut record("1")).unwrap();
        std::mem::forget(install(&home, &lock, "2", &out2));
    }
    let away = dir.path().join("bin-away");
    fs::rename(home.bin(), &away).unwrap();
    std::os::unix::fs::symlink(&away, home.bin()).unwrap();
    {
        let lock = home.lock().unwrap();
        assert!(home.apps().join(".journal-codex.json").exists());
        let out3 = Output::Discard;
        let error = Journal::begin(&home, "codex", &lock, &out3).err().unwrap();
        assert!(error.contains("is kept until it can be"), "{error}");
    }
    assert!(home.record("codex").unwrap().is_none());
    assert!(home.backup("codex").join(INSTALL_RECORD).exists());
    fs::create_dir_all(home.app("tool")).unwrap();
    home.write_record("tool", &record("t")).unwrap();
    drop(home.lock().unwrap());
    assert!(home.backup("codex").join(INSTALL_RECORD).exists());
    assert!(home.app("codex").is_dir());
    assert!(home.installed().unwrap().contains_key("tool"));
    fs::remove_file(home.bin()).unwrap();
    fs::rename(&away, home.bin()).unwrap();
    drop(home.lock().unwrap());
    assert!(!home.apps().join(".journal-codex.json").exists());
    assert_eq!(installed(&home), ("codex-1".into(), home.app("codex").join("codex-1")));
    assert!(!home.bin().join(".codex.crowbar-install-backup").exists());
}

#[test]
fn what_a_step_left_running_past_the_wait_keeps_the_journal_and_nothing_is_put_back() {
    let dir = TempDir::new().unwrap();
    let home = Home::at(dir.path());
    let mut sleeper;
    {
        let lock = home.lock().unwrap();
        let out = Output::Discard;
        let mut journal = Journal::begin(&home, "codex", &lock, &out).unwrap();
        journal.take_for_step(".local/share/codex").unwrap();
        fs::create_dir_all(home.root().join(".local/share/codex")).unwrap();
        sleeper = std::process::Command::new("sleep")
            .arg("30")
            .env(crate::step::MARKER, journal.id())
            .spawn()
            .unwrap();
        crate::step::wait_until_marked(sleeper.id(), journal.id());
        journal.state.stop_wait = std::time::Duration::ZERO;
        drop(journal);
        assert!(home.apps().join(".journal-codex.json").exists());
        assert!(
            home.root().join(".local/share/codex").is_dir(),
            "nothing is put back yet"
        );
    }
    drop(home.lock().unwrap());
    assert!(sleeper.wait().unwrap().code().is_none());
    assert!(!home.root().join(".local/share/codex").exists());
    assert!(!home.apps().join(".journal-codex.json").exists());
}

#[test]
fn a_launcher_path_is_taken_only_as_a_file_at_its_own_depth() {
    for path in [
        ".local/share/applications/t3-code.desktop",
        ".local/share/icons/t3-code.png",
        ".local/share/icons/hicolor/64x64/apps/t3-code.png",
        ".config/crowbaros/recipes/website-example.org.toml",
        ".config/crowbaros/recipes/website-example.org.png",
    ] {
        assert_eq!(taken(path, false), Some(Taken::Launcher), "{path}");
    }
    for path in [
        ".local/share/applications/.",
        ".local/share/icons/.",
        ".local/share/icons/hicolor",
        ".local/share/icons/hicolor/64x64",
        ".local/share/icons/hicolor/64x64/apps",
        ".local/share/applications",
        ".config/crowbaros/recipes",
        ".config/crowbaros/recipes/more/website-example.org.toml",
        ".config/crowbaros/settings.toml",
    ] {
        assert_eq!(taken(path, false), None, "{path}");
    }
    let dir = TempDir::new().unwrap();
    let home = Home::at(dir.path());
    let apps = home.icons().join("hicolor/64x64/apps");
    fs::create_dir_all(&apps).unwrap();
    fs::write(apps.join("other.png"), "another app's").unwrap();
    fs::create_dir_all(home.applications()).unwrap();
    fs::write(home.applications().join("other.desktop"), "another app's").unwrap();
    left(
        &home,
        "x",
        &[
            (".local/share/icons/hicolor", false),
            (".local/share/icons/.", false),
            (".local/share/applications/.", false),
        ],
    );
    drop(home.lock().unwrap());
    assert_eq!(fs::read_to_string(apps.join("other.png")).unwrap(), "another app's");
    assert!(home.applications().join("other.desktop").exists());
}
