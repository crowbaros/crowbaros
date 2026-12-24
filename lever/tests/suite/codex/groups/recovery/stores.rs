mod failed_repeat;
mod stopped_repeat;

use super::*;
use crate::claude_code::{claude_instance_json, wait_for_instance_state, write_stub_account};
use crate::common::steer_ends;

fn parent_instance(dir: &Path, folder: &Path, claude: bool) -> Value {
    if claude {
        write_stub_account(folder, "person@example.org");
        let script = crate::common::write_script(dir, &json!({"version":"2.1.345","rules":[]}));
        claude_instance_json("source", "Source", &script, None, Some(folder))
    } else {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("workspace"), "example").unwrap();
        std::fs::write(folder.join("full"), "").unwrap();
        codex_instance("source", "Source", folder)
    }
}

fn interrupted(dir: &Path, source: &Value) -> (RunningLever, UnixStream, String, Value) {
    interrupted_workspace(dir, source, "fixture")
}

fn interrupted_workspace(dir: &Path, source: &Value, initial: &str) -> (RunningLever, UnixStream, String, Value) {
    std::fs::write(dir.join("workspace"), initial).unwrap();
    let mut lever = start_with_instances(dir, vec![source.clone()]);
    let mut peer = handshake(&lever.person);
    wait_for_instance_state(&mut peer, "source", "signed-in");
    let mode = if source["kind"] == "codex" {
        "unrestricted"
    } else {
        "full-access"
    };
    let sent = call(
        &mut peer,
        json!({"op":"send","instance":"source","cwd":"/tmp","mode":mode,"text":"Parent only"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let parent = sent["thread"].as_str().unwrap().to_owned();
    let events = turn_events(&mut peer, &parent, 1);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    std::fs::write(dir.join("workspace"), "fixture").unwrap();
    let hold = dir.join("hold-review");
    std::fs::write(&hold, "").unwrap();
    let task = call(&mut peer, limited_task(&parent, "check", "part 1"));
    assert_eq!(task["reply"], "delegated", "{task}");
    wait_until("checking the other instance", || dir.join("checking-review").exists());
    lever.kill_and_wait();
    std::fs::remove_file(hold).unwrap();
    let lever = start_with_instances(dir, vec![source.clone()]);
    let mut peer = handshake(&lever.person);
    wait_for_instance_state(&mut peer, "source", "signed-in");
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    let held = tasks(&mut peer, &parent);
    assert_eq!(held[0]["recovery"]["state"], "unsent", "{held}");
    (lever, peer, parent, held[0].clone())
}

fn replace_parent(peer: &mut UnixStream, instance: &Value) {
    let changed = call(peer, json!({"op":"update-instance","instance":instance}));
    assert_eq!(changed["reply"], "instance", "{changed}");
    call(peer, json!({"op":"check-instances"}));
    wait_for_instance_state(peer, "source", "signed-in");
}

fn expect_held(lever: &RunningLever) {
    let db = store(lever);
    expect_delivery(&db, "held");
    assert!(
        db.query_row("SELECT return_turn IS NULL FROM task_groups", [], |r| r
            .get::<_, bool>(0))
            .unwrap()
    );
}

#[test]
fn a_changed_claude_store_blocks_a_report_and_a_cross_instance_resume_until_restored() {
    parent_store_changed(true);
}

#[test]
fn a_repointed_claude_parent_cannot_receive_a_report_or_resume_a_child() {
    let dir = TempDir::new();
    let original = dir.0.join("original");
    let source = parent_instance(&dir.0, &original, true);
    let (lever, mut peer, parent, held) = interrupted(&dir.0, &source);
    let saved = dir.0.join("saved");
    let other = dir.0.join("other");
    write_stub_account(&other, "other@example.org");
    std::fs::rename(&original, &saved).unwrap();
    std::os::unix::fs::symlink(other, &original).unwrap();
    let release = decision(&parent, &held, json!({"kind":"return-results"}));
    for request in [
        release.clone(),
        decision(&parent, &held, json!({"kind":"resume-remaining"})),
    ] {
        let reply = call(&mut peer, request);
        assert_eq!(reply["code"], "refused", "{reply}");
        assert_eq!(tasks(&mut peer, &parent)[0], held);
        expect_held(&lever);
        assert!(!dir.0.join("reviews").exists());
    }
    std::fs::remove_file(&original).unwrap();
    std::fs::rename(&saved, &original).unwrap();
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    assert_eq!(call(&mut peer, release)["reply"], "ok");
    assert_eq!(turn_events(&mut drawer, &parent, 2).last().unwrap()["event"], "done");
    expect_delivery(&store(&lever), "delivered");
}

#[test]
fn a_changed_codex_store_blocks_a_report_and_a_cross_instance_resume_until_restored() {
    parent_store_changed(false);
}

fn parent_store_changed(claude: bool) {
    for resume_child in [false, true] {
        let dir = TempDir::new();
        let original = parent_instance(&dir.0, &dir.0.join("original"), claude);
        let replacement = parent_instance(&dir.0, &dir.0.join("replacement"), claude);
        let (lever, mut peer, parent, held) = interrupted(&dir.0, &original);
        let action = if resume_child {
            json!({"kind":"resume","task":held["id"]})
        } else {
            json!({"kind":"return-results"})
        };
        let choose = decision(&parent, &held, action);
        replace_parent(&mut peer, &replacement);
        let refusal = call(&mut peer, choose.clone());
        assert_eq!(refusal["code"], "refused", "{refusal}");
        expect_held(&lever);
        assert_eq!(tasks(&mut peer, &parent)[0], held);
        assert!(!dir.0.join("reviews").exists());
        assert_eq!(resume(&mut peer, &parent)["turns"].as_array().unwrap().len(), 1);
        replace_parent(&mut peer, &original);
        let mut drawer = handshake(&lever.surface);
        resume(&mut drawer, &parent);
        let accepted = call(&mut peer, choose);
        assert_eq!(accepted["reply"], "ok", "{accepted}");
        if resume_child {
            wait_until("the authorized prompt", || dir.0.join("ready-1").exists());
            std::fs::write(dir.0.join("release-1"), "").unwrap();
        }
        let events = turn_events(&mut drawer, &parent, 2);
        assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
        let record = resume(&mut peer, &parent);
        let report = &record["turns"][1];
        assert_eq!(report["origin"], "task-result", "{record}");
        assert_eq!(report["message"].as_str().unwrap().contains("Finding 1"), resume_child);
        assert_eq!(dir.0.join("reviews").exists(), resume_child);
        expect_delivery(&store(&lever), "delivered");
    }
}

#[test]
fn a_different_workspace_at_the_same_codex_home_cannot_claim_a_return() {
    let dir = TempDir::new();
    let home = dir.0.join("original");
    let source = parent_instance(&dir.0, &home, false);
    let (lever, mut peer, parent, held) = interrupted(&dir.0, &source);
    let choose = decision(&parent, &held, json!({"kind":"return-results"}));
    std::fs::write(home.join("workspace"), "other").unwrap();
    call(&mut peer, json!({"op":"check-instances","id":"source"}));
    let refusal = call(&mut peer, choose.clone());
    assert_eq!(refusal["code"], "refused", "{refusal}");
    expect_held(&lever);
    std::fs::write(home.join("workspace"), "example").unwrap();
    call(&mut peer, json!({"op":"check-instances","id":"source"}));
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    assert_eq!(call(&mut peer, choose)["reply"], "ok");
    assert_eq!(report(&mut drawer, &parent, 1)[0]["prompt_may_have_been_sent"], false);
    expect_delivery(&store(&lever), "delivered");
}

#[test]
fn repointing_the_parent_after_dispatch_holds_the_completed_result_until_restored() {
    let dir = TempDir::new();
    let original = parent_instance(&dir.0, &dir.0.join("original"), false);
    let replacement = parent_instance(&dir.0, &dir.0.join("replacement"), false);
    let (lever, mut peer, parent, held) = interrupted(&dir.0, &original);
    let choose = decision(&parent, &held, json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut peer, choose)["reply"], "ok");
    wait_until("the authorized prompt", || dir.0.join("ready-1").exists());
    replace_parent(&mut peer, &replacement);
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    wait_until("the held result", || {
        tasks(&mut peer, &parent)[0]["recovery"]["state"] == "held"
    });
    expect_held(&lever);
    let current = tasks(&mut peer, &parent);
    assert_eq!(current[0]["state"], "done", "{current}");
    assert_eq!(current[0]["excerpt"], "Finding 1");
    replace_parent(&mut peer, &original);
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let finish = decision(&parent, &current[0], json!({"kind":"return-results"}));
    assert_eq!(call(&mut peer, finish)["reply"], "ok");
    assert_eq!(report(&mut drawer, &parent, 1)[0]["answer"], "Finding 1");
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "part 1\n");
    expect_delivery(&store(&lever), "delivered");
}

#[test]
fn an_unannounced_workspace_change_blocks_the_remaining_group() {
    without_refresh(true);
}

#[test]
fn an_unannounced_workspace_change_blocks_a_manual_return() {
    without_refresh(false);
}

fn without_refresh(resume_group: bool) {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = before_dispatch(&dir.0);
    let action = if resume_group {
        json!({"kind":"resume-remaining"})
    } else {
        json!({"kind":"return-results"})
    };
    let choose = decision(&parent, &held[0], action);
    let workspace = dir.0.join("workspace");
    std::fs::write(&workspace, "other").unwrap();
    let refusal = call(&mut peer, choose.clone());
    assert_eq!(refusal["code"], "refused", "{refusal}");
    assert_eq!(refusal["request"], held[0]["group"]);
    assert_eq!(tasks(&mut peer, &parent), held);
    assert_eq!(resume(&mut peer, &parent)["turns"].as_array().unwrap().len(), 2);
    expect_held(&lever);
    assert!(!dir.0.join("reviews").exists());
    std::fs::remove_file(&workspace).unwrap();
    let signed_out = dir.0.join("signed-out");
    std::fs::write(&signed_out, "").unwrap();
    assert_eq!(call(&mut peer, choose.clone())["code"], "refused");
    assert_eq!(tasks(&mut peer, &parent), held);
    expect_held(&lever);
    std::fs::remove_file(signed_out).unwrap();
    std::fs::write(&workspace, "example").unwrap();
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let accepted = call(&mut peer, choose);
    assert_eq!(accepted["reply"], "ok", "{accepted}");
    if resume_group {
        for i in 1..=3 {
            std::fs::write(dir.0.join(format!("release-{i}")), "").unwrap();
        }
    }
    let results = report(&mut drawer, &parent, 2);
    assert_eq!(results.len(), 3);
    for (i, result) in results.iter().enumerate() {
        if resume_group {
            assert_eq!(result["answer"], format!("Finding {}", i + 1));
        } else {
            assert_eq!(result["prompt_may_have_been_sent"], false);
        }
    }
    assert_eq!(dir.0.join("reviews").exists(), resume_group);
    expect_delivery(&store(&lever), "delivered");
}

#[test]
fn an_unannounced_workspace_change_before_cross_instance_dispatch_blocks_the_prompt() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, _) = checking_recovered_prompt(&dir.0);
    std::fs::write(dir.0.join("source/workspace"), "other").unwrap();
    std::fs::remove_file(dir.0.join("hold-review")).unwrap();
    wait_until("the dispatch decision", || {
        dir.0.join("reviews").exists() || tasks(&mut peer, &parent)[0]["state"] != "working"
    });
    assert!(!dir.0.join("reviews").exists());
    wait_until("the held group", || {
        tasks(&mut peer, &parent)[0]["recovery"]["state"] == "held"
    });
    expect_held(&lever);
}

