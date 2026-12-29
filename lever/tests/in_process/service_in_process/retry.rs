use super::*;
use crowbar_lever::harness::{Failure, HarnessSpawnError};
use crowbar_protocol::lever::FailureCause;
use serde_json::Value;

const PERSON: u64 = 1;
const DRAWER: u64 = 2;

struct Rig {
    svc: Service,
    handle: FakeHarnessHandle,
    log: Log,
    thread: String,
}

impl Rig {
    fn new(dir: &TempDir) -> Self {
        Self::sending(dir, json!({"op":"send","text":"Find the backup","mode":"full-access"}))
    }

    fn sending(dir: &TempDir, message: Value) -> Self {
        let (mut svc, handle, mut log, _) = build_service(dir, full_capabilities(), None);
        let sent = svc
            .handle_request(PERSON, true, false, &message, &mut log)
            .reply
            .unwrap();
        assert_eq!(sent["reply"], "sent", "{sent}");
        let thread = sent["thread"].as_str().unwrap().to_owned();
        drive_init_and_session(
            &mut svc,
            &handle,
            &mut log,
            &thread,
            "s-1",
            message["mode"].as_str().unwrap(),
        );
        handle.take_calls();
        Self {
            svc,
            handle,
            log,
            thread,
        }
    }

    fn reopen(dir: &TempDir, thread: &str) -> Self {
        let (svc, handle, log, _) = build_service(dir, full_capabilities(), None);
        Self {
            svc,
            handle,
            log,
            thread: thread.to_owned(),
        }
    }

    fn ask(&mut self, peer: u64, request: &Value) -> Value {
        let outcome = self
            .svc
            .handle_request(peer, peer == PERSON, false, request, &mut self.log);
        outcome
            .reply
            .unwrap_or_else(|| project_reply(&mut self.svc, &mut self.log, peer))
    }

    fn wake(&mut self) -> crowbar_lever::service::Effects {
        let idle = self.svc.wait_poll_fds().len();
        let deadline = std::time::Instant::now() + LIMIT;
        let mut effects = self.svc.on_wake(&mut self.log);
        while self.svc.wait_poll_fds().len() > idle {
            let more = self.svc.on_wake(&mut self.log);
            effects.broadcasts.extend(more.broadcasts);
            effects.replies.extend(more.replies);
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        effects
    }

    fn retry(&mut self, peer: u64, turn: u64, repeat: bool) -> Value {
        let thread = self.thread.clone();
        self.ask(
            peer,
            &json!({"op":"send","thread":thread,"text":"","retry":{"turn":turn,"repeat":repeat}}),
        )
    }

    fn turns(&mut self) -> Vec<Value> {
        let thread = self.thread.clone();
        let record = self.ask(PERSON, &json!({"op":"resume","thread":thread}));
        record["turns"].as_array().unwrap().clone()
    }

    fn events(&mut self, events: impl IntoIterator<Item = HarnessEvent>) -> Vec<Value> {
        self.handle.push_events(events);
        let effects = self.svc.on_harness_readable(&mut self.log);
        effects.broadcasts.into_iter().map(|b| b.message).collect()
    }

    fn fail(&mut self, turn: u64, failure: Failure) -> Value {
        let outcome = TurnOutcome::Failed(failure);
        let finished = HarnessEvent::PromptFinished {
            thread_id: self.thread.clone(),
            turn,
            outcome,
        };
        let events = self.events([finished]);
        events.into_iter().find(|event| event["event"] == "failed").unwrap()
    }

    fn act(&self, title: &str) -> HarnessEvent {
        HarnessEvent::Act {
            thread_id: self.thread.clone(),
            harness_call_id: title.to_owned(),
            is_new: true,
            kind: Some("execute".into()),
            title: Some(title.to_owned()),
            state: Some("done".into()),
            detail: None,
        }
    }

    fn prompts(&self) -> Vec<(u64, String)> {
        let sent = self.handle.take_calls().into_iter().filter_map(|call| match call {
            RecordedCall::SendPrompt { turn, text, .. } => Some((turn, text)),
            _ => None,
        });
        sent.collect()
    }
}

fn unreachable() -> Failure {
    Failure::new("ECONNREFUSED", Some(FailureCause::Unreachable))
}

#[test]
fn a_message_the_model_never_got_says_why_and_retry_sends_all_of_it_again() {
    let dir = TempDir::new();
    let notes = dir.0.join("notes.txt");
    std::fs::write(&notes, "Keep the source.").unwrap();
    let mut rig = Rig::sending(
        &dir,
        json!({
            "op":"send","text":"> a quoted line\n\nFind the backup","mode":"full-access",
            "images":[{"mime_type":"image/png","data_base64":diagram_png(),"label":"diagram.png"}],
            "documents":[{"path":notes,"name":"notes.txt"}],
        }),
    );
    let failed = rig.fail(1, unreachable());
    let failure = json!({"cause":"unreachable","instance":"fake","harness":"Fake"});
    assert_eq!(failed["message"], "ECONNREFUSED");
    assert_eq!(failed["failure"], failure);
    assert_eq!(failed["retry"], json!({}));
    let before = rig.turns();
    assert_eq!(before[0]["failure"], failure);
    assert_eq!(before[0]["retry"], json!({}));

    let sent = rig.retry(DRAWER, 1, false);
    assert_eq!((&sent["reply"], &sent["turn"]), (&json!("sent"), &json!(2)), "{sent}");
    let turns = rig.turns();
    for field in ["message", "images", "documents"] {
        assert_eq!(turns[1][field], before[0][field], "{field}");
        assert!(turns[1][field] != json!([]) && !turns[1][field].is_null(), "{field}");
    }
    assert_eq!(turns[0]["state"], "failed");
    assert_eq!(turns[0]["error"], "ECONNREFUSED");
    assert!(turns[0].get("retry").is_none(), "{}", turns[0]);
    let prompts = rig.prompts();
    assert_eq!(prompts, [(2, "> a quoted line\n\nFind the backup".to_owned())]);
}

#[test]
fn two_presses_and_a_second_surface_send_the_message_once() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    rig.fail(1, unreachable());
    assert_eq!(rig.retry(DRAWER, 1, false)["reply"], "sent");
    for peer in [DRAWER, PERSON] {
        let again = rig.retry(peer, 1, true);
        assert_eq!(again["code"], "refused", "{again}");
    }
    assert_eq!(rig.turns().len(), 2);
    assert_eq!(rig.prompts().len(), 1);
}

#[test]
fn work_that_ran_is_named_and_repeats_only_once_the_person_chose_it() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    rig.events([rig.act("cp -a notes backup"), rig.act("sync"), rig.act("ls backup")]);
    let failed = rig.fail(1, unreachable());
    let ask = "This turn ran “cp -a notes backup” and 2 more acts. Retry may repeat that work.";
    assert_eq!(failed["retry"], json!({"ask":ask}));
    let refused = rig.retry(DRAWER, 1, false);
    assert_eq!(refused["code"], "may-repeat");
    assert_eq!(refused["message"], ask);
    assert_eq!(rig.turns().len(), 1);
    assert!(rig.prompts().is_empty());
    assert_eq!(rig.retry(DRAWER, 1, true)["reply"], "sent");
    let turns = rig.turns();
    assert_eq!(turns[0]["acts"].as_array().unwrap().len(), 3);
    assert_eq!(turns[1]["message"], "Find the backup");
}

#[test]
fn a_reply_cut_short_is_kept_and_retry_asks_before_starting_over() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    rig.events([HarnessEvent::TextChunk {
        thread_id: rig.thread.clone(),
        text: "The backup is in".into(),
    }]);
    let failed = rig.fail(1, unreachable());
    assert_eq!(
        failed["retry"]["ask"],
        "This turn had begun its reply. Retry starts it over."
    );
    assert_eq!(rig.turns()[0]["answer"], "The backup is in");
}

#[test]
fn a_harness_that_stops_leaves_an_interrupted_turn_that_asks_before_it_repeats() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    let events = rig.events([HarnessEvent::Exited]);
    let ended = events.iter().find(|event| event["event"] == "interrupted").unwrap();
    assert_eq!(ended["failure"]["cause"], "harness-stopped");
    let ask = ended["retry"]["ask"].as_str().unwrap();
    assert!(ask.contains("cut off"), "{ask}");
    assert_eq!(rig.retry(DRAWER, 1, false)["code"], "may-repeat");
    assert_eq!(rig.retry(DRAWER, 1, true)["reply"], "sent");
}

