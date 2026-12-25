use super::recovery::claude::{delegate_instance, ready};
use super::recovery::{decision, tasks};
use super::*;
use crate::claude_code::write_stub_account;
use crate::common::wait_until;

fn exits(dir: &Path, times: u32) {
    std::fs::write(dir.join("exit-early"), times.to_string()).unwrap();
}

fn sent(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("reviews")).unwrap_or_default()
}

#[test]
fn a_delegate_that_exits_twice_before_it_is_ready_still_answers_once_and_keeps_its_history() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    exits(&dir.0, 2);
    let n = send_calls(&dir.0, &mut peer, &parent, json!([give("one", &["Review fixture"])]));
    let receipt = tool_results(&mut peer, &parent, n)["replies"][0].clone();
    let results = report(&mut peer, &parent, n);
    assert_eq!(results[0]["state"], "done", "{results:?}");
    assert_eq!(results[0]["retry"]["attempt"], 3, "{results:?}");
    assert_eq!(sent(&dir.0), "Review fixture\n");
    lever.kill_and_wait();
    let lever = start(&dir.0);
    let task = &tasks(&mut handshake(&lever.person), &parent)[0];
    assert_eq!(task["id"], receipt["tasks"][0]["task"]);
    assert_eq!(task["child"]["turn"], 1);
    assert_eq!(
        task["retry"],
        json!({"attempt":3,"limit":3,"reason":"exited","state":"started"})
    );
}

#[test]
fn a_delegate_that_never_starts_is_reported_while_its_sibling_answers() {
    let dir = TempDir::new();
    let unready = codex_instance("unready", "Unready", &dir.0.join("unready"));
    std::fs::create_dir(dir.0.join("unready")).unwrap();
    std::fs::write(dir.0.join("unready/full"), "").unwrap();
    std::fs::write(dir.0.join("unready/workspace"), "example").unwrap();
    let (_lever, mut peer, parent) = delegate_parent_with_instances(&dir.0, vec![unready]);
    call(&mut peer, json!({"op":"models","instance":"unready","cwd":"/tmp"}));
    exits(&dir.0.join("unready"), 9);
    let mut request = give("pair", &["Withheld", "Review fixture"]);
    request["arguments"]["assignments"][0]["instance"] = json!("unready");
    let n = send_calls(&dir.0, &mut peer, &parent, json!([request]));
    tool_results(&mut peer, &parent, n);
    let results = report(&mut peer, &parent, n);
    assert_eq!(results[0]["state"], "failed", "{results:?}");
    assert_eq!(
        results[0]["retry"],
        json!({"attempt":3,"limit":3,"reason":"exited","state":"unsent"})
    );
    assert!(
        !results[0].to_string().contains("Private startup trouble"),
        "{results:?}"
    );
    assert_eq!(results[0]["prompt_sent"], false, "{results:?}");
    assert_eq!(results[0]["person_chose_target"], false, "{results:?}");
    assert_eq!(results[1]["state"], "done", "{results:?}");
    assert_eq!(sent(&dir.0), "Review fixture\n");
    assert_eq!(sent(&dir.0.join("unready")), "");
    let left = std::fs::read_to_string(dir.0.join("unready/exit-early")).unwrap();
    assert_eq!(left, "6", "three starts and no more");
}

#[test]
fn a_restart_of_lever_holds_a_waiting_start_for_the_person() {
    let dir = TempDir::new();
    let (mut lever, _, parent) = delegate_parent(&dir.0);
    lever.kill_and_wait();
    let settings = dir.0.join("settings.json");
    let options = ["--settings", settings.to_str().unwrap(), "--start-again-ms", "600000"].map(String::from);
    let mut lever = RunningLever::start_raw(&dir.0, my_uid(), my_uid(), &options, &[]);
    let mut peer = handshake(&lever.person);
    call(&mut peer, json!({"op":"instances"}));
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    exits(&dir.0, 1);
    let receipt = call(&mut peer, limited_task(&parent, "wait", "Review fixture"));
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    wait_until("the first start to fail", || {
        tasks(&mut peer, &parent)[0]["retry"]["state"] == "waiting"
    });
    lever.kill_and_wait();
    let lever = start(&dir.0);
    let task = tasks(&mut handshake(&lever.person), &parent)[0].clone();
    assert_eq!(task["state"], "interrupted", "{task}");
    assert_eq!(task["recovery"]["state"], "unsent", "{task}");
    assert_eq!(task["retry"]["attempt"], 1, "{task}");
    assert_eq!(sent(&dir.0), "");
    std::fs::write(dir.0.join("hold-review"), "").unwrap();
    let mut peer = handshake(&lever.person);
    call(&mut peer, json!({"op":"instances"}));
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    let resume = decision(&parent, &task, json!({"kind":"resume","task":task["id"]}));
    assert_eq!(call(&mut peer, resume)["reply"], "ok");
    let working = tasks(&mut peer, &parent)[0].clone();
    assert_eq!(
        (&working["state"], &working["retry"]),
        (&json!("working"), &Value::Null),
        "{working}"
    );
    std::fs::remove_file(dir.0.join("hold-review")).unwrap();
    wait_until("the resumed answer", || tasks(&mut peer, &parent)[0]["state"] == "done");
    assert_eq!(sent(&dir.0), "Review fixture\n");
}

#[test]
fn what_a_delegate_wrote_before_each_failed_start_stays_in_its_thread() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new();
    write_stub_account(&dir.0.join("account"), "person@example.org");
    let mut reader = delegate_instance(&dir.0);
    let program = reader["program"].as_str().unwrap().to_owned();
    let (wrapper, broken) = (dir.0.join("reader"), dir.0.join("broken"));
    let script = format!(
        "#!/bin/sh\n[ -e '{}' ] && {{ echo 'Private startup trouble' >&2; exit 1; }}\nexec '{program}' \"$@\"\n",
        broken.display()
    );
    std::fs::write(&wrapper, script).unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    reader["program"] = json!(wrapper);
    let (_lever, mut peer, parent) = delegate_parent_with_instances(&dir.0, vec![reader]);
    ready(&mut peer);
    std::fs::write(&broken, "").unwrap();
    let request = json!({"op":"delegate","thread":parent,"turn":1,"key":"words","assignments":[
        {"instance":"checker","model":"sonnet","effort":"high","brief":"Withheld","access":"files-only"}]});
    let receipt = call(&mut peer, request);
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    wait_until("every start to fail", || {
        tasks(&mut peer, &parent)[0]["state"] == "failed"
    });
    let task = tasks(&mut peer, &parent)[0].to_string();
    assert!(task.contains("The harness stopped before it was ready."), "{task}");
    assert!(!task.contains("Private startup trouble"), "{task}");
    let child = resume(&mut peer, receipt["tasks"][0]["child"].as_str().unwrap()).to_string();
    assert_eq!(child.matches("Private startup trouble").count(), 3, "{child}");
}