#[test]
fn an_unannounced_workspace_change_after_dispatch_holds_the_completed_result() {
    let dir = TempDir::new();
    let home = dir.0.join("source");
    let source = parent_instance(&dir.0, &home, false);
    let (lever, mut peer, parent, held) = interrupted(&dir.0, &source);
    let choose = decision(&parent, &held, json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut peer, choose)["reply"], "ok");
    wait_until("the authorized child prompt", || dir.0.join("ready-1").exists());
    std::fs::write(home.join("workspace"), "other").unwrap();
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    wait_until("the decision about the report", || {
        let current = tasks(&mut peer, &parent);
        matches!(current[0]["recovery"]["state"].as_str(), Some("held" | "claimed"))
    });
    expect_held(&lever);
    let current = tasks(&mut peer, &parent);
    assert_eq!(current[0]["excerpt"], "Finding 1");
    assert_eq!(resume(&mut peer, &parent)["turns"].as_array().unwrap().len(), 1);
    std::fs::write(home.join("workspace"), "example").unwrap();
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let finish = decision(&parent, &current[0], json!({"kind":"return-results"}));
    assert_eq!(call(&mut peer, finish)["reply"], "ok");
    assert_eq!(report(&mut drawer, &parent, 1)[0]["answer"], "Finding 1");
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "part 1\n");
    expect_delivery(&store(&lever), "delivered");
}

