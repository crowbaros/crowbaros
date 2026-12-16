// SPDX-License-Identifier: MIT

use super::*;
use sha2::{Digest, Sha256};

fn save_at(home: &TempHome, seconds: u64, agent: bool, flags: &[&str]) {
    let mut args = vec!["appearance", "set"];
    args.extend(flags);
    let hint = [("CROWBAR_THREAD_ID", "private-example-thread")];
    let out = home.run_with_env(&args, None, if agent { &hint } else { &[] });
    assert!(out.status.success(), "{out:?}");
    let dir = home.xdg_config.join("crowbaros/appearance");
    let path = dir.join("active.json");
    let mut head: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let record = head["record"].as_str().unwrap();
    let mut edit: Value =
        serde_json::from_slice(&fs::read(dir.join(format!("revision-{record}.json"))).unwrap()).unwrap();
    edit["unix_seconds"] = json!(seconds);
    let bytes = serde_json::to_vec(&edit).unwrap();
    let digest = format!("{:x}", Sha256::digest(&bytes));
    fs::write(dir.join(format!("revision-{digest}.json")), bytes).unwrap();
    head["record"] = json!(digest);
    fs::write(path, serde_json::to_vec(&head).unwrap()).unwrap();
}

fn local(home: &TempHome, flags: &[&str]) -> Value {
    let mut args = vec!["appearance", "history", "--json"];
    args.extend(flags);
    let out = home.run_with_env(&args, None, &[("TZ", "America/New_York")]);
    assert!(out.status.success(), "{out:?}");
    let output = String::from_utf8(out.stdout).unwrap();
    assert!(!output.contains("private-example-thread"));
    assert!(!output.contains(home.root.to_str().unwrap()));
    serde_json::from_str(&output).unwrap()
}

