use super::*;

fn resume(lab: &Lab, turns: Value) -> (Running, UnixStream) {
    let (client, mut peer) = project_connection(lab, &["--resume", "t-book"]);
    assert_eq!(read_framed(&mut peer), json!({"op":"resume","thread":"t-book"}));
    write_framed(
        &mut peer,
        &json!({"reply":"resumed","thread":"t-book","working":true,"turns":turns}),
    );
    client.wait_for_out("Compare endings");
    (client, peer)
}

fn check_continuation(mut client: Running, mut peer: UnixStream) {
    for event in [
        json!({"event":"act","thread":"t-book","turn":3,"act":"act-compare","kind":"read","title":"Compare chapters","state":"done"}),
        json!({"event":"text","thread":"t-book","turn":3,"text":"Both endings."}),
    ] {
        write_framed(&mut peer, &event);
    }
    client.wait_for_out("Both endings.");
    client.wait_for_err("Compare chapters");
    let shown = client.out.lock().unwrap().clone();
    assert_eq!(shown.matches("Draft reviewed.").count(), 1, "{shown}");
    assert_eq!(shown.matches("Compare endings").count(), 1, "{shown}");
    assert!(shown.find("Draft reviewed.") < shown.find("Both endings."), "{shown}");
    client.signal(libc::SIGINT);
    assert_eq!(read_framed(&mut peer), json!({"op":"stop","thread":"t-book","turn":3}));
    write_framed(&mut peer, &json!({"reply":"ok"}));
    write_framed(&mut peer, &json!({"event":"stopped","thread":"t-book","turn":3}));
    client.wait_for_err("Stopped.");
    drop(client.child.stdin.take());
    assert_eq!(client.ended(), 0);
}

fn prompt() -> Value {
    json!({"turn":3,"message":"Compare endings","state":"working","answer":""})
}

#[test]
fn goal_ordering_idle_terminal_uses_the_continuing_messages_outcome_in_both_orders() {
    for (current, expected) in [(Some(3), 0), (None, 1)] {
        let lab = Lab::empty();
        let (mut client, mut peer) = project_connection(&lab, &["--resume", "t-book"]);
        assert_eq!(read_framed(&mut peer)["op"], "resume");
        let mut history = json!({"reply":"resumed","thread":"t-book","working":false,"turns":[
            {"turn":3,"state":"done","message":"Compare endings","answer":"Both endings."},
            {"turn":4,"state":"failed","origin":"harness","message":"","error":"The report failed."}]});
        if let Some(turn) = current {
            history["current_turn"] = json!(turn);
        }
        write_framed(&mut peer, &history);
        client.wait_for_out("Both endings.");
        drop(client.child.stdin.take());
        assert_eq!(client.ended(), expected, "{history}");
    }
}

#[test]
fn goal_ordering_terminal_resume_catches_up_on_the_report_and_follows_the_continuing_message() {
    let lab = Lab::empty();
    let turn = json!({"turn":4,"message":"","origin":"harness","state":"done","answer":"Draft reviewed."});
    let (client, peer) = resume(&lab, json!([prompt(), turn]));
    check_continuation(client, peer);
}

#[test]
fn goal_ordering_terminal_keeps_both_live_turns_through_the_report_ending() {
    for live in [true, false] {
        let lab = Lab::empty();
        let report = json!({"turn":4,"message":"","origin":"harness","state":"working","answer":""});
        let turns = if live {
            json!([prompt()])
        } else {
            json!([prompt(), report])
        };
        let (client, mut peer) = resume(&lab, turns);
        if live {
            write_framed(
                &mut peer,
                &json!({"event":"message","thread":"t-book","turn":4,"origin":"harness","text":""}),
            );
        }
        write_framed(
            &mut peer,
            &json!({"event":"text","thread":"t-book","turn":4,"text":"Draft reviewed."}),
        );
        write_framed(&mut peer, &json!({"event":"done","thread":"t-book","turn":4}));
        check_continuation(client, peer);
    }
}

#[test]
fn goal_ordering_terminal_stop_during_a_report_targets_the_report_and_waits_for_the_prompt() {
    let lab = Lab::empty();
    let (mut client, mut peer) = resume(&lab, json!([prompt()]));
    write_framed(
        &mut peer,
        &json!({"event":"message","thread":"t-book","turn":4,"origin":"harness","text":""}),
    );
    write_framed(
        &mut peer,
        &json!({"event":"act","thread":"t-book","turn":4,"act":"act-review","kind":"read","title":"Reviewing the draft","state":"working"}),
    );
    client.wait_for_err("Reviewing the draft");
    client.signal(libc::SIGINT);
    assert_eq!(read_framed(&mut peer), json!({"op":"stop","thread":"t-book","turn":4}));
    write_framed(&mut peer, &json!({"reply":"ok"}));
    write_framed(&mut peer, &json!({"event":"stopped","thread":"t-book","turn":4}));
    write_framed(&mut peer, &json!({"event":"stopped","thread":"t-book","turn":3}));
    drop(client.child.stdin.take());
    assert_eq!(client.ended(), 0);
}

