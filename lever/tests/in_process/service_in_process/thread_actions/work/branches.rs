use super::after_start::{evidence, recheck};
use super::asking::{FULL, READS, ask_before, asks, assign, by_person, parent_on, receipt, request};
use super::groups::open_on;
use super::*;

const TO_THE_PARENT: &str = "Your answer now goes to the parent that gave you this task";
const STAYS_OPEN: &str = "The task your parent gave you stays open until the rest has come back.";
const LAST: &str = "Lever Settings allow 3 levels of delegates and this thread is at the last one.";
const ONLY_READS: &str = "This read-only session can’t give work to other threads.";

impl Working {
    pub(super) fn passes_on(&mut self, giver: &str, key: &str, assignment: &Value) -> Value {
        self.calls_tool(giver, "delegate", request(key, std::slice::from_ref(assignment)))
    }

    pub(super) fn child_of(&mut self, giver: &str, key: &str, assignment: &Value) -> (String, String) {
        let reply = self.passes_on(giver, key, assignment);
        let given = receipt(&reply);
        let child = given["tasks"][0]["child"].as_str().unwrap_or_else(|| panic!("{given}"));
        let brief = self.opens(child, 1, assignment["model"].as_str().unwrap());
        (child.to_owned(), brief)
    }

    pub(super) fn opens(&mut self, child: &str, turn: u64, model: &str) -> String {
        let mode = self.text("SELECT mode FROM threads WHERE id=?1", child);
        open_on(self, child, child, &mode, model);
        if model == "gpt" && !mode.starts_with("read-only") {
            self.pair.selected(HarnessEvent::AccessChanged {
                source: None,
                thread_id: child.into(),
                session_id: Some(child.into()),
                mode: mode.clone(),
                configured: mode,
            });
        }
        self.prompt_in(child, turn).expect("a prompt")
    }

    pub(super) fn chain(&mut self, instances: &[&str]) -> Vec<String> {
        let mut chain = vec![self.parent.clone()];
        for (level, instance) in instances.iter().enumerate() {
            let giver = chain[level].clone();
            chain.push(self.child_of(&giver, "chain", &assign(instance)).0);
        }
        chain
    }

    pub(super) fn rows_until(&mut self, mut done: impl FnMut(&Self) -> bool) -> Vec<Value> {
        let deadline = Instant::now() + LIMIT;
        let mut rows = Vec::new();
        let mut last = false;
        loop {
            let read = self.pair.service.on_harness_readable(&mut self.pair.log).broadcasts;
            let woken = self.pair.service.on_wake(&mut self.pair.log).broadcasts;
            rows.extend(task_rows(read.into_iter().chain(woken)));
            if last {
                return rows;
            }
            last = done(self);
            assert!(last || Instant::now() < deadline, "{:?}", self.pair.harness.calls());
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub(super) fn finishes(&mut self, thread: &str, turn: u64) -> Vec<Value> {
        self.pair.harness.push_events([
            HarnessEvent::TextChunk {
                thread_id: thread.into(),
                text: format!("Answer {turn} of {thread}."),
            },
            HarnessEvent::PromptFinished {
                thread_id: thread.into(),
                turn,
                outcome: TurnOutcome::Done,
            },
        ]);
        self.rows_until(|working| working.turn_state(thread, turn) != "working")
    }

    pub(super) fn turn_state(&self, thread: &str, turn: u64) -> String {
        let state = format!("SELECT state FROM turns WHERE thread_id=?1 AND turn_number={turn}");
        self.text(&state, thread)
    }

    pub(super) fn task_of(&self, child: &str) -> String {
        self.text(
            "SELECT state FROM tasks WHERE child_thread=?1 ORDER BY child_turn DESC LIMIT 1",
            child,
        )
    }

    pub(super) fn row_of(&mut self, parent: &str, child: &str) -> Value {
        let tasks = person(&mut self.pair, &json!({"op":"tasks","thread":parent}));
        let rows = tasks["tasks"].as_array().unwrap_or_else(|| panic!("{tasks}"));
        let row = rows.iter().find(|row| row["child"]["thread"] == child);
        row.unwrap_or_else(|| panic!("{tasks}")).clone()
    }

    pub(super) fn limits(&mut self, levels: u8, active: u8) {
        let snapshot = by_person(&mut self.pair, &json!({"op":"instances"}));
        let now = snapshot["delegation"].as_object().cloned().unwrap_or_default();
        let set = json!({"op":"set-delegation","expected":now,"delegation":{"levels":levels,"active":active}});
        let reply = by_person(&mut self.pair, &set);
        assert_eq!(reply["reply"], "ok", "{reply}");
    }

    pub(super) fn stops(&mut self, thread: &str, turn: u64) {
        self.pair.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: thread.into(),
            turn,
            outcome: TurnOutcome::Stopped,
        });
        self.rows_until(|working| working.turn_state(thread, turn) != "working");
    }

    pub(super) fn told_to_stop(&self, session: &str) -> bool {
        let calls = self.pair.harness.calls();
        calls
            .iter()
            .any(|call| matches!(call, RecordedCall::CancelSession { session_id } if session_id == session))
    }

    pub(super) fn tool_names(&mut self, thread: &str) -> Vec<String> {
        self.turn_to(thread);
        let pair = &mut self.pair;
        let list = json!({"op":"mcp-list-tools","auth":pair.auth});
        let listed = pair
            .service
            .handle_request_from(TOOL, false, true, Some(pair.peer), &list, &mut pair.log)
            .reply
            .unwrap();
        let tools = listed["tools"].as_array().unwrap();
        tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect()
    }
}

pub(super) fn task_rows(events: impl IntoIterator<Item = crowbar_lever::service::Broadcast>) -> Vec<Value> {
    let events = events.into_iter().map(|event| event.message);
    events
        .filter(|event| event["event"] == "task")
        .map(|event| event["task"].clone())
        .collect()
}

pub(super) fn changes(rows: &[Value], child: &str) -> Vec<(u64, Value, bool)> {
    let mut seen: Vec<(u64, Value, bool)> = Vec::new();
    for row in rows.iter().filter(|row| row["child"]["thread"] == child) {
        let next = (
            row["child"]["turn"].as_u64().unwrap(),
            row["delegates"].clone(),
            row["waiting"] == true,
        );
        if seen.last() != Some(&next) {
            seen.push(next);
        }
    }
    seen
}

