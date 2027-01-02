use super::*;
use crate::projects::copies::{removal, storage::integrate};

#[test]
fn manual_removal_waits_for_the_teammate_chosen_in_a_queued_message_until_delivery() {
    return_to_teammate(true);
}

#[test]
fn manual_removal_waits_for_the_parent_turn_even_after_the_teammate_finishes() {
    return_to_teammate(false);
}

#[test]
fn manual_removal_waits_for_a_returning_teammates_copy_while_the_person_decides() {
    decide_on_return(true);
}

#[test]
fn declining_a_return_releases_the_teammates_copy_for_manual_removal() {
    decide_on_return(false);
}

fn decide_on_return(allow: bool) {
    let dir = TempDir::new();
    let (lever, mut peer, parent, project, [selected, other]) = integrated_teammates(&dir.0);
    let mut person = handshake(&lever.person);
    let member = teammate(&mut peer, &parent, &selected);
    let review = removal::review(&mut person, &project, &selected["copy"]["copy_id"]);
    let settings = json!({"op":"set-delegation","expected":{},"delegation":{"when":"ask-before-delegating"}});
    assert_eq!(call(&mut person, settings)["reply"], "ok");
    let ask = json!({"instance":"fixture","model":"fixture","effort":"high","continue_child":selected["child"],
        "role":member["role"],"brief":"Revise the book"});
    let turn = send_calls(&dir.0, &mut peer, &parent, json!([in_copies("again", &[ask])]));
    let card = read_until(&mut peer, |event| {
        matches!(event["event"].as_str(), Some("request" | "failed" | "done"))
    });
    assert_eq!(card["state"], "waiting", "{card}");
    let copy = &selected["copy"];
    let path = copy["copy_path"].as_str().unwrap();
    assert!(
        card.to_string().contains(&format!("Continues in its own copy {path}")),
        "{card}"
    );
    check_in_use(&mut person, &project, &selected, &review);
    removal::remove_clean(&mut person, &project, &other["copy"]["copy_id"]);
    assert!(Path::new(path).exists(), "the copy shown for approval was removed");
    let answer = if allow { "once" } else { "no" };
    let decision = json!({"op":"answer","thread":parent,"request":card["request"],"answer":answer});
    assert_eq!(call(&mut person, decision)["reply"], "ok");
    let result = tool_results(&mut peer, &parent, turn);
    let reply = &result["replies"][0];
    if allow {
        let continued = &reply["tasks"][0];
        assert_eq!(continued["child"], selected["child"], "{reply}");
        assert_eq!(continued["copy"]["copy_id"], copy["copy_id"]);
        report(&mut peer, &parent, turn);
    } else {
        assert!(reply["error"].is_string(), "{reply}");
        removal::remove_clean(&mut person, &project, &copy["copy_id"]);
    }
}

fn check_in_use(peer: &mut UnixStream, project: &Value, task: &Value, review: &Value) {
    assert_eq!(review["copies"][0]["work"], "clean", "{review}");
    let confirm = removal::confirm(peer, review);
    assert_eq!(confirm["code"], "refused", "{confirm}");
    check_reserved(peer, project, task);
}

fn check_reserved(peer: &mut UnixStream, project: &Value, task: &Value) {
    let fresh = call(
        peer,
        json!({"op":"review-copies","type":"copy","project":project,"id":task["copy"]["copy_id"]}),
    );
    assert_eq!(fresh["code"], "refused", "{fresh}");
    assert!(fresh["message"].as_str().unwrap().contains("parent’s turn"), "{fresh}");
}

