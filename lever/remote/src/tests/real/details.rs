// SPDX-License-Identifier: MIT

use super::*;
use wire::{Cause, Outcome, Prompt, Row, State};

fn negotiate(real: &RealLever) {
    let scopes = ["lever:read", "lever:operate"];
    real.phone
        .negotiate(json!({"versions":["v1"],"scopes":scopes,"features":["details"]}));
}

#[test]
#[ignore = "needs CROWBAR_LEVER and CROWBAR_STUB_HARNESS"]
fn real_lever_turns_a_switch_on_from_the_phone_and_shows_one_turned_off_on_the_desktop() {
    let real = RealLever::start_claude(|_| {
        json!({
            "models":[{"value":"steady","displayName":"Steady","supportsEffort":true,"supportedEffortLevels":["low","high","xhigh"]},
                {"value":"quick","resolvedModel":"claude-sonnet-4-6","displayName":"Quick","supportsEffort":true,
                 "supportedEffortLevels":["low","high","xhigh"],"supportsFastMode":true}],
            "default_steps":[{"step":"report_switches"}]
        })
    });
    negotiate(&real);
    let mut view = real.watch();
    let id = real.send("one");
    let thread = |snapshot: &wire::Snapshot| snapshot.threads.iter().find(|thread| thread.id == id).cloned();
    let details = |snapshot: &wire::Snapshot| thread(snapshot).and_then(|thread| thread.details);
    let done = view.until(|snapshot| details(snapshot).filter(|details| details.last_turn == Some(State::Done)));
    assert_eq!(done.harness.as_deref(), Some("Stub"));
    let mark = done.mark.unwrap();
    assert_eq!(mark.kind, "claude-code");
    assert_eq!(mark.accent, HarnessKind::ClaudeCode.default_accent());

    let choices = real.phone.lever(json!({"type":"choices","project":null,"thread":id}));
    assert_eq!(choices["instances"][0]["models"][0]["switches"][0]["id"], "ultracode");
    let set = |switch: &str, on: bool| {
        real.phone
            .lever(json!({"type":"set_switch","thread":id,"switch":switch,"on":on}))
    };
    let refused = set("fast", true);
    assert!(
        refused["message"].as_str().unwrap().contains("It has ultracode."),
        "{refused}"
    );
    let state = |on: bool| {
        move |details: &wire::ThreadDetails| details.switches.as_ref().and_then(|all| all.get("ultracode")) == Some(&on)
    };
    assert_eq!(set("ultracode", true)["type"], "ok");
    view.until(|snapshot| details(snapshot).filter(state(true)));
    let mut desktop = real.desktop();
    let seen = desktop.ask(&json!({"op":"resume","thread":id}));
    assert_eq!(seen["switches"]["ultracode"], true);
    desktop.ask(&json!({"op":"set-switch","thread":id,"switch":"ultracode","on":false}));
    view.until(|snapshot| details(snapshot).filter(state(false)));

    let defaults = json!({"instance":"stub","model":"quick","switches":{"ultracode":true}});
    desktop.ask(&json!({"op":"set-new-thread","new_thread":defaults}));
    let instance = &choices["instances"][0];
    let sent = real.phone.lever(json!({"type":"send","text":"two","target":{
        "type":"new","project":null,"instance":instance["id"],"model":"quick","effort":null,
        "mode":instance["modes"][0]["id"],"switches":{"fast":true}}}));
    let new = desktop.ask(&json!({"op":"resume","thread":sent["thread"]}));
    assert_eq!(new["switches"], json!({"fast":true,"ultracode":false}), "{sent}");
}

#[test]
#[ignore = "needs CROWBAR_LEVER and CROWBAR_STUB_HARNESS"]
fn real_lever_shows_a_decision_and_what_a_stopped_harness_leaves_to_do() {
    let real = RealLever::start(|_| {
        json!({
            "modes": true,
            "models": [{"id":"m","name":"Model"}],
            "turns": [{"steps":[{"kind":"ask","id":"w","tool_kind":"execute","title":"Run the tests"}],"crash":true}]
        })
    });
    negotiate(&real);
    let mut view = real.watch();
    let id = real.send("Check the files");
    let prompt = view.until(|snapshot| {
        let thread = snapshot.threads.iter().find(|thread| thread.id == id)?;
        thread.pending.iter().find_map(|prompt| match prompt {
            Prompt::Permission { id, .. } => Some(id.clone()),
            _ => None,
        })
    });
    let answer = json!({"type":"answer","thread":id,"prompt":prompt,"answer":"once","responses":{}});
    assert_eq!(real.phone.lever(answer)["type"], "ok");
    let turn = view.until(|snapshot| {
        let turn = snapshot.turns.iter().find(|turn| turn.thread == id)?;
        (turn.state != State::Running).then(|| turn.clone())
    });
    let asked = turn
        .rows
        .iter()
        .any(|row| matches!(row, Row::Work { work, .. } if work.outcome == Some(Outcome::Allowed)));
    assert!(asked, "{:?}", turn.rows);
    let details = turn.details.unwrap();
    assert!(details.started.is_some() && details.ended >= details.started);
    let failure = details.failure.unwrap();
    assert_eq!(failure.cause, Cause::HarnessStopped);
    assert_eq!(failure.reason.as_deref(), Some("Stub stopped before it finished."));
    let retry = details.retry.unwrap();
    assert!(retry.warning.unwrap().contains("Run the tests"));
    assert!(retry.choose_model);
}

