// SPDX-License-Identifier: MIT

use super::*;
use serde_json::json;

struct Desk(TempHome);

impl Desk {
    fn new(label: &str) -> Self {
        Self(TempHome::new(label))
    }

    fn run(&self, args: &[&str]) -> Value {
        let result = self.0.run(&[args, &["--json"]].concat(), None);
        assert!(
            result.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice(&result.stdout).unwrap()
    }

    fn text(&self, args: &[&str]) -> String {
        let result = self.0.run(args, None);
        assert!(result.status.success(), "{args:?} {result:?}");
        String::from_utf8(result.stdout).unwrap()
    }

    fn refuse(&self, args: &[&str]) -> String {
        let result = self.0.run(args, None);
        assert!(!result.status.success(), "{args:?}");
        assert!(result.stdout.is_empty());
        String::from_utf8(result.stderr).unwrap()
    }

    fn show(&self, id: &str) -> Value {
        self.run(&["theme", "show", id])
    }

    fn edit(&self, id: &str, args: &[&str]) -> Value {
        let version = self.show(id)["version"].as_str().unwrap().to_owned();
        self.run(&[&["theme", "edit", id, "--expected-version", &version], args].concat())
    }

    fn listed(&self, hidden: bool) -> Vec<String> {
        let args: &[&str] = if hidden {
            &["theme", "list", "--hidden"]
        } else {
            &["theme", "list"]
        };
        let page = self.run(args);
        let themes = page["themes"].as_array().unwrap().iter();
        themes.map(|theme| theme["id"].as_str().unwrap().to_owned()).collect()
    }
}

#[test]
fn a_theme_is_made_edited_copied_and_deleted_across_commands_without_changing_the_desktop() {
    let desk = Desk::new("library");
    let before = desk.run(&["appearance", "get"]);
    let args = [
        "theme",
        "create",
        "Sea Glass",
        "--appearance=light",
        "--accent",
        "#103b64",
    ];
    let created = desk.run(&args);
    assert_eq!(
        (&created["id"], &created["appearance"]),
        (&json!("sea-glass"), &json!("light"))
    );
    assert_eq!(created["backgrounds"], json!([]));
    let store = desk.0.appearance_paths().theme_store();
    let black = store.get_theme("nullkeel-black").unwrap();
    let file = store.resolve_background_path(&black, Some("black.png")).unwrap();
    let input = desk.0.root.join("Picture with spaces.png");
    fs::copy(file, &input).unwrap();
    let path = input.to_str().unwrap();
    let edited = desk.edit("sea-glass", &["--image", path, "--study=monochrome", "--name", "Ink"]);
    assert_eq!((&edited["id"], &edited["name"]), (&json!("sea-glass"), &json!("Ink")));
    assert_eq!(edited["backgrounds"], json!(["picture-with-spaces.png"]));
    assert_ne!(edited["version"], created["version"]);
    fs::remove_file(&input).unwrap();
    let copy = desk.run(&["theme", "create", "Ink Wash", "--from", "sea-glass"]);
    assert_eq!(
        (&copy["appearance"], &copy["backgrounds"]),
        (&json!("light"), &edited["backgrounds"])
    );
    let night = desk.run(&["theme", "create", "Ink Night", "--counterpart", "sea-glass"]);
    assert_eq!(
        (&night["appearance"], &night["contrast"]["failing"]),
        (&json!("dark"), &json!(0))
    );
    let version = copy["version"].as_str().unwrap();
    let old = created["version"].as_str().unwrap();
    for args in [
        &["create", "Ink"][..],
        &["create", "Nord"],
        &["create", "Blue", "--appearance", "blue"],
        &["create", "--image", "x"],
        &["create", "Blue", "--from", "nord", "--counterpart", "nord"],
        &["create", "Blue", "--from", "nord", "--from", "nord"],
        &["create", "--input", r#"{"name":"Other","image":"relative.png"}"#],
        &["edit", "ink-wash", "--name", "Blue"],
        &["edit", "ink-wash", "--expected-version", version],
        &["edit", "ink-wash", "--expected-version", version, "--remove", "2"],
        &["edit", "ink-wash", "--expected-version", version, "--name", "Ink"],
        &["edit", "sea-glass", "--expected-version", old, "--name", "Changed"],
        &["delete", "ink-wash"],
        &["delete", "ink-wash", "--expected-version", old],
        &["show"],
        &["show", "absent"],
        &["show", "../nord"],
    ] {
        desk.refuse(&[&["theme"], args].concat());
    }
    let deleted = desk.run(&["theme", "delete", "ink-wash", "--expected-version", version]);
    assert_eq!(deleted, json!({"id":"ink-wash","hidden":false,"desktop_theme":null}));
    desk.refuse(&["theme", "restore", "ink-wash"]);
    let ids = desk.listed(true);
    assert!(ids.contains(&"sea-glass".into()) && !ids.contains(&"ink-wash".into()));
    assert_eq!(desk.run(&["appearance", "get"]), before);
}

#[test]
fn a_shipped_theme_is_edited_reset_hidden_and_restored_by_its_id() {
    let desk = Desk::new("shipped");
    let original = desk.show("nord");
    let edited = desk.edit("nord", &["--color", "accent=#ff8800"]);
    assert_eq!(edited["id"], "nord");
    let shown = desk.show("nord");
    assert_eq!(
        (&shown["origin"], &shown["modified"]),
        (&json!("shipped"), &json!(true))
    );
    assert_eq!(shown["roles"]["accent"]["value"], "#ff8800");
    assert!(
        desk.text(&["theme", "show", "nord"])
            .contains("(Dark, shipped) · Modified")
    );
    let stale = original["version"].as_str().unwrap();
    for act in ["reset", "delete"] {
        let error = desk.refuse(&["theme", act, "nord", "--expected-version", stale]);
        assert!(error.contains("conflict"), "{error}");
        assert!(desk.text(&["theme", act, "--help"]).contains("--expected-version"));
    }
    let version = shown["version"].as_str().unwrap();
    let reset = desk.run(&["theme", "reset", "nord", "--expected-version", version]);
    assert_eq!(
        (&reset["version"], &reset["modified"]),
        (&original["version"], &json!(false))
    );
    assert_eq!(desk.show("nord"), original);

    desk.run(&["theme", "apply", "nord"]);
    let input = json!({"id":"nord","expected_version":stale}).to_string();
    let mut deleted = desk.run(&["theme", "delete", "--input", &input]);
    let applications = deleted.as_object_mut().unwrap().remove("applications").unwrap();
    assert_eq!(applications["revision"], 2);
    assert_eq!(
        deleted,
        json!({"id":"nord","hidden":true,"desktop_theme":"nullkeel-dark"})
    );
    assert_eq!(desk.run(&["appearance", "get"])["theme_id"], "nullkeel-dark");
    assert!(!desk.listed(false).contains(&"nord".into()) && desk.listed(true).contains(&"nord".into()));
    for args in [&["apply", "nord"][..], &["preview", "nord"], &["create", "Nord"]] {
        desk.refuse(&[&["theme"], args].concat());
    }
    let restored = desk.run(&["theme", "restore", "nord"]);
    assert_eq!(
        (&restored["hidden"], &restored["version"]),
        (&json!(false), &original["version"])
    );
    assert_eq!(desk.listed(false), desk.listed(true));
}

#[test]
fn colors_are_set_linked_again_and_corrected_and_the_applied_theme_waits_for_apply() {
    let desk = Desk::new("colors");
    desk.run(&["theme", "create", "Bluff"]);
    let before = desk.run(&["theme", "apply", "bluff"]);
    desk.edit("bluff", &["--color", "accent=#ffbb44", "--color=keyword=#aabbcc"]);
    let shown = desk.show("bluff");
    assert_eq!(shown["roles"].as_object().unwrap().len(), 36);
    assert_eq!(shown["roles"]["accent"]["value"], "#ffbb44");
    assert_eq!(shown["roles"]["ansi6"], json!({"value":"#ffbb44","link":"linked"}));
    assert_eq!(shown["roles"]["keyword"], json!({"value":"#aabbcc","link":"custom"}));
    desk.edit("bluff", &["--relink", "keyword"]);
    assert_eq!(desk.show("bluff")["roles"]["keyword"]["link"], "linked");
    let unreadable = desk.edit("bluff", &["--color", "text=#203040"]);
    assert_ne!(unreadable["contrast"]["failing"], 0);
    let correction = desk.show("bluff")["roles"]["text"]["correction"].clone();
    assert!(correction.is_string());
    let corrected = desk.edit("bluff", &["--correct"]);
    assert_eq!(corrected["contrast"]["failing"], unreadable["contrast"]["remaining"]);
    assert_eq!(desk.show("bluff")["roles"]["text"]["value"], correction);
    let text = desk.text(&["theme", "show", "bluff"]);
    assert!(text.contains("Keyword") && text.contains("Linked"), "{text}");
    let after = desk.run(&["appearance", "get"]);
    assert_eq!(after["revision"], before["revision"]);
    assert_eq!(
        (&after["accent"], &after["theme_changed"]),
        (&before["accent"], &json!(true))
    );
    let applied = desk.run(&["theme", "apply", "bluff"]);
    assert_eq!(
        (&applied["accent"], &applied["theme_changed"]),
        (&json!("#ffbb44"), &json!(false))
    );
}

#[test]
fn repeated_color_flags_set_the_roles_a_json_list_sets() {
    let desk = Desk::new("palette-flags");
    let flags = ["--color", "canvas=#0c161c", "--color=text=#e8f1f2"];
    let list = r##"[{"role":"text","value":"#e8f1f2"},{"role":"canvas","value":"#0c161c"}]"##;
    desk.run(&[&["theme", "create", "Flags"], &flags[..]].concat());
    desk.run(&[
        "theme",
        "create",
        "--input",
        &format!(r#"{{"name":"List","colors":{list}}}"#),
    ]);
    desk.run(&["theme", "create", "Edited"]);
    desk.edit("edited", &flags);
    let colors = |id: &str| desk.show(id)["roles"].clone();
    assert_eq!(colors("flags")["canvas"]["value"], "#0c161c");
    for id in ["list", "edited"] {
        assert_eq!(colors(id), colors("flags"), "{id}");
    }
    let version = desk.show("edited")["version"].as_str().unwrap().to_owned();
    for (args, named) in [
        (&["--color=muted=#93a4b3", "--color=muted=#93a4b3"][..], "muted: "),
        (&["--color=muted=#93a4b3", "--color=mutde=#93a4b3"], "mutde"),
        (&["--color=muted=#93a4b3", "--correct"], "one color operation"),
        (&["--color=muted"], "Usage: crowbar theme edit"),
        (&["--color=muted=#00000000"], "muted"),
        (&["--relink", "ansi16"], "ansi16"),
        (&["--lock-color", "muted"], "Usage: crowbar theme edit"),
    ] {
        let edit = ["theme", "edit", "edited", "--expected-version", &version];
        let message = desk.refuse(&[&edit[..], args].concat());
        assert!(message.contains(named), "{message}");
    }
    assert_eq!(colors("edited"), colors("flags"));
}

#[test]
fn generated_wallpapers_keep_their_recipe_and_every_edit_names_the_version_it_expects() {
    let desk = Desk::new("generated");
    let before = desk.run(&["appearance", "get"]);
    desk.run(&["theme", "create", "Hills"]);
    assert_eq!(desk.show("hills")["recipes"], json!({}));
    let first = desk.edit(
        "hills",
        &[
            "--generate",
            "geometry",
            "--seed=4294967295",
            "--composition",
            "left",
            "--contrast",
            "high",
            "--complexity=low",
            "--color",
            "accent=#e5bb66",
        ],
    );
    let name = "geometry-4294967295.cbart";
    assert_eq!(first["backgrounds"], json!([name]));
    let shown = desk.show("hills");
    let art = &shown["recipes"][name];
    assert_eq!(
        art["settings"],
        json!({"generator":"geometry","seed":4294967295_u32,"composition":"left","contrast":"high","complexity":"low"})
    );
    assert_eq!(art["colors"]["accent"], "#e5bb66");
    let version = shown["version"].as_str().unwrap();
    for args in [
        &["--generate", "waves"][..],
        &["--seed", "1"],
        &["--generate", "grain", "--seed", "4294967296"],
        &["--generate", "waves", "--seed", "1", "--contrast", "off"],
        &["--generate", "waves", "--seed", "1", "--seed=2"],
        &["--generate", "waves", "--seed", "1", "--recolor"],
        &["--generate", "waves", "--seed", "1", "--replace=3"],
        &["--generate", "waves", "--seed", "1", "--remove=0"],
        &["--generate", "unknown", "--seed", "1"],
    ] {
        desk.refuse(&[&["theme", "edit", "hills", "--expected-version", version], args].concat());
    }
    let reject = |generate: Value| {
        let input = json!({"id":"hills","expected_version":version,"name":"Ridge","generate":generate});
        desk.refuse(&["theme", "edit", "--input", &input.to_string()]);
    };
    reject(json!(["waves", 1, "left", "low", "high", 0, false]));
    reject(Value::Null);
    reject(json!({"generator":{"waves":null},"seed":1,"replace":0}));
    reject(json!({"generator":"waves","seed":1,"composition":{"left":null}}));
    reject(json!({"generator":"waves","seed":1,"shader":"custom"}));
    for field in [
        "generator",
        "seed",
        "composition",
        "contrast",
        "complexity",
        "replace",
        "recolor",
    ] {
        let mut generate = json!({"generator":"waves","seed":1,"replace":0});
        generate[field] = Value::Null;
        reject(generate);
    }
    for recolor in [false, true] {
        reject(json!({"generator":"waves","seed":1,"recolor":recolor}));
    }
    assert_eq!(desk.show("hills"), shown);

    let next = desk.edit(
        "hills",
        &["--generate=landscape", "--seed", "0", "--color", "accent=#627fc0"],
    );
    assert_eq!(next["backgrounds"], json!(["landscape-0.cbart", name]));
    let input = json!({"id":"hills","expected_version":next["version"],
        "generate":{"generator":"waves","seed":8,"replace":1,"recolor":false}});
    let updated = desk.run(&["theme", "edit", "--input", &input.to_string()]);
    assert_eq!(updated["backgrounds"], json!(["waves-8.cbart", "landscape-0.cbart"]));
    let recipes = desk.show("hills")["recipes"].clone();
    assert_eq!(recipes["waves-8.cbart"]["colors"], art["colors"]);
    assert_eq!(recipes["waves-8.cbart"]["settings"]["composition"], "left");
    assert_eq!(recipes["landscape-0.cbart"]["settings"]["composition"], "right");
    assert_eq!(recipes["landscape-0.cbart"]["colors"]["accent"], "#627fc0");
    desk.edit(
        "hills",
        &["--generate=waves", "--seed", "9", "--replace=0", "--recolor"],
    );
    let recipes = desk.show("hills")["recipes"].clone();
    assert_eq!(recipes["waves-9.cbart"]["colors"]["accent"], "#627fc0");
    let text = desk.text(&["theme", "show", "hills"]);
    assert!(
        text.contains("0  waves-9.cbart  Waves · seed 9") && text.contains("Landscape"),
        "{text}"
    );
    let help = desk.text(&["theme", "edit", "--help"]);
    assert!(help.contains("--generate") && help.contains("--composition") && help.contains("--recolor"));
    assert_eq!(desk.run(&["appearance", "get"]), before);
}

#[test]
fn export_reviews_before_writing_and_stdin_cannot_change_the_approved_copy() {
    let desk = Desk::new("theme-export");
    let home = &desk.0;
    let target = home.root.join("New release");
    desk.run(&["theme", "create", "Bluff"]);
    let edited = desk.edit("bluff", &["--generate", "waves", "--seed", "47"]);
    let version = edited["version"].as_str().unwrap();
    let source = json!({"theme":"bluff","expected_version":version,"author":"The coast","license":"CC-BY-4.0"});
    let mut args = json!({"source":source,"destination":target});
    let flags = [
        "theme",
        "export",
        "--theme",
        "bluff",
        "--expected-version",
        version,
        "--author",
        "The coast",
        "--license",
        "CC-BY-4.0",
        "--to",
        target.to_str().unwrap(),
    ];
    let text = desk.text(&flags);
    assert!(
        text.contains("Nothing written") && text.contains("stay private"),
        "{text}"
    );
    let preview = desk.run(&flags);
    assert!(text.contains(preview["review"].as_str().unwrap()));
    assert_eq!(preview["included"], json!([]));
    assert_eq!(preview, desk.run(&["theme", "export", "--input", &args.to_string()]));
    assert!(!target.exists());
    for extra in [
        &["--include-generated"][..],
        &["--to", "."],
        &["--bundle", "."],
        &["--author=Anonymous"],
        &["--include", "waves-1"],
        &["--confirm", "yes"],
        &["--force"],
    ] {
        desk.refuse(&[&flags[..], extra].concat());
    }
    args["confirm"] = preview["review"].clone();
    let reject = |args: &Value| {
        let out = home.run(&["theme", "export", "--input", "-"], Some(&args.to_string()));
        assert!(!out.status.success(), "{args}");
    };
    for (key, bad) in [
        ("source", json!(["bluff", version, "The coast", "CC-BY-4.0"])),
        ("confirm", Value::Null),
        ("destination", json!("relative")),
        ("overwrite", json!(true)),
    ] {
        let mut invalid = args.clone();
        invalid[key] = bad;
        reject(&invalid);
    }
    for (key, bad) in [
        ("theme", json!("../bluff")),
        ("author", json!("Other")),
        ("license", json!("None")),
        ("expected_version", json!("0123456789abcdef")),
        ("expected_version", Value::Null),
        ("with_photos", json!(true)),
    ] {
        let mut invalid = args.clone();
        invalid["source"][key] = bad;
        reject(&invalid);
    }
    assert!(!target.exists());
    let done = home.run(&["theme", "export", "--input", "-", "--json"], Some(&args.to_string()));
    assert!(done.status.success());
    assert_eq!(serde_json::from_slice::<Value>(&done.stdout).unwrap()["written"], true);
    let report = desk.run(&["theme", "validate", target.to_str().unwrap()]);
    assert_eq!(
        (&report["id"], &report["variants"]),
        (&json!("bluff"), &json!(["dark"]))
    );
    assert_eq!(report["export_restrictions"], json!([]));
    let copy = home.root.join("Second");
    let again = [
        "theme",
        "export",
        "--bundle",
        target.to_str().unwrap(),
        "--to",
        copy.to_str().unwrap(),
    ];
    let review = desk.run(&again);
    desk.run(&[&again[..], &["--confirm", review["review"].as_str().unwrap()]].concat());
    assert_eq!(
        fs::read(target.join("theme.json")).unwrap(),
        fs::read(copy.join("theme.json")).unwrap()
    );
    assert!(!home.appearance_paths().theme_store().appearance_directory().exists());
}
