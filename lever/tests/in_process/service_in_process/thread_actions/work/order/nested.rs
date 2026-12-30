use super::super::asking::{FULL, READS, asks, assign, by_person, parent_on, receipt};
use super::super::branches::{changes, task_rows};
use super::super::copies::repository;
use super::super::groups::open_on;
use super::super::*;
use super::{request, step};

const FREE: &str = "opencode/sample-free";
const TO_THE_PARENT: &str = "Your answer now goes to the parent that gave you this task";
const MODE_UNKNOWN: &str = "or its mode is one Lever doesn’t know.";
const NOTHING_SENT: &str =
    "The parent, its access or the folder changed before the work could start. Nothing was sent.";
const ENDS_WHAT_WAITS: &str = "Once you have read the interrupted work, tasks that wait for it end without starting.";

fn part(assignment: &Value, name: &str, after: &[u32]) -> Value {
    let mut part = assignment.clone();
    part["purpose"] = json!(name);
    if !after.is_empty() {
        part["after"] = json!(after);
    }
    part
}

impl Working {
    fn gives_in_order(&mut self, giver: &str, report: &str, parts: &[Value]) -> Vec<String> {
        let given = receipt(&self.calls_tool(giver, "delegate", request(report, parts)));
        let tasks = given["tasks"].as_array().unwrap();
        tasks
            .iter()
            .map(|task| task["task"].as_str().unwrap().to_owned())
            .collect()
    }

    fn child_in(&self, task: &str) -> String {
        self.text("SELECT child_thread FROM tasks WHERE id=?1", task)
    }

    fn opens_child(&mut self, task: &str, model: &str) -> (String, String) {
        self.rows_until(|working| !working.child_in(task).is_empty());
        let child = self.child_in(task);
        let brief = self.opens(&child, 1, model);
        (child, brief)
    }

    fn shows(&mut self, giver: &str, task: &str) -> Value {
        let history = person(&mut self.pair, &json!({"op":"tasks","thread":giver}));
        let mut rows = history["tasks"].as_array().unwrap().iter();
        rows.find(|row| row["id"] == task).unwrap().clone()
    }

    fn branch(&mut self, thread: &str) -> (u64, u64) {
        let query = json!({"op":"delegate-targets","thread":thread});
        let capacity = by_person(&mut self.pair, &query)["capacity"].clone();
        let active = |of: &Value| of["active"].as_u64().unwrap();
        (active(&capacity), active(&capacity["branch"]))
    }

    fn asks_to_stop(&mut self, thread: &str) -> Value {
        person(&mut self.pair, &json!({"op":"stop","thread":thread}))
    }

    fn asks_again(&mut self, giver: &str, child: &str) -> Value {
        let row = self.row_of(giver, child);
        let again = json!({"op":"recover-tasks","thread":giver,"group":row["group"],
            "revision":row["recovery"]["revision"],"action":{"kind":"send-again","task":row["id"]}});
        person(&mut self.pair, &again)
    }

    pub(in super::super) fn sends_again(&mut self, giver: &str, child: &str) {
        let reply = self.asks_again(giver, child);
        assert_eq!(reply["reply"], "ok", "{reply}");
    }

    fn mode_becomes(&self, thread: &str, mode: &str) {
        let set = "UPDATE threads SET mode=?2 WHERE id=?1";
        self.pair.db.execute(set, [thread, mode]).unwrap();
    }
}

