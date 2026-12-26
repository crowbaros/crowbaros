//! Waits that outlast their turn, schedules, and a Stop that holds every
//! wait, against `crowbar-stub-harness` (#592).

use crate::common;

use common::fake_fulcrum::*;
use common::*;
use serde_json::{Value, json};
use std::io::ErrorKind;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const CAME: &str = "A wait you set came";

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
}

/// Lever with the stub harness, and with no control groups, so each
/// thread's processes are known by their process group.
fn start_lever(dir: &Path, script: &Path, fulcrum: Option<&Path>) -> RunningLever {
    let mut stub = Stub::opencode(script).lever_args(&["--cgroup-dir", dir.join("no-cgroups").to_str().unwrap()]);
    if let Some(sock) = fulcrum {
        stub = stub.lever_args(&["--fulcrum-wayland-socket", sock.to_str().unwrap()]);
    }
    stub.start(dir, my_uid())
}

/// Sends a message in a mode, and returns the thread and the turn.
fn send_in(peer: &mut UnixStream, thread: Option<&str>, text: &str, mode: &str) -> (String, u64) {
    write_frame(
        peer,
        &json!({ "op": "send", "thread": thread, "text": text, "cwd": "/tmp", "mode": mode }),
    )
    .unwrap();
    let sent = read_until(peer, |frame| frame.get("reply").is_some());
    assert_eq!(sent["reply"], "sent", "{sent}");
    (
        sent["thread"].as_str().unwrap().to_string(),
        sent["turn"].as_u64().unwrap(),
    )
}

/// A peer told of every change to the waits, and the waits there are now.
fn watch_waits(path: &Path) -> (UnixStream, Vec<Value>) {
    let mut peer = handshake(path);
    write_frame(&mut peer, &json!({ "op": "waits", "watch": true })).unwrap();
    let reply = read_until(&mut peer, |frame| frame.get("reply").is_some());
    assert_eq!(reply["reply"], "waits", "{reply}");
    let waits = reply["waits"].as_array().unwrap().clone();
    (peer, waits)
}

fn list_waits(path: &Path) -> Vec<Value> {
    let mut peer = handshake(path);
    write_frame(&mut peer, &json!({ "op": "waits" })).unwrap();
    let reply = read_until(&mut peer, |frame| frame.get("reply").is_some());
    assert_eq!(reply["reply"], "waits", "{reply}");
    reply["waits"].as_array().unwrap().clone()
}

/// The next `wait` event in `state`.
fn next_wait_event(peer: &mut UnixStream, state: &str) -> Value {
    peer.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    read_until(peer, |frame| frame["event"] == "wait" && frame["state"] == state)
}

/// The next turn of `thread` that a wait started: its `message` event.
fn next_wait_turn(peer: &mut UnixStream, thread: &str) -> Value {
    peer.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    read_until(peer, |frame| {
        frame["event"] == "message" && frame["thread"] == thread && frame["origin"] == "wait"
    })
}

/// Reads what comes for `for_ms`, and says whether a turn began on `thread`.
fn a_turn_begins_within(peer: &mut UnixStream, thread: &str, for_ms: u64) -> Option<Value> {
    let deadline = std::time::Instant::now() + Duration::from_millis(for_ms);
    let began = loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            break None;
        }
        peer.set_read_timeout(Some(left.max(Duration::from_millis(1)))).unwrap();
        match read_frame(peer) {
            Ok(frame) if frame["event"] == "message" && frame["thread"] == thread => break Some(frame),
            Ok(_) => {}
            Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => break None,
            Err(err) => panic!("reading Lever: {err}"),
        }
    };
    peer.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    began
}

/// The JSON a tool call's result was said in, after `prefix`.
fn tool_result(events: &[Value], prefix: &str) -> Value {
    let text = text_of(events);
    let at = text.find(prefix).unwrap_or_else(|| panic!("no {prefix} in {text}"));
    let rest = &text[at + prefix.len()..];
    let end = rest.find("\n|").unwrap_or(rest.len());
    serde_json::from_str(&rest[..end]).unwrap_or_else(|_| Value::String(rest[..end].to_string()))
}

fn set_wait_step(id: &str, arguments: Value, label: &str) -> Value {
    json!({
        "kind": "mcp_call",
        "id": id,
        "tool": "set_wait",
        "arguments": arguments,
        "reply": format!("{label}={{mcp_result}}\n|")
    })
}

fn came_turn() -> Value {
    json!({ "match": CAME, "steps": [ { "kind": "text", "text": "Seen it." } ] })
}