#[test]
fn results_come_up_through_every_level_and_each_row_above_follows() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let chain = working.chain(&["fake", "codex"]);
    let [top, middle, bottom] = [0, 1, 2].map(|level| chain[level].as_str());
    assert_eq!(working.row_of(top, middle)["delegates"], json!({"working":1}));

    let rows = working.finishes(middle, 1);
    let waits = json!({"working":1,"awaited":true});
    assert_eq!(changes(&rows, middle).last().unwrap(), &(1, waits, false), "{rows:?}");
    assert_eq!(working.task_of(middle), "working");

    let mut rows = working.finishes(bottom, 1);
    let report = working.prompt_in(middle, 2).unwrap();
    assert!(report.starts_with("Results for turn 1."), "{report}");
    assert!(
        report.contains(&format!("Answer 1 of {bottom}.")) && report.contains(TO_THE_PARENT),
        "{report}"
    );
    rows.extend(working.rows_until(|_| true));
    let row = working.row_of(top, middle);
    assert_eq!((&row["child"]["turn"], &row["state"]), (&json!(2), &json!("working")));
    assert_eq!(row["delegates"], Value::Null, "{row}");

    working.finishes(middle, 2);
    assert_eq!(working.task_of(middle), "done");
    working.finishes(top, 1);
    let report = working.prompt_in(top, 2).unwrap();
    assert!(report.contains(&format!("Answer 2 of {middle}.")), "{report}");
    assert!(
        !report.contains(&format!("Answer 1 of {middle}.")) && !report.contains(TO_THE_PARENT),
        "{report}"
    );
}

#[test]
fn a_busy_delegate_far_below_sends_each_change_of_a_row_above_once() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let chain = working.chain(&["fake", "fake", "fake"]);
    let [middle, bottom] = [1, 3].map(|level| chain[level].clone());
    working.rows_until(|_| true);
    let mut rows = Vec::new();
    for step in 0..5 {
        working.pair.harness.push_event(HarnessEvent::ThoughtChunk {
            thread_id: bottom.clone(),
            harness_thought_id: Some(format!("thought-{step}")),
            text: format!("Reading page {step} of the book, one line at a time.\n"),
        });
        rows.extend(working.rows_until(|_| true));
    }
    assert!(changes(&rows, &middle).is_empty(), "{rows:?}");
    assert!(rows.iter().any(|row| row["child"]["thread"] == bottom.as_str()));

    let rows = working.finishes(&bottom, 1);
    let of_middle: Vec<_> = rows
        .iter()
        .filter(|row| row["child"]["thread"] == middle.as_str())
        .collect();
    assert_eq!(of_middle.len(), 1, "{of_middle:?}");
    assert_eq!(of_middle[0]["delegates"], json!({"working":1}));

    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let mut chain = vec![working.parent.clone()];
    for level in 0..3 {
        let giver = chain[level].clone();
        chain.push(working.child_of(&giver, "read", &asks("codex", "commands")).0);
    }
    working.rows_until(|_| true);
    let rows = working.finishes(&chain[2], 1);
    let waits = json!({"working":1,"awaited":true});
    assert_eq!(changes(&rows, &chain[2]), [(1, waits, false)]);
    assert!(changes(&rows, &chain[1]).is_empty(), "{rows:?}");
}

#[test]
fn a_question_at_the_bottom_shows_on_every_row_above_until_it_is_answered() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let chain = working.chain(&["fake", "fake", "fake"]);
    let bottom = chain[3].clone();
    working.rows_until(|_| true);
    working.pair.harness.push_event(HarnessEvent::PermissionRequested {
        thread_id: bottom.clone(),
        harness_subagent_id: None,
        subagent_title: None,
        handle: 42,
        harness_call_id: "call".into(),
        kind: Some("command".into()),
        title: "Run tests".into(),
        detail: None,
        path: None,
        answers: vec![("once".into(), "Allow once".into())],
        questions: Vec::new(),
    });
    let asked = working.rows_until(|_| true);
    for thread in &chain[1..] {
        assert!(changes(&asked, thread).last().is_some_and(|row| row.2), "{asked:?}");
    }
    let request = working.text("SELECT id FROM requests WHERE thread_id=?1", &bottom);
    let answer = json!({"op":"answer","thread":bottom,"request":request,"answer":"once"});
    let outcome = working
        .pair
        .service
        .handle_request(PERSON, true, false, &answer, &mut working.pair.log);
    assert_eq!(outcome.reply.unwrap()["reply"], "ok");
    let mut answered = task_rows(outcome.broadcasts);
    answered.extend(working.rows_until(|_| true));
    for thread in &chain[1..] {
        assert!(
            changes(&answered, thread).last().is_some_and(|row| !row.2),
            "{answered:?}"
        );
    }
}

#[test]
fn a_card_in_a_delegate_is_answered_there_and_starts_the_next_level() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let middle = working.chain(&["fake"])[1].clone();
    ask_before(&mut working.pair);
    let session = working.turn_to(&middle);
    let call = tool(&working.pair, &session, "delegate", request("next", &[assign("codex")]));
    let card = asked(&mut working.pair, &call);
    assert_eq!(card["thread"], middle.as_str(), "{card}");
    let top = working.parent.clone();
    assert_eq!(working.row_of(&top, &middle)["waiting"], true);
    assert_eq!(working.pair.answer(&card, "once")["reply"], "ok");
    let given = receipt(&working.pair.next());
    assert_eq!(given["tasks"][0]["access"], "parent", "{given}");
    assert_eq!(working.row_of(&top, &middle)["waiting"], Value::Null);
}

#[test]
fn a_whole_branch_shares_its_places_and_says_which_limit_is_reached() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let given = receipt(&working.calls_tool(&top, "delegate", request("three", &[1, 2, 3].map(|_| assign("fake")))));
    let children = [0, 1, 2].map(|at| given["tasks"][at]["child"].as_str().unwrap().to_owned());
    for child in &children {
        working.opens(child, 1, MODEL);
    }
    refused(
        &working.passes_on(&top, "four", &assign("fake")),
        "A new task needs a free place. This parent has 0 of 3 places free.",
    );
    working.limits(3, 5);
    let two = [assign("fake"), assign("fake")];
    receipt(&working.calls_tool(&children[0], "delegate", request("two", &two)));
    let full = "Lever Settings allow 5 delegates at once under one thread, and 5 are working or waiting to start. Wait for one to finish or do the work here.";
    for giver in &children[..2] {
        refused(&working.passes_on(giver, "more", &assign("fake")), full);
    }
    let targets = working.calls_tool(&children[0], "delegate_targets", json!({}));
    let targets: Value = serde_json::from_str(targets["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        targets["capacity"],
        json!({"limit":3,"active":2,"available":0,"branch":{"limit":5,"active":5},
            "project":{"limit":8,"active":5,"queued":0},"level":1,"levels":3})
    );

    working.finishes(&children[2], 1);
    working.limits(3, 4);
    let follow = json!({"op":"send","thread":children[2],"text":"Once more"});
    let reply = person(&mut working.pair, &follow);
    assert_eq!(
        reply["message"],
        "4 other delegates already work or wait to start under the same thread. Wait for one to finish.",
        "{reply}"
    );
    let busy = json!({"op":"send","thread":children[1],"text":"Also this"});
    let reply = person(&mut working.pair, &busy);
    assert_ne!(reply["reply"], "error", "a delegate at work has its place: {reply}");
}