#[test]
fn an_order_two_levels_down_starts_in_a_full_branch_and_one_answer_goes_up() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let (middle, _) = working.child_of(&top, "middle", &assign("fake"));
    let parts = [
        step("fake", "Check the API", &[]),
        step("fake", "Check the tests", &[]),
        step("fake", "Write the summary", &[1, 2]),
    ];
    let given = working.gives_in_order(&middle, "group", &parts);
    let row = working.row_of(&top, &middle);
    assert_eq!(row["delegates"], json!({"working":2,"starting":1}));
    assert_eq!((working.branch(&middle), working.branch(&top)), ((3, 4), (1, 4)));
    working.limits(1, 4);
    refused(
        &working.passes_on(&top, "more", &assign("fake")),
        "Lever Settings allow 4 delegates at once under one thread, and 4 are working or waiting to start.",
    );
    let checks = [0, 1].map(|n| working.opens_child(&given[n], MODEL).0);
    working.finishes(&middle, 1);
    let mut rows = working.finishes(&checks[1], 1);
    rows.extend(working.finishes(&checks[0], 1));
    rows.extend(working.rows_until(|working| !working.child_in(&given[2]).is_empty()));
    let (last, brief) = working.opens_child(&given[2], MODEL);
    rows.extend(working.rows_until(|_| true));
    for check in &checks {
        assert!(brief.contains(&format!("Answer 1 of {check}.")), "{brief}");
    }
    assert!(brief.contains("allow 1 level of delegates"), "{brief}");
    let seen: Vec<_> = changes(&rows, &middle).into_iter().map(|row| row.1).collect();
    assert_eq!(
        seen.first(),
        Some(&json!({"working":1,"starting":1,"awaited":true})),
        "{seen:?}"
    );
    assert_eq!(seen.last(), Some(&json!({"working":1,"awaited":true})), "{seen:?}");
    assert_eq!(working.branch(&top), (1, 2));
    working.finishes(&last, 1);
    let report = working.prompt_in(&middle, 2).unwrap();
    assert!(report.contains(TO_THE_PARENT), "{report}");
    let places: Vec<_> = checks
        .iter()
        .chain([&last])
        .map(|child| report.find(&format!("Answer 1 of {child}.")).unwrap())
        .collect();
    assert!(places.is_sorted(), "{report}");
    working.finishes(&middle, 2);
    working.finishes(&top, 1);
    let report = working.prompt_in(&top, 2).unwrap();
    assert!(report.contains(&format!("Answer 2 of {middle}.")), "{report}");
}

#[test]
fn a_reader_gives_reading_in_order_and_what_waits_can_pass_work_on() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let (reader, _) = working.child_of(&top, "read", &asks("codex", "commands"));
    let part = |name, after: &[u32]| part(&assign("codex"), name, after);
    let given = working.gives_in_order(&reader, "group", &[part("Find", &[]), part("Judge", &[1])]);
    let waiting = working.shows(&reader, &given[1]);
    assert_eq!(
        (&waiting["state"], &waiting["access"]),
        (&json!("starting"), &json!("commands"))
    );
    let (first, _) = working.opens_child(&given[0], "gpt");
    working.finishes(&reader, 1);
    working.finishes(&first, 1);
    working.rows_until(|working| !working.child_in(&given[1]).is_empty());
    let (last, brief) = working.opens_child(&given[1], "gpt");
    assert!(brief.contains(&format!("Answer 1 of {first}.")), "{brief}");
    assert!(
        brief.contains("You can give parts of this task to other threads"),
        "{brief}"
    );
    assert!(working.tool_names(&last).contains(&"delegate".to_owned()));
    refused(
        &working.passes_on(&last, "more", &asks("codex", "parent")),
        "This assignment needs the parent’s access",
    );
}

#[test]
fn reading_an_interrupted_result_ends_what_waits_for_it_and_says_so_first() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let (middle, _) = working.child_of(&top, "middle", &assign("fake"));
    let reads = |name, after: &[u32]| part(&asks("opencode", "files-only"), name, after);
    let parts = [reads("Find it", &[]), reads("Judge it", &[1]), reads("Beside", &[])];
    let given = working.gives_in_order(&middle, "group", &parts);
    let (found, _) = working.opens_child(&given[0], FREE);
    let (beside, _) = working.opens_child(&given[2], FREE);
    working.breaks_off(&found, 1);
    assert_eq!(working.shows(&middle, &given[1])["state"], "starting");
    let told = working.heard(&middle);
    assert!(
        told.contains(&working.read_first(&[&found])) && told.contains(ENDS_WHAT_WAITS),
        "{told}"
    );
    let (result, rows) = working.reads(&middle, &found);
    assert_eq!(result["note"], Value::Null, "{result}");
    let reason = "This task waited for “Find it”, which was interrupted.";
    let row = rows.iter().find(|row| row["id"] == given[1].as_str()).unwrap();
    assert_eq!((&row["state"], &row["error"]), (&json!("failed"), &json!(reason)));
    let row = working.row_of(&top, &middle);
    assert_eq!(
        (&row["delegates"], &row["waiting"]),
        (&json!({"working":1}), &Value::Null)
    );
    working.finishes(&middle, 1);
    working.finishes(&beside, 1);
    let report = working.prompt_in(&middle, 2).unwrap();
    assert!(report.contains(reason) && report.contains(TO_THE_PARENT), "{report}");
    assert!(report.contains(&format!("Answer 1 of {beside}.")), "{report}");
    working.finishes(&middle, 2);
    assert_eq!(working.task_of(&middle), "done");
}

