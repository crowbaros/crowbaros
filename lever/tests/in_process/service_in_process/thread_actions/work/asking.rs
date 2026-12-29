use super::groups::open_on;
use super::*;
use crowbar_lever::service::Effects;
use crowbar_lever::settings::{LeverSettings, SettingsManager};

pub(super) const FULL: &str = "full-access";
pub(super) const READS: &str = "read-only+never";
pub(super) const WORKSPACE: &str = "workspace-write";
pub(super) const UNMATCHED: &str =
    "Lever can’t match this harness to the parent’s access, so this delegate can only read.";
const CARD: &str = "Give this work to another thread?";
pub(super) const CHILDREN: [(&str, &str, &str); 5] = [
    ("claude", "claude-code", "sonnet"),
    ("codex", "codex", "gpt"),
    ("opencode", "opencode", "opencode/sample-free"),
    ("antigravity", "antigravity", "gemini-4-neon"),
    ("acp", "acp", "sample"),
];

impl Working {
    pub(super) fn restart_with_every_harness(self, parent: HarnessKind) -> Self {
        self.restart_as(|store, harness, fulcrum, dir, log| {
            serve_fleet(parent, store, harness, fulcrum.sock.clone(), &dir.0, log)
        })
    }
}

pub(super) fn fleet(parent: HarnessKind, mode: &str) -> Pair {
    let mut pair = Pair::build(mode, None, |store, harness, fulcrum, dir, log| {
        serve_fleet(parent, store, harness, fulcrum.sock.clone(), &dir.0, log)
    });
    pair.harness.send_models_to_the_asker();
    for (id, _, model) in CHILDREN {
        offer_model(&mut pair, id, model);
    }
    offer_model(&mut pair, "fake", MODEL);
    pair.harness.take_calls();
    pair
}

pub(super) fn serve_fleet(
    parent: HarnessKind,
    store: Store,
    harness: &FakeHarnessHandle,
    fulcrum: PathBuf,
    dir: &std::path::Path,
    log: &mut Log,
) -> Service {
    let mut instances = vec![json!({"id":"fake","name":"Fake","kind":parent,"program":"fake-harness"})];
    for (id, kind, _) in CHILDREN {
        let mut instance = json!({"id":id,"name":id,"kind":kind,"program":kind});
        if id == "claude" {
            instance["config_dir"] = json!(dir.join("no-claude"));
        }
        if id == "opencode" {
            instance["args"] = json!(["acp"]);
            instance["free_hosted_models"] = json!(true);
        }
        instances.push(instance);
    }
    let settings = LeverSettings {
        instances: serde_json::from_value(json!(instances)).unwrap(),
        ..Default::default()
    };
    let mut service = Service::with_settings(
        store,
        SettingsManager::in_memory(settings),
        Box::new(harness.factory()),
        Box::new(catalog::Version("9.0.0")),
        crowbar_lever::keyring::MemoryKeyring::unlocked(),
        Some(fulcrum),
        dir.join("tool.sock"),
        DEFAULT_IDLE_TIMEOUT,
        LIMIT,
        DEFAULT_WAKE_QUIET,
        DEFAULT_DISCOVERY_DEBOUNCE,
    );
    catalog::settle_instances(&mut service, log);
    service
}

pub(super) fn offer_model(pair: &mut Pair, instance: &str, model: &str) {
    let read = json!({"op":"models","instance":instance,"cwd":pair.project});
    pair.service.handle_request(3, true, false, &read, &mut pair.log);
    let answered = models_answered(pair, model, &[]).replies;
    if answered.iter().all(|reply| reply.peer_id != 3) {
        let offered = project_reply(&mut pair.service, &mut pair.log, 3);
        assert_eq!(offered["reply"], "models", "{offered}");
    }
}

pub(super) fn answer_models(pair: &mut Pair, model: &str) {
    models_answered(pair, model, &[]);
}

pub(super) fn answer_models_without(pair: &mut Pair, model: &str, forbidden: &[&str]) {
    models_answered(pair, model, forbidden);
}

