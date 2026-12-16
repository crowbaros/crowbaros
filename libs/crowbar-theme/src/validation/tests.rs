// SPDX-License-Identifier: MIT

mod resolution;

use super::*;
use crate::{Theme, builtin, store::MAX_JSON_BYTES};
use image::{Rgba, RgbaImage};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    os::unix::{fs::symlink, net::UnixListener},
    path::PathBuf,
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/theme-v2")
        .join(name)
}

fn load(name: &str) -> Value {
    serde_json::from_slice(&fs::read(fixture(name)).unwrap()).unwrap()
}

fn harbor() -> Value {
    load("valid/harbor/theme.json")
}

fn write(root: &Path, value: &Value) {
    fs::write(root.join("theme.json"), serde_json::to_vec(value).unwrap()).unwrap();
}

fn check(value: &Value) -> Result<ValidationReport> {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), value);
    validate_bundle(dir.path(), None)
}

fn rejected(result: Result<ValidationReport>, path: &str) {
    let err = result.unwrap_err();
    assert_eq!(err.path(), path, "{err}");
    assert!(err.to_string().starts_with(&format!("{path}: ")), "{err}");
}

#[test]
fn published_schema_and_complete_palette_have_the_same_version_roles_and_limits() {
    let schema: Value = serde_json::from_str(include_str!("../../schema/theme-v2.schema.json")).unwrap();
    assert_eq!(schema["properties"]["schema_version"]["const"], BUNDLE_SCHEMA_VERSION);
    assert_eq!(schema["properties"]["variants"]["maxProperties"], MAX_ITEMS);
    assert_eq!(schema["properties"]["defaults"]["$ref"], "#/$defs/variant");
    let defs = &schema["$defs"];
    assert_eq!(defs["artwork"]["maxProperties"], MAX_ITEMS);
    assert_eq!(defs["variant"]["properties"]["wallpapers"]["maxItems"], MAX_ITEMS);
    let colors = &defs["colors"]["properties"];
    let required = &defs["completeVariant"]["properties"]["colors"]["required"];
    assert_eq!(required, &json!(palette::ROLES));
    let names = |value: &Value| value.as_object().unwrap().keys().cloned().collect::<BTreeSet<_>>();
    let palette = serde_json::to_value(builtin::nord().colors).unwrap();
    assert_eq!(names(&palette), names(&harbor()["variants"]["dark"]["colors"]));
    let mut all = names(&palette);
    all.insert("details".to_owned());
    assert_eq!(names(colors), all);
    assert_eq!(
        names(&colors["details"]["properties"]),
        palette::DETAILS.iter().map(ToString::to_string).collect()
    );
    assert_eq!(colors["ansi"]["minItems"], 16);
    assert_eq!(colors["ansi"]["maxItems"], 16);
}

#[test]
fn complete_and_derived_examples_pass_and_low_contrast_is_only_a_warning() {
    let base = fixture("valid/harbor");
    let parent = validate_bundle(&base, None).unwrap();
    assert_eq!(parent.schema_version, 2);
    assert_eq!(parent.id, "harbor");
    assert_eq!(parent.default_variant, "dark");
    assert_eq!(parent.variants, ["dark"]);
    assert!(parent.warnings.is_empty(), "{:?}", parent.warnings);
    assert!(!parent.export_restrictions.is_empty());

    let amber = fixture("valid/harbor-amber/theme.json");
    let missing = validate_bundle(&amber, None).unwrap_err();
    assert_eq!(missing.path(), "extends");
    assert!(missing.to_string().contains("harbor@1.0.0 (dark)"));
    let report = validate_bundle(&amber, Some(&base)).unwrap();
    assert_eq!(report.id, "harbor-amber");
    assert_eq!(report.extends.unwrap().to_string(), "harbor@1.0.0 (dark)");
    assert!(report.warnings.is_empty());
    let dim = fixture("valid/low-contrast.json");
    let bytes = fs::read(&dim).unwrap();
    let report = validate_bundle(&dim, Some(&base)).unwrap();
    assert!(report.warnings.iter().any(|warning| {
        warning.path == "variants.dark.colors.text"
            && warning.against == "variants.dark.colors.canvas"
            && (warning.ratio - 1.).abs() < 1e-9
            && (warning.minimum - 4.5).abs() < 1e-9
    }));
    assert_eq!(fs::read(dim).unwrap(), bytes);
}