#[test]
fn a_stop_at_the_top_ends_an_order_two_levels_down_also_before_it_is_saved() {
    for saved in [true, false] {
        let mut working = parent_on(HarnessKind::OpenCode, FULL);
        let chain = working.chain(&["fake", "fake"]);
        let [top, middle, low] = [0, 1, 2].map(|level| chain[level].clone());
        let given = working.gives_in_order(&low, "each", &[step("fake", "One", &[]), step("fake", "Two", &[1])]);
        let (first, _) = working.opens_child(&given[0], MODEL);
        working.finishes(&low, 1);
        working.finishes(&middle, 1);
        if !saved {
            let refuse =
                "CREATE TRIGGER refused BEFORE UPDATE OF stop_scope ON tasks BEGIN SELECT RAISE(ABORT,'full'); END;";
            working.pair.db.execute_batch(refuse).unwrap();
        }
        let reply = working.asks_to_stop(&top);
        assert_eq!(reply["reply"] == "ok", saved, "{reply}");
        working.pair.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: first.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        });
        working.rows_until(|working| working.turn_state(&first, 1) != "working");
        working.rows_until(|_| true);
        assert_eq!(working.child_in(&given[1]), "", "it started under a Stop");
        if !saved {
            working.pair.db.execute_batch("DROP TRIGGER refused").unwrap();
        }
        let state = "SELECT state FROM tasks WHERE id=?1";
        working.rows_until(|working| working.text(state, &given[1]) != "starting");
        assert_eq!(working.text(state, &given[1]), "stopped");
        assert_eq!(working.child_in(&given[1]), "");
    }
}

#[test]
fn work_that_waits_keeps_to_what_every_thread_above_allows_when_it_is_due() {
    let fits_no_more = "failed The parent’s access changed after this work was given. Give it again.";
    for (changed, becomes) in [("middle", fits_no_more), ("top", "stopped "), ("archived", "stopped ")] {
        let mut working = parent_on(HarnessKind::OpenCode, FULL);
        let top = working.parent.clone();
        let (middle, _) = working.child_of(&top, "middle", &assign("fake"));
        let reads = part(&asks("opencode", "files-only"), "One", &[]);
        let given = working.gives_in_order(&middle, "group", &[reads, step("fake", "Two", &[1])]);
        let (first, _) = working.opens_child(&given[0], FREE);
        working.finishes(&middle, 1);
        working.finishes(&top, 1);
        let reply = match changed {
            "middle" => working.choose_mode(&middle, "ask-first"),
            "top" => working.choose_mode(&top, "ask-first"),
            _ => person(&mut working.pair, &json!({"op":"archive","thread":top,"archived":true})),
        };
        assert_ne!(reply["reply"], "error", "{reply}");
        working.rows_until(|_| true);
        working.finishes(&first, 1);
        let state = "SELECT state||' '||COALESCE(error,'') FROM tasks WHERE id=?1";
        working.rows_until(|working| !working.text(state, &given[1]).starts_with("starting"));
        assert_eq!(working.text(state, &given[1]), becomes, "{changed}");
        assert_eq!(working.child_in(&given[1]), "", "{changed}");
    }
}

#[test]
fn an_order_under_an_interrupted_delegate_waits_until_the_person_resumes_it() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let (reader, _) = working.child_of(&top, "read", &asks("opencode", "files-only"));
    let part = |name, after: &[u32]| part(&assign("opencode"), name, after);
    let given = working.gives_in_order(&reader, "each", &[part("One", &[]), part("Two", &[1])]);
    let (first, _) = working.opens_child(&given[0], FREE);
    working.breaks_off(&reader, 1);
    let mut rows = working.finishes(&first, 1);
    rows.extend(working.rows_until(|_| true));
    let needs = rows.iter().rfind(|row| row["id"] == given[1].as_str()).unwrap();
    assert_eq!(
        (&needs["state"], &needs["needs"]),
        (&json!("starting"), &json!("decision"))
    );
    assert_eq!(working.listed_as_waiting(), std::slice::from_ref(&reader));
    working.sends_again(&top, &reader);
    working.opens(&reader, 2, FREE);
    let (_, brief) = working.opens_child(&given[1], FREE);
    assert!(brief.contains(&format!("Answer 1 of {first}.")), "{brief}");
    assert!(working.listed_as_waiting().is_empty());
}

