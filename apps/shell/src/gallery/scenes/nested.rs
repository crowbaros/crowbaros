// SPDX-License-Identifier: MIT
use super::*;
use crate::agent::types::ThreadSummary;
use crowbar_protocol::lever::{
    DelegateAccess, PendingRequest, RecoveryState, RequestLink, StartNeed, TaskChanges, TaskChild, TaskDelegates,
    TaskParent, TaskPrerequisite, TaskRecovery, TaskReport, TaskState, TaskSummary,
};

const FOLDER: &str = "/home/crowbar/checkouts/tide";

#[derive(Clone)]
struct Given {
    thread: &'static str,
    title: &'static str,
    parent: &'static str,
    stands: &'static str,
    ago: i64,
    group: &'static str,
    delegates: Option<TaskDelegates>,
    activity: Option<&'static str>,
}

const AFTER: &str = "Check the worker after a crash";

impl Given {
    fn group(&self) -> String {
        format!("{}-work", self.parent)
    }

    fn link(&self) -> TaskParent {
        TaskParent {
            system_copy: None,
            fleet: None,
            access: DelegateAccess::Parent,
            mode: "full-access".into(),
            independent: false,
            activity: None,
            thread: self.parent.into(),
            turn: 1,
            group: self.group(),
            task: self.thread.into(),
        }
    }

    fn listed(&self) -> ThreadSummary {
        let stands = if self.stands == "ended" { "done" } else { self.stands };
        let mut row = summary(self.thread, self.title, FOLDER, stands, 4, 0);
        row.started = unix_now() - self.ago;
        row.turns = 1;
        row.mode = Some("full-access".into());
        row.parent = Some(Box::new(self.link()));
        row.waiting |= self.stands == "interrupted";
        if self.stands == "waiting" {
            row.pending.push(PendingRequest {
                link: RequestLink {
                    thread: self.thread.into(),
                    turn: 1,
                    request: "slow-disk".into(),
                    share: false,
                },
                title: "Which disk limit should I use?".into(),
            });
        }
        row
    }

    fn task(&self, position: u64) -> TaskSummary {
        TaskSummary {
            role: None,
            system_copy: None,
            fleet: None,
            access: DelegateAccess::Parent,
            mode: "full-access".into(),
            why: None,
            copy: None,
            changes: None,
            discussion: None,
            recovery: None,
            retry: None,
            waiting: matches!(self.thread, "limits" | "disk"),
            delegates: self.delegates.clone(),
            group_stopped: false,
            group_work_pending: false,
            stopping: false,
            pause: None,
            return_pending: false,
            report: Default::default(),
            independent: false,
            id: self.thread.into(),
            group: self.group(),
            group_purpose: Some(self.group.into()),
            purpose: Some(self.title.into()),
            turn: 1,
            position,
            state: match self.stands {
                "ended" => TaskState::Done,
                "after" => TaskState::Starting,
                "interrupted" => TaskState::Interrupted,
                _ => TaskState::Working,
            },
            instance: "opencode".into(),
            model: "anthropic/claude-sonnet-5-5".into(),
            effort: None,
            child: (self.stands != "after").then(|| TaskChild {
                thread: self.thread.into(),
                turn: 1,
            }),
            started: unix_now() - self.ago,
            ended: matches!(self.stands, "ended" | "interrupted").then(|| unix_now() - 41),
            error: (self.stands == "interrupted")
                .then(|| "The task was interrupted. Check the child thread for saved work before continuing.".into()),
            activity: self.activity.map(str::to_owned),
            progress_turn: None,
            prompt_may_have_been_sent: (self.stands == "interrupted").then_some(true),
            excerpt: (self.stands == "ended").then(|| "A crash leaves the next attempt without its count.".into()),
            at: None,
            seq: None,
            overlaps: Vec::new(),
            after: if self.stands == "after" {
                vec![TaskPrerequisite {
                    task: "worker".into(),
                    position: 1,
                    purpose: Some(AFTER.into()),
                    state: TaskState::Working,
                }]
            } else {
                Vec::new()
            },
            project_limit: None,
            needs: None,
        }
    }
}

fn given() -> [Given; 7] {
    let part = |thread, title, stands, delegates, activity| Given {
        thread,
        title,
        parent: "top",
        stands,
        ago: 312,
        group: "Retry policy fix",
        delegates: Some(delegates),
        activity,
    };
    let below = |parent, group, thread, title, stands, ago, activity| Given {
        thread,
        title,
        parent,
        stands,
        ago,
        group,
        delegates: None,
        activity,
    };
    let waits = |working| TaskDelegates {
        working,
        awaited: true,
        ..Default::default()
    };
    let works = TaskDelegates {
        working: 1,
        ..Default::default()
    };
    let crash = "Recovery after a crash";
    [
        part("restart", "Trace restart recovery", "done", waits(2), None),
        part(
            "tests",
            "Add restart tests",
            "working",
            works,
            Some("Editing tests/test_restart.py"),
        ),
        part("limits", "Check the queue limits", "done", waits(1), None),
        below(
            "restart",
            crash,
            "store",
            "Check the store after a crash",
            "working",
            190,
            Some("Reading worker/store.py"),
        ),
        below(
            "restart",
            crash,
            "worker",
            AFTER,
            "working",
            190,
            Some("pytest tests/test_recovery.py"),
        ),
        below(
            "tests",
            "Test fixture",
            "fixture",
            "Write the test fixture",
            "working",
            96,
            Some("Editing tests/conftest.py"),
        ),
        below("limits", "Slow disk", "disk", "Try a slow disk", "waiting", 74, None),
    ]
}

