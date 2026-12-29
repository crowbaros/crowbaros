//! A Codex parent and its delegate on another Codex instance, whose settings
//! and requirements are its own.

use super::*;
use crate::common::wait_within;
use std::path::PathBuf;

const CANNOT_GIVE: &str = "Lever can’t give this harness here";
const ONLY_READS: &str = "This harness’s own policy doesn’t allow the parent’s access, so this delegate can only read.";

struct Pair {
    lever: RunningLever,
    peer: UnixStream,
    folder: PathBuf,
    model: String,
    parent: String,
}

pub(super) fn both_ready(dir: &Path, instances: Vec<Value>) -> (RunningLever, UnixStream) {
    let lever = start_with_instances(dir, instances);
    let mut peer = handshake(&lever.person);
    peer.set_read_timeout(Some(real_client::PATIENCE)).unwrap();
    wait_within(real_client::PATIENCE, "both instances to be ready", || {
        let listed = call(&mut peer, json!({"op":"instances"}));
        let listed = listed["instances"].as_array().unwrap();
        ["giver", "taker"].iter().all(|id| {
            let ready = |instance: &Value| instance["id"] == *id && instance["state"] == "signed-in";
            listed.iter().any(ready)
        })
    });
    (lever, peer)
}

fn pair(dir: &Path, model: &str, giver: Value, taker: Value, mode: &str) -> Pair {
    let folder = dir.join("work");
    std::fs::create_dir(&folder).unwrap();
    let (lever, peer) = both_ready(dir, vec![giver, taker]);
    let mut pair = Pair {
        lever,
        peer,
        folder,
        model: model.to_owned(),
        parent: String::new(),
    };
    for instance in ["giver", "taker"] {
        assert_eq!(pair.models(instance)["reply"], "models");
    }
    let sent = call(
        &mut pair.peer,
        json!({"op":"send","instance":"giver","model":model,"cwd":pair.folder,"text":"Look"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let parent = sent["thread"].as_str().unwrap();
    pair.ends_well(parent, 1, mode);
    parent.clone_into(&mut pair.parent);
    pair
}

impl Pair {
    fn models(&mut self, instance: &str) -> Value {
        call(
            &mut self.peer,
            json!({"op":"models","instance":instance,"cwd":self.folder}),
        )
    }

    fn ends(&mut self, thread: &str, turn: u64) -> Value {
        let at = turn as usize - 1;
        wait_within(real_client::PATIENCE, "the turn to end", || {
            resume(&mut self.peer, thread)["turns"][at]["state"] != "working"
        });
        resume(&mut self.peer, thread)
    }

    fn ends_well(&mut self, thread: &str, turn: u64, mode: &str) {
        let record = self.ends(thread, turn);
        assert_eq!(record["turns"][turn as usize - 1]["state"], "done", "{mode} {record}");
        assert_eq!(record["mode"], mode, "{record}");
    }

    fn goes_on(&mut self, thread: &str, mode: &str) {
        let sent = call(&mut self.peer, json!({"op":"send","thread":thread,"text":"Go on"}));
        assert_eq!(sent["reply"], "sent", "{mode} {sent}");
        self.ends_well(thread, sent["turn"].as_u64().unwrap(), mode);
    }

    fn takes_result(&mut self, turn: u64, mode: &str) {
        let parent = self.parent.clone();
        wait_within(real_client::PATIENCE, "the parent to take the result", || {
            resume(&mut self.peer, &parent)["turns"].as_array().unwrap().len() as u64 >= turn
        });
        self.ends_well(&parent, turn, mode);
    }

    fn picks(&mut self, thread: &str, mode: &str) {
        let picked = call(&mut self.peer, json!({"op":"set-mode","thread":thread,"mode":mode}));
        assert_eq!(picked["reply"], "mode-set", "{picked}");
        assert_eq!(resume(&mut self.peer, thread)["mode"], mode);
    }

    fn fork(&mut self, key: &str) -> String {
        let fork = json!({"op":"fork-thread","thread":self.parent,"key":key,"point":{"turn":1,"message":"reply"}});
        let fork = call(&mut self.peer, fork);
        assert_eq!(fork["reply"], "forked", "{fork}");
        fork["thread"].as_str().unwrap().to_owned()
    }

    fn side(&mut self, key: &str) -> String {
        let side = call(
            &mut handshake(&self.lever.surface),
            json!({"op":"ask-side","draft_key":key.repeat(32),"text":"What is left?","source":{
                "thread":self.parent,"instance":"giver","cwd":self.folder,"project":null,
                "model":"fixture","effort":"high"}}),
        );
        assert_eq!(side["reply"], "sent", "{side}");
        side["thread"].as_str().unwrap().to_owned()
    }

    fn restarts(&mut self, dir: &Path, while_stopped: impl FnOnce(&rusqlite::Connection)) {
        self.lever.kill_and_wait();
        while_stopped(&rusqlite::Connection::open(self.lever.database()).unwrap());
        let instances = ["giver", "taker"].map(|id| codex_instance(id, id, &dir.join(id)));
        (self.lever, self.peer) = both_ready(dir, instances.into());
    }

    fn holds(&mut self, thread: &str, home: &Path) {
        let sent = self.sends(thread, None, "until released");
        assert_eq!(sent["reply"], "sent", "{sent}");
        self.reaches(thread, home);
    }

    fn reaches(&mut self, thread: &str, home: &Path) {
        wait_within(real_client::PATIENCE, "the held turn to reach Codex", || {
            let prompts = std::fs::read_to_string(home.join("prompts")).unwrap_or_default();
            let last = prompts.lines().rfind(|line| line.contains(thread));
            last.is_some_and(|line| line.contains("until released"))
        });
    }

    fn sends(&mut self, thread: &str, mode: Option<&str>, text: &str) -> Value {
        let mut request = json!({"op":"send","thread":thread,"text":text});
        if let Some(mode) = mode {
            request["mode"] = json!(mode);
        }
        call(&mut self.peer, request)
    }

    fn adds(&mut self, thread: &str, mode: Option<&str>, text: &str) -> Value {
        let added = self.sends(thread, mode, text);
        assert_eq!(added["reply"], "queued", "{added}");
        added["queued"].clone()
    }

    fn waiting(&mut self, thread: &str) -> usize {
        let mut waiting = 0;
        wait_within(real_client::PATIENCE, "the messages to be settled", || {
            let record = resume(&mut self.peer, thread);
            let turns = record["turns"].as_array().unwrap().iter();
            let messages = turns.filter_map(|turn| turn["queued"].as_array()).flatten();
            let states: Vec<_> = messages.map(|message| message["state"].as_str().unwrap()).collect();
            waiting = states.iter().filter(|state| **state == "queued").count();
            !states.contains(&"confirming") && !states.contains(&"steering")
        });
        waiting
    }

    fn continues(&mut self, child: &str, key: &str) -> Value {
        self.give(key, &json!({"instance":"giver","continue_child":child}))
    }

    fn moves_to(&mut self, thread: &str, instance: &str) {
        let moved = json!({"op":"set-model","thread":thread,"model":"fixture","instance":instance});
        let moved = call(&mut self.peer, moved);
        assert_eq!(moved["reply"], "model-set", "{moved}");
    }

    fn target(&mut self) -> Value {
        let query = json!({"op":"delegate-targets","thread":self.parent,"instance":"taker"});
        call(&mut self.peer, query)["targets"][0].clone()
    }

    fn give(&mut self, key: &str, fields: &Value) -> Value {
        let models = self.models("taker");
        let offered = models["models"].as_array().unwrap();
        assert!(offered.iter().any(|model| model["id"] == self.model), "{models}");
        let mut work = json!({"instance":"taker","model":self.model,"effort":"high","brief":"Look"});
        for (field, value) in fields.as_object().unwrap() {
            work[field] = value.clone();
        }
        call(
            &mut self.peer,
            json!({"op":"delegate","thread":self.parent,"turn":1,"key":key,"assignments":[work]}),
        )
    }
}

fn a_delegate_keeps_the_mode_of_a_parent_on_another_instance(
    dir: &Path,
    model: &str,
    giver: Value,
    taker: Value,
    mode: &str,
) {
    let mut pair = pair(dir, model, giver, taker, mode);
    let offered = pair.models("taker")["modes"].clone();
    let listed = [
        "read-only",
        "workspace-write",
        "workspace-write+automatic",
        "unrestricted",
    ];
    let ids = offered.as_array().unwrap().iter().map(|offer| offer["id"].as_str());
    assert!(ids.eq(listed.map(Some)), "{offered}");
    let target = pair.target();
    assert_eq!(target["status"], "available", "{target}");
    assert_eq!(target["access"], "parent", "{target}");
    assert_eq!(target["mode"], mode, "{target}");

    let receipt = pair.give("one", &json!({"access":"parent"}));
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let task = &receipt["tasks"][0];
    let child = task["child"].as_str().unwrap();
    pair.ends_well(child, 1, mode);
    pair.goes_on(child, mode);

    let promoted = json!({"op":"promote","thread":child,"task":task["task"]});
    assert_eq!(call(&mut pair.peer, promoted)["reply"], "ok");
    pair.goes_on(child, mode);
    if !listed.contains(&mode) {
        let choice = json!({"op":"set-mode","thread":child,"mode":mode});
        assert_eq!(call(&mut pair.peer, choice)["code"], "invalid-mode");
    }
}

pub(super) fn stub(dir: &Path, id: &str, flags: &[(&str, Value)]) -> Value {
    let home = dir.join(id);
    std::fs::create_dir(&home).unwrap();
    for flag in ["workspace", "with-forks", "record-prompts"] {
        std::fs::write(home.join(flag), "").unwrap();
    }
    for (flag, value) in flags {
        std::fs::write(home.join(flag), value.to_string()).unwrap();
    }
    codex_instance(id, id, &home)
}

pub(super) fn replace(home: &Path, file: &str, value: &Value) {
    let next = home.join(format!("{file}.next"));
    std::fs::write(&next, value.to_string()).unwrap();
    std::fs::rename(next, home.join(file)).unwrap();
}

pub(super) fn sessions_open(home: &Path, open: bool) {
    let broken = if open { "" } else { "thread/start\nthread/fork" };
    std::fs::write(home.join("broken"), broken).unwrap();
}

fn never_asks() -> (&'static str, Value) {
    (
        "configured",
        json!({"sandbox_mode":"workspace-write","approval_policy":"never"}),
    )
}

#[test]
fn a_delegate_on_another_codex_instance_gets_modes_that_instance_does_not_list() {
    for (config, mode) in [
        (
            json!({"sandbox_mode":"workspace-write","approval_policy":"never"}),
            "workspace-write+never",
        ),
        (
            json!({"sandbox_mode":"workspace-write",
                "sandbox_workspace_write":{"network_access":true,"exclude_slash_tmp":true}}),
            "workspace-write+network+no-tmp",
        ),
        (
            json!({"sandbox_mode":"danger-full-access","approval_policy":"never","approvals_reviewer":"auto_review"}),
            "unrestricted+automatic",
        ),
        (
            json!({"sandbox_mode":"read-only","approval_policy":"untrusted"}),
            "read-only+untrusted",
        ),
    ] {
        let dir = TempDir::new();
        let giver = stub(&dir.0, "giver", &[("configured", config)]);
        let taker = stub(&dir.0, "taker", &[]);
        a_delegate_keeps_the_mode_of_a_parent_on_another_instance(&dir.0, "fixture", giver, taker, mode);
    }
}

#[test]
fn an_instance_whose_requirements_forbid_the_parents_mode_says_so_before_the_brief() {
    for (requirements, reads) in [
        (json!({"allowedSandboxModes":["read-only"]}), true),
        (json!({"allowedApprovalPolicies":["on-request"]}), false),
    ] {
        let dir = TempDir::new();
        let giver = stub(&dir.0, "giver", &[never_asks()]);
        let taker = stub(&dir.0, "taker", &[("requirements", requirements)]);
        let mut pair = pair(&dir.0, "fixture", giver, taker, "workspace-write+never");
        let target = pair.target();
        let needs = pair.give("needs", &json!({"access":"parent"}));
        assert_eq!(needs["code"], "refused", "{needs}");
        assert!(needs["message"].as_str().unwrap().contains(CANNOT_GIVE), "{needs}");
        let brief = |home: &str| std::fs::read_to_string(dir.0.join("taker").join(home)).ok();
        if reads {
            assert_eq!(target["status"], "available", "{target}");
            assert_eq!(target["access"], "commands", "{target}");
            assert_eq!(target["why"], ONLY_READS, "{target}");
            let receipt = pair.give("reads", &json!({"access":"commands"}));
            assert_eq!(receipt["tasks"][0]["access"], "commands", "{receipt}");
            let child = receipt["tasks"][0]["child"].as_str().unwrap().to_owned();
            pair.ends_well(&child, 1, "read-only+never");
            assert_eq!(brief("reviews").as_deref(), Some("Look\n"));
        } else {
            assert_eq!(target["status"], "unsupported-settings", "{target}");
            assert!(
                target.get("access").is_none() && target.get("read_only").is_none(),
                "{target}"
            );
            let detail = target["detail"].as_str().unwrap();
            assert!(detail.contains("doesn’t allow a read-only session"), "{target}");
            for access in [None, Some("commands")] {
                let refused = pair.give("reads", &access.map_or(json!({}), |access| json!({"access":access})));
                assert_eq!(refused["reply"], "error", "{refused}");
                let why = refused["message"].as_str().unwrap();
                assert!(why.contains("doesn’t allow a read-only session"), "{refused}");
            }
            assert!(brief("reviews").is_none() && brief("briefs").is_none());
        }
    }
}

#[test]
fn a_requirement_lever_has_not_read_yet_stops_the_delegate_before_its_brief() {
    let dir = TempDir::new();
    let giver = stub(&dir.0, "giver", &[never_asks()]);
    let taker = stub(&dir.0, "taker", &[]);
    let mut pair = pair(&dir.0, "fixture", giver, taker, "workspace-write+never");
    let home = dir.0.join("taker");
    let receipt = pair.give("before", &json!({"access":"parent"}));
    let earlier = receipt["tasks"][0]["child"].as_str().unwrap().to_owned();
    pair.ends_well(&earlier, 1, "workspace-write+never");
    let briefs = || std::fs::read_to_string(home.join("briefs")).unwrap();
    assert_eq!(briefs(), "Look\n");
    let requirements = json!({"allowedSandboxModes":["read-only"]});
    replace(&home, "requirements", &requirements);
    let receipt = pair.give("one", &json!({"access":"parent"}));
    let child = receipt["tasks"][0]["child"].as_str().unwrap().to_owned();
    let record = pair.ends(&child, 1);
    assert_eq!(record["turns"][0]["state"], "failed", "{record}");
    let error = record["turns"][0]["error"].as_str().unwrap();
    assert!(error.contains("no longer allows this thread’s access"), "{error}");
    let refresh = json!({"op":"models","instance":"taker","cwd":pair.folder,"refresh":true});
    assert_eq!(call(&mut pair.peer, refresh)["reply"], "models");
    let target = pair.target();
    assert_eq!(
        (&target["access"], &target["why"]),
        (&json!("commands"), &json!(ONLY_READS))
    );
    let again = pair.give("again", &json!({"continue_child":earlier}));
    assert_eq!(again["code"], "refused", "{again}");
    let why = again["message"].as_str().unwrap();
    assert!(why.contains("the access this child would have now"), "{again}");
    assert_eq!(resume(&mut pair.peer, &earlier)["turns"].as_array().unwrap().len(), 1);
    assert_eq!(briefs(), "Look\n");
}

#[test]
fn a_fork_keeps_a_mode_codex_no_longer_lists_as_its_source_does() {
    let dir = TempDir::new();
    let giver = stub(&dir.0, "giver", &[never_asks()]);
    let taker = stub(&dir.0, "taker", &[]);
    let mode = "workspace-write+never";
    let mut pair = pair(&dir.0, "fixture", giver, taker, mode);
    let configure = |sandbox: &str| {
        let config = json!({"sandbox_mode":sandbox,"approval_policy":"never"});
        replace(&dir.0.join("giver"), "configured", &config);
    };
    for (sandbox, kept) in [("danger-full-access", mode), ("read-only", "read-only+never")] {
        let fork = pair.fork(sandbox);
        configure(sandbox);
        pair.goes_on(&fork, kept);
    }
}

#[test]
fn a_child_or_side_whose_session_never_opened_takes_the_next_message_in_the_mode_it_was_given() {
    let dir = TempDir::new();
    let giver = stub(&dir.0, "giver", &[never_asks()]);
    let taker = stub(&dir.0, "taker", &[]);
    let mode = "workspace-write+never";
    let mut pair = pair(&dir.0, "fixture", giver, taker, mode);
    let wider = json!({"sandbox_mode":"danger-full-access","approval_policy":"never"});
    replace(&dir.0.join("giver"), "configured", &wider);
    sessions_open(&dir.0.join("giver"), false);
    sessions_open(&dir.0.join("taker"), false);
    let receipt = pair.give("one", &json!({"access":"parent"}));
    let child = receipt["tasks"][0]["child"].as_str().unwrap().to_owned();
    pair.takes_result(2, mode);
    let side = pair.side("0");
    for (thread, home) in [(child, "taker"), (side, "giver")] {
        let record = pair.ends(&thread, 1);
        assert_eq!(record["turns"][0]["state"], "failed", "{record}");
        sessions_open(&dir.0.join(home), true);
        pair.goes_on(&thread, mode);
    }
}

#[test]
fn a_mode_the_person_picks_in_a_fork_side_or_child_runs_though_codex_now_starts_stricter() {
    let dir = TempDir::new();
    let full = json!({"sandbox_mode":"danger-full-access","approval_policy":"never"});
    let giver = stub(&dir.0, "giver", &[("configured", full)]);
    let taker = stub(&dir.0, "taker", &[]);
    let mode = "unrestricted";
    let mut pair = pair(&dir.0, "fixture", giver, taker, mode);
    let home = dir.0.join("giver");
    let child = |pair: &mut Pair, key: &str| {
        let receipt = pair.give(key, &json!({"instance":"giver","access":"parent"}));
        assert_eq!(receipt["reply"], "delegated", "{receipt}");
        receipt["tasks"][0]["child"].as_str().unwrap().to_owned()
    };
    let opened_fork = pair.fork("opened");
    pair.goes_on(&opened_fork, mode);
    let opened_side = pair.side("0");
    pair.ends_well(&opened_side, 1, mode);
    let opened_child = child(&mut pair, "opened");
    pair.ends_well(&opened_child, 1, mode);
    pair.takes_result(2, mode);
    sessions_open(&home, false);
    let unopened_fork = pair.fork("unopened");
    let unopened_side = pair.side("1");
    let unopened_child = child(&mut pair, "unopened");
    for thread in [&unopened_side, &unopened_child] {
        let record = pair.ends(thread, 1);
        assert_eq!(record["turns"][0]["state"], "failed", "{record}");
    }
    pair.takes_result(3, mode);
    sessions_open(&home, true);
    replace(&home, "configured", &json!({"sandbox_mode":"read-only"}));
    let opened = [opened_fork, opened_side, opened_child];
    let unopened = [unopened_fork, unopened_side, unopened_child];
    for thread in &opened {
        pair.goes_on(thread, "read-only");
    }
    for thread in opened.iter().chain(&unopened) {
        pair.picks(thread, mode);
        pair.goes_on(thread, mode);
        pair.goes_on(thread, mode);
    }
}

const LOWERED: &str = "read-only+never";

fn codex_starts(dir: &Path, sandbox: &str) {
    let config = json!({"sandbox_mode":sandbox,"approval_policy":"never"});
    replace(&dir.join("giver"), "configured", &config);
}

fn pair_that_starts(dir: &Path, sandbox: &str, mode: &str) -> Pair {
    let config = json!({"sandbox_mode":sandbox,"approval_policy":"never"});
    let giver = stub(dir, "giver", &[("configured", config)]);
    let taker = stub(dir, "taker", &[]);
    pair(dir, "fixture", giver, taker, mode)
}

fn remove_sessions(db: &rusqlite::Connection) {
    let removed = "UPDATE threads SET harness_session_id=NULL,access_session_id=NULL";
    db.execute(removed, []).unwrap();
}

#[test]
fn a_fork_and_its_source_are_lowered_alike_whatever_happens_to_the_other_first() {
    let full = "unrestricted";
    let stricter = json!({"sandbox_mode":"read-only","approval_policy":"never"});
    let between = json!({"sandbox_mode":"workspace-write"});
    let cases = [(full, stricter, LOWERED), ("read-only", between, "read-only")];
    let events = [
        "fork",
        "source",
        "deleted",
        "moved",
        "picked again",
        "restarted",
        "removed",
    ];
    for (first, (mode, default, kept)) in events.iter().flat_map(|first| cases.iter().map(|case| (*first, case))) {
        let dir = TempDir::new();
        let mut pair = pair_that_starts(&dir.0, "danger-full-access", full);
        let source = pair.parent.clone();
        if *mode != full {
            pair.picks(&source, mode);
            pair.goes_on(&source, mode);
        }
        let fork = pair.fork("fork");
        replace(&dir.0.join("giver"), "configured", default);
        match first {
            "source" => pair.goes_on(&source, kept),
            "deleted" => {
                let deleted = call(&mut pair.peer, json!({"op":"delete","thread":source}));
                assert_eq!(deleted["reply"], "deleted", "{deleted}");
            }
            "moved" => pair.picks(&source, "workspace-write"),
            "picked again" => {
                pair.picks(&source, full);
                pair.goes_on(&source, full);
            }
            "restarted" => pair.restarts(&dir.0, |_| {}),
            "removed" => pair.restarts(&dir.0, remove_sessions),
            _ => {}
        }
        pair.goes_on(&fork, kept);
        if matches!(first, "fork" | "removed") {
            pair.goes_on(&source, kept);
        }
    }
}

#[test]
fn a_child_or_side_that_never_opened_is_lowered_the_same_attached_or_independent() {
    let dir = TempDir::new();
    let mode = "unrestricted";
    let mut pair = pair_that_starts(&dir.0, "danger-full-access", mode);
    let home = dir.0.join("giver");
    sessions_open(&home, false);
    let mut threads = Vec::new();
    for key in ["0", "1", "2"] {
        let receipt = pair.give(key, &json!({"instance":"giver","access":"parent"}));
        let task = &receipt["tasks"][0];
        let child = task["child"].as_str().unwrap().to_owned();
        let promote = json!({"op":"promote","thread":child,"task":task["task"]});
        let side = pair.side(key);
        let promote_side = json!({"op":"promote-side","thread":side,"parent":pair.parent});
        for (thread, promote) in [(child, promote), (side, promote_side)] {
            let record = pair.ends(&thread, 1);
            assert_eq!(record["turns"][0]["state"], "failed", "{record}");
            threads.push((key, thread, promote));
        }
        pair.takes_result(threads.len() as u64 / 2 + 1, mode);
    }
    sessions_open(&home, true);
    let promotes = |pair: &mut Pair, when: &str| {
        for (_, _, promote) in threads.iter().filter(|(key, ..)| *key == when) {
            assert_eq!(call(&mut pair.peer, promote.clone())["reply"], "ok");
        }
    };
    promotes(&mut pair, "0");
    codex_starts(&dir.0, "read-only");
    promotes(&mut pair, "1");
    for (_, thread, _) in &threads {
        pair.goes_on(thread, LOWERED);
    }
}

#[test]
fn a_fork_keeps_its_mode_when_codex_and_then_the_person_give_its_source_more() {
    let dir = TempDir::new();
    let mode = "workspace-write+never";
    let mut pair = pair_that_starts(&dir.0, "workspace-write", mode);
    let source = pair.parent.clone();
    let fork = pair.fork("fork");
    codex_starts(&dir.0, "danger-full-access");
    pair.picks(&source, "unrestricted");
    pair.goes_on(&fork, mode);
    pair.goes_on(&source, "unrestricted");
}

#[test]
fn a_picked_mode_holds_until_codex_confirmed_it_and_then_follows_the_default() {
    for picked in ["unrestricted", "workspace-write+never"] {
        for confirmed in [false, true] {
            let dir = TempDir::new();
            let mut pair = pair_that_starts(&dir.0, "workspace-write", "workspace-write+never");
            let thread = pair.parent.clone();
            pair.picks(&thread, picked);
            if confirmed {
                pair.goes_on(&thread, picked);
            }
            codex_starts(&dir.0, "read-only");
            pair.restarts(&dir.0, remove_sessions);
            pair.goes_on(&thread, if confirmed { LOWERED } else { picked });
            pair.picks(&thread, "workspace-write");
            let requirements = json!({"allowedSandboxModes":["read-only"]});
            replace(&dir.0.join("giver"), "requirements", &requirements);
            let sent = call(&mut pair.peer, json!({"op":"send","thread":thread,"text":"Go on"}));
            let turn = sent["turn"].as_u64().unwrap();
            let record = pair.ends(&thread, turn);
            let ended = &record["turns"][turn as usize - 1];
            assert_eq!(ended["state"], "failed", "{record}");
            assert!(ended["error"].as_str().unwrap().contains("policy"), "{record}");
        }
    }
}

fn release(dir: &Path, thread: &str) {
    std::fs::write(dir.join("giver").join(format!("release-{thread}")), "").unwrap();
}

#[test]
fn a_waiting_message_starts_on_a_live_session_with_the_access_its_thread_goes_on_with() {
    let full = "danger-full-access";
    let cases = [
        (full, "unrestricted", "read-only", LOWERED),
        (
            "workspace-write",
            "workspace-write+never",
            full,
            "workspace-write+never",
        ),
    ];
    for (first, mode, then, kept) in cases {
        let dir = TempDir::new();
        let mut pair = pair_that_starts(&dir.0, first, mode);
        let parent = pair.parent.clone();
        let receipt = pair.give("one", &json!({"instance":"giver","access":"parent"}));
        let child = receipt["tasks"][0]["child"].as_str().unwrap().to_owned();
        pair.ends_well(&child, 1, mode);
        pair.takes_result(2, mode);
        codex_starts(&dir.0, "read-only");
        pair.goes_on(&parent, LOWERED);
        codex_starts(&dir.0, first);
        pair.holds(&child, &dir.0.join("giver"));
        pair.adds(&child, None, "Go on");
        assert_eq!(pair.waiting(&child), 1);
        codex_starts(&dir.0, then);
        pair.picks(&parent, "unrestricted");
        release(&dir.0, &child);
        wait_within(real_client::PATIENCE, "the waiting message to begin", || {
            resume(&mut pair.peer, &child)["turns"].as_array().unwrap().len() == 3
        });
        pair.ends_well(&child, 3, kept);
    }
}

#[test]
fn a_mode_a_message_names_goes_with_the_message_and_stays_with_no_thread_it_did_not_go_to() {
    let starts = [
        ("danger-full-access", "unrestricted"),
        ("workspace-write", "workspace-write+never"),
    ];
    let ends = ["steered", "taken back", "stopped", "goes"];
    for (end, (sandbox, full)) in ends.iter().flat_map(|end| starts.iter().map(|start| (*end, *start))) {
        let dir = TempDir::new();
        let mut pair = pair_that_starts(&dir.0, sandbox, full);
        let thread = pair.parent.clone();
        pair.holds(&thread, &dir.0.join("giver"));
        let other = pair.sends(&thread, Some("read-only"), "Go on");
        assert_eq!(other["code"], "working", "{other}");
        if end == "steered" {
            pair.adds(&thread, Some(full), "steered");
            assert_eq!(pair.waiting(&thread), 0);
        } else {
            let message = pair.adds(&thread, Some(full), "Go on");
            assert_eq!(pair.waiting(&thread), 1);
            if end == "taken back" {
                let back = json!({"op":"unqueue","thread":thread,"queued":message});
                assert_eq!(call(&mut pair.peer, back)["reply"], "ok");
            }
        }
        codex_starts(&dir.0, "read-only");
        if end == "stopped" {
            let stopped = call(&mut pair.peer, json!({"op":"stop","thread":thread}));
            assert_ne!(stopped["reply"], "error", "{stopped}");
        } else {
            release(&dir.0, &thread);
        }
        pair.ends(&thread, 2);
        if end == "goes" {
            wait_within(real_client::PATIENCE, "the waiting message to begin", || {
                resume(&mut pair.peer, &thread)["turns"].as_array().unwrap().len() == 3
            });
            pair.ends_well(&thread, 3, full);
        } else {
            pair.goes_on(&thread, LOWERED);
        }
    }
}

#[test]
fn a_waiting_message_goes_in_the_mode_its_thread_keeps_once_the_thread_is_independent() {
    for side in [false, true] {
        let dir = TempDir::new();
        let (full, stricter) = ("unrestricted", "read-only");
        let mut pair = pair_that_starts(&dir.0, "danger-full-access", full);
        let parent = pair.parent.clone();
        let (thread, promote) = if side {
            let side = pair.side("0");
            let promote = json!({"op":"promote-side","thread":side,"parent":parent});
            (side, promote)
        } else {
            let receipt = pair.give("one", &json!({"instance":"giver","access":"parent"}));
            let task = &receipt["tasks"][0];
            let child = task["child"].as_str().unwrap().to_owned();
            pair.takes_result(2, full);
            let promote = json!({"op":"promote","thread":child,"task":task["task"]});
            (child, promote)
        };
        pair.ends_well(&thread, 1, full);
        pair.holds(&thread, &dir.0.join("giver"));
        pair.adds(&thread, Some(full), "Go on");
        assert_eq!(pair.waiting(&thread), 1);
        pair.restarts(&dir.0, |_| ());
        assert_eq!(pair.waiting(&thread), 1);
        pair.picks(&parent, stricter);
        assert_eq!(resume(&mut pair.peer, &thread)["mode"], stricter);
        assert_eq!(call(&mut pair.peer, promote)["reply"], "ok");
        let sent = pair.sends(&thread, None, "Then this");
        assert_ne!(sent["reply"], "error", "{sent}");
        wait_within(real_client::PATIENCE, "both messages to begin", || {
            resume(&mut pair.peer, &thread)["turns"].as_array().unwrap().len() == 4
        });
        for (turn, text) in [(3, "Go on"), (4, "Then this")] {
            pair.ends_well(&thread, turn, stricter);
            let record = resume(&mut pair.peer, &thread);
            assert_eq!(record["turns"][turn as usize - 1]["message"], text, "{record}");
        }
        let prompts = std::fs::read_to_string(dir.0.join("giver/prompts")).unwrap();
        let prompts = prompts.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
        let last = prompts.filter(|prompt| prompt[0] == *thread).skip(2);
        let reached: Vec<_> = last.map(|prompt| json!([prompt[1], prompt[2], prompt[3]])).collect();
        let expected = ["Go on", "Then this"].map(|text| json!([text, "readOnly", "on-request"]));
        assert_eq!(reached, expected, "Side {side}");
    }
}

#[test]
fn a_mode_named_by_a_message_codex_never_opened_is_only_the_threads_own() {
    let dir = TempDir::new();
    let full = "unrestricted";
    let mut pair = pair_that_starts(&dir.0, "danger-full-access", full);
    let home = dir.0.join("giver");
    let thread = pair.fork("one");
    pair.goes_on(&thread, full);
    pair.restarts(&dir.0, remove_sessions);
    sessions_open(&home, false);
    let sent = pair.sends(&thread, Some(full), "Go on");
    assert_eq!(sent["reply"], "sent", "{sent}");
    let record = pair.ends(&thread, 3);
    assert_eq!(record["turns"][2]["state"], "failed", "{record}");
    sessions_open(&home, true);
    codex_starts(&dir.0, "read-only");
    pair.goes_on(&thread, LOWERED);
}

#[test]
fn a_fork_keeps_a_picked_mode_that_codex_has_not_confirmed_where_nothing_else_is_known() {
    let dir = TempDir::new();
    let mode = "workspace-write";
    let mut pair = pair_that_starts(&dir.0, "danger-full-access", "unrestricted");
    let home = dir.0.join("giver");
    sessions_open(&home, false);
    let sent = call(
        &mut pair.peer,
        json!({"op":"send","instance":"giver","model":"fixture","cwd":pair.folder,"mode":mode,"text":"Look"}),
    );
    let unopened = sent["thread"].as_str().unwrap().to_owned();
    pair.ends(&unopened, 1);
    let sent = pair.sends(&unopened, None, "Look again");
    assert_eq!(sent["reply"], "sent", "{sent}");
    pair.ends(&unopened, 2);
    let moved = pair.parent.clone();
    pair.moves_to(&moved, "taker");
    pair.picks(&moved, mode);
    let forks = [
        (&unopened, json!({"turn":2,"message":"message"}), true),
        (&unopened, json!({"turn":1,"message":"message"}), false),
        (&moved, json!({"turn":1,"message":"reply"}), false),
    ];
    let forks = forks.map(|(source, point, before)| {
        let key = format!("{point}{before}");
        let fork = json!({"op":"fork-thread","thread":source,"key":key,"point":point,"before":before});
        let fork = call(&mut pair.peer, fork);
        assert_eq!(fork["reply"], "forked", "{fork}");
        fork["thread"].as_str().unwrap().to_owned()
    });
    sessions_open(&home, true);
    for thread in forks.iter().chain([&unopened, &moved]) {
        pair.goes_on(thread, mode);
    }
}

#[test]
fn a_child_its_parent_continues_is_lowered_as_a_message_to_it_would_be() {
    for continued in [true, false] {
        for independent in [true, false] {
            let dir = TempDir::new();
            let (full, stricter) = ("unrestricted", "read-only");
            let mut pair = pair_that_starts(&dir.0, "danger-full-access", full);
            let parent = pair.parent.clone();
            let receipt = pair.give("one", &json!({"instance":"giver","access":"parent"}));
            let mut task = receipt["tasks"][0]["task"].clone();
            let child = receipt["tasks"][0]["child"].as_str().unwrap().to_owned();
            pair.ends_well(&child, 1, full);
            pair.takes_result(2, full);
            pair.picks(&parent, stricter);
            replace(&dir.0.join("giver"), "configured", &json!({"sandbox_mode":stricter}));
            pair.goes_on(&parent, stricter);
            if continued {
                let receipt = pair.continues(&child, "two");
                assert_eq!(receipt["reply"], "delegated", "{receipt}");
                task = receipt["tasks"][0]["task"].clone();
                pair.ends_well(&child, 2, stricter);
                pair.takes_result(4, stricter);
            } else {
                pair.goes_on(&child, stricter);
            }
            pair.picks(&parent, full);
            pair.goes_on(&parent, full);
            if independent {
                let promoted = json!({"op":"promote","thread":child,"task":task});
                assert_eq!(call(&mut pair.peer, promoted)["reply"], "ok");
            }
            pair.goes_on(&child, stricter);
        }
    }
}

#[test]
fn a_delegate_codex_now_gives_less_than_its_assignment_says_gets_no_brief() {
    for continued in [false, true] {
        let dir = TempDir::new();
        let full = "unrestricted";
        let mut pair = pair_that_starts(&dir.0, "danger-full-access", full);
        let mut fields = json!({"instance":"giver","access":"parent"});
        if continued {
            let receipt = pair.give("one", &fields);
            let earlier = receipt["tasks"][0]["child"].as_str().unwrap().to_owned();
            pair.ends_well(&earlier, 1, full);
            pair.takes_result(2, full);
            fields["continue_child"] = json!(earlier);
        }
        let sent = || std::fs::read_to_string(dir.0.join("giver/briefs")).unwrap_or_default();
        let earlier = sent();
        codex_starts(&dir.0, "read-only");
        let receipt = pair.give("two", &fields);
        let task = &receipt["tasks"][0];
        assert_eq!(task["mode"], full, "{receipt}");
        let (child, turn) = (task["child"].as_str().unwrap(), 1 + u64::from(continued));
        let record = pair.ends(child, turn);
        let ended = &record["turns"][turn as usize - 1];
        assert_eq!(ended["state"], "failed", "{record}");
        assert!(ended["error"].as_str().unwrap().contains("allows less"), "{record}");
        pair.takes_result(turn + 1, LOWERED);
        assert_eq!(sent(), earlier);
        pair.goes_on(child, LOWERED);
    }
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_delegate_on_another_instance_gets_modes_that_instance_does_not_list() {
    for (config, mode) in [
        (
            "sandbox_mode = \"workspace-write\"\napproval_policy = \"never\"",
            "workspace-write+never",
        ),
        (
            "sandbox_mode = \"danger-full-access\"\napproval_policy = \"never\"\napprovals_reviewer = \"auto_review\"",
            "unrestricted+automatic",
        ),
    ] {
        let dir = TempDir::new();
        let mut models = Vec::new();
        let [giver, taker] = [("giver", config), ("taker", "")].map(|(id, config)| {
            let place = dir.0.join(id);
            std::fs::create_dir(&place).unwrap();
            let (model, mut instance) = real_client::real_codex(&place, real_client::PLAIN_CALLS, &json!([]));
            models.push(model);
            let file = place.join("real/config.toml");
            let written = std::fs::read_to_string(&file).unwrap();
            std::fs::write(&file, format!("{config}\n{written}")).unwrap();
            instance["id"] = json!(id);
            instance["name"] = json!(id);
            instance
        });
        a_delegate_keeps_the_mode_of_a_parent_on_another_instance(&dir.0, real_client::PLAIN_CALLS, giver, taker, mode);
    }
}

#[test]
fn only_the_saved_instances_user_layer_can_change_and_codex_checks_its_version() {
    use std::fs;
    let dir = TempDir::new();
    let home = dir.0.join("work");
    fs::create_dir(&home).unwrap();
    let path = home.join("config.toml");
    fs::write(&path, "").unwrap();
    fs::write(home.join("requirements"), "null").unwrap();
    let original = json!({"approval_policy":"on-request","sandbox_mode":"workspace-write"});
    fs::write(home.join("configured"), original.to_string()).unwrap();
    let lever = start_with_instances(&dir.0, vec![codex_instance("work", "Work", &home)]);
    let mut peer = handshake(&lever.person);
    let read = json!({"op":"instance-access","id":"work"});
    let change =
        |version: &Value| json!({"op":"instance-access","id":"work","change":{"choice":"auto","version":version}});
    let origin = |source: Value| fs::write(home.join("access-source"), source.to_string()).unwrap();
    origin(json!({"type":"user"}));
    let offered = call(&mut peer, read.clone());
    assert_eq!(offered["source"], "user", "{offered}");
    assert!(offered["version"].is_string());
    let request = change(&offered["version"]);
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
    for settings in [
        original.clone(),
        json!({"sandbox_workspace_write":{"network_access":true}}),
        json!({"sandbox_workspace_write":{"exclude_slash_tmp":true}}),
        json!({"sandbox_workspace_write":{"exclude_tmpdir_env_var":true}}),
    ] {
        fs::write(home.join("configured"), settings.to_string()).unwrap();
        for (name, expected) in [
            (json!({"type":"project"}), "project"),
            (json!({"type":"user","profile":"work"}), "profile"),
            (json!({"type":"system"}), "managed"),
            (json!({"type":"sessionFlags"}), "managed"),
            (json!({"type":"user","file":"/other/config.toml"}), "managed"),
        ] {
            origin(name);
            let protected = call(&mut peer, request.clone());
            assert_eq!(protected["source"], expected, "{protected}");
            assert_eq!(protected["conflict"], true);
            assert!(protected["version"].is_null() && !home.join("batch").exists());
        }
    }
    fs::write(home.join("configured"), original.to_string()).unwrap();
    origin(json!({"type":"user"}));
    fs::write(home.join("requirements"), r#"{"allowedSandboxModes":["read-only"]}"#).unwrap();
    let managed = call(&mut peer, request.clone());
    assert_eq!(managed["source"], "managed");
    assert_eq!(managed["mode"], "choose-access");
    assert!(managed["version"].is_null());
    for limits in [
        json!("unknown"),
        json!({"futureAccessRule":true}),
        json!({"autoReview":{"requiredOnModels":["example"]}}),
    ] {
        fs::write(home.join("requirements"), limits.to_string()).unwrap();
        let locked = call(&mut peer, request.clone());
        assert_eq!(locked["source"], "managed", "{locked}");
        assert!(locked["version"].is_null());
    }
    assert!(!home.join("batch").exists());
    fs::write(home.join("requirements"), "null").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let request = change(&call(&mut peer, read)["version"]);
    fs::write(home.join("intervene"), r#"{"sandbox_mode":"read-only"}"#).unwrap();
    let conflict = call(&mut peer, request);
    assert_eq!(conflict["conflict"], true, "{conflict}");
    assert_eq!(conflict["mode"], "read-only");
    fs::remove_file(home.join("intervene")).unwrap();
    let saved = call(&mut peer, change(&conflict["version"]));
    assert_eq!(saved["mode"], "workspace-write+automatic", "{saved}");
    assert_eq!(saved["conflict"], false);
    let batch: Value = serde_json::from_slice(&fs::read(home.join("batch")).unwrap()).unwrap();
    assert_eq!(batch["filePath"], json!(path));
    assert_eq!(
        batch["edits"],
        json!([
            {"keyPath":"approval_policy","value":"on-request","mergeStrategy":"replace"},
            {"keyPath":"sandbox_mode","value":"workspace-write","mergeStrategy":"replace"},
            {"keyPath":"approvals_reviewer","value":"auto_review","mergeStrategy":"replace"}
        ])
    );
    assert!(!dir.0.join("batch").exists());
}

#[test]
fn changing_access_preserves_threads_that_started_in_trusted_folders() {
    use std::fs;
    for project in [false, true] {
        let dir = TempDir::new();
        for (name, contents) in [
            ("config.toml", ""),
            ("requirements", "null"),
            ("configured", r#"{"approval_policy":"on-request"}"#),
            ("access-source", r#"{"type":"user"}"#),
            ("trusted", "/tmp"),
        ] {
            fs::write(dir.0.join(name), contents).unwrap();
        }
        let (before, after) = if project {
            fs::write(dir.0.join("configured"), r#"{"approval_policy":"on-request","sandbox_mode":"workspace-write","approvals_reviewer":"auto_review"}"#).unwrap();
            fs::write(dir.0.join("access-project"), r#"{"sandbox_mode":"workspace-write"}"#).unwrap();
            ("workspace-write+automatic", "workspace-write")
        } else {
            ("workspace-write", "read-only")
        };
        let lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let message = |peer: &mut UnixStream, existing: Option<&str>, mode: &str| {
            let (id, n) = send(peer, existing, "hello");
            let events = turn_events(peer, &id, n);
            assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
            assert_eq!(resume(peer, &id)["mode"], mode);
            id
        };
        let existing = message(&mut peer, None, before);
        let settings = call(&mut peer, json!({"op":"instance-access","id":"fixture"}));
        assert_eq!(
            settings["mode"],
            if project { before } else { "read-only" },
            "{settings}"
        );
        assert_eq!(settings["complete"], project);
        let save = |settings: &Value| json!({"op":"instance-access","id":"fixture","change":{"choice":"ask-first","version":settings["version"]}});
        fs::write(dir.0.join("late-edit"), "# keep my comment").unwrap();
        let latest = call(&mut peer, save(&settings));
        assert_eq!(latest["conflict"], true, "{latest}");
        assert_eq!(latest["mode"], settings["mode"]);
        assert_ne!(latest["version"], settings["version"]);
        assert!(!dir.0.join("batch").exists());
        let saved = call(&mut peer, save(&latest));
        assert_eq!(saved["conflict"], false, "{saved}");
        assert_eq!(saved["complete"], true);
        message(&mut peer, None, after);
        message(&mut peer, Some(&existing), before);
        if project {
            fs::write(dir.0.join("access-project"), r#"{"sandbox_mode":"read-only"}"#).unwrap();
            fs::write(dir.0.join("record-prompts"), "").unwrap();
            let (thread, turn) = send(&mut peer, Some(&existing), "after the folder change");
            let choice = read_until(&mut peer, |v| {
                matches!(v["event"].as_str(), Some("request" | "failed" | "done"))
            });
            assert_eq!(choice["kind"], "choose-access", "{choice}");
            assert!(!dir.0.join("prompts").exists());
            let answer = json!({"op":"answer","thread":thread,"request":choice["request"],"answer":"read-only"});
            assert_eq!(call(&mut peer, answer)["reply"], "ok");
            assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), "answered");
            assert_eq!(resume(&mut peer, &thread)["mode"], "read-only");
            assert_eq!(fs::read_to_string(dir.0.join("prompts")).unwrap().lines().count(), 1);
        }
    }
}

#[test]
fn a_project_keeps_its_sandbox_and_an_existing_thread_keeps_its_explicit_mode() {
    use std::fs;
    for (user, project, chosen, choice) in [
        (
            r#"{"sandbox_mode":"read-only"}"#,
            "read-only",
            "workspace-write+automatic",
            "full-access",
        ),
        ("{}", "workspace-write", "unrestricted", "full-access"),
        (r#"{"sandbox_mode":"read-only"}"#, "read-only", "unrestricted", "auto"),
    ] {
        let dir = TempDir::new();
        for (name, contents) in [
            ("config.toml", ""),
            ("requirements", "null"),
            ("configured", user),
            ("access-source", r#"{"type":"user"}"#),
            ("trusted", "/tmp"),
        ] {
            fs::write(dir.0.join(name), contents).unwrap();
        }
        fs::write(
            dir.0.join("access-project"),
            json!({"sandbox_mode":project}).to_string(),
        )
        .unwrap();
        let lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let sent = call(
            &mut peer,
            json!({"op":"send","cwd":"/tmp","instance":"fixture","mode":chosen,"text":"hello"}),
        );
        let id = sent["thread"].as_str().unwrap();
        let events = turn_events(&mut peer, id, 1);
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
        assert_eq!(resume(&mut peer, id)["mode"], chosen);
        let settings = call(&mut peer, json!({"op":"instance-access","id":"fixture"}));
        let saved = call(
            &mut peer,
            json!({"op":"instance-access","id":"fixture","change":{"choice":choice,"version":settings["version"]}}),
        );
        assert_eq!(saved["conflict"], false, "{saved}");
        let (_, turn) = send(&mut peer, Some(id), "again");
        let events = turn_events(&mut peer, id, turn);
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
        assert_eq!(resume(&mut peer, id)["mode"], chosen);
    }
}

#[test]
fn a_delayed_save_reply_rechecks_the_file_and_keeps_existing_threads() {
    use std::fs;
    for reply in ["delay-write", "lost-reply"] {
        let dir = TempDir::new();
        for (name, contents) in [
            ("config.toml", ""),
            ("requirements", "null"),
            (
                "configured",
                r#"{"sandbox_mode":"workspace-write","approvals_reviewer":"user"}"#,
            ),
            ("access-source", r#"{"type":"user"}"#),
            (reply, ""),
        ] {
            fs::write(dir.0.join(name), contents).unwrap();
        }
        let mut other = codex_instance("other", "Other", &dir.0);
        other["enabled"] = json!(false);
        other["sensitive_env"] = json!(["CODEX_HOME"]);
        let mut spare = codex_instance("spare", "Spare", &dir.0);
        spare["sensitive_env"] = json!(["HOME"]);
        let lever = start_with_instances(&dir.0, vec![other, spare]);
        let mut peer = handshake(&lever.person);
        peer.set_read_timeout(Some(real_client::PATIENCE)).unwrap();
        let (thread, first) = send(&mut peer, None, "hello");
        assert_eq!(turn_events(&mut peer, &thread, first).last().unwrap()["event"], "done");
        assert_eq!(resume(&mut peer, &thread)["mode"], "workspace-write");
        let settings = call(&mut peer, json!({"op":"instance-access","id":"fixture"}));
        let save = json!({"op":"instance-access","id":"fixture","change":{"choice":"ask-first","version":settings["version"]}});
        if reply == "delay-write" {
            fs::write(dir.0.join("fail-after-save"), "").unwrap();
        }
        let current = call(&mut peer, save);
        if reply == "delay-write" {
            assert!(
                current["message"].as_str().unwrap().contains("Codex saved access"),
                "{current}"
            );
            fs::remove_file(dir.0.join("fail-after-save")).unwrap();
        } else {
            assert_eq!(current["mode"], "read-only", "{current}");
            assert_eq!(current["conflict"], true);
        }
        let (_, second) = send(&mut peer, Some(&thread), "again");
        assert_eq!(turn_events(&mut peer, &thread, second).last().unwrap()["event"], "done");
        assert_eq!(resume(&mut peer, &thread)["mode"], "workspace-write");
    }
}

#[test]
fn a_saved_change_preserves_older_threads_and_another_instances_own_profile() {
    use std::fs;
    let dir = TempDir::new();
    let work = dir.0.join("work");
    fs::create_dir(&work).unwrap();
    for (name, contents) in [
        ("config.toml", ""),
        ("requirements", "null"),
        (
            "configured",
            r#"{"sandbox_mode":"workspace-write","approvals_reviewer":"user"}"#,
        ),
        ("access-source", r#"{"type":"user"}"#),
    ] {
        fs::write(dir.0.join(name), contents).unwrap();
    }
    let mut other = codex_instance("other", "Other", &dir.0);
    other["env"] = json!({"FIXTURE_PROFILE":"work"});
    let lever = start_with_instances(&dir.0, vec![other]);
    let mut peer = handshake(&lever.person);
    let message = |peer: &mut UnixStream, instance: &str, thread: Option<&str>, expected: &str| {
        let sent = call(
            peer,
            json!({"op":"send","cwd":work,"instance":instance,"thread":thread,"text":"hello"}),
        );
        let id = sent["thread"].as_str().unwrap();
        let events = turn_events(peer, id, sent["turn"].as_u64().unwrap());
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
        assert_eq!(resume(peer, id)["mode"], expected);
        id.to_owned()
    };
    let original = message(&mut peer, "fixture", None, "workspace-write");
    fs::write(
        dir.0.join("configured"),
        r#"{"sandbox_mode":"danger-full-access","approval_policy":"never","approvals_reviewer":"user"}"#,
    )
    .unwrap();
    let profiled = message(&mut peer, "other", None, "unrestricted+on-request");
    let settings = call(&mut peer, json!({"op":"instance-access","id":"fixture"}));
    let save =
        json!({"op":"instance-access","id":"fixture","change":{"choice":"ask-first","version":settings["version"]}});
    use std::os::unix::fs::PermissionsExt;
    if my_uid() != 0 {
        fs::set_permissions(&work, fs::Permissions::from_mode(0o444)).unwrap();
        let denied = call(&mut peer, save.clone());
        fs::set_permissions(&work, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(denied["reply"], "error", "{denied}");
        assert!(!dir.0.join("batch").exists());
    }
    fs::rename(&work, dir.0.join("away")).unwrap();
    let refused = call(&mut peer, save.clone());
    assert_eq!(refused["reply"], "error", "{refused}");
    assert!(!dir.0.join("batch").exists());
    fs::rename(dir.0.join("away"), &work).unwrap();
    let archive = |peer: &mut UnixStream, archived| {
        for thread in [&original, &profiled] {
            let response = call(peer, json!({"op":"archive","thread":thread,"archived":archived}));
            assert_eq!(response["reply"], "archived", "{response}");
        }
    };
    archive(&mut peer, true);
    fs::rename(&work, dir.0.join("away")).unwrap();
    let refused = call(&mut peer, save.clone());
    assert!(
        refused["message"].as_str().unwrap().contains("Restore access"),
        "{refused}"
    );
    assert!(!dir.0.join("batch").exists());
    fs::rename(dir.0.join("away"), &work).unwrap();
    fs::write(dir.0.join("fail-after-save"), "").unwrap();
    let saved = call(&mut peer, save);
    assert!(
        saved["message"].as_str().unwrap().contains("Codex saved access"),
        "{saved}"
    );
    fs::remove_file(dir.0.join("fail-after-save")).unwrap();
    archive(&mut peer, false);
    message(&mut peer, "other", Some(&profiled), "unrestricted+on-request");
    message(&mut peer, "fixture", Some(&original), "workspace-write");
    message(&mut peer, "fixture", None, "read-only");
}

#[test]
fn saving_ask_first_preserves_a_thread_started_with_no_file_access_setting() {
    let dir = TempDir::new();
    for (name, contents) in [
        ("config.toml", ""),
        ("requirements", "null"),
        ("configured", "{}"),
        ("access-source", r#"{"type":"user"}"#),
    ] {
        std::fs::write(dir.0.join(name), contents).unwrap();
    }
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let message = |peer: &mut UnixStream, thread: Option<&str>| {
        let (id, turn) = send(peer, thread, "hello");
        let events = turn_events(peer, &id, turn);
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
        let mode = resume(peer, &id)["mode"].as_str().unwrap().to_owned();
        (id, mode)
    };
    let (id, initial) = message(&mut peer, None);
    let settings = call(&mut peer, json!({"op":"instance-access","id":"fixture"}));
    let saved = call(
        &mut peer,
        json!({"op":"instance-access","id":"fixture","change":{"choice":"ask-first","version":settings["version"]}}),
    );
    assert_eq!(saved["conflict"], false, "{saved}");
    assert_eq!(message(&mut peer, None).1, "read-only");
    assert_eq!(message(&mut peer, Some(&id)).1, initial);
}
