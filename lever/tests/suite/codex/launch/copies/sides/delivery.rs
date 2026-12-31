use super::*;
use crowbar_protocol::lever::GoalHold;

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
        wait_until("the copy user's title to settle", || {
            list(&mut peer)
                .iter()
                .any(|row| row["thread"] == parent && row["titling"] != true)
        });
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

fn pending_review(dir: &Path, in_side: bool) -> (RunningLever, UnixStream, String, String, PathBuf) {
    let shelf = dir.join("Shelf");
    let root = shelf.join("Book");
    let desk = dir.join("Desk");
    fs::create_dir(&desk).unwrap();
    let (lever, mut peer, project, parent, path) =
        launch_copy_parent(dir, vec![codex_instance("desk", "Desk", &desk)], &shelf, &root);
    let recipient = if in_side {
        let mut drawer = handshake(&lever.surface);
        let side = beside(
            &mut drawer,
            ask(&project, &resume(&mut peer, &parent), 1, "Check the book"),
        );
        finished(&mut peer, &side);
        let promoted = call(&mut peer, json!({"op":"promote-side","thread":side,"parent":parent}));
        assert_eq!(promoted["reply"], "ok", "{promoted}");
        side
    } else {
        parent
    };
    review_models(&mut peer, "fixture", &path);
    let review = call(
        &mut peer,
        delegates::delegate_req(&recipient, 1, "review", "fixture", "part 1"),
    );
    assert_eq!(review["reply"], "delegated", "{review}");
    let child = review["tasks"][0]["child"].as_str().unwrap().to_owned();
    wait_until("the review to start", || dir.join("ready-1").exists());
    (lever, peer, recipient, child, path)
}

#[test]
fn a_promoted_side_hears_task_notices_only_while_its_copy_and_limits_match() {
    let mut heard = Vec::new();
    for change in ["none", "limits", "branch"] {
        let dir = TempDir::new();
        let (lever, mut peer, side, child, path) = pending_review(&dir.0, true);
        let root = dir.0.join("Shelf/Book");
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
        finished(&mut peer, &child);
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

fn withheld_report(in_side: bool, working: bool) {
    let dir = TempDir::new();
    let (lever, mut peer, recipient, child, _) = pending_review(&dir.0, in_side);
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    let task: String = db.query_row("SELECT id FROM tasks", [], |r| r.get(0)).unwrap();
    if working {
        fs::write(dir.0.join("record-parent"), "").unwrap();
        assert_eq!(follow(&mut peer, &recipient, "until released")["turn"], 2);
        wait_until("the working prompt", || !prompts(&dir.0).is_empty());
    }
    let denied = json!([{"folder":dir.0.join("Shelf/Book"),"allowed":["desk"]}]);
    set_limits(&mut peer, &json!([]), &denied);
    fs::write(dir.0.join("release-1"), "").unwrap();
    finished(&mut peer, &child);
    if working {
        fs::write(dir.0.join(format!("release-{recipient}")), "").unwrap();
        assert_eq!(turn_done(&mut peer, &recipient, 2)["state"], "done");
    }
    let status = || {
        db.query_row(
            "SELECT g.delivery,t.return_turn,t.notice_turn FROM task_groups g JOIN tasks t ON t.group_id=g.id",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                ))
            },
        )
        .unwrap()
    };
    wait_until("the decision about the report", || {
        matches!(status().0.as_str(), "held" | "delivered")
    });
    assert_eq!(status(), ("held".into(), None, None));
    assert!(!dir.0.join("notices").exists());
    let turns = if working { 2 } else { 1 };
    assert_eq!(turn_count(&mut peer, &recipient), turns);
    set_limits(&mut peer, &denied, &json!([]));
    assert_eq!(follow(&mut peer, &recipient, "wait")["turn"], turns + 1);
    wait_for_text(&mut peer, &recipient);
    wait_until("the notice on the next allowed turn", || {
        status().2 == Some((turns + 1) as i64)
    });
    let notices = fs::read_to_string(dir.0.join("notices")).unwrap();
    assert!(notices.contains(&task), "{notices}");
    stop(&mut peer, &recipient);
}

#[test]
fn an_idle_promoted_side_hears_about_a_withheld_review_once_allowed() {
    withheld_report(true, false);
}

#[test]
fn ending_a_promoted_side_turn_while_denied_preserves_the_withheld_review() {
    withheld_report(true, true);
}