#[test]
fn invalid_examples_name_the_bad_field() {
    let base = fixture("valid/harbor");
    for (example, path) in [
        ("bad-id", "id"),
        ("unknown-field", "variants.dark.studio"),
        ("duplicate-key", "variants.dark.colors.accent"),
        ("unknown-role", "variants.dark.colors.brand"),
        ("bad-color", "variants.dark.colors.accent"),
        ("short-ansi", "variants.dark.colors.ansi"),
        ("missing-role", "variants.dark.colors.on_accent"),
        ("unsafe-file", "variants.dark.file"),
        ("missing-art", "previews.small.file"),
    ] {
        let file = fixture(&format!("invalid/{example}.json"));
        let parent = (example != "missing-role").then_some(base.as_path());
        rejected(validate_bundle(&file, parent), path);
    }
}

#[test]
fn parent_must_be_the_exact_standalone_release_and_selected_variant() {
    let dir = tempfile::tempdir().unwrap();
    let child = fixture("valid/harbor-amber");
    let base = fixture("valid/harbor");
    rejected(validate_bundle(&base, Some(&base)), "parent");
    rejected(validate_bundle(&child, Some(&child)), "parent.extends");
    for path in [
        dir.path().to_owned(),
        dir.path().join("missing/"),
        dir.path().join("missing/."),
    ] {
        let missing = validate_bundle(&child, Some(&path)).unwrap_err();
        assert_eq!(missing.path(), "extends");
        assert!(missing.to_string().contains("harbor@1.0.0 (dark)"));
    }
    write(dir.path(), &json!([]));
    rejected(validate_bundle(&child, Some(dir.path())), "parent");
    let mut recursive = load("valid/harbor-amber/theme.json");
    recursive["id"] = json!("harbor");
    write(dir.path(), &recursive);
    rejected(validate_bundle(dir.path(), Some(&base)), "extends");
    for (key, value, path) in [
        ("id", "other", "extends.id"),
        ("version", "1.0.0+other", "extends.version"),
        ("variant", "light", "extends.variant"),
        ("version", "^1.0.0", "extends.version"),
        ("extra", "value", "extends.extra"),
    ] {
        let mut derived = load("valid/harbor-amber/theme.json");
        derived["extends"][key] = json!(value);
        write(dir.path(), &derived);
        rejected(validate_bundle(dir.path(), Some(&base)), path);
    }
    let mut parent = harbor();
    parent["default_variant"] = json!("second");
    parent["variants"]["second"] = parent["variants"]["dark"].clone();
    parent["variants"]["dark"]["colors"]["line"] = json!("#101820");
    write(dir.path(), &parent);
    let report = validate_bundle(&child, Some(dir.path())).unwrap();
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.path == "variants.dark.colors.line" && (w.minimum - 3.).abs() < 1e-9)
    );
    parent["variants"]["dark"]["colors"]
        .as_object_mut()
        .unwrap()
        .remove("canvas");
    write(dir.path(), &parent);
    rejected(
        validate_bundle(&child, Some(dir.path())),
        "parent.variants.dark.colors.canvas",
    );
}

#[test]
fn names_types_releases_and_every_required_role_are_checked() {
    for (pointer, value, path) in [
        ("/schema_version", json!(3), "schema_version"),
        ("/schema_version", json!("2"), "schema_version"),
        ("/schema_version", json!(2.0), "schema_version"),
        ("/id", json!("-one"), "id"),
        ("/id", json!("two-"), "id"),
        ("/id", json!("bad/id"), "id"),
        ("/id", json!("bad\n"), "id"),
        ("/id", json!("a".repeat(65)), "id"),
        ("/name", json!("  "), "name"),
        ("/name", json!("a".repeat(129)), "name"),
        ("/version", json!("01.0.0"), "version"),
        ("/version", json!("1.0.0-01"), "version"),
        ("/default_variant", json!("light"), "default_variant"),
        ("/variants", json!({"Bad": {}}), "variants.Bad"),
        ("/variants", json!([]), "variants"),
        ("/variants/dark", json!(null), "variants.dark"),
        ("/variants/dark/appearance", json!("mono"), "variants.dark.appearance"),
        (
            "/variants/dark/colors/text",
            json!("ffffff"),
            "variants.dark.colors.text",
        ),
        (
            "/variants/dark/colors/ansi/2",
            json!("#00xx00"),
            "variants.dark.colors.ansi[2]",
        ),
        (
            "/variants/dark/colors/ansi",
            json!(vec!["#ffffff"; 17]),
            "variants.dark.colors.ansi",
        ),
    ] {
        let mut theme = harbor();
        *theme.pointer_mut(pointer).unwrap() = value;
        rejected(check(&theme), path);
    }
    for key in ["schema_version", "id", "name", "version", "variants", "default_variant"] {
        let mut theme = harbor();
        theme.as_object_mut().unwrap().remove(key);
        rejected(check(&theme), key);
    }
    for role in palette::ROLES {
        let mut theme = harbor();
        theme["variants"]["dark"]["colors"]
            .as_object_mut()
            .unwrap()
            .remove(*role);
        rejected(check(&theme), &format!("variants.dark.colors.{role}"));
    }
    let mut good = harbor();
    good["id"] = json!("a".repeat(64));
    good["name"] = json!("a".repeat(128));
    good["version"] = json!("2.1.0-beta.7+build.12");
    good["author"] = json!("Example");
    good["license"] = json!("MIT");
    assert!(check(&good).unwrap().export_restrictions.is_empty());
    for key in ["style", "commands", "hooks", "studio", "reduced_motion"] {
        let mut bad = good.clone();
        bad[key] = json!({});
        rejected(check(&bad), key);
    }
}