#[test]
fn goal_ordering_terminal_retry_uses_the_offered_message_after_a_newer_report() {
    let lab = Lab::empty();
    let (mut client, mut peer) = project_connection(&lab, &["retry", "t-book"]);
    assert_eq!(read_framed(&mut peer)["op"], "resume");
    write_framed(
        &mut peer,
        &json!({"reply":"resumed","thread":"t-book","working":false,"turns":[
        {"turn":3,"message":"Compare endings","state":"failed","error":"Try later","retry":{}},
        {"turn":4,"message":"","state":"done","origin":"harness","answer":"Draft reviewed."}]}),
    );
    let sent = read_framed(&mut peer);
    assert_eq!(sent["op"], "send", "{sent}");
    assert_eq!(sent["retry"]["turn"], 3);
    write_framed(&mut peer, &json!({"reply":"sent","thread":"t-book","turn":5}));
    write_framed(
        &mut peer,
        &json!({"event":"text","thread":"t-book","turn":5,"text":"Both endings."}),
    );
    write_framed(&mut peer, &json!({"event":"done","thread":"t-book","turn":5}));
    assert_eq!(client.ended(), 0);
    assert_eq!(client.out.lock().unwrap().as_str(), "Both endings.\n");
}

#[test]
fn goal_shutdown_terminal_names_each_thread_that_can_confirm_a_paired_stop() {
    for receipt in [false, true] {
        let lab = Lab::empty();
        let mut args = vec!["project", "Book"];
        if receipt {
            args.extend(["--stop-goal", "g-book", "--expect", "1"]);
        } else {
            args.push("--status");
        }
        let (mut client, mut peer) = project_connection(&lab, &args);
        project_list(
            &mut peer,
            json!([{"thread":"t-book","project":"book","conversation":true,"cwd":"/book","mode":"ask-first"}]),
        );
        let query = read_framed(&mut peer);
        let mut goal = json!({"goal":"g-book","revision":2,"turn":1,"source":"Read","text":"Check the draft",
            "state":"stopped","actor":"terminal","change":"stop","changed":2});
        let pending = json!(["t-book", "t-reader"]);
        let reply = if receipt {
            assert_eq!(query["op"], "change-goal");
            json!({"reply":"goal-changed","version":1,"key":query["key"],"project":"book","thread":"t-book",
                "goal":goal,"replayed":false,"pending_stops":pending})
        } else {
            assert_eq!(query["op"], "project-goals");
            goal["pending_stops"] = pending;
            json!({"reply":"project-goals","version":1,"project":"book","thread":"t-book","idle":false,"goals":[goal]})
        };
        write_framed(&mut peer, &reply);
        assert_eq!(client.ended(), 0);
        let shown = client.out.lock().unwrap();
        for thread in ["t-book", "t-reader"] {
            assert!(
                shown.contains(&format!("crowbar-agent tasks {thread}"))
                    && shown.contains("Keep handoffs open")
                    && shown.contains("fleet sync"),
                "{shown}"
            );
        }
    }
}

#[test]
fn goal_ordering_terminal_names_the_report_and_waiting_message_under_one_stop() {
    let lab = Lab::empty();
    let (mut client, mut peer) = project_connection(&lab, &["project", "Book", "--status"]);
    project_list(
        &mut peer,
        json!([{"thread":"t-book","project":"book","conversation":true,"cwd":"/book","mode":"ask-first"}]),
    );
    assert_eq!(read_framed(&mut peer)["op"], "project-goals");
    write_framed(
        &mut peer,
        &json!({"reply":"project-goals","project":"book","thread":"t-book","version":1,"idle":false,
        "goals":[{"goal":"g-book","revision":1,"turn":1,"source":"Read","text":"Check the draft",
            "state":"open","actor":"terminal","change":"add","changed":1,"scope":{
                "turn":4,"waiting_turn":3,"queued":0,"groups":0,"working":0,"starting":0,"waits":0,"reports":0,"background":0}}]}),
    );
    assert_eq!(client.ended(), 0);
    let shown = client.out.lock().unwrap();
    assert!(shown.contains("Stop scope  Turn 4 · Turn 3 waiting"), "{shown}");
}
