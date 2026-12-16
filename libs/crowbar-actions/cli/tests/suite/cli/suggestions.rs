// SPDX-License-Identifier: MIT
use super::{CatalogDescription, ErrorKind, TempHome, Value};
use serde_json::json;

fn result(home: &TempHome, args: &[&str], input: Option<&str>) -> Value {
    let mut args = args.to_vec();
    args.push("--json");
    let out = home.run(&args, input);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let body = String::from_utf8(out.stdout).unwrap();
    assert!(!body.contains(home.root.to_str().unwrap()));
    serde_json::from_str(&body).unwrap()
}

#[test]
fn a_catalog_caller_can_request_three_warmer_versions_of_nord_keep_my_font_and_cancel() {
    let home = TempHome::new("warmer");
    result(
        &home,
        &[
            "appearance",
            "set",
            "--interface-family=inter",
            "--lock-interface=true",
            "--monospace-family=space-mono",
            "--accent=#ffad82",
            "--lock-accent=true",
        ],
        None,
    );
    let before = result(&home, &["appearance", "get"], None);
    let history = result(&home, &["appearance", "history"], None);
    let catalog: CatalogDescription = serde_json::from_slice(&home.run(&["describe"], None).stdout).unwrap();
    let tool = catalog
        .actions
        .iter()
        .find(|a| a.thing == "theme" && a.act == "suggest")
        .expect("theme suggest");
    assert!(tool.mutates && !tool.needs_root);
    assert_eq!(tool.input_schema["additionalProperties"], false);
    assert_eq!(tool.input_schema["maxProperties"], 1);
    assert_eq!(tool.input_schema["properties"].as_object().unwrap().len(), 2);
    assert_eq!(tool.input_schema["properties"]["from"]["type"], "string");
    assert_eq!(tool.input_schema["properties"]["cancel"]["type"], "string");
    for act in ["apply", "preview"] {
        let action = catalog
            .actions
            .iter()
            .find(|a| a.thing == "theme" && a.act == act)
            .unwrap();
        let description = action.input_schema["properties"]["id"]["description"].as_str().unwrap();
        for source in ["theme list", "theme drafts", "theme suggest"] {
            assert!(description.contains(source), "{act}: {description}");
        }
    }
    let invoke = |args| result(&home, &[&tool.thing, &tool.act, "--input", "-"], Some(args));
    let response = invoke(r#"{"from":"nord"}"#);
    assert_eq!(response["appearance_revision"], before["revision"]);
    assert_eq!(response["from"], "nord");
    assert_eq!(response["typography"], before["typography"]);
    assert_eq!(response["locked_accent"], "#ffad82");
    let choices = response["choices"].as_array().unwrap();
    assert_eq!(choices.len(), 3);
    for choice in choices {
        let id = choice["id"].as_str().unwrap();
        let colors = result(&home, &["theme", "drafts", "--colors", id], None);
        assert_eq!(colors["drafts"][0]["suggestion"], response["request"]);
        assert_eq!(
            colors["colors"]["roles"]["canvas"]["value"],
            choice["changes"]["canvas"][1]
        );
        assert!(choice["changes"].get("accent").is_none());
        assert_eq!(choice["changes"]["canvas"][0], "#2e3440");
    }
    assert_eq!(result(&home, &["appearance", "get"], None), before);
    let cancel = json!({"cancel":response["request"]}).to_string();
    assert_eq!(invoke(&cancel), json!({"request":response["request"], "dismissed":3}));
    assert_eq!(result(&home, &["theme", "drafts"], None)["drafts"], json!([]));
    assert_eq!(result(&home, &["appearance", "history"], None), history);
    assert_eq!(result(&home, &["appearance", "get"], None), before);
}

fn invalid(home: &TempHome, args: &[&str]) {
    let out = home.run(args, None);
    assert_eq!(
        out.status.code(),
        Some(i32::from(ErrorKind::InvalidInput.exit_code())),
        "{args:?}: {out:?}"
    );
    assert!(out.stdout.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stderr).unwrap()["error"]["kind"],
        "invalid-input"
    );
}