fn models_answered(pair: &mut Pair, model: &str, forbidden: &[&str]) -> Effects {
    let first = pair.wait_for(|c| matches!(c, RecordedCall::Spawn { .. } | RecordedCall::ProbeModels { .. }));
    let probe = match first {
        RecordedCall::Spawn { .. } => {
            pair.selected(HarnessEvent::Initialized);
            pair.wait_for(|c| matches!(c, RecordedCall::ProbeModels { .. }))
        }
        other => other,
    };
    let RecordedCall::ProbeModels { cwd, .. } = probe else {
        unreachable!()
    };
    let mut catalog = one_model_catalog(model);
    catalog.modes = ["ask-first", FULL, "plan", WORKSPACE, "workspace-write+network"]
        .map(str::to_owned)
        .into();
    catalog.forbidden = forbidden.iter().map(|&mode| mode.to_owned()).collect();
    let high = EffortOption {
        id: "high".into(),
        name: "High".into(),
    };
    catalog.efforts.insert(model.into(), vec![high]);
    pair.harness.push_event(HarnessEvent::ModelsProbed {
        cwd,
        result: Ok(catalog),
    });
    pair.service.on_harness_readable(&mut pair.log)
}

pub(super) fn assign(instance: &str) -> Value {
    let model = CHILDREN
        .iter()
        .find(|(id, ..)| *id == instance)
        .map_or(MODEL, |(_, _, model)| model);
    json!({"instance":instance,"model":model,"effort":"high","brief":format!("Check with {instance}.")})
}

pub(super) fn with(instance: &str, fields: &Value) -> Value {
    let mut assignment = assign(instance);
    for (field, value) in fields.as_object().unwrap() {
        assignment[field] = value.clone();
    }
    assignment
}

pub(super) fn asks(instance: &str, access: &str) -> Value {
    with(instance, &json!({"access":access}))
}

pub(super) fn request(key: &str, assignments: &[Value]) -> Value {
    json!({"key":key,"assignments":assignments})
}

enum Answer {
    Card(Value),
    Reply(Value),
}

fn give_work(pair: &mut Pair, arguments: Value) -> Answer {
    let call = tool(pair, "main", "delegate", arguments);
    let outcome = pair
        .service
        .handle_request_from(TOOL, false, true, Some(pair.peer), &call, &mut pair.log);
    let card = outcome
        .broadcasts
        .into_iter()
        .find(|event| event.message["event"] == "request");
    match card {
        Some(card) => Answer::Card(card.message),
        None => Answer::Reply(outcome.reply.unwrap_or_else(|| pair.next())),
    }
}

fn reply(pair: &mut Pair, arguments: Value) -> Value {
    match give_work(pair, arguments) {
        Answer::Reply(reply) => reply,
        Answer::Card(card) => panic!("unexpected card: {card}"),
    }
}

fn card(pair: &mut Pair, arguments: Value) -> Value {
    match give_work(pair, arguments) {
        Answer::Card(card) => card,
        Answer::Reply(reply) => panic!("no card: {reply}"),
    }
}

pub(super) fn receipt(reply: &Value) -> Value {
    assert_eq!(reply["ok"], true, "{reply}");
    let receipt: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    receipt
}

fn tasks(pair: &Pair) -> i64 {
    let count = "SELECT count(*) FROM tasks";
    pair.db.query_row(count, [], |row| row.get(0)).unwrap()
}

pub(super) fn by_person(pair: &mut Pair, request: &Value) -> Value {
    pair.service
        .handle_request(PERSON, true, false, request, &mut pair.log)
        .reply
        .unwrap_or_else(|| project_reply(&mut pair.service, &mut pair.log, PERSON))
}

fn targets(pair: &mut Pair) -> Vec<Value> {
    let query = json!({"op":"delegate-targets","thread":pair.caller});
    let listed = by_person(pair, &query);
    assert_eq!(listed["reply"], "delegate-targets", "{listed}");
    listed["targets"].as_array().unwrap().clone()
}

