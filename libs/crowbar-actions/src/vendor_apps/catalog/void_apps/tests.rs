use super::*;
use crowbar_ipc::root_helper::misleads;
use proptest::prelude::*;
use serde_json::{Value, json};

fn row(package: &str, entry: &str, name: &str) -> Value {
    json!({
        "package": package,
        "pkgver": format!("{package}-1.0_1"),
        "entry": entry,
        "name": name,
        "line": "What it is",
        "categories": ["Graphics", "Qt"],
        "icon": format!("{package}.png"),
    })
}

fn read_text(text: &[u8]) -> VoidApps {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join(LIST), text).unwrap();
    read(folder.path())
}

fn read_rows(rows: &[Value]) -> VoidApps {
    read_text(
        json!({"schema": 1, "made": "2026-12-25", "apps": rows})
            .to_string()
            .as_bytes(),
    )
}

fn names<'a>(apps: &'a VoidApps, package: &str) -> Vec<&'a str> {
    apps.of(package).iter().map(|app| app.name.as_str()).collect()
}

#[test]
fn a_package_has_the_name_line_categories_and_icon_of_its_launcher_entry() {
    let folder = tempfile::tempdir().unwrap();
    let mut plain = row("yambar", "yambar.desktop", "Yambar");
    plain["icon"] = Value::Null;
    let list = json!({"schema": 1, "apps": [row("krita", "org.kde.krita.desktop", "Krita"), plain]});
    std::fs::write(folder.path().join(LIST), list.to_string()).unwrap();
    let apps = read(folder.path());
    assert_eq!(
        apps.of("krita"),
        [PackagedApp {
            entry: "org.kde.krita.desktop".into(),
            name: "Krita".into(),
            line: "What it is".into(),
            categories: vec!["Graphics".into(), "Qt".into()],
            icon: Some(folder.path().join("icons/krita.png")),
        }]
    );
    assert_eq!(apps.of("yambar")[0].icon, None);
    assert_eq!(apps.of("krita-devel"), []);
}

#[test]
fn a_file_that_is_missing_or_broken_names_nothing() {
    let folder = tempfile::tempdir().unwrap();
    assert_eq!(read(&folder.path().join("gone")), VoidApps::default());
    assert_eq!(read(folder.path()), VoidApps::default());

    let whole = json!({"schema": 1, "apps": [row("krita", "krita.desktop", "Krita")]}).to_string();
    assert_eq!(names(&read_text(whole.as_bytes()), "krita"), ["Krita"]);
    let padded = |bytes: usize| whole.clone() + &" ".repeat(bytes - whole.len());
    let most = usize::try_from(MOST_BYTES).unwrap();
    assert_eq!(names(&read_text(padded(most).as_bytes()), "krita"), ["Krita"]);
    for broken in [
        padded(most + 1),
        whole.replace("\"schema\":1", "\"schema\":2"),
        whole[..whole.len() - 1].into(),
        "[]".into(),
        String::new(),
    ] {
        assert_eq!(read_text(broken.as_bytes()), VoidApps::default());
    }

    std::fs::write(folder.path().join("elsewhere.json"), &whole).unwrap();
    std::os::unix::fs::symlink("elsewhere.json", folder.path().join(LIST)).unwrap();
    assert_eq!(read(folder.path()), VoidApps::default());
}

#[test]
fn a_row_that_is_not_as_it_should_be_leaves_the_others() {
    for (key, bad) in [
        ("package", "../krita".into()),
        ("entry", "org/krita.desktop".into()),
        ("entry", "krita".into()),
        ("name", " ".into()),
        ("name", "Kri\u{1b}[2Jta".into()),
        ("name", "K".repeat(MOST_NAME + 1)),
        ("line", "Paint\nand more".into()),
        ("line", "l".repeat(MOST_LINE + 1)),
    ] {
        let mut unsound = row("krita", "krita.desktop", "Krita");
        unsound[key] = json!(bad);
        let apps = read_rows(&[unsound, row("gimp", "gimp.desktop", "GIMP")]);
        assert_eq!(names(&apps, "gimp"), ["GIMP"], "{key} {bad:?}");
        assert_eq!(apps.0.len(), 1, "{key} {bad:?}");
    }
    for icon in [
        "../../etc/passwd",
        "/etc/passwd",
        "../b.png",
        "a/b.png",
        "a.png/",
        "..",
        "",
        "a\nb.png",
        ".a.png",
        ".png",
        "a.svg",
        "a",
    ] {
        let mut elsewhere = row("krita", "krita.desktop", "Krita");
        elsewhere["icon"] = json!(icon);
        let apps = read_rows(&[elsewhere]);
        assert_eq!(names(&apps, "krita"), ["Krita"], "{icon:?}");
        assert_eq!(apps.of("krita")[0].icon, None, "{icon:?}");
    }
}

