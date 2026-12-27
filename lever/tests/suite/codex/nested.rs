use super::*;
use crate::common::wait_until;

pub(super) const TASK_TOOLS: [&str; 6] = [
    "cancel_task",
    "delegate",
    "delegate_targets",
    "task_message",
    "task_messages",
    "task_result",
];

pub(super) fn one_level(dir: &Path, peer: &mut UnixStream, tools: &[&str]) {
    let set = json!({"op":"set-delegation","expected":{},"delegation":{"levels":1}});
    assert_eq!(call(peer, set)["reply"], "ok");
    std::fs::write(dir.join("limited-tools"), json!(tools).to_string()).unwrap();
}

fn passes_on(dir: &Path, peer: &mut UnixStream, parent: &str, brief: &str) -> Value {
    let calls = json!([
        {"name":"delegate_targets","arguments":{}},
        bridge_assignment("part", brief)
    ]);
    std::fs::write(dir.join("tool-calls"), calls.to_string()).unwrap();
    let receipt = call(peer, limited_task(parent, "read", "Use the review tools"));
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    receipt["tasks"][0].clone()
}

fn given_by(peer: &mut UnixStream, reader: &str) -> Value {
    let given = call(peer, json!({"op":"tasks","thread":reader}))["tasks"].clone();
    assert_eq!(given.as_array().map(Vec::len), Some(1), "{given}");
    given[0].clone()
}

#[test]
fn a_codex_delegate_that_only_reads_gives_work_on_and_answers_with_its_result() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let receipt = passes_on(&dir.0, &mut peer, &parent, "Private review");
    let ended = task_ended(&mut watcher, &receipt);
    let reader = receipt["child"].as_str().unwrap();
    let record = resume(&mut peer, reader);
    assert_eq!((&ended["state"], &ended["child"]["turn"]), (&json!("done"), &json!(2)));
    let said: Value = serde_json::from_str(record["turns"][0]["answer"].as_str().unwrap()).unwrap();
    let capacity = &said["replies"][0]["capacity"];
    assert_eq!(
        (&capacity["level"], &capacity["levels"]),
        (&json!(1), &json!(3)),
        "{said}"
    );
    let given = given_by(&mut peer, reader);
    assert_eq!(given["access"], "commands", "{given}");
    assert_eq!(given["mode"], "read-only+never", "{given}");
    let report = record["turns"][1]["message"].as_str().unwrap();
    assert!(report.contains("Independent answer"), "{report}");
    let prompts = std::fs::read_to_string(dir.0.join("reviews")).unwrap();
    assert_eq!(prompts.matches("Private review").count(), 1, "{prompts}");
}

#[test]
fn a_reader_that_gave_work_goes_on_with_it_after_a_restart_when_the_person_sends_it_again() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    let receipt = passes_on(&dir.0, &mut peer, &parent, "part 1");
    let reader = receipt["child"].as_str().unwrap();
    wait_until("the work of the delegate", || dir.0.join("ready-1").exists());
    wait_until("the reader to wait for its delegate", || {
        let row = call(&mut peer, json!({"op":"tasks","thread":parent}))["tasks"][0].clone();
        row["delegates"] == json!({"working":1,"awaited":true})
    });
    drop(peer);
    lever.kill_and_wait();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    call(&mut peer, json!({"op":"instances"}));
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    let given = given_by(&mut peer, reader);
    let again = json!({"op":"recover-tasks","thread":reader,"group":given["group"],
        "revision":given["recovery"]["revision"],"action":{"kind":"send-again","task":given["id"]}});
    let reply = call(&mut peer, again);
    assert_eq!(reply["reply"], "ok", "{reply} {given}");
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    wait_until("the reader to answer with the result", || {
        let turns = resume(&mut peer, reader)["turns"].clone();
        turns[1]["state"] == "done"
    });
    let report = resume(&mut peer, reader)["turns"][1]["message"].clone();
    assert!(report.as_str().unwrap().contains("Finding 1"), "{report}");
    let row = given_by(&mut peer, &parent);
    assert_eq!(
        (&row["state"], &row["child"]["turn"]),
        (&json!("done"), &json!(2)),
        "{row}"
    );
}

#[test]
fn a_reader_at_the_last_level_opens_with_only_the_tools_its_messages_need() {
    for (messages, tools) in [(false, &[][..]), (true, &["task_message", "task_messages"][..])] {
        let dir = TempDir::new();
        let (lever, mut peer, parent) = delegate_parent(&dir.0);
        let mut watcher = handshake(&lever.person);
        resume(&mut watcher, &parent);
        one_level(&dir.0, &mut peer, tools);
        let mut request = limited_task(&parent, "read", "Private review");
        request["messages"] = json!(messages);
        let receipt = call(&mut peer, request);
        assert_eq!(task_ended(&mut watcher, &receipt)["state"], "done", "{messages}");
    }
}

fn plan(dir: &Path, name: &str, plan: Value) {
    std::fs::write(dir.join(format!("plan-{name}")), plan.to_string()).unwrap();
}

