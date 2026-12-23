// SPDX-License-Identifier: MIT
use super::{Command, Output, Stdio, TempHome, Value, fs};
use crowbar_actions::network::WifiSecurity;
use crowbar_actions::network::fake_iwd::{FakeIwd, FakeNetwork, FakeState};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;

const TYPED: &str = "test-only-passphrase";

fn network(ssid: &str, security: WifiSecurity, known: bool) -> FakeNetwork {
    FakeNetwork {
        ssid: ssid.into(),
        security,
        known,
        passphrase: TYPED.into(),
    }
}

fn machine() -> (TempHome, FakeIwd) {
    let home = TempHome::new("network");
    let state = FakeState {
        powered: true,
        networks: vec![
            network("Home", WifiSecurity::Psk, false),
            network("-Corner Café", WifiSecurity::Open, false),
            network("Saved", WifiSecurity::Psk, true),
            network("Work", WifiSecurity::Enterprise, false),
            network("Twin", WifiSecurity::Psk, false),
            network("Twin", WifiSecurity::Open, false),
        ],
        ..FakeState::default()
    };
    let iwd = FakeIwd::listen(&home.root.join("bus"), state).unwrap();
    (home, iwd)
}

fn run(home: &TempHome, iwd: &FakeIwd, args: &[&str], input: Option<&str>) -> Output {
    home.run_with_env(
        args,
        input,
        &[("DBUS_SYSTEM_BUS_ADDRESS", iwd.address()), ("CROWBAR_THREAD_ID", "t-1")],
    )
}

fn file(home: &TempHome, name: &str, text: &str, mode: u32) -> String {
    let path = home.root.join(name);
    fs::write(&path, text).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    path.to_str().unwrap().to_owned()
}

fn answer(output: &Output) -> Value {
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap()
}

fn refusal(output: &Output) -> (String, String) {
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    let part = |name: &str| error["error"][name].as_str().unwrap().to_owned();
    (part("kind"), part("message"))
}

fn omits(output: &Output, secret: &str) {
    for stream in [&output.stdout, &output.stderr] {
        let text = String::from_utf8_lossy(stream);
        assert!(!text.contains(secret), "{text}");
    }
}