#[test]
fn a_wait_on_a_window_starts_the_threads_next_turn_and_tells_it_which_event() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                came_turn(),
                { "match": "set", "steps": [ set_wait_step("c1", json!({ "on": "window_opened", "app_id": "foot", "title": "build" }), "SET") ] }
            ]
        }),
    );
    let mut lever = start_lever(&dir.0, &script, Some(&fulcrum.socket));
    let (mut watcher, waits) = watch_waits(&lever.person);
    assert!(waits.is_empty());
    let mut peer = handshake(&lever.person);

    let (tid, turn1) = send_in(&mut peer, None, "set", "full-access");
    let events = turn_events(&mut peer, &tid, turn1);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    let set = tool_result(&events, "SET=");
    let wait_id = set["wait"].as_str().expect("a wait ID").to_string();
    assert_eq!(set["on"], "window_opened");
    assert!(set.get("note").is_none());
    assert_eq!(set["what"], "A window opens (app foot, title with \"build\")");
    let shown = next_wait_event(&mut watcher, "waiting");
    assert_eq!(shown["wait"]["wait"], wait_id.as_str());
    assert_eq!(shown["wait"]["thread"], tid.as_str());

    fulcrum.wait_thread_told(&tid);
    fulcrum.open_window("0x2", "com.crowbaros.Editor", "notes.md", 1);
    assert!(a_turn_begins_within(&mut peer, &tid, 400).is_none());

    let pick = json!({ "instance": "other", "model": "other/m2", "effort": "high" });
    let saved = ask_lever(&mut peer, json!({ "op": "set-last-pick", "last_pick": pick }));
    assert_eq!(saved["last_pick"], pick);
    fulcrum.open_window("0x4", "foot", "cargo build", 2);
    let message = next_wait_turn(&mut peer, &tid);
    assert_eq!(message["wait"], wait_id.as_str());
    let text = message["text"].as_str().unwrap();
    assert!(
        text.starts_with("[A wait you set came: A window opens (app foot"),
        "{text}"
    );
    assert!(text.contains(r#""event":"window_opened""#), "{text}");
    assert!(
        text.contains(r#""app_id":"foot""#) && text.contains(r#""id":"0x4""#),
        "{text}"
    );
    let turn2 = message["turn"].as_u64().unwrap();
    assert_eq!(turn2, turn1 + 1);
    let events = turn_events(&mut peer, &tid, turn2);
    assert_eq!(events.last().unwrap()["event"], "done");
    assert_eq!(text_of(&events), "Seen it.");

    let ended = next_wait_event(&mut watcher, "ended");
    assert_eq!(ended["why"], "came");
    assert!(list_waits(&lever.person).is_empty());
    let record = resume(&mut peer, &tid);
    assert!(record["turns"][0].get("origin").is_none());
    assert_eq!(record["turns"][1]["origin"], "wait", "{record}");
    assert_eq!(record["turns"][1]["message"], text);
    assert!(record["turns"][1].get("context").is_none());
    assert_eq!(ask_lever(&mut peer, json!({ "op": "status" }))["last_pick"], pick);

    lever.kill_and_wait();
}

#[test]
fn a_schedule_starts_a_turn_at_its_time_and_one_that_repeats_waits_again() {
    let dir = TempDir::new();
    let script = write_script(&dir.0, &json!({ "modes": true }));
    let mut lever = start_lever(&dir.0, &script, None);
    let mut peer = handshake(&lever.person);
    let at = now_secs() + 10;
    write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                came_turn(),
                { "match": "schedule", "steps": [
                    set_wait_step("c1", json!({ "on": "time", "in_minutes": 0.02, "note": "Read the report." }), "ONCE"),
                    set_wait_step("c2", json!({ "on": "time", "at": at, "every_minutes": 30, "note": "Review changes to the report." }), "EVERY"),
                    set_wait_step("c3", json!({ "on": "time", "every_minutes": 2, "note": "Check the build." }), "TOO_OFTEN"),
                    set_wait_step("c4", json!({ "on": "time", "in_minutes": 30 }), "MISSING")
                ] }
            ]
        }),
    );
    let (tid, turn1) = send_in(&mut peer, None, "schedule", "full-access");
    let events = turn_events(&mut peer, &tid, turn1);
    let once = tool_result(&events, "ONCE=");
    let every = tool_result(&events, "EVERY=");
    assert!(once["wait"].is_string(), "{once}");
    assert_eq!(once["note"], "Read the report.");
    assert_eq!(every["note"], "Review changes to the report.");
    let missing = tool_result(&events, "MISSING=");
    assert!(
        missing
            .as_str()
            .is_some_and(|s| s.contains("note") && s.contains("what to do")),
        "{missing}"
    );
    assert_eq!(every["repeat"], true);
    assert_eq!(every["next"], at);
    let too_often = tool_result(&events, "TOO_OFTEN=");
    assert!(
        too_often.as_str().is_some_and(|t| t.contains("every 5 minutes")),
        "a schedule comes no more often than every 5 minutes: {too_often}"
    );

    let mut came = Vec::new();
    for _ in 0..2 {
        let message = next_wait_turn(&mut peer, &tid);
        assert!(message["text"].as_str().unwrap().contains(r#""event":"time""#));
        let events = turn_events(&mut peer, &tid, message["turn"].as_u64().unwrap());
        assert_eq!(events.last().unwrap()["event"], "done");
        came.push(message);
    }
    let of = |wait: &Value| came.iter().find(|m| m["wait"] == *wait).expect("its turn").clone();
    for wait in [&once, &every] {
        let message = of(&wait["wait"]);
        assert!(
            message["text"]
                .as_str()
                .unwrap()
                .starts_with(&format!("{}\n\n[A wait you set came: ", wait["note"].as_str().unwrap()))
        );
    }
    assert!(of(&once["wait"])["text"].as_str().unwrap().contains("has ended"));
    assert!(of(&every["wait"])["text"].as_str().unwrap().contains("waits again"));

    wait_until("the schedule to have started its turn", || {
        list_waits(&lever.person)
            .iter()
            .any(|w| w["wait"] == every["wait"] && w["turns"] == 1)
    });
    let waits = list_waits(&lever.person);
    assert_eq!(waits.len(), 1, "the one for once has ended: {waits:?}");
    assert_eq!(waits[0]["next"], at + 30 * 60);
    assert_eq!(waits[0]["note"], every["note"]);
    assert_eq!(
        waits[0]["what"].as_str().unwrap().split(',').next(),
        Some("Every 30 minutes")
    );

    lever.kill_and_wait();
}

#[test]
fn in_ask_first_setting_a_wait_asks_the_person_and_listing_or_ending_one_does_not() {
    let dir = TempDir::new();
    let note = format!("Read the report.\nInclude the final paragraph. {}", "日".repeat(300));
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                came_turn(),
                { "match": "set", "steps": [
                    set_wait_step("c1", json!({ "on": "time", "in_minutes": 600, "note": note }), "SET"),
                    { "kind": "mcp_call", "id": "c2", "tool": "list_waits", "arguments": {}, "reply": "LIST={mcp_result}\n|" }
                ] },
                { "match": "end", "steps": [
                    { "kind": "mcp_call", "id": "c3", "tool": "list_waits", "arguments": {}, "reply": "LIST={mcp_result}\n|" }
                ] }
            ]
        }),
    );
    let mut lever = start_lever(&dir.0, &script, None);
    let mut peer = handshake(&lever.person);
    let (tid, turn1) = send_in(&mut peer, None, "set", "ask-first");
    let request = read_until(&mut peer, |frame| frame["event"] == "request");
    let detail: Value = serde_json::from_str(request["detail"].as_str().unwrap()).unwrap();
    assert_eq!(detail, json!({"on":"time","in_minutes":600,"note":note}));
    assert_eq!(request["title"], "crowbar_set_wait", "{request}");
    write_frame(
        &mut peer,
        &json!({ "op": "answer", "thread": tid, "request": request["request"], "answer": "once" }),
    )
    .unwrap();
    let events = turn_events(&mut peer, &tid, turn1);
    assert_eq!(events.last().unwrap()["event"], "done");
    assert!(
        !events
            .iter()
            .any(|e| e["event"] == "request" && e["title"] != "crowbar_set_wait"),
        "list_waits asks nothing: {events:?}"
    );
    let set = tool_result(&events, "SET=");
    let listed = tool_result(&events, "LIST=");
    assert_eq!(listed["waits"][0]["wait"], set["wait"]);
    assert_eq!(listed["waits"][0]["what"], set["what"]);
    assert_eq!(set["note"], note);
    assert_eq!(listed["waits"][0]["note"], note);
    assert!(set["what"].as_str().unwrap().starts_with("At "));

    let (mut watcher, waits) = watch_waits(&lever.person);
    assert_eq!(waits.len(), 1);
    assert_eq!(waits[0]["note"], note);
    write_frame(&mut watcher, &json!({ "op": "end-wait", "wait": set["wait"] })).unwrap();
    let reply = read_until(&mut watcher, |frame| frame.get("reply").is_some());
    assert_eq!(reply["reply"], "ok");
    let ended = next_wait_event(&mut watcher, "ended");
    assert_eq!(ended["why"], "ended");
    assert_eq!(ended["wait"]["note"], note);
    write_frame(&mut watcher, &json!({ "op": "end-wait", "wait": set["wait"] })).unwrap();
    let reply = read_until(&mut watcher, |frame| frame.get("reply").is_some());
    assert_eq!(reply["code"], "no-wait");
    assert!(list_waits(&lever.person).is_empty());

    lever.kill_and_wait();
}

