use super::*;

#[test]
fn a_targeted_message_stays_whole_behind_either_kind_of_busy_parent_and_a_correction_drops_only_its_own() {
    for steering in [true, false] {
        let mut book = Book::configured(
            DEFAULT_STOP_TIMEOUT,
            HarnessCapabilities {
                supports_steering: steering,
                ..full_capabilities()
            },
        );
        let thread = book.idle();
        let [first, second] = book.two_goals(&thread);
        let sent = book.call(json!({"op":"send","thread":thread,"text":"Read the chapter"}));
        assert_eq!(sent["turn"], 2);
        wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
        book.harness.take_calls();
        let ordinary = book.call_as(TERMINAL, &json!({"op":"send","thread":thread,"text":"Keep it short"}));
        assert_eq!(ordinary["reply"], "queued");
        assert_eq!(ordinary["state"] == "steering", steering);
        let steer = book.harness.take_calls().into_iter().find_map(|call| match call {
            RecordedCall::Steer { steer, .. } => Some(steer),
            _ => None,
        });
        assert_eq!(steer.is_some(), steering);
        if let Some(steer) = steer {
            book.harness
                .push_event(HarnessEvent::SteerAnswered { steer, taken: Ok(()) });
            book.svc.on_harness_readable(&mut book.log);
        }
        let old = book.goal_work(&thread, &first, "old", "Print a draft");
        let next = book.goal_work(&thread, &second, "kept", "Read the ending");
        let queued = book.call_as(TERMINAL, &old);
        assert_eq!(queued["reply"], "queued");
        assert_ne!(queued["state"], "steering");
        let accepted = book.call_as(DRAWER, &next);
        assert_eq!(accepted["reply"], "draft-resolved", "{accepted}");
        assert_eq!(accepted["key"], next["draft_key"]);
        book.svc.on_peer_gone(DRAWER);
        assert_eq!(book.call_as(DRAWER, &next), accepted);
        let before = book.call(book.goals(&thread));
        for goal in before["goals"].as_array().unwrap() {
            assert_eq!(goal["scope"]["queued"], 1);
            assert!(goal.get("routes").is_none());
        }
        let correction = book.change(
            &thread,
            3,
            json!({
                "kind":"correct","goal":first["goal"],"expected_revision":1,"text":"Prepare a digital draft"
            }),
        );
        let changed = book
            .svc
            .handle_request(TERMINAL, true, false, &correction, &mut book.log);
        let receipt = changed.reply.unwrap();
        assert_eq!(receipt["goal"]["revision"], 2, "{receipt}");
        let dropped: Vec<_> = changed
            .broadcasts
            .iter()
            .filter(|event| event.message["event"] == "queued" && event.message["state"] == "dropped")
            .map(|event| &event.message["queued"])
            .collect();
        assert_eq!(dropped, [&queued["queued"]]);
        let replay = book
            .svc
            .handle_request(DRAWER, false, false, &correction, &mut book.log);
        assert!(replay.broadcasts.is_empty());
        assert_eq!(replay.reply.unwrap()["replayed"], true);
        assert_eq!(book.call_as(TERMINAL, &old)["reply"], "error");
        assert_eq!(book.call_as(DRAWER, &next), accepted);
        let after = book.call(book.goals(&thread));
        assert!(after["goals"][0].get("scope").is_none());
        assert_eq!(after["goals"][1], before["goals"][1]);
        assert!(!book.harness.take_calls().iter().any(|call| matches!(
            call,
            RecordedCall::SendPrompt { .. } | RecordedCall::Steer { .. } | RecordedCall::CancelSession { .. }
        )));
        finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
        let turn = if steering {
            3
        } else {
            wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
            finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
            4
        };
        wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, turn);
        let prompts: Vec<_> = book
            .harness
            .take_calls()
            .into_iter()
            .filter_map(|call| match call {
                RecordedCall::SendPrompt { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        let mut expected = Vec::new();
        if !steering {
            expected.push("Keep it short");
        }
        expected.push("Read the ending");
        assert_eq!(prompts, expected);
        let status = book.call(book.goals(&thread));
        let route = &status["goals"][1]["routes"][0];
        assert_eq!(route["destination"], json!({"thread":thread,"turn":turn}));
        assert_eq!(route["sent"], true);
        assert_eq!(route["instance"], "fake");
        assert_eq!(status["goals"][1]["scope"]["turn"], turn);
    }
}

#[test]
fn a_correction_shows_what_was_sent_but_never_repeats_it_even_after_a_lost_receipt() {
    let mut book = Book::open();
    let thread = book.idle();
    let [one, other] = book.two_goals(&thread);
    let send = book.goal_work(&thread, &one, "print", "Print the cover");
    let sent = book.call_as(TERMINAL, &send);
    assert_eq!(sent["turn"], 2);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    book.harness.take_calls();
    let correction = book.change(
        &thread,
        3,
        json!({
            "kind":"correct","goal":one["goal"],"expected_revision":1,"text":"Print only the index"
        }),
    );
    let changed = book.call(correction.clone());
    let route = &changed["goal"]["routes"][0];
    assert_eq!(route["revision"], 1);
    assert_eq!(route["destination"], json!({"thread":thread,"turn":2}));
    assert_eq!(route["sent"], true);
    assert_eq!(route["review"], true);
    let key = changed["key"].clone();
    book.svc.on_peer_gone(DRAWER);
    let replay = book.call_as(TERMINAL, &correction);
    assert_eq!(replay["replayed"], true);
    assert_eq!(replay["goal"], changed["goal"]);
    assert_eq!(book.call(send)["reply"], "draft-resolved");
    let mut conflict = correction.clone();
    conflict["change"]["goal"] = other["goal"].clone();
    assert_eq!(book.call(conflict)["reply"], "error");
    let mut stale = correction;
    stale["key"] = json!(format!("{:032x}", 4));
    assert_ne!(key, stale["key"]);
    assert_eq!(book.call(stale)["code"], "refused");
    let page = book.call(book.goals(&thread));
    assert_eq!(page["goals"][1], other);
    assert_eq!(page["goals"][0]["routes"][0], *route);
    assert_eq!(book.rows()[0]["turns"], 2);
    book.assert_no_work();
}

#[test]
fn no_unverified_caller_can_read_or_change_goals_or_choose_a_goal_on_the_public_delegate_request() {
    let mut book = Book::open();
    let thread = book.idle();
    let [first, _] = book.two_goals(&thread);
    let side = book.working_side(&thread);
    let sent = book.call(json!({"op":"send","thread":thread,"text":"Keep checking"}));
    assert_eq!(sent["turn"], 2);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    let page = book.call(book.goals(&thread));
    for id in [&thread, &side] {
        let (auth, session) = mcp_credentials(&book.harness, id);
        for arguments in [
            json!({"action":"list"}),
            json!({"action":"add","key":"make","text":"Save a goal"}),
        ] {
            let call =
                json!({"op":"mcp-call","auth":auth,"session":session,"tool":"project_goal","arguments":arguments});
            let refused = book
                .svc
                .handle_request(7, false, true, &call, &mut book.log)
                .reply
                .unwrap();
            assert_ne!(refused["ok"], true);
            assert!(!refused.to_string().contains("Read the index"));
        }
    }
    let forged = json!({"op":"delegate","thread":thread,"turn":2,"key":"child","goal":{"goal":first["goal"],"expected_revision":1},
        "assignments":[{"instance":"fake","model":"writer","effort":"high","brief":"Read."}]});
    assert_eq!(book.call_as(DRAWER, &forged)["code"], "unsupported");
    assert_eq!(book.call_as(TERMINAL, &forged)["code"], "invalid-request");
    assert_eq!(book.call(book.goals(&thread)), page);
}
