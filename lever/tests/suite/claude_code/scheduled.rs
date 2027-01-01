use super::*;

pub(super) fn cron(id: &str, next: i64) -> Value {
    json!({"step":"tool_call","id":format!("create-{id}"),"tool":"CronCreate","ask":false,
        "input":{"cron":"*/5 * * * *","prompt":"Read the draft.","recurring":true},
        "tool_use_result":{"id":id,"durable":false,"humanSchedule":"Every 5 minutes",
            "recurring":true,"nextFireAt":next*1000,"maxAgeMs":2592000000_u64}})
}

pub(super) fn wakeup(next: i64) -> Value {
    json!({"step":"tool_call","id":"wake","tool":"ScheduleWakeup","ask":false,
        "input":{"delaySeconds":300,"reason":"Check the notes.","prompt":"Read the notes."},
        "tool_use_result":{"scheduledFor":next*1000,"clampedDelaySeconds":300,"wasClamped":false,
            "endsTurnWhenAlone":false,"outsideLoop":true}})
}

pub(super) fn later() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 300
}

fn start(dir: &Path, rules: Value) -> (RunningLever, UnixStream) {
    let fixture = dir.join("fixture");
    std::fs::create_dir_all(&fixture).unwrap();
    configured_parent_in(
        dir,
        json!({"version":"2.1.354","rules":rules}),
        &fixture,
        &[
            "--idle-timeout-ms".into(),
            "250".into(),
            "--wake-quiet-ms".into(),
            "100".into(),
        ],
        &[],
    )
}

fn ask(person: &mut UnixStream, cwd: &Path, thread: Option<&str>, text: &str) -> String {
    let sent = call(
        person,
        json!({"op":"send","cwd":cwd,"thread":thread,"instance":"claude-code","mode":"full-access","text":text}),
    );
    let id = sent["thread"].as_str().unwrap();
    let events = turn_events(person, id, sent["turn"].as_u64().unwrap());
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    id.into()
}

fn waits(person: &mut UnixStream, thread: &str) -> Vec<Value> {
    call(person, json!({"op":"waits","thread":thread}))["waits"]
        .as_array()
        .unwrap()
        .clone()
}

fn delegate_refusals(dir: &Path) -> Vec<Value> {
    live_log_entries(&dir.join("log"))
        .into_iter()
        .filter(|entry| entry["event"] == "refusal")
        .map(|entry| {
            assert_eq!(
                entry["reason"],
                "Delegates cannot schedule future turns. They can wait for events."
            );
            entry["id"].clone()
        })
        .collect()
}

#[test]
fn a_delegate_cannot_schedule_native_jobs_but_the_person_can_on_the_same_thread() {
    let dir = TempDir::new();
    let mut personal_wakeup = wakeup(later());
    personal_wakeup["id"] = json!("personal-wakeup");
    let mut project = cron("bbaaccdd", later());
    project["input"]["durable"] = json!(true);
    let mut personal_project = project.clone();
    personal_project["id"] = json!("personal-project");
    let script = json!({"version":"2.1.354","rules":[
        {"contains":"Review fixture","steps":[cron("aabbccdd",later()),wakeup(later()),project,{"step":"text","text":"Reviewed."}]},
        {"contains":"Plan my review","steps":[cron("11223344",later()),personal_wakeup,personal_project]}
    ]});
    let (mut lever, mut peer, parent) = parent_with_script(&dir.0, script.clone());
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute_batch(
        "CREATE TRIGGER refuse_marker BEFORE INSERT ON ignored_sessions
         WHEN NEW.reason = 'scheduled' BEGIN SELECT RAISE(ABORT,'unexpected schedule'); END;",
    )
    .unwrap();
    let receipt = give_with_access(&mut peer, &parent, "work", "parent");
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    let ended = read_until(&mut peer, |v| v["event"] == "task" && v["task"]["ended"].is_number());
    assert_eq!(ended["task"]["state"], "done", "{ended}");
    turn_events(&mut peer, &parent, 2);
    assert_eq!(
        delegate_refusals(&dir.0),
        [json!("create-aabbccdd"), json!("wake"), json!("create-bbaaccdd")]
    );
    assert!(waits(&mut peer, child).is_empty());
    db.execute_batch("DROP TRIGGER refuse_marker").unwrap();
    drop(db);
    let session = common::harness_session(&lever, child).unwrap();
    for _ in 0..2 {
        lever.kill_and_wait();
        (lever, peer) = configured_parent(&dir.0, script.clone());
        assert!(waits(&mut peer, child).is_empty());
        assert_eq!(common::harness_session(&lever, child).as_ref(), Some(&session));
        assert_eq!(resume(&mut peer, child)["turns"].as_array().unwrap().len(), 1);
    }
    ask(&mut peer, &dir.0.join("work"), Some(child), "Plan my review");
    assert_eq!(waits(&mut peer, child)[0]["jobs"].as_array().unwrap().len(), 2);
    assert!(
        live_log_entries(&dir.0.join("log"))
            .iter()
            .any(|entry| entry["event"] == "refusal"
                && entry["id"] == "personal-project"
                && entry["reason"].as_str().unwrap().contains("Use set_wait"))
    );
}

#[test]
fn a_background_report_schedules_jobs_only_for_the_person() {
    let dir = TempDir::new();
    let script = json!({"version":"2.1.354","rules":[
        {"contains":"Review fixture","steps":[
            {"step":"background","task_id":"read","tool_use_id":"read-now","after_ms":0,
             "steps":[cron("abcdef12",later()),wakeup(later()),{"step":"text","text":"Reviewed."}]},
            {"step":"text","text":"Reading."}
        ]}
    ]});
    let (_lever, mut peer, parent) = parent_with_script(&dir.0, script);
    let receipt = give_with_access(&mut peer, &parent, "work", "parent");
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    let ended = read_until(&mut peer, |v| v["event"] == "task" && v["task"]["ended"].is_number());
    assert_eq!(ended["task"]["state"], "done", "{ended}");
    turn_events(&mut peer, &parent, 2);
    let record = resume(&mut peer, child);
    assert_eq!(record["turns"][1]["state"], "done", "{record}");
    assert!(waits(&mut peer, child).is_empty());
    assert_eq!(delegate_refusals(&dir.0), [json!("create-abcdef12"), json!("wake")]);
    let personal = ask(&mut peer, &dir.0.join("work"), None, "Review fixture");
    assert_eq!(turn_events(&mut peer, &personal, 2).last().unwrap()["event"], "done");
    let jobs = waits(&mut peer, &personal);
    assert_eq!(jobs[0]["jobs"].as_array().unwrap().len(), 2, "{jobs:?}");
}