#[test]
fn in_ask_first_the_harness_gets_the_reason_a_clock_note_was_refused() {
    let dir = TempDir::new();
    let cases = [
        (json!({"on":"time","in_minutes":30}), "Add 'note' saying what to do"),
        (
            json!({"on":"time","in_minutes":30,"note":null}),
            "Add 'note' saying what to do",
        ),
        (
            json!({"on":"time","in_minutes":30,"note":["text"]}),
            "Write 'note' as text",
        ),
        (json!({"on":"time","in_minutes":30,"note":"  "}), "visible text"),
        (json!({"on":"time","in_minutes":30,"note":"/help"}), "slash command"),
        (
            json!({"on":"time","in_minutes":30,"note":"日".repeat(367)}),
            "1024 UTF-8 bytes",
        ),
    ];
    let steps: Vec<_> = cases
        .iter()
        .enumerate()
        .map(|(i, (input, _))| set_wait_step(&format!("c{i}"), input.clone(), "RESULT"))
        .collect();
    let script = write_script(&dir.0, &json!({"modes":true,"turns":[{"match":"set","steps":steps}]}));
    let mut lever = start_lever(&dir.0, &script, None);
    let mut peer = handshake(&lever.person);
    let (tid, turn) = send_in(&mut peer, None, "set", "ask-first");
    for (input, why) in cases {
        let request = read_until(&mut peer, |frame| {
            matches!(frame["event"].as_str(), Some("request" | "done" | "stopped"))
        });
        assert_eq!(request["title"], "crowbar_set_wait", "{request}");
        assert_eq!(
            serde_json::from_str::<Value>(request["detail"].as_str().unwrap()).unwrap(),
            input
        );
        write_frame(
            &mut peer,
            &json!({ "op": "answer", "thread": tid, "request": request["request"], "answer": "once" }),
        )
        .unwrap();
        let result = read_until(&mut peer, |frame| {
            matches!(frame["event"].as_str(), Some("text" | "done" | "stopped"))
        });
        assert!(
            result["text"].as_str().is_some_and(|text| text.contains(why)),
            "{result}"
        );
    }
    assert_eq!(turn_events(&mut peer, &tid, turn).last().unwrap()["event"], "done");
    assert!(list_waits(&lever.person).is_empty());
    lever.kill_and_wait();
}

