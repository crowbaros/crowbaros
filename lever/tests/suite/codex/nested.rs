use super::*;
use crate::common::wait_until;

pub(super) const TASK_TOOLS: [&str; 6] = [
    "cancel_task",
    "delegate",
    "delegate_targets",
    "task_message",
    "task_messages",
    "task_result",
];

pub(super) fn one_level(dir: &Path, peer: &mut UnixStream, tools: &[&str]) {
    let set = json!({"op":"set-delegation","expected":{},"delegation":{"levels":1}});
    assert_eq!(call(peer, set)["reply"], "ok");
    std::fs::write(dir.join("limited-tools"), json!(tools).to_string()).unwrap();
}

fn passes_on(dir: &Path, peer: &mut UnixStream, parent: &str, brief: &str) -> Value {
    let calls = json!([
        {"name":"delegate_targets","arguments":{}},
        bridge_assignment("part", brief)
    ]);
    std::fs::write(dir.join("tool-calls"), calls.to_string()).unwrap();
    let receipt = call(peer, limited_task(parent, "read", "Use the review tools"));
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    receipt["tasks"][0].clone()
}

fn given_by(peer: &mut UnixStream, reader: &str) -> Value {
    let given = call(peer, json!({"op":"tasks","thread":reader}))["tasks"].clone();
    assert_eq!(given.as_array().map(Vec::len), Some(1), "{given}");
    given[0].clone()
}

#[test]
fn a_codex_delegate_that_only_reads_gives_work_on_and_answers_with_its_result() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let receipt = passes_on(&dir.0, &mut peer, &parent, "Private review");
    let ended = task_ended(&mut watcher, &receipt);
    let reader = receipt["child"].as_str().unwrap();
    let record = resume(&mut peer, reader);
    assert_eq!((&ended["state"], &ended["child"]["turn"]), (&json!("done"), &json!(2)));
    let said: Value = serde_json::from_str(record["turns"][0]["answer"].as_str().unwrap()).unwrap();
    let capacity = &said["replies"][0]["capacity"];
    assert_eq!(
        (&capacity["level"], &capacity["levels"]),
        (&json!(1), &json!(3)),
        "{said}"
    );
    let given = given_by(&mut peer, reader);
    assert_eq!(given["access"], "commands", "{given}");
    assert_eq!(given["mode"], "read-only+never", "{given}");
    let report = record["turns"][1]["message"].as_str().unwrap();
    assert!(report.contains("Independent answer"), "{report}");
    let prompts = std::fs::read_to_string(dir.0.join("reviews")).unwrap();
    assert_eq!(prompts.matches("Private review").count(), 1, "{prompts}");
}

#[test]
fn a_reader_that_gave_work_goes_on_with_it_after_a_restart_when_the_person_sends_it_again() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    let receipt = passes_on(&dir.0, &mut peer, &parent, "part 1");
    let reader = receipt["child"].as_str().unwrap();
    wait_until("the work of the delegate", || dir.0.join("ready-1").exists());
    wait_until("the reader to wait for its delegate", || {
        let row = call(&mut peer, json!({"op":"tasks","thread":parent}))["tasks"][0].clone();
        row["delegates"] == json!({"working":1,"awaited":true})
    });
    drop(peer);
    lever.kill_and_wait();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    call(&mut peer, json!({"op":"instances"}));
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    let given = given_by(&mut peer, reader);
    let again = json!({"op":"recover-tasks","thread":reader,"group":given["group"],
        "revision":given["recovery"]["revision"],"action":{"kind":"send-again","task":given["id"]}});
    let reply = call(&mut peer, again);
    assert_eq!(reply["reply"], "ok", "{reply} {given}");
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    wait_until("the reader to answer with the result", || {
        let turns = resume(&mut peer, reader)["turns"].clone();
        turns[1]["state"] == "done"
    });
    let report = resume(&mut peer, reader)["turns"][1]["message"].clone();
    assert!(report.as_str().unwrap().contains("Finding 1"), "{report}");
    let row = given_by(&mut peer, &parent);
    assert_eq!(
        (&row["state"], &row["child"]["turn"]),
        (&json!("done"), &json!(2)),
        "{row}"
    );
}

#[test]
fn a_reader_at_the_last_level_opens_with_only_the_tools_its_messages_need() {
    for (messages, tools) in [(false, &[][..]), (true, &["task_message", "task_messages"][..])] {
        let dir = TempDir::new();
        let (lever, mut peer, parent) = delegate_parent(&dir.0);
        let mut watcher = handshake(&lever.person);
        resume(&mut watcher, &parent);
        one_level(&dir.0, &mut peer, tools);
        let mut request = limited_task(&parent, "read", "Private review");
        request["messages"] = json!(messages);
        let receipt = call(&mut peer, request);
        assert_eq!(task_ended(&mut watcher, &receipt)["state"], "done", "{messages}");
    }
}
