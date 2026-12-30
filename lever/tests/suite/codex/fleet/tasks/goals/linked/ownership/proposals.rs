use super::*;

fn proposal(same_goal: bool) -> (Linked, Value) {
    let mut request = Value::Null;
    let work = Linked::from_conversation(|machine| {
        let policy = json!({"op":"set-delegation","expected":{},"delegation":{"when":"ask-before-delegating"}});
        assert_eq!(call(&mut machine.person, policy)["reply"], "ok");
        let mut give = crate::codex::bridge_assignment("proposal", "Check the book");
        give["arguments"]["goal"] = json!("receipt");
        let calls = json!([
            {"name":"project_goal","arguments":{"action":"add","key":"book","text":"Check the book"}}, give
        ]);
        std::fs::write(machine.directory.0.join("tool-calls"), calls.to_string()).unwrap();
        let project = first_message(machine, "unrestricted", "Use the review tools");
        let event = read_until(&mut machine.person, |event| {
            matches!(event["event"].as_str(), Some("request" | "done" | "failed"))
        });
        assert_eq!(event["state"], "waiting", "{event}");
        let (read, mut stop) = first_goal(machine, &project);
        let page = call(&mut machine.person, read.clone());
        let goals = page["goals"].as_array().unwrap();
        assert_eq!(goals.len(), 2);
        let target = goals.iter().find(|row| row["text"] == "Check the book").unwrap();
        let status = &page["status"][target["goal"].as_str().unwrap()];
        assert_eq!(status["kind"], "decision", "{page}");
        assert_eq!(status["requests"][0]["request"], event["request"]);
        assert_ne!(stop["change"]["goal"], target["goal"]);
        if same_goal {
            stop["change"]["goal"] = target["goal"].clone();
        }
        request = json!({"op":"answer","thread":machine.thread,"request":event["request"],"answer":"no"});
        (read, stop)
    });
    (work, request)
}

fn decline(work: &mut Linked, request: Value) {
    let mut drawer = handshake(&work.origin.lever.surface);
    assert_eq!(call(&mut drawer, request)["reply"], "ok");
    let result = crate::codex::tool_results(&mut work.origin.person, &work.origin.thread, 1);
    assert!(result["replies"][1]["error"].as_str().unwrap().contains("declined"));
}

#[test]
fn a_declined_proposal_for_the_selected_goal_holds_its_linked_report() {
    let (mut work, request) = proposal(true);
    let task = work.assign("read", "part 1");
    decline(&mut work, request);
    held_after_retry(work, task, 1);
}

#[test]
fn a_declined_proposal_still_explains_the_hold_after_restart() {
    let (mut work, request) = proposal(true);
    let task = work.assign("read", "part 1");
    decline(&mut work, request);
    work.origin.restart();
    held_after_retry(work, task, 1);
}

#[test]
fn a_declined_proposal_for_a_sibling_from_the_same_message_leaves_this_report_free_to_return() {
    let (mut work, request) = proposal(false);
    work.assign("second", "part 1");
    decline(&mut work, request);
    assign_and_receive(work, 1);
}

#[test]
fn a_new_assignment_after_a_declined_proposal_can_return_on_the_same_goal() {
    let (mut work, request) = proposal(true);
    decline(&mut work, request);
    assign_and_receive(work, 1);
}