#[test]
fn waits_are_kept_through_a_restart_of_lever_and_still_come() {
    let dir = TempDir::new();
    let pid_file = dir.0.join("sleep.pid");
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                came_turn(),
                { "match": "set", "steps": [
                    { "kind": "spawn", "pid_file": pid_file.to_str().unwrap(), "detach": true },
                    { "kind": "mcp_call", "id": "c1", "tool": "set_wait", "arguments": { "on": "process_exited", "note": "Check how the build ended." },
                      "pid_from_file": pid_file.to_str().unwrap(), "reply": "PROC={mcp_result}\n|" },
                    set_wait_step("c2", json!({ "on": "time", "in_minutes": 600, "note": "Review the release plan." }), "LATER")
                ] }
            ]
        }),
    );
    let mut lever = start_lever(&dir.0, &script, None);
    let mut peer = handshake(&lever.person);
    let (tid, turn1) = send_in(&mut peer, None, "set", "full-access");
    let events = turn_events(&mut peer, &tid, turn1);
    let proc_wait = tool_result(&events, "PROC=");
    let later = tool_result(&events, "LATER=");
    assert!(proc_wait["wait"].is_string(), "{proc_wait}");
    let pid: i32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
    assert!(
        proc_wait["what"]
            .as_str()
            .unwrap()
            .starts_with(&format!("Process {pid}"))
    );

    drop(peer);
    lever.signal(libc::SIGTERM);
    lever.wait();
    let mut lever = start_lever(&dir.0, &script, None);
    let waits = list_waits(&lever.person);
    let ids: Vec<&Value> = waits.iter().map(|w| &w["wait"]).collect();
    assert_eq!(ids, vec![&proc_wait["wait"], &later["wait"]], "{waits:?}");
    assert_eq!(waits[0]["note"], "Check how the build ended.");
    assert_eq!(waits[1]["note"], "Review the release plan.");

    let mut peer = handshake(&lever.person);
    resume(&mut peer, &tid);
    unsafe { libc::kill(pid, libc::SIGTERM) };
    let message = next_wait_turn(&mut peer, &tid);
    assert_eq!(message["wait"], proc_wait["wait"]);
    let text = message["text"].as_str().unwrap();
    assert!(
        text.starts_with("Check how the build ended.\n\n[A wait you set came: "),
        "{text}"
    );
    assert!(text.contains(r#""event":"process_exited""#), "{text}");
    assert!(text.contains(&format!(r#""pid":{pid}"#)), "{text}");
    turn_events(&mut peer, &tid, message["turn"].as_u64().unwrap());
    let waits = list_waits(&lever.person);
    assert_eq!(waits.len(), 1);
    assert_eq!(waits[0]["wait"], later["wait"]);

    lever.kill_and_wait();
}

#[test]
fn a_burst_keeps_the_latest_match_until_the_minute_is_up_even_across_a_restart() {
    let note = "Report the title of the new terminal.";
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    let script = write_script(
        &dir.0,
        &json!({ "modes": true, "turns": [
            came_turn(),
            { "match": "set", "steps": [
                set_wait_step("w", json!({ "on": "window_opened", "app_id": "foot", "repeat": true, "note": note }), "WIN")
            ] }
        ] }),
    );
    let mut lever = start_lever(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer = handshake(&lever.person);
    let (tid, turn) = send_in(&mut peer, None, "set", "full-access");
    let wait = tool_result(&turn_events(&mut peer, &tid, turn), "WIN=");
    assert_eq!(wait["note"], note);
    assert!(wait["instructions"].as_str().unwrap().contains("latest match"));
    fulcrum.wait_thread_told(&tid);
    fulcrum.open_window("0x4", "foot", "first", 1);
    let message = next_wait_turn(&mut peer, &tid);
    turn_events(&mut peer, &tid, message["turn"].as_u64().unwrap());

    let db = rusqlite::Connection::open(lever.database()).unwrap();
    let (mut watcher, _) = watch_waits(&lever.person);
    fulcrum.open_window("0x5", "foot", "second", 1);
    let event = next_wait_event(&mut watcher, "waiting");
    assert_eq!(event["wait"]["came"], true);
    assert_eq!(event["wait"]["note"], note);
    let before = cpu_ticks(lever.pid());
    assert!(a_turn_begins_within(&mut peer, &tid, 500).is_none());
    assert!(cpu_ticks(lever.pid()) - before < 15);
    let waits = list_waits(&lever.person);
    assert!(waits[0]["held"].is_null(), "{waits:?}");
    assert_eq!(waits[0]["came"], true);
    fulcrum.open_window("0x6", "foot", "latest", 1);
    fulcrum.open_window("0x7", "editor", "unrelated", 1);
    wait_until("the newest match to replace the pending one", || {
        let pending: Option<String> = db.query_row("SELECT pending FROM waits", [], |row| row.get(0)).unwrap();
        pending.is_some_and(|p| p.contains("latest"))
    });
    drop(peer);
    drop(watcher);
    lever.signal(libc::SIGTERM);
    lever.wait();
    db.execute("UPDATE waits SET fired = ?1", [json!([now_secs() - 57]).to_string()])
        .unwrap();
    let mut lever = start_lever(&dir.0, &script, Some(&fulcrum.socket));
    wait_until("the saved match to start and finish its turn", || {
        db.query_row(
            "SELECT state FROM turns WHERE thread_id = ?1 AND turn_number = 3",
            [&tid],
            |row| row.get::<_, String>(0),
        )
        .is_ok_and(|state| state == "done")
    });
    let mut peer = handshake(&lever.person);
    let thread = resume(&mut peer, &tid);
    let turns = thread["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 3);
    assert_eq!(turns[2]["origin"], "wait");
    let text = turns[2]["message"].as_str().unwrap();
    assert!(text.starts_with(&format!("{note}\n\n[A wait you set came: ")));
    assert!(
        text.contains("latest") && !text.contains("second") && !text.contains("unrelated"),
        "{text}"
    );
    let starts: String = db.query_row("SELECT fired FROM waits", [], |row| row.get(0)).unwrap();
    let starts: Vec<i64> = serde_json::from_str(&starts).unwrap();
    assert_eq!(starts.len(), 2);
    assert!(starts[1] - starts[0] >= 60, "{starts:?}");
    let waits = list_waits(&lever.person);
    assert_eq!(waits[0]["turns"], 2);
    assert_ne!(waits[0]["came"], true);
    assert!(waits[0]["held"].is_null());
    lever.kill_and_wait();
}

#[test]
fn a_thread_has_at_most_eight_waits_and_a_thirteenth_turn_in_an_hour_holds_a_wait() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    let mut steps = vec![set_wait_step(
        "w0",
        json!({ "on": "window_opened", "app_id": "foot", "repeat": true }),
        "REPEAT",
    )];
    for n in 1..9 {
        steps.push(set_wait_step(
            &format!("w{n}"),
            json!({ "on": "time", "in_minutes": 600 + n, "note": "Review the release plan." }),
            &format!("T{n}"),
        ));
    }
    let script = write_script(
        &dir.0,
        &json!({ "modes": true, "turns": [ came_turn(), { "match": "set", "steps": steps } ] }),
    );
    let mut lever = start_lever(&dir.0, &script, Some(&fulcrum.socket));
    let (mut watcher, _) = watch_waits(&lever.person);
    let mut peer = handshake(&lever.person);
    let (tid, turn1) = send_in(&mut peer, None, "set", "full-access");
    let events = turn_events(&mut peer, &tid, turn1);
    assert!(tool_result(&events, "T7=")["wait"].is_string());
    let ninth = tool_result(&events, "T8=");
    assert!(
        ninth.as_str().is_some_and(|t| t.contains("8 waits")),
        "a ninth wait is refused: {ninth}"
    );
    assert_eq!(list_waits(&lever.person).len(), 8);
    let repeat = tool_result(&events, "REPEAT=");

    fulcrum.wait_thread_told(&tid);
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    let now = now_secs();
    let starts = (1..=12).rev().map(|n| now - n * 90).collect::<Vec<_>>();
    db.execute(
        "UPDATE waits SET fired = ?1, turns = 12 WHERE id = ?2",
        [json!(starts).to_string().as_str(), repeat["wait"].as_str().unwrap()],
    )
    .unwrap();
    fulcrum.open_window("0x4", "foot", "thirteenth", 1);
    let held = next_wait_event(&mut watcher, "held");
    assert_eq!(held["wait"]["wait"], repeat["wait"]);
    assert_eq!(held["wait"]["held"], "too-often");
    assert!(a_turn_begins_within(&mut peer, &tid, 500).is_none());
    let listed = list_waits(&lever.person);
    let kept = listed.iter().find(|w| w["wait"] == repeat["wait"]).unwrap();
    assert_eq!(kept["held"], "too-often");
    assert_eq!(kept["turns"], 12);
    assert_ne!(kept["came"], true);

    lever.kill_and_wait();
}

#[test]
fn after_a_stop_no_wait_starts_a_turn_until_the_persons_next_message_and_the_waits_are_kept() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                came_turn(),
                { "match": "set", "steps": [
                    set_wait_step("c1", json!({ "on": "window_opened", "app_id": "foot", "repeat": true }), "WIN"),
                    set_wait_step("c2", json!({ "on": "time", "in_minutes": 0.06, "note": "Review the release plan." }), "SOON")
                ] },
                { "match": "hello", "steps": [ { "kind": "text", "text": "Hello." } ] }
            ]
        }),
    );
    let mut lever = start_lever(&dir.0, &script, Some(&fulcrum.socket));
    let (mut watcher, _) = watch_waits(&lever.person);
    let mut peer = handshake(&lever.person);
    let (tid, turn1) = send_in(&mut peer, None, "set", "full-access");
    let events = turn_events(&mut peer, &tid, turn1);
    let win = tool_result(&events, "WIN=");
    let soon = tool_result(&events, "SOON=");
    fulcrum.wait_thread_told(&tid);

    write_frame(&mut peer, &json!({ "op": "stop", "thread": tid })).unwrap();
    assert_eq!(read_until(&mut peer, |f| f.get("reply").is_some())["reply"], "ok");
    let mut held = vec![
        next_wait_event(&mut watcher, "held"),
        next_wait_event(&mut watcher, "held"),
    ];
    held.sort_by_key(|e| e["wait"]["wait"].as_str().unwrap().to_string());
    assert!(held.iter().all(|e| e["wait"]["held"] == "stop"), "{held:?}");

    fulcrum.open_window("0x4", "foot", "while held", 1);
    assert!(
        a_turn_begins_within(&mut peer, &tid, 4500).is_none(),
        "a held wait started a turn"
    );
    let waits = list_waits(&lever.person);
    assert_eq!(waits.len(), 2, "the waits are kept: {waits:?}");
    assert!(waits.iter().all(|w| w["held"] == "stop"));

    let (_, turn2) = send_in(&mut peer, Some(&tid), "hello", "full-access");
    let events = turn_events(&mut peer, &tid, turn2);
    assert_eq!(text_of(&events), "Hello.");
    let mut after: Vec<Value> = (0..2)
        .map(|_| read_until(&mut watcher, |frame| frame["event"] == "wait"))
        .collect();
    after.sort_by_key(|e| e["wait"]["wait"] != win["wait"]);
    let (lifted, passed) = (&after[0], &after[1]);
    assert_eq!(passed["wait"]["wait"], soon["wait"]);
    assert_eq!(
        (passed["state"].as_str(), passed["wait"]["held"].as_str()),
        (Some("held"), Some("passed"))
    );
    assert_eq!(lifted["wait"]["wait"], win["wait"]);
    assert_eq!(lifted["state"], "waiting");
    assert!(lifted["wait"].get("held").is_none(), "{lifted}");
    assert!(
        a_turn_begins_within(&mut peer, &tid, 400).is_none(),
        "the window that came while held"
    );

    fulcrum.open_window("0x5", "foot", "after", 1);
    let message = next_wait_turn(&mut peer, &tid);
    assert!(message["text"].as_str().unwrap().contains(r#""id":"0x5""#));
    turn_events(&mut peer, &tid, message["turn"].as_u64().unwrap());

    write_frame(&mut peer, &json!({ "op": "stop-all" })).unwrap();
    read_until(&mut peer, |f| f.get("reply").is_some());
    let held = next_wait_event(&mut watcher, "held");
    assert_eq!(held["wait"]["wait"], win["wait"]);
    assert_eq!(held["wait"]["held"], "stop");

    drop(peer);
    lever.signal(libc::SIGTERM);
    lever.wait();
    let mut lever = start_lever(&dir.0, &script, Some(&fulcrum.socket));
    let waits = list_waits(&lever.person);
    let held: Vec<(&Value, &Value)> = waits.iter().map(|w| (&w["wait"], &w["held"])).collect();
    assert_eq!(
        held,
        vec![(&win["wait"], &json!("stop")), (&soon["wait"], &json!("passed"))],
        "{waits:?}"
    );

    lever.kill_and_wait();
}

#[test]
fn a_message_from_inside_the_thread_lifts_no_hold() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    let go = dir.0.join("go");
    let answer = dir.0.join("answer.json");
    let pid_file = dir.0.join("sender.pid");
    let sender = dir.0.join("sender.py");
    let inside_port = dir.0.join("port");
    let listener = dir.0.join("listener.py");
    std::fs::write(
        &listener,
        r#"import socket, sys, time
with socket.socket() as server:
    server.bind(("127.0.0.1", 0))
    server.listen()
    with open(sys.argv[1], "w") as port:
        port.write(str(server.getsockname()[1]))
    time.sleep(90)
"#,
    )
    .unwrap();
    let person_socket = dir.0.join("person-dir").join("person");
    std::fs::write(
        &sender,
        format!(
            r#"import json, os, socket, struct
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.connect({sock:?})
def send(msg):
    body = json.dumps(msg).encode()
    s.sendall(struct.pack(">I", len(body)) + body)
def read():
    n = struct.unpack(">I", s.recv(4, socket.MSG_WAITALL))[0]
    return json.loads(s.recv(n, socket.MSG_WAITALL))
send({{"version": 1}})
read()
send({{"op": "send", "thread": os.environ["CROWBAR_THREAD_ID"], "text": "hello from inside"}})
while True:
    msg = read()
    if "reply" in msg:
        break
open({answer:?} + ".part", "w").write(json.dumps(msg))
os.rename({answer:?} + ".part", {answer:?})
"#,
            sock = person_socket.to_str().unwrap(),
            answer = answer.to_str().unwrap(),
        ),
    )
    .unwrap();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                came_turn(),
                { "match": "set", "steps": [
                    set_wait_step("c1", json!({ "on": "window_opened", "app_id": "foot", "repeat": true }), "WIN")
                ], "after": [
                    { "kind": "await_file", "path": go },
                    { "kind": "spawn", "pid_file": pid_file.to_str().unwrap(), "detach": true,
                      "command": format!("python3 {}", sender.to_str().unwrap()) }
                ] },
                { "match": "hello from inside", "steps": [
                    { "kind":"spawn", "pid_file":dir.0.join("listener.pid"), "detach":true,
                      "command":format!("exec python3 {} {}", listener.display(), inside_port.display()) },
                    { "kind":"await_file", "path":inside_port },
                    { "kind":"text", "text":"Listening." }
                ] },
                { "match": "hello", "steps": [ { "kind": "text", "text": "Hello." } ] }
            ]
        }),
    );
    let mut lever = start_lever(&dir.0, &script, Some(&fulcrum.socket));
    assert_eq!(lever.person, person_socket);
    let (mut watcher, _) = watch_waits(&lever.person);
    let mut peer = handshake(&lever.person);
    let (tid, turn1) = send_in(&mut peer, None, "set", "full-access");
    let events = turn_events(&mut peer, &tid, turn1);
    let win = tool_result(&events, "WIN=");
    fulcrum.wait_thread_told(&tid);

    write_frame(&mut peer, &json!({ "op": "stop", "thread": tid })).unwrap();
    read_until(&mut peer, |f| f.get("reply").is_some());
    assert_eq!(next_wait_event(&mut watcher, "held")["wait"]["wait"], win["wait"]);

    assert!(!pid_file.exists());
    std::fs::write(&go, "").unwrap();
    wait_until("the thread's process to be answered", || answer.exists());
    let reply: Value = serde_json::from_str(&std::fs::read_to_string(&answer).unwrap()).unwrap();
    assert_eq!(reply["reply"], "sent", "{reply}");
    turn_events(&mut peer, &tid, reply["turn"].as_u64().unwrap());
    let waits = list_waits(&lever.person);
    assert_eq!(waits[0]["held"], "stop", "a thread lifted its own Stop: {waits:?}");
    fulcrum.open_window("0x4", "foot", "held", 1);
    assert!(a_turn_begins_within(&mut peer, &tid, 600).is_none());

    let port: u16 = std::fs::read_to_string(inside_port).unwrap().parse().unwrap();
    let server = read_pid_file(&dir.0.join("listener.pid"));
    let mut reader = handshake(&lever.person);
    wait_until("the accepted turn to own its server", || {
        assert!(alive(server), "the accepted turn lost its server");
        let saved = resume(&mut reader, &tid);
        let act = &saved["turns"][1]["acts"][0];
        act["state"] == "background" && act["title"] == format!("Server on port {port}")
    });
    let (_, turn) = send_in(&mut peer, Some(&tid), "hello", "full-access");
    turn_events(&mut peer, &tid, turn);
    assert!(list_waits(&lever.person)[0].get("held").is_none());

    write_frame(&mut peer, &json!({"op":"stop","thread":tid})).unwrap();
    read_until(&mut peer, |f| f.get("reply").is_some());
    wait_until("the next Stop to end the listener", || !alive(server));
    lever.kill_and_wait();
}