#[test]
fn an_order_goes_on_once_the_person_sends_its_part_again_though_its_giver_cannot() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let (middle, _) = working.child_of(&top, "middle", &assign("fake"));
    let reads = |name, after: &[u32]| part(&asks("opencode", "files-only"), name, after);
    let given = working.gives_in_order(&middle, "group", &[reads("Find it", &[]), reads("Judge it", &[1])]);
    let (found, _) = working.opens_child(&given[0], FREE);
    working.breaks_off(&middle, 1);
    working.breaks_off(&found, 1);
    let row = working.row_of(&top, &middle);
    assert_eq!(row["state"], "interrupted", "{row}");
    working.sends_again(&middle, &found);
    working.opens(&found, 2, FREE);
    working.finishes(&found, 2);
    let (judged, brief) = working.opens_child(&given[1], FREE);
    assert!(brief.contains(&format!("Answer 2 of {found}.")), "{brief}");
    assert!(working.shows(&middle, &given[1]).get("needs").is_none());
    working.finishes(&judged, 1);
    working.opens(&middle, 2, MODEL);
    let report = working.prompt_in(&middle, 2).unwrap();
    for answer in [format!("Answer 2 of {found}."), format!("Answer 1 of {judged}.")] {
        assert!(report.contains(&answer), "{report}");
    }
}

#[test]
fn a_stop_that_names_the_turn_ends_what_a_delegate_left_behind_when_it_broke_off() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let chain = working.chain(&["fake", "fake"]);
    let [top, middle, low] = [0, 1, 2].map(|level| chain[level].clone());
    let given = working.gives_in_order(&low, "each", &[step("fake", "One", &[]), step("fake", "Two", &[1])]);
    let (first, _) = working.opens_child(&given[0], MODEL);
    working.breaks_off(&middle, 1);
    assert_eq!([&low, &first].map(|child| working.turn_state(child, 1)), ["working"; 2]);
    let reply = person(&mut working.pair, &json!({"op":"stop","thread":top,"turn":1}));
    assert_eq!(reply["reply"], "ok", "{reply}");
    let state = "SELECT state FROM tasks WHERE id=?1";
    assert_eq!(working.text(state, &given[1]), "stopped");
    for thread in [&top, &low, &first] {
        working.stops(thread, 1);
    }
    working.rows_until(|_| true);
    assert_eq!([&low, &first].map(|child| working.task_of(child)), ["stopped"; 2]);
    assert_eq!(working.child_in(&given[1]), "", "it started after the Stop");
    assert_eq!(working.branch(&top), (0, 0));
}

#[test]
fn an_independent_child_keeps_its_order_and_its_places() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let (middle, _) = working.child_of(&top, "middle", &assign("fake"));
    let given = working.gives_in_order(&middle, "each", &[step("fake", "One", &[]), step("fake", "Two", &[1])]);
    let (first, _) = working.opens_child(&given[0], MODEL);
    assert_eq!(working.branch(&top), (1, 3));
    let task = working.task_id(&middle);
    let promote = json!({"op":"promote","thread":middle,"task":task});
    let reply = person(&mut working.pair, &promote);
    assert_ne!(reply["reply"], "error", "{reply}");
    assert_eq!((working.branch(&top), working.branch(&middle)), ((0, 0), (2, 2)));
    assert_eq!(working.asks_to_stop(&top)["reply"], "ok");
    working.finishes(&first, 1);
    let (_, brief) = working.opens_child(&given[1], MODEL);
    assert!(brief.contains(&format!("Answer 1 of {first}.")), "{brief}");
}

#[test]
fn what_comes_after_a_task_is_told_the_files_of_every_level_below_it() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let mut last = step("fake", "Two", &[1]);
    last["files"] = json!(["below.rs"]);
    let given = working.gives_in_order(&top, "each", &[step("fake", "One", &[]), last]);
    let (first, _) = working.opens_child(&given[0], MODEL);
    let (below, _) = working.child_of(&first, "part", &assign("fake"));
    for (thread, file) in [(&first, "own.rs"), (&below, "below.rs")] {
        let path = std::path::Path::new(&working.pair.project).join(file);
        working.pair.harness.push_event(HarnessEvent::FilesEdited {
            thread_id: thread.clone(),
            paths: vec![path],
        });
    }
    let rows = working.rows_until(|_| true);
    assert!(rows.iter().all(|row| row.get("overlaps").is_none()), "{rows:?}");
    working.finishes(&first, 1);
    working.finishes(&below, 1);
    working.prompt_in(&first, 2).unwrap();
    working.finishes(&first, 2);
    let (_, brief) = working.opens_child(&given[1], MODEL);
    assert!(
        brief.contains("Answer 2 of") && brief.contains("own.rs") && brief.contains("below.rs"),
        "{brief}"
    );
    let calls = working.calls_tool(&top, "task_result", json!({"task":given[0]}));
    assert!(task_rows([]).is_empty() && calls["ok"] == true, "{calls}");
}