#[test]
fn stop_group_cancels_a_pending_account_check_without_waiting_for_the_program() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = before_dispatch(&dir.0);
    let hold = dir.0.join("hold-account");
    std::fs::write(&hold, "").unwrap();
    let mut drawer = handshake(&lever.surface);
    let choose = decision(&parent, &held[0], json!({"kind":"resume-remaining"}));
    write_frame(&mut drawer, &choose).unwrap();
    wait_until("the recovery account check", || dir.0.join("checking-account").exists());
    assert_eq!(tasks(&mut peer, &parent), held);
    let stop = json!({"op":"stop-group","thread":parent,"group":held[0]["group"]});
    assert_eq!(call(&mut peer, stop)["reply"], "ok");
    let refused = read_until(&mut drawer, |v| v.get("reply").is_some());
    assert_eq!(refused["code"], "refused", "{refused}");
    assert_eq!(refused["request"], held[0]["group"]);
    assert_eq!(refused["message"], "The assignments were stopped before recovery.");
    std::fs::remove_file(hold).unwrap();
    wait_until("the cancelled check to finish", || {
        dir.0.join("answered-account").exists()
    });
    assert_eq!(call(&mut peer, choose)["code"], "refused");
    expect_delivery(&store(&lever), "suppressed");
    assert!(!dir.0.join("reviews").exists());
}

#[test]
fn an_older_account_response_cannot_override_a_new_check_or_authorize_another_request() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = before_dispatch(&dir.0);
    let hold = dir.0.join("hold-account");
    let workspace = dir.0.join("workspace");
    std::fs::write(&hold, "").unwrap();
    let mut drawer = handshake(&lever.surface);
    let choose = decision(&parent, &held[0], json!({"kind":"return-results"}));
    write_frame(&mut drawer, &choose).unwrap();
    wait_until("the pending account response", || {
        dir.0.join("checking-account").exists()
    });
    std::fs::write(&workspace, "other").unwrap();
    assert_eq!(
        call(&mut peer, json!({"op":"check-instances","id":"fixture"}))["reply"],
        "instances"
    );
    std::fs::remove_file(hold).unwrap();
    let refused = read_until(&mut drawer, |v| v.get("reply").is_some());
    assert_eq!(refused["code"], "refused", "{refused}");
    assert_eq!(call(&mut peer, choose.clone())["code"], "refused");
    assert_eq!(tasks(&mut peer, &parent), held);
    expect_held(&lever);
    std::fs::write(&workspace, "example").unwrap();
    resume(&mut drawer, &parent);
    let accepted = call(&mut peer, choose);
    assert_eq!(accepted["reply"], "ok", "{accepted}");
    assert_eq!(report(&mut drawer, &parent, 2).len(), 3);
    expect_delivery(&store(&lever), "delivered");
    assert!(!dir.0.join("reviews").exists());
}

fn checking_return(dir: &Path) -> (RunningLever, UnixStream, String, Value) {
    let (lever, mut peer, parent, held) = before_dispatch(dir);
    let choose = decision(&parent, &held[0], json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut peer, choose)["reply"], "ok");
    wait_until("all three prompts", || {
        (1..=3).all(|i| dir.join(format!("ready-{i}")).exists())
    });
    std::fs::write(dir.join("hold-account"), "").unwrap();
    for i in 1..=3 {
        std::fs::write(dir.join(format!("release-{i}")), "").unwrap();
    }
    wait_until("checking the recipient of the report", || {
        dir.join("checking-account").exists()
    });
    expect_delivery(&store(&lever), "ready");
    (lever, peer, parent, held[0]["group"].clone())
}

#[test]
fn losing_session_ownership_during_the_account_check_keeps_the_report_unclaimed() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, _) = checking_return(&dir.0);
    mark_parent_as_subagent(&lever, &parent);
    std::fs::remove_file(dir.0.join("hold-account")).unwrap();
    wait_until("the decision about the recipient", || {
        let state = tasks(&mut peer, &parent)[0]["recovery"]["state"].clone();
        state == "held" || state == "claimed"
    });
    expect_held(&lever);
    assert_eq!(resume(&mut peer, &parent)["turns"].as_array().unwrap().len(), 2);
}