#[test]
fn a_message_cut_off_by_a_restart_can_be_sent_again_afterwards() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    rig.events([rig.act("make install")]);
    let thread = rig.thread.clone();
    drop(rig);
    let mut rig = Rig::reopen(&dir, &thread);
    let turns = rig.turns();
    assert_eq!(turns[0]["state"], "interrupted");
    assert!(turns[0]["retry"]["ask"].as_str().unwrap().contains("make install"));
    assert_eq!(rig.retry(DRAWER, 1, false)["code"], "may-repeat");
    assert_eq!(rig.retry(DRAWER, 1, true)["turn"], 2);
}

#[test]
fn a_failure_and_its_cause_outlast_lever() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    rig.fail(1, Failure::new("Please run /login", Some(FailureCause::NotSignedIn)));
    let thread = rig.thread.clone();
    drop(rig);
    let mut rig = Rig::reopen(&dir, &thread);
    let turns = rig.turns();
    assert_eq!(turns[0]["failure"]["cause"], "not-signed-in");
    assert_eq!(turns[0]["failure"]["instance"], "fake");
    assert_eq!(turns[0]["error"], "Please run /login");
    assert_eq!(rig.retry(PERSON, 1, false)["reply"], "sent");
}

#[test]
fn an_unknown_cause_keeps_the_harness_message_alone() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    let failed = rig.fail(1, "HTTP 401 while the network was unreachable".into());
    assert_eq!(failed["message"], "HTTP 401 while the network was unreachable");
    assert!(failed.get("failure").is_none(), "{failed}");
    assert_eq!(failed["retry"], json!({}));
}

#[test]
fn messages_waiting_behind_an_interrupted_turn_follow_the_retried_one_in_order() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    rig.handle.set_decline_steer(true);
    let thread = rig.thread.clone();
    for text in ["then list it", "then check it"] {
        let send = json!({"op":"send","thread":thread,"text":text});
        let outcome = rig.svc.handle_request(PERSON, true, false, &send, &mut rig.log);
        if let Some(reply) = outcome.reply {
            assert_eq!(reply["reply"], "queued", "{reply}");
        }
    }
    drop(rig);
    let mut rig = Rig::reopen(&dir, &thread);
    let held = waiting(&rig.turns());
    assert!(!held.is_empty());
    let sent = rig.retry(DRAWER, 1, true);
    assert_eq!((&sent["reply"], &sent["turn"]), (&json!("sent"), &json!(2)), "{sent}");
    assert_eq!(rig.turns()[1]["message"], "Find the backup");
    assert_eq!(waiting(&rig.turns()), held);
    drive_init_and_session(&mut rig.svc, &rig.handle, &mut rig.log, &thread, "s-2", "full-access");
    finish_turn(&mut rig.svc, &rig.handle, &mut rig.log, &thread, 2);
    assert_eq!(rig.turns()[2]["message"], held[0]);
}

#[test]
fn retry_belongs_to_the_newest_failed_message_of_the_person() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    assert_eq!(rig.retry(PERSON, 1, true)["code"], "refused");
    finish_turn(&mut rig.svc, &rig.handle, &mut rig.log, &rig.thread.clone(), 1);
    assert_eq!(rig.retry(PERSON, 1, true)["code"], "refused");
    let thread = rig.thread.clone();
    let next = json!({"op":"send","thread":thread,"text":"List it"});
    assert_eq!(rig.ask(PERSON, &next)["turn"], 2);
    rig.fail(2, unreachable());
    assert_eq!(rig.retry(PERSON, 1, true)["code"], "refused");
    assert_eq!(rig.retry(PERSON, 7, true)["code"], "refused");
    let mixed = json!({"op":"send","thread":thread,"text":"New words","retry":{"turn":2}});
    assert_eq!(rig.ask(PERSON, &mixed)["code"], "invalid-request");
    let nowhere = json!({"op":"send","text":"","retry":{"turn":2}});
    assert_eq!(rig.ask(PERSON, &nowhere)["code"], "refused");
    assert_eq!(rig.retry(PERSON, 2, false)["turn"], 3);
}

#[test]
fn a_stopped_turn_is_not_offered_again() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    let thread = rig.thread.clone();
    assert_eq!(rig.ask(PERSON, &json!({"op":"stop","thread":thread}))["reply"], "ok");
    rig.events([HarnessEvent::PromptFinished {
        thread_id: thread,
        turn: 1,
        outcome: TurnOutcome::Stopped,
    }]);
    assert!(rig.turns()[0].get("retry").is_none());
    assert_eq!(rig.retry(PERSON, 1, true)["code"], "refused");
}

#[test]
fn retry_keeps_the_model_the_person_chose_after_the_failure_and_changes_nothing_itself() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    rig.fail(1, Failure::new("No such Model", Some(FailureCause::ModelUnavailable)));
    let thread = rig.thread.clone();
    let chosen = |rig: &mut Rig| {
        let record = rig.ask(PERSON, &json!({"op":"resume","thread":thread}));
        (
            record["model"].clone(),
            record["instance"].clone(),
            record["mode"].clone(),
        )
    };
    let choose = json!({"op":"set-model","thread":thread,"model":"another"});
    let outcome = rig.svc.handle_request(PERSON, true, false, &choose, &mut rig.log);
    assert!(outcome.reply.is_none_or(|reply| reply["reply"] != "error"));
    rig.events([HarnessEvent::ModelSet {
        thread_id: thread.clone(),
        turn: None,
        model: "another".into(),
        catalog: None,
    }]);
    let before = chosen(&mut rig);
    assert_eq!(before.0, "another");
    assert_eq!(rig.retry(DRAWER, 1, false)["reply"], "sent");
    assert_eq!(chosen(&mut rig), before);
}

#[test]
fn browsing_reading_searching_and_drafting_wait_on_no_harness() {
    let dir = TempDir::new();
    let folder = dir.0.join("Books");
    std::fs::create_dir(&folder).unwrap();
    let mut rig = Rig::new(&dir);
    rig.events([HarnessEvent::TextChunk {
        thread_id: rig.thread.clone(),
        text: "The backup is in the attic".into(),
    }]);
    let thread = rig.thread.clone();
    drop(rig);
    let mut rig = Rig::reopen(&dir, &thread);
    let settle = |rig: &mut Rig, request: Value| {
        let outcome = rig.svc.handle_request(DRAWER, false, false, &request, &mut rig.log);
        outcome.reply.unwrap_or_else(|| {
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            loop {
                let replies = rig.svc.on_wake(&mut rig.log).replies;
                if let Some(reply) = replies.into_iter().find(|reply| reply.peer_id == DRAWER) {
                    return reply.message;
                }
                assert!(std::time::Instant::now() < deadline, "no answer to {request}");
                std::thread::sleep(Duration::from_millis(1));
            }
        })
    };
    let opened = settle(&mut rig, json!({"op":"open-project","path":folder}));
    assert_eq!(opened["reply"], "project-saved", "{opened}");
    let listed = settle(&mut rig, json!({"op":"list","watch":true}));
    assert_eq!(listed["threads"][0]["thread"], json!(thread), "{listed}");
    let read = settle(&mut rig, json!({"op":"resume","thread":thread}));
    assert_eq!(read["turns"][0]["answer"], "The backup is in the attic");
    let found = settle(&mut rig, json!({"op":"search-history","request":1,"text":"attic"}));
    assert!(found.to_string().contains("attic"), "{found}");
    let draft = settle(
        &mut rig,
        json!({"op":"resolve-draft","key":"0123456789abcdef0123456789abcdef"}),
    );
    assert_eq!(draft["reply"], "draft-resolved", "{draft}");
    assert_eq!(rig.handle.spawns(), 0, "none of it starts a harness");
}

