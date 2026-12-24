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
    assert_eq!(paper.appearance, Appearance::Light);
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
    for id in crate::tests::SHIPPED_V1_IDS {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../base/desktop/themes")
            .join(id);
        let original = fs::read(path.join("theme.json")).unwrap();
        let expected: Theme = serde_json::from_slice(&original).unwrap();
        let resolved = resolve_bundle(&path, &LocalCatalog::new()).unwrap();
        assert_eq!(resolved.report.id, id);
        assert!(
            resolved.report.warnings.is_empty(),
            "{id}: {:?}",
            resolved.report.warnings
        );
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
    theme["appearance"] = json!("warm-paper");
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
    assert_eq!(custom.variants["light"].colors.accent, 0xabcde0);
    assert_eq!(custom.variants["light"].wallpapers, ["z.png", "a.png"]);
    assert_eq!(custom.flatten(&[]).err().unwrap().path(), "version");
}

#[test]
fn a_child_replaces_the_image_and_its_terms_together() {
    let dir = tempfile::tempdir().unwrap();
    let mut catalog = LocalCatalog::new();
    let mut base = harbor();
    base["wallpapers"] = json!({"bay":{"file":"bay.png","author":"Painter","license":"CC0"}});
    base["variants"]["dark"]["wallpapers"] = json!(["bay"]);
    base["variants"]["dark"]["default_wallpaper"] = json!("bay");
    let parent = install(dir.path(), &mut catalog, &base);
    fs::create_dir(parent.join("wallpapers")).unwrap();
    png(&parent.join("wallpapers/bay.png"));
    let mut child = derived("amber", "harbor");
    child["wallpapers"] = json!({"bay":{"file":"dusk.png","author":"New artist"}});
    let path = install(dir.path(), &mut catalog, &child);
    fs::create_dir(path.join("wallpapers")).unwrap();
    let replacement = path.join("wallpapers/dusk.png");
    RgbaImage::from_pixel(1, 1, Rgba([8, 9, 10, 255]))
        .save(&replacement)
        .unwrap();

    let resolved = resolve_bundle(&path, &catalog).unwrap();
    let bay = &resolved.wallpapers["bay"];
    assert_eq!(bay.bytes, fs::read(replacement).unwrap());
    assert_eq!(bay.attribution.author.as_deref(), Some("New artist"));
    assert!(bay.attribution.license.is_none());
    let flat = resolved.flatten(&["bay"]).unwrap();
    assert!(flat.wallpapers.is_empty());
    assert!(flat.manifest["variants"]["dark"].get("default_wallpaper").is_none());
}

#[test]
fn flattening_refuses_to_truncate_art_or_credits_and_never_assumes_common_terms() {
    let dir = tempfile::tempdir().unwrap();
    let mut catalog = LocalCatalog::new();
    let mut base = harbor();
    base["author"] = json!("Artist");
    base["license"] = json!("MIT");
    let ids: Vec<_> = (0..MAX_ITEMS).map(|n| format!("bay-{n}")).collect();
    for id in &ids {
        base["wallpapers"][id] = json!({"file":format!("{id}.png"),"credits":"Artist","license":"CC0"});
    }
    base["variants"]["dark"]["wallpapers"] = json!(ids);
    let parent = install(dir.path(), &mut catalog, &base);
    fs::create_dir(parent.join("wallpapers")).unwrap();
    for id in &ids {
        png(&parent.join(format!("wallpapers/{id}.png")));
    }
    let mut child = derived("amber", "harbor");
    child["author"] = json!("Designer");
    child["license"] = json!("CC0");
    child["wallpapers"] = json!({"new":{"file":"new.png","author":"Designer","license":"CC0"}});
    child["variants"]["dawn"] = json!({"wallpapers":["new"]});
    let path = install(dir.path(), &mut catalog, &child);
    fs::create_dir(path.join("wallpapers")).unwrap();
    png(&path.join("wallpapers/new.png"));
    let resolved = resolve_bundle(&path, &catalog).unwrap();
    let mut allowed: Vec<_> = ids.iter().map(String::as_str).collect();
    let flat = resolved.flatten(&allowed).unwrap();
    assert_eq!(flat.wallpapers.len(), MAX_ITEMS);
    assert!(flat.manifest.get("license").is_none());
    allowed.push("new");
    assert_eq!(resolved.flatten(&allowed).err().unwrap().path(), "wallpapers");

    child["credits"] = json!("x".repeat(128));
    write(&path, &child);
    let too_long = resolve_bundle(&path, &catalog).unwrap();
    assert_eq!(too_long.flatten(&[]).err().unwrap().path(), "credits");
}