/// CPU time a process has used, in clock ticks.
fn cpu_ticks(pid: u32) -> u64 {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let after = &stat[stat.rfind(')').unwrap() + 2..];
    let fields: Vec<&str> = after.split_whitespace().collect();
    fields[11].parse::<u64>().unwrap() + fields[12].parse::<u64>().unwrap()
}

#[test]
fn a_wait_that_came_while_its_thread_works_waits_for_the_turn_to_end_without_spinning() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                came_turn(),
                { "match": "set", "steps": [
                    set_wait_step("c1", json!({ "on": "window_opened", "app_id": "foot" }), "WIN")
                ] },
                { "match": "long", "steps": [
                    { "kind": "pause_ms", "ms": 2500 },
                    { "kind": "text", "text": "Done at last." }
                ] }
            ]
        }),
    );
    let mut lever = start_lever(&dir.0, &script, Some(&fulcrum.socket));
    let (mut watcher, _) = watch_waits(&lever.person);
    let mut peer = handshake(&lever.person);
    let (tid, turn1) = send_in(&mut peer, None, "set", "full-access");
    turn_events(&mut peer, &tid, turn1);
    fulcrum.wait_thread_told(&tid);

    let (_, turn2) = send_in(&mut peer, Some(&tid), "long", "full-access");
    fulcrum.open_window("0x4", "foot", "while it works", 1);
    watcher.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let came = read_until(&mut watcher, |f| f["event"] == "wait" && f["wait"]["came"] == true);
    assert_eq!(came["state"], "waiting", "{came}");

    let before = cpu_ticks(lever.pid());
    std::thread::sleep(Duration::from_millis(1000));
    let used = cpu_ticks(lever.pid()) - before;
    assert!(
        used < 30,
        "Lever used {used} ticks of CPU in a second while the wait's turn waited"
    );

    let events = turn_events(&mut peer, &tid, turn2);
    assert_eq!(text_of(&events), "Done at last.");
    let message = next_wait_turn(&mut peer, &tid);
    assert_eq!(message["turn"].as_u64(), Some(turn2 + 1));

    lever.kill_and_wait();
}