#[test]
fn presses_that_wait_on_the_same_folder_check_still_send_the_message_once() {
    let dir = TempDir::new();
    let books = TempDir::new();
    let folder = &books.0;
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let open = json!({"op":"open-project","path":folder});
    assert!(svc.handle_request(PERSON, true, false, &open, &mut log).reply.is_none());
    let project = project_reply(&mut svc, &mut log, PERSON)["project"].clone();
    let send = json!({"op":"send","text":"Read it","cwd":folder,"project":project});
    assert!(svc.handle_request(PERSON, true, false, &send, &mut log).reply.is_none());
    let thread = project_reply(&mut svc, &mut log, PERSON)["thread"]
        .as_str()
        .unwrap()
        .to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "s-1", "ask-first");
    wait_for_project_prompt(&mut svc, &handle, &mut log, &thread, 1);
    let mut rig = Rig {
        svc,
        handle,
        log,
        thread,
    };
    assert_eq!(rig.fail(1, unreachable())["retry"], json!({}));
    assert_eq!(
        rig.retry(DRAWER, 1, false)["code"],
        "may-repeat",
        "what the turn changed is not known yet"
    );
    let compared = |rig: &mut Rig| {
        let effects = rig.svc.on_wake(&mut rig.log);
        effects
            .broadcasts
            .iter()
            .any(|sent| sent.message["event"] == "turn-changes")
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !compared(&mut rig) {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(rig.turns()[0]["retry"], json!({}), "{}", rig.turns()[0]);
    let retry = json!({"op":"send","thread":rig.thread,"text":"","retry":{"turn":1}});
    for peer in [PERSON, DRAWER] {
        let outcome = rig
            .svc
            .handle_request(peer, peer == PERSON, false, &retry, &mut rig.log);
        assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
    }
    let mut replies = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while replies.len() < 2 {
        let effects = rig.svc.on_wake(&mut rig.log);
        replies.extend(effects.replies.into_iter().map(|reply| reply.message));
        assert!(std::time::Instant::now() < deadline, "{replies:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
    let sent = replies.iter().filter(|reply| reply["reply"] == "sent").count();
    let refused = replies.iter().filter(|reply| reply["code"] == "refused").count();
    assert_eq!((sent, refused), (1, 1), "{replies:?}");
    assert_eq!(rig.turns().len(), 2);
}

fn refuse_acts(dir: &TempDir) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
    db.execute_batch("CREATE TRIGGER refuse BEFORE INSERT ON acts BEGIN SELECT RAISE(ABORT, 'full'); END;")
        .unwrap();
    db
}

#[test]
fn a_turn_lever_could_not_save_asks_before_it_repeats_even_after_a_restart() {
    let missing = "The record of this turn may be incomplete, so some of its work may have run. Retry may repeat it.";
    for (outcome, lost_end) in [
        (TurnOutcome::Done, false),
        (TurnOutcome::Failed(unreachable()), false),
        (TurnOutcome::Failed(unreachable()), true),
    ] {
        let dir = TempDir::new();
        let mut rig = Rig::new(&dir);
        let db = refuse_acts(&dir);
        rig.events([rig.act("make install")]);
        db.execute_batch("DROP TRIGGER refuse;").unwrap();
        if lost_end {
            db.execute_batch("CREATE TRIGGER refuse BEFORE UPDATE ON turns BEGIN SELECT RAISE(ABORT, 'full'); END;")
                .unwrap();
        }
        let finished = HarnessEvent::PromptFinished {
            thread_id: rig.thread.clone(),
            turn: 1,
            outcome,
        };
        let events = rig.events([finished]);
        let failed = events.iter().find(|event| event["event"] == "failed").unwrap();
        assert_eq!(failed["retry"], json!({"ask":missing}), "{failed}");
        assert_eq!(rig.turns()[0]["retry"], json!({"ask":missing}));
        assert_eq!(rig.retry(DRAWER, 1, false)["code"], "may-repeat");
        if lost_end {
            db.execute_batch("DROP TRIGGER refuse;").unwrap();
            rig.svc.on_wake(&mut rig.log);
        }
        let thread = rig.thread.clone();
        drop(rig);
        let mut rig = Rig::reopen(&dir, &thread);
        let turns = rig.turns();
        assert_eq!(turns[0]["state"], "failed");
        assert_eq!(turns[0]["retry"], json!({"ask":missing}));
        assert_eq!(rig.retry(DRAWER, 1, false)["code"], "may-repeat");
        assert_eq!(rig.retry(DRAWER, 1, true)["reply"], "sent");
    }
}

#[test]
fn a_message_another_agent_wrote_stays_its_own_when_the_person_retries_it() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    rig.fail(1, unreachable());
    let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
    db.execute("UPDATE turns SET origin='launch',sent_by=41", []).unwrap();
    let request = json!({"op":"send","thread":rig.thread,"text":"","retry":{"turn":1}});
    let sent = rig.svc.handle_request(PERSON, true, false, &request, &mut rig.log);
    assert_eq!(sent.reply.unwrap()["reply"], "sent");
    let said = sent.broadcasts.iter().map(|sent| &sent.message);
    let origins: Vec<&Value> = said
        .filter(|message| message["event"] == "message")
        .map(|message| &message["origin"])
        .collect();
    assert_eq!(origins, ["launch"]);
    let turns = rig.turns();
    assert_eq!(turns[1]["message"], "Find the backup");
    assert_eq!(turns[1]["origin"], "launch");
    let sender = db.query_row("SELECT sent_by FROM turns WHERE turn_number=2", [], |row| {
        row.get::<_, i64>(0)
    });
    assert_eq!(sender.unwrap(), 41, "a Side does not send it a second time");
}

#[test]
fn only_a_program_that_cannot_be_executed_counts_as_missing() {
    for (error, cause) in [
        (HarnessSpawnError::Missing("not there".into()), json!("harness-missing")),
        (HarnessSpawnError::Harness("settings too long".into()), Value::Null),
    ] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        let words = error.to_string();
        handle.fail_next_start(error);
        let send = json!({"op":"send","text":"Find the backup"});
        let outcome = svc.handle_request(PERSON, true, false, &send, &mut log);
        let failed = outcome.broadcasts.iter().map(|sent| &sent.message);
        let failed = failed.into_iter().find(|event| event["event"] == "failed").unwrap();
        assert_eq!(failed["message"], words);
        assert_eq!(failed["failure"]["cause"], cause, "{failed}");
        assert_eq!(failed["retry"], json!({}));
    }
}

fn waiting(turns: &[Value]) -> Vec<String> {
    let queued = turns.iter().filter_map(|turn| turn["queued"].as_array().cloned());
    queued
        .flatten()
        .filter(|message| message["state"] == "queued")
        .map(|message| message["text"].as_str().unwrap().to_owned())
        .collect()
}

fn queue_two(rig: &mut Rig) {
    rig.handle.set_decline_steer(true);
    for text in ["then list it", "then check it"] {
        let send = json!({"op":"send","thread":rig.thread,"text":text});
        rig.svc.handle_request(PERSON, true, false, &send, &mut rig.log);
        rig.svc.on_harness_readable(&mut rig.log);
    }
    assert_eq!(waiting(&rig.turns()), ["then list it", "then check it"]);
}