fn give(key: &str, briefs: &[&str]) -> Value {
    let assignments: Vec<_> = briefs
        .iter()
        .map(|brief| json!({"instance":"fixture","model":"fixture","effort":"high","brief":brief,"access":"parent"}))
        .collect();
    json!({"name":"delegate","arguments":{"key":key,"assignments":assignments}})
}

fn limits(peer: &mut UnixStream, levels: u8, active: u8) {
    let set = json!({"op":"set-delegation","expected":{},"delegation":{"levels":levels,"active":active}});
    assert_eq!(call(peer, set)["reply"], "ok");
}

fn starts(peer: &mut UnixStream, parent: &str, key: &str, briefs: &[&str]) -> Vec<String> {
    let mut request = give(key, briefs)["arguments"].clone();
    request["op"] = json!("delegate");
    request["thread"] = json!(parent);
    request["turn"] = json!(1);
    let receipt = call(peer, request);
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let tasks = receipt["tasks"].as_array().unwrap();
    tasks
        .iter()
        .map(|task| task["child"].as_str().unwrap().to_owned())
        .collect()
}

fn rows(peer: &mut UnixStream, parent: &str) -> Vec<Value> {
    let tasks = call(peer, json!({"op":"tasks","thread":parent}))["tasks"].clone();
    tasks.as_array().unwrap().clone()
}

fn row(peer: &mut UnixStream, parent: &str, child: &str) -> Value {
    let rows = rows(peer, parent);
    let found = rows.iter().find(|row| row["child"]["thread"] == child);
    found.unwrap_or_else(|| panic!("{rows:?}")).clone()
}

fn child_of(peer: &mut UnixStream, parent: &str) -> String {
    wait_until("a delegate of the delegate", || !rows(peer, parent).is_empty());
    let given = rows(peer, parent);
    assert_eq!(given.len(), 1, "{given:?}");
    given[0]["child"]["thread"].as_str().unwrap().to_owned()
}

fn branch(dir: &Path, peer: &mut UnixStream, parent: &str, last: &str) -> [String; 3] {
    plan(dir, "first", json!({"calls":[give("on", &["Follow plan second"])]}));
    plan(dir, "second", json!({"calls":[give("on", &[last])]}));
    let first = starts(peer, parent, "branch", &["Follow plan first"]).remove(0);
    let second = child_of(peer, &first);
    let third = child_of(peer, &second);
    wait_until("both levels to wait for the last", || {
        row(peer, parent, &first)["delegates"] == json!({"working":2,"awaited":true})
            && row(peer, &first, &second)["delegates"] == json!({"working":1,"awaited":true})
    });
    [first, second, third]
}

fn turns(peer: &mut UnixStream, thread: &str) -> Vec<Value> {
    resume(peer, thread)["turns"].as_array().unwrap().clone()
}

fn answered(peer: &mut UnixStream, thread: &str, turn: usize) -> String {
    wait_until("the answer of a turn", || {
        turns(peer, thread)
            .get(turn - 1)
            .is_some_and(|turn| turn["ended"].is_number())
    });
    let turn = turns(peer, thread)[turn - 1].clone();
    assert_eq!(turn["state"], "done", "{turn}");
    turn["answer"].as_str().unwrap().to_owned()
}

fn ended(peer: &mut UnixStream, parent: &str, child: &str, state: &str) {
    wait_until("the task to end", || row(peer, parent, child)["ended"].is_number());
    assert_eq!(row(peer, parent, child)["state"], state);
}

fn command_of(dir: &Path, thread: &str) -> u32 {
    crate::common::read_pid_file(&dir.join(format!("command-{thread}")))
}

fn gone(pid: u32) {
    wait_until("the command of a stopped delegate to end", || {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).map_or(true, |stat| stat.contains(") Z "))
    });
}