#[test]
#[ignore = "needs CROWBAR_LEVER and CROWBAR_STUB_HARNESS"]
fn real_lever_takes_a_retry_away_when_its_goal_is_finished() {
    let real = RealLever::start(|_| {
        json!({
            "modes": true,
            "models": [{"id":"m","name":"Model"}],
            "turns": [
                {"match":"Plan a release","steps":[{"kind":"text","text":"Ready."}]},
                {"match":"Start the check","steps":[],"crash":true}
            ]
        })
    });
    negotiate(&real);
    let mut desktop = real.desktop();
    let folder = real.dir().join("drafts");
    fs::create_dir(&folder).unwrap();
    let project = desktop.ask(&json!({"op":"open-project","path":folder}))["project"].clone();
    let sent = desktop.ask(
        &json!({"op":"send","project":project,"conversation":project,"draft_key":"plan",
        "cwd":folder,"mode":"full-access","text":"Plan a release"}),
    );
    let id = sent["thread"].as_str().unwrap().to_owned();
    desktop.event(|event| event["event"] == "done" && event["thread"] == id.as_str());
    let mut change = |key: u8, change: Value| {
        let request = json!({"op":"change-goal","version":1,"project":project,"thread":id,"key":format!("{key:032x}"),"change":change});
        desktop.ask(&request)["goal"]["goal"].clone()
    };
    let goal = change(1, json!({"kind":"add","turn":1,"text":"Check the draft"}));
    let mut view = real.watch();
    let linked = real.desktop().ask(
        &json!({"op":"send","conversation":project,"thread":id,"draft_key":"check",
        "workspace":{"type":"root","folder":folder},"expected_mode":"full-access",
        "goal":{"goal":goal,"expected_revision":1},"text":"Start the check"}),
    );
    assert_eq!(linked["reply"], "sent", "{linked}");
    let retry = |snapshot: &wire::Snapshot| {
        let turn = snapshot
            .turns
            .iter()
            .find(|turn| turn.thread == id && turn.turn.0 == 2)?;
        Some(turn.details.as_ref()?.retry.is_some())
    };
    view.until(|snapshot| retry(snapshot).filter(|offered| *offered));
    change(2, json!({"kind":"finish","goal":goal,"expected_revision":1}));
    view.until(|snapshot| retry(snapshot).filter(|offered| !offered));
}

#[test]
#[ignore = "needs CROWBAR_LEVER and CROWBAR_STUB_HARNESS"]
fn real_lever_starts_a_thread_with_a_switch_and_stops_one_while_a_harness_check_hangs() {
    let real = RealLever::start_claude(|_| {
        json!({
            "models":[{"value":"quick","resolvedModel":"claude-sonnet-4-6","displayName":"Quick","supportsEffort":true,
                "supportedEffortLevels":["low","high","xhigh"],"supportsFastMode":true}],
            "default_steps":[{"step":"sleep_ms","ms":20000}]
        })
    });
    negotiate(&real);
    let mut view = real.watch();
    let first = real.send("one");
    let state = |snapshot: &wire::Snapshot| Some(snapshot.turns.iter().find(|turn| turn.thread == first)?.state);
    view.until(|snapshot| state(snapshot).filter(|state| *state == State::Running));
    let slow = real.dir().join("slow-claude");
    let script = "#!/bin/sh\ncase \"$1\" in --version) echo '2.9.9 (Claude Code)';; *) exec sleep 12;; esac\n";
    fs::write(&slow, script).unwrap();
    fs::set_permissions(&slow, fs::Permissions::from_mode(0o755)).unwrap();
    let hangs = HarnessInstanceConfig {
        id: "slow".into(),
        name: "Slow".into(),
        args: Vec::new(),
        ..instance(HarnessKind::ClaudeCode, &slow, &real.dir().join("script.json"))
    };
    let deadline = Instant::now() + TIMEOUT;
    let mut desktop = real.desktop();
    let add = json!({"op":"add-instance","instance":hangs});
    desktop.socket.write_frame_before(&add, deadline).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let mut other = real.desktop();
    let read = json!({"op":"instances"});
    other.socket.write_frame_before(&read, deadline).unwrap();

    let began = Instant::now();
    let sent = real.phone.lever(json!({"type":"send","text":"two","target":{
        "type":"new","project":null,"instance":"stub","model":"quick","effort":null,"mode":"ask-first",
        "switches":{"fast":true}}}));
    assert_eq!(sent["type"], "sent", "{sent}");
    let stop = real.phone.lever(json!({"type":"stop","thread":first,"turn":"1"}));
    assert_eq!(stop["type"], "ok", "{stop}");
    view.until(|snapshot| state(snapshot).filter(|state| *state == State::Stopped));
    assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
    let soon = Instant::now() + Duration::from_millis(200);
    let held = other.socket.read_frame_before::<Value>(soon);
    assert!(held.is_err(), "Lever answered during the check: {held:?}");
}