#[test]
fn a_process_that_ends_while_its_wait_is_held_does_not_spin_lever() {
    let dir = TempDir::new();
    let pid_file = dir.0.join("sleep.pid");
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                came_turn(),
                { "match": "set", "steps": [
                    { "kind": "spawn", "pid_file": pid_file.to_str().unwrap(), "detach": true },
                    { "kind": "mcp_call", "id": "c1", "tool": "set_wait", "arguments": { "on": "process_exited" },
                      "pid_from_file": pid_file.to_str().unwrap(), "reply": "PROC={mcp_result}\n|" }
                ] },
                { "match": "hello", "steps": [ { "kind": "text", "text": "Hello." } ] }
            ]
        }),
    );
    let mut lever = start_lever(&dir.0, &script, None);
    let (mut watcher, _) = watch_waits(&lever.person);
    let mut peer = handshake(&lever.person);
    let (tid, turn1) = send_in(&mut peer, None, "set", "full-access");
    let proc_wait = tool_result(&turn_events(&mut peer, &tid, turn1), "PROC=");
    assert!(proc_wait["wait"].is_string(), "{proc_wait}");

    write_frame(&mut peer, &json!({ "op": "stop", "thread": tid })).unwrap();
    read_until(&mut peer, |f| f.get("reply").is_some());
    assert_eq!(next_wait_event(&mut watcher, "held")["wait"]["wait"], proc_wait["wait"]);

    let pid = read_pid_file(&pid_file);
    wait_until("Stop to end the process its thread was waiting for", || !alive(pid));
    let before = cpu_ticks(lever.pid());
    std::thread::sleep(Duration::from_millis(1000));
    let used = cpu_ticks(lever.pid()) - before;
    assert!(
        used < 30,
        "Lever used {used} ticks of CPU in a second after a held wait's process ended"
    );
    assert!(a_turn_begins_within(&mut peer, &tid, 200).is_none());

    let (_, turn) = send_in(&mut peer, Some(&tid), "hello", "full-access");
    turn_events(&mut peer, &tid, turn);
    let passed = next_wait_event(&mut watcher, "held");
    assert_eq!(passed["wait"]["held"], "passed");
    let waits = list_waits(&lever.person);
    assert_eq!(waits.len(), 1);
    assert_eq!(waits[0]["held"], "passed");
    assert!(a_turn_begins_within(&mut peer, &tid, 500).is_none());
    let before = cpu_ticks(lever.pid());
    std::thread::sleep(Duration::from_millis(500));
    assert!(cpu_ticks(lever.pid()) - before < 15);

    write_frame(&mut peer, &json!({ "op": "stop", "thread": tid })).unwrap();
    read_until(&mut peer, |f| f.get("reply").is_some());
    let (_, turn) = send_in(&mut peer, Some(&tid), "hello", "full-access");
    turn_events(&mut peer, &tid, turn);
    assert_eq!(list_waits(&lever.person)[0]["held"], "passed");

    lever.kill_and_wait();
}

