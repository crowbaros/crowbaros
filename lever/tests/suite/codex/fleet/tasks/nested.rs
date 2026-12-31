mod ownership;

use super::*;
use crate::codex::{limited_task, promotion};
use crowbar_protocol::lever::TaskSummary;

struct Nested {
    origin: Machine,
    owner: Machine,
    parent: String,
    group: String,
    task: String,
    route: UnixStream,
    address: SocketAddr,
}

fn local(machine: &mut Machine, key: &str, brief: &str) -> (String, String) {
    let reply = call(&mut machine.person, limited_task(&machine.thread, key, brief));
    assert_eq!(reply["reply"], "delegated", "{reply}");
    (
        reply["tasks"][0]["child"].as_str().unwrap().into(),
        reply["group"].as_str().unwrap().into(),
    )
}

impl Nested {
    fn start(brief: &str) -> Self {
        let mut origin = Machine::new();
        std::fs::remove_file(origin.directory.0.join("limited-tools")).unwrap();
        let owner = Machine::new();
        let pair = pair_machines(&origin.lever, &owner.lever);
        let (route, address) = owner.route(&pair);
        let (reader, group) = local(&mut origin, "read", "wait");
        wait_until("the local delegate to start", || {
            resume(&mut origin.person, &reader)["turns"][0]["answer"] == "waiting"
        });
        let parent = std::mem::replace(&mut origin.thread, reader);
        let (_, tasks) = origin.start_group("review", vec![member(&pair, &owner, brief)]);
        let task = tasks.into_iter().next().unwrap();
        let receipt = origin.status(&task, address, false);
        assert!(receipt.child.is_some());
        Self {
            origin,
            owner,
            parent,
            group,
            task,
            route,
            address,
        }
    }

    fn outer(&mut self) -> TaskSummary {
        let page = call(&mut self.origin.person, json!({"op":"tasks","thread":self.parent}));
        let mut rows: Vec<TaskSummary> = serde_json::from_value(page["tasks"].clone()).unwrap();
        rows.retain(|row| row.group == self.group);
        assert_eq!(rows.len(), 1);
        rows.remove(0)
    }

    fn synced(&mut self) -> State {
        self.origin.status(&self.task, self.address, false).state
    }

    fn stop(&mut self) {
        let stop = json!({"op":"stop-group","thread":self.parent,"group":self.group});
        assert_eq!(call(&mut self.origin.person, stop)["reply"], "ok");
        self.origin.wait_for("stopped", 1);
    }
}

fn heading(task: &TaskSummary) -> Option<&'static str> {
    TaskSummary::group_status(std::slice::from_ref(task))
}