#[test]
fn a_suggestion_uses_the_current_design_and_only_accepts_a_catalog_or_request_id() {
    let home = TempHome::new("current");
    result(
        &home,
        &[
            "appearance",
            "set",
            "--studio=true",
            "--high-contrast=true",
            "--theme=light",
        ],
        None,
    );
    let before = result(&home, &["appearance", "get"], None);
    let response = result(&home, &["theme", "suggest"], None);
    assert_eq!(response["from"], before["theme_id"]);
    assert_eq!(response["variant"], "light");
    assert_eq!(response["studio"], true);
    assert_eq!(response["high_contrast"], true);
    let request = response["request"].as_str().unwrap();
    let drafts = result(&home, &["theme", "drafts"], None);
    for bad in [
        json!(null),
        json!([]),
        json!(["nord"]),
        json!({"from":null}),
        json!({"from":"../picture"}),
        json!({"from":{"nord": null}}),
        json!({"from":"nord","cancel":request}),
        json!({"cancel":null}),
        json!({"cancel":""}),
        json!({"cancel":"../picture"}),
        json!({"cancel":request.to_uppercase()+"0"}),
        json!({"window":4}),
        json!({"image":"/example.png"}),
        json!({"path":"/example.png"}),
        json!({"apply":true}),
    ] {
        invalid(&home, &["theme", "suggest", "--input", &bad.to_string(), "--json"]);
    }
    invalid(
        &home,
        &["theme", "suggest", "--from", "nord", "--cancel", request, "--json"],
    );
    invalid(&home, &["theme", "suggest", "--image", "/example.png", "--json"]);
    assert_eq!(result(&home, &["theme", "drafts"], None), drafts);
    let out = home.run(&["theme", "suggest", &format!("--cancel={request}")], None);
    assert!(out.status.success());
    assert!(String::from_utf8(out.stdout).unwrap().contains("Dismissed 3"));
    let out = home.run(&["theme", "suggest", "--from", "nord"], None);
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    for line in [
        "Nord Honey",
        "Nord Clay",
        "Nord Rosewood",
        "Canvas",
        "→",
        "Keep interface font",
        "Keep monospace font",
        "Studio Mode",
        "high contrast",
        "theme suggest --cancel",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    assert_eq!(result(&home, &["appearance", "get"], None), before);
}

#[test]
fn explicitly_choosing_a_suggestion_records_one_change_and_undo_keeps_a_later_setting() {
    let home = TempHome::new("chosen");
    let run = |args: &[&str]| result(&home, args, None);
    run(&[
        "appearance",
        "set",
        "--interface-family=inter",
        "--interface-weight=bold",
        "--monospace-family=space-mono",
        "--lock-monospace=true",
        "--accent=#ffad82",
        "--lock-accent=true",
        "--folder-color=violet",
        "--cursor-family=solid",
        "--lock-cursor-size=true",
        "--cursor-size=40",
    ]);
    let mut before = run(&["appearance", "get"]);
    let options = run(&["theme", "suggest", "--from=nord"]);
    let selected = &options["choices"][1];
    let args = json!({"id":selected["id"],"draft":{"expected_revision":selected["revision"],"expected_appearance":options["appearance_revision"]}});
    let out = home.run_with_env(
        &["theme", "apply", "--input", "-", "--json"],
        Some(&args.to_string()),
        &[("CROWBAR_THREAD_ID", "example-thread")],
    );
    assert!(out.status.success(), "{out:?}");
    let applied: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(applied["revision"], 2);
    assert_eq!(applied["applications"]["revision"], 2);
    assert_eq!(applied["theme_id"], "nord-clay");
    assert_eq!(applied["personal_theme"], true);
    for key in [
        "typography",
        "icons",
        "cursor",
        "accent",
        "visuals",
        "high_contrast",
        "studio",
        "reduced_motion",
    ] {
        assert_eq!(applied[key], before[key], "{key}");
    }
    let store = home.appearance_paths().theme_store();
    let installed = store.get_theme("nord-clay").unwrap();
    let draft =
        crowbar_actions::appearance::drafts::open_draft(&home.appearance_paths(), selected["id"].as_str().unwrap())
            .unwrap();
    assert_eq!(installed.colors, draft.colors());
    assert_eq!(
        installed.credits,
        store.get_theme("nord").unwrap().palette_credit().unwrap()
    );
    assert_eq!(installed.backgrounds.len(), 0);
    let request = options["request"].as_str().unwrap();
    run(&["theme", "suggest", "--cancel", request]);
    let history = run(&["appearance", "history"]);
    assert_eq!(history["entries"].as_array().unwrap().len(), 2);
    assert_eq!(history["entries"][0]["from_agent"], true);
    assert!(!history.to_string().contains("example-thread"));
    run(&["appearance", "set", "--reduced-motion=false"]);
    let undone = run(&["theme", "undo", "2"]);
    assert_eq!(undone["status"], "applied");
    before["reduced_motion"] = json!(false);
    before["revision"] = json!(4);
    let after = run(&["appearance", "get"]);
    assert_eq!(after, before);
    assert_eq!(store.get_theme("nord-clay").unwrap(), installed);
}

#[test]
fn draft_apply_requires_both_revisions_and_refuses_stale_or_ambiguous_choices() {
    let home = TempHome::new("review");
    let run = |args: &[&str]| result(&home, args, None);
    let options = run(&["theme", "suggest", "--from", "nord"]);
    let id = options["choices"][0]["id"].as_str().unwrap();
    let base = json!({"id":id,"draft":{"expected_revision":1,"expected_appearance":0}});
    for bad in [
        json!(null),
        json!([1, 0]),
        json!({}),
        json!({"expected_revision":1}),
        json!({"expected_appearance":0}),
        json!({"expected_revision":0,"expected_appearance":0}),
        json!({"expected_revision":1,"expected_appearance":null}),
        json!({"expected_revision":null,"expected_appearance":0}),
        json!({"expected_revision":1,"expected_appearance":"0"}),
        json!({"expected_revision":1,"expected_appearance":0,"variant":"dark"}),
    ] {
        let input = json!({"id":id,"draft":bad});
        invalid(&home, &["theme", "apply", "--input", &input.to_string(), "--json"]);
    }
    for key in ["trial_id", "background"] {
        let mut input = base.clone();
        input[key] = json!("abc");
        invalid(&home, &["theme", "apply", "--input", &input.to_string(), "--json"]);
    }
    for flags in [
        vec!["--draft", id, "--expected-revision=1"],
        vec!["--draft", id, "--expected-appearance=0"],
        vec![
            "--draft",
            id,
            "--expected-revision=1",
            "--expected-appearance=0",
            "--trial=abc",
        ],
        vec![
            "--draft",
            id,
            "--expected-revision=1",
            "--expected-appearance=0",
            "--variant=light",
        ],
        vec![
            "--draft",
            id,
            "--expected-revision=1",
            "--expected-appearance=0",
            "--expected-appearance=0",
        ],
    ] {
        invalid(&home, &[vec!["theme", "apply", "--json"], flags].concat());
    }
    let store = home.appearance_paths().theme_store();
    assert!(store.saved_appearance().unwrap().is_none());
    assert!(store.get_theme("nord-honey").is_none());
    let edited = run(&["theme", "edit", id, "--expected-revision", "1", "--name", "Bay"]);
    assert_eq!(edited["revision"], 2);
    let refused = |revision: u64, appearance: u64| {
        let input = json!({"id":id,"draft":{"expected_revision":revision,"expected_appearance":appearance}});
        let out = home.run(&["theme", "apply", "--input", &input.to_string(), "--json"], None);
        assert_eq!(
            out.status.code(),
            Some(i32::from(ErrorKind::Conflict.exit_code())),
            "{out:?}"
        );
    };
    refused(1, 0);
    run(&["appearance", "set", "--studio=true", "--high-contrast=true"]);
    refused(2, 0);
    assert!(store.get_theme("bay").is_none());
    assert_eq!(store.appearance_history().unwrap().len(), 1);
    let applied = run(&[
        "theme",
        "apply",
        "--draft",
        id,
        "--expected-revision=2",
        "--expected-appearance",
        "1",
    ]);
    assert_eq!(applied["revision"], 2);
    assert_eq!(applied["theme_id"], "bay");
    assert_eq!(applied["studio"], true);
    assert_eq!(applied["high_contrast"], true);
    refused(2, 2);
    assert_eq!(store.appearance_history().unwrap().len(), 2);
    let catalog = run(&["describe"]);
    let tool = catalog["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["thing"] == "theme" && a["act"] == "apply")
        .unwrap();
    let draft = &tool["input_schema"]["properties"]["draft"];
    assert_eq!(draft["required"], json!(["expected_revision", "expected_appearance"]));
    assert_eq!(draft["properties"]["expected_revision"]["minimum"], 1);
    assert_eq!(draft["properties"]["expected_appearance"]["minimum"], 0);
    let help = String::from_utf8(home.run(&["theme", "apply", "--help"], None).stdout).unwrap();
    assert!(help.contains("--draft") && help.contains("--expected-appearance"));
}