#[test]
fn a_copy_owner_hears_about_a_withheld_review_once_allowed() {
    withheld_report(false, false);
}

enum Restore {
    Access,
    Terminal,
    BranchThenAccess,
    AccessThenBranch,
    DenyAgain,
    SwitchAgain,
}

fn wait_for_report_choice(peer: &mut UnixStream, goals: &Value) {
    wait_until("the original folder to allow this harness again", || {
        let page = call(peer, goals.clone());
        page["goals"][0]["continuations"][0]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("Review the saved result"))
    });
    let restored = call(peer, json!({"op":"tasks","thread":goals["thread"]}));
    assert!(restored["tasks"][0]["recovery"]["return_hold"].is_null(), "{restored}");
}

fn goal_report_with_limits(restore: Restore) {
    let dir = TempDir::new();
    let root = dir.0.join("Book");
    let desk = dir.0.join("Desk");
    if matches!(
        restore,
        Restore::AccessThenBranch | Restore::BranchThenAccess | Restore::SwitchAgain
    ) {
        repo(&root);
    } else {
        fs::create_dir(&root).unwrap();
    }
    fs::create_dir(&desk).unwrap();
    fs::write(dir.0.join("full"), "").unwrap();
    let lever = start_with_instances(&dir.0, vec![codex_instance("desk", "Desk", &desk)]);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &root);
    let copy = prepared(&mut peer, &project);
    let path = copy_path(&copy);
    review_models(&mut peer, "fixture", path);
    let sent = call(
        &mut peer,
        json!({
            "op":"send","conversation":project,"project":project,"draft_key":"book","cwd":path,
            "workspace":{"type":"existing_copy","id":copy["id"]},
            "instance":"fixture","model":"fixture","mode":"unrestricted","text":"Plan the book"
        }),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let parent = sent["thread"].as_str().unwrap();
    assert_eq!(text_of(&turn_events(&mut peer, parent, 1)), "answered");
    let saved = call(
        &mut peer,
        json!({
            "op":"change-goal","version":1,"project":project,"thread":parent,"key":format!("{:032x}",1),
            "change":{"kind":"add","turn":1,"text":"Check the book","stop_when":"Ask before printing"}
        }),
    );
    assert_eq!(saved["reply"], "goal-changed", "{saved}");
    fs::write(
        dir.0.join("tool-calls"),
        json!([bridge_assignment("review", "part 1")]).to_string(),
    )
    .unwrap();
    let linked = call(
        &mut peer,
        json!({
            "op":"send","conversation":project,"thread":parent,"draft_key":"review","expected_mode":"unrestricted",
            "workspace":{"type":"existing_copy","id":copy["id"],"path":path},"text":"Use the review tools",
            "goal":{"goal":saved["goal"]["goal"],"expected_revision":1}
        }),
    );
    assert_eq!(linked["turn"], 2, "{linked}");
    let receipt = tool_results(&mut peer, parent, 2);
    let task = &receipt["replies"][0]["tasks"][0];
    assert!(task["child"].is_string(), "{receipt}");
    wait_until("the review to start", || dir.0.join("ready-1").exists());
    let denied = json!([{"folder":root,"allowed":["desk"]}]);
    set_limits(&mut peer, &json!([]), &denied);
    if matches!(restore, Restore::BranchThenAccess) {
        git(path, &["switch", "-c", "other"]);
    }
    fs::write(dir.0.join("release-1"), "").unwrap();
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    wait_until("the report to be held", || {
        db.query_row("SELECT delivery='held' FROM task_groups", [], |row| {
            row.get::<_, bool>(0)
        })
        .unwrap()
    });
    if matches!(restore, Restore::Terminal) {
        let tasks = call(&mut peer, json!({"op":"tasks","thread":parent}));
        let held = &tasks["tasks"][0];
        assert_eq!(held["recovery"]["return_hold"], "access", "{held}");
        let terminal = crate::codex::promotion::terminal(&dir.0, &lever);
        let args = ["recover", parent, "--return", held["group"].as_str().unwrap()];
        let (ok, blocked) = terminal(&args, "");
        assert!(!ok, "{blocked}");
        assert_eq!(turn_count(&mut peer, parent), 2);
        set_limits(&mut peer, &denied, &json!([]));
        let (ok, reply) = terminal(&args, "");
        assert!(ok && reply.contains("Report requested"), "{reply}");
        let report = turn_done(&mut peer, parent, 3);
        assert_eq!(report["state"], "done", "{report}");
        assert!(report["message"].as_str().unwrap().contains("Finding 1"), "{report}");
        assert!(!terminal(&args, "").0);
        assert_eq!(turn_count(&mut peer, parent), 3);
        return;
    }
    let goals = json!({"op":"project-goals","version":1,"project":project,"thread":parent});
    if matches!(restore, Restore::BranchThenAccess) {
        let page = call(&mut peer, goals.clone());
        let held = &page["goals"][0]["continuations"][0];
        assert_eq!(held["reason"], GoalHold::Folder.reason(), "{held}");
        git(path, &["switch", copy["git"]["branch"].as_str().unwrap()]);
        wait_until("the restored branch to leave only the harness limit", || {
            let page = call(&mut peer, goals.clone());
            page["goals"][0]["continuations"][0]["reason"] == GoalHold::Access.reason()
        });
    }
    let page = call(&mut peer, goals.clone());
    let result = &page["goals"][0]["continuations"][0];
    assert_eq!(result["task"], task["task"], "{page}");
    assert_eq!(result["state"], "held", "{result}");
    let reason: Option<String> = db
        .query_row("SELECT held FROM goal_wakes", [], |row| row.get(0))
        .unwrap();
    let tasks = call(&mut peer, json!({"op":"tasks","thread":parent}));
    let held = &tasks["tasks"][0];
    assert_eq!(held["recovery"]["return_hold"], "access", "{held}");
    let release = json!({"op":"recover-tasks","thread":parent,"group":held["group"],
        "revision":held["recovery"]["revision"],"action":{"kind":"return-results"}});
    let blocked = call(&mut peer, release.clone());
    assert_eq!(blocked["code"], "refused", "{blocked}");
    assert_eq!(reason.as_deref(), Some("goal-access"), "{result}");
    assert_eq!(result["reason"], GoalHold::Access.reason());
    assert_eq!(turn_count(&mut peer, parent), 2);
    if matches!(restore, Restore::AccessThenBranch) {
        git(path, &["switch", "-c", "other"]);
    }
    set_limits(&mut peer, &denied, &json!([]));
    if matches!(restore, Restore::AccessThenBranch) {
        wait_until("Goals and Tasks to show the remaining branch change", || {
            let page = call(&mut peer, goals.clone());
            let tasks = call(&mut peer, json!({"op":"tasks","thread":parent}));
            page["goals"][0]["continuations"][0]["reason"] == GoalHold::Folder.reason()
                && tasks["tasks"][0]["recovery"]["return_hold"] == "folder"
        });
        assert_eq!(turn_count(&mut peer, parent), 2);
        git(path, &["switch", copy["git"]["branch"].as_str().unwrap()]);
    }
    wait_for_report_choice(&mut peer, &goals);
    if matches!(restore, Restore::DenyAgain | Restore::SwitchAgain) {
        let mut drawer = handshake(&lever.surface);
        resume(&mut drawer, parent);
        let hold = if matches!(restore, Restore::DenyAgain) {
            set_limits(&mut peer, &json!([]), &denied);
            GoalHold::Access
        } else {
            git(path, &["switch", "-c", "other"]);
            let watch = call(&mut peer, json!({"op":"projects","watch":true}));
            assert_eq!(watch["reply"], "projects", "{watch}");
            GoalHold::Folder
        };
        wait_until("Tasks to show the new obstacle before returning the report", || {
            if hold == GoalHold::Access {
                call(&mut peer, goals.clone());
            }
            let tasks = call(&mut peer, json!({"op":"tasks","thread":parent}));
            tasks["tasks"][0]["recovery"]["return_hold"] == json!(hold)
        });
        let change = read_until(&mut drawer, |event| {
            event["event"] == "task"
                && event["task"]["id"] == task["task"]
                && event["task"]["recovery"]["return_hold"] == json!(hold)
        });
        assert_eq!(change["task"]["recovery"]["state"], "held", "{change}");
        let page = call(&mut peer, goals.clone());
        assert_eq!(page["goals"][0]["continuations"][0]["reason"], hold.reason(), "{page}");
        let blocked = call(&mut peer, release.clone());
        assert_eq!(blocked["reply"], "error", "{blocked}");
        assert_eq!(turn_count(&mut peer, parent), 2);
        if hold == GoalHold::Access {
            set_limits(&mut peer, &denied, &json!([]));
        } else {
            git(path, &["switch", copy["git"]["branch"].as_str().unwrap()]);
        }
        wait_for_report_choice(&mut peer, &goals);
    }
    let reply = call(&mut peer, release);
    assert_eq!(reply["reply"], "ok", "{reply}");
    let report = turn_done(&mut peer, parent, 3);
    assert_eq!(report["state"], "done", "{report}");
    assert!(report["message"].as_str().unwrap().contains("Finding 1"), "{report}");
}

