use super::after_start::recheck;
use super::asking::{
    CHILDREN, FULL, UNMATCHED, ask_before, asks, assign, by_person, fleet, offer_model, parent_on, receipt, request,
    serve_fleet, with,
};
use super::*;
use std::collections::BTreeSet;
use std::fs;

const COPY: &str = r#"{"type":"copy"}"#;
const STOPPED: &str = "The work was stopped before it began. No task was given and the project was left as it is.";

pub(super) fn own() -> Value {
    json!({"workspace":serde_json::from_str::<Value>(COPY).unwrap()})
}

pub(super) fn copying(fields: &Value) -> Value {
    let mut workspace = own();
    for (field, value) in fields.as_object().unwrap() {
        workspace["workspace"][field] = value.clone();
    }
    with("fake", &workspace)
}

pub(super) fn project(mode: &str) -> Pair {
    let pair = parent(mode);
    fs::write(pair.project.join("text"), "original").unwrap();
    pair
}

pub(super) fn working(pair: Pair) -> Working {
    Working {
        parent: pair.caller.clone(),
        child: String::new(),
        pair,
    }
}

impl Pair {
    pub(super) fn copies(&self) -> BTreeSet<String> {
        let Ok(found) = fs::read_dir(self._dir.0.join("state/copies")) else {
            return BTreeSet::new();
        };
        found
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    }

    pub(super) fn count(&self, table: &str) -> i64 {
        let count = format!("SELECT count(*) FROM {table}");
        self.db.query_row(&count, [], |row| row.get(0)).unwrap()
    }

    pub(super) fn begins(&mut self, arguments: Value) {
        let call = tool(self, "main", "delegate", arguments);
        let immediate = self.begin(&call);
        assert!(immediate.is_none(), "{immediate:?}");
    }

    pub(super) fn until(&mut self, what: &str, mut done: impl FnMut(&Self) -> bool) -> Vec<Value> {
        let deadline = Instant::now() + LIMIT;
        let mut told = Vec::new();
        while !done(self) {
            assert!(Instant::now() < deadline, "{what}");
            told.extend(self.wakes(1));
        }
        told
    }

    fn wakes(&mut self, times: usize) -> Vec<Value> {
        let mut told = Vec::new();
        for _ in 0..times {
            let woken = self.service.on_wake(&mut self.log).replies;
            told.extend(woken.into_iter().filter(|r| r.peer_id == TOOL).map(|r| r.message));
            std::thread::sleep(Duration::from_millis(1));
        }
        told
    }

    pub(super) fn nothing_left(&mut self) -> Vec<Value> {
        self.until("the copies go", |pair| {
            pair.count("project_copies") == 0 && pair.copies().is_empty()
        })
    }
}

#[test]
fn a_delegate_works_in_its_own_copy_and_the_receipt_and_the_row_name_it() {
    let mut pair = project(FULL);
    fs::write(pair.project.join(".env"), "secret").unwrap();
    let reply = pair.response(&tool(&pair, "main", "delegate", request("one", &[copying(&json!({}))])));
    let given = receipt(&reply);
    let child = given["tasks"][0]["child"].as_str().unwrap().to_owned();
    let copy = given["tasks"][0]["copy"].clone();
    let path = copy["copy_path"].as_str().unwrap().to_owned();
    assert_eq!(copy["copy_source"], json!(pair.project), "{given}");
    assert_eq!(
        copy["left_out"],
        json!(["1 item with a sensitive name (.env)"]),
        "{given}"
    );
    assert_eq!(fs::read_to_string(format!("{path}/text")).unwrap(), "original");
    assert_eq!(
        pair.copies(),
        BTreeSet::from([copy["copy_id"].as_str().unwrap().to_owned()])
    );

    let mut working = working(pair);
    working.child.clone_from(&child);
    let parent = working.parent.clone();
    let prompt = working.open(1, FULL).expect("the brief");
    assert!(prompt.starts_with("Check with fake."), "{prompt}");
    let calls = working.pair.harness.calls();
    let opened = calls.iter().any(
        |call| matches!(call, RecordedCall::EnsureSession { thread_id, cwd, .. } if *thread_id == child && *cwd == path),
    );
    assert!(opened, "{calls:?}");
    assert_eq!(working.text("SELECT cwd FROM threads WHERE id=?1", &child), path);
    assert_eq!(
        working.text("SELECT cwd FROM tasks WHERE child_thread=?1", &child),
        working.pair.project.to_str().unwrap()
    );
    let read = "SELECT json_type(copy,'$.read.at') FROM tasks WHERE child_thread=?1";
    assert_eq!(working.text(read, &child), "integer");

    let row = person(&mut working.pair, &json!({"op":"tasks","thread":parent}))["tasks"][0]["copy"].clone();
    assert_eq!((&row["copy_path"], row.get("left_out")), (&copy["copy_path"], None));
    let project = working.text("SELECT project_id FROM threads WHERE id=?1", &parent);
    let mut listed = |id: Option<&Value>| {
        let mut list = json!({"op":"project-copies","project":project});
        if let Some(id) = id {
            list["id"] = id.clone();
        }
        by_person(&mut working.pair, &list)["copies"].as_array().unwrap().len()
    };
    assert_eq!((listed(None), listed(Some(&copy["copy_id"]))), (0, 1));
    working.end(&child, 1);
    assert_eq!(working.promote()["reply"], "ok");
    let list = json!({"op":"project-copies","project":project});
    assert_eq!(
        by_person(&mut working.pair, &list)["copies"][0]["copy"]["id"],
        copy["copy_id"]
    );
}

pub(super) fn repository(root: &std::path::Path) -> String {
    let repo = git2::Repository::init(root).unwrap();
    repo.set_head("refs/heads/main").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("text")).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let author = git2::Signature::now("Test", "test@example.org").unwrap();
    repo.commit(Some("HEAD"), &author, &author, "first", &tree, &[])
        .unwrap()
        .to_string()
}

const INDEX_LOCK: &str = ".git/index.lock";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Asked,
    Copying,
    BetweenTwo,
    Copied,
    CheckingAgain,
    Recorded,
}

impl Step {
    fn reach(self) -> (Pair, Vec<Value>) {
        let mut pair = project(FULL);
        repository(&pair.project);
        if self == Self::BetweenTwo {
            fs::write(pair.project.join(INDEX_LOCK), "").unwrap();
        }
        let idle = pair.service.wait_poll_fds().len();
        let quick = copying(&json!({"start":{"revision":"HEAD"}}));
        pair.begins(request("work", &[quick, copying(&json!({}))]));
        let published = |pair: &Pair| pair.copies().iter().filter(|name| !name.starts_with('.')).count();
        let told = match self {
            Self::Asked => Vec::new(),
            Self::Copying => pair.until("a copy begins", |pair| !pair.copies().is_empty()),
            Self::BetweenTwo => pair.until("one copy is made", |pair| published(pair) == 1),
            Self::Copied => pair.until("both copies are made", |pair| published(pair) == 2),
            Self::CheckingAgain => pair.until("the second check", |pair| {
                published(pair) == 2 && pair.service.wait_poll_fds().len() <= idle + 1
            }),
            Self::Recorded => vec![pair.next()],
        };
        (pair, told)
    }
}

const ENDS: [&str; 5] = ["stop", "stop everything", "archive", "the turn ends", "the caller goes"];

fn end(pair: &mut Pair, how: &str) {
    let thread = pair.caller.clone();
    match how {
        "stop" => assert_eq!(by_person(pair, &json!({"op":"stop","thread":thread}))["reply"], "ok"),
        "stop everything" => assert_eq!(by_person(pair, &json!({"op":"stop-all"}))["reply"], "ok"),
        "archive" => {
            let archive = json!({"op":"archive","thread":thread,"archived":true});
            assert_eq!(by_person(pair, &archive)["reply"], "archived");
        }
        "the turn ends" => finish_turn(&mut pair.service, &pair.harness, &mut pair.log, &thread, 1),
        _ => pair.service.on_peer_gone(TOOL),
    }
}

#[test]
fn work_that_ends_before_its_copies_are_made_leaves_no_task_and_no_copy_and_gets_one_answer() {
    ends_before_it_is_recorded(&[Step::Asked, Step::Copying, Step::BetweenTwo]);
}

#[test]
fn work_that_ends_before_it_is_recorded_leaves_no_task_and_no_copy_and_gets_one_answer() {
    ends_before_it_is_recorded(&[Step::Copied, Step::CheckingAgain]);
}

fn ends_before_it_is_recorded(steps: &[Step]) {
    for &step in steps {
        for how in ENDS {
            let (mut pair, mut told) = step.reach();
            assert!(told.is_empty(), "{step:?} {how}: {told:?}");
            end(&mut pair, how);
            told.extend(pair.nothing_left());
            let deadline = Instant::now() + LIMIT;
            while told.is_empty() && how != "the caller goes" {
                assert!(Instant::now() < deadline, "{step:?} {how}: no answer");
                told.extend(pair.wakes(1));
            }
            told.extend(pair.wakes(5));
            assert_eq!(pair.count("task_groups"), 0, "{step:?} {how}");
            assert_eq!(pair.count("threads"), 2, "{step:?} {how}");
            assert_eq!(fs::read_to_string(pair.project.join("text")).unwrap(), "original");
            if how == "the caller goes" {
                assert!(told.is_empty(), "{step:?} {how}: {told:?}");
                if step == Step::BetweenTwo {
                    fs::remove_file(pair.project.join(INDEX_LOCK)).unwrap();
                }
                let again = tool(&pair, "main", "delegate", request("work", &[copying(&json!({}))]));
                receipt(&pair.response(&again));
            } else {
                assert_eq!(told.len(), 1, "{step:?} {how}: {told:?}");
                if step == Step::Asked {
                    assert!(!told[0]["ok"].as_bool().unwrap_or(false), "{how}: {told:?}");
                } else {
                    refused(&told[0], STOPPED);
                }
            }
        }
    }
}