#[test]
fn the_network_actions_are_discoverable_with_help_and_ask_for_no_secret_in_their_input() {
    let (home, iwd) = machine();
    let catalog = answer(&run(&home, &iwd, &["describe"], None));
    for act in ["get", "set", "scan", "connect", "disconnect", "forget"] {
        let entry = catalog["actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["thing"] == "network" && entry["act"] == act)
            .expect("network action in crowbar describe");
        assert_eq!(entry["mutates"], act != "get");
        assert_eq!(entry["needs_root"], false);
        assert_eq!(entry["input_schema"]["additionalProperties"], false);
        assert!(entry["input_schema"]["properties"].get("passphrase").is_none());
        let help = run(&home, &iwd, &["network", act, "--help"], None);
        assert!(String::from_utf8_lossy(&help.stdout).contains(&format!("Usage: crowbar network {act}")));
        if act == "connect" {
            assert!(entry["description"].as_str().unwrap().contains("request_secret"));
        }
    }
}

#[test]
fn network_get_answers_with_no_bus_at_all() {
    let home = TempHome::new("network-offline");
    let absent = [("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent/bus")];
    let state = answer(&home.run_with_env(&["network", "get", "--json"], None, &absent));
    assert_eq!(state["wifi"]["status"], "unavailable");
    assert!(state["ethernet"].is_array());
    let human = home.run_with_env(&["network", "get"], None, &absent);
    assert!(human.status.success());
    assert!(String::from_utf8_lossy(&human.stdout).contains("Wi-Fi: unavailable"));
    let connect = home.run_with_env(&["network", "connect", "Home", "--json"], None, &absent);
    assert_eq!(connect.status.code(), Some(4));
    assert_eq!(refusal(&connect).0, "unavailable");
}

#[test]
fn a_passphrase_from_a_file_joins_the_network_and_is_never_printed() {
    for (json, input) in [(true, false), (false, false), (true, true)] {
        let (home, iwd) = machine();
        let path = file(&home, "secret", &format!("{TYPED}\n"), 0o600);
        let output = if input {
            let args = json!({"ssid":"Home","security":"psk","adapter":"wlan7","passphrase_file":path});
            run(
                &home,
                &iwd,
                &["network", "connect", "--json", "--input", "-"],
                Some(&args.to_string()),
            )
        } else {
            let mut args = vec!["network", "connect", "Home", "--passphrase-file", &path];
            args.extend(json.then_some("--json"));
            run(&home, &iwd, &args, None)
        };
        omits(&output, TYPED);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        if json {
            let wifi = answer(&output)["wifi"].clone();
            assert_eq!(wifi["connected_ssid"], "Home");
            assert_eq!(wifi["networks"][0]["known"], true);
        } else {
            let text = String::from_utf8_lossy(&output.stdout);
            assert!(text.contains("Wi-Fi wlan7: connected to Home"), "{text}");
            assert!(text.contains("  Home  psk · -40 dBm · connected · saved"), "{text}");
        }
        assert_eq!(iwd.state().connected, Some(0));
    }
}

#[test]
fn no_refusal_of_a_passphrase_repeats_it() {
    let (home, iwd) = machine();
    let good = file(&home, "good", TYPED, 0o600);
    let wrong = file(&home, "wrong", "hunter2-hunter2", 0o600);
    let short = file(&home, "short", "hunter2", 0o600);
    let shared = file(&home, "shared", TYPED, 0o644);
    let two = file(&home, "two", "hunter2-hunter2\nhunter2-hunter2\n", 0o600);
    for (ssid, path, code, kind) in [
        ("Home", &wrong, 1, "io-error"),
        ("Home", &short, 2, "invalid-input"),
        ("Home", &shared, 2, "invalid-input"),
        ("Home", &two, 2, "invalid-input"),
        (
            "Home",
            &home.root.join("absent").to_str().unwrap().to_owned(),
            2,
            "invalid-input",
        ),
        ("Saved", &good, 3, "conflict"),
        ("Work", &good, 2, "invalid-input"),
        ("-Corner Café", &good, 2, "invalid-input"),
        ("Gone", &good, 3, "conflict"),
        ("Twin", &good, 3, "conflict"),
    ] {
        for mode in [&[][..], &["--json"]] {
            let args = [
                &["network", "connect", "--passphrase-file", path][..],
                mode,
                &["--", ssid],
            ]
            .concat();
            let output = run(&home, &iwd, &args, None);
            omits(&output, TYPED);
            omits(&output, "hunter2");
            assert_eq!(output.status.code(), Some(code), "{ssid} {path}");
            if !mode.is_empty() {
                assert_eq!(refusal(&output).0, kind, "{ssid} {path}");
            }
        }
    }
    for args in [
        &["network", "connect", "Home", TYPED][..],
        &["network", "connect", "Home", "--passphrase", TYPED],
        &[
            "network",
            "connect",
            "--input",
            &json!({"ssid":"Home","passphrase":TYPED}).to_string(),
        ],
        &[
            "network",
            "connect",
            "--input",
            &json!({"ssid":"Home","passphrase_file":TYPED}).to_string(),
        ],
        &[
            "network",
            "connect",
            "--input",
            &json!({"ssid":"Home","passphrase_file":[TYPED]}).to_string(),
        ],
    ] {
        let output = run(&home, &iwd, args, None);
        omits(&output, TYPED);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
    }
    assert_eq!(iwd.state().connected, None);
}

#[test]
fn a_thread_is_told_how_to_give_a_passphrase_and_never_waits_at_a_prompt() {
    let (home, iwd) = machine();
    let (kind, message) = refusal(&run(&home, &iwd, &["network", "connect", "Home", "--json"], None));
    assert_eq!(kind, "invalid-input");
    assert!(
        message.contains("request_secret") && message.contains("passphrase_file"),
        "{message}"
    );
    assert!(iwd.state().requests.is_empty());
}

#[test]
fn a_command_with_no_terminal_is_refused_and_does_not_wait() {
    let (home, iwd) = machine();
    let output = Command::new("setsid")
        .args([
            "--wait",
            env!("CARGO_BIN_EXE_crowbar"),
            "network",
            "connect",
            "Home",
            "--json",
        ])
        .env_clear()
        .env("HOME", &home.root)
        .env("PATH", "/usr/bin:/bin")
        .env("DBUS_SYSTEM_BUS_ADDRESS", iwd.address())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(refusal(&output).0, "invalid-input");
    assert!(iwd.state().requests.is_empty());
}

#[test]
fn networks_are_named_exactly_and_the_other_changes_go_through() {
    let (home, iwd) = machine();
    let change = |args: &[&str]| {
        let args = [&["network"][..], args, &[][..]].concat();
        answer(&run(&home, &iwd, &args, None))["wifi"].clone()
    };
    let (_, message) = refusal(&run(&home, &iwd, &["network", "connect", "--json", "Twin"], None));
    assert!(
        message.contains("psk or open") || message.contains("open or psk"),
        "{message}"
    );
    assert_eq!(
        change(&["connect", "--json", "Twin", "--security=open"])["connected_ssid"],
        "Twin"
    );
    assert_eq!(
        change(&["connect", "--json", "--", "-Corner Café"])["connected_ssid"],
        "-Corner Café"
    );
    let other = run(&home, &iwd, &["network", "disconnect", "Saved", "--json"], None);
    assert_eq!(refusal(&other).0, "conflict");
    assert!(
        change(&["disconnect", "--json", "--", "-Corner Café"])
            .get("connected_ssid")
            .is_none()
    );
    assert_eq!(change(&["scan", "--json"])["powered"], true);
    assert_eq!(change(&["set", "--json", "--powered", "false"])["powered"], false);
    let off = run(&home, &iwd, &["network", "scan", "--json"], None);
    assert!(refusal(&off).1.contains("network set --powered true"));
    assert_eq!(change(&["forget", "--json", "Saved"])["status"], "available");
    assert_eq!(change(&["set", "--json", "--powered=true"])["powered"], true);
    assert_eq!(
        iwd.state().requests,
        [
            "connect 5",
            "connect 1",
            "disconnect",
            "scan",
            "powered false",
            "forget 2",
            "powered true"
        ]
    );
}

#[test]
fn joining_a_network_that_is_being_joined_waits_for_it_and_refuses_a_passphrase() {
    let (home, iwd) = machine();
    iwd.state().joining = Some(2);
    let path = file(&home, "secret", TYPED, 0o600);
    let given = ["network", "connect", "Saved", "--passphrase-file", &path, "--json"];
    let (kind, message) = refusal(&run(&home, &iwd, &given, None));
    assert_eq!(kind, "conflict");
    assert!(
        message.contains("being joined") && message.contains("network disconnect"),
        "{message}"
    );
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            let mut state = iwd.state();
            state.connected = state.joining.take();
        });
        let state = answer(&run(&home, &iwd, &["network", "connect", "Saved", "--json"], None));
        assert_eq!(state["wifi"]["connected_ssid"], "Saved");
    });
    assert!(iwd.state().requests.is_empty());
}

#[test]
fn a_join_under_way_is_shown_and_can_be_stopped() {
    let (home, iwd) = machine();
    iwd.state().joining = Some(2);
    let shown = run(&home, &iwd, &["network", "get"], None);
    let text = String::from_utf8_lossy(&shown.stdout);
    assert!(text.contains("Wi-Fi wlan7: joining Saved"), "{text}");
    assert!(text.contains("  Saved  psk · -40 dBm · joining · saved"), "{text}");
    let state = answer(&run(&home, &iwd, &["network", "disconnect", "--json"], None));
    let networks = state["wifi"]["networks"].as_array().unwrap().clone();
    assert!(networks.iter().all(|network| network["joining"] == false));
    assert_eq!(iwd.state().requests, ["disconnect"]);
}