#[test]
fn the_list_names_the_access_its_parent_has_now() {
    for (kind, mode, planning) in [
        (HarnessKind::Codex, "unrestricted", READS),
        (HarnessKind::Codex, WORKSPACE, "read-only"),
        (HarnessKind::ClaudeCode, FULL, "plan"),
    ] {
        let mut working = parent_on(kind, mode);
        let query = json!({"op":"delegate-targets","thread":working.parent});
        for plans in [false, true, false] {
            working.pair.harness.set_planning(&working.parent, plans);
            let listed = by_person(&mut working.pair, &query);
            let now = if plans { planning } else { mode };
            assert_eq!(listed["parent_mode"], now, "{kind:?} {listed}");
            let targets = listed["targets"].as_array().unwrap();
            let own = targets.iter().find(|target| target["instance"] == "fake").unwrap();
            assert_eq!((&own["access"], &own["mode"]), (&json!("parent"), &json!(now)), "{own}");
            let other = targets.iter().find(|target| target["instance"] == "opencode").unwrap();
            let matched = !plans && mode != WORKSPACE;
            assert_eq!(other["access"] == "parent", matched, "{kind:?} {other}");
            assert_eq!(other.get("why").is_none(), matched, "{kind:?} {other}");
        }
    }
}

#[test]
fn the_list_shows_what_a_delegate_on_each_harness_really_gets_and_why_it_is_less() {
    let limits = |id: &str| match id {
        "codex" => json!(["commands"]),
        "acp" => json!([]),
        _ => json!(["files-only"]),
    };
    for kind in [
        HarnessKind::ClaudeCode,
        HarnessKind::OpenCode,
        HarnessKind::Antigravity,
        HarnessKind::Acp,
    ] {
        for mode in [FULL, "ask-first", "plan"] {
            let mut pair = fleet(kind, mode);
            for target in targets(&mut pair) {
                let id = target["instance"].as_str().unwrap();
                let case = format!("{kind:?} {mode} {target}");
                let child: HarnessKind = CHILDREN
                    .iter()
                    .find(|(child, ..)| *child == id)
                    .map_or(kind, |(_, child, _)| serde_json::from_value(json!(child)).unwrap());
                let same = id == "fake" || child == kind && kind != HarnessKind::Acp;
                let shown = |field: &str| target[field].as_str().unwrap_or_default().to_owned();
                if same || mode == FULL {
                    let expected = if same || child != HarnessKind::Codex {
                        mode
                    } else {
                        "unrestricted"
                    };
                    assert_eq!(
                        (shown("status"), shown("access")),
                        ("available".into(), "parent".into()),
                        "{case}"
                    );
                    assert_eq!(shown("mode"), expected, "{case}");
                    assert!(target.get("why").is_none(), "{case}");
                    let allows = if mode == "plan" {
                        "Can read files but not"
                    } else {
                        "Can change files"
                    };
                    assert!(shown("allows").starts_with(allows), "{case}");
                    assert_eq!(target["messages"], child != HarnessKind::Acp, "{case}");
                } else if child == HarnessKind::Acp {
                    assert_ne!(shown("status"), "available", "{case}");
                    assert!(shown("detail").starts_with(UNMATCHED), "{case}");
                    assert!(target.get("access").is_none(), "{case}");
                } else {
                    let access = limits(id)[0].as_str().unwrap().to_owned();
                    assert_eq!(
                        (shown("status"), shown("access")),
                        ("available".into(), access),
                        "{case}"
                    );
                    assert_eq!(
                        (shown("mode"), shown("why")),
                        (READS.into(), UNMATCHED.into()),
                        "{case}"
                    );
                }
                if id != "fake" && shown("status") == "available" {
                    assert_eq!(target["read_only"]["access"], limits(id), "{case}");
                }
            }
        }
    }
}

