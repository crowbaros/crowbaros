use super::super::super::recovery::{decision, tasks, terminal};
use super::*;

#[test]
fn deleting_a_failed_repeat_keeps_uncertainty_through_resuming_a_sibling_and_handoff() {
    delete_repeat("failed");
}

#[test]
fn deleting_a_stopped_repeat_keeps_uncertainty_through_resuming_a_sibling_and_handoff() {
    delete_repeat("stopped");
}

fn delete_repeat(outcome: &str) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let (mut lever, mut peer, parent) = setup(&dir.0, &other.0);
    let secret = "An unfinished child answer";
    std::fs::write(dir.0.join("partial-finding"), secret).unwrap();
    std::fs::write(other.0.join("hold-review"), "").unwrap();
    let mut request = give("inspect", &["wait", "part 2"]);
    request["arguments"]["assignments"][1]["instance"] = json!("other");
    let n = send_calls(&dir.0, &mut peer, &parent, json!([request]));
    let receipt = &tool_results(&mut peer, &parent, n)["replies"][0];
    let first = receipt["tasks"][0]["child"].as_str().unwrap();
    wait_until("one partial reply and one unsent prompt", || {
        other.0.join("checking-review").exists() && resume(&mut peer, first)["turns"][0]["answer"] == secret
    });
    lever.kill_and_wait();
    std::fs::remove_file(other.0.join("hold-review")).unwrap();
    let (mut lever, mut peer) = reopen(&dir.0, &other.0);
    call(&mut peer, json!({"op":"models","instance":"other","cwd":"/tmp"}));
    let held = tasks(&mut peer, &parent);
    assert_eq!(held[0]["recovery"]["state"], "uncertain");
    assert_eq!(held[1]["recovery"]["state"], "unsent");
    let repeat = |task: &Value| decision(&parent, task, json!({"kind":"send-again","task":task["id"]}));
    end_before_dispatch(&dir.0, &mut peer, &parent, 0, outcome);
    let finished = tasks(&mut peer, &parent);
    expect_delivery(&store(&lever), "held");
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    assert_eq!(
        call(&mut peer, json!({"op":"delete","thread":first}))["reply"],
        "deleted"
    );
    let deleted = read_until(&mut drawer, |event| {
        event["event"] == "task" && event["task"]["id"] == held[0]["id"] && event["task"]["child"].is_null()
    });
    let check = |task: &Value| {
        assert_eq!(task["id"], held[0]["id"]);
        assert_eq!(task["state"], outcome, "{task}");
        assert_eq!(task["prompt_may_have_been_sent"], true, "{task}");
        for key in [
            "child",
            "activity",
            "progress_turn",
            "excerpt",
            "partial",
            "answer",
            "next_task_result",
        ] {
            assert!(task[key].is_null(), "{key} in {task}");
        }
        assert!(!task.to_string().contains(secret) && !task.to_string().contains(first));
    };
    check(&deleted["task"]);
    let current = tasks(&mut peer, &parent);
    assert_eq!(current[0], deleted["task"]);
    assert_eq!(current[0]["recovery"]["state"], "held");
    assert_eq!(current[1]["recovery"]["state"], "unsent");
    let stale = decision(&parent, &finished[1], json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut peer, stale)["code"], "refused");
    assert_eq!(call(&mut peer, repeat(&current[0]))["code"], "refused");
    lever.kill_and_wait();
    let (lever, mut peer) = reopen(&dir.0, &other.0);
    call(&mut peer, json!({"op":"models","instance":"other","cwd":"/tmp"}));
    let mut drawer = handshake(&lever.surface);
    let saved = tasks(&mut peer, &parent);
    check(&saved[0]);
    assert_eq!(resume(&mut drawer, &parent)["turns"][1]["tasks"], saved);
    let listed = terminal(&dir.0, &lever, &["tasks", &parent], "", true);
    assert!(
        listed.contains("An earlier prompt may have been sent") && listed.contains("child unavailable"),
        "{listed}"
    );
    assert!(!listed.contains(secret) && !listed.contains("Last progress") && !listed.contains("--send-again"));
    let read = json!({"name":"task_result","arguments":{"task":held[0]["id"]}});
    let n = send_calls(&dir.0, &mut peer, &parent, json!([read]));
    let read = &tool_results(&mut peer, &parent, n)["replies"][0];
    assert_eq!(read, &json!({"error":"This task’s child is unavailable."}));
    let remaining = decision(
        &parent,
        &tasks(&mut peer, &parent)[1],
        json!({"kind":"resume-remaining"}),
    );
    let reply = call(&mut peer, remaining.clone());
    assert_eq!(reply["reply"], "ok", "{reply}");
    wait_until("the resumed sibling", || other.0.join("ready-2").exists());
    let moved = open(&mut peer, &parent);
    assert_eq!(text_of(&turn_events(&mut peer, &parent, moved)), "answered");
    let handoff = &prompts(&other.0)[0];
    let snapshot: Vec<Value> =
        serde_json::from_str(handoff.lines().find(|line| line.starts_with("[{")).unwrap()).unwrap();
    assert_eq!(snapshot.len(), 2);
    check(&snapshot[0]);
    assert_eq!(snapshot[0]["decisions"], json!([]));
    std::fs::write(other.0.join("release-2"), "").unwrap();
    let results = report(&mut drawer, &parent, moved);
    assert_eq!(results.len(), 2);
    check(&results[0]);
    assert_eq!(results[1]["answer"], "Finding 2");
    let history = resume(&mut peer, &parent);
    assert_eq!(history["turns"].as_array().unwrap().len(), moved as usize + 1);
    let message = history["turns"][moved as usize]["message"].as_str().unwrap();
    for context in [handoff.as_str(), message] {
        assert!(context.contains("Do not repeat an uncertain action."));
        assert!(!context.contains(secret) && !context.contains("person chose to return"));
    }
    assert_eq!(call(&mut peer, remaining)["code"], "refused");
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "wait\n");
    assert_eq!(std::fs::read_to_string(other.0.join("reviews")).unwrap(), "part 2\n");
    expect_delivery(&store(&lever), "delivered");
}
