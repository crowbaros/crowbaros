use super::*;
use crate::vendor_apps::recipe::Places;
use std::path::{Path, PathBuf};

fn recipes() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("recipes")
}

#[test]
fn an_entry_in_the_home_is_the_app_s_whose_record_lists_it_and_no_other_s() {
    let dir = tempfile::tempdir().unwrap();
    let machine = Machine {
        home: dir.path().into(),
        system: dir.path().join("system"),
    };
    let entry = "signal.desktop";
    let write = |file: PathBuf, text: &str| {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    let owner = || machine.app_of_entry(entry);
    let lists = r#"{"origin": "github:example/signal", "desktop": [".local/share/applications/signal.desktop"]}"#;
    write(machine.install_record("signal"), lists);
    assert_eq!(owner(), None, "the system's entry is a package's");
    write(
        dir.path().join(".local/share/applications").join(entry),
        "[Desktop Entry]\n",
    );
    assert_eq!(owner().as_deref(), Some("signal"));
    for record in ["{}", r#"{"desktop": [".local/share/icons/signal.desktop"]}"#, "broken"] {
        write(machine.install_record("signal"), record);
        assert_eq!(owner(), None, "{record}");
    }
    write(dir.path().join("system/var/db/xbps/.signal-files.plist"), "");
    assert_eq!(owner(), None, "a Void app of the same name brings none to the home");
    assert_eq!(machine.app_of_entry("../signal.desktop"), None);
}

#[test]
fn an_app_is_there_once_its_record_is() {
    let dir = tempfile::tempdir().unwrap();
    let places = Places {
        person: dir.path().join("person"),
        shipped: recipes(),
    };
    let machine = Machine {
        home: dir.path().into(),
        system: dir.path().join("system"),
    };
    let present = || -> Vec<String> {
        let (apps, _) = read(&places, &machine);
        apps.into_iter()
            .filter(|app| app.present)
            .map(|app| app.found.name)
            .collect()
    };
    let folder = dir.path().join(APPS_FOLDER).join("codex");
    std::fs::create_dir_all(folder.join("bin")).unwrap();
    assert_eq!(present(), [""; 0]);
    std::fs::write(folder.join(INSTALL_RECORD), "{}").unwrap();
    assert_eq!(present(), ["codex"]);
}

#[test]
fn an_app_of_void_s_packages_is_there_once_its_own_package_is() {
    let dir = tempfile::tempdir().unwrap();
    let places = Places {
        person: dir.path().join("person"),
        shipped: dir.path().join("shipped"),
    };
    let machine = Machine {
        home: dir.path().join("home"),
        system: dir.path().join("system"),
    };
    std::fs::create_dir_all(&places.shipped).unwrap();
    let recipe = "description = \"One\"\n[void]\npackages = [\"one\", \"more\"]\nservices = [\"oned\"]\n";
    std::fs::write(places.shipped.join("app.toml"), recipe).unwrap();
    let is_present = || read(&places, &machine).0[0].present;
    let packages = machine.system.join("var/db/xbps");
    std::fs::create_dir_all(&packages).unwrap();
    std::fs::write(packages.join(".more-files.plist"), "").unwrap();
    assert!(!is_present());
    std::fs::write(packages.join(".one-files.plist"), "").unwrap();
    assert!(is_present());

    let on = machine.system.join("var/service");
    std::fs::create_dir_all(&on).unwrap();
    std::os::unix::fs::symlink(dir.path().join("sv/oned"), on.join("oned")).unwrap();
    assert!(!machine.service_is_on("oned"), "its package is gone");
    std::fs::create_dir_all(dir.path().join("sv/oned")).unwrap();
    assert!(machine.service_is_on("oned"));
}

#[cfg(feature = "icons")]
#[test]
fn an_app_s_icon_is_a_file_of_its_name_beside_its_recipe_and_never_a_link() {
    let dir = tempfile::tempdir().unwrap();
    let person = dir.path().join("person");
    std::fs::create_dir_all(&person).unwrap();
    std::fs::copy(recipes().join("codex.toml"), person.join("codex.toml")).unwrap();
    let places = Places {
        person: person.clone(),
        shipped: recipes(),
    };
    let machine = Machine::of(dir.path().into());
    let icon = || {
        let (apps, _) = read(&places, &machine);
        let app = apps.iter().find(|app| app.found.name == "codex").unwrap();
        let drawn = app.draw_icon(48);
        assert_eq!(app.icon_file().is_some(), drawn.is_some());
        drawn
    };
    assert_eq!(icon(), None);
    std::os::unix::fs::symlink(recipes().join("codex.svg"), person.join("codex.svg")).unwrap();
    assert_eq!(icon(), None);
    std::fs::copy(recipes().join("ghostty.png"), person.join("real.png")).unwrap();
    std::os::unix::fs::symlink("real.png", person.join("codex.png")).unwrap();
    assert_eq!(icon(), None);
    std::fs::rename(person.join("real.png"), person.join("codex.png")).unwrap();
    assert!(icon().is_some());
}

#[test]
fn an_app_of_void_s_packages_has_the_icon_base_ships_of_its_own_package_unless_its_recipe_has_one() {
    let dir = tempfile::tempdir().unwrap();
    let (shipped, void_apps) = (dir.path().join("shipped"), dir.path().join("void-apps"));
    std::fs::create_dir_all(&shipped).unwrap();
    std::fs::create_dir_all(void_apps.join("icons")).unwrap();
    std::fs::copy(recipes().join("codex.toml"), shipped.join("codex.toml")).unwrap();
    let recipe = "description = \"Notes\"\n[void]\npackages = [\"Notes-Desktop\", \"more\"]\n";
    std::fs::write(shipped.join("notes.toml"), recipe).unwrap();
    let machine = Machine::of(dir.path().into());
    let icon = |name: &str| {
        let apps = read_shipped(&shipped, &machine, |_| false);
        let app = apps.iter().find(|app| app.found.name == name).unwrap();
        app.icon_file_with(&void_apps)
    };
    for other in ["codex.png", "notes.png", "more.png", "Notes-Desktop--second.png"] {
        std::fs::write(void_apps.join("icons").join(other), "").unwrap();
    }
    assert_eq!((icon("notes"), icon("codex")), (None, None));
    let packages = void_apps.join("icons/Notes-Desktop.png");
    std::os::unix::fs::symlink("more.png", &packages).unwrap();
    assert_eq!(icon("notes"), None, "a link counts as none");
    std::fs::remove_file(&packages).unwrap();
    std::fs::write(&packages, "").unwrap();
    assert_eq!((icon("notes"), icon("codex")), (Some(packages), None));
    let own = shipped.join("notes.svg");
    std::fs::write(&own, "").unwrap();
    assert_eq!(icon("notes"), Some(own));
}

#[test]
fn the_shipped_recipes_are_read_alone_but_for_those_left_out_and_a_refused_one() {
    let dir = tempfile::tempdir().unwrap();
    let shipped = dir.path().join("shipped");
    std::fs::create_dir_all(&shipped).unwrap();
    for name in ["codex.toml", "docker.toml", "slack.toml", "vivaldi.toml", "zed.toml"] {
        std::fs::copy(recipes().join(name), shipped.join(name)).unwrap();
    }
    std::fs::write(shipped.join("broken.toml"), "not valid = [").unwrap();
    let machine = Machine::of(dir.path().into());
    let apps = read_shipped(&shipped, &machine, |name| name == "slack");
    let told: Vec<_> = apps
        .iter()
        .map(|app| (app.found.name.as_str(), app.makers_entry_id()))
        .collect();
    let entries = [
        ("codex", None),
        ("docker", None),
        ("vivaldi", Some("vivaldi-stable.desktop")),
        ("zed", Some("dev.zed.Zed.desktop")),
    ];
    assert_eq!(told, entries);
    assert!(read_shipped(&dir.path().join("gone"), &machine, |_| false).is_empty());
}