#[test]
fn one_card_shows_when_a_delegate_gets_less_or_could_act_for_a_parent_that_must_ask() {
    let ask = Some(CARD);
    for (mode, assignments, title, says) in [
        (FULL, vec![assign("codex")], None, vec![]),
        (FULL, vec![asks("codex", "commands")], None, vec![]),
        (FULL, vec![assign("codex"), asks("claude", "files-only")], None, vec![]),
        ("ask-first", vec![asks("claude", "files-only")], None, vec![]),
        (
            "ask-first",
            vec![asks("codex", "commands")],
            ask,
            vec!["Access: Read-only commands"],
        ),
        ("ask-first", vec![assign("fake")], ask, vec!["Access: Ask first"]),
        (
            "ask-first",
            vec![asks("fake", "parent")],
            ask,
            vec!["Access: Ask first"],
        ),
        (
            "ask-first",
            vec![assign("codex")],
            ask,
            vec!["Access: Read-only commands", UNMATCHED],
        ),
        (
            "ask-first",
            vec![assign("claude")],
            ask,
            vec!["Access: Files only", UNMATCHED],
        ),
        ("plan", vec![assign("fake")], ask, vec!["Access: Plan"]),
        (
            "ask-first",
            vec![asks("claude", "files-only"), assign("fake"), asks("codex", "parent")],
            Some("Give this work to 2 threads?"),
            vec![
                "1. claude",
                "Access: Files only",
                "2. Fake",
                "Access: Ask first",
                "3. codex",
                "Won’t start: This assignment needs the parent’s access",
            ],
        ),
    ] {
        let mut pair = fleet(HarnessKind::OpenCode, mode);
        let arguments = request("one", &assignments);
        match (give_work(&mut pair, arguments.clone()), title) {
            (Answer::Reply(reply), None) => {
                receipt(&reply);
            }
            (Answer::Card(card), Some(title)) => {
                assert_eq!(card["title"], title, "{arguments}");
                assert_eq!(tasks(&pair), 0);
                let detail = card["detail"].as_str().unwrap();
                for part in says {
                    assert!(detail.contains(part), "{part}: {detail}");
                }
                assert!(detail.contains(pair.project.to_str().unwrap()), "{detail}");
            }
            (Answer::Card(card), None) => panic!("{mode} {arguments}: {card}"),
            (Answer::Reply(reply), Some(_)) => panic!("{mode} {arguments}: {reply}"),
        }
    }
}

#[test]
fn the_card_holds_all_that_the_delegate_will_be_told_and_no_harness_asks_a_second_time() {
    let mut pair = fleet(HarnessKind::OpenCode, "ask-first");
    pair.harness.require_bridge_confirmation();
    let told = with(
        "fake",
        &json!({"context":"The sample has twelve pears.","done_when":"The count matches.","stop_when":"Stop before pushing.",
            "files":["src/count.rs"]}),
    );
    let mut arguments = request("told", &[told]);
    arguments["messages"] = json!(true);
    let shown = card(&mut pair, arguments);
    let read = json!({"op":"decisions","version":1});
    let list = pair
        .service
        .handle_request(8, true, false, &read, &mut pair.log)
        .reply
        .unwrap();
    let [item] = list["decisions"].as_array().unwrap().as_slice() else {
        panic!("one assignment card")
    };
    assert_eq!(item["link"]["target"]["id"], shown["request"]);
    assert_eq!(item["reason"], "assignment");
    for detail in [
        "Check with fake.",
        "twelve pears",
        "count matches",
        "before pushing",
        "src/count.rs",
    ] {
        assert!(!list.to_string().contains(detail));
    }
    let detail = shown["detail"].as_str().unwrap();
    for part in [
        "Fake · example · high",
        "This delegate can exchange messages with this thread.",
        "Check with fake.",
        "Context: The sample has twelve pears.",
        "Done when: The count matches.",
        "Stop when: Stop before pushing.",
        "Expected to change: src/count.rs",
    ] {
        assert!(detail.contains(part), "{part}: {detail}");
    }
    receipt(&reply(&mut pair, request("quiet", &[asks("claude", "files-only")])));
    let long = with("fake", &json!({"brief":"x".repeat(16 * 1024)}));
    let refused_long = reply(&mut pair, request("long", &[long]));
    refused(&refused_long, "Shorten the briefs");
}

#[test]
fn an_answer_covers_only_the_access_its_card_showed() {
    for (kind, from, to, says) in [
        (HarnessKind::OpenCode, "ask-first", FULL, "Access: Ask first\n"),
        (HarnessKind::OpenCode, FULL, "ask-first", "Access: Full access\n"),
        (
            HarnessKind::Codex,
            WORKSPACE,
            "workspace-write+never+network",
            "Access: Workspace write\nCan run commands and write in the workspace and /tmp and $TMPDIR. \
             Network restricted. Can ask you for more access.",
        ),
        (
            HarnessKind::Codex,
            "workspace-write+never+network",
            WORKSPACE,
            "Access: Workspace write + network · no requests\n",
        ),
        (
            HarnessKind::Codex,
            READS,
            "read-only+never+automatic",
            "Access: Read only · no requests\n",
        ),
    ] {
        let mut working = parent_on(kind, from);
        ask_before(&mut working.pair);
        let shown = card(&mut working.pair, request("one", &[assign("fake")]));
        let detail = shown["detail"].as_str().unwrap();
        assert!(detail.contains(says), "{says}: {detail}");
        parent_reports(&mut working, kind, to);
        assert_eq!(working.pair.answer(&shown, "once")["reply"], "ok");
        refused(&working.pair.next(), "changed after the person allowed it");
        assert_eq!(tasks(&working.pair), 0, "{from} {to}");
    }
}

