use super::asking::{FULL, asks, assign, by_person, parent_on, receipt, request};
use super::branches::{changes, task_rows};
use super::*;

const STILL_WAITS: &str = "Your answer to the parent still waits for the person";
const ITS_ANSWER_WAITS: &str = "The answer to this task waits for the person";

impl Working {
    pub(super) fn read_first(&self, children: &[&str]) -> String {
        let unread = children.iter().map(|child| self.task_id(child));
        let unread = unread.collect::<Vec<_>>().join(", ");
        format!(
            "Your answer to the parent that gave you this task waits for the person until you have read {unread} with task_result."
        )
    }

    pub(super) fn task_id(&self, child: &str) -> String {
        self.text("SELECT id FROM tasks WHERE child_thread=?1", child)
    }

    pub(super) fn breaks_off(&mut self, thread: &str, turn: u64) -> Vec<Value> {
        self.pair.harness.mark_exited(thread);
        self.rows_until(|working| {
            working.turn_state(thread, turn) != "working"
                && working.task_of(thread) != "working"
                && !working.comparing(thread, turn)
        })
    }

    pub(super) fn reads(&mut self, reader: &str, child: &str) -> (Value, Vec<Value>) {
        let task = self.task_id(child);
        let session = self.turn_to(reader);
        let call = tool(&self.pair, &session, "task_result", json!({"task":task}));
        let pair = &mut self.pair;
        let outcome = pair
            .service
            .handle_request_from(TOOL, false, true, Some(pair.peer), &call, &mut pair.log);
        let mut rows = task_rows(outcome.broadcasts);
        let mut reply = outcome.reply;
        let deadline = Instant::now() + LIMIT;
        while reply.is_none() {
            assert!(Instant::now() < deadline, "no result");
            let woken = pair.service.on_wake(&mut pair.log);
            rows.extend(task_rows(woken.broadcasts));
            let found = woken.replies.into_iter().find(|reply| reply.peer_id == TOOL);
            reply = found.map(|reply| reply.message);
        }
        rows.extend(self.rows_until(|_| true));
        (result(&reply.unwrap()), rows)
    }

    pub(super) fn heard(&self, thread: &str) -> String {
        let calls = self.pair.harness.calls();
        let said = calls.iter().filter_map(|call| match call {
            RecordedCall::Steer { thread_id, text, .. } if thread_id == thread => Some(text.as_str()),
            _ => None,
        });
        said.collect()
    }

