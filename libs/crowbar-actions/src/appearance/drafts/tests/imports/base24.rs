// SPDX-License-Identifier: MIT

use super::*;

const LAGOON: &str = include_str!("../base24/lagoon.yaml");

#[test]
fn base24_keeps_all_twenty_four_colors_in_the_saved_draft_and_orders_the_bright_slots_by_ansi() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let file = home.path().join("scheme.yaml");
    fs::write(&file, LAGOON).unwrap();
    let run = |act, args| run_json("theme", act, args, &paths).unwrap().1;
    let before = run("list", json!({}));
    let draft = run(
        "create",
        json!({"name":"Atoll", "import":{"format":"base24","path":file}}),
    );
    assert_eq!(draft["variant"], "dark");
    assert_eq!(draft["pictures"], 0);
    let report = &draft["import"];
    assert_eq!(report["source"], "Base24 · Blue Lagoon");
    assert_eq!(report["credits"], "Blue Lagoon · Reef Studio · CC-BY-4.0");
    assert_eq!(report["skipped"], "description");
    assert_eq!(report["export"], "private-pictures");
    assert!(report["inferred"].as_str().unwrap().contains("Tone"));
    assert!(!draft.to_string().contains("tropical"));
    fs::remove_file(file).unwrap();
    let saved = open_draft(&paths, "atoll").unwrap();
    let c = saved.colors();
    assert_eq!(
        (c.canvas, c.surface, c.surface_elevated),
        (0x152531, 0x223849, 0x0e1b27)
    );
    assert_eq!((c.line, c.muted, c.text), (0x829bad, 0xaac5d5, 0xd5e7ee));
    assert_eq!((c.accent, c.on_accent, c.focus), (0x71b9ed, 0x061017, 0xe9f8fa));
    assert_eq!((c.danger, c.warning, c.success), (0xee766f, 0xe4bf60, 0x76cc95));
    let inks = c.inks();
    assert_eq!(
        (inks.selection, inks.comment, inks.keyword),
        (0x3a5e71, 0x829bad, 0xbea1e6)
    );
    assert_eq!(
        (inks.string, inks.number, inks.punctuation),
        (0x76cc95, 0xffae74, 0xde9c83)
    );
    assert_eq!(
        c.ansi,
        [
            0x152531, 0xee766f, 0x76cc95, 0xe4bf60, 0x71b9ed, 0xbea1e6, 0x6ac7ce, 0xd5e7ee, 0x829bad, 0xff948a,
            0x9ce8b2, 0xffda81, 0x9bd4ff, 0xdfc1ff, 0x97eef1, 0xffffff,
        ]
    );
    let review = saved.saved().unwrap().review(saved.variant).unwrap();
    assert_eq!(ThemeTrial::stage_draft(&paths, &review).unwrap().design().colors, c);
    assert_eq!(run("list", json!({})), before);
    assert!(paths.theme_store().saved_appearance().unwrap().is_none());
}

#[test]
fn desktop_edits_preserve_the_imported_terminal_colors_and_independent_inks() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let file = home.path().join("scheme.yml");
    fs::write(&file, LAGOON).unwrap();
    let run = |act, args| run_json("theme", act, args, &paths).unwrap().1;
    let draft = run("create", json!({"name":"Cay","import":{"format":"base24","path":file}}));
    let original = open_draft(&paths, "cay").unwrap().colors();
    for (i, role) in ["accent", "danger", "warning", "success", "muted", "text"]
        .iter()
        .enumerate()
    {
        let edit = json!({"id":"cay","expected_revision":i+1,"color":{"action":"set","role":role,"value":"#d8d5ed"}});
        assert_eq!(run("edit", edit)["import"], draft["import"]);
        let current = open_draft(&paths, "cay").unwrap().colors();
        assert_eq!(current.ansi, original.ansi, "{role}");
        assert_eq!((current.focus, current.on_accent), (0xe9f8fa, 0x061017));
    }
    let edit = json!({"id":"cay","expected_revision":7,"color":{"action":"set","role":"ansi10","value":"#b9f59c"}});
    run("edit", edit);
    let mut expected = original.ansi;
    expected[10] = 0xb9f59c;
    run("save", json!({"id":"cay","expected_revision":8}));
    let store = paths.theme_store();
    let theme = store.get_theme("cay").unwrap();
    assert_eq!(theme.colors.ansi, expected);
    assert_eq!(theme.colors.success, 0xd8d5ed);
    assert_eq!(theme.credits.as_deref(), draft["import"]["credits"].as_str());
    assert!(store.saved_appearance().unwrap().is_none());
}