#[test]
fn a_stop_and_a_message_do_not_reset_how_often_a_wait_may_start_a_turn() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                came_turn(),
                { "match": "set", "steps": [
                    set_wait_step("c1", json!({ "on": "window_opened", "app_id": "foot", "repeat": true }), "WIN")
                ] },
                { "match": "hello", "steps": [ { "kind": "text", "text": "Hello." } ] }
            ]
        }),
    );
    let mut lever = start_lever(&dir.0, &script, Some(&fulcrum.socket));
    let (mut watcher, _) = watch_waits(&lever.person);
    let mut peer = handshake(&lever.person);
    let (tid, turn1) = send_in(&mut peer, None, "set", "full-access");
    let win = tool_result(&turn_events(&mut peer, &tid, turn1), "WIN=");
    fulcrum.wait_thread_told(&tid);

    fulcrum.open_window("0x4", "foot", "one", 1);
    let message = next_wait_turn(&mut peer, &tid);
    turn_events(&mut peer, &tid, message["turn"].as_u64().unwrap());

    fulcrum.open_window("0x5", "foot", "before Stop", 1);
    wait_until("the second event to be pending", || {
        list_waits(&lever.person)[0]["came"] == true
    });
    write_frame(&mut peer, &json!({ "op": "stop", "thread": tid })).unwrap();
    read_until(&mut peer, |f| f.get("reply").is_some());
    let held = next_wait_event(&mut watcher, "held");
    assert_eq!(held["wait"]["wait"], win["wait"]);
    assert_eq!(held["wait"]["held"], "stop");
    assert_ne!(held["wait"]["came"], true);
    let (_, turn) = send_in(&mut peer, Some(&tid), "hello", "full-access");
    turn_events(&mut peer, &tid, turn);
    assert_ne!(list_waits(&lever.person)[0]["came"], true);

    fulcrum.open_window("0x6", "foot", "after Stop", 1);
    wait_until("the next event to be pending", || {
        list_waits(&lever.person)[0]["came"] == true
    });
    assert!(a_turn_begins_within(&mut peer, &tid, 400).is_none());
    let waits = list_waits(&lever.person);
    assert_eq!(waits[0]["came"], true);
    assert!(waits[0]["held"].is_null());

    lever.kill_and_wait();
}