#[test]
fn of_two_requests_for_the_last_place_the_first_to_be_saved_gets_it() {
    for settings_change in [false, true] {
        let mut working = parent_on(HarnessKind::OpenCode, FULL);
        let top = working.parent.clone();
        let middle = working.chain(&["fake"])[1].clone();
        working.limits(3, 2);
        let rules = json!({"op":"set-project-delegation","expected":[],
                           "projects":[{"folder":working.pair.project,"allowed":["fake"]}]});
        assert_eq!(by_person(&mut working.pair, &rules)["reply"], "ok");
        for (peer, giver) in [(TOOL, &top), (TOOL + 1, &middle)] {
            let session = working.turn_to(giver);
            let pair = &mut working.pair;
            let call = tool(pair, &session, "delegate", request("last", &[assign("fake")]));
            let outcome = pair
                .service
                .handle_request_from(peer, false, true, Some(pair.peer), &call, &mut pair.log);
            assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
        }
        if settings_change {
            working.limits(3, 1);
        }
        let pair = &mut working.pair;
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut replies = Vec::new();
        while replies.len() < 2 {
            assert!(Instant::now() < deadline, "{replies:?}");
            let woken = pair.service.on_wake(&mut pair.log).replies;
            replies.extend(woken.into_iter().map(|reply| reply.message));
            std::thread::sleep(Duration::from_millis(1));
        }
        let (started, late): (Vec<_>, Vec<_>) = replies.iter().partition(|reply| reply["ok"] == true);
        if settings_change {
            assert!(started.is_empty(), "{replies:?}");
            continue;
        }
        assert_eq!((started.len(), late.len()), (1, 1), "{replies:?}");
        refused(
            late[0],
            "Lever Settings allow 2 delegates at once under one thread, and 2 are working or waiting to start.",
        );
    }
}

#[test]
fn each_level_is_offered_the_tools_it_may_use_and_told_what_it_can_do() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let task_tools = [
        "delegate_targets",
        "delegate",
        "task_result",
        "cancel_task",
        "task_workspace",
    ];
    let mut giver = top.clone();
    let mut chain = vec![top.clone()];
    for level in 1..=3 {
        let (child, brief) = working.child_of(&giver, "next", &assign("fake"));
        let offered = working.tool_names(&child);
        for tool in task_tools {
            assert_eq!(offered.contains(&tool.to_owned()), level < 3, "{level} {tool}");
        }
        assert!(!offered.contains(&"launch_thread".to_owned()), "{level}");
        let says = if level < 3 {
            "You can give parts of this task to other threads with delegate."
        } else {
            "Lever Settings allow 3 levels of delegates and this is the last."
        };
        assert!(
            brief.contains(says) && brief.contains("You can’t start an independent thread."),
            "{brief}"
        );
        chain.push(child.clone());
        giver = child;
    }
    let last = chain[3].clone();
    refused(&working.passes_on(&last, "more", &assign("fake")), LAST);
    refused(&working.calls_tool(&last, "delegate_targets", json!({})), LAST);
    let by_hand = json!({"op":"delegate-targets","thread":last});
    assert!(
        by_person(&mut working.pair, &by_hand)["message"]
            .as_str()
            .unwrap()
            .starts_with(LAST)
    );

    let mut given = request("by hand", &[assign("fake")]);
    given["op"] = json!("delegate");
    given["thread"] = json!(chain[2]);
    given["turn"] = json!(1);
    assert_eq!(by_person(&mut working.pair, &given)["reply"], "delegated");
    given["thread"] = json!(last);
    let refusal = by_person(&mut working.pair, &given);
    assert!(refusal["message"].as_str().unwrap().starts_with(LAST), "{refusal}");

    working.limits(1, 8);
    let middle = chain[1].clone();
    let one = "Lever Settings allow 1 level of delegates, so a delegate can’t give work to others.";
    refused(&working.passes_on(&middle, "more", &assign("fake")), one);
    let offered = working.tool_names(&middle);
    for (tool, kept) in task_tools.into_iter().zip([false, false, true, true, true]) {
        assert_eq!(
            offered.contains(&tool.to_owned()),
            kept,
            "{tool}: work it gave stays its own"
        );
    }
    let task = working.text("SELECT id FROM tasks WHERE child_thread=?1", &chain[2]);
    let read = working.calls_tool(&middle, "task_result", json!({"task":task}));
    assert_eq!(read["ok"], true, "{read}");
    let stopped = working.calls_tool(&middle, "cancel_task", json!({"task":task}));
    assert_eq!(stopped["ok"], true, "{stopped}");
    assert!(working.told_to_stop(&chain[2]) && working.told_to_stop(&chain[3]));
    receipt(&working.passes_on(&top, "still", &assign("fake")));
}

#[test]
fn a_read_only_session_without_the_tools_is_told_and_can_be_given_no_way_around_it() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let (reader, brief) = working.child_of(&top, "read", &asks("claude", "files-only"));
    assert!(
        brief.contains("You can’t give work to other threads from this read-only session."),
        "{brief}"
    );
    assert!(working.pair.harness.mcp_servers_for(&reader).is_empty());
    for request in [
        json!({"op":"delegate-targets","thread":reader}),
        json!({"op":"delegate","thread":reader,"turn":1,"key":"k","assignments":[assign("fake")]}),
    ] {
        let reply = by_person(&mut working.pair, &request);
        assert!(reply["message"].as_str().unwrap().starts_with(ONLY_READS), "{reply}");
    }
}

#[test]
fn a_native_helper_of_a_delegate_gives_no_work() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let middle = working.chain(&["fake"])[1].clone();
    working.pair.harness.register_subagent("helper", Some(&middle));
    working.turn_to(&middle);
    for (name, arguments) in [
        ("delegate", request("helper", &[assign("fake")])),
        ("delegate_targets", json!({})),
    ] {
        let call = tool(&working.pair, "helper", name, arguments);
        assert_eq!(working.pair.response(&call)["ok"], false, "{name}");
    }
}

#[test]
fn a_thread_gives_no_work_to_itself_or_upward_and_none_to_a_child_that_waits() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let chain = working.chain(&["fake", "fake"]);
    let [top, middle, bottom] = [0, 1, 2].map(|level| chain[level].clone());
    let again = |child: &str| {
        let mut again = assign("fake");
        again["continue_child"] = json!(child);
        again
    };
    let upward = "A thread can’t give work to itself or to a thread above it.";
    for thread in [&top, &middle, &bottom] {
        refused(&working.passes_on(&bottom, "up", &again(thread)), upward);
    }
    refused(&working.passes_on(&middle, "up", &again(&top)), upward);
    refused(
        &working.passes_on(&top, "down", &again(&bottom)),
        "Choose an idle child of this parent",
    );
    working.finishes(&middle, 1);
    refused(&working.passes_on(&top, "busy", &again(&middle)), "This child is busy.");
}

