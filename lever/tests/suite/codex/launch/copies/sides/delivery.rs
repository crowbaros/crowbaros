use super::*;

fn direct_copy_at(
    dir: &Path,
    spelling: impl FnOnce(&Path) -> PathBuf,
) -> (RunningLever, UnixStream, String, Value, PathBuf) {
    let root = dir.join("Book");
    repo(&root);
    fs::write(dir.join("full"), "").unwrap();
    let lever = start(dir);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let copy = prepared(&mut peer, &project);
    let cwd = spelling(copy_path(&copy));
    let parent = send_in_mode(&mut peer, &cwd, "unrestricted", "Inspect the book");
    assert_eq!(resume(&mut peer, &parent)["cwd"], json!(cwd));
    assert_eq!(copies(&mut peer, &project)[0]["used_by"]["thread"], parent);
    let review = json!({"op":"review-copies","type":"copy","project":project,"id":copy["id"]});
    (lever, peer, parent, review, cwd)
}

#[test]
fn a_trailing_slash_in_the_copy_folder_keeps_both_side_prompts_in_that_folder() {
    let dir = TempDir::new();
    let (lever, mut peer, parent, _, cwd) = direct_copy_at(&dir.0, |root| root.join(""));
    assert!(cwd.to_str().unwrap().ends_with('/'));
    let mut drawer = handshake(&lever.surface);
    let side = beside(&mut drawer, direct_question(&mut peer, &parent));
    assert_eq!(finished(&mut peer, &side)["cwd"], json!(cwd));
    assert_eq!(follow(&mut peer, &side, "Check the dates")["turn"], 2);
    assert_eq!(turn_done(&mut peer, &side, 2)["state"], "done");
}

#[test]
fn a_trailing_slash_or_dot_cannot_hide_working_threads_from_copy_cleanup() {
    for trailing in [true, false] {
        let dir = TempDir::new();
        let (lever, mut peer, parent, review, cwd) = direct_copy_at(&dir.0, |root| {
            if trailing {
                root.join("")
            } else {
                root.parent().unwrap().join(".").join(root.file_name().unwrap())
            }
        });
        let mut drawer = handshake(&lever.surface);
        let before = call(&mut peer, review.clone());
        assert!(before["confirmation"].is_string(), "{before}");
        assert_eq!(follow(&mut peer, &parent, "wait")["turn"], 2);
        wait_for_text(&mut peer, &parent);
        let mut question = direct_question(&mut peer, &parent);
        question["text"] = json!("wait");
        let side = beside(&mut drawer, question);
        let during = call(&mut peer, review.clone());
        let removal = call(
            &mut peer,
            json!({"op":"remove-copies","confirmation":before["confirmation"]}),
        );
        assert_eq!(during["reply"], "error", "{during}, {removal}");
        assert_eq!(removal["reply"], "error", "{removal}");
        assert!(cwd.is_dir());
        wait_for_text(&mut drawer, &side);
        let promoted = call(&mut peer, json!({"op":"promote-side","thread":side,"parent":parent}));
        assert_eq!(promoted["reply"], "ok", "{promoted}");
        stop(&mut peer, &parent);
        assert_eq!(call(&mut peer, review.clone())["reply"], "error");
        stop(&mut peer, &side);
        assert!(call(&mut peer, review)["confirmation"].is_string());
    }
}

#[test]
fn direct_person_messages_in_a_copy_keep_working_when_delegation_is_limited() {
    let dir = TempDir::new();
    let (lever, _, cwd, copy) = direct_parent(&dir.0);
    let mut peer = handshake(&lever.person);
    let mut drawer = handshake(&lever.surface);
    set_limits(
        &mut peer,
        &json!([]),
        &json!([{"folder":copy["source"]["path"],"allowed":["desk"]}]),
    );
    let direct = send_in_mode(&mut peer, &cwd, "unrestricted", "Start here");
    let follow_up = follow(&mut peer, &direct, "Continue here");
    assert_eq!(follow_up["turn"], 2, "{follow_up}");
    assert_eq!(turn_done(&mut peer, &direct, 2)["state"], "done");
    let denied = call(&mut drawer, direct_question(&mut peer, &direct));
    assert_eq!(denied["code"], "refused", "{denied}");
    let fork = call(&mut peer, json!({"op":"fork-thread","thread":direct,"key":"edition"}));
    assert_eq!(fork["reply"], "forked", "{fork}");
    let refused = follow(&mut peer, fork["thread"].as_str().unwrap(), "Withhold this");
    assert_eq!(refused["code"], "refused", "{refused}");
}

