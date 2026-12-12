// SPDX-License-Identifier: MIT

use super::*;

fn derived(id: &str, parent: &str) -> Value {
    json!({
        "schema_version": 2, "id": id, "name": id, "version": "1.0.0",
        "extends": { "id": parent, "version": "1.0.0", "variant": "dark" },
        "default_variant": "dark", "variants": { "dark": {} }
    })
}

fn install(root: &Path, catalog: &mut LocalCatalog, value: &Value) -> PathBuf {
    let id = value["id"].as_str().unwrap();
    let version = value["version"].as_str().unwrap();
    let path = root.join(format!("{id}-{version}"));
    fs::create_dir(&path).unwrap();
    write(&path, value);
    catalog.insert((id.into(), version.into()), path.clone());
    path
}

#[test]
fn a_file_and_its_sibling_overlay_family_defaults_on_one_pinned_ancestor() {
    let dir = tempfile::tempdir().unwrap();
    let mut catalog = LocalCatalog::new();
    let mut base = harbor();
    base["variants"]["other"] = base["variants"]["dark"].clone();
    base["variants"]["other"]["appearance"] = json!("light");
    base["default_variant"] = json!("other");
    install(dir.path(), &mut catalog, &base);
    let mut middle = derived("harbor", "harbor");
    middle["version"] = json!("1.0.0+local");
    middle["defaults"] = json!({"colors":{"text":"#010203"}});
    middle["variants"]["dark"]["colors"] = json!({"text":"#112233","focus":"#334455"});
    install(dir.path(), &mut catalog, &middle);
    let mut child = derived("amber", "harbor");
    child["extends"]["version"] = middle["version"].clone();
    child["defaults"] = json!({"colors":{"accent":"#abcdef","focus":"#ffb454"}});
    child["variants"]["dark"] = json!({"file":"night.json"});
    child["variants"]["paper"] = json!({"appearance":"warm-paper"});
    let path = install(dir.path(), &mut catalog, &child);
    fs::create_dir(path.join("variants")).unwrap();
    let file = path.join("variants/night.json");
    let patch = json!({"colors":{"accent":"#aabbcc","ansi":vec!["#445566";16]}});
    fs::write(&file, patch.to_string()).unwrap();

    let family = resolve_bundle(&path, &catalog).unwrap();
    assert_eq!(family.report.variants, ["dark", "paper"]);
    let night = &family.variants["dark"];
    let paper = &family.variants["paper"];
    assert_eq!(night.appearance, Appearance::Dark);
    assert_eq!(night.colors.canvas, 0x101820);
    assert_eq!(night.colors.text, 0x112233);
    assert_eq!(night.colors.focus, 0xffb454);
    assert_eq!(night.colors.accent, 0xaabbcc);
    assert_eq!(night.colors.ansi, [0x445566; 16]);
    assert_eq!(paper.colors.accent, 0xabcdef);
    assert_eq!(paper.colors.ansi[0], 0x101820);
    assert_eq!(paper.appearance, Appearance::WarmPaper);
    assert_eq!(fs::read_to_string(file).unwrap(), patch.to_string());
    for original in [base, middle, child] {
        let key = (
            original["id"].as_str().unwrap().into(),
            original["version"].as_str().unwrap().into(),
        );
        assert_eq!(
            fs::read(catalog[&key].join("theme.json")).unwrap(),
            serde_json::to_vec(&original).unwrap()
        );
    }
}

#[test]
fn a_missing_or_mislabeled_ancestor_names_the_exact_pin_without_searching_siblings() {
    let dir = tempfile::tempdir().unwrap();
    let mut catalog = LocalCatalog::new();
    let child = install(dir.path(), &mut catalog, &derived("leaf", "middle"));
    let middle = install(dir.path(), &mut catalog, &derived("middle", "harbor"));
    write(dir.path(), &harbor());
    let key = ("harbor".into(), "1.0.0".into());
    for wrong in [None, Some(dir.path().join("absent")), Some(middle)] {
        if let Some(path) = wrong {
            catalog.insert(key.clone(), path);
        }
        let error = resolve_bundle(&child, &catalog).unwrap_err();
        assert!(error.to_string().contains("harbor@1.0.0 (dark)"), "{error}");
    }
    catalog.insert(key, dir.path().into());
    assert!(resolve_bundle(&child, &catalog).is_ok());
}