#[test]
fn lowering_the_top_stops_work_below_an_idle_thread_lever_cannot_lower() {
    let mut working = parent_on(HarnessKind::ClaudeCode, FULL);
    let chain = working.chain(&["codex", "codex"]);
    let [top, middle, bottom] = [0, 1, 2].map(|level| chain[level].clone());
    working.finishes(&middle, 1);
    working.pair.harness.take_calls();
    working.reports(&top, "main", "ask-first");
    working.rows_until(|_| true);
    assert!(working.told_to_stop(&bottom));
    working.stops(&bottom, 1);
    assert_eq!(working.task_of(&bottom), "stopped");
    assert_eq!(working.task_of(&middle), "stopped");
    assert_eq!(
        working.text("SELECT mode FROM threads WHERE id=?1", &middle),
        "unrestricted"
    );
    for thread in [&middle, &bottom] {
        let reply = person(&mut working.pair, &json!({"op":"send","thread":thread,"text":"Go on"}));
        let why = reply["message"].as_str().unwrap_or_else(|| panic!("{reply}"));
        assert!(why.contains("can’t compare this child’s access"), "{why}");
    }
    let task = working.text("SELECT id FROM tasks WHERE child_thread=?1", &bottom);
    let promote = json!({"op":"promote","thread":bottom,"task":task});
    assert_eq!(person(&mut working.pair, &promote)["reply"], "ok");
    let alone = working.text("SELECT mode FROM threads WHERE id=?1", &bottom);
    assert!(alone.starts_with("read-only"), "{alone}");
}

#[test]
fn lowering_the_top_stops_a_follow_up_below_a_thread_that_has_nothing_left_to_do() {
    let mut working = parent_on(HarnessKind::ClaudeCode, FULL);
    let chain = working.chain(&["codex", "codex"]);
    let [top, middle, bottom] = [0, 1, 2].map(|level| chain[level].clone());
    working.finishes(&bottom, 1);
    working.finishes(&middle, 1);
    assert!(working.prompt_in(&middle, 2).is_some());
    working.finishes(&middle, 2);
    assert_eq!(working.task_of(&middle), "done");
    let follow = json!({"op":"send","thread":bottom,"text":"Go on"});
    assert_eq!(person(&mut working.pair, &follow)["reply"], "sent");
    assert!(working.prompt_in(&bottom, 2).is_some());
    working.pair.harness.take_calls();
    working.reports(&top, "main", "ask-first");
    working.rows_until(|_| true);
    assert!(working.told_to_stop(&bottom));
}

#[test]
fn lowering_the_top_lowers_every_idle_level_and_spares_what_still_fits() {
    for bottom_works in [false, true] {
        let mut working = parent_on(HarnessKind::OpenCode, FULL);
        let chain = working.chain(&["opencode", "opencode"]);
        let [top, middle, bottom] = [0, 1, 2].map(|level| chain[level].clone());
        working.finishes(&bottom, 1);
        working.finishes(&middle, 1);
        assert!(working.prompt_in(&middle, 2).is_some());
        working.finishes(&middle, 2);
        assert_eq!(working.task_of(&middle), "done");
        if bottom_works {
            let less = json!({"op":"send","thread":bottom,"mode":"ask-first","text":"Go on"});
            assert_eq!(person(&mut working.pair, &less)["reply"], "sent");
            assert!(working.prompt_in(&bottom, 2).is_some());
        }
        working.pair.harness.take_calls();
        working.reports(&top, "main", "ask-first");
        working.rows_until(|_| true);
        for thread in [&middle, &bottom] {
            let mode = working.text("SELECT mode FROM threads WHERE id=?1", thread);
            assert_eq!(mode, "ask-first");
        }
        if bottom_works {
            assert!(!working.told_to_stop(&bottom));
            assert_eq!(working.turn_state(&bottom, 2), "working");
        } else {
            let sent = json!({"op":"send","thread":bottom,"text":"Go on"});
            assert_eq!(person(&mut working.pair, &sent)["reply"], "sent");
        }
    }
}

#[test]
fn lowering_the_top_ends_a_child_that_waits_for_work_it_can_no_longer_have() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let chain = working.chain(&["fake", "fake"]);
    let [top, middle, bottom] = [0, 1, 2].map(|level| chain[level].clone());
    working.finishes(&middle, 1);
    working.reports(&top, "main", "ask-first");
    working.rows_until(|_| true);
    assert!(working.told_to_stop(&bottom));
    working.stops(&bottom, 1);
    assert_eq!(working.task_of(&middle), "stopped");
    let notes = "SELECT group_concat(plain_text) FROM notes WHERE thread_id=?1";
    let told = working.text(notes, &middle);
    assert_eq!(told.matches("Stopped because").count(), 1, "{told}");
}

#[test]
fn a_reader_goes_on_when_the_access_above_it_is_lowered() {
    let mut working = parent_on(HarnessKind::ClaudeCode, FULL);
    let chain = working.chain(&["codex"]);
    let [top, middle] = [0, 1].map(|level| chain[level].clone());
    let (reader, _) = working.child_of(&middle, "read", &asks("codex", "commands"));
    working.pair.harness.take_calls();
    working.reports(&top, "main", "ask-first");
    working.rows_until(|_| true);
    assert!(working.told_to_stop(&middle));
    assert_eq!(working.turn_state(&reader, 1), "working");
}

#[test]
fn stopping_a_task_stops_all_it_gave_and_leaves_the_persons_own_message() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let chain = working.chain(&["fake", "fake", "fake"]);
    let top = chain[0].clone();
    let (sibling, _) = working.child_of(&top, "beside", &assign("fake"));
    working.pair.harness.set_decline_steer(true);
    let later = json!({"op":"send","thread":chain[3],"text":"Then this"});
    let reply = person(&mut working.pair, &later);
    assert_eq!(reply["reply"], "queued", "{reply}");
    let task = working.text("SELECT id FROM tasks WHERE child_thread=?1", &chain[1]);
    let stopped = working.calls_tool(&top, "cancel_task", json!({"task":task}));
    assert_eq!(stopped["ok"], true, "{stopped}");
    assert!(chain[1..].iter().all(|thread| working.told_to_stop(thread)));
    assert!(!working.told_to_stop(&sibling));
    for thread in &chain[1..] {
        working.stops(thread, 1);
    }
    working.rows_until(|working| chain[1..].iter().all(|thread| working.task_of(thread) == "stopped"));
    assert_eq!(working.task_of(&sibling), "working");
    let queued = "SELECT group_concat(state) FROM queued WHERE thread_id=?1";
    assert_eq!(working.text(queued, &chain[3]), "queued");
}

impl Working {
    pub(super) fn follows_up(&mut self, thread: &str, turn: u64) {
        let follow = json!({"op":"send","thread":thread,"text":"And chapter two?"});
        assert_eq!(person(&mut self.pair, &follow)["reply"], "sent");
        assert!(self.prompt_in(thread, turn).is_some());
    }

    pub(super) fn cancels(&mut self, parent: &str, child: &str) {
        self.cancels_the("task", parent, child);
    }

    pub(super) fn cancels_the(&mut self, scope: &str, parent: &str, child: &str) {
        let column = if scope == "group" { "group_id" } else { "id" };
        let id = self.text(&format!("SELECT {column} FROM tasks WHERE child_thread=?1"), child);
        let stopped = self.calls_tool(parent, "cancel_task", json!({scope:id}));
        assert_eq!(stopped["ok"], true, "{stopped}");
    }
}

