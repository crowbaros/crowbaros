use super::*;
use crate::codex::side::{prompts, stop, wait_for_text};

#[test]
fn side_in_a_managed_copy_shares_its_parents_folder_without_claiming_it() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    fs::write(book.join("text"), "book").unwrap();
    for flag in ["full", "with-forks", "record-folders"] {
        fs::write(dir.0.join(flag), "").unwrap();
    }
    fs::write(dir.0.join("workspace"), "example").unwrap();
    let lever = start(&dir.0);
    let mut drawer = handshake(&lever.surface);
    let project = open(&mut drawer, &book);
    let receipt = call(
        &mut drawer,
        request(
            json!({"project":project,"request_id":"work","title":"Book notes","instance":"fixture",
            "workspace":{"type":"copy"},"message":"Read the book"}),
        ),
    );
    assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
    let parent = receipt["thread_id"].as_str().unwrap();
    let path = receipt["copy_path"].clone();
    finished(&mut drawer, parent);
    wait_until("the note about suggested replies", || {
        resume(&mut drawer, parent).to_string().contains("suggested replies")
    });
    let mut before = resume(&mut drawer, parent);
    assert_eq!(before["title"], "Book notes", "{before}");
    call(&mut drawer, json!({"op":"instances"}));
    call(&mut drawer, json!({"op":"models","instance":"fixture","cwd":path}));
    let threads = list(&mut drawer).len();
    let ask = ask(&project, &before, 1, "Which chapter?");
    fs::write(dir.0.join("record-parent"), "").unwrap();
    let reply = call(&mut drawer, ask.clone());
    assert_eq!(reply["reply"], "sent", "{reply}");
    let child = reply["thread"].as_str().unwrap();
    let saved = finished(&mut drawer, child);
    assert_eq!(saved["side"]["thread"], parent);
    assert_eq!(saved["side"]["context"], "native");
    assert_eq!(saved["mode"], before["mode"]);
    assert!(prompts(&dir.0)[0][0].contains("You share the parent’s managed copy."));
    let mut terminal = handshake(&lever.person);
    let rows = list(&mut terminal);
    assert_eq!(rows.len(), threads + 1);
    let listed = rows.iter().find(|row| row["thread"] == child).unwrap();
    assert_eq!(listed["project"], project);
    for view in [&saved, listed] {
        for field in ["copy_id", "copy_source", "copy_path", "cwd"] {
            assert_eq!(view[field], receipt[field], "{field}: {view}");
        }
    }
    assert_eq!(call(&mut drawer, ask)["code"], "refused");
    let again = call(&mut terminal, json!({"op":"send","thread":child,"text":"Which page?"}));
    assert_eq!(again["turn"], 2, "{again}");
    assert_eq!(text_of(&turn_events(&mut terminal, child, 2)), "answered");
    let prompts: Vec<_> = observed(&dir.0)
        .into_iter()
        .filter(|entry| entry[0] == "turn/start" && entry[1] == child)
        .collect();
    assert_eq!(prompts, vec![json!(["turn/start", child, path]); 2]);
    assert!(!dir.0.join("review-opened").exists());
    assert_eq!(copies(&mut terminal, &project).len(), 1);
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    let owner: String = db
        .query_row("SELECT id FROM threads WHERE copy_id IS NOT NULL", [], |r| r.get(0))
        .unwrap();
    assert_eq!(owner, parent);
    let mut after = resume(&mut drawer, parent);
    for record in [&mut before, &mut after] {
        record.as_object_mut().unwrap().remove("seq");
    }
    assert_eq!(after, before);
    let followup = call(&mut drawer, json!({"op":"send","thread":parent,"text":"Next page"}));
    assert_eq!(followup["reply"], "sent", "{followup}");
    assert_eq!(text_of(&turn_events(&mut drawer, parent, 2)), "answered");
}

fn ask(project: &str, saved: &Value, key: usize, text: &str) -> Value {
    json!({"op":"ask-side","draft_key":format!("{key:032x}"),"text":text,
        "source":{"thread":saved["thread"],"instance":"fixture","cwd":saved["cwd"],"model":saved["model"],
            "effort":saved["effort"],"project":project}})
}

