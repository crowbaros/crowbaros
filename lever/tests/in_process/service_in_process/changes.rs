use super::*;
use crowbar_protocol::lever::TRUNCATED_DIFF;
use rusqlite::Connection;
use serde_json::Value;
use std::fs;
use std::time::Instant;

struct ProjectTurn {
    svc: Service,
    handle: FakeHarnessHandle,
    log: Log,
    thread: String,
    state: TempDir,
    root: TempDir,
}

impl ProjectTurn {
    fn start() -> Self {
        let root = TempDir::new();
        Self::start_in(TempDir::new(), root.0.clone(), root)
    }

    fn through_alias() -> Self {
        let state = TempDir::new();
        let root = TempDir::new();
        let alias = state.0.join("Current");
        std::os::unix::fs::symlink(&root.0, &alias).unwrap();
        Self::start_in(state, alias, root)
    }

    fn start_in(state: TempDir, cwd: std::path::PathBuf, root: TempDir) -> Self {
        Self::send_in(state, cwd, root, true)
    }

    fn send_in(state: TempDir, cwd: std::path::PathBuf, root: TempDir, choose: bool) -> Self {
        fs::write(root.0.join("chapter"), "first draft\n").unwrap();
        let mut caps = full_capabilities();
        caps.supports_steering = false;
        let (svc, handle, log, _) = build_service(&state, caps, None);
        let mut h = Self {
            svc,
            handle,
            log,
            thread: String::new(),
            state,
            root,
        };
        let opened = h.person(json!({"op":"open-project","path":h.root.0}));
        let mut request = json!({"op":"send","cwd":cwd,"text":"Revise"});
        if choose {
            request["project"] = opened["project"].clone();
        }
        let sent = h.person(request);
        assert_eq!(sent["reply"], "sent", "{sent}");
        h.thread = sent["thread"].as_str().unwrap().into();
        drive_init_and_session(&mut h.svc, &h.handle, &mut h.log, &h.thread, "book", "ask-first");
        h
    }

    fn person(&mut self, request: Value) -> Value {
        self.svc
            .handle_request(1, false, false, &request, &mut self.log)
            .reply
            .unwrap_or_else(|| project_reply(&mut self.svc, &mut self.log, 1))
    }

    fn wait_for_prompt(&mut self, expected: u64) {
        wait_for_project_prompt(&mut self.svc, &self.handle, &mut self.log, &self.thread, expected);
        self.handle.take_calls();
    }