#[test]
fn paired_questions_and_local_decisions_reach_the_outer_task_only_while_confirmed() {
    for (brief, state) in [
        ("Review questions", State::Question),
        ("Repeated prompts", State::LocalDecision),
    ] {
        let mut work = Nested::start(brief);
        let db = work.owner.db();
        wait_until("the assigned machine to have a decision", || {
            db.query_row("SELECT count(*) FROM requests WHERE state='waiting'", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
                == 1
        });
        assert_eq!(work.synced(), state);
        assert_eq!(work.origin.tasks()[0]["waiting"], true);
        let asked = work.outer();
        lifecycle::miss_contact(&mut work.origin, &work.task);
        assert!(!work.outer().waiting);
        assert_eq!(work.synced(), state);
        let again = work.outer();
        work.stop();
        assert!(!work.outer().waiting);
        assert!(asked.waiting && again.waiting, "{asked:?}");
    }
}

#[test]
fn an_outer_group_stop_names_the_paired_tasks_parent_and_waits_for_confirmation() {
    let mut work = Nested::start("wait");
    std::mem::swap(&mut work.parent, &mut work.origin.thread);
    let (other, _) = local(&mut work.origin, "beside", "part 2");
    std::mem::swap(&mut work.parent, &mut work.origin.thread);
    wait_until("the sibling to start", || {
        work.origin.directory.0.join("ready-2").exists()
    });
    let (message, history) = {
        let terminal = promotion::terminal(&work.origin.directory.0, &work.origin.lever);
        let (ok, message) = terminal(&["stop-group", &work.parent, &work.group], "");
        assert!(ok, "{message}");
        work.origin.wait_for("stopped", 1);
        assert_eq!(resume(&mut work.origin.person, &other)["turns"][0]["state"], "working");
        assert_eq!(work.owner.tasks()[0]["state"], "working");
        let (ok, history) = terminal(&["tasks", &work.parent], "");
        assert!(ok, "{history}");
        (message, history)
    };
    assert_eq!(work.origin.tasks()[0]["fleet"]["state"], "stopping");
    let pending = work.outer();
    work.origin.restart();
    let saved = work.outer();
    let mut watcher = handshake(&work.origin.lever.person);
    watcher.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
    resume(&mut watcher, &work.parent);
    work.synced();
    work.owner.wait_for("stopped", 1);
    assert_eq!(work.synced(), State::Stopped);
    let confirmed = work.outer();
    assert_eq!(heading(&confirmed), Some("Group stopped"));
    assert_eq!(heading(&pending), Some("Stopping group"));
    assert_eq!(heading(&saved), Some("Stopping group"));
    assert!(confirmed.supersedes(&saved) && !saved.supersedes(&confirmed));
    assert!(
        history.contains("Stopping group") && history.contains(&work.origin.thread),
        "{history}"
    );
    assert!(
        message.contains("fleet sync") && message.contains(&work.origin.thread),
        "{message}"
    );
    read_until(&mut watcher, |e| {
        e["event"] == "task" && e["task"]["id"] == confirmed.id && e["task"]["delegates"].is_null()
    });
}

#[test]
fn stopping_an_interrupted_branch_updates_its_earlier_row_until_confirmation() {
    for group in [true, false] {
        let mut work = Nested::start("wait");
        work.origin.restart();
        let before = work.outer();
        assert_eq!(before.state, crowbar_protocol::lever::TaskState::Interrupted);
        let stop = if group {
            json!({"op":"stop-group","thread":work.parent,"group":work.group})
        } else {
            json!({"op":"stop","thread":work.parent})
        };
        let reply = call(&mut work.origin.person, stop);
        assert_eq!(reply["reply"], "ok", "{reply}");
        let pending = work.outer();
        if group {
            assert_eq!(heading(&pending), Some("Stopping group"));
        }
        assert_eq!(
            pending.pending_stop_threads(&work.parent).collect::<Vec<_>>(),
            [&work.origin.thread]
        );
        assert!(
            pending.supersedes(&before) && !before.supersedes(&pending),
            "{before:?} {pending:?}"
        );
        work.synced();
        work.owner.wait_for("stopped", 1);
        assert_eq!(work.synced(), State::Stopped);
        let confirmed = work.outer();
        if group {
            assert_eq!(heading(&confirmed), Some("Group stopped"));
        }
        assert!(confirmed.pending_stop_threads(&work.parent).next().is_none());
        assert!(confirmed.supersedes(&pending) && !pending.supersedes(&confirmed));
    }
}

#[test]
fn closing_a_lost_nested_stop_preserves_the_unknown_outcome_for_the_parent() {
    let mut work = Nested::start("wait");
    work.stop();
    let pending = work.outer();
    drop(work.route);
    lifecycle::miss_contact(&mut work.origin, &work.task);
    assert_eq!(lifecycle::close(&mut work.origin, &work.task)["result"], "closed-task");
    work.origin.restart();
    let rows = call(&mut work.origin.person, json!({"op":"tasks","thread":work.parent}));
    let closed: TaskSummary = serde_json::from_value(rows["tasks"][0].clone()).unwrap();
    assert_eq!(work.owner.tasks()[0]["state"], "working");
    assert_eq!(heading(&closed), Some("Stop unconfirmed"));
    assert!(closed.supersedes(&pending) && !pending.supersedes(&closed));
}

#[test]
fn stopping_a_nested_group_after_a_missed_contact_clears_stop_on_the_outer_row() {
    let mut work = Nested::start("wait");
    let sent = call(
        &mut work.origin.person,
        json!({"op":"send","thread":work.parent,"text":"wait"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let stop = json!({"op":"stop","thread":work.parent,"turn":sent["turn"]});
    assert_eq!(call(&mut work.origin.person, stop)["reply"], "ok");
    wait_until("the parent to stop", || {
        resume(&mut work.origin.person, &work.parent)["turns"][1]["state"] == "stopped"
    });
    let middle = work.outer().id;
    std::mem::swap(&mut work.parent, &mut work.origin.thread);
    let reply = lifecycle::cancel(&mut work.origin, json!({"task":middle}));
    assert_eq!(reply["reply"], "ok", "{reply}");
    std::mem::swap(&mut work.parent, &mut work.origin.thread);
    work.origin.wait_for("stopped", 1);
    lifecycle::miss_contact(&mut work.origin, &work.task);
    let before = work.outer();
    assert!(before.group_work_pending && before.can_stop_group(), "{before:?}");
    let mut watcher = handshake(&work.origin.lever.person);
    watcher.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
    resume(&mut watcher, &work.parent);
    let group = work.origin.tasks().remove(0)["group"].clone();
    let request = json!({"op":"stop-group","thread":work.origin.thread,"group":group});
    assert_eq!(call(&mut work.origin.person, request)["reply"], "ok");
    let after = work.outer();
    assert!(!after.can_stop_group() && after.supersedes(&before), "{after:?}");
    assert_eq!(work.owner.tasks()[0]["state"], "working");
    let expected = serde_json::to_value(after).unwrap();
    read_until(&mut watcher, |event| {
        event["event"] == "task" && event["task"] == expected
    });
}

#[test]
fn stopping_only_the_inner_group_updates_an_interrupted_outer_assignment() {
    let mut work = Nested::start("wait");
    work.origin.restart();
    let before = work.outer();
    let mut watcher = handshake(&work.origin.lever.person);
    watcher.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
    resume(&mut watcher, &work.parent);
    let group = work.origin.tasks().remove(0)["group"].clone();
    let request = json!({"op":"stop-group","thread":work.origin.thread,"group":group});
    assert_eq!(call(&mut work.origin.person, request)["reply"], "ok");
    let pending = work.outer();
    assert!(!pending.group_stopped);
    assert_eq!(
        pending.pending_stop_threads(&work.parent).collect::<Vec<_>>(),
        [&work.origin.thread]
    );
    assert!(pending.supersedes(&before) && !before.supersedes(&pending));
    read_until(&mut watcher, |e| {
        e["event"] == "task"
            && e["task"]["id"] == pending.id
            && e["task"]["delegates"]["pending_stops"][0] == work.origin.thread
    });
    work.synced();
    work.owner.wait_for("stopped", 1);
    assert_eq!(work.synced(), State::Stopped);
    let confirmed = work.outer();
    assert!(confirmed.supersedes(&pending) && !pending.supersedes(&confirmed));
    assert!(confirmed.pending_stop_threads(&work.parent).next().is_none());
}

#[test]
fn closing_the_remote_wait_before_stopping_the_group_cannot_confirm_a_stop() {
    let mut work = Nested::start("wait");
    lifecycle::miss_contact(&mut work.origin, &work.task);
    assert_eq!(lifecycle::close(&mut work.origin, &work.task)["result"], "closed-task");
    assert_ne!(heading(&work.outer()), Some("Stop unconfirmed"));
    work.stop();
    assert_eq!(heading(&work.outer()), Some("Stop unconfirmed"));
    work.origin.restart();
    assert_eq!(heading(&work.outer()), Some("Stop unconfirmed"));
    assert_eq!(work.owner.tasks()[0]["state"], "working");
}

#[test]
fn a_working_child_confirmed_independent_releases_the_pending_stop_in_the_open_parent() {
    let mut work = Nested::start("wait");
    work.stop();
    let pending = work.outer();
    assert_eq!(heading(&pending), Some("Stopping group"));
    let mut watcher = handshake(&work.origin.lever.person);
    watcher.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
    resume(&mut watcher, &work.parent);
    let row = work.owner.tasks().remove(0);
    let action = json!({"op":"promote","thread":row["child"]["thread"],"task":row["id"]});
    assert_eq!(call(&mut work.owner.person, action)["reply"], "ok");
    let receipt = work.origin.status(&work.task, work.address, false);
    assert!(receipt.independent);
    assert_eq!(receipt.state, State::Working);
    let released = work.outer();
    assert_eq!(heading(&released), Some("Group stopped"));
    assert!(released.supersedes(&pending) && !pending.supersedes(&released));
    read_until(&mut watcher, |e| {
        e["event"] == "task" && e["task"]["id"] == released.id && e["task"]["delegates"].is_null()
    });
}

fn follow_up(hold: bool) -> Nested {
    let origin = Machine::new();
    std::fs::remove_file(origin.directory.0.join("limited-tools")).unwrap();
    follow_up_in(origin, hold)
}

fn follow_up_in(mut origin: Machine, hold: bool) -> Nested {
    let owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (route, address) = owner.route(&pair);
    let (reader, group) = local(&mut origin, "read", "part 1");
    wait_until("first assignment", || origin.directory.0.join("ready-1").exists());
    let parent = std::mem::replace(&mut origin.thread, reader);
    if hold {
        let (child, _) = local(&mut origin, "hold", "wait");
        wait_until("work below the reader", || {
            resume(&mut origin.person, &child)["turns"][0]["answer"] == "waiting"
        });
    }
    origin.release(1);
    wait_until("reader to finish its turn", || {
        resume(&mut origin.person, &origin.thread)["turns"][0]["state"] == "done"
    });
    if !hold {
        wait_until("assignment complete before follow-up", || {
            call(&mut origin.person, json!({"op":"tasks","thread":parent}))["tasks"][0]["state"] == "done"
        });
    }
    let reply = call(
        &mut origin.person,
        json!({"op":"send","thread":origin.thread,"text":"wait"}),
    );
    assert_eq!(reply["reply"], "sent", "{reply}");
    wait_until("the person’s follow-up", || {
        resume(&mut origin.person, &origin.thread)["turns"][1]["answer"] == "waiting"
    });
    let assignment = FleetRequest::Assign {
        thread: origin.thread.clone(),
        turn: 2,
        key: "remote".into(),
        purpose: None,
        assignments: vec![member(&pair, &owner, "wait")],
    };
    let FleetReply::Assigned { mut tasks, .. } = request(&mut origin.person, assignment) else {
        panic!("expected a paired assignment on the follow-up")
    };
    let task = tasks.remove(0);
    assert_eq!(origin.status(&task, address, false).state, State::Working);
    Nested {
        origin,
        owner,
        parent,
        group,
        task,
        route,
        address,
    }
}

#[test]
fn only_the_persons_stop_reaches_a_paired_assignment_given_in_a_follow_up() {
    for by_person in [false, true] {
        let mut work = follow_up(true);
        if !by_person {
            std::mem::swap(&mut work.parent, &mut work.origin.thread);
            let reply = lifecycle::cancel(&mut work.origin, json!({"group":work.group}));
            assert_eq!(reply["reply"], "ok", "{reply}");
            assert!(!reply["message"].as_str().unwrap_or_default().contains("fleet sync"));
            std::mem::swap(&mut work.parent, &mut work.origin.thread);
            assert_eq!(work.synced(), State::Working);
            assert!(work.outer().pending_stop_threads(&work.parent).next().is_none());
            continue;
        }
        let (ok, message) = promotion::terminal(&work.origin.directory.0, &work.origin.lever)(
            &["stop-group", &work.parent, &work.group],
            "",
        );
        assert!(ok, "{message}");
        wait_until("the follow-up to stop", || {
            resume(&mut work.origin.person, &work.origin.thread)["turns"][1]["state"] == "stopped"
        });
        assert_eq!(
            work.origin.tasks().iter().find(|t| t["id"] == work.task).unwrap()["fleet"]["state"],
            "stopping"
        );
        assert_eq!(heading(&work.outer()), Some("Stopping group"));
        assert!(
            message.contains("fleet sync") && message.contains(&work.origin.thread),
            "{message}"
        );
        work.origin.restart();
        assert_eq!(heading(&work.outer()), Some("Stopping group"));
        work.synced();
        work.owner.wait_for("stopped", 1);
        assert_eq!(work.synced(), State::Stopped);
        assert_eq!(heading(&work.outer()), Some("Group stopped"));
    }
}

#[test]
fn a_thread_stop_includes_paired_work_after_a_completed_assignment() {
    let mut work = follow_up(false);
    let before = work.outer();
    assert_eq!(before.state, crowbar_protocol::lever::TaskState::Done);
    let mut watcher = handshake(&work.origin.lever.person);
    watcher.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
    resume(&mut watcher, &work.parent);
    let (ok, message) =
        promotion::terminal(&work.origin.directory.0, &work.origin.lever)(&["--stop", &work.parent], "");
    assert!(ok, "{message}");
    assert_eq!(work.origin.tasks()[0]["fleet"]["state"], "stopping");
    assert!(
        message.contains("fleet sync") && message.contains(&work.origin.thread),
        "{message}"
    );
    let pending = work.outer();
    assert_eq!(pending.state, before.state);
    assert!(pending.supersedes(&before) && !before.supersedes(&pending));
    read_until(&mut watcher, |e| {
        e["event"] == "task"
            && e["task"]["id"] == pending.id
            && e["task"]["delegates"]["pending_stops"][0] == work.origin.thread
    });
    work.origin.restart();
    assert_eq!(
        work.outer().pending_stop_threads(&work.parent).next(),
        Some(work.origin.thread.as_str())
    );
    work.synced();
    work.owner.wait_for("stopped", 1);
    assert_eq!(work.synced(), State::Stopped);
    let confirmed = work.outer();
    assert_eq!(confirmed.state, before.state);
    assert!(confirmed.pending_stop_threads(&work.parent).next().is_none());
    assert!(confirmed.supersedes(&pending) && !pending.supersedes(&confirmed));
    let runtime = TempDir::new();
    let (ok, page) = promotion::terminal(&runtime.0, &work.origin.lever)(&["tasks", &work.parent], "");
    assert!(
        ok && !page.contains(&format!("crowbar-agent tasks {}", work.origin.thread)),
        "{page}"
    );
}

#[test]
fn a_group_stop_includes_an_already_stopping_follow_up() {
    let mut work = follow_up(true);
    let group = work.origin.tasks().into_iter().find(|t| t["id"] == work.task).unwrap()["group"].clone();
    let request = json!({"op":"stop-group","thread":work.origin.thread,"group":group});
    assert_eq!(call(&mut work.origin.person, request)["reply"], "ok");
    assert!(work.outer().pending_stop_threads(&work.parent).next().is_none());
    let (ok, message) = promotion::terminal(&work.origin.directory.0, &work.origin.lever)(
        &["stop-group", &work.parent, &work.group],
        "",
    );
    assert!(ok, "{message}");
    assert!(
        message.contains("fleet sync") && message.contains(&work.origin.thread),
        "{message}"
    );
    work.origin.restart();
    assert_eq!(heading(&work.outer()), Some("Stopping group"));
    assert_eq!(work.owner.tasks()[0]["state"], "working");
}

#[test]
fn a_group_stop_does_not_confirm_a_closed_follow_up() {
    let mut work = follow_up(true);
    lifecycle::miss_contact(&mut work.origin, &work.task);
    assert_eq!(lifecycle::close(&mut work.origin, &work.task)["result"], "closed-task");
    assert!(work.outer().delegates_status().is_none_or(|s| !s.contains("Stop")));
    let request = json!({"op":"stop-group","thread":work.parent,"group":work.group});
    assert_eq!(call(&mut work.origin.person, request)["reply"], "ok");
    assert_eq!(heading(&work.outer()), Some("Stop unconfirmed"));
    work.origin.restart();
    assert_eq!(heading(&work.outer()), Some("Stop unconfirmed"));
    assert_eq!(work.owner.tasks()[0]["state"], "working");
}

#[test]
fn a_thread_stop_still_reports_a_wait_closed_after_interruption() {
    let mut work = Nested::start("wait");
    work.origin.restart();
    lifecycle::miss_contact(&mut work.origin, &work.task);
    assert_eq!(lifecycle::close(&mut work.origin, &work.task)["result"], "closed-task");
    assert!(work.outer().delegates_status().is_none());
    let request = json!({"op":"stop","thread":work.parent});
    assert_eq!(call(&mut work.origin.person, request)["reply"], "ok");
    assert!(work.outer().delegates.as_ref().is_some_and(|d| d.stop_unconfirmed));
    assert_eq!(work.owner.tasks()[0]["state"], "working");
}

#[test]
fn deleting_the_local_delegate_cannot_confirm_an_unknown_stop() {
    let mut work = Nested::start("wait");
    work.stop();
    lifecycle::miss_contact(&mut work.origin, &work.task);
    assert_eq!(lifecycle::close(&mut work.origin, &work.task)["result"], "closed-task");
    let before = work.outer();
    assert_eq!(heading(&before), Some("Stop unconfirmed"));
    let delete = json!({"op":"delete","thread":work.origin.thread});
    assert_eq!(call(&mut work.origin.person, delete)["reply"], "deleted");
    let deleted = work.outer();
    assert!(deleted.child.is_none() && deleted.supersedes(&before));
    assert_eq!(heading(&deleted), Some("Stop unconfirmed"));
    work.origin.restart();
    assert_eq!(heading(&work.outer()), Some("Stop unconfirmed"));
    assert_eq!(work.owner.tasks()[0]["state"], "working");
}

#[test]
fn cancelling_the_outer_task_or_group_tells_the_agent_where_the_person_must_confirm_stop() {
    for by_group in [true, false] {
        let mut work = Nested::start("wait");
        let choice = if by_group {
            json!({"group":work.group})
        } else {
            json!({"task":work.outer().id})
        };
        std::mem::swap(&mut work.parent, &mut work.origin.thread);
        let reply = lifecycle::cancel(&mut work.origin, choice);
        assert_eq!(reply["reply"], "ok", "{reply}");
        let message = reply["message"].as_str().unwrap_or_default();
        assert!(
            message.contains("fleet sync") && message.contains(&work.parent),
            "{reply}"
        );
    }
}

#[test]
fn answering_or_detaching_clears_the_outer_decision_and_spares_independent_work() {
    for detach in [false, true] {
        let mut work = Nested::start("Review questions");
        wait_until("the paired question", || work.owner.tasks()[0]["waiting"] == true);
        let question = work.origin.status(&work.task, work.address, false);
        assert_eq!(question.state, State::Question);
        assert!(work.outer().waiting);
        if detach {
            let row = work.owner.tasks().remove(0);
            let action = json!({"op":"promote","thread":row["child"]["thread"],"task":row["id"]});
            assert_eq!(call(&mut work.owner.person, action)["reply"], "ok");
            assert!(work.origin.status(&work.task, work.address, false).independent);
        } else {
            let result = receipt(request(&mut work.origin.person, decide(&question, work.address)));
            assert!(result.answered.is_some());
            work.owner.wait_for("done", 1);
            assert_eq!(work.synced(), State::Done);
        }
        assert!(!work.outer().waiting);
        work.stop();
        let stopped = work.outer();
        assert_eq!(heading(&stopped), Some("Group stopped"));
        assert!(stopped.pending_stop_threads(&work.parent).next().is_none());
        if detach {
            assert_eq!(work.owner.tasks()[0]["state"], "working");
        }
    }
}
