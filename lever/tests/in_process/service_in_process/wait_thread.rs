use super::*;
use common::fake_root_helper::{Answer, FakeRootHelper};
use crowbar_lever::service::PeerReply;
use rusqlite::Connection;
use serde_json::Value;
use std::sync::mpsc;
use std::time::Instant;

mod notes;

struct Work {
    svc: Service,
    handle: FakeHarnessHandle,
    log: Log,
    db: Connection,
    caller: String,
    target: String,
    auth: String,
    token: String,
    dir: TempDir,
}

impl Work {
    fn start() -> Self {
        let work = Self::in_folder(None);
        work.same_project();
        work
    }

    fn same_project(&self) {
        self.db
            .execute_batch(
                "INSERT INTO projects (id,name) VALUES ('p-one','Book'),('p-two','Book');
             UPDATE threads SET project_id='p-one',project_state='chosen';",
            )
            .unwrap();
    }

    fn in_folder(fulcrum: Option<PathBuf>) -> Self {
        let dir = TempDir::new();
        let folder = dir.0.join("Manual/Pictures");
        std::fs::create_dir_all(&folder).unwrap();
        let caps = HarnessCapabilities {
            supports_steering: false,
            ..full_capabilities()
        };
        let (mut svc, handle, mut log, path) = match fulcrum {
            Some(socket) => build_service_with_fulcrum(&dir, caps, socket),
            None => build_service(&dir, caps, None),
        };
        let mut start = |name: &str| {
            let sent = svc.handle_request(1, true, false, &json!({"op":"send","text":name,"cwd":folder}), &mut log);
            let thread = sent.reply.unwrap()["thread"].as_str().unwrap().to_owned();
            drive_init_and_session(&mut svc, &handle, &mut log, &thread, name, "ask-first");
            thread
        };
        let caller = start("Caller");
        let target = start("Target");
        let (auth, token) = mcp_credentials(&handle, &caller);
        let db = Connection::open(path).unwrap();
        handle.take_calls();
        Self {
            svc,
            handle,
            log,
            db,
            caller,
            target,
            auth,
            token,
            dir,
        }
    }

    fn call(&mut self, peer: u64, arguments: Value, session: Option<&str>) -> Option<Value> {
        let request = json!({"op":"mcp-call","auth":self.auth,"session":self.token,
            "meta_session":session,"tool":"wait_thread","arguments":arguments});
        let outcome = self.svc.handle_request(peer, false, true, &request, &mut self.log);
        assert!(outcome.subscribe.is_none());
        outcome.reply
    }

    fn wait(&mut self, peer: u64) -> Option<Value> {
        self.call(peer, json!({"thread_id":self.target}), None)
    }

    fn wake(&mut self) -> Vec<PeerReply> {
        self.svc.on_wake(&mut self.log).replies
    }

    fn events(&mut self, events: impl IntoIterator<Item = HarnessEvent>) -> Vec<PeerReply> {
        self.handle.push_events(events);
        let mut replies = self.svc.on_harness_readable(&mut self.log).replies;
        replies.extend(self.wake());
        replies
    }

    fn finish(&mut self, outcome: TurnOutcome) -> Vec<PeerReply> {
        self.events([HarnessEvent::PromptFinished {
            thread_id: self.target.clone(),
            turn: 1,
            outcome,
        }])
    }

    fn project(&mut self, request: Value) -> Value {
        let out = self.svc.handle_request(11, true, false, &request, &mut self.log);
        let reply = out
            .reply
            .unwrap_or_else(|| project_reply(&mut self.svc, &mut self.log, 11));
        assert_eq!(reply["reply"], "project-saved", "{reply}");
        reply["project"].clone()
    }