    pub(super) fn listed_as_waiting(&mut self) -> Vec<String> {
        let list = by_person(&mut self.pair, &json!({"op":"list"}));
        let watch = by_person(&mut self.pair, &json!({"op":"watch"}));
        let threads = list["threads"].as_array().unwrap().iter();
        let waiting: Vec<_> = threads
            .filter(|thread| thread["waiting"] == true)
            .map(|thread| thread["thread"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(watch["waiting"], json!(waiting), "{watch}");
        waiting
    }

    pub(super) fn holding_results(&mut self) -> Vec<String> {
        let list = by_person(&mut self.pair, &json!({"op":"list"}));
        list["threads"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["result_on_hold"] == true)
            .map(|row| row["thread"].as_str().unwrap().to_owned())
            .collect()
    }

    fn gives_together(&mut self, giver: &str) -> [String; 2] {
        let mut group = request("together", &[assign("fake"), assign("fake")]);
        group["report"] = json!("group");
        let given = receipt(&self.calls_tool(giver, "delegate", group));
        [0, 1].map(|n| {
            let child = given["tasks"][n]["child"].as_str().unwrap().to_owned();
            self.opens(&child, 1, MODEL);
            child
        })
    }

    pub(super) fn brings_up(&mut self, parent: &str, child: &str) -> Value {
        let row = self.row_of(parent, child);
        let recover = json!({"op":"recover-tasks","thread":parent,"group":row["group"],
            "revision":row["recovery"]["revision"],"action":{"kind":"return-results"}});
        person(&mut self.pair, &recover)
    }
}

#[test]
fn an_interrupted_result_the_assigned_turn_read_does_not_keep_its_answer_from_the_parent() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let chain = working.chain(&["fake", "fake"]);
    let [top, middle, bottom] = [0, 1, 2].map(|level| chain[level].clone());
    let rows = working.breaks_off(&bottom, 1);
    assert!(changes(&rows, &middle).last().is_some_and(|row| row.2), "{rows:?}");
    let told = working.heard(&middle);
    assert!(told.contains(&working.read_first(&[&bottom])), "{told}");
    let (result, rows) = working.reads(&middle, &bottom);
    assert_eq!(
        (&result["state"], &result["note"]),
        (&json!("interrupted"), &Value::Null)
    );
    assert!(changes(&rows, &middle).last().is_some_and(|row| !row.2), "{rows:?}");
    working.finishes(&middle, 1);
    assert_eq!(working.task_of(&middle), "done");
    assert!(working.listed_as_waiting().is_empty());
    assert_eq!(working.holding_results(), std::slice::from_ref(&middle));
    let row = working.row_of(&middle, &bottom);
    assert_eq!(row["state"], "interrupted");
    assert!(matches!(
        row["recovery"]["state"].as_str(),
        Some("uncertain" | "unsent" | "held")
    ));
    working.finishes(&top, 1);
    let report = working.prompt_in(&top, 2).unwrap();
    assert!(report.contains(&format!("Answer 1 of {middle}.")), "{report}");

    assert_eq!(working.brings_up(&middle, &bottom)["reply"], "ok");
    assert!(working.holding_results().is_empty());
    let later = working.prompt_in(&middle, 2).unwrap();
    assert!(
        later.starts_with("Results for turn 1.") && !later.contains("Your answer"),
        "{later}"
    );
    working.finishes(&middle, 2);
    working.finishes(&top, 2);
    working.rows_until(|_| true);
    assert_eq!(working.task_of(&middle), "done");
    let turns = "SELECT CAST(max(turn_number) AS TEXT) FROM turns WHERE thread_id=?1";
    assert_eq!(working.text(turns, &top), "2");
}

fn visit_held_result(working: &mut Working, thread: &str, row: &Value, ended: bool) -> Value {
    let read = json!({"op":"decisions","version":1});
    let before = working.pair.harness.calls().len();
    let listed = by_person(&mut working.pair, &read);
    assert_eq!(listed, person(&mut working.pair, &read));
    assert_eq!(listed["decisions"].as_array().unwrap().len(), 1);
    let item = &listed["decisions"][0];
    let link = &item["link"];
    let kind = if ended { "review" } else { "recovery" };
    assert_eq!(item["origin"], "delegate");
    assert_eq!(
        *link,
        json!({"thread":thread,"turn":row["turn"],"target":{
        "kind":kind,"group":row["group"],"revision":row["recovery"]["revision"]}})
    );
    assert!(!listed.to_string().contains("Answer 2"));
    let visit = json!({"op":"open-decision","version":1,"link":link});
    assert_eq!(by_person(&mut working.pair, &visit)["code"], "unsupported");
    for (field, wrong) in [
        ("/link/thread", json!(working.parent)),
        ("/link/turn", json!(row["turn"].as_u64().unwrap() + 1)),
        ("/link/target/group", json!("other")),
        (
            "/link/target/revision",
            json!(row["recovery"]["revision"].as_u64().unwrap() + 1),
        ),
        ("/link/target/kind", json!(if ended { "recovery" } else { "review" })),
    ] {
        let mut stale = visit.clone();
        *stale.pointer_mut(field).unwrap() = wrong;
        let reply = person(&mut working.pair, &stale);
        assert_eq!(reply["reply"], "decision-source", "{field}");
        assert!(reply["source"].is_null(), "{field}");
    }
    let opened = person(&mut working.pair, &visit);
    assert_eq!(opened["link"], *link);
    assert_eq!(opened["source"]["thread"], thread);
    assert_eq!(working.pair.harness.calls().len(), before);
    visit
}

#[test]
fn work_brought_back_after_the_answer_waits_for_the_person_again_after_a_restart() {
    for ended in [false, true] {
        let mut working = parent_on(HarnessKind::OpenCode, FULL);
        let top = working.parent.clone();
        let (middle, _) = working.child_of(&top, "middle", &assign("fake"));
        let (bottom, _) = working.child_of(&middle, "bottom", &asks("opencode", "files-only"));
        working.breaks_off(&bottom, 1);
        working.reads(&middle, &bottom);
        working.finishes(&middle, 1);
        assert_eq!(working.task_of(&middle), "done");
        working.finishes(&top, 1);
        assert!(working.prompt_in(&top, 2).is_some());
        working.finishes(&top, 2);
        working.follows_up(&middle, 2);
        working.sends_again(&middle, &bottom);
        working.opens(&bottom, 2, "opencode/sample-free");
        if ended {
            working.finishes(&bottom, 2);
        }
        assert!(working.holding_results().is_empty());

        let mut working = working.restart_with_every_harness(HarnessKind::OpenCode);
        working.rows_until(|_| true);
        assert_eq!(working.holding_results(), std::slice::from_ref(&middle));
        assert!(working.listed_as_waiting().is_empty());
        let row = working.row_of(&middle, &bottom);
        let (state, recovery) = if ended {
            ("done", "held")
        } else {
            ("interrupted", "uncertain")
        };
        assert_eq!(
            (&row["state"], &row["recovery"]["state"]),
            (&json!(state), &json!(recovery)),
            "{row}"
        );
        let turns = "SELECT CAST(max(turn_number) AS TEXT) FROM turns WHERE thread_id=?1";
        assert_eq!(working.text(turns, &middle), "2");
        let visit = visit_held_result(&mut working, &middle, &row, ended);
        assert_eq!(working.brings_up(&middle, &bottom)["reply"], "ok");
        assert!(working.holding_results().is_empty());
        assert!(person(&mut working.pair, &visit)["source"].is_null());
        assert_eq!(
            by_person(&mut working.pair, &json!({"op":"decisions","version":1}))["decisions"],
            json!([])
        );
        let later = working.opens(&middle, 3, MODEL);
        assert!(later.contains(&working.task_id(&bottom)), "{later}");
        assert_eq!(later.contains(&format!("Answer 2 of {bottom}.")), ended, "{later}");
        assert!(!later.contains("Your answer"), "{later}");
        working.finishes(&middle, 3);
        working.rows_until(|_| true);
        assert_eq!(working.task_of(&middle), "done");
        assert_eq!(working.text(turns, &top), "2");
        assert!(working.holding_results().is_empty());
    }
}

#[test]
fn the_rest_of_a_group_comes_back_once_the_assigned_turn_read_what_was_interrupted_in_it() {
    for ends_later in [false, true] {
        let mut working = parent_on(HarnessKind::OpenCode, FULL);
        let top = working.parent.clone();
        let (middle, _) = working.child_of(&top, "middle", &assign("fake"));
        let [whole, broken] = working.gives_together(&middle);
        if !ends_later {
            working.finishes(&whole, 1);
        }
        working.breaks_off(&broken, 1);
        if ends_later {
            let told = working.heard(&middle);
            assert!(told.contains(&working.read_first(&[&broken])), "{told}");
        }
        assert_eq!(working.reads(&middle, &broken).0["note"], Value::Null);
        working.finishes(&middle, 1);
        assert_eq!(working.task_of(&middle), "working");
        assert!(working.listed_as_waiting().is_empty());
        if ends_later {
            working.finishes(&whole, 1);
        }
        let report = working.prompt_in(&middle, 2).unwrap();
        assert!(report.contains(&format!("Answer 1 of {whole}.")), "{report}");
        assert!(report.contains("Your answer now goes to the parent"), "{report}");
        working.finishes(&middle, 2);
        assert_eq!(working.task_of(&middle), "done");
        working.finishes(&top, 1);
        let report = working.prompt_in(&top, 2).unwrap();
        assert!(report.contains(&format!("Answer 2 of {middle}.")), "{report}");

        assert_eq!(working.brings_up(&middle, &broken)["reply"], "ok");
        let later = working.prompt_in(&middle, 3).unwrap();
        assert!(
            later.contains(&working.task_id(&broken))
                && !later.contains(&format!("Answer 1 of {whole}."))
                && !later.contains("Your answer"),
            "{later}"
        );
    }
}

#[test]
fn an_unread_interrupted_result_holds_the_answer_and_every_place_says_it_waits_for_the_person() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let chain = working.chain(&["fake", "fake", "fake"]);
    let [top, middle, low, bottom] = [0, 1, 2, 3].map(|level| chain[level].clone());
    working.breaks_off(&bottom, 1);
    assert!(working.listed_as_waiting().is_empty(), "its reader still works");
    working.finishes(&low, 1);
    assert_eq!(working.task_of(&low), "working");
    assert_eq!(working.listed_as_waiting(), std::slice::from_ref(&low));
    for (parent, child) in [(&top, &middle), (&middle, &low)] {
        let row = working.row_of(parent, child);
        assert_eq!(row["waiting"], true, "{row}");
    }
    let note = working.reads(&middle, &low).0["note"].clone();
    assert!(note.as_str().unwrap().starts_with(ITS_ANSWER_WAITS), "{note}");