fn messages(rig: &mut Rig) -> Vec<String> {
    let turns = rig.turns();
    turns
        .iter()
        .map(|turn| turn["message"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn what_waits_behind_a_dead_connection_lets_retry_go_first_and_follows_in_order() {
    for cause in [
        FailureCause::Unreachable,
        FailureCause::NotSignedIn,
        FailureCause::UsageLimit,
        FailureCause::HarnessMissing,
    ] {
        let dir = TempDir::new();
        let mut rig = Rig::new(&dir);
        queue_two(&mut rig);
        rig.fail(1, Failure::new("ECONNREFUSED", Some(cause.clone())));
        rig.svc.on_wake(&mut rig.log);
        assert_eq!(messages(&mut rig), ["Find the backup"], "{cause:?}");
        let thread = rig.thread.clone();
        drop(rig);
        let mut rig = Rig::reopen(&dir, &thread);
        rig.svc.on_wake(&mut rig.log);
        assert_eq!(waiting(&rig.turns()), ["then list it", "then check it"], "{cause:?}");
        assert_eq!(rig.retry(DRAWER, 1, false)["turn"], 2, "{cause:?}");
        drive_init_and_session(&mut rig.svc, &rig.handle, &mut rig.log, &thread, "s-2", "full-access");
        rig.fail(2, unreachable());
        rig.svc.on_wake(&mut rig.log);
        assert_eq!(messages(&mut rig).len(), 2, "they wait again after the same trouble");
        assert_eq!(rig.retry(DRAWER, 2, false)["turn"], 3);
        for turn in 3..=5 {
            finish_turn(&mut rig.svc, &rig.handle, &mut rig.log, &thread, turn);
        }
        assert_eq!(
            messages(&mut rig)[2..],
            ["Find the backup", "then list it", "then check it"]
        );
    }
}

#[test]
fn a_new_message_lets_the_waiting_ones_go_and_any_other_failure_never_holds_them() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    queue_two(&mut rig);
    rig.fail(1, unreachable());
    let next = json!({"op":"send","thread":rig.thread,"text":"then stop"});
    let queued = rig.svc.handle_request(PERSON, true, false, &next, &mut rig.log);
    assert_eq!(queued.reply.unwrap()["reply"], "queued");
    assert_eq!(messages(&mut rig), ["Find the backup", "then list it"]);

    for failure in [
        "It broke".into(),
        Failure::new("No such Model", Some(FailureCause::ModelUnavailable)),
    ] {
        let dir = TempDir::new();
        let mut rig = Rig::new(&dir);
        queue_two(&mut rig);
        rig.fail(1, failure);
        assert_eq!(messages(&mut rig), ["Find the backup", "then list it"]);
    }
}

#[test]
fn a_message_the_harness_had_yet_to_take_waits_with_the_rest() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    let send = json!({"op":"send","thread":rig.thread,"text":"then list it"});
    let outcome = rig.svc.handle_request(PERSON, true, false, &send, &mut rig.log);
    assert_eq!(outcome.reply.unwrap()["state"], "steering");
    rig.fail(1, unreachable());
    let steer = rig
        .handle
        .take_calls()
        .into_iter()
        .find_map(|call| match call {
            RecordedCall::Steer { steer, .. } => Some(steer),
            _ => None,
        })
        .unwrap();
    rig.events([HarnessEvent::SteerAnswered {
        steer,
        taken: Err("The turn is over.".into()),
    }]);
    rig.svc.on_wake(&mut rig.log);
    let turns = rig.turns();
    assert_eq!(turns.len(), 1, "{turns:?}");
    assert_eq!(waiting(&turns), ["then list it"]);
}

#[test]
fn an_assignment_without_a_retry_never_holds_what_waits_behind_it() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
    db.execute("UPDATE turns SET origin='assignment'", []).unwrap();
    queue_two(&mut rig);
    rig.fail(1, unreachable());
    assert_eq!(messages(&mut rig).len(), 2);
    let failed = rig.fail(2, unreachable());
    assert_eq!(failed["retry"], json!({}));
    rig.svc.on_wake(&mut rig.log);
    assert_eq!(
        waiting(&rig.turns()),
        ["then check it"],
        "the person's own turn holds them"
    );
}

#[test]
fn a_retry_carries_nothing_but_the_thread_and_the_turn() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    rig.fail(1, unreachable());
    let start = json!({"instance":null});
    for (field, value) in [
        ("text", json!("New words")),
        ("images", json!([{"mime_type":"image/png","data_base64":"AA=="}])),
        ("documents", json!([{"path":"/tmp/a","name":"a"}])),
        ("delegate", json!({"name":"other"})),
        ("shares", json!([{"kind":"clipboard"}])),
        ("instance", json!("fake")),
        ("model", json!("another")),
        ("effort", json!("high")),
        ("mode", json!("plan")),
        ("switches", json!({"fast":true})),
        ("cwd", json!("/tmp")),
        ("project", json!("p-1")),
        ("draft_key", json!("0123456789abcdef0123456789abcdef")),
        ("expected_start", start),
        ("a_later_field", json!(true)),
    ] {
        let mut request = json!({"op":"send","thread":rig.thread,"text":"","retry":{"turn":1,"repeat":true}});
        request[field] = value;
        let refused = rig.ask(PERSON, &request);
        assert_eq!(refused["code"], "invalid-request", "{field}: {refused}");
        assert!(
            refused["message"].as_str().unwrap().contains(&format!("`{field}`")),
            "{refused}"
        );
    }
    assert_eq!(rig.turns().len(), 1);
    let empty =
        json!({"op":"send","thread":rig.thread,"text":"","images":[],"shares":[],"model":null,"retry":{"turn":1}});
    assert_eq!(rig.ask(PERSON, &empty)["reply"], "sent");
}

#[test]
fn a_turn_whose_record_is_incomplete_asks_before_it_repeats() {
    for state in ["failed", "interrupted"] {
        let dir = TempDir::new();
        let mut rig = Rig::new(&dir);
        rig.fail(1, unreachable());
        let thread = rig.thread.clone();
        drop(rig);
        let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
        db.execute_batch(&format!("UPDATE turns SET state='{state}',incomplete=1,failure=NULL;"))
            .unwrap();
        drop(db);
        let mut rig = Rig::reopen(&dir, &thread);
        assert!(rig.turns()[0]["retry"]["ask"].is_string(), "{state}");
        assert_eq!(rig.retry(DRAWER, 1, false)["code"], "may-repeat");
        assert_eq!(rig.retry(DRAWER, 1, true)["turn"], 2);
        drive_init_and_session(&mut rig.svc, &rig.handle, &mut rig.log, &thread, "s-2", "full-access");
        rig.fail(2, unreachable());
        drop(rig);
        let mut rig = Rig::reopen(&dir, &thread);
        assert_eq!(
            rig.turns()[1]["retry"],
            json!({}),
            "a turn with a whole record is judged by it"
        );
    }
}

#[test]
fn a_turn_with_shares_says_that_retry_leaves_them_out() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
    db.execute(
        "UPDATE turns SET shares=?1",
        [json!([{"kind":"clipboard","mime":"text/plain","bytes":4,"timestamp":1}]).to_string()],
    )
    .unwrap();
    let failed = rig.fail(1, unreachable());
    assert_eq!(failed["retry"], json!({"leaves_out_shares":true}), "{failed}");
    assert_eq!(rig.retry(DRAWER, 1, false)["reply"], "sent");
    let turns = rig.turns();
    assert!(turns[1].get("shares").is_none(), "{}", turns[1]);
}

#[test]
fn files_that_changed_during_the_turn_are_asked_about() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let books = TempDir::new();
    let folder = &books.0;
    let open = json!({"op":"open-project","path":folder});
    assert!(svc.handle_request(PERSON, true, false, &open, &mut log).reply.is_none());
    let project = project_reply(&mut svc, &mut log, PERSON)["project"].clone();
    let send = json!({"op":"send","text":"Write it","cwd":folder,"project":project});
    assert!(svc.handle_request(PERSON, true, false, &send, &mut log).reply.is_none());
    let sent = project_reply(&mut svc, &mut log, PERSON);
    let thread = sent["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "s-1", "ask-first");
    wait_for_project_prompt(&mut svc, &handle, &mut log, &thread, 1);
    std::fs::write(folder.join("chapter.txt"), "One").unwrap();
    let mut rig = Rig {
        svc,
        handle,
        log,
        thread,
    };
    rig.fail(1, unreachable());
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while rig.turns()[0]["changes"]["files"] != 1 {
        rig.svc.on_wake(&mut rig.log);
        assert!(std::time::Instant::now() < deadline, "{}", rig.turns()[0]);
        std::thread::sleep(Duration::from_millis(1));
    }
    let ask = rig.turns()[0]["retry"]["ask"].clone();
    assert!(
        ask.as_str().unwrap().starts_with("Files changed during this turn"),
        "{ask}"
    );
    assert_eq!(rig.retry(DRAWER, 1, false)["message"], ask);
}

#[test]
fn a_request_the_person_answered_is_asked_about_though_no_act_followed() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    let request = |handle, call: &str, title: &str| HarnessEvent::PermissionRequested {
        thread_id: rig.thread.clone(),
        harness_subagent_id: None,
        subagent_title: None,
        handle,
        harness_call_id: call.into(),
        kind: Some("command".into()),
        title: title.into(),
        detail: None,
        path: None,
        answers: vec![("once".into(), "Allow once".into())],
        questions: Vec::new(),
    };
    let asked = [request(1, "call-1", "Deploy it")];
    let events = rig.events(asked);
    let id = events
        .iter()
        .find(|event| event["event"] == "request")
        .unwrap_or_else(|| panic!("{events:?}"))["request"]
        .clone();
    let answer = json!({"op":"answer","thread":rig.thread,"request":id,"answer":"once"});
    let answered = rig.ask(PERSON, &answer);
    assert_eq!(answered["reply"], "ok", "{answered}");
    let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
    db.execute("DELETE FROM acts", []).unwrap();
    let failed = rig.fail(1, unreachable());
    let ask = failed["retry"]["ask"].as_str().unwrap_or_else(|| panic!("{failed}"));
    assert!(ask.starts_with("You answered “Deploy it” in this turn"), "{ask}");
}

