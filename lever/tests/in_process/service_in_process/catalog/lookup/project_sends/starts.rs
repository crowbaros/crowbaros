use super::reviews::{ready, session_ready, start_delegate};
use super::*;
use crowbar_lever::harness::{Failure, HarnessSpawnError};
use crowbar_protocol::lever::{FailureCause, StartFailure};

const PAUSE: Duration = Duration::from_secs(600);

struct Started {
    svc: Service,
    handle: FakeHarnessHandle,
    log: Log,
    child: String,
    parent: String,
    _dirs: [TempDir; 2],
}

impl Started {
    fn new(pause: Duration) -> Self {
        let dirs = [TempDir::new(), TempDir::new()];
        let (mut svc, handle, mut log, child) = start_delegate(&dirs[0], None, &dirs[1]);
        svc.set_start_again_after(pause);
        let parent = send_reply(&mut svc, &mut log, &json!({"op":"resume","thread":child}))["parent"]["thread"]
            .as_str()
            .unwrap()
            .to_owned();
        handle.take_calls();
        Self {
            svc,
            handle,
            log,
            child,
            parent,
            _dirs: dirs,
        }
    }

    fn person(&mut self, request: &Value) -> Value {
        send_reply(&mut self.svc, &mut self.log, request)
    }

    fn task(&mut self) -> Value {
        self.svc.on_wake(&mut self.log);
        let request = json!({"op":"tasks","thread":self.parent});
        self.person(&request)["tasks"][0].clone()
    }

    fn exit(&mut self) {
        self.handle.mark_exited(&self.child);
        self.svc.on_wake(&mut self.log);
    }

    fn wait_out(&mut self) {
        self.svc.start_again_after(PAUSE * 4, &mut self.log);
    }

    fn open(&mut self) {
        self.wait_out();
        drive_harness_start(&mut self.svc, &mut self.log, &self.child);
        self.handle.push_event(HarnessEvent::Initialized);
        self.svc.on_harness_readable(&mut self.log);
    }

    fn fail_session(&mut self, failure: Failure) {
        self.handle.push_event(HarnessEvent::SessionFailed {
            thread_id: self.child.clone(),
            turn: 1,
            failure,
            no_models: false,
        });
        self.svc.on_harness_readable(&mut self.log);
    }

    fn briefs(&self) -> usize {
        self.handle
            .calls()
            .iter()
            .filter(|call| matches!(call, RecordedCall::SendPrompt { thread_id, .. } if *thread_id == self.child))
            .count()
    }

    fn harness_runs(&self) -> bool {
        self.svc
            .harness_poll_fds()
            .iter()
            .any(|fd| fd.key.thread_id() == Some(&self.child))
    }

    fn stays_closed(&mut self, why: &str) {
        let spawned = self.handle.spawns();
        for _ in 0..5 {
            self.wait_out();
            self.svc.on_wake(&mut self.log);
        }
        assert!(!self.harness_runs(), "{why}");
        assert_eq!((self.handle.spawns(), self.briefs()), (spawned, 0), "{why}");
    }
}

#[test]
fn an_assignment_whose_harness_exits_early_starts_again_and_sends_its_brief_once() {
    let mut run = Started::new(PAUSE);
    run.exit();
    let waiting = run.task();
    assert_eq!(waiting["state"], "working", "{waiting}");
    assert_eq!(
        waiting["retry"],
        json!({"attempt":2,"limit":3,"reason":"exited","state":"waiting"})
    );
    run.open();
    let started = run.task();
    assert_eq!(started["retry"]["state"], "started", "{started}");
    assert_eq!(
        (&started["child"], &started["started"]),
        (&waiting["child"], &waiting["started"])
    );
    let child = run.child.clone();
    ready(&mut run.svc, &run.handle, &mut run.log, &child, neon());
    assert_eq!(run.briefs(), 1);
    finish_turn(&mut run.svc, &run.handle, &mut run.log, &child, 1);
    let done = run.task();
    assert_eq!(
        (&done["state"], &done["retry"]["attempt"]),
        (&json!("done"), &json!(2)),
        "{done}"
    );
    assert_eq!(run.briefs(), 1);
}