pub(super) fn parent_on(kind: HarnessKind, mode: &str) -> Working {
    let pair = fleet(kind, mode);
    let mut working = Working {
        parent: pair.caller.clone(),
        child: pair.caller.clone(),
        pair,
    };
    if kind == HarnessKind::Codex {
        parent_reports(&mut working, kind, mode);
    }
    working
}

pub(super) fn parent_reports(working: &mut Working, kind: HarnessKind, mode: &str) {
    let parent = working.parent.clone();
    if kind != HarnessKind::Codex {
        return working.reports(&parent, "main", mode);
    }
    working.pair.harness.set_session_mode("main", mode);
    working.pair.harness.push_event(HarnessEvent::AccessChanged {
        source: None,
        thread_id: parent,
        session_id: Some("main".into()),
        mode: mode.into(),
        configured: mode.into(),
    });
    working.pair.service.on_harness_readable(&mut working.pair.log);
}

pub(super) fn ask_before(pair: &mut Pair) {
    let policy = json!({"op":"set-delegation","expected":{},"delegation":{"when":"ask-before-delegating"}});
    assert_eq!(by_person(pair, &policy)["reply"], "ok");
}

#[test]
fn work_that_would_now_need_a_card_does_not_start_without_one() {
    for (assignment, allowed, starts) in [
        (assign("fake"), false, false),
        (asks("codex", "commands"), false, false),
        (asks("claude", "files-only"), false, true),
        (asks("codex", "commands"), true, true),
    ] {
        let mut working = parent_on(HarnessKind::OpenCode, FULL);
        if allowed {
            ask_before(&mut working.pair);
            let shown = card(&mut working.pair, request("one", std::slice::from_ref(&assignment)));
            assert_eq!(working.pair.answer(&shown, "once")["reply"], "ok");
        } else {
            let arguments = request("one", std::slice::from_ref(&assignment));
            let call = tool(&working.pair, "main", "delegate", arguments);
            assert_eq!(working.pair.begin(&call), None);
        }
        parent_reports(&mut working, HarnessKind::OpenCode, "ask-first");
        let reply = working.pair.next();
        if starts {
            receipt(&reply);
        } else {
            refused(&reply, "changed before the work could start");
        }
        assert_eq!(tasks(&working.pair), i64::from(starts), "{assignment} {allowed}");
    }
}

#[test]
fn work_does_not_start_unasked_once_the_person_wants_to_be_asked() {
    for shown in [false, true] {
        let mut working = parent_on(HarnessKind::OpenCode, FULL);
        let arguments = request("one", &[assign("fake")]);
        if shown {
            ask_before(&mut working.pair);
            let shown = card(&mut working.pair, arguments);
            assert_eq!(working.pair.answer(&shown, "once")["reply"], "ok");
        } else {
            let call = tool(&working.pair, "main", "delegate", arguments);
            assert_eq!(working.pair.begin(&call), None);
            ask_before(&mut working.pair);
        }
        let reply = working.pair.next();
        assert_eq!(reply["ok"], shown, "{reply}");
        assert_eq!(tasks(&working.pair), i64::from(shown));
    }
}

#[test]
fn a_harness_that_a_delegation_rule_leaves_out_is_refused_alone() {
    for (rule, reason) in [
        (
            json!({"op":"set-delegation","expected":{},"delegation":{"disabled":["codex"]}}),
            "delegation is off for this harness",
        ),
        (
            json!({"op":"set-project-delegation","expected":[],"projects":[{"folder":"","allowed":["fake"]}]}),
            "this project does not allow delegation to this harness",
        ),
    ] {
        let mut pair = fleet(HarnessKind::OpenCode, FULL);
        let mut rule = rule;
        if let Some(folder) = rule.pointer_mut("/projects/0/folder") {
            *folder = json!(pair.project);
        }
        assert_eq!(by_person(&mut pair, &rule)["reply"], "ok");
        let alone = reply(&mut pair, request("alone", &[assign("codex")]));
        refused(&alone, "No harness can take this task");
        assert_eq!(tasks(&pair), 0, "{reason}");
        let receipt = receipt(&reply(&mut pair, request("pair", &[assign("codex"), assign("fake")])));
        assert_eq!(receipt["tasks"][0]["refusal"], reason, "{receipt}");
        assert!(receipt["tasks"][1]["child"].is_string(), "{receipt}");
    }
}

