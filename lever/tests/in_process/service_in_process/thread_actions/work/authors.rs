use super::*;

impl Working {
    fn began(&mut self, way: &str, thread: &str, turn: u64, by_person: bool) {
        self.prompt_in(thread, turn);
        assert_eq!(latest_author(&self.pair.db, thread), (turn, by_person), "{way}");
    }

    fn says(&mut self, thread: &str, text: &str, expected: &str) {
        let sent = person(&mut self.pair, &json!({"op":"send","thread":thread,"text":text}));
        assert_eq!(sent["reply"], expected, "{sent}");
    }

    fn fails(&mut self, thread: &str, turn: u64) {
        self.pair.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: thread.to_owned(),
            turn,
            outcome: TurnOutcome::Failed(crowbar_lever::harness::Failure::new("Offline", None)),
        });
        self.pair.service.on_harness_readable(&mut self.pair.log);
        self.settle(thread);
    }

    fn retries(&mut self, thread: &str, turn: u64) {
        let retry = json!({"op":"send","thread":thread,"text":"","retry":{"turn":turn,"repeat":true}});
        let sent = person(&mut self.pair, &retry);
        assert_eq!((&sent["reply"], &sent["turn"]), (&json!("sent"), &json!(turn + 1)));
    }
}

#[test]
fn every_way_a_turn_begins_records_whether_the_person_wrote_its_message() {
    let mut working = Working::new("full-access");
    let (parent, child, target) = (
        working.parent.clone(),
        working.child.clone(),
        working.pair.target.clone(),
    );
    working.pair.harness.set_decline_steer(true);
    assert_eq!(latest_author(&working.pair.db, &parent), (1, true), "a first message");
    assert_eq!(latest_author(&working.pair.db, &child), (1, false), "an assignment");

    working.says(&target, "Then the index", "queued");
    working.end(&target, 1);
    working.began("the person's message that waited", &target, 2, true);
    working.fails(&target, 2);
    working.retries(&target, 2);
    working.began("retry of the person's message", &target, 3, true);

    let sent = working.pair.send("queue");
    assert_eq!(result(&working.pair.response(&sent))["delivered"], "queued");
    working.end(&target, 3);
    working.began("another thread's message that waited", &target, 4, false);
    working.fails(&target, 4);
    working.retries(&target, 4);
    working.began("retry of another thread's message", &target, 5, false);
    working.end(&target, 5);
    assert_eq!(result(&working.pair.response(&sent))["delivered"], "started");
    working.began("another thread's message", &target, 6, false);
    working.end(&target, 6);

    working.end(&child, 1);
    working.end(&parent, 1);
    working.began("results", &parent, 2, false);
    working.says(&child, "Now chapter three", "sent");
    working.began("the person in a child", &child, 2, true);

    let command = json!({"op":"send","thread":parent,"text":"From a command"});
    let (process, pair) = (working.pair.peer, &mut working.pair);
    let sent = pair
        .service
        .handle_request_from(TOOL, true, false, Some(process), &command, &mut pair.log);
    let sent = sent
        .reply
        .unwrap_or_else(|| project_reply(&mut pair.service, &mut pair.log, TOOL));
    assert_eq!(sent["reply"], "queued", "{sent}");
    working.end(&parent, 2);
    working.began("a message from the thread's own command", &parent, 3, false);
    working.pair.harness.register_subagent("helper", Some("main"));
    working.pair.selected(task_helper(&parent, "working"));
    working.end(&parent, 3);
    working.pair.selected(task_helper(&parent, "done"));
    working.pair.selected(HarnessEvent::TextChunk {
        thread_id: parent.clone(),
        text: "Going on".into(),
    });
    assert_eq!(latest_author(&working.pair.db, &parent), (4, false), "the harness");
}