#[test]
fn starts_run_out_and_the_report_is_ready_without_anything_sent() {
    let mut run = Started::new(PAUSE);
    let spawned = run.handle.spawns();
    for attempt in [2, 3] {
        run.exit();
        let task = run.task();
        assert_eq!(task["retry"]["attempt"], attempt, "{task}");
        let wait = run.svc.poll_timeout_ms();
        assert!((0..=2_400_000).contains(&wait), "{wait}");
        run.open();
    }
    run.exit();
    let failed = run.task();
    assert_eq!(failed["state"], "failed", "{failed}");
    assert_eq!(
        failed["retry"],
        json!({"attempt":3,"limit":3,"reason":"exited","state":"unsent"})
    );
    assert_eq!(
        failed["error"],
        "The harness stopped before it was ready. Open the child thread to check what happened."
    );
    assert_eq!(failed["recovery"], Value::Null);
    assert_eq!((run.handle.spawns() - spawned, run.briefs()), (2, 0));
    assert_eq!(failed["return_pending"], true, "{failed}");
}

#[test]
fn a_start_that_fails_names_its_cause_only_in_levers_own_words() {
    let own = "Codex access has changed. Choose access before continuing this thread.";
    let theirs = "Private provider detail".to_owned();
    let unknown = "The task failed during setup. Open the child thread to check what happened.";
    for (failure, told) in [
        (Failure::from(own), own),
        (Failure::from(theirs.clone()), unknown),
        (
            Failure::new(theirs.clone(), Some(FailureCause::UsageLimit)),
            "has reached a usage limit.",
        ),
        (
            Failure::new(theirs, Some(FailureCause::NotSignedIn)),
            "needs you to sign in.",
        ),
    ] {
        let mut run = Started::new(PAUSE);
        run.open();
        run.fail_session(failure);
        let task = run.task();
        assert_eq!(task["state"], "failed", "{task}");
        assert!(task["error"].as_str().unwrap().ends_with(told), "{task}");
        assert_eq!(run.briefs(), 0);
    }
}

#[test]
fn every_way_to_close_an_assignment_cancels_its_next_start() {
    for action in [
        "stop-child",
        "stop-parent",
        "stop-all",
        "stop-group",
        "archive-child",
        "archive-parent",
    ] {
        let mut run = Started::new(PAUSE);
        run.exit();
        let task = run.task();
        assert_eq!(task["retry"]["state"], "waiting", "{action} {task}");
        let request = match action {
            "stop-child" => json!({"op":"stop","thread":run.child}),
            "stop-parent" => json!({"op":"stop","thread":run.parent}),
            "stop-all" => json!({"op":"stop-all"}),
            "stop-group" => json!({"op":"stop-group","thread":run.parent,"group":task["group"]}),
            "archive-child" => json!({"op":"archive","thread":run.child,"archived":true}),
            _ => json!({"op":"archive","thread":run.parent,"archived":true}),
        };
        let reply = run.person(&request);
        assert!(reply["reply"] != "error", "{action} {reply}");
        let ended = run.task();
        assert_eq!(ended["state"], "stopped", "{action} {ended}");
        assert_eq!(ended["retry"]["state"], "unsent", "{action} {ended}");
        run.stays_closed(action);
    }
}

#[test]
fn only_a_failure_that_can_pass_starts_again() {
    for reason in [
        StartFailure::Exited,
        StartFailure::Resources,
        StartFailure::Unreachable,
        StartFailure::FolderCheck,
    ] {
        let mut run = Started::new(PAUSE);
        run.fail_session(Failure::passing("The start failed.", reason.clone()));
        let task = run.task();
        assert_eq!(task["retry"]["reason"], reason.as_str(), "{task}");
        assert!(!run.harness_runs(), "{reason}");
    }
    let mut run = Started::new(PAUSE);
    run.fail_session(Failure::new("No route", Some(FailureCause::Unreachable)));
    assert_eq!(run.task()["retry"]["reason"], "unreachable");
    for cause in FailureCause::KNOWN
        .iter()
        .filter(|cause| **cause != FailureCause::Unreachable)
        .cloned()
        .map(Some)
        .chain([None])
    {
        let mut run = Started::new(PAUSE);
        run.fail_session(Failure::new("Refused", cause.clone()));
        let task = run.task();
        assert_eq!(
            (&task["state"], &task["retry"]),
            (&json!("failed"), &Value::Null),
            "{cause:?}"
        );
        run.stays_closed("refused");
    }
}