fn beside(drawer: &mut UnixStream, question: Value) -> String {
    let accepted = call(drawer, question);
    assert_eq!(accepted["reply"], "sent", "{accepted}");
    accepted["thread"].as_str().unwrap().to_owned()
}

fn follow(peer: &mut UnixStream, thread: &str, text: &str) -> Value {
    call(peer, json!({"op":"send","thread":thread,"text":text}))
}

#[test]
fn a_side_in_a_managed_copy_can_tell_the_parent_once_only_while_the_copy_matches() {
    for changed in [false, true] {
        let dir = TempDir::new();
        let root = dir.0.join("Book");
        repo(&root);
        let manager = manager_with_groups(&dir.0);
        let lever = start_with_manager(&dir.0, &manager.socket, Vec::new());
        let mut person = handshake(&lever.person);
        let mut drawer = handshake(&lever.surface);
        let project = open(&mut person, &root);
        let (parent, path) = launch_in_copy(&mut person, &project);
        let tell = json!({"name":"send_thread","arguments":{"thread_id":parent,"message":"Wait for the dates."}});
        fs::write(dir.0.join("tool-calls"), json!([tell, tell]).to_string()).unwrap();
        fs::write(dir.0.join("bridge-apart"), "").unwrap();
        let side = beside(
            &mut drawer,
            ask(&project, &resume(&mut person, &parent), 1, "Use the review tools"),
        );
        wait_until("the bridge to start", || dir.0.join("bridge-up").exists());
        real_client::place_in_group(&thread_groups(&dir.0), &side);
        if changed {
            git(&path, &["switch", "-c", "other"]);
        }
        fs::write(dir.0.join("placed"), "").unwrap();
        let replies = &tool_results(&mut drawer, &side, 1)["replies"];
        if changed {
            assert!(
                replies[0]["error"].is_string() && replies[1]["error"].is_string(),
                "{replies}"
            );
            assert_eq!(turn_count(&mut person, &parent), 1);
        } else {
            assert_eq!(replies[0]["delivered"], "started", "{replies}");
            assert_eq!(replies[1]["delivered"], "already", "{replies}");
            assert_eq!(turn_done(&mut person, &parent, 2)["state"], "done");
            assert_eq!(turn_count(&mut person, &parent), 2);
        }
    }
}

#[test]
fn a_side_in_a_managed_copy_checks_both_folders_before_using_a_draft_or_steering() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let desk = dir.0.join("Desk");
    fs::create_dir(&desk).unwrap();
    let (lever, mut peer, project, parent, path) =
        launch_copy_parent(&dir.0, vec![codex_instance("desk", "Desk", &desk)], &shelf, &root);
    let mut drawer = handshake(&lever.surface);
    let saved = resume(&mut peer, &parent);
    let question = ask(&project, &saved, 1, "wait");
    let mut rules = json!([]);
    for folder in [&shelf, &root, &path] {
        let denied = json!([{"folder":folder,"allowed":["desk"]}]);
        set_limits(&mut peer, &rules, &denied);
        rules = denied;
        let refusal = call(&mut drawer, question.clone());
        assert_eq!(refusal["code"], "refused", "{refusal}");
        assert_eq!(refusal["request"], question["draft_key"]);
        assert_eq!(list(&mut drawer).len(), 1);
    }
    let allowed = json!([{"folder":shelf,"allowed":["fixture","desk"]},{"folder":path,"allowed":["fixture"]}]);
    set_limits(&mut peer, &rules, &allowed);
    git(&path, &["switch", "-c", "other"]);
    let refused = call(&mut drawer, question.clone());
    assert_eq!(refused["code"], "project-error", "{refused}");
    assert_eq!(list(&mut drawer).len(), 1);
    git(&path, &["switch", "edition"]);
    let side = beside(&mut drawer, question);
    wait_for_text(&mut drawer, &side);
    let child = resume(&mut peer, &side);
    assert_eq!(child["side"]["context"], "handoff");
    assert_eq!(child["mode"], saved["mode"]);
    assert_eq!(child["copy_branch"], "edition");
    let denied = json!([{"folder":shelf,"allowed":["desk"]},{"folder":path,"allowed":["fixture"]}]);
    set_limits(&mut peer, &allowed, &denied);
    let wrong_harness = follow(&mut peer, &side, "Withhold this");
    assert_eq!(wrong_harness["code"], "refused", "{wrong_harness}");
    set_limits(&mut peer, &denied, &allowed);
    git(&path, &["switch", "other"]);
    let wrong_copy = follow(&mut peer, &side, "Withhold this too");
    assert_eq!(wrong_copy["code"], "project-error", "{wrong_copy}");
    git(&path, &["switch", "edition"]);
    steer(&mut peer, &side, "Go ahead");
    assert_eq!(turn_done(&mut peer, &side, 1)["state"], "done");
    set_limits(&mut peer, &allowed, &denied);
    let no_follow = follow(&mut peer, &side, "Withhold next turn");
    assert_eq!(no_follow["code"], "refused", "{no_follow}");
    assert_eq!(turn_count(&mut peer, &side), 1);
    set_limits(&mut peer, &denied, &allowed);
    assert_eq!(follow(&mut peer, &side, "Continue")["turn"], 2);
    assert_eq!(turn_done(&mut peer, &side, 2)["state"], "done");
    assert_eq!(turn_count(&mut peer, &parent), 1);
}