#[test]
fn stopping_a_return_check_frees_the_parent_for_another_group() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, group) = checking_return(&dir.0);
    let stop = json!({"op":"stop-group","thread":parent,"group":group});
    assert_eq!(call(&mut peer, stop)["reply"], "ok");
    expect_delivery(&store(&lever), "suppressed");
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let other = call(&mut peer, limited_task(&parent, "other", "Private review"));
    assert_eq!(other["reply"], "delegated", "{other}");
    drawer
        .set_read_timeout(Some(std::time::Duration::from_secs(3)))
        .unwrap();
    let results = report(&mut drawer, &parent, 2);
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["id"], other["tasks"][0]["task"]);
    assert_eq!(results[0]["answer"], "Independent answer");
    std::fs::remove_file(dir.0.join("hold-account")).unwrap();
    wait_until("the old response", || dir.0.join("answered-account").exists());
    assert_eq!(resume(&mut peer, &parent)["turns"].as_array().unwrap().len(), 3);
    let tasks = tasks(&mut peer, &parent);
    let stopped: Vec<_> = tasks
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["group"] == group)
        .collect();
    assert_eq!(stopped.len(), 3);
    assert!(stopped.iter().all(|t| t["group_stopped"] == true));
}

fn replace_child(peer: &mut UnixStream, folder: &Path) {
    let instance = codex_instance("fixture", "Fixture", folder);
    let changed = call(peer, json!({"op":"update-instance","instance":instance}));
    assert_eq!(changed["reply"], "instance", "{changed}");
    assert_eq!(call(peer, json!({"op":"check-instances"}))["reply"], "instances");
    wait_for_instance_state(peer, "fixture", "signed-in");
    let models = call(peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    assert_eq!(models["reply"], "models", "{models}");
}

#[test]
fn an_unsent_child_keeps_the_workspace_used_at_assignment_even_if_readiness_was_stale() {
    changed_child(false);
}

#[test]
fn an_unsent_child_cannot_follow_an_instance_to_another_store() {
    changed_child(true);
}

fn changed_child(relocated: bool) {
    let dir = TempDir::new();
    let source = parent_instance(&dir.0, &dir.0.join("source"), false);
    let (lever, mut peer, parent, held) = interrupted_workspace(&dir.0, &source, "earlier");
    let other = dir.0.join("other");
    let workspace = dir.0.join("workspace");
    if relocated {
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("workspace"), "fixture").unwrap();
        replace_child(&mut peer, &other);
    } else {
        std::fs::write(&workspace, "earlier").unwrap();
    }
    let one = decision(&parent, &held, json!({"kind":"resume","task":held["id"]}));
    let all = decision(&parent, &held, json!({"kind":"resume-remaining"}));
    for request in [one, all.clone()] {
        let reply = call(&mut peer, request);
        assert_eq!(reply["code"], "refused", "{reply}");
        assert_eq!(reply["request"], held["group"]);
        assert_eq!(tasks(&mut peer, &parent)[0], held);
        expect_held(&lever);
    }
    assert!(!other.join("reviews").exists());
    assert!(!dir.0.join("reviews").exists());
    if relocated {
        replace_child(&mut peer, &dir.0);
    } else {
        std::fs::write(workspace, "fixture").unwrap();
    }
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let accepted = call(&mut peer, all);
    assert_eq!(accepted["reply"], "ok", "{accepted}");
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    assert_eq!(report(&mut drawer, &parent, 1)[0]["answer"], "Finding 1");
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "part 1\n");
    expect_delivery(&store(&lever), "delivered");
}

#[test]
fn a_missing_child_key_blocks_only_choices_that_would_send_that_brief() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = before_dispatch(&dir.0);
    let db = store(&lever);
    let child = held[1]["child"]["thread"].as_str().unwrap();
    assert_eq!(
        db.execute(
            "UPDATE threads SET session_continuation_key=NULL
        WHERE id=?1 AND harness_session_id IS NULL",
            [child]
        )
        .unwrap(),
        1
    );
    for action in [
        json!({"kind":"resume-remaining"}),
        json!({"kind":"resume","task":held[1]["id"]}),
    ] {
        let reply = call(&mut peer, decision(&parent, &held[1], action));
        assert_eq!(reply["code"], "refused", "{reply}");
        assert!(
            reply["message"].as_str().unwrap().contains("original account"),
            "{reply}"
        );
        assert_eq!(tasks(&mut peer, &parent), held);
        expect_held(&lever);
        assert!(!dir.0.join("reviews").exists());
    }
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let one = decision(&parent, &held[0], json!({"kind":"resume","task":held[0]["id"]}));
    assert_eq!(call(&mut peer, one)["reply"], "ok");
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    wait_until("the selected assignment", || {
        tasks(&mut peer, &parent)[0]["state"] == "done"
    });
    let current = tasks(&mut peer, &parent);
    let finish = decision(&parent, &current[0], json!({"kind":"return-results"}));
    assert_eq!(call(&mut peer, finish)["reply"], "ok");
    let results = report(&mut drawer, &parent, 2);
    assert_eq!(results[0]["answer"], "Finding 1");
    assert_eq!(results[1]["prompt_may_have_been_sent"], false);
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "part 1\n");
    expect_delivery(&db, "delivered");
}

fn checking_recovered_prompt(dir: &Path) -> (RunningLever, UnixStream, String, Value) {
    let source = parent_instance(dir, &dir.join("source"), false);
    let (lever, mut peer, parent, held) = interrupted(dir, &source);
    std::fs::remove_file(dir.join("checking-review")).unwrap();
    std::fs::write(dir.join("hold-review"), "").unwrap();
    let one = decision(&parent, &held, json!({"kind":"resume","task":held["id"]}));
    assert_eq!(call(&mut peer, one)["reply"], "ok");
    wait_until("checking the approved session", || dir.join("checking-review").exists());
    (lever, peer, parent, held)
}

