mod access;
mod delivery;
mod moves;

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
fn a_fork_of_an_independent_side_in_a_managed_copy_starts_in_the_original_project() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let (lever, mut peer, project, parent, path) = launch_copy_parent(&dir.0, Vec::new(), &shelf, &root);
    let mut drawer = handshake(&lever.surface);
    let side = beside(
        &mut drawer,
        ask(&project, &resume(&mut peer, &parent), 1, "Check the book"),
    );
    finished(&mut peer, &side);
    let promote = call(&mut peer, json!({"op":"promote-side","thread":side,"parent":parent}));
    assert_eq!(promote["reply"], "ok", "{promote}");
    for key in ["before", "after"] {
        if key == "after" {
            let removed = call(&mut peer, json!({"op":"delete","thread":parent}));
            assert_eq!(removed["reply"], "deleted", "{removed}");
        }
        let fork = call(&mut peer, json!({"op":"fork-thread","thread":side,"key":key}));
        assert_eq!(fork["reply"], "forked", "{fork}");
        let thread = fork["thread"].as_str().unwrap();
        let saved = resume(&mut peer, thread);
        assert_eq!(saved["cwd"], json!(root));
        assert!(saved.get("copy_id").is_none());
        if key == "before" {
            let other = prepared(&mut peer, &project);
            for (original, expected) in [(false, copy_path(&other)), (true, root.as_path())] {
                let changed = call(
                    &mut peer,
                    json!({"op":"choose-fork-copy","thread":thread,
                    "project":project,"copy":other["id"],"original":original}),
                );
                assert_eq!(changed["cwd"], json!(expected), "{changed}");
            }
        }
        let sent = follow(&mut peer, thread, "Continue");
        assert_eq!(sent["reply"], "sent", "{sent}");
        assert_eq!(turn_done(&mut peer, thread, 2)["state"], "done");
        assert_eq!(resume(&mut peer, &side)["cwd"], json!(path));
    }
}

fn direct_parent(dir: &Path) -> (RunningLever, String, PathBuf, Value) {
    let root = dir.join("Book");
    fs::create_dir_all(root.join("Notes")).unwrap();
    fs::write(root.join("Notes/chapter"), "draft").unwrap();
    fs::write(dir.join("full"), "").unwrap();
    let desk = dir.join("Desk");
    fs::create_dir(&desk).unwrap();
    let lever = start_with_instances(dir, vec![codex_instance("desk", "Desk", &desk)]);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let copy = prepared(&mut peer, &project);
    let cwd = copy_path(&copy).join("Notes");
    let parent = send_in_mode(&mut peer, &cwd, "unrestricted", "Inspect direct copy");
    (lever, parent, cwd, copy)
}

fn direct_question(peer: &mut UnixStream, parent: &str) -> Value {
    let mut question = ask("", &resume(peer, parent), 1, "Check this chapter");
    question["source"]["project"] = Value::Null;
    question
}

#[test]
fn a_fork_of_side_in_a_direct_managed_copy_keeps_folder_limits_and_uses_a_handoff() {
    let dir = TempDir::new();
    fs::write(dir.0.join("with-forks"), "").unwrap();
    fs::write(dir.0.join("workspace"), "example").unwrap();
    let (lever, parent, cwd, copy) = direct_parent(&dir.0);
    let mut drawer = handshake(&lever.surface);
    let mut peer = handshake(&lever.person);
    let side = beside(&mut drawer, direct_question(&mut peer, &parent));
    finished(&mut peer, &side);
    let promote = call(&mut peer, json!({"op":"promote-side","thread":side,"parent":parent}));
    assert_eq!(promote["reply"], "ok", "{promote}");
    let fork = call(&mut peer, json!({"op":"fork-thread","thread":side,"key":"edition"}));
    assert_eq!(fork["reply"], "forked", "{fork}");
    let thread = fork["thread"].as_str().unwrap();
    let denied = json!([{"folder":copy["source"]["path"],"allowed":["desk"]}]);
    set_limits(&mut peer, &json!([]), &denied);
    let refusal = follow(&mut peer, thread, "Withhold this");
    assert_eq!(refusal["code"], "refused", "{refusal}");
    assert_eq!(turn_count(&mut peer, thread), 1);
    set_limits(&mut peer, &denied, &json!([]));
    let sent = follow(&mut peer, thread, "Continue");
    assert_eq!(sent["turn"], 2, "{sent}");
    assert_eq!(turn_done(&mut peer, thread, 2)["state"], "done");
    let current = resume(&mut peer, thread);
    assert_eq!(current["cwd"], json!(cwd));
    assert_ne!(current["fork"]["native"], true);
    let old = dir.0.join("old-notes");
    fs::rename(&cwd, &old).unwrap();
    fs::create_dir(&cwd).unwrap();
    assert_eq!(follow(&mut peer, thread, "Withhold this too")["code"], "project-error");
}