    working.follows_up(&low, 2);
    let note = working.reads(&low, &bottom).0["note"].clone();
    assert!(note.as_str().unwrap().starts_with(STILL_WAITS), "{note}");
    working.finishes(&low, 2);
    assert_eq!(working.task_of(&low), "working");
    assert_eq!(working.listed_as_waiting(), std::slice::from_ref(&low));

    assert_eq!(working.brings_up(&low, &bottom)["reply"], "ok");
    assert!(
        working
            .prompt_in(&low, 3)
            .unwrap()
            .contains("Your answer now goes to the parent")
    );
    assert!(working.listed_as_waiting().is_empty());
    working.finishes(&low, 3);
    assert_eq!(working.task_of(&low), "done");
}

#[test]
fn a_report_says_the_answer_waits_when_only_interrupted_work_is_left_and_reading_it_there_ends_the_task() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    let (middle, _) = working.child_of(&top, "middle", &assign("fake"));
    let (broken, _) = working.child_of(&middle, "broken", &assign("fake"));
    let (whole, _) = working.child_of(&middle, "whole", &assign("fake"));
    working.finishes(&middle, 1);
    working.breaks_off(&broken, 1);
    working.finishes(&whole, 1);
    let report = working.prompt_in(&middle, 2).unwrap();
    assert!(report.contains(&working.read_first(&[&broken])), "{report}");
    working.reads(&middle, &broken);
    working.finishes(&middle, 2);
    assert_eq!(working.task_of(&middle), "done");
}