#[test]
fn an_approved_prompt_stays_unsent_when_all_account_check_slots_are_busy() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = checking_recovered_prompt(&dir.0);
    let stale = decision(&parent, &held, json!({"kind":"return-results"}));
    let hold = dir.0.join("source/hold-account");
    let checking = dir.0.join("source/checking-account");
    std::fs::write(&hold, "").unwrap();
    let mut clients = Vec::new();
    for _ in 0..8 {
        let mut client = handshake(&lever.person);
        write_frame(&mut client, &stale).unwrap();
        wait_until("checking the parent account", || checking.exists());
        std::fs::remove_file(&checking).unwrap();
        clients.push(client);
    }
    std::fs::remove_file(dir.0.join("hold-review")).unwrap();
    wait_until("the dispatch decision", || {
        tasks(&mut peer, &parent)[0]["state"] != "working" || dir.0.join("reviews").exists()
    });
    std::fs::remove_file(hold).unwrap();
    for mut client in clients {
        let reply = read_until(&mut client, |v| v.get("reply").is_some());
        assert_eq!(reply["code"], "refused", "{reply}");
    }
    let current = tasks(&mut peer, &parent);
    assert_eq!(current[0]["state"], "interrupted", "{current}");
    assert_eq!(current[0]["recovery"]["state"], "unsent", "{current}");
    assert_ne!(current[0]["recovery"]["revision"], held["recovery"]["revision"]);
    assert!(!dir.0.join("reviews").exists());
    expect_held(&lever);
}

#[test]
fn a_slow_pair_of_account_checks_still_delivers_the_approved_prompt_once() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, _) = checking_recovered_prompt(&dir.0);
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let stores = [&dir.0, &dir.0.join("source")];
    for home in stores {
        std::fs::write(home.join("hold-account"), "").unwrap();
    }
    std::fs::remove_file(dir.0.join("hold-review")).unwrap();
    for home in stores {
        wait_until("checking the account", || home.join("checking-account").exists());
        std::thread::sleep(std::time::Duration::from_millis(5500));
        assert_eq!(call(&mut peer, json!({"op":"status"}))["reply"], "status");
        let current = tasks(&mut peer, &parent);
        assert_eq!(current[0]["state"], "working", "{current}");
        assert!(!dir.0.join("reviews").exists());
        std::fs::remove_file(home.join("hold-account")).unwrap();
    }
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    assert_eq!(report(&mut drawer, &parent, 1)[0]["answer"], "Finding 1");
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "part 1\n");
    expect_delivery(&store(&lever), "delivered");
}

#[test]
fn a_timed_out_account_check_leaves_an_unsent_recovery_for_a_new_decision() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = checking_recovered_prompt(&dir.0);
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    drawer
        .set_read_timeout(Some(std::time::Duration::from_secs(15)))
        .unwrap();
    std::fs::write(dir.0.join("hold-account"), "").unwrap();
    std::fs::remove_file(dir.0.join("hold-review")).unwrap();
    wait_until("checking the reviewer", || dir.0.join("checking-account").exists());
    let task = task_ended(&mut drawer, &json!({"task":held["id"]}));
    assert_eq!(task["state"], "interrupted", "{task}");
    assert_eq!(task["recovery"]["state"], "unsent", "{task}");
    assert_eq!(task["child"]["turn"], 2);
    assert!(!dir.0.join("reviews").exists());
    assert!(!dir.0.join("answered-account").exists());
    expect_held(&lever);
    std::fs::remove_file(dir.0.join("hold-account")).unwrap();
    let stale = decision(&parent, &held, json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut peer, stale)["code"], "refused");
    assert_eq!(tasks(&mut peer, &parent)[0], task);
    let approved = decision(&parent, &task, json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut peer, approved)["reply"], "ok");
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    let result = report(&mut drawer, &parent, 1);
    assert_eq!(result[0]["child"]["turn"], 3);
    assert_eq!(result[0]["answer"], "Finding 1");
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "part 1\n");
    expect_delivery(&store(&lever), "delivered");
}

#[test]
fn losing_the_working_parent_before_dispatch_keeps_the_approved_prompt_unsent() {
    for changed in [false, true] {
        let dir = TempDir::new();
        let source = parent_instance(&dir.0, &dir.0.join("source"), false);
        let (lever, mut peer, parent, _) = interrupted(&dir.0, &source);
        let sent = call(&mut peer, json!({"op":"send","thread":parent,"text":"wait"}));
        assert_eq!(sent["reply"], "sent", "{sent}");
        read_until(&mut peer, |event| {
            event["event"] == "text" && event["text"] == "waiting"
        });
        let held = &tasks(&mut peer, &parent)[0];
        let one = decision(&parent, held, json!({"kind":"resume","task":held["id"]}));
        std::fs::remove_file(dir.0.join("checking-review")).unwrap();
        std::fs::write(dir.0.join("hold-review"), "").unwrap();
        assert_eq!(call(&mut peer, one.clone())["reply"], "ok");
        wait_until("checking the approved session", || {
            dir.0.join("checking-review").exists()
        });
        steer_ends(&mut peer, &parent, "disconnect", "uncertain");
        wait_until("the parent harness to exit", || {
            resume(&mut peer, &parent)["turns"][1]["state"] == "interrupted"
        });
        if changed {
            std::fs::write(dir.0.join("workspace"), "other").unwrap();
        }
        std::fs::remove_file(dir.0.join("hold-review")).unwrap();
        wait_until("the dispatch decision", || {
            tasks(&mut peer, &parent)[0]["state"] != "working"
        });
        let task = &tasks(&mut peer, &parent)[0];
        assert!(!dir.0.join("reviews").exists());
        assert_eq!(task["state"], if changed { "failed" } else { "interrupted" }, "{task}");
        if changed {
            continue;
        }
        assert_eq!(task["recovery"]["state"], "unsent", "{task}");
        assert_eq!(task["child"]["turn"], 2);
        expect_held(&lever);
        assert_eq!(call(&mut peer, one)["code"], "refused");
        let fresh = decision(&parent, task, json!({"kind":"resume","task":task["id"]}));
        let reply = call(&mut peer, fresh);
        assert_eq!(reply["reply"], "ok", "{reply}");
        std::fs::write(dir.0.join("release-1"), "").unwrap();
        wait_until("the new decision", || tasks(&mut peer, &parent)[0]["state"] == "done");
        let saved = &tasks(&mut peer, &parent)[0];
        assert_eq!(saved["child"]["turn"], 3);
        assert_eq!(saved["excerpt"], "Finding 1");
        assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "part 1\n");
    }
}

