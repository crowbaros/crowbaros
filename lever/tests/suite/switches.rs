pub(crate) mod real_client;

use crate::claude_code::{claude_instance_json, wait_for_instance_state, write_stub_account};
use crate::codex;
use crate::common::{
    RunningLever, TempDir, ask_lever, handshake, live_log_entries, my_uid, read_until, resume, text_of, turn_events,
    wait_until, write_frame, write_script,
};
use crowbar_lever::settings::SETTINGS_VERSION;
use serde_json::{Value, json};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

const LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

struct Claude {
    dir: TempDir,
    settings: PathBuf,
}

impl Claude {
    fn new(more: Value) -> Self {
        let dir = TempDir::new();
        let account = dir.0.join("account");
        write_stub_account(&account, "person@example.org");
        let mut script = json!({
            "models":[
                {"value":"steady","displayName":"Steady","supportsEffort":true,"supportedEffortLevels":LEVELS},
                {"value":"quick","resolvedModel":"claude-sonnet-4-6","displayName":"Quick","supportsEffort":true,"supportedEffortLevels":LEVELS,"supportsFastMode":true},
                {"value":"small","displayName":"Small","supportsEffort":true,"supportedEffortLevels":["low","high"]}
            ],
            "default_steps":[{"step":"report_switches"}]
        });
        script
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        let script = write_script(&dir.0, &script);
        let log = dir.0.join("log");
        let mut instance = claude_instance_json("claude-code", "Claude Code", &script, None, Some(&account));
        instance["args"] = json!([]);
        instance["env"] = json!({"STUB_CLAUDE_SCRIPT":script,"STUB_CLAUDE_LOG":log});
        let settings = dir.0.join("lever-settings.json");
        std::fs::write(
            &settings,
            json!({"version":SETTINGS_VERSION,"instances":[instance],"new_thread":{}}).to_string(),
        )
        .unwrap();
        Self { dir, settings }
    }

    fn start(&self) -> (RunningLever, UnixStream) {
        self.start_with(&[])
    }

    fn start_with(&self, more: &[&str]) -> (RunningLever, UnixStream) {
        let mut args = vec!["--settings".into(), self.settings.display().to_string()];
        args.extend(more.iter().map(|arg| (*arg).to_owned()));
        let lever = RunningLever::start_raw(&self.dir.0, my_uid(), my_uid(), &args, &[]);
        let mut peer = handshake(&lever.person);
        wait_for_instance_state(&mut peer, "claude-code", "signed-in");
        (lever, peer)
    }

    fn cwd(&self) -> &Path {
        &self.dir.0
    }

    fn change_refused_before_the_settings_are_read(&self, peer: &mut UnixStream, change: &Value) -> Vec<Value> {
        let hold = self.dir.0.join("account/hold-settings");
        std::fs::write(&hold, "").unwrap();
        write_frame(peer, change).unwrap();
        let mut heard = Vec::new();
        let mut hear_until = |found: fn(&Value) -> bool| {
            read_until(peer, |frame| {
                heard.push(frame.clone());
                found(frame)
            })
        };
        let note = hear_until(|frame| frame["event"] == "note").to_string();
        assert!(note.contains("settings are managed"), "{note}");
        std::fs::remove_file(hold).unwrap();
        hear_until(|frame| frame["reply"] == "model-set" || frame["event"] == "done" || frame["event"] == "failed");
        heard
    }
}

fn say(peer: &mut UnixStream, request: &Value) -> (String, Vec<Value>) {
    let sent = ask_lever(peer, request.clone());
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap().to_owned();
    let events = turn_events(peer, &thread, sent["turn"].as_u64().unwrap());
    (thread, events)
}

fn next(peer: &mut UnixStream, thread: &str, text: &str) -> String {
    let (_, events) = say(peer, &json!({"op":"send","thread":thread,"text":text}));
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    text_of(&events)
}

fn switch(peer: &mut UnixStream, thread: &str, id: &str, on: bool) -> Value {
    ask_lever(peer, json!({"op":"set-switch","thread":thread,"switch":id,"on":on}))
}

fn offered(peer: &mut UnixStream, instance: &str) -> Vec<(String, Vec<String>)> {
    let models = ask_lever(peer, json!({"op":"models","instance":instance}));
    models["models"]
        .as_array()
        .unwrap_or_else(|| panic!("{models}"))
        .iter()
        .map(|model| {
            let ids = model["switches"].as_array().into_iter().flatten().map(|offer| {
                assert!(offer["description"].as_str().unwrap().contains("use"), "{offer}");
                offer["id"].as_str().unwrap().to_owned()
            });
            (model["id"].as_str().unwrap().to_owned(), ids.collect())
        })
        .collect()
}

pub(crate) fn turned_on() -> Value {
    let claude = Claude::new(json!({}));
    let (_lever, mut peer) = claude.start();
    let (thread, _) = say(
        &mut peer,
        &json!({"op":"send","instance":"claude-code","model":"steady","cwd":claude.cwd(),"text":"one"}),
    );
    switch(&mut peer, &thread, "ultracode", true)
}

#[test]
fn claude_switches_follow_the_model_and_survive_a_restart_with_their_effort_apart() {
    let claude = Claude::new(json!({}));
    let (lever, mut peer) = claude.start();
    let ids = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
    let models = offered(&mut peer, "claude-code");
    assert_eq!(
        models,
        [
            ("steady".into(), ids(&["ultracode"])),
            ("quick".into(), ids(&["fast", "ultracode"])),
            ("small".into(), ids(&[])),
        ]
    );
    let (thread, events) = say(
        &mut peer,
        &json!({"op":"send","instance":"claude-code","model":"quick","effort":"high","cwd":claude.cwd(),"text":"one"}),
    );
    assert_eq!(text_of(&events), "quick effort=high fast=off ultracode=off");
    assert!(resume(&mut peer, &thread).get("switches").is_none());

    for id in ["fast", "ultracode"] {
        assert_eq!(switch(&mut peer, &thread, id, true)["switches"][id], true);
    }
    assert_eq!(
        next(&mut peer, &thread, "two"),
        "quick effort=high fast=on ultracode=on"
    );
    ask_lever(&mut peer, json!({"op":"set-effort","thread":thread,"effort":"low"}));
    assert_eq!(
        next(&mut peer, &thread, "three"),
        "quick effort=low fast=on ultracode=on"
    );
    drop(peer);
    drop(lever);

    let (_lever, mut peer) = claude.start();
    assert_eq!(
        resume(&mut peer, &thread)["switches"],
        json!({"fast":true,"ultracode":true})
    );
    assert_eq!(
        next(&mut peer, &thread, "four"),
        "quick effort=low fast=on ultracode=on"
    );
    assert_eq!(offered(&mut peer, "claude-code"), models);
    switch(&mut peer, &thread, "ultracode", false);
    assert_eq!(
        next(&mut peer, &thread, "five"),
        "quick effort=low fast=on ultracode=off"
    );
    switch(&mut peer, &thread, "ultracode", true);

    let set = ask_lever(&mut peer, json!({"op":"set-model","thread":thread,"model":"steady"}));
    assert_eq!(set["reply"], "model-set", "{set}");
    assert_eq!(resume(&mut peer, &thread)["switches"], json!({"ultracode":false}));
    let steady = next(&mut peer, &thread, "six");
    assert!(steady.ends_with("fast=off ultracode=off"), "{steady}");
    let refused = switch(&mut peer, &thread, "fast", true);
    assert_eq!(refused["code"], "invalid-switch", "{refused}");
    ask_lever(&mut peer, json!({"op":"set-model","thread":thread,"model":"quick"}));
    let back = next(&mut peer, &thread, "seven");
    assert!(back.ends_with("fast=off ultracode=off"), "{back}");
    let session = resume(&mut peer, &thread);
    assert!(!session["switches"].to_string().contains("true"), "{session}");
}