#[test]
fn a_sent_brief_is_never_sent_again_by_lever() {
    for ending in ["exit", "unreachable"] {
        let mut run = Started::new(Duration::ZERO);
        let child = run.child.clone();
        ready(&mut run.svc, &run.handle, &mut run.log, &child, neon());
        assert_eq!(run.briefs(), 1);
        if ending == "exit" {
            run.exit();
        } else {
            run.handle.push_event(HarnessEvent::PromptFinished {
                thread_id: child,
                turn: 1,
                outcome: TurnOutcome::Failed(Failure::new("Lost", Some(FailureCause::Unreachable))),
            });
            run.svc.on_harness_readable(&mut run.log);
        }
        let task = run.task();
        let expected = if ending == "exit" { "interrupted" } else { "failed" };
        assert_eq!(
            (&task["state"], &task["retry"]),
            (&json!(expected), &Value::Null),
            "{task}"
        );
        if ending == "exit" {
            assert_eq!(task["recovery"]["state"], "uncertain", "{task}");
        }
        for _ in 0..5 {
            run.svc.on_wake(&mut run.log);
        }
        assert_eq!(run.briefs(), 1, "{ending}");
    }
}

#[test]
fn a_system_with_no_room_for_the_harness_is_tried_again() {
    let mut run = Started::new(PAUSE);
    run.handle
        .fail_next_start(HarnessSpawnError::Resources("no process to spare".into()));
    run.exit();
    run.wait_out();
    let task = run.task();
    assert_eq!(task["retry"]["reason"], "resources", "{task}");
    assert_eq!(task["retry"]["attempt"], 3, "{task}");
    run.open();
    let child = run.child.clone();
    ready(&mut run.svc, &run.handle, &mut run.log, &child, neon());
    assert_eq!(run.briefs(), 1);
}

#[test]
fn a_folder_check_without_an_answer_is_tried_again_in_a_new_session() {
    let mut run = Started::new(PAUSE);
    let child = run.child.clone();
    session_ready(&mut run.svc, &run.handle, &mut run.log, &child, neon());
    run.svc.on_wake(&mut run.log);
    run.svc.expire_project_checks_for_test();
    let task = run.task();
    assert_eq!(task["retry"]["reason"], "folder-check", "{task}");
    assert_eq!(task["retry"]["state"], "waiting", "{task}");
    assert_eq!(run.briefs(), 0);
    run.open();
    session_ready(&mut run.svc, &run.handle, &mut run.log, &child, neon());
    wait_for_project_prompt(&mut run.svc, &run.handle, &mut run.log, &child, 1);
    assert_eq!(run.briefs(), 1);
}

#[test]
fn a_harness_that_lever_gave_up_on_does_not_start_again() {
    let mut run = Started::new(PAUSE);
    run.handle.set_fault("did what a read-only session must not");
    run.exit();
    let task = run.task();
    assert_eq!(
        (&task["state"], &task["retry"]),
        (&json!("interrupted"), &Value::Null),
        "{task}"
    );
    run.stays_closed("a fault");
}

#[test]
fn a_start_that_is_refused_ends_the_task_with_its_own_cause() {
    let mut run = Started::new(PAUSE);
    run.exit();
    run.open();
    run.fail_session(Failure::new(
        "Private refusal".to_owned(),
        Some(FailureCause::NotSignedIn),
    ));
    let task = run.task();
    assert_eq!(task["state"], "failed", "{task}");
    assert_eq!(task["retry"]["attempt"], 2, "{task}");
    assert!(
        task["error"].as_str().unwrap().contains("needs you to sign in"),
        "{task}"
    );
    run.stays_closed("refused");
}

#[test]
fn a_harness_the_person_turns_off_during_the_wait_does_not_start_and_the_task_says_so() {
    for reason in StartFailure::KNOWN {
        for delegation in [false, true] {
            let mut run = Started::new(PAUSE);
            run.fail_session(Failure::passing("The start failed.", reason.clone()));
            let mut instance = run.person(&json!({"op":"instances"}))["instances"][0].clone();
            instance["enabled"] = json!(false);
            let (request, expected) = if delegation {
                let off = json!({"op":"set-delegation","expected":{},"delegation":{"disabled":["fake"]}});
                (off, "Delegation is disabled")
            } else {
                (
                    json!({"op":"update-instance","instance":instance}),
                    "became unavailable",
                )
            };
            let changed = run.person(&request);
            assert_ne!(changed["reply"], "error", "{changed}");
            let spawned = run.handle.spawns();
            run.wait_out();
            let task = run.task();
            assert_eq!(task["state"], "failed", "{task}");
            assert!(task["error"].as_str().unwrap().contains(expected), "{reason} {task}");
            assert_eq!(run.handle.spawns(), spawned);
            run.stays_closed("turned off");
        }
    }
}
