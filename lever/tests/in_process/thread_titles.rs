//! A thread's title and whether it is unread, through Lever's requests and
//! events, against `FakeHarness` and real SQLite.

use crate::common;

use common::TempDir;
use common::fake_harness::{FakeHarnessHandle, RecordedCall};
use crowbar_lever::harness::{HarnessCapabilities, HarnessConfig, HarnessEvent, TurnOutcome};
use crowbar_lever::log::Log;
use crowbar_lever::service::{
    Broadcast, DEFAULT_DISCOVERY_DEBOUNCE, DEFAULT_IDLE_TIMEOUT, DEFAULT_STOP_TIMEOUT, DEFAULT_WAKE_QUIET, Service,
    unix_now,
};
use crowbar_lever::store::Store;
use crowbar_protocol::lever::HarnessKind;
use serde_json::{Value, json};
use std::time::Duration;

struct Rig {
    svc: Service,
    harness: FakeHarnessHandle,
    log: Log,
    _dir: TempDir,
}

fn capabilities() -> HarnessCapabilities {
    HarnessCapabilities {
        supports_modes: true,
        supports_steering: true,
        supports_list_sessions: true,
        supports_load_session: true,
        supports_delete_session: true,
        supports_prompt_images: false,
        supports_prompt_documents: false,
        supports_embedded_context: false,
        supports_resource_links: false,
        holds_prompt_during_subagent_request: true,
        ends_its_own_turns: false,
    }
}

fn rig(kind: HarnessKind) -> Rig {
    rig_with(kind, capabilities())
}

fn rig_with(kind: HarnessKind, capabilities: HarnessCapabilities) -> Rig {
    let dir = TempDir::new();
    let store = Store::open(&dir.0.join("lever.db"), unix_now()).expect("open the store");
    let log = Log::open(dir.0.join("lever.log")).expect("open the log");
    let harness = FakeHarnessHandle::new(capabilities);
    let mut svc = Service::new(
        store,
        Some(HarnessConfig {
            id: "fake".into(),
            name: "Fake".into(),
            program: "fake-harness".into(),
            args: Vec::new(),
            env: Vec::new(),
            watch_paths: Vec::new(),
            kind,
        }),
        Box::new(harness.factory()),
        None,
        None,
        dir.0.join("tool.sock"),
        DEFAULT_IDLE_TIMEOUT,
        DEFAULT_STOP_TIMEOUT,
        DEFAULT_WAKE_QUIET,
        DEFAULT_DISCOVERY_DEBOUNCE,
    );
    svc.set_auto_titles(true);
    Rig {
        svc,
        harness,
        log,
        _dir: dir,
    }
}

impl Rig {
    fn ask(&mut self, request: Value) -> (Value, Vec<Value>) {
        let out = self.svc.handle_request(1, true, false, &request, &mut self.log);
        (
            out.reply.expect("an immediate reply"),
            out.broadcasts.into_iter().map(|b| b.message).collect(),
        )
    }

    fn read(&mut self) -> Vec<Value> {
        let effects = self.svc.on_harness_readable(&mut self.log);
        assert!(effects.replies.is_empty(), "no reply waits on a title");
        messages(effects.broadcasts)
    }

    /// Asks for the thread's title again. The reply comes at once, so that
    /// nothing the peer sends next waits on a Model.
    fn regenerate(&mut self, thread: &str) -> Vec<Value> {
        let (reply, said) = self.ask(json!({ "op": "regenerate-title", "thread": thread }));
        assert_eq!(reply["reply"], "ok", "{reply}");
        said
    }

    /// Sends a new thread's first message and runs its turn to its end.
    fn thread(&mut self, message: &str, session: &str) -> String {
        let (reply, _) = self.ask(json!({ "op": "send", "text": message }));
        assert_eq!(reply["reply"], "sent", "{reply}");
        let thread = reply["thread"].as_str().unwrap().to_string();
        self.harness.push_event(HarnessEvent::Initialized);
        self.read();
        self.harness.push_event(HarnessEvent::SessionReady {
            thread_id: thread.clone(),
            session_id: session.into(),
            afresh: false,
            catalog: None,
            current_model: None,
        });
        self.read();
        self.harness.push_events([
            HarnessEvent::TextChunk {
                thread_id: thread.clone(),
                text: "All done.".into(),
            },
            HarnessEvent::PromptFinished {
                thread_id: thread.clone(),
                turn: 1,
                outcome: TurnOutcome::Done,
            },
        ]);
        self.read();
        thread
    }

    fn listed(&mut self, thread: &str) -> Value {
        let (reply, _) = self.ask(json!({ "op": "list" }));
        reply["threads"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["thread"] == thread)
            .cloned()
            .expect("the thread is listed")
    }

    /// The name the harness knows the newest title's run by.
    fn title_run(&self) -> String {
        self.harness
            .calls()
            .iter()
            .rev()
            .find_map(|call| match call {
                RecordedCall::EnsureSession { thread_id, .. } if thread_id.starts_with("title-") => {
                    Some(thread_id.clone())
                }
                _ => None,
            })
            .expect("a run was started for a title")
    }

    /// Brings a title's run to where the prompt is with the Model, and
    /// gives back the prompt.
    fn open_title_run(&mut self, session: &str) -> (String, String) {
        self.harness.push_event(HarnessEvent::Initialized);
        self.read();
        let run = self.title_run();
        self.harness.push_event(HarnessEvent::SessionReady {
            thread_id: run.clone(),
            session_id: session.into(),
            afresh: false,
            catalog: None,
            current_model: None,
        });
        self.read();
        if self.harness.calls().iter().any(
            |call| matches!(call, RecordedCall::SetSessionModel { thread_id, turn: None, .. } if thread_id == &run),
        ) {
            self.harness.push_event(HarnessEvent::ModelSet {
                thread_id: run.clone(),
                turn: None,
                model: "small".into(),
                catalog: None,
            });
            self.read();
        }
        let prompt = self
            .harness
            .calls()
            .iter()
            .find_map(|call| match call {
                RecordedCall::SendPrompt { thread_id, text, .. } if thread_id == &run => Some(text.clone()),
                _ => None,
            })
            .expect("the title's prompt was sent");
        (run, prompt)
    }

    /// The Model answers a title's prompt, and the harness deletes the run's
    /// session when asked.
    fn answer_title(&mut self, run: &str, answer: &str) -> Vec<Value> {
        self.harness.push_events([
            HarnessEvent::TextChunk {
                thread_id: run.into(),
                text: answer.into(),
            },
            HarnessEvent::PromptFinished {
                thread_id: run.into(),
                turn: 1,
                outcome: TurnOutcome::Done,
            },
        ]);
        let mut said = self.read();
        self.harness.push_event(HarnessEvent::SessionDeleted {
            thread_id: run.into(),
            result: Ok(()),
        });
        said.extend(self.read());
        said
    }
}

