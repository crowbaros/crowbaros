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

fn pair(dir: &Path, model: &str, giver: Value, taker: Value, mode: &str) -> Pair {
    let folder = dir.join("work");
    std::fs::create_dir(&folder).unwrap();
    let lever = start_with_instances(dir, vec![giver, taker]);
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
    pair.parent = sent["thread"].as_str().unwrap().to_owned();
    let parent = pair.parent.clone();
    pair.ends_well(&parent, 1, mode);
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
    let listed = ["read-only", "workspace-write", "unrestricted"];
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

fn stub(dir: &Path, id: &str, flags: &[(&str, Value)]) -> Value {
    let home = dir.join(id);
    std::fs::create_dir(&home).unwrap();
    for flag in ["workspace", "with-forks"] {
        std::fs::write(home.join(flag), "").unwrap();
    }
    for (flag, value) in flags {
        std::fs::write(home.join(flag), value.to_string()).unwrap();
    }
    codex_instance(id, id, &home)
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
    std::fs::write(home.join("requirements"), requirements.to_string()).unwrap();
    let receipt = pair.give("one", &json!({"access":"parent"}));
    let child = receipt["tasks"][0]["child"].as_str().unwrap().to_owned();
    let record = pair.ends(&child, 1);
    assert_eq!(record["turns"][0]["state"], "failed", "{record}");
    let error = record["turns"][0]["error"].as_str().unwrap();
    assert!(
        error.contains("no longer allows the access this work was given"),
        "{error}"
    );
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
    let source = pair.parent.clone();
    let configure = |sandbox: &str| {
        let config = json!({"sandbox_mode":sandbox,"approval_policy":"never"});
        std::fs::write(dir.0.join("giver/configured"), config.to_string()).unwrap();
    };
    for (sandbox, kept) in [("danger-full-access", mode), ("read-only", "read-only+never")] {
        let fork = json!({"op":"fork-thread","thread":source,"key":sandbox,"point":{"turn":1,"message":"reply"}});
        let fork = call(&mut pair.peer, fork);
        assert_eq!(fork["reply"], "forked", "{fork}");
        configure(sandbox);
        pair.goes_on(fork["thread"].as_str().unwrap(), kept);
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
    std::fs::write(dir.0.join("giver/configured"), wider.to_string()).unwrap();
    let broken = |home: &str, broken: bool| {
        let methods = if broken { "thread/start\nthread/fork" } else { "" };
        std::fs::write(dir.0.join(home).join("broken"), methods).unwrap();
    };
    broken("giver", true);
    broken("taker", true);
    let receipt = pair.give("one", &json!({"access":"parent"}));
    let child = receipt["tasks"][0]["child"].as_str().unwrap().to_owned();
    let mut drawer = handshake(&pair.lever.surface);
    let side = call(
        &mut drawer,
        json!({"op":"ask-side","draft_key":"0".repeat(32),"text":"What is left?","source":{
            "thread":pair.parent,"instance":"giver","cwd":pair.folder,"project":null,
            "model":"fixture","effort":"high"}}),
    );
    assert_eq!(side["reply"], "sent", "{side}");
    let side = side["thread"].as_str().unwrap().to_owned();
    for (thread, home) in [(child, "taker"), (side, "giver")] {
        let record = pair.ends(&thread, 1);
        assert_eq!(record["turns"][0]["state"], "failed", "{record}");
        broken(home, false);
        pair.goes_on(&thread, mode);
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
