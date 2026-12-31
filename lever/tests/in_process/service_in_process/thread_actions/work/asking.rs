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
    fleet_in_folder(parent, mode, true)
}

fn fleet_in_folder(parent: HarnessKind, mode: &str, register: bool) -> Pair {
    let mut pair = Pair::in_folder(mode, None, register, |store, harness, fulcrum, dir, log| {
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
    let keyring = crowbar_lever::keyring::MemoryKeyring::unlocked();
    let mut service = Service::with_settings(
        store,
        SettingsManager::in_memory(settings),
        Box::new(harness.factory()),
        Box::new(Keyed(keyring.clone())),
        keyring,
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

pub(super) fn answer_models_asked(pair: &mut Pair, model: &str) {
    let answered = models_answered(pair, model, &[]);
    until_told(pair, answered, 3);
}

pub(super) fn answer_models_without(pair: &mut Pair, model: &str, forbidden: &[&str]) {
    models_answered(pair, model, forbidden);
}

fn models_answered(pair: &mut Pair, model: &str, forbidden: &[&str]) -> Effects {
    answer_catalog(pair, model, forbidden, false)
}

pub(super) fn answer_catalog(pair: &mut Pair, model: &str, forbidden: &[&str], auto_unavailable: bool) -> Effects {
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
    catalog.models[0].auto_unavailable = auto_unavailable;
    catalog.modes = [
        "ask-first",
        FULL,
        "plan",
        "read-only",
        WORKSPACE,
        "workspace-write+network",
        "auto",
        "workspace-write+automatic",
    ]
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

pub(super) fn until_told(pair: &mut Pair, mut effects: Effects, peer: u64) {
    let deadline = Instant::now() + LIMIT;
    while !effects.replies.iter().any(|reply| reply.peer_id == peer) {
        assert!(Instant::now() < deadline, "{peer} got no answer");
        std::thread::sleep(Duration::from_millis(1));
        effects = pair.service.on_wake(&mut pair.log);
    }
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

pub(super) fn reply(pair: &mut Pair, arguments: Value) -> Value {
    match give_work(pair, arguments) {
        Answer::Reply(reply) => reply,
        Answer::Card(card) => panic!("unexpected card: {card}"),
    }
}

pub(super) fn card(pair: &mut Pair, arguments: Value) -> Value {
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

pub(super) fn tasks(pair: &Pair) -> i64 {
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
    parent_in_folder(kind, mode, true)
}

pub(super) fn parent_in_folder(kind: HarnessKind, mode: &str, register: bool) -> Working {
    let pair = fleet_in_folder(kind, mode, register);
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

impl Working {
    pub(super) fn give_auto(&mut self, giver: &str, key: &str, assignments: &[Value]) -> Value {
        let session = self.turn_to(giver);
        let call = tool(&self.pair, &session, "delegate", request(key, assignments));
        let immediate = self.pair.begin(&call);
        assert!(immediate.is_none(), "{immediate:?}");
        self.auto_receipt(key)
    }

    pub(super) fn auto_receipt(&mut self, key: &str) -> Value {
        let pair = &mut self.pair;
        let children = |pair: &Pair| {
            pair.db
                .prepare(
                    "SELECT t.child_thread,t.access,t.model FROM tasks t JOIN task_groups g ON t.group_id=g.id
               WHERE g.caller_key=?1 AND t.child_thread IS NOT NULL
               AND t.access IN ('auto','workspace-write+automatic') ORDER BY t.position",
                )
                .unwrap()
                .query_map([key], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        let deadline = Instant::now() + LIMIT;
        let mut result = None;
        let mut collect = |effects: Effects| {
            for reply in effects.replies.into_iter().filter(|r| r.peer_id == TOOL) {
                assert_eq!(reply.message["ok"], true, "{key}: {}", reply.message);
                assert!(result.replace(reply.message).is_none());
            }
            assert!(!effects.broadcasts.iter().any(|b| b.message["event"] == "request"));
        };
        while children(pair).is_empty() {
            collect(pair.service.on_wake(&mut pair.log));
            assert!(Instant::now() < deadline, "missing assignment for {key}");
            std::thread::sleep(Duration::from_millis(1));
        }
        for (id, mode, model) in children(pair) {
            offer_high(pair, &id);
            drive_harness_start(&mut pair.service, &mut pair.log, &id);
            pair.harness.set_session_mode(&id, &mode);
            pair.harness.buffer_events(&id, [HarnessEvent::Initialized]);
            collect(pair.service.on_harness_readable(&mut pair.log));
            pair.harness.buffer_events(
                &id,
                [HarnessEvent::SessionReady {
                    thread_id: id.clone(),
                    session_id: id.clone(),
                    afresh: false,
                    catalog: Some(one_model_catalog(&model)),
                    current_model: Some(model),
                }],
            );
            collect(pair.service.on_harness_readable(&mut pair.log));
            let event = if mode == "auto" {
                HarnessEvent::ModeSet {
                    thread_id: id.clone(),
                    turn: Some(1),
                }
            } else {
                HarnessEvent::AccessChanged {
                    source: None,
                    thread_id: id.clone(),
                    session_id: Some(id.clone()),
                    mode: mode.clone(),
                    configured: mode,
                }
            };
            pair.harness.buffer_events(&id, [event]);
            collect(pair.service.on_harness_readable(&mut pair.log));
        }
        receipt(&result.unwrap_or_else(|| pair.next()))
    }
}

#[test]
fn auto_delegates_on_every_reviewed_harness_without_a_card_and_stops_them_when_access_drops() {
    for (parent, mode) in [
        (HarnessKind::ClaudeCode, "auto"),
        (HarnessKind::Codex, "workspace-write+automatic"),
        (HarnessKind::Antigravity, "auto"),
    ] {
        let mut work = parent_on(parent, mode);
        let other = [assign("claude"), assign("codex"), assign("antigravity")];
        let giver = work.parent.clone();
        let given = work.give_auto(&giver, "all", &other);
        for (index, expected) in ["auto", "workspace-write+automatic", "auto"].into_iter().enumerate() {
            let member = &given["tasks"][index];
            assert_eq!(member["mode"], expected, "{parent:?} {given}");
            assert!(member.get("why").is_none(), "{given}");
            let child = member["child"].as_str().unwrap();
            let brief = work.prompt_in(child, 1).unwrap();
            assert!(brief.contains("parent’s access, Auto"), "{brief}");
        }
        work.pair.harness.take_calls();
        parent_reports(
            &mut work,
            parent,
            if parent == HarnessKind::Codex {
                "read-only"
            } else {
                "ask-first"
            },
        );
        for member in given["tasks"].as_array().unwrap() {
            assert!(
                work.told_to_stop(member["child"].as_str().unwrap()),
                "{parent:?} {member}"
            );
        }
    }
}

#[test]
fn auto_asks_only_for_the_first_unreviewed_delegate_and_keeps_the_persons_delegation_rule() {
    let mut work = parent_on(HarnessKind::ClaudeCode, "auto");
    let full = |key| request(key, &[assign("opencode")]);
    let denied = card(&mut work.pair, full("decline"));
    assert!(
        denied["detail"].as_str().unwrap().contains("Nothing will review"),
        "{denied}"
    );
    assert!(denied.to_string().contains("Allow for this thread"), "{denied}");
    assert_eq!(work.pair.answer(&denied, "no")["reply"], "ok");
    assert_eq!(work.pair.next()["ok"], false);
    let approved = card(&mut work.pair, full("first"));
    assert_eq!(tasks(&work.pair), 0);
    assert_eq!(work.pair.answer(&approved, "once")["reply"], "ok");
    let first = receipt(&work.pair.next());
    assert_eq!(first["tasks"][0]["mode"], FULL, "{first}");
    let child = first["tasks"][0]["child"].as_str().unwrap();
    let brief = work.opens(child, 1, "opencode/sample-free");
    assert!(brief.contains("Full access without review"), "{brief}");
    let next = receipt(&reply(&mut work.pair, full("second")));
    assert_eq!(next["tasks"][0]["mode"], FULL, "{next}");
    ask_before(&mut work.pair);
    let asked = card(&mut work.pair, full("third"));
    assert!(asked.to_string().contains("Allow once"), "{asked}");
    assert_eq!(work.pair.answer(&asked, "no")["reply"], "ok");
    assert_eq!(work.pair.next()["ok"], false);
    parent_reports(&mut work, HarnessKind::ClaudeCode, "ask-first");
    assert!(work.told_to_stop(child));
}

#[test]
fn auto_allows_a_delegate_on_another_harness_to_plan_or_take_less_access() {
    for (parent, mode, instance, lower) in [
        (HarnessKind::ClaudeCode, "auto", "antigravity", "ask-first"),
        (HarnessKind::ClaudeCode, "auto", "codex", "read-only"),
        (HarnessKind::Codex, "workspace-write+automatic", "claude", "plan"),
        (HarnessKind::Antigravity, "auto", "claude", "plan"),
    ] {
        let mut work = parent_on(parent, mode);
        let giver = work.parent.clone();
        let given = work.give_auto(&giver, "first", &[assign(instance)]);
        let child = given["tasks"][0]["child"].as_str().unwrap();
        if instance == "claude" {
            work.reports(child, child, "plan");
            assert!(!work.told_to_stop(child));
        }
        work.finishes(child, 1);
        let reply = work.choose_mode(child, lower);
        assert_eq!(reply["reply"], "mode-set", "{parent:?} {instance} {reply}");
    }
}

#[test]
fn auto_asks_again_to_continue_an_unreviewed_child_and_allows_lowering_its_access() {
    let mut work = parent_on(HarnessKind::ClaudeCode, "auto");
    let approved = card(&mut work.pair, request("first", &[assign("opencode")]));
    assert_eq!(work.pair.answer(&approved, "once")["reply"], "ok");
    let given = receipt(&work.pair.next());
    let child = given["tasks"][0]["child"].as_str().unwrap();
    work.opens(child, 1, "opencode/sample-free");
    work.finishes(child, 1);
    parent_reports(&mut work, HarnessKind::ClaudeCode, "ask-first");
    parent_reports(&mut work, HarnessKind::ClaudeCode, "auto");
    let again = with("opencode", &json!({"continue_child":child}));
    let shown = card(&mut work.pair, request("second", &[again]));
    assert!(shown["detail"].as_str().unwrap().contains("Nothing will review"));
    assert_eq!(work.pair.answer(&shown, "no")["reply"], "ok");
    assert_eq!(work.pair.next()["ok"], false);
    assert_eq!(work.choose_mode(child, "ask-first")["reply"], "mode-set");
}

#[test]
fn auto_does_not_keep_consent_when_the_accepted_assignment_cannot_start() {
    let mut pair = fleet(HarnessKind::ClaudeCode, "auto");
    let mut invalid = assign("opencode");
    invalid["effort"] = json!("unavailable");
    let approved = card(&mut pair, request("invalid", &[invalid]));
    assert_eq!(pair.answer(&approved, "once")["reply"], "ok");
    let denied = pair.next();
    assert_eq!(denied["ok"], false, "{denied}");
    assert_eq!(tasks(&pair), 0);
    let retry = card(&mut pair, request("valid", &[assign("opencode")]));
    assert!(
        retry["detail"].as_str().unwrap().contains("Nothing will review"),
        "{retry}"
    );
}

#[test]
fn auto_consent_cannot_be_reused_by_a_child_or_passed_on_as_full_access() {
    let mut work = parent_on(HarnessKind::ClaudeCode, "auto");
    let approved = card(
        &mut work.pair,
        request("pair", &[assign("opencode"), assign("antigravity")]),
    );
    assert_eq!(work.pair.answer(&approved, "once")["reply"], "ok");
    let started = work.auto_receipt("pair");
    let full = started["tasks"][0]["child"].as_str().unwrap();
    let auto = started["tasks"][1]["child"].as_str().unwrap();
    work.opens(full, 1, "opencode/sample-free");
    work.prompt_in(auto, 1).unwrap();
    work.pair.harness.set_planning(full, true);
    let listed = by_person(&mut work.pair, &json!({"op":"delegate-targets","thread":full}));
    assert_eq!(listed["parent_mode"], "plan", "{listed}");
    for target in listed["targets"].as_array().unwrap() {
        assert!(
            !matches!(
                target["mode"].as_str(),
                Some("auto" | "workspace-write+automatic" | "full-access" | "unrestricted")
            ),
            "{target}"
        );
    }
    work.pair.harness.set_planning(full, false);
    let next = work.give_auto(full, "nested", &[assign("claude")]);
    assert_eq!(next["tasks"][0]["mode"], "auto", "{next}");
    let session = work.turn_to(auto);
    let call = tool(&work.pair, &session, "delegate", request("new", &[assign("opencode")]));
    let own = asked(&mut work.pair, &call);
    assert_eq!(own["thread"], auto);
    assert!(own["detail"].as_str().unwrap().contains("Nothing will review"));
}

#[test]
fn auto_full_access_cannot_be_passed_on_after_promotion_until_the_person_chooses_it() {
    let mut work = parent_on(HarnessKind::ClaudeCode, "auto");
    let approved = card(&mut work.pair, request("first", &[assign("opencode")]));
    assert_eq!(work.pair.answer(&approved, "once")["reply"], "ok");
    let given = receipt(&work.pair.next());
    let child = given["tasks"][0]["child"].as_str().unwrap();
    work.opens(child, 1, "opencode/sample-free");
    work.child = child.to_owned();
    assert_eq!(work.promote()["reply"], "ok");
    assert_eq!(work.mode(), FULL);
    let offered = |work: &mut Working| {
        let targets = by_person(&mut work.pair, &json!({"op":"delegate-targets", "thread":child}));
        targets["targets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|target| target["instance"] == "claude")
            .unwrap()["mode"]
            .clone()
    };
    assert_eq!(offered(&mut work), "auto");
    work.finishes(child, 1);
    work = work.restart_with_every_harness(HarnessKind::ClaudeCode);
    work.pair.harness.send_models_to_the_asker();
    let read = json!({"op":"models","instance":"claude","cwd":work.pair.project,"refresh":true});
    work.pair
        .service
        .handle_request(3, true, false, &read, &mut work.pair.log);
    answer_models(&mut work.pair, "sonnet");
    assert_eq!(offered(&mut work), "auto");
    assert_eq!(work.choose_mode(child, FULL)["reply"], "mode-set");
    assert_eq!(offered(&mut work), FULL);
}

#[test]
fn auto_asks_before_creating_an_independent_copy_for_more_access_or_setup() {
    for setup in [false, true] {
        let mut work = parent_on(HarnessKind::ClaudeCode, "auto");
        let project = work.text("SELECT project_id FROM threads WHERE id=?1", &work.parent);
        let pair = &mut work.pair;
        if setup {
            let saved = by_person(
                pair,
                &json!({"op":"update-project","project":project,"scripts":[{"id":"check","name":"Check","command":"true","run_on_copy_create":true}]}),
            );
            assert_eq!(saved["reply"], "project-updated", "{saved}");
        }
        let mode = if setup { "ask-first" } else { FULL };
        let call = tool(
            pair,
            "main",
            "launch_thread",
            json!({"project":project,"workspace":{"type":"copy"},"instance":"fake","model":MODEL,"mode":mode}),
        );
        let card = pair.request(&call);
        assert_eq!(card["title"], "Prepare a separate project copy?", "{card}");
        assert_eq!(pair.answer(&card, "no")["reply"], "ok");
        assert_eq!(pair.next()["ok"], false);
        assert_eq!(pair.count("project_copies"), 0);
        assert!(pair.copies().is_empty());
    }
}

#[test]
fn auto_checks_the_destination_before_launch_send_and_stop() {
    let mut work = parent_on(HarnessKind::ClaudeCode, "auto");
    let pair = &mut work.pair;
    let launch = |pair: &Pair, mode: &str| {
        tool(
            pair,
            "main",
            "launch_thread",
            json!({
                "cwd":pair.project,"workspace":{"type":"root"},"instance":"fake","model":MODEL,"mode":mode
            }),
        )
    };
    let launched = result(&pair.response(&launch(pair, "ask-first")));
    assert_eq!(launched["mode"], "ask-first", "{launched}");
    let card = pair.request(&launch(pair, FULL));
    assert_eq!(pair.answer(&card, "no")["reply"], "ok");
    assert_eq!(pair.next()["ok"], false);
    assert_eq!(result(&pair.response(&pair.send("queue")))["delivered"], "queued");
    assert_eq!(result(&pair.response(&pair.stop()))["stopped"], true);
    let mut work = parent_on(HarnessKind::Antigravity, "auto");
    let target = work.pair.target.clone();
    work.reports(&target, "chapter", FULL);
    let mut restart = work.pair.send("restart");
    restart["arguments"]["mode"] = json!("ask-first");
    let mut change = restart.clone();
    change["arguments"]["mode"] = json!("auto");
    for call in [work.pair.send("queue"), work.pair.stop(), restart, change] {
        let card = work.pair.request(&call);
        assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
        assert_eq!(work.pair.next()["ok"], false);
        assert_eq!(work.turn_state(&target, 1), "working");
        assert_eq!(work.text("SELECT mode FROM threads WHERE id=?1", &target), FULL);
        work.pair.assert_no_delivery();
    }
    work.pair.finish();
    for mode in ["auto", "ask-first"] {
        let mut call = work.pair.send("queue");
        call["arguments"]["mode"] = json!(mode);
        let card = work.pair.request(&call);
        assert_eq!(work.pair.answer(&card, "no")["reply"], "ok");
        assert_eq!(work.pair.next()["ok"], false);
        assert_eq!(work.text("SELECT mode FROM threads WHERE id=?1", &target), FULL);
        work.pair.assert_no_delivery();
    }
}

#[test]
fn auto_sends_move_an_idle_destination_between_equivalent_modes_only() {
    let codex = "workspace-write+automatic";
    for (from, before, instance, model, after) in [
        (HarnessKind::ClaudeCode, "auto", "codex", "gpt", codex),
        (HarnessKind::Codex, codex, "claude", "sonnet", "auto"),
        (HarnessKind::Codex, codex, "antigravity", "gemini-4-neon", "auto"),
    ] {
        for explicit in [false, true] {
            let mut work = parent_on(from, before);
            let target = work.pair.target.clone();
            if from == HarnessKind::Codex {
                work.pair.harness.require_bridge_confirmation();
                work.pair.selected(HarnessEvent::AccessChanged {
                    source: None,
                    thread_id: target.clone(),
                    session_id: Some("chapter".into()),
                    mode: before.into(),
                    configured: before.into(),
                });
            } else {
                work.reports(&target, "chapter", before);
            }
            let pair = &mut work.pair;
            pair.finish();
            let mut call =
                pair.call(json!({"thread_id":target,"message":"Continue here.","instance":instance,"model":model}));
            if explicit {
                call["arguments"]["mode"] = json!(after);
            }
            assert!(pair.begin(&call).is_none());
            pair.wait_for(|call| matches!(call, RecordedCall::Spawn { .. }));
            pair.selected(HarnessEvent::Initialized);
            pair.wait_for(|call| matches!(call, RecordedCall::EnsureSession { turn: 2, .. }));
            pair.harness.set_session_mode("moved", after);
            if after == codex {
                pair.harness.push_event(HarnessEvent::AccessChanged {
                    source: None,
                    thread_id: target.clone(),
                    session_id: Some("moved".to_owned()),
                    mode: after.into(),
                    configured: "read-only".into(),
                });
            }
            pair.selected(HarnessEvent::SessionReady {
                thread_id: target.clone(),
                session_id: "moved".into(),
                afresh: false,
                catalog: None,
                current_model: Some(model.into()),
            });
            if after == "auto" {
                pair.selected(HarnessEvent::ModeSet {
                    thread_id: target.clone(),
                    turn: Some(2),
                });
            }
            assert_eq!(result(&pair.next())["turn"], 2);
            assert_eq!(pair.resume_target()["mode"], after);
        }
    }
}

fn open_move(pair: &mut Pair, thread: &str, model: &str, modes: &[&str]) -> Effects {
    pair.wait_for(|call| matches!(call, RecordedCall::Spawn { .. }));
    pair.selected(HarnessEvent::Initialized);
    pair.wait_for(|call| matches!(call, RecordedCall::EnsureSession { turn: 2, .. }));
    let mut catalog = one_model_catalog(model);
    catalog.modes = modes.iter().copied().map(String::from).collect();
    pair.harness.set_session_mode("moved", "ask-first");
    pair.harness.set_session_model("moved", model);
    pair.harness.push_event(HarnessEvent::SessionReady {
        thread_id: thread.into(),
        session_id: "moved".into(),
        afresh: false,
        catalog: Some(catalog),
        current_model: Some(model.into()),
    });
    pair.service.on_harness_readable(&mut pair.log)
}

fn assert_move_pending(pair: &Pair, thread: &str, session: &str) {
    let pending = "SELECT session_instance='fake' AND harness_session_id=?2
        AND NOT EXISTS(SELECT 1 FROM ignored_sessions WHERE thread_id=?1 AND harness_session_id=?2)
        AND NOT EXISTS(SELECT 1 FROM thread_moves WHERE thread_id=?1 AND failed=0)
        FROM threads WHERE id=?1";
    assert!(
        pair.db
            .query_row(pending, [thread, session], |row| row.get::<_, bool>(0))
            .unwrap()
    );
    assert!(
        !pair
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
}

#[test]
fn auto_moves_wait_for_a_choice_only_when_the_live_catalog_explicitly_omits_auto() {
    for action in ["stop", "choose", "verify"] {
        let mut pair = Pair::build("auto", None, |store, harness, fulcrum, dir, log| {
            serve_fleet(
                HarnessKind::ClaudeCode,
                store,
                harness,
                fulcrum.sock.clone(),
                &dir.0,
                log,
            )
        });
        let thread = pair.caller.clone();
        finish_turn(&mut pair.service, &pair.harness, &mut pair.log, &thread, 1);
        pair.harness.take_calls();
        let model = "gemini-4-neon";
        let send =
            json!({"op":"send", "thread":thread,"text":"Keep this message.","instance":"antigravity","model":model});
        let sent = by_person(&mut pair, &send);
        assert_eq!(sent["reply"], "sent", "{sent}");
        let missing = action != "verify";
        let modes: &[&str] = if missing { &["ask-first", "plan"] } else { &[] };
        let effects = open_move(&mut pair, &thread, model, modes);
        assert_move_pending(&pair, &thread, "main");
        let choice = effects.broadcasts.iter().find(|b| b.message["kind"] == "choose-access");
        assert_eq!(choice.is_some(), missing);
        let calls = pair.harness.take_calls();
        let modes = calls
            .iter()
            .filter_map(|call| match call {
                RecordedCall::SetSessionMode { mode, .. } => Some(mode.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(modes, if missing { vec![] } else { vec!["auto"] });
        if action == "stop" {
            let stopped = by_person(&mut pair, &json!({"op":"stop", "thread":thread}));
            assert_eq!(stopped["reply"], "ok", "{stopped}");
            assert_move_pending(&pair, &thread, "main");
            continue;
        }
        if let Some(card) = choice {
            let answer = pair.answer(&card.message, "ask-first");
            assert_eq!(answer["reply"], "ok", "{answer}");
        } else {
            pair.harness.set_session_mode("moved", "auto");
            pair.selected(HarnessEvent::ModeSet {
                thread_id: thread.clone(),
                turn: Some(2),
            });
        }
        wait_for_project_prompt(&mut pair.service, &pair.harness, &mut pair.log, &thread, 2);
        let moved = "SELECT mode_changed_to FROM thread_moves WHERE thread_id=?1 AND failed=0
            AND EXISTS(SELECT 1 FROM ignored_sessions WHERE thread_id=?1 AND harness_session_id='main')
            AND EXISTS(SELECT 1 FROM threads WHERE id=?1 AND session_instance='antigravity' AND harness_session_id='moved')";
        let mode: Option<String> = pair.db.query_row(moved, [&thread], |row| row.get(0)).unwrap();
        assert_eq!(mode.as_deref(), missing.then_some("ask-first"));
    }
}

#[test]
fn a_send_to_an_acp_thread_keeps_the_auto_its_harness_already_offers() {
    let mut work = parent_on(HarnessKind::ClaudeCode, FULL);
    let send = json!({"op":"send","instance":"acp","cwd":work.pair.project,
        "model":"sample","mode":"auto","effort":"high","text":"Check the dates."});
    let first = by_person(&mut work.pair, &send);
    assert_eq!(first["reply"], "sent", "{first}");
    let thread = first["thread"].as_str().unwrap();
    open_on(&mut work, thread, "other", "auto", "sample");
    assert!(work.prompt_in(thread, 1).is_some());
    let call = work
        .pair
        .call(json!({"thread_id":thread,"message":"Check the totals.","delivery":"queue"}));
    let reply = work.pair.response(&call);
    assert_eq!(result(&reply)["delivered"], "queued", "{reply}");
    assert_eq!(work.text("SELECT mode FROM threads WHERE id=?1", thread), "auto");
}

#[test]
fn auto_refuses_an_agent_move_without_retiring_the_source_if_the_destination_loses_auto() {
    let mut work = parent_on(HarnessKind::ClaudeCode, "auto");
    let target = work.pair.target.clone();
    work.reports(&target, "chapter", "auto");
    let pair = &mut work.pair;
    pair.finish();
    let model = "gemini-4-neon";
    let call = pair.call(json!({"thread_id":target,"message":"Continue here.","instance":"antigravity","model":model}));
    assert!(pair.begin(&call).is_none());
    let effects = open_move(pair, &target, model, &["ask-first", "plan"]);
    assert!(!effects.broadcasts.iter().any(|b| b.message["event"] == "request"));
    let reply = effects
        .replies
        .into_iter()
        .find(|r| r.peer_id == TOOL)
        .map_or_else(|| pair.next(), |r| r.message);
    assert_eq!(reply["ok"], false, "{reply}");
    assert_move_pending(pair, &target, "chapter");
    let failed = "SELECT failed FROM thread_moves WHERE thread_id=?1 AND turn_number=2";
    assert!(
        pair.db
            .query_row(failed, [&target], |row| row.get::<_, bool>(0))
            .unwrap()
    );
}

#[test]
fn auto_moves_to_codex_wait_for_the_last_policy_check_before_retiring_the_source() {
    for refused in [false, true] {
        let mut work = parent_on(HarnessKind::ClaudeCode, "auto");
        let thread = work.parent.clone();
        work.finishes(&thread, 1);
        let pair = &mut work.pair;
        pair.harness.take_calls();
        pair.harness.hold_next_prompt_check();
        let send = json!({"op":"send","thread":thread,"text":"Pending message.","instance":"codex","model":"gpt"});
        let sent = by_person(pair, &send);
        assert_eq!(sent["reply"], "sent", "{sent}");
        pair.wait_for(|call| matches!(call, RecordedCall::Spawn { .. }));
        pair.selected(HarnessEvent::Initialized);
        pair.wait_for(|call| matches!(call, RecordedCall::EnsureSession { turn: 2, .. }));
        let mode = "workspace-write+automatic";
        pair.harness.set_session_mode("moved", mode);
        pair.harness.push_event(HarnessEvent::AccessChanged {
            source: None,
            thread_id: thread.clone(),
            session_id: Some("moved".into()),
            mode: mode.into(),
            configured: "read-only".into(),
        });
        pair.selected(HarnessEvent::SessionReady {
            thread_id: thread.clone(),
            session_id: "moved".into(),
            afresh: false,
            catalog: None,
            current_model: Some("gpt".into()),
        });
        assert_move_pending(pair, &thread, "main");
        pair.wait_for(|call| matches!(call, RecordedCall::PromptCheck { turn: 2 }));
        if refused {
            let mut catalog = one_model_catalog("gpt");
            catalog.modes = vec!["read-only".into()];
            pair.harness.push_event(HarnessEvent::AutoUnavailableBeforePrompt {
                thread_id: thread.clone(),
                turn: 2,
                catalog,
            });
            let effects = pair.service.on_harness_readable(&mut pair.log);
            assert!(effects.broadcasts.iter().any(|b| b.message["kind"] == "choose-access"));
            assert_move_pending(pair, &thread, "main");
        } else {
            pair.selected(HarnessEvent::PromptAccessReady {
                thread_id: thread.clone(),
                turn: 2,
                session_id: "moved".into(),
            });
            wait_for_project_prompt(&mut pair.service, &pair.harness, &mut pair.log, &thread, 2);
            assert_eq!(
                work.text("SELECT session_instance FROM threads WHERE id=?1", &thread),
                "codex"
            );
        }
    }
}

#[test]
fn auto_moves_an_existing_copy_only_after_its_destination_and_folder_are_checked() {
    let mut work = parent_on(HarnessKind::ClaudeCode, "auto");
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &work.parent);
    let pair = &mut work.pair;
    let created = by_person(
        pair,
        &json!({"op":"create-project-copy","project":project,"key":"draft"}),
    );
    assert_eq!(created["reply"], "project-copy", "{created}");
    let copy = &created["copy"];
    let path = &copy["working"]["path"];
    for (instance, model) in [("fake", MODEL), ("antigravity", "gemini-4-neon")] {
        let read = json!({"op":"models","instance":instance,"cwd":path,"refresh":true});
        pair.service.handle_request(3, true, false, &read, &mut pair.log);
        let answered = models_answered(pair, model, &[]);
        if answered.replies.iter().all(|reply| reply.peer_id != 3) {
            let offered = project_reply(&mut pair.service, &mut pair.log, 3);
            assert_eq!(offered["reply"], "models", "{offered}");
        }
    }
    let launch = json!({"op":"launch-thread","project":project,"workspace":{"type":"existing_copy","id":copy["id"]},
        "instance":"fake","model":MODEL,"mode":"auto","effort":"high","request_id":"start"});
    let started = by_person(pair, &launch);
    assert_eq!(started["reply"], "thread-launched", "{started}");
    let thread = started["thread_id"].as_str().unwrap();
    let first = by_person(pair, &json!({"op":"send","thread":thread,"text":"Start here."}));
    assert_eq!(first["reply"], "sent", "{first}");
    open_on(&mut work, thread, "copy", "auto", MODEL);
    assert!(work.prompt_in(thread, 1).is_some());
    work.end(thread, 1);
    let pair = &mut work.pair;
    pair.harness.take_calls();
    let send =
        json!({"op":"send","thread":thread,"instance":"antigravity","model":"gemini-4-neon","text":"Continue here."});
    let sent = by_person(pair, &send);
    assert_eq!(sent["reply"], "sent", "{sent}");
    offer_high(pair, "moved");
    open_move(pair, thread, "gemini-4-neon", &["auto", "ask-first"]);
    assert_move_pending(pair, thread, "copy");
    assert!(work.prompt_in(thread, 2).is_some());
    let saved = "SELECT session_instance FROM threads WHERE id=?1 AND harness_session_id='moved' AND mode='auto'";
    assert_eq!(work.text(saved, thread), "antigravity");
    assert_eq!(
        work.text("SELECT cwd FROM threads WHERE id=?1", thread),
        path.as_str().unwrap()
    );
}

#[test]
fn auto_retargets_a_pending_move_from_choose_access_to_codex_on_send() {
    let mut work = parent_on(HarnessKind::ClaudeCode, "auto");
    let parent = work.parent.clone();
    work.finishes(&parent, 1);
    let stage = json!({"op":"set-model","thread":parent,"instance":"opencode","model":"opencode/sample-free"});
    let staged = by_person(&mut work.pair, &stage);
    assert_eq!(staged["reply"], "model-set", "{staged}");
    assert_eq!(
        work.text("SELECT mode FROM threads WHERE id=?1", &parent),
        "choose-access"
    );
    let send = json!({"op":"send","thread":parent,"text":"Continue here.","instance":"codex","model":"gpt"});
    let sent = by_person(&mut work.pair, &send);
    assert_eq!(sent["reply"], "sent", "{sent}");
    let mode = "SELECT mode FROM threads WHERE id=?1 AND mode_named=1 AND harness_instance='codex' AND session_instance='fake'";
    assert_eq!(work.text(mode, &parent), "workspace-write+automatic");
}

#[test]
fn auto_moves_keep_only_the_matching_access_and_other_codex_modes_still_need_a_choice() {
    use crowbar_protocol::lever::CHOOSE_ACCESS;
    for (from, mode, destination, expected) in [
        (HarnessKind::ClaudeCode, "auto", "codex", "workspace-write+automatic"),
        (HarnessKind::Codex, "workspace-write+automatic", "claude", "auto"),
        (HarnessKind::Codex, "workspace-write+automatic", "antigravity", "auto"),
        (HarnessKind::Antigravity, "auto", "claude", "auto"),
        (HarnessKind::Antigravity, "auto", "opencode", CHOOSE_ACCESS),
        (
            HarnessKind::Codex,
            "workspace-write+automatic",
            "opencode",
            CHOOSE_ACCESS,
        ),
        (
            HarnessKind::Codex,
            "workspace-write+automatic+network",
            "claude",
            CHOOSE_ACCESS,
        ),
        (HarnessKind::Codex, WORKSPACE, "antigravity", CHOOSE_ACCESS),
    ] {
        let mut work = parent_on(from, mode);
        let parent = work.parent.clone();
        work.finishes(&parent, 1);
        let choose =
            json!({"op":"set-model","thread":parent,"instance":destination,"model":assign(destination)["model"]});
        let moved = by_person(&mut work.pair, &choose);
        assert_eq!(moved["reply"], "model-set", "{from:?} {mode} {moved}");
        if expected == "workspace-write+automatic" {
            assert_eq!(
                work.text("SELECT CAST(mode_named AS TEXT) FROM threads WHERE id=?1", &parent),
                "1"
            );
        }
        assert_eq!(
            work.text("SELECT mode FROM threads WHERE id=?1", &parent),
            expected,
            "{from:?} {mode} {destination} {moved}"
        );
    }
}

#[test]
fn auto_checks_the_selected_model_even_when_its_harness_offers_auto() {
    use crowbar_protocol::lever::MODEL_WITHOUT_AUTO;
    for (instance, model, access) in [
        ("codex", "gpt", "commands"),
        ("antigravity", "gemini-4-neon", "files-only"),
    ] {
        let mut pair = fleet(HarnessKind::ClaudeCode, "auto");
        let read = json!({"op":"models","instance":instance,"cwd":pair.project,"refresh":true});
        pair.service.handle_request(3, true, false, &read, &mut pair.log);
        let answered = answer_catalog(&mut pair, model, &[], true);
        until_told(&mut pair, answered, 3);
        let target = targets(&mut pair)
            .into_iter()
            .find(|item| item["instance"] == instance)
            .unwrap();
        assert_eq!(target["detail"], MODEL_WITHOUT_AUTO, "{target}");
        let refused = reply(&mut pair, request("auto", &[assign(instance)]));
        assert_eq!(refused["ok"], false, "{refused}");
        assert!(
            refused["text"].as_str().unwrap().contains(MODEL_WITHOUT_AUTO),
            "{refused}"
        );
        assert_eq!(tasks(&pair), 0);
        let given = receipt(&reply(&mut pair, request("read", &[asks(instance, access)])));
        assert_eq!(given["tasks"][0]["access"], access, "{given}");
    }
}

#[test]
fn auto_respects_forbidden_modes_and_an_explicit_read_only_request() {
    let mut pair = fleet(HarnessKind::ClaudeCode, "auto");
    for (instance, model, mode, expected) in [
        ("codex", "gpt", "workspace-write+automatic", "commands"),
        ("opencode", "opencode/sample-free", FULL, "files-only"),
        ("acp", "sample", FULL, ""),
    ] {
        let read = json!({"op":"models","instance":instance,"cwd":pair.project,"refresh":true});
        pair.service.handle_request(3, true, false, &read, &mut pair.log);
        let answered = models_answered(&mut pair, model, &[mode]);
        until_told(&mut pair, answered, 3);
        let target = targets(&mut pair)
            .into_iter()
            .find(|item| item["instance"] == instance)
            .unwrap();
        assert_eq!(target["access"].as_str().unwrap_or_default(), expected, "{target}");
        assert_ne!(target["mode"], FULL, "{target}");
        if expected.is_empty() {
            assert_ne!(target["status"], "available", "{target}");
        }
    }
    let given = receipt(&reply(&mut pair, request("read", &[asks("antigravity", "files-only")])));
    assert_eq!(given["tasks"][0]["access"], "files-only", "{given}");
}

#[test]
fn a_mixed_group_keeps_consent_for_the_full_access_delegate_moved_into_a_project_copy() {
    let mut work = parent_on(HarnessKind::ClaudeCode, "auto");
    let pair = &mut work.pair;
    super::experiments::install_copy_tools(pair);
    let system = with("codex", &json!({"access":"parent","workspace":{"type":"system_copy"}}));
    let approved = card(pair, request("both", &[system, assign("opencode")]));
    assert!(
        approved["detail"].as_str().unwrap().contains("Nothing will review"),
        "{approved}"
    );
    assert!(approved.to_string().contains("elsewhere"), "{approved}");
    assert_eq!(pair.answer(&approved, "elsewhere")["reply"], "ok");
    let given = receipt(&pair.next());
    assert_eq!(given["tasks"][0]["mode"], READS, "{given}");
    assert_eq!(given["tasks"][0]["system_copy"]["state"], "preparing", "{given}");
    assert_eq!(given["tasks"][1]["mode"], FULL, "{given}");
    assert!(given["tasks"][1]["copy"]["copy_path"].is_string(), "{given}");
}

#[test]
fn machine_activity_cancels_every_copy_setup_in_the_attached_stop_scope() {
    use std::fs;

    let mut work = parent_on(HarnessKind::ClaudeCode, FULL);
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &work.parent);
    let pair = &mut work.pair;
    let saved = by_person(
        pair,
        &json!({"op":"update-project","project":project,
        "scripts":[{"id":"check","name":"Check","command":"printf ready; exec sleep 8","run_on_copy_create":true}]}),
    );
    assert_eq!(saved["reply"], "project-updated", "{saved}");
    let launch = tool(
        pair,
        "main",
        "launch_thread",
        json!({"project":project,
        "workspace":{"type":"copy"},"instance":"fake","model":MODEL,"mode":"ask-first","request_id":"new-book"}),
    );
    let card = pair.request(&launch);
    let reserved = card["detail"]
        .as_str()
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix("New thread    "))
        .unwrap_or_else(|| panic!("{card}"));
    let group = pair
        .service
        .place_thread_for_test(&pair.caller)
        .unwrap()
        .with_file_name(reserved);
    let action = group.join("project-action");
    fs::create_dir_all(&action).unwrap();
    for dir in [&group, &action] {
        fs::write(dir.join("cgroup.procs"), "").unwrap();
        fs::write(dir.join("cgroup.kill"), "").unwrap();
        fs::write(dir.join("cgroup.events"), "populated 0\n").unwrap();
    }
    assert_eq!(pair.answer(&card, "once")["reply"], "ok");
    let deadline = Instant::now() + LIMIT;
    let run = loop {
        let effects = pair.service.on_wake(&mut pair.log);
        if let Some(reply) = effects.replies.iter().find(|reply| reply.peer_id == TOOL) {
            panic!("Setup ended before Stop: {}", reply.message);
        }
        if let Some(event) = effects
            .broadcasts
            .iter()
            .find(|event| event.message["event"] == "project-script" && event.message["stdout"] == "ready")
        {
            break event.message["run_id"].clone();
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    };
    let parent = "t-origin";
    pair.db
        .execute(
            "INSERT INTO threads(id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at)
         SELECT ?1,harness_instance,harness_name,mode,'Origin',cwd,1,1 FROM threads WHERE id=?2",
            [parent, &pair.caller],
        )
        .unwrap();
    pair.db
        .execute(
            "INSERT INTO thread_sides(child,parent,parent_turn,instance,cwd) VALUES (?1,?2,1,'fake',?3)",
            rusqlite::params![pair.caller, parent, pair.project.to_str().unwrap()],
        )
        .unwrap();
    let inspect = |query| json!({"op":"inspect-activity","request":1,"query":query});
    let request = inspect(json!({"action":"preview","thread":parent}));
    let preview = by_person(pair, &request);
    assert!(pair.service.take_peer_replies().is_empty());
    let target = &preview["report"]["targets"][1];
    assert_eq!(target["thread"], pair.caller, "{preview}");
    assert_eq!(target["setups"][0]["run"], run, "{preview}");
    let stop = by_person(
        pair,
        &inspect(json!({"action":"stop","thread":parent,"preview":preview["report"]["preview"]})),
    );
    assert_eq!(stop["report"]["view"], "stopped", "{stop}");
    let replies = pair.service.take_peer_replies();
    assert!(replies.iter().any(|reply| {
        reply.peer_id == TOOL
            && reply.message["ok"] == false
            && reply.message["text"]
                .as_str()
                .is_some_and(|s| s.contains("The copy is kept"))
    }));
    loop {
        let effects = pair.service.on_wake(&mut pair.log);
        if effects.broadcasts.iter().any(|event| {
            event.message["event"] == "project-script"
                && event.message["run_id"] == run
                && event.message["status"] == "stopped"
        }) {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(pair.count("project_copies"), 1);
}
