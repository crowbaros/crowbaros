//! Commands and other tool calls of a read-only delegate that run for longer
//! than Claude Code takes to report them.

use super::*;
use crate::switches::real_client;
use common::{ask_lever, wait_until};

fn ended(peer: &mut UnixStream) -> Value {
    read_until(peer, |v| v["event"] == "task" && v["task"]["ended"].is_number())["task"].clone()
}

#[test]
#[ignore = "requires Bubblewrap user namespaces, socat and ripgrep"]
fn claude_limited_delegate_command_isolation_lets_two_long_commands_finish() {
    let within = json!([{"id":"one","ms":3500},{"id":"two","ms":4000}]);
    let reporting = json!([{"id":"one","ms":3500},{"id":"two","ms":30500}]);
    let past = json!([{"id":"one","ms":9000,"limit_ms":3500}]);
    let past_early = json!([{"id":"one","ms":9000,"limit_ms":2000}]);
    for (run, background_always_on, state) in [
        (&within, false, "done"),
        (&reporting, true, "done"),
        (&past, false, "done"),
        (&past, true, "failed"),
        (&past_early, false, "done"),
        (&past_early, true, "failed"),
    ] {
        let dir = TempDir::new();
        let (lever, mut peer, parent) = sandbox_parent(&dir.0);
        peer.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        let account = dir.0.join("account");
        common::write_script(
            &account,
            &json!({"version":"2.1.353","background_always_on":background_always_on,"rules":[
                {"contains":"Review fixture","steps":[{"step":"commands","run":run},{"step":"text","text":"Reviewed"}]}]}),
        );
        let receipt = give_with_access(&mut peer, &parent, "long", "commands-with-scratch");
        let task = ended(&mut peer);
        assert_eq!(task["state"], state, "{run} {background_always_on} {task}");
        if state == "done" {
            let child = resume(&mut peer, receipt["tasks"][0]["child"].as_str().unwrap());
            assert!(child["turns"][0].to_string().contains("Reviewed"), "{child}");
        } else {
            let reason = task["error"].as_str().unwrap();
            assert!(reason.contains("moved a command to the background"), "{reason}");
            wait_until("the log to name the message", || {
                lever
                    .log_text()
                    .contains("read-only session: system background_tasks_changed")
            });
            let harness = format!("{}/work", dir.0.display());
            wait_until("the delegate’s processes to end", || running(&harness).is_empty());
        }
    }
}

fn running(words: &str) -> Vec<String> {
    let own = std::process::id().to_string();
    std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let line = std::fs::read(entry.path().join("cmdline")).ok()?;
            let line = String::from_utf8_lossy(&line).replace('\0', " ");
            (line.contains(words) && entry.file_name().to_string_lossy() != own).then_some(line)
        })
        .collect()
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code, Bubblewrap, socat and ripgrep"]
fn real_claude_runs_long_commands_and_reads_for_a_read_only_delegate_and_leaves_none_running() {
    let dir = TempDir::new();
    let (_model, instance) = real_client::real_claude(&dir.0);
    let (_lever, mut peer) = real_client::start(&dir.0, &instance);
    let work = dir.0.join("work");
    std::fs::create_dir(&work).unwrap();
    let listed = ask_lever(&mut peer, json!({"op":"models","instance":"real","cwd":work}));
    let model = listed["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|model| model["id"].as_str().unwrap().contains("sonnet"))
        .unwrap_or_else(|| panic!("{listed}"))["id"]
        .clone();
    let sent = ask_lever(
        &mut peer,
        json!({"op":"send","instance":"real","mode":"full-access","model":model,"cwd":work,"text":"Parent only"}),
    );
    let parent = sent["thread"].as_str().unwrap();
    assert_eq!(turn_events(&mut peer, parent, 1).last().unwrap()["event"], "done");
    let targets = ask_lever(&mut peer, json!({"op":"delegate-targets","thread":parent}));
    assert_eq!(
        targets["targets"][0]["read_only"]["access"],
        json!(["files-only", "commands-with-scratch"]),
        "{targets}"
    );
    let slow = "mkfifo slow; exec 3<>slow; for n in $(seq 45); do echo three >&3; sleep 1; done";
    let mut writer = std::process::Command::new("sh")
        .args(["-c", slow])
        .current_dir(&work)
        .spawn()
        .unwrap();
    wait_until("the slow file", || work.join("slow").exists());
    let endless = format!("sleep 7301.{}", std::process::id());
    for (key, calls, expected) in [
        (
            "long",
            json!([["Bash",{"command":"sleep 30; echo one"}],["Bash",{"command":"sleep 31; echo two"}],
                ["Read",{"file_path":work.join("slow")}]]),
            vec!["one", "two", "three"],
        ),
        (
            "stopped",
            json!([["Bash",{"command":endless,"timeout":5000}],["Bash",{"command":endless,"run_in_background":true}]]),
            vec!["Command timed out", "unexpected parameter `run_in_background`"],
        ),
    ] {
        let brief = format!("Run these: {calls}");
        let receipt = ask_lever(
            &mut peer,
            json!({"op":"delegate","thread":parent,"turn":1,"key":key,"assignments":[
                {"instance":"real","model":model,"effort":"high","brief":brief,"access":"commands-with-scratch"}]}),
        );
        assert_eq!(receipt["reply"], "delegated", "{receipt}");
        let task = ended(&mut peer);
        assert_eq!(task["state"], "done", "{task}");
        let child = resume(&mut peer, receipt["tasks"][0]["child"].as_str().unwrap());
        let answer = child["turns"][0].to_string();
        for part in expected {
            assert!(answer.contains(part), "{answer}");
        }
        assert_eq!(running(&endless), Vec::<String>::new());
    }
    assert!(writer.wait().unwrap().success());
}

#[test]
#[ignore = "requires Bubblewrap user namespaces, socat and ripgrep"]
fn a_limited_command_session_tracks_its_own_listener() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = sandbox_parent(&dir.0);
    let work = dir.0.join("work");
    std::fs::write(
        work.join("listen.py"),
        r#"import os, socket, time
from pathlib import Path
with socket.socket(socket.AF_UNIX) as s:
    s.bind(str(Path(os.environ["TMPDIR"]) / "local.sock"))
    s.listen()
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline and Path("listen.py").exists() and not Path("finish").exists():
        time.sleep(.02)
"#,
    )
    .unwrap();
    common::write_script(
        &dir.0.join("account"),
        &json!({"version":"2.1.353","rules":[
        {"contains":"Review fixture","steps":[{"step":"shell","run":r#"python3 listen.py </dev/null >/dev/null 2>&1 &
for i in $(seq 1 200); do if test -S "$TMPDIR/local.sock"; then echo Listening; break; fi; sleep .02; done"#},{"step":"text","text":"Reviewed"}]}]}),
    );
    let receipt = give_with_access(&mut peer, &parent, "command", "commands-with-scratch");
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    wait_until("the command to confirm its socket inside scratch", || {
        resume(&mut peer, child)["turns"][0]["answer"]
            .as_str()
            .is_some_and(|s| s.contains("Listening"))
    });
    common::wait_within(
        Duration::from_secs(6),
        "the listener to appear under the limited command session",
        || {
            let saved = resume(&mut peer, child);
            saved["turns"][0]["acts"][0]["state"] == "background"
                && saved["turns"][0]["acts"][0]["title"] == "Server on a local socket"
        },
    );
    std::fs::write(work.join("finish"), "").unwrap();
    wait_until("the limited listener to end", || {
        resume(&mut peer, child)["working"] == false
    });
}
