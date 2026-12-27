use super::*;
use crate::common::harness_session;

#[test]
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code"]
fn real_claude_subagent_cannot_schedule_a_job() {
    let dir = TempDir::new();
    let calls = json!([{"name":"Agent","arguments":{
            "subagent_type":"general-purpose","description":"Inspect the schedule","prompt":"Can the assistant schedule a review?"
    }}]);
    let (_model, instance) = real_claude(&dir.0, &calls);
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut peer = handshake(&lever.person);
    let model = ready(&mut peer, &dir.0);
    let sent = call(
        &mut peer,
        json!({"op":"send","cwd":dir.0,"instance":"real","model":model,
        "mode":"full-access","text":"Make the calls"}),
    );
    let thread = sent["thread"].as_str().unwrap();
    let answer = text_of(&turn_events(&mut peer, thread, 1));
    assert!(answer.contains("agentId"), "expected a background helper");
    let child = super::super::real_client::schedule_results(&dir.0);
    assert_eq!(child.len(), 3);
    for (result, name) in child[1..].iter().zip(["CronCreate", "ScheduleWakeup"]) {
        assert!(
            result.contains("No such tool") && result.contains(name) || result.contains("Only the main session"),
            "{name} {result}"
        );
    }
    assert_eq!(
        call(&mut peer, json!({"op":"waits","thread":thread}))["waits"],
        json!([])
    );
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code"]
fn real_claude_keeps_jobs_requested_in_parallel() {
    let dir = TempDir::new();
    let calls = json!([
        {"name":"ToolSearch","arguments":{"query":"select:CronCreate,ScheduleWakeup","max_results":2}},
        {"name":"CronCreate","arguments":{"cron":"12 8 * * *","prompt":"Review the book.","recurring":true},
          "parallel":{"name":"ScheduleWakeup","arguments":{"delaySeconds":900,"reason":"Read again.","prompt":"Read the draft."}}}
    ]);
    let (_model, instance) = real_claude(&dir.0, &calls);
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut peer = handshake(&lever.person);
    let model = ready(&mut peer, &dir.0);
    let sent = call(
        &mut peer,
        json!({"op":"send","cwd":dir.0,"instance":"real","model":model,"mode":"full-access","text":"Make the calls"}),
    );
    let thread = sent["thread"].as_str().unwrap();
    let answer = text_of(&turn_events(&mut peer, thread, 1));
    let waits = call(&mut peer, json!({"op":"waits","thread":thread}));
    let jobs = &waits["waits"][0]["jobs"];
    assert_eq!(jobs.as_array().map(Vec::len), Some(2), "{answer} {waits}");
    for prompt in ["Review the book.", "Read the draft."] {
        assert!(jobs.to_string().contains(prompt), "{jobs}");
    }
}

fn every_five_minutes(now: u64, offset: u64) -> String {
    let start = (now / 60 + offset) % 5;
    let minutes = (start..60)
        .step_by(5)
        .map(|m| m.to_string())
        .collect::<Vec<_>>()
        .join(",");
    format!("{minutes} * * * *")
}

fn after_idle(recurring: bool) {
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    let dir = TempDir::new();
    let note = if recurring {
        "Read the next draft."
    } else {
        "Check who can review the draft."
    };
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let calls = if recurring {
        json!([
            {"name":"ToolSearch","arguments":{"query":"select:CronCreate,CronList","max_results":2}},
            {"name":"CronCreate","arguments":{"cron":every_five_minutes(now, 4),"prompt":note,"recurring":true}},
            {"name":"CronList","arguments":{}}
        ])
    } else {
        json!([{"name":"ScheduleWakeup","arguments":{"delaySeconds":137,"reason":"Read the draft once it is ready.","prompt":note}}])
    };
    let (_model, instance) = real_claude(&dir.0, &calls);
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut peer = handshake(&lever.person);
    let model = ready(&mut peer, &dir.0);
    let other = call(
        &mut peer,
        json!({"op":"send","cwd":dir.0,"instance":"real","model":model,"text":"Check only the first draft."}),
    );
    let sibling = other["thread"].as_str().unwrap();
    assert_eq!(text_of(&turn_events(&mut peer, sibling, 1)), "ready");
    let text = if recurring {
        "/loop 5m Make the calls"
    } else {
        "Make the calls"
    };
    let sent = call(
        &mut peer,
        json!({"op":"send","cwd":dir.0,"instance":"real","model":model,"mode":"full-access","text":text}),
    );
    let thread = sent["thread"].as_str().unwrap();
    let events = turn_events(&mut peer, thread, 1);
    let result = text_of(&events);
    assert!(
        result.contains(if recurring {
            "Scheduled recurring job"
        } else {
            "Next wakeup scheduled"
        }),
        "{result}"
    );
    if recurring {
        let calls: Vec<String> = serde_json::from_str(&result).unwrap();
        assert!(
            calls[2].contains(note) && calls[2].contains("session-only"),
            "{}",
            calls[2]
        );
    }
    let started = Instant::now();
    let listed = call(&mut peer, json!({"op":"waits","thread":thread}))["waits"].clone();
    drop(peer);
    std::thread::sleep(Duration::from_secs(125));
    let mut peer = handshake(&lever.person);
    let running = call(&mut peer, json!({"op":"status"}))["harness_started"].clone();
    let pending = call(&mut peer, json!({"op":"waits","thread":thread}))["waits"].clone();
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed, pending);
    let scheduled = listed[0]["next"].as_u64().unwrap();
    assert!(scheduled > now + 125 && scheduled <= now + 500);
    let mut watcher = watching(&lever, thread);
    watcher
        .set_read_timeout(Some(Duration::from_secs(scheduled - now + 50)))
        .unwrap();
    let opening = read_until(&mut watcher, |event| event["event"] == "message" && event["turn"] == 2);
    assert_eq!(opening["thread"], thread);
    assert_eq!(opening["origin"], "harness");
    assert_eq!(opening["text"], "Claude Code started a scheduled turn");
    let answer = text_of(&turn_events(&mut watcher, thread, 2));
    if recurring {
        assert_eq!(answer, "The next draft is ready.");
    } else {
        for phrase in ["background work", "Scheduled jobs", "ask the person"] {
            assert!(answer.contains(phrase), "{answer}");
        }
    }
    let later = resume(&mut peer, thread)["turns"][1].clone();
    let second = resume(&mut peer, sibling)["turns"].as_array().unwrap().len();
    let active = call(&mut peer, json!({"op":"waits","thread":thread}))["waits"].clone();
    let stopped = lever
        .log_text()
        .lines()
        .filter(|line| line.contains("idle") && line.contains(thread))
        .count();
    assert_eq!(later["state"], "done", "{later}");
    assert!(started.elapsed() > Duration::from_secs(120));
    assert_eq!(later["origin"], "harness");
    assert_eq!(later["message"], "Claude Code started a scheduled turn", "{later}");
    assert_eq!(later["answer"], answer, "{later}");
    assert_eq!(second, 1);
    assert_eq!(running, true);
    assert_eq!(stopped, 0);
    assert!(lever.log_text().contains(&format!("for {sibling} after idle timeout")));
    assert_eq!(active.as_array().unwrap().len(), usize::from(recurring));
    if recurring {
        assert_eq!(active[0]["turns"], 1);
        assert!(
            active[0]["next"].as_u64().is_some_and(|next| next > scheduled),
            "{active}"
        );
        assert_eq!(active[0]["wait"], listed[0]["wait"]);
    }
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":thread}))["reply"], "ok");
    assert_eq!(
        call(&mut peer, json!({"op":"waits","thread":thread}))["waits"],
        json!([])
    );
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE and waits past Lever’s idle stop"]
fn real_claude_loop_past_idle() {
    after_idle(true);
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE and waits past Lever’s idle stop"]
fn real_claude_wakeup_past_idle() {
    after_idle(false);
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE and waits for a scheduled turn"]
fn real_claude_resumes_the_session_after_its_last_one_shot_fires() {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    let dir = TempDir::new();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let calls = json!([
        {"name":"ToolSearch","arguments":{"query":"select:CronCreate"}},
        {"name":"CronCreate","arguments":{"cron":every_five_minutes(now, 2),"prompt":"Read the next draft.","recurring":false}}
    ]);
    let (_model, instance) = real_claude(&dir.0, &calls);
    let mut lever = start_with_instances(&dir.0, vec![instance.clone()]);
    let mut peer = handshake(&lever.person);
    let model = ready(&mut peer, &dir.0);
    let sent = call(
        &mut peer,
        json!({"op":"send","cwd":dir.0,"instance":"real","model":model,"mode":"full-access","text":"Make the calls"}),
    );
    let thread = sent["thread"].as_str().unwrap();
    turn_events(&mut peer, thread, 1);
    let listed = call(&mut peer, json!({"op":"waits","thread":thread}))["waits"].clone();
    assert_eq!(listed[0]["repeat"], false, "{listed}");
    let next = listed[0]["next"].as_u64().unwrap();
    assert!(next > now && next < now + 480);
    std::thread::sleep(Duration::from_secs(next - now));
    wait_within(Duration::from_secs(45), "the one-shot turn to end", || {
        resume(&mut peer, thread)["turns"][1]["ended"].is_number()
    });
    let delivered = resume(&mut peer, thread)["turns"][1].clone();
    assert_eq!(delivered["message"], "Claude Code started a scheduled turn");
    assert_eq!(delivered["answer"], "The next draft is ready.");
    assert_eq!(
        call(&mut peer, json!({"op":"waits","thread":thread}))["waits"],
        json!([])
    );
    resume_without_jobs(&mut lever, &dir.0, instance, thread, 3);
}

fn resume_without_jobs(lever: &mut RunningLever, dir: &Path, instance: Value, thread: &str, turn: usize) {
    let session = harness_session(lever, thread).unwrap();
    lever.signal(libc::SIGTERM);
    assert!(lever.wait().success());
    let lever = start_with_instances(dir, vec![instance]);
    let mut peer = handshake(&lever.person);
    ready(&mut peer, dir);
    let sent = call(
        &mut peer,
        json!({"op":"send","thread":thread,"text":"Check for scheduled jobs."}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(sent["turn"], turn);
    wait_within(PATIENCE, "a fresh CronList after the last job ended", || {
        resume(&mut peer, thread)["turns"][turn - 1]["ended"].is_number()
    });
    let history = resume(&mut peer, thread);
    assert_eq!(history["turns"][turn - 1]["message"], "Check for scheduled jobs.");
    assert_eq!(history["turns"][turn - 1]["answer"], "No scheduled jobs.");
    assert_eq!(harness_session(&lever, thread).as_deref(), Some(session.as_str()));
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code"]
fn real_claude_stops_the_session_jobs_and_keeps_the_saved_wait() {
    for end in [EndJobs::Group, EndJobs::Thread, EndJobs::Restart, EndJobs::Crash] {
        end_jobs(end);
    }
}

enum EndJobs {
    Group,
    Thread,
    Restart,
    Crash,
}

fn end_jobs(end: EndJobs) {
    let dir = TempDir::new();
    let mut calls = json!([
        {"name":"ToolSearch","arguments":{"query":"select:CronCreate,mcp__crowbar__set_wait"}},
        {"name":"CronCreate","arguments":{"cron":"0 7 * * *","prompt":"Read the draft.","recurring":true}},
        {"name":"mcp__crowbar__set_wait","arguments":{"on":"time","in_minutes":20,"note":"Send the draft."}},
        {"name":"ScheduleWakeup","arguments":{"delaySeconds":600,"reason":"Review notes.","prompt":"Read the notes."}}
    ]);
    if matches!(end, EndJobs::Group) {
        calls.as_array_mut().unwrap().push(json!({"name":"Bash","arguments":{
            "command":"touch running; while test ! -f release; do sleep 0.1; done; touch finished",
            "run_in_background":true, "timeout":30000
        }}));
    }
    let (_model, instance) = real_claude(&dir.0, &calls);
    let mut lever = start_with_instances(&dir.0, vec![instance.clone()]);
    let mut peer = handshake(&lever.person);
    let model = ready(&mut peer, &dir.0);
    let sent = call(
        &mut peer,
        json!({"op":"send","cwd":dir.0,"instance":"real","model":model,"mode":"full-access","text":"Make the calls"}),
    );
    let thread = sent["thread"].as_str().unwrap();
    let result = text_of(&turn_events(&mut peer, thread, 1));
    assert!(
        result.contains("Scheduled recurring job") && result.contains("Next wakeup scheduled"),
        "{result}"
    );
    let waits = |peer: &mut UnixStream| call(peer, json!({"op":"waits","thread":thread}))["waits"].clone();
    let before = waits(&mut peer);
    let jobs = before
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["on"] == "session")
        .unwrap();
    let id = jobs["wait"].as_str().unwrap();
    let terminal = super::super::promotion::terminal(&dir.0, &lever);
    let (ok, rows) = terminal(&["waits"], "");
    assert!(ok, "{rows}");
    for detail in [
        id,
        thread,
        "Stop or restart ends all Claude Code jobs in this thread.",
        "Read the draft.",
        "Read the notes.",
        "Send the draft.",
        "Next ",
        "Ends ",
    ] {
        assert!(rows.contains(detail), "{detail} missing from {rows}");
    }
    match end {
        EndJobs::Group => {
            crate::common::wait_until("the background command to start", || dir.0.join("running").exists());
            let (ok, busy) = terminal(&["end-wait", id], "");
            assert!(
                !ok && busy.contains("Wait for it to finish or stop the whole thread"),
                "{busy}"
            );
            assert_eq!(waits(&mut peer), before);
            fs::write(dir.0.join("release"), "").unwrap();
            crate::common::wait_until("the background command to finish", || dir.0.join("finished").exists());
            crate::common::wait_until("Claude Code to report the command", || {
                let record = resume(&mut peer, thread);
                record["turns"][1]["ended"].is_number()
            });
            let (ok, stopped) = terminal(&["end-wait", id], "");
            assert!(ok, "{stopped}");
            let log = lever.log_text();
            let pid = log
                .lines()
                .find(|line| line.contains(thread) && line.contains("to end its scheduled jobs"))
                .and_then(|line| line.split_once("(process ")?.1.split_once(')')?.0.parse().ok())
                .unwrap();
            crate::common::wait_until("the scheduling process to end", || !crate::common::alive(pid));
        }
        EndJobs::Thread => {
            assert_eq!(call(&mut peer, json!({"op":"stop","thread":thread}))["reply"], "ok");
        }
        EndJobs::Restart | EndJobs::Crash => {
            if matches!(end, EndJobs::Restart) {
                lever.signal(libc::SIGTERM);
                lever.wait();
            } else {
                lever.kill_and_wait();
            }
            lever = start_with_instances(&dir.0, vec![instance.clone()]);
            peer = handshake(&lever.person);
            ready(&mut peer, &dir.0);
        }
    }
    let saved = waits(&mut peer);
    assert_eq!(saved.as_array().unwrap().len(), 1, "{saved}");
    assert_eq!(saved[0]["note"], "Send the draft.");
    assert_eq!(saved[0]["held"] == "stop", matches!(end, EndJobs::Thread));
    let next = call(
        &mut peer,
        json!({"op":"send","thread":thread,"text":"Check for scheduled jobs."}),
    );
    assert_eq!(next["reply"], "sent", "{next}");
    assert_eq!(
        text_of(&turn_events(&mut peer, thread, next["turn"].as_u64().unwrap())),
        "No scheduled jobs."
    );
    let active = waits(&mut peer);
    assert_eq!(active[0]["wait"], saved[0]["wait"]);
    assert!(active[0]["held"].is_null());
    lever.kill_and_wait();
    let lever = start_with_instances(&dir.0, vec![instance]);
    let mut peer = handshake(&lever.person);
    assert_eq!(waits(&mut peer), active);
    assert_eq!(call(&mut peer, json!({"op":"end-wait","wait":id}))["code"], "no-wait");
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code"]
fn real_claude_directs_durable_cron_requests_to_the_threads_saved_waits() {
    for existing in [false, true] {
        let dir = TempDir::new();
        let file = dir.0.join(".claude/scheduled_tasks.json");
        let independent = json!({"tasks":[{"id":"abcd1234","cron":"0 8 * * *","prompt":"Read the independent draft.",
            "createdAt":jiff::Timestamp::now().as_millisecond(),"recurring":true,"maxAgeMs":2592000000_u64}]})
        .to_string();
        if existing {
            fs::create_dir(file.parent().unwrap()).unwrap();
            fs::write(&file, &independent).unwrap();
        }
        let calls = json!([
            {"name":"ToolSearch","arguments":{"query":"select:CronCreate,CronList"}},
            {"name":"CronCreate","arguments":{"cron":"0 7 * * *","prompt":"Read the shared draft.","recurring":true,"durable":true}},
            {"name":"CronList","arguments":{}}
        ]);
        let (_model, instance) = real_claude(&dir.0, &calls);
        let lever = start_with_instances(&dir.0, vec![instance]);
        let mut peer = handshake(&lever.person);
        let model = ready(&mut peer, &dir.0);
        let send = |peer: &mut UnixStream, text: &str| {
            let sent = call(
                peer,
                json!({"op":"send","instance":"real","model":model,"mode":"full-access","cwd":dir.0,"text":text}),
            );
            let thread = sent["thread"].as_str().unwrap();
            let answer = text_of(&turn_events(peer, thread, 1));
            assert_eq!(call(peer, json!({"op":"waits","thread":thread}))["waits"], json!([]));
            answer
        };
        let created = send(&mut peer, "Make the calls");
        let report = send(&mut peer, "Check for scheduled jobs.");
        assert!(created.contains("set_wait") && created.contains("restart"), "{created}");
        assert!(!report.contains("Read the shared draft."));
        if existing {
            assert!(report.contains("Read the independent draft."), "{report}");
            assert_eq!(fs::read_to_string(file).unwrap(), independent);
        } else {
            assert!(!file.exists());
            assert_eq!(report, "No scheduled jobs.");
        }
    }
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code"]
fn real_claude_lists_and_deletes_the_direct_wakeup() {
    delete_job(
        json!({"name":"ScheduleWakeup","arguments":{"delaySeconds":400,"reason":"Check the draft.","prompt":"Check the last draft."}}),
        "Next wakeup scheduled",
    );
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code"]
fn real_claude_lists_and_deletes_the_last_cron_job() {
    delete_job(
        json!({"name":"CronCreate","arguments":{"cron":"0 7 * * *","prompt":"Check the last draft.","recurring":true}}),
        "Scheduled recurring job",
    );
}

fn delete_job(job: Value, confirmed: &str) {
    let dir = TempDir::new();
    let calls = json!([
        {"name":"ToolSearch","arguments":{"query":"select:CronCreate,CronList,CronDelete"}},
        job,
        {"name":"CronList","arguments":{}},
        {"name":"CronDelete","arguments":{"id":"$listed"}},
        {"name":"CronList","arguments":{}}
    ]);
    let (_model, instance) = real_claude(&dir.0, &calls);
    let mut lever = start_with_instances(&dir.0, vec![instance.clone()]);
    let mut peer = handshake(&lever.person);
    let model = ready(&mut peer, &dir.0);
    let sent = call(
        &mut peer,
        json!({"op":"send","cwd":dir.0,"instance":"real","model":model,"mode":"full-access","text":"Make the calls"}),
    );
    let thread = sent["thread"].as_str().unwrap();
    let events = turn_events(&mut peer, thread, 1);
    let answer: Vec<String> = serde_json::from_str(&text_of(&events)).unwrap();
    assert!(answer[1].contains(confirmed), "{}", answer[1]);
    assert!(answer[2].contains("Check the last draft."), "{}", answer[2]);
    assert_eq!(answer[4], "No scheduled jobs.", "{}", answer[3]);
    assert_eq!(
        call(&mut peer, json!({"op":"waits","thread":thread}))["waits"],
        json!([])
    );
    resume_without_jobs(&mut lever, &dir.0, instance, thread, 2);
}