#[test]
fn an_order_starts_though_its_giver_ended_its_turn_while_a_helper_of_its_own_works_on() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let middle = working.chain(&["fake"])[1].clone();
    let given = working.gives_in_order(&middle, "group", &[step("fake", "One", &[]), step("fake", "Two", &[1])]);
    let (first, _) = working.opens_child(&given[0], MODEL);
    working.pair.selected(task_helper(&middle, "working"));
    working.finishes(&middle, 1);
    working.finishes(&first, 1);
    let (_, brief) = working.opens_child(&given[1], MODEL);
    assert!(brief.contains(&format!("Answer 1 of {first}.")), "{brief}");
}

#[test]
fn a_held_order_closes_and_frees_its_places_though_every_place_is_taken() {
    for full in ["parent", "branch"] {
        let mut working = parent_on(HarnessKind::OpenCode, FULL);
        let top = working.parent.clone();
        let parts = [reads("Find", &[]), reads("Judge", &[1]), reads("Sum up", &[2])];
        let given = working.gives_in_order(&top, "group", &parts);
        let (first, _) = working.opens_child(&given[0], FREE);
        working.breaks_off(&first, 1);
        let taken = if full == "parent" {
            working.child_of(&top, "beside", &assign("fake"));
            3
        } else {
            working.limits(3, 2);
            2
        };
        working.finishes(&top, 1);
        assert_eq!(working.branch(&top), (taken, taken), "{full}");
        let reply = working.brings_up(&top, &first);
        assert_eq!(reply["reply"], "ok", "{full} {reply}");
        assert_eq!(working.branch(&top), (taken - 2, taken - 2), "{full}");
        let report = working.prompt_in(&top, 2).unwrap();
        assert!(given.iter().all(|task| report.contains(task)), "{full} {report}");
        assert!(given[1..].iter().all(|task| working.child_in(task).is_empty()));
    }
}

fn reads(name: &str, after: &[u32]) -> Value {
    part(&asks("opencode", "files-only"), name, after)
}

fn reader_at(level: usize) -> (Working, String, String) {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    working.limits(4, 16);
    let top = working.parent.clone();
    let mut reader = top.clone();
    for _ in 0..level {
        reader = working.child_of(&reader, "read", &reads("Read", &[])).0;
    }
    (working, top, reader)
}

#[test]
fn a_reader_below_a_mode_lever_does_not_know_is_sent_nothing_until_it_is_known() {
    for (level, says) in [(1, "Check its mode in the parent thread"), (2, MODE_UNKNOWN)] {
        let (mut working, top, reader) = reader_at(level);
        working.finishes(&reader, 1);
        working.mode_becomes(&top, "mystery");
        assert_eq!(working.sends(&reader)["reply"], "sent");
        open_on(&mut working, &reader, &reader, READS, FREE);
        assert!(working.prompt_in(&reader, 2).is_none(), "{level}");
        let error = working.text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=2", &reader);
        assert!(error.contains(says), "{level} {error}");
        working.mode_becomes(&top, FULL);
        assert_eq!(working.sends(&reader)["reply"], "sent");
        working.opens(&reader, 3, FREE);
    }
}

#[test]
fn a_reader_below_a_mode_lever_does_not_know_gives_no_work_until_it_is_known() {
    for level in [1, 2] {
        let (mut working, top, reader) = reader_at(level);
        working.mode_becomes(&top, "mystery");
        refused(&working.passes_on(&reader, "late", &reads("Late", &[])), NOTHING_SENT);
        let listed = working.calls_tool(&reader, "delegate_targets", json!({"instance":"opencode"}));
        assert!(
            listed["text"]
                .as_str()
                .unwrap()
                .contains("can’t confirm this thread’s access"),
            "{level} {listed}"
        );
        working.mode_becomes(&top, FULL);
        working.child_of(&reader, "again", &reads("Late", &[]));
    }
}

