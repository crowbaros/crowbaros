// SPDX-License-Identifier: MIT
use super::retry::Drawer;
use crate::agent::AgentEvent;
use gpui::{Role, TestAppContext, px, size};
use serde_json::{Value, json};

const REASON: &str = "This task waited for “Check the API”, which failed.";
const CLOSES: &str = "Closing the group ends tasks that haven’t started.";

fn api(state: &str) -> Value {
    json!({"id":"api","group":"g","turn":1,"position":0,"state":state,"instance":"work","model":"example",
        "purpose":"Check the API","access":"parent","mode":"ask-first","started":1,
        "ended":(state != "working").then_some(5),"child":{"thread":"child","turn":1}})
}

fn summary(state: &str, api: &str) -> Value {
    json!({"id":"summary","group":"g","turn":1,"position":1,"state":state,"instance":"work","model":"example",
        "purpose":"Write the summary","access":"parent","mode":"ask-first","started":1,
        "ended":(state != "starting").then_some(5),"error":(state == "failed").then_some(REASON),
        "after":[{"task":"api","position":0,"purpose":"Check the API","state":api}]})
}

fn parent(tasks: &[Value]) -> Value {
    json!({"reply":"resumed","thread":"parent","mode":"ask-first","turns":[
        {"turn":1,"message":"Sum it up","state":"done","answer":"Given out","tasks":tasks}]})
}

fn row(drawer: &mut Drawer<'_>, title: &str) -> (Role, String) {
    let tree = crowbar_ui::capture_window_tree(drawer.win).unwrap();
    let mut rows = tree.nodes.iter().filter(|(_, node)| {
        node.label()
            .is_some_and(|label| label.starts_with(&format!("{title} · ")))
    });
    let (_, node) = rows.next().unwrap();
    assert!(rows.next().is_none());
    (node.role(), node.label().unwrap().to_owned())
}

#[gpui::test]
fn a_task_that_waits_says_for_what_and_has_no_thread_to_open_until_it_starts(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    let access = "Has its parent’s access: Ask first.";
    for (before, needs, waits) in [
        ("working", None, "Waits for “Check the API”"),
        ("interrupted", None, "Waits for “Check the API”, which was interrupted"),
        ("done", None, "Ready to start"),
        (
            "done",
            Some("message"),
            "Ready to start. Write to this thread to go on.",
        ),
        (
            "done",
            Some("move"),
            "Ready to start. Finish moving this thread to go on.",
        ),
        ("done", Some("unlock"), "Ready to start. Unlock the keyring to go on."),
        (
            "done",
            Some("decision"),
            "Ready to start. Decide about this thread’s unfinished task or this group to go on.",
        ),
        ("done", None, "Ready to start"),
    ] {
        let mut waiting = summary("starting", before);
        waiting["needs"] = needs.map_or(Value::Null, Value::from);
        drawer.hear(&parent(&[api(before), waiting]));
        let (role, label) = row(&mut drawer, "Write the summary");
        assert_eq!(role, Role::Label);
        assert!(
            label.starts_with(&format!("Write the summary · Waiting to start · {waits} · ")),
            "{label}"
        );
        assert!(label.contains(access), "{label}");
        let clock = drawer.win.debug_bounds("task-queued").unwrap();
        assert!(clock.right() <= px(360.), "{clock:?}");
    }

    let mut started = summary("working", "done");
    started["ended"] = Value::Null;
    started["after"] = json!([]);
    started["child"] = json!({"thread":"writer","turn":1});
    drawer.hear(&json!({"event":"task","thread":"parent","task":started}));
    let (role, label) = row(&mut drawer, "Write the summary");
    assert_eq!(role, Role::Button);
    assert!(label.starts_with("Write the summary · Working · "), "{label}");
    assert!(drawer.win.debug_bounds("task-queued").is_none());

    drawer.hear(&parent(&[api("working"), summary("starting", "working")]));
    assert!(drawer.win.debug_bounds("task-queued").is_some());
    drawer.happens(AgentEvent::Disconnected);
    let (_, label) = row(&mut drawer, "Write the summary");
    assert!(label.starts_with("Write the summary · Offline · "), "{label}");
    assert!(drawer.win.debug_bounds("task-queued").is_none());
}

#[gpui::test]
fn a_task_that_ended_before_it_started_says_why_and_claims_no_access_or_missing_child(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    for (state, group_stopped, says) in [
        ("failed", false, format!("Not started · {REASON}")),
        ("stopped", false, "Stopped".into()),
        ("stopped", true, "Stopped".into()),
    ] {
        let mut ended = summary(state, "failed");
        ended["group_stopped"] = json!(group_stopped);
        ended["why"] = json!("The Agent asked for less access than was chosen for this target.");
        let mut other = api("failed");
        other["group_stopped"] = json!(group_stopped);
        drawer.hear(&parent(&[other, ended]));
        let (role, label) = row(&mut drawer, "Write the summary");
        assert_eq!(role, Role::Label);
        assert_eq!(label, format!("Write the summary · {says} · work · example"));
        assert!(drawer.win.debug_bounds("task-queued").is_none());
    }
}