#[test]
fn a_row_with_a_character_that_draws_nothing_or_turns_text_round_is_passed_over() {
    for c in [
        '\u{200b}',
        '\u{202e}',
        '\u{2066}',
        '\u{2028}',
        '\u{2029}',
        '\u{2800}',
        '\u{3164}',
        '\u{e0000}',
        '\u{e0041}',
        '\u{e0fff}',
    ] {
        for (key, text) in [("name", "Kri_ta"), ("line", "Paint_ing"), ("entry", "kri_ta.desktop")] {
            let mut unsound = row("krita", "krita.desktop", "Krita");
            unsound[key] = json!(text.replace('_', &c.to_string()));
            let apps = read_rows(&[unsound, row("gimp", "gimp.desktop", "GIMP")]);
            assert_eq!((names(&apps, "gimp"), apps.0.len()), (vec!["GIMP"], 1), "{key} {c:?}");
        }
        let mut unsound = row("krita", "krita.desktop", "Krita");
        unsound["categories"] = json!(["Graphics", format!("Q{c}t")]);
        assert_eq!(read_rows(&[unsound]), VoidApps::default(), "{c:?}");
        let mut unseen = row("krita", "krita.desktop", "Krita");
        unseen["icon"] = json!(format!("kri{c}ta.png"));
        assert_eq!(read_rows(&[unseen]).of("krita")[0].icon, None, "{c:?}");
    }
}

#[test]
fn a_package_with_several_apps_is_known_by_the_one_it_is_named_for() {
    for (package, others, first) in [
        ("kmail", [("org.kde.ktnef", "KTnef")], ("org.kde.kmail2", "KMail")),
        (
            "quodlibet",
            [("io.github.quodlibet.ExFalso", "Ex Falso")],
            ("io.github.quodlibet.QuodLibet", "Quod Libet"),
        ),
        (
            "Thunar",
            [("thunar-bulk-rename", "Bulk Rename")],
            ("thunar", "Thunar File Manager"),
        ),
        (
            "pcmanfm-qt",
            [("pcmanfm-qt-desktop-pref", "Desktop")],
            ("pcmanfm-qt", "PCManFM-Qt File Manager"),
        ),
        (
            "hplip-gui",
            [("hp-uiscan", "hp-uiscan")],
            ("hplip", "HP Device Manager"),
        ),
        (
            "nextcloud-client",
            [("nextcloud-kwallet", "Nextcloud Desktop - use kwallet")],
            ("com.nextcloud.desktopclient.nextcloud", "Nextcloud Desktop"),
        ),
    ] {
        let entry = |(id, name): (&str, &str)| row(package, &format!("{id}.desktop"), name);
        let mut rows = vec![entry(first)];
        rows.extend(others.map(entry));
        for _ in 0..2 {
            let apps = read_rows(&rows);
            let (known_by, others) = apps.known_by(package);
            assert_eq!(known_by.unwrap().name, first.1, "{package}");
            assert_eq!(others.len(), rows.len() - 1, "{package}");
            rows.reverse();
        }
    }
}

#[test]
fn a_collection_is_known_by_none_of_its_apps_and_a_lone_app_whatever_its_name_names_its_package() {
    let apps = read_rows(&[
        row("puzzles", "puzzles-map.desktop", "Map"),
        row("puzzles", "puzzles-net.desktop", "Net"),
        row("sgt-map", "map.desktop", "Chart"),
    ]);
    let (known_by, others) = apps.known_by("puzzles");
    assert_eq!((known_by, others.len()), (None, 2));
    let (known_by, others) = apps.known_by("sgt-map");
    assert_eq!((known_by.unwrap().name.as_str(), others.len()), ("Chart", 0));
    assert_eq!(apps.known_by("gone"), (None, &[][..]));
}

#[test]
fn a_package_is_found_by_the_name_of_any_app_in_it() {
    let apps = read_rows(&[
        row("calibre", "calibre-gui.desktop", "Calibre"),
        row("calibre", "calibre-ebook-viewer.desktop", "E-book viewer"),
        row("foliate", "foliate.desktop", "Foliate"),
    ]);
    let named = |query: &str| apps.named(query).into_iter().collect::<Vec<_>>();
    assert_eq!(named(" e-BOOK view "), ["calibre"]);
    assert_eq!(named("li"), ["calibre", "foliate"]);
    assert_eq!(named("What it is"), [""; 0]);
    assert_eq!(named("  "), [""; 0]);
}

proptest! {
    #[test]
    fn whatever_a_list_holds_an_app_read_from_it_has_plain_text_and_its_icon_in_the_folder(
        package in "[a-z./]{0,4}",
        texts in prop::collection::vec("[a-z \u{202e}\u{2800}\u{e0041}]{0,3}|.{0,8}", 4),
        entry in "([a-z\u{200b}]{1,3}|.{0,3})\\.desktop",
        icon in "[a-z./\\n\u{3164}]{0,4}(\\.png)?",
    ) {
        let folder = tempfile::tempdir().unwrap();
        let list = json!({"schema": 1, "apps": [{
            "package": package, "entry": entry, "name": texts[0], "line": texts[1],
            "categories": texts[2..], "icon": icon,
        }]});
        std::fs::write(folder.path().join(LIST), list.to_string()).unwrap();
        for app in read(folder.path()).of(&package) {
            prop_assert!(valid_id(&app.entry));
            prop_assert!(!app.name.trim().is_empty() && app.name.chars().count() <= MOST_NAME);
            prop_assert!(app.line.chars().count() <= MOST_LINE);
            let said = app.categories.iter().chain([&app.name, &app.line, &app.entry]);
            prop_assert!(!said.flat_map(|text| text.chars()).any(misleads));
            if let Some(icon) = &app.icon {
                let file = icon.file_name().unwrap().to_str().unwrap();
                prop_assert_eq!(icon, &folder.path().join(ICONS).join(file));
                prop_assert!(file.ends_with(".png") && !file.starts_with('.') && !file.contains(misleads));
            }
        }
    }
}