#[test]
fn direct_person_messages_in_a_copy_follow_the_same_rule_in_and_out_of_the_queue() {
    let dir = TempDir::new();
    let (lever, parent, _, copy) = direct_parent(&dir.0);
    let mut peer = handshake(&lever.person);
    fs::write(dir.0.join("record-parent"), "").unwrap();
    assert_eq!(follow(&mut peer, &parent, "until released")["turn"], 2);
    wait_until("the direct prompt", || !prompts(&dir.0).is_empty());
    assert_eq!(follow(&mut peer, &parent, "Queued")["reply"], "queued");
    set_limits(
        &mut peer,
        &json!([]),
        &json!([{"folder":copy["source"]["path"],"allowed":["desk"]}]),
    );
    fs::write(dir.0.join(format!("release-{parent}")), "").unwrap();
    assert_eq!(turn_done(&mut peer, &parent, 2)["state"], "done");
    assert_eq!(turn_done(&mut peer, &parent, 3)["state"], "done");
    let next = follow(&mut peer, &parent, "After the queue");
    assert_eq!(next["turn"], 4, "{next}");
    assert_eq!(turn_done(&mut peer, &parent, 4)["state"], "done");
    assert_eq!(prompts(&dir.0)[1..], [["Queued"], ["After the queue"]]);
}

#[test]
fn a_promoted_side_hears_task_notices_only_while_its_copy_and_limits_match() {
    let mut heard = Vec::new();
    for change in ["none", "limits", "branch"] {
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
        finished(&mut peer, &side);
        let promoted = call(&mut peer, json!({"op":"promote-side","thread":side,"parent":parent}));
        assert_eq!(promoted["reply"], "ok", "{promoted}");
        let models = call(&mut peer, json!({"op":"models","instance":"fixture","cwd":path}));
        assert_eq!(models["reply"], "models");
        let review = call(
            &mut peer,
            delegates::delegate_req(&side, 1, "review", "fixture", "part 1"),
        );
        assert_eq!(review["reply"], "delegated", "{review}");
        let child = review["tasks"][0]["child"].as_str().unwrap();
        wait_until("the review to start", || dir.0.join("ready-1").exists());
        assert_eq!(follow(&mut peer, &side, "wait")["turn"], 2);
        wait_for_text(&mut peer, &side);
        let denied = json!([{"folder":root,"allowed":["desk"]}]);
        match change {
            "limits" => set_limits(&mut peer, &json!([]), &denied),
            "branch" => {
                git(&path, &["switch", "-c", "other"]);
            }
            _ => {}
        }
        fs::write(dir.0.join("release-1"), "").unwrap();
        finished(&mut peer, child);
        let notices = dir.0.join("notices");
        if change == "none" {
            wait_until("the task notice", || notices.exists());
        } else {
            let blocked = follow(&mut peer, &side, "Withhold this");
            assert_eq!(blocked["reply"], "error", "{blocked}");
        }
        let db = rusqlite::Connection::open(lever.database()).unwrap();
        let recorded: bool = db
            .query_row("SELECT heard_turn IS 2 FROM task_groups", [], |row| row.get(0))
            .unwrap();
        heard.push((change, recorded, notices.exists()));
        match change {
            "limits" => set_limits(&mut peer, &denied, &json!([])),
            "branch" => {
                git(&path, &["switch", "edition"]);
            }
            _ => {}
        }
        steer(&mut peer, &side, "Finish");
        let report = turn_done(&mut peer, &side, 3);
        assert_eq!(report["state"], "done", "{report}");
        assert!(report["message"].as_str().unwrap().contains("Finding 1"), "{report}");
    }
    assert_eq!(
        heard,
        [("none", true, true), ("limits", false, false), ("branch", false, false)]
    );
}