#[test]
fn a_follow_up_that_outlives_its_cancelled_task_still_keeps_to_the_access_above() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let chain = working.chain(&["fake", "fake"]);
    let [top, middle, bottom] = [0, 1, 2].map(|level| chain[level].clone());
    working.finishes(&middle, 1);
    working.follows_up(&middle, 2);
    working.pair.harness.take_calls();
    working.cancels(&top, &middle);
    assert!(working.told_to_stop(&bottom) && !working.told_to_stop(&middle));
    working.reports(&top, "main", "ask-first");
    working.rows_until(|_| true);
    assert!(working.told_to_stop(&middle));
}

#[test]
fn cancelling_a_task_leaves_the_follow_up_free_to_give_work_and_to_hear_of_it() {
    for (scope, ended) in [("task", false), ("task", true), ("group", false), ("group", true)] {
        let mut working = parent_on(HarnessKind::OpenCode, FULL);
        let chain = working.chain(&["fake", "fake"]);
        let [top, middle, bottom] = [0, 1, 2].map(|level| chain[level].clone());
        working.finishes(&middle, 1);
        working.follows_up(&middle, 2);
        let (mut below, _) = working.child_of(&middle, "part", &assign("fake"));
        if ended {
            working.finishes(&middle, 2);
        }
        working.pair.harness.take_calls();
        working.cancels_the(scope, &top, &middle);
        assert!(working.told_to_stop(&bottom));
        assert!(!working.told_to_stop(&middle) && !working.told_to_stop(&below));
        working.stops(&bottom, 1);
        if !ended {
            working.finishes(&below, 1);
            below = working.child_of(&middle, "more", &assign("fake")).0;
            working.finishes(&middle, 2);
            assert!(working.prompt_in(&middle, 3).is_some());
            working.finishes(&middle, 3);
        }
        working.finishes(&below, 1);
        let report = working.prompt_in(&middle, if ended { 3 } else { 4 }).unwrap();
        assert!(report.contains(&format!("Answer 1 of {below}.")), "{report}");
        assert!(!report.contains(TO_THE_PARENT), "{report}");
        assert_eq!(
            [&middle, &below].map(|child| working.task_of(child)),
            ["stopped", "done"]
        );
    }
}

#[test]
fn cancelling_the_answering_turn_still_lets_the_results_of_a_follow_up_in() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let chain = working.chain(&["fake", "fake"]);
    let [top, middle, bottom] = [0, 1, 2].map(|level| chain[level].clone());
    working.finishes(&middle, 1);
    working.follows_up(&middle, 2);
    let (below, _) = working.child_of(&middle, "part", &assign("fake"));
    working.finishes(&middle, 2);
    working.finishes(&bottom, 1);
    assert!(working.prompt_in(&middle, 3).unwrap().contains(TO_THE_PARENT));
    working.pair.harness.take_calls();
    working.cancels(&top, &middle);
    assert!(working.told_to_stop(&middle) && !working.told_to_stop(&below));
    working.stops(&middle, 3);
    assert_eq!(working.task_of(&middle), "stopped");
    working.finishes(&below, 1);
    let report = working.prompt_in(&middle, 4).unwrap();
    assert!(report.contains(&format!("Answer 1 of {below}.")), "{report}");
    assert!(!report.contains(TO_THE_PARENT), "{report}");
    working.child_of(&middle, "more", &assign("fake"));
}

#[test]
fn only_the_report_that_brings_the_last_results_asks_for_the_answer_to_the_parent() {
    for (groups, at_once) in [(1, false), (2, false), (2, true)] {
        let mut working = parent_on(HarnessKind::OpenCode, FULL);
        let middle = working.chain(&["fake"])[1].clone();
        let below: Vec<_> = if groups == 1 {
            let mut both = request("both", &[1, 2].map(|_| assign("fake")));
            both["report"] = json!("each");
            let given = receipt(&working.calls_tool(&middle, "delegate", both));
            let children = [0, 1].map(|at| given["tasks"][at]["child"].as_str().unwrap().to_owned());
            for child in &children {
                working.opens(child, 1, MODEL);
            }
            children.into()
        } else {
            ["one", "two"]
                .map(|key| working.child_of(&middle, key, &assign("fake")).0)
                .into()
        };
        if at_once {
            working.finishes(&below[1], 1);
        } else {
            working.finishes(&middle, 1);
        }
        working.finishes(&below[0], 1);
        if at_once {
            working.finishes(&middle, 1);
        }
        let report = working.prompt_in(&middle, 2).unwrap();
        assert!(
            report.contains(STAYS_OPEN) && !report.contains(TO_THE_PARENT),
            "{report}"
        );
        working.finishes(&middle, 2);
        assert_eq!(working.task_of(&middle), "working");
        if !at_once {
            working.finishes(&below[1], 1);
        }
        let report = working.prompt_in(&middle, 3).unwrap();
        assert!(
            !report.contains(STAYS_OPEN) && report.contains(TO_THE_PARENT),
            "{report}"
        );
        working.finishes(&middle, 3);
        assert_eq!(working.task_of(&middle), "done");
    }
}

#[test]
fn a_report_whose_reader_lever_cannot_place_is_not_sent_unchecked() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let chain = working.chain(&["fake", "fake"]);
    let [middle, bottom] = [1, 2].map(|level| chain[level].clone());
    working.finishes(&middle, 1);
    working
        .pair
        .db
        .execute_batch(
            "CREATE TRIGGER unreadable AFTER INSERT ON turns WHEN NEW.origin='task-result' BEGIN
                 UPDATE tasks SET instance=CAST(instance AS BLOB) WHERE child_thread=NEW.thread_id; END;",
        )
        .unwrap();
    working.finishes(&bottom, 1);
    let latest = "SELECT group_concat(state) FROM turns WHERE thread_id=?1";
    working.rows_until(|working| working.text(latest, &middle) == "done,failed");
    let calls = working.pair.harness.calls();
    let sent = calls
        .iter()
        .any(|call| matches!(call, RecordedCall::SendPrompt { thread_id, turn: 2, .. } if *thread_id == middle));
    assert!(!sent, "{calls:?}");
}