#[test]
fn work_goes_down_three_levels_with_the_access_above_it_and_each_result_goes_to_who_asked() {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("sums-up"), "").unwrap();
    std::fs::write(dir.0.join("record-prompts"), "").unwrap();
    let (_lever, mut peer, parent) = delegate_parent(&dir.0);
    plan(&dir.0, "third", json!({"calls":[give("on", &["Private review"])]}));
    let targets = json!({"name":"delegate_targets","arguments":{}});
    plan(
        &dir.0,
        "second",
        json!({"calls":[targets, give("on", &["Follow plan third"])]}),
    );
    plan(&dir.0, "first", json!({"calls":[give("on", &["Follow plan second"])]}));
    let first = starts(&mut peer, &parent, "top", &["Follow plan first"]).remove(0);
    let report = answered(&mut peer, &parent, 2);
    let second = child_of(&mut peer, &first);
    let third = child_of(&mut peer, &second);
    let from = format!("({third} turn 1) ({second} turn 2) ({first} turn 2)");
    assert!(report.ends_with(&from), "{report}");
    let refused = "Lever Settings allow 3 levels of delegates and this thread is at the last one.";
    assert!(report.contains(refused), "{report}");
    let depth: Value = serde_json::from_str(turns(&mut peer, &second)[0]["answer"].as_str().unwrap()).unwrap();
    assert_eq!(
        depth["replies"][0]["capacity"],
        json!({"limit":3,"active":0,"available":3,"branch":{"limit":8,"active":2},"level":2,"levels":3})
    );
    let last: Value = serde_json::from_str(turns(&mut peer, &third)[0]["answer"].as_str().unwrap()).unwrap();
    for tool in ["delegate", "delegate_targets", "launch_thread"] {
        assert!(!last["tools"].as_array().unwrap().contains(&json!(tool)), "{last}");
    }
    let prompts = std::fs::read_to_string(dir.0.join("prompts")).unwrap();
    for (thread, count) in [(&first, 2), (&second, 2), (&third, 1)] {
        assert_eq!(turns(&mut peer, thread).len(), count);
        assert_eq!(resume(&mut peer, thread)["mode"], "unrestricted");
        let given: Vec<Value> = prompts
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .filter(|prompt: &Value| prompt[0] == thread.as_str())
            .collect();
        assert_eq!(given.len(), count, "{prompts}");
        for prompt in given {
            assert_eq!(
                (&prompt[2], &prompt[3]),
                (&json!("dangerFullAccess"), &json!("never")),
                "{prompt}"
            );
        }
    }
    for (above, below) in [(&parent, &first), (&first, &second), (&second, &third)] {
        ended(&mut peer, above, below, "done");
    }
    assert_eq!(turns(&mut peer, &parent).len(), 2);
}

#[test]
fn below_a_delegate_with_less_access_no_level_gets_more_than_it_has() {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("sums-up"), "").unwrap();
    let (_lever, mut peer, parent) = delegate_parent(&dir.0);
    limits(&mut peer, 4, 8);
    let mut more = give("more", &["Private review"]);
    let mut less = give("on", &["Private review"]);
    less["arguments"]["assignments"][0]
        .as_object_mut()
        .unwrap()
        .remove("access");
    plan(&dir.0, "reader", json!({"calls":[more, less]}));
    more = give("on", &["Follow plan reader"]);
    more["arguments"]["assignments"][0]["access"] = json!("commands");
    plan(&dir.0, "first", json!({"calls":[more]}));
    let first = starts(&mut peer, &parent, "top", &["Follow plan first"]).remove(0);
    let report = answered(&mut peer, &parent, 2);
    let second = child_of(&mut peer, &first);
    let third = child_of(&mut peer, &second);
    let from = format!("Independent answer ({third} turn 1) ({second} turn 2) ({first} turn 2)");
    assert_eq!(report, from);
    let said: Value = serde_json::from_str(turns(&mut peer, &second)[0]["answer"].as_str().unwrap()).unwrap();
    assert!(said["replies"][0]["error"].is_string(), "{said}");
    for (thread, mode) in [
        (&first, "unrestricted"),
        (&second, "read-only+never"),
        (&third, "read-only+never"),
    ] {
        assert_eq!(resume(&mut peer, thread)["mode"], mode);
    }
    assert_eq!(row(&mut peer, &second, &third)["access"], "commands");
}

#[test]
fn stopping_a_delegate_ends_every_level_below_it_and_leaves_its_sibling_working() {
    for stop in ["now", "in a later turn"] {
        let dir = TempDir::new();
        let (_lever, mut peer, parent) = delegate_parent(&dir.0);
        let [first, second, third] = branch(&dir.0, &mut peer, &parent, "work");
        let command = command_of(&dir.0, &third);
        let sibling = starts(&mut peer, &parent, "beside", &["part 2"]).remove(0);
        wait_until("the sibling to work", || dir.0.join("ready-2").exists());
        let mut request = json!({"op":"stop","thread":first});
        if stop != "now" {
            let sent = call(&mut peer, json!({"op":"send","thread":first,"text":"wait"}));
            assert_eq!(sent["turn"], 2, "{sent}");
            request["turn"] = json!(2);
        }
        let given = turns(&mut peer, &first).len();
        assert_eq!(call(&mut peer, request)["reply"], "ok");
        for (above, below) in [(&parent, &first), (&first, &second), (&second, &third)] {
            ended(&mut peer, above, below, "stopped");
        }
        gone(command);
        assert_eq!(row(&mut peer, &parent, &sibling)["state"], "working");
        std::fs::write(dir.0.join("release-2"), "").unwrap();
        ended(&mut peer, &parent, &sibling, "done");
        wait_until("the parent to hear of both", || {
            let told: Vec<_> = turns(&mut peer, &parent)
                .iter()
                .filter(|turn| turn["ended"].is_number())
                .map(|turn| turn["message"].as_str().unwrap().to_owned())
                .collect();
            told.iter().any(|text| text.contains("Finding 2")) && told.iter().any(|text| text.contains("\"stopped\""))
        });
        assert_eq!(turns(&mut peer, &first).len(), given, "no result starts it again");
        assert_eq!(turns(&mut peer, &second).len(), 1);
    }
}

