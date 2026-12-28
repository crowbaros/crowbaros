use super::asking::{FULL, READS, ask_before, asks, assign, by_person, parent_on, request};
use super::branches::{changes, task_rows};
use super::groups::open_on;
use super::*;

const GRANDPARENT_ARCHIVED: &str = "Restore the archived thread above this one or make this thread independent";

fn card_in(events: &[crowbar_lever::service::Broadcast]) -> Option<Value> {
    let mut events = events.iter().map(|event| &event.message);
    let card = events.find(|event| event["event"] == "request" || event["event"] == "share-request");
    card.cloned()
}

impl Working {
    pub(super) fn sends(&mut self, thread: &str) -> Value {
        person(&mut self.pair, &json!({"op":"send","thread":thread,"text":"Go on"}))
    }

    fn picks(&mut self, thread: &str, mode: &str) -> Value {
        person(&mut self.pair, &json!({"op":"set-mode","thread":thread,"mode":mode}))
    }

    pub(super) fn rows_from(&mut self, thread: &str, name: &str, arguments: Value) -> (Value, Vec<Value>) {
        let session = self.turn_to(thread);
        let call = tool(&self.pair, &session, name, arguments);
        let pair = &mut self.pair;
        let outcome = pair
            .service
            .handle_request_from(TOOL, false, true, Some(pair.peer), &call, &mut pair.log);
        let mut events = outcome.broadcasts;
        let deadline = Instant::now() + LIMIT;
        while card_in(&events).is_none() {
            assert!(Instant::now() < deadline, "{name} asked nothing: {:?}", outcome.reply);
            events.extend(pair.service.on_wake(&mut pair.log).broadcasts);
            std::thread::sleep(Duration::from_millis(1));
        }
        (card_in(&events).unwrap(), task_rows(events))
    }

    fn idle_chain(&mut self, instances: &[&str]) -> Vec<String> {
        let chain = self.chain(instances);
        for level in (1..chain.len()).rev() {
            let child = chain[level].clone();
            self.finishes(&child, 1);
            if level + 1 < chain.len() {
                assert!(self.prompt_in(&child, 2).is_some());
                self.finishes(&child, 2);
            }
            assert_eq!(self.task_of(&child), "done");
        }
        let top = chain[0].clone();
        self.finishes(&top, 1);
        assert!(self.prompt_in(&top, 2).is_some());
        self.finishes(&top, 2);
        chain
    }
}

#[test]
fn whatever_a_delegate_waits_for_shows_on_every_row_above_it_until_it_is_settled() {
    let secret = json!({"label":"Example","reason":"Sign in"});
    let note = json!({"kind":"fact","text":"The tests need a display."});
    for (level, name, arguments) in [
        (2, "delegate", request("next", &[assign("fake")])),
        (2, "request_secret", secret),
        (1, "keep_note", note),
        (2, "read_clipboard", json!({})),
    ] {
        let mut working = parent_on(HarnessKind::OpenCode, FULL);
        let chain = working.chain(&["fake", "fake"]);
        ask_before(&mut working.pair);
        working
            .pair
            .service
            .handle_request(PERSON, false, false, &json!({"op":"instances"}), &mut working.pair.log);
        working.rows_until(|_| true);
        let asking = chain[level].clone();
        let (card, rows) = working.rows_from(&asking, name, arguments);
        for child in 1..=level {
            let told = changes(&rows, &chain[child]);
            assert!(told.last().is_some_and(|row| row.2), "{name} level {child}: {rows:?}");
            let row = working.row_of(&chain[child - 1], &chain[child]);
            assert_eq!(row["waiting"], true, "{name}: {row}");
        }
        let stop = json!({"op":"stop","thread":asking});
        let pair = &mut working.pair;
        let outcome = pair.service.handle_request(PERSON, true, false, &stop, &mut pair.log);
        let mut rows = task_rows(outcome.broadcasts);
        rows.extend(working.rows_until(|_| true));
        let told = changes(&rows, &chain[1]);
        assert!(told.last().is_some_and(|row| !row.2), "{name} {card}: {rows:?}");
    }
}

#[test]
fn an_archived_thread_at_any_distance_above_holds_a_delegate_until_it_is_restored() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let chain = working.idle_chain(&["fake", "fake", "fake"]);
    archive(&mut working, &chain[0], true);
    for (level, thread) in chain.iter().enumerate().skip(1) {
        let says = if level == 1 {
            "Restore the parent thread or make this thread independent"
        } else {
            GRANDPARENT_ARCHIVED
        };
        for reply in [working.sends(thread), working.picks(thread, "ask-first")] {
            let message = reply["message"].as_str().unwrap_or_else(|| panic!("{level} {reply}"));
            assert!(message.starts_with(says), "{level} {reply}");
        }
    }
    archive(&mut working, &chain[0], false);
    for thread in &chain[1..] {
        assert_eq!(working.sends(thread)["reply"], "sent");
    }
}

#[test]
fn a_reader_is_sent_nothing_while_a_thread_at_any_distance_above_it_is_archived() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let (middle, _) = working.child_of(&top, "middle", &assign("fake"));
    let (reader, _) = working.child_of(&middle, "read", &asks("codex", "commands"));
    for (thread, turn) in [(&reader, 1), (&middle, 1), (&middle, 2), (&top, 1), (&top, 2)] {
        assert!(turn == 1 || working.prompt_in(thread, turn).is_some());
        working.finishes(thread, turn);
    }
    for (above, turn) in [(&top, 2), (&middle, 3)] {
        archive(&mut working, above, true);
        assert_eq!(working.sends(&reader)["reply"], "sent");
        open_on(&mut working, &reader, &reader, READS, "gpt");
        assert!(working.prompt_in(&reader, turn).is_none());
        assert_eq!(working.turn_state(&reader, turn), "failed");
        archive(&mut working, above, false);
    }
}