#[test]
fn a_flat_draft_reloads_without_its_sources_and_keeps_only_permitted_art() {
    let source = tempfile::tempdir().unwrap();
    let mut catalog = LocalCatalog::new();
    let mut base = harbor();
    base["author"] = json!("Harbor Artists");
    base["license"] = json!("MIT");
    base["wallpapers"] = json!({
        "bay": {"file":"one.png","author":"Painter","license":"CC0"},
        "private": {"file":"two.png"},
        "unused": {"file":"three.png","author":"Painter","license":"CC0"}
    });
    base["variants"]["dark"]["wallpapers"] = json!(["bay", "private", "unused"]);
    base["variants"]["dark"]["default_wallpaper"] = json!("bay");
    let parent = install(source.path(), &mut catalog, &base);
    fs::create_dir(parent.join("wallpapers")).unwrap();
    for file in ["one.png", "two.png", "three.png"] {
        png(&parent.join("wallpapers").join(file));
    }
    let mut child = load("valid/harbor-amber/theme.json");
    child["author"] = json!("Amber Artists");
    child["license"] = json!("MIT");
    child["wallpapers"] = json!({"ship":{"file":"one.png","credits":"Designer","license":"CC0"}});
    child["defaults"] = json!({"wallpapers":["ship","bay"],"colors":{"line":"#789abc"}});
    child["variants"]["study"] = json!({"wallpapers":["private","bay","ship"],"default_wallpaper":"private"});
    let path = install(source.path(), &mut catalog, &child);
    fs::create_dir(path.join("wallpapers")).unwrap();
    RgbaImage::from_pixel(1, 1, Rgba([4, 5, 6, 255]))
        .save(path.join("wallpapers/one.png"))
        .unwrap();
    let resolved = resolve_bundle(&path, &catalog).unwrap();
    assert_eq!(resolved.variants["dark"].wallpapers, ["ship", "bay"]);
    assert_eq!(resolved.variants["dark"].default_wallpaper.as_deref(), Some("bay"));
    assert_ne!(resolved.wallpapers["ship"].bytes, resolved.wallpapers["bay"].bytes);
    source.close().unwrap();

    let flat = resolved.flatten(&["bay", "ship", "private", "unused"]).unwrap();
    assert!(flat.manifest.get("extends").is_none());
    assert!(flat.manifest.get("defaults").is_none());
    assert_eq!(flat.manifest["wallpapers"]["bay"]["author"], "Painter");
    assert_eq!(flat.manifest["wallpapers"]["ship"]["credits"], "Designer");
    assert!(flat.manifest["credits"].as_str().unwrap().contains("Harbor Artists"));
    assert_eq!(flat.wallpapers.len(), 2);
    let clean = tempfile::tempdir().unwrap();
    write(clean.path(), &flat.manifest);
    fs::create_dir(clean.path().join("wallpapers")).unwrap();
    for (file, bytes) in &flat.wallpapers {
        fs::write(clean.path().join("wallpapers").join(file), bytes).unwrap();
    }
    let standalone = resolve_bundle(clean.path(), &LocalCatalog::new()).unwrap();
    assert_eq!(standalone.report.id, resolved.report.id);
    assert_eq!(standalone.name, resolved.name);
    assert_eq!(standalone.report.default_variant, resolved.report.default_variant);
    assert_eq!(standalone.variants["dark"], resolved.variants["dark"]);
    assert_eq!(standalone.variants["study"].wallpapers, ["bay", "ship"]);
    assert_eq!(standalone.variants["study"].default_wallpaper, None);
    assert_eq!(standalone.variants["study"].colors, resolved.variants["study"].colors);
    for id in ["bay", "ship"] {
        assert_eq!(standalone.wallpapers[id].bytes, resolved.wallpapers[id].bytes);
    }
    assert!(resolved.flatten(&[]).unwrap().wallpapers.is_empty());
}