#[test]
fn a_cancelled_task_ends_every_level_and_keeps_what_the_person_wrote_and_what_a_thread_waits_for() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let wait = json!({"name":"set_wait","arguments":{"on":"time","in_minutes":20,"note":"Check the build log."}});
    plan(&dir.0, "third", json!({"calls":[wait],"then":"hold"}));
    let [first, second, third] = branch(&dir.0, &mut peer, &parent, "Follow plan third");
    wait_until("the wait to be set", || dir.0.join(format!("said-{third}")).exists());
    let said = std::fs::read_to_string(dir.0.join(format!("said-{third}"))).unwrap();
    let mut person = handshake(&lever.person);
    let kept = call(
        &mut person,
        json!({"op":"send","thread":third,"text":"Keep this question"}),
    );
    assert_eq!(kept["reply"], "queued", "{kept}");
    let task = row(&mut peer, &parent, &first)["id"].clone();
    let cancel = json!({"name":"cancel_task","arguments":{"task":task}});
    let turn = send_calls(&dir.0, &mut peer, &parent, json!([cancel]));
    let reply = tool_results(&mut peer, &parent, turn);
    assert_eq!(reply["replies"][0]["reply"], "ok", "{reply}");
    for (above, below) in [(&parent, &first), (&first, &second), (&second, &third)] {
        ended(&mut peer, above, below, "stopped");
    }
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    let kept = |query: &str| db.query_row(query, [&third], |row| row.get::<_, i64>(0)).unwrap();
    assert_eq!(
        kept("SELECT count(*) FROM waits WHERE thread_id=?1 AND held IS NULL"),
        1,
        "{said}"
    );
    assert_eq!(
        kept("SELECT count(*) FROM queued WHERE thread_id=?1 AND state='queued'"),
        1
    );
    for thread in [&first, &second, &third] {
        assert_eq!(turns(&mut peer, thread).len(), 1);
    }
}

#[test]
fn an_independent_delegate_takes_its_own_along_and_still_answers_once() {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("sums-up"), "").unwrap();
    let (_lever, mut peer, parent) = delegate_parent(&dir.0);
    let [first, second, third] = branch(&dir.0, &mut peer, &parent, "part 1");
    let task = row(&mut peer, &first, &second)["id"].clone();
    let reply = call(&mut peer, json!({"op":"promote","thread":second,"task":task}));
    assert_eq!(reply["reply"], "ok", "{reply}");
    let capacity = |peer: &mut UnixStream, thread: &str| {
        let query = json!({"op":"delegate-targets","thread":thread});
        call(peer, query)["capacity"].clone()
    };
    assert_eq!(
        capacity(&mut peer, &parent),
        json!({"limit":3,"active":1,"available":2,"branch":{"limit":8,"active":1},"level":0,"levels":3})
    );
    assert_eq!(
        capacity(&mut peer, &second),
        json!({"limit":3,"active":1,"available":2,"branch":{"limit":8,"active":1},"level":0,"levels":3})
    );
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    let report = answered(&mut peer, &parent, 2);
    assert_eq!(
        report,
        format!("Finding 1 ({third} turn 1) ({second} turn 2) ({first} turn 2)")
    );
    plan(&dir.0, "later", json!({"calls":[give("later", &["part 2"])]}));
    let sent = call(
        &mut peer,
        json!({"op":"send","thread":second,"text":"Follow plan later"}),
    );
    assert_eq!(sent["turn"], 3, "{sent}");
    wait_until("the later work", || dir.0.join("ready-2").exists());
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    std::fs::write(dir.0.join("release-2"), "").unwrap();
    let answer = answered(&mut peer, &second, 4);
    assert!(answer.starts_with("Finding 2 ("), "{answer}");
    assert_eq!(turns(&mut peer, &first).len(), 2);
    assert_eq!(turns(&mut peer, &parent).len(), 2);
}

#[test]
fn stopping_everything_ends_every_level_and_reports_nowhere() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = delegate_parent(&dir.0);
    let [first, second, third] = branch(&dir.0, &mut peer, &parent, "work");
    let command = command_of(&dir.0, &third);
    let reply = call(&mut peer, json!({"op":"stop-all"}));
    assert_ne!(reply["reply"], "error", "{reply}");
    for (above, below) in [(&parent, &first), (&first, &second), (&second, &third)] {
        ended(&mut peer, above, below, "stopped");
    }
    gone(command);
    let next = call(&mut peer, json!({"op":"send","thread":parent,"text":"Go on"}));
    assert_eq!(next["turn"], 2, "{next}");
    assert_eq!(answered(&mut peer, &parent, 2), "answered");
    for thread in [&first, &second, &third] {
        assert_eq!(turns(&mut peer, thread).len(), 1);
    }
}