#[test]
fn a_side_in_a_managed_copy_withholds_the_first_prompt_if_access_or_identity_changes_while_opening() {
    for change in ["source limits", "copy branch", "source folder", "copy folder"] {
        let dir = TempDir::new();
        let shelf = dir.0.join("Shelf");
        let root = shelf.join("Book");
        let desk = dir.0.join("Desk");
        fs::create_dir(&desk).unwrap();
        let (lever, mut peer, project, parent, path) =
            launch_copy_parent(&dir.0, vec![codex_instance("desk", "Desk", &desk)], &shelf, &root);
        let mut drawer = handshake(&lever.surface);
        let question = ask(&project, &resume(&mut peer, &parent), 1, "Withhold this");
        fs::remove_file(dir.0.join("opened")).unwrap();
        fs::write(dir.0.join("record-parent"), "").unwrap();
        let hold = dir.0.join("hold-open");
        fs::write(&hold, "").unwrap();
        let side = beside(&mut drawer, question);
        wait_until("the Side session to open", || dir.0.join("opened").exists());
        match change {
            "source limits" => set_limits(&mut peer, &json!([]), &json!([{"folder":root,"allowed":["desk"]}])),
            "copy branch" => {
                git(&path, &["switch", "-c", "other"]);
            }
            _ => {
                let original = if change == "source folder" { &root } else { &path };
                fs::rename(original, dir.0.join("saved")).unwrap();
                fs::create_dir(original).unwrap();
            }
        }
        fs::remove_file(hold).unwrap();
        let turn = turn_done(&mut peer, &side, 1);
        assert_eq!(turn["state"], "failed", "{change}: {turn}");
        assert!(!dir.0.join("parent-prompts").exists(), "{change}");
        assert_eq!(turn_count(&mut peer, &parent), 1);
    }
}

#[test]
fn queued_side_messages_in_a_managed_copy_check_the_original_limits_at_dispatch() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let desk = dir.0.join("Desk");
    fs::create_dir(&desk).unwrap();
    let (lever, mut peer, project, parent, _) =
        launch_copy_parent(&dir.0, vec![codex_instance("desk", "Desk", &desk)], &shelf, &root);
    let mut drawer = handshake(&lever.surface);
    fs::write(dir.0.join("record-parent"), "").unwrap();
    let side = beside(
        &mut drawer,
        ask(&project, &resume(&mut peer, &parent), 1, "until released"),
    );
    wait_until("the Side prompt", || !prompts(&dir.0).is_empty());
    assert!(prompts(&dir.0)[0][0].contains("You share the parent’s managed copy."));
    let queued = follow(&mut peer, &side, "Do not send");
    assert_eq!(queued["reply"], "queued", "{queued}");
    let denied = json!([{"folder":root,"allowed":["desk"]}]);
    set_limits(&mut peer, &json!([]), &denied);
    let release = dir.0.join(format!("release-{side}"));
    fs::write(&release, "").unwrap();
    assert_eq!(turn_done(&mut peer, &side, 1)["state"], "done");
    assert_eq!(turn_done(&mut peer, &side, 2)["state"], "failed");
    assert_eq!(prompts(&dir.0).len(), 1);
    set_limits(&mut peer, &denied, &json!([]));
    assert_eq!(follow(&mut peer, &side, "until released again")["turn"], 3);
    wait_until("the next Side prompt", || prompts(&dir.0).len() == 2);
    assert_eq!(follow(&mut peer, &side, "Continue")["reply"], "queued");
    fs::write(release, "").unwrap();
    assert_eq!(turn_done(&mut peer, &side, 4)["state"], "done");
    assert_eq!(prompts(&dir.0)[2], ["Continue"]);
}

