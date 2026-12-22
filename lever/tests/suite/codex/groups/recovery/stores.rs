use super::*;
use crate::claude_code::{claude_instance_json, wait_for_instance_state, write_stub_account};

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
    std::fs::write(dir.join("workspace"), "fixture").unwrap();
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
    let hold = dir.join("hold-review");
    std::fs::write(&hold, "").unwrap();
    let task = call(&mut peer, review(&parent, "check", "part 1"));
    assert_eq!(task["reply"], "review-accepted", "{task}");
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