#[test]
fn of_two_delegates_that_ask_at_once_for_the_last_place_one_gets_it() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = delegate_parent(&dir.0);
    limits(&mut peer, 3, 3);
    plan(
        &dir.0,
        "race",
        json!({"after":"go","calls":[give("on", &["Private review"])]}),
    );
    let both = starts(&mut peer, &parent, "both", &["Follow plan race", "Follow plan race"]);
    for child in &both {
        wait_until("both delegates to work", || {
            std::fs::read_to_string(dir.0.join("briefs")).is_ok_and(|briefs| briefs.lines().count() == 2)
                && turns(&mut peer, child)[0]["state"] == "working"
        });
    }
    std::fs::write(dir.0.join("go"), "").unwrap();
    let said: Vec<_> = both.iter().map(|child| answered(&mut peer, child, 1)).collect();
    let full = "Lever Settings allow 3 delegates at once under one thread, and 3 are working or waiting to start.";
    let refused = said.iter().filter(|text| text.contains(full)).count();
    let given: usize = both.iter().map(|child| rows(&mut peer, child).len()).sum();
    assert_eq!((given, refused), (1, 1), "{said:?}");
}

#[test]
fn a_native_helper_gives_no_work_and_its_own_keeps_the_task_of_its_thread_open() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut by_helper = give("helper", &["Private review"]);
    by_helper["caller"] = json!("worker");
    plan(&dir.0, "helped", json!({"helper":true,"calls":[by_helper]}));
    let child = starts(&mut peer, &parent, "helped", &["Follow plan helped"]).remove(0);
    let said: Value = serde_json::from_str(&answered(&mut peer, &child, 1)).unwrap();
    assert!(said["replies"][0]["error"].is_string(), "{said}");
    assert!(rows(&mut peer, &child).is_empty());
    let held = row(&mut peer, &parent, &child);
    assert_eq!(held["state"], "working", "{held}");
    assert!(held["delegates"].is_null(), "{held}");
    let turn = turns(&mut peer, &child)[0].clone();
    let request = turn["requests"][0]["request"].clone();
    let answer = json!({"op":"answer","thread":child,"request":request,"answer":"once"});
    assert_eq!(call(&mut peer, answer)["reply"], "ok", "{turn}");
    ended(&mut peer, &parent, &child, "done");
}

#[test]
fn a_delegate_that_crashed_takes_the_results_it_asked_for_only_when_the_person_says_so() {
    for report in ["each", "group"] {
        let dir = TempDir::new();
        std::fs::write(dir.0.join("sums-up"), "").unwrap();
        let (lever, mut peer, parent) = delegate_parent(&dir.0);
        let mut two = give("two", &["part 1", "part 2"]);
        two["arguments"]["report"] = json!(report);
        plan(&dir.0, "crash", json!({"calls":[two],"then":"leave"}));
        let child = starts(&mut peer, &parent, "crash", &["Follow plan crash"]).remove(0);
        ended(&mut peer, &parent, &child, "interrupted");
        for index in ["1", "2"] {
            wait_until("the delegates to work", || {
                dir.0.join(format!("ready-{index}")).exists()
            });
            std::fs::write(dir.0.join(format!("release-{index}")), "").unwrap();
        }
        wait_until("both delegates to end", || {
            rows(&mut peer, &child).iter().all(|row| row["state"] == "done")
        });
        assert_eq!(turns(&mut peer, &child).len(), 1, "{report}");
        let terminal = promotion::terminal(&dir.0, &lever);
        let (ok, listed) = terminal(&["--list"], "");
        assert!(
            ok && listed
                .lines()
                .any(|l| l.starts_with(&child) && l.contains("(result on hold)")),
            "{listed}"
        );
        let held = rows(&mut peer, &child)[0].clone();
        let bring = json!({"op":"recover-tasks","thread":child,"group":held["group"],
            "revision":held["recovery"]["revision"],"action":{"kind":"return-results"}});
        let reply = call(&mut peer, bring);
        assert_eq!(reply["reply"], "ok", "{reply} {held}");
        let answer = answered(&mut peer, &child, 2);
        assert!(answer.contains("Finding 1") && answer.contains("Finding 2"), "{answer}");
        let (ok, listed) = terminal(&["--list"], "");
        assert!(
            ok && listed
                .lines()
                .all(|l| !l.starts_with(&child) || !l.contains("(result on hold)")),
            "{listed}"
        );
        assert_eq!(row(&mut peer, &parent, &child)["state"], "interrupted");
        assert_eq!(turns(&mut peer, &parent).len(), 1, "its task had ended");
    }
}

#[test]
fn the_terminal_shows_each_level_and_says_what_goes_along_with_a_delegate() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let [first, second, _] = branch(&dir.0, &mut peer, &parent, "part 1");
    let terminal = promotion::terminal(&dir.0, &lever);
    for (thread, delegates, child) in [
        (&parent, "Waiting for 2 delegates", &first),
        (&first, "Waiting for 1 delegate", &second),
    ] {
        let (ok, tasks) = terminal(&["tasks", thread], "");
        assert!(
            ok && tasks.contains(delegates) && tasks.contains(&format!("crowbar-agent tasks {child}")),
            "{tasks}"
        );
    }
    let (ok, targets) = terminal(&["targets", &second], "");
    let taken = format!("3 of 8 places taken under {parent} · level 2 of 3");
    assert!(ok && targets.contains(&taken), "{targets}");
    let (ok, asked) = terminal(&["promote", &second], "no\n");
    assert!(
        !ok && asked.contains("The threads it gave work to go with it."),
        "{asked}"
    );
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    ended(&mut peer, &parent, &first, "done");
}

