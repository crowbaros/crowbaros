// SPDX-License-Identifier: MIT

use super::*;
use serde_json::json;

const COLORS: &str = include_str!("../../../../src/appearance/drafts/tests/omarchy/colors.toml");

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
    assert_eq!(one["pictures"], 1);
    fs::remove_dir_all(&root).unwrap();
    let list = home.run(&["theme", "drafts", "--colors", "sea"], None);
    assert!(list.status.success());
    let detail = String::from_utf8(list.stdout).unwrap();
    for label in ["Estuary", "Sunrise collective", "Inferred", "Skipped", "private"] {
        assert!(detail.contains(label), "{detail}");
    }
    let target = home.root.join("Copy");
    let flags = [
        "theme",
        "export",
        "--draft",
        "sea",
        "--expected-revision",
        "1",
        "--author",
        "Harbor Studio",
        "--license",
        "CC-BY-4.0",
        "--to",
        target.to_str().unwrap(),
        "--json",
    ];
    let review = success(&home, &flags);
    assert_eq!(review["excluded"][0]["reason"], "Private picture");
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
fn a_palette_is_one_local_source_and_mixed_or_malformed_arguments_create_nothing() {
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
