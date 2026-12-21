// SPDX-License-Identifier: MIT

use super::*;

fn placement(home: &TempHome, args: &[&str]) -> Value {
    let mut command = vec!["windows", "placement", "--json"];
    command.extend_from_slice(args);
    let result = home.run(&command, None);
    assert!(
        result.status.success(),
        "{command:?} {:?}",
        String::from_utf8_lossy(&result.stderr)
    );
    let body: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(body["live"], false);
    body["settings"].clone()
}

#[test]
fn placement_flags_and_agent_actions_share_the_private_file_and_reset_only_the_target() {
    let home = TempHome::new("placement");
    let built_in = serde_json::json!({"schema_version":1,"global":null,"apps":{}});
    assert_eq!(placement(&home, &["get"]), built_in);
    assert!(!home.xdg_config.exists());
    let custom = placement(
        &home,
        &[
            "set",
            "--x-bp",
            "2000",
            "--y-bp=1000",
            "--width-bp",
            "6000",
            "--height-bp=7500",
        ],
    );
    assert_eq!(
        custom["global"],
        serde_json::json!({"x_bp":2000,"y_bp":1000,"width_bp":6000,"height_bp":7500,"apply_size":true})
    );
    let result = home.run(
        &["windows", "placement-set", "--input", "-", "--json"],
        Some(r#"{"app_id":"foot","mode":"app_default"}"#),
    );
    assert!(result.status.success());
    let position = placement(&home, &["set", "--apply-size=false"]);
    assert_eq!(position["apps"]["foot"]["mode"], "app_default");
    assert_eq!(position["global"]["apply_size"], false);
    let text = String::from_utf8(home.run(&["windows", "placement", "get"], None).stdout).unwrap();
    for expected in ["Saved locally", "left 2000 bp", "position only", "foot: App default"] {
        assert!(text.contains(expected), "{text}");
    }
    assert_eq!(
        placement(&home, &["reset", "--app-id=foot"])["global"],
        position["global"]
    );
    let app = placement(
        &home,
        &[
            "set",
            "--app-id=foot",
            "--mode=custom",
            "--x-bp=0",
            "--y-bp=0",
            "--width-bp=5000",
            "--height-bp=10000",
        ],
    );
    assert_eq!(app["apps"]["foot"]["placement"]["width_bp"], 5000);
    let reset = placement(&home, &["reset"]);
    assert_eq!(reset["global"], Value::Null);
    assert_eq!(reset["apps"], app["apps"]);
    assert_eq!(placement(&home, &["reset", "--all"]), built_in);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(home.xdg_config.join("crowbaros/windows.json")).unwrap()).unwrap(),
        built_in
    );
}

#[test]
fn placement_refuses_mixed_invalid_or_duplicate_flags_without_writing() {
    let home = TempHome::new("placement-invalid");
    for args in [
        &["get", "--app-id", "foot"][..],
        &["set", "--x-bp", "12"],
        &["set", "--mode=app_default"],
        &["set", "--app-id=a", "--app-id=b", "--mode=app_default"],
        &["set", "--app-id", "--mode=app_default"],
        &["set", "--apply-size", "false"],
        &["set", "--mode=app_default", "--app-id=foot", "--apply-size=true"],
        &[
            "set",
            "--input",
            r#"{"x_bp":0,"y_bp":0,"width_bp":10001,"height_bp":1}"#,
        ],
        &["capture", "--window=0x1", "--apply-size=false"],
        &["capture", "--window=123"],
        &["reset", "--all", "--app-id=foot"],
        &["reset", "--all", "--all"],
        &["reset", "--all=true"],
    ] {
        let mut command = vec!["windows", "placement"];
        command.extend_from_slice(args);
        let result = home.run(&command, None);
        assert!(!result.status.success(), "{args:?}");
        assert!(!home.xdg_config.join("crowbaros/windows.json").exists());
    }
}

#[test]
fn placement_help_lists_the_same_three_word_forms_that_run() {
    let home = TempHome::new("placement-help");
    let help = String::from_utf8(home.run(&["--help"], None).stdout).unwrap();
    for action in ["get", "set", "capture", "reset"] {
        let name = format!("windows placement {action}");
        assert!(help.contains(&name));
        let result = home.run(&["windows", "placement", action, "--help"], None);
        assert!(result.status.success());
        assert!(String::from_utf8(result.stdout).unwrap().contains(&name));
    }
}