    fn finish(&mut self, turn: u64, outcome: TurnOutcome) -> Value {
        self.handle.push_event(HarnessEvent::PromptFinished {
            thread_id: self.thread.clone(),
            turn,
            outcome,
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut effects = self.svc.on_harness_readable(&mut self.log);
        loop {
            for broadcast in effects.broadcasts {
                if broadcast.message["event"] == "turn-changes" {
                    assert_eq!(broadcast.thread_id, self.thread);
                    assert_eq!(broadcast.message["turn"], turn);
                    return broadcast.message["changes"].clone();
                }
            }
            assert!(
                !self
                    .handle
                    .take_calls()
                    .iter()
                    .any(|c| matches!(c, RecordedCall::SendPrompt { .. }))
            );
            assert!(Instant::now() < deadline, "missing changes for turn {turn}");
            std::thread::sleep(Duration::from_millis(1));
            effects = self.svc.on_wake(&mut self.log);
        }
    }

    fn files(&mut self, turn: u64) -> Value {
        self.person(json!({"op":"read-changes","thread":self.thread,"turn":turn}))
    }

    fn patch(&mut self, turn: u64, file: u32) -> Value {
        self.person(json!({"op":"read-changes","thread":self.thread,"turn":turn,"file":file}))
    }

    fn restart(mut self) -> Self {
        self.svc.shutdown(&mut self.log).unwrap();
        (self.svc, self.handle, self.log, _) = build_service(&self.state, full_capabilities(), None);
        self
    }
}

#[test]
fn a_project_opened_through_an_alias_keeps_its_comparison_after_restart() {
    let mut h = ProjectTurn::through_alias();
    h.wait_for_prompt(1);
    fs::write(h.root.0.join("chapter"), "revised draft\n").unwrap();
    assert_eq!(h.finish(1, TurnOutcome::Done), json!({"files":1,"incomplete":false}));
    fs::remove_file(h.state.0.join("Current")).unwrap();
    let mut h = h.restart();
    assert_eq!(h.files(1)["files"][0]["path"], "chapter");
    assert_eq!(h.patch(1, 0)["diff"], "@@ -1 +1 @@\n-first draft\n+revised draft\n");
    assert_eq!(h.handle.spawns(), 0);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn an_aliased_state_directory_inside_the_project_stays_out_of_saved_comparisons() {
    let root = TempDir::new();
    let data = root.0.join("service-data");
    fs::create_dir(&data).unwrap();
    fs::write(data.join("session"), "before").unwrap();
    let aliases = TempDir::new();
    let state = TempDir(aliases.0.join("current"));
    std::os::unix::fs::symlink(&data, &state.0).unwrap();
    let mut h = ProjectTurn::start_in(state, root.0.clone(), root);
    h.wait_for_prompt(1);
    fs::write(data.join("session"), "after").unwrap();
    fs::write(h.root.0.join("chapter"), "revision\n").unwrap();
    let summary = h.finish(1, TurnOutcome::Done);
    assert_eq!(
        h.files(1)["files"],
        json!([{"path":"chapter","kind":"modified","detail":"text"}])
    );
    assert_eq!(summary, json!({"files":1,"incomplete":false}));
    assert_eq!(h.patch(1, 0)["diff"], "@@ -1 +1 @@\n-first draft\n+revision\n");
    assert!(h.patch(1, 1).get("diff").is_none());
    let sent = h.person(json!({"op":"send","thread":h.thread,"text":"Read the next chapter"}));
    assert_eq!(sent["turn"], 2);
    h.wait_for_prompt(2);
    let moved = h.root.0.join("moved-data");
    fs::rename(&data, &moved).unwrap();
    fs::write(moved.join("session"), "relocated").unwrap();
    fs::write(h.root.0.join("next"), "another chapter").unwrap();
    let summary = h.finish(2, TurnOutcome::Done);
    fs::rename(&moved, &data).unwrap();
    assert_eq!(
        h.files(2)["files"],
        json!([{"path":"next","kind":"added","detail":"text"}])
    );
    assert_eq!(summary, json!({"files":1,"incomplete":false}));
    assert!(h.patch(2, 1).get("diff").is_none());
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn an_alias_retargeted_outside_the_project_cannot_supply_a_comparison() {
    let mut h = ProjectTurn::through_alias();
    h.wait_for_prompt(1);
    let other = TempDir::new();
    let alias = h.state.0.join("Current");
    fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&other.0, &alias).unwrap();
    fs::write(h.root.0.join("chapter"), "changed").unwrap();
    fs::write(alias.join("other"), "outside").unwrap();
    assert_eq!(h.finish(1, TurnOutcome::Done), json!({"files":0,"incomplete":true}));
    assert!(h.files(1).get("files").is_none());
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn the_summary_list_and_diff_survive_a_restart_without_reopening_the_project_or_starting_a_harness() {
    let mut h = ProjectTurn::start();
    h.wait_for_prompt(1);
    let chapter = h.root.0.join("chapter");
    fs::write(&chapter, "intermediate").unwrap();
    fs::write(&chapter, "final draft\n").unwrap();
    fs::write(h.root.0.join("map"), b"\0map").unwrap();
    let summary = h.finish(1, TurnOutcome::Done);
    assert_eq!(summary, json!({"files":2,"incomplete":false}));
    let list = h.files(1);
    assert_eq!(
        list["files"],
        json!([
            {"path":"chapter","kind":"modified","detail":"text"},
            {"path":"map","kind":"added","detail":"binary"},
        ])
    );
    assert!(list.get("diff").is_none());
    let patch = h.patch(1, 0);
    assert_eq!(patch["diff"], "@@ -1 +1 @@\n-first draft\n+final draft\n");
    assert!(patch.get("files").is_none());
    assert!(h.patch(1, 1).get("diff").is_none());
    assert!(h.patch(1, u32::MAX).get("diff").is_none());
    fs::write(&chapter, "next revision").unwrap();
    let mut h = h.restart();
    let resumed = h.person(json!({"op":"resume","thread":h.thread}));
    assert_eq!(resumed["turns"][0]["changes"], summary);
    assert!(!resumed.to_string().contains("chapter"));
    let older = h.person(json!({"op":"read-turns","thread":h.thread,"before":2}));
    assert_eq!(older["turns"][0]["changes"], summary);
    assert_eq!(h.files(1), list);
    assert_eq!(h.patch(1, 0), patch);
    assert_eq!(h.handle.spawns(), 0);
    assert!(h.handle.take_calls().is_empty());
    assert_eq!(fs::read(&chapter).unwrap(), b"next revision");
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_cut_diff_that_ends_in_an_encoded_picture_still_says_it_was_cut() {
    let mut h = ProjectTurn::start();
    h.wait_for_prompt(1);
    let picture = format!("iVBORw0KGgo{}\n", "A".repeat(70_000));
    fs::write(h.root.0.join("chapter"), picture).unwrap();
    assert_eq!(h.finish(1, TurnOutcome::Done), json!({"files":1,"incomplete":true}));
    assert_eq!(
        h.patch(1, 0)["diff"],
        format!("@@ -1 +1 @@\n-first draft\n+[PNG image omitted]{TRUNCATED_DIFF}")
    );
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_diff_keeps_every_line_after_an_encoded_picture() {
    let mut h = ProjectTurn::start();
    h.wait_for_prompt(1);
    let picture = format!("iVBORw0KGgo{}", "A".repeat(89));
    let wrapped = format!("/9j/{}\n{}\n{}==", "B".repeat(72), "C".repeat(76), "D".repeat(74));
    let chapter = format!("start\n{picture}\nfoo\n+end\n}}\n{wrapped}\nlast\n");
    fs::write(h.root.0.join("chapter"), chapter).unwrap();
    assert_eq!(h.finish(1, TurnOutcome::Done), json!({"files":1,"incomplete":true}));
    let jpeg = "+[JPEG image omitted]\n".repeat(3);
    assert_eq!(
        h.patch(1, 0)["diff"],
        format!("@@ -1 +1,9 @@\n-first draft\n+start\n+[PNG image omitted]\n+foo\n++end\n+}}\n{jpeg}+last\n")
    );
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_turn_with_no_recorded_changes_has_none_after_a_restart_and_the_next_one_is_compared() {
    let mut h = ProjectTurn::start();
    h.wait_for_prompt(1);
    h.finish(1, TurnOutcome::Done);
    h.svc.shutdown(&mut h.log).unwrap();
    let database = h.state.0.join("lever.db");
    let db = Connection::open(&database).unwrap();
    let key = "0123456789abcdef0123456789abcdef";
    db.execute("INSERT INTO draft_sends(key,thread_id) VALUES(?1,?2)", [key, &h.thread])
        .unwrap();
    db.execute_batch("DELETE FROM turn_diffs; DELETE FROM turn_changes;")
        .unwrap();
    drop(db);
    (h.svc, h.handle, h.log, _) = build_service(&h.state, full_capabilities(), None);
    let receipt = h.person(json!({"op":"resolve-draft","key":key}));
    assert_eq!(receipt["reply"], "draft-resolved");
    assert_eq!(receipt["thread"], h.thread);
    let resumed = h.person(json!({"op":"resume","thread":h.thread}));
    assert_eq!(resumed["turns"][0]["message"], "Revise");
    assert!(resumed["turns"][0].get("changes").is_none());
    let sent = h.person(json!({"op":"send","thread":h.thread,"text":"Continue"}));
    assert_eq!(sent["turn"], 2);
    drive_init_and_session(&mut h.svc, &h.handle, &mut h.log, &h.thread, "book", "ask-first");
    h.wait_for_prompt(2);
    fs::write(h.root.0.join("chapter"), "next draft\n").unwrap();
    assert_eq!(h.finish(2, TurnOutcome::Done), json!({"files":1,"incomplete":false}));
    assert!(
        h.patch(2, 0)["diff"]
            .as_str()
            .unwrap()
            .contains("-first draft\n+next draft")
    );
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_comparison_older_than_the_resume_page_stays_available_without_a_harness() {
    let mut h = ProjectTurn::start();
    h.wait_for_prompt(1);
    fs::write(h.root.0.join("chapter"), "saved line\n").unwrap();
    let summary = h.finish(1, TurnOutcome::Done);
    let patch = h.patch(1, 0);
    assert!(patch["diff"].as_str().unwrap().contains("+saved line"));
    Connection::open(h.state.0.join("lever.db"))
        .unwrap()
        .execute(
            "WITH RECURSIVE numbers(n) AS (SELECT 2 UNION ALL SELECT n+1 FROM numbers WHERE n < 65)
             INSERT INTO turns (thread_id,turn_number,message,answer,state,created_at,ended_at)
             SELECT ?1,n,'Question','Answer','done',1,2 FROM numbers",
            [&h.thread],
        )
        .unwrap();
    let mut h = h.restart();
    let recent = h.person(json!({"op":"resume","thread":h.thread}));
    assert_eq!(recent["more"], true);
    assert_eq!(recent["turns"][0]["turn"], 2);
    assert!(recent["turns"][0].get("changes").is_none());
    let earlier = h.person(json!({"op":"read-turns","thread":h.thread,"before":2}));
    assert_eq!(earlier["turns"][0]["changes"], summary);
    assert!(earlier["turns"][0].get("files").is_none());
    assert_eq!(h.files(1)["files"][0]["path"], "chapter");
    assert_eq!(h.patch(1, 0), patch);
    assert_eq!(h.handle.spawns(), 0);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_failed_turn_finishes_comparing_before_a_queued_turn_runs_and_stop_keeps_its_writes() {
    let mut h = ProjectTurn::start();
    h.wait_for_prompt(1);
    let queued = h.person(json!({"op":"send","thread":h.thread,"text":"Next"}));
    assert_eq!(queued["reply"], "queued");
    let chapter = h.root.0.join("chapter");
    fs::write(&chapter, "before failure\n").unwrap();
    let one = json!({"files":1,"incomplete":false});
    assert_eq!(h.finish(1, TurnOutcome::Failed("interrupted".into())), one);
    h.wait_for_prompt(2);
    fs::write(&chapter, "before stop\n").unwrap();
    let stopped = h.person(json!({"op":"stop","thread":h.thread,"turn":2}));
    assert_eq!(stopped["reply"], "ok");
    assert_eq!(h.finish(2, TurnOutcome::Stopped), one);
    assert_eq!(h.patch(1, 0)["diff"], "@@ -1 +1 @@\n-first draft\n+before failure\n");
    assert_eq!(h.patch(2, 0)["diff"], "@@ -1 +1 @@\n-before failure\n+before stop\n");
    let sent = h.person(json!({"op":"send","thread":h.thread,"text":"Read only"}));
    assert_eq!(sent["turn"], 3);
    h.wait_for_prompt(3);
    assert_eq!(h.finish(3, TurnOutcome::Done), json!({"files":0,"incomplete":false}));
    assert_eq!(h.files(3)["files"], json!([]));
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn moving_a_working_thread_to_another_project_drops_the_old_comparison_without_an_event() {
    let mut h = ProjectTurn::start();
    h.wait_for_prompt(1);
    fs::write(h.root.0.join("chapter"), "old project edit").unwrap();
    let other = TempDir::new();
    let (auth, token) = mcp_credentials(&h.handle, &h.thread);
    let request = json!({"op":"mcp-call","auth":auth,"session":token,"tool":"make_project",
        "arguments":{"place":other.0,"name":"New"}});
    let moved = h
        .svc
        .handle_request(2, false, true, &request, &mut h.log)
        .reply
        .unwrap_or_else(|| project_reply(&mut h.svc, &mut h.log, 2));
    assert_eq!(moved["ok"], true, "{moved}");
    h.handle.push_event(HarnessEvent::PromptFinished {
        thread_id: h.thread.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    let effects = h.svc.on_harness_readable(&mut h.log);
    assert!(effects.broadcasts.iter().any(|b| b.message["event"] == "done"));
    assert!(!effects.broadcasts.iter().any(|b| b.message["event"] == "turn-changes"));
    let resumed = h.person(json!({"op":"resume","thread":h.thread}));
    assert_eq!(resumed["turns"][0]["state"], "done");
    assert!(resumed["turns"][0].get("changes").is_none());
    assert!(h.files(1).get("files").is_none());
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn archive_and_a_change_of_project_hide_the_saved_files() {
    let mut h = ProjectTurn::start();
    h.wait_for_prompt(1);
    fs::write(h.root.0.join("chapter"), "second draft").unwrap();
    h.finish(1, TurnOutcome::Done);
    let patch = h.patch(1, 0);
    assert!(patch["diff"].is_string());
    assert_eq!(h.person(json!({"op":"archive","thread":h.thread}))["reply"], "archived");
    assert!(h.files(1).get("files").is_none());
    assert!(h.patch(1, 0).get("diff").is_none());
    h.person(json!({"op":"archive","thread":h.thread,"archived":false}));
    assert_eq!(h.patch(1, 0), patch);
    let other = TempDir::new();
    let moved = h.person(json!({"op":"make-project","thread":h.thread,"path":other.0.join("New")}));
    assert_eq!(moved["reply"], "project-made", "{moved}");
    assert!(h.files(1).get("files").is_none());
    assert!(h.patch(1, 0).get("diff").is_none());
    let resumed = h.person(json!({"op":"resume","thread":h.thread}));
    assert!(resumed["turns"][0].get("changes").is_none());
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn pending_deletion_hides_changes_and_deletion_removes_them() {
    let mut h = ProjectTurn::start();
    h.wait_for_prompt(1);
    fs::write(h.root.0.join("chapter"), "second draft").unwrap();
    h.finish(1, TurnOutcome::Done);
    assert!(h.patch(1, 0)["diff"].is_string());
    let delete = json!({"op":"delete","thread":h.thread});
    assert!(
        h.svc
            .handle_request(1, true, false, &delete, &mut h.log)
            .reply
            .is_none()
    );
    assert!(h.files(1).get("files").is_none());
    assert!(h.patch(1, 0).get("diff").is_none());
    let page = h.person(json!({"op":"read-turns","thread":h.thread,"before":2}));
    assert!(page["turns"][0].get("changes").is_none());
    h.handle.push_event(HarnessEvent::SessionDeleted {
        thread_id: h.thread.clone(),
        result: Ok(()),
    });
    let effects = h.svc.on_harness_readable(&mut h.log);
    assert!(effects.replies.iter().any(|r| r.message["reply"] == "deleted"));
    let db = Connection::open(h.state.0.join("lever.db")).unwrap();
    for table in ["turn_changes", "turn_diffs"] {
        let count: i64 = db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_clean_shutdown_immediately_after_done_keeps_the_last_comparison() {
    let mut h = ProjectTurn::start();
    h.wait_for_prompt(1);
    fs::write(h.root.0.join("chapter"), "final draft\n").unwrap();
    h.handle.push_event(HarnessEvent::PromptFinished {
        thread_id: h.thread.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    let effects = h.svc.on_harness_readable(&mut h.log);
    assert!(effects.broadcasts.iter().any(|b| b.message["event"] == "done"));
    let mut h = h.restart();
    assert_eq!(h.patch(1, 0)["diff"], "@@ -1 +1 @@\n-first draft\n+final draft\n");
    assert_eq!(h.handle.spawns(), 0);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn an_interrupted_capture_is_unavailable_after_restart() {
    let mut h = ProjectTurn::start();
    h.wait_for_prompt(1);
    let working = h.person(json!({"op":"resume","thread":h.thread}));
    assert!(working["turns"][0].get("changes").is_none());
    fs::write(h.root.0.join("chapter"), "unfinished").unwrap();
    let mut h = h.restart();
    let resumed = h.person(json!({"op":"resume","thread":h.thread}));
    assert_eq!(resumed["turns"][0]["changes"], json!({"files":0,"incomplete":true}));
    assert!(h.files(1).get("files").is_none());
    assert_eq!(h.handle.spawns(), 0);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_new_nested_project_invalidates_a_capture_and_stays_out_of_the_next_turn() {
    let mut h = ProjectTurn::start();
    h.wait_for_prompt(1);
    let other = h.root.0.join("Other");
    fs::create_dir(&other).unwrap();
    let saved = h.person(json!({"op":"open-project","path":other}));
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    fs::write(other.join("notes"), "separate project").unwrap();
    assert_eq!(h.finish(1, TurnOutcome::Done), json!({"files":0,"incomplete":true}));
    assert!(h.files(1).get("files").is_none());
    let sent = h.person(json!({"op":"send","thread":h.thread,"text":"Check the book"}));
    assert_eq!(sent["turn"], 2);
    h.wait_for_prompt(2);
    fs::write(other.join("notes"), "later change").unwrap();
    let renamed = h.root.0.join("Renamed");
    fs::rename(&other, &renamed).unwrap();
    fs::create_dir(&other).unwrap();
    fs::write(other.join("notes"), "replacement").unwrap();
    fs::write(h.root.0.join("Other-notes"), "part of the book").unwrap();
    let summary = h.finish(2, TurnOutcome::Done);
    assert_eq!(
        h.files(2)["files"],
        json!([{"path":"Other-notes","kind":"added","detail":"text"}])
    );
    assert_eq!(summary, json!({"files":1,"incomplete":false}));
    assert!(!h.patch(2, 0)["diff"].as_str().unwrap().contains("later change"));
    assert!(h.patch(2, 1).get("diff").is_none());
    let sent = h.person(json!({"op":"send","thread":h.thread,"text":"Check once more"}));
    assert_eq!(sent["turn"], 3);
    h.wait_for_prompt(3);
    fs::write(renamed.join("notes"), "changed again").unwrap();
    assert_eq!(h.finish(3, TurnOutcome::Done), json!({"files":0,"incomplete":false}));
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn an_automatically_matched_project_keeps_its_diff_while_an_unrelated_folder_is_registered() {
    let book = TempDir::new();
    let mut h = ProjectTurn::send_in(TempDir::new(), book.0.clone(), book, false);
    h.wait_for_prompt(1);
    let db = Connection::open(h.state.0.join("lever.db")).unwrap();
    let membership = || {
        db.query_row("SELECT project_state FROM threads", [], |row| row.get::<_, String>(0))
            .unwrap()
    };
    assert_eq!(membership(), "matched");
    fs::write(h.root.0.join("chapter"), "second draft\n").unwrap();
    let other = TempDir::new();
    let saved = h.person(json!({"op":"open-project","path":other.0}));
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    assert_eq!(membership(), "pending");
    assert_eq!(h.finish(1, TurnOutcome::Done), json!({"files":1,"incomplete":false}));
    assert_eq!(membership(), "matched");
    drop(db);
    let expected = "@@ -1 +1 @@\n-first draft\n+second draft\n";
    assert_eq!(h.patch(1, 0)["diff"], expected);
    let mut h = h.restart();
    assert_eq!(h.patch(1, 0)["diff"], expected);
    assert_eq!(h.handle.spawns(), 0);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn shutdown_while_rematching_saves_a_comparison_only_for_the_same_unambiguous_project() {
    for enclosing in [false, true] {
        let outer = TempDir::new();
        let other = TempDir::new();
        let book = TempDir(outer.0.join("Book"));
        fs::create_dir(&book.0).unwrap();
        let mut h = ProjectTurn::send_in(TempDir::new(), book.0.clone(), book, false);
        h.wait_for_prompt(1);
        fs::write(h.root.0.join("chapter"), "second draft\n").unwrap();
        let path = if enclosing { &outer.0 } else { &other.0 };
        assert_eq!(
            h.person(json!({"op":"open-project","path":path}))["reply"],
            "project-saved"
        );
        h.handle.push_event(HarnessEvent::PromptFinished {
            thread_id: h.thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        });
        let effects = h.svc.on_harness_readable(&mut h.log);
        assert!(effects.broadcasts.iter().any(|b| b.message["event"] == "done"));
        assert!(!effects.broadcasts.iter().any(|b| b.message["event"] == "turn-changes"));
        let mut h = h.restart();
        let db = Connection::open(h.state.0.join("lever.db")).unwrap();
        let saved: (bool, i64) = db
            .query_row(
                "SELECT files IS NOT NULL, (SELECT COUNT(*) FROM turn_diffs) FROM turn_changes",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        if enclosing {
            assert_eq!(saved, (false, 0));
            assert!(h.patch(1, 0).get("diff").is_none());
        } else {
            assert_eq!(saved, (true, 1));
            assert_eq!(h.patch(1, 0)["diff"], "@@ -1 +1 @@\n-first draft\n+second draft\n");
        }
        assert_eq!(h.handle.spawns(), 0);
        h.svc.shutdown(&mut h.log).unwrap();
    }
}

#[test]
fn bringing_a_separate_project_into_the_book_keeps_its_files_out_of_the_comparison() {
    let mut h = ProjectTurn::start();
    h.wait_for_prompt(1);
    let other = TempDir::new();
    let saved = h.person(json!({"op":"open-project","path":other.0}));
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    fs::write(other.0.join("notes"), "separate project").unwrap();
    fs::write(h.root.0.join("chapter"), "second draft").unwrap();
    assert_eq!(h.finish(1, TurnOutcome::Done), json!({"files":1,"incomplete":false}));
    let sent = h.person(json!({"op":"send","thread":h.thread,"text":"Continue the book"}));
    assert_eq!(sent["turn"], 2);
    h.wait_for_prompt(2);
    let moved = h.root.0.join("Other");
    fs::rename(&other.0, &moved).unwrap();
    fs::write(moved.join("notes"), "still separate").unwrap();
    fs::write(h.root.0.join("chapter"), "third draft").unwrap();
    let summary = h.finish(2, TurnOutcome::Done);
    assert_eq!(
        h.files(2)["files"],
        json!([{"path":"chapter","kind":"modified","detail":"text"}])
    );
    assert_eq!(summary, json!({"files":1,"incomplete":false}));
    assert!(h.patch(2, 1).get("diff").is_none());
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn an_incomplete_folder_catalog_never_allows_a_partial_list_of_project_boundaries() {
    let mut h = ProjectTurn::start();
    h.wait_for_prompt(1);
    let db = Connection::open(h.state.0.join("lever.db")).unwrap();
    db.execute_batch(
        "INSERT INTO projects(id,name) VALUES ('p-other','Other');
        WITH RECURSIVE folders(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM folders WHERE n<4095)
        INSERT INTO project_folders(project,path,identity,main) SELECT 'p-other','/other/'||n,'folder-'||n,n=1 FROM folders;",
    )
    .unwrap();
    fs::write(h.root.0.join("chapter"), "revision").unwrap();
    assert_eq!(h.finish(1, TurnOutcome::Done), json!({"files":1,"incomplete":false}));
    db.execute(
        "INSERT INTO project_folders(project,path,identity,main) VALUES ('p-other','/last','last',0)",
        [],
    )
    .unwrap();
    let sent = h.person(json!({"op":"send","thread":h.thread,"text":"Read the book"}));
    assert_eq!(sent["turn"], 2);
    h.wait_for_prompt(2);
    fs::write(h.root.0.join("chapter"), "further revision").unwrap();
    assert_eq!(h.finish(2, TurnOutcome::Done), json!({"files":0,"incomplete":true}));
    assert!(h.files(2).get("files").is_none());
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn shared_roots_cannot_hide_the_last_nested_project_from_the_exclusion_limit() {
    use crowbar_protocol::lever::DirectoryIdentity;
    use rusqlite::params;

    let mut h = ProjectTurn::start();
    h.wait_for_prompt(1);
    h.finish(1, TurnOutcome::Done);
    let mut db = Connection::open(h.state.0.join("lever.db")).unwrap();
    let tx = db.transaction().unwrap();
    tx.execute("INSERT INTO projects(id,name) VALUES ('p-other','Other')", [])
        .unwrap();
    for n in 0..258 {
        let folder = h.root.0.join(format!("folder-{n:03}"));
        fs::create_dir(&folder).unwrap();
        let identity = DirectoryIdentity::at(&folder).unwrap();
        let path = folder.to_str().unwrap();
        tx.execute(
            "INSERT INTO project_folders(project,path,identity,main) VALUES ('p-other',?1,?2,?3)",
            params![path, identity.0, n == 0],
        )
        .unwrap();
        if n < 2 {
            tx.execute(
                "INSERT INTO project_folders(project,path,identity,main) SELECT project_id,?1,?2,0 FROM threads WHERE id=?3",
                params![path, identity.0, h.thread],
            )
            .unwrap();
        }
    }
    tx.commit().unwrap();
    let sent = h.person(json!({"op":"send","thread":h.thread,"text":"Check the book"}));
    assert_eq!(sent["turn"], 2);
    h.wait_for_prompt(2);
    fs::write(h.root.0.join("folder-257/notes"), "other project").unwrap();
    assert_eq!(h.finish(2, TurnOutcome::Done), json!({"files":0,"incomplete":true}));
    assert!(h.files(2).get("files").is_none());
    assert!(h.patch(2, 0).get("diff").is_none());
    db.execute(
        "DELETE FROM project_folders WHERE project='p-other' AND path=?1",
        [h.root.0.join("folder-002").to_str().unwrap()],
    )
    .unwrap();
    let original = h.root.0.join("folder-003");
    let nested = h.root.0.join("folder-001/other");
    fs::rename(&original, &nested).unwrap();
    db.execute(
        "UPDATE project_folders SET path=?1 WHERE project='p-other' AND path=?2",
        params![nested.to_str().unwrap(), original.to_str().unwrap()],
    )
    .unwrap();
    let sent = h.person(json!({"op":"send","thread":h.thread,"text":"Check the shared folders"}));
    assert_eq!(sent["turn"], 3);
    h.wait_for_prompt(3);
    fs::write(nested.join("notes"), "also separate").unwrap();
    fs::write(h.root.0.join("folder-257/notes"), "still separate").unwrap();
    fs::write(h.root.0.join("folder-001/page"), "shared").unwrap();
    assert_eq!(h.finish(3, TurnOutcome::Done), json!({"files":1,"incomplete":false}));
    assert!(
        h.files(3)["files"][0]["path"]
            .as_str()
            .unwrap()
            .ends_with("/folder-001/page")
    );
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn stop_while_the_first_snapshot_waits_never_releases_the_prompt() {
    let mut h = ProjectTurn::start();
    let stopped = h.person(json!({"op":"stop","thread":h.thread,"turn":1}));
    assert_eq!(stopped["reply"], "ok");
    h.svc.on_wake(&mut h.log);
    let resumed = h.person(json!({"op":"resume","thread":h.thread}));
    assert_eq!(resumed["turns"][0]["state"], "stopped");
    assert_eq!(resumed["turns"][0]["changes"], json!({"files":0,"incomplete":true}));
    assert!(
        !h.handle
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { .. }))
    );
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn unreadable_history_completes_the_specific_request_as_unavailable() {
    let mut h = ProjectTurn::start();
    h.wait_for_prompt(1);
    fs::write(h.root.0.join("chapter"), "new draft").unwrap();
    h.finish(1, TurnOutcome::Done);
    let db = Connection::open(h.state.0.join("lever.db")).unwrap();
    db.execute_batch("UPDATE turn_changes SET files='bad json';").unwrap();
    assert_eq!(h.files(1), json!({"reply":"changes","thread":h.thread,"turn":1}));
    db.execute_batch("DROP TABLE turn_diffs;").unwrap();
    assert_eq!(
        h.patch(1, 0),
        json!({"reply":"changes","thread":h.thread,"turn":1,"file":0})
    );
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn files_a_side_changed_while_its_parent_worked_are_counted_whichever_finishes_first() {
    for parent_first in [false, true] {
        let mut h = ProjectTurn::start();
        h.wait_for_prompt(1);
        h.finish(1, TurnOutcome::Done);
        let parent = h.thread.clone();
        let sent = h.person(json!({"op":"send","thread":parent,"text":"Keep writing"}));
        assert_eq!(sent["turn"], 2, "{sent}");
        h.wait_for_prompt(2);
        let source = h.person(json!({"op":"resume","thread":parent}));
        let project = h.person(json!({"op":"list"}))["threads"][0]["project"].clone();
        let asked = h.person(json!({"op":"ask-side","draft_key":format!("{:032x}", 1),"text":"Fix the title","source":{
            "thread":parent,"cwd":source["cwd"],"project":project,"instance":source["instance"],"model":"","effort":""}}));
        assert_eq!(asked["reply"], "sent", "{asked}");
        let side = asked["thread"].as_str().unwrap().to_owned();
        drive_init_and_session(&mut h.svc, &h.handle, &mut h.log, &side, "aside", "ask-first");
        h.thread.clone_from(&side);
        h.wait_for_prompt(1);
        fs::write(h.root.0.join("chapter"), "both wrote this\n").unwrap();
        fs::write(h.root.0.join("title"), "so did either\n").unwrap();
        let order = if parent_first {
            [(&parent, 2), (&side, 1)]
        } else {
            [(&side, 1), (&parent, 2)]
        };
        let mut seen = Vec::new();
        for (at, (thread, turn)) in order.into_iter().enumerate() {
            if at == 1 {
                fs::write(h.root.0.join(format!("last-{turn}")), "alone\n").unwrap();
            }
            h.handle.push_event(HarnessEvent::PromptFinished {
                thread_id: thread.clone(),
                turn,
                outcome: TurnOutcome::Done,
            });
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut effects = h.svc.on_harness_readable(&mut h.log);
            loop {
                let events = effects.broadcasts.into_iter().map(|b| b.message.clone());
                seen.extend(events.filter(|event| event["event"] == "turn-changes"));
                if seen
                    .iter()
                    .any(|event| event["thread"] == *thread && event["turn"] == turn)
                {
                    break;
                }
                assert!(Instant::now() < deadline, "missing changes for {thread}");
                std::thread::sleep(Duration::from_millis(1));
                effects = h.svc.on_wake(&mut h.log);
            }
        }
        let last = seen.iter().rfind(|event| event["thread"] == side).unwrap();
        let files = if parent_first { 3 } else { 2 };
        assert_eq!(
            last["changes"],
            json!({"files":files,"incomplete":false,"with_others":2}),
            "{parent_first} {seen:?}"
        );
        let saved = h.person(json!({"op":"resume","thread":side}));
        assert_eq!(saved["turns"][0]["changes"], last["changes"]);
        let last = seen.iter().rfind(|event| event["thread"] == parent).unwrap();
        assert_eq!(last["changes"]["with_others"], 2, "{parent_first} {seen:?}");
        let earlier = h.person(json!({"op":"resume","thread":parent}));
        assert!(earlier["turns"][0]["changes"].get("with_others").is_none());
        assert_eq!(earlier["turns"][1]["changes"], last["changes"]);
    }
}

impl ProjectTurn {
    fn reports(&mut self, path: &str) {
        self.handle.push_event(HarnessEvent::FilesEdited {
            thread_id: self.thread.clone(),
            paths: vec![self.root.0.join(path)],
        });
        self.svc.on_harness_readable(&mut self.log);
    }

    fn before(&mut self, turn: u64) -> Value {
        self.person(json!({"op":"preview-recovery-point","thread":self.thread,"turn":turn}))
    }

    fn put_back(&mut self, turn: u64, seen: &Value) -> Value {
        self.person(json!({"op":"restore-recovery-point","thread":self.thread,"turn":turn,"digest":seen["digest"]}))
    }
}

fn outcomes(preview: &Value) -> Vec<(&str, &str)> {
    let files = preview["files"].as_array().unwrap_or_else(|| panic!("{preview}"));
    files
        .iter()
        .map(|file| (file["path"].as_str().unwrap(), file["outcome"].as_str().unwrap()))
        .collect()
}

#[test]
#[ignore = "measure a service preview on an idle worker"]
fn service_previews_more_than_nine_thousand_reported_edits_with_five_hundred_ignore_rules() {
    let root = TempDir::new();
    let part = root.0.join("part");
    fs::create_dir(&part).unwrap();
    let paths = (0..9_216).map(|i| part.join(format!("{i:05}"))).collect::<Vec<_>>();
    for path in &paths {
        fs::write(path, "before\n").unwrap();
    }
    let mut h = ProjectTurn::start_in(TempDir::new(), root.0.clone(), root);
    h.wait_for_prompt(1);
    for path in &paths {
        fs::write(path, "after\n").unwrap();
    }
    h.handle.push_event(HarnessEvent::FilesEdited {
        thread_id: h.thread.clone(),
        paths,
    });
    h.svc.on_harness_readable(&mut h.log);
    h.finish(1, TurnOutcome::Done);
    let mut h = h.restart();
    let mut rules = (0..499).map(|i| format!("notes-{i}\n")).collect::<String>();
    rules.push_str("part/00000\n");
    for (ignore, first) in [("", "part/00000"), (rules.as_str(), "part/00001")] {
        fs::write(h.root.0.join(".gitignore"), ignore).unwrap();
        let start = Instant::now();
        let seen = h.before(1);
        let elapsed = start.elapsed();
        eprintln!("9,216 reported edits, {} rules, {elapsed:?}", ignore.lines().count());
        assert_eq!(seen["reply"], "recovery-preview", "{}", seen["message"]);
        assert_eq!(seen["more"], 8_216);
        let files = outcomes(&seen);
        assert_eq!(files.len(), 1_000);
        assert_eq!(files[0].0, first);
        assert!(files.iter().all(|(_, outcome)| *outcome == "restores"));
        assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
    }
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_batch_that_moves_a_folder_link_cannot_undo_someone_elses_edit_at_its_new_target() {
    use std::os::unix::fs::symlink;

    let root = TempDir::new();
    let current = root.0.join("current");
    let other = root.0.join("other/page");
    let indirect = root.0.join("indirect");
    let nested = root.0.join("other/sub/draft");
    for folder in ["first", "other"] {
        fs::create_dir_all(root.0.join(folder).join("sub")).unwrap();
        fs::write(root.0.join(folder).join("page"), "draft\n").unwrap();
        fs::write(root.0.join(folder).join("sub/draft"), "draft\n").unwrap();
    }
    symlink("first", &current).unwrap();
    symlink("current/sub", &indirect).unwrap();
    let mut h = ProjectTurn::start_in(TempDir::new(), root.0.clone(), root);
    h.wait_for_prompt(1);
    fs::write(current.join("page"), "by the Agent\n").unwrap();
    fs::write(indirect.join("draft"), "by the Agent\n").unwrap();
    fs::remove_file(&current).unwrap();
    symlink("other", &current).unwrap();
    fs::write(&other, "my edit\n").unwrap();
    fs::write(&nested, "my other edit\n").unwrap();
    fs::write(h.root.0.join("chapter"), "by the Agent\n").unwrap();
    h.handle.push_event(HarnessEvent::FilesEdited {
        thread_id: h.thread.clone(),
        paths: vec![current.join("page"), indirect.join("draft"), current, "chapter".into()],
    });
    h.svc.on_harness_readable(&mut h.log);
    h.finish(1, TurnOutcome::Done);
    let mut h = h.restart();
    let preview = h.before(1);
    assert_eq!(
        outcomes(&preview),
        [
            ("chapter", "restores"),
            ("first/page", "conflict"),
            ("first/sub/draft", "conflict"),
            ("other/page", "conflict"),
            ("other/sub/draft", "conflict")
        ]
    );
    assert_eq!(preview["files"][3]["conflict"], "unattributed");
    assert_eq!(preview["files"][4]["conflict"], "unattributed");
    assert_eq!(h.put_back(1, &preview)["restored"], json!(["chapter"]));
    assert_eq!(fs::read_to_string(other).unwrap(), "my edit\n");
    assert_eq!(fs::read_to_string(nested).unwrap(), "my other edit\n");
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn the_person_puts_back_a_turns_files_after_a_restart_and_keeps_what_came_later() {
    let mut h = ProjectTurn::start();
    h.wait_for_prompt(1);
    let working = h.before(1);
    assert_eq!(working["reply"], "error", "{working}");
    h.reports("chapter");
    fs::write(h.root.0.join("chapter"), "revised\n").unwrap();
    fs::write(h.root.0.join("generated"), "by a command\n").unwrap();
    h.finish(1, TurnOutcome::Done);
    let sent = h.person(json!({"op":"send","thread":h.thread,"text":"Now the notes"}));
    assert_eq!(sent["turn"], 2);
    h.wait_for_prompt(2);
    h.reports("notes");
    fs::write(h.root.0.join("notes"), "from the next turn\n").unwrap();
    let seen = h.before(1);
    let refused = h.put_back(1, &seen);
    assert_eq!(refused["code"], "working", "{refused}");
    h.finish(2, TurnOutcome::Done);
    let mut h = h.restart();
    let seen = h.before(1);
    assert_eq!(outcomes(&seen), [("chapter", "restores"), ("generated", "conflict")]);
    assert_eq!(seen["files"][1]["conflict"], "unattributed");
    let done = h.put_back(1, &seen);
    assert_eq!(done["restored"], json!(["chapter"]), "{done}");
    assert_eq!(fs::read_to_string(h.root.0.join("chapter")).unwrap(), "first draft\n");
    assert_eq!(
        fs::read_to_string(h.root.0.join("notes")).unwrap(),
        "from the next turn\n"
    );
    assert!(h.root.0.join("generated").exists());
    let again = h.put_back(1, &seen);
    assert_eq!(
        (&again["reply"], &again["stale"]),
        (&json!("recovery-preview"), &json!(true))
    );
    assert_eq!(again["restores"][0]["id"], done["restore"]);
    assert_eq!(h.handle.spawns(), 0);
    let log = fs::read_to_string(h.state.0.join("lever.log")).unwrap_or_default();
    assert!(!log.contains("first draft") && !log.contains("by a command"));
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn the_next_turn_of_the_same_thread_is_a_later_edit_even_within_a_second() {
    let mut h = ProjectTurn::start();
    h.wait_for_prompt(1);
    h.reports("chapter");
    fs::write(h.root.0.join("chapter"), "turn one\ntwo\nthree\nfour\n").unwrap();
    h.finish(1, TurnOutcome::Done);
    h.person(json!({"op":"send","thread":h.thread,"text":"Again"}));
    h.wait_for_prompt(2);
    h.reports("chapter");
    fs::write(h.root.0.join("chapter"), "turn one\ntwo\nthree\nturn two\n").unwrap();
    h.finish(2, TurnOutcome::Done);
    let second = h.before(2);
    assert_eq!(outcomes(&second), [("chapter", "restores")], "{second}");
    assert!(second["files"][0].get("threads").is_none(), "{second}");
    let first = h.before(1);
    assert_ne!(first["files"][0]["conflict"], "shared", "{first}");
    assert!(first["files"][0].get("threads").is_none(), "{first}");
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn the_files_kept_for_a_thread_go_when_it_is_deleted() {
    let mut h = ProjectTurn::start();
    h.wait_for_prompt(1);
    fs::write(h.root.0.join("chapter"), "revised\n").unwrap();
    h.finish(1, TurnOutcome::Done);
    assert_eq!(outcomes(&h.before(1)), [("chapter", "conflict")]);
    let kept = |h: &ProjectTurn| -> i64 {
        Connection::open(h.state.0.join("recovery.db"))
            .unwrap()
            .query_row(
                "SELECT (SELECT count(*) FROM points)+(SELECT count(*) FROM contents)",
                [],
                |row| row.get(0),
            )
            .unwrap()
    };
    assert!(kept(&h) > 1);
    h.svc
        .handle_request(1, false, false, &json!({"op":"delete","thread":h.thread}), &mut h.log);
    h.handle.push_event(HarnessEvent::SessionDeleted {
        thread_id: h.thread.clone(),
        result: Ok(()),
    });
    let until = Instant::now() + Duration::from_secs(20);
    while kept(&h) != 0 {
        assert!(Instant::now() < until, "the files of a deleted thread were kept");
        h.svc.on_harness_readable(&mut h.log);
        h.svc.on_wake(&mut h.log);
        std::thread::sleep(Duration::from_millis(5));
    }
    h.svc.shutdown(&mut h.log).unwrap();
}

fn apply_choice(mut request: Value, seen: &Value) -> Value {
    request["op"] = json!("restore-recovery-point");
    request["digest"] = seen["digest"].clone();
    request
}

#[test]
fn selective_undo_only_reverses_the_reviewed_change_and_never_a_different_path_or_line() {
    let root = TempDir::new();
    let text = root.0.join("two edits");
    fs::write(&text, "first\na\nb\nc\nlast\n").unwrap();
    let mut h = ProjectTurn::start_in(TempDir::new(), root.0.clone(), root);
    h.wait_for_prompt(1);
    fs::write(&text, "opening\na\nb\nc\nclosing\n").unwrap();
    fs::write(h.root.0.join("chapter"), "revised\n").unwrap();
    h.reports("two edits");
    h.reports("chapter");
    h.finish(1, TurnOutcome::Done);
    fs::write(&text, "opening\na\nmine\nc\nclosing\n").unwrap();
    let mut request = json!({"op":"preview-recovery-point","thread":h.thread,"turn":1,
         "scope":{"kind":"change","path":"two edits"}});
    let file = h.person(request.clone());
    assert_eq!(outcomes(&file), [("two edits", "keeps-later-edits")]);
    assert_eq!(file["files"][0]["lines"], json!([1, 5]));
    for scope in [
        json!({"kind":"change","path":"../chapter"}),
        json!({"kind":"change","path":"two edits","line":3}),
        json!({"kind":"thread"}),
        json!({"kind":"task","task":"foreign"}),
    ] {
        let mut invalid = request.clone();
        invalid["scope"] = scope;
        assert_eq!(h.person(invalid)["reply"], "error");
    }
    request["scope"]["line"] = json!(1);
    let seen = h.person(apply_choice(request.clone(), &file));
    assert_eq!(seen["stale"], true, "{seen}");
    let done = h.person(apply_choice(request.clone(), &seen));
    assert_eq!(done["restored"], json!(["two edits"]), "{done}");
    assert_eq!(fs::read_to_string(&text).unwrap(), "first\na\nmine\nc\nclosing\n");
    assert_eq!(fs::read(h.root.0.join("chapter")).unwrap(), b"revised\n");
    let mut h = h.restart();
    request["restore"] = done["restore"].clone();
    let mut other = request.clone();
    other["scope"]["line"] = json!(5);
    assert_eq!(h.person(other)["reply"], "error");
    let seen = h.person(request.clone());
    assert_eq!(h.person(apply_choice(request, &seen))["restored"], json!(["two edits"]));
    assert_eq!(fs::read_to_string(text).unwrap(), "opening\na\nmine\nc\nclosing\n");
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn selective_undo_replays_a_threads_turns_backwards_and_keeps_a_persons_lines_on_restart() {
    let root = TempDir::new();
    let text = root.0.join("outline");
    fs::write(&text, "north\na\nb\nc\nsouth\n").unwrap();
    let mut h = ProjectTurn::start_in(TempDir::new(), root.0.clone(), root);
    h.wait_for_prompt(1);
    fs::write(&text, "east\na\nb\nc\nsouth\n").unwrap();
    h.reports("outline");
    h.finish(1, TurnOutcome::Done);
    let request = json!({"op":"preview-recovery-point","thread":h.thread,"scope":{"kind":"thread"}});
    let earlier = h.person(request.clone());
    fs::write(&text, "east\na\nperson\nc\nsouth\n").unwrap();
    h.person(json!({"op":"send","thread":h.thread,"text":"Update the ending"}));
    h.wait_for_prompt(2);
    fs::write(&text, "east\na\nperson\nc\nwest\n").unwrap();
    h.reports("outline");
    h.finish(2, TurnOutcome::Done);
    let seen = h.person(apply_choice(request.clone(), &earlier));
    assert_eq!((&seen["stale"], &seen["turns"]), (&json!(true), &json!(2)), "{seen}");
    assert_eq!(outcomes(&seen), [("outline", "keeps-later-edits")]);
    let mut h = h.restart();
    let done = h.person(apply_choice(request.clone(), &seen));
    assert_eq!(done["restored"], json!(["outline"]), "{done}");
    assert_eq!(fs::read_to_string(&text).unwrap(), "north\na\nperson\nc\nsouth\n");
    assert_eq!(outcomes(&h.person(request)), [("outline", "unchanged")]);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn selective_undo_waits_longer_for_writes_than_for_a_preview() {
    let mut h = ProjectTurn::start();
    h.wait_for_prompt(1);
    fs::write(h.root.0.join("chapter"), "draft").unwrap();
    h.reports("chapter");
    h.finish(1, TurnOutcome::Done);
    let request = json!({"op":"preview-recovery-point","thread":h.thread,"turn":1});
    assert!(
        h.svc
            .handle_request(1, false, false, &request, &mut h.log)
            .reply
            .is_none()
    );
    let look = h.svc.next_project_check_for_test().unwrap();
    let seen = project_reply(&mut h.svc, &mut h.log, 1);
    let apply = apply_choice(request, &seen);
    assert!(
        h.svc
            .handle_request(1, false, false, &apply, &mut h.log)
            .reply
            .is_none()
    );
    let write = h.svc.next_project_check_for_test().unwrap();
    let done = project_reply(&mut h.svc, &mut h.log, 1);
    assert_eq!(done["restored"], json!(["chapter"]));
    assert!(look <= Duration::from_secs(5), "{look:?}");
    assert!(
        write > Duration::from_secs(60) && write < Duration::from_secs(150),
        "{write:?}"
    );
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn selective_undo_recovers_the_written_part_of_an_interrupted_thread_undo() {
    interrupted_thread_undo(0, 0);
}

#[test]
fn selective_undo_finds_a_retained_interruption_after_thirty_two_newer_turns() {
    interrupted_thread_undo(32, 0);
}

#[test]
fn selective_undo_finds_an_interruption_after_another_thread_expires_every_selected_point() {
    interrupted_thread_undo(32, 32);
}

fn interrupted_thread_undo(newer: u64, elsewhere: u64) {
    let mut h = ProjectTurn::start();
    h.wait_for_prompt(1);
    for path in ["chapter", "notes"] {
        fs::write(h.root.0.join(path), "revised\n").unwrap();
        h.reports(path);
    }
    h.finish(1, TurnOutcome::Done);
    let mut request = json!({"op":"preview-recovery-point","thread":h.thread,"scope":{"kind":"thread"}});
    let seen = h.person(request.clone());
    assert_eq!(seen["reply"], "recovery-preview", "{seen}");
    let db = Connection::open(h.state.0.join("recovery.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER full BEFORE UPDATE OF written ON restore_steps WHEN NEW.written
             BEGIN SELECT RAISE(ABORT,'interrupted'); END",
    )
    .unwrap();
    let failed = h.person(apply_choice(request.clone(), &seen));
    assert_eq!(failed["reply"], "error", "{failed}");
    db.execute_batch("DROP TRIGGER full").unwrap();
    drop(db);
    for turn in 2..2 + newer {
        let started = h.person(json!({"op":"send","thread":h.thread,"text":"Check the files"}));
        assert_eq!(started["reply"], "sent", "{started}");
        h.wait_for_prompt(turn);
        h.finish(turn, TurnOutcome::Done);
    }
    if elsewhere > 0 {
        let opened = h.person(json!({"op":"open-project","path":h.root.0}));
        let sent = h.person(json!({"op":"send","cwd":h.root.0,"project":opened["project"],"text":"Read the files"}));
        assert_eq!(sent["reply"], "sent", "{sent}");
        let first = std::mem::replace(&mut h.thread, sent["thread"].as_str().unwrap().to_owned());
        assert_ne!(first, h.thread);
        drive_init_and_session(
            &mut h.svc,
            &h.handle,
            &mut h.log,
            &h.thread,
            "another-book",
            "ask-first",
        );
        for turn in 1..=elsewhere {
            if turn > 1 {
                let started = h.person(json!({"op":"send","thread":h.thread,"text":"Read again"}));
                assert_eq!(started["reply"], "sent", "{started}");
            }
            h.wait_for_prompt(turn);
            h.finish(turn, TurnOutcome::Done);
        }
        h.thread = first;
    }
    let mut h = h.restart();
    let settled = h.person(request.clone());
    let receipt = &settled["restores"][0];
    assert_eq!(receipt["interrupted"], true, "{settled}");
    assert_eq!(receipt["files"], 1);
    assert_eq!(fs::read(h.root.0.join("chapter")).unwrap(), b"first draft\n");
    assert_eq!(fs::read(h.root.0.join("notes")).unwrap(), b"revised\n");
    assert!(h.before(1).get("restores").is_none());
    request["restore"] = receipt["id"].clone();
    let undo = h.person(request.clone());
    assert_eq!(outcomes(&undo), [("chapter", "restores")]);
    assert_eq!(h.person(apply_choice(request, &undo))["restored"], json!(["chapter"]));
    assert_eq!(fs::read(h.root.0.join("chapter")).unwrap(), b"revised\n");
    assert!(fs::read_dir(&h.root.0).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".crowbar-restore")
    }));
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn selective_undo_leaves_an_overlapping_file_and_can_still_review_one_separate_edit() {
    let root = TempDir::new();
    let text = root.0.join("two");
    fs::write(&text, "start\ngap\nend\n").unwrap();
    let mut h = ProjectTurn::start_in(TempDir::new(), root.0.clone(), root);
    h.wait_for_prompt(1);
    fs::write(&text, "opening\ngap\nclosing\n").unwrap();
    h.reports("two");
    h.finish(1, TurnOutcome::Done);
    fs::write(&text, "opening\ngap\nmy ending\n").unwrap();
    let mut request = json!({"op":"preview-recovery-point","thread":h.thread,"turn":1,
          "scope":{"kind":"change","path":"two"}});
    for line in [None, Some(3)] {
        request["scope"]["line"] = json!(line);
        let seen = h.person(request.clone());
        assert_eq!(seen["files"][0]["conflict"], "changed-since", "{seen}");
        let done = h.person(apply_choice(request.clone(), &seen));
        assert_eq!(done["reply"], "recovered-files", "{done}");
        assert!(done["restore"].is_null());
        assert_eq!(fs::read_to_string(&text).unwrap(), "opening\ngap\nmy ending\n");
    }
    request["scope"]["line"] = json!(1);
    let seen = h.person(request.clone());
    assert_eq!(outcomes(&seen), [("two", "keeps-later-edits")]);
    assert_eq!(h.person(apply_choice(request, &seen))["restored"], json!(["two"]));
    assert_eq!(fs::read_to_string(&text).unwrap(), "start\ngap\nmy ending\n");
    h.svc.shutdown(&mut h.log).unwrap();
}