#[test]
fn a_read_only_delegate_with_the_tools_gives_only_reading_and_answers_with_the_results() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let (reader, brief) = working.child_of(&top, "read", &asks("codex", "commands"));
    assert!(
        brief.contains("You can give parts of this task to other threads"),
        "{brief}"
    );
    assert_eq!(
        working.tool_names(&reader),
        [
            "task_messages",
            "task_message",
            "delegate_targets",
            "delegate",
            "task_result",
            "cancel_task"
        ]
    );
    for tool in [
        "launch_thread",
        "send_thread",
        "read_thread",
        "make_project",
        "task_workspace",
    ] {
        assert_eq!(working.calls_tool(&reader, tool, json!({}))["ok"], false, "{tool}");
    }
    let listed = working.calls_tool(&reader, "delegate_targets", json!({}));
    let listed: Value = serde_json::from_str(listed["text"].as_str().unwrap()).unwrap();
    for target in listed["targets"].as_array().unwrap() {
        let (status, gets) = match target["instance"].as_str().unwrap() {
            "codex" => ("available", json!("commands")),
            "claude" | "opencode" | "fake" | "antigravity" if target["status"] == "available" => {
                ("available", json!("files-only"))
            }
            _ => continue,
        };
        assert_eq!(
            (&target["status"], &target["access"]),
            (&json!(status), &gets),
            "{target}"
        );
        let offers = target["read_only"]["access"].as_array().unwrap();
        assert!(!offers.contains(&json!("commands-with-scratch")), "{target}");
        assert!(target["why"].is_null(), "{target}");
    }
    refused(
        &working.passes_on(&reader, "all", &asks("codex", "parent")),
        "This assignment needs the parent’s access",
    );
    refused(
        &working.passes_on(&reader, "scratch", &asks("claude", "commands-with-scratch")),
        "This thread can only read, so a delegate can’t have more access than that.",
    );

    let (below, _) = working.child_of(&reader, "part", &assign("codex"));
    let given = "SELECT limited_to||' '||access FROM tasks WHERE child_thread=?1";
    assert_eq!(working.text(given, &below), format!("commands {READS}"));
    working.finishes(&reader, 1);
    assert_eq!(
        working.row_of(&top, &reader)["delegates"],
        json!({"working":1,"awaited":true})
    );
    working.finishes(&below, 1);
    working.rows_until(|working| {
        working.text(
            "SELECT CAST(max(turn_number) AS TEXT) FROM turns WHERE thread_id=?1",
            &reader,
        ) == "2"
    });
    working.pair.harness.take_calls();
    let report = working.opens(&reader, 2, "gpt");
    assert!(
        report.contains(&format!("Answer 1 of {below}.")) && report.contains(TO_THE_PARENT),
        "{report}"
    );
    let checked = "SELECT CAST(count(started_from) AS TEXT) FROM turns WHERE thread_id=?1";
    assert_eq!(working.text(checked, &reader), "2");
    working.finishes(&reader, 2);
    assert_eq!(working.task_of(&reader), "done");
}

#[test]
fn a_reader_keeps_the_tools_its_session_opened_with_whatever_the_levels_become() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let reads = asks("codex", "commands");
    let (opened_with, _) = working.child_of(&top, "with", &reads);
    let tools = working.tool_names(&opened_with);
    assert_eq!(tools.len(), 6);
    working.limits(1, 8);
    let (opened_without, brief) = working.child_of(&top, "without", &reads);
    assert!(
        brief.contains("You can’t give work to other threads from this read-only session."),
        "{brief}"
    );
    assert_eq!(working.tool_names(&opened_with), tools);
    refused(
        &working.passes_on(&opened_with, "late", &reads),
        "Lever Settings allow 1 level of delegates, so a delegate can’t give work to others.",
    );
    working.limits(3, 8);
    assert!(working.pair.harness.mcp_servers_for(&opened_without).is_empty());
    let late = json!({"op":"delegate","thread":opened_without,"turn":1,"key":"k","assignments":[reads]});
    let reply = by_person(&mut working.pair, &late);
    assert!(reply["message"].as_str().unwrap().starts_with(ONLY_READS), "{reply}");
    working.child_of(&opened_with, "again", &reads);
}

#[test]
fn a_delegate_that_only_reads_files_is_offered_no_harness_that_runs_commands() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let (reader, _) = working.child_of(&top, "read", &asks("opencode", "files-only"));
    let more = "This thread can only read, so a delegate can’t have more access than that.";
    let listed = working.calls_tool(&reader, "delegate_targets", json!({"instance":"codex"}));
    assert!(listed["text"].as_str().unwrap().contains(more), "{listed}");
    refused(&working.passes_on(&reader, "part", &assign("codex")), more);
    let (below, _) = working.child_of(&reader, "files", &assign("opencode"));
    let given = "SELECT limited_to FROM tasks WHERE child_thread=?1";
    assert_eq!(working.text(given, &below), "files-only");
}

#[test]
fn a_reader_that_answers_the_person_hears_of_that_work_and_owes_its_parent_nothing_more() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let (reader, _) = working.child_of(&top, "read", &asks("codex", "commands"));
    working.finishes(&reader, 1);
    assert_eq!(working.task_of(&reader), "done");
    let asks_more = json!({"op":"send","thread":reader,"text":"And chapter two?"});
    assert_eq!(person(&mut working.pair, &asks_more)["reply"], "sent");
    working.opens(&reader, 2, "gpt");
    let (below, _) = working.child_of(&reader, "part", &assign("codex"));
    working.finishes(&reader, 2);
    working.finishes(&below, 1);
    let latest = "SELECT CAST(max(turn_number) AS TEXT) FROM turns WHERE thread_id=?1";
    working.rows_until(|working| working.text(latest, &reader) == "3");
    let report = working.opens(&reader, 3, "gpt");
    assert!(report.contains(&format!("Answer 1 of {below}.")), "{report}");
    assert!(!report.contains(TO_THE_PARENT), "{report}");
}

#[test]
fn a_stop_lever_cannot_look_up_still_reaches_everything_given_under_an_open_task() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let middle = working.chain(&["fake"])[1].clone();
    let (reader, _) = working.child_of(&middle, "read", &asks("codex", "commands"));
    working.finishes(&middle, 1);
    let follow = json!({"op":"send","thread":middle,"text":"How far is it?"});
    assert_eq!(person(&mut working.pair, &follow)["reply"], "sent");
    assert!(working.prompt_in(&middle, 2).is_some());
    let away = "ALTER TABLE thread_sides RENAME TO away";
    working.pair.db.execute_batch(away).unwrap();
    let reply = person(&mut working.pair, &json!({"op":"stop","thread":middle,"turn":2}));
    let back = "ALTER TABLE away RENAME TO thread_sides";
    working.pair.db.execute_batch(back).unwrap();
    assert_eq!(reply["reply"], "error", "{reply}");
    assert!(working.told_to_stop(&middle) && working.told_to_stop(&reader));
}

#[test]
fn a_stop_that_names_a_later_turn_stops_all_the_task_gave() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let chain = working.chain(&["fake", "fake", "fake"]);
    working.finishes(&chain[1], 1);
    let stop = json!({"op":"stop","thread":chain[1],"turn":1});
    assert_eq!(person(&mut working.pair, &stop)["reply"], "ok");
    for thread in &chain[2..] {
        assert!(working.told_to_stop(thread), "{thread}");
        working.stops(thread, 1);
    }
    working.rows_until(|working| chain[1..].iter().all(|thread| working.task_of(thread) == "stopped"));
}

