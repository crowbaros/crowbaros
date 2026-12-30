use super::*;
use std::time::Instant;

#[derive(Clone, Copy)]
enum Outcome {
    Report,
    Silent,
    Stop,
}

fn change_script(person: &mut UnixStream, dir: &Path) {
    let next = dir.join("next.json");
    let script = json!({"rules":[{"contains":"again","steps":[{"step":"text","text":"New settings."}]}]});
    std::fs::write(&next, script.to_string()).unwrap();
    let instance = claude_instance_json(
        "claude-code",
        "Claude Code",
        &next,
        Some(&dir.join("log")),
        Some(&dir.join("claude-cfg")),
    );
    let saved = call(person, json!({"op":"update-instance","instance":instance}));
    assert_eq!(saved["reply"], "instance", "{saved}");
}

fn after_change(moved: bool, outcome: Outcome) {
    let dir = TempDir::new();
    let ended = dir.0.join("ended");
    let mut work = if moved {
        json!({"step":"command","id":"build","output":"built"})
    } else {
        json!({"step":"background","task_id":"build","tool_use_id":"start-build","after_ms":0,"honors_stop":true})
    };
    work["until"] = json!(ended);
    work["begins_ms"] = json!(150);
    work["notification_only"] = json!(matches!(outcome, Outcome::Silent));
    work["steps"] = json!([{"step":"text","text":"Built."}]);
    let steps = json!([work, {"step":"text","text":"Waiting."}]);
    let (_lever, mut person, thread, first) = started(&dir.0, &steps, &["--wake-quiet-ms", "1500"]);
    if moved {
        read_until(&mut person, |f| f["event"] == "act" && f["state"] == "working");
        steer(&mut person, &thread, "How is it going?");
    }
    let events = turn_events(&mut person, &thread, first);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    let record = resume(&mut person, &thread);
    assert_eq!(record["turns"][0]["acts"][0]["state"], "background", "{record}");
    change_script(&mut person, &dir.0);
    assert!(harness_runs(&mut person));
    let released = Instant::now();
    if matches!(outcome, Outcome::Stop) {
        stop(&mut person, &thread);
    } else {
        std::fs::write(ended, "").unwrap();
    }
    if matches!(outcome, Outcome::Report) {
        let own = own_turn(&mut person);
        let report = turn_events(&mut person, &thread, own);
        assert_eq!(text_of(&report), "Built.", "{report:?}");
        assert_eq!(report.last().unwrap()["event"], "done", "{report:?}");
    } else {
        common::wait_within(Duration::from_secs(8), "old harness to retire", || {
            !harness_runs(&mut person)
        });
        if matches!(outcome, Outcome::Silent) {
            assert!(released.elapsed() >= Duration::from_millis(1500));
        } else {
            let log = live_log_entries(&dir.0.join("log"));
            let stopped: Vec<_> = log.iter().filter(|e| e["event"] == "stop_task").collect();
            assert_eq!(stopped.len(), 1, "{log:?}");
            assert_eq!(stopped[0]["task_id"], if moved { "task-build" } else { "build" });
        }
    }
    let (_, next) = send_to(&mut person, Some(&thread), None, "again", &dir.0);
    let events = turn_events(&mut person, &thread, next);
    assert_eq!(text_of(&events), "New settings.", "{events:?}");
    let record = resume(&mut person, &thread);
    let turns = record["turns"].as_array().unwrap();
    let state = if matches!(outcome, Outcome::Stop) {
        "stopped"
    } else {
        "done"
    };
    assert_eq!(turns[0]["acts"][0]["state"], state, "{record}");
    assert_eq!(
        turns.len(),
        if matches!(outcome, Outcome::Report) { 3 } else { 2 },
        "{record}"
    );
    assert_eq!(record["working"], false, "{record}");
}

#[test]
fn a_background_report_finishes_and_the_next_message_uses_the_new_settings() {
    for moved in [false, true] {
        after_change(moved, Outcome::Report);
    }
}

#[test]
fn a_missing_report_releases_the_old_settings() {
    for moved in [false, true] {
        after_change(moved, Outcome::Silent);
    }
}

#[test]
fn stop_after_a_settings_change_prevents_a_later_report() {
    for moved in [false, true] {
        after_change(moved, Outcome::Stop);
    }
}