fn messages(broadcasts: Vec<Broadcast>) -> Vec<Value> {
    broadcasts.into_iter().map(|b| b.message).collect()
}

fn updates_of<'a>(said: &'a [Value], thread: &str) -> Vec<&'a Value> {
    said.iter()
        .filter(|m| m["event"] == "thread-updated" && m["thread"] == thread)
        .collect()
}

#[test]
fn a_new_threads_first_title_is_written_by_a_model_in_a_run_that_is_no_threads() {
    let mut rig = rig(HarnessKind::ClaudeCode);
    let (reply, said) = rig.ask(json!({ "op": "send", "text": "why does the drawer flicker when I resize it?" }));
    let thread = reply["thread"].as_str().unwrap().to_string();
    assert!(
        updates_of(&said, &thread).iter().any(|m| m["titling"] == true),
        "{said:?}"
    );
    let row = rig.listed(&thread);
    assert_eq!(row["title"], "why does the drawer flicker when I resize it?");
    assert_eq!(row["titling"], true);
    assert_eq!(rig.harness.spawns(), 2);
    assert!(
        rig.harness
            .wayland_displays()
            .iter()
            .any(|(name, _)| name.as_deref() == Some("title-1")),
        "{:?}",
        rig.harness.wayland_displays()
    );

    rig.harness.push_event(HarnessEvent::Initialized);
    rig.read();
    let (run, prompt) = rig.open_title_run("s-title");
    assert!(
        prompt.contains("why does the drawer flicker when I resize it?"),
        "{prompt}"
    );
    let said = rig.answer_title(&run, "\"Drawer flicker on resize.\"\n");
    assert!(
        updates_of(&said, &thread)
            .iter()
            .any(|m| m["title"] == "Drawer flicker on resize" && m["titling"] == false),
        "{said:?}"
    );
    let row = rig.listed(&thread);
    assert_eq!(row["title"], "Drawer flicker on resize");
    assert!(row.get("titling").is_none(), "{row}");

    let calls = rig.harness.calls();
    assert!(
        calls.iter().any(|call| matches!(
            call,
            RecordedCall::DeleteSession { thread_id, session_id } if thread_id == &run && session_id == "s-title"
        )),
        "{calls:?}"
    );
    assert!(calls.contains(&RecordedCall::KilledTree));
    let (resumed, _) = rig.ask(json!({ "op": "resume", "thread": thread }));
    assert_eq!(resumed["turns"].as_array().unwrap().len(), 1);
    assert_eq!(resumed["turns"][0]["answer"], "");
    let (list, _) = rig.ask(json!({ "op": "list", "archived": true }));
    assert_eq!(list["threads"].as_array().unwrap().len(), 1, "{list}");
}