#[test]
fn a_session_is_sent_to_read_models_only_with_a_tool_it_has() {
    for reader in [false, true] {
        let mut working = parent_on(HarnessKind::OpenCode, FULL);
        let top = working.parent.clone();
        let given = if reader {
            asks("codex", "commands")
        } else {
            assign("fake")
        };
        let (child, _) = working.child_of(&top, "child", &given);
        working.finishes(&child, 1);
        working.pair.db.execute("DELETE FROM harness_catalogs", []).unwrap();
        let mut working = working.restart_with_every_harness(HarnessKind::OpenCode);
        let next = json!({"op":"send","thread":child,"text":"Go on"});
        assert_eq!(person(&mut working.pair, &next)["reply"], "sent");
        working.opens(&child, 2, given["model"].as_str().unwrap());
        let shared = crowbar_lever::mcp::tool_definitions();
        let shared: Vec<_> = shared
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        let offered = working.tool_names(&child);
        let has = |tool: &str| offered.iter().any(|name| name == tool) || !reader && shared.contains(&tool);
        assert!(shared.contains(&"list_harnesses"));
        let targets = working.calls_tool(&child, "delegate_targets", json!({}));
        let refused = working.passes_on(&child, "unread", &assign("claude"));
        for told in [targets, refused] {
            let text = told["text"].as_str().unwrap();
            assert!(text.contains("hasn’t read the Models"), "{told}");
            for tool in shared.iter().filter(|tool| tool.contains('_') && text.contains(*tool)) {
                assert!(has(tool), "{tool}: {told}");
            }
            assert_eq!(text.contains("list_harnesses"), !reader, "{told}");
        }
    }
}