const STARTS_WAITING_WORK: &str = "UPDATE OF state ON tasks WHEN OLD.state='starting' AND NEW.state='working'";

fn in_order(key: &str, briefs: &[&str], after: &[&[u32]]) -> Value {
    let mut request = give(key, briefs);
    request["arguments"]["report"] = json!("group");
    let assignments = request["arguments"]["assignments"].as_array_mut().unwrap();
    for ((assignment, brief), after) in assignments.iter_mut().zip(briefs).zip(after) {
        assignment["purpose"] = json!(brief);
        assignment["after"] = json!(after);
    }
    request
}

fn work(dir: &Path, part: usize) {
    wait_until("the part to be at work", || dir.join(format!("ready-{part}")).exists());
    std::fs::write(dir.join(format!("release-{part}")), "").unwrap();
}

fn return_results(peer: &mut UnixStream, parent: &str) {
    let held = rows(peer, parent)[0].clone();
    let bring = json!({"op":"recover-tasks","thread":parent,"group":held["group"],
        "revision":held["recovery"]["revision"],"action":{"kind":"return-results"}});
    let reply = call(peer, bring);
    assert_eq!(reply["reply"], "ok", "{reply} {held}");
}

#[test]
fn an_order_under_a_delegate_goes_on_after_a_restart_and_each_level_answers_once() {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("sums-up"), "").unwrap();
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    crate::common::refuse_writes(&db, STARTS_WAITING_WORK);
    let order = in_order("order", &["part 1", "part 2", "part 3"], &[&[], &[], &[1, 2]]);
    plan(&dir.0, "order", json!({"calls":[order]}));
    let first = starts(&mut peer, &parent, "top", &["Follow plan order"]).remove(0);
    wait_until("the delegate to wait for its order", || {
        row(&mut peer, &parent, &first)["delegates"] == json!({"working":2,"starting":1,"awaited":true})
    });
    for part in [2, 1] {
        work(&dir.0, part);
        wait_until("a part to end", || rows(&mut peer, &first)[part - 1]["state"] == "done");
    }
    let terminal = promotion::terminal(&dir.0, &lever);
    let (ok, listed) = terminal(&["tasks", &parent], "");
    assert!(ok && listed.contains("Waiting for 1 task to start"), "{listed}");
    let (ok, listed) = terminal(&["tasks", &first], "");
    assert!(ok && listed.contains("waiting to start · Ready to start"), "{listed}");
    drop(peer);
    lever.kill_and_wait();
    db.execute_batch("DROP TRIGGER refused").unwrap();

    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    work(&dir.0, 3);
    wait_until("the last part to end", || rows(&mut peer, &first)[2]["state"] == "done");
    assert_eq!(turns(&mut peer, &first).len(), 1, "nobody decided about its results");
    let waits = row(&mut peer, &parent, &first);
    assert_eq!((&waits["state"], &waits["waiting"]), (&json!("working"), &json!(true)));
    let parts: Vec<_> = rows(&mut peer, &first)
        .iter()
        .map(|row| row["child"]["thread"].as_str().unwrap().to_owned())
        .collect();
    return_results(&mut peer, &first);
    let answer = answered(&mut peer, &first, 2);
    let each: Vec<_> = (1..=3)
        .map(|part| format!("Finding {part} ({} turn 1)", parts[part - 1]))
        .collect();
    assert_eq!(answer, each.join("\n"));
    ended(&mut peer, &parent, &first, "done");
    assert_eq!(
        turns(&mut peer, &parent).len(),
        1,
        "nobody decided about this one either"
    );
    return_results(&mut peer, &parent);
    assert_eq!(answered(&mut peer, &parent, 2), format!("{answer} ({first} turn 2)"));
    assert_eq!(
        (turns(&mut peer, &first).len(), turns(&mut peer, &parent).len()),
        (2, 2)
    );
}