fn timer(id: &str) -> Value {
    json!({"step":"call_mcp","id":id,"server":"crowbar","tool":"set_wait",
        "arguments":{"on":"time","every_minutes":30,"note":id}})
}

fn callback_calls(dir: &Path) -> Value {
    live_log_entries(&dir.join("log"))
        .into_iter()
        .filter(|entry| matches!(entry["event"].as_str(), Some("mcp" | "refusal")))
        .map(|entry| json!([entry["id"], entry["ok"]]))
        .collect()
}

fn file_wait_source(lever: &RunningLever, pending: &[Value]) -> Option<String> {
    let event = pending.iter().find(|wait| wait["on"] == "file_changed").unwrap();
    rusqlite::Connection::open(lever.database())
        .unwrap()
        .query_row(
            "SELECT (SELECT value FROM meta WHERE key='wait_source:'||?1)",
            [event["wait"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap()
}

#[test]
fn a_running_turn_can_still_set_waits_after_an_instance_edit() {
    let dir = TempDir::new();
    let finish = dir.0.join("finish");
    let script = json!({"version":"2.1.354","rules":[
        {"contains":"Plan","steps":[
            timer("before"),{"step":"command","id":"review","movable":false,"until":finish},
            timer("after"),{"step":"call_mcp","id":"event","server":"crowbar","tool":"set_wait",
                "arguments":{"on":"notification_arrived","app":"editor","note":"Read the draft."}},
            {"step":"text","text":"Ready."}
        ]}
    ]});
    let (_lever, mut peer) = configured_parent(&dir.0, script);
    let sent = call(
        &mut peer,
        json!({"op":"send","cwd":dir.0,"instance":"claude-code","mode":"full-access","text":"Plan"}),
    );
    let thread = sent["thread"].as_str().unwrap();
    common::wait_until("the first reminder", || {
        callback_calls(&dir.0) == json!([["before", true]])
    });
    let mut instance = call(&mut peer, json!({"op":"instances"}))["instances"][0].clone();
    instance["env"]["DEMO_CHANGE"] = json!("1");
    let saved = call(&mut peer, json!({"op":"update-instance","instance":instance}));
    assert_eq!(saved["reply"], "instance", "{saved}");
    std::fs::write(finish, []).unwrap();
    let events = turn_events(&mut peer, thread, sent["turn"].as_u64().unwrap());
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert_eq!(
        callback_calls(&dir.0),
        json!([["before", true], ["after", true], ["event", true]])
    );
    assert_eq!(waits(&mut peer, thread).len(), 3);
}

fn queue_behind_callback(
    dir: &Path,
    callback: Value,
    personal: Value,
    ask_first: bool,
) -> (RunningLever, UnixStream, String, u64) {
    let gate = dir.join("begin");
    let script = json!({"version":"2.1.354","rules":[
        {"contains":"Review fixture","steps":[
            {"step":"background","task_id":"watch","after_ms":0,"before_init":gate,"steps":callback},
            {"step":"text","text":"Watching."}
        ]},
        {"contains":"Separate question","steps":personal}
    ]});
    let (lever, mut peer, parent) = parent_with_script(dir, script);
    let receipt = give_with_access(&mut peer, &parent, "work", "parent");
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    let ended = read_until(&mut peer, |v| v["event"] == "task" && v["task"]["ended"].is_number());
    assert_eq!(ended["task"]["state"], "done", "{ended}");
    let logged = |name: &str| {
        live_log_entries(&dir.join("log"))
            .iter()
            .any(|entry| entry["event"] == name)
    };
    common::wait_until("the callback to reach its gate", || logged("report_submitted"));
    if ask_first {
        let changed = call(&mut peer, json!({"op":"set-mode","thread":child,"mode":"ask-first"}));
        assert_eq!(changed["reply"], "mode-set", "{changed}");
    }
    let (_, sent) = send_to(&mut peer, Some(child), None, "Separate question", &dir.join("work"));
    common::wait_until("the personal prompt to queue behind the callback", || {
        logged("steer_queued")
    });
    std::fs::write(&gate, []).unwrap();
    (lever, peer, child.to_owned(), sent)
}

#[test]
fn ask_first_only_shows_the_queued_personal_prompts_own_wait() {
    let dir = TempDir::new();
    let requested = |id| {
        let mut step = timer(id);
        step["ask"] = json!(true);
        json!([step, {"step":"text","text":"Ready."}])
    };
    let (_lever, mut peer, child, sent) =
        queue_behind_callback(&dir.0, requested("callback"), requested("personal"), true);
    let request = read_until(&mut peer, |v| {
        v["thread"] == child
            && (v["event"] == "request" && v["state"] == "waiting"
                || matches!(v["event"].as_str(), Some("failed" | "done" | "stopped")))
    });
    assert_eq!(request["turn"], sent, "{request}");
    assert_eq!(request["title"], "crowbar_set_wait", "{request}");
    let args: Value = serde_json::from_str(request["detail"].as_str().unwrap()).unwrap();
    assert_eq!(args["note"], "personal", "{args}");
    write_frame(
        &mut peer,
        &json!({"op":"answer","thread":child,"request":request["request"],"answer":"once"}),
    )
    .unwrap();
    assert_eq!(turn_events(&mut peer, &child, sent).last().unwrap()["event"], "done");
    assert_eq!(callback_calls(&dir.0), json!([["callback", false], ["personal", true]]));
    let saved = waits(&mut peer, &child);
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert_eq!(saved[0]["note"], "personal");
}

#[test]
fn a_callback_cannot_borrow_a_waiting_personal_prompts_turn_to_schedule_work() {
    let dir = TempDir::new();
    let callback = json!([cron("abcdef12",later()),timer("callback"),
        {"step":"call_mcp","id":"event","server":"crowbar","tool":"set_wait",
            "arguments":{"on":"notification_arrived","app":"editor","note":"Read the draft."}},
        {"step":"text","text":"Reviewed."}]);
    let personal = json!([cron("aabbccdd",later()),timer("personal"),{"step":"text","text":"Ready."}]);
    let (_lever, mut peer, child, sent) = queue_behind_callback(&dir.0, callback, personal, false);
    assert_eq!(turn_events(&mut peer, &child, sent).last().unwrap()["event"], "done");
    let saved = waits(&mut peer, &child);
    assert_eq!(
        callback_calls(&dir.0),
        json!([
            ["create-abcdef12", null],
            ["callback", false],
            ["event", false],
            ["personal", true]
        ]),
        "{saved:?}"
    );
    assert_eq!(saved.len(), 2, "{saved:?}");
    assert!(saved.iter().any(|w| w["note"] == "personal"));
    assert!(
        saved
            .iter()
            .any(|w| w["jobs"].as_array().is_some_and(|jobs| jobs.len() == 1))
    );
}

#[test]
fn a_delayed_assignment_callback_keeps_its_task_after_a_personal_turn() {
    let dir = TempDir::new();
    let gate = dir.0.join("begin");
    let script = json!({"version":"2.1.354","rules":[
        {"contains":"Review fixture","steps":[
            {"step":"background","task_id":"watch","after_ms":0,"until":gate,
             "steps":[cron("abcdef12",later()),timer("callback"),
                {"step":"call_mcp","id":"event","server":"crowbar","tool":"set_wait",
                    "arguments":{"on":"file_changed","path":"draft","note":"Review the correction."}},
                {"step":"text","text":"Reviewed."}]},
            {"step":"text","text":"Watching."}
        ]},
        {"contains":"Separate question","steps":[{"step":"text","text":"Ready."}]},
        {"contains":"Review the correction.","steps":[timer("from-event"),{"step":"text","text":"Checked."}]}
    ]});
    let (mut lever, mut peer, parent) = parent_with_script(&dir.0, script.clone());
    let work = dir.0.join("work");
    let draft = work.join("draft");
    std::fs::write(&draft, "First").unwrap();
    let receipt = give_with_access(&mut peer, &parent, "work", "parent");
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    let ended = read_until(&mut peer, |v| v["event"] == "task" && v["task"]["ended"].is_number());
    assert_eq!(ended["task"]["state"], "done", "{ended}");
    let (_, sent) = send_to(&mut peer, Some(child), None, "Separate question", &work);
    assert_eq!(sent, 2);
    assert_eq!(turn_events(&mut peer, child, sent).last().unwrap()["event"], "done");
    assert!(waits(&mut peer, child).is_empty());
    std::fs::write(&gate, []).unwrap();
    assert_eq!(turn_events(&mut peer, child, 3).last().unwrap()["event"], "done");
    let pending = waits(&mut peer, child);
    let source = file_wait_source(&lever, &pending);
    std::fs::write(&draft, "Revised").unwrap();
    common::wait_until("the file change to start a turn and finish", || {
        resume(&mut peer, child)["turns"][3]["state"] == "done"
    });
    let saved = waits(&mut peer, child);
    lever.kill_and_wait();
    let (_again, mut watcher) = configured_parent(&dir.0, script);
    let restored = waits(&mut watcher, child);
    assert_eq!(
        callback_calls(&dir.0),
        json!([
            ["create-abcdef12", null],
            ["callback", false],
            ["event", true],
            ["from-event", false]
        ]),
        "source={source:?} saved={saved:?} restored={restored:?}"
    );
    assert_eq!(source.as_deref(), receipt["tasks"][0]["task"].as_str());
    assert!(saved.is_empty() && restored.is_empty(), "{saved:?} {restored:?}");
}

#[test]
fn a_delegates_report_helper_cannot_schedule_during_a_personal_turn() {
    timers_from_an_earlier_helper(false, false);
}

#[test]
fn a_personal_helper_can_schedule_during_a_delegates_report() {
    timers_from_an_earlier_helper(true, false);
}

#[test]
fn a_delegates_helper_keeps_the_assignment_when_its_event_starts_a_turn() {
    timers_from_an_earlier_helper(false, true);
}

#[test]
fn a_personal_helpers_event_can_start_a_turn_that_schedules_a_reminder() {
    timers_from_an_earlier_helper(true, true);
}

fn timers_from_an_earlier_helper(personal_helper: bool, after_event: bool) {
    let dir = TempDir::new();
    let ready = dir.0.join("report");
    let launch = json!([
        {"step":"background","task_id":"read","agent":true,"tool_use_id":"read-now",
            "after_ms":0,"until":dir.0.join("finish"),"steps":[]},
        {"step":"text","text":"Checking."}
    ]);
    let request = if after_event {
        json!({"step":"call_mcp","id":"change","server":"crowbar","tool":"set_wait",
            "arguments":{"on":"file_changed","path":"draft","note":"Read the revision."}})
    } else {
        timer("helper")
    };
    let schedule = json!([
        {"step":"from_background","task_id":"read","steps":[request]},
        timer("main"), {"step":"text","text":"Ready."}
    ]);
    let (personal, report, report_turn) = if personal_helper {
        (launch, schedule, 4)
    } else {
        (schedule, launch, 3)
    };
    let script = json!({"version":"2.1.354","rules":[
        {"contains":"Review fixture","steps":[
            {"step":"background","task_id":"first","tool_use_id":"start","after_ms":0,"steps":[
                {"step":"background","task_id":"check","tool_use_id":"check-now","after_ms":0,
                    "until":ready,"steps":report},
                {"step":"text","text":"Checking another chapter."}
            ]},
            {"step":"text","text":"Reading."}
        ]},
        {"contains":"Separate question","steps":personal},
        {"contains":"Read the revision.","steps":[timer("helper"),{"step":"text","text":"Read."}]}
    ]});
    let (mut lever, mut peer, parent) = parent_with_script(&dir.0, script.clone());
    let draft = dir.0.join("work").join("draft");
    if after_event {
        std::fs::write(&draft, "First").unwrap();
    }
    let receipt = give_with_access(&mut peer, &parent, "work", "parent");
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    let mut person = handshake(&lever.person);
    let mut wait_for_report = |turn: usize| {
        common::wait_until("the assignment report to finish", || {
            resume(&mut person, child)["turns"][turn - 1]["state"] == "done"
        });
    };
    wait_for_report(2);
    for turn in [3, 4] {
        if turn == report_turn {
            std::fs::write(&ready, []).unwrap();
            wait_for_report(turn);
        } else {
            let (_, sent) = send_to(&mut peer, Some(child), None, "Separate question", &dir.0.join("work"));
            assert_eq!(sent, turn as u64);
            assert_eq!(turn_events(&mut peer, child, sent).last().unwrap()["event"], "done");
        }
    }
    let record = resume(&mut person, child);
    let helper = &record["turns"][2]["subagents"][0];
    assert_eq!(helper["state"], "working", "{record}");
    assert_eq!(helper["acts"][0]["title"], "crowbar_set_wait", "{record}");
    let assigned: bool = rusqlite::Connection::open(lever.database())
        .unwrap()
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM task_input_turns d JOIN turns t ON t.id=d.turn
             WHERE t.thread_id=?1 AND t.turn_number=?2)",
            rusqlite::params![child, report_turn as i64],
            |row| row.get(0),
        )
        .unwrap();
    assert!(assigned, "{record}");
    if after_event {
        let pending = waits(&mut person, child);
        let source = file_wait_source(&lever, &pending);
        std::fs::write(dir.0.join("finish"), []).unwrap();
        std::fs::write(&draft, "Revised").unwrap();
        common::wait_until("the file change to start a turn and finish", || {
            resume(&mut person, child)["turns"]
                .as_array()
                .unwrap()
                .iter()
                .any(|turn| {
                    turn["message"]
                        .as_str()
                        .is_some_and(|m| m.contains("Read the revision."))
                        && turn["state"] == "done"
                })
        });
        let expected = (!personal_helper).then(|| receipt["tasks"][0]["task"].as_str().unwrap());
        assert_eq!(source.as_deref(), expected);
    }
    let calls: Vec<_> = live_log_entries(&dir.0.join("log"))
        .into_iter()
        .filter(|entry| entry["event"] == "mcp")
        .map(|entry| json!([entry["id"], entry["ok"]]))
        .collect();
    let before = waits(&mut person, child);
    lever.kill_and_wait();
    let (_again, mut watcher) = configured_parent(&dir.0, script);
    assert_eq!(waits(&mut watcher, child), before);
    assert_eq!(before.len(), 1, "{before:?} {helper}");
    assert_eq!(before[0]["note"], if personal_helper { "helper" } else { "main" });
    let expected = if after_event {
        json!([
            ["change", true],
            ["main", !personal_helper],
            ["helper", personal_helper]
        ])
    } else {
        json!([["helper", personal_helper], ["main", !personal_helper]])
    };
    assert_eq!(json!(calls), expected);
}

#[test]
fn switching_instances_cannot_discard_a_pending_job_even_when_the_account_is_shared() {
    let dir = TempDir::new();
    let cfg = dir.0.join("account");
    write_stub_account(&cfg, "person@example.org");
    let script = common::write_script(
        &dir.0,
        &json!({"version":"2.1.354","rules":[
            {"contains":"Start a review","steps":[cron("1234abcd",later())]},
            {"contains":"Continue","steps":[{"step":"text","text":"Ready."}]}
        ]}),
    );
    let settings = write_claude_settings(
        &dir.0,
        json!([
            claude_instance_json("claude-code", "Claude Code", &script, None, Some(&cfg)),
            claude_instance_json("peer", "Second", &script, None, Some(&cfg))
        ]),
    );
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.display().to_string()],
        &[],
    );
    let mut peer = handshake(&lever.person);
    for instance in ["claude-code", "peer"] {
        wait_for_instance_state(&mut peer, instance, "signed-in");
    }
    let thread = ask(&mut peer, &dir.0, None, "Start a review");
    let scheduled = waits(&mut peer, &thread);
    assert_eq!(scheduled.len(), 1);
    let switch = json!({"op":"send","thread":thread,"instance":"peer","mode":"full-access","text":"Continue"});
    let reply = call(&mut peer, switch.clone());
    assert_eq!(reply["code"], "working", "{reply}");
    assert!(reply["message"].as_str().unwrap().contains("Claude Code"));
    assert_eq!(waits(&mut peer, &thread), scheduled);
    assert_eq!(
        call(&mut peer, json!({"op":"end-wait","wait":scheduled[0]["wait"]}))["reply"],
        "ok"
    );
    let sent = call(&mut peer, switch);
    assert_eq!(sent["turn"], 2, "{sent}");
    assert_eq!(turn_events(&mut peer, &thread, 2).last().unwrap()["event"], "done");
    assert!(waits(&mut peer, &thread).is_empty());
}