#[test]
fn a_request_that_cannot_work_is_refused_whole_with_its_reason_before_anything_starts() {
    let good = || assign("codex");
    let twice = json!({"continue_child":"t-1"});
    let option = |field: &str, value: Value, assignments: &[Value]| {
        let mut arguments = request("whole", assignments);
        arguments[field] = value;
        arguments
    };
    let messages = |assignments: &[Value]| option("messages", json!(true), assignments);
    let mut both = messages(&[with("codex", &json!({"context":"Only this."}))]);
    both["earlier_turns"] = json!(true);
    let access = "Give access as parent, files-only, commands or commands-with-scratch.";
    let fields = "Give a key and one to three assignments";
    let cases = [
        (
            option("earlier_turns", json!(true), &[good()]),
            "Earlier turns go only to delegates that exchange messages",
        ),
        (both, "Choose selected text or earlier turns for context, not both."),
        (
            request(
                "whole",
                &[good(), with("codex", &json!({"files":["a.rs"],"access":"commands"}))],
            ),
            "names files to change but asks for read-only access",
        ),
        (request("whole", &[good(), asks("codex", "read-only")]), access),
        (request("whole", &[asks("codex", "full-access")]), access),
        (request("whole", &[with("codex", &json!({"access":null}))]), access),
        (
            request("whole", &[with("codex", &twice), with("codex", &twice)]),
            "Give each child one assignment at a time.",
        ),
        (
            messages(&[good(), assign("acp")]),
            "can’t prove which session is calling",
        ),
        (
            messages(&[good(), asks("antigravity", "files-only")]),
            "can’t exchange messages with read-only access",
        ),
        (
            messages(&[asks("claude", "files-only")]),
            "can’t exchange messages with read-only access",
        ),
        (option("research", json!({}), &[good()]), fields),
        (option("work", json!({}), &[good()]), fields),
        (option("desktop", json!({}), &[good()]), fields),
        (request("whole", &[with("codex", &json!({"tools":"commands"}))]), fields),
        (
            request("whole", &[with("codex", &json!({"reuse_child":"t-1"}))]),
            fields,
        ),
        (request("whole", &[with("codex", &json!({"context":null}))]), fields),
        (option("messages", json!("yes"), &[good()]), fields),
        (
            option("report", json!("never"), &[good()]),
            "Choose each or group for report",
        ),
        (option("thread", json!("other"), &[good()]), "Omit thread and turn"),
        (option("turn", json!(1), &[good()]), "Omit thread and turn"),
        (request("whole", &[]), "one to three assignments"),
        (
            request("whole", &[good(), good(), good(), good()]),
            "one to three assignments",
        ),
        (
            option("assignments", json!([["codex"]]), &[]),
            "Give assignments as a list of objects.",
        ),
    ];
    let mut pair = fleet(HarnessKind::OpenCode, FULL);
    for (arguments, reason) in cases {
        let answer = reply(&mut pair, arguments.clone());
        assert_eq!(answer["ok"], false, "{arguments}");
        assert!(
            answer["text"].as_str().unwrap().contains(reason),
            "{arguments}: {answer}"
        );
    }
    assert_eq!(tasks(&pair), 0);
}