#[test]
fn a_brief_is_sent_though_its_giver_ended_its_turn_while_a_helper_of_its_own_works_on() {
    for given in [assign("fake"), asks("codex", "commands")] {
        let mut working = parent_on(HarnessKind::OpenCode, FULL);
        let middle = working.chain(&["fake"])[1].clone();
        working.pair.selected(task_helper(&middle, "working"));
        let reply = working.passes_on(&middle, "last", &given);
        let child = receipt(&reply)["tasks"][0]["child"].as_str().unwrap().to_owned();
        working.finishes(&middle, 1);
        let brief = working.opens(&child, 1, given["model"].as_str().unwrap());
        assert!(brief.contains(given["brief"].as_str().unwrap()), "{brief}");
        let listed = working.calls_tool(&child, "delegate_targets", json!({}));
        assert_eq!(listed["ok"], true, "{listed}");
    }
}

#[test]
fn a_failure_after_the_person_resumes_an_interrupted_task_has_its_own_retry() {
    let mut work = parent_on(HarnessKind::OpenCode, FULL);
    let parent = work.parent.clone();
    let assignment = asks("opencode", "files-only");
    let chosen = json!({"op":"delegate","thread":parent,"turn":1,"key":"read","assignments":[assignment]});
    let first = by_person(&mut work.pair, &chosen);
    assert_eq!(first["reply"], "delegated", "{first}");
    let child = first["tasks"][0]["child"].as_str().unwrap();
    let model = assignment["model"].as_str().unwrap();
    work.opens(child, 1, model);
    work.finishes(&parent, 1);
    let mut work = work.restart_with_every_harness(HarnessKind::OpenCode);
    work.pair.harness.send_models_to_the_asker();
    work.pair.harness.take_calls();
    let read = json!({"op":"models","instance":"opencode","cwd":work.pair.project,"refresh":true});
    let probe = work
        .pair
        .service
        .handle_request(3, true, false, &read, &mut work.pair.log);
    assert!(probe.reply.is_none(), "{:?}", probe.reply);
    asking::answer_models_asked(&mut work.pair, model);
    let row = work.row_of(&parent, child);
    assert_eq!(row["state"], "interrupted", "{row}");
    let send = json!({"op":"send","thread":parent,"text":"Check the references."});
    let sent = by_person(&mut work.pair, &send);
    assert_eq!(sent["reply"], "sent", "{sent}");
    groups::open_on(&mut work, &parent, "main", FULL, MODEL);
    work.prompt_in(&parent, 2).unwrap();
    let mut replacement = assignment.clone();
    replacement["replaces_task"] = first["tasks"][0]["task"].clone();
    let retry = receipt(&work.passes_on(&parent, "retry", &replacement));
    assert_eq!(retry["tasks"][0]["access"], "files-only", "{retry}");
    work.sends_again(&parent, child);
    work.opens(child, 2, model);
    work.pair.selected(HarnessEvent::PromptFinished {
        thread_id: child.into(),
        turn: 2,
        outcome: TurnOutcome::Failed("No result".into()),
    });
    work.rows_until(|work| work.task_of(child) == "failed");
    work.finishes(&parent, 2);
    work.prompt_in(&parent, 3).unwrap();
    let call = tool(&work.pair, "main", "delegate", request("after-resume", &[replacement]));
    let attempt =
        work.pair
            .service
            .handle_request_from(TOOL, false, true, Some(work.pair.peer), &call, &mut work.pair.log);
    assert!(
        attempt.broadcasts.iter().all(|row| row.message["event"] != "request"),
        "An exact retry needed approval"
    );
    let retried = receipt(&attempt.reply.unwrap_or_else(|| work.pair.next()));
    assert_eq!(retried["tasks"][0]["access"], "files-only", "{retried}");
    let extra = tool(&work.pair, "main", "delegate", request("extra", &[assignment]));
    let card = asked(&mut work.pair, &extra);
    assert!(card["detail"].as_str().unwrap().contains("Requested:"), "{card}");
    assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
    refused(&work.pair.next(), "declined");
    assert_eq!(asking::tasks(&work.pair), 3);
}