#[test]
fn a_private_palette_flattens_without_claiming_permission_to_publish() {
    let mut catalog = LocalCatalog::new();
    catalog.insert(("harbor".into(), "1.0.0".into()), fixture("valid/harbor"));
    let resolved = resolve_bundle(&fixture("valid/harbor-amber"), &catalog).unwrap();
    let flat = resolved.flatten(&[]).unwrap();
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &flat.manifest);
    let copy = resolve_bundle(dir.path(), &LocalCatalog::new()).unwrap();
    assert_eq!(copy.variants, resolved.variants);
    assert!(!copy.report.export_restrictions.is_empty());
}

#[test]
fn aggregate_image_limit_counts_previews_and_ancestor_bytes_before_decode() {
    let dir = tempfile::tempdir().unwrap();
    let mut catalog = LocalCatalog::new();
    let mut base = harbor();
    base["previews"] = json!({"one":{"file":"one.png"}});
    let parent = install(dir.path(), &mut catalog, &base);
    fs::create_dir(parent.join("previews")).unwrap();
    let preview = parent.join("previews/one.png");
    png(&preview);
    let mut child = derived("child", "harbor");
    child["wallpapers"] = json!({"first":{"file":"first.png"}, "last":{"file":"last.png"}});
    let path = install(dir.path(), &mut catalog, &child);
    fs::create_dir(path.join("wallpapers")).unwrap();
    let image = |name| {
        let file = path.join("wallpapers").join(name);
        png(&file);
        fs::File::options().write(true).open(file).unwrap()
    };
    image("first.png").set_len(crate::images::MAX_FILE).unwrap();
    let last = image("last.png");
    let size = crate::images::MAX_FILE - preview.metadata().unwrap().len();
    last.set_len(size).unwrap();
    assert!(resolve_bundle(&path, &catalog).is_ok());
    assert!(validate_bundle(&path, Some(&parent)).is_ok());
    last.set_len(size + 1).unwrap();
    let error = resolve_bundle(&path, &catalog).unwrap_err();
    assert_eq!(error.path(), "wallpapers.last.file");
    assert!(error.to_string().contains("chain"), "{error}");
    let validation = validate_bundle(&path, Some(&parent)).unwrap_err();
    assert_eq!(validation.path(), error.path());
    assert_eq!(validation.to_string(), error.to_string());

    let recipe = crate::artwork::Recipe::new(crate::artwork::Settings::default(), &builtin::nord().colors)
        .encode()
        .unwrap();
    child["wallpapers"]["scene"] = json!({"file":"ridge.cbart"});
    write(&path, &child);
    fs::write(path.join("wallpapers/ridge.cbart"), &recipe).unwrap();
    let remaining = size - recipe.len() as u64;
    last.set_len(remaining).unwrap();
    assert!(resolve_bundle(&path, &catalog).is_ok());
    last.set_len(remaining + 1).unwrap();
    let error = validate_bundle(&path, Some(&parent)).unwrap_err();
    assert_eq!(error.path(), "wallpapers.scene.file");
    assert!(error.to_string().contains("128 MiB"), "{error}");
}