#[test]
fn work_that_ends_after_it_is_recorded_keeps_every_copy_a_task_was_given() {
    for how in ENDS {
        let (mut pair, told) = Step::Recorded.reach();
        let given = receipt(&told[0]);
        end(&mut pair, how);
        pair.wakes(20);
        let copies = given["tasks"].as_array().unwrap().iter();
        let copies: BTreeSet<_> = copies
            .map(|task| task["copy"]["copy_id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(pair.copies(), copies, "{how}");
        assert_eq!(pair.count("tasks"), 2, "{how}");
    }
}

#[test]
fn a_restart_removes_the_copies_no_task_was_given_and_keeps_the_others() {
    for step in [
        Step::Copying,
        Step::BetweenTwo,
        Step::Copied,
        Step::CheckingAgain,
        Step::Recorded,
    ] {
        let (pair, _) = step.reach();
        let mut working = working(pair).restart();
        let pair = &mut working.pair;
        pair.service.clear_unfinished_copies(&mut pair.log);
        if step == Step::Recorded {
            assert_eq!((pair.count("tasks"), pair.copies().len()), (2, 2));
            assert_eq!(pair.count("project_copies"), 2);
        } else {
            let deadline = Instant::now() + LIMIT;
            while pair.count("project_copies") > 0 || !pair.copies().is_empty() {
                assert!(Instant::now() < deadline, "{step:?}: unfinished copies are left");
                pair.wakes(1);
                pair.service.clear_unfinished_copies(&mut pair.log);
            }
            assert_eq!((pair.count("tasks"), pair.count("threads")), (0, 2), "{step:?}");
        }
        assert!(
            !pair
                .harness
                .calls()
                .iter()
                .any(|call| matches!(call, RecordedCall::SendPrompt { .. })),
            "{step:?}"
        );
    }
}

const PREPARING: &str = "This work is already being prepared.";
const OTHER: u64 = 45;

impl Pair {
    fn asks_as(&mut self, peer: u64, call: &Value) -> Value {
        let outcome = self
            .service
            .handle_request_from(peer, false, true, Some(self.peer), call, &mut self.log);
        outcome
            .reply
            .unwrap_or_else(|| project_reply(&mut self.service, &mut self.log, peer))
    }

    fn capacity(&mut self) -> (u64, u64) {
        let query = json!({"op":"delegate-targets","thread":self.caller});
        let asked = self.service.handle_request(PERSON, true, false, &query, &mut self.log);
        assert!(asked.reply.is_none(), "{:?}", asked.reply);
        let deadline = Instant::now() + LIMIT;
        loop {
            let woken = self.service.on_wake(&mut self.log).replies;
            if let Some(reply) = woken.into_iter().find(|reply| reply.peer_id == PERSON) {
                let capacity = &reply.message["capacity"];
                let number = |field: &str| capacity[field].as_u64().unwrap_or_else(|| panic!("{capacity}"));
                return (number("active"), number("available"));
            }
            assert!(Instant::now() < deadline);
        }
    }
}

fn held_open(pair: &mut Pair, session: &str, key: &str, members: usize) {
    pair.service.hold_copies_for_test(true);
    let call = tool(
        pair,
        session,
        "delegate",
        request(key, &vec![copying(&json!({})); members]),
    );
    let immediate = pair.begin(&call);
    assert!(immediate.is_none(), "{immediate:?}");
    let told = pair.until("a copy begins", |pair| !pair.copies().is_empty());
    assert!(told.is_empty(), "{told:?}");
}

fn preparing_chosen_copy() -> Pair {
    let mut pair = project(FULL);
    repository(&pair.project);
    let named = json!({"access":"parent","instance":"fake","name":"Fake","model":MODEL,"effort":"high"});
    pair.db
        .execute(
            "UPDATE turns SET delegate=?1 WHERE thread_id=?2",
            (named.to_string(), &pair.caller),
        )
        .unwrap();
    held_open(&mut pair, "main", "chosen", 1);
    assert_eq!(pair.count("tasks"), 0);
    pair
}

fn starts_chosen_copy(pair: &mut Pair, expected_tasks: i64) {
    pair.service.hold_copies_for_test(false);
    let first = receipt(&pair.next());
    assert_eq!(first["key"], "chosen", "{first}");
    assert!(first["tasks"][0]["copy"]["copy_id"].is_string(), "{first}");
    assert_eq!(pair.count("tasks"), expected_tasks);
}

#[test]
fn a_chosen_copy_still_starts_when_the_person_accepts_or_declines_additional_work() {
    for answer in ["no", "once"] {
        let mut pair = preparing_chosen_copy();
        let call = tool(&pair, "main", "delegate", request("extra", &[assign("fake")]));
        let outcome = pair
            .service
            .handle_request_from(OTHER, false, true, Some(pair.peer), &call, &mut pair.log);
        assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
        let card = outcome
            .broadcasts
            .into_iter()
            .find(|event| event.message["event"] == "request")
            .unwrap()
            .message;
        assert!(
            card["detail"].as_str().unwrap().contains("additional assignment"),
            "{card}"
        );
        assert_eq!(pair.answer(&card, answer)["reply"], "ok");
        let reply = project_reply(&mut pair.service, &mut pair.log, OTHER);
        assert_eq!(reply["ok"], answer == "once", "{reply}");
        starts_chosen_copy(&mut pair, 1 + i64::from(answer == "once"));
    }
}

#[test]
fn a_chosen_copy_still_starts_when_the_person_gives_other_work_directly() {
    let mut pair = preparing_chosen_copy();
    let mine = json!({"op":"delegate","thread":pair.caller,"turn":1,"key":"mine","assignments":[assign("fake")]});
    let given = by_person(&mut pair, &mine);
    assert!(given["tasks"][0]["child"].is_string(), "{given}");
    starts_chosen_copy(&mut pair, 2);
}

#[test]
fn a_chosen_copy_is_removed_when_the_choice_no_longer_stands() {
    let mut pair = preparing_chosen_copy();
    pair.db
        .execute("UPDATE turns SET delegate=NULL WHERE thread_id=?1", [&pair.caller])
        .unwrap();
    pair.service.hold_copies_for_test(false);
    refused(
        &pair.next(),
        "Lever couldn’t confirm the person’s choice of delegate. Nothing was sent. Give the work again.",
    );
    pair.nothing_left();
    assert_eq!(pair.count("tasks"), 0);
}

#[test]
fn a_copy_that_fails_refuses_its_assignment_and_what_comes_after_it_and_the_others_start() {
    let mut pair = project(FULL);
    repository(&pair.project);
    let unknown = "0".repeat(40);
    let mut after = with("fake", &json!({"after":[1]}));
    after["brief"] = json!("Go on from it.");
    let members = [
        copying(&json!({"compare_with":unknown})),
        with("fake", &json!({})),
        after,
    ];
    let given = receipt(&pair.response(&tool(&pair, "main", "delegate", request("three", &members))));
    let refusal = given["tasks"][0]["refusal"].as_str().unwrap();
    assert!(
        refusal.starts_with("A copy could not be made. Commit 0000000") && refusal.ends_with(" Nothing was sent."),
        "{given}"
    );
    assert!(given["tasks"][1]["child"].is_string(), "{given}");
    assert!(given["tasks"][1].get("copy").is_none(), "{given}");
    assert_eq!(
        given["tasks"][2]["refusal"],
        "It waits for assignment 1, which can’t start."
    );
    pair.nothing_left();

    let alone = pair.response(&tool(&pair, "main", "delegate", request("alone", &members[..1])));
    refused(&alone, "A copy could not be made. Commit 0000000");
    assert_eq!((pair.count("task_groups"), pair.count("tasks")), (1, 3));
}

#[test]
fn a_place_opening_while_the_first_copy_is_made_keeps_the_second_assignment() {
    let mut pair = project(FULL);
    repository(&pair.project);
    let set = json!({"op":"set-delegation","expected":{},"delegation":{"per_project":2}});
    assert_eq!(by_person(&mut pair, &set)["reply"], "ok");
    let started = receipt(&pair.response(&tool(&pair, "main", "delegate", request("before", &[assign("fake")]))));
    let child = started["tasks"][0]["child"].as_str().unwrap().to_owned();
    let mut working = working(pair);
    working.child.clone_from(&child);
    working.open(1, FULL).unwrap();
    held_open(&mut working.pair, "main", "both", 2);
    assert_eq!(working.pair.copies().len(), 1);
    working.end(&child, 1);
    let pair = &mut working.pair;
    pair.service.hold_copies_for_test(false);
    let given = receipt(&pair.next());
    let tasks = given["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 2);
    assert!(
        tasks
            .iter()
            .all(|task| task["task"].is_string() && task.get("refusal").is_none()),
        "{given}"
    );
    let second = tasks[1]["task"].as_str().unwrap();
    pair.until("the deferred copy also starts", |pair| {
        pair.count("tasks WHERE child_thread IS NOT NULL") == 3
    });
    let same = tool(
        pair,
        "main",
        "delegate",
        request("both", &[copying(&json!({})), copying(&json!({}))]),
    );
    let again = receipt(&pair.response(&same));
    assert_eq!(again["tasks"][1]["task"], second);
    let ids = [0, 1].map(|n| again["tasks"][n]["copy"]["copy_id"].as_str().unwrap());
    assert_ne!(ids[0], ids[1]);
    assert_eq!(pair.count("project_copies"), 2);
    assert_eq!(pair.count("tasks"), 3);
}

#[test]
fn what_changes_while_copies_are_made_refuses_the_work_and_removes_them() {
    type Change = fn(&mut Pair);
    let changes: [(&str, Change); 4] = [
        ("The parent has to ask before work like this starts now.", ask_before),
        (
            "The parent, its access or the folder changed before the work could start.",
            |pair| {
                pair.harness.set_session_mode("main", "ask-first");
                pair.selected(HarnessEvent::CatalogUpdated {
                    thread_id: pair.caller.clone(),
                    catalog: None,
                    current_model: None,
                    current_mode: Some("ask-first".into()),
                    effort_changed: false,
                });
            },
        ),
        ("No harness can take this task right now.", |pair| {
            let rules = json!([{"folder":pair.project,"allowed":[]}]);
            let set = json!({"op":"set-project-delegation","expected":[],"projects":rules});
            assert_eq!(by_person(pair, &set)["reply"], "ok");
        }),
        (
            "A copy could not be made. The copy, its Git branch or its original folder",
            |pair| {
                let copy = pair.copies().pop_first().unwrap();
                let copies = pair._dir.0.join("state/copies");
                fs::rename(copies.join(&copy), pair._dir.0.join("aside")).unwrap();
                fs::create_dir(copies.join(&copy)).unwrap();
            },
        ),
    ];
    for (at, (says, change)) in changes.into_iter().enumerate() {
        let mut pair = project(FULL);
        repository(&pair.project);
        pair.service.hold_copies_for_test(true);
        pair.begins(request("work", &[copying(&json!({}))]));
        assert!(pair.until("a copy begins", |pair| !pair.copies().is_empty()).is_empty());
        if at < 3 {
            change(&mut pair);
            pair.service.hold_copies_for_test(false);
        } else {
            pair.service.hold_copies_for_test(false);
            let saved = |pair: &Pair| pair.count("project_copies") == 1;
            assert!(pair.until("the copy is saved", saved).is_empty());
            let deadline = Instant::now() + LIMIT;
            while !pair.copies().iter().any(|name| !name.starts_with('.')) {
                assert!(Instant::now() < deadline, "the copy is not published");
                std::thread::sleep(Duration::from_millis(1));
            }
            change(&mut pair);
        }
        refused(&pair.next(), says);
        assert_eq!((pair.count("tasks"), pair.count("threads")), (0, 2), "{at}");
        if at < 3 {
            pair.nothing_left();
        } else {
            pair.until("the copy is free", |pair| {
                pair.count("project_copies WHERE setup IS NULL") == 1
            });
            assert_eq!(pair.copies().len(), 1);
        }
    }
}

#[test]
fn copies_being_made_hold_the_places_of_their_delegates_until_the_work_starts_or_ends() {
    let mut pair = project(FULL);
    repository(&pair.project);
    let first = receipt(&pair.response(&tool(
        &pair,
        "main",
        "delegate",
        request("before", &[with("fake", &json!({}))]),
    )));
    let child = first["tasks"][0]["child"].as_str().unwrap().to_owned();
    let mut working = working(pair);
    working.child.clone_from(&child);
    working.open(1, FULL).unwrap();
    working.end(&child, 1);
    let pair = &mut working.pair;
    assert_eq!(pair.capacity(), (0, 3));

    held_open(pair, "main", "work", 3);
    assert_eq!(pair.capacity(), (3, 0));
    let same = tool(pair, "main", "delegate", request("work", &vec![copying(&json!({})); 3]));
    refused(&pair.asks_as(OTHER, &same), PREPARING);
    let changed = tool(pair, "main", "delegate", request("work", &[copying(&json!({}))]));
    refused(
        &pair.asks_as(OTHER, &changed),
        "That key already identifies a different task",
    );
    let another = tool(pair, "main", "delegate", request("another", &[copying(&json!({}))]));
    refused(&pair.asks_as(OTHER, &another), "This parent has 0 of 3 places free.");
    assert_eq!(
        pair.count("project_copies") + pair.copies().len() as i64,
        3 + pair.count("project_copies")
    );
    let follow_up = json!({"op":"send","thread":child,"text":"Go on."});
    let held = by_person(pair, &follow_up);
    assert!(
        held["message"].as_str().unwrap().contains("three other delegates"),
        "{held}"
    );

    assert_eq!(pair.count("project_copies"), 0, "the copies were made too soon");
    pair.service.on_peer_gone(TOOL);
    pair.service.hold_copies_for_test(false);
    assert_eq!(pair.capacity(), (0, 3));
    let work = tool(pair, "main", "delegate", request("work", &vec![copying(&json!({})); 3]));
    let given = receipt(&pair.response(&work));
    assert_eq!(pair.capacity(), (3, 0));
    assert_eq!(receipt(&pair.response(&work)), given, "a retry gives the same receipt");
    pair.until("the first copies go", |pair| pair.copies().len() == 3);
    assert_eq!(pair.count("project_copies"), 3);
}

#[test]
fn places_held_for_copies_count_for_the_whole_branch() {
    let mut top = working(project(FULL));
    repository(&top.pair.project);
    top.limits(3, 4);
    let parent = top.parent.clone();
    let (child, _) = top.child_of(&parent, "first", &with("fake", &json!({})));
    top.turn_to(&parent);
    held_open(&mut top.pair, "main", "work", 2);
    top.turn_to(&child);
    let two = request("two", &vec![with("fake", &json!({})); 2]);
    let call = tool(&top.pair, &child, "delegate", two);
    refused(
        &top.pair.asks_as(OTHER, &call),
        "Lever Settings allow 4 delegates at once under one thread, and 3 are working or waiting to start.",
    );
    let one = tool(
        &top.pair,
        &child,
        "delegate",
        request("one", &[with("fake", &json!({}))]),
    );
    receipt(&top.pair.asks_as(OTHER, &one));
}

impl Working {
    pub(super) fn copy_of(&self, child: &str) -> (String, String) {
        let saved = self.text(
            "SELECT copy FROM tasks WHERE child_thread=?1 ORDER BY child_turn DESC LIMIT 1",
            child,
        );
        let saved: Value = serde_json::from_str(&saved).unwrap_or_else(|_| panic!("{child} has no copy: {saved}"));
        let field = |name: &str| saved[name].as_str().unwrap().to_owned();
        (field("copy_id"), field("copy_path"))
    }

    pub(super) fn done(&mut self, child: &str, turn: u64) {
        self.finishes(child, turn);
        self.rows_until(|working| working.task_of(child) == "done" && !working.comparing(child, turn));
    }

    pub(super) fn opened_in(&self, child: &str, turn: u64) -> Vec<String> {
        let calls = self.pair.harness.calls();
        let opened = calls.iter().filter_map(|call| match call {
            RecordedCall::EnsureSession {
                thread_id,
                turn: at,
                cwd,
                ..
            } if thread_id == child && *at == turn => Some(cwd.clone()),
            _ => None,
        });
        opened.collect()
    }
}

#[test]
fn a_child_goes_on_in_its_own_copy_each_time_and_takes_nothing_once_the_copy_is_gone() {
    let mut working = working(project(FULL));
    let parent = working.parent.clone();
    let (child, _) = working.child_of(&parent, "first", &copying(&json!({})));
    let (id, path) = working.copy_of(&child);
    working.done(&child, 1);
    let again = |key: &str| request(key, &[with("fake", &json!({"continue_child":child}))]);
    for turn in [2, 3] {
        working.pair.harness.mark_exited(&child);
        working.pair.service.on_harness_readable(&mut working.pair.log);
        working.pair.wakes(3);
        working.pair.harness.take_calls();
        let reply = working.calls_tool(&parent, "delegate", again(&format!("turn {turn}")));
        let given = receipt(&reply);
        assert_eq!(given["tasks"][0]["child"], json!(child), "{given}");
        assert_eq!(given["tasks"][0]["copy"]["copy_id"], json!(id), "{given}");
        working.opens(&child, turn, MODEL);
        assert_eq!(working.opened_in(&child, turn), [path.as_str()]);
        assert_eq!(working.copy_of(&child), (id.clone(), path.clone()));
        working.done(&child, turn);
    }
    let before = working.pair.count("task_groups");
    fs::rename(&path, format!("{path}-moved")).unwrap();
    let reply = working.calls_tool(&parent, "delegate", again("gone"));
    refused(
        &reply,
        "The copy, its Git branch or its original folder is unavailable or changed.",
    );
    assert_eq!(working.pair.count("task_groups"), before);
    fs::rename(format!("{path}-moved"), &path).unwrap();
    let saved = "SELECT folder_fingerprint FROM thread_launches WHERE thread=?1";
    let mut folders: Vec<u8> = working.pair.db.query_row(saved, [&child], |row| row.get(0)).unwrap();
    *folders.last_mut().unwrap() ^= 1;
    let elsewhere = "UPDATE thread_launches SET folder_fingerprint=?2 WHERE thread=?1";
    working.pair.db.execute(elsewhere, (&child, &folders)).unwrap();
    let reply = working.calls_tool(&parent, "delegate", again("elsewhere"));
    refused(
        &reply,
        "The copy, its Git branch or its original folder is unavailable or changed.",
    );
    assert_eq!(working.pair.count("task_groups"), before);
}

#[test]
fn a_delegate_in_its_own_copy_gives_work_there_or_in_a_copy_of_it() {
    let mut top = working(project(FULL));
    let parent = top.parent.clone();
    let project = top.pair.project.clone();
    let (first, _) = top.child_of(&parent, "first", &copying(&json!({})));
    let (first_id, first_path) = top.copy_of(&first);
    fs::write(format!("{first_path}/text"), "changed in the copy").unwrap();

    let (shares, _) = top.child_of(&first, "shares", &with("fake", &json!({})));
    assert_eq!(top.text("SELECT cwd FROM threads WHERE id=?1", &shares), first_path);
    assert_eq!(top.text("SELECT copy FROM tasks WHERE child_thread=?1", &shares), "");

    let (second, brief) = top.child_of(&first, "copy", &copying(&json!({})));
    let of = format!(
        "your own copy of \"{first_path}\", which is itself a copy of \"{}\", made from",
        project.display()
    );
    assert!(brief.contains(&of), "{of}: {brief}");
    let (second_id, second_path) = top.copy_of(&second);
    assert_ne!(first_id, second_id);
    assert_eq!(top.opened_in(&second, 1), [second_path.as_str()]);
    let read = |folder: &str| fs::read_to_string(format!("{folder}/text")).unwrap();
    assert_eq!(read(&second_path), "changed in the copy");
    assert_eq!(read(project.to_str().unwrap()), "original");
    assert_eq!(
        top.text("SELECT cwd FROM tasks WHERE child_thread=?1", &second),
        first_path
    );
    let of = top.text("SELECT details FROM project_copies WHERE id=?1", &second_id);
    let of: Value = serde_json::from_str(&of).unwrap();
    assert_eq!(of["source"]["path"], json!(project));
    let from: Vec<_> = of["from"]
        .as_array()
        .unwrap()
        .iter()
        .map(|folder| &folder["path"])
        .collect();
    assert_eq!(from, [&json!(project), &json!(first_path)]);

    let rules = json!([{"folder":project,"allowed":[]}]);
    let set = json!({"op":"set-project-delegation","expected":[],"projects":rules});
    assert_eq!(by_person(&mut top.pair, &set)["reply"], "ok");
    let reply = top.calls_tool(&second, "delegate", request("not here", &[copying(&json!({}))]));
    refused(&reply, "No harness can take this task right now.");
}

fn commit_fix(project: &std::path::Path) -> String {
    let repo = git2::Repository::open(project).unwrap();
    let parent = repo.head().unwrap().peel_to_commit().unwrap();
    let author = git2::Signature::now("Test", "test@example.org").unwrap();
    fs::write(project.join("text"), "fixed").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("text")).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    repo.commit(Some("HEAD"), &author, &author, "fix", &tree, &[&parent])
        .unwrap()
        .to_string()
}

fn shared_user(working: &mut Working, child: &str) -> String {
    let (user, _) = working.child_of(child, "shared", &assign("fake"));
    working.finishes(&user, 1);
    working.finishes(child, 1);
    assert!(working.prompt_in(child, 2).is_some());
    working.done(child, 2);
    user
}

fn pending_review(shared: bool) -> (Working, PathBuf, usize) {
    let mut working = working(project(FULL));
    let base = repository(&working.pair.project);
    let parent = working.parent.clone();
    let (child, _) = working.child_of(&parent, "first", &copying(&json!({"compare_with":base})));
    let (_, path) = working.copy_of(&child);
    let path = PathBuf::from(path);
    let user = if shared {
        shared_user(&mut working, &child)
    } else {
        working.done(&child, 1);
        child.clone()
    };
    working.turn_to(&parent);
    working.child = user;
    let pair = &mut working.pair;
    let fix = commit_fix(&pair.project);
    let mut task = copying(&json!({"start":{"revision":fix}}));
    task["continue_child"] = json!(child);
    fs::write(pair.project.join(INDEX_LOCK), "").unwrap();
    let idle = pair.service.wait_poll_fds().len();
    pair.begins(request("again", &[task, copying(&json!({}))]));
    assert!(
        pair.until("the review is installed", |_| path
            .join(".git/refs/lever-previous")
            .exists())
            .is_empty()
    );
    assert!(pair.wakes(2).is_empty());
    assert_eq!(fs::read(path.join("text")).unwrap(), b"fixed");
    assert_eq!(pair.count("tasks"), 1 + i64::from(shared));
    (working, path, idle)
}

#[test]
fn an_unsettled_review_refuses_a_recheck_and_an_ordinary_message() {
    let (mut working, path, idle) = pending_review(false);
    let check = recheck(&mut working);
    assert_eq!(check["reply"], "error", "{check}");
    let send = json!({"op":"send","thread":working.child,"text":"Go on."});
    let reply = person(&mut working.pair, &send);
    assert_eq!(reply["reply"], "error", "{reply}");
    working.pair.service.on_peer_gone(TOOL);
    working.pair.until("the update rolls back", |pair| {
        pair.service.wait_poll_fds().len() <= idle && !path.join(INDEX_LOCK).exists()
    });
    assert_eq!(fs::read(path.join("text")).unwrap(), b"original");
    fs::remove_file(working.pair.project.join(INDEX_LOCK)).unwrap();
    let allowed = recheck(&mut working);
    assert_eq!(allowed["reply"], "sent", "{allowed}");
}

#[test]
fn a_new_thread_cannot_start_directly_in_an_unsettled_review_folder() {
    let (mut working, path, _) = pending_review(false);
    for cwd in [&path, &path.join(".git")] {
        let send = json!({"op":"send","text":"Read the files","cwd":cwd,"mode":FULL,"instance":"fake"});
        let reply = by_person(&mut working.pair, &send);
        assert_eq!(reply["reply"], "error", "{reply}");
    }
    working.pair.service.shutdown(&mut working.pair.log).unwrap();
    assert_eq!(fs::read(path.join("text")).unwrap(), b"original");
}

#[test]
fn a_fresh_assignment_from_the_person_cannot_start_in_a_review_awaiting_acceptance() {
    let (mut working, path, idle) = pending_review(false);
    let assignment = with("fake", &json!({"workspace":{"type":"root"}}));
    let give = json!({"op":"delegate","thread":working.child,"turn":1,"key":"nested","assignments":[assignment]});
    let reply = by_person(&mut working.pair, &give);
    assert_eq!(reply["reply"], "error", "{reply}");
    assert!(reply["message"].as_str().unwrap().contains("updating"), "{reply}");
    assert_eq!(working.pair.count("tasks"), 1);
    working.pair.service.on_peer_gone(TOOL);
    working.pair.until("the update rolls back", |pair| {
        pair.service.wait_poll_fds().len() <= idle && !path.join(INDEX_LOCK).exists()
    });
    assert_eq!(fs::read(path.join("text")).unwrap(), b"original");
    fs::remove_file(working.pair.project.join(INDEX_LOCK)).unwrap();
    let allowed = by_person(&mut working.pair, &give);
    assert_eq!(allowed["reply"], "delegated", "{allowed}");
}

#[test]
fn ordered_work_from_a_reviewer_or_its_helper_waits_for_the_shared_copy_to_settle() {
    for nested in [false, true] {
        let mut working = working(project(FULL));
        let base = repository(&working.pair.project);
        let parent = working.parent.clone();
        let (child, _) = working.child_of(&parent, "first", &copying(&json!({"compare_with":base})));
        let (_, path) = working.copy_of(&child);
        let root = PathBuf::from(&path);
        let user = shared_user(&mut working, &child);
        let giver = if nested { &user } else { &child };
        let later = with("fake", &json!({"workspace":{"type":"root"},"after":[1]}));
        let give =
            json!({"op":"delegate","thread":giver,"turn":1,"key":"ordered","assignments":[copying(&json!({})), later]});
        let given = by_person(&mut working.pair, &give);
        let first = given["tasks"][0]["child"].as_str().unwrap_or_else(|| panic!("{given}"));
        let second = given["tasks"][1]["task"].as_str().unwrap();
        working.opens(first, 1, MODEL);
        working.turn_to(&parent);
        let fix = commit_fix(&working.pair.project);
        let mut task = copying(&json!({"start":{"revision":fix}}));
        task["continue_child"] = json!(child);
        fs::write(working.pair.project.join(INDEX_LOCK), "").unwrap();
        working.pair.begins(request("again", &[task, copying(&json!({}))]));
        let replies = working.pair.until("the review is installed", |_| {
            root.join(".git/refs/lever-previous").exists()
        });
        assert!(replies.is_empty(), "{replies:?}");
        working.pair.service.hold_copies_for_test(true);
        fs::remove_file(working.pair.project.join(INDEX_LOCK)).unwrap();
        working.done(first, 1);
        let lookup = "SELECT coalesce(child_thread,'') FROM tasks WHERE id=?1";
        let replies = working.pair.wakes(30);
        assert!(replies.is_empty(), "{replies:?}");
        assert_eq!(fs::read(root.join("text")).unwrap(), b"fixed");
        assert_eq!(working.text(lookup, second), "");
        assert_eq!(working.text("SELECT state FROM tasks WHERE id=?1", second), "starting");
        working.pair.service.on_peer_gone(TOOL);
        working.pair.service.hold_copies_for_test(false);
        working.rows_until(|w| !w.text(lookup, second).is_empty());
        let started = working.text(lookup, second);
        working.opens(&started, 1, MODEL);
        assert_eq!(working.opened_in(&started, 1), [path]);
        assert!(!root.join(".git/lever-update").exists());
        assert_eq!(fs::read(root.join("text")).unwrap(), b"original");
    }
}

#[test]
fn only_the_group_that_reserved_an_update_can_start_the_returning_reviewer() {
    let mut working = working(project(FULL));
    let base = repository(&working.pair.project);
    let parent = working.parent.clone();
    let (child, _) = working.child_of(&parent, "first", &copying(&json!({"compare_with":base})));
    let (_, path) = working.copy_of(&child);
    working.done(&child, 1);
    working.turn_to(&parent);
    let pair = &mut working.pair;
    let fix = commit_fix(&pair.project);
    pair.service.hold_copies_for_test(true);
    let ordinary = with("fake", &json!({"continue_child":child}));
    pair.begins(request(
        "plain",
        &[ordinary, copying(&json!({"start":{"revision":base}}))],
    ));
    pair.until("the ordinary group is preparing", |pair| pair.copies().len() > 1);
    let mut task = copying(&json!({"start":{"revision":fix}}));
    task["continue_child"] = json!(child);
    let call = tool(pair, "main", "delegate", request("update", &[task]));
    let asked = pair
        .service
        .handle_request_from(OTHER, false, true, Some(pair.peer), &call, &mut pair.log);
    assert!(asked.reply.is_none(), "{:?}", asked.reply);
    pair.until("both groups are preparing", |pair| pair.copies().len() > 2);
    pair.service.hold_copies_for_test(false);
    let deadline = Instant::now() + LIMIT;
    let mut ordinary = None;
    let mut update = None;
    while ordinary.is_none() || update.is_none() {
        assert!(Instant::now() < deadline, "{ordinary:?}, {update:?}");
        for reply in pair.service.on_wake(&mut pair.log).replies {
            match reply.peer_id {
                TOOL => ordinary = Some(reply.message),
                OTHER => update = Some(reply.message),
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let plain = ordinary.unwrap();
    if plain["ok"] == true {
        assert!(receipt(&plain)["tasks"][0]["refusal"].is_string(), "{plain}");
    }
    assert_eq!(receipt(&update.unwrap())["tasks"][0]["child"], child);
    assert_eq!(fs::read(PathBuf::from(path).join("text")).unwrap(), b"fixed");
}

#[test]
fn a_nested_thread_cannot_start_in_a_copy_that_is_between_revisions() {
    let (mut working, path, _) = pending_review(true);
    let check = recheck(&mut working);
    assert_eq!(check["reply"], "error", "{check}");
    let send = json!({"op":"send","thread":working.child,"text":"Go on."});
    let reply = person(&mut working.pair, &send);
    assert_eq!(reply["reply"], "error", "{reply}");
    working.pair.service.shutdown(&mut working.pair.log).unwrap();
    assert_eq!(fs::read(path.join("text")).unwrap(), b"original");
}

#[test]
fn a_review_update_waits_for_work_in_a_shared_subthread() {
    let mut working = working(project(FULL));
    let base = repository(&working.pair.project);
    let parent = working.parent.clone();
    let (child, _) = working.child_of(&parent, "first", &copying(&json!({"compare_with":base})));
    let (_, path) = working.copy_of(&child);
    let user = shared_user(&mut working, &child);
    working.child.clone_from(&user);
    let sent = person(&mut working.pair, &json!({"op":"send","thread":user,"text":"Go on."}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert!(working.prompt(2).is_some());
    let fix = commit_fix(&working.pair.project);
    let mut task = copying(&json!({"start":{"revision":fix}}));
    task["continue_child"] = json!(child);
    let reply = working.calls_tool(&parent, "delegate", request("again", &[task]));
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(fs::read(PathBuf::from(path).join("text")).unwrap(), b"original");
}

#[test]
fn a_parent_is_told_to_keep_an_interrupted_copy_and_start_fresh() {
    let mut working = working(project(FULL));
    let base = repository(&working.pair.project);
    let parent = working.parent.clone();
    let (child, _) = working.child_of(&parent, "first", &copying(&json!({"compare_with":base})));
    let (_, path) = working.copy_of(&child);
    working.done(&child, 1);
    let backup = PathBuf::from(path).join(".git/lever-update");
    fs::create_dir(&backup).unwrap();
    fs::write(backup.join("old"), "keep").unwrap();
    let fix = commit_fix(&working.pair.project);
    for update in [false, true] {
        let mut task = if update {
            copying(&json!({"start":{"revision":fix}}))
        } else {
            assign("fake")
        };
        task["continue_child"] = json!(child);
        let reply = working.calls_tool(&parent, "delegate", request(&format!("again-{update}"), &[task]));
        refused(&reply, "review update was interrupted");
        assert!(reply["text"].as_str().unwrap().contains("fresh"), "{reply}");
        assert_eq!(fs::read(backup.join("old")).unwrap(), b"keep");
    }
}

#[test]
fn shutdown_waits_for_an_unsettled_review_to_roll_back() {
    let (working, path, _) = pending_review(false);
    let mut pair = working.pair;
    pair.service.shutdown(&mut pair.log).unwrap();
    assert_eq!(fs::read(path.join("text")).unwrap(), b"original");
    assert!(!path.join(INDEX_LOCK).exists());
    assert!(!path.join(".git/refs/lever-previous").exists());
}

#[test]
fn a_cancelled_review_update_never_discards_the_existing_copy() {
    let mut working = working(project(FULL));
    let base = repository(&working.pair.project);
    let parent = working.parent.clone();
    let (child, _) = working.child_of(&parent, "first", &copying(&json!({"compare_with":base})));
    let (id, path) = working.copy_of(&child);
    let previous = working.text("SELECT id FROM tasks WHERE child_thread=?1", &child);
    working.done(&child, 1);
    working.turn_to(&parent);
    let pair = &mut working.pair;
    let fix = commit_fix(&pair.project);
    let mut task = copying(&json!({"start":{"revision":fix}}));
    task["continue_child"] = json!(child);
    let idle = pair.service.wait_poll_fds().len();
    pair.service.hold_copies_for_test(true);
    pair.begins(request("again", &[task]));
    let deadline = Instant::now() + LIMIT;
    let note = loop {
        assert!(Instant::now() < deadline);
        if let Some(note) = pair.notes_told(Vec::new(), 1).pop() {
            break note;
        }
    };
    assert_eq!(note["text"], "Updating the delegate’s copy of Book.", "{note}");
    let review = json!({"op":"review-copies","type":"task","task":previous});
    let denied = person(pair, &review);
    assert_eq!(denied["reply"], "error", "{denied}");
    assert!(denied["message"].as_str().unwrap().contains("prepared"), "{denied}");
    pair.service.on_peer_gone(TOOL);
    pair.service.hold_copies_for_test(false);
    pair.until("the update ends", |pair| {
        pair.service.wait_poll_fds().len() <= idle && pair.copies() == BTreeSet::from([id.clone()])
    });
    assert_eq!(pair.count("tasks"), 1);
    assert_eq!(pair.count("project_copies"), 1);
    let root = std::path::Path::new(&path);
    assert_eq!(fs::read(root.join("text")).unwrap(), b"original");
    assert!(!root.join(".git/refs/lever-previous").exists());
    assert!(pair.notes_shown().is_empty());
    let released = person(pair, &review);
    assert!(released["confirmation"].is_string(), "{released}");
}

#[test]
fn a_review_update_that_cannot_be_recorded_leaves_the_copy_and_the_child_at_their_previous_turn() {
    let mut working = working(project(FULL));
    let base = repository(&working.pair.project);
    let parent = working.parent.clone();
    let (child, _) = working.child_of(&parent, "first", &copying(&json!({"compare_with":base})));
    let (id, path) = working.copy_of(&child);
    let path = std::path::PathBuf::from(path);
    working.done(&child, 1);
    let fix = commit_fix(&working.pair.project);
    let mut task = copying(&json!({"start":{"revision":fix}}));
    task["continue_child"] = json!(child);
    let sql = "SELECT details FROM project_copies WHERE id=?1";
    let initial = working.text(sql, &id);
    working
        .pair
        .db
        .execute_batch("CREATE TRIGGER full BEFORE INSERT ON tasks BEGIN SELECT RAISE(ABORT,'full'); END")
        .unwrap();
    let idle = working.pair.service.wait_poll_fds().len();
    let reply = working.calls_tool(&parent, "delegate", request("again", std::slice::from_ref(&task)));
    assert_eq!(reply["ok"], false, "{reply}");
    working.pair.until("the original copy is back", |pair| {
        pair.service.wait_poll_fds().len() <= idle
            && fs::read(path.join("text")).is_ok_and(|data| data == b"original")
            && !path.join(".git/refs/lever-previous").exists()
    });
    assert_eq!(working.text(sql, &id), initial);
    assert_eq!(working.pair.count("project_copies"), 1);
    assert_eq!(working.pair.count("tasks"), 1);
    assert_eq!(working.pair.count("task_groups"), 1);
    assert!(working.opened_in(&child, 2).is_empty());
    working.pair.db.execute_batch("DROP TRIGGER full").unwrap();
    let sent = working.calls_tool(&parent, "delegate", request("retry", &[task]));
    assert_eq!(receipt(&sent)["tasks"][0]["child"], child);
    assert_eq!(fs::read(path.join("text")).unwrap(), b"fixed");
    assert_eq!(working.pair.count("tasks"), 2);
}

#[test]
fn a_request_to_update_a_shared_folder_cannot_move_it_or_start_a_different_review() {
    let mut working = working(project(FULL));
    let base = repository(&working.pair.project);
    let parent = working.parent.clone();
    let shared = with("fake", &json!({"workspace":{"type":"root"}}));
    let (child, _) = working.child_of(&parent, "first", &shared);
    working.done(&child, 1);
    let mut task = copying(&json!({"start":{"revision":base}}));
    task["continue_child"] = json!(child);
    fs::write(working.pair.project.join("text"), "unsaved").unwrap();
    let reply = working.calls_tool(&parent, "delegate", request("again", &[task]));
    refused(&reply, "This child has no copy with a Git commit to update.");
    assert_eq!(fs::read(working.pair.project.join("text")).unwrap(), b"unsaved");
    assert_eq!(working.pair.count("project_copies"), 0);
    assert_eq!(working.pair.count("tasks"), 1);
    assert!(working.opened_in(&child, 2).is_empty());
}

#[test]
fn the_person_sees_the_revision_before_a_reviewer_gets_the_fix_and_both_diff_commands() {
    let mut pair = project("ask-first");
    let base = repository(&pair.project);
    let first = copying(&json!({"compare_with":base}));
    let call = tool(&pair, "main", "delegate", request("first", &[first]));
    let card = asked(&mut pair, &call);
    assert_eq!(pair.answer(&card, "once")["reply"], "ok");
    let given = receipt(&pair.next());
    let child = given["tasks"][0]["child"].as_str().unwrap().to_owned();
    let path = std::path::PathBuf::from(given["tasks"][0]["copy"]["copy_path"].as_str().unwrap());
    let mut working = working(pair);
    working.opens(&child, 1, MODEL);
    working.done(&child, 1);
    let fix = commit_fix(&working.pair.project);
    let mut next = copying(&json!({"start":{"revision":fix}}));
    next["continue_child"] = json!(child);
    for decision in ["no", "once"] {
        let call = tool(
            &working.pair,
            "main",
            "delegate",
            request(decision, std::slice::from_ref(&next)),
        );
        let card = asked(&mut working.pair, &call);
        let detail = card["detail"].as_str().unwrap();
        assert!(
            detail.contains(&format!("Updates the copy to commit {fix}")),
            "{detail}"
        );
        assert!(detail.contains("keeps ignored build output"), "{detail}");
        assert_eq!(fs::read(path.join("text")).unwrap(), b"original");
        assert_eq!(working.pair.answer(&card, decision)["reply"], "ok");
        let reply = working.pair.next();
        if decision == "once" {
            assert_eq!(receipt(&reply)["tasks"][0]["child"], child);
        }
    }
    let brief = working.opens(&child, 2, MODEL);
    for command in [
        "git diff lever-previous lever-start --",
        "git diff lever-base lever-start --",
    ] {
        assert!(brief.contains(command), "{brief}");
    }
    assert!(brief.contains(&fix), "{brief}");
    assert!(!brief.contains("the first build takes longer"), "{brief}");
    assert_eq!(fs::read(path.join("text")).unwrap(), b"fixed");
    assert_eq!(working.pair.count("project_copies"), 1);
    assert_eq!(working.pair.count("tasks"), 2);
}

#[test]
fn the_card_says_where_each_delegate_works_and_an_answer_covers_only_that() {
    let mut pair = project("ask-first");
    let project = pair.project.to_str().unwrap().to_owned();
    let commit = repository(&pair.project);
    for name in ["film", "notes"] {
        fs::write(pair.project.join(name), "large").unwrap();
    }
    let alone = tool(&pair, "main", "delegate", request("alone", &[with("fake", &json!({}))]));
    let card = asked(&mut pair, &alone);
    let detail = card["detail"].as_str().unwrap();
    assert!(detail.contains(&format!("\n{project}\nAccess: ")), "{detail}");
    assert_eq!(pair.answer(&card, "no")["reply"], "ok");
    pair.next();

    let clean = copying(&json!({"start":{"revision":"HEAD"}}));
    let chosen = json!({"branch":"draft","exclude":["film","notes"],"compare_with":commit});
    let members = [with("fake", &json!({})), copying(&chosen), clean];
    let call = tool(&pair, "main", "delegate", request("three", &members));
    let card = asked(&mut pair, &call);
    let detail = card["detail"].as_str().unwrap();
    for line in [
        format!("\nWorks in {project}, shared with this thread\nAccess: "),
        format!(
            "\nWorks in its own copy of {project}, made from its current files, with uncommitted and untracked work\nBranch: draft\nLeft out: film, notes\nCompared with: commit {commit}\nAccess: "
        ),
        format!("\nWorks in its own copy of {project}, made from its last commit\nAccess: "),
    ] {
        assert!(detail.contains(&line), "{line}: {detail}");
    }
    assert!(pair.copies().is_empty());
    assert_eq!(pair.answer(&card, "once")["reply"], "ok");
    let given = receipt(&pair.next());
    let copies: Vec<_> = given["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|task| task["copy"]["copy_path"].as_str())
        .collect();
    assert!(
        copies[0].is_none() && copies[1].is_some() && copies[2].is_some(),
        "{given}"
    );
    let child = given["tasks"][1]["child"].as_str().unwrap().to_owned();
    let path = copies[1].unwrap().to_owned();
    let mut working = working(pair);
    working.opens(&child, 1, MODEL);
    working.done(&child, 1);
    let again = request("again", &[with("fake", &json!({"continue_child":child}))]);
    let call = tool(&working.pair, "main", "delegate", again);
    let card = asked(&mut working.pair, &call);
    let detail = card["detail"].as_str().unwrap();
    assert!(
        detail.contains(&format!("\nContinues in its own copy {path}\nAccess: ")),
        "{detail}"
    );
}

fn nothing_begun(pair: &Pair) {
    assert_eq!((pair.count("task_groups"), pair.count("project_copies")), (0, 0));
    assert!(pair.copies().is_empty(), "{:?}", pair.copies());
}

#[test]
fn a_request_for_a_copy_that_cannot_be_meant_is_refused_whole() {
    let mut pair = project(FULL);
    let workspace = |workspace: Value, more: Value| {
        let mut fields = more;
        fields["workspace"] = workspace;
        with("fake", &fields)
    };
    let place =
        "Give workspace as root for this folder, copy for a project copy or system_copy for a system experiment.";
    let stays = "A child stays in the folder it works in. Leave out workspace, or give only copy and start.revision with a full commit ID to update its copy.";
    let full_id = "Give compare_with as a full commit ID, such as the one git merge-base main HEAD prints.";
    for (assignment, says) in [
        (
            workspace(json!({"type":"existing_copy","id":"c-one"}), json!({})),
            place,
        ),
        (workspace(json!({"type":"root","folder":"/work"}), json!({})), place),
        (workspace(json!({"type":"copy","folder":"/work"}), json!({})), place),
        (
            workspace(json!({"type":"system_copy"}), json!({"files":["chapter.md"]})),
            "A system copy has no project files. Leave out files.",
        ),
        (
            workspace(json!({"type":"root"}), json!({"continue_child":"t-one"})),
            stays,
        ),
        (
            workspace(json!({"type":"copy"}), json!({"continue_child":"t-one"})),
            stays,
        ),
        (
            workspace(json!({"type":"copy"}), json!({"access":"commands"})),
            "This assignment asks for its own copy and for read-only access. Leave out one of them.",
        ),
        (
            workspace(json!({"type":"copy","compare_with":"40dade2"}), json!({})),
            full_id,
        ),
        (
            workspace(json!({"type":"copy","compare_with":"HEAD"}), json!({})),
            full_id,
        ),
        (
            workspace(json!({"type":"copy","exclude":["../other"]}), json!({})),
            "Exclude up to 32 relative paths",
        ),
        (
            workspace(
                json!({"type":"copy","base_ref":"HEAD","start_from_origin":true}),
                json!({}),
            ),
            "Choose one starting point",
        ),
        (
            workspace(json!({"type":"copy","branch":"draft\u{202e}"}), json!({})),
            "Choose readable, single-line copy options.",
        ),
        (
            workspace(Value::Null, json!({})),
            "Give a key and one to three assignments",
        ),
        (
            workspace(json!({"type":"copy","path":"/work"}), json!({})),
            "Give a key and one to three assignments",
        ),
    ] {
        let good = with("fake", &json!({}));
        let call = tool(&pair, "main", "delegate", request("bad", &[good, assignment.clone()]));
        let reply = pair.response(&call);
        assert_eq!(reply["ok"], false, "{assignment}");
        refused(&reply, says);
    }
    nothing_begun(&pair);
}

#[test]
fn a_delegate_that_could_only_read_gets_no_copy() {
    let mut pair = fleet(HarnessKind::OpenCode, "ask-first");
    let mut reader = assign("codex");
    reader["workspace"] = json!({"type":"copy"});
    let call = tool(&pair, "main", "delegate", request("reads", &[reader]));
    refused(
        &pair.response(&call),
        "This assignment asks for its own copy, and a delegate here could only read.",
    );
    let shares =
        json!({"instance":"codex","model":"gpt","effort":"high","brief":"Read it.","workspace":{"type":"root"}});
    let call = tool(&pair, "main", "delegate", request("shares", &[shares]));
    let card = asked(&mut pair, &call);
    assert!(card["detail"].as_str().unwrap().contains(UNMATCHED), "{card}");
    nothing_begun(&pair);
}

pub(super) fn reads_models(pair: &mut Pair, folder: &std::path::Path) {
    pair.harness.take_calls();
    let read = json!({"op":"models","instance":"fake","cwd":folder});
    pair.service.handle_request(3, true, false, &read, &mut pair.log);
    let mut catalog = one_model_catalog(MODEL);
    catalog.modes = ["ask-first", FULL].map(str::to_owned).into();
    let high = EffortOption {
        id: "high".into(),
        name: "High".into(),
    };
    catalog.efforts.insert(MODEL.into(), vec![high]);
    let deadline = Instant::now() + LIMIT;
    loop {
        for call in pair.harness.take_calls() {
            match call {
                RecordedCall::Spawn { .. } => pair.harness.push_event(HarnessEvent::Initialized),
                RecordedCall::ProbeModels { cwd } => pair.harness.push_event(HarnessEvent::ModelsProbed {
                    cwd,
                    result: Ok(catalog.clone()),
                }),
                _ => {}
            }
        }
        let read = pair.service.on_harness_readable(&mut pair.log).replies;
        let woken = pair.service.on_wake(&mut pair.log).replies;
        if let Some(reply) = read.into_iter().chain(woken).find(|reply| reply.peer_id == 3) {
            assert_eq!(reply.message["reply"], "models", "{}", reply.message);
            return;
        }
        assert!(Instant::now() < deadline, "no Models for {folder:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

pub(super) fn thread_in(pair: &mut Pair, folder: &std::path::Path, mode: &str) -> String {
    fs::create_dir_all(folder).unwrap();
    let session = format!("{mode} in {}", folder.display());
    let sent = by_person(
        pair,
        &json!({"op":"send","text":"Go","cwd":folder,"mode":mode,"instance":"fake"}),
    );
    let thread = sent["thread"].as_str().unwrap_or_else(|| panic!("{sent}")).to_owned();
    drive_init_and_session(&mut pair.service, &pair.harness, &mut pair.log, &thread, &session, mode);
    wait_for_project_prompt(&mut pair.service, &pair.harness, &mut pair.log, &thread, 1);
    let settled = "SELECT count(*) FROM threads WHERE project_state='pending'";
    let deadline = Instant::now() + LIMIT;
    while pair.db.query_row(settled, [], |row| row.get::<_, i64>(0)).unwrap() > 0 {
        assert!(Instant::now() < deadline);
        pair.wakes(1);
    }
    reads_models(pair, folder);
    thread
}

#[test]
fn a_copy_needs_a_project_and_a_parent_that_may_see_all_of_it() {
    let mut pair = project(FULL);
    let part = pair.project.join("part");
    let elsewhere = pair._dir.0.join("Elsewhere");
    let limited = thread_in(&mut pair, &part, "ask-first");
    let free = thread_in(&mut pair, &part, FULL);
    let outside = thread_in(&mut pair, &elsewhere, FULL);
    let gives = |pair: &mut Pair, thread: &str, workspace: &str| {
        let work = with("fake", &json!({"workspace":{"type":workspace}}));
        by_person(
            pair,
            &json!({"op":"delegate","thread":thread,"turn":1,"key":workspace,"assignments":[work]}),
        )
    };
    let root = pair.project.to_str().unwrap().to_owned();
    for (thread, says) in [
        (
            &limited,
            format!(
                "This thread works in {root}/part, and a copy would hold all of {root}. Work in the folder, or give the work from a thread there."
            ),
        ),
        (
            &outside,
            "This folder is in no project, so Lever can’t keep a copy of it. Work in the folder, or ask the person to add it as a project.".into(),
        ),
    ] {
        let reply = gives(&mut pair, thread, "copy");
        assert_eq!((&reply["code"], &reply["message"]), (&json!("refused"), &json!(says)), "{reply}");
    }
    nothing_begun(&pair);

    let given = gives(&mut pair, &free, "copy");
    assert_eq!(given["reply"], "delegated", "{given}");
    let copy = &given["tasks"][0]["copy"];
    let child = given["tasks"][0]["child"].as_str().unwrap();
    let path = copy["copy_path"].as_str().unwrap();
    assert_eq!(copy["copy_source"], json!(root), "{given}");
    assert_eq!(fs::read_to_string(format!("{path}/text")).unwrap(), "original");
    let place: String = pair
        .db
        .query_row("SELECT cwd FROM threads WHERE id=?1", [child], |row| row.get(0))
        .unwrap();
    assert_eq!(place, path, "the child starts at the root of its copy");

    pair.db.execute("UPDATE project_folders SET missing=1", []).unwrap();
    let caller = pair.caller.clone();
    let reply = gives(&mut pair, &caller, "copy");
    assert_eq!(
        reply["message"], "check the project folders in Lever Settings",
        "{reply}"
    );
    assert_eq!(gives(&mut pair, &caller, "root")["reply"], "delegated");
}

#[test]
fn a_recovery_waits_for_a_place_that_a_copy_being_made_holds() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    fs::write(working.pair.project.join("text"), "original").unwrap();
    repository(&working.pair.project);
    let reads = working.passes_on(&top, "read", &asks("codex", "commands"));
    let reader = receipt(&reads)["tasks"][0]["child"].as_str().unwrap().to_owned();
    let mut working = working.restart_with_every_harness(HarnessKind::OpenCode);
    let folder = working.pair.project.clone();
    reads_models(&mut working.pair, &folder);
    let send = json!({"op":"send","thread":top,"text":"Go on"});
    assert_eq!(person(&mut working.pair, &send)["reply"], "sent");
    working.opens(&top, 2, MODEL);
    working.turn_to(&top);
    held_open(&mut working.pair, &top, "work", 3);
    let row = working.row_of(&top, &reader);
    assert_eq!(row["recovery"]["state"], "unsent", "{row}");
    let recover = json!({"op":"recover-tasks","thread":top,"group":row["group"],
        "revision":row["recovery"]["revision"],"action":{"kind":"resume","task":row["id"]}});
    let held = person(&mut working.pair, &recover);
    assert!(
        held["message"]
            .as_str()
            .unwrap()
            .contains("This parent has 0 of 3 places free."),
        "{held}"
    );
}

#[test]
fn a_request_can_have_a_copy_beside_a_reader_whose_sign_in_is_checked() {
    let mut pair = fleet(HarnessKind::OpenCode, FULL);
    let members = [asks("codex", "commands"), copying(&json!({}))];
    let given = receipt(&pair.response(&tool(&pair, "main", "delegate", request("both", &members))));
    let (reader, writer) = (&given["tasks"][0], &given["tasks"][1]);
    assert_eq!(
        (&reader["access"], reader.get("copy")),
        (&json!("commands"), None),
        "{given}"
    );
    assert!(writer["copy"]["copy_path"].is_string(), "{given}");
}

#[test]
fn a_message_and_a_recheck_reach_a_delegate_in_its_own_copy_and_not_in_another_folder() {
    for replaced in [false, true] {
        let mut working = working(project(FULL));
        let parent = working.parent.clone();
        let mut arguments = request("first", &[copying(&json!({}))]);
        arguments["messages"] = json!(true);
        let reply = working.calls_tool(&parent, "delegate", arguments);
        let child = receipt(&reply)["tasks"][0]["child"].as_str().unwrap().to_owned();
        working.opens(&child, 1, MODEL);
        let (_, path) = working.copy_of(&child);
        let says = json!({"key":"hello","to":"parent","text":"The count is short."});
        let told = working.calls_tool(&child, "task_message", says);
        assert_eq!(told["ok"], true, "{told}");
        working.done(&child, 1);

        working.child.clone_from(&child);
        let sent = recheck(&mut working);
        assert_eq!(sent["reply"], "sent", "{sent}");
        if replaced {
            fs::rename(&path, format!("{path}-moved")).unwrap();
            fs::create_dir(&path).unwrap();
            assert_eq!(working.prompt(2), None);
            assert_eq!(working.turn_state(&child, 2), "failed");
            continue;
        }
        assert_eq!(working.prompt(2).unwrap().trim(), "Look at it once more");
        working.done(&child, 2);
        let follow_up = json!({"op":"send","thread":child,"text":"Go on."});
        assert_eq!(person(&mut working.pair, &follow_up)["reply"], "sent");
        assert!(working.prompt(3).unwrap().starts_with("Go on."));
        assert_eq!(working.text("SELECT cwd FROM threads WHERE id=?1", &child), path);
    }
}

#[test]
fn a_harness_that_the_rules_leave_out_where_copies_lie_is_given_none() {
    let mut pair = project(FULL);
    let rules = json!([{"folder":pair._dir.0.join("state"),"allowed":[]}]);
    let set = json!({"op":"set-project-delegation","expected":[],"projects":rules});
    assert_eq!(by_person(&mut pair, &set)["reply"], "ok");
    let members = [copying(&json!({})), with("fake", &json!({}))];
    let given = receipt(&pair.response(&tool(&pair, "main", "delegate", request("both", &members))));
    assert_eq!(
        given["tasks"][0]["refusal"], "this project does not allow delegation to this harness",
        "{given}"
    );
    assert!(given["tasks"][1]["child"].is_string(), "{given}");
    pair.nothing_left();
}

#[test]
fn a_thread_whose_folder_a_copy_leaves_out_gives_no_work_in_one() {
    let mut pair = project(FULL);
    let root = pair.project.clone();
    repository(&root);
    fs::write(root.join(".gitignore"), "/.worktrees/\n/notes/\n").unwrap();
    let inside = |folder: &str| {
        let folder = root.join(folder);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("text"), "the work under review").unwrap();
        folder
    };
    let feature = root.join(".worktrees/feature");
    fs::create_dir(root.join(".worktrees")).unwrap();
    let project = git2::Repository::open(&root).unwrap();
    project.worktree("feature", &feature, None).unwrap();
    inside(".worktrees/feature");
    let nested = inside("nested");
    repository(&nested);
    let (notes, part) = (inside("notes"), inside("part"));
    let clean = json!({"type":"copy","base_ref":"HEAD"});
    let without = json!({"type":"copy","exclude":["part"]});
    let copy = json!({"type":"copy"});
    let own = "leaves out the Git repository in";
    let folder = "would leave out";
    let gives = |pair: &mut Pair, thread: &str, workspace: &Value| {
        let work = with("fake", &json!({"workspace":workspace}));
        let key = workspace.to_string();
        by_person(
            pair,
            &json!({"op":"delegate","thread":thread,"turn":1,"key":key,"assignments":[work]}),
        )
    };
    for (from, asked) in [
        (&feature, vec![(&copy, own), (&clean, own)]),
        (&nested, vec![(&copy, own), (&clean, own)]),
        (&notes, vec![(&copy, folder)]),
        (&part, vec![(&clean, folder), (&without, folder)]),
    ] {
        let thread = thread_in(&mut pair, from, FULL);
        pair.harness.take_calls();
        for (workspace, says) in asked {
            let reply = gives(&mut pair, &thread, workspace);
            let said = reply["message"]
                .as_str()
                .unwrap_or_else(|| panic!("{workspace}: {reply}"));
            let begins = format!("A copy could not be made. This thread works in {}", from.display());
            assert!(
                said.starts_with(&begins) && said.contains(says) && said.ends_with(" Nothing was sent."),
                "{workspace}: {said}"
            );
            pair.nothing_left();
            nothing_begun(&pair);
        }
        let calls = pair.harness.calls();
        let briefed = calls.iter().any(|call| {
            matches!(
                call,
                RecordedCall::EnsureSession { .. } | RecordedCall::SendPrompt { .. }
            )
        });
        assert!(!briefed, "{calls:?}");
        if *from == part {
            let given = gives(&mut pair, &thread, &copy);
            let path = given["tasks"][0]["copy"]["copy_path"].as_str();
            let path = path.unwrap_or_else(|| panic!("{given}"));
            assert_eq!(
                fs::read_to_string(format!("{path}/part/text")).unwrap(),
                "the work under review"
            );
        }
    }
}

#[test]
fn a_harness_whose_settings_lie_where_lever_cannot_see_gets_no_copy() {
    for (instance, variable, hidden) in [
        ("claude", "HOME", true),
        ("claude", "CLAUDE_CONFIG_DIR", true),
        ("claude", "API_KEY", false),
        ("codex", "HOME", true),
        ("codex", "CODEX_HOME", true),
        ("opencode", "HOME", true),
        ("opencode", "XDG_CONFIG_HOME", true),
        ("opencode", "OPENCODE_CONFIG_DIR", true),
        ("opencode", "OPENCODE_CONFIG", true),
        ("opencode", "OPENCODE_CONFIG_CONTENT", true),
        ("opencode", "API_KEY", false),
    ] {
        let mut pair = Pair::build(FULL, None, |store, harness, fulcrum, dir, log| {
            let mut service = serve_fleet(HarnessKind::OpenCode, store, harness, fulcrum.sock.clone(), &dir.0, log);
            let place = dir.0.join("settings");
            let set = json!({"op":"set-instance-secret","instance":instance,"name":variable,"value":place});
            let set = service.handle_request(PERSON, true, false, &set, log).reply.unwrap();
            assert_eq!(set["reply"], "instance", "{set}");
            catalog::settle_instances(&mut service, log);
            service
        });
        pair.harness.send_models_to_the_asker();
        let (.., model) = CHILDREN.iter().find(|(id, ..)| *id == instance).unwrap();
        offer_model(&mut pair, instance, model);
        pair.harness.take_calls();
        let work = request("one", &[with(instance, &own())]);
        let reply = pair.response(&tool(&pair, "main", "delegate", work));
        if !hidden {
            let given = receipt(&reply);
            assert!(given["tasks"][0]["copy"]["copy_path"].is_string(), "{given}");
            continue;
        }
        refused(
            &reply,
            &format!(
                "A copy could not be made. Lever can’t tell where {instance} keeps its settings, because {variable} is a sensitive variable,"
            ),
        );
        offer_model(&mut pair, "fake", MODEL);
        let later = with(instance, &json!({"workspace":own()["workspace"],"after":[1]}));
        let work = request("later", &[with("fake", &json!({})), later]);
        let given = receipt(&pair.response(&tool(&pair, "main", "delegate", work)));
        let refusal = given["tasks"][1]["refusal"]
            .as_str()
            .unwrap_or_else(|| panic!("{given}"));
        assert!(
            refusal.contains(&format!("because {variable} is a sensitive variable")),
            "{refusal}"
        );
        assert_eq!((pair.count("project_copies"), pair.copies().len()), (0, 0));
    }
}

impl Pair {
    fn notes_told(&mut self, begun: Vec<crowbar_lever::service::Broadcast>, times: usize) -> Vec<Value> {
        let mut events = begun;
        for _ in 0..times {
            events.extend(self.service.on_wake(&mut self.log).broadcasts);
            std::thread::sleep(Duration::from_millis(1));
        }
        let messages = events.into_iter().map(|event| event.message);
        messages
            .filter(|message| message["event"].as_str().is_some_and(|event| event.starts_with("note")))
            .collect()
    }

    fn notes_shown(&mut self) -> Vec<Value> {
        let shown = by_person(self, &json!({"op":"resume","thread":self.caller}));
        let turns = shown["turns"].as_array().unwrap().clone();
        turns
            .iter()
            .flat_map(|turn| turn["notes"].as_array().unwrap().clone())
            .collect()
    }
}

#[test]
fn the_parents_turn_says_which_copies_are_being_made_until_that_is_over() {
    let (shared, own) = (with("fake", &json!({})), copying(&json!({})));
    for (members, said) in [
        (vec![shared.clone()], None),
        (
            vec![own.clone(), shared.clone()],
            Some("Preparing a copy of Book for the delegate."),
        ),
        (
            vec![own.clone(), shared, own],
            Some("Preparing 2 copies of Book for the delegates."),
        ),
    ] {
        for (ended, over) in [
            (false, "made"),
            (true, "made"),
            (false, "stop"),
            (false, "the caller goes"),
        ] {
            let mut pair = project(FULL);
            repository(&pair.project);
            let thread = pair.caller.clone();
            if ended {
                finish_turn(&mut pair.service, &pair.harness, &mut pair.log, &thread, 1);
            }
            pair.service.hold_copies_for_test(true);
            if ended {
                let give = json!({"op":"delegate","thread":thread,"turn":1,"key":"work","assignments":members});
                let asked = pair.service.handle_request(PERSON, true, false, &give, &mut pair.log);
                assert!(asked.reply.is_none(), "{:?}", asked.reply);
            } else {
                pair.begins(request("work", &members));
            }
            let mut told = pair.notes_told(Vec::new(), 60);
            let Some(said) = said else {
                assert!(told.is_empty(), "{told:?}");
                continue;
            };
            let deadline = Instant::now() + LIMIT;
            while told.is_empty() {
                assert!(Instant::now() < deadline, "{over}");
                told = pair.notes_told(Vec::new(), 1);
            }
            let [note] = told.as_slice() else { panic!("{told:?}") };
            let id = note["note"].as_str().unwrap();
            assert_eq!(
                *note,
                json!({"event":"note","thread":thread,"turn":1,"note":id,"text":said,"progress":true})
            );
            assert_eq!(pair.notes_shown(), [json!({"note":id,"text":said,"progress":true})]);
            let mut begun = Vec::new();
            match over {
                "made" => pair.service.hold_copies_for_test(false),
                "stop" => {
                    let stop = json!({"op":"stop","thread":thread});
                    let stopped = pair.service.handle_request(PERSON, true, false, &stop, &mut pair.log);
                    begun = stopped.broadcasts;
                }
                _ => pair.service.on_peer_gone(TOOL),
            }
            let mut told = pair.notes_told(begun, 1);
            let deadline = Instant::now() + LIMIT;
            while told.is_empty() {
                assert!(Instant::now() < deadline, "{over}");
                told = pair.notes_told(Vec::new(), 1);
            }
            told.extend(pair.notes_told(Vec::new(), 10));
            assert_eq!(
                told,
                [json!({"event":"note-gone","thread":thread,"turn":1,"note":id})],
                "{over}"
            );
            assert!(pair.notes_shown().is_empty(), "{over}");
            assert_eq!(
                (pair.count("notes"), pair.count("tasks") > 0),
                (0, over == "made"),
                "{over}"
            );
        }
    }
}

#[test]
fn the_time_the_person_takes_to_answer_is_time_the_copies_no_longer_have() {
    for (minutes, is_made) in [(3, true), (4, false)] {
        let mut pair = project("ask-first");
        let call = tool(&pair, "main", "delegate", request("one", &[copying(&json!({}))]));
        let card = asked(&mut pair, &call);
        pair.service
            .age_confirmations_for_test(Duration::from_secs(minutes * 60));
        assert_eq!(pair.answer(&card, "once")["reply"], "ok");
        let reply = pair.next();
        if is_made {
            assert!(receipt(&reply)["tasks"][0]["copy"]["copy_path"].is_string(), "{reply}");
        } else {
            let late = "A copy could not be made. There was no time left to make this copy. Give the work again.";
            refused(&reply, late);
            pair.nothing_left();
            nothing_begun(&pair);
        }
    }
}
