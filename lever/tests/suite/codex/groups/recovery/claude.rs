use super::*;
use crate::claude_code::{claude_instance_json, wait_for_instance_state, write_stub_account};
use crate::common::{live_log_entries, write_script};
use std::fs;
use std::os::unix::fs::symlink;

const BRIEF: &str = "Check the chapter";

pub(in crate::codex::groups) fn delegate_instance(dir: &Path) -> Value {
    let script = write_script(dir, &json!({"version":"2.1.345","rules":[]}));
    let mut instance = claude_instance_json("checker", "Reader", &script, None, Some(&dir.join("account")));
    instance["args"] = json!([]);
    instance["env"] = json!({"STUB_CLAUDE_SCRIPT":script,"STUB_CLAUDE_LOG":dir.join("reader.log")});
    instance
}

fn select(dir: &Path, name: &str) {
    symlink(dir.join(name), dir.join("next")).unwrap();
    fs::rename(dir.join("next"), dir.join("account")).unwrap();
}

fn count(dir: &Path, text: &str) -> usize {
    live_log_entries(&dir.join("reader.log"))
        .iter()
        .filter(|v| v["text"] == text)
        .count()
}

pub(in crate::codex::groups) fn ready(peer: &mut UnixStream) {
    wait_for_instance_state(peer, "checker", "signed-in");
    let response = call(peer, json!({"op":"models","instance":"checker","cwd":"/tmp"}));
    assert_eq!(response["reply"], "models");
}

fn begin(dir: &Path, sent: bool) -> (RunningLever, UnixStream, String) {
    write_stub_account(&dir.join("original"), "person@example.org");
    write_stub_account(&dir.join("other"), "other@example.org");
    select(dir, "other");
    let (lever, mut peer, parent) = delegate_parent_with_instances(dir, vec![delegate_instance(dir)]);
    ready(&mut peer);
    select(dir, "original");
    if sent {
        write_script(
            dir,
            &json!({"version":"2.1.345","rules":[
                {"contains":BRIEF,"steps":[{"step":"sleep_ms","ms":60000}]}
            ]}),
        );
    } else {
        fs::write(dir.join("original/hold"), "").unwrap();
    }
    let task = call(
        &mut peer,
        json!({"op":"delegate","thread":parent,"turn":1,"key":"chapter","assignments":[
            {"instance":"checker","model":"sonnet","effort":"high","brief":BRIEF,"access":"files-only"}]}),
    );
    assert_eq!(task["reply"], "delegated", "{task}");
    wait_until("the review session", || {
        count(dir, if sent { BRIEF } else { "/cost" }) == 1
    });
    (lever, peer, parent)
}

fn interrupted(dir: &Path, sent: bool) -> (RunningLever, UnixStream, String, Value) {
    let (mut lever, _, parent) = begin(dir, sent);
    lever.kill_and_wait();
    if !sent {
        fs::remove_file(dir.join("original/hold")).unwrap();
    }
    let lever = start_with_instances(dir, vec![delegate_instance(dir)]);
    let mut peer = handshake(&lever.person);
    ready(&mut peer);
    let held = tasks(&mut peer, &parent);
    assert_eq!(held[0]["recovery"]["state"], if sent { "uncertain" } else { "unsent" });
    assert_eq!(count(dir, BRIEF), usize::from(sent));
    (lever, peer, parent, held[0].clone())
}

fn replace(peer: &mut UnixStream, instance: Value) {
    let response = call(peer, json!({"op":"update-instance","instance":instance}));
    assert_eq!(response["reply"], "instance", "{response}");
    call(peer, json!({"op":"check-instances"}));
    ready(peer);
}

#[test]
fn moving_the_delegate_before_its_first_session_cannot_redirect_the_brief() {
    changed_store(true, false);
}

#[test]
fn repointing_the_delegate_after_restart_cannot_redirect_the_brief() {
    changed_store(false, false);
}

#[test]
fn repeating_an_uncertain_delegate_needs_the_original_session_store() {
    changed_store(false, true);
}