#[test]
fn a_resumed_session_leaves_what_other_models_offer_as_it_was() {
    let claude = Claude::new(json!({}));
    let start =
        |model: &str, cwd: &Path| json!({"op":"send","instance":"claude-code","model":model,"cwd":cwd,"text":"one"});
    let (steady, small, models) = {
        let (_lever, mut peer) = claude.start();
        offered(&mut peer, "claude-code");
        let (steady, _) = say(&mut peer, &start("steady", claude.cwd()));
        let (small, _) = say(&mut peer, &start("small", claude.cwd()));
        assert_eq!(switch(&mut peer, &steady, "ultracode", true)["reply"], "switches-set");
        (steady, small, offered(&mut peer, "claude-code"))
    };
    for thread in [&small, &steady] {
        let (_lever, mut peer) = claude.start();
        assert_eq!(offered(&mut peer, "claude-code"), models);
        next(&mut peer, thread, "two");
        assert_eq!(offered(&mut peer, "claude-code"), models, "{thread}");
        assert!(next(&mut peer, &steady, "three").ends_with("ultracode=on"));
        assert_eq!(switch(&mut peer, &small, "ultracode", true)["code"], "invalid-switch");
    }
}

#[test]
fn a_switch_is_named_exactly_even_to_turn_it_off() {
    let claude = Claude::new(json!({}));
    let (lever, mut peer) = claude.start();
    offered(&mut peer, "claude-code");
    let mut start = json!({"op":"send","instance":"claude-code","model":"quick","switches":{"fast":true},"cwd":claude.cwd(),"text":"one"});
    let (thread, _) = say(&mut peer, &start);
    let refused = switch(&mut peer, &thread, "Fast", false);
    assert_eq!(refused["code"], "invalid-switch", "{refused}");
    assert!(
        refused["message"].as_str().unwrap().contains("fast and ultracode"),
        "{refused}"
    );
    let refused = ask_lever(
        &mut peer,
        json!({"op":"send","thread":thread,"switches":{"Fast":false},"text":"two"}),
    );
    assert_eq!(refused["code"], "invalid-switch", "{refused}");
    start["switches"] = json!({"Fast":false});
    assert_eq!(ask_lever(&mut peer, start)["code"], "invalid-switch");
    assert_eq!(resume(&mut peer, &thread)["switches"], json!({"fast":true}));

    drop(peer);
    drop(lever);
    let (_lever, mut peer) = claude.start();
    ask_lever(&mut peer, json!({"op":"set-model","thread":thread,"model":"small"}));
    let off = switch(&mut peer, &thread, "fast", false);
    assert_eq!(off["switches"], json!({"fast":false}), "{off}");
}

#[test]
fn an_agent_cannot_launch_a_thread_that_turns_ultracode_on() {
    let launch = |id: &str, message: &str| {
        json!({"step":"call_mcp","id":id,"server":"crowbar","tool":"launch_thread",
        "arguments":{"plain_talk":true,"message":message,"instance":"claude-code","model":"quick","mode":"ask-first","request_id":id}})
    };
    let steps = json!([
        launch("on", "/effort ultracode on"), launch("cased", "/effort Ultracode on"),
        launch("fast", "/fast ON"), launch("plain", "Check the ending"), {"step":"text","text":"Done"}
    ]);
    let claude = Claude::new(json!({"version":"2.1.345","rules":[{"contains":"Start others","steps":steps}]}));
    std::fs::create_dir_all(claude.dir.0.join("lever-home")).unwrap();
    let (_lever, mut peer) = claude.start();
    say(
        &mut peer,
        &json!({"op":"send","instance":"claude-code","model":"quick","mode":"full-access","cwd":claude.cwd(),"text":"Start others"}),
    );
    let calls: Vec<_> = live_log_entries(&claude.dir.0.join("log"))
        .into_iter()
        .filter(|entry| entry["event"] == "mcp")
        .map(|entry| json!([entry["id"], entry["ok"]]))
        .collect();
    assert_eq!(
        json!(calls),
        json!([["on", false], ["cased", false], ["fast", false], ["plain", true]])
    );
    let listed = ask_lever(&mut peer, json!({"op":"list"}));
    for row in listed["threads"].as_array().unwrap() {
        let record = resume(&mut peer, row["thread"].as_str().unwrap());
        assert!(!record["switches"].to_string().contains("true"), "{record}");
    }
}

#[test]
fn a_message_can_change_the_model_and_its_switches_together() {
    let claude = Claude::new(json!({}));
    let (_lever, mut peer) = claude.start();
    offered(&mut peer, "claude-code");
    let start = json!({"op":"send","instance":"claude-code","model":"steady","effort":"high","switches":{"ultracode":true},"cwd":claude.cwd(),"text":"one"});
    let (thread, events) = say(&mut peer, &start);
    assert_eq!(text_of(&events), "steady effort=high fast=off ultracode=on");
    let (_, events) = say(
        &mut peer,
        &json!({"op":"send","thread":thread,"model":"quick","effort":"high","switches":{"fast":true},"text":"two"}),
    );
    assert_eq!(text_of(&events), "quick effort=high fast=on ultracode=off");
    let mut unknown = start;
    unknown["model"] = json!("small");
    unknown["effort"] = json!("low");
    let refused = ask_lever(&mut peer, unknown);
    assert_eq!(refused["code"], "invalid-switch", "{refused}");
}

#[test]
fn a_refused_switch_says_why_and_shows_what_is_in_force() {
    let claude = Claude::new(json!({"fast_refused":"extra_usage_disabled"}));
    let (_lever, mut peer) = claude.start();
    let (thread, _) = say(
        &mut peer,
        &json!({"op":"send","instance":"claude-code","model":"quick","cwd":claude.cwd(),"text":"one"}),
    );
    switch(&mut peer, &thread, "fast", true);
    let (_, events) = say(&mut peer, &json!({"op":"send","thread":thread,"text":"two"}));
    assert!(text_of(&events).contains("fast=off"), "{events:?}");
    let note = events.iter().find(|event| event["event"] == "note").unwrap();
    assert_eq!(
        note["text"],
        "Claude Code turned Fast off. Its reason: extra usage disabled."
    );
    assert_eq!(resume(&mut peer, &thread)["switches"], json!({"fast":false}));
    let (_, events) = say(&mut peer, &json!({"op":"send","thread":thread,"text":"three"}));
    assert!(!events.iter().any(|event| event["event"] == "note"), "{events:?}");
    let last = live_log_entries(&claude.dir.0.join("log"))
        .into_iter()
        .rfind(|entry| entry["event"] == "apply_flag_settings")
        .unwrap();
    assert_eq!(last["fastMode"], false, "{last}");

    let claude = Claude::new(json!({"switch_error":"dynamic workflows are off"}));
    let (_lever, mut peer) = claude.start();
    let (thread, _) = say(
        &mut peer,
        &json!({"op":"send","instance":"claude-code","model":"quick","cwd":claude.cwd(),"text":"one"}),
    );
    switch(&mut peer, &thread, "ultracode", true);
    let (_, events) = say(&mut peer, &json!({"op":"send","thread":thread,"text":"two"}));
    let failed = events.last().unwrap();
    assert_eq!(failed["event"], "failed", "{events:?}");
    assert!(failed.to_string().contains("dynamic workflows are off"), "{failed}");
    assert_eq!(resume(&mut peer, &thread)["switches"], json!({"ultracode":false}));
    assert!(next(&mut peer, &thread, "three").ends_with("ultracode=off"));
}

#[test]
fn claude_offers_only_what_it_reports_as_usable() {
    let claude = Claude::new(json!({"fast_unusable":"disabled_by_env","no_workflows":true}));
    let (_lever, mut peer) = claude.start();
    assert!(offered(&mut peer, "claude-code").iter().all(|(_, ids)| ids.is_empty()));
}

#[test]
fn typed_claude_commands_change_the_same_switches() {
    let claude = Claude::new(json!({}));
    let (_lever, mut peer) = claude.start();
    let (thread, _) = say(
        &mut peer,
        &json!({"op":"send","instance":"claude-code","model":"quick","cwd":claude.cwd(),"text":"one"}),
    );
    for (command, state) in [
        ("/fast on", true),
        ("/fast", false),
        ("/fast", true),
        ("/fast ON", true),
        ("/fast Off", false),
        ("/FAST ON", true),
        ("/FaSt OFF", false),
    ] {
        next(&mut peer, &thread, command);
        assert_eq!(resume(&mut peer, &thread)["switches"]["fast"], state, "{command}");
        let speed = if state { "fast=on" } else { "fast=off" };
        assert!(next(&mut peer, &thread, "check").contains(speed), "{command}");
    }
    for (command, on) in [
        ("/effort Ultracode on", true),
        ("/effort ultracode OFF", false),
        ("/EFFORT ULTRACODE", true),
        ("/EFFORT ultracode Off", false),
    ] {
        next(&mut peer, &thread, command);
        crate::common::wait_until(command, || resume(&mut peer, &thread)["switches"]["ultracode"] == on);
        let state = if on { "ultracode=on" } else { "ultracode=off" };
        assert!(next(&mut peer, &thread, "check").contains(state), "{command}");
    }
}