#[test]
fn a_process_end_the_record_did_not_take_comes_once_it_does() {
    let dir = TempDir::new();
    let pid_file = dir.0.join("sleep.pid");
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                came_turn(),
                { "match": "set", "steps": [
                    { "kind": "spawn", "pid_file": pid_file.to_str().unwrap(), "detach": true },
                    { "kind": "mcp_call", "id": "c1", "tool": "set_wait", "arguments": { "on": "process_exited" },
                      "pid_from_file": pid_file.to_str().unwrap(), "reply": "PROC={mcp_result}\n|" }
                ] }
            ]
        }),
    );
    let mut lever = start_lever(&dir.0, &script, None);
    let mut peer = handshake(&lever.person);
    let (tid, turn1) = send_in(&mut peer, None, "set", "full-access");
    let proc_wait = tool_result(&turn_events(&mut peer, &tid, turn1), "PROC=");
    assert!(proc_wait["wait"].is_string(), "{proc_wait}");

    let db = rusqlite::Connection::open(lever.database()).unwrap();
    refuse_writes(&db, "UPDATE ON waits");
    let pid: i32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
    unsafe { libc::kill(pid, libc::SIGTERM) };
    assert!(a_turn_begins_within(&mut peer, &tid, 800).is_none());

    db.execute_batch("DROP TRIGGER refused").unwrap();
    let message = next_wait_turn(&mut peer, &tid);
    assert_eq!(message["wait"], proc_wait["wait"]);
    assert!(message["text"].as_str().unwrap().contains(&format!(r#""pid":{pid}"#)));

    lever.kill_and_wait();
}