#[test]
fn a_title_or_title_error_cannot_quote_an_attached_value_even_across_the_title_limit() {
    use std::os::unix::fs::PermissionsExt;
    const SAMPLE: &str = "example-title-credential";
    for failed in [false, true] {
        let runtime = TempDir::mounted();
        std::fs::set_permissions(&runtime.0, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut rig = rig(HarnessKind::ClaudeCode);
        rig.svc.set_secret_runtime_dir_for_test(runtime.0.clone());
        let (sent, _) = rig.ask(json!({
            "op":"send","mode":"ask-first","text":"","secrets":{"Example key":SAMPLE}
        }));
        let thread = sent["thread"].as_str().unwrap();
        let title = "Example key (private file)";
        assert_eq!(rig.listed(thread)["title"], title);
        rig.harness.push_event(HarnessEvent::Initialized);
        rig.read();
        let (run, prompt) = rig.open_title_run("s-title");
        assert!(!prompt.contains(SAMPLE));
        let said = if failed {
            rig.harness.push_event(HarnessEvent::PromptFinished {
                thread_id: run.clone(),
                turn: 1,
                outcome: TurnOutcome::Failed(format!("Unable to use {SAMPLE}").into()),
            });
            let mut said = rig.read();
            rig.harness.push_event(HarnessEvent::SessionDeleted {
                thread_id: run,
                result: Ok(()),
            });
            said.extend(rig.read());
            said
        } else {
            rig.answer_title(&run, &format!("{} {SAMPLE}", "A".repeat(71)))
        };
        assert!(!format!("{said:?}").contains(SAMPLE));
        let row = rig.listed(thread);
        assert_eq!(row["title"], title);
        assert!(row.get("titling").is_none());
        for file in std::fs::read_dir(&rig._dir.0).unwrap().flatten() {
            if file.file_type().unwrap().is_file() {
                let bytes = std::fs::read(file.path()).unwrap();
                assert!(!bytes.windows(SAMPLE.len()).any(|w| w == SAMPLE.as_bytes()));
            }
        }
    }
}

#[test]
fn opencode_titles_its_own_sessions_so_lever_asks_for_no_first_title() {
    let mut rig = rig(HarnessKind::OpenCode);
    let thread = rig.thread("tidy my notes", "s-1");
    assert_eq!(rig.harness.spawns(), 1);
    assert!(rig.listed(&thread).get("titling").is_none());
    rig.harness.push_event(HarnessEvent::TitleUpdated {
        thread_id: thread.clone(),
        title: "Tidying notes".into(),
    });
    rig.read();
    assert_eq!(rig.listed(&thread)["title"], "Tidying notes");
}

#[test]
fn a_harness_that_titled_nothing_by_its_first_turns_end_has_a_model_write_the_first_title() {
    let mut rig = rig(HarnessKind::Acp);
    let (reply, _) = rig.ask(json!({ "op": "send", "text": "tidy my notes" }));
    let thread = reply["thread"].as_str().unwrap().to_string();
    rig.harness.push_event(HarnessEvent::Initialized);
    rig.read();
    rig.harness.push_event(HarnessEvent::SessionReady {
        thread_id: thread.clone(),
        session_id: "s-1".into(),
        afresh: false,
        catalog: None,
        current_model: None,
    });
    rig.read();
    assert_eq!(rig.harness.spawns(), 1, "nothing is asked while the first turn works");
    assert!(rig.listed(&thread).get("titling").is_none());

    rig.harness.push_events([
        HarnessEvent::TextChunk {
            thread_id: thread.clone(),
            text: "Three files, tidied.".into(),
        },
        HarnessEvent::PromptFinished {
            thread_id: thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    let said = rig.read();
    assert_eq!(rig.harness.spawns(), 2, "a run of its own writes the title");
    assert!(
        updates_of(&said, &thread).iter().any(|m| m["titling"] == true),
        "{said:?}"
    );
    let (run, prompt) = rig.open_title_run("s-title");
    assert!(prompt.contains("The person: tidy my notes"), "{prompt}");
    assert!(prompt.contains("The Agent: Three files, tidied."), "{prompt}");
    assert!(!prompt.contains("Its title now is"), "{prompt}");
    rig.answer_title(&run, "Tidying the notes");
    assert_eq!(rig.listed(&thread)["title"], "Tidying the notes");

    let spawned = rig.harness.spawns();
    rig.ask(json!({ "op": "send", "thread": thread, "text": "thanks" }));
    rig.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: thread.clone(),
        turn: 2,
        outcome: TurnOutcome::Done,
    });
    rig.read();
    assert_eq!(rig.harness.spawns(), spawned);
}

#[test]
fn a_harness_that_titled_its_session_or_whose_first_turn_did_not_end_done_is_asked_for_no_title() {
    let mut titled = rig(HarnessKind::Acp);
    let (reply, _) = titled.ask(json!({ "op": "send", "text": "tidy my notes" }));
    let thread = reply["thread"].as_str().unwrap().to_string();
    titled.harness.push_event(HarnessEvent::Initialized);
    titled.read();
    titled.harness.push_events([
        HarnessEvent::SessionReady {
            thread_id: thread.clone(),
            session_id: "s-1".into(),
            afresh: false,
            catalog: None,
            current_model: None,
        },
        HarnessEvent::TitleUpdated {
            thread_id: thread.clone(),
            title: "The harness's own title".into(),
        },
        HarnessEvent::PromptFinished {
            thread_id: thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    titled.read();
    assert_eq!(titled.harness.spawns(), 1);
    assert_eq!(titled.listed(&thread)["title"], "The harness's own title");

    let mut failed = rig(HarnessKind::Acp);
    let (reply, _) = failed.ask(json!({ "op": "send", "text": "tidy my notes" }));
    let thread = reply["thread"].as_str().unwrap().to_string();
    failed.harness.push_event(HarnessEvent::Initialized);
    failed.read();
    failed.harness.push_events([
        HarnessEvent::SessionReady {
            thread_id: thread.clone(),
            session_id: "s-1".into(),
            afresh: false,
            catalog: None,
            current_model: None,
        },
        HarnessEvent::PromptFinished {
            thread_id: thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Failed("The Model is out of credit.".into()),
        },
    ]);
    failed.read();
    assert_eq!(failed.harness.spawns(), 1);
    assert!(failed.listed(&thread).get("titling").is_none());
}

#[test]
fn a_title_the_harness_gave_meanwhile_is_kept_over_a_first_title() {
    let mut rig = rig(HarnessKind::ClaudeCode);
    let (reply, _) = rig.ask(json!({ "op": "send", "text": "tidy my notes" }));
    let thread = reply["thread"].as_str().unwrap().to_string();
    rig.harness.push_event(HarnessEvent::Initialized);
    rig.read();
    rig.harness.push_event(HarnessEvent::TitleUpdated {
        thread_id: thread.clone(),
        title: "Harness's own title".into(),
    });
    rig.read();
    let (run, _) = rig.open_title_run("s-title");
    rig.answer_title(&run, "A Model's title");
    assert_eq!(rig.listed(&thread)["title"], "Harness's own title");
}

#[test]
fn goal_handoff_regenerating_a_title_keeps_the_question_and_omits_a_forgotten_answer() {
    let mut rig = rig(HarnessKind::OpenCode);
    let thread = rig.thread("Find the river crossing", "s-1");
    let db = rusqlite::Connection::open(rig._dir.0.join("lever.db")).unwrap();
    assert_eq!(
        db.execute(
            "INSERT INTO goal_note_inputs(turn_id,source,reader)
             SELECT id,NULL,thread_id FROM turns WHERE thread_id=?1 AND turn_number=1",
            [&thread],
        )
        .unwrap(),
        1
    );
    rig.regenerate(&thread);
    let (run, prompt) = rig.open_title_run("s-title");
    assert!(prompt.contains("The person: Find the river crossing"), "{prompt}");
    assert!(!prompt.contains("All done."), "{prompt}");
    rig.answer_title(&run, "Finding the river crossing");
    let (resumed, _) = rig.ask(json!({"op":"resume","thread":thread}));
    assert_eq!(resumed["turns"][0]["answer"], "All done.");
}

#[test]
fn regenerate_title_has_a_model_write_it_again_from_the_thread_so_far() {
    let mut rig = rig(HarnessKind::OpenCode);
    let thread = rig.thread("tidy my notes", "s-1");
    let said = rig.regenerate(&thread);
    assert!(updates_of(&said, &thread).iter().any(|m| m["titling"] == true));
    let (again, _) = rig.ask(json!({ "op": "regenerate-title", "thread": thread }));
    assert_eq!(again["reply"], "ok");
    assert_eq!(rig.harness.spawns(), 2);

    let (run, prompt) = rig.open_title_run("s-title");
    assert!(prompt.contains("Its title now is: tidy my notes"), "{prompt}");
    assert!(prompt.contains("The person: tidy my notes"), "{prompt}");
    assert!(prompt.contains("The Agent: All done."), "{prompt}");
    let said = rig.answer_title(&run, "Notes tidied into three files");
    assert!(said.iter().all(|m| m["event"] != "title-failed"), "{said:?}");
    assert_eq!(rig.listed(&thread)["title"], "Notes tidied into three files");

    rig.regenerate(&thread);
    let (run, _) = rig.open_title_run("s-title-2");
    rig.harness.push_event(HarnessEvent::TitleUpdated {
        thread_id: thread.clone(),
        title: "Harness title, mid-run".into(),
    });
    rig.read();
    rig.answer_title(&run, "Three tidy note files");
    assert_eq!(rig.listed(&thread)["title"], "Three tidy note files");

    rig.harness.push_event(HarnessEvent::TitleUpdated {
        thread_id: thread.clone(),
        title: "Harness title".into(),
    });
    rig.read();
    assert_eq!(rig.listed(&thread)["title"], "Three tidy note files");

    let (missing, _) = rig.ask(json!({ "op": "regenerate-title", "thread": "t-none" }));
    assert_eq!(missing["code"], "no-thread");
}

#[test]
fn a_title_that_cannot_be_written_leaves_the_title_and_says_why() {
    let mut rig = rig(HarnessKind::OpenCode);
    let thread = rig.thread("tidy my notes", "s-1");
    rig.regenerate(&thread);
    let (run, _) = rig.open_title_run("s-title");
    rig.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: run.clone(),
        turn: 1,
        outcome: TurnOutcome::Failed("The Model is out of credit.".into()),
    });
    let mut said = rig.read();
    rig.harness.push_event(HarnessEvent::SessionDeleted {
        thread_id: run,
        result: Ok(()),
    });
    said.extend(rig.read());
    assert!(
        updates_of(&said, &thread)
            .iter()
            .any(|m| m["titling"] == false && m.get("title").is_none()),
        "{said:?}"
    );
    let failures: Vec<_> = said.iter().filter(|m| m["event"] == "title-failed").collect();
    assert_eq!(failures.len(), 1, "{said:?}");
    assert_eq!(failures[0]["thread"], thread.as_str());
    assert_eq!(
        failures[0]["message"],
        "No title was written: The Model is out of credit."
    );
    let row = rig.listed(&thread);
    assert_eq!(row["title"], "tidy my notes");
    assert!(row.get("titling").is_none());

    rig.regenerate(&thread);
    let (run, _) = rig.open_title_run("s-title-2");
    rig.harness.push_event(HarnessEvent::PermissionRequested {
        thread_id: run.clone(),
        harness_subagent_id: None,
        subagent_title: None,
        handle: 7,
        harness_call_id: "call-1".into(),
        kind: Some("command".into()),
        title: "rm -rf notes".into(),
        detail: None,
        path: None,
        answers: vec![("once".into(), "Allow once".into()), ("no".into(), "Reject".into())],
        questions: Vec::new(),
    });
    let said = rig.read();
    assert!(rig.harness.calls().contains(&RecordedCall::AnswerPermission {
        handle: 7,
        answer: None
    }));
    assert!(
        updates_of(&said, &thread).iter().all(|m| m.get("title").is_none()),
        "{said:?}"
    );
    let (resumed, _) = rig.ask(json!({ "op": "resume", "thread": thread }));
    assert!(
        resumed["turns"][0]["requests"].as_array().unwrap().is_empty(),
        "{resumed}"
    );

    rig.harness.push_event(HarnessEvent::SessionDeleted {
        thread_id: run,
        result: Ok(()),
    });
    let said = rig.read();
    assert!(said.iter().any(|m| m["event"] == "title-failed"), "{said:?}");

    rig.regenerate(&thread);
    rig.harness.push_event(HarnessEvent::Initialized);
    rig.read();
    let run = rig.title_run();
    rig.harness.push_event(HarnessEvent::SessionFailed {
        thread_id: run,
        turn: 1,
        failure: "The harness is out of sessions.".into(),
        no_models: false,
    });
    let said = rig.read();
    assert!(
        said.iter()
            .any(|m| m["event"] == "title-failed"
                && m["message"] == "No title was written: The harness is out of sessions."),
        "{said:?}"
    );
    assert!(rig.listed(&thread).get("titling").is_none());

    rig.svc.set_title_timeout_for_test(Duration::ZERO);
    rig.regenerate(&thread);
    assert_eq!(rig.listed(&thread)["titling"], true);
    let woke = rig.svc.on_wake(&mut rig.log);
    assert!(woke.replies.is_empty());
    let woke = messages(woke.broadcasts);
    assert!(
        woke.iter().any(|m| m["event"] == "title-failed"
            && m["message"] == "No title was written: The Model took too long to write a title."),
        "{woke:?}"
    );
    assert!(updates_of(&woke, &thread).iter().any(|m| m["titling"] == false));
    assert!(rig.listed(&thread).get("titling").is_none());
}

#[test]
fn the_persons_own_title_stands_and_ends_a_title_being_written() {
    let mut rig = rig(HarnessKind::OpenCode);
    let thread = rig.thread("tidy my notes", "s-1");
    let before = rig.listed(&thread)["updated"].clone();

    for bad in ["", "   \n "] {
        let (reply, _) = rig.ask(json!({ "op": "rename", "thread": thread, "title": bad }));
        assert_eq!(reply["code"], "invalid-request", "{bad:?}");
    }
    let (reply, _) = rig.ask(json!({ "op": "rename", "thread": "t-none", "title": "x" }));
    assert_eq!(reply["code"], "no-thread");

    rig.regenerate(&thread);
    let (run, _) = rig.open_title_run("s-title");
    let (reply, said) = rig.ask(json!({ "op": "rename", "thread": thread, "title": "  Notes,\n tidied  " }));
    assert_eq!(reply["reply"], "ok", "{reply}");
    assert!(updates_of(&said, &thread).iter().any(|m| m["title"] == "Notes, tidied"));
    let row = rig.listed(&thread);
    assert_eq!(row["title"], "Notes, tidied");
    assert_eq!(row["updated"], before, "a rename moves the thread nowhere in the list");
    assert!(row.get("titling").is_none(), "{row}");
    let calls = rig.harness.calls();
    assert!(
        calls.contains(&RecordedCall::CancelSession {
            session_id: "s-title".into()
        }),
        "{calls:?}"
    );
    assert!(
        calls.iter().any(|call| matches!(
            call,
            RecordedCall::DeleteSession { thread_id, session_id } if thread_id == &run && session_id == "s-title"
        )),
        "{calls:?}"
    );
    let said = rig.answer_title(&run, "A Model's title");
    assert!(said.iter().all(|m| m["event"] != "title-failed"), "{said:?}");
    assert!(rig.harness.calls().contains(&RecordedCall::KilledTree));
    assert_eq!(rig.listed(&thread)["title"], "Notes, tidied");

    rig.harness.push_event(HarnessEvent::TitleUpdated {
        thread_id: thread.clone(),
        title: "Harness title".into(),
    });
    rig.read();
    assert_eq!(rig.listed(&thread)["title"], "Notes, tidied");
}

#[test]
fn a_thread_is_unread_when_a_turn_ends_until_the_person_looks_or_marks_it() {
    let mut rig = rig(HarnessKind::OpenCode);
    let (reply, _) = rig.ask(json!({ "op": "send", "text": "tidy my notes" }));
    let thread = reply["thread"].as_str().unwrap().to_string();
    assert!(
        rig.listed(&thread).get("unread").is_none(),
        "working, and nothing to read yet"
    );
    let (refused, _) = rig.ask(json!({ "op": "mark-unread", "thread": "t-none" }));
    assert_eq!(refused["code"], "no-thread");
    let (gone, said) = rig.ask(json!({ "op": "seen", "thread": "t-none" }));
    assert_eq!(gone["reply"], "ok", "{gone}");
    assert!(said.is_empty());

    rig.harness.push_event(HarnessEvent::Initialized);
    rig.read();
    rig.harness.push_event(HarnessEvent::SessionReady {
        thread_id: thread.clone(),
        session_id: "s-1".into(),
        afresh: false,
        catalog: None,
        current_model: None,
    });
    rig.read();
    rig.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: thread.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    rig.read();
    assert_eq!(rig.listed(&thread)["unread"], true);

    let (reply, said) = rig.ask(json!({ "op": "seen", "thread": thread }));
    assert_eq!(reply["reply"], "ok");
    assert!(updates_of(&said, &thread).iter().any(|m| m["unread"] == false));
    assert!(rig.listed(&thread).get("unread").is_none());
    let (_, said) = rig.ask(json!({ "op": "seen", "thread": thread }));
    assert!(said.is_empty(), "{said:?}");

    let (reply, said) = rig.ask(json!({ "op": "mark-unread", "thread": thread }));
    assert_eq!(reply["reply"], "ok");
    assert!(updates_of(&said, &thread).iter().any(|m| m["unread"] == true));
    assert_eq!(rig.listed(&thread)["unread"], true);
}

#[test]
fn a_thread_is_given_as_markdown() {
    let mut rig = rig(HarnessKind::OpenCode);
    let thread = rig.thread("tidy my notes", "s-1");
    let (reply, said) = rig.ask(json!({ "op": "transcript", "thread": thread }));
    assert_eq!(reply["reply"], "transcript", "{reply}");
    assert_eq!(reply["thread"], thread.as_str());
    assert_eq!(
        reply["markdown"],
        "# tidy my notes\n\n**You**\n\ntidy my notes\n\n**Agent**\n\nAll done.\n"
    );
    assert!(said.is_empty());
    let (missing, _) = rig.ask(json!({ "op": "transcript", "thread": "t-none" }));
    assert_eq!(missing["code"], "no-thread");
}

#[test]
fn the_person_sets_which_instance_and_model_write_titles() {
    let mut rig = rig(HarnessKind::OpenCode);
    let thread = rig.thread("tidy my notes", "s-1");

    let surface = rig.svc.handle_request(
        2,
        false,
        false,
        &json!({ "op": "set-title-model", "titles": { "instance": "fake", "model": "small" } }),
        &mut rig.log,
    );
    assert_eq!(surface.reply.unwrap()["code"], "unsupported");
    let (reply, _) = rig.ask(json!({ "op": "set-title-model", "titles": { "model": "small" } }));
    assert_eq!(reply["code"], "invalid-request", "{reply}");
    let (reply, _) = rig.ask(json!({ "op": "set-title-model", "titles": { "instance": "nope", "model": "small" } }));
    assert_eq!(reply["code"], "no-instance", "{reply}");

    let (reply, said) =
        rig.ask(json!({ "op": "set-title-model", "titles": { "instance": "fake", "model": " small " } }));
    assert_eq!(reply["reply"], "title-model", "{reply}");
    assert_eq!(reply["titles"], json!({ "instance": "fake", "model": "small" }));
    assert!(
        said.iter()
            .any(|m| m["event"] == "instances" && m["titles"]["model"] == "small"),
        "{said:?}"
    );
    let (instances, _) = rig.ask(json!({ "op": "instances" }));
    assert_eq!(instances["titles"], json!({ "instance": "fake", "model": "small" }));

    rig.regenerate(&thread);
    let (run, _) = rig.open_title_run("s-title");
    let calls = rig.harness.calls();
    let set_at = calls.iter().position(|call| {
        matches!(call, RecordedCall::SetSessionModel { thread_id, turn: None, session_id, model }
            if thread_id == &run && session_id == "s-title" && model == "small")
    });
    let prompt_at = calls
        .iter()
        .position(|call| matches!(call, RecordedCall::SendPrompt { thread_id, .. } if thread_id == &run));
    assert!(set_at.is_some() && set_at < prompt_at, "{calls:?}");

    let (reply, _) = rig.ask(json!({ "op": "set-title-model", "titles": {} }));
    assert_eq!(reply["titles"], json!({}));
}

#[test]
fn a_title_that_waited_its_turn_is_written_when_a_run_ahead_of_it_is_no_longer_wanted() {
    let mut rig = rig(HarnessKind::OpenCode);
    let a = rig.thread("first thread", "s-a");
    let mut more = |text: &str, session: &str| {
        let (reply, _) = rig.ask(json!({ "op": "send", "text": text }));
        let thread = reply["thread"].as_str().unwrap().to_string();
        rig.harness.push_event(HarnessEvent::Initialized);
        rig.read();
        rig.harness.push_events([
            HarnessEvent::SessionReady {
                thread_id: thread.clone(),
                session_id: session.into(),
                afresh: false,
                catalog: None,
                current_model: None,
            },
            HarnessEvent::PromptFinished {
                thread_id: thread.clone(),
                turn: 1,
                outcome: TurnOutcome::Done,
            },
        ]);
        rig.read();
        thread
    };
    let b = more("second thread", "s-b");
    let c = more("third thread", "s-c");
    let spawned = rig.harness.spawns();

    for thread in [&a, &b, &c] {
        rig.regenerate(thread);
    }
    assert_eq!(rig.harness.spawns(), spawned + 2);
    assert_eq!(rig.listed(&c)["titling"], true);

    let (reply, _) = rig.ask(json!({ "op": "rename", "thread": a, "title": "My own name" }));
    assert_eq!(reply["reply"], "ok");
    assert_eq!(rig.harness.spawns(), spawned + 3, "the title that waited has its run");
    assert!(rig.listed(&a).get("titling").is_none());
    assert_eq!(rig.listed(&c)["titling"], true);
}

#[test]
fn a_refused_archive_or_delete_names_the_thread_it_was_asked_about() {
    let mut rig = rig(HarnessKind::OpenCode);
    for op in ["archive", "delete"] {
        let (gone, _) = rig.ask(json!({ "op": op, "thread": "t-none" }));
        assert_eq!(gone["reply"], "error", "{op}: {gone}");
        assert_eq!(gone["code"], "no-thread", "{op}: {gone}");
        assert_eq!(gone["thread"], "t-none", "{op}: {gone}");
    }
    let thread = rig.thread("tidy my notes", "s-1");
    let delete = json!({ "op": "delete", "thread": thread });
    let waits = rig.svc.handle_request(1, true, false, &delete, &mut rig.log);
    assert!(waits.reply.is_none(), "{:?}", waits.reply);
    let (again, _) = rig.ask(delete);
    assert_eq!(again["reply"], "error", "{again}");
    assert_eq!(again["code"], "working", "{again}");
    assert_eq!(again["thread"], thread.as_str(), "{again}");
    let (other, _) = rig.ask(json!({ "op": "resume", "thread": "t-none" }));
    assert_eq!(other["reply"], "error", "{other}");
    assert!(other.get("thread").is_none(), "{other}");
}

#[test]
fn archiving_or_deleting_a_thread_ends_the_run_writing_its_title() {
    for op in ["archive", "delete"] {
        let mut rig = rig(HarnessKind::OpenCode);
        let thread = rig.thread("tidy my notes", "s-1");
        rig.regenerate(&thread);
        let (run, _) = rig.open_title_run("s-title");
        let out = rig
            .svc
            .handle_request(1, true, false, &json!({ "op": op, "thread": thread }), &mut rig.log);
        assert!(out.reply.is_none_or(|reply| reply["reply"] != "error"), "{op}");
        let calls = rig.harness.calls();
        assert!(
            calls.iter().any(|call| matches!(
                call,
                RecordedCall::DeleteSession { thread_id, session_id } if thread_id == &run && session_id == "s-title"
            )),
            "{op}: {calls:?}"
        );
        let said = rig.answer_title(&run, "A Model's title");
        assert!(said.iter().all(|m| m["event"] != "title-failed"), "{op}: {said:?}");
        assert!(said.iter().all(|m| m.get("title").is_none()), "{op}: {said:?}");
        let ended = messages(out.broadcasts);
        let woke = messages(rig.svc.on_wake(&mut rig.log).broadcasts);
        assert!(
            ended
                .iter()
                .chain(woke.iter())
                .any(|m| m["event"] == "thread-updated" && m["thread"] == thread.as_str() && m["titling"] == false),
            "{op}: {ended:?} {woke:?}"
        );
        if op == "delete" {
            let spawned = rig.harness.spawns();
            let (reply, _) = rig.ask(json!({ "op": "regenerate-title", "thread": thread }));
            assert_eq!(reply["reply"], "thread-refused", "{reply}");
            assert_eq!(reply["code"], "working", "{reply}");
            assert_eq!(rig.harness.spawns(), spawned);
        }
    }
}

#[test]
fn a_run_whose_harness_is_gone_ends_then_and_waits_on_no_session() {
    let mut rig = rig(HarnessKind::OpenCode);
    let thread = rig.thread("tidy my notes", "s-1");

    rig.regenerate(&thread);
    let (run, _) = rig.open_title_run("s-title");
    rig.harness.mark_exited(&run);
    let woke = messages(rig.svc.on_wake(&mut rig.log).broadcasts);
    assert!(
        woke.iter().any(|m| m["event"] == "title-failed"
            && m["message"] == "No title was written: The harness ended before it wrote a title."),
        "{woke:?}"
    );
    assert!(rig.listed(&thread).get("titling").is_none());
    let calls = rig.harness.take_calls();
    assert!(calls.contains(&RecordedCall::KilledTree), "{calls:?}");
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, RecordedCall::DeleteSession { thread_id, .. } if thread_id == &run)),
        "{calls:?}"
    );

    rig.regenerate(&thread);
    let (run, _) = rig.open_title_run("s-title-2");
    rig.harness.push_events([
        HarnessEvent::TextChunk {
            thread_id: run.clone(),
            text: "Notes in three files".into(),
        },
        HarnessEvent::PromptFinished {
            thread_id: run.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    rig.read();
    assert_eq!(rig.listed(&thread)["titling"], true, "the session is being deleted");
    assert!(!rig.harness.take_calls().contains(&RecordedCall::KilledTree));
    rig.harness.mark_exited(&run);
    let _ = rig.svc.on_wake(&mut rig.log);
    assert!(rig.harness.calls().contains(&RecordedCall::KilledTree));
    let row = rig.listed(&thread);
    assert_eq!(row["title"], "Notes in three files");
    assert!(row.get("titling").is_none());
}

#[test]
fn a_run_that_is_no_longer_wanted_still_answers_its_harness_and_ends_when_it_can() {
    let mut rig = rig(HarnessKind::OpenCode);
    let thread = rig.thread("tidy my notes", "s-1");

    rig.regenerate(&thread);
    let (run, _) = rig.open_title_run("s-title");
    rig.ask(json!({ "op": "rename", "thread": thread, "title": "My own name" }));
    rig.harness.push_event(HarnessEvent::PermissionRequested {
        thread_id: run.clone(),
        harness_subagent_id: None,
        subagent_title: None,
        handle: 9,
        harness_call_id: "call-9".into(),
        kind: Some("command".into()),
        title: "ls".into(),
        detail: None,
        path: None,
        answers: vec![("once".into(), "Allow once".into()), ("no".into(), "Reject".into())],
        questions: Vec::new(),
    });
    rig.read();
    assert!(
        rig.harness.calls().contains(&RecordedCall::AnswerPermission {
            handle: 9,
            answer: None
        }),
        "{:?}",
        rig.harness.calls()
    );
    rig.harness.push_event(HarnessEvent::SessionDeleted {
        thread_id: run,
        result: Ok(()),
    });
    rig.read();
    assert_eq!(rig.listed(&thread)["title"], "My own name");

    rig.regenerate(&thread);
    rig.harness.push_event(HarnessEvent::Initialized);
    rig.read();
    let run = rig.title_run();
    rig.ask(json!({ "op": "rename", "thread": thread, "title": "Another name" }));
    rig.harness.take_calls();
    rig.harness.push_event(HarnessEvent::SessionFailed {
        thread_id: run,
        turn: 1,
        failure: "The harness is out of sessions.".into(),
        no_models: false,
    });
    let said = rig.read();
    assert!(
        rig.harness.calls().contains(&RecordedCall::KilledTree),
        "{:?}",
        rig.harness.calls()
    );
    assert!(said.iter().all(|m| m["event"] != "title-failed"), "{said:?}");
    assert_eq!(rig.listed(&thread)["title"], "Another name");
}

#[test]
fn a_title_no_longer_being_written_is_said_once_and_before_its_thread_is_gone() {
    let titling_ended = |said: &[Value], thread: &str| -> Vec<usize> {
        said.iter()
            .enumerate()
            .filter(|(_, m)| m["event"] == "thread-updated" && m["thread"] == thread && m["titling"] == false)
            .map(|(at, _)| at)
            .collect()
    };

    let mut rig = rig(HarnessKind::OpenCode);
    let thread = rig.thread("tidy my notes", "s-1");
    rig.regenerate(&thread);
    rig.open_title_run("s-title");
    let (_, said) = rig.ask(json!({ "op": "rename", "thread": thread, "title": "My own name" }));
    assert_eq!(titling_ended(&said, &thread).len(), 1, "{said:?}");
    let (_, said) = rig.ask(json!({ "op": "rename", "thread": thread, "title": "Another name" }));
    assert!(titling_ended(&said, &thread).is_empty(), "{said:?}");

    let mut rig = rig_with(
        HarnessKind::OpenCode,
        HarnessCapabilities {
            supports_delete_session: false,
            ..capabilities()
        },
    );
    let thread = rig.thread("tidy my notes", "s-1");
    rig.regenerate(&thread);
    rig.open_title_run("s-title");
    let (reply, said) = rig.ask(json!({ "op": "delete", "thread": thread }));
    assert_eq!(reply["reply"], "deleted", "{reply}");
    let ended = titling_ended(&said, &thread);
    let gone = said
        .iter()
        .position(|m| m["event"] == "deleted")
        .expect("the thread is gone");
    assert_eq!(ended.len(), 1, "{said:?}");
    assert!(ended[0] < gone, "{said:?}");
    assert!(
        rig.svc.on_wake(&mut rig.log).broadcasts.is_empty(),
        "nothing is said late"
    );
}

#[test]
fn a_title_a_harness_wrote_as_it_went_is_read_before_the_harness_is_taken_for_gone() {
    let mut rig = rig(HarnessKind::OpenCode);
    let thread = rig.thread("tidy my notes", "s-1");
    rig.regenerate(&thread);
    let (run, _) = rig.open_title_run("s-title");
    rig.harness.push_events([
        HarnessEvent::TextChunk {
            thread_id: run.clone(),
            text: "Notes in three files".into(),
        },
        HarnessEvent::PromptFinished {
            thread_id: run.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    rig.harness.mark_exited(&run);
    let woke = messages(rig.svc.on_wake(&mut rig.log).broadcasts);
    assert!(woke.iter().all(|m| m["event"] != "title-failed"), "{woke:?}");
    assert_eq!(rig.listed(&thread)["title"], "Notes in three files");
    assert!(rig.harness.calls().contains(&RecordedCall::KilledTree));
}

#[test]
fn a_thread_that_never_began_ends_the_run_writing_its_title() {
    let mut rig = rig(HarnessKind::ClaudeCode);
    let (reply, said) = rig.ask(json!({ "op": "send", "text": "why does the drawer flicker?" }));
    let thread = reply["thread"].as_str().unwrap().to_string();
    assert!(
        updates_of(&said, &thread).iter().any(|m| m["titling"] == true),
        "{said:?}"
    );

    rig.harness.push_event(HarnessEvent::SessionFailed {
        thread_id: thread.clone(),
        turn: 1,
        failure: "No models are available".into(),
        no_models: true,
    });
    let said = rig.read();
    assert!(
        said.iter()
            .any(|m| m["event"] == "deleted" && m["thread"] == thread.as_str()),
        "{said:?}"
    );
    assert!(
        updates_of(&said, &thread).iter().any(|m| m["titling"] == false),
        "the title run of a thread that never began ends with it: {said:?}"
    );
}

#[test]
fn paired_privacy_keeps_a_rewritten_title_based_on_a_later_private_turn_local() {
    let original = "Review the heading";
    let changed = "Review the draft window";
    for (rewrite, rename, expected) in [
        (None, false, original),
        (Some(original), false, original),
        (Some(changed), true, "Book"),
        (Some(changed), false, ""),
    ] {
        let mut rig = rig(HarnessKind::OpenCode);
        let thread = rig.thread("Choose a heading", "s-1");
        rig.regenerate(&thread);
        let (run, _) = rig.open_title_run("s-first");
        rig.answer_title(&run, original);
        second_turn(&rig, &thread, "Draft window", true);
        if let Some(title) = rewrite {
            rig.regenerate(&thread);
            let (run, prompt) = rig.open_title_run("s-title");
            assert!(prompt.contains("Draft window"));
            let said = rig.answer_title(&run, title);
            assert!(updates_of(&said, &thread).iter().any(|m| m["titling"] == false));
            assert_eq!(rig.listed(&thread)["title"], title);
        }
        if rename {
            let (reply, _) = rig.ask(json!({"op":"rename","thread":thread,"title":"Book"}));
            assert_eq!(reply["reply"], "ok");
        }
        check_paired_title(rig, &thread, expected);
    }
}

fn second_turn(rig: &Rig, thread: &str, answer: &str, private: bool) {
    let db = rusqlite::Connection::open(rig._dir.0.join("lever.db")).unwrap();
    db.execute(
        "INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,ended_at,from_person,private_activity)
         VALUES(?1,2,'Check the window',?2,'done',2,3,1,?3)",
        rusqlite::params![thread, answer, private],
    )
    .unwrap();
}

fn check_paired_title(mut rig: Rig, thread: &str, expected: &str) {
    rig.svc.shutdown(&mut rig.log).unwrap();
    crate::service_in_process::paired_privacy::check_visible_history(
        &rig._dir,
        thread,
        expected,
        "Choose a heading",
        "All done.",
    );
}

#[test]
fn paired_privacy_withholds_a_title_generated_from_a_fence_without_attachment_metadata() {
    let mut rig = rig(HarnessKind::OpenCode);
    let thread = rig.thread("Choose a heading", "s-1");
    second_turn(
        &rig,
        &thread,
        "<shared-clipboard>Protected text</shared-clipboard>",
        false,
    );
    rig.regenerate(&thread);
    let (run, prompt) = rig.open_title_run("s-title");
    assert!(prompt.contains("Protected text"));
    rig.answer_title(&run, "Review protected text");
    assert_eq!(rig.listed(&thread)["title"], "Review protected text");
    check_paired_title(rig, &thread, "");
}

#[test]
fn paired_privacy_keeps_the_title_of_the_original_prompt_when_a_private_turn_finishes_first() {
    let mut rig = rig(HarnessKind::OpenCode);
    let thread = rig.thread("Choose a heading", "s-1");
    rig.regenerate(&thread);
    let (run, prompt) = rig.open_title_run("s-title");
    second_turn(&rig, &thread, "Draft window", true);
    assert!(prompt.contains("Choose a heading") && !prompt.contains("Draft window"));
    rig.answer_title(&run, "Review the heading");
    assert_eq!(rig.listed(&thread)["title"], "Review the heading");
    check_paired_title(rig, &thread, "Review the heading");
}

#[test]
fn paired_privacy_keeps_the_first_line_when_the_harness_adopts_it_after_private_work() {
    let mut rig = rig(HarnessKind::OpenCode);
    let original = "Choose a heading";
    let thread = rig.thread(original, "s-1");
    assert_eq!(rig.listed(&thread)["title"], original);
    second_turn(&rig, &thread, "Draft window", true);
    harness_title(&mut rig, &thread, original);
    check_paired_title(rig, &thread, original);
}

#[test]
fn paired_privacy_keeps_a_repeated_harness_title_after_a_private_turn() {
    let mut rig = rig(HarnessKind::OpenCode);
    let thread = rig.thread("Choose a heading", "s-1");
    harness_title(&mut rig, &thread, "Review the heading");
    second_turn(&rig, &thread, "Draft window", true);
    harness_title(&mut rig, &thread, "Review the heading");
    check_paired_title(rig, &thread, "Review the heading");
}

#[test]
fn paired_privacy_keeps_earlier_titles_but_withholds_a_new_one_when_more_history_is_imported() {
    let original = "Review the heading";
    for (model, imported, expected) in [
        (true, "New harness name", original),
        (false, "New harness name", ""),
        (false, original, original),
    ] {
        let mut rig = rig(HarnessKind::OpenCode);
        let thread = rig.thread("Choose a heading", "s-1");
        if model {
            rig.regenerate(&thread);
            let (run, _) = rig.open_title_run("s-title");
            rig.answer_title(&run, original);
        } else {
            harness_title(&mut rig, &thread, original);
        }
        assert_eq!(rig.listed(&thread)["title"], original);
        rig.svc.shutdown(&mut rig.log).unwrap();
        let local = import_named_history(&rig._dir, &thread, imported, true);
        assert_eq!(local, if model { original } else { imported });
        crate::service_in_process::paired_privacy::check_visible_history(
            &rig._dir,
            &thread,
            expected,
            "Choose a heading",
            "All done.",
        );
    }
}

fn import_named_history(dir: &TempDir, thread: &str, title: &str, aligned: bool) -> String {
    use crowbar_lever::harness::{ImportedTurn, SessionHistory};
    let path = dir.0.join("lever.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    if aligned {
        db.execute(
            "UPDATE turns SET continuation_ref='first' WHERE thread_id=?1 AND turn_number=1",
            [thread],
        )
        .unwrap();
    }
    let cwd: String = db
        .query_row("SELECT cwd FROM threads WHERE id=?1", [thread], |row| row.get(0))
        .unwrap();
    drop(db);
    let store = Store::open(&path, unix_now()).unwrap();
    let history = SessionHistory {
        title: Some(title.into()),
        turns: ["first", "second"]
            .into_iter()
            .map(|id| ImportedTurn {
                reference: Some(id.into()),
                message: format!("Imported {id}"),
                answer: "Imported answer".into(),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    assert!(
        store
            .update_discovered_thread(thread, &cwd, history.title.as_deref(), unix_now() + 10, true)
            .unwrap()
    );
    store
        .import_thread_history(thread, &history, None, unix_now() + 10)
        .unwrap();
    store.thread_title(thread).unwrap().unwrap().0
}

#[test]
fn paired_privacy_withholds_successive_titles_based_on_a_private_name() {
    let mut rig = rig(HarnessKind::OpenCode);
    let thread = rig.thread("Choose a heading", "s-1");
    let mut previous = "<shared-clipboard>Protected text</shared-clipboard>";
    harness_title(&mut rig, &thread, previous);
    for (session, title) in [
        ("s-first", "Review protected text"),
        ("s-next", "Check the protected text"),
    ] {
        rig.regenerate(&thread);
        let (run, prompt) = rig.open_title_run(session);
        assert!(prompt.contains(previous));
        rig.answer_title(&run, title);
        assert_eq!(rig.listed(&thread)["title"], title);
        previous = title;
    }
    second_turn(&rig, &thread, "Draft window", true);
    check_paired_title(rig, &thread, "");
}

fn harness_title(rig: &mut Rig, thread: &str, title: &str) {
    rig.harness.push_event(HarnessEvent::TitleUpdated {
        thread_id: thread.into(),
        title: title.into(),
    });
    rig.read();
    assert_eq!(rig.listed(thread)["title"], title);
}

#[test]
fn paired_privacy_withholds_a_harness_rewrite_after_an_import_without_a_matching_turn() {
    let mut rig = rig(HarnessKind::OpenCode);
    let thread = rig.thread("Choose a heading", "s-1");
    harness_title(&mut rig, &thread, "Review the heading");
    let imported = "Review private notes";
    assert_eq!(import_named_history(&rig._dir, &thread, imported, false), imported);
    harness_title(&mut rig, &thread, "Read the private notes");
    second_turn(&rig, &thread, "Draft window", true);
    check_paired_title(rig, &thread, "");
}

#[test]
fn paired_privacy_withholds_a_harness_rewrite_of_a_fenced_title() {
    let mut rig = rig(HarnessKind::OpenCode);
    let thread = rig.thread("Choose a heading", "s-1");
    harness_title(&mut rig, &thread, "<shared-clipboard>Protected text</shared-clipboard>");
    harness_title(&mut rig, &thread, "Review protected text");
    second_turn(&rig, &thread, "Draft window", true);
    check_paired_title(rig, &thread, "");
}

#[test]
fn paired_privacy_withholds_a_model_rewrite_of_an_idle_external_title() {
    use crowbar_lever::harness::SessionHistory;
    use crowbar_protocol::lever::TurnState;

    let mut rig = rig(HarnessKind::OpenCode);
    let thread = "t-external";
    let original = "Private draft title";
    let store = Store::open(&rig._dir.0.join("lever.db"), unix_now()).unwrap();
    let cwd = rig._dir.0.to_str().unwrap();
    store
        .create_discovered_thread(thread, original, cwd, "fake", "Fake", "external", "ask-first", 1, 2)
        .unwrap();
    store
        .import_thread_history(thread, &SessionHistory::default(), None, 3)
        .unwrap();
    let turn = store.begin_turn(thread, None, "Choose a heading", None, 4).unwrap();
    store.append_answer(thread, turn, "All done.", 5).unwrap();
    store.finish_turn(thread, turn, &TurnState::Done, None, 6).unwrap();
    store.close().unwrap();

    rig.regenerate(thread);
    let (run, prompt) = rig.open_title_run("s-title");
    assert!(prompt.contains(original));
    rig.answer_title(&run, "Revise the private draft");
    assert_eq!(rig.listed(thread)["title"], "Revise the private draft");
    second_turn(&rig, thread, "Draft window", true);
    check_paired_title(rig, thread, "");
}

#[test]
fn paired_privacy_keeps_an_ordinary_harness_title_when_the_model_repeats_it_after_private_work() {
    let mut rig = rig(HarnessKind::OpenCode);
    let thread = rig.thread("Choose a heading", "s-1");
    let original = "Review the heading";
    harness_title(&mut rig, &thread, original);
    second_turn(&rig, &thread, "Draft window", true);
    rig.regenerate(&thread);
    let (run, prompt) = rig.open_title_run("s-title");
    assert!(prompt.contains("Draft window"));
    let said = rig.answer_title(&run, "Title: “Review the heading.”");
    assert!(updates_of(&said, &thread).iter().any(|m| m["titling"] == false));
    rig.harness.push_event(HarnessEvent::TitleUpdated {
        thread_id: thread.clone(),
        title: "Later harness title".into(),
    });
    rig.read();
    assert_eq!(rig.listed(&thread)["title"], original);
    check_paired_title(rig, &thread, original);
}