#[test]
fn a_thread_made_independent_takes_its_delegates_with_it_and_counts_on_its_own() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let chain = working.chain(&["fake", "fake"]);
    let [top, middle, bottom] = [0, 1, 2].map(|level| chain[level].clone());
    working.limits(3, 2);
    refused(
        &working.passes_on(&bottom, "full", &assign("fake")),
        "Lever Settings allow 2 delegates at once under one thread",
    );
    let task = working.text("SELECT id FROM tasks WHERE child_thread=?1", &middle);
    let promote = json!({"op":"promote","thread":middle,"task":task});
    assert_eq!(person(&mut working.pair, &promote)["reply"], "ok");
    let capacity = |working: &mut Working, thread: &str| {
        let query = json!({"op":"delegate-targets","thread":thread});
        by_person(&mut working.pair, &query)["capacity"].clone()
    };
    let of_top = capacity(&mut working, &top);
    assert_eq!((&of_top["active"], &of_top["branch"]["active"]), (&json!(0), &json!(0)));
    let of_middle = capacity(&mut working, &middle);
    assert_eq!(
        (&of_middle["level"], &of_middle["branch"]["active"]),
        (&json!(0), &json!(1))
    );
    assert_eq!(capacity(&mut working, &bottom)["level"], 1);
    working.child_of(&bottom, "now", &assign("fake"));

    working.finishes(&middle, 1);
    assert_eq!(
        working.task_of(&middle),
        "working",
        "its answer still waits for the results"
    );
    let below = working.text(
        "SELECT t.child_thread FROM tasks t JOIN task_groups g ON g.id=t.group_id WHERE g.parent_thread=?1",
        &bottom,
    );
    working.finishes(&below, 1);
    working.finishes(&bottom, 1);
    for (thread, turn) in [(&bottom, 2), (&middle, 2)] {
        if working.task_of(thread) == "working" {
            assert!(working.prompt_in(thread, turn).is_some());
            working.finishes(thread, turn);
        }
    }
    assert_eq!(working.task_of(&middle), "done");
    working.finishes(&top, 1);
    let returned = working.prompt_in(&top, 2).unwrap();
    assert!(returned.contains(&format!("Answer 2 of {middle}.")), "{returned}");
}

#[test]
fn a_change_to_any_thread_above_refuses_new_work_and_holds_results() {
    for change in ["archived=1", "cwd='/elsewhere'", "mode='ask-first'"] {
        let mut working = parent_on(HarnessKind::ClaudeCode, FULL);
        let chain = working.chain(&["codex", "codex", "codex"]);
        let [top, middle, last] = [0, 2, 3].map(|level| chain[level].clone());
        let set = format!("UPDATE threads SET {change} WHERE id=?1");
        let session = working.turn_to(&middle);
        working.pair.db.execute(&set, [&top]).unwrap();
        let call = tool(&working.pair, &session, "delegate", request("late", &[assign("codex")]));
        let reply = working.pair.response(&call);
        assert_eq!(reply["ok"], false, "{change} {reply}");
        let task = working.text("SELECT id FROM tasks WHERE child_thread=?1", &last);
        let read = tool(&working.pair, &session, "task_result", json!({"task":task}));
        assert_eq!(working.pair.response(&read)["ok"], false, "{change}");
    }
}

#[test]
fn a_top_thread_with_access_lever_does_not_know_stops_a_reader_that_waits() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let (reader, _) = working.child_of(&top, "read", &asks("codex", "commands"));
    let (below, _) = working.child_of(&reader, "part", &assign("codex"));
    working.finishes(&reader, 1);
    assert_eq!(working.task_of(&reader), "working");
    working.reports(&top, "main", "mystery");
    working.rows_until(|_| true);
    assert!(working.told_to_stop(&below));
    working.stops(&below, 1);
    working.rows_until(|working| working.task_of(&reader) == "stopped");
}

#[test]
fn a_reader_at_work_hears_that_a_delegate_of_its_own_has_ended() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let (reader, _) = working.child_of(&top, "read", &asks("codex", "commands"));
    let (below, _) = working.child_of(&reader, "part", &assign("codex"));
    working.finishes(&below, 1);
    let calls = working.pair.harness.calls();
    let told = calls.iter().any(|call| {
        matches!(call, RecordedCall::Steer { thread_id, text, .. }
            if *thread_id == reader && text.starts_with("[From Lever, not the person]"))
    });
    assert!(told, "{calls:?}");
}

#[test]
fn a_native_helper_keeps_its_threads_place_and_a_row_waits_for_delegates_only_once_it_has_ended() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let chain = working.chain(&["fake", "fake"]);
    let [top, middle, bottom] = [0, 1, 2].map(|level| chain[level].clone());
    working.pair.selected(task_helper(&middle, "working"));
    let rows = working.finishes(&middle, 1);
    assert!(
        changes(&rows, &middle)
            .iter()
            .all(|(_, delegates, _)| delegates["awaited"].is_null()),
        "{rows:?}"
    );
    working.pair.harness.push_event(task_helper(&middle, "done"));
    let rows = working.rows_until(|_| true);
    let waits = json!({"working":1,"awaited":true});
    assert_eq!(changes(&rows, &middle).last(), Some(&(1, waits, false)), "{rows:?}");

    working.finishes(&bottom, 1);
    assert_eq!(working.task_of(&bottom), "done");
    let follow = json!({"op":"send","thread":bottom,"text":"Ask a helper"});
    assert_eq!(person(&mut working.pair, &follow)["reply"], "sent");
    assert!(working.prompt_in(&bottom, 2).is_some());
    working.pair.selected(HarnessEvent::SubagentUpdated {
        thread_id: bottom.clone(),
        harness_subagent_id: "another".into(),
        title: Some("Count".into()),
        state: Some("working".into()),
        error: None,
        launch: Some(Default::default()),
    });
    working.finishes(&bottom, 2);
    let query = json!({"op":"delegate-targets","thread":top});
    let capacity = by_person(&mut working.pair, &query)["capacity"].clone();
    assert_eq!(capacity["branch"]["active"], 2, "{capacity}");
}

#[test]
fn after_a_restart_the_person_brings_saved_results_up_one_level_at_a_time() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let chain = working.chain(&["fake", "fake"]);
    let [top, middle, bottom] = [0, 1, 2].map(|level| chain[level].clone());
    working.finishes(&middle, 1);
    let mut working = working.restart();
    let row = working.row_of(&top, &middle);
    assert_eq!(
        (&row["state"], &row["waiting"]),
        (&json!("working"), &json!(true)),
        "{row}"
    );
    assert_eq!(working.row_of(&middle, &bottom)["state"], "interrupted");
    let bring_up = |working: &mut Working, parent: &str, child: &str| {
        let row = working.row_of(parent, child);
        let recover = json!({"op":"recover-tasks","thread":parent,"group":row["group"],
            "revision":row["recovery"]["revision"],"action":{"kind":"return-results"}});
        person(&mut working.pair, &recover)
    };
    assert_eq!(bring_up(&mut working, &top, &middle)["reply"], "error");
    assert_eq!(bring_up(&mut working, &middle, &bottom)["reply"], "ok");
    working.rows_until(|working| {
        working.text(
            "SELECT CAST(max(turn_number) AS TEXT) FROM turns WHERE thread_id=?1",
            &middle,
        ) == "2"
    });
    let report = working.opens(&middle, 2, MODEL);
    assert!(report.contains(TO_THE_PARENT), "{report}");
    working.finishes(&middle, 2);
    assert_eq!(working.task_of(&middle), "done");
    assert_eq!(bring_up(&mut working, &top, &middle)["reply"], "ok");
}