#[test]
fn a_typed_switch_waits_for_the_working_turn() {
    let steps = json!([{"step":"text","text":"Working"},{"step":"await_steer","timeout_ms":900}]);
    let claude = Claude::new(json!({"rules":[{"contains":"Work slowly","steps":steps}]}));
    let (_lever, mut peer) = claude.start();
    let start = json!({"op":"send","instance":"claude-code","model":"quick","cwd":claude.cwd(),"text":"one"});
    let (thread, _) = say(&mut peer, &start);
    for (command, id) in [("/fast on", "fast"), ("/effort ultracode on", "ultracode")] {
        ask_lever(&mut peer, json!({"op":"send","thread":thread,"text":"Work slowly"}));
        read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "Working");
        let typed = ask_lever(&mut peer, json!({"op":"send","thread":thread,"text":command}));
        assert_eq!(typed["reply"], "queued", "{command} {typed}");
        crate::common::wait_until(command, || resume(&mut peer, &thread)["switches"][id] == true);
        crate::common::wait_until(command, || resume(&mut peer, &thread)["working"] != true);
        assert!(
            next(&mut peer, &thread, "check").contains(&format!("{id}=on")),
            "{command}"
        );
    }
}

#[test]
fn a_refused_typed_switch_says_why_and_shows_what_is_in_force() {
    let claude = Claude::new(json!({"switch_error":"fast mode needs credits"}));
    let (_lever, mut peer) = claude.start();
    let start = json!({"op":"send","instance":"claude-code","model":"quick","cwd":claude.cwd(),"text":"one"});
    let (thread, _) = say(&mut peer, &start);
    let (_, events) = say(&mut peer, &json!({"op":"send","thread":thread,"text":"/fast on"}));
    let note = events.iter().find(|event| event["event"] == "note");
    let note = note.unwrap_or_else(|| panic!("{events:?}"));
    assert_eq!(
        note["text"],
        "Claude Code did not turn Fast on. Its reason: fast mode needs credits"
    );
    let record = resume(&mut peer, &thread);
    assert!(!record["switches"].to_string().contains("true"), "{record}");
}

#[test]
fn a_refused_typed_off_leaves_the_note_the_switch_and_the_next_turn_agreeing() {
    let claude = Claude::new(json!({"late_switch_off_error":"settings are managed"}));
    let (_lever, mut peer) = claude.start();
    offered(&mut peer, "claude-code");
    let start = json!({"op":"send","instance":"claude-code","model":"quick","switches":{"fast":true,"ultracode":true},"cwd":claude.cwd(),"text":"one"});
    let (thread, _) = say(&mut peer, &start);
    for (command, name) in [("/fast off", "Fast"), ("/effort ultracode off", "Ultracode")] {
        next(&mut peer, &thread, command);
        let note = read_until(&mut peer, |event| event["event"] == "note");
        let expected = format!("Claude Code did not turn {name} off. Its reason: settings are managed");
        assert_eq!(note["text"], expected);
        assert_eq!(
            resume(&mut peer, &thread)["switches"],
            json!({"fast":true,"ultracode":true}),
            "{command}"
        );
        assert!(next(&mut peer, &thread, "check").ends_with("fast=on ultracode=on"));
    }
}

#[test]
fn a_typed_off_refused_after_a_model_change_leaves_the_new_model_with_its_switches_off() {
    let offers =
        |id: &str| json!({"value":id,"supportsEffort":true,"supportedEffortLevels":LEVELS,"supportsFastMode":true});
    for (command, name) in [("/fast off", "Fast"), ("/effort ultracode off", "Ultracode")] {
        for picked in [&["other"][..], &["other", "quick"]] {
            let claude = Claude::new(json!({
                "models":[offers("quick"), offers("other")],
                "late_switch_off_error":"settings are managed",
                "late_switch_off_after_models":picked.len()
            }));
            let (_lever, mut peer) = claude.start();
            offered(&mut peer, "claude-code");
            let start = json!({"op":"send","instance":"claude-code","model":"quick","switches":{"fast":true,"ultracode":true},"cwd":claude.cwd(),"text":"one"});
            let (thread, events) = say(&mut peer, &start);
            assert!(text_of(&events).ends_with("fast=on ultracode=on"), "{events:?}");
            next(&mut peer, &thread, command);
            for model in picked {
                let set = ask_lever(&mut peer, json!({"op":"set-model","thread":thread,"model":model}));
                assert_eq!(set["reply"], "model-set", "{set}");
            }
            let note = format!("Claude Code did not turn {name} off. Its reason: settings are managed");
            crate::common::wait_until(&note, || resume(&mut peer, &thread).to_string().contains(&note));
            let off = json!({"fast":false,"ultracode":false});
            assert_eq!(resume(&mut peer, &thread)["switches"], off, "{command} {picked:?}");
            let (_, events) = say(&mut peer, &json!({"op":"send","thread":thread,"text":"check"}));
            let failed = events.last().unwrap();
            assert_eq!(failed["event"], "failed", "{command} {picked:?} {events:?}");
            assert!(failed.to_string().contains("settings are managed"), "{failed}");
            assert_eq!(resume(&mut peer, &thread)["switches"], off, "{command} {picked:?}");
        }
    }
}

#[test]
fn nothing_runs_on_a_new_model_while_the_session_will_not_turn_the_last_ones_switches_off() {
    let offers =
        |id: &str| json!({"value":id,"supportsEffort":true,"supportedEffortLevels":LEVELS,"supportsFastMode":true});
    for (at_once, by_message) in [(true, false), (true, true), (false, false), (false, true)] {
        let claude = Claude::new(json!({
            "models":[offers("quick"), offers("other")],
            "late_switch_off_error":"settings are managed",
            "refuses_switch_off_at_once":at_once
        }));
        let (_lever, mut peer) = claude.start();
        offered(&mut peer, "claude-code");
        let start = json!({"op":"send","instance":"claude-code","model":"quick","switches":{"fast":true,"ultracode":true},"cwd":claude.cwd(),"text":"one"});
        let (thread, events) = say(&mut peer, &start);
        assert!(text_of(&events).ends_with("fast=on ultracode=on"), "{events:?}");
        let off = json!({"fast":false,"ultracode":false});
        let mut change = |change: &Value| {
            if at_once {
                claude.change_refused_before_the_settings_are_read(&mut peer, change)
            } else if by_message {
                say(&mut peer, change).1
            } else {
                vec![ask_lever(&mut peer, change.clone())]
            }
        };
        let message = json!({"op":"send","thread":thread,"text":"check"});
        let events = if by_message {
            change(&json!({"op":"send","thread":thread,"model":"other","text":"check"}))
        } else {
            let set = change(&json!({"op":"set-model","thread":thread,"model":"other"}));
            assert_eq!(set.last().unwrap()["reply"], "model-set", "{set:?}");
            assert_eq!(resume(&mut peer, &thread)["switches"], off);
            say(&mut peer, &message).1
        };
        let failed = events.last().unwrap();
        assert_eq!(failed["event"], "failed", "{at_once} {by_message} {events:?}");
        assert!(failed.to_string().contains("settings are managed"), "{failed}");
        let record = resume(&mut peer, &thread);
        assert_eq!(record["model"], "other", "{record}");
        assert_eq!(record["switches"], off, "{at_once} {by_message}");
    }
}

