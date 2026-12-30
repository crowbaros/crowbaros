use super::*;

const FIRST: &str = "Atlas lists the ferry at Brook Lane.";
const LATER: &str = "Appendix shows the road to River Street.";
const FULL: &str = "full-access";

impl Beside {
    fn ask_tool(&mut self, name: &str, arguments: Value) -> Value {
        result(&self.pair.response(&self.tool(name, arguments)))
    }

    fn find_fact(&mut self, text: &str) -> Value {
        let project: String = self
            .pair
            .db
            .query_row("SELECT project_id FROM threads WHERE id=?1", [&self.parent], |r| {
                r.get(0)
            })
            .unwrap();
        let saved = self.person(json!({"op":"keep-note","project":project,"draft":{"kind":"fact","text":text}}));
        assert_eq!(saved["reply"], "note-kept", "{saved}");
        let word = text.split_whitespace().next().unwrap();
        let found = self.ask_tool("find_notes", json!({"search":word}));
        assert_eq!(found["notes"][0]["text"], text, "{found}");
        json!({"op":"forget-note","project":project,"note":saved["note"]["note"],"expected_revision":1})
    }

    fn forget_fact(&mut self, request: Value) {
        let reply = self.person(request);
        assert_eq!(reply["reply"], "note-forgotten", "{reply}");
    }

    fn parent_history(&mut self, turn: u64) -> Value {
        self.ask_tool(
            "read_thread",
            json!({"thread_id":self.parent,"turn":turn,"view":"activity"}),
        )
    }

    fn parent_takes_steer(&mut self, call: &Value) -> Value {
        assert!(self.pair.begin(call).is_none());
        let RecordedCall::Steer { steer, text, .. } = self.pair.wait_for(|c| matches!(c, RecordedCall::Steer { .. }))
        else {
            unreachable!()
        };
        assert_eq!(text, self.attributed(FIRST));
        self.pair
            .harness
            .push_event(HarnessEvent::SteerAnswered { steer, taken: Ok(()) });
        let effects = self.pair.service.on_harness_readable(&mut self.pair.log);
        let reply = effects
            .replies
            .into_iter()
            .find(|r| r.peer_id == TOOL)
            .map_or_else(|| self.pair.next(), |r| r.message);
        result(&reply)
    }
}

fn check_delivery(delivery: &str) {
    let mut beside = Beside::new(FULL);
    let parent = beside.parent.clone();
    let forget = beside.find_fact(FIRST);
    let mut call = beside.say(FIRST);
    beside.pair.harness.take_calls();
    if delivery != "started" {
        beside.run_parent(2);
    }
    if delivery == "queued" {
        call["arguments"]["delivery"] = json!("queue");
    }
    let sent = if delivery == "steered" {
        beside.parent_takes_steer(&call)
    } else {
        result(&beside.pair.response(&call))
    };
    assert_eq!(sent["delivered"], delivery, "{sent}");
    let turn = if delivery == "queued" {
        let again = result(&beside.pair.response(&call));
        assert_eq!(again["queued_id"], sent["queued_id"]);
        let later = beside.find_fact(LATER);
        beside.forget_fact(later);
        beside.end(&parent, 2);
        3
    } else {
        2
    };
    if delivery != "steered" {
        assert_eq!(beside.sent_prompts(&parent, 1), [beside.attributed(FIRST)]);
    }
    beside.end(&parent, turn);
    let current = beside.parent_history(turn);
    assert!(current.to_string().contains(FIRST), "{current}");
    beside.forget_fact(forget);
    let again = result(&beside.pair.response(&call));
    assert_eq!(again["delivered"], "already", "{again}");
    assert_eq!(again["turn"], turn);
    assert!(!again.to_string().contains(FIRST));
    let hidden = beside.parent_history(turn);
    assert!(!hidden.to_string().contains(FIRST), "{hidden}");
    assert!(hidden["turns"][0]["note"].is_string(), "{hidden}");
    if delivery == "steered" {
        assert_eq!(hidden["turns"][0]["message"], "Keep writing");
    }
    let original = beside.person(json!({"op":"resume","thread":parent}));
    assert!(original.to_string().contains(FIRST));
    assert_eq!(beside.turns(&parent), turn as i64);
    assert!(
        !beside
            .pair
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::Steer { .. } | RecordedCall::SendPrompt { .. }))
    );
}

#[test]
fn goal_handoff_side_an_immediate_message_keeps_its_notes_and_receipt() {
    check_delivery("started");
}

#[test]
fn goal_handoff_side_a_queued_message_keeps_only_the_notes_at_acceptance() {
    check_delivery("queued");
}

#[test]
fn goal_handoff_side_a_steer_keeps_its_notes_and_the_persons_own_message() {
    check_delivery("steered");
}

#[test]
fn goal_handoff_side_forgetting_a_note_before_the_queue_drains_prevents_delivery() {
    let mut beside = Beside::new(FULL);
    let parent = beside.parent.clone();
    beside.run_parent(2);
    let forget = beside.find_fact(FIRST);
    let mut call = beside.say(FIRST);
    call["arguments"]["delivery"] = json!("queue");
    let queued = result(&beside.pair.response(&call));
    assert_eq!(queued["delivered"], "queued");
    beside.forget_fact(forget);
    let already = result(&beside.pair.response(&call));
    assert_eq!(already["queued_id"], queued["queued_id"]);
    assert!(!already.to_string().contains(FIRST));
    beside.end(&parent, 2);
    beside.queue_settles();
    beside.wake();
    assert_eq!(beside.queue_states(), ["dropped"]);
    assert_eq!(beside.turns(&parent), 2);
    assert!(beside.prompts(&parent).is_empty());
    let refused = beside.pair.response(&call);
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(!refused.to_string().contains(FIRST));
}

#[test]
fn goal_handoff_side_a_listed_plan_carries_its_notes_to_a_new_wait_only_after_the_read() {
    let mut beside = Beside::new(FULL);
    let side = beside.pair.caller.clone();
    let forget = beside.find_fact(FIRST);
    let plan = |note: &str| json!({"on":"time","in_minutes":120,"note":note});
    let original = beside.ask_tool("set_wait", plan(FIRST));
    assert_eq!(original["note"], FIRST, "{original}");
    beside.end(&side, 1);
    beside.run_side(2, FULL);
    let plain = beside.ask_tool("set_wait", plan("Review the cover."));
    let listed = beside.ask_tool("list_waits", json!({}));
    let text = listed["waits"][0]["note"].as_str().unwrap();
    assert_eq!(text, FIRST);
    let copy = beside.ask_tool("set_wait", plan(text));
    assert_ne!(copy["wait"], original["wait"]);
    beside.forget_fact(forget);
    let current = beside.ask_tool("list_waits", json!({}));
    assert!(!current.to_string().contains(FIRST), "{current}");
    assert_eq!(current["waits"][1]["note"], plain["note"], "{current}");
    let saved: i64 = beside
        .pair
        .db
        .query_row(
            "SELECT count(*) FROM waits WHERE thread_id=?1 AND json_extract(spec,'$.note')=?2",
            rusqlite::params![side, FIRST],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(saved, 0);
}
