mod github_wait;
mod ownership;

use super::real_client::{PLAIN_CALLS, ready_when, real_codex};
use super::*;
use crate::common::{alive, read_pid_file, wait_until, wait_within};
use std::fs;
use std::net::{Ipv4Addr, TcpStream};
use std::time::Duration;

const LISTENER: &str = r#"import os, socket, time
from pathlib import Path

with socket.socket() as server:
    server.bind(("127.0.0.1", 0))
    server.listen()
    Path("server").write_text(str(os.getpid()))
    Path("port").write_text(str(server.getsockname()[1]))
    print("Ready", flush=True)
    deadline = time.monotonic() + 160
    while time.monotonic() < deadline and Path("probe.py").exists() and not Path("finish").exists():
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
    assert_eq!(record["turns"][0]["acts"].as_array().unwrap().len(), 1);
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
        stopped["state"] == "stopped" && stopped["detail"] == "Stopped." && record["working"] != true
    });
}

#[test]
fn resuming_a_long_thread_keeps_each_command_until_it_ends() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "leave two commands");
    turn_events(&mut peer, &thread, turn);
    for message in ["check the build", "leave a helper command"] {
        let (_, next) = send(&mut peer, Some(&thread), message);
        turn_events(&mut peer, &thread, next);
    }
    let first = resume(&mut peer, &thread);
    let job = &first["turns"][0]["acts"][1];
    let helper = &first["turns"][2]["subagents"][0]["acts"][0];
    for act in [job, helper] {
        assert_eq!(act["state"], "background");
    }
    for _ in 0..64 {
        let (_, next) = send(&mut peer, Some(&thread), "hello");
        turn_events(&mut peer, &thread, next);
    }
    let mut reader = handshake(&lever.surface);
    let latest = resume(&mut reader, &thread);
    assert_eq!(latest["turns"][0]["turn"], 1);
    assert_eq!(latest["turns"][0]["acts"][1], *job);
    for (act, first_turn) in [(job, 3), (helper, 4)] {
        let stop = json!({"op":"stop-command", "thread":thread, "act":act["act"]});
        assert_eq!(call(&mut peer, stop)["reply"], "ok");
        wait_until("only live commands to keep older turns", || {
            resume(&mut reader, &thread)["turns"][0]["turn"] == first_turn
        });
        if first_turn == 3 {
            assert_eq!(
                resume(&mut peer, &thread)["turns"][0]["subagents"][0]["acts"][0],
                *helper
            );
        }
    }
    assert_eq!(resume(&mut peer, &thread)["working"], false);
}

#[test]
fn a_harness_acknowledging_stop_cannot_leave_other_children_in_the_group() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "leave a command with a child");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), "Started.");
    let child = read_pid_file(&dir.0.join("child"));
    assert!(alive(child));
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":thread}))["reply"], "ok");
    wait_until("the harness to acknowledge Stop", || dir.0.join("terminated").exists());
    wait_within(Duration::from_secs(4), "the other child to end", || !alive(child));
    let saved = resume(&mut peer, &thread);
    assert_eq!(saved["turns"][0]["acts"][0]["detail"], "Stopped.");
    assert_eq!(saved["working"], false);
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

fn quick_idle(dir: &Path, instance: Value) -> RunningLever {
    quick_idle_in(dir, instance, &dir.join("no-cgroups"), 1500)
}

fn quick_idle_in(dir: &Path, instance: Value, group: &Path, idle_ms: u64) -> RunningLever {
    let file = dir.join("settings.json");
    let settings = json!({"version":SETTINGS_VERSION,"instances":[instance],"new_thread":{}});
    fs::write(&file, settings.to_string()).unwrap();
    RunningLever::start_raw(
        dir,
        my_uid(),
        my_uid(),
        &[
            "--settings".into(),
            file.display().to_string(),
            "--cgroup-dir".into(),
            group.display().to_string(),
            "--idle-timeout-ms".into(),
            idle_ms.to_string(),
        ],
        &[],
    )
}