#[test]
fn a_missing_parent_answer_holds_the_recovery_but_a_changed_delegate_fails_it() {
    for change in [false, true] {
        let dir = TempDir::new();
        let (lever, mut peer, parent, held) = checking_recovered_prompt(&dir.0);
        std::fs::write(dir.0.join("source/fail-account"), "").unwrap();
        if change {
            std::fs::write(dir.0.join("workspace"), "other").unwrap();
        }
        std::fs::remove_file(dir.0.join("hold-review")).unwrap();
        wait_until("the dispatch decision", || {
            tasks(&mut peer, &parent)[0]["state"] != "working"
        });
        let current = tasks(&mut peer, &parent);
        let task = &current[0];
        assert_eq!(
            task["state"],
            if change { "failed" } else { "interrupted" },
            "{current}"
        );
        if !change {
            assert_eq!(task["recovery"]["state"], "unsent", "{current}");
            assert_ne!(task["recovery"]["revision"], held["recovery"]["revision"]);
            expect_held(&lever);
        }
        assert!(!dir.0.join("reviews").exists());
    }
}

#[test]
fn stop_group_while_checking_an_approved_prompt_discards_the_late_account_answer() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = checking_recovered_prompt(&dir.0);
    std::fs::write(dir.0.join("hold-account"), "").unwrap();
    std::fs::remove_file(dir.0.join("hold-review")).unwrap();
    wait_until("checking the reviewer", || dir.0.join("checking-account").exists());
    let stop = json!({"op":"stop-group","thread":parent,"group":held["group"]});
    assert_eq!(call(&mut peer, stop)["reply"], "ok");
    std::fs::remove_file(dir.0.join("hold-account")).unwrap();
    wait_until("the late account answer", || dir.0.join("answered-account").exists());
    wait_until("the stopped assignment", || {
        tasks(&mut peer, &parent)[0]["state"] == "stopped"
    });
    let stopped = &tasks(&mut peer, &parent)[0];
    assert!(stopped.get("progress_turn").is_none() && stopped.get("prompt_may_have_been_sent").is_none());
    expect_delivery(&store(&lever), "suppressed");
    assert!(!dir.0.join("reviews").exists());
}

fn block_repeat(dir: &Path, lever: &RunningLever, peer: &mut UnixStream, parent: &str, task: &Value) -> Value {
    let repeat = decision(parent, task, json!({"kind":"send-again","task":task["id"]}));
    std::fs::write(dir.join("hold-review"), "").unwrap();
    assert_eq!(call(peer, repeat.clone())["reply"], "ok");
    wait_until("the resumed session", || dir.join("checking-review").exists());
    std::fs::remove_file(dir.join("checking-review")).unwrap();
    std::fs::write(dir.join("fail-account"), "").unwrap();
    std::fs::remove_file(dir.join("hold-review")).unwrap();
    wait_until("the blocked repeat", || tasks(peer, parent)[0]["state"] != "working");
    let current = tasks(peer, parent);
    assert_eq!(current[0]["recovery"]["state"], "uncertain", "{current}");
    assert_ne!(current[0]["recovery"]["revision"], task["recovery"]["revision"]);
    assert!(
        store(lever)
            .query_row(
                "SELECT delivery='held' AND return_turn IS NULL FROM task_groups WHERE id=?1",
                [task["group"].as_str().unwrap()],
                |r| r.get::<_, bool>(0)
            )
            .unwrap()
    );
    std::fs::remove_file(dir.join("fail-account")).unwrap();
    repeat
}

fn blocked_repeat(dir: &TempDir) -> (RunningLever, UnixStream, String, Value) {
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    let receipt = call(&mut peer, limited_task(&parent, "wait", "wait"));
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    wait_until("the original partial answer", || {
        resume(&mut peer, child)["turns"][0]["answer"] == "waiting"
    });
    let (mut lever, mut peer) = restart(&dir.0, &mut lever);
    let original = resume(&mut peer, child)["turns"][0].clone();
    let held = tasks(&mut peer, &parent);
    let repeat = block_repeat(&dir.0, &lever, &mut peer, &parent, &held[0]);
    let (lever, mut peer) = restart(&dir.0, &mut lever);
    let held = tasks(&mut peer, &parent);
    assert_eq!(held[0]["recovery"]["state"], "uncertain");
    assert_eq!(resume(&mut peer, child)["turns"][0], original);
    assert_eq!(call(&mut peer, repeat)["code"], "refused");
    let all = decision(&parent, &held[0], json!({"kind":"resume-remaining"}));
    assert_eq!(call(&mut peer, all)["code"], "refused");
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "wait\n");
    (lever, peer, parent, receipt)
}

#[test]
fn a_blocked_repeat_returns_the_previous_attempts_progress_once() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, receipt) = blocked_repeat(&dir);
    let mut drawer = handshake(&lever.surface);
    let held = tasks(&mut peer, &parent);
    let opened = resume(&mut drawer, &parent);
    let listed = terminal(&dir.0, &lever, &["tasks", &parent], "", true);
    let release = decision(&parent, &held[0], json!({"kind":"return-results"}));
    assert_eq!(call(&mut peer, release.clone())["reply"], "ok");
    let results = report(&mut drawer, &parent, 1);
    assert_eq!(results.len(), 1);
    let result = &results[0];
    assert_eq!(result["partial"], "waiting", "{result}");
    assert_eq!(result["progress_turn"], 1);
    assert_eq!(result["child"], json!({"thread":receipt["tasks"][0]["child"],"turn":2}));
    assert_eq!(result["prompt_may_have_been_sent"], true);
    assert!(result["answer"].is_null());
    assert_eq!(held[0]["activity"], "waiting");
    assert_eq!(held[0]["progress_turn"], 1);
    assert_eq!(opened["turns"][0]["tasks"], held);
    assert!(listed.contains("Last progress from turn 1 · waiting"), "{listed}");
    assert!(listed.contains("Prompt may have been sent"), "{listed}");
    assert_eq!(call(&mut peer, release)["code"], "refused");
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "wait\n");
    expect_delivery(&store(&lever), "delivered");
}