#[test]
fn a_portable_copy_reopens_with_reviewed_pixels_credits_and_fallbacks() {
    let root = tempfile::tempdir().unwrap();
    let mut catalog = LocalCatalog::new();
    let credit = |mut theme: Value, author: &str| {
        theme["author"] = json!(author);
        theme["license"] = json!("CC-BY-4.0");
        theme
    };
    let mut base = credit(harbor(), "Bay");
    base["wallpapers"] = json!({
        "sea":{"file":"local-name.png","author":"Ink","credits":"Study","license":"CC0"},
        "private":{"file":"portrait.png"},
        "no":{"file":"no.png","author":"Studio","license":"All rights reserved"},
        "spare":{"file":"extra.png","author":"Artist","license":"CC0"},
        "unsafe":{"file":"unsafe.png","author":"/home/example/photo","license":"CC0"}
    });
    base["previews"] = json!({"tablet":{"file":"shot.png"}});
    base["variants"]["dark"]["wallpapers"] = json!(["private", "sea", "no", "unsafe"]);
    base["variants"]["dark"]["default_wallpaper"] = json!("private");
    let parent = install(root.path(), &mut catalog, &base);
    fs::create_dir(parent.join("previews")).unwrap();
    png(&parent.join("previews/shot.png"));
    fs::create_dir(parent.join("wallpapers")).unwrap();
    for file in ["local-name.png", "portrait.png", "no.png", "extra.png", "unsafe.png"] {
        png(&parent.join("wallpapers").join(file));
    }
    let sea = parent.join("wallpapers/local-name.png");
    let mut original = fs::read(&sea).unwrap();
    original.extend_from_slice(b"private image metadata");
    fs::write(&sea, &original).unwrap();
    let middle = install(root.path(), &mut catalog, &credit(derived("tide", "harbor"), "Tide"));
    let mut child = credit(derived("sky", "tide"), "Cloud");
    child["variants"]["paper"] = json!({"appearance":"warm-paper","wallpapers":["private"]});
    child["defaults"] = json!({"colors":{"accent":"#fdb501","details":{"comment":"#00ccff"}}});
    let leaf = install(root.path(), &mut catalog, &child);
    let parents = [middle, parent];
    for wrong in [
        vec![],
        vec![parents[1].clone()],
        vec![parents[0].clone()],
        vec![parents[0].clone(), parents[1].clone(), leaf.clone()],
    ] {
        assert!(resolve_chain(&leaf, &wrong).is_err());
    }
    let source = resolve_chain(&leaf, &parents).unwrap();
    let expected = source.variants["dark"].colors.clone();
    let copy = source.portable(&["sea", "private", "no", "unsafe", "spare"]).unwrap();
    assert_eq!(copy.wallpapers.len(), 1);
    assert_eq!(
        copy.manifest["wallpapers"]["sea"],
        json!({"file":"sea.png","author":"Ink","credits":"Study","license":"CC0"})
    );
    assert_eq!(copy.manifest["variants"]["dark"]["default_wallpaper"], "sea");
    assert!(copy.manifest["variants"]["paper"].get("default_wallpaper").is_none());
    assert!(copy.manifest["variants"]["paper"].get("wallpapers").is_none());
    assert_eq!(copy.excluded.len(), 5);
    let credits = copy.manifest["credits"].as_str().unwrap();
    assert!(credits.contains("Bay") && credits.contains("Tide"));
    assert!(credits.contains("harbor@1.0.0 (dark) — Bay"));
    assert!(credits.contains("tide@1.0.0 (dark) — Tide"));
    assert!(!copy.manifest.to_string().contains("local-name"));
    assert!(!copy.manifest.to_string().contains("/home/"));
    assert!(!copy.wallpapers["sea.png"].windows(7).any(|bytes| bytes == b"private"));
    assert_eq!(fs::read(&sea).unwrap(), original);
    assert_eq!(
        image::load_from_memory(&original).unwrap(),
        image::load_from_memory(&copy.wallpapers["sea.png"]).unwrap()
    );
    root.close().unwrap();
    let fresh = tempfile::tempdir().unwrap();
    write(fresh.path(), &copy.manifest);
    fs::create_dir(fresh.path().join("wallpapers")).unwrap();
    fs::write(fresh.path().join("wallpapers/sea.png"), &copy.wallpapers["sea.png"]).unwrap();
    copy.verify(fresh.path()).unwrap();
    let reread = resolve_bundle(fresh.path(), &LocalCatalog::new()).unwrap();
    assert_eq!(reread.variants["dark"].colors, expected);
    assert!(reread.report.export_restrictions.is_empty());
    let again = reread.portable(&["sea"]).unwrap();
    assert_eq!(again.manifest, copy.manifest);
    assert_eq!(again.manifest.to_string(), copy.manifest.to_string());
    assert_eq!(again.wallpapers, copy.wallpapers);
    for name in [".hidden", "wallpapers/old.png"] {
        let private = fresh.path().join(name);
        fs::write(&private, "unreviewed file").unwrap();
        assert!(copy.verify(fresh.path()).is_err(), "{name}");
        fs::remove_file(private).unwrap();
    }
    let mut altered = copy.manifest.clone();
    altered["variants"]["dark"]["colors"]["accent"] = json!("#012345");
    write(fresh.path(), &altered);
    assert!(copy.verify(fresh.path()).is_err());
    write(fresh.path(), &copy.manifest);
    RgbaImage::from_pixel(1, 1, Rgba([9, 10, 11, 255]))
        .save(fresh.path().join("wallpapers/sea.png"))
        .unwrap();
    assert!(copy.verify(fresh.path()).is_err());
}

