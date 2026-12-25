// SPDX-License-Identifier: MIT

use super::*;
use serde_json::json;

const COLORS: &str = include_str!("../../../../src/appearance/library/tests/omarchy/colors.toml");

fn success(home: &TempHome, args: &[&str]) -> Value {
    let out = home.run(args, None);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn omarchy_flags_and_json_report_the_same_conversion_and_export_only_colors_and_credits() {
    let home = TempHome::new("import-omarchy");
    let root = home.root.join("A palette");
    fs::create_dir_all(root.join("backgrounds")).unwrap();
    let file = root.join("colors.toml");
    fs::write(&file, COLORS).unwrap();
    let store = home.appearance_paths().theme_store();
    let theme = store.get_theme("nullkeel-black").unwrap();
    fs::copy(
        store.resolve_background_path(&theme, Some("black.png")).unwrap(),
        root.join("backgrounds/private-art.png"),
    )
    .unwrap();
    let before = success(&home, &["appearance", "get", "--json"]);
    let one = success(
        &home,
        &[
            "theme",
            "create",
            "Sea",
            "--import",
            "omarchy",
            root.to_str().unwrap(),
            "--json",
        ],
    );
    let two = success(
        &home,
        &[
            "theme",
            "create",
            "--input",
            &json!({"name":"Cove","import":{"format":"omarchy","path":file}}).to_string(),
            "--json",
        ],
    );
    assert_eq!(one["import"], two["import"]);
    assert_eq!(one["backgrounds"], json!(["private-art.png"]));
    fs::remove_dir_all(&root).unwrap();
    let shown = success(&home, &["theme", "show", "sea", "--json"]);
    assert_eq!(shown["credits"], one["import"]["credits"]);
    assert!(shown["credits"].as_str().unwrap().contains("Sunrise collective"));
    let target = home.root.join("Copy");
    let flags = [
        "theme",
        "export",
        "--theme",
        "sea",
        "--expected-version",
        one["version"].as_str().unwrap(),
        "--author",
        "Harbor Studio",
        "--license",
        "CC-BY-4.0",
        "--to",
        target.to_str().unwrap(),
        "--json",
    ];
    let review = success(&home, &flags);
    assert_eq!(review["excluded"][0]["reason"], "Your theme's wallpapers stay private");
    assert!(!target.exists());
    let done = success(
        &home,
        &[&flags[..], &["--confirm", review["review"].as_str().unwrap()]].concat(),
    );
    assert_eq!(done["written"], true);
    let data = fs::read_to_string(target.join("theme.json")).unwrap();
    assert!(data.contains("Sunrise collective"));
    for private in ["private-art", "A palette", "splash_accent", "colors.toml"] {
        assert!(!data.contains(private));
    }
    assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
    assert_eq!(
        success(&home, &["theme", "validate", target.to_str().unwrap(), "--json"])["id"],
        "sea"
    );
    assert_eq!(success(&home, &["appearance", "get", "--json"]), before);
}

#[test]
fn only_an_omarchy_address_or_name_can_request_an_import_from_the_network() {
    let home = TempHome::new("github-import");
    let catalog = success(&home, &["describe"]);
    let create = catalog["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["thing"] == "theme" && a["act"] == "create")
        .unwrap();
    assert!(create["summary"].as_str().unwrap().contains("Omarchy GitHub"));
    let remote = &create["input_schema"]["properties"]["import"]["oneOf"][1];
    assert_eq!(remote["required"], json!(["format", "address"]));
    assert_eq!(remote["properties"]["format"]["enum"], json!(["omarchy"]));
    assert!(
        remote["properties"]["address"]["description"]
            .as_str()
            .unwrap()
            .contains("github.com")
    );
    let bad = "https://github.com/owner/repo/tree/../unused";
    for args in [
        vec!["theme", "create", "Ink", "--import", "omarchy", bad, "--json"],
        vec![
            "theme",
            "create",
            "Ink",
            "--import",
            "omarchy",
            "http://example.org/a/b",
            "--json",
        ],
        vec![
            "theme",
            "create",
            "Ink",
            "--import",
            "omarchy",
            "HTTPS://example.org/a/b",
            "--json",
        ],
    ] {
        let out = home.run(&args, None);
        assert!(!out.status.success());
        let reason = String::from_utf8(out.stderr).unwrap();
        assert!(reason.contains("GitHub") && reason.contains("repository"), "{reason}");
        assert!(!reason.contains("unused"));
    }
    for page in [
        "HTTPS://Themes.Omarchy.org",
        "themes.omarchy.org/",
        "Themes.omarchy.org/themes/",
    ] {
        let out = home.run(&["theme", "create", "Ink", "--import", "omarchy", page], None);
        assert!(
            String::from_utf8(out.stderr).unwrap().contains("is not a theme"),
            "{page}"
        );
    }
    let missing = home.run(
        &["theme", "create", "Ink", "--import", "omarchy", "./bay", "--json"],
        None,
    );
    assert!(String::from_utf8(missing.stderr).unwrap().contains("colors.toml"));
    for flags in [
        &["--all-wallpapers"][..],
        &["--import", "omarchy", "./bay", "--all-wallpapers"],
        &["--import", "base16", "bay"],
    ] {
        let out = home.run(&[&["theme", "create", "Ink"], flags].concat(), None);
        assert!(!out.status.success(), "{flags:?}");
    }
    let repo = "https://github.com/example/omarchy-bay-theme";
    for source in [
        json!({"format":"base16","address":repo}),
        json!({"format":"omarchy","address":repo,"path":"/tmp/unused"}),
        json!({"format":"omarchy","path":repo}),
        json!({"format":"omarchy","address":null}),
        json!({"format":"omarchy","path":"/tmp/unused","all_wallpapers":true}),
        json!({"format":"omarchy","address":bad}),
        json!({"format":"omarchy","address":"https://themes.omarchy.org/themes/../unused"}),
        json!({"format":"omarchy","address":"bay","repository":repo}),
    ] {
        let input = json!({"name":"Ink","import":source});
        let out = home.run(&["theme", "create", "--input", "-", "--json"], Some(&input.to_string()));
        assert!(!out.status.success());
    }
    assert!(!home.appearance_paths().config_dir().exists());
}

#[test]
fn a_palette_is_one_source_and_mixed_or_malformed_arguments_create_nothing() {
    let home = TempHome::new("import-source");
    let file = home.root.join("colors.toml");
    fs::write(&file, COLORS).unwrap();
    let path = file.to_str().unwrap();
    let flags = ["theme", "create", "Ink", "--import", "omarchy", path];
    for extra in [
        vec!["--from", "nord"],
        vec!["--image", path],
        vec!["--import", "omarchy", path],
    ] {
        assert!(!home.run(&[&flags[..], &extra].concat(), None).status.success());
    }
    for source in [
        json!(null),
        json!([]),
        json!(["omarchy", path]),
        json!({"format":"omarchy"}),
        json!({"path":path}),
        json!({"format":"omarchy","path":null}),
        json!({"format":"omarchy","path":[path]}),
        json!({"format":"omarchy","path":"relative"}),
        json!({"format":"unknown","path":path}),
        json!({"format":{"omarchy":null},"path":path}),
        json!({"format":"omarchy","path":path,"second":path}),
    ] {
        let input = json!({"name":"Ink","import":source});
        assert!(
            !home
                .run(&["theme", "create", "--input", "-", "--json"], Some(&input.to_string()))
                .status
                .success()
        );
    }
    assert!(!home.appearance_paths().config_dir().exists());
}

#[test]
fn base16_is_discoverable_and_both_inputs_preserve_the_scheme_through_export() {
    let home = TempHome::new("import-base16");
    let catalog: CatalogDescription = serde_json::from_slice(&home.run(&["describe"], None).stdout).unwrap();
    let create = catalog
        .actions
        .iter()
        .find(|a| a.thing == "theme" && a.act == "create")
        .unwrap();
    let formats = &create.input_schema["properties"]["import"]["oneOf"][0]["properties"]["format"]["enum"];
    assert!(formats.as_array().unwrap().iter().any(|f| f == "base16"));
    let help = String::from_utf8(home.run(&["theme", "create", "--help"], None).stdout).unwrap();
    for text in ["base16", "YAML", "omarchy", "colors.toml"] {
        assert!(help.contains(text), "{help}");
    }
    let path = home.root.join("Original file.yaml");
    fs::write(
        &path,
        include_str!("../../../../src/appearance/library/tests/base16/light.yml"),
    )
    .unwrap();
    let before = success(&home, &["appearance", "get", "--json"]);
    let one = success(
        &home,
        &[
            "theme",
            "create",
            "Paper",
            "--import",
            "base16",
            path.to_str().unwrap(),
            "--json",
        ],
    );
    let args = json!({"name":"Day","import":{"format":"base16","path":path}});
    let two = success(&home, &["theme", "create", "--input", &args.to_string(), "--json"]);
    assert_eq!(one["import"], two["import"]);
    assert_eq!(one["import"]["source"], "Base16 · Linen");
    assert_eq!(one["import"]["export"], "private-pictures");
    assert_eq!(one["backgrounds"], json!([]));
    assert!(!one.to_string().contains("Original file"));
    fs::remove_file(&path).unwrap();
    let shown = success(&home, &["theme", "show", "paper", "--json"]);
    assert_eq!(shown["credits"], one["import"]["credits"]);
    assert_eq!(shown["roles"]["number"]["value"], "#8e4708");
    assert_eq!(shown["roles"]["ansi15"]["value"], "#10100c");
    let target = home.root.join("Copy");
    let flags = [
        "theme",
        "export",
        "--theme",
        "paper",
        "--expected-version",
        one["version"].as_str().unwrap(),
        "--author",
        "Shore Studio",
        "--license",
        "CC-BY-4.0",
        "--to",
        target.to_str().unwrap(),
        "--json",
    ];
    let review = success(&home, &flags);
    assert!(!target.exists());
    let done = success(
        &home,
        &[&flags[..], &["--confirm", review["review"].as_str().unwrap()]].concat(),
    );
    assert_eq!(done["written"], true);
    let data = fs::read_to_string(target.join("theme.json")).unwrap();
    assert!(data.contains("Linen · Weaver's Guild"));
    for field in ["Original file", "A study in blue", "description", "private-pictures"] {
        assert!(!data.contains(field));
    }
    assert_eq!(
        success(&home, &["theme", "validate", target.to_str().unwrap(), "--json"])["id"],
        "paper"
    );
    assert_eq!(success(&home, &["appearance", "get", "--json"]), before);
}

#[test]
fn base24_flags_and_json_keep_the_extended_palette_through_portable_export() {
    let home = TempHome::new("import-base24");
    let catalog: CatalogDescription = serde_json::from_slice(&home.run(&["describe"], None).stdout).unwrap();
    let create = catalog
        .actions
        .iter()
        .find(|a| a.thing == "theme" && a.act == "create")
        .unwrap();
    let formats = &create.input_schema["properties"]["import"]["oneOf"][0]["properties"]["format"]["enum"];
    assert!(formats.as_array().unwrap().iter().any(|f| f == "base24"));
    let help = String::from_utf8(home.run(&["theme", "create", "--help"], None).stdout).unwrap();
    assert!(help.contains("base24") && help.contains("YAML"));
    let path = home.root.join("Original palette.yaml");
    fs::write(
        &path,
        include_str!("../../../../src/appearance/library/tests/base24/lagoon.yaml"),
    )
    .unwrap();
    let before = success(&home, &["appearance", "get", "--json"]);
    let file = path.to_str().unwrap();
    let flags = ["theme", "create", "Reef", "--import", "base24", file, "--json"];
    let one = success(&home, &flags);
    let input = json!({"name":"Cay","import":{"format":"base24","path":path}});
    let two = success(&home, &["theme", "create", "--input", &input.to_string(), "--json"]);
    assert_eq!(one["import"], two["import"]);
    assert_eq!(one["import"]["source"], "Base24 · Blue Lagoon");
    assert_eq!(one["import"]["export"], "private-pictures");
    assert_eq!(one["backgrounds"], json!([]));
    assert!(
        !home
            .run(&["theme", "create", "Bay", "--import", "base16", file], None)
            .status
            .success()
    );
    fs::remove_file(&path).unwrap();

    let shown = success(&home, &["theme", "show", "reef", "--json"]);
    let roles = &shown["roles"];
    assert_eq!(shown["credits"], one["import"]["credits"]);
    assert_eq!(roles["ansi10"]["value"], "#9ce8b2");
    assert_eq!(roles["ansi10"]["link"], "custom");
    let target = home.root.join("Export");
    let flags = [
        "theme",
        "export",
        "--theme",
        "reef",
        "--expected-version",
        one["version"].as_str().unwrap(),
        "--author",
        "Reef Studio",
        "--license",
        "CC-BY-4.0",
        "--to",
        target.to_str().unwrap(),
        "--json",
    ];
    let review = success(&home, &flags);
    assert!(!target.exists());
    success(
        &home,
        &[&flags[..], &["--confirm", review["review"].as_str().unwrap()]].concat(),
    );
    let data = fs::read_to_string(target.join("theme.json")).unwrap();
    let manifest: Value = serde_json::from_str(&data).unwrap();
    let colors = &manifest["variants"]["dark"]["colors"];
    assert_eq!(colors["surface_elevated"], "#0e1b27");
    assert_eq!(colors["on_accent"], "#061017");
    for (i, entry) in colors["ansi"].as_array().unwrap().iter().enumerate() {
        assert_eq!(*entry, roles[format!("ansi{i}")]["value"]);
    }
    assert!(data.contains("Blue Lagoon · Reef Studio · CC-BY-4.0"));
    for private in [
        "Original palette",
        "tropical",
        "description",
        "private-pictures",
        "base12",
    ] {
        assert!(!data.contains(private));
    }
    assert_eq!(
        success(&home, &["theme", "validate", target.to_str().unwrap(), "--json"])["id"],
        "reef"
    );
    assert_eq!(success(&home, &["appearance", "get", "--json"]), before);
}

#[test]
fn ghostty_flags_and_json_share_the_report_and_export_only_the_approved_colors_and_credits() {
    let home = TempHome::new("import-ghostty");
    let catalog: CatalogDescription = serde_json::from_slice(&home.run(&["describe"], None).stdout).unwrap();
    let create = catalog
        .actions
        .iter()
        .find(|a| a.thing == "theme" && a.act == "create")
        .unwrap();
    let formats = &create.input_schema["properties"]["import"]["oneOf"][0]["properties"]["format"]["enum"];
    assert!(formats.as_array().unwrap().iter().any(|f| f == "ghostty"));
    let help = String::from_utf8(home.run(&["theme", "create", "--help"], None).stdout).unwrap();
    assert!(help.contains("--import ghostty") && help.contains("Ghostty"));
    let path = home.root.join("Source colors.ghostty");
    fs::write(
        &path,
        include_str!("../../../../src/appearance/library/tests/ghostty/harbor.ghostty"),
    )
    .unwrap();
    let config = home.xdg_config.join("ghostty/config");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(&config, "font-size = 14\n").unwrap();
    let before = success(&home, &["appearance", "get", "--json"]);
    let flags = [
        "theme",
        "create",
        "Gull",
        "--import",
        "ghostty",
        path.to_str().unwrap(),
        "--json",
    ];
    let one = success(&home, &flags);
    let input = json!({"name":"Gale","import":{"format":"ghostty","path":path}});
    let two = success(&home, &["theme", "create", "--input", &input.to_string(), "--json"]);
    assert_eq!(one["import"], two["import"]);
    assert_eq!(one["import"]["source"], "Ghostty · Harbor Light");
    assert_eq!(one["import"]["export"], "private-pictures");
    assert_eq!(one["backgrounds"], json!([]));
    let input = json!({"name":"Tern","import":{"format":"ghostty","path":path}});
    let output = home.run(&["theme", "create", "--input", &input.to_string()], None);
    assert!(output.status.success());
    fs::remove_file(&path).unwrap();
    let message = String::from_utf8(output.stdout).unwrap();
    for text in [
        "Ghostty · Harbor Light",
        "Cursor → Accent",
        "ANSI 0–15",
        "config-file",
        "permission",
    ] {
        assert!(message.contains(text), "{message}");
    }
    let shown = success(&home, &["theme", "show", "gull", "--json"]);
    assert_eq!(shown["credits"], one["import"]["credits"]);
    let roles = &shown["roles"];
    for (role, color) in [
        ("on-accent", "#123140"),
        ("selection", "#445d84"),
        ("ansi6", "#5eced0"),
        ("ansi12", "#97c5ff"),
    ] {
        assert_eq!(roles[role]["value"], color);
    }
    for role in ["on-accent", "selection", "ansi6"] {
        assert_eq!(roles[role]["link"], "custom", "{role}");
    }
    let target = home.root.join("Portable");
    let export = [
        "theme",
        "export",
        "--theme",
        "gull",
        "--expected-version",
        one["version"].as_str().unwrap(),
        "--author",
        "Signal House",
        "--license",
        "CC-BY-4.0",
        "--to",
        target.to_str().unwrap(),
        "--json",
    ];
    let review = success(&home, &export);
    assert!(!target.exists());
    success(
        &home,
        &[&export[..], &["--confirm", review["review"].as_str().unwrap()]].concat(),
    );
    let data = fs::read_to_string(target.join("theme.json")).unwrap();
    assert!(data.contains("Harbor Light · Signal House · Breakwater · CC-BY-4.0"));
    for private in [
        "Source colors",
        "command",
        "config-file",
        "unused",
        "selection-foreground",
        "private-pictures",
    ] {
        assert!(!data.contains(private));
    }
    let manifest: Value = serde_json::from_str(&data).unwrap();
    let colors = &manifest["variants"]["dark"]["colors"];
    assert_eq!(colors["details"]["selection"], "#445d84");
    assert_eq!(colors["ansi"][12], "#97c5ff");
    assert_eq!(
        success(&home, &["theme", "validate", target.to_str().unwrap(), "--json"])["id"],
        "gull"
    );
    assert_eq!(success(&home, &["appearance", "get", "--json"]), before);
    assert_eq!(fs::read_to_string(config).unwrap(), "font-size = 14\n");
    assert!(!home.appearance_paths().config_dir().join("ghostty.conf").exists());
}

#[test]
fn a_marketplace_search_is_refused_before_any_request_when_its_words_are_wrong() {
    let home = TempHome::new("marketplace");
    for flags in [
        &["--tone", "dark"][..],
        &["--appearance"],
        &["--appearance", "sepia"],
        &["--offset", "-1"],
        &["--offset", "1", "--offset", "2"],
        &["--input", r#"{"words":"bay"}"#],
    ] {
        let out = home.run(&[&["theme", "marketplace"], flags].concat(), None);
        assert!(!out.status.success(), "{flags:?}");
    }
    assert!(!home.root.join(".cache").exists());
}