#[test]
fn tightening_access_stops_wider_side_work_in_a_managed_copy_and_promotion_keeps_the_limit() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let (lever, mut peer, project, parent, path) = launch_copy_parent(&dir.0, Vec::new(), &shelf, &root);
    let mut drawer = handshake(&lever.surface);
    let side = beside(&mut drawer, ask(&project, &resume(&mut peer, &parent), 1, "wait"));
    wait_for_text(&mut drawer, &side);
    assert_eq!(follow(&mut peer, &parent, "tighten")["turn"], 2);
    assert_eq!(turn_done(&mut peer, &parent, 2)["state"], "done");
    assert_eq!(turn_done(&mut peer, &side, 1)["state"], "stopped");
    let wider = call(&mut peer, json!({"op":"set-mode","thread":side,"mode":"unrestricted"}));
    assert_eq!(wider["code"], "invalid-mode", "{wider}");
    let promote = call(&mut peer, json!({"op":"promote-side","thread":side,"parent":parent}));
    assert_eq!(promote["reply"], "ok", "{promote}");
    let own = resume(&mut drawer, &side);
    assert_eq!(own["mode"], "read-only");
    assert_eq!(own["cwd"], json!(path));
    assert_eq!(follow(&mut peer, &side, "Continue")["turn"], 2);
    assert_eq!(turn_done(&mut peer, &side, 2)["state"], "done");
    assert_eq!(fs::read_to_string(dir.0.join("access")).unwrap(), "readOnly/on-request");
}

#[test]
fn only_after_promotion_can_side_assign_a_review_in_the_same_managed_copy() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let desk = dir.0.join("Desk");
    fs::create_dir(&desk).unwrap();
    let (lever, mut peer, project, parent, path) =
        launch_copy_parent(&dir.0, vec![codex_instance("desk", "Desk", &desk)], &shelf, &root);
    let mut drawer = handshake(&lever.surface);
    let side = beside(
        &mut drawer,
        ask(&project, &resume(&mut peer, &parent), 1, "Check the book"),
    );
    let saved = finished(&mut peer, &side);
    for instance in ["fixture", "desk"] {
        let models = call(&mut peer, json!({"op":"models","instance":instance,"cwd":path}));
        assert_eq!(models["reply"], "models");
    }
    let review = |instance| delegates::delegate_req(&side, 1, instance, instance, "Check the dates");
    let attached = call(&mut peer, review("fixture"));
    assert_eq!(attached["code"], "refused", "{attached}");
    let promoted = call(&mut peer, json!({"op":"promote-side","thread":side,"parent":parent}));
    assert_eq!(promoted["reply"], "ok", "{promoted}");
    set_limits(&mut peer, &json!([]), &json!([{"folder":root,"allowed":["fixture"]}]));
    let denied = call(&mut peer, review("desk"));
    assert_eq!(denied["code"], "refused", "{denied}");
    let accepted = call(&mut peer, review("fixture"));
    assert_eq!(accepted["reply"], "delegated", "{accepted}");
    let child = accepted["tasks"][0]["child"].as_str().unwrap();
    assert_eq!(finished(&mut peer, child)["cwd"], json!(path));
    assert_eq!(turn_done(&mut peer, &side, 2)["state"], "done");
    assert_eq!(turn_count(&mut peer, &parent), 1);
    assert_eq!(copies(&mut peer, &project).len(), 1);
    assert_eq!(resume(&mut peer, &parent)["copy_id"], saved["copy_id"]);
}