#[test]
fn a_switch_that_would_not_turn_off_is_turned_off_when_its_model_comes_back() {
    let claude = Claude::new(json!({
        "late_switch_off_error":"settings are managed",
        "refuses_switch_off_at_once":true
    }));
    let (_lever, mut peer) = claude.start();
    offered(&mut peer, "claude-code");
    let mut message = json!({"op":"send","instance":"claude-code","cwd":claude.cwd(),"text":"check"});
    for (model, switch, runs) in [
        ("quick", "fast", "fast=on ultracode=off"),
        ("steady", "ultracode", "fast=off ultracode=on"),
        ("quick", "ultracode", "fast=off ultracode=on"),
    ] {
        message["model"] = json!(model);
        message["switches"] = json!({switch:true});
        let (thread, events) = say(&mut peer, &message);
        assert!(text_of(&events).ends_with(runs), "{model} {events:?}");
        message = json!({"op":"send","thread":thread,"text":"check"});
    }
}

#[test]
fn a_fast_that_would_not_turn_off_is_not_brought_up_on_a_model_without_it() {
    for ultracode in [false, true] {
        let claude = Claude::new(json!({
            "late_switch_off_error":"settings are managed",
            "refuses_switch_off_at_once":true
        }));
        let (_lever, mut peer) = claude.start();
        offered(&mut peer, "claude-code");
        let start = json!({"op":"send","instance":"claude-code","model":"quick","switches":{"fast":true},"cwd":claude.cwd(),"text":"one"});
        let (thread, _) = say(&mut peer, &start);
        let change =
            json!({"op":"send","thread":thread,"model":"steady","switches":{"ultracode":ultracode},"text":"two"});
        let (_, events) = say(&mut peer, &change);
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
        for _ in 0..3 {
            next(&mut peer, &thread, "check");
        }
        let record = resume(&mut peer, &thread).to_string();
        let told = |note: &str| record.matches(note).count();
        assert_eq!(told("Claude Code did not turn Fast off."), 1, "{ultracode} {record}");
        assert_eq!(told("Claude Code turned Fast off."), 0, "{ultracode} {record}");
    }
}

#[test]
fn a_message_that_changes_no_switch_goes_out_after_a_command_however_the_session_answers() {
    for more in [
        json!({"switch_error":"settings are managed"}),
        json!({"late_switch_off_error":"settings are managed"}),
        json!({"late_switch_off_error":"settings are managed","refuses_switch_off_at_once":true}),
    ] {
        for (command, asked) in [("/cost", 0), ("/fast off", 1), ("/effort ultracode off", 1)] {
            let steps = json!([
                {"step":"answer_switches","changes":[],"reads":["late-yes"]},
                {"step":"text","text":"Working"},
                {"step":"sleep_ms","ms":200}
            ]);
            let mut script = json!({"rules":[{"contains":"Work slowly","steps":steps}]});
            script
                .as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            let claude = Claude::new(script);
            let (_lever, mut peer) = claude.start();
            offered(&mut peer, "claude-code");
            let start = json!({"op":"send","instance":"claude-code","model":"quick","cwd":claude.cwd(),"text":"one"});
            let (thread, _) = say(&mut peer, &start);
            ask_lever(&mut peer, json!({"op":"send","thread":thread,"text":"Work slowly"}));
            read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "Working");
            for text in [command, "check"] {
                let taken = ask_lever(&mut peer, json!({"op":"send","thread":thread,"text":text}));
                assert_ne!(taken["reply"], "error", "{taken}");
            }
            let events = turn_events(&mut peer, &thread, 4);
            assert_eq!(
                text_of(&events),
                "quick effort= fast=off ultracode=off",
                "{more} {command} {events:?}"
            );
            let log = live_log_entries(&claude.dir.0.join("log"));
            let changes = log.iter().filter(|entry| entry["event"] == "apply_flag_settings");
            assert_eq!(changes.count(), asked, "{more} {command} {log:?}");
        }
    }
}

const UNREAD: [(&str, &str); 2] = [
    (
        "no",
        "Claude Code did not say which switches are on. Nothing was sent. Its reason: settings are managed",
    ),
    (
        "bare",
        "Claude Code did not say which switches are on. Nothing was sent.",
    ),
];

#[test]
fn a_model_whose_switches_cannot_be_read_gets_no_message_and_still_offers_them() {
    for (by_message, (read, unread)) in [true, false].into_iter().flat_map(|by| UNREAD.map(|read| (by, read))) {
        let steps = json!([{"step":"answer_switches","changes":["no"],"reads":[read]},{"step":"report_switches"}]);
        let claude = Claude::new(json!({"rules":[{"contains":"one","steps":steps}]}));
        let (_lever, mut peer) = claude.start();
        let offers = offered(&mut peer, "claude-code");
        let start = json!({"op":"send","instance":"claude-code","model":"steady","switches":{"ultracode":true},"cwd":claude.cwd(),"text":"one"});
        let (thread, events) = say(&mut peer, &start);
        assert!(text_of(&events).ends_with("ultracode=on"), "{events:?}");
        let mut message = json!({"op":"send","thread":thread,"text":"two"});
        if by_message {
            message["model"] = json!("quick");
            let (_, events) = say(&mut peer, &message);
            let failed = events.last().unwrap();
            assert_eq!(failed["event"], "failed", "{events:?}");
            assert_eq!(failed["message"], unread, "{failed}");
        } else {
            let set = ask_lever(&mut peer, json!({"op":"set-model","thread":thread,"model":"quick"}));
            assert_eq!(set["message"], unread, "{set}");
        }
        assert_eq!(offered(&mut peer, "claude-code"), offers);
        let (_, events) = say(&mut peer, &message);
        let runs = if by_message {
            "quick effort= fast=off ultracode=off"
        } else {
            "steady effort= fast=off ultracode=on"
        };
        assert_eq!(text_of(&events), runs, "{events:?}");
        let shown = resume(&mut peer, &thread)["switches"]["ultracode"] == true;
        assert_eq!(shown, !by_message);
    }
}

#[test]
fn a_session_whose_switches_cannot_be_read_gets_no_message() {
    for (read, unread) in UNREAD {
        let claude = Claude::new(json!({"settings_answers":[read]}));
        let (_lever, mut peer) = claude.start();
        let offers = offered(&mut peer, "claude-code");
        let of = |model: &str| offers.iter().find(|(id, _)| id == model).unwrap().1.clone();
        assert_eq!((of("steady"), of("quick").len()), (Vec::new(), 2));
        let start = json!({"op":"send","instance":"claude-code","model":"quick","cwd":claude.cwd(),"text":"one"});
        let (_, events) = say(&mut peer, &start);
        let failed = events.last().unwrap();
        assert_eq!(failed["event"], "failed", "{events:?}");
        assert_eq!(failed["message"], unread, "{failed}");
    }
}

#[test]
fn a_model_whose_switches_claude_code_never_gives_does_not_hold_its_thread() {
    for by_message in [false, true] {
        let steps = json!([
            {"step":"answer_switches","changes":[],"reads":["never"]},
            {"step":"report_switches"}
        ]);
        let claude = Claude::new(json!({"rules":[{"contains":"one","steps":steps}]}));
        let (lever, mut peer) = claude.start_with(&["--stop-timeout-ms", "500"]);
        offered(&mut peer, "claude-code");
        let start = json!({"op":"send","instance":"claude-code","model":"quick","effort":"high","switches":{"fast":true},"cwd":claude.cwd(),"text":"one"});
        let (thread, _) = say(&mut peer, &start);
        let unanswered = "did not answer a change of Model";
        if by_message {
            let change = json!({"op":"send","thread":thread,"model":"steady","text":"two"});
            let sent = ask_lever(&mut peer, change);
            assert_eq!(sent["reply"], "sent", "{sent}");
            wait_until("Lever asks for the Model", || {
                let log = live_log_entries(&claude.dir.0.join("log"));
                log.iter()
                    .any(|entry| entry["event"] == "set_model" && entry["model"] == "steady")
            });
            let stop = ask_lever(&mut peer, json!({"op":"stop","thread":thread}));
            assert_eq!(stop["reply"], "ok", "{stop}");
            let events = turn_events(&mut peer, &thread, sent["turn"].as_u64().unwrap());
            assert_eq!(events.last().unwrap()["event"], "stopped", "{events:?}");
            wait_until("the unanswered change to end", || lever.log_text().contains(unanswered));
        } else {
            let change = json!({"op":"set-model","thread":thread,"model":"steady"});
            let refused = ask_lever(&mut peer, change);
            assert_eq!(refused["code"], "harness-error", "{refused}");
            assert!(lever.log_text().contains(unanswered), "{}", lever.log_text());
        }
        let record = resume(&mut peer, &thread);
        assert_eq!(record["model"], "quick", "{record}");
        assert_eq!(record["switches"], json!({"fast":!by_message}), "{record}");
        let fast = if by_message { "off" } else { "on" };
        assert_eq!(
            next(&mut peer, &thread, "three"),
            format!("quick effort=high fast={fast} ultracode=off")
        );
    }
}

