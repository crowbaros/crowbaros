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