#[test]
fn duplicate_keys_are_rejected_before_maps_can_replace_them() {
    for (input, path) in [
        (r#"{"id":"one","\u0069d":"two"}"#, "id"),
        (r#"{"variants":{"dark":{},"dark":{}}}"#, "variants.dark"),
        (
            r#"{"wallpapers":{"one":{"file":"a","file":"b"}}}"#,
            "wallpapers.one.file",
        ),
        (r#"{"colors":{"ansi":[{"key":0,"key":1}]}}"#, "colors.ansi[0].key"),
    ] {
        let error = json::parse(input.as_bytes(), "").unwrap_err();
        assert_eq!(error.path(), path);
        assert!(error.to_string().contains("duplicate key"));
    }
    for bytes in [b"{} {}".as_slice(), b"\xff", &[b'['; 140]] {
        assert!(json::parse(bytes, "").is_err());
    }
}

#[test]
fn manifest_paths_accept_internal_separators_and_current_directory_components() {
    let child = fixture("valid/harbor-amber");
    for path in ["valid/harbor/./theme.json", "valid/harbor//theme.json"] {
        let file = fixture(path);
        assert_eq!(validate_bundle(&file, None).unwrap().id, "harbor");
        assert_eq!(validate_bundle(&child, Some(&file)).unwrap().id, "harbor-amber");
    }
}

#[test]
fn validation_refuses_linked_directories_even_with_a_trailing_separator_or_dot() {
    let temp = tempfile::tempdir().unwrap();
    let link = temp.path().join("link");
    let base = fixture("valid/harbor");
    let child = fixture("valid/harbor-amber");
    symlink(&base, &link).unwrap();
    for suffix in ["", "/", "/.", "//./"] {
        let linked = PathBuf::from(format!("{}{suffix}", link.display()));
        rejected(validate_bundle(&linked, None), "theme.json");
        rejected(validate_bundle(&child, Some(&linked)), "parent");
        let real = PathBuf::from(format!("{}{suffix}", base.display()));
        assert!(validate_bundle(&real, None).is_ok());
        assert!(validate_bundle(&child, Some(&real)).is_ok());
        if !suffix.is_empty() {
            let file = PathBuf::from(format!("{}/theme.json{suffix}", base.display()));
            rejected(validate_bundle(&file, None), "theme.json");
            rejected(validate_bundle(&child, Some(&file)), "parent");
        }
    }
}

#[test]
fn v1_palette_credits_are_optional_and_follow_the_public_label_limits() {
    let mut theme = serde_json::to_value(builtin::warm_paper()).unwrap();
    theme["backgrounds"] = json!([]);
    assert!(theme.get("credits").is_none());
    assert!(check(&theme).is_ok());
    theme["credits"] = json!("é".repeat(128));
    assert!(check(&theme).is_ok());
    for invalid in [
        Value::Null,
        json!(true),
        json!(" "),
        json!("a\nb"),
        json!("é".repeat(129)),
    ] {
        theme["credits"] = invalid;
        rejected(check(&theme), "credits");
    }
}

#[test]
fn v1_rejects_a_repeated_background_destination() {
    let mut input = serde_json::to_value(builtin::nord()).unwrap();
    input["backgrounds"] = json!(["signal-feather.png", "signal-feather.png"]);
    rejected(check(&input), "backgrounds[1]");
}

#[test]
fn v1_accepts_the_shipped_background_mapping_and_legacy_input_without_changing_preferences() {
    let dark = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../base/desktop/themes/nullkeel-dark");
    rejected(validate_bundle(&dark, Some(&fixture("valid/harbor"))), "parent");
    let report = validate_bundle(&dark, None).unwrap();
    assert_eq!(report.schema_version, 1);
    assert_eq!(report.id, "nullkeel-dark");
    assert_eq!(report.default_variant, "dark");
    assert!(report.version.is_none());
    assert_eq!(crate::SCHEMA_VERSION, 1);
    let mut old = serde_json::to_value(builtin::warm_paper()).unwrap();
    for field in ["schema_version", "backgrounds", "author"] {
        old.as_object_mut().unwrap().remove(field);
    }
    old["colors"]["focus"] = json!("ABCDEF");
    let original: Theme = serde_json::from_value(old.clone()).unwrap();
    let report = check(&old).unwrap();
    assert_eq!(report.id, original.id);
    assert_eq!(report.default_variant, original.appearance.as_str());
    old["backgrounds"] = json!(["../x.png"]);
    rejected(check(&old), "backgrounds[0]");
    old["backgrounds"] = json!(["missing.png"]);
    rejected(check(&old), "backgrounds[0]");
}

#[test]
fn variant_files_are_bounded_objects_with_the_same_checks_as_inline_variants() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut theme = harbor();
    let mut bytes = serde_json::to_vec(&theme["variants"]["dark"]).unwrap();
    theme["variants"]["dark"] = json!({"file":"night.json"});
    write(root, &theme);
    rejected(validate_bundle(root, None), "variants.dark.file");
    let folder = root.join("variants");
    fs::create_dir(&folder).unwrap();
    let variant = folder.join("night.json");
    bytes.resize(MAX_JSON_BYTES as usize, b' ');
    fs::write(&variant, &bytes).unwrap();
    assert!(validate_bundle(root, None).is_ok());
    bytes.push(b' ');
    fs::write(&variant, &bytes).unwrap();
    rejected(validate_bundle(root, None), "variants.dark.file");
    for (text, path) in [
        (
            r#"{"appearance":"dark","appearance":"light"}"#,
            "variants.dark.appearance",
        ),
        (r#"{"file":"night.json"}"#, "variants.dark.file"),
        (r#"{"appearance":"dark","colors":{}}"#, "variants.dark.colors.canvas"),
        ("[]", "variants.dark"),
    ] {
        fs::write(&variant, text).unwrap();
        rejected(validate_bundle(root, None), path);
    }
    theme["variants"]["dark"]["colors"] = json!({});
    write(root, &theme);
    rejected(validate_bundle(root, None), "variants.dark.colors");
}

#[test]
fn manifests_and_named_groups_have_bounds() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let manifest = root.join("theme.json");
    let mut bytes = serde_json::to_vec(&harbor()).unwrap();
    bytes.resize(MAX_JSON_BYTES as usize, b' ');
    fs::write(&manifest, &bytes).unwrap();
    assert!(validate_bundle(&manifest, None).is_ok());
    bytes.push(b' ');
    fs::write(&manifest, bytes).unwrap();
    rejected(validate_bundle(root, None), "theme.json");
    let mut theme = harbor();
    for index in 1..MAX_ITEMS {
        theme["variants"][format!("v{index}")] = theme["variants"]["dark"].clone();
    }
    assert_eq!(check(&theme).unwrap().variants.len(), MAX_ITEMS);
    theme["variants"]["extra"] = theme["variants"]["dark"].clone();
    rejected(check(&theme), "variants");
}

fn png(path: &Path) {
    RgbaImage::from_pixel(3, 2, Rgba([1, 2, 3, 255])).save(path).unwrap();
}

#[test]
fn wallpaper_ids_must_be_declared_and_a_default_belongs_to_the_replacement_list() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut theme = harbor();
    for folder in ["wallpapers", "previews"] {
        fs::create_dir(root.join(folder)).unwrap();
        png(&root.join(folder).join("one.png"));
        theme[folder] = json!({"picture": {"file":"one.png", "credits":"Example", "license":"CC0"}});
    }
    theme["variants"]["dark"]["wallpapers"] = json!(["picture"]);
    theme["variants"]["dark"]["default_wallpaper"] = json!("picture");
    write(root, &theme);
    assert!(validate_bundle(root, None).is_ok());
    assert!(validate_bundle(&fixture("valid/harbor-amber"), Some(root)).is_ok());
    let mut derived = load("valid/harbor-amber/theme.json");
    derived["variants"]["dark"]["wallpapers"] = json!([]);
    let child = tempfile::tempdir().unwrap();
    write(child.path(), &derived);
    rejected(
        validate_bundle(child.path(), Some(root)),
        "variants.dark.default_wallpaper",
    );

    for (list, path) in [
        (json!(["no-such-id"]), "variants.dark.wallpapers[0]"),
        (json!(["picture", "picture"]), "variants.dark.wallpapers[1]"),
        (json!([]), "variants.dark.default_wallpaper"),
    ] {
        theme["variants"]["dark"]["wallpapers"] = list;
        write(root, &theme);
        rejected(validate_bundle(root, None), path);
    }
    theme["wallpapers"]["second"] = json!({"file":"one.png"});
    write(root, &theme);
    rejected(validate_bundle(root, None), "wallpapers.second.file");
}

#[test]
fn local_wallpaper_recipes_are_checked_without_rendering_and_flatten_like_other_credited_art() {
    use crate::artwork::{MAX_RECIPE_BYTES, Recipe, Settings};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut theme = harbor();
    let entry = json!({"file":"ridge.cbart","author":"Example","license":"CC0-1.0"});
    theme["wallpapers"] = json!({"scene":entry});
    theme["variants"]["dark"]["wallpapers"] = json!(["scene"]);
    write(root, &theme);
    fs::create_dir(root.join("wallpapers")).unwrap();
    let art = root.join("wallpapers/ridge.cbart");
    let bytes = Recipe::new(Settings::default(), &builtin::nord().colors)
        .encode()
        .unwrap();
    fs::write(&art, &bytes).unwrap();
    let family = resolve_bundle(root, &LocalCatalog::new()).unwrap();
    let flattened = family.flatten(&["scene"]).unwrap();
    assert_eq!(flattened.manifest["wallpapers"]["scene"]["file"], "scene.cbart");
    assert_eq!(flattened.wallpapers["scene.cbart"], bytes);
    assert!(family.flatten(&[]).unwrap().wallpapers.is_empty());

    fs::create_dir(root.join("previews")).unwrap();
    fs::write(root.join("previews/ridge.cbart"), &bytes).unwrap();
    theme["previews"] = json!({"scene":entry});
    write(root, &theme);
    rejected(validate_bundle(root, None), "previews.scene.file");
    theme.as_object_mut().unwrap().remove("previews");
    write(root, &theme);
    let field = "wallpapers.scene.file";
    for bad in [b"{}".as_slice(), b"not a recipe", b"{\"shader\":\"untrusted\"}"] {
        fs::write(&art, bad).unwrap();
        rejected(validate_bundle(root, None), field);
    }
    let mut padded = bytes;
    padded.resize(MAX_RECIPE_BYTES as usize + 1, b' ');
    fs::write(&art, padded).unwrap();
    let error = validate_bundle(root, None).unwrap_err();
    assert_eq!(error.path(), field);
    assert!(matches!(
        error,
        ValidationError::Read {
            source: ReadError::TooLarge {
                max_bytes: MAX_RECIPE_BYTES
            },
            ..
        }
    ));
    fs::remove_file(&art).unwrap();
    symlink(root.join("previews/ridge.cbart"), &art).unwrap();
    rejected(validate_bundle(root, None), field);
}

#[test]
fn image_references_refuse_paths_links_special_files_and_undecodable_data() {
    let mut theme = harbor();
    let field = "wallpapers.picture.file";
    for name in [
        "",
        "../one.png",
        "/one.png",
        r"dir\one.png",
        ".one.png",
        "https://example.org/one.png",
        "data:one.png",
        "one.svg",
        "one.sh",
        "one\n.png",
        "x\0.png",
    ] {
        theme["wallpapers"] = json!({"picture":{"file":name}});
        let result = check(&theme);
        assert!(
            matches!(result, Err(ValidationError::Invalid { .. })),
            "{name:?} {result:?}"
        );
        rejected(result, field);
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    theme["wallpapers"] = json!({"picture":{"file":"one.png"}});
    write(root, &theme);
    let art = root.join("wallpapers");
    let outside = tempfile::tempdir().unwrap();
    let valid = outside.path().join("one.png");
    png(&valid);
    symlink(outside.path(), &art).unwrap();
    rejected(validate_bundle(root, None), field);
    fs::remove_file(&art).unwrap();
    fs::create_dir(&art).unwrap();
    let file = art.join("one.png");
    symlink(&valid, &file).unwrap();
    rejected(validate_bundle(root, None), field);
    fs::remove_file(&file).unwrap();
    fs::hard_link(&valid, &file).unwrap();
    rejected(validate_bundle(root, None), field);
    fs::remove_file(&file).unwrap();
    let socket = UnixListener::bind(&file).unwrap();
    rejected(validate_bundle(root, None), field);
    drop(socket);
    fs::remove_file(&file).unwrap();
    fs::write(&file, b"\x89PNG\r\n\x1a\nbad-data").unwrap();
    rejected(validate_bundle(root, None), field);
    fs::File::create(&file)
        .unwrap()
        .set_len(crate::images::MAX_FILE + 1)
        .unwrap();
    rejected(validate_bundle(root, None), field);
    fs::remove_file(&file).unwrap();
    png(&file);
    assert!(validate_bundle(root, None).is_ok());
    fs::rename(&file, art.join("One.PNG")).unwrap();
    theme["wallpapers"]["picture"]["file"] = json!("One.PNG");
    write(root, &theme);
    assert!(validate_bundle(root, None).is_ok());
}

#[test]
fn standalone_defaults_can_supply_required_fields_but_cannot_hide_bad_input() {
    let mut family = harbor();
    family["defaults"] = family["variants"]["dark"].take();
    family["variants"]["dark"] = json!({"colors":{"text":"#abcdef"}});
    assert!(check(&family).is_ok());
    for (defaults, path) in [
        (json!({"colors":{"text":"red"}}), "defaults.colors.text"),
        (json!({"colors":{"text":null}}), "defaults.colors.text"),
        (json!({"colors":{"ansi":["#111111"]}}), "defaults.colors.ansi"),
        (json!({"appearance":"blue"}), "defaults.appearance"),
        (json!({"wallpapers":["missing"]}), "defaults.wallpapers[0]"),
        (json!({"file":"x.json"}), "defaults.file"),
        (json!({"studio":true}), "defaults.studio"),
    ] {
        let mut theme = harbor();
        theme["defaults"] = defaults;
        rejected(check(&theme), path);
    }
}

#[test]
fn validation_reports_a_muted_label_that_fails_only_on_the_composited_selection() {
    let mut source = harbor();
    let colors = &mut source["variants"]["dark"]["colors"];
    colors["muted"] = json!("#a0a0a0");
    let c: crate::ThemeColors = serde_json::from_value(colors.clone()).unwrap();
    let plain = c.surface_elevated;
    let selected = crate::color::selection_background(plain, c.focus);
    let ratio = crate::contrast_ratio(c.muted, selected);
    assert!(crate::contrast_ratio(c.muted, plain) >= 4.5 && ratio < 4.5);
    let report = check(&source).unwrap();
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.path == "variants.dark.colors.muted"
                && warning.against == "variants.dark.colors.surface_elevated (selection)"
                && (warning.ratio - ratio).abs() < 1e-9
                && (warning.minimum - 4.5).abs() < 1e-9),
        "{:?}",
        report.warnings
    );
    assert!(report.warnings.iter().all(|w| w.against.ends_with(" (selection)")));
}

#[test]
fn optional_interaction_and_syntax_fields_are_bounded_and_report_contrast_in_both_bundle_formats() {
    let mut standalone = builtin::nullkeel_dark();
    standalone.backgrounds.clear();
    for (mut theme, path) in [
        (serde_json::to_value(standalone).unwrap(), "colors"),
        (harbor(), "variants.dark.colors"),
    ] {
        let settings = |theme: &mut Value, value: Value| {
            let key = format!("/{}", path.replace('.', "/"));
            theme.pointer_mut(&key).unwrap()["details"] = value;
        };
        settings(
            &mut theme,
            json!({"hover":"#ffffff","selection":"#552299","keyword":"#111111"}),
        );
        let report = check(&theme).unwrap();
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.path == format!("{path}.details.keyword") && (w.minimum - 4.5).abs() < f64::EPSILON)
        );
        assert!(report.warnings.iter().any(|w| {
            w.path == format!("{path}.details.selection")
                && w.against == format!("{path}.surface (selection)")
                && (w.minimum - 3.).abs() < f64::EPSILON
        }));
        for (field, value) in [
            ("image", json!("#00ff00")),
            ("string", json!(42)),
            ("pressed", json!("#0000")),
        ] {
            settings(&mut theme, json!({field:value}));
            rejected(check(&theme), &format!("{path}.details.{field}"));
        }
    }
}
