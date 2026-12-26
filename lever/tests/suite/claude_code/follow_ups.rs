//! Messages the person sends while Claude Code waits on a command or a
//! subagent. The stub answers as Claude Code 2.1.356 does.

use super::*;
use crate::common::send;

struct Working {
    lever: RunningLever,
    person: UnixStream,
    thread: String,
    turn: u64,
    dir: TempDir,
}

fn command(dir: &Path, extra: Value) -> Value {
    let mut step = json!({"step":"command","id":"check","until":dir.join("ended"),"output":"one\ntwo\n"});
    for (key, value) in extra.as_object().unwrap() {
        step[key] = value.clone();
    }
    step
}

fn start(dir: &Path) -> RunningLever {
    let settings = dir.join("lever-settings.json").to_str().unwrap().to_owned();
    RunningLever::start_raw(dir, my_uid(), my_uid(), &["--settings".into(), settings], &[])
}

fn working(dir: TempDir, steps: Value) -> Working {
    let script = common::write_script(
        &dir.0,
        &json!({"slow_mode":"bypassPermissions","rules":[
            {"contains":"start","steps":steps},
            {"contains":"long","steps":[{"step":"text","text":"Busy."},{"step":"sleep_ms","ms":30000}]},
            {"contains":"","steps":[{"step":"text","text":"Next turn."}]}
        ]}),
    );
    let config = dir.0.join("claude-cfg");
    write_stub_account(&config, "person@example.org");
    write_claude_settings(
        &dir.0,
        json!([claude_instance_json(
            "claude-code",
            "Claude Code",
            &script,
            Some(&dir.0.join("log")),
            Some(&config)
        )]),
    );
    let lever = start(&dir.0);
    let mut person = handshake(&lever.person);
    wait_for_instance_state(&mut person, "claude-code", "signed-in");
    let (thread, turn) = send_to(&mut person, None, Some("claude-code"), "start", &dir.0);
    read_until(&mut person, |f| {
        f["event"] == "text" || f["event"] == "act" && f["state"] == "working"
    });
    Working {
        lever,
        person,
        thread,
        turn,
        dir,
    }
}

impl Working {
    fn log(&self, event: &str) -> Vec<Value> {
        let mut entries = live_log_entries(&self.dir.0.join("log"));
        entries.retain(|entry| entry["event"] == event);
        entries
    }

    fn end_command(&self) {
        std::fs::write(self.dir.0.join("ended"), "").unwrap();
    }

    fn save(&mut self, text: &str) -> Value {
        let saved = call(&mut self.person, json!({"op":"send","thread":self.thread,"text":text}));
        assert_eq!(saved["reply"], "queued", "{saved}");
        assert_eq!(saved["state"], "confirming", "{saved}");
        saved["queued"].clone()
    }

    fn record(&mut self) -> Value {
        resume(&mut self.person, &self.thread)
    }

    fn act(&mut self) -> Value {
        self.record()["turns"][0]["acts"][0].clone()
    }
}

#[test]
fn claude_reads_a_message_while_a_command_runs_on_and_hears_its_result_later() {
    for registers_ms in [0, 400] {
        let dir = TempDir::new();
        let steps = json!([
            command(&dir.0, json!({"registers_ms":registers_ms,"steps":[{"step":"text","text":"It passed."}]})),
            {"step":"text","text":"Still waiting."}
        ]);
        let mut work = working(dir, steps);
        let (thread, turn) = (work.thread.clone(), work.turn);
        steer(&mut work.person, &thread, "How is it going?");
        let events = turn_events(&mut work.person, &thread, turn);
        assert_eq!(text_of(&events), "Read: How is it going? Still waiting.", "{events:?}");
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
        assert!(!work.dir.0.join("ended").exists(), "the command still runs");
        let act = work.act();
        assert_eq!(act["state"], "background", "{act}");
        assert!(
            act["detail"].as_str().unwrap().starts_with("Moved to the background"),
            "{act}"
        );
        assert_eq!(work.record()["working"], true, "the command runs on");

        work.end_command();
        let own = read_until(&mut work.person, |f| {
            f["event"] == "message" && f["origin"] == "harness"
        });
        let own = own["turn"].as_u64().unwrap();
        assert_eq!(text_of(&turn_events(&mut work.person, &thread, own)), "It passed.");
        let act = work.act();
        assert_eq!((&act["state"], &act["detail"]), (&json!("done"), &json!("one\ntwo")));
        assert_eq!(work.log("background_tasks").len(), 1);
        assert_eq!(work.log("interrupt"), [] as [Value; 0]);
    }
}