#[test]
fn cycles_are_detected_by_release_even_when_the_variant_changes() {
    let dir = tempfile::tempdir().unwrap();
    let mut catalog = LocalCatalog::new();
    let first = install(dir.path(), &mut catalog, &derived("first", "second"));
    let mut second = derived("second", "first");
    second["extends"]["variant"] = json!("other");
    install(dir.path(), &mut catalog, &second);
    let err = resolve_bundle(&first, &catalog).unwrap_err();
    assert!(err.to_string().contains("cycle"), "{err}");
}

#[test]
fn depth_and_total_work_have_independent_inclusive_limits() {
    let dir = tempfile::tempdir().unwrap();
    let mut catalog = LocalCatalog::new();
    let mut leaf = install(dir.path(), &mut catalog, &harbor());
    let mut parent = "harbor".to_owned();
    for index in 1..=8 {
        let id = format!("layer-{index}");
        leaf = install(dir.path(), &mut catalog, &derived(&id, &parent));
        parent = id;
        if index == 7 {
            assert!(resolve_bundle(&leaf, &catalog).is_ok());
        }
    }
    assert!(
        resolve_bundle(&leaf, &catalog)
            .unwrap_err()
            .to_string()
            .contains("depth")
    );

    let mut parent = "harbor".to_owned();
    for index in 1..=6 {
        let id = format!("wide-{index}");
        let mut layer = derived(&id, &parent);
        for n in 1..MAX_ITEMS {
            layer["variants"][format!("v{n}")] = json!({});
        }
        if index == 6 {
            layer["variants"].as_object_mut().unwrap().remove("v1");
            write(dir.path(), &layer);
            assert!(resolve_bundle(dir.path(), &catalog).is_ok());
            layer["variants"]["v1"] = json!({});
        }
        leaf = install(dir.path(), &mut catalog, &layer);
        parent = id;
    }
    assert!(resolve_bundle(&leaf, &catalog).unwrap_err().to_string().contains("96"));
}

#[test]
fn shipped_v1_and_legacy_custom_themes_keep_their_identity_tone_colors_and_order() {
    for id in crate::BUILTIN_THEME_IDS {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../base/desktop/themes")
            .join(id);
        let original = fs::read(path.join("theme.json")).unwrap();
        let expected: Theme = serde_json::from_slice(&original).unwrap();
        let resolved = resolve_bundle(&path, &LocalCatalog::new()).unwrap();
        assert_eq!(resolved.report.id, id);
        assert_eq!(resolved.name, expected.name);
        assert_eq!(resolved.report.default_variant, expected.appearance.as_str());
        assert_eq!(resolved.variants.len(), 1);
        let variant = &resolved.variants[expected.appearance.as_str()];
        assert_eq!(variant.appearance, expected.appearance);
        assert_eq!(variant.colors, expected.colors);
        assert_eq!(variant.wallpapers, expected.backgrounds);
        assert_eq!(variant.default_wallpaper.as_ref(), expected.backgrounds.first());
        assert_eq!(fs::read(path.join("theme.json")).unwrap(), original);
    }
    let temp = tempfile::tempdir().unwrap();
    let mut theme = serde_json::to_value(builtin::warm_paper()).unwrap();
    theme.as_object_mut().unwrap().remove("schema_version");
    theme["id"] = json!("private-paper");
    theme["name"] = json!("A paper study");
    theme["colors"]["accent"] = json!("ABCDE0");
    theme["backgrounds"] = json!(["z.png", "a.png"]);
    fs::create_dir(temp.path().join("backgrounds")).unwrap();
    for name in ["z.png", "a.png"] {
        png(&temp.path().join("backgrounds").join(name));
    }
    write(temp.path(), &theme);
    let custom = resolve_bundle(temp.path(), &LocalCatalog::new()).unwrap();
    assert_eq!(custom.report.id, "private-paper");
    assert_eq!(custom.name, "A paper study");
    assert_eq!(custom.variants["warm-paper"].colors.accent, 0xabcde0);
    assert_eq!(custom.variants["warm-paper"].wallpapers, ["z.png", "a.png"]);
}