#[test]
fn job_times_follow_the_saved_clock_without_replacing_the_schedule() {
    use crowbar_protocol::time_format::{SavedTimeFormat, TimeFormat};

    let dir = TempDir::new();
    let next = later();
    let mut job = cron("1234abcd", next);
    job["input"]["cron"] = json!("13 21 * * *");
    job["tool_use_result"]["humanSchedule"] = json!("Every day at 9:13 PM");
    let (_lever, mut peer) = start(&dir.0, json!([{"contains":"Schedule","steps":[job]}]));
    let thread = ask(&mut peer, &dir.0, None, "Schedule a check");
    let id = waits(&mut peer, &thread)[0]["wait"].clone();
    let config = crowbar_fs::person_config_dir(&dir.0.join("lever-home"));
    std::fs::create_dir_all(&config).unwrap();
    for format in [
        TimeFormat::TwelveHour,
        TimeFormat::TwentyFourHour,
        TimeFormat::TwelveHour,
    ] {
        let settings = SavedTimeFormat {
            schema_version: SavedTimeFormat::SCHEMA,
            format,
        };
        std::fs::write(
            config.join(SavedTimeFormat::FILE_NAME),
            serde_json::to_vec(&settings).unwrap(),
        )
        .unwrap();
        let row = &waits(&mut peer, &thread)[0];
        assert_eq!(row["wait"], id);
        assert_eq!(row["next"], next);
        let note = row["note"].as_str().unwrap();
        let (start, end) = note.split_once(" · Ends ").unwrap();
        let (prompt, next) = start.split_once(" · Next ").unwrap();
        assert!(
            prompt.contains("Read the draft.") && !prompt.contains("9:13 PM"),
            "{note}"
        );
        for when in [next, end] {
            assert!(when.contains(" on "), "{note}");
            assert_eq!(
                when.contains(" AM ") || when.contains(" PM "),
                format == TimeFormat::TwelveHour,
                "{note}"
            );
        }
    }
}

