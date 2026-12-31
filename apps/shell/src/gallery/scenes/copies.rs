// SPDX-License-Identifier: MIT
use super::*;
use crate::agent::types::ThreadSummary;
use crowbar_protocol::lever::{
    DelegateEvidence, ProjectCopy, ProjectSummary, TaskParent, TaskSummary, give_work_title,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

const FOLDER: &str = "/home/crowbar/checkouts/tide";
const COPIES: &str = "/home/crowbar/.local/state/crowbaros/lever/copies";
const REVISION: &str = "aed1c7d06b0bf184d3b283e0547c4f906fe7a552";
const NO_ROOM: &str = "A copy could not be made. There is not enough free space for this copy. Free some space and try again, or choose another place to work. Nothing was sent.";
const CARD: &str = "\
1. OpenCode · anthropic/claude-sonnet-5-5 · high
Works in /home/crowbar/checkouts/tide, shared with this thread
Access: Ask first
Asks before commands and edits unless already allowed.

Save the retry count with the job in worker/store.py so a restart can’t reset it.

Expected to change: worker/store.py

2. OpenCode · anthropic/claude-sonnet-5-5 · high
Works in its own copy of /home/crowbar/checkouts/tide, made from its current files, with uncommitted and untracked work
Branch: retry-count-file
Left out: recordings, fixtures/large
Compared with: commit 5b02e9f4c1d7a3860b9e2f4d6c8a1b3e5d7f9012
Access: Ask first
Asks before commands and edits unless already allowed.

Keep the retry count in a file of its own beside the queue, so the two can be compared.

Expected to change: worker/store.py, worker/count.py";

fn made_for(id: &str, why: Option<&str>) -> Value {
    json!({"copy_id":format!("c-{id}"),"copy_path":format!("{COPIES}/c-{id}"),"copy_source":FOLDER,
        "copy_branch":format!("lever/c-{id}"),"why":why})
}

fn task(id: &str, purpose: &str, state: &str, rest: Value) -> Value {
    let now = unix_now();
    let mut task = json!({"id":id,"group":"retry","group_purpose":"Retry policy fix","purpose":purpose,"turn":1,
        "position":0,"state":state,"access":"parent","mode":"full-access","instance":"opencode",
        "model":"anthropic/claude-sonnet-5-5","effort":"high","started":now - 312,
        "ended":(!matches!(state, "working" | "starting")).then_some(now - 41),
        "child":(!matches!(state, "refused" | "starting")).then(|| json!({"thread":id,"turn":1}))});
    if let (Some(task), Value::Object(rest)) = (task.as_object_mut(), rest) {
        task.extend(rest);
    }
    task
}

fn of<T: DeserializeOwned>(value: Value) -> Option<T> {
    serde_json::from_value(value).ok()
}

fn link() -> Option<Box<TaskParent>> {
    of(json!({"thread":"top","turn":1,"group":"retry","task":"save","access":"parent","mode":"full-access"}))
}

fn row(task: &TaskSummary) -> ThreadSummary {
    let state = if task.state.is_active() { "working" } else { "done" };
    let title = task.purpose.as_deref().unwrap_or_default();
    let mut row = summary(
        &task.id,
        title,
        FOLDER,
        state,
        if state == "working" { 4 } else { 41 },
        0,
    );
    row.project = Some("tide".into());
    row.mode = Some(task.mode.clone());
    row.turns = 1;
    row.parent = link().map(|mut link| {
        link.task.clone_from(&task.id);
        link.group.clone_from(&task.group);
        link.access = task.access;
        link.system_copy.clone_from(&task.system_copy);
        link
    });
    row.copy = task.copy.as_ref().and_then(|copy| copy.made.clone()).map(Box::new);
    if let Some(copy) = &row.copy {
        row.cwd.clone_from(&copy.copy_path);
    }
    row
}

fn tasks(name: &str) -> Vec<Value> {
    let save = |state, rest| task("save", "Save the count with the job", state, rest);
    let file = |state, rest| task("file", "Keep the count in a file", state, rest);
    let settings = |state, rest| task("settings", "Rename the retry setting", state, rest);
    let reads = json!({"access":"files-only","mode":"read-only+never","activity":"Reading worker/retry.py"});
    let mut tasks = match name {
        "delegate-copies-done" => vec![
            save(
                "done",
                json!({"copy":made_for("7f3a91d2", None),"excerpt":"The count survives a restart.",
                    "changes":{"reported":["worker/store.py"],"reported_count":2}}),
            ),
            file(
                "done",
                json!({"copy":made_for("b80c44e1", None),"excerpt":"A file beside the queue keeps the count.",
                    "changes":{"unattributed":["worker/count.py"],"unattributed_count":1,"alone":true}}),
            ),
            settings(
                "done",
                json!({"excerpt":"It is called max_attempts now.",
                    "changes":{"reported":["worker/settings.py"],"reported_count":1}}),
            ),
        ],
        "delegate-copy-refused" => vec![
            save(
                "working",
                json!({"copy":made_for("7f3a91d2", None),"activity":"Editing worker/store.py"}),
            ),
            file("refused", json!({"mode":"","error":NO_ROOM})),
            settings("working", json!({"activity":"Editing worker/settings.py"})),
        ],
        _ => vec![
            save(
                "working",
                json!({"copy":made_for("7f3a91d2", None),"activity":"Editing worker/store.py"}),
            ),
            file(
                "working",
                json!({"activity":"pytest tests/test_restart.py","copy":made_for(
                    "b80c44e1",
                    Some("worker/store.py is also expected to be changed by another delegate here."),
                )}),
            ),
            settings("working", json!({"activity":"Editing worker/settings.py"})),
            task("limits", "Check the queue limits", "working", reads),
            task(
                "docs",
                "Describe the new setting",
                "starting",
                json!({"copy":{"why":"This project starts work in copies."},
                    "after":[{"task":"settings","position":2,"purpose":"Rename the retry setting","state":"working"}]}),
            ),
        ],
    };
    for (position, task) in tasks.iter_mut().enumerate() {
        task["position"] = position.into();
    }
    tasks
}

fn child(working: bool) -> ResumedThread {
    let work = if working {
        let mut work = turn(
            1,
            "Save the retry count with the job so a restart can’t reset it.",
            "The count now goes into `worker/store.py` beside the next attempt. I’m running the recovery test.",
            TurnState::Working,
            (312, 0),
        );
        work.acts = after(
            &work.answer,
            vec![
                act("a1", "edit", "worker/store.py", ActState::Done, None),
                act(
                    "a2",
                    "command",
                    "pytest tests/test_recovery.py",
                    ActState::Working,
                    None,
                ),
            ],
        );
        work
    } else {
        let mut work = turn(
            1,
            "Check how a restart affects a job with two failed attempts.",
            "**A restart resets the retry count.** The worker saves the next retry time in `next_attempt`, but keeps the count in memory.",
            TurnState::Done,
            (312, 41),
        );
        work.acts = after("", vec![act("a1", "read", "worker/store.py", ActState::Done, None)]);
        work
    };
    let path = format!("{COPIES}/c-7f3a91d2");
    let mut child = resumed("save", "Save the count with the job", &path, vec![work]);
    child.mode = Some("full-access".into());
    child.parent = link();
    child
}

fn request() -> Request {
    let answers = [
        ("once", "Allow once"),
        ("elsewhere", "Allow in separate copies"),
        ("no", "Decline"),
    ];
    Request {
        secret: None,
        choice: None,
        note: None,
        id: "give".into(),
        act: None,
        subagent: None,
        kind: "other".into(),
        title: give_work_title(2),
        detail: CARD.into(),
        path: None,
        answers: answers
            .map(|(answer, name)| RequestAnswer {
                answer: answer.into(),
                name: name.into(),
            })
            .into(),
        questions: Vec::new(),
        state: RequestState::Waiting,
        answer: None,
        sending: None,
    }
}

fn evidence() -> Option<AgentEvent> {
    let now = unix_now();
    let evidence: DelegateEvidence = of(json!({"task":"save","outcome":"done","checked":now,
        "revision":"5b02e9f4c1d7a3860b9e2f4d6c8a1b3e5d7f9012","folder":FOLDER,"assigned":{"turn":1,"answer_bytes":140,"source":{
            "observed":now - 312,"access":"full-access","revision":REVISION,"entries":126,
            "folder_changed":true,"settings_changed":false}}}))?;
    Some(AgentEvent::TaskEvidence {
        thread: "save".into(),
        evidence: Some(Box::new(evidence)),
    })
}

fn saved_copy() -> Option<Box<ProjectCopy>> {
    let git = json!({"branch":"lever/c-7f3a91d2","source_branch":"main","source_revision":REVISION,
        "base_revision":REVISION});
    of(
        json!({"id":"c-7f3a91d2","project":"tide","key":"k-1","start":"current","created_at":unix_now() - 330,"files":126,
        "bytes":920_000,"source":{"path":FOLDER,"identity":"1:2"},
        "working":{"path":format!("{COPIES}/c-7f3a91d2"),"identity":"1:3"},
        "exclusions":[{"reason":"ignored","count":3,"examples":["target","node_modules",".cache"]}],"git":git}),
    )
}

fn system_copy_scene(step: &str) -> Option<Scene> {
    let title = "Try a login notice";
    let owner = "t-d746ce823bd9";
    let brief = "Try a new login notice. Show me the files before applying them.";
    let mut work = turn(1, brief, "", TurnState::Working, (34, 0));
    let mut top = summary("top", title, FOLDER, "working", 0, 0);
    let mut threads = Vec::new();
    let mut child = None;
    if step == "placement" {
        let mut ask = request();
        ask.title = give_work_title(1);
        ask.detail = format!(
            "OpenCode · Sonnet · high\n{FOLDER}\nAccess: Ask first\nAsks before commands and edits unless already allowed.\n\n{brief}\n\n{}",
            crowbar_protocol::lever::TaskSystemCopy::PLACEMENT
        );
        ask.answers.insert(
            2,
            RequestAnswer {
                answer: "in-system-copy".into(),
                name: "Allow in a system copy".into(),
            },
        );
        work.requests.push(ask);
        top.waiting = true;
    } else {
        let (state, progress) = match step {
            "selection" | "child" => ("working", "asking"),
            "recovery" => ("interrupted", "partial"),
            "kept" => ("done", "ready"),
            _ => return None,
        };
        let mut info = json!({"id":"c-7f3a91d2","owner":owner,"state":progress, "ended":state!="working"});
        if step != "kept" {
            info["selected"] = json!(["/etc/issue", "/etc/motd"]);
        }
        if step == "recovery" {
            info["applied"] = json!([{"record":"a-52anm465","changed":["/etc/issue"],"unchanged":["/etc/motd"]}]);
        }
        let mut entry = task(
            owner,
            title,
            state,
            json!({"group":"g-notice","group_purpose":"Login notice","access":"commands",
            "mode":"read-only+never","system_copy":info}),
        );
        if step == "kept" {
            entry["child"] = Value::Null;
        }
        let entry: TaskSummary = of(entry)?;
        if entry.child.is_some() {
            let row = row(&entry);
            if step == "child" {
                let report = "The copy contains both notices. I’ve asked you to review the selection.";
                let mut open = resumed(
                    owner,
                    title,
                    FOLDER,
                    vec![turn(1, brief, report, TurnState::Working, (29, 0))],
                );
                open.mode.clone_from(&row.mode);
                open.parent.clone_from(&row.parent);
                child = Some(open);
            }
            threads.push(row);
        }
        work.tasks = vec![entry];
    }
    threads.insert(0, top);
    let parent = resumed("top", title, FOLDER, vec![work]);
    let mut events = match child {
        Some(child) => vec![
            connected(Some(child)),
            AgentEvent::TaskParent {
                thread: owner.into(),
                parent: Some(Box::new(parent)),
            },
        ],
        None => vec![connected(Some(parent))],
    };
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
        then: Vec::new(),
    })
}