#[test]
fn a_retried_file_wait_ignores_its_own_edits_even_after_restart() {
    for (restart, edit_before) in [(false, false), (true, false), (false, true)] {
        let dir = TempDir::new();
        let project = dir.0.join("project");
        std::fs::create_dir(&project).unwrap();
        let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
        let thread = set_wait_between_turns(
            &mut svc,
            &handle,
            &mut log,
            &project,
            json!({"on":"file_changed","path":"result","repeat":true}),
        );
        let path = project.join("result");
        std::fs::write(&path, "ready").unwrap();
        svc.frames_on_wait_fds_ready();
        svc.on_wake(&mut log);
        let mut rig = Rig {
            svc,
            handle,
            log,
            thread: thread.clone(),
        };
        assert_eq!(rig.turns()[1]["origin"], "wait");
        rig.fail(2, unreachable());
        if restart {
            drop(rig);
            rig = Rig::reopen(&dir, &thread);
        }
        if edit_before {
            std::fs::write(&path, "outside edit").unwrap();
            rig.svc.frames_on_wait_fds_ready();
        }
        assert_eq!(rig.retry(PERSON, 2, true)["turn"], 3);
        if restart {
            drive_init_and_session(&mut rig.svc, &rig.handle, &mut rig.log, &thread, "watch", "full-access");
        }
        std::fs::write(&path, "our edit").unwrap();
        rig.svc.frames_on_wait_fds_ready();
        rig.svc.on_wake(&mut rig.log);
        let waits = json!({"op":"waits","thread":thread});
        let wait = &rig.ask(PERSON, &waits)["waits"][0];
        assert_eq!(wait["turns"], 1);
        assert_eq!(wait["came"] == true, edit_before, "{wait}");
        finish_turn(&mut rig.svc, &rig.handle, &mut rig.log, &thread, 3);
        std::fs::write(&path, "another edit").unwrap();
        rig.svc.frames_on_wait_fds_ready();
        rig.svc.on_wake(&mut rig.log);
        assert_eq!(rig.ask(PERSON, &waits)["waits"][0]["came"], true);
    }
}

#[test]
fn retry_sends_the_waits_note_and_event_only_on_request_and_leaves_the_schedule_alone() {
    for (repeat, interrupted) in [(false, false), (true, true)] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
        let mut wait = json!({"on":"time","in_minutes":60,"note":"Check the backup."});
        if repeat {
            wait["every_minutes"] = json!(30);
        }
        let thread = set_wait_between_turns(&mut svc, &handle, &mut log, &dir.0, wait);
        drop(svc);
        let db = rusqlite::Connection::open(path).unwrap();
        let due = unix_now() - 1;
        assert_eq!(db.execute("UPDATE waits SET next_at=?1", [due]).unwrap(), 1);
        let mut rig = Rig::reopen(&dir, &thread);
        rig.svc.on_wake(&mut rig.log);
        drive_init_and_session(&mut rig.svc, &rig.handle, &mut rig.log, &thread, "watch", "full-access");
        let prompt = rig.turns()[1]["message"].as_str().unwrap().to_owned();
        assert!(prompt.starts_with("Check the backup.\n\n[A wait you set came: "));
        assert!(prompt.contains(r#""event":"time""#));
        assert_eq!(rig.prompts(), [(2, prompt.clone())]);
        let waits = json!({"op":"waits","thread":thread});
        let schedule = rig.ask(PERSON, &waits)["waits"].clone();
        if repeat {
            assert_eq!(schedule[0]["next"], due + 1800);
            assert_eq!(schedule[0]["turns"], 1);
        } else {
            assert_eq!(schedule, json!([]));
        }

        let ended = if interrupted {
            rig.events([HarnessEvent::Exited])
                .into_iter()
                .find(|event| event["event"] == "interrupted")
                .unwrap()
        } else {
            rig.fail(2, Failure::new("Please sign in", Some(FailureCause::NotSignedIn)))
        };
        assert!(ended["retry"].is_object(), "{ended}");
        drop(rig);
        let mut rig = Rig::reopen(&dir, &thread);
        rig.svc.on_wake(&mut rig.log);
        assert_eq!(rig.handle.spawns(), 0);
        assert_eq!(rig.turns()[1]["retry"], ended["retry"]);
        if interrupted {
            assert!(ended["retry"]["ask"].as_str().unwrap().contains("cut off"));
            assert_eq!(rig.retry(DRAWER, 2, false)["code"], "may-repeat");
            assert_eq!(rig.turns().len(), 2);
        }
        assert_eq!(rig.retry(DRAWER, 2, interrupted)["turn"], 3);
        drive_init_and_session(&mut rig.svc, &rig.handle, &mut rig.log, &thread, "watch", "full-access");
        assert_eq!(rig.prompts(), [(3, prompt)]);
        assert_eq!(rig.turns()[2]["origin"], "wait");
        assert_eq!(latest_author(&db, &thread), (3, false));
        assert_eq!(rig.retry(PERSON, 2, true)["code"], "refused");
        rig.fail(3, unreachable());
        rig.svc.on_wake(&mut rig.log);
        assert_eq!(rig.ask(PERSON, &waits)["waits"], schedule);
        assert_eq!(rig.turns().len(), 3);
        assert!(rig.prompts().is_empty());
    }
}

fn saved_wait(dir: &TempDir, thread: &str, due: i64) {
    crowbar_lever::store::Store::open(&dir.0.join("lever.db"), unix_now())
        .unwrap()
        .insert_wait(&crowbar_lever::store::WaitRecord {
            id: "w-0123456789ac".into(),
            thread_id: thread.to_owned(),
            kind: "time".into(),
            spec: r#"{"every":null,"note":"Check the backup."}"#.into(),
            what: "The hour".into(),
            repeat: false,
            held: None,
            held_at: None,
            lifted_at: None,
            next_at: Some(due),
            pending: None,
            fired: Vec::new(),
            turns: 0,
            created_at: unix_now(),
        })
        .unwrap();
}

#[test]
fn a_wait_that_comes_due_goes_after_what_waits_for_retry_and_at_once_when_nothing_does() {
    for queued in [false, true] {
        let dir = TempDir::new();
        let mut rig = Rig::new(&dir);
        if queued {
            queue_two(&mut rig);
        }
        rig.fail(1, unreachable());
        let thread = rig.thread.clone();
        drop(rig);
        let due = unix_now() - 1;
        saved_wait(&dir, &thread, due);
        let mut rig = Rig::reopen(&dir, &thread);
        rig.svc.on_wake(&mut rig.log);
        if !queued {
            assert_eq!(
                rig.turns()[1]["origin"],
                "wait",
                "the person set it to run without them"
            );
            assert!(
                rig.turns()[1]["message"]
                    .as_str()
                    .unwrap()
                    .starts_with("Check the backup.\n\n[A wait you set came: At ")
            );
            let timing: serde_json::Value =
                serde_json::from_str(rig.turns()[1]["message"].as_str().unwrap().lines().nth(3).unwrap()).unwrap();
            assert_eq!(timing["at"], due);
            assert_eq!(timing["event"], "time");
            let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
            assert_eq!(latest_author(&db, &thread), (2, false));
            continue;
        }
        assert_eq!(rig.turns().len(), 1);
        assert_eq!(rig.retry(DRAWER, 1, false)["turn"], 2);
        drive_init_and_session(&mut rig.svc, &rig.handle, &mut rig.log, &thread, "s-2", "full-access");
        for turn in 2..=4 {
            finish_turn(&mut rig.svc, &rig.handle, &mut rig.log, &thread, turn);
            rig.svc.on_wake(&mut rig.log);
        }
        let turns = rig.turns();
        assert_eq!(turns.len(), 5, "{turns:?}");
        assert_eq!(turns[4]["origin"], "wait");
        assert_eq!(
            messages(&mut rig)[1..4],
            ["Find the backup", "then list it", "then check it"]
        );
    }
}

#[test]
fn retry_does_not_tell_the_person_they_sent_another_threads_steer() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    let sender = json!({"thread":"index","turn":4,"title":"Index"});
    rusqlite::Connection::open(dir.0.join("lever.db"))
        .unwrap()
        .execute(
            "INSERT INTO steers(thread_id,turn_number,text,at,seq,created_at,sender)
         VALUES (?1,1,'Include July.',0,1,13,?2)",
            rusqlite::params![rig.thread, sender.to_string()],
        )
        .unwrap();
    let failed = rig.fail(1, unreachable());
    assert_eq!(
        failed["retry"]["ask"],
        "This turn had taken later messages. Only its first message is sent again."
    );
    assert_eq!(rig.turns()[0]["retry"], failed["retry"]);
}