#[test]
fn native_waits_belong_to_their_thread_and_end_with_its_harness() {
    let dir = TempDir::new();
    let next = later();
    let (lever, mut person) = start(
        &dir.0,
        json!([
            {"contains":"loop","steps":[cron("aaaa1234",next)]},
            {"contains":"check","steps":[{"step":"text","text":"Still here."}]},
            {"contains":"exit","steps":[{"step":"exit_mid_turn"}]}
        ]),
    );
    let mut watcher = handshake(&lever.person);
    assert_eq!(
        call(&mut watcher, json!({"op":"waits","watch":true}))["waits"],
        json!([])
    );
    let thread = ask(&mut person, &dir.0, None, "loop");
    let first = waits(&mut person, &thread);
    assert_eq!(first.len(), 1);
    let job = &first[0];
    assert_eq!(job["thread"], thread);
    assert_eq!(job["next"], next);
    assert_eq!(job["repeat"], true);
    assert_eq!(job["jobs"][0]["label"], "Read the draft. · Every 5 minutes");
    assert_eq!(job["jobs"][0]["next"], next);
    assert!(job["jobs"][0]["ends"].as_i64().unwrap() > next);
    let note = job["note"].as_str().unwrap();
    assert!(
        note.contains("Read the draft.") && note.to_lowercase().contains("restart"),
        "{job}"
    );
    let seen = read_until(&mut watcher, |e| e["event"] == "wait");
    assert_eq!(seen["state"], "waiting");
    assert_eq!(seen["wait"], *job);
    let other = ask(&mut person, &dir.0, None, "loop");
    let second = waits(&mut person, &other);
    assert_eq!(second.len(), 1);
    assert_ne!(job["wait"], second[0]["wait"]);
    let idle = ask(&mut person, &dir.0, None, "check");
    common::wait_until("only the idle harness to end", || {
        lever.log_text().contains(&format!("for {idle} after idle timeout"))
    });
    common::change_harness_settings(&dir.0, &lever);
    ask(&mut person, &dir.0, Some(&thread), "check");
    assert_eq!(waits(&mut person, &thread), first);
    let end = json!({"op":"end-wait","wait":job["wait"]});
    assert_eq!(call(&mut person, end.clone())["reply"], "ok");
    assert_eq!(call(&mut person, end)["code"], "no-wait");
    assert_eq!(
        read_until(&mut watcher, |e| e["event"] == "wait" && e["state"] == "ended")["wait"],
        *job
    );
    assert!(waits(&mut person, &thread).is_empty());
    assert_eq!(waits(&mut person, &other), second);
    let (_, turn) = send_to(&mut person, Some(&other), None, "exit", &dir.0);
    turn_events(&mut person, &other, turn);
    assert_eq!(
        read_until(&mut watcher, |e| e["event"] == "wait" && e["state"] == "ended")["wait"],
        second[0]
    );
    assert!(waits(&mut person, &other).is_empty());
}