#[test]
fn work_due_below_a_mode_lever_does_not_know_ends_unsent_and_can_be_given_again() {
    let order = [reads("Find", &[]), reads("Judge", &[1])];
    for level in [1, 2] {
        let (mut working, top, reader) = reader_at(level);
        let given = working.gives_in_order(&reader, "each", &order);
        let (first, _) = working.opens_child(&given[0], FREE);
        working.mode_becomes(&top, "mystery");
        working.finishes(&first, 1);
        let state = "SELECT state||' '||COALESCE(error,'') FROM tasks WHERE id=?1";
        working.rows_until(|working| !working.text(state, &given[1]).starts_with("starting"));
        let ended = working.text(state, &given[1]);
        assert_eq!(ended, format!("failed {NOTHING_SENT}"), "{level}");
        assert_eq!(working.child_in(&given[1]), "", "{level}");
        working.mode_becomes(&top, FULL);
        let mut again = request("each", &order);
        again["key"] = json!("again");
        let given = receipt(&working.calls_tool(&reader, "delegate", again));
        let [first, last] = [0, 1].map(|n| given["tasks"][n]["task"].as_str().unwrap().to_owned());
        let (first, _) = working.opens_child(&first, FREE);
        working.finishes(&first, 1);
        working.opens_child(&last, FREE);
    }
}

#[test]
fn work_that_broke_off_below_a_mode_lever_does_not_know_resumes_once_it_is_known() {
    for level in [1, 2] {
        let (mut working, top, reader) = reader_at(level);
        let (broken, _) = working.child_of(&reader, "broken", &reads("Find", &[]));
        working.breaks_off(&broken, 1);
        working.mode_becomes(&top, "mystery");
        let reply = working.asks_again(&reader, &broken);
        let refusal = reply["message"].as_str().unwrap_or_default();
        assert!(refusal.contains(MODE_UNKNOWN), "{level} {reply}");
        assert_eq!(working.task_of(&broken), "interrupted", "{level}");
        working.mode_becomes(&top, FULL);
        working.sends_again(&reader, &broken);
        working.opens(&broken, 2, FREE);
    }
}

#[test]
fn a_parent_that_waits_to_move_still_has_the_access_of_its_session_for_a_reader_below() {
    for (session, sent) in [(FULL, true), ("mystery", false)] {
        let (mut working, top, reader) = reader_at(2);
        working.finishes(&top, 1);
        working.finishes(&reader, 1);
        let choose = json!({"op":"set-model","thread":top,"instance":"codex","model":"gpt"});
        let reply = person(&mut working.pair, &choose);
        assert_eq!(reply["reply"], "model-set", "{reply}");
        assert_eq!(
            working.text("SELECT mode FROM threads WHERE id=?1", &top),
            "choose-access"
        );
        let before = "UPDATE threads SET pre_move_mode=?2 WHERE id=?1";
        working.pair.db.execute(before, [top.as_str(), session]).unwrap();
        assert_eq!(working.sends(&reader)["reply"], "sent");
        open_on(&mut working, &reader, &reader, READS, FREE);
        assert_eq!(working.prompt_in(&reader, 2).is_some(), sent, "{session}");
    }
}

#[test]
fn a_stop_two_levels_up_ends_a_copy_that_is_made_for_a_task_that_waits() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    std::fs::write(working.pair.project.join("text"), "original").unwrap();
    repository(&working.pair.project);
    let chain = working.chain(&["fake", "fake"]);
    let [top, low] = [0, 2].map(|level| chain[level].clone());
    let mut last = step("fake", "Two", &[1]);
    last["workspace"] = json!({"type":"copy"});
    let given = working.gives_in_order(&low, "each", &[step("fake", "One", &[]), last]);
    let (first, _) = working.opens_child(&given[0], MODEL);
    working.pair.service.hold_copies_for_test(true);
    working.finishes(&first, 1);
    working.rows_until(|working| working.pair.copies().len() == 1);
    assert_eq!(working.asks_to_stop(&top)["reply"], "ok");
    working.rows_until(|working| working.pair.copies().is_empty());
    working.pair.service.hold_copies_for_test(false);
    working.rows_until(|_| true);
    let state = "SELECT state FROM tasks WHERE id=?1";
    assert_eq!(working.text(state, &given[1]), "stopped");
    assert_eq!(working.child_in(&given[1]), "");
    assert_eq!(working.pair.count("project_copies"), 0);
}