#[test]
fn a_blocked_repeat_keeps_the_last_act_without_copying_later_work_or_a_private_question() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
    let first = call(&mut peer, limited_task(&parent, "first", "long command"));
    let child = first["tasks"][0]["child"].as_str().unwrap();
    wait_until("the first command", || {
        tasks(&mut peer, &parent)[0]["activity"]
            .as_str()
            .is_some_and(|s| s.contains("cargo test"))
    });
    let (mut lever, mut peer) = restart(&dir.0, &mut lever);
    let original = &tasks(&mut peer, &parent)[0];
    block_repeat(&dir.0, &lever, &mut peer, &parent, original);
    let (mut lever, mut peer) = restart(&dir.0, &mut lever);
    let mut next = reassign(&parent, child, "second");
    next["assignments"][0]["brief"] = json!("Which change?");
    let second = call(&mut peer, next);
    assert_eq!(second["tasks"][0]["child"], child, "{second}");
    wait_until("a private question on the second assignment", || {
        tasks(&mut peer, &parent)[0]["waiting"] == true
    });
    let (mut lever, mut peer) = restart(&dir.0, &mut lever);
    let held = &tasks(&mut peer, &parent)[0];
    assert_eq!(held["id"], second["tasks"][0]["task"]);
    block_repeat(&dir.0, &lever, &mut peer, &parent, held);
    let (lever, mut peer) = restart(&dir.0, &mut lever);
    let sent = call(&mut peer, json!({"op":"send","thread":child,"text":"Private review"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(text_of(&turn_events(&mut peer, child, 5)), "Independent answer");
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    let held = tasks(&mut peer, &parent);
    assert_eq!(held[1]["activity"], original["activity"]);
    assert_eq!(held[1]["progress_turn"], 1);
    assert!(
        held[0].get("activity").is_none() && held[0].get("progress_turn").is_none(),
        "{held}"
    );
    for (index, parent_turn) in [(1, 1), (0, 2)] {
        let release = decision(&parent, &held[index], json!({"kind":"return-results"}));
        assert_eq!(call(&mut peer, release)["reply"], "ok");
        let results = report(&mut drawer, &parent, parent_turn);
        assert_eq!(results.len(), 1);
        let result = &results[0];
        assert_eq!(result["id"], held[index]["id"]);
        assert_eq!(result["child"], held[index]["child"]);
        assert_eq!(result["prompt_may_have_been_sent"], true);
        assert!(result["answer"].is_null());
        assert_eq!(result["partial"], held[index]["activity"]);
        assert_eq!(result["progress_turn"], held[index]["progress_turn"]);
    }
    let read = |id: &Value| json!({"name":"task_result","arguments":{"task":id}});
    let n = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([read(&first["tasks"][0]["task"]), read(&second["tasks"][0]["task"])]),
    );
    let results = tool_results(&mut peer, &parent, n);
    assert_eq!(results["replies"][0]["partial"], original["activity"]);
    assert_eq!(results["replies"][0]["progress_turn"], 1);
    assert!(results["replies"][1].get("partial").is_none());
    let history = resume(&mut peer, &parent).to_string();
    for private in ["Independent answer", "Which change should I check?", "Private review"] {
        assert!(!history.contains(private));
    }
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap(),
        "long command\nWhich change?\nPrivate review\n"
    );
}

#[test]
fn repeated_checks_keep_the_source_turn_until_a_new_prompt_reaches_the_delegate() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent, receipt) = blocked_repeat(&dir);
    let held = tasks(&mut peer, &parent);
    let stale = block_repeat(&dir.0, &lever, &mut peer, &parent, &held[0]);
    let (lever, mut peer) = restart(&dir.0, &mut lever);
    let task = &tasks(&mut peer, &parent)[0];
    assert_eq!(task["child"]["turn"], 3);
    assert_eq!(task["activity"], "waiting");
    assert_eq!(task["progress_turn"], 1);
    assert_eq!(task["recovery"]["state"], "uncertain");
    assert_eq!(call(&mut peer, stale)["code"], "refused");
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "wait\n");
    std::fs::write(dir.0.join("finding"), "New finding").unwrap();
    let fresh = decision(
        &parent,
        task,
        json!({"kind":"send-again","task":receipt["tasks"][0]["task"]}),
    );
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    assert_eq!(call(&mut peer, fresh)["reply"], "ok");
    let results = report(&mut drawer, &parent, 1);
    assert_eq!(results.len(), 1);
    let result = &results[0];
    assert_eq!(result["answer"], "New finding", "{result}");
    assert_eq!(result["child"]["turn"], 4);
    assert!(result.get("partial").is_none() && result.get("progress_turn").is_none());
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "wait\nwait\n");
    let saved = &tasks(&mut peer, &parent)[0];
    assert_eq!(saved["excerpt"], "New finding");
    assert!(saved.get("progress_turn").is_none() && saved.get("activity").is_none());
    expect_delivery(&store(&lever), "delivered");
}

#[test]
fn an_unverified_repeat_still_needs_individual_confirmation_after_restart() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, receipt) = blocked_repeat(&dir);
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    let held = tasks(&mut peer, &parent);
    let fresh = decision(
        &parent,
        &held[0],
        json!({"kind":"send-again","task":receipt["tasks"][0]["task"]}),
    );
    assert_eq!(call(&mut peer, fresh)["reply"], "ok");
    wait_until("the newly confirmed attempt", || {
        resume(&mut peer, child)["turns"][2]["answer"] == "waiting"
    });
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "wait\nwait\n");
    let stop = json!({"op":"stop-group","thread":parent,"group":held[0]["group"]});
    assert_eq!(call(&mut peer, stop)["reply"], "ok");
    expect_delivery(&store(&lever), "suppressed");
}