#[test]
fn stop_ends_the_native_job_and_holds_a_saved_wait() {
    let dir = TempDir::new();
    let next = later();
    let saved = json!({"step":"call_mcp","id":"saved","server":"crowbar","tool":"set_wait",
        "arguments":{"on":"time","in_minutes":20,"note":"Send the draft."}});
    let (_lever, mut person) = start(&dir.0, json!([{"contains":"start","steps":[saved,wakeup(next)]}]));
    let thread = ask(&mut person, &dir.0, None, "start");
    let before = waits(&mut person, &thread);
    assert_eq!(before.len(), 2, "{before:?}");
    assert!(before.iter().any(|w| w["next"] == next && w["repeat"] == false));
    assert_eq!(call(&mut person, json!({"op":"stop","thread":thread}))["reply"], "ok");
    let remaining = waits(&mut person, &thread);
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0]["note"], "Send the draft.");
    assert_eq!(remaining[0]["held"], "stop");
}

#[test]
fn a_wait_of_a_later_turn_survives_an_earlier_stop_but_not_stop_all_or_archive() {
    let dir = TempDir::new();
    let (_lever, mut person) = start(
        &dir.0,
        json!([
            {"contains":"first","steps":[{"step":"text","text":"Ready."}]},
            {"contains":"next","steps":[wakeup(later())]}
        ]),
    );
    let thread = ask(&mut person, &dir.0, None, "first");
    ask(&mut person, &dir.0, Some(&thread), "next");
    let jobs = waits(&mut person, &thread);
    assert_eq!(jobs.len(), 1);
    assert_eq!(
        call(&mut person, json!({"op":"stop","thread":thread,"turn":1}))["reply"],
        "ok"
    );
    assert_eq!(waits(&mut person, &thread), jobs);
    let other = ask(&mut person, &dir.0, None, "next");
    assert_eq!(waits(&mut person, &other).len(), 1);
    assert_eq!(
        call(&mut person, json!({"op":"archive","thread":other}))["reply"],
        "archived"
    );
    assert!(waits(&mut person, &other).is_empty());
    assert_eq!(waits(&mut person, &thread), jobs);
    let ended = call(&mut person, json!({"op":"stop-all"}));
    assert!(ended["stopped"].as_array().unwrap().contains(&json!(thread)), "{ended}");
    assert!(waits(&mut person, &thread).is_empty());
}