#[test]
fn the_import_report_explains_where_the_extended_colors_went() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let file = home.path().join("lagoon.yml");
    fs::write(&file, LAGOON).unwrap();
    let args = json!({"name":"Reef", "import":{"format":"base24","path":file}});
    let (action, draft) = run_json("theme", "create", args, &paths).unwrap();
    let report = &draft["import"];
    let message = format_human(action, &draft);
    let desktop = report["mapping"]["desktop"].as_str().unwrap();
    for pair in ["base10 → Elevated", "base11 → On accent", "base06 → Focus"] {
        assert!(desktop.contains(pair));
    }
    let terminal = report["mapping"]["terminal"].as_str().unwrap();
    assert!(terminal.contains("ANSI 9–14"));
    assert!(terminal.contains("base12, base14, base13, base16, base17 and base15"));
    assert!(message.contains(desktop) && message.contains(terminal));
    let inferred = report["inferred"].as_str().unwrap();
    for mapped in ["Elevated", "On accent", "Focus", "ANSI"] {
        assert!(!inferred.contains(mapped), "{mapped}");
    }
    assert!(terminal.contains("ANSI 7 (white) uses base05"));
    for detail in [json!({"colors":"reef"}), json!({"wallpapers":"reef"})] {
        let (_, page) = run_json("theme", "drafts", detail, &paths).unwrap();
        assert_eq!(page["drafts"][0]["import"], *report);
    }
}

const SALT: &str = include_str!("../base24/salt.yml");

#[test]
fn flat_and_nested_base24_schemes_keep_the_same_roles_regardless_of_field_order() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("salt.yml");
    let load = |text: &str| {
        fs::write(&file, text).unwrap();
        let draft = import_palette(&file, Some(ImportFormat::Base24)).unwrap();
        (draft.variant, draft.colors(), draft.import_report().unwrap().clone())
    };
    let original = load(SALT);
    assert_eq!(original.0, crowbar_theme::Appearance::Light);
    assert_eq!((original.1.canvas, original.1.ansi[15]), (0xf7f4ed, 0x001122));
    assert_eq!(
        (original.1.surface_elevated, original.1.on_accent),
        (0xfcfbf7, 0xffffff)
    );
    assert!(
        !serde_json::to_value(&original.2).unwrap()["inferred"]
            .as_str()
            .unwrap()
            .contains("Tone")
    );
    let entries = SALT
        .lines()
        .rev()
        .filter(|line| line.starts_with("base"))
        .map(|row| format!("  {row} # color"))
        .collect::<Vec<_>>()
        .join("\r\n");
    let nested =
        format!("name: Salt Flats\r\nsystem: base24\r\nvariant: light\r\nauthor: Reef Studio\r\npalette:\r\n{entries}");
    assert_eq!(load(&nested), original);
}

#[test]
fn the_picker_only_recognizes_base24_slots_from_base10_through_base17() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("scheme.yml");
    let base = include_str!("../base16/dark.yaml");
    for key in ["base10", "base14", "base17", "base18", "base1A", "base1Z", "base1_"] {
        fs::write(&file, format!("{base}\n{key}: 112233\n")).unwrap();
        let error = import_palette(&file, None).unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidInput);
        let extended = matches!(key, "base10" | "base14" | "base17");
        if extended {
            assert!(error.message.contains("Base24 scheme needs"), "{key}");
        } else {
            assert_eq!(error.message, format!("Base16 has no color named {key}."));
        }
    }
    fs::write(&file, format!("{SALT}\nbase18: unused\n")).unwrap();
    let error = import_palette(&file, None).unwrap_err();
    assert_eq!(error.message, "Base24 has no color named base18.");
}

#[test]
fn incomplete_or_mislabeled_extended_schemes_leave_no_draft_or_desktop_changes() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let file = home.path().join("salt.yml");
    let refused = |format, text: &str| {
        fs::write(&file, text).unwrap();
        let args = json!({"name":"Bay","import":{"format":format,"path":file}});
        let err = run_json("theme", "create", args, &paths).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
        assert!(!err.to_string().contains("unused"));
        assert!(!paths.config_dir().exists());
    };
    for line in SALT.lines().filter(|line| line.starts_with("base")) {
        let key = line.split_once(':').unwrap().0;
        refused("base24", &SALT.replace(line, ""));
        refused("base24", &SALT.replace(line, &format!("{key}: unused")));
        refused("base24", &format!("{SALT}{key}: 112233"));
    }
    for input in [
        include_str!("../base24/invalid.yaml").to_owned(),
        include_str!("../base16/dark.yaml").to_owned(),
        LAGOON.replace("system: base24", "system: base16"),
        LAGOON.replace("  base17", "base17"),
        format!("{SALT}base18: 112233"),
        format!("{SALT}base0F: 123456"),
        format!("{SALT}other: !unused"),
        format!("#!/bin/false\n{SALT}"),
    ] {
        refused("base24", &input);
    }
    refused("base16", SALT);
}