fn changed_store(relocate: bool, sent: bool) {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = interrupted(&dir.0, sent);
    let action = if sent {
        json!({"kind":"send-again","task":held["id"]})
    } else {
        json!({"kind":"resume-remaining"})
    };
    let choose = decision(&parent, &held, action);
    if relocate {
        let mut changed = delegate_instance(&dir.0);
        changed["config_dir"] = json!(dir.0.join("other"));
        replace(&mut peer, changed);
    } else {
        select(&dir.0, "other");
    }
    let refusal = call(&mut peer, choose.clone());
    assert_eq!(refusal["code"], "refused", "{refusal}");
    assert!(!refusal.to_string().contains(dir.0.to_str().unwrap()));
    assert_eq!(tasks(&mut peer, &parent)[0], held);
    assert_eq!(count(&dir.0, BRIEF), usize::from(sent));
    expect_delivery(&store(&lever), "held");
    if relocate {
        replace(&mut peer, delegate_instance(&dir.0));
    } else {
        select(&dir.0, "original");
    }
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let reply = call(&mut peer, choose);
    assert_eq!(reply["reply"], "ok", "{reply}");
    let answer = report(&mut drawer, &parent, 1);
    assert_eq!(
        answer[0]["answer"],
        format!("Stub reply (prior={}): {BRIEF}", usize::from(sent)),
        "{answer:?}"
    );
    assert_eq!(count(&dir.0, BRIEF), usize::from(sent) + 1);
    let child = held["child"]["thread"].as_str().unwrap();
    let follow = call(
        &mut peer,
        json!({"op":"send","thread":child,"text":"Check one more line"}),
    );
    assert_eq!(follow["reply"], "sent", "{follow}");
    assert_eq!(
        text_of(&turn_events(&mut peer, child, 3)),
        format!("Stub reply (prior={}): Check one more line", usize::from(sent) + 1)
    );
}

#[test]
fn a_followup_in_an_older_delegate_explains_when_the_original_folder_cannot_be_restored() {
    for (key, advice) in [
        (None, "Start a new assignment"),
        (Some(""), "Start a new assignment"),
        (Some("claude:private-instance:checker"), "Start a new assignment"),
        (
            Some("claude:home:other"),
            "Restore the original Claude Code account folder",
        ),
    ] {
        let dir = TempDir::new();
        let (lever, mut peer, parent, held) = interrupted(&dir.0, true);
        let child = held["child"]["thread"].as_str().unwrap();
        let db = store(&lever);
        assert_eq!(
            db.execute(
                "UPDATE threads SET session_continuation_key=?1 WHERE id=?2 AND harness_session_id IS NOT NULL",
                rusqlite::params![key, child]
            )
            .unwrap(),
            1
        );
        let follow = call(
            &mut peer,
            json!({"op":"send","thread":child,"text":"Check one more line"}),
        );
        assert_eq!(follow["reply"], "sent");
        let events = turn_events(&mut peer, child, 2);
        let failed = events.last().unwrap();
        assert_eq!(failed["event"], "failed");
        let message = failed["message"].as_str().unwrap();
        assert!(message.contains(advice), "{message}");
        assert!(!message.contains("checker") && !message.contains(dir.0.to_str().unwrap()));
        assert_eq!(count(&dir.0, "Check one more line"), 0);
        assert_eq!(count(&dir.0, BRIEF), 1);
        assert_eq!(tasks(&mut peer, &parent)[0]["child"], held["child"]);
        expect_delivery(&db, "held");
    }
}

#[test]
fn a_missing_or_unresolved_store_never_authorizes_a_recovered_brief() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = interrupted(&dir.0, false);
    let db = store(&lever);
    let child = held["child"]["thread"].as_str().unwrap();
    for key in [None, Some(""), Some("claude:private-instance:checker")] {
        assert_eq!(
            db.execute(
                "UPDATE threads SET session_continuation_key=?1 WHERE id=?2 AND harness_session_id IS NULL",
                rusqlite::params![key, child]
            )
            .unwrap(),
            1
        );
        for action in [
            json!({"kind":"resume","task":held["id"]}),
            json!({"kind":"resume-remaining"}),
        ] {
            let reply = call(&mut peer, decision(&parent, &held, action));
            assert_eq!(reply["code"], "refused", "{reply}");
            let message = reply["message"].as_str().unwrap();
            assert!(
                message.contains("session folder") && message.contains("Return the saved results"),
                "{message}"
            );
            assert!(!message.contains("checker") && !message.contains(dir.0.to_str().unwrap()));
            assert_eq!(tasks(&mut peer, &parent)[0], held);
            expect_delivery(&db, "held");
        }
    }
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let release = decision(&parent, &held, json!({"kind":"return-results"}));
    assert_eq!(call(&mut peer, release)["reply"], "ok");
    assert_eq!(report(&mut drawer, &parent, 1)[0]["prompt_may_have_been_sent"], false);
    assert_eq!(count(&dir.0, BRIEF), 0);
}

#[test]
fn a_store_change_while_verifying_the_initial_session_withholds_the_brief() {
    switched_while_opening(false);
}

#[test]
fn a_store_change_while_verifying_the_recovered_session_withholds_the_brief() {
    switched_while_opening(true);
}