#[test]
fn only_the_current_group_of_jobs_can_be_stopped_and_only_when_its_process_is_free() {
    let dir = TempDir::new();
    let next = later();
    let saved = json!({"step":"call_mcp","id":"saved","server":"crowbar","tool":"set_wait",
        "arguments":{"on":"time","in_minutes":20,"note":"Send the draft."}});
    let none = json!({"type":"system","subtype":"background_tasks_changed","tasks":[]});
    let running =
        json!({"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"build","ambient":false}]});
    let (_lever, mut person) = start(
        &dir.0,
        json!([
            {"contains":"first","steps":[saved,cron("aabbccdd",next)]},
            {"contains":"second","steps":[wakeup(next+180),{"step":"emit","message":running}]},
            {"contains":"finished","steps":[{"step":"emit","message":none}]}
        ]),
    );
    let thread = ask(&mut person, &dir.0, None, "first");
    let group = |waits: Vec<Value>| {
        let [first, second] = waits.as_slice() else {
            panic!("{waits:?}")
        };
        if first["note"] == "Send the draft." {
            second.clone()
        } else {
            first.clone()
        }
    };
    let before = group(waits(&mut person, &thread));
    ask(&mut person, &dir.0, Some(&thread), "second");
    let jobs = group(waits(&mut person, &thread));
    assert_ne!(before["wait"], jobs["wait"]);
    let note = jobs["note"].as_str().unwrap();
    for part in [
        "Read the draft.",
        "Read the notes.",
        "Stop",
        "restart",
        "all",
        "Claude Code",
    ] {
        assert!(note.contains(part), "{note}");
    }
    let end = |job: &Value| json!({"op":"end-wait","wait":job["wait"]});
    assert_eq!(call(&mut person, end(&before))["code"], "no-wait");
    let busy = call(&mut person, end(&jobs));
    assert_eq!(busy["code"], "working", "{busy}");
    assert_eq!(busy["request"], jobs["wait"]);
    assert_eq!(group(waits(&mut person, &thread)), jobs);
    ask(&mut person, &dir.0, Some(&thread), "finished");
    assert_eq!(call(&mut person, end(&jobs))["reply"], "ok");
    let saved = waits(&mut person, &thread);
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0]["note"], "Send the draft.");
    assert!(saved[0]["held"].is_null());
}

#[test]
fn a_stopped_or_interrupted_session_cannot_restore_jobs_on_the_next_prompt() {
    for restart in [false, true] {
        let dir = TempDir::new();
        let next = later();
        let mut again = cron("abba4321", next);
        again["id"] = json!("another-call");
        let rules = json!([
            {"contains":"again","steps":[again]},
            {"contains":"follow","steps":[{"step":"text","text":"Ready."}]},
            {"contains":"schedule","steps":[cron("abba4321",next)]}
        ]);
        let (mut lever, mut person) = start(&dir.0, rules.clone());
        let thread = ask(&mut person, &dir.0, None, "schedule a draft review");
        let original = common::harness_session(&lever, &thread).unwrap();
        let jobs = waits(&mut person, &thread);
        assert_eq!(jobs.len(), 1);
        let stop = json!({"op":"end-wait","wait":jobs[0]["wait"]});
        if restart {
            lever.kill_and_wait();
            (lever, person) = start(&dir.0, rules);
        } else {
            assert_eq!(call(&mut person, stop.clone())["reply"], "ok");
        }
        assert!(waits(&mut person, &thread).is_empty());
        assert!(common::harness_session(&lever, &thread).is_none());
        ask(&mut person, &dir.0, Some(&thread), "follow the schedule");
        let replacement = common::harness_session(&lever, &thread).unwrap();
        assert_ne!(original, replacement);
        let record = resume(&mut person, &thread);
        assert_eq!(record["turns"][1]["answer"], "Ready.");
        let transcript = transcripts(&dir.0.join("account"))
            .into_iter()
            .find(|path| path.file_stem().unwrap() == replacement.as_str())
            .unwrap();
        let handoff = std::fs::read_to_string(transcript).unwrap();
        assert!(handoff.contains("schedule a draft review") && handoff.contains("follow the schedule"));
        ask(&mut person, &dir.0, Some(&thread), "schedule a draft review again");
        let replacement_jobs = waits(&mut person, &thread);
        assert_eq!(replacement_jobs.len(), 1);
        assert_ne!(jobs[0]["wait"], replacement_jobs[0]["wait"]);
        assert_eq!(call(&mut person, stop)["code"], "no-wait");
        assert_eq!(waits(&mut person, &thread), replacement_jobs);
        assert_eq!(
            call(&mut person, json!({"op":"delete","thread":thread}))["reply"],
            "deleted"
        );
        assert!(waits(&mut person, &thread).is_empty());
    }
}

#[test]
fn stop_does_not_report_success_if_the_session_cannot_be_retired() {
    let dir = TempDir::new();
    let (lever, mut person) = start(&dir.0, json!([{"contains":"start","steps":[cron("aabbccdd",later())]}]));
    let thread = ask(&mut person, &dir.0, None, "start");
    let jobs = waits(&mut person, &thread);
    assert_eq!(jobs.len(), 1);
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute_batch(
        "CREATE TRIGGER refuse_retirement BEFORE UPDATE OF harness_session_id ON threads
        WHEN NEW.harness_session_id IS NULL BEGIN SELECT RAISE(ABORT,'busy'); END;",
    )
    .unwrap();
    let end = json!({"op":"end-wait","wait":jobs[0]["wait"]});
    let failed = call(&mut person, end.clone());
    assert_eq!(failed["code"], "storage-error", "{failed}");
    assert_eq!(failed["request"], jobs[0]["wait"]);
    assert_eq!(waits(&mut person, &thread), jobs);
    db.execute_batch("DROP TRIGGER refuse_retirement").unwrap();
    assert_eq!(call(&mut person, end)["reply"], "ok");
    assert!(common::harness_session(&lever, &thread).is_none());
}

