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
fn changing_a_desktop_role_keeps_the_schemes_bright_colors_and_independent_inks() {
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