#[test]
fn stop_and_make_independent_in_a_managed_copy_keep_one_folder_and_separate_turns() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let (mut lever, mut peer, project, parent, path) = launch_copy_parent(&dir.0, Vec::new(), &shelf, &root);
    let mut drawer = handshake(&lever.surface);
    let saved = resume(&mut peer, &parent);
    let review = json!({"op":"review-copies","type":"copy","project":project,"id":saved["copy_id"]});
    let first_review = call(&mut peer, review.clone());
    assert!(first_review["confirmation"].is_string(), "{first_review}");
    let remove = |review: &Value| json!({"op":"remove-copies","confirmation":review["confirmation"]});
    let attached = beside(&mut drawer, ask(&project, &saved, 1, "wait"));
    wait_for_text(&mut drawer, &attached);
    assert_eq!(call(&mut peer, remove(&first_review))["reply"], "error");
    assert_eq!(call(&mut peer, review.clone())["reply"], "error");
    assert!(path.is_dir());
    assert_eq!(follow(&mut peer, &parent, "wait")["turn"], 2);
    wait_for_text(&mut peer, &parent);
    stop(&mut drawer, &attached);
    assert_eq!(resume(&mut peer, &parent)["turns"][1]["state"], "working");
    assert_eq!(follow(&mut drawer, &attached, "wait")["turn"], 2);
    wait_for_text(&mut drawer, &attached);
    let own = beside(&mut drawer, ask(&project, &saved, 2, "wait"));
    wait_for_text(&mut drawer, &own);
    let promotion = call(&mut peer, json!({"op":"promote-side","thread":own,"parent":parent}));
    assert_eq!(promotion["reply"], "ok", "{promotion}");
    stop(&mut peer, &parent);
    assert_eq!(turn_done(&mut drawer, &attached, 2)["state"], "stopped");
    let independent = resume(&mut drawer, &own);
    assert_eq!(independent["turns"][0]["state"], "working");
    assert_eq!(independent["mode"], saved["mode"]);
    assert_eq!(independent["side"]["independent"], true);
    assert_eq!(call(&mut peer, review.clone())["reply"], "error");
    stop(&mut peer, &own);
    for thread in [&attached, &parent] {
        assert_eq!(
            call(&mut drawer, json!({"op":"delete","thread":thread}))["reply"],
            "deleted"
        );
    }
    lever.kill_and_wait();
    let restarted = start(&dir.0);
    let mut peer = handshake(&restarted.person);
    let after = resume(&mut peer, &own);
    assert_eq!(after["copy_id"], saved["copy_id"]);
    assert_eq!(after["cwd"], json!(path));
    assert_eq!(after["side"]["independent"], true);
    let claim = request(json!({"project":project,"workspace":{"type":"existing_copy","id":saved["copy_id"]}}));
    assert_eq!(call(&mut peer, claim)["reply"], "error");
    git(&path, &["switch", "-c", "other"]);
    let failed = follow(&mut peer, &own, "Do not send");
    assert_eq!(failed["code"], "project-error", "{failed}");
    git(&path, &["switch", "edition"]);
    let sent = follow(&mut peer, &own, "Check the book");
    assert_eq!(sent["turn"], 2, "{sent}");
    assert_eq!(turn_done(&mut peer, &own, 2)["state"], "done");
    let confirm = call(&mut peer, review);
    assert!(confirm["confirmation"].is_string(), "{confirm}");
    let removed = call(&mut peer, remove(&confirm));
    assert_eq!(removed["reply"], "copies-removed", "{removed}");
    assert!(!path.exists());
    fs::create_dir(&path).unwrap();
    let history = resume(&mut peer, &own);
    assert_eq!(history["copy_removed"], true, "{history}");
    assert_eq!(history["turns"][1]["state"], "done");
    let unavailable = follow(&mut peer, &own, "Do not adopt the replacement");
    assert_eq!(
        unavailable["message"],
        crowbar_protocol::lever::COPY_REMOVED,
        "{unavailable}"
    );
    assert_eq!(turn_count(&mut peer, &own), 2);
    assert_eq!(git(&root, &["status", "--porcelain"]), "");
}