#[test]
fn a_pending_creation_is_not_a_job_and_does_not_bypass_permission_or_outlive_a_stop() {
    for stop in [false, true] {
        let dir = TempDir::new();
        let mut pending = cron("cdcdcdcd", later());
        pending["ask"] = json!(true);
        let (lever, mut person) = start(&dir.0, json!([{"contains":"prompt","steps":[pending]}]));
        let (thread, turn) = send_to(&mut person, None, Some("claude-code"), "prompt", &dir.0);
        let request = read_until(&mut person, |f| f["event"] == "request" && f["state"] == "waiting");
        let original = common::harness_session(&lever, &thread).unwrap();
        assert!(waits(&mut person, &thread).is_empty());
        if stop {
            assert_eq!(call(&mut person, json!({"op":"stop","thread":thread}))["reply"], "ok");
            assert!(common::harness_session(&lever, &thread).is_none());
        } else {
            let denied = call(
                &mut person,
                json!({"op":"answer","thread":thread,"request":request["request"],"answer":"no"}),
            );
            assert_eq!(denied["reply"], "ok");
            turn_events(&mut person, &thread, turn);
            assert_eq!(common::harness_session(&lever, &thread), Some(original));
        }
        assert!(waits(&mut person, &thread).is_empty());
    }
}

#[test]
fn a_native_cancellation_leaves_the_same_session_available_after_idle() {
    let dir = TempDir::new();
    let next = later();
    let (lever, mut person) = start(
        &dir.0,
        json!([
            {"contains":"create","steps":[cron("abcd1234",next),wakeup(next)]},
            {"contains":"cancel","steps":[
                {"step":"tool_call","id":"delete","tool":"CronDelete","ask":false,
                    "input":{"id":"abcd1234"},"tool_use_result":{"id":"abcd1234"}},
                {"step":"tool_call","id":"unwake","tool":"ScheduleWakeup","ask":false,
                    "input":{"stop":true},"tool_use_result":{"stopped":true,"cancelledWakeups":1}}
            ]},
            {"contains":"later","steps":[{"step":"text","text":"Ready."}]}
        ]),
    );
    let thread = ask(&mut person, &dir.0, None, "create");
    let original = common::harness_session(&lever, &thread).unwrap();
    assert_eq!(waits(&mut person, &thread)[0]["what"], "2 Claude Code jobs");
    ask(&mut person, &dir.0, Some(&thread), "cancel");
    assert!(waits(&mut person, &thread).is_empty());
    common::wait_until("the free process to end", || {
        lever.log_text().contains(&format!("for {thread} after idle timeout"))
    });
    ask(&mut person, &dir.0, Some(&thread), "later");
    assert_eq!(common::harness_session(&lever, &thread), Some(original));
    assert!(waits(&mut person, &thread).is_empty());
}

#[test]
fn a_failure_to_mark_a_session_stops_the_attempt_and_never_lists_a_wait() {
    let dir = TempDir::new();
    let (lever, mut person) = start(
        &dir.0,
        json!([{"contains":"create","steps":[cron("aabbccdd",later())]}]),
    );
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute_batch(
        "CREATE TRIGGER refuse_marker BEFORE INSERT ON ignored_sessions
        WHEN NEW.reason = 'scheduled' BEGIN SELECT RAISE(ABORT,'busy'); END;",
    )
    .unwrap();
    let (thread, turn) = send_to(&mut person, None, Some("claude-code"), "create", &dir.0);
    let events = turn_events(&mut person, &thread, turn);
    assert_ne!(events.last().unwrap()["event"], "done");
    assert!(waits(&mut person, &thread).is_empty());
    assert!(lever.log_text().contains("could not save which session scheduled work"));
}

#[test]
fn deleting_the_thread_ends_its_job_for_every_wait_watcher() {
    let dir = TempDir::new();
    let (lever, mut person) = start(
        &dir.0,
        json!([{"contains":"create","steps":[cron("aabbccdd",later())]}]),
    );
    let thread = ask(&mut person, &dir.0, None, "create");
    let mut watcher = handshake(&lever.surface);
    let watching = call(&mut watcher, json!({"op":"waits","watch":true}));
    let job = watching["waits"][0].clone();
    assert_eq!(job["thread"], thread);
    assert_eq!(
        call(&mut person, json!({"op":"delete","thread":thread}))["reply"],
        "deleted"
    );
    assert!(waits(&mut person, &thread).is_empty());
    watcher
        .set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .unwrap();
    let ended = read_until(&mut watcher, |event| {
        event["event"] == "wait" && event["state"] == "ended"
    });
    assert_eq!(ended["wait"], job);
}

#[test]
fn a_failed_launch_after_stop_cannot_bring_back_the_old_group() {
    let dir = TempDir::new();
    let (lever, mut person) = start(&dir.0, json!([{"contains":"start","steps":[cron("aabbccdd",later())]}]));
    let thread = ask(&mut person, &dir.0, None, "start");
    let before = waits(&mut person, &thread);
    let end = json!({"op":"end-wait","wait":before[0]["wait"]});
    assert_eq!(call(&mut person, end.clone())["reply"], "ok");
    common::write_script(
        &dir.0.join("fixture"),
        &json!({"version":"2.1.354","startup_result":{
        "type":"result","subtype":"error_during_execution","is_error":true,"num_turns":0,
        "session_id":"internal-session","startup_failure_reason":"config_file_invalid",
        "errors":["Fix the file"]}}),
    );
    let (_, turn) = send_to(&mut person, Some(&thread), None, "try again", &dir.0);
    let events = turn_events(&mut person, &thread, turn);
    assert_ne!(events.last().unwrap()["event"], "done", "{events:?}");
    assert!(common::harness_session(&lever, &thread).is_none());
    assert!(waits(&mut person, &thread).is_empty());
    assert_eq!(call(&mut person, end)["code"], "no-wait");
}