#[test]
fn a_portable_parent_keeps_each_ancestor_credit_through_another_export() {
    let originals = tempfile::tempdir().unwrap();
    let mut catalog = LocalCatalog::new();
    let mut base = harbor();
    base["author"] = json!("Bay");
    base["license"] = json!("MIT");
    let parent = install(originals.path(), &mut catalog, &base);
    let mut middle = derived("tide", "harbor");
    middle["author"] = json!("Tide");
    middle["license"] = json!("MIT");
    let middle = install(originals.path(), &mut catalog, &middle);
    let standalone = resolve_chain(&middle, &[parent]).unwrap().portable(&[]).unwrap();
    let publish = |folder: &Path, copy: &PortableBundle| {
        write(folder, &copy.manifest);
        for (file, text) in &copy.notices {
            fs::write(folder.join(file), text).unwrap();
        }
        copy.verify(folder).unwrap();
    };
    let first = tempfile::tempdir().unwrap();
    publish(first.path(), &standalone);
    let mut leaf = derived("sea", "tide");
    leaf["author"] = json!("Sea");
    leaf["license"] = json!("MIT");
    let leaf = install(originals.path(), &mut catalog, &leaf);
    let release = resolve_chain(&leaf, &[first.path().to_owned()])
        .unwrap()
        .portable(&[])
        .unwrap();
    first.close().unwrap();
    originals.close().unwrap();
    let final_copy = tempfile::tempdir().unwrap();
    publish(final_copy.path(), &release);
    let again = resolve_chain(final_copy.path(), &[]).unwrap().portable(&[]).unwrap();
    assert_eq!(again.manifest.to_string(), release.manifest.to_string());
    assert_eq!(again.notices, release.notices);
    for pin in ["harbor@1.0.0 (dark) — Bay, MIT", "tide@1.0.0 (dark) — Tide, MIT"] {
        assert!(again.manifest["credits"].as_str().unwrap().contains(pin));
        assert!(again.notices["MIT.txt"].contains(pin));
    }
}