#[test]
fn another_folder_or_an_unknown_mode_at_any_distance_above_refuses_a_message_and_a_mode() {
    for (change, says) in [
        ("cwd='/elsewhere'", "moved to another folder"),
        ("mode='mystery'", "can’t compare this child’s access"),
    ] {
        let mut working = parent_on(HarnessKind::OpenCode, FULL);
        let chain = working.idle_chain(&["fake", "fake", "fake"]);
        let set = format!("UPDATE threads SET {change} WHERE id=?1");
        working.pair.db.execute(&set, [&chain[0]]).unwrap();
        for (level, thread) in chain.iter().enumerate().skip(1) {
            let sent = working.sends(thread);
            let message = sent["message"].as_str().unwrap_or_else(|| panic!("{level} {sent}"));
            assert!(message.contains(says), "{change} {level} {sent}");
            let picked = working.picks(thread, "unrestricted");
            assert_eq!(picked["reply"], "error", "{change} {level} {picked}");
        }
    }
}

#[test]
fn a_delegate_restored_after_a_restart_is_known_with_all_that_is_below_it() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let (middle, _) = working.child_of(&top, "middle", &assign("fake"));
    let (reader, _) = working.child_of(&middle, "read", &asks("opencode", "files-only"));
    for (thread, turn) in [(&reader, 1), (&middle, 1), (&middle, 2), (&top, 1), (&top, 2)] {
        assert!(turn == 1 || working.prompt_in(thread, turn).is_some());
        working.finishes(thread, turn);
    }
    archive(&mut working, &middle, true);
    let mut working = working.restart_with_every_harness(HarnessKind::OpenCode);
    archive(&mut working, &middle, false);
    assert_eq!(working.sends(&reader)["reply"], "sent");
    working.opens(&reader, 2, "opencode/sample-free");
    assert_eq!(working.sends(&top)["reply"], "sent");
    working.opens(&top, 3, MODEL);
    working.pair.harness.take_calls();
    working.reports(&top, &top, "mystery");
    working.rows_until(|_| true);
    assert!(working.told_to_stop(&reader), "{:?}", working.pair.harness.calls());
}

#[test]
fn a_result_wakes_its_parent_though_every_place_is_taken_and_nothing_else_starts() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let (first, _) = working.child_of(&top, "first", &assign("fake"));
    working.finishes(&first, 1);
    working.follows_up(&first, 2);
    let (below, _) = working.child_of(&first, "below", &assign("fake"));
    working.finishes(&first, 2);
    let others: Vec<_> = ["x", "y"]
        .map(|key| working.child_of(&top, key, &assign("fake")).0)
        .into();
    let (idle, _) = working.child_of(&top, "z", &assign("fake"));
    working.finishes(&idle, 1);
    let (last, _) = working.child_of(&top, "again", &assign("fake"));
    working.finishes(&below, 1);
    let report = working.prompt_in(&first, 3).unwrap();
    assert!(report.contains(&format!("Answer 1 of {below}.")), "{report}");
    let query = json!({"op":"delegate-targets","thread":top});
    let capacity = by_person(&mut working.pair, &query)["capacity"].clone();
    assert_eq!(
        (&capacity["active"], &capacity["available"]),
        (&json!(4), &json!(0)),
        "{capacity}"
    );
    refused(
        &working.passes_on(&top, "more", &assign("fake")),
        "A new task needs a free place.",
    );
    let refusal = working.sends(&idle);
    assert_eq!(refusal["code"], "refused", "{refusal}");
    for busy in others.iter().chain([&last]) {
        assert_eq!(working.turn_state(busy, 1), "working");
    }
}

#[test]
fn an_event_makes_no_more_queries_for_a_branch_of_any_size_and_depth() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let project = working.text("SELECT project_id FROM threads WHERE id=?1", &top);
    let set = json!({"op":"set-delegation","expected":{},
        "delegation":{"levels":5,"active":16,"project_limits":{(project):16}}});
    let reply = by_person(&mut working.pair, &set);
    assert_eq!(reply["reply"], "ok", "{reply}");
    let mut read = Vec::new();
    let mut count = |working: &mut Working, thread: &str| {
        working.rows_until(|_| true);
        working.pair.harness.push_event(HarnessEvent::TextChunk {
            thread_id: thread.to_owned(),
            text: "One more word. ".into(),
        });
        let key = crowbar_lever::service::HarnessKey::Thread(thread.to_owned());
        let pair = &mut working.pair;
        let log = &mut pair.log;
        read.push(pair.service.queries_for_test(|service| {
            service.on_harness_readable_for(&key, log);
        }));
    };
    let first = [0, 1, 2].map(|n| working.child_of(&top, &format!("first {n}"), &assign("fake")).0);
    count(&mut working, &first[0]);
    let mut last = first[0].clone();
    for level in 2..=5 {
        last = working.child_of(&last, &format!("level {level}"), &assign("fake")).0;
    }
    working.child_of(&first[1], "beside", &assign("fake"));
    count(&mut working, &last);
    for giver in &first {
        for n in 0..2 {
            working.child_of(giver, &format!("more {n}"), &assign("fake"));
        }
    }
    working.child_of(&first[2], "beside", &assign("fake"));
    count(&mut working, &last);
    let [few, some, many] = read[..] else {
        panic!("{read:?}")
    };
    assert!(some <= few + 2 && many <= few + 2, "{read:?}");
}