fn check_private_label(dir: &Path, peer: &mut UnixStream, watcher: &mut UnixStream, thread: &str, value: &str) {
    let listed = waits(peer, thread);
    assert_eq!(listed.len(), 1);
    let event = read_until(watcher, |event| event["event"] == "wait" && event["state"] == "waiting");
    ask(peer, dir, Some(thread), "List the jobs.");
    let records = live_log_entries(&dir.join("fixture/log"));
    let text = records.iter().find(|entry| entry["event"] == "waits").unwrap()["text"]
        .as_str()
        .unwrap();
    let result: Value = serde_json::from_str(text).unwrap();
    let row = &result["waits"][0];
    for notice in [&listed[0], &event["wait"], row] {
        let note = notice["note"].as_str().unwrap();
        assert!(!notice.to_string().contains(value));
        assert!(notice["jobs"][0]["label"].as_str().unwrap().contains("[private]"));
        assert!(note.contains("[private]"));
        assert!(note.contains("restart") && note.contains("Next"));
        assert_eq!(notice["wait"], listed[0]["wait"]);
    }
}

fn private_label_rules(prompt: &str, secret: bool) -> Value {
    let mut job = cron("1234cdef", later());
    job["input"]["prompt"] = json!(prompt);
    let mut steps = vec![];
    if secret {
        steps.push(
            json!({"step":"call_mcp","id":"login","server":"crowbar","tool":"request_secret",
            "arguments":{"label":"Service code","reason":"Check the service"}}),
        );
    }
    steps.push(job);
    json!([
        {"contains":"Schedule a check.","steps":steps},
        {"contains":"List the jobs.","steps":[{"step":"call_mcp","id":"listed","server":"crowbar","tool":"list_waits","arguments":{}}]}
    ])
}

fn watching_waits(lever: &RunningLever) -> UnixStream {
    let mut watcher = handshake(&lever.surface);
    assert_eq!(
        call(&mut watcher, json!({"op":"waits","watch":true}))["waits"],
        json!([])
    );
    watcher
}

#[test]
fn a_wait_hides_an_active_credential_before_shortening_or_reformatting_the_prompt() {
    use std::os::unix::fs::DirBuilderExt;
    let unique = TempDir::new();
    let path = Path::new("/dev/shm").join(unique.0.file_name().unwrap());
    std::fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
    let dir = TempDir(path);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(dir.0.join("lever-runtime"))
        .unwrap();
    let sample = "example-pairing-code";
    let (lever, mut peer) = start(
        &dir.0,
        private_label_rules(&format!("{} {sample}", "a".repeat(230)), true),
    );
    let mut watcher = watching_waits(&lever);
    let (thread, turn) = send_to(&mut peer, None, Some("claude-code"), "Schedule a check.", &dir.0);
    let waiting = read_until(&mut peer, |v| {
        matches!(v["event"].as_str(), Some("request" | "done" | "failed"))
    });
    assert_eq!(waiting["kind"], "request_secret");
    let mut person = handshake(&lever.person);
    let answer = call(
        &mut person,
        json!({"op":"answer-secret","thread":thread,
        "request":waiting["request"],"values":{"secret":sample}}),
    );
    assert_eq!(answer["reply"], "ok");
    turn_events(&mut peer, &thread, turn);
    check_private_label(&dir.0, &mut peer, &mut watcher, &thread, "example-p");
}

fn check_hidden_prompt(value: &str, prompt: &str) {
    let dir = TempDir::new();
    let (lever, mut peer) = start(&dir.0, private_label_rules(prompt, false));
    let mut watcher = watching_waits(&lever);
    let id = ask(&mut peer, &dir.0, None, "Schedule a check.");
    check_private_label(&dir.0, &mut peer, &mut watcher, &id, value);
}

#[test]
fn a_wait_hides_control_text() {
    check_hidden_prompt("hidden", "Check \u{202e}hidden text.");
}

#[test]
fn a_wait_hides_embedded_image_data() {
    check_hidden_prompt(
        "iVBORw0",
        &format!("Check data:image/png;base64,iVBORw0KGgo{}", "A".repeat(64)),
    );
}

#[test]
fn a_wait_hides_an_unfenced_clipboard_excerpt() {
    check_shared_excerpt("private clipboard sample");
}

#[test]
fn a_wait_hides_an_unfenced_selection_excerpt() {
    check_shared_excerpt("private selection sample");
}

fn check_shared_excerpt(value: &str) {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    fulcrum.state.lock().unwrap().clipboard_and_selection = Some((
        "Review private clipboard sample first.".into(),
        "Review private selection sample second.".into(),
    ));
    let fixture = dir.0.join("fixture");
    std::fs::create_dir(&fixture).unwrap();
    let (lever, mut peer) = configured_parent_in(
        &dir.0,
        json!({"version":"2.1.354","rules":private_label_rules(&format!("Check {value} tomorrow."),false)}),
        &fixture,
        &["--fulcrum-wayland-socket".into(), fulcrum.socket.display().to_string()],
        &[],
    );
    let mut watcher = watching_waits(&lever);
    let mut surface = handshake(&lever.surface);
    let sent = call(
        &mut surface,
        json!({"op":"send","text":"Schedule a check.","cwd":dir.0,"mode":"full-access","instance":"claude-code",
            "shares":[{"kind":"clipboard","scope":"once","share_thread":"pending:scheduler"}]}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let id = sent["thread"].as_str().unwrap();
    turn_events(&mut surface, id, 1);
    assert!(fulcrum.state.lock().unwrap().clipboard_and_selection.is_none());
    let recorded = resume(&mut peer, id);
    assert_eq!(recorded["turns"][0]["shares"].as_array().map(Vec::len), Some(2));
    check_private_label(&dir.0, &mut peer, &mut watcher, id, value);
}
