// SPDX-License-Identifier: MIT
use super::fixtures::{HOME, act, answers, resumed, turn};
use crate::agent::{
    AgentEvent,
    types::{
        ActState, Request, RequestState, ResumedThread, Subagent, SubagentMessage, SubagentState, SubagentTarget,
        TurnState, unix_now,
    },
};
use crowbar_protocol::lever::SubagentControls;

fn reader(id: &str, title: &str, file: &str, answer: &str, run: u64) -> Subagent {
    Subagent {
        id: id.into(),
        parent: None,
        title: title.into(),
        state: SubagentState::Working,
        controls: Some(SubagentControls::stop_only(
            run,
            "Claude Code doesn’t take messages for individual subagents.",
        )),
        started: Some(unix_now() - 42),
        ended: None,
        at: Some(0),
        seq: Some(run),
        videos: Vec::new(),
        messages: vec![
            SubagentMessage {
                role: "prompt".into(),
                text: format!("Read {file} and check the page numbers."),
                seq: Some(0),
                videos: Vec::new(),
            },
            SubagentMessage {
                role: "answer".into(),
                text: answer.into(),
                seq: Some(run + 4),
                videos: Vec::new(),
            },
        ],
        acts: vec![crate::agent::types::Act {
            at: Some(0),
            seq: Some(run + 3),
            ..act(&format!("read-{id}"), "read", file, ActState::Done, None)
        }],
    }
}

pub(super) fn thread(scene: &str) -> ResumedThread {
    let mut check = turn(1, "Check the indexes of both volumes.", "", TurnState::Working, (60, 0));
    let mut first = reader(
        "red",
        "Check the first volume",
        "Volume one.txt",
        "The first entry points to page 12. I’m checking the rest.",
        2,
    );
    let (instance, name) = match scene {
        "subagent-message" => {
            first.controls = Some(SubagentControls {
                run: 2,
                steer: true,
                stop: true,
                stopping: false,
                reason: None,
            });
            check.subagents.push(first);
            ("codex", "Codex")
        }
        "subagent-read-only" => {
            first.controls = Some(SubagentControls {
                run: 2,
                steer: false,
                stop: false,
                stopping: false,
                reason: Some("This harness hasn’t enabled Stop or messages for this subagent.".into()),
            });
            check.subagents.push(first);
            ("opencode", "OpenCode")
        }
        _ => {
            let mut second = reader(
                "blue",
                "Check the second volume",
                "Volume two.txt",
                "The first ten entries match.",
                3,
            );
            let mut group = first.clone();
            group.id = "survey".into();
            group.title = "Review both indexes".into();
            group.started = Some(unix_now() - 48);
            group.seq = Some(1);
            group.controls = Some(SubagentControls {
                run: 1,
                steer: false,
                stop: false,
                stopping: false,
                reason: Some("Open a reader to see its work. Claude Code can’t take messages for a workflow.".into()),
            });
            group.messages.clear();
            group.acts.clear();
            first.parent = Some(group.id.clone());
            second.parent = Some(group.id.clone());
            if scene == "subagent-waiting" {
                let now = unix_now();
                check.started = Some(now - 7300);
                group.started = Some(now - 7250);
                first.started = Some(now - 7245);
                first.messages.truncate(1);
                first.acts[0].state = ActState::Pending;
                check.requests.push(Request {
                    id: "read".into(),
                    act: Some(first.acts[0].id.clone()),
                    subagent: Some(first.id.clone()),
                    kind: "permission".into(),
                    title: "Read the first volume".into(),
                    detail: first.acts[0].title.clone(),
                    path: None,
                    answers: answers(),
                    questions: Vec::new(),
                    secret: None,
                    choice: None,
                    note: None,
                    state: RequestState::Waiting,
                    answer: None,
                    sending: None,
                });
            }
            check.subagents = vec![group, first, second];
            ("claude-code", "Claude Code")
        }
    };
    let mut thread = resumed("t-books", "Check the indexes", HOME, vec![check]);
    thread.instance = Some(instance.into());
    thread.session_instance = thread.instance.clone();
    thread.harness_name = Some(name.into());
    thread.model = None;
    thread
}

pub(super) fn control(target: &SubagentTarget, text: Option<String>) -> Option<AgentEvent> {
    if target.thread != "t-books" || target.id != "red" || target.run != 2 {
        return None;
    }
    let thread = target.thread.clone();
    Some(if let Some(text) = text {
        AgentEvent::SubagentText {
            thread,
            turn: 1,
            subagent: target.id.clone(),
            role: "person".into(),
            text,
            seq: Some(9),
        }
    } else {
        let mut subagent = self::thread("subagent-workflow").turns[0].subagents[1].clone();
        subagent.state = SubagentState::Stopped;
        subagent.ended = Some(unix_now());
        subagent.controls = None;
        AgentEvent::Subagent {
            thread,
            turn: 1,
            subagent,
        }
    })
}