#[test]
fn an_assignment_that_cannot_be_given_is_recorded_with_its_reason_and_the_others_start() {
    let cases = [
        (
            "ask-first",
            with("codex", &json!({"files":["a.rs"]})),
            "a delegate here could only read",
        ),
        ("ask-first", asks("opencode", "parent"), "needs the parent’s access"),
        ("ask-first", asks("codex", "parent"), "needs the parent’s access"),
        (
            "ask-first",
            asks("opencode", "commands-with-scratch"),
            "cannot run commands with private scratch space",
        ),
        ("ask-first", asks("antigravity", "parent"), "needs the parent’s access"),
        ("ask-first", asks("acp", "parent"), "needs the parent’s access"),
        ("ask-first", assign("acp"), "Lever can’t match this harness"),
        (FULL, asks("codex", "files-only"), "cannot disable commands"),
        (
            FULL,
            asks("codex", "commands-with-scratch"),
            "cannot run commands with private scratch space",
        ),
        (
            FULL,
            asks("claude", "commands"),
            "cannot run commands with read-only access",
        ),
        (FULL, asks("acp", "files-only"), "can’t open a read-only session"),
        (
            FULL,
            with("codex", &json!({"model":"missing"})),
            "does not offer the requested Model",
        ),
        (
            FULL,
            with("codex", &json!({"continue_child":"t-gone"})),
            "Choose an idle child",
        ),
    ];
    for (mode, bad, reason) in cases {
        let mut pair = fleet(HarnessKind::ClaudeCode, mode);
        let given = match give_work(&mut pair, request("one", &[bad.clone(), assign("fake")])) {
            Answer::Reply(reply) => reply,
            Answer::Card(card) => {
                assert_eq!(pair.answer(&card, "once")["reply"], "ok");
                pair.next()
            }
        };
        let receipt = receipt(&given);
        let refusal = receipt["tasks"][0]["refusal"].as_str().unwrap_or_default();
        assert!(refusal.contains(reason), "{bad}: {receipt}");
        assert!(receipt["tasks"][1]["child"].is_string(), "{bad}: {receipt}");
        assert_eq!(receipt["tasks"][1]["access"], "parent", "{receipt}");
        assert_eq!(receipt["tasks"][1]["mode"], mode, "{receipt}");
        let task = &receipt["tasks"][0]["task"];
        let call = tool(&pair, "main", "task_result", json!({"task":task}));
        let result = pair.response(&call);
        let result: Value = serde_json::from_str(result["text"].as_str().unwrap()).unwrap();
        for shown in [saved_task(&mut pair, task), result] {
            assert_eq!(shown["state"], "refused", "{shown}");
            assert_eq!(shown.get("mode"), None, "{shown}");
        }
    }
}

#[test]
fn the_persons_own_request_is_refused_rather_than_given_less_than_they_would_expect() {
    let mut pair = fleet(HarnessKind::OpenCode, "ask-first");
    let caller = pair.caller.clone();
    let direct =
        |assignment: Value| json!({"op":"delegate","thread":caller,"turn":1,"key":"direct","assignments":[assignment]});
    let refusal = by_person(&mut pair, &direct(assign("codex")));
    assert_eq!(refusal["code"], "refused", "{refusal}");
    assert_eq!(
        refusal["message"],
        format!("{UNMATCHED} Nothing was sent. Give an access this harness offers, such as commands, to go on.")
    );
    assert_eq!(tasks(&pair), 0);
    let given = by_person(&mut pair, &direct(asks("codex", "commands")));
    assert_eq!(given["reply"], "delegated", "{given}");
    assert_eq!(given["tasks"][0]["access"], "commands", "{given}");
    assert!(given["tasks"][0].get("why").is_none(), "{given}");
}

#[test]
fn an_allowed_delegate_with_less_access_says_why_in_its_receipt() {
    let mut pair = fleet(HarnessKind::OpenCode, "ask-first");
    let shown = card(&mut pair, request("one", &[assign("codex"), assign("fake")]));
    assert_eq!(pair.answer(&shown, "once")["reply"], "ok");
    let receipt = receipt(&pair.next());
    let [less, whole] = [&receipt["tasks"][0], &receipt["tasks"][1]];
    assert_eq!(
        (&less["access"], &less["mode"]),
        (&json!("commands"), &json!(READS)),
        "{receipt}"
    );
    assert_eq!(less["why"], UNMATCHED, "{receipt}");
    assert_eq!(
        (&whole["access"], &whole["mode"]),
        (&json!("parent"), &json!("ask-first")),
        "{receipt}"
    );
    assert!(whole.get("why").is_none(), "{receipt}");
    let again = give_work(&mut pair, request("one", &[assign("codex"), assign("fake")]));
    let Answer::Reply(again) = again else {
        panic!("a repeated request asks nobody")
    };
    assert_eq!(self::receipt(&again), receipt);
}