#[test]
fn orders_at_two_levels_share_the_places_of_the_branch_and_start_when_all_are_taken() {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("sums-up"), "").unwrap();
    let (_lever, mut peer, parent) = delegate_parent(&dir.0);
    limits(&mut peer, 3, 4);
    let calls = json!([
        in_order("order", &["part 1", "part 2"], &[&[], &[1]]),
        {"name":"delegate_targets","arguments":{}},
        give("more", &["part 9"])
    ]);
    plan(&dir.0, "first", json!({"calls":calls}));
    let mut request = in_order("top", &["Follow plan first", "part 3"], &[&[], &[1]])["arguments"].clone();
    request["op"] = json!("delegate");
    request["thread"] = json!(parent);
    request["turn"] = json!(1);
    let receipt = call(&mut peer, request);
    let [first, last] = [0, 1].map(|n| receipt["tasks"][n].clone());
    assert_eq!(last["after"], json!([first["task"]]), "{receipt}");
    let first = first["child"].as_str().unwrap();
    let said: Value = serde_json::from_str(&answered(&mut peer, first, 1)).unwrap();
    assert_eq!(
        said["replies"][1]["capacity"],
        json!({"limit":3,"active":2,"available":0,"branch":{"limit":4,"active":4},"level":1,"levels":3})
    );
    let full = "Lever Settings allow 4 delegates at once under one thread, and 4 are working or waiting to start.";
    assert!(said["replies"][2]["error"].as_str().unwrap().contains(full), "{said}");
    for part in [1, 2] {
        assert!(!dir.0.join("ready-3").exists(), "the first task is not done yet");
        work(&dir.0, part);
    }
    let answer = answered(&mut peer, first, 2);
    assert!(
        answer.starts_with("Finding 1 (") && answer.contains("\nFinding 2 ("),
        "{answer}"
    );
    work(&dir.0, 3);
    let report = answered(&mut peer, &parent, 2);
    let parts: Vec<_> = report.lines().collect();
    assert!(
        parts[0].starts_with("Finding 1 (") && parts[1].ends_with(&format!("({first} turn 2)")),
        "{report}"
    );
    assert!(parts[2].starts_with("Finding 3 ("), "{report}");
    let guides = std::fs::read_to_string(dir.0.join("guides")).unwrap();
    let before: Vec<Value> = serde_json::from_str(guides.lines().last().unwrap()).unwrap();
    assert_eq!(before[0]["answer"], answer, "{guides}");
}

fn never_worked(dir: &Path, part: usize) {
    assert!(!dir.join(format!("ready-{part}")).exists(), "part {part} started");
}

#[test]
fn a_stop_at_any_level_ends_ready_work_below_it_and_nothing_starts_afterwards() {
    for (stop, last) in [
        ("parent", "stopped"),
        ("delegate", "failed"),
        ("cancel", "failed"),
        ("everything", "stopped"),
    ] {
        let dir = TempDir::new();
        let (lever, mut peer, parent) = delegate_parent(&dir.0);
        let db = rusqlite::Connection::open(lever.database()).unwrap();
        crate::common::refuse_writes(&db, STARTS_WAITING_WORK);
        let order = in_order("order", &["part 1", "part 2"], &[&[], &[1]]);
        plan(&dir.0, "first", json!({"calls":[order]}));
        let mut request = in_order("top", &["Follow plan first", "part 3"], &[&[], &[1]])["arguments"].clone();
        request["op"] = json!("delegate");
        request["thread"] = json!(parent);
        request["turn"] = json!(1);
        let receipt = call(&mut peer, request);
        let first = receipt["tasks"][0]["child"].as_str().unwrap().to_owned();
        work(&dir.0, 1);
        wait_until("only ready work to be left", || {
            row(&mut peer, &parent, &first)["delegates"] == json!({"working":0,"starting":1,"awaited":true})
        });
        let request = match stop {
            "parent" => json!({"op":"stop","thread":parent}),
            "delegate" => json!({"op":"stop","thread":first}),
            "everything" => json!({"op":"stop-all"}),
            _ => {
                let cancel = json!({"name":"cancel_task","arguments":{"task":receipt["tasks"][0]["task"]}});
                let turn = send_calls(&dir.0, &mut peer, &parent, json!([cancel]));
                let reply = tool_results(&mut peer, &parent, turn);
                assert_eq!(reply["replies"][0]["reply"], "ok", "{reply}");
                json!({"op":"tasks","thread":parent})
            }
        };
        let reply = call(&mut peer, request);
        assert_ne!(reply["reply"], "error", "{stop} {reply}");
        ended(&mut peer, &parent, &first, "stopped");
        wait_until("the work that waited to end", || {
            rows(&mut peer, &parent)[1]["ended"].is_number()
        });
        db.execute_batch("DROP TRIGGER refused").unwrap();
        let (below, above) = (rows(&mut peer, &first), rows(&mut peer, &parent));
        assert_eq!(
            (&below[1]["state"], &above[1]["state"]),
            (&json!("stopped"), &json!(last)),
            "{stop} {below:?} {above:?}"
        );
        if last == "failed" {
            let reason = "This task waited for “Follow plan first”, which was stopped.";
            assert_eq!(above[1]["error"], reason, "{stop}");
        }
        let next = call(&mut peer, json!({"op":"send","thread":parent,"text":"Go on"}));
        assert_ne!(next["reply"], "error", "{next}");
        wait_until("the parent to go on", || {
            turns(&mut peer, &parent)
                .iter()
                .any(|turn| turn["message"] == "Go on" && turn["state"] == "done")
        });
        for part in [2, 3] {
            never_worked(&dir.0, part);
        }
        assert_eq!(turns(&mut peer, &first).len(), 1, "{stop}");
    }
}