fn integrated_teammates(dir: &Path) -> (RunningLever, UnixStream, String, Value, [Value; 2]) {
    let book = dir.join("Book");
    fs::create_dir(&book).unwrap();
    fs::create_dir_all(dir.join("lever-home")).unwrap();
    fs::write(book.join("text"), "start").unwrap();
    let (lever, mut peer, parent) = at_work(dir, Vec::new(), &book);
    let project = call(&mut peer, json!({"op":"open-project","path":book}))["project"].clone();
    let tasks = ["implementer", "tester"].map(|role| {
        let mut work = assignment("fixture", "fixture", "Check the book", &json!({"type":"copy"}));
        work["role"] = json!(role);
        let turn = send_calls(dir, &mut peer, &parent, json!([in_copies(role, &[work])]));
        let receipt = tool_results(&mut peer, &parent, turn)["replies"][0].clone();
        let task = &receipt["tasks"][0];
        assert!(task["copy"]["copy_id"].is_string(), "{receipt}");
        report(&mut peer, &parent, turn);
        let path = Path::new(task["copy"]["copy_path"].as_str().unwrap());
        fs::write(path.join(role), "applied").unwrap();
        integrate(&mut peer, &project, &task["copy"]["copy_id"], role);
        task.clone()
    });
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":book}));
    (lever, peer, parent, project, tasks)
}

fn teammate(peer: &mut UnixStream, parent: &str, selected: &Value) -> Value {
    let targets = call(peer, json!({"op":"delegate-targets","thread":parent}));
    targets["saved"]["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|member| member["child"] == selected["child"])
        .unwrap_or_else(|| panic!("{targets}"))
        .clone()
}

fn return_to_teammate(queued: bool) {
    let dir = TempDir::new();
    let (lever, mut peer, parent, project, [selected, other]) = integrated_teammates(&dir.0);
    let member = teammate(&mut peer, &parent, &selected);
    let mut person = handshake(&lever.person);
    let review = removal::review(&mut person, &project, &selected["copy"]["copy_id"]);
    let message = if queued {
        let busy = call(
            &mut person,
            json!({"op":"send","thread":parent,"text":"until released"}),
        );
        assert_eq!(busy["reply"], "sent", "{busy}");
        "Please revise the book"
    } else {
        "until released"
    };
    let sent = call(
        &mut person,
        json!({"op":"send","thread":parent,"text":message,
            "delegate":{"kind":"saved","choice":{"messages":member["messages"],"members":[{
                "role":member["role"],"target":member["target"],"access":member["access"],
                "mode":member["mode"],"continue_child":member["child"]}]}}}),
    );
    assert_eq!(sent["reply"], if queued { "queued" } else { "sent" }, "{sent}");
    check_in_use(&mut person, &project, &selected, &review);
    removal::remove_clean(&mut person, &project, &other["copy"]["copy_id"]);
    let copy = &selected["copy"];
    assert!(
        Path::new(copy["copy_path"].as_str().unwrap()).exists(),
        "the selected teammate lost its copy"
    );
    if queued {
        fs::write(dir.0.join(format!("release-{parent}")), "").unwrap();
        wait_until("the chosen teammate's message to finish", || {
            resume(&mut person, &parent)["turns"]
                .as_array()
                .unwrap()
                .iter()
                .any(|turn| turn["message"] == message && turn["state"] == "done")
        });
        removal::remove_clean(&mut person, &project, &copy["copy_id"]);
    } else {
        let reply = call(
            &mut person,
            json!({"op":"delegate","thread":parent,"turn":sent["turn"],"key":"again",
                "messages":member["messages"],"assignments":[{"instance":"fixture","model":"fixture","effort":"high",
                "role":member["role"],"continue_child":member["child"],"brief":"Revise the book"}]}),
        );
        assert_eq!(reply["reply"], "delegated", "{reply}");
        assert_eq!(reply["tasks"][0]["child"], selected["child"]);
        assert_eq!(task_ended(&mut peer, &reply)["state"], "done");
        assert_eq!(resume(&mut person, &parent)["working"], true);
        check_reserved(&mut person, &project, &selected);
        fs::write(dir.0.join(format!("release-{parent}")), "").unwrap();
        let events = turn_events(&mut peer, &parent, sent["turn"].as_u64().unwrap());
        assert_eq!(events.last().unwrap()["event"], "done");
        removal::remove_clean(&mut person, &project, &copy["copy_id"]);
    }
}