#[test]
fn a_missing_managed_copy_reports_the_missing_folder_to_side() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let root = shelf.join("Book");
    let (lever, mut peer, project, parent, path) = launch_copy_parent(&dir.0, Vec::new(), &shelf, &root);
    let mut drawer = handshake(&lever.surface);
    let side = beside(&mut drawer, ask(&project, &resume(&mut peer, &parent), 1, "Read this"));
    finished(&mut peer, &side);
    fs::rename(&path, dir.0.join("missing")).unwrap();
    let failed = follow(&mut peer, &side, "Check again");
    assert_eq!(failed["code"], "project-error", "{failed}");
    assert_eq!(
        failed["message"],
        "The project folder is missing. Restore it or choose Recover folder."
    );
    assert_eq!(turn_count(&mut peer, &side), 1);
}

#[test]
fn the_drawer_can_identify_a_direct_managed_copy_subfolder_before_opening_side() {
    let dir = TempDir::new();
    let (lever, parent, cwd, copy) = direct_parent(&dir.0);
    let mut drawer = handshake(&lever.surface);
    let row = list(&mut drawer).into_iter().find(|t| t["thread"] == parent).unwrap();
    assert_eq!(row["cwd"], json!(cwd));
    assert_eq!(row["copy_id"], copy["id"]);
    assert_eq!(row["copy_path"], copy["working"]["path"]);
    assert_eq!(row["copy_source"], copy["source"]["path"]);
    assert!(row["project"].is_null());
}

#[test]
fn a_direct_managed_copy_subfolder_must_still_match_after_restart_before_side_opens() {
    let dir = TempDir::new();
    let (mut lever, parent, cwd, _) = direct_parent(&dir.0);
    lever.kill_and_wait();
    let restarted = start(&dir.0);
    let mut drawer = handshake(&restarted.surface);
    let question = direct_question(&mut drawer, &parent);
    let old = dir.0.join("old-notes");
    fs::rename(&cwd, &old).unwrap();
    fs::create_dir(&cwd).unwrap();
    let refused = call(&mut drawer, question.clone());
    assert_eq!(refused["code"], "project-error", "{refused}");
    assert_eq!(list(&mut drawer).len(), 1);
    fs::remove_dir(&cwd).unwrap();
    fs::rename(old, &cwd).unwrap();
    let side = beside(&mut drawer, question);
    assert_eq!(finished(&mut drawer, &side)["cwd"], json!(cwd));
}

fn review_models(peer: &mut UnixStream, instance: &str, cwd: &Path) {
    wait_until("the review harness to be ready", || {
        call(peer, json!({"op":"instances"}))["instances"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == instance && item["state"] == "signed-in")
    });
    let models = call(peer, json!({"op":"models","instance":instance,"cwd":cwd}));
    assert_eq!(models["reply"], "models", "{models}");
}

fn first_copy_review(peer: &mut UnixStream, thread: &str, request: &Value) -> Value {
    wait_until("the copy thread's title to settle", || {
        list(peer)
            .iter()
            .any(|row| row["thread"] == thread && row["titling"] != true)
    });
    let review = call(peer, request.clone());
    assert!(review["confirmation"].is_string(), "{review}");
    review
}

fn protects_working_copy(peer: &mut UnixStream, thread: &str, review: Value, cwd: &Path) {
    let before = first_copy_review(peer, thread, &review);
    let sent = follow(peer, thread, "wait");
    assert_eq!(sent["turn"], 2, "{sent}");
    wait_for_text(peer, thread);
    let during = call(peer, review.clone());
    let removal = call(
        peer,
        json!({"op":"remove-copies","confirmation":before["confirmation"]}),
    );
    assert_eq!(during["reply"], "error", "{during}, {removal}");
    assert_eq!(removal["reply"], "error", "{removal}");
    assert!(cwd.is_dir());
    stop(peer, thread);
    assert!(call(peer, review)["confirmation"].is_string());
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
        review_models(&mut peer, instance, &path);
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
    let first_review = first_copy_review(&mut peer, &parent, &review);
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
    let discard = call(&mut peer, remove(&confirm));
    assert_eq!(discard["discard"], true, "{discard}");
    assert_ne!(discard["confirmation"], confirm["confirmation"]);
    git(&path, &["show-ref", "--verify", "refs/heads/other"]);
    let removed = call(&mut peer, remove(&discard));
    assert_eq!(removed["reply"], "copies-removed", "{removed}");
    assert!(!path.exists());
    fs::create_dir(&path).unwrap();
    let history = resume(&mut peer, &own);
    assert_eq!(history["copy_removed"], true, "{history}");
    assert_eq!(history["turns"][1]["state"], "done");
    let fork = call(&mut peer, json!({"op":"fork-thread","thread":own,"key":"unavailable"}));
    assert_eq!(fork["message"], crowbar_protocol::lever::COPY_REMOVED, "{fork}");
    let unavailable = follow(&mut peer, &own, "Do not adopt the replacement");
    assert_eq!(
        unavailable["message"],
        crowbar_protocol::lever::COPY_REMOVED,
        "{unavailable}"
    );
    assert_eq!(turn_count(&mut peer, &own), 2);
    assert_eq!(git(&root, &["status", "--porcelain"]), "");
}