fn saved_task(pair: &mut Pair, task: &Value) -> Value {
    let thread = pair.caller.clone();
    let tasks = by_person(pair, &json!({"op":"tasks","thread":thread}));
    let listed = tasks["tasks"].as_array().unwrap();
    listed.iter().find(|row| row["id"] == *task).unwrap().clone()
}

#[test]
fn a_continued_child_with_less_access_than_its_parent_says_so_in_every_receipt() {
    let mut working = parent_on(HarnessKind::OpenCode, "ask-first");
    let first = request("one", &[assign("fake")]);
    let shown = card(&mut working.pair, first.clone());
    assert_eq!(working.pair.answer(&shown, "once")["reply"], "ok");
    let given = receipt(&working.pair.next());
    assert!(given["tasks"][0].get("why").is_none(), "{given}");
    let child = given["tasks"][0]["child"].as_str().unwrap().to_owned();
    working.child.clone_from(&child);
    open_on(&mut working, &child, "child", "ask-first", MODEL);
    assert!(working.prompt(1).is_some());
    working.end(&child, 1);
    parent_reports(&mut working, HarnessKind::OpenCode, FULL);
    let again = request("two", &[with("fake", &json!({"continue_child":child}))]);
    let kept = receipt(&reply(&mut working.pair, again.clone()));
    let task = &kept["tasks"][0];
    assert_eq!(
        (&task["access"], &task["mode"]),
        (&json!("parent"), &json!("ask-first"))
    );
    let why = "This child has less access than this thread.";
    assert_eq!(task["why"], why, "{kept}");
    assert_eq!(receipt(&reply(&mut working.pair, again)), kept);
    assert_eq!(saved_task(&mut working.pair, &task["task"])["why"], why);
}

#[test]
fn an_agent_that_asks_for_less_than_the_person_chose_starts_and_everyone_is_told() {
    for (chosen, asked, less) in [
        ("parent", "commands", true),
        ("parent", "parent", false),
        ("commands", "commands", false),
    ] {
        let mut pair = fleet(HarnessKind::OpenCode, FULL);
        let choice = json!({"instance":"codex","name":"Codex","model":"gpt","effort":"high","access":chosen});
        let choose = "UPDATE turns SET delegate=?2 WHERE thread_id=?1";
        pair.db.execute(choose, [&pair.caller, &choice.to_string()]).unwrap();
        let ask = request("one", &[asks("codex", asked)]);
        let given = receipt(&reply(&mut pair, ask.clone()));
        let task = &given["tasks"][0];
        assert_eq!(task["access"], asked, "{given}");
        let why = less.then(|| json!("The Agent asked for less access than was chosen for this target."));
        assert_eq!(task.get("why"), why.as_ref(), "{given}");
        assert_eq!(receipt(&reply(&mut pair, ask)), given);
        assert_eq!(saved_task(&mut pair, &task["task"]).get("why"), why.as_ref());
    }
}

#[test]
fn a_full_access_antigravity_parent_gives_its_access_to_other_harnesses_and_takes_it_back() {
    let mut pair = fleet(HarnessKind::Antigravity, FULL);
    let given = reply(&mut pair, request("pair", &[assign("claude"), assign("codex")]));
    let receipt = receipt(&given);
    let children = [("claude", FULL), ("codex", "unrestricted")];
    for (index, (_, mode)) in children.iter().enumerate() {
        let member = &receipt["tasks"][index];
        assert_eq!(
            (&member["access"], &member["mode"]),
            (&json!("parent"), &json!(mode)),
            "{receipt}"
        );
    }
    let mut working = Working {
        parent: pair.caller.clone(),
        child: receipt["tasks"][0]["child"].as_str().unwrap().to_owned(),
        pair,
    };
    for (index, (session, mode)) in children.iter().enumerate() {
        let thread = receipt["tasks"][index]["child"].as_str().unwrap();
        let model = assign(session)["model"].as_str().unwrap().to_owned();
        groups::open_on(&mut working, thread, session, mode, &model);
        assert!(working.prompt_in(thread, 1).is_some(), "{session}");
    }
    working.pair.harness.take_calls();
    let parent = working.parent.clone();
    working.reports(&parent, "main", "ask-first");
    let calls = working.pair.harness.calls();
    for (session, _) in children {
        assert!(
            calls
                .iter()
                .any(|call| matches!(call, RecordedCall::CancelSession { session_id } if session_id == session)),
            "{session}"
        );
    }
}