#[test]
fn a_goal_report_held_by_a_harness_limit_explains_the_access_change() {
    goal_report_with_limits(Restore::Access);
}

#[test]
fn a_restored_goal_report_tracks_renewed_limits_when_opening_goals() {
    goal_report_with_limits(Restore::DenyAgain);
}

#[test]
fn a_restored_goal_report_tracks_a_branch_change_while_watching_projects() {
    goal_report_with_limits(Restore::SwitchAgain);
}

#[test]
fn the_terminal_can_return_a_goal_report_after_access_returns_without_opening_goals() {
    goal_report_with_limits(Restore::Terminal);
}

#[test]
fn a_goal_report_held_by_a_branch_change_rechecks_access_when_the_branch_returns() {
    goal_report_with_limits(Restore::BranchThenAccess);
}

#[test]
fn a_goal_report_held_by_a_harness_limit_rechecks_the_branch_when_access_returns() {
    goal_report_with_limits(Restore::AccessThenBranch);
}

#[test]
fn a_direct_parent_hears_from_an_allowed_delegate_while_the_persons_harness_is_limited() {
    let dir = TempDir::new();
    let (lever, parent, cwd, copy) = direct_parent(&dir.0);
    let desk = dir.0.join("Desk");
    let mut peer = handshake(&lever.person);
    review_models(&mut peer, "desk", &cwd);
    set_limits(
        &mut peer,
        &json!([]),
        &json!([{"folder":copy["source"]["path"],"allowed":["desk"]}]),
    );
    let review = call(
        &mut peer,
        delegates::delegate_req(&parent, 1, "review", "desk", "part 1"),
    );
    assert_eq!(review["reply"], "delegated", "{review}");
    wait_until("the allowed review to start", || desk.join("ready-1").exists());
    assert_eq!(follow(&mut peer, &parent, "wait")["turn"], 2);
    wait_for_text(&mut peer, &parent);
    fs::write(desk.join("release-1"), "").unwrap();
    let child = review["tasks"][0]["child"].as_str().unwrap();
    assert_eq!(turn_done(&mut peer, child, 1)["state"], "done");
    wait_until("the direct parent's task notice", || {
        fs::read_to_string(dir.0.join("notices"))
            .is_ok_and(|text| text.contains(review["tasks"][0]["task"].as_str().unwrap()))
    });
    steer(&mut peer, &parent, "Finish");
    let report = turn_done(&mut peer, &parent, 3);
    assert_eq!(report["state"], "done", "{report}");
    assert!(report["message"].as_str().unwrap().contains("Finding 1"), "{report}");
}

#[test]
fn a_promoted_delegate_keeps_a_dot_spelled_copy_busy_after_its_parent_is_deleted() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent, review, cwd) = direct_copy_at(&dir.0, |root| {
        root.parent().unwrap().join(".").join(root.file_name().unwrap())
    });
    review_models(&mut peer, "fixture", &cwd);
    let assignment = call(
        &mut peer,
        delegates::delegate_req(&parent, 1, "review", "fixture", "Check the book"),
    );
    assert_eq!(assignment["reply"], "delegated", "{assignment}");
    let child = assignment["tasks"][0]["child"].as_str().unwrap();
    let task = &assignment["tasks"][0]["task"];
    assert_eq!(turn_done(&mut peer, child, 1)["state"], "done");
    assert_eq!(turn_done(&mut peer, &parent, 2)["state"], "done");
    assert_eq!(
        call(&mut peer, json!({"op":"promote","thread":child,"task":task}))["reply"],
        "ok"
    );
    assert_eq!(
        call(&mut peer, json!({"op":"delete","thread":parent}))["reply"],
        "deleted"
    );
    protects_working_copy(&mut peer, child, review, &cwd);
}
