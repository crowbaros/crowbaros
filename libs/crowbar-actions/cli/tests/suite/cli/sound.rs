// SPDX-License-Identifier: MIT
use super::{Output, TempHome, Value, fs};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;

const STATUS: &str = "Audio
 ├─ Sinks:
 │  *   32. Studio Speakers [vol: 0.65]
 │      45. HDMI Output [vol: 1.25 MUTED]
 └─ Sources:
        68. USB Mic [vol: 0.42]
";

fn scripted() -> TempHome {
    let home = TempHome::new("sound");
    let program = home.root.join("wpctl");
    fs::write(
        &program,
        r#"#!/bin/sh
printf '%s\n' "$*" >> "$HOME/calls"
if [ "$1" = status ]; then
    state=before
    if [ -f "$HOME/changed" ]; then state=after; fi
    while IFS= read -r line; do printf '%s\n' "$line"; done < "$HOME/$state"
else
    : > "$HOME/changed"
fi
"#,
    )
    .unwrap();
    fs::set_permissions(program, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(home.root.join("before"), STATUS).unwrap();
    home
}

fn run(home: &TempHome, args: &[&str], input: Option<&str>) -> Output {
    home.run_with_env(args, input, &[("PATH", home.root.to_str().unwrap())])
}

fn answer(output: &Output) -> Value {
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn sound_is_discoverable_and_get_lists_the_defaults_levels_and_mute_states() {
    let home = scripted();
    let catalog = answer(&run(&home, &["describe"], None));
    for (act, mutates) in [("get", false), ("set", true)] {
        let entry = catalog["actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["thing"] == "sound" && entry["act"] == act)
            .expect("sound action in crowbar describe");
        assert_eq!(entry["mutates"], mutates);
        assert_eq!(entry["needs_root"], false);
        assert_eq!(entry["input_schema"]["additionalProperties"], false);
        assert_eq!(entry["output_schema"]["required"], json!(["outputs", "inputs"]));
        assert!(
            !catalog["person_only"]
                .as_array()
                .unwrap()
                .contains(&json!(format!("sound {act}")))
        );
        let help = run(&home, &["sound", act, "--help"], None);
        assert!(String::from_utf8_lossy(&help.stdout).contains(&format!("Usage: crowbar sound {act}")));
    }
    let result = answer(&run(&home, &["sound", "get", "--json", "--input", "-"], Some("{}")));
    assert_eq!(
        result,
        json!({
            "outputs": [
                {"id":32,"name":"Studio Speakers","volume_percent":65,"muted":false,"is_default":true},
                {"id":45,"name":"HDMI Output","volume_percent":125,"muted":true,"is_default":false}
            ],
            "inputs": [{"id":68,"name":"USB Mic","volume_percent":42,"muted":false,"is_default":false}]
        })
    );
    let human = run(&home, &["sound", "get"], None);
    let text = String::from_utf8(human.stdout).unwrap();
    for detail in [
        "32",
        "Studio Speakers",
        "65%",
        "default",
        "HDMI Output",
        "125%",
        "muted",
        "USB Mic",
        "42%",
    ] {
        assert!(text.contains(detail), "{text}");
    }
}

#[test]
fn sound_set_uses_the_selected_device_and_returns_the_new_graph() {
    for (flags, command, after) in [
        (
            &["output", "32", "Studio Speakers", "--volume", "150"][..],
            "set-volume 32 1.50",
            STATUS.replace("0.65", "1.50"),
        ),
        (
            &["input", "68", "USB Mic", "--mute=true"],
            "set-mute 68 1",
            STATUS.replace("0.42", "0.42 MUTED"),
        ),
        (
            &["output", "45", "HDMI Output", "--mute", "false"],
            "set-mute 45 0",
            STATUS.replace("1.25 MUTED", "1.25"),
        ),
        (
            &["input", "68", "USB Mic", "--default"],
            "set-default 68",
            STATUS.replace("  68.", "* 68."),
        ),
        (
            &["output", "45", "HDMI Output", "--default"],
            "set-default 45",
            STATUS.replace("*   32.", "    32.").replace("  45.", "* 45."),
        ),
    ] {
        let home = scripted();
        fs::write(home.root.join("after"), after).unwrap();
        let args = [&["sound", "set", "--json"][..], flags].concat();
        let result = answer(&run(&home, &args, None));
        assert_eq!(
            fs::read_to_string(home.root.join("calls")).unwrap(),
            format!("status\n{command}\nstatus\n")
        );
        assert_eq!(result, answer(&run(&home, &["sound", "get", "--json"], None)));
    }
}

#[test]
fn the_agent_can_set_an_exact_volume_without_affecting_mute() {
    let home = scripted();
    fs::write(home.root.join("after"), STATUS.replace("1.25", "0.00")).unwrap();
    let input = json!({
        "target":{"kind":"output","id":45,"name":"HDMI Output"},
        "change":{"type":"volume","percent":0}
    });
    let result = answer(&run(
        &home,
        &["sound", "set", "--input", "-", "--json"],
        Some(&input.to_string()),
    ));
    assert_eq!(result["outputs"][1]["volume_percent"], 0);
    assert_eq!(result["outputs"][1]["muted"], true);
    assert_eq!(
        fs::read_to_string(home.root.join("calls")).unwrap(),
        "status\nset-volume 45 0.00\nstatus\n"
    );
}

#[test]
fn missing_or_reused_ids_fail_before_a_write() {
    for flags in [
        ["output", "99", "Studio Speakers", "--default"],
        ["input", "32", "Studio Speakers", "--mute=true"],
        ["output", "32", "Headphones", "--volume=55"],
    ] {
        let home = scripted();
        let args = [&["sound", "set", "--json"][..], &flags].concat();
        let output = run(&home, &args, None);
        assert_eq!(output.status.code(), Some(3));
        let error: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(error["error"]["kind"], "conflict");
        assert!(error["error"]["message"].as_str().unwrap().contains("sound get"));
        assert_eq!(fs::read_to_string(home.root.join("calls")).unwrap(), "status\n");
    }
}

#[test]
fn invalid_sound_requests_never_start_a_command() {
    let home = scripted();
    for change in [
        json!({"type":"volume","percent":151}),
        json!({"type":"volume","percent":-1}),
        json!({"type":"volume","percent":22.5}),
        json!({"type":"volume","percent":null}),
        json!({"type":"mute","muted":"false"}),
        json!({"type":"default","muted":true}),
        json!({"type":"mute","muted":true,"percent":50}),
        json!({}),
    ] {
        let input = json!({"target":{"kind":"output","id":32,"name":"Studio Speakers"},"change":change});
        let output = run(
            &home,
            &["sound", "set", "--input", "-", "--json"],
            Some(&input.to_string()),
        );
        assert_eq!(output.status.code(), Some(2), "{input}");
        let error: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(error["error"]["kind"], "invalid-input");
        if change["percent"] == 151 {
            assert!(error["error"]["message"].as_str().unwrap().contains("0 to 150"));
        }
    }
    for flags in [
        &["--volume", "-1"][..],
        &["--volume=151"],
        &["--volume=2.5"],
        &["--volume=NaN"],
        &["--mute"],
        &["--mute=on"],
        &["--default", "--mute=true"],
        &["--volume=30", "--volume=55"],
        &[],
    ] {
        let args = [&["sound", "set", "output", "32", "Studio Speakers"][..], flags].concat();
        assert_eq!(run(&home, &args, None).status.code(), Some(2), "{flags:?}");
    }
    for args in [
        &["sound", "get", "--input", "null"][..],
        &["sound", "get", "--input", r#"{"target":32}"#],
        &["sound", "set", "--input", "[]"],
        &["sound", "set", "output", "-1", "Studio Speakers", "--default"],
        &["sound", "set", "video", "32", "Studio Speakers", "--default"],
        &["sound", "set", "output", "32", "", "--default"],
    ] {
        assert_eq!(run(&home, args, None).status.code(), Some(2), "{args:?}");
    }
    assert!(!home.root.join("calls").exists());
}