#[test]
fn claude_shows_a_moved_command_that_fails_with_why() {
    let dir = TempDir::new();
    let steps = json!([
        command(&dir.0, json!({"fails":true,"steps":[{"step":"text","text":"It failed."}]})),
        {"step":"text","text":"Waiting."}
    ]);
    let mut work = working(dir, steps);
    let thread = work.thread.clone();
    steer(&mut work.person, &thread, "Any news?");
    work.end_command();
    read_until(&mut work.person, |f| f["event"] == "text" && f["text"] == "It failed.");
    let act = work.act();
    assert_eq!(act["state"], "failed", "{act}");
    assert_eq!(
        act["detail"],
        "one\ntwo\nBackground command \"Run the tests\" failed with exit code 3"
    );
}

#[test]
fn a_message_shows_and_is_answered_while_claude_waits_on_what_it_cannot_move() {
    let dir = TempDir::new();
    let steps = json!([command(&dir.0, json!({"movable":false})), {"step":"text","text":"Done."}]);
    let mut work = working(dir, steps);
    let (thread, turn) = (work.thread.clone(), work.turn);
    let first = work.save("First?");
    let second = work.save("Second?");

    let mut again = handshake(&work.lever.person);
    let record = resume(&mut again, &thread);
    let waiting = record["turns"][0]["queued"].as_array().unwrap();
    assert_eq!(
        waiting.iter().map(|q| (&q["queued"], &q["state"])).collect::<Vec<_>>(),
        [(&first, &json!("confirming")), (&second, &json!("confirming"))],
        "{record}"
    );
    assert!(record["turns"][0].get("steered").is_none(), "{record}");
    let (other, other_turn) = send_to(&mut again, None, Some("claude-code"), "elsewhere", &work.dir.0);
    assert_eq!(text_of(&turn_events(&mut again, &other, other_turn)), "Next turn.");

    work.end_command();
    let events = turn_events(&mut work.person, &thread, turn);
    let taken: Vec<_> = events.iter().filter(|e| e["event"] == "steered").collect();
    assert_eq!(
        taken.iter().map(|e| &e["queued"]).collect::<Vec<_>>(),
        [&first, &second],
        "each is taken once, in the order sent: {events:?}"
    );
    assert_eq!(text_of(&events), "Read: First? Read: Second? Done.");
    let record = work.record();
    assert_eq!(record["turns"].as_array().unwrap().len(), 1, "{record}");
    assert!(record["turns"][0].get("queued").is_none(), "{record}");
    assert_eq!(record["turns"][0]["steered"].as_array().unwrap().len(), 2, "{record}");
}

#[test]
fn stop_drops_a_message_claude_has_yet_to_read_and_the_thread_goes_on() {
    let dir = TempDir::new();
    let steps = json!([command(&dir.0, json!({"movable":false}))]);
    let mut work = working(dir, steps);
    let (thread, turn) = (work.thread.clone(), work.turn);
    let waits = work.save("Too late?");
    assert_eq!(
        call(&mut work.person, json!({"op":"stop","thread":thread}))["reply"],
        "ok"
    );
    let events = turn_events(&mut work.person, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "stopped", "{events:?}");
    let queued = work.record()["turns"][0]["queued"][0].clone();
    assert_eq!((&queued["queued"], &queued["state"]), (&waits, &json!("dropped")));
    let (_, next) = send(&mut work.person, Some(&thread), "And now?");
    assert_eq!(text_of(&turn_events(&mut work.person, &thread, next)), "Next turn.");
    assert_eq!(work.log("steer_queued").len(), 1);
}

#[test]
fn stop_ends_the_command_lever_moved() {
    let dir = TempDir::new();
    let steps = json!([
        command(&dir.0, json!({"steps":[{"step":"text","text":"Never."}]})),
        {"step":"text","text":"Thinking."},
        {"step":"sleep_ms","ms":30000}
    ]);
    let mut work = working(dir, steps);
    let (thread, turn) = (work.thread.clone(), work.turn);
    steer(&mut work.person, &thread, "How long?");
    read_until(&mut work.person, |f| f["event"] == "text" && f["text"] == "Thinking.");
    assert_eq!(
        call(&mut work.person, json!({"op":"stop","thread":thread}))["reply"],
        "ok"
    );
    let events = turn_events(&mut work.person, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "stopped", "{events:?}");
    common::wait_until("the moved command to end", || work.act()["state"] == "stopped");
    assert_eq!(work.act()["detail"], "one\ntwo\nStopped.");
    assert_eq!(work.record()["turns"].as_array().unwrap().len(), 1);
}

