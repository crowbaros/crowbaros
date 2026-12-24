// SPDX-License-Identifier: MIT
use super::super::reviews::{retry_line, task_preview};
use super::*;
use crate::agent::wire::parse_agent_event;
use crowbar_protocol::lever::{TaskState, TaskSummary};
use gpui::{TestAppContext, VisualTestContext, px, size};
use proptest::prelude::*;
use serde_json::{Value, json};

const REASON: &str = "The harness stopped before it was ready.";
const WAITING: &str = "Trying again, attempt 2 of 3";

fn task(state: &str, attempt: u32, retry: &str) -> Value {
    json!({"access":"read-only","mode":"read-only+never","id":"test","group":"check","purpose":"Check the tests","turn":1,"position":0,"state":state,
        "instance":"work","model":"example","started":crate::agent::unix_now() - 15,
        "ended":(state != "working").then(crate::agent::unix_now),"child":{"thread":"child","turn":1},
        "retry":{"attempt":attempt,"limit":3,"reason":"exited","state":retry}})
}

proptest! {
    #[test]
    fn a_row_says_it_tries_again_only_while_nothing_else_comes_first(
        attempt in 2u32..=3,
        retry in prop::sample::select(vec!["waiting", "started", "unsent"]),
        state in prop::sample::select(vec!["working", "done", "failed", "stopped", "interrupted", "refused"]),
        waiting: bool,
        independent: bool,
        group_stopped: bool,
        online: bool,
    ) {
        let mut task: TaskSummary = serde_json::from_value(task(state, attempt, retry)).unwrap();
        task.waiting = waiting;
        task.independent = independent;
        task.group_stopped = group_stopped;
        let line = retry_line(&task, None, online);
        let active = task.state == TaskState::Working;
        let first = online && !waiting && !independent && !group_stopped;
        let says = line.as_deref().is_some_and(|line| line.contains("is next"));
        prop_assert_eq!(says, active && first && retry == "waiting");
        if says {
            prop_assert_eq!(
                line.unwrap(),
                format!("Attempt {attempt} of 3 is next. {REASON} No prompt was sent.")
            );
            prop_assert_eq!(task_preview(&task, None, online), None);
        } else if let Some(line) = line {
            prop_assert_eq!(Some(line), task.retry_status());
            prop_assert!(!task.waits_to_retry());
            let expected = if active {
                online && !independent
            } else {
                retry == "unsent" && task.state != TaskState::Done
            };
            prop_assert!(expected);
        }
    }

    #[test]
    fn a_row_keeps_every_word_of_a_reason_lever_wrote(words in prop::collection::vec("[a-z]{1,9}", 1..24)) {
        let reason = format!("{}.", words.join(" "));
        let mut task: TaskSummary = serde_json::from_value(task("failed", 3, "unsent")).unwrap();
        task.error = Some(reason.clone());
        prop_assert_eq!(task_preview(&task, None, true), Some(reason));
    }
}

fn labels(win: &mut VisualTestContext) -> Vec<String> {
    win.update(|w, _| w.refresh());
    win.run_until_parked();
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    tree.nodes
        .iter()
        .filter_map(|(_, node)| node.label().map(str::to_owned))
        .collect()
}

#[gpui::test]
fn a_row_and_its_child_follow_each_start_of_an_assignment(cx: &mut TestAppContext) {
    let model = review_drawer(cx);
    let surface = model.clone();
    let (_, win) =
        cx.add_window_view(|_, cx| super::super::AgentSurface::new(surface, "Virtual-1".into(), 0., 1280., false, cx));
    win.simulate_resize(size(px(360.), px(780.)));
    let hear = |win: &mut VisualTestContext, event: Value| {
        model.update(win, |m, _| m.agent.handle_event(parse_agent_event(&event).unwrap()));
    };
    let parent = |task: &Value| {
        json!({"thread":"parent","turns":[{"turn":1,"message":"Review the work","state":"done",
            "answer":"Done","tasks":[task]}]})
    };
    let error = format!("{REASON} Open the child thread to check what happened.");
    let mut failed = task("failed", 3, "unsent");
    failed["error"] = json!(error);
    for (task, expected) in [
        (
            task("working", 2, "waiting"),
            format!("Check the tests · Trying again · Attempt 2 of 3 is next. {REASON} No prompt was sent. · "),
        ),
        (
            task("working", 2, "started"),
            "Check the tests · Working · Attempt 2 of 3 · ".into(),
        ),
        (
            task("done", 2, "started"),
            "Check the tests · Done · Finished on attempt 2 · ".into(),
        ),
        (
            failed,
            format!("Check the tests · Failed · {error} · Tried 3 times. No prompt was sent. · "),
        ),
    ] {
        let mut record = parent(&task);
        record["reply"] = json!("resumed");
        hear(win, record);
        let labels = labels(win);
        assert!(labels.iter().any(|label| label.starts_with(&expected)), "{labels:?}");
        assert!(!labels.iter().any(|label| label == "Waiting for you"), "{labels:?}");
    }

    let link = json!({"access":"read-only","thread":"parent","turn":1,"group":"check","task":"test"});
    model.update(win, |m, _| {
        m.agent
            .handle_intent(crate::agent::AgentIntent::Action(crate::agent::ThreadAction::Open(
                "child".into(),
            )));
    });
    hear(
        win,
        json!({"reply":"resumed","thread":"child","working":true,"parent":link,"turns":[{"turn":1,
            "message":"Check the tests","state":"working","started":crate::agent::unix_now() - 15}]}),
    );
    hear(
        win,
        json!({"reply":"task-parent","thread":"child","parent":parent(&task("working", 2, "waiting"))}),
    );
    let reason = format!("{REASON} No prompt was sent.");
    let shown = labels(win);
    assert!(shown.iter().any(|label| label == WAITING), "{shown:?}");
    assert!(shown.contains(&reason), "{shown:?}");
    assert!(
        !shown.iter().any(|label| label.starts_with("Waiting for first")),
        "{shown:?}"
    );

    let mut stopping = task("working", 3, "waiting");
    stopping["group_stopped"] = json!(true);
    for (task, expected) in [
        (task("working", 2, "started"), "Attempt 2 of 3 · "),
        (stopping, "Working · "),
    ] {
        hear(win, json!({"event":"task","thread":"parent","task":task}));
        let shown = labels(win);
        assert!(shown.iter().any(|label| label.starts_with(expected)), "{shown:?}");
        assert!(!shown.contains(&reason), "{shown:?}");
    }
    hear(
        win,
        json!({"event":"text","thread":"child","turn":1,"text":"Two tests"}),
    );
    let shown = labels(win);
    assert!(shown.iter().any(|label| label.starts_with("Replying · ")), "{shown:?}");
}