pub(super) fn scene(name: &str) -> Option<Scene> {
    if let Some(step) = name.strip_prefix("delegate-system-") {
        return system_copy_scene(step);
    }
    let given = match name {
        "delegate-copies" | "delegate-copies-done" | "delegate-copy-refused" | "delegate-copy-child" => tasks(name),
        "delegate-copy-stale" | "delegate-copy-recheck" => {
            let done = json!({"copy":made_for("7f3a91d2", None),"excerpt":"A restart resets the retry count."});
            vec![task("save", "Save the count with the job", "done", done)]
        }
        "delegate-copy-ask" | "delegate-copies-preparing" => Vec::new(),
        _ => return None,
    };
    let given: Vec<TaskSummary> = given.into_iter().map(of).collect::<Option<_>>()?;
    let asks = name == "delegate-copy-ask";
    let prepares = name == "delegate-copies-preparing";
    let mut work = if asks || prepares {
        turn(
            1,
            "Try two ways to keep the retry count over a restart.",
            "I’ll have both tried and compare them.",
            TurnState::Working,
            (15, 0),
        )
    } else {
        turn(
            1,
            "Fix the retry limit before we ship. Try two ways to keep the count over a restart.",
            "I gave out both ways, each in its own copy. I’ll compare them when they finish.",
            TurnState::Done,
            (320, 308),
        )
    };
    let mut row_of_parent = summary("top", "Fix the retry limit", FOLDER, "done", 308, 0);
    if asks {
        work.requests.push(request());
        row_of_parent.waiting = true;
    }
    if prepares {
        work.notes.push(crate::agent::types::Note {
            id: "preparing".into(),
            text: "Preparing 2 copies of Tide for the delegates.".into(),
            told: None,
            progress: true,
        });
    }
    let mode = if asks { "ask-first" } else { "full-access" };
    row_of_parent.project = Some("tide".into());
    row_of_parent.mode = Some(mode.into());
    let children = given.iter().filter(|task| task.child.is_some()).map(row);
    let threads = std::iter::once(row_of_parent).chain(children).collect();
    work.tasks = given;
    let mut parent = resumed("top", "Fix the retry limit", FOLDER, vec![work]);
    parent.mode = Some(mode.into());
    let project: ProjectSummary = of(json!({"id":"tide","name":"Tide","primary":FOLDER,"folders":[]}))?;
    let listed = [
        home(),
        instances(),
        AgentEvent::Projects(Vec::new(), vec![project], Some(HOME.into())),
        AgentEvent::Threads {
            threads,
            finished: true,
        },
    ];
    let working = name == "delegate-copy-child";
    let checked = matches!(name, "delegate-copy-stale" | "delegate-copy-recheck");
    let mut events = Vec::new();
    if working || checked {
        events.push(connected(Some(child(working))));
        events.push(AgentEvent::TaskParent {
            thread: "save".into(),
            parent: Some(Box::new(parent)),
        });
        events.extend(listed);
        events.push(AgentEvent::CopyFound(saved_copy()?));
    } else {
        events.push(connected(Some(parent)));
        events.extend(listed);
    }
    events.extend([offer(), efforts()]);
    let action = |action: ThreadAction| Then::Intent(AgentIntent::Action(action));
    let mut then = Vec::new();
    if checked {
        events.push(evidence()?);
        then.push(action(ThreadAction::TaskDetails("save".into())));
        then.push(Then::Event(Box::new(evidence()?)));
    }
    if name == "delegate-copy-recheck" {
        then.push(action(ThreadAction::DraftRecheck("save".into())));
    }
    Some(Scene { events, then })
}