pub(super) fn account_limit(reset: Option<i64>) -> Failure {
    Failure {
        resets_at: reset,
        ..Failure::new("Out of requests on this plan", Some(FailureCause::UsageLimit))
    }
}

pub(super) fn at_reset(thread: &str, turn: u64, at: i64) -> Value {
    json!({"op":"send","thread":thread,"retry":{"turn":turn,"at":at}})
}

pub(super) fn reset_passed(dir: &TempDir) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
    make_retry_due(&db);
    db
}

pub(super) fn make_retry_due(db: &rusqlite::Connection) {
    let due = unix_now() - 1;
    assert_eq!(
        db.execute(
            "UPDATE waits SET next_at=?1,spec=json_set(spec,'$.retry.retry.at',?1)
             WHERE json_type(spec,'$.retry')='object'",
            [due]
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.execute(
            "UPDATE turns SET failure=json_set(failure,'$.resets_at',?1)
             WHERE (thread_id,turn_number) IN (
               SELECT thread_id,json_extract(spec,'$.retry.retry.turn') FROM waits WHERE retry_after_stop IS NOT NULL
             )",
            [due]
        )
        .unwrap(),
        1
    );
}

#[test]
fn usage_limit_recovery_discards_a_retry_superseded_just_before_shutdown() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    let thread = rig.thread.clone();
    let at = unix_now() + 3600;
    rig.fail(1, account_limit(Some(at)));
    assert_eq!(rig.ask(PERSON, &at_reset(&thread, 1, at))["reply"], "ok");
    drop(rig);
    let store = crowbar_lever::store::Store::open(&dir.0.join("lever.db"), unix_now()).unwrap();
    assert_eq!(
        store
            .begin_harness_turn(&thread, "Scheduled review", unix_now())
            .unwrap(),
        2
    );
    drop(store);
    let mut rig = Rig::reopen(&dir, &thread);
    rig.wake();
    assert_eq!(
        rig.ask(PERSON, &json!({"op":"waits","thread":thread}))["waits"],
        json!([])
    );
    assert_eq!(rig.handle.spawns(), 0);
}

#[test]
fn usage_limit_an_ordinary_wait_supersedes_the_reset_and_can_choose_its_own() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    let thread = rig.thread.clone();
    let at = unix_now() + 3600;
    rig.fail(1, account_limit(Some(at)));
    assert_eq!(rig.ask(DRAWER, &at_reset(&thread, 1, at))["reply"], "ok");
    let waits = json!({"op":"waits","thread":thread});
    let first = rig.ask(PERSON, &waits)["waits"][0].clone();
    drop(rig);
    saved_wait(&dir, &thread, unix_now() - 1);
    let mut rig = Rig::reopen(&dir, &thread);
    let wake = rig.wake();
    assert_eq!(rig.turns()[1]["origin"], "wait");
    drive_init_and_session(&mut rig.svc, &rig.handle, &mut rig.log, &thread, "watch", "full-access");
    let message = rig.prompts().pop().unwrap().1;
    assert!(message.starts_with("Check the backup."));
    let next = at + 3600;
    let end = rig.fail(2, account_limit(Some(next)));
    assert!(end["retry"].is_object(), "{end}");
    let reply = rig.ask(PERSON, &at_reset(&thread, 2, next));
    assert_eq!(reply["reply"], "ok", "{reply}");
    assert!(wake.broadcasts.iter().any(|event| {
        event.message["event"] == "wait"
            && event.message["state"] == "ended"
            && event.message["why"] == "superseded"
            && event.message["wait"]["wait"] == first["wait"]
    }));
    let listed = rig.ask(PERSON, &waits);
    assert_eq!(listed["waits"].as_array().unwrap().len(), 1);
    assert_eq!(listed["waits"][0]["retry_turn"], 2);
    drop(rig);
    drop(reset_passed(&dir));
    let mut rig = Rig::reopen(&dir, &thread);
    rig.wake();
    drive_init_and_session(&mut rig.svc, &rig.handle, &mut rig.log, &thread, "again", "full-access");
    assert_eq!(rig.prompts(), [(3, message)]);
    assert_eq!(rig.ask(PERSON, &waits)["waits"], json!([]));
}

#[test]
fn usage_limit_reset_resends_the_same_message_once_after_restart_before_queued_work() {
    let dir = TempDir::new();
    let mut rig = Rig::sending(
        &dir,
        json!({
            "op":"send", "text":"> Find the backup\n\nPlease /review", "has_quotes":true, "mode":"full-access",
            "images":[{"mime_type":"image/png","data_base64":diagram_png(),"label":"diagram.png"}],
        }),
    );
    let thread = rig.thread.clone();
    queue_two(&mut rig);
    let at = unix_now() + 3600;
    let failed = rig.fail(1, account_limit(Some(at)));
    assert_eq!(failed["failure"]["resets_at"], at);
    let send = at_reset(&thread, 1, at);
    let waits = json!({"op":"waits","thread":thread});
    assert_eq!(rig.ask(DRAWER, &send)["reply"], "ok");
    assert_eq!(rig.ask(PERSON, &send)["code"], "refused");
    let wait = rig.ask(PERSON, &waits)["waits"][0].clone();
    assert_eq!(wait["retry_turn"], 1);
    assert_eq!(wait["next"], at);
    assert_ne!(wait["repeat"], true);
    drop(rig);

    let mut rig = Rig::reopen(&dir, &thread);
    rig.wake();
    assert_eq!(rig.ask(PERSON, &waits)["waits"], json!([wait]));
    assert_eq!(rig.handle.spawns(), 0);
    drop(rig);
    let db = reset_passed(&dir);
    let mut rig = Rig::reopen(&dir, &thread);
    let woke = rig.wake();
    assert!(
        woke.broadcasts
            .iter()
            .any(|b| b.message["event"] == "wait" && b.message["state"] == "ended" && b.message["why"] == "came"),
        "{:?}",
        woke.broadcasts.iter().map(|b| &b.message).collect::<Vec<_>>()
    );
    drive_init_and_session(&mut rig.svc, &rig.handle, &mut rig.log, &thread, "again", "full-access");
    assert_eq!(rig.prompts(), [(2, "> Find the backup\n\nPlease /review".to_owned())]);
    let marked: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM turns t JOIN meta m ON m.key='turn_quotes:'||t.id
             WHERE t.thread_id=?1 AND t.turn_number IN (1,2)",
            [&thread],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(marked, 2);
    let turns = rig.turns();
    assert_eq!(turns[1]["images"], turns[0]["images"]);
    assert_eq!(turns[1]["origin"], turns[0]["origin"]);
    assert_eq!(latest_author(&db, &thread), (2, true));
    assert_eq!(rig.ask(PERSON, &waits)["waits"], json!([]));
    let (auth, session) = mcp_credentials(&rig.handle, &thread);
    let call = json!({"op":"mcp-call","auth":auth,"session":session,"meta_session":"again",
        "tool":"list_threads","arguments":{"search":"backup"}});
    let out = rig.svc.handle_request(15, false, true, &call, &mut rig.log);
    let reply = out.reply.unwrap();
    assert_eq!(reply["ok"], false);
    assert!(reply["text"].as_str().unwrap().contains("person started"));
    assert!(out.broadcasts.is_empty());
    let next = unix_now() + 7200;
    let refused = rig.fail(2, account_limit(Some(next)));
    assert_eq!(refused["failure"]["resets_at"], next);
    assert_eq!(refused["retry"], json!({}));
    drop(rig);
    let mut rig = Rig::reopen(&dir, &thread);
    rig.wake();
    assert_eq!(rig.handle.spawns(), 0);
    assert_eq!(waiting(&rig.turns()), ["then list it", "then check it"]);
    assert_eq!(rig.ask(PERSON, &waits)["waits"], json!([]));
    assert_eq!(rig.ask(PERSON, &send)["code"], "refused");
    assert_eq!(rig.ask(PERSON, &at_reset(&thread, 2, next))["reply"], "ok");
}