#[test]
fn stop_and_stop_all_end_a_moved_command_after_its_turn() {
    for all in [false, true] {
        let dir = TempDir::new();
        let steps = json!([
            command(&dir.0, json!({"steps":[{"step":"text","text":"Never."}]})),
            {"step":"text","text":"Still running."}
        ]);
        let mut work = working(dir, steps);
        let (thread, turn) = (work.thread.clone(), work.turn);
        steer(&mut work.person, &thread, "How is it going?");
        let events = turn_events(&mut work.person, &thread, turn);
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
        if all {
            let stopped = call(&mut work.person, json!({"op":"stop-all"}));
            assert_eq!(stopped["stopped"], json!([thread]), "{stopped}");
        } else {
            let stopped = call(&mut work.person, json!({"op":"stop","thread":thread}));
            assert_eq!(stopped["reply"], "ok", "{stopped}");
        }
        common::wait_until("the moved command to end", || work.act()["state"] == "stopped");
        assert_eq!(work.act()["detail"], "one\ntwo\nStopped.");
        let record = work.record();
        assert_eq!(record["working"], false, "{record}");
        assert_eq!(record["turns"].as_array().unwrap().len(), 1, "{record}");
        assert_eq!(work.log("stop_task").len(), 1);
        let (_, next) = send(&mut work.person, Some(&thread), "And now?");
        assert_eq!(text_of(&turn_events(&mut work.person, &thread, next)), "Next turn.");
    }
}

