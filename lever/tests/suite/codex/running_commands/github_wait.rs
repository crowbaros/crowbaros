use super::*;
use crate::common::{child_gate, release_child};
use crate::thread_processes::DelegatedCgroupGuard;
use std::os::unix::fs::PermissionsExt;

const GUIDE: &str = include_str!("../../../../../base/desktop/skills/crowbaros/github.md");

fn antigravity(dir: &Path) -> (real_client::Model, Value) {
    let program = std::env::var("CROWBAR_ANTIGRAVITY").expect("set CROWBAR_ANTIGRAVITY to the program");
    let (model, port) = real_client::start_script("gemini_stub.py", &[]);
    let home = dir.join("real");
    fs::create_dir_all(home.join("antigravity-cli")).unwrap();
    fs::write(
        home.join("antigravity-cli/settings.json"),
        r#"{"modelProvider":"gemini"}"#,
    )
    .unwrap();
    let env = real_client::only_loopback(json!({"GEMINI_API_KEY":"example",
        "GOOGLE_GEMINI_BASE_URL":format!("http://127.0.0.1:{port}")}));
    let instance = json!({"id":"real","kind":"antigravity","name":"Real","enabled":true,
        "program":program,"args":["acp","--disable-telemetry"],"config_dir":home,"env":env});
    (model, instance)
}

fn github(work: &Path) -> real_client::Model {
    let (server, port) = real_client::start_script("github_stub.py", &[work.to_str().unwrap()]);
    fs::create_dir(work.join("bin")).unwrap();
    let command = |name: &str, body: &str| {
        let path = work.join("bin").join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    };
    command(
        "sleep",
        r#"[ "$1" = 60 ] || exit 1
echo "$PPID" > watcher
read -r line < go.fifo"#,
    );
    command(
        "gh",
        &format!(
            r#"exec env -i HOME="$PWD" PATH=/usr/bin:/bin GH_NO_UPDATE_NOTIFIER=1 GH_TOKEN=example \
    HTTPS_PROXY=http://127.0.0.1:{port} SSL_CERT_FILE="$PWD/certificate.pem" gh "$@""#
        ),
    );
    fs::write(work.join("github.md"), GUIDE).unwrap();
    server
}

fn saved_watcher(peer: &mut UnixStream, thread: &str, work: &Path) -> (u32, String) {
    let first = turn_events(peer, thread, 1);
    assert_eq!(first.last().unwrap()["event"], "done", "{first:?}");
    let answer = text_of(&first);
    let waits = call(peer, json!({"op":"waits","thread":thread}));
    let [wait] = waits["waits"].as_array().unwrap().as_slice() else {
        panic!("{answer} {waits}");
    };
    assert_eq!(wait["on"], "process_exited");
    assert_eq!(wait["repeat"], false);
    let id = wait["wait"].as_str().unwrap();
    assert!(answer.contains(id), "{answer}");
    let pid = read_pid_file(&work.join("watcher"));
    assert!(alive(pid));
    assert!(wait["what"].as_str().unwrap().starts_with(&format!("Process {pid} ")));
    assert_eq!(resume(peer, thread)["turns"].as_array().unwrap().len(), 1);
    (pid, id.to_owned())
}