#[test]
fn a_new_reset_choice_after_stop_all_with_no_wait_runs_once_across_restart() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    let thread = rig.thread.clone();
    let at = unix_now() + 3600;
    rig.fail(1, account_limit(Some(at)));
    let stopped = rig.ask(PERSON, &json!({"op":"stop-all"}));
    assert!(stopped["stopped"].is_array(), "{stopped}");
    let reply = rig.ask(PERSON, &at_reset(&thread, 1, at));
    assert_eq!(reply["reply"], "ok", "{reply}");
    drop(rig);
    drop(reset_passed(&dir));
    let mut rig = Rig::reopen(&dir, &thread);
    rig.wake();
    assert_eq!(
        rig.ask(PERSON, &json!({"op":"waits","thread":thread}))["waits"],
        json!([])
    );
    drive_init_and_session(&mut rig.svc, &rig.handle, &mut rig.log, &thread, "again", "full-access");
    assert_eq!(rig.prompts(), [(2, "Find the backup".to_owned())]);
}

#[test]
fn a_person_can_choose_the_reset_again_after_canceling_a_stopped_retry() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    let thread = rig.thread.clone();
    let at = unix_now() + 3600;
    rig.fail(1, account_limit(Some(at)));
    let send = at_reset(&thread, 1, at);
    assert_eq!(rig.ask(PERSON, &send)["reply"], "ok");
    assert_eq!(rig.ask(DRAWER, &json!({"op":"stop","thread":thread}))["reply"], "ok");
    let waits = json!({"op":"waits","thread":thread});
    let wait = rig.ask(PERSON, &waits)["waits"][0].clone();
    assert_eq!(wait["held"], "stop");
    assert_eq!(
        rig.ask(PERSON, &json!({"op":"end-wait","wait":wait["wait"]}))["reply"],
        "ok"
    );
    let reply = rig.ask(DRAWER, &send);
    assert_eq!(reply["reply"], "ok", "{reply}");
    let pending = rig.ask(PERSON, &waits)["waits"].as_array().unwrap().clone();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0]["next"], at);
    assert!(pending[0]["held"].is_null());
    assert!(rig.prompts().is_empty());
    assert_eq!(rig.ask(DRAWER, &json!({"op":"stop","thread":thread}))["reply"], "ok");
    drop(rig);
    let db = reset_passed(&dir);
    db.execute("UPDATE waits SET held=NULL,held_at=NULL", []).unwrap();
    let mut rig = Rig::reopen(&dir, &thread);
    rig.wake();
    assert_eq!(rig.ask(PERSON, &waits)["waits"][0]["held"], "stop");
    assert_eq!(rig.handle.spawns(), 0);
    assert_eq!(rig.turns().len(), 1);
}

#[test]
fn usage_limit_rescheduled_after_idle_stop_allows_approval_without_granting_person_started_tools() {
    let dir = TempDir::new();
    let mut rig = Rig::sending(&dir, json!({"op":"send","text":"Check the index","mode":"ask-first"}));
    let thread = rig.thread.clone();
    let at = unix_now() + 3600;
    rig.fail(1, account_limit(Some(at)));
    rig.handle.mark_exited(&thread);
    rig.svc.on_wake(&mut rig.log);
    let request = at_reset(&thread, 1, at);
    assert_eq!(rig.ask(PERSON, &request)["reply"], "ok");
    assert!(
        !rig.svc
            .harness_poll_fds()
            .iter()
            .any(|fd| fd.key.thread_id() == Some(&thread))
    );
    assert_eq!(rig.ask(PERSON, &json!({"op":"stop","thread":thread}))["reply"], "ok");
    let wait = rig.ask(PERSON, &json!({"op":"waits","thread":thread}))["waits"][0].clone();
    assert_eq!(wait["held"], "stop", "{wait}");
    assert_eq!(
        rig.ask(PERSON, &json!({"op":"end-wait","wait":wait["wait"]}))["reply"],
        "ok"
    );
    assert_eq!(rig.ask(PERSON, &request)["reply"], "ok");
    drop(reset_passed(&dir));
    rig.wake();
    drive_init_and_session(&mut rig.svc, &rig.handle, &mut rig.log, &thread, "s-1", "ask-first");
    assert_eq!(rig.prompts(), [(2, "Check the index".to_owned())]);
    let (auth, session) = mcp_credentials(&rig.handle, &thread);
    for (tool, arguments) in [
        ("request_thread", json!({"reason":"Check an earlier draft"})),
        (
            "keep_note",
            json!({"kind":"fact","text":"The index is on the last page."}),
        ),
    ] {
        let call = json!({"op":"mcp-call","auth":auth,"session":session,"tool":tool,"arguments":arguments});
        let refused = rig
            .svc
            .handle_request(3, false, true, &call, &mut rig.log)
            .reply
            .unwrap();
        assert_eq!(refused["ok"], false, "{tool} {refused}");
        assert!(
            refused["text"]
                .as_str()
                .unwrap()
                .starts_with("Only the main session of a turn the person started"),
            "{tool} {refused}"
        );
    }
    let events = rig.events([command_request(&thread, 13)]);
    let asked = events
        .iter()
        .find(|event| event["event"] == "request")
        .unwrap_or_else(|| panic!("{events:?} {:?}", rig.handle.calls()));
    assert_eq!(asked["state"], "waiting", "{asked}");
    let answer = json!({"op":"answer","thread":thread,"request":asked["request"],"answer":"once"});
    assert_eq!(rig.ask(PERSON, &answer)["reply"], "ok");
    assert_eq!(permission_answers(&rig.handle), [(13, Some("once".into()))]);
    let wait = json!({"op":"mcp-call","auth":auth,"session":session,"tool":"set_wait",
        "arguments":{"on":"time","at":unix_now()+7200,"note":"Check for updates."}});
    let kept = rig
        .svc
        .handle_request(4, false, true, &wait, &mut rig.log)
        .reply
        .unwrap();
    assert_eq!(kept["ok"], true, "{kept}");
    let listed = rig.ask(PERSON, &json!({"op":"waits","thread":thread}));
    assert_eq!(listed["waits"][0]["note"], "Check for updates.", "{listed}");
    assert!(listed["waits"][0]["held"].is_null(), "{listed}");
}

#[test]
fn usage_limit_reset_wait_and_turn_commit_together_even_after_a_storage_failure() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    let thread = rig.thread.clone();
    let at = unix_now() + 3600;
    rig.fail(1, account_limit(Some(at)));
    assert_eq!(rig.ask(PERSON, &json!({"op":"stop","thread":thread}))["reply"], "ok");
    assert_eq!(rig.ask(DRAWER, &at_reset(&thread, 1, at))["reply"], "ok");
    drop(rig);
    let db = reset_passed(&dir);
    let stopped = || {
        db.query_row("SELECT waits_stopped FROM threads WHERE id=?1", [&thread], |row| {
            row.get::<_, bool>(0)
        })
        .unwrap()
    };
    refuse_turn_commit(&db);
    let waits = json!({"op":"waits","thread":thread});
    let mut rig = Rig::reopen(&dir, &thread);
    let effects = rig.wake();
    assert!(!effects.broadcasts.iter().any(|b| b.message["event"] == "message"));
    assert_eq!(rig.handle.spawns(), 0);
    assert_eq!(rig.turns().len(), 1);
    assert_eq!(rig.ask(PERSON, &waits)["waits"][0]["retry_turn"], 1);
    assert!(stopped());
    drop(rig);
    db.execute_batch("DROP TRIGGER refuse_turn").unwrap();
    let mut rig = Rig::reopen(&dir, &thread);
    rig.wake();
    assert!(!stopped());
    drive_init_and_session(&mut rig.svc, &rig.handle, &mut rig.log, &thread, "again", "full-access");
    assert_eq!(rig.prompts(), [(2, "Find the backup".to_owned())]);
    assert_eq!(rig.ask(PERSON, &waits)["waits"], json!([]));
    drop(rig);
    let mut rig = Rig::reopen(&dir, &thread);
    rig.wake();
    assert_eq!(rig.handle.spawns(), 0);
    assert_eq!(rig.turns().len(), 2);
}