#[test]
fn each_local_day_uses_its_own_boundaries_and_both_occurrences_of_a_repeated_minute() {
    let home = TempHome::new("history-clock");
    for (i, seconds) in [
        1_730_606_399,
        1_730_606_400,
        1_730_611_801,
        1_730_615_459,
        1_730_696_399,
        1_730_696_400,
    ]
    .into_iter()
    .enumerate()
    {
        save_at(
            &home,
            seconds,
            i == 2,
            &[if i % 2 == 0 { "--studio=true" } else { "--studio=false" }],
        );
    }
    let before = result(&home, &["appearance", "history"]);
    let day = local(&home, &["--on", "2024-11-03"]);
    assert_eq!(day["lookup"]["total"], 4);
    assert_eq!(day["lookup"]["current_revision"], 6);
    assert_eq!(day["lookup"]["status"], "choose");
    assert_eq!(day["entries"][0]["revision"], 5);
    assert_eq!(day["entries"][3]["revision"], 2);
    let minute = local(&home, &["--on=2024-11-03", "--at=01:30"]);
    assert_eq!(minute["lookup"]["total"], 2);
    assert_eq!(minute["entries"][0]["local_time"], "2024-11-03T01:30:59-05:00");
    assert_eq!(minute["entries"][1]["local_time"], "2024-11-03T01:30:01-04:00");
    let one = local(&home, &["--input", r#"{"on":"2024-11-03","at":"01:30","agent":true}"#]);
    assert_eq!(one["lookup"]["status"], "single");
    assert_eq!(one["entries"], json!([minute["entries"][1]]));
    let none = local(&home, &["--on=2024-03-10", "--at=02:15"]);
    assert_eq!(none["lookup"]["status"], "missing");
    assert_eq!(none["entries"], json!([]));
    assert_eq!(result(&home, &["appearance", "history"]), before);
}

#[test]
fn an_older_pin_counts_even_after_a_full_page_and_after_the_clock_moves_back() {
    let home = TempHome::new("history-old-match");
    save_at(&home, 1_730_696_399, true, &["--theme=light"]);
    result(&home, &["appearance", "pin", "1"]);
    for i in 0..31 {
        save_at(
            &home,
            1_730_606_400,
            i == 30,
            &[if i % 2 == 0 { "--studio=true" } else { "--studio=false" }],
        );
    }
    let page = local(&home, &["--on=2024-11-03"]);
    assert_eq!(page["entries"].as_array().unwrap().len(), 30);
    assert_eq!(page["lookup"]["total"], 31);
    assert_eq!(page["next_before"], 3);
    let next = local(&home, &["--before=3", "--on=2024-11-03"]);
    assert_eq!(next["lookup"], page["lookup"]);
    assert_eq!(next["entries"][0]["revision"], 1);
    assert_eq!(next["entries"][0]["pinned"], true);
    assert_eq!(next["next_before"], Value::Null);
    let edits = local(&home, &["--agent"]);
    assert_eq!(edits["lookup"]["status"], "choose");
    assert_eq!(edits["lookup"]["total"], 2);
    assert_eq!(edits["entries"][1]["revision"], 1);
    result(&home, &["appearance", "pin", "1", "--remove"]);
    let kept = local(&home, &["--agent"]);
    assert_eq!(kept["lookup"]["status"], "single");
    assert_eq!(kept["entries"][0]["revision"], 32);
}

#[test]
fn missing_matches_and_invalid_dates_never_create_a_desktop_or_restore_a_nearby_entry() {
    let home = TempHome::new("history-missing");
    let missing = run(&home, &["appearance", "history", "--on", "Friday"], None);
    assert!(
        missing.contains("No saved") && missing.contains("30") && missing.contains("pinned"),
        "{missing}"
    );
    for args in [
        &["--on", "2025-02-29"][..],
        &["--on", "2024-2-29"],
        &["--on", "tomorrow"],
        &["--on", "today", "--at", "24:00"],
        &["--on", "today", "--at", "9:00"],
        &["--at", "11:00"],
        &["--on", "today", "--on", "Friday"],
        &["--agent", "--agent"],
        &["--agent=false"],
        &["--input", r#"{"on":null}"#],
        &["--input", r#"{"on":"today","at":null}"#],
        &["--input", r#"{"agent":null}"#],
        &["--input", r#"{"window":"example"}"#],
    ] {
        let mut request = vec!["appearance", "history"];
        request.extend(args);
        refused(&home, &request, ErrorKind::InvalidInput);
    }
    assert!(!home.xdg_config.exists());
}

#[test]
fn selecting_a_dated_revision_restores_that_choice_and_the_restore_is_itself_reversible() {
    let home = TempHome::new("history-reversible");
    save_at(&home, 1_730_606_400, false, &["--theme=light", "--high-contrast=true"]);
    save_at(&home, 1_730_615_459, true, &["--theme=warm-paper", "--style=soft"]);
    save_at(
        &home,
        1_730_696_400,
        false,
        &["--density=compact", "--high-contrast=false"],
    );
    let unchanged = result(&home, &["appearance", "history"]);
    let catalog: CatalogDescription = serde_json::from_slice(&home.run(&["describe"], None).stdout).unwrap();
    let history = catalog
        .actions
        .iter()
        .find(|a| a.thing == "appearance" && a.act == "history")
        .unwrap();
    assert!(!history.mutates && !history.needs_root);
    assert!(history.description.contains("ask which revision"));
    assert!(history.description.contains("confirm before restoring"));
    for flag in ["on", "at", "agent", "before"] {
        assert!(history.input_schema["properties"].get(flag).is_some());
    }
    let page = local(&home, &["--input", r#"{"on":"2024-11-03"}"#]);
    assert_eq!(page["lookup"]["status"], "choose");
    assert_eq!(page["entries"].as_array().unwrap().len(), 2);
    let human = home.run_with_env(
        &["appearance", "history", "--on=2024-11-03"],
        None,
        &[("TZ", "America/New_York")],
    );
    let human = String::from_utf8(human.stdout).unwrap();
    for text in [
        "Which revision",
        "00:00:00 -04:00",
        "01:30:59 -05:00",
        "Agent",
        "Current revision 3",
    ] {
        assert!(human.contains(text), "{human}");
    }
    assert_eq!(result(&home, &["appearance", "history"]), unchanged);
    let request =
        json!({"revision":page["entries"][1]["revision"],"expected_revision":page["lookup"]["current_revision"]});
    let restored = result(&home, &["appearance", "restore", "--input", &request.to_string()]);
    assert_eq!(restored["revision"], 4);
    assert_eq!(restored["theme_id"], "nullkeel-light");
    assert_eq!(restored["high_contrast"], true);
    let reverted = result(&home, &["theme", "undo", "4", "--expected-revision=4"]);
    assert_eq!(reverted["revision"], 5);
    let after = result(&home, &["appearance", "history"]);
    assert_eq!(after["entries"][0]["after"], unchanged["entries"][0]["after"]);
    assert_eq!(after["entries"][1]["after"], page["entries"][1]["after"]);
}

#[test]
fn an_agent_undo_reviews_the_named_edit_without_reverting_a_later_personal_choice() {
    let home = TempHome::new("agent-edit");
    save_at(&home, 1_730_606_400, true, &["--theme=light", "--style=glass"]);
    save_at(&home, 1_730_615_459, false, &["--density=compact"]);
    let before = result(&home, &["appearance", "history"]);
    let undo = ["theme", "undo", "1", "--agent", "--expected-revision=2"];
    let review = result(&home, &[&undo[..], &["--review"]].concat());
    assert_eq!(review["status"], "review");
    assert_eq!(review["revision"], 2);
    assert_eq!(review["source_from_agent"], true);
    assert_eq!(
        review["values"],
        json!([
            {"field":"theme","current":"nullkeel-light","proposed":"nullkeel-dark"},
            {"field":"style","current":"Glass","proposed":"Crowbar"}
        ])
    );
    assert_eq!(review["conflicts"], json!([]));
    assert!(review.get("applications").is_none());
    for args in [
        &["--agent"][..],
        &["1", "--agent"],
        &["--review"],
        &["2", "--agent", "--expected-revision=2"],
        &["1", "--review", "--overlap=replace", "--expected-revision=2"],
        &["1", "--agent", "--agent", "--expected-revision=2"],
        &["--input", r#"{"revision":1,"agent":null}"#],
        &["--input", r#"{"revision":1,"review":null}"#],
        &["--input", r#"{"revision":1,"review":true,"file":"example"}"#],
    ] {
        refused(&home, &[&["theme", "undo"][..], args].concat(), ErrorKind::InvalidInput);
    }
    assert_eq!(result(&home, &["appearance", "history"]), before);
    let committed = result(&home, &undo);
    assert_eq!(committed["status"], "applied");
    assert_eq!(committed["revision"], 3);
    assert_eq!(committed["visuals"]["style"], "crowbar");
    assert_eq!(committed["visuals"]["density"], "compact");
    assert_eq!(committed["theme_id"], "nullkeel-dark");
    refused(&home, &undo, ErrorKind::Conflict);
}

#[test]
fn agent_overlaps_show_current_and_proposed_values_and_keep_both_decisions_guarded() {
    for decision in ["keep", "replace"] {
        let home = TempHome::new("agent-overlap");
        save_at(
            &home,
            1_730_606_400,
            true,
            &["--style=glass", "--corners=square", "--accent=#aabbcc"],
        );
        save_at(
            &home,
            1_730_615_459,
            false,
            &["--style=soft", "--density=compact", "--accent=#bb7766"],
        );
        let before = result(&home, &["appearance", "history"]);
        let request = json!({"revision":1,"expected_revision":2,"agent":true});
        let question = result(&home, &["theme", "undo", "--input", &request.to_string()]);
        assert_eq!(question["status"], "needs-decision");
        assert_eq!(question["conflicts"], json!(["accent", "style"]));
        assert_eq!(question["fields"], json!(["corners"]));
        assert_eq!(
            question["values"],
            json!([
                {"field":"corners","current":"Square","proposed":"Inherit"},
                {"field":"style","current":"Soft","proposed":"Crowbar"}
            ])
        );
        assert_eq!(question["accent_conflicts"][0]["before"], "#bb7766");
        assert_eq!(question["accent_conflicts"][0]["after"], Value::Null);
        let human = run(
            &home,
            &["theme", "undo", "1", "--agent", "--review", "--expected-revision=2"],
            None,
        );
        for text in [
            "Style · Soft → Crowbar",
            "Corners · Square → Inherit",
            "#bb7766 → inherited",
            "--agent",
        ] {
            assert!(human.contains(text), "{human}");
        }
        assert_eq!(result(&home, &["appearance", "history"]), before);
        result(&home, &["appearance", "set", "--high-contrast=true"]);
        let args = ["theme", "undo", "1", "--agent", "--overlap", decision];
        refused(
            &home,
            &[&args[..], &["--expected-revision=2"]].concat(),
            ErrorKind::Conflict,
        );
        let review = result(
            &home,
            &["theme", "undo", "1", "--agent", "--review", "--expected-revision=3"],
        );
        assert_eq!(review["values"], question["values"]);
        let answer = result(&home, &[&args[..], &["--expected-revision=3"]].concat());
        assert_eq!(answer["revision"], 4);
        assert_eq!(
            answer["visuals"]["style"],
            if decision == "keep" { "soft" } else { "crowbar" }
        );
        assert_eq!(
            answer["theme_accent"],
            if decision == "keep" {
                json!("#bb7766")
            } else {
                Value::Null
            }
        );
        assert_eq!(answer["visuals"]["corners"], "inherit");
        assert_eq!(answer["visuals"]["density"], "compact");
        assert_eq!(answer["high_contrast"], true);
    }
}

#[test]
fn reviewing_an_agent_edit_explains_choices_already_restored_by_the_person() {
    let home = TempHome::new("restored-choices");
    save_at(
        &home,
        1_730_606_400,
        true,
        &["--interface-family=inter", "--cursor-size=40", "--folder-color=rose"],
    );
    save_at(
        &home,
        1_730_615_459,
        false,
        &["--reset-fonts=interface", "--reset-cursor=size", "--reset-icons=folder"],
    );
    let before = result(&home, &["appearance", "history"]);
    let question = run(
        &home,
        &["theme", "undo", "1", "--agent", "--review", "--expected-revision=2"],
        None,
    );
    for group in ["Fonts", "Cursor", "Icons"] {
        assert!(
            question.contains(&format!("{group} for installed nullkeel-dark · already restored")),
            "{question}"
        );
    }
    assert_eq!(result(&home, &["appearance", "history"]), before);
}

#[test]
fn a_decision_must_name_keep_or_replace_as_a_string() {
    let home = TempHome::new("history-decision");
    two_edits(&home);
    let before = result(&home, &["appearance", "history"]);
    for action in ["replace", "keep"] {
        let input = json!({"revision":1, "expected_revision":2, "overlap":{(action):null}});
        refused(
            &home,
            &["theme", "undo", "--input", &input.to_string()],
            ErrorKind::InvalidInput,
        );
        assert_eq!(result(&home, &["appearance", "history"]), before);
    }
}

#[test]
fn exporting_a_saved_design_is_independent_of_agent_history_and_private_pictures() {
    use crowbar_actions::appearance::{load_for_edit, set_personal_wallpaper};

    let home = TempHome::new("history-export");
    result(&home, &["theme", "create", "Cove"]);
    result(
        &home,
        &[
            "theme",
            "edit",
            "cove",
            "--generate=waves",
            "--seed=47",
            "--expected-revision=1",
        ],
    );
    let export = |name: &str| {
        let folder = home.root.join(name);
        let args = [
            "theme",
            "export",
            "--draft=cove",
            "--expected-revision=2",
            "--author=Studio",
            "--license=CC0-1.0",
            "--include-generated",
            "--to",
            folder.to_str().unwrap(),
        ];
        let review = result(&home, &args);
        let confirm = review["review"].as_str().unwrap();
        let saved = result(&home, &[&args[..], &["--confirm", confirm]].concat());
        assert_eq!(saved["written"], true);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
        assert_eq!(fs::read_dir(folder.join("wallpapers")).unwrap().count(), 1);
        ["theme.json", "wallpapers/waves-1.cbart"].map(|file| fs::read(folder.join(file)).unwrap())
    };
    let original = export("First");
    save_at(&home, 1_730_615_459, true, &["--style=glass", "--accent=#7ebdc9"]);
    let paths = home.appearance_paths();
    let (draft, _) = load_for_edit(&paths).unwrap();
    set_personal_wallpaper(&paths, &draft, 1, 1, &[25, 50, 75, 255]).unwrap();
    let page = local(&home, &["--on=2024-11-03", "--agent"]);
    assert_eq!(page["lookup"]["status"], "single");
    let review = result(
        &home,
        &["theme", "undo", "1", "--agent", "--expected-revision=2", "--review"],
    );
    assert_eq!(review["status"], "review");
    let history = result(&home, &["appearance", "history"]);
    assert_eq!(history["entries"][0]["after"]["picture"]["origin"], "personal");
    assert_eq!(export("Second"), original);
    assert_eq!(result(&home, &["appearance", "history"]), history);
}