    fn wait_for_membership(&mut self, condition: &str) {
        let deadline = Instant::now() + Duration::from_secs(3);
        let sql = format!("SELECT count(*) FROM threads WHERE project_state='matched' AND {condition}");
        while self.db.query_row(&sql, [], |row| row.get::<_, i64>(0)).unwrap() != 2 {
            assert!(Instant::now() < deadline, "missing membership {condition}");
            assert!(self.wake().is_empty());
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn update(&self, thread: &str, values: &str) {
        self.db
            .execute(&format!("UPDATE threads SET {values} WHERE id=?1"), [thread])
            .unwrap();
    }
}

fn only(replies: Vec<PeerReply>, peer: u64) -> Value {
    assert_eq!(replies.len(), 1);
    let reply = replies.into_iter().next().unwrap();
    assert_eq!(reply.peer_id, peer);
    assert!(reply.subscribe.is_none());
    reply.message
}

fn payload(reply: Value) -> Value {
    assert_eq!(reply["ok"], true, "{reply}");
    serde_json::from_str(reply["text"].as_str().unwrap()).unwrap()
}

#[test]
fn wait_thread_returns_idle_and_finished_turns_without_touching_the_target() {
    let mut w = Work::start();
    w.db.execute_batch(
        "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at,project_id,project_state,needs_history)
         VALUES ('t-new','fake','Fake','ask-first','Just opened','/book',1,1,'p-one','matched',1);",
    )
    .unwrap();
    let idle = payload(w.call(2, json!({"thread_id":"t-new"}), None).unwrap());
    assert_eq!(
        idle,
        json!({
            "thread_id":"t-new","link":"[Just opened](crowbar-thread://t-new)",
            "timed_out":false,"state":"idle","waiting_on_person":false
        })
    );
    assert!(w.handle.take_calls().is_empty());
    assert_eq!(w.handle.spawns(), 2);
    for (state, outcome) in [
        ("done", TurnOutcome::Done),
        ("stopped", TurnOutcome::Stopped),
        ("failed", TurnOutcome::Failed("Private error".into())),
    ] {
        let mut w = Work::start();
        assert!(w.finish(outcome).is_empty());
        w.handle.take_calls();
        let reply = payload(w.wait(2).unwrap());
        assert_eq!(reply["state"], state);
        assert_eq!(reply["turn"], 1);
        assert_eq!(reply["waiting_on_person"], false);
        assert_eq!(reply["timed_out"], false);
        assert!(!reply.to_string().contains("Private"));
        assert!(w.handle.take_calls().is_empty());
    }
}

#[test]
fn wait_thread_follows_the_observed_turn_and_returns_only_a_bounded_safe_preview() {
    let mut w = Work::start();
    assert!(w.wait(2).is_none());
    assert!(w.wake().is_empty());
    let answer = format!("<shared-clipboard>Private</shared-clipboard>{}Tail", "漢".repeat(9000));
    assert!(
        w.events([HarnessEvent::TextChunk {
            thread_id: w.target.clone(),
            text: answer
        }])
        .is_empty()
    );
    w.update(&w.target, "title='Revised [label]'");
    let queued = w.svc.handle_request(
        3,
        true,
        false,
        &json!({"op":"send","thread":w.target,"text":"Again"}),
        &mut w.log,
    );
    assert_eq!(queued.reply.unwrap()["reply"], "queued");
    let reply = payload(only(w.finish(TurnOutcome::Done), 2));
    assert_eq!(reply["thread_id"], w.target);
    assert_eq!(reply["turn"], 1);
    assert_eq!(
        reply["link"],
        format!("[Revised \\[label\\]](crowbar-thread://{})", w.target)
    );
    assert_eq!(reply["state"], "done");
    assert_eq!(reply["waiting_on_person"], false);
    assert_eq!(reply["timed_out"], false);
    let preview = reply["last_answer_preview"].as_str().unwrap();
    assert!((1..=512).contains(&preview.chars().count()));
    assert!(preview.chars().all(|ch| ch == '漢'));
    assert!(w.wake().is_empty());
    assert_eq!(
        w.db.query_row(
            "SELECT MAX(turn_number) FROM turns WHERE thread_id=?1",
            [&w.target],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
}

#[test]
fn wait_thread_is_bounded_and_uses_the_loop_deadline_without_polling() {
    let mut w = Work::start();
    for args in [
        json!({}),
        json!({"thread_id":""}),
        json!({"thread_id":20}),
        json!({"thread_id":"two)\n[bad]("}),
        json!({"thread_id":w.target,"timeout_ms":-1}),
        json!({"thread_id":w.target,"timeout_ms":1.5}),
        json!({"thread_id":w.target,"timeout_ms":180001}),
        json!({"thread_id":w.target,"timeout_ms":"5"}),
        json!({"thread_id":w.target,"timeout_ms":null}),
        json!({"thread_id":w.target,"on":"process_exited"}),
        json!([w.target, 0]),
    ] {
        let reply = w.call(2, args.clone(), None).unwrap();
        assert_eq!(reply["ok"], false, "{args}");
    }
    let status = payload(w.call(2, json!({"thread_id":w.target,"timeout_ms":0}), None).unwrap());
    assert_eq!(status["state"], "working");
    assert_eq!(status["timed_out"], true);
    assert_eq!(status["waiting_on_person"], false);
    assert_eq!(status["turn"], 1);
    assert!(
        w.call(3, json!({"thread_id":w.target,"timeout_ms":180000}), None)
            .is_none()
    );
    assert!(w.wait(4).is_none());
    assert!(
        w.call(5, json!({"thread_id":w.target,"timeout_ms":100}), None)
            .is_none()
    );
    let timeout = w.svc.poll_timeout_ms();
    assert!((0..=100).contains(&timeout), "{timeout}");
    std::thread::sleep(Duration::from_millis(110));
    let expired = payload(only(w.wake(), 5));
    assert_eq!(expired, status);
    assert!(w.wake().is_empty());
    assert_eq!(w.finish(TurnOutcome::Done).len(), 2);
}

#[test]
fn wait_thread_returns_on_a_request_and_immediately_while_the_card_is_open() {
    let mut w = Work::start();
    assert!(w.wait(2).is_none());
    let paused = payload(only(
        w.events([HarnessEvent::PermissionRequested {
            thread_id: w.target.clone(),
            harness_subagent_id: None,
            subagent_title: None,
            handle: 7,
            harness_call_id: "call".into(),
            kind: Some("other".into()),
            title: "Private request".into(),
            detail: Some("Private arguments".into()),
            path: None,
            answers: vec![("once".into(), "Allow once".into())],
            questions: Vec::new(),
        }]),
        2,
    ));
    assert_eq!(paused["waiting_on_person"], true);
    assert_eq!(paused["state"], "working");
    assert_eq!(paused["timed_out"], false);
    assert!(!paused.to_string().contains("Private"));
    assert_eq!(payload(w.wait(3).unwrap()), paused);
    assert!(w.events([HarnessEvent::PermissionWithdrawn { handle: 7 }]).is_empty());
    assert!(w.wait(4).is_none());
    assert_eq!(payload(only(w.finish(TurnOutcome::Stopped), 4))["state"], "stopped");
}

#[test]
fn wait_thread_reports_an_unanswered_root_ask_but_not_a_running_command() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::with_manager(&dir.0, 2);
    let mut w = Work::in_folder(Some(fulcrum.sock.clone()));
    w.same_project();
    let (tx, rx) = mpsc::channel();
    let mut ask = Some(rx);
    let root = FakeRootHelper::spawn(&w.dir.0.join("root.sock"), move |_| Answer::Hold(ask.take().unwrap()));
    w.svc.set_root_helper_socket(root.path.clone());
    assert!(w.wait(2).is_none());
    let (auth, session) = mcp_credentials(&w.handle, &w.target);
    let call = json!({"op":"mcp-call","auth":auth,"session":session,"tool":"run_as_root",
        "arguments":{"argv":["echo","Private arguments"]}});
    assert!(w.svc.handle_request(8, false, true, &call, &mut w.log).reply.is_none());
    root.wait_for_requests(1);
    assert!(w.wake().is_empty());
    fulcrum.state.lock().unwrap().thread_asks = Some(format!("t-other\n{}", w.target));
    let paused = payload(project_reply(&mut w.svc, &mut w.log, 2));
    assert_eq!(paused["waiting_on_person"], true);
    assert_eq!(paused["timed_out"], false);
    assert!(!paused.to_string().contains("Private"));
    assert_eq!(payload(w.wait(3).unwrap()), paused);
    fulcrum.state.lock().unwrap().thread_asks = Some(String::new());
    let deadline = Instant::now() + Duration::from_secs(3);
    while payload(w.call(3, json!({"thread_id":w.target, "timeout_ms":0}), None).unwrap())["waiting_on_person"] == true
    {
        assert!(Instant::now() < deadline);
        assert!(w.wake().is_empty());
        std::thread::sleep(Duration::from_millis(1));
    }
    let (done, running) = mpsc::channel();
    tx.send(Answer::Begin(Box::new(Answer::Hold(running)))).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while w
        .db
        .query_row("SELECT count(*) FROM root_asks", [], |row| row.get::<_, i64>(0))
        .unwrap()
        != 0
    {
        assert!(Instant::now() < deadline);
        assert!(w.wake().is_empty());
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(w.wait(4).is_none());
    done.send(Answer::Yes(json!({}))).unwrap();
    assert_eq!(project_reply(&mut w.svc, &mut w.log, 8)["ok"], true);
    assert_eq!(payload(only(w.finish(TurnOutcome::Done), 4))["state"], "done");
}

#[test]
fn wait_thread_drops_disconnected_calls_and_stop_only_cancels_the_callers_wait() {
    let mut w = Work::start();
    for peer in 2..10 {
        assert!(w.wait(peer).is_none());
    }
    let full = w.wait(10).unwrap();
    assert_eq!(full["ok"], false);
    let ordinary = json!({"op":"mcp-call","auth":w.auth,"session":w.token,"tool":"wait",
        "arguments":{"on":"notification_arrived"}});
    assert_eq!(
        w.svc.handle_request(10, false, true, &ordinary, &mut w.log).reply,
        Some(full)
    );
    w.svc.on_peer_gone(2);
    assert!(w.wait(10).is_none());
    let stopped = w
        .svc
        .handle_request(1, true, false, &json!({"op":"stop","thread":w.caller}), &mut w.log);
    assert_eq!(stopped.reply.unwrap()["reply"], "ok");
    let mut replies = w.svc.take_peer_replies();
    replies.extend(w.wake());
    replies.sort_by_key(|r| r.peer_id);
    assert_eq!(
        replies.iter().map(|r| r.peer_id).collect::<Vec<_>>(),
        (3..=10).collect::<Vec<_>>()
    );
    assert!(
        replies
            .iter()
            .all(|r| r.message["ok"] == false && !r.message.to_string().contains("Target"))
    );
    assert!(w.finish(TurnOutcome::Done).is_empty());
    assert_eq!(
        w.db.query_row("SELECT state FROM turns WHERE thread_id=?1", [&w.target], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "done"
    );
}

#[test]
fn wait_thread_authenticates_the_subagent_until_the_reply() {
    let mut w = Work::start();
    let session = "helper";
    w.handle.register_subagent(session, None);
    let args = json!({"thread_id":w.target});
    let caller = w.caller.clone();
    let event = |state: &str| HarnessEvent::SubagentUpdated {
        thread_id: caller.clone(),
        harness_subagent_id: session.into(),
        title: Some("Inspector".into()),
        state: Some(state.into()),
        error: None,
        launch: None,
    };
    assert!(w.events([event("working")]).is_empty());
    assert!(w.call(2, args.clone(), Some(session)).is_none());
    assert!(w.wait(3).is_none());
    let reply = only(w.events([event("done")]), 2);
    assert_eq!(reply["ok"], false);
    assert!(!reply.to_string().contains("Target"));
    assert_eq!(w.call(4, args, Some(session)).unwrap()["ok"], false);
    assert_eq!(payload(only(w.finish(TurnOutcome::Done), 3))["state"], "done");
}

#[test]
fn wait_thread_never_discloses_why_a_thread_is_unavailable() {
    let mut w = Work::start();
    let missing = w.call(2, json!({"thread_id":"t-missing"}), None).unwrap();
    assert_eq!(missing["ok"], false);
    assert!(!missing.to_string().contains("t-missing"));
    for id in [w.caller.clone(), w.target.clone()] {
        for change in [
            "project_id='p-two'",
            "project_id=NULL",
            "project_state='pending'",
            "project_state='opening'",
            "project_id=NULL,project_choices='p-one,p-two',project_state='matched'",
            "project_choices='p-one,p-two',project_state='matched'",
            "archived=1",
        ] {
            w.update(&id, change);
            assert_eq!(w.wait(2).unwrap(), missing, "{change}");
            w.update(
                &id,
                "project_id='p-one',project_choices=NULL,project_state='matched',archived=0",
            );
        }
    }
    w.db.execute("UPDATE threads SET project_id=NULL", []).unwrap();
    assert_eq!(w.wait(2).unwrap(), missing);
    let own = payload(w.call(3, json!({"thread_id":w.caller}), None).unwrap());
    assert_eq!(own["thread_id"], w.caller);
    assert_eq!(own["state"], "working");
    assert_eq!(own["timed_out"], false);
    assert!(w.finish(TurnOutcome::Done).is_empty());
    assert_eq!(w.wait(2).unwrap(), missing);
    assert!(w.wake().is_empty());
}

#[test]
fn wait_thread_rechecks_both_ends_before_any_deferred_reply() {
    for change in [
        "UPDATE threads SET project_id='p-two' WHERE title='Target'",
        "UPDATE threads SET project_id='p-two' WHERE title='Caller'",
        "UPDATE threads SET project_id='p-two'",
        "UPDATE threads SET project_state='pending' WHERE title='Target'",
        "UPDATE threads SET project_id=NULL,project_choices='p-one,p-two',project_state='matched' WHERE title='Caller'",
        "UPDATE threads SET archived=1 WHERE title='Target'",
        "DELETE FROM threads WHERE title='Target'",
    ] {
        let mut w = Work::start();
        let missing = w.call(2, json!({"thread_id":"t-missing"}), None).unwrap();
        assert!(w.wait(3).is_none());
        assert!(w.wake().is_empty());
        w.db.execute(change, []).unwrap();
        assert_eq!(only(w.wake(), 3), missing, "{change}");
        assert!(w.wake().is_empty());
    }
}

#[test]
fn wait_thread_checks_access_before_returning_an_answer_that_arrived_on_the_same_wake() {
    let mut w = Work::start();
    let missing = w.call(2, json!({"thread_id":"t-missing"}), None).unwrap();
    assert!(w.wait(3).is_none());
    w.update(&w.target, "project_id='p-two',title='Private title'");
    let replies = w.events([
        HarnessEvent::TextChunk {
            thread_id: w.target.clone(),
            text: "Private answer".into(),
        },
        HarnessEvent::PromptFinished {
            thread_id: w.target.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    assert_eq!(only(replies, 3), missing);
    assert!(w.wake().is_empty());
}

#[test]
fn wait_thread_cannot_read_through_assignments_in_either_direction_even_after_promotion() {
    for reverse in [false, true] {
        let mut w = Work::start();
        let missing = w.call(2, json!({"thread_id":"t-missing"}), None).unwrap();
        assert!(w.wait(3).is_none());
        let (parent, child) = if reverse {
            (&w.target, &w.caller)
        } else {
            (&w.caller, &w.target)
        };
        w.db.execute(
            "INSERT INTO task_groups(id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at)
             VALUES ('group','folder',?1,1,'job','hash',1)",
            [parent],
        )
        .unwrap();
        w.db.execute(
            "INSERT INTO tasks(id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,child_thread,child_turn)
             SELECT 'task','high',0,1,0,'group',0,'fake','example',cwd,'read-only','commands','working',1,id,1 FROM threads WHERE id=?1",
            [child],
        )
        .unwrap();
        let child = child.clone();
        assert_eq!(only(w.wake(), 3), missing);
        assert_eq!(w.wait(2).unwrap(), missing);
        w.db.execute_batch("UPDATE tasks SET state='done',ended_at=2").unwrap();
        assert_eq!(w.wait(2).unwrap(), missing);
        w.db.execute(
            "INSERT INTO promotions(child_thread,folder_id,parent_thread,parent_turn,group_id,task_id,instance,model,effort,cwd,access,limited_to,child_turn)
             VALUES (?1,'folder','former-parent',1,'group','task','fake','example','high','/book','read-only','commands',1)",[&child]).unwrap();
        w.db.execute_batch("DELETE FROM tasks; DELETE FROM task_groups")
            .unwrap();
        assert_eq!(w.wait(2).unwrap(), missing);
    }
}

#[test]
fn wait_thread_follows_recognized_membership_and_requires_both_choices_for_nested_projects() {
    let mut w = Work::in_folder(None);
    let missing = w.call(2, json!({"thread_id":"t-missing"}), None).unwrap();
    assert_eq!(w.wait(3).unwrap(), missing);
    let first = w.project(json!({"op":"open-project","path":w.dir.0.join("Manual")}));
    w.wait_for_membership("project_id IS NOT NULL");
    let status = json!({"thread_id":w.target,"timeout_ms":0});
    assert_eq!(payload(w.call(2, status.clone(), None).unwrap())["state"], "working");
    let second = w.project(json!({"op":"open-project","path":w.dir.0.join("Manual/Pictures")}));
    assert_ne!(first, second);
    w.wait_for_membership("project_choices IS NOT NULL");
    assert_eq!(w.wait(3).unwrap(), missing);
    w.project(json!({"op":"choose-project","thread":w.caller,"project":first}));
    assert_eq!(w.wait(3).unwrap(), missing);
    w.project(json!({"op":"choose-project","thread":w.target,"project":first}));
    assert!(w.wait(3).is_none());
    assert_eq!(payload(only(w.finish(TurnOutcome::Done), 3))["state"], "done");
}

#[test]
fn wait_thread_reports_a_share_card_without_reading_or_answering_it() {
    let dir = TempDir::new();
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    let mut w = Work::in_folder(Some(fulcrum.sock.clone()));
    w.same_project();
    w.svc
        .handle_request(1, false, false, &json!({"op":"watch"}), &mut w.log);
    assert!(w.wait(2).is_none());
    let (auth, session) = mcp_credentials(&w.handle, &w.target);
    let request = json!({"op":"mcp-call","auth":auth,"session":session,"tool":"read_clipboard","arguments":{}});
    let share = w.svc.handle_request(8, false, true, &request, &mut w.log);
    assert!(share.reply.is_none(), "{:?}", share.reply);
    let card = share
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "share-request")
        .unwrap();
    let paused = payload(only(w.wake(), 2));
    assert_eq!(paused["waiting_on_person"], true);
    assert_eq!(paused["timed_out"], false);
    assert_eq!(payload(w.wait(3).unwrap()), paused);
    assert!(!paused.to_string().contains("clipboard"));
    let deny = json!({"op":"answer-share","thread":w.target,"request":card.message["request"],"answer":"no"});
    let denied = w.svc.handle_request(1, false, false, &deny, &mut w.log);
    assert_eq!(denied.reply.unwrap()["reply"], "ok");
    assert_eq!(only(w.svc.take_peer_replies(), 8)["ok"], false);
    assert!(w.wait(4).is_none());
    assert_eq!(payload(only(w.finish(TurnOutcome::Done), 4))["state"], "done");
}

#[test]
fn wait_thread_rejects_stale_or_mismatched_session_evidence() {
    let mut w = Work::start();
    let (other_auth, other_token) = mcp_credentials(&w.handle, &w.target);
    let status = json!({"thread_id":w.target,"timeout_ms":0});
    for (auth, token, meta) in [
        ("stale", &w.token, None),
        (&other_auth, &w.token, None),
        (&w.auth, &other_token, Some("Caller")),
        (&w.auth, &w.token, Some("Target")),
    ] {
        let call = json!({"op":"mcp-call","auth":auth,"session":token,"meta_session":meta,"tool":"wait_thread","arguments":status});
        let reply = w.svc.handle_request(2, false, true, &call, &mut w.log).reply.unwrap();
        assert_eq!(reply["ok"], false);
        assert!(!reply.to_string().contains(&w.target));
    }
    w.token.clear();
    assert_eq!(payload(w.call(2, status, Some("Caller")).unwrap())["state"], "working");
    assert_eq!(w.wait(2).unwrap()["ok"], false);
}

#[test]
fn wait_thread_does_not_transfer_an_in_flight_turn_to_a_replacement_session() {
    let mut w = Work::start();
    let missing = w.call(2, json!({"thread_id":"t-missing"}), None).unwrap();
    assert!(w.wait(3).is_none());
    let replaced = w.events([HarnessEvent::SessionReady {
        thread_id: w.caller.clone(),
        session_id: "replacement".into(),
        afresh: false,
        catalog: None,
        current_model: None,
    }]);
    assert_eq!(only(replaced, 3), missing);
    let status = json!({"thread_id":w.target,"timeout_ms":0});
    assert_eq!(w.call(4, status, Some("replacement")).unwrap(), missing);
    assert!(w.finish(TurnOutcome::Done).is_empty());
}

#[test]
fn wait_thread_does_not_outlive_its_callers_turn_or_harness() {
    for exited in [false, true] {
        let mut w = Work::start();
        assert!(w.wait(2).is_none());
        let replies = if exited {
            w.handle.mark_exited(&w.caller);
            w.wake()
        } else {
            w.events([HarnessEvent::PromptFinished {
                thread_id: w.caller.clone(),
                turn: 1,
                outcome: TurnOutcome::Done,
            }])
        };
        let reply = only(replies, 2);
        assert_eq!(reply["ok"], false);
        assert!(!reply.to_string().contains(&w.target));
        assert_eq!(w.wait(2).unwrap()["ok"], false);
        assert!(w.finish(TurnOutcome::Done).is_empty());
    }
}

#[test]
fn wait_thread_observes_an_ending_while_the_record_is_retrying_it() {
    let mut w = Work::start();
    assert!(w.wait(2).is_none());
    w.db.execute_batch("CREATE TRIGGER full BEFORE UPDATE OF state ON turns BEGIN SELECT RAISE(ABORT,'full'); END;")
        .unwrap();
    let status = payload(only(w.finish(TurnOutcome::Done), 2));
    assert_eq!(status["state"], "done");
    assert_eq!(payload(w.wait(3).unwrap()), status);
    w.db.execute_batch("DROP TRIGGER full").unwrap();
    assert!(w.wake().is_empty());
    assert_eq!(payload(w.wait(4).unwrap()), status);
}