#[test]
fn usage_limit_reset_is_the_persons_choice_and_stop_holds_it_until_canceled() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    let thread = rig.thread.clone();
    let at = unix_now() + 3600;
    rig.events([rig.act("Make a backup")]);
    rig.fail(1, account_limit(Some(at)));
    let mut send = at_reset(&thread, 1, at);
    assert_eq!(rig.ask(DRAWER, &send)["code"], "may-repeat");
    send["retry"]["repeat"] = json!(true);
    let waits = json!({"op":"waits","thread":thread});
    assert_eq!(rig.ask(PERSON, &waits)["waits"], json!([]));
    assert_eq!(rig.ask(PERSON, &send)["reply"], "ok");
    assert_eq!(rig.ask(DRAWER, &json!({"op":"stop","thread":thread}))["reply"], "ok");
    drop(rig);
    let _db = reset_passed(&dir);
    let mut rig = Rig::reopen(&dir, &thread);
    rig.wake();
    let wait = rig.ask(PERSON, &waits)["waits"][0].clone();
    assert_eq!(wait["held"], "stop");
    assert_eq!(rig.handle.spawns(), 0);
    assert_eq!(
        rig.ask(DRAWER, &json!({"op":"end-wait","wait":wait["wait"]}))["reply"],
        "ok"
    );
    assert_eq!(rig.ask(PERSON, &waits)["waits"], json!([]));
    assert_eq!(rig.turns().len(), 1);
}

#[test]
fn usage_limit_reset_requires_the_exact_future_account_reset_and_yields_to_retry_now() {
    for (cause, offset) in [
        (FailureCause::RateLimited, Some(3600)),
        (FailureCause::UsageLimit, None),
        (FailureCause::UsageLimit, Some(-1)),
        (FailureCause::UsageLimit, Some(400 * 86400)),
        (FailureCause::UsageLimit, Some(3600)),
    ] {
        let dir = TempDir::new();
        let mut rig = Rig::new(&dir);
        let thread = rig.thread.clone();
        let now = unix_now();
        let at = offset.map(|offset| now + offset);
        let valid = cause == FailureCause::UsageLimit && offset == Some(3600);
        let failed = rig.fail(
            1,
            Failure {
                cause: Some(cause),
                ..account_limit(at)
            },
        );
        assert_eq!(failed["failure"]["resets_at"], json!(at.filter(|_| valid)));
        assert_eq!(rig.ask(PERSON, &at_reset(&thread, 1, now + 7200))["code"], "refused");
        let send = at_reset(&thread, 1, now + 3600);
        let reply = rig.ask(PERSON, &send);
        assert_eq!(reply["reply"] == "ok", valid, "{reply}");
        assert_eq!(rig.retry(DRAWER, 1, false)["turn"], 2);
        if valid {
            drive_init_and_session(&mut rig.svc, &rig.handle, &mut rig.log, &thread, "again", "full-access");
        }
        assert_eq!(
            rig.ask(PERSON, &json!({"op":"waits","thread":thread}))["waits"],
            json!([])
        );
        assert_eq!(rig.prompts(), [(2, "Find the backup".to_owned())]);
    }
}

#[test]
fn usage_limit_reset_never_changes_access_when_the_thread_has_moved_on() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    let thread = rig.thread.clone();
    let at = unix_now() + 3600;
    rig.fail(1, account_limit(Some(at)));
    assert_eq!(rig.ask(DRAWER, &at_reset(&thread, 1, at))["reply"], "ok");
    drop(rig);
    let db = reset_passed(&dir);
    db.execute("UPDATE threads SET mode='ask-first'", []).unwrap();
    let mut rig = Rig::reopen(&dir, &thread);
    rig.wake();
    assert_eq!(rig.handle.spawns(), 0);
    assert_eq!(
        rig.ask(PERSON, &json!({"op":"waits","thread":thread}))["waits"],
        json!([])
    );
    assert_eq!(rig.turns().len(), 1);
    let notes = &rig.turns()[0]["notes"];
    assert!(notes.to_string().contains("settings changed"), "{notes}");
}

#[test]
fn usage_limit_a_fresh_reset_choice_leaves_the_threads_other_work_stopped() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    let thread = rig.thread.clone();
    let at = unix_now() + 3600;
    rig.fail(1, account_limit(Some(at)));
    drop(rig);
    saved_wait(&dir, &thread, at);
    let mut rig = Rig::reopen(&dir, &thread);
    let waits = json!({"op":"waits","thread":thread});
    let stop = rig.ask(PERSON, &json!({"op":"stop-all"}));
    assert!(stop["stopped"].is_array(), "{stop}");
    let held = rig.ask(PERSON, &waits)["waits"].clone();
    assert_eq!(held[0]["held"], "stop", "{held}");
    let schedule = at_reset(&thread, 1, at);
    let reply = rig.ask(PERSON, &schedule);
    assert_eq!(reply["reply"], "ok", "{reply}");
    assert_eq!(rig.ask(PERSON, &schedule)["code"], "refused");
    drop(rig);
    let db = reset_passed(&dir);
    let mut rig = Rig::reopen(&dir, &thread);
    rig.wake();
    drive_init_and_session(&mut rig.svc, &rig.handle, &mut rig.log, &thread, "again", "full-access");
    assert_eq!(rig.prompts(), [(2, "Find the backup".to_owned())]);
    finish_turn(&mut rig.svc, &rig.handle, &mut rig.log, &thread, 2);
    rig.wake();
    assert_eq!(rig.ask(PERSON, &waits)["waits"], held);
    let retained: bool = db
        .query_row(
            "SELECT held='stop' AND pending IS NULL FROM waits WHERE thread_id=?1",
            [&thread],
            |row| row.get(0),
        )
        .unwrap();
    assert!(retained);
    drop(rig);
    let mut rig = Rig::reopen(&dir, &thread);
    rig.wake();
    assert_eq!(rig.ask(PERSON, &waits)["waits"], held);
    assert_eq!(rig.handle.spawns(), 0);
    assert_eq!(rig.turns().len(), 2);
}

#[test]
fn usage_limit_a_stale_retry_claim_returns_the_choice_without_a_storage_retry() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    let thread = rig.thread.clone();
    let at = unix_now() + 3600;
    rig.fail(1, account_limit(Some(at)));
    assert_eq!(rig.ask(PERSON, &at_reset(&thread, 1, at))["reply"], "ok");
    drop(rig);
    let db = reset_passed(&dir);
    let mut rig = Rig::reopen(&dir, &thread);
    assert_eq!(
        db.execute("UPDATE threads SET waits_stopped=1 WHERE id=?1", [&thread])
            .unwrap(),
        1
    );
    let effects = rig.wake();
    assert!(
        effects
            .broadcasts
            .iter()
            .any(|event| event.message["event"] == "wait" && event.message["why"] == "refused")
    );
    assert_eq!(
        rig.ask(PERSON, &json!({"op":"waits","thread":thread}))["waits"],
        json!([])
    );
    assert!(rig.turns()[0]["notes"].to_string().contains("no longer ready"));
    rig.wake();
    assert_eq!(rig.turns().len(), 1);
    assert_eq!(rig.handle.spawns(), 0);
}

#[test]
fn usage_limit_a_side_can_choose_a_reset_after_becoming_independent() {
    let dir = TempDir::new();
    let mut rig = Rig::new(&dir);
    let thread = rig.thread.clone();
    let at = unix_now() + 3600;
    rig.fail(1, account_limit(Some(at)));
    let db = rusqlite::Connection::open(dir.0.join("lever.db")).unwrap();
    assert_eq!(
        db.execute(
            "INSERT INTO thread_sides(child,parent,parent_turn,instance,cwd,context)
             SELECT id,'parent',1,harness_instance,cwd,'handoff' FROM threads WHERE id=?1",
            [&thread],
        )
        .unwrap(),
        1
    );
    let request = at_reset(&thread, 1, at);
    let reply = rig.ask(PERSON, &request);
    assert_eq!(reply["code"], "refused", "{reply}");
    assert_eq!(
        reply["message"],
        "This thread stays on its harness so the parent can track its work and access."
    );
    assert_eq!(
        db.execute("UPDATE thread_sides SET independent=1 WHERE child=?1", [&thread])
            .unwrap(),
        1
    );
    let reply = rig.ask(PERSON, &request);
    assert_eq!(reply["reply"], "ok", "{reply}");
    let pending = rig.ask(PERSON, &json!({"op":"waits","thread":thread}));
    assert_eq!(pending["waits"][0]["retry_turn"], 1, "{pending}");
    assert!(rig.prompts().is_empty());
}