fn switched_while_opening(recovered: bool) {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = if recovered {
        let (lever, mut peer, parent, held) = interrupted(&dir.0, false);
        fs::write(dir.0.join("original/hold"), "").unwrap();
        let choose = decision(&parent, &held, json!({"kind":"resume","task":held["id"]}));
        assert_eq!(call(&mut peer, choose)["reply"], "ok");
        wait_until("the second review check", || count(&dir.0, "/cost") == 2);
        (lever, peer, parent)
    } else {
        begin(&dir.0, false)
    };
    select(&dir.0, "other");
    fs::remove_file(dir.0.join("original/hold")).unwrap();
    wait_until("the prompt decision", || {
        tasks(&mut peer, &parent)[0]["state"] != "working"
    });
    assert_eq!(count(&dir.0, BRIEF), 0);
    assert_eq!(tasks(&mut peer, &parent)[0]["state"], "failed");
    let unsent: bool = store(&lever)
        .query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM turns WHERE started_from IS NOT NULL)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(unsent);
}

#[test]
fn the_delegate_has_its_current_folder_before_the_first_session_is_saved() {
    let dir = TempDir::new();
    let (lever, _, _) = begin(&dir.0, false);
    let expected = format!(
        "claude:home:{}",
        dir.0.join("original").canonicalize().unwrap().display()
    );
    let bound: bool = store(&lever).query_row(
        "SELECT harness_session_id IS NULL AND session_continuation_key IS ?1 FROM threads WHERE harness_instance='checker'",
        [&expected], |row| row.get(0)
    ).unwrap();
    assert!(bound);
    assert_eq!(count(&dir.0, BRIEF), 0);
}

#[test]
fn a_switch_while_checking_the_parent_cannot_commit_a_stale_recovery() {
    switched_while_checking_parent(false);
}

#[test]
fn a_switch_while_checking_the_parent_cannot_release_a_recovered_prompt() {
    switched_while_checking_parent(true);
}

fn switched_while_checking_parent(dispatch: bool) {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = interrupted(&dir.0, false);
    let mut drawer = handshake(&lever.surface);
    let choose = decision(&parent, &held, json!({"kind":"resume-remaining"}));
    let gate = dir.0.join("original/hold");
    let hold = dir.0.join("hold-account");
    if dispatch {
        fs::write(&gate, "").unwrap();
        assert_eq!(call(&mut drawer, choose.clone())["reply"], "ok");
        wait_until("the reviewer to open", || count(&dir.0, "/cost") == 2);
    }
    fs::write(&hold, "").unwrap();
    if dispatch {
        fs::remove_file(gate).unwrap();
    } else {
        write_frame(&mut drawer, &choose).unwrap();
    }
    wait_until("the parent account check", || dir.0.join("checking-account").exists());
    select(&dir.0, "other");
    fs::remove_file(hold).unwrap();
    if dispatch {
        wait_until("the prompt decision", || {
            tasks(&mut peer, &parent)[0]["state"] != "working"
        });
        assert_eq!(tasks(&mut peer, &parent)[0]["state"], "failed");
    } else {
        let refusal = read_until(&mut drawer, |v| v.get("reply").is_some());
        assert_eq!(refusal["code"], "refused", "{refusal}");
        assert_eq!(tasks(&mut peer, &parent)[0], held);
        expect_delivery(&store(&lever), "held");
    }
    assert_eq!(count(&dir.0, BRIEF), 0);
}

#[test]
fn another_assignment_can_reuse_the_recovered_child_only_in_its_original_store() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = interrupted(&dir.0, false);
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let choose = decision(&parent, &held, json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut peer, choose)["reply"], "ok");
    assert_eq!(report(&mut drawer, &parent, 1)[0]["state"], "done");
    let child = &held["child"]["thread"];
    let reuse = json!({"op":"delegate","thread":parent,"turn":1,"key":"another","assignments":[
        {"instance":"checker","model":"sonnet","effort":"high","brief":"Check the sources","continue_child":child}]});
    select(&dir.0, "other");
    let refusal = call(&mut peer, reuse.clone());
    assert_eq!(refusal["code"], "refused", "{refusal}");
    assert_eq!(tasks(&mut peer, &parent).as_array().unwrap().len(), 1);
    assert_eq!(count(&dir.0, "Check the sources"), 0);
    select(&dir.0, "original");
    let response = call(&mut peer, reuse);
    assert_eq!(response["tasks"][0]["child"], *child, "{response}");
    let answer = report(&mut drawer, &parent, 2);
    assert_eq!(answer[0]["answer"], "Stub reply (prior=1): Check the sources");
    assert_eq!(count(&dir.0, "Check the sources"), 1);
}
