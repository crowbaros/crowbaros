// SPDX-License-Identifier: MIT

use super::{FakeRunner, SHELL_UID, answer, person};
use crowbar_protocol::transfer::{Reply, Request, SOCKET_ENV, TransferConfig, read_request, write_reply};
use serde_json::json;
use std::io::{BufReader, Read};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

#[test]
fn quick_settings_can_only_read_and_change_discoverability() {
    const CHILD: &str = "CROWBAR_TEST_TRANSFER_RELAY";
    if std::env::var_os(CHILD).is_none() {
        let root = tempfile::tempdir().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::transfer::quick_settings_can_only_read_and_change_discoverability",
            ])
            .env(CHILD, "1")
            .env(SOCKET_ENV, root.path().join("transfer"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && stdout.contains("1 passed"), "{stdout}");
        return;
    }

    let path = std::env::var_os(SOCKET_ENV).unwrap();
    let root = Path::new(&path).parent().unwrap();
    let account = person(root);
    let mut runner = FakeRunner::new();
    let mut call = |request: serde_json::Value| {
        answer(
            SHELL_UID,
            SHELL_UID,
            &mut format!("{request}\n").as_bytes(),
            &account,
            root,
            &mut runner,
        )
    };
    let status = json!({"op":"transfer_status"});
    let toggle = |discoverable: bool| json!({"op":"set_transfer_discoverable", "discoverable": discoverable});
    assert_eq!(
        call(status.clone()),
        json!({"ok":true,"available":false,"discoverable":false})
    );
    assert_eq!(call(toggle(true))["ok"], false);
    let listener = UnixListener::bind(&path).unwrap();
    let service = std::thread::spawn(move || {
        let mut config = TransferConfig::with_defaults("Desk", "/downloads");
        for change in [None, Some(true), None, Some(false), None] {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_request(&mut BufReader::new(&stream)).unwrap();
            let reply = if let Some(enabled) = change {
                assert_eq!(
                    request,
                    Request::Set {
                        discoverable: Some(enabled),
                        alias: None,
                        download_dir: None,
                        trust_peer: None,
                        revoke_peer: None
                    }
                );
                config.discoverable = enabled;
                Reply::Config { config: config.clone() }
            } else {
                assert_eq!(request, Request::Discoverability);
                Reply::Discoverability {
                    discoverable: config.discoverable,
                }
            };
            write_reply(&mut stream, &reply).unwrap();
        }
        let (mut stalled, _) = listener.accept().unwrap();
        assert_eq!(
            read_request(&mut BufReader::new(&stalled)).unwrap(),
            Request::Discoverability
        );
        stalled.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        assert_eq!(stalled.read(&mut [0]).unwrap(), 0);
    });
    let reply = |discoverable: bool| json!({"ok":true,"available":true,"discoverable":discoverable});
    assert_eq!(call(status.clone()), reply(false));
    for enabled in [true, false] {
        assert_eq!(call(toggle(enabled)), reply(enabled));
        assert_eq!(call(status.clone()), reply(enabled));
    }
    assert_eq!(call(status), json!({"ok":true,"available":false,"discoverable":false}));
    service.join().unwrap();
    assert!(runner.launched.is_empty());
    assert!(runner.outputs_ran.is_empty());
}