#[test]
fn a_portable_list_without_a_default_starts_with_its_first_permitted_wallpaper() {
    let root = tempfile::tempdir().unwrap();
    let mut design = harbor();
    design["author"] = json!("Bay");
    design["license"] = json!("MIT");
    design["variants"]["dark"]["wallpapers"] = json!(["unsafe", "sea", "bay"]);
    design["wallpapers"] = json!({
        "sea":{"file":"sea.png","author":"Sea","license":"MIT"},
        "bay":{"file":"bay.png","author":"Bay","license":"CC0"},
        "unsafe":{"file":"portrait.png"}
    });
    fs::create_dir(root.path().join("wallpapers")).unwrap();
    for file in ["sea.png", "bay.png", "portrait.png"] {
        png(&root.path().join("wallpapers").join(file));
    }
    write(root.path(), &design);
    let copy = resolve_chain(root.path(), &[])
        .unwrap()
        .portable(&["bay", "sea"])
        .unwrap();
    assert_eq!(copy.choices[0].original, None);
    assert_eq!(copy.choices[0].default.as_deref(), Some("sea"));
    assert_eq!(copy.manifest["variants"]["dark"]["default_wallpaper"], "sea");
    assert_eq!(copy.manifest["variants"]["dark"]["wallpapers"], json!(["sea", "bay"]));
    let terms = &copy.notices["MIT.txt"];
    assert!(terms.contains("Bay") && terms.contains("Sea") && terms.contains("Permission is hereby granted"));
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("wallpapers")).unwrap();
    write(root.path(), &copy.manifest);
    for (name, bytes) in &copy.wallpapers {
        fs::write(root.path().join("wallpapers").join(name), bytes).unwrap();
    }
    let notice = root.path().join("MIT.txt");
    fs::write(&notice, terms).unwrap();
    copy.verify(root.path()).unwrap();
    fs::write(notice, terms.replace("Sea", "Sun")).unwrap();
    assert_eq!(copy.verify(root.path()).unwrap_err().path(), "MIT.txt");
}

#[test]
fn a_portable_design_needs_public_credits_and_matching_terms_across_the_chain() {
    let root = tempfile::tempdir().unwrap();
    let mut base = harbor();
    let mut child = derived("sky", "harbor");
    child["author"] = json!("Artist");
    child["license"] = json!("CC0");
    let mut catalog = LocalCatalog::new();
    let parent = install(root.path(), &mut catalog, &base);
    let leaf = install(root.path(), &mut catalog, &child);
    let prepare = || {
        resolve_chain(&leaf, std::slice::from_ref(&parent))
            .unwrap()
            .portable(&[])
    };
    assert_eq!(prepare().unwrap_err().path(), "extends");
    base["credits"] = json!("Bay");
    base["license"] = json!("MIT");
    write(&parent, &base);
    assert_eq!(prepare().unwrap_err().path(), "extends");
    base["license"] = json!("CC0");
    write(&parent, &base);
    assert!(prepare().is_ok());
    for value in [
        "file:///pictures/sky",
        "~example",
        "private\\photo",
        "artist@example.org",
        "127.0.0.1",
        "Studio 127.0.0.1.",
        "Studio\u{2066}L",
        "Studio\u{2067}R",
        "Studio\u{2068}F",
        "Studio\u{2069}P",
    ] {
        child["author"] = json!(value);
        write(&leaf, &child);
        assert_eq!(prepare().unwrap_err().path(), "theme");
    }
    child["author"] = json!("Artist");
    for credit in [
        "artist@example.org (dark) — Bay",
        "bay@1.0.0 (dark) — artist@example.org",
        "bay@1.0.0 (dark) — /home/artist",
    ] {
        child["credits"] = json!(credit);
        write(&leaf, &child);
        assert_eq!(prepare().unwrap_err().path(), "theme");
    }
    child.as_object_mut().unwrap().remove("credits");
    child["license"] = json!("Personal use only");
    write(&leaf, &child);
    assert_eq!(prepare().unwrap_err().path(), "theme");
    child["license"] = json!("CC0");
    child["name"] = json!("~/my theme");
    write(&leaf, &child);
    assert_eq!(prepare().unwrap_err().path(), "name");
}
