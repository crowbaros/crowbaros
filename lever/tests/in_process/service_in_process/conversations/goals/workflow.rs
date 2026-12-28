use super::*;

#[test]
fn g9_cross_client_project_workflow_keeps_requests_goals_and_drafts_distinct_through_restart() {
    let mut book = Book::open();
    let thread = book.idle();
    let [references, ending] = book.two_goals(&thread);
    let manuscript = book.dir.0.join("Manuscript");
    let second_project = book.call(json!({"op":"open-project","path":manuscript,"create":true}))["project"].clone();

    let first = book.goal_work(&thread, &references, "g9-first", "Check the references");
    assert_eq!(book.call_as(TERMINAL, &first)["turn"], 2, "{first}");
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 2);

    let second = book.goal_work(&thread, &ending, "g9-second", "Prepare the ending");
    assert_eq!(book.call_as(TERMINAL, &second)["reply"], "queued");
    let overlap = book.goal_work(&thread, &references, "g9-overlap", "Check the references again");
    assert_eq!(book.call_as(TERMINAL, &overlap)["reply"], "queued");
    let dependency = book.goal_work(
        &thread,
        &ending,
        "g9-dependency",
        "Compare the ending with the references",
    );
    assert_eq!(book.call_as(TERMINAL, &dependency)["reply"], "queued");

    let independent = book.call_as(
        DRAWER,
        &json!({"op":"send","cwd":book.dir.0,"draft_key":format!("{:032x}", 7),"text":"Independent notes"}),
    );
    assert_eq!(independent["reply"], "sent", "{independent}");
    assert_ne!(independent["thread"], thread);

    let correction = book.change(
        &thread,
        7,
        json!({"kind":"edit","goal":references["goal"],"expected_revision":1,
               "text":"Check the references and keep the original"}),
    );
    assert_eq!(book.call_as(DRAWER, &correction)["goal"]["revision"], 2);
    let stop = book.change(
        &thread,
        8,
        json!({"kind":"stop","goal":references["goal"],"expected_revision":2}),
    );
    let stopped = book.call_as(DRAWER, &stop);
    assert_eq!(stopped["goal"]["state"], "stopped", "{stopped}");

    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    let request = command_request(&thread, 77);
    book.harness.push_event(request);
    let effects = book.svc.on_harness_readable(&mut book.log);
    let request_id = effects
        .broadcasts
        .iter()
        .find(|event| event.message["event"] == "request")
        .and_then(|event| event.message["request"].as_str())
        .expect("the drawer receives the real decision")
        .to_owned();
    let answered = book.call_as(
        DRAWER,
        &json!({"op":"answer","thread":thread,"request":request_id,"answer":"once"}),
    );
    assert_eq!(answered["reply"], "ok", "{answered}");
    assert_eq!(permission_answers(&book.harness), [(77, Some("once".into()))]);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);

    let draft = json!({"project":second_project,"cwd":manuscript,"draft_key":format!("{:032x}", 8),"text":"Return to this manuscript"});
    assert!(book.call(json!({"op":"resolve-draft","key":format!("{:032x}", 8)}))["thread"].is_null());
    assert_eq!(draft["text"], "Return to this manuscript");
    std::fs::write(book.folder.join("changed.txt"), "changed after receipt").unwrap();
    book.svc.on_peer_gone(DRAWER);
    drop(book.svc);
    let (svc, harness, log, _) = build_service(&book.state, full_capabilities(), None);
    book.svc = svc;
    book.harness = harness;
    book.log = log;

    let resumed = book.call_as(TERMINAL, &json!({"op":"resume","thread":thread}));
    assert_eq!(resumed["reply"], "resumed", "{resumed}");
    assert_eq!(resumed["turns"].as_array().unwrap().len(), 3);
    assert_eq!(book.call(book.goals(&thread))["goals"][0]["revision"], 3);
    assert_eq!(book.call(book.goals(&thread))["goals"][0]["state"], "stopped");
    assert_eq!(book.call(book.goals(&thread))["goals"][1]["revision"], 1);
    assert_eq!(
        book.call(json!({"op":"resolve-draft","key":format!("{:032x}", 7)}))["thread"],
        independent["thread"]
    );
    assert!(book.folder.join("changed.txt").is_file());

    let messages = resumed["turns"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|turn| turn["message"].as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        messages
            .iter()
            .filter(|text| text.contains("Check the references"))
            .count(),
        1
    );
    assert_eq!(
        messages
            .iter()
            .filter(|text| text.contains("Prepare the ending"))
            .count(),
        1
    );
    assert!(!messages.iter().any(|text| text.contains("Check the references again")));
    assert!(!messages.iter().any(|text| text.contains("Independent notes")));
    assert!(!book.call(book.goals(&thread)).to_string().contains("false success"));
}