#[test]
fn a_timed_out_account_check_on_first_use_still_requires_a_matching_live_session() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut drawer = handshake(&lever.surface);
    resume(&mut drawer, &parent);
    peer.set_read_timeout(Some(std::time::Duration::from_secs(15))).unwrap();
    std::fs::write(dir.0.join("hold-account"), "").unwrap();
    let receipt = call(&mut peer, limited_task(&parent, "first", "Private review"));
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    assert!(dir.0.join("checking-account").exists());
    assert!(!dir.0.join("answered-account").exists());
    let task = task_ended(&mut drawer, &receipt);
    assert_eq!(task["state"], "done", "{task}");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap(),
        "Private review\n"
    );
}

#[test]
fn a_child_workspace_switch_during_session_start_blocks_the_recovered_prompt() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, held) = checking_recovered_prompt(&dir.0);
    std::fs::write(dir.0.join("workspace"), "other").unwrap();
    std::fs::remove_file(dir.0.join("hold-review")).unwrap();
    wait_until("the recovered prompt decision", || {
        dir.0.join("reviews").exists() || tasks(&mut peer, &parent)[0]["state"] != "working"
    });
    assert!(!dir.0.join("reviews").exists());
    let sent: bool = store(&lever)
        .query_row(
            "SELECT review_source IS NOT NULL FROM turns WHERE thread_id=?1 AND turn_number=2",
            [held["child"]["thread"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!sent);
}

#[test]
fn stop_cancels_the_first_child_account_check_without_blocking_the_service() {
    hold_first_check("stop");
}

#[test]
fn a_workspace_switch_invalidates_the_first_child_account_check() {
    hold_first_check("refresh");
}

#[test]
fn a_first_account_response_cannot_authorize_a_different_live_child() {
    hold_first_check("silent");
}

fn hold_first_check(change: &str) {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut client = handshake(&lever.person);
    let hold = dir.0.join("hold-account");
    let checking = dir.0.join("checking-account");
    std::fs::write(&hold, "").unwrap();
    let mut unavailable = limited_task(&parent, "invalid", "Never sent");
    unavailable["assignments"][0]["model"] = json!("missing");
    assert_eq!(call(&mut client, unavailable)["code"], "refused");
    assert!(!checking.exists());
    write_frame(&mut client, &limited_task(&parent, "first", "part 1")).unwrap();
    wait_until("checking a first assignment", || {
        checking.exists() || dir.0.join("reviews").exists()
    });
    assert!(checking.exists());
    peer.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
    assert_eq!(call(&mut peer, json!({"op":"status"}))["reply"], "status");
    assert_eq!(tasks(&mut peer, &parent), json!([]));
    if change == "stop" {
        assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
        client
            .set_read_timeout(Some(std::time::Duration::from_secs(2)))
            .unwrap();
        let refusal = read_until(&mut client, |v| v.get("reply").is_some());
        assert_eq!(refusal["code"], "refused", "{refusal}");
    } else {
        std::fs::write(dir.0.join("workspace"), "other").unwrap();
        if change == "refresh" {
            assert_eq!(
                call(&mut peer, json!({"op":"check-instances","id":"fixture"}))["reply"],
                "instances"
            );
        }
    }
    std::fs::remove_file(hold).unwrap();
    wait_until("the old account response", || dir.0.join("answered-account").exists());
    if change != "stop" {
        let reply = read_until(&mut client, |v| v.get("reply").is_some());
        if change == "silent" && reply["reply"] == "delegated" {
            wait_until("the live child to verify its own account", || {
                dir.0.join("reviews").exists() || tasks(&mut peer, &parent)[0]["state"] != "working"
            });
            assert_eq!(tasks(&mut peer, &parent)[0]["state"], "failed");
        } else {
            assert_eq!(reply["code"], "refused", "{reply}");
        }
    }
    if change != "silent" {
        assert_eq!(tasks(&mut peer, &parent), json!([]));
        assert!(!dir.0.join("review-opened").exists());
    }
    assert!(!dir.0.join("reviews").exists());
}

#[test]
fn a_failed_account_check_leaves_first_use_to_the_matching_live_child_only() {
    for switched in [false, true] {
        let dir = TempDir::new();
        let (lever, mut peer, parent) = delegate_parent(&dir.0);
        let mut drawer = handshake(&lever.surface);
        resume(&mut drawer, &parent);
        std::fs::write(dir.0.join("fail-account"), "").unwrap();
        if switched {
            std::fs::write(dir.0.join("workspace"), "other").unwrap();
        }
        let receipt = call(&mut peer, limited_task(&parent, "first", "Private review"));
        assert_eq!(receipt["reply"], "delegated", "{receipt}");
        let task = task_ended(&mut drawer, &receipt);
        if switched {
            assert_eq!(task["state"], "failed", "{task}");
            assert!(!dir.0.join("reviews").exists());
        } else {
            assert_eq!(task["state"], "done", "{task}");
            assert_eq!(
                std::fs::read_to_string(dir.0.join("reviews")).unwrap(),
                "Private review\n"
            );
        }
    }
}

#[test]
fn a_failed_account_check_cannot_use_readiness_to_resume_an_unsent_child() {
    let dir = TempDir::new();
    let source = parent_instance(&dir.0, &dir.0.join("source"), false);
    let (lever, mut peer, parent, held) = interrupted(&dir.0, &source);
    std::fs::write(dir.0.join("fail-account"), "").unwrap();
    let resume_child = decision(&parent, &held, json!({"kind":"resume","task":held["id"]}));
    let refusal = call(&mut peer, resume_child);
    assert_eq!(refusal["code"], "refused", "{refusal}");
    expect_held(&lever);
    assert_eq!(tasks(&mut peer, &parent)[0], held);
    assert!(!dir.0.join("reviews").exists());
}