#[test]
fn a_change_of_fast_that_was_taken_is_not_made_again_when_the_read_behind_it_fails() {
    for (switch, asks_again) in [("fast", false), ("ultracode", true)] {
        let steps = json!([
            {"step":"answer_switches","changes":["yes", "no"],"reads":["no"]},
            {"step":"report_switches"}
        ]);
        let claude = Claude::new(json!({"rules":[{"contains":"one","steps":steps}]}));
        let (_lever, mut peer) = claude.start();
        offered(&mut peer, "claude-code");
        let start = json!({"op":"send","instance":"claude-code","model":"quick","switches":{switch:true},"cwd":claude.cwd(),"text":"one"});
        let (thread, _) = say(&mut peer, &start);
        let off = json!({"op":"send","thread":thread,"switches":{switch:false},"text":"two"});
        let (_, events) = say(&mut peer, &off);
        assert_eq!(events.last().unwrap()["message"], UNREAD[0].1, "{switch} {events:?}");
        let (_, events) = say(&mut peer, &json!({"op":"send","thread":thread,"text":"three"}));
        let ended = events.last().unwrap();
        if asks_again {
            assert_eq!(ended["message"], "settings are managed", "{switch} {events:?}");
        } else {
            assert_eq!(text_of(&events), "quick effort= fast=off ultracode=off", "{events:?}");
        }
    }
}

#[test]
fn a_resumed_session_that_cannot_change_its_model_leaves_every_model_its_name_and_switches() {
    let claude = Claude::new(json!({}));
    let start = json!({"op":"send","instance":"claude-code","model":"quick","cwd":claude.cwd(),"text":"one"});
    let (thread, models) = {
        let (_lever, mut peer) = claude.start();
        let models = offered(&mut peer, "claude-code");
        let (thread, _) = say(&mut peer, &start);
        (thread, models)
    };
    let mut script: Value = serde_json::from_slice(&std::fs::read(claude.dir.0.join("script.json")).unwrap()).unwrap();
    script["settings_answers"] = json!(["yes", "no"]);
    write_script(&claude.dir.0, &script);
    let (_lever, mut peer) = claude.start();
    let change = json!({"op":"send","thread":thread,"model":"steady","text":"two"});
    let (_, events) = say(&mut peer, &change);
    assert_eq!(events.last().unwrap()["message"], UNREAD[0].1, "{events:?}");
    assert_eq!(offered(&mut peer, "claude-code"), models);
    let mut fast = start;
    fast["switches"] = json!({"fast":true});
    assert_eq!(ask_lever(&mut peer, fast)["reply"], "sent");
}

#[test]
fn a_resumed_thread_on_a_full_id_the_person_added_can_choose_an_effort_and_switches() {
    let full_id = "claude-sonnet-4-6";
    let claude = Claude::new(json!({}));
    let mut settings: Value = serde_json::from_slice(&std::fs::read(&claude.settings).unwrap()).unwrap();
    settings["instances"][0]["models"] = json!({"added":[{"id":full_id,"name":"Added"}]});
    std::fs::write(&claude.settings, settings.to_string()).unwrap();
    let (thread, mut models) = {
        let (_lever, mut peer) = claude.start();
        let models = offered(&mut peer, "claude-code");
        let start = json!({"op":"send","instance":"claude-code","model":full_id,"cwd":claude.cwd(),"text":"one"});
        (say(&mut peer, &start).0, models)
    };
    let added = models.iter_mut().find(|(id, _)| id == full_id).unwrap();
    added.1 = vec!["fast".into(), "ultracode".into()];
    {
        let (_lever, mut peer) = claude.start();
        next(&mut peer, &thread, "two");
        assert_eq!(offered(&mut peer, "claude-code"), models);
        let choose = json!({"op":"send","thread":thread,"effort":"high","switches":{"fast":true},"text":"three"});
        let (_, events) = say(&mut peer, &choose);
        assert_eq!(text_of(&events), format!("{full_id} effort=high fast=on ultracode=off"));
    }
    let (_lever, mut peer) = claude.start();
    assert_eq!(
        next(&mut peer, &thread, "four"),
        format!("{full_id} effort=high fast=on ultracode=off")
    );
    assert_eq!(offered(&mut peer, "claude-code"), models);
}

#[test]
fn a_switch_typed_off_stays_off_for_the_next_message_however_late_the_answer() {
    for (command, id, runs) in [
        ("/fast off", "fast", "fast=off ultracode=on"),
        ("/effort ultracode off", "ultracode", "fast=on ultracode=off"),
    ] {
        for answer in ["yes", "late-yes"] {
            let steps = json!([{"step":"answer_switches","changes":[answer],"reads":[]},{"step":"report_switches"}]);
            let claude = Claude::new(json!({"rules":[{"contains":"one","steps":steps}]}));
            let (_lever, mut peer) = claude.start();
            offered(&mut peer, "claude-code");
            let start = json!({"op":"send","instance":"claude-code","model":"quick","switches":{"fast":true,"ultracode":true},"cwd":claude.cwd(),"text":"one"});
            let (thread, _) = say(&mut peer, &start);
            next(&mut peer, &thread, command);
            for _ in 0..2 {
                let said = next(&mut peer, &thread, "check");
                assert!(said.ends_with(runs), "{command} {answer} {said}");
                assert_eq!(resume(&mut peer, &thread)["switches"][id], false, "{command} {answer}");
            }
        }
    }
}

#[test]
fn no_turn_runs_with_a_switch_its_thread_does_not_show_whatever_is_answered_and_when() {
    let answers = ["yes", "no", "late-yes", "late-no"];
    let plans = answers.iter().chain(&["never"]).flat_map(|first| {
        let second = answers.iter().map(move |second| [*first, *second]);
        second.flat_map(|changes| ["yes", "no", "late-yes"].map(|read| (changes, read)))
    });
    let plans: Vec<_> = plans.collect();
    let named = |case: usize| format!("case {case:02}");
    let rules: Vec<_> = plans
        .iter()
        .enumerate()
        .map(|(case, (changes, read))| {
            json!({"contains":named(case),"steps":[
                {"step":"answer_switches","changes":changes,"reads":[read]},
                {"step":"report_switches"}
            ]})
        })
        .collect();
    let paths = [
        json!([{"model":"quick"}]),
        json!([{"model":"steady","switches":{"ultracode":true}}, {"model":"other","switches":{"ultracode":true}}]),
        json!([{"text":"/fast off"}]),
        json!([{"text":"/effort ultracode off"}, {"model":"quick","effort":"low"}]),
        json!([{"model":"steady"}, {"model":"quick","switches":{"fast":true}}]),
    ];
    let offers = |id: &str, fast: bool| json!({"value":id,"supportsEffort":true,"supportedEffortLevels":LEVELS,"supportsFastMode":fast});
    let claude = Claude::new(json!({
        "models":[offers("steady", false), offers("quick", true), offers("other", true)],
        "rules":rules
    }));
    let (lever, mut peer) = claude.start();
    offered(&mut peer, "claude-code");
    let run = |peer: &mut UnixStream, thread: &str, case: usize| {
        let path = &paths[case % paths.len()];
        let start = json!({"op":"send","thread":thread,"model":"other","switches":{"fast":true,"ultracode":true},"text":named(case)});
        let started = (0..5).any(|_| text_of(&say(peer, &start).1).ends_with("fast=on ultracode=on"));
        assert!(started, "{:?} {path}", plans[case]);
        let mut turn = |message: &Value| {
            let mut asked = json!({"op":"send","thread":thread,"text":"check"});
            asked
                .as_object_mut()
                .unwrap()
                .extend(message.as_object().unwrap().clone());
            let (_, events) = say(peer, &asked);
            let record = resume(peer, thread);
            let told = format!("{:?} {path} {message} {record} {events:?}", plans[case]);
            let ended = events.last().unwrap();
            if ended["event"] == "failed" {
                assert!(ended.to_string().contains("settings are managed"), "{told}");
                return false;
            }
            if asked["text"].as_str().unwrap().starts_with('/') {
                return false;
            }
            let runs = text_of(&events);
            ["fast", "ultracode"].iter().all(|id| {
                let (on, shown) = (runs.contains(&format!("{id}=on")), record["switches"][id] == true);
                assert!(!on || shown, "{told}");
                on == shown
            })
        };
        for message in path.as_array().unwrap() {
            turn(message);
        }
        assert!((0..5).any(|_| turn(&json!({}))), "{:?} {path}", plans[case]);
    };
    std::thread::scope(|scope| {
        for first in 0..8 {
            let (run, lever, cwd, cases) = (&run, &lever, claude.cwd(), plans.len());
            scope.spawn(move || {
                let mut peer = handshake(&lever.person);
                let start = json!({"op":"send","instance":"claude-code","cwd":cwd,"text":"check"});
                let (thread, _) = say(&mut peer, &start);
                (first..cases).step_by(8).for_each(|case| run(&mut peer, &thread, case));
            });
        }
    });
}

