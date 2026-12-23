// SPDX-License-Identifier: MIT
use super::{Output, TempHome, Value};
use serde_json::json;

const ACTS: [&str; 7] = ["get", "set", "scan", "pair", "connect", "disconnect", "remove"];
const ADDRESS: &str = "02:00:00:00:00:1a";

/// Runs `crowbar` with a system bus address where nothing listens.
fn run(home: &TempHome, args: &[&str], input: Option<&str>) -> Output {
    let nowhere = format!("unix:path={}", home.root.join("no-bus").display());
    home.run_with_env(args, input, &[("DBUS_SYSTEM_BUS_ADDRESS", &nowhere)])
}

fn refusal(output: &Output) -> (Option<i32>, String, String) {
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    let text = |key: &str| error["error"][key].as_str().unwrap().to_owned();
    (output.status.code(), text("kind"), text("message"))
}

#[test]
fn bluetooth_is_discoverable_with_its_flags_schemas_and_help() {
    let home = TempHome::new("bluetooth");
    let catalog: Value = serde_json::from_slice(&run(&home, &["describe"], None).stdout).unwrap();
    for act in ACTS {
        let entry = catalog["actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["thing"] == "bluetooth" && entry["act"] == act)
            .unwrap_or_else(|| panic!("bluetooth {act} in crowbar describe"));
        assert_eq!(entry["mutates"], act != "get");
        assert_eq!(entry["needs_root"], false);
        assert_eq!(entry["input_schema"]["additionalProperties"], false);
        assert_eq!(entry["output_schema"]["required"], json!(["adapter", "devices"]));
        let person_only = catalog["person_only"].as_array().unwrap();
        assert!(!person_only.contains(&json!(format!("bluetooth {act}"))));
        let help = run(&home, &["bluetooth", act, "--help"], None);
        let help = String::from_utf8_lossy(&help.stdout).into_owned();
        assert!(help.contains(&format!("Usage: crowbar bluetooth {act}")), "{help}");
    }
}

#[test]
fn a_well_formed_request_reaches_the_bus_and_is_refused_as_unavailable_without_one() {
    let home = TempHome::new("bluetooth-no-bus");
    let device = json!({"address": ADDRESS, "name": "Studio Headphones"}).to_string();
    let set = json!({"powered": false}).to_string();
    let mut requests: Vec<(Vec<&str>, Option<&str>)> = vec![
        (vec!["get"], None),
        (vec!["set", "--powered", "true"], None),
        (vec!["set", "--powered=false", "--adapter", ADDRESS], None),
        (vec!["set", "--input", "-"], Some(&set)),
        (vec!["scan"], None),
        (vec!["scan", "--seconds", "30"], None),
        (vec!["scan", "--seconds=1"], None),
    ];
    for act in &ACTS[3..] {
        requests.push((vec![act, ADDRESS], None));
        requests.push((vec![act, ADDRESS, "Studio Headphones"], None));
        requests.push((vec![act, "--input", "-"], Some(&device)));
    }
    for (args, input) in requests {
        let output = run(&home, &[&["bluetooth"], &args[..], &["--json"]].concat(), input);
        let (code, kind, message) = refusal(&output);
        assert_eq!((code, kind.as_str()), (Some(4), "unavailable"), "{args:?}");
        assert_eq!(message, "System D-Bus is unavailable on this machine.", "{args:?}");
    }
}

#[test]
fn a_malformed_request_never_reaches_the_bus() {
    let home = TempHome::new("bluetooth-malformed");
    let mut requests: Vec<Vec<&str>> = vec![
        vec!["get", "--powered=true"],
        vec!["set"],
        vec!["set", "--powered"],
        vec!["set", "--powered", "on"],
        vec!["set", "--powered=true", "--powered=false"],
        vec!["set", "--powered=true", "--adapter", "hci0"],
        vec!["set", "--power=true"],
        vec!["set", "--input", r#"{"powered":1}"#],
        vec!["scan", "--seconds", "0"],
        vec!["scan", "--seconds", "31"],
        vec!["scan", "--seconds", "-1"],
        vec!["scan", "8"],
        vec!["scan", "--input", r#"{"seconds":2.5}"#],
    ];
    for act in &ACTS[3..] {
        requests.push(vec![act]);
        requests.push(vec![act, "Studio Headphones"]);
        requests.push(vec![act, ADDRESS, ""]);
        requests.push(vec![act, ADDRESS, "Studio", "Headphones"]);
        requests.push(vec![act, "--input", r#"{"address":7}"#]);
        requests.push(vec![act, "--input", r#"{"address":"02:00:00:00:00:1a","path":"/"}"#]);
    }
    for args in requests {
        let output = run(&home, &[&["bluetooth"], &args[..], &["--json"]].concat(), None);
        let (code, kind, _) = refusal(&output);
        assert_eq!((code, kind.as_str()), (Some(2), "invalid-input"), "{args:?}");
    }
}