fn watch(kind: &str, update: Value, expected: &str, restart: bool) {
    let dir = TempDir::new();
    let work = real_opencode::project(&dir.0);
    let _github = github(&work);
    let gate = child_gate(&work);
    let mut pr = json!({"state":"OPEN","headRefOid":"draft-a","mergeable":"UNKNOWN","reviews":[],"comments":[],
        "statusCheckRollup":[{"__typename":"CheckRun","name":"Tests","status":"QUEUED","conclusion":""}]});
    let before = format!("{pr}\n");
    fs::write(work.join("snapshot"), &before).unwrap();
    let (_model, instance) = if kind == "antigravity" {
        antigravity(&dir.0)
    } else {
        scripted_shell(kind, &dir.0, &json!("github"))
    };
    let group = DelegatedCgroupGuard::try_create().expect("delegated cgroup v2");
    let start = || quick_idle_in(&dir.0, instance.clone(), &group.root, 120_000);
    let mut lever = start();
    let (mut peer, thread) = ask_shell(kind, &lever, &work, "Watch pull request #42.");
    let (pid, id) = saved_watcher(&mut peer, &thread, &work);
    let reads = || fs::read_to_string(work.join("reads")).unwrap();
    assert_eq!(reads(), before);
    pr["mergeable"] = json!("MERGEABLE");
    pr["statusCheckRollup"][0]["status"] = json!("IN_PROGRESS");
    fs::write(work.join("snapshot"), format!("{pr}\n")).unwrap();
    release_child(&gate);
    let unchanged = format!("{before}{pr}\n");
    wait_until("the watcher to see a pending check start", || reads() == unchanged);
    if restart {
        lever.kill_and_wait();
    }
    for (field, value) in update.as_object().unwrap() {
        pr[field] = value.clone();
    }
    let after = format!("{pr}\n");
    fs::write(work.join("snapshot"), &after).unwrap();
    release_child(&gate);
    if restart {
        wait_until("the watcher and harness to exit while Lever is down", || {
            fs::read_to_string(group.root.join("cgroup.events"))
                .unwrap()
                .lines()
                .any(|line| line == "populated 0")
        });
        assert!(!alive(pid));
        assert_eq!(reads(), format!("{unchanged}{after}"));
        pr["headRefOid"] = json!("draft-b");
        pr["statusCheckRollup"][0]["conclusion"] = json!("FAILURE");
        fs::write(work.join("snapshot"), format!("{pr}\n")).unwrap();
        lever = start();
        peer = handshake(&lever.person);
    } else {
        let message = read_until(&mut peer, |e| e["thread"] == thread && e["event"] == "message");
        assert_eq!(message["wait"], id, "{message}");
        assert_eq!(message["origin"], "wait");
    }
    wait_until("the wait turn to finish", || {
        resume(&mut peer, &thread)["turns"][1]["ended"].is_number()
    });
    let record = resume(&mut peer, &thread);
    let turns = record["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 2, "{turns:?}");
    let wake = &turns[1];
    assert_eq!(wake["state"], "done", "{wake}");
    assert_eq!(wake["origin"], "wait");
    let message = wake["message"].as_str().unwrap();
    assert!(message.contains(&id), "{message}");
    assert!(
        message.contains(r#""event":"process_exited""#) && message.contains(&format!(r#""pid":{pid}"#)),
        "{message}"
    );
    if restart {
        assert!(
            message.contains(r#""exit_code":null"#) && message.contains("not known"),
            "{message}"
        );
    } else {
        assert!(message.contains(r#""exit_code":0"#), "{message}");
    }
    assert_eq!(wake["answer"], format!("Pull request #42 {expected}."), "{wake}");
    assert_eq!(reads(), format!("{unchanged}{after}{pr}\n"));
    assert_eq!(
        call(&mut peer, json!({"op":"waits","thread":thread}))["waits"],
        json!([])
    );
}

fn each_change(kind: &str) {
    let checks = |result: &str| json!({"statusCheckRollup":[{"__typename":"CheckRun","name":"Tests","status":"COMPLETED","conclusion":result}]});
    let mut pending = checks("SUCCESS");
    pending["statusCheckRollup"]
        .as_array_mut()
        .unwrap()
        .push(json!({"__typename":"CheckRun","name":"Lint","status":"IN_PROGRESS","conclusion":""}));
    for (update, expected) in [
        (checks("SUCCESS"), "at draft-a — Tests passed"),
        (checks("FAILURE"), "at draft-a — Tests failed"),
        (pending, "at draft-a — Tests passed and Lint is pending"),
        (
            json!({"reviews":[{"id":"review-1","author":{"login":"Lee"},"state":"APPROVED"}]}),
            "has a new review from Lee",
        ),
        (
            json!({"comments":[{"id":"comment-1","author":{"login":"Sam"}}]}),
            "has a new comment from Sam",
        ),
        (json!({"mergeable":"CONFLICTING"}), "has a merge conflict"),
        (json!({"state":"MERGED"}), "was merged"),
        (json!({"state":"CLOSED"}), "was closed"),
    ] {
        watch(kind, update, expected, false);
    }
    watch(kind, checks("SUCCESS"), "at draft-b — Tests failed", true);
}

#[test]
#[ignore = "needs CROWBAR_ANTIGRAVITY, gh and delegated cgroup v2"]
fn antigravity_wakes_once_for_each_change() {
    each_change("antigravity");
}

#[test]
#[ignore = "needs CROWBAR_CODEX, gh and delegated cgroup v2"]
fn codex_wakes_once_for_each_change() {
    each_change("codex");
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE, gh and delegated cgroup v2"]
fn claude_code_wakes_once_for_each_change() {
    each_change("claude");
}

#[test]
#[ignore = "needs CROWBAR_OPENCODE, gh and delegated cgroup v2"]
fn opencode_wakes_once_for_each_change() {
    each_change("opencode");
}
