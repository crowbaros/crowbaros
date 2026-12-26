use super::real_client::{PLAIN_CALLS, ready_when, real_codex};
use super::*;
use crate::common::wait_until;
use std::fs;
use std::net::{Ipv4Addr, TcpStream};
use std::time::Duration;

const LISTENER: &str = r#"import socket, time
from pathlib import Path

with socket.socket() as server:
    server.bind(("127.0.0.1", 0))
    server.listen()
    Path("port").write_text(str(server.getsockname()[1]))
    print("Ready", flush=True)
    deadline = time.monotonic() + 160
    while time.monotonic() < deadline and not Path("finish").exists():
        time.sleep(0.05)
    Path("finished").touch()
    raise SystemExit(7)
"#;

fn listening(work: &Path) -> bool {
    let port = fs::read_to_string(work.join("port"))
        .ok()
        .and_then(|s| s.parse::<u16>().ok());
    port.is_some_and(|port| TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_ok())
}

#[test]
#[ignore = "needs CROWBAR_CODEX and two idle minutes"]
fn real_codex_keeps_a_command_past_the_idle_timeout_and_reports_its_exit() {
    let dir = TempDir::new();
    let work = dir.0.join("work");
    fs::create_dir(&work).unwrap();
    fs::write(work.join("probe.py"), LISTENER).unwrap();
    let calls = json!([{"native":true,"name":"exec_command","arguments":{
        "cmd":"python3 probe.py","yield_time_ms":500,"login":false}}]);
    let (_model, instance) = real_codex(&dir.0, PLAIN_CALLS, &calls);
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut peer = handshake(&lever.person);
    ready_when(&mut peer, &work, "signed-in");
    let sent = call(
        &mut peer,
        json!({"op":"send","cwd":work,"instance":"real","mode":"unrestricted",
        "model":PLAIN_CALLS,"text":"Start the local test listener"}),
    );
    assert_eq!(sent["reply"], "sent");
    let thread = sent["thread"].as_str().unwrap();
    let events = turn_events(&mut peer, thread, 1);
    assert_eq!(events.last().unwrap()["event"], "done");
    assert!(listening(&work));
    std::thread::sleep(Duration::from_secs(124));
    let record = resume(&mut peer, thread);
    let act = &record["turns"][0]["acts"][0];
    assert!(
        listening(&work),
        "the listener ended early, saved state {}",
        act["state"]
    );
    assert_eq!(act["state"], "background");
    fs::write(work.join("finish"), "").unwrap();
    wait_until("the failed command on its original turn", || {
        let record = resume(&mut peer, thread);
        let ended = &record["turns"][0]["acts"][0];
        ended["state"] == "failed"
            && ended["act"] == act["act"]
            && ended["detail"].as_str().is_some_and(|s| s.contains('7'))
    });
    assert!(work.join("finished").exists());
    assert!(!listening(&work));
}

#[test]
fn late_command_exits_and_stop_belong_to_the_original_turn_and_process() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "leave two commands");
    let first = turn_events(&mut peer, &thread, turn);
    assert_eq!(text_of(&first), "Started both.");
    let record = resume(&mut peer, &thread);
    let acts = &record["turns"][0]["acts"];
    assert_eq!(acts[0]["state"], "background");
    assert_eq!(acts[1]["state"], "background");
    assert_eq!(record["working"], true);
    let (_, next) = send(&mut peer, Some(&thread), "check the build");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, next)), "Checked.");
    let record = resume(&mut peer, &thread);
    let after = &record["turns"][0]["acts"];
    assert_eq!(after[0]["act"], acts[0]["act"]);
    assert_eq!(after[0]["state"], "failed");
    assert!(after[0]["detail"].as_str().unwrap().contains("exit code 7"));
    assert_eq!(after[1]["state"], "background");
    assert_eq!(record["turns"][1]["acts"][0]["state"], "done");
    assert_eq!(record["turns"].as_array().unwrap().len(), 2);
    assert_eq!(
        call(&mut peer, json!({"op":"stop","thread":thread,"turn":turn}))["reply"],
        "ok"
    );
    wait_until("Codex to end only the remaining command", || {
        dir.0.join("terminated").exists()
    });
    wait_until("the command's end", || {
        let record = resume(&mut peer, &thread);
        let stopped = &record["turns"][0]["acts"][1];
        stopped["state"] == "failed" && stopped["detail"] == "Stopped." && record["working"] != true
    });
}

#[test]
fn a_helpers_command_outlives_both_turns_and_ends_under_the_helper() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "leave a helper command");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), "Testing.");
    let saved = resume(&mut peer, &thread);
    let helper = &saved["turns"][0]["subagents"][0];
    assert_eq!(helper["state"], "done");
    assert_eq!(helper["acts"][0]["state"], "background");
    assert_eq!(saved["working"], true);
    let (_, next) = send(&mut peer, Some(&thread), "finish the helper command");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, next)), "Passed.");
    let saved = resume(&mut peer, &thread);
    assert_eq!(saved["turns"][0]["subagents"][0]["acts"][0]["state"], "done");
    assert_eq!(saved["working"], false);
}