#[test]
fn an_order_under_a_delegate_that_crashed_waits_for_a_decision_that_the_terminal_names() {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("sums-up"), "").unwrap();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let order = in_order("order", &["part 1", "part 2"], &[&[], &[1]]);
    plan(&dir.0, "crash", json!({"calls":[order],"then":"leave"}));
    let first = starts(&mut peer, &parent, "crash", &["Follow plan crash"]).remove(0);
    ended(&mut peer, &parent, &first, "interrupted");
    work(&dir.0, 1);
    wait_until("the order to need the person", || {
        rows(&mut peer, &first)[1]["needs"] == "decision"
    });
    let terminal = promotion::terminal(&dir.0, &lever);
    let (ok, listed) = terminal(&["tasks", &first], "");
    let says = "waiting to start · Ready to start. Decide about this thread’s unfinished task or this group to go on.";
    assert!(ok && listed.contains(says), "{listed}");
    let rows_held = rows(&mut peer, &first);
    for row in &rows_held {
        assert_eq!(row["recovery"]["state"], "held", "{rows_held:?}");
    }
    let threads = call(&mut peer, json!({"op":"list"}))["threads"].clone();
    let asks = |thread: &str| {
        let threads = threads.as_array().unwrap();
        threads.iter().find(|row| row["thread"] == thread).unwrap()["waiting"] == true
    };
    assert!(asks(&first), "{threads}");
    never_worked(&dir.0, 2);
    return_results(&mut peer, &first);
    let answer = answered(&mut peer, &first, 2);
    assert!(answer.starts_with("Finding 1 ("), "{answer}");
    let never = rows(&mut peer, &first)[1].clone();
    assert!(
        never["ended"].is_number() && never.get("child").is_none() && never.get("needs").is_none(),
        "{never}"
    );
    never_worked(&dir.0, 2);
}

#[test]
fn a_delegate_that_only_reads_gives_reading_in_order_and_answers_with_all_of_it() {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("sums-up"), "").unwrap();
    let (_lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut order = in_order("order", &["part 1", "part 2"], &[&[], &[1]]);
    for assignment in order["arguments"]["assignments"].as_array_mut().unwrap() {
        assignment.as_object_mut().unwrap().remove("access");
    }
    std::fs::write(dir.0.join("tool-calls"), json!([order]).to_string()).unwrap();
    let receipt = call(&mut peer, limited_task(&parent, "read", "Use the review tools"));
    let reader = receipt["tasks"][0]["child"].as_str().unwrap().to_owned();
    wait_until("the reader to wait for its order", || {
        row(&mut peer, &parent, &reader)["delegates"] == json!({"working":1,"starting":1,"awaited":true})
    });
    let given = rows(&mut peer, &reader);
    assert_eq!(
        (&given[1]["access"], &given[1]["mode"]),
        (&json!("commands"), &json!("read-only+never"))
    );
    for part in [1, 2] {
        work(&dir.0, part);
    }
    let answer = answered(&mut peer, &reader, 2);
    let children: Vec<_> = rows(&mut peer, &reader)
        .iter()
        .map(|row| row["child"]["thread"].as_str().unwrap().to_owned())
        .collect();
    let [one, two] = [0, 1].map(|n| format!("Finding {} ({} turn 1)", n + 1, children[n]));
    assert_eq!(answer, format!("{one}\n{two}"));
    ended(&mut peer, &parent, &reader, "done");
    assert_eq!(resume(&mut peer, &children[1])["mode"], "read-only+never");
}

#[test]
fn an_independent_delegate_takes_its_order_along_and_a_stop_above_leaves_it() {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("sums-up"), "").unwrap();
    let (_lever, mut peer, parent) = delegate_parent(&dir.0);
    let order = in_order("order", &["part 1", "part 2"], &[&[], &[1]]);
    plan(&dir.0, "order", json!({"calls":[order]}));
    let first = starts(&mut peer, &parent, "top", &["Follow plan order"]).remove(0);
    wait_until("the order to be given", || rows(&mut peer, &first).len() == 2);
    let task = row(&mut peer, &parent, &first)["id"].clone();
    let reply = call(&mut peer, json!({"op":"promote","thread":first,"task":task}));
    assert_eq!(reply["reply"], "ok", "{reply}");
    for (thread, active) in [(&parent, 0), (&first, 2)] {
        let capacity = call(&mut peer, json!({"op":"delegate-targets","thread":thread}))["capacity"].clone();
        assert_eq!(
            (&capacity["active"], &capacity["branch"]["active"], &capacity["level"]),
            (&json!(active), &json!(active), &json!(0))
        );
    }
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
    for part in [1, 2] {
        work(&dir.0, part);
    }
    let answer = answered(&mut peer, &first, 2);
    assert!(
        answer.starts_with("Finding 1 (") && answer.contains("\nFinding 2 ("),
        "{answer}"
    );
}
