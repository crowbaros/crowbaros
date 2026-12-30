use super::*;
use crate::projects::copies::retention::{choose, expire, integrate, wait_removed};

#[test]
fn retention_keeps_the_teammate_chosen_in_a_queued_message_until_delivery() {
    return_to_teammate(true);
}

#[test]
fn retention_keeps_the_teammate_chosen_for_a_working_turn_until_assignment() {
    return_to_teammate(false);
}

fn return_to_teammate(queued: bool) {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    fs::create_dir_all(dir.0.join("lever-home")).unwrap();
    fs::write(book.join("text"), "start").unwrap();
    let (lever, mut peer, parent) = at_work(&dir.0, Vec::new(), &book);
    let project = call(&mut peer, json!({"op":"open-project","path":book}))["project"].clone();
    let mut tasks = ["implementer", "tester"].map(|role| {
        let mut work = assignment("fixture", "fixture", "Check the book", &json!({"type":"copy"}));
        work["role"] = json!(role);
        let turn = send_calls(&dir.0, &mut peer, &parent, json!([in_copies(role, &[work])]));
        let receipt = tool_results(&mut peer, &parent, turn)["replies"][0].clone();
        let task = &receipt["tasks"][0];
        assert!(task["copy"]["copy_id"].is_string(), "{receipt}");
        report(&mut peer, &parent, turn);
        let path = Path::new(task["copy"]["copy_path"].as_str().unwrap());
        fs::write(path.join(role), "applied").unwrap();
        let point = integrate(&mut peer, &project, &task["copy"]["copy_id"], role);
        expire(&lever, &point);
        task.clone()
    });
    tasks.sort_by_key(|task| task["copy"]["copy_id"].as_str().unwrap().to_owned());
    let [selected, other] = tasks;
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":book}));
    let targets = call(&mut peer, json!({"op":"delegate-targets","thread":parent}));
    let member = targets["saved"]["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|member| member["child"] == selected["child"])
        .unwrap_or_else(|| panic!("{targets}"));
    let mut person = handshake(&lever.person);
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
    choose(&mut person, "forever", "seven-days");
    wait_removed(&lever, &other["copy"]["copy_id"]);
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
        choose(&mut person, "seven-days", "one-day");
        wait_removed(&lever, &copy["copy_id"]);
    } else {
        let reply = call(
            &mut person,
            json!({"op":"delegate","thread":parent,"turn":sent["turn"],"key":"again",
                "messages":member["messages"],"assignments":[{"instance":"fixture","model":"fixture","effort":"high",
                "role":member["role"],"continue_child":member["child"],"brief":"Revise the book"}]}),
        );
        assert_eq!(reply["reply"], "delegated", "{reply}");
        assert_eq!(reply["tasks"][0]["child"], selected["child"]);
        fs::write(dir.0.join(format!("release-{parent}")), "").unwrap();
    }
}