fn scripted_shell(kind: &str, dir: &Path, calls: &Value) -> (real_client::Model, Value) {
    match kind {
        "codex" => real_codex(dir, PLAIN_CALLS, calls),
        "claude" => real_claude::real_claude(dir, calls),
        "opencode" => real_opencode::real_opencode(dir, calls),
        _ => unreachable!(),
    }
}

fn ask_shell(kind: &str, lever: &RunningLever, work: &Path, prompt: &str) -> (UnixStream, String) {
    let mut peer = handshake(&lever.person);
    let state = match kind {
        "opencode" => "not-signed-in",
        "antigravity" => "ready",
        _ => "signed-in",
    };
    let models = real_client::instance_ready(&mut peer, work, "real", state);
    let (model, mode) = match kind {
        "claude" => (real_claude::large_model(&models), "full-access"),
        "opencode" => (real_opencode::MODEL.to_owned(), "full-access"),
        "antigravity" => ("gemini-4-neon".to_owned(), "full-access"),
        _ => (PLAIN_CALLS.to_owned(), "unrestricted"),
    };
    let sent = call(
        &mut peer,
        json!({"op":"send","cwd":work,"instance":"real","model":model,
        "text":prompt,"mode":mode}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    (peer, sent["thread"].as_str().unwrap().to_owned())
}

fn command_without_a_socket(kind: &str, script: bool) {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new();
    let work = dir.0.join("work");
    fs::create_dir(&work).unwrap();
    fs::write(
        work.join("probe.py"),
        r#"#!/usr/bin/env python3
import os, sys, time
from pathlib import Path

name = sys.argv[1]
if name == "stop":
    import signal, socket
    signal.signal(signal.SIGHUP, signal.SIG_IGN)
    server = socket.socket()
    server.bind(("127.0.0.1", 0))
    server.listen()
    Path("port").write_text(str(server.getsockname()[1]))
Path(name).write_text(str(os.getpid()))
deadline = time.monotonic() + 60
while Path("probe.py").exists() and not Path("finish").exists() and time.monotonic() < deadline:
    time.sleep(0.05)
Path(name + "-finished").touch()
raise SystemExit(7)
"#,
    )
    .unwrap();
    if script {
        fs::set_permissions(work.join("probe.py"), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let calls = ["keep", "stop"].map(|name| {
        let command = if script && name == "stop" {
            "./probe.py stop".to_owned()
        } else if name == "stop" {
            "python3 probe.py stop | cat".to_owned()
        } else {
            format!("python3 probe.py {name}")
        };
        match kind {
            "codex" => json!({"native":true,"name":"exec_command",
                "arguments":{"cmd":command,"yield_time_ms":500,"login":false}}),
            "claude" => json!({"name":"Bash",
                "arguments":{"command":command,"description":name,"run_in_background":true}}),
            "opencode" => json!({"name":"shell",
                "arguments":{"command":command,"background":true}}),
            _ => unreachable!(),
        }
    });
    let (_model, instance) = scripted_shell(kind, &dir.0, &json!(calls));
    let lever = quick_idle(&dir.0, instance);
    let (mut peer, thread) = ask_shell(kind, &lever, &work, "Make the calls.");
    let thread = thread.as_str();
    let events = turn_events(&mut peer, thread, 1);
    assert_eq!(events.last().unwrap()["event"], "done");
    let keep = read_pid_file(&work.join("keep"));
    let stop = read_pid_file(&work.join("stop"));
    std::thread::sleep(Duration::from_secs(2));
    assert!(alive(keep) && alive(stop) && listening(&work));
    let jobs = resume(&mut peer, thread);
    let acts = &jobs["turns"][0]["acts"];
    assert_eq!(acts.as_array().unwrap().len(), 2);
    assert_eq!(acts[0]["state"], "background");
    assert_eq!(acts[1]["state"], "background");
    let stop_command = json!({"op":"stop-command","thread":thread,"act":acts[1]["act"]});
    assert_eq!(call(&mut peer, stop_command)["reply"], "ok");
    wait_within(Duration::from_secs(9), "only the selected command to stop", || {
        !alive(stop) && resume(&mut peer, thread)["turns"][0]["acts"][1]["state"] == "stopped"
    });
    assert!(!work.join("stop-finished").exists());
    assert!(!listening(&work));
    assert!(alive(keep));
    let retired = || lever.log_text().contains(&format!("for {thread} after idle timeout"));
    std::thread::sleep(Duration::from_secs(3));
    let saved = resume(&mut peer, thread);
    let act = &saved["turns"][0]["acts"][0];
    assert_eq!(saved["turns"][0]["acts"].as_array().unwrap().len(), 2);
    assert_eq!(act["act"], acts[0]["act"]);
    assert_eq!(saved["working"], true);
    fs::write(work.join("finish"), "").unwrap();
    assert_eq!(act["state"], "background");
    assert!(!retired());
    wait_until("the command to exit", || work.join("keep-finished").exists());
    wait_until("the original act to carry the exit code", || {
        let saved = resume(&mut peer, thread);
        let ended = &saved["turns"][0]["acts"][0];
        ended["act"] == act["act"]
            && ended["state"] == "failed"
            && ended["detail"].as_str().is_some_and(|s| s.contains("exit code 7"))
    });
    wait_until("the idle harness to retire", retired);
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE"]
fn real_claude_command_without_a_socket_holds_the_harness_until_it_exits() {
    command_without_a_socket("claude", false);
}

#[test]
#[ignore = "needs CROWBAR_CODEX"]
fn real_codex_command_without_a_socket_holds_the_harness_until_it_exits() {
    command_without_a_socket("codex", false);
}

#[test]
#[ignore = "needs CROWBAR_OPENCODE"]
fn real_opencode_command_without_a_socket_holds_the_harness_until_it_exits() {
    command_without_a_socket("opencode", false);
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE"]
fn real_claude_lists_an_executable_script_once() {
    command_without_a_socket("claude", true);
}

#[test]
#[ignore = "needs CROWBAR_CODEX"]
fn real_codex_lists_an_executable_script_once() {
    command_without_a_socket("codex", true);
}

const LEAVE_LISTENER: &str = "python3 probe.py </dev/null >out 2>&1 & n=0; while ! test -s port && test $n -lt 100; do n=$((n+1)); sleep 0.05; done; echo started";

#[test]
#[ignore = "needs CROWBAR_OPENCODE and delegated cgroup v2"]
fn opencode_keeps_a_listener_in_a_delegated_control_group_until_stop() {
    let group = crate::thread_processes::DelegatedCgroupGuard::try_create().expect("delegated cgroup v2");
    opencode_listener(Some(&group.root));
}

#[test]
#[ignore = "needs CROWBAR_OPENCODE"]
fn real_opencode_keeps_a_listener_in_its_private_terminal_session_without_cgroups() {
    opencode_listener(None);
}

fn opencode_listener(group: Option<&Path>) {
    let dir = TempDir::new();
    let work = real_opencode::project(&dir.0);
    fs::write(work.join("probe.py"), LISTENER).unwrap();
    let calls = json!([{"name":"shell","arguments":{"command":LEAVE_LISTENER}}]);
    let (_model, instance) = real_opencode::real_opencode(&dir.0, &calls);
    let lever = quick_idle_in(&dir.0, instance, group.unwrap_or(&dir.0.join("no-cgroups")), 1500);
    let mut peer = handshake(&lever.person);
    ready_when(&mut peer, &work, "not-signed-in");
    let sent = call(
        &mut peer,
        json!({"op":"send","cwd":work,"instance":"real",
        "model":real_opencode::MODEL,"mode":"full-access","text":"Make the calls."}),
    );
    let thread = sent["thread"].as_str().unwrap();
    let events = turn_events(&mut peer, thread, 1);
    assert_eq!(events.last().unwrap()["event"], "done");
    let path = group.map(|root| root.join("threads").join(thread));
    assert!(path.as_ref().is_none_or(|dir| dir.is_dir()) && listening(&work));
    std::thread::sleep(Duration::from_secs(3));
    let record = resume(&mut peer, thread);
    let acts = &record["turns"][0]["acts"];
    assert_eq!(acts[0]["state"], "done");
    let port = fs::read_to_string(work.join("port")).unwrap();
    assert_eq!(acts[1]["title"], format!("Server on port {port}"));
    assert_eq!(acts[1]["state"], "background");
    assert_eq!(acts.as_array().unwrap().len(), 2);
    assert!(!lever.log_text().contains(&format!("for {thread} after idle timeout")));
    assert!(listening(&work));
    let pid = read_pid_file(&work.join("server"));
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":thread}))["reply"], "ok");
    wait_within(
        Duration::from_secs(5),
        "Stop to close the listener and its group",
        || !alive(pid) && path.as_ref().is_none_or(|dir| !dir.exists()),
    );
    assert!(!listening(&work));
    assert_eq!(resume(&mut peer, thread)["turns"][0]["acts"][1]["detail"], "Stopped.");
}

fn start_server(peer: &mut UnixStream, work: &Path, script: &str) -> String {
    fs::create_dir(work).unwrap();
    fs::write(work.join("probe.py"), script).unwrap();
    let command = format!("Run here: {LEAVE_LISTENER}");
    let sent = call(
        peer,
        json!({"op":"send","cwd":work,"instance":"fixture","text":command}),
    );
    assert_eq!(sent["reply"], "sent");
    let thread = sent["thread"].as_str().unwrap();
    assert_eq!(text_of(&turn_events(peer, thread, 1)).trim(), "started");
    assert!(listening(work));
    thread.into()
}

#[test]
fn an_independent_listener_outlives_its_launch_and_holds_only_its_own_harness() {
    let dir = TempDir::new();
    let work = dir.0.join("work");
    let lever = quick_idle(&dir.0, codex_instance("fixture", "Fixture", &dir.0));
    let mut peer = handshake(&lever.person);
    let thread = start_server(&mut peer, &work, LISTENER);
    let (other, turn) = send(&mut peer, None, "check the build");
    turn_events(&mut peer, &other, turn);
    let retired = |id| lever.log_text().contains(&format!("for {id} after idle timeout"));
    wait_until("the unrelated harness to retire", || retired(&other));
    std::thread::sleep(Duration::from_millis(300));
    let saved = resume(&mut peer, &thread);
    let acts = &saved["turns"][0]["acts"];
    assert_eq!(acts[0]["state"], "done");
    assert_eq!(acts[1]["state"], "background");
    let port = fs::read_to_string(work.join("port")).unwrap();
    assert_eq!(acts[1]["title"], format!("Server on port {port}"));
    assert_eq!(saved["working"], true);
    assert!(!retired(&thread));
    assert!(listening(&work));
    fs::write(work.join("finish"), "").unwrap();
    wait_until("the server to end", || {
        let saved = resume(&mut peer, &thread);
        saved["working"] == false && saved["turns"][0]["acts"][1]["state"] != "background"
    });
    assert!(!listening(&work));
    wait_until("the released harness to retire", || retired(&thread));
}

#[test]
fn stop_and_archive_end_the_server_and_its_other_children_before_delete() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let keep = dir.0.join("keep");
    let keep_thread = start_server(&mut peer, &keep, LISTENER);
    let script = format!(
        r#"import subprocess, pathlib
child = subprocess.Popen(["sleep", "60"])
pathlib.Path("child").write_text(str(child.pid))
{LISTENER}"#
    );
    for op in ["stop", "archive"] {
        let work = dir.0.join(op);
        let thread = start_server(&mut peer, &work, &script);
        wait_until("the server to show up on the launching turn", || {
            resume(&mut peer, &thread)["turns"][0]["acts"][1]["state"] == "background"
        });
        let child = read_pid_file(&work.join("child"));
        assert!(alive(child));
        assert_eq!(
            call(&mut peer, json!({"op":"delete","thread":thread}))["code"],
            "working"
        );
        let reply = call(&mut peer, json!({"op":op,"thread":thread}));
        assert_eq!(reply["reply"], if op == "stop" { "ok" } else { "archived" });
        wait_within(Duration::from_secs(4), "the listener and child to end", || {
            !listening(&work) && !alive(child)
        });
        assert!(!work.join("finished").exists());
        if op == "stop" {
            let saved = resume(&mut peer, &thread);
            assert_eq!(saved["turns"][0]["acts"][1]["detail"], "Stopped.");
            assert_eq!(saved["working"], false);
        }
        assert_eq!(
            call(&mut peer, json!({"op":"delete","thread":thread}))["reply"],
            "deleted"
        );
        assert!(listening(&keep));
    }
    assert_eq!(
        call(&mut peer, json!({"op":"stop","thread":keep_thread}))["reply"],
        "ok"
    );
    wait_until("the second server to stop", || !listening(&keep));
}

#[test]
fn the_terminal_pairs_each_background_command_with_stop_and_shows_its_result() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let terminal = promotion::terminal(&dir.0, &lever);
    let (thread, turn) = send(&mut peer, None, "leave two commands");
    turn_events(&mut peer, &thread, turn);
    let stop = format!("crowbar-agent stop-command {thread} ");
    let (ok, shown) = terminal(&["--resume", &thread], "");
    assert!(ok && shown.contains("[act] build (background)"), "{shown}");
    assert_eq!(shown.matches(&stop).count(), 2, "{shown}");
    let (ok, live) = terminal(&["--resume", &thread, "check the build"], "");
    assert!(
        ok && live.contains("[act] build (failed)") && live.contains("exit code 7"),
        "{live}"
    );
    let (ok, saved) = terminal(&["--resume", &thread], "");
    assert!(
        ok && saved.contains("[act] build (failed)") && saved.contains("exit code 7"),
        "{saved}"
    );
    assert_eq!(saved.matches(&stop).count(), 1, "{saved}");
    let act = resume(&mut peer, &thread)["turns"][0]["acts"][1]["act"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(saved.contains(&format!("{stop}{act}")), "{saved}");
    assert!(terminal(&["stop-command", &thread, &act], "").0);
    wait_until("the last command to stop", || {
        resume(&mut peer, &thread)["working"] == false
    });
    let (ok, stopped) = terminal(&["--resume", &thread], "");
    assert!(
        ok && stopped.contains("(stopped)") && stopped.contains("Stopped.") && !stopped.contains(&stop),
        "{stopped}"
    );

    let (helper, turn) = send(&mut peer, None, "leave a helper command");
    turn_events(&mut peer, &helper, turn);
    let (ok, child) = terminal(&["--resume", &helper], "");
    assert!(
        ok && child.contains("[subagent:") && child.contains(&format!("crowbar-agent stop-command {helper} act-")),
        "{child}"
    );
    let id = resume(&mut peer, &helper)["turns"][0]["subagents"][0]["acts"][0]["act"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(terminal(&["stop-command", &helper, &id], "").0);
    wait_until("the helper’s command to stop", || {
        let saved = resume(&mut peer, &helper);
        saved["working"] == false && saved["turns"][0]["subagents"][0]["acts"][0]["detail"] == "Stopped."
    });
}

fn prepare_listener(peer: &mut UnixStream, work: &Path) -> String {
    let script = r#"import os, socket, time
from pathlib import Path

def until(name):
    deadline = time.monotonic() + 30
    while not Path(name).exists() and time.monotonic() < deadline:
        time.sleep(0.02)

Path("child").write_text(str(os.getpid()))
until("bind")
with socket.socket() as server:
    server.bind(("127.0.0.1", 0))
    server.listen()
    Path("port").write_text(str(server.getsockname()[1]))
    until("close")
Path("closed").touch()
until("finish")
"#;
    launch_listener(peer, work, script)
}

fn launch_listener(peer: &mut UnixStream, work: &Path, script: &str) -> String {
    fs::create_dir(work).unwrap();
    fs::write(work.join("probe.py"), script).unwrap();
    let reply = call(
        peer,
        json!({"op":"send","instance":"fixture","cwd":work,"text":"prepare a listener"}),
    );
    let thread = reply["thread"].as_str().unwrap();
    assert_eq!(text_of(&turn_events(peer, thread, 1)), "Preparing.");
    thread.into()
}

#[test]
fn only_the_launching_terminal_session_owns_a_server_adopted_in_a_different_process_group() {
    let dir = TempDir::new();
    let lever = quick_idle(&dir.0, codex_instance("fixture", "Fixture", &dir.0));
    let mut peer = handshake(&lever.person);
    let script = format!(
        r#"import os, time
from pathlib import Path

os.setsid()
child = os.fork()
if child:
    os.waitpid(child, 0)
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline and Path("probe.py").exists():
        time.sleep(0.1)
    os._exit(0)
os.setpgid(0, 0)
if os.fork():
    os._exit(0)
while os.getppid() == os.getpgrp():
    time.sleep(0.01)
{LISTENER}"#
    );
    let threads = ["one", "two"].map(|name| {
        let work = dir.0.join(name);
        let thread = launch_listener(&mut peer, &work, &script);
        wait_until("the server to listen", || listening(&work));
        (thread, work)
    });
    std::thread::sleep(Duration::from_secs(3));
    for (thread, work) in &threads {
        let saved = resume(&mut peer, thread);
        let port = fs::read_to_string(work.join("port")).unwrap();
        let acts = &saved["turns"][0]["acts"];
        assert_eq!(acts[0]["title"], format!("Server on port {port}"));
        assert_eq!(acts[0]["state"], "background");
        assert_eq!(acts.as_array().unwrap().len(), 1);
        assert!(listening(work));
        assert!(!lever.log_text().contains(&format!("for {thread} after idle timeout")));
        let pid = read_pid_file(&work.join("server"));
        assert_eq!(call(&mut peer, json!({"op":"stop","thread":thread}))["reply"], "ok");
        wait_within(Duration::from_secs(5), "only this thread’s server to stop", || {
            !alive(pid)
        });
        assert!(!listening(work));
    }
}

#[test]
fn an_active_local_socket_holds_the_harness_without_disclosing_the_path() {
    let dir = TempDir::new();
    let lever = quick_idle(&dir.0, codex_instance("fixture", "Fixture", &dir.0));
    let work = dir.0.join("work");
    let mut peer = handshake(&lever.person);
    let thread = launch_listener(
        &mut peer,
        &work,
        r#"import socket, time
with socket.socket(socket.AF_UNIX) as local:
    local.bind("local.sock")
    local.listen()
    time.sleep(40)
"#,
    );
    let accepts = || UnixStream::connect(work.join("local.sock")).is_ok();
    wait_until("the local listener to start", accepts);
    std::thread::sleep(Duration::from_secs(3));
    let saved = resume(&mut peer, &thread);
    let act = &saved["turns"][0]["acts"][0];
    assert_eq!(act["state"], "background");
    assert_eq!(act["title"], "Server on a local socket");
    assert!(!lever.log_text().contains(&format!("for {thread} after idle timeout")));
    assert!(accepts());
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":thread}))["reply"], "ok");
    wait_until("Stop to close the local listener", || !accepts());
}

#[test]
fn a_listener_that_binds_later_releases_the_harness_when_its_socket_closes() {
    let dir = TempDir::new();
    let lever = quick_idle_in(
        &dir.0,
        codex_instance("fixture", "Fixture", &dir.0),
        &dir.0.join("no-cgroups"),
        3000,
    );
    let work = dir.0.join("work");
    let mut peer = handshake(&lever.person);
    let thread = prepare_listener(&mut peer, &work);
    let pid = read_pid_file(&work.join("child"));
    assert_ne!(resume(&mut peer, &thread)["working"], true);
    std::thread::sleep(Duration::from_millis(1250));
    fs::write(work.join("bind"), "").unwrap();
    wait_until("a listening socket to hold the harness", || {
        resume(&mut peer, &thread)["working"] == true
    });
    std::thread::sleep(Duration::from_millis(3200));
    assert!(listening(&work));
    let retired = || lever.log_text().contains(&format!("for {thread} after idle timeout"));
    assert!(!retired());
    fs::write(work.join("close"), "").unwrap();
    wait_until("the socket to close while the process stays", || {
        let saved = resume(&mut peer, &thread);
        saved["working"] == false && saved["turns"][0]["acts"][0]["detail"] == "The server stopped listening."
    });
    assert!(alive(pid));
    assert!(!listening(&work));
    wait_until("the harness to retire without the socket", retired);
    fs::write(work.join("finish"), "").unwrap();
    wait_until("the probe to end", || !alive(pid));
}

#[test]
fn a_server_first_seen_after_stop_cannot_restart_the_stopped_work() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let work = dir.0.join("work");
    let mut peer = handshake(&lever.person);
    let thread = prepare_listener(&mut peer, &work);
    let pid = read_pid_file(&work.join("child"));
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":thread}))["reply"], "ok");
    fs::write(work.join("bind"), "").unwrap();
    wait_within(Duration::from_secs(6), "the stopped thread's listener to end", || {
        !alive(pid)
    });
    assert!(!listening(&work));
    assert_eq!(resume(&mut peer, &thread)["working"], false);
}

#[test]
fn an_acp_command_can_leave_a_running_job_without_native_background_metadata() {
    use crate::common::write_script;
    let dir = TempDir::new();
    let pid_file = dir.0.join("job");
    let script = write_script(
        &dir.0,
        &json!({
            "agent_info":{"name":"Antigravity ACP Server","version":"1.5.28"},
            "modes":true,"mode_values":["default"],
            "turns":[{"match":"start a job","steps":[
                {"kind":"unknown","update":{
                    "sessionUpdate":"tool_call","toolCallId":"launch","name":"run_command",
                    "kind":"execute","title":"Launch a job","status":"in_progress"
                }},
                {"kind":"spawn","pid_file":pid_file,"detach":true,"command":"exec sleep 60"},
                {"kind":"unknown","update":{
                    "sessionUpdate":"tool_call_update","toolCallId":"launch","status":"completed"
                }},
                {"kind":"text","text":"Launched."}
            ]}]
        }),
    );
    let lever = quick_idle(
        &dir.0,
        crate::harness_instances::antigravity_stub_instance(&dir, &script),
    );
    let mut peer = handshake(&lever.person);
    let reply = call(
        &mut peer,
        json!({"op":"send","instance":"work","cwd":dir.0,"text":"start a job","mode":"ask-first"}),
    );
    let thread = reply["thread"].as_str().unwrap();
    let events = turn_events(&mut peer, thread, 1);
    assert_eq!(text_of(&events), "Launched.", "{events:?}");
    let job = read_pid_file(&pid_file);
    wait_until("the command's job to appear", || {
        let saved = resume(&mut peer, thread);
        let acts = &saved["turns"][0]["acts"];
        acts[0]["state"] == "done" && acts[1]["state"] == "background" && acts[1]["title"] == "sleep"
    });
    std::thread::sleep(Duration::from_millis(1800));
    assert!(alive(job));
    assert!(!lever.log_text().contains(&format!("for {thread} after idle timeout")));
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":thread}))["reply"], "ok");
    wait_until("the detached job to stop", || !alive(job));
}

#[test]
#[ignore = "needs CROWBAR_OPENCODE"]
fn real_opencode_scoped_stop_reaches_a_worker_started_during_shutdown() {
    opencode_stop_during_exit(None);
    if let Some(control) = crate::thread_processes::DelegatedCgroupGuard::try_create() {
        opencode_stop_during_exit(Some(&control.root));
    }
}

fn opencode_stop_during_exit(group: Option<&Path>) {
    let dir = TempDir::new();
    let work = real_opencode::project(&dir.0);
    let program = r#"import os, signal, sys, time
from pathlib import Path

def running():
    return Path("probe.py").exists() and not Path("finish").exists() and time.monotonic() < deadline

deadline = time.monotonic() + 40
if sys.argv[1] == "stop":
    signal.signal(signal.SIGHUP, signal.SIG_IGN)
    signals = {signal.SIGTERM}
    signal.pthread_sigmask(signal.SIG_BLOCK, signals)
    Path("stop").write_text(str(os.getpid()))
    while running() and signal.sigtimedwait(signals, 0.1) is None:
        pass
    if not running():
        raise SystemExit
    signal.pthread_sigmask(signal.SIG_UNBLOCK, signals)
    pid = os.fork()
    if pid:
        Path("child").write_text(str(pid))
        os._exit(0)
else:
    Path("keep").write_text(str(os.getpid()))
while running():
    time.sleep(0.05)
"#;
    fs::write(work.join("probe.py"), program).unwrap();
    let calls = ["keep", "stop"].map(|name| {
        json!({"name":"shell","arguments":{
        "command":format!("exec python3 probe.py {name}"),"background":true}})
    });
    let (_model, instance) = real_opencode::real_opencode(&dir.0, &json!(calls));
    let lever = quick_idle_in(&dir.0, instance, group.unwrap_or(&dir.0.join("no-cgroups")), 1500);
    let mut peer = handshake(&lever.person);
    ready_when(&mut peer, &work, "not-signed-in");
    let sent = call(
        &mut peer,
        json!({"op":"send","cwd":work,"instance":"real",
        "model":real_opencode::MODEL,"mode":"full-access","text":"Make the calls."}),
    );
    let thread = sent["thread"].as_str().unwrap();
    let events = turn_events(&mut peer, thread, 1);
    assert_eq!(events.last().unwrap()["event"], "done");
    let keep = read_pid_file(&work.join("keep"));
    let stop = read_pid_file(&work.join("stop"));
    let saved = resume(&mut peer, thread);
    let acts = &saved["turns"][0]["acts"];
    assert_eq!(acts.as_array().unwrap().len(), 2);
    assert_eq!(acts[0]["state"], "background");
    assert_eq!(acts[1]["state"], "background");
    let request = json!({"op":"stop-command","thread":thread,"act":acts[1]["act"]});
    assert_eq!(call(&mut peer, request)["reply"], "ok");
    let child = read_pid_file(&work.join("child"));
    wait_within(
        Duration::from_secs(8),
        "the selected process and its last worker to stop",
        || !alive(child) && !alive(stop) && resume(&mut peer, thread)["turns"][0]["acts"][1]["state"] == "stopped",
    );
    let saved = resume(&mut peer, thread);
    let live = [keep, stop, child].map(alive);
    fs::write(work.join("finish"), "").unwrap();
    assert_eq!(live, [true, false, false]);
    assert_eq!(saved["turns"][0]["acts"].as_array().unwrap().len(), 2);
    assert_eq!(saved["turns"][0]["acts"][1]["state"], "stopped");
}