#[test]
fn a_switch_chosen_with_a_new_model_is_kept_when_the_session_refuses_to_turn_the_last_one_off() {
    for models in [&["steady", "quick"][..], &["quick", "steady", "quick"]] {
        let claude = Claude::new(json!({
            "late_switch_off_error":"settings are managed",
            "refuses_switch_off_at_once":true
        }));
        let (_lever, mut peer) = claude.start();
        offered(&mut peer, "claude-code");
        let mut message = json!({"op":"send","instance":"claude-code","cwd":claude.cwd(),"text":"check"});
        let (last, earlier) = models.split_last().unwrap();
        for model in earlier {
            message["model"] = json!(model);
            message["switches"] = json!({"ultracode":*model == "steady"});
            let (thread, events) = say(&mut peer, &message);
            assert_eq!(events.last().unwrap()["event"], "done", "{models:?} {events:?}");
            message = json!({"op":"send","thread":thread,"text":"check"});
        }
        message["model"] = json!(last);
        message["switches"] = json!({"fast":true});
        let events = claude.change_refused_before_the_settings_are_read(&mut peer, &message);
        let note = "Claude Code did not turn Ultracode off. Its reason: settings are managed";
        assert!(
            events.iter().any(|event| event["text"] == note),
            "{models:?} {events:?}"
        );
        assert!(
            text_of(&events).ends_with("fast=on ultracode=off"),
            "{models:?} {events:?}"
        );
        let thread = message["thread"].as_str().unwrap();
        let record = resume(&mut peer, thread);
        assert_eq!(record["model"], *last, "{record}");
        assert_eq!(record["switches"], json!({"fast":true,"ultracode":false}), "{models:?}");
        assert!(next(&mut peer, thread, "check").ends_with("fast=on ultracode=off"));
    }
}

#[test]
fn a_message_that_changes_the_model_shows_the_switches_it_runs_with_when_the_session_refuses_at_once() {
    let offers =
        |id: &str| json!({"value":id,"supportsEffort":true,"supportedEffortLevels":LEVELS,"supportsFastMode":true});
    let claude = Claude::new(json!({
        "models":[offers("quick"), offers("other")],
        "late_switch_off_error":"settings are managed",
        "refuses_switch_off_at_once":true
    }));
    let (_lever, mut peer) = claude.start();
    offered(&mut peer, "claude-code");
    let start = json!({"op":"send","instance":"claude-code","model":"quick","switches":{"fast":true,"ultracode":true},"cwd":claude.cwd(),"text":"one"});
    let (thread, events) = say(&mut peer, &start);
    assert!(text_of(&events).ends_with("fast=on ultracode=on"), "{events:?}");
    let change = json!({"op":"send","thread":thread,"model":"other","switches":{"fast":true},"text":"check"});
    let events = claude.change_refused_before_the_settings_are_read(&mut peer, &change);
    assert!(text_of(&events).ends_with("fast=on ultracode=off"), "{events:?}");
    assert_eq!(
        resume(&mut peer, &thread)["switches"],
        json!({"fast":true,"ultracode":false})
    );
}

#[test]
fn picking_the_model_a_thread_has_keeps_what_was_just_chosen() {
    let claude = Claude::new(json!({}));
    let (_lever, mut peer) = claude.start();
    let start =
        json!({"op":"send","instance":"claude-code","model":"quick","effort":"high","cwd":claude.cwd(),"text":"one"});
    let (thread, _) = say(&mut peer, &start);
    for (on, effort, runs) in [
        (true, "low", "quick effort=low fast=on ultracode=off"),
        (false, "high", "quick effort=high fast=off ultracode=off"),
    ] {
        switch(&mut peer, &thread, "fast", on);
        ask_lever(&mut peer, json!({"op":"set-effort","thread":thread,"effort":effort}));
        let set = ask_lever(&mut peer, json!({"op":"set-model","thread":thread,"model":"quick"}));
        assert_eq!(set["reply"], "model-set", "{set}");
        assert_eq!(resume(&mut peer, &thread)["switches"]["fast"], on);
        assert_eq!(next(&mut peer, &thread, "check"), runs);
    }
}

#[test]
fn an_older_client_starts_in_any_project_with_every_switch_off() {
    let claude = Claude::new(json!({}));
    let (_lever, mut peer) = claude.start();
    for (index, saved) in [
        json!({}),
        json!({"switches":{"ultracode":true}}),
        json!({"mode":"ask-first","switches":{"ultracode":true}}),
        json!({"instance":"claude-code","switches":{"ultracode":true}}),
        json!({"instance":"claude-code","model":"quick","effort":"high","switches":{"ultracode":true}}),
    ]
    .into_iter()
    .enumerate()
    {
        let book = claude.dir.0.join(format!("lever-home/Book{index}"));
        std::fs::create_dir_all(&book).unwrap();
        let project = ask_lever(&mut peer, json!({"op":"open-project","path":book}))["project"].clone();
        let models = json!({"op":"models","cwd":book});
        ask_lever(&mut peer, models.clone());
        if saved != json!({}) {
            let set = json!({"op":"set-project-start","project":project,"expected":{},"start":saved});
            let set = ask_lever(&mut peer, set);
            assert_eq!(set["reply"], "project-saved", "{saved} {set}");
        }
        let projects = ask_lever(&mut peer, json!({"op":"projects"}));
        let mut projects = projects["projects"].as_array().unwrap().iter();
        let listed = projects.find(|listed| listed["id"] == project).unwrap().get("start");
        let mut listed = listed.cloned().unwrap_or(json!({}));
        if listed != json!({}) {
            listed["instance"] = json!("claude-code");
        }
        let offered = ask_lever(&mut peer, models).get("project_start").cloned();
        let mut start = json!({"op":"send","cwd":book,"text":"one"});
        for seen in [None, Some(listed), Some(offered.unwrap_or(json!({})))] {
            if let Some(seen) = &seen {
                start["expected_start"] = seen.clone();
            }
            let (thread, events) = say(&mut peer, &start);
            assert!(
                text_of(&events).ends_with("fast=off ultracode=off"),
                "{saved} {seen:?} {events:?}"
            );
            assert!(resume(&mut peer, &thread).get("switches").is_none());
        }
        start["expected_start"] = json!({"instance":"claude-code","model":"steady"});
        assert_eq!(ask_lever(&mut peer, start)["code"], "project-error", "{saved}");
    }
}