fn in_order() -> Vec<Given> {
    let mut given = Vec::from(given());
    given[0].delegates = Some(TaskDelegates {
        working: 1,
        starting: 1,
        awaited: true,
        ..Default::default()
    });
    given[3].stands = "ended";
    given[3].activity = None;
    given.push(Given {
        thread: "join",
        title: "Fix what both found",
        stands: "after",
        activity: None,
        ..given[4].clone()
    });
    given
}

fn broken_off() -> Vec<Given> {
    let mut given = in_order();
    given[0].stands = "interrupted";
    given[0].delegates = None;
    given[4].stands = "ended";
    given[4].activity = None;
    given
}

fn on_hold(opened: &mut ResumedThread) {
    let own = opened.thread == "restart";
    let work = &mut opened.turns[0];
    if own {
        work.state = TurnState::Interrupted;
    }
    for task in &mut work.tasks {
        let held = own || task.state == TaskState::Interrupted;
        let state = if held {
            RecoveryState::Held
        } else {
            RecoveryState::Returning
        };
        task.recovery = Some(TaskRecovery {
            return_hold: None,
            revision: 1,
            state,
        });
        if !own {
            task.report = TaskReport::Each;
        }
        if task.id == "worker" {
            task.changes = Some(Box::new(TaskChanges {
                reported: vec!["tests/test_worker_crash.py".into()],
                reported_count: 1,
                ..Default::default()
            }));
        }
        if task.state == TaskState::Starting {
            task.needs = Some(StartNeed::Decision);
            for before in &mut task.after {
                before.state = TaskState::Done;
            }
        }
    }
}

fn opened(thread: &str, given: &[Given]) -> ResumedThread {
    let (title, message, answer, state, ago) = match thread {
        "top" => (
            "Fix the retry limit",
            "Fix the retry limit before we ship. Check recovery, tests and the queue limits.",
            "I gave the three parts to separate threads. I’ll check their work together when they finish.",
            TurnState::Done,
            (320, 308),
        ),
        "restart" => (
            "Trace restart recovery",
            "Find out what a restart does to a job that has already failed twice.",
            "The store and the worker each keep part of the count. I gave each part to its own thread and will join what they find.",
            TurnState::Done,
            (312, 186),
        ),
        _ => (
            "Check the store after a crash",
            "Read worker/store.py and say what a crash leaves behind.",
            "The store writes the next attempt before the count.",
            TurnState::Working,
            (190, 0),
        ),
    };
    let mut work = turn(1, message, answer, state, ago);
    work.mode = Some("full-access".into());
    work.tasks = given
        .iter()
        .filter(|child| child.parent == thread)
        .zip(0..)
        .map(|(child, position)| child.task(position))
        .collect();
    let mut opened = resumed(thread, title, FOLDER, vec![work]);
    opened.mode = Some("full-access".into());
    opened.parent = given
        .iter()
        .find(|child| child.thread == thread)
        .map(|child| Box::new(child.link()));
    opened
}

fn held_result() -> Scene {
    let [owner, _, _, source, ..] = given();
    let work = [owner, source].map(|part| Given {
        stands: "ended",
        activity: None,
        delegates: None,
        ..part
    });
    let parent = opened("top", &work);
    let mut child = opened("restart", &work);
    child.turns[0].tasks[0].recovery = Some(TaskRecovery {
        return_hold: None,
        revision: 1,
        state: RecoveryState::Held,
    });
    let mut listed = work[0].listed();
    listed.result_on_hold = true;
    let threads = vec![
        summary("top", "Fix the retry limit", FOLDER, "done", 308, 0),
        listed,
        work[1].listed(),
    ];
    Scene {
        events: vec![
            connected(Some(parent.clone())),
            home(),
            instances(),
            AgentEvent::Threads {
                threads,
                finished: true,
            },
            offer(),
            efforts(),
        ],
        then: vec![
            Then::ChildHistory {
                parent: Box::new(parent),
                child: Box::new(child),
            },
            Then::Intent(AgentIntent::Action(ThreadAction::List)),
        ],
    }
}

pub(super) fn scene(name: &str) -> Option<Scene> {
    let (front, parent) = match name {
        "delegate-result-held" => return Some(held_result()),
        "delegates-nested" | "delegates-nested-list" => ("top", None),
        "delegate-waiting" | "delegate-order" | "delegate-order-held" => ("restart", Some("top")),
        "delegate-grandchild" => ("store", Some("restart")),
        _ => return None,
    };
    let given = match name {
        "delegate-order" => in_order(),
        "delegate-order-held" => broken_off(),
        _ => given().into(),
    };
    let opened = |thread| {
        let mut opened = opened(thread, &given);
        if name == "delegate-order-held" {
            on_hold(&mut opened);
        }
        opened
    };
    let mut threads = vec![summary("top", "Fix the retry limit", FOLDER, "done", 308, 0)];
    threads.extend(given.iter().filter(|child| child.stands != "after").map(Given::listed));
    threads.push(summary(
        "deploys",
        "Check the queue after deploys",
        FOLDER,
        "done",
        9250,
        0,
    ));
    let mut events = vec![connected(Some(opened(front)))];
    events.extend(parent.map(|parent| AgentEvent::TaskParent {
        thread: front.into(),
        parent: Some(Box::new(opened(parent))),
    }));
    events.extend([
        home(),
        instances(),
        AgentEvent::Threads {
            threads,
            finished: true,
        },
        offer(),
        efforts(),
    ]);
    Some(Scene {
        events,
        then: if name == "delegates-nested-list" {
            vec![
                Then::Intent(AgentIntent::Action(ThreadAction::List)),
                Then::Details("top"),
            ]
        } else {
            Vec::new()
        },
    })
}