fn with_a_moved_command() -> Working {
    let dir = TempDir::new();
    let steps = json!([command(&dir.0, json!({})), {"step":"text","text":"Still running."}]);
    let mut work = working(dir, steps);
    let (thread, turn) = (work.thread.clone(), work.turn);
    steer(&mut work.person, &thread, "How is it going?");
    let events = turn_events(&mut work.person, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    work
}

#[test]
fn stop_ends_a_moved_command_once_while_the_next_turn_is_still_being_set_up() {
    let mut work = with_a_moved_command();
    let thread = work.thread.clone();
    let next = json!({"op":"send","thread":thread,"mode":"full-access","text":"And now?"});
    assert_eq!(call(&mut work.person, next)["turn"], 2);
    for _ in 0..2 {
        let stopped = call(&mut work.person, json!({"op":"stop","thread":thread}));
        assert_eq!(stopped["reply"], "ok", "{stopped}");
    }
    common::wait_until("the moved command to end", || work.act()["state"] == "stopped");
    assert_eq!(work.act()["detail"], "one\ntwo\nStopped.");
    assert_eq!(work.log("stop_task").len(), 1);
    let record = work.record();
    assert_eq!(record["turns"][1]["state"], "stopped", "{record}");
    assert_eq!(record["working"], false, "{record}");
}

#[test]
fn stop_of_an_earlier_turn_ends_its_moved_command_and_leaves_the_working_turn() {
    let mut work = with_a_moved_command();
    let thread = work.thread.clone();
    let (_, next) = send(&mut work.person, Some(&thread), "Something long");
    read_until(&mut work.person, |f| f["event"] == "text" && f["text"] == "Busy.");
    let stop = json!({"op":"stop","thread":thread,"turn":work.turn});
    assert_eq!(call(&mut work.person, stop)["reply"], "ok");
    common::wait_until("the moved command to end", || work.act()["state"] == "stopped");
    assert_eq!(work.act()["detail"], "one\ntwo\nStopped.");
    assert_eq!(work.log("stop_task").len(), 1);
    assert_eq!(work.log("interrupt"), [] as [Value; 0]);
    let record = work.record();
    assert_eq!(record["turns"][1]["turn"], next, "{record}");
    assert_eq!(record["turns"][1]["state"], "working", "{record}");
}

#[test]
fn a_moved_command_outlives_a_settings_change_and_holds_back_delete_until_it_is_stopped() {
    let mut work = with_a_moved_command();
    let thread = work.thread.clone();
    let mut instance = call(&mut work.person, json!({"op":"instances"}))["instances"][0].clone();
    instance["env"] = json!({"DEMO_CHANGE":"1"});
    let saved = call(&mut work.person, json!({"op":"update-instance","instance":instance}));
    assert_eq!(saved["reply"], "instance", "{saved}");
    let (_, next) = send(&mut work.person, Some(&thread), "And now?");
    assert_eq!(text_of(&turn_events(&mut work.person, &thread, next)), "Next turn.");
    assert_eq!(work.act()["state"], "background");
    let delete = json!({"op":"delete","thread":thread});
    assert_eq!(call(&mut work.person, delete.clone())["code"], "working");
    assert_eq!(
        call(&mut work.person, json!({"op":"stop","thread":thread}))["reply"],
        "ok"
    );
    common::wait_until("the moved command to end", || work.act()["state"] == "stopped");
    assert_eq!(call(&mut work.person, delete)["reply"], "deleted");
}

#[test]
fn a_message_is_never_sent_twice_when_lever_restarts_before_claude_reads_it() {
    let dir = TempDir::new();
    let steps = json!([command(&dir.0, json!({"movable":false}))]);
    let mut work = working(dir, steps);
    let waits = work.save("Did you get this?");
    work.lever.kill_and_wait();
    work.lever = start(&work.dir.0);
    work.person = handshake(&work.lever.person);
    let queued = work.record()["turns"][0]["queued"][0].clone();
    assert_eq!((&queued["queued"], &queued["state"]), (&waits, &json!("uncertain")));
    let thread = work.thread.clone();
    let (_, next) = send(&mut work.person, Some(&thread), "Carry on");
    assert_eq!(text_of(&turn_events(&mut work.person, &thread, next)), "Next turn.");
    let record = work.record();
    assert_eq!(record["turns"].as_array().unwrap().len(), 2, "{record}");
}

#[test]
fn a_message_claude_never_read_waits_for_a_later_turn_when_claude_exits() {
    let dir = TempDir::new();
    let steps = json!([{"step":"text","text":"Working."},{"step":"sleep_ms","ms":1000},{"step":"exit_mid_turn"}]);
    let mut work = working(dir, steps);
    let waits = work.save("Are you there?");
    let (thread, turn) = (work.thread.clone(), work.turn);
    let events = turn_events(&mut work.person, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "interrupted", "{events:?}");
    let queued = work.record()["turns"][0]["queued"][0].clone();
    assert_eq!((&queued["queued"], &queued["state"]), (&waits, &json!("queued")));
}

#[test]
fn a_new_message_is_read_while_claudes_own_turn_waits_on_a_command() {
    let dir = TempDir::new();
    let own = json!([command(&dir.0, json!({})), {"step":"text","text":"Looking."}]);
    let steps = json!([
        {"step":"background","task_id":"build","after_ms":50,"steps":own},
        {"step":"text","text":"Waiting."}
    ]);
    let mut work = working(dir, steps);
    read_until(&mut work.person, |f| f["event"] == "act" && f["state"] == "working");
    let thread = work.thread.clone();
    let (_, turn) = send(&mut work.person, Some(&thread), "Are you done?");
    let events = turn_events(&mut work.person, &thread, turn);
    assert!(text_of(&events).contains("Read: Are you done?"), "{events:?}");
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert!(!work.dir.0.join("ended").exists(), "the command still runs");
    assert_eq!(work.log("background_tasks").len(), 1);
}

#[test]
fn stop_beside_a_command_of_the_working_turn_leaves_the_answer_running() {
    let dir = TempDir::new();
    let steps = json!([command(&dir.0, json!({})), {"step":"text","text":"Busy."}, {"step":"sleep_ms","ms":30000}]);
    let mut work = working(dir, steps);
    let thread = work.thread.clone();
    steer(&mut work.person, &thread, "How is it going?");
    read_until(&mut work.person, |frame| {
        frame["event"] == "text" && frame["text"] == "Busy."
    });
    assert_eq!(work.act()["state"], "background");
    let stop = json!({"op":"stop-command","thread":thread,"act":work.act()["act"]});
    assert_eq!(call(&mut work.person, stop)["reply"], "ok");
    common::wait_within(Duration::from_secs(7), "the command to end", || {
        work.act()["state"] == "stopped"
    });
    assert_eq!(work.log("interrupt"), [] as [Value; 0]);
    assert_eq!(work.log("stop_task").len(), 1);
    assert_eq!(work.record()["turns"][0]["state"], "working");
}