#[gpui::test]
fn goal_continuation_a_report_on_hold_explains_the_decision_that_blocks_it(cx: &mut TestAppContext) {
    for (reason, expected) in [
        ("declined", "You declined a request."),
        ("interrupted", "Work was interrupted."),
    ] {
        let mut drawer = Drawer::open(cx, 360.);
        let mut ended = api("done");
        ended["recovery"] = json!({"state":"held","revision":2,"return_hold":reason});
        drawer.hear(&parent(&[ended]));
        let labels = drawer.labels();
        assert!(labels.iter().any(|label| label.starts_with(expected)), "{labels:?}");
        assert!(!drawer.shows("Return saved results") && !drawer.shows("Report and close group"));
    }
}

#[gpui::test]
fn a_held_group_says_that_closing_it_ends_what_has_not_started(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 440.);
    let progress = "You can return progress to the parent without repeating any work.";
    let held = |mut task: Value, state: &str| {
        task["recovery"] = json!({"state":state,"revision":2});
        task
    };
    let returns = "The other results still return to the parent.";
    let mut unrelated = held(api("done"), "returning");
    unrelated["id"] = json!("other");
    unrelated["position"] = json!(2);
    unrelated["purpose"] = json!("Check the tests");
    for (tasks, note) in [
        (
            vec![
                held(api("interrupted"), "unsent"),
                held(summary("starting", "interrupted"), "held"),
            ],
            Some(format!("{progress} {CLOSES}")),
        ),
        (
            vec![held(api("done"), "held"), held(summary("starting", "done"), "held")],
            Some(format!("{progress} {CLOSES}")),
        ),
        (
            vec![
                held(api("interrupted"), "unsent"),
                held(summary("starting", "interrupted"), "returning"),
                unrelated,
            ],
            Some(format!("{returns} {CLOSES}")),
        ),
        (
            vec![
                held(api("working"), "resumed"),
                held(summary("starting", "working"), "held"),
            ],
            None,
        ),
        (
            vec![
                held(api("interrupted"), "unsent"),
                held(summary("failed", "interrupted"), "held"),
            ],
            Some(progress.into()),
        ),
    ] {
        drawer.hear(&parent(&tasks));
        let labels = drawer.labels();
        assert_eq!(drawer.shows("Report and close group"), note.is_some(), "{labels:?}");
        let note = note.unwrap_or_else(|| "Report on hold while work continues.".into());
        assert!(drawer.shows(&note), "{note} {labels:?}");
    }
}

#[gpui::test]
fn a_result_on_hold_before_the_rest_has_started_names_what_releases_it(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 440.);
    let mut done = api("done");
    done["report"] = json!("each");
    done["recovery"] = json!({"state":"held","revision":0});
    let mut waiting = summary("starting", "done");
    waiting["report"] = json!("each");
    waiting["needs"] = json!("message");
    drawer.hear(&parent(&[done, waiting]));
    let labels = drawer.labels();
    assert!(
        drawer.shows("Report on hold until you write to this thread."),
        "{labels:?}"
    );
    assert!(!drawer.shows("Report and close group"), "{labels:?}");
    assert!(
        !labels.iter().any(|label| label.contains("You can return")),
        "{labels:?}"
    );
}

#[gpui::test]
fn what_a_task_waits_for_stays_inside_the_drawer_at_every_width(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 320.);
    let mut long = summary("starting", "working");
    long["purpose"] = json!("Write a summary of both checks for the people who run the worker");
    long["after"] = json!([
        {"task":"api","position":0,"purpose":"Check every endpoint of the public API","state":"working"},
        {"task":"tests","position":1,"purpose":"Check the tests that cover a restart","state":"interrupted"}]);
    drawer.hear(&parent(&[api("working"), long]));
    let mut heights = Vec::new();
    for width in (320..720).step_by(40) {
        drawer.win.simulate_resize(size(px(width as f32), px(720.)));
        drawer.win.run_until_parked();
        let clock = drawer.win.debug_bounds("task-queued").unwrap();
        let words = drawer.win.debug_bounds("task-waits-for").unwrap();
        assert!(clock.right() <= px(width as f32), "{width}: {clock:?}");
        assert!(words.right() <= px(width as f32), "{width}: {words:?}");
        assert!(words.top() >= clock.bottom() - px(4.), "{width}: {words:?} {clock:?}");
        heights.push(words.size.height);
    }
    assert!(heights.is_sorted_by(|narrow, wide| narrow >= wide), "{heights:?}");
    assert!(heights[0] > heights[heights.len() - 1], "{heights:?}");
}
