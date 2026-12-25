//! Codex marks a repository as trusted when a session that may write there
//! begins, which changes its own default access for that folder.

use super::*;
use crate::claude_code::{claude_instance_json, wait_for_instance_state, write_stub_account};
use crate::projects::copies::git;
use std::path::PathBuf;

struct Tried<'a> {
    id: &'a str,
    model: &'a str,
}

fn fresh_repository(dir: &Path, name: &str) -> PathBuf {
    let folder = dir.join(name);
    std::fs::create_dir(&folder).unwrap();
    git(&folder, &["init", "-b", "main"]);
    folder
}

fn claude_parent(dir: &Path) -> Value {
    let account = dir.join("claude-account");
    write_stub_account(&account, "person@example.org");
    let script = crate::common::write_script(dir, &json!({"version":"2.1.345","rules":[]}));
    claude_instance_json("claude", "Claude Code", &script, None, Some(&account))
}

fn start_thread(peer: &mut UnixStream, folder: &Path, instance: &str, model: Option<&str>, mode: &str) -> String {
    let models = call(peer, json!({"op":"models","instance":instance,"cwd":folder}));
    assert_eq!(models["reply"], "models", "{models}");
    let sent = call(
        peer,
        json!({"op":"send","instance":instance,"model":model,"cwd":folder,"mode":mode,"text":"Look"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap().to_owned();
    ends_well(peer, &thread, 1, mode);
    thread
}

fn ends_well(peer: &mut UnixStream, thread: &str, turn: u64, mode: &str) {
    let events = turn_events(peer, thread, turn);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert_eq!(resume(peer, thread)["mode"], mode);
}

fn write_on(peer: &mut UnixStream, thread: &str, mode: &str) {
    let sent = call(peer, json!({"op":"send","thread":thread,"text":"Go on"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    ends_well(peer, thread, sent["turn"].as_u64().unwrap(), mode);
}

fn begin(dir: &Path, instance: Value) -> (RunningLever, UnixStream) {
    std::fs::write(dir.join("full"), "").unwrap();
    let lever = start_with_instances(dir, vec![instance, claude_parent(dir)]);
    let mut peer = handshake(&lever.person);
    peer.set_read_timeout(Some(real_client::PATIENCE)).unwrap();
    wait_for_instance_state(&mut peer, "claude", "signed-in");
    call(&mut peer, json!({"op":"instances"}));
    (lever, peer)
}

/// Starts, forks, moves and launches Codex threads in repositories that Codex
/// does not trust yet, and goes on with each after Codex does.
fn threads_keep_their_access(dir: &Path, tried: &Tried<'_>, instance: Value) {
    let (lever, mut peer) = begin(dir, instance);
    let mut drawer = handshake(&lever.surface);
    drawer.set_read_timeout(Some(real_client::PATIENCE)).unwrap();
    for mode in ["workspace-write", "unrestricted"] {
        let folder = fresh_repository(dir, mode);
        let kept = start_thread(&mut peer, &folder, tried.id, Some(tried.model), "read-only");
        let thread = start_thread(&mut peer, &folder, tried.id, Some(tried.model), mode);
        write_on(&mut peer, &thread, mode);
        write_on(&mut peer, &kept, "read-only");
        let effort = resume(&mut peer, &thread)["effort"].clone();
        let side = call(
            &mut drawer,
            json!({"op":"ask-side","draft_key":format!("{:032x}", mode.len()),"text":"What is left?","source":{
                "thread":thread,"instance":tried.id,"cwd":folder,"project":null,
                "model":tried.model,"effort":effort.as_str().unwrap_or_default()}}),
        );
        assert_eq!(side["reply"], "sent", "{side}");
        ends_well(&mut drawer, side["thread"].as_str().unwrap(), 1, mode);
        let fork = call(
            &mut peer,
            json!({"op":"fork-thread","thread":thread,"key":mode,"point":{"turn":1,"message":"reply"}}),
        );
        assert_eq!(fork["reply"], "forked", "{fork}");
        write_on(&mut peer, fork["thread"].as_str().unwrap(), mode);
    }

    let folder = fresh_repository(dir, "moved");
    let thread = start_thread(&mut peer, &folder, "claude", None, "full-access");
    call(&mut peer, json!({"op":"models","instance":tried.id,"cwd":folder}));
    let moved = call(
        &mut peer,
        json!({"op":"set-model","thread":thread,"instance":tried.id,"model":tried.model}),
    );
    assert_eq!(moved["reply"], "model-set", "{moved}");
    let chosen = call(
        &mut peer,
        json!({"op":"set-mode","thread":thread,"mode":"unrestricted"}),
    );
    assert_eq!(chosen["reply"], "mode-set", "{chosen}");
    write_on(&mut peer, &thread, "unrestricted");
    write_on(&mut peer, &thread, "unrestricted");

    let folder = fresh_repository(dir, "launched");
    let project = call(&mut peer, json!({"op":"open-project","path":folder}))["project"].clone();
    let launched = call(
        &mut peer,
        json!({"op":"launch-thread","project":project,"request_id":"launched","instance":tried.id,
            "model":tried.model,"mode":"unrestricted","message":"Look"}),
    );
    assert_eq!(launched["reply"], "thread-launched", "{launched}");
    let thread = launched["thread_id"].as_str().unwrap();
    crate::common::wait_within(real_client::PATIENCE, "the launched turn to end", || {
        resume(&mut peer, thread)["turns"][0]["state"] != "working"
    });
    let record = resume(&mut peer, thread);
    assert_eq!(record["turns"][0]["state"], "done", "{record}");
    write_on(&mut peer, thread, "unrestricted");
}

/// Gives work to two Codex delegates at once in repositories that Codex does
/// not trust yet, from each kind of parent whose access is Full access.
fn delegates_get_their_parents_access(dir: &Path, tried: &Tried<'_>, instance: Value) {
    let (lever, mut peer) = begin(dir, instance);
    for (parent, model, mode) in [
        ("claude", None, "full-access"),
        ("fixture", None, "unrestricted"),
        (tried.id, Some(tried.model), "unrestricted"),
    ] {
        let folder = fresh_repository(dir, &format!("given-by-{parent}"));
        let parent = start_thread(&mut peer, &folder, parent, model, mode);
        call(&mut peer, json!({"op":"models","instance":tried.id,"cwd":folder}));
        let targets = call(
            &mut peer,
            json!({"op":"delegate-targets","thread":parent,"instance":tried.id}),
        );
        let offered = targets["targets"][0]["models"].as_array().unwrap();
        let effort = &offered.iter().find(|offer| offer["id"] == tried.model).unwrap()["efforts"][0];
        let mut watcher = handshake(&lever.person);
        watcher.set_read_timeout(Some(real_client::PATIENCE)).unwrap();
        resume(&mut watcher, &parent);
        let work = json!({"instance":tried.id,"model":tried.model,"effort":effort,"brief":"Look","access":"parent"});
        let receipt = call(
            &mut peer,
            json!({"op":"delegate","thread":parent,"turn":1,"key":"both","assignments":[work,work]}),
        );
        assert_eq!(receipt["reply"], "delegated", "{receipt}");
        for task in receipt["tasks"].as_array().unwrap() {
            let child = task["child"].as_str().unwrap();
            crate::common::wait_within(real_client::PATIENCE, "the delegate to end", || {
                resume(&mut peer, child)["turns"][0]["state"] != "working"
            });
            let record = resume(&mut peer, child);
            assert_eq!(record["turns"][0]["state"], "done", "{record}");
            assert_eq!(record["mode"], "unrestricted");
        }
    }
}

type Check = fn(&Path, &Tried<'_>, Value);

fn on_the_script(check: Check) {
    for reviews_itself in [false, true] {
        let dir = TempDir::new();
        let home = dir.0.join("tried");
        std::fs::create_dir(&home).unwrap();
        for flag in ["workspace", "with-forks"] {
            std::fs::write(home.join(flag), "example").unwrap();
        }
        if reviews_itself {
            std::fs::write(home.join("reviews-itself"), "").unwrap();
        }
        let tried = Tried {
            id: "tried",
            model: "fixture",
        };
        check(&dir.0, &tried, codex_instance("tried", "Tried", &home));
        assert!(home.join("trusted").exists());
    }
}

#[test]
fn threads_keep_their_access_when_codex_trusts_the_repository() {
    on_the_script(threads_keep_their_access);
}

#[test]
fn delegates_get_their_parents_access_when_codex_trusts_the_repository() {
    on_the_script(delegates_get_their_parents_access);
}

fn on_the_real_codex(check: Check) {
    for settings in ["", "approvals_reviewer = \"auto_review\""] {
        let dir = TempDir::new();
        let (_model, instance) = real_client::real_codex(&dir.0, real_client::PLAIN_CALLS, &json!([]));
        let config = dir.0.join("real/config.toml");
        let written = std::fs::read_to_string(&config).unwrap();
        std::fs::write(&config, format!("{settings}\n{written}")).unwrap();
        let tried = Tried {
            id: "real",
            model: real_client::PLAIN_CALLS,
        };
        check(&dir.0, &tried, instance);
        assert!(std::fs::read_to_string(config).unwrap().contains("trust_level"));
    }
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_threads_keep_their_access_when_it_trusts_the_repository() {
    on_the_real_codex(threads_keep_their_access);
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_delegates_get_their_parents_access_when_it_trusts_the_repository() {
    on_the_real_codex(delegates_get_their_parents_access);
}