#[test]
fn after_a_restart_a_reader_with_an_open_task_still_stops_with_the_threads_above() {
    for answers in [false, true] {
        let mut working = parent_on(HarnessKind::OpenCode, FULL);
        let top = working.parent.clone();
        let (reader, _) = working.child_of(&top, "read", &asks("opencode", "files-only"));
        let (below, _) = working.child_of(&reader, "part", &assign("opencode"));
        working.finishes(&reader, 1);
        let mut working = working.restart_with_every_harness(HarnessKind::OpenCode);
        if answers {
            let row = working.row_of(&reader, &below);
            let recover = json!({"op":"recover-tasks","thread":reader,"group":row["group"],
                "revision":row["recovery"]["revision"],"action":{"kind":"return-results"}});
            let reply = person(&mut working.pair, &recover);
            assert_eq!(reply["reply"], "ok", "{reply}");
            let states = "SELECT group_concat(state) FROM turns WHERE thread_id=?1";
            working.rows_until(|working| working.text(states, &reader) == "done,working");
            working.opens(&reader, 2, "opencode/sample-free");
        }
        let send = json!({"op":"send","thread":top,"text":"Go on"});
        assert_eq!(person(&mut working.pair, &send)["reply"], "sent");
        working.opens(&top, 2, MODEL);
        working.pair.harness.take_calls();
        working.reports(&top, &top, "mystery");
        working.rows_until(|_| true);
        if answers {
            assert!(working.told_to_stop(&reader));
        } else {
            assert_eq!(working.task_of(&reader), "stopped");
        }
    }
}

fn edits(working: &mut Working, thread: &str, file: &str) -> Vec<Value> {
    working.pair.harness.push_event(HarnessEvent::FilesEdited {
        thread_id: thread.to_owned(),
        paths: vec![file.into()],
    });
    working.rows_until(|_| true)
}

#[test]
fn a_recheck_waits_for_the_whole_task_and_is_refused_once_a_delegate_below_changed_the_folder() {
    for file in [None, Some("chapter.md"), Some("../elsewhere.md")] {
        let mut working = parent_on(HarnessKind::OpenCode, FULL);
        let chain = working.chain(&["fake", "fake", "fake"]);
        let [middle, below, bottom] = [1, 2, 3].map(|level| chain[level].clone());
        working.child.clone_from(&middle);
        working.finishes(&middle, 1);
        let early = recheck(&mut working);
        assert_eq!(early["code"], "working", "{early}");
        if let Some(file) = file {
            edits(&mut working, &bottom, file);
        }
        for (thread, turn) in [(&below, 1), (&bottom, 1), (&below, 2), (&middle, 2)] {
            if turn == 2 {
                assert!(working.prompt_in(thread, turn).is_some());
            }
            working.finishes(thread, turn);
        }
        assert_eq!(working.task_of(&middle), "done");
        let compares = file != Some("chapter.md");
        assert_eq!(evidence(&mut working).is_object(), compares, "{file:?}");
        let sent = recheck(&mut working);
        if compares {
            assert_eq!(sent["reply"], "sent", "{sent}");
        } else {
            let refused = "This thread, or one it gave work to, changed files";
            assert!(sent["message"].as_str().unwrap().starts_with(refused), "{sent}");
        }
    }
}

#[test]
fn a_file_two_branches_changed_is_on_both_rows_and_no_other_row_is_sent() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let chain = working.chain(&["fake", "fake"]);
    let [top, middle, bottom] = [0, 1, 2].map(|level| chain[level].clone());
    let (beside, _) = working.child_of(&top, "beside", &assign("fake"));
    working.rows_until(|_| true);
    let changed = |rows: &[Value]| {
        let threads: std::collections::BTreeSet<_> = rows
            .iter()
            .map(|row| row["child"]["thread"].as_str().unwrap().to_owned())
            .collect();
        threads
    };
    assert_eq!(
        changed(&edits(&mut working, &bottom, "chapter.md")),
        [bottom.clone()].into()
    );
    let rows = edits(&mut working, &beside, "chapter.md");
    assert_eq!(changed(&rows), [bottom.clone(), beside.clone()].into(), "{rows:?}");
    for (parent, child, other) in [(&middle, &bottom, &beside), (&top, &beside, &bottom)] {
        let row = working.row_of(parent, child);
        assert_eq!(row["overlaps"][0]["thread"], **other, "{row}");
        assert_eq!(row["overlaps"][0]["evidence"], "reported", "{row}");
    }
    assert!(working.row_of(&top, &middle).get("overlaps").is_none());
    working.finishes(&beside, 1);
    let rows = edits(&mut working, &bottom, "notes.md");
    assert_eq!(changed(&rows), [bottom].into(), "{rows:?}");
}

#[test]
fn shared_mcp_is_applied_at_start_and_never_offered_to_limited_delegates() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let harness = working.pair.harness.clone();
    let shared = |id: &str| {
        harness
            .mcp_servers_for(id)
            .into_iter()
            .filter(|spec| spec.name.starts_with("lever_"))
            .collect::<Vec<_>>()
    };
    assert!(shared(&top).is_empty());
    let change = |working: &mut Working, request: Value| {
        crate::common::mcp_request(&mut working.pair.service, &mut working.pair.log, &request)
    };
    for (name, enabled, excluded) in [("books", true, vec!["opencode"]), ("music", false, vec![])] {
        let save = json!({"op":"change-mcp-servers","action":"save","setup":{
            "name":name, "target":{"transport":"command","program":"example"},
            "enabled":enabled, "excluded":excluded
        }});
        let saved = change(&mut working, save);
        assert_eq!(saved["reply"], "ok", "{saved}");
    }
    assert!(shared(&top).is_empty());
    let (writer, _) = working.child_of(&top, "write", &assign("fake"));
    let servers = shared(&writer);
    assert_eq!(servers.len(), 1);
    assert!(servers[0].name.starts_with("lever_books_"));
    assert!(servers[0].action_permissions.is_empty());
    working.finishes(&writer, 1);
    for (key, assignment) in [
        ("excluded", assign("opencode")),
        ("files", asks("claude", "files-only")),
        ("commands", asks("codex", "commands")),
    ] {
        let (child, _) = working.child_of(&top, key, &assignment);
        assert!(shared(&child).is_empty(), "{key}");
        working.finishes(&child, 1);
    }
    let active = working.child_of(&top, "next", &assign("fake")).0;
    assert_eq!(shared(&active)[0].name, servers[0].name);
    let items = change(&mut working, json!({"op":"mcp-servers"}));
    let server = &items["servers"][0]["server"];
    let remove = json!({"op":"change-mcp-servers","action":"remove","expected":server});
    assert_eq!(change(&mut working, remove)["reply"], "ok");
    assert_eq!(shared(&active)[0].name, servers[0].name);
    assert!(!working.told_to_stop(&active));
    let another = working.child_of(&top, "after", &assign("fake")).0;
    assert!(shared(&another).is_empty());
}