#[test]
fn defaults_reach_new_threads_alone_and_a_project_goes_before_lever_settings() {
    let claude = Claude::new(json!({}));
    let (_lever, mut peer) = claude.start();
    let book = claude.dir.0.join("lever-home/Book");
    std::fs::create_dir_all(&book).unwrap();
    let project = ask_lever(&mut peer, json!({"op":"open-project","path":book}))["project"].clone();
    offered(&mut peer, "claude-code");
    let message = |text: &str| json!({"op":"send","instance":"claude-code","model":"quick","switches":{},"cwd":claude.cwd(),"text":text});
    let (before, _) = say(&mut peer, &message("before"));
    let global =
        json!({"instance":"claude-code","model":"quick","switches":{"fast":true,"ultracode":true,"unknown":true}});
    let saved = ask_lever(&mut peer, json!({"op":"set-new-thread","new_thread":global}));
    assert_eq!(saved["reply"], "new-thread", "{saved}");
    let sent = ask_lever(&mut peer, message("after"));
    assert_eq!(sent["switches"], json!({"fast":true,"ultracode":true}), "{sent}");
    let after = sent["thread"].as_str().unwrap();
    let events = turn_events(&mut peer, after, 1);
    assert!(text_of(&events).ends_with("fast=on ultracode=on"), "{events:?}");
    let sent = ask_lever(&mut peer, json!({"op":"send","thread":after,"text":"again"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert!(sent.get("switches").is_none(), "{sent}");
    turn_events(&mut peer, after, 2);
    assert!(next(&mut peer, &before, "still").ends_with("fast=off ultracode=off"));

    let start = json!({"instance":"claude-code","model":"quick","switches":{"ultracode":false}});
    let saved = ask_lever(
        &mut peer,
        json!({"op":"set-project-start","project":project,"expected":{},"start":start}),
    );
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    let mut in_project =
        json!({"op":"send","project":project,"cwd":book,"expected_start":start,"switches":{},"text":"book"});
    let (_, events) = say(&mut peer, &in_project);
    assert!(text_of(&events).ends_with("fast=on ultracode=off"), "{events:?}");
    let listed = ask_lever(&mut peer, json!({"op":"projects"}));
    assert_eq!(listed["projects"][0]["start_switches"], json!({"ultracode":false}));
    let seen_before_switches = listed["projects"][0]["start"].clone();
    assert_eq!(seen_before_switches, json!({"instance":"claude-code","model":"quick"}));
    in_project["expected_start"] = seen_before_switches;
    let refused = ask_lever(&mut peer, in_project.clone());
    assert_eq!(refused["reply"], "error", "{refused}");
    for mut older in [in_project.clone(), message("older")] {
        older.as_object_mut().unwrap().remove("switches");
        let (thread, events) = say(&mut peer, &older);
        assert!(text_of(&events).ends_with("fast=off ultracode=off"), "{events:?}");
        assert!(resume(&mut peer, &thread).get("switches").is_none());
    }
    let mut older = json!({"op":"launch-thread","plain_talk":true,"instance":"claude-code","model":"quick",
        "mode":"full-access","message":"older","request_id":"older"});
    for (switches, expected) in [(None, false), (Some(json!({})), true)] {
        if let Some(switches) = switches {
            older["switches"] = switches;
            older["request_id"] = json!("newer");
        }
        let launched = ask_lever(&mut peer, older.clone());
        assert_eq!(launched["reply"], "thread-launched", "{launched}");
        let on = expected.then(|| json!({"fast":true,"ultracode":true}));
        assert_eq!(launched.get("switches"), on.as_ref(), "{launched}");
        let record = resume(&mut peer, launched["thread_id"].as_str().unwrap());
        assert_eq!(record["switches"]["ultracode"] == true, expected, "{record}");
    }
    older["switches"] = json!({"fast":true});
    older["no_default_switches"] = json!(true);
    older["request_id"] = json!("alone");
    let launched = ask_lever(&mut peer, older.clone());
    assert_eq!(launched["switches"], json!({"fast":true}), "{launched}");
    let defaults = json!({"instance":"claude-code","model":"quick","switches":{"ultracode":false}});
    ask_lever(&mut peer, json!({"op":"set-new-thread","new_thread":defaults}));
    let again = ask_lever(&mut peer, older);
    assert_eq!(again["thread_id"], launched["thread_id"], "{again}");
    ask_lever(&mut peer, json!({"op":"set-new-thread","new_thread":global}));
    in_project["expected_start"] = start;
    in_project["switches"] = json!({"fast":false});
    let (_, events) = say(&mut peer, &in_project);
    assert!(text_of(&events).ends_with("fast=off ultracode=off"), "{events:?}");
    let (_, events) = say(
        &mut peer,
        &json!({"op":"send","instance":"claude-code","model":"steady","switches":{},"cwd":claude.cwd(),"text":"other Model"}),
    );
    assert!(text_of(&events).ends_with("fast=off ultracode=off"), "{events:?}");
}

#[test]
fn a_default_a_models_unread_switches_may_have_starts_on_unless_the_first_message_says_off() {
    let cases = [
        ("extra", json!({}), "ultracode=on", json!(["ultracode"])),
        (
            "extra",
            json!({"ultracode":false}),
            "ultracode=off",
            json!(["ultracode"]),
        ),
        ("bare", json!({}), "ultracode=off", json!([])),
    ];
    for ((model, asked, runs, read), launches) in cases.iter().flat_map(|case| [(case, false), (case, true)]) {
        let claude = Claude::new(json!({"models":[
            {"value":"steady","supportsEffort":true,"supportedEffortLevels":LEVELS},
            {"value":"extra","unlisted":true,"supportsEffort":true,"supportedEffortLevels":LEVELS},
            {"value":"bare","unlisted":true,"supportsEffort":true,"supportedEffortLevels":["low"]}
        ]}));
        let mut settings: Value = serde_json::from_slice(&std::fs::read(&claude.settings).unwrap()).unwrap();
        settings["instances"][0]["models"] = json!({"added":[{"id":model,"name":"Added"}]});
        settings["new_thread"] = json!({"instance":"claude-code","model":model,"switches":{"ultracode":true}});
        std::fs::write(&claude.settings, settings.to_string()).unwrap();
        std::fs::create_dir_all(claude.dir.0.join("lever-home")).unwrap();
        let (_lever, mut peer) = claude.start();
        let listed = |peer: &mut UnixStream, model: &str| {
            let offer = ask_lever(peer, json!({"op":"models","instance":"claude-code","cwd":claude.cwd()}));
            let mut models = offer["models"].as_array().unwrap().iter();
            let found = models.find(|listed| listed["id"] == model).unwrap();
            let switches = found.get("switches")?.as_array().unwrap().iter();
            Some(switches.map(|switch| switch["id"].clone()).collect::<Value>())
        };
        assert_eq!(listed(&mut peer, "steady"), Some(json!(["ultracode"])));
        assert_eq!(listed(&mut peer, model), None);
        let mut start = json!({"op":"send","cwd":claude.cwd(),"switches":asked,"text":"one"});
        if launches {
            start = json!({"op":"launch-thread","plain_talk":true,"mode":"full-access","switches":asked,"message":"one","request_id":"one"});
        }
        let started = ask_lever(&mut peer, start);
        let thread = started["thread"].as_str().or(started["thread_id"].as_str());
        let thread = thread.unwrap_or_else(|| panic!("{model} {asked}: {started}"));
        crate::common::wait_until("the first turn to end", || {
            resume(&mut peer, thread)["turns"][0]["state"] == "done"
        });
        let record = resume(&mut peer, thread);
        assert!(record["turns"].to_string().contains(runs), "{model} {asked}: {record}");
        assert_eq!(record["model"], *model);
        assert_eq!(
            record["switches"]["ultracode"] == true,
            *runs == "ultracode=on",
            "{record}"
        );
        assert_eq!(listed(&mut peer, model).as_ref(), Some(read));
    }
}

#[test]
fn work_a_thread_hands_out_starts_with_its_switches_off() {
    let claude = Claude::new(json!({"version":"2.1.345"}));
    let (_lever, mut peer) = claude.start();
    let (parent, _) = say(
        &mut peer,
        &json!({"op":"send","instance":"claude-code","model":"quick","mode":"full-access","switches":{},"cwd":claude.cwd(),"text":"one"}),
    );
    switch(&mut peer, &parent, "ultracode", true);
    assert!(next(&mut peer, &parent, "two").ends_with("ultracode=on"));
    let log = claude.dir.0.join("log");
    let before = live_log_entries(&log).len();
    let receipt = ask_lever(
        &mut peer,
        json!({"op":"delegate","thread":parent,"turn":2,"key":"look","assignments":[
            {"instance":"claude-code","model":"quick","effort":"high","brief":"Read it","access":"files-only"}]}),
    );
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    let task = read_until(&mut peer, |v| v["event"] == "task" && v["task"]["ended"].is_number());
    let record = resume(&mut peer, child);
    assert_eq!(task["task"]["state"], "done", "{task} {record}");
    assert!(record.get("switches").is_none(), "{record}");
    for request in [
        json!({"op":"send","thread":child,"switches":{"fast":true},"text":"Again"}),
        json!({"op":"set-switch","thread":child,"switch":"fast","on":true}),
    ] {
        assert_eq!(ask_lever(&mut peer, request.clone())["reply"], "error", "{request}");
    }
    assert!(resume(&mut peer, child).get("switches").is_none());
    let set = live_log_entries(&log)
        .into_iter()
        .skip(before)
        .filter(|entry| entry["event"] == "apply_flag_settings")
        .collect::<Vec<_>>();
    assert!(set.is_empty(), "{set:?}");
}

#[test]
fn codex_runs_at_the_speed_the_switch_shows_whatever_its_own_settings_say() {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("configured-tier"), "fast").unwrap();
    std::fs::write(dir.0.join("full"), "").unwrap();
    let lever = codex::start(&dir.0);
    let mut peer = handshake(&lever.person);
    wait_for_instance_state(&mut peer, "fixture", "signed-in");
    let models = offered(&mut peer, "fixture");
    let start = json!({"op":"send","cwd":"/tmp","instance":"fixture","text":"Which speed?"});
    let (thread, events) = say(&mut peer, &start);
    assert_eq!(text_of(&events), "None");
    assert!(resume(&mut peer, &thread).get("switches").is_none());
    switch(&mut peer, &thread, "fast", true);
    assert_eq!(next(&mut peer, &thread, "Which speed?"), "priority");
    let receipt = ask_lever(
        &mut peer,
        json!({"op":"delegate","thread":thread,"turn":2,"key":"look","assignments":[
            {"instance":"fixture","model":"fixture","effort":"high","brief":"Read it","access":"commands"}]}),
    );
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    read_until(&mut peer, |v| v["event"] == "task" && v["task"]["ended"].is_number());
    assert_eq!(std::fs::read_to_string(dir.0.join("review-tier")).unwrap(), "None");
    assert_eq!(offered(&mut peer, "fixture"), models);
    crate::common::wait_until("the parent to take the review", || {
        resume(&mut peer, &thread)["working"] != true
    });
    let again = switch(&mut peer, &thread, "fast", true);
    assert_eq!(again["reply"], "switches-set", "{again}");
    std::fs::write(dir.0.join("configured-tier"), "flex").unwrap();
    let (_, events) = say(&mut peer, &start);
    assert_eq!(text_of(&events), "as configured");
}

#[test]
fn a_codex_model_change_never_turns_fast_on() {
    let dir = TempDir::new();
    for (file, text) in [("configured-tier", "fast"), ("full", ""), ("second-model", "")] {
        std::fs::write(dir.0.join(file), text).unwrap();
    }
    let lever = codex::start(&dir.0);
    let mut peer = handshake(&lever.person);
    wait_for_instance_state(&mut peer, "fixture", "signed-in");
    offered(&mut peer, "fixture");
    let start = json!({"op":"send","cwd":"/tmp","instance":"fixture","model":"basic","text":"Which speed?"});
    let (thread, _) = say(&mut peer, &start);
    let set = ask_lever(&mut peer, json!({"op":"set-model","thread":thread,"model":"fixture"}));
    assert_eq!(set["reply"], "model-set", "{set}");
    assert_eq!(next(&mut peer, &thread, "Which speed?"), "None");
    let record = resume(&mut peer, &thread);
    assert!(!record["switches"].to_string().contains("true"), "{record}");
}

#[test]
fn codex_fast_is_one_setting_for_the_command_and_the_switch() {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("second-model"), "").unwrap();
    let thread = {
        let lever = codex::start(&dir.0);
        let mut peer = handshake(&lever.person);
        assert_eq!(
            offered(&mut peer, "fixture"),
            [("fixture".into(), vec!["fast".into()]), ("basic".into(), Vec::new())]
        );
        let (thread, events) = say(
            &mut peer,
            &json!({"op":"send","cwd":"/tmp","instance":"fixture","text":"Which speed?"}),
        );
        assert_eq!(text_of(&events), "as configured");
        switch(&mut peer, &thread, "fast", true);
        ask_lever(&mut peer, json!({"op":"set-model","thread":thread,"model":"fixture"}));
        assert_eq!(next(&mut peer, &thread, "Which speed?"), "priority");
        let commands = ask_lever(&mut peer, json!({"op":"commands","thread":thread}));
        assert!(commands.to_string().contains("Fast on"), "{commands}");
        ask_lever(&mut peer, json!({"op":"send","thread":thread,"text":"Which change?"}));
        let asked = read_until(&mut peer, |v| v["event"] == "request");
        let typed = ask_lever(&mut peer, json!({"op":"send","thread":thread,"text":"/FAST off"}));
        assert_eq!(typed["reply"], "queued", "{typed}");
        let answer = json!({"op":"answer","thread":thread,"request":asked["request"],"answer":"reply","responses":{"part":"Recovery"}});
        assert_eq!(ask_lever(&mut peer, answer)["reply"], "ok");
        crate::common::wait_until("the typed command to change the switch", || {
            resume(&mut peer, &thread)["switches"]["fast"] == false
        });
        crate::common::wait_until("the turn to end", || resume(&mut peer, &thread)["working"] != true);
        for (typed, on, speed) in [
            ("/fast off", false, "None"),
            ("/fast", true, "priority"),
            ("/FAST Off", false, "None"),
            ("/FaSt ON", true, "priority"),
        ] {
            next(&mut peer, &thread, typed);
            assert_eq!(resume(&mut peer, &thread)["switches"]["fast"], on, "{typed}");
            assert_eq!(next(&mut peer, &thread, "Which speed?"), speed, "{typed}");
        }
        thread
    };
    let lever = codex::start(&dir.0);
    let mut peer = handshake(&lever.person);
    assert_eq!(next(&mut peer, &thread, "Which speed?"), "priority");
    ask_lever(&mut peer, json!({"op":"set-model","thread":thread,"model":"basic"}));
    assert!(resume(&mut peer, &thread).get("switches").is_none());
    next(&mut peer, &thread, "Which speed?");
    ask_lever(&mut peer, json!({"op":"set-model","thread":thread,"model":"fixture"}));
    assert_eq!(next(&mut peer, &thread, "Which speed?"), "None");
}

#[test]
fn a_codex_that_no_longer_changes_its_speed_loses_the_switch_and_runs_at_standard_speed() {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("unsupported"), "thread/settings/update\n").unwrap();
    let lever = codex::start(&dir.0);
    let mut peer = handshake(&lever.person);
    offered(&mut peer, "fixture");
    let (thread, _) = say(
        &mut peer,
        &json!({"op":"send","cwd":"/tmp","instance":"fixture","text":"Which speed?"}),
    );
    assert_eq!(switch(&mut peer, &thread, "fast", true)["reply"], "switches-set");
    assert_eq!(next(&mut peer, &thread, "Which speed?"), "priority");
    let (_, events) = say(&mut peer, &json!({"op":"send","thread":thread,"text":"/fast off"}));
    assert!(
        format!("{events:?}").contains("Lever cannot use Fast with this Codex version."),
        "{events:?}"
    );
    assert!(resume(&mut peer, &thread).get("switches").is_none());
    assert_eq!(switch(&mut peer, &thread, "fast", true)["code"], "invalid-switch");
    assert_eq!(next(&mut peer, &thread, "Which speed?"), "None");
}

#[test]
fn the_status_for_paired_devices_marks_each_harness_as_the_status_for_the_drawer_does() {
    let claude = Claude::new(json!({}));
    let (_lever, mut peer) = claude.start();
    let status = ask_lever(&mut peer, json!({"op":"status"}));
    let remote = ask_lever(&mut peer, json!({"op":"remote-status"}));
    assert_eq!(remote["harnesses"], status["harnesses"]);
    assert_eq!(remote["harnesses"][0]["id"], "claude-code");
    assert_eq!(remote["harnesses"][0]["kind"], "claude-code");
    assert!(remote["harnesses"][0]["accent"].as_str().unwrap().starts_with('#'));
}
