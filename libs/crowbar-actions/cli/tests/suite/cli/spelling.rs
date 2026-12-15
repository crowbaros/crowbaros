// SPDX-License-Identifier: MIT

use super::TempHome;
use crowbar_actions::spelling::{self, SpellingPaths};
use crowbar_actions::{ActionId, CatalogDescription, ErrorKind};
use serde_json::{Value, json};

#[test]
fn spelling_catalog_offers_only_explicit_user_actions_with_the_word_visible_for_approval() {
    let home = TempHome::new("spelling-catalog");
    let output = home.run(&["describe"], None);
    let catalog: CatalogDescription = serde_json::from_slice(&output.stdout).unwrap();
    let actions: Vec<_> = catalog.actions.iter().filter(|a| a.thing == "spelling").collect();
    assert_eq!(actions.len(), 4);
    for action in actions {
        let id = ActionId::from_parts(&action.thing, &action.act).unwrap();
        assert!(!action.needs_root);
        assert!(action.summary.contains("explicit request"));
        assert_eq!(action.mutates, id != ActionId::SpellingGet);
        let schema = &action.input_schema;
        assert_eq!(schema["additionalProperties"], false);
        match id {
            ActionId::SpellingGet => assert_eq!(schema["properties"], json!({})),
            ActionId::SpellingSet => assert_eq!(schema["required"], json!(["enabled"])),
            ActionId::SpellingAdd | ActionId::SpellingRemove => {
                assert_eq!(schema["required"], json!(["word"]));
                assert!(action.secret_inputs().is_empty());
                let tool = crowbar_protocol::lever::action_tool_name(&action.thing, &action.act);
                assert!(crowbar_protocol::lever::is_personal_word_action(&tool));
            }
            _ => panic!("Unexpected spelling action"),
        }
        assert_eq!(
            action.output_schema["properties"],
            json!({"enabled":{"type":"boolean"}})
        );
        let help = home.run(&["spelling", &action.act, "--help"], None);
        assert!(help.status.success());
        assert!(String::from_utf8(help.stdout).unwrap().contains(&action.description));
    }
}

#[test]
fn spelling_commands_and_json_stdin_share_the_library_store_across_processes() {
    let home = TempHome::new("spelling");
    let paths = SpellingPaths::in_dir(home.xdg_config.join("crowbaros"));
    let run = |flags: &[&str], input: Option<&str>| {
        let output = home.run(flags, input);
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(!text.to_lowercase().contains("northwind"));
        text
    };
    let get = || serde_json::from_str::<Value>(&run(&["spelling", "get", "--json"], None)).unwrap();
    assert_eq!(get(), json!({"enabled":true}));
    assert!(!home.xdg_config.exists());
    run(&["spelling", "add", "Northwind"], None);
    run(&["spelling", "set", "--enabled", "false"], None);
    run(
        &["spelling", "add", "--json", "--input", "-"],
        Some(r#"{"word":"NORTHWIND"}"#),
    );
    assert_eq!(get(), json!({"enabled":false}));
    assert_eq!(spelling::snapshot(&paths).unwrap().words, ["Northwind"]);
    run(
        &["spelling", "remove", "--json", "--input", "-"],
        Some(r#"{"word":"northwind"}"#),
    );
    run(&["spelling", "remove", "Northwind"], None);
    run(&["spelling", "set", "--enabled=true"], None);
    assert!(spelling::snapshot(&paths).unwrap().words.is_empty());
    assert_eq!(get(), json!({"enabled":true}));
}

#[test]
fn spelling_rejects_invalid_actions_without_echoing_words_or_creating_settings() {
    let home = TempHome::new("bad-spelling");
    for flags in [
        &["spelling", "get", "Privateword"][..],
        &["spelling", "add", "Privateword", "more"],
        &["spelling", "add", "Privateword."],
        &["spelling", "set", "--enabled", "Privateword"],
        &[
            "spelling",
            "remove",
            "--input",
            r#"{"word":"Privateword","force":true}"#,
        ],
        &["spelling", "set", "--input", r#"{"enabled":"Privateword"}"#],
        &["spelling", "get", "--input", "null"],
        &["spelling", "add", "--input", r#"{"word":"Privateword more"}"#],
    ] {
        let output = home.run(flags, None);
        assert_eq!(
            output.status.code(),
            Some(i32::from(ErrorKind::InvalidInput.exit_code()))
        );
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8(output.stderr).unwrap().contains("Privateword"));
    }
    assert!(!home.xdg_config.exists());
}
