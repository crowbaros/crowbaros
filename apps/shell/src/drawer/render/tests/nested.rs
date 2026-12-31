// SPDX-License-Identifier: MIT
use super::projects::{deliver, has};
use super::retry::Drawer;
use gpui::{Focusable, Role, TestAppContext, px, size};
use serde_json::{Value, json};

fn task(id: &str, delegates: &Value) -> Value {
    json!({"access":"parent","mode":"full-access","id":id,"group":"work","position":0,"turn":1,"purpose":format!("Work {id}"),
        "instance":"work","model":"example","state":"working","started":1,"activity":"Reading notes","delegates":delegates,
        "child":{"thread":id,"turn":1}})
}

fn child(id: &str, parent: &str, waiting: bool) -> Value {
    json!({"thread":id,"title":format!("Work {id}"),"working":waiting,"waiting":waiting,"turns":1,
        "pending":waiting.then(|| json!({"link":{"thread":id,"turn":1,"request":"ask"},"title":format!("Continue {id}?")}))
            .into_iter().collect::<Vec<_>>(),
        "parent":{"access":"parent","mode":"full-access","thread":parent,"turn":1,"group":"work","task":id}})
}

fn row(drawer: &mut Drawer<'_>, id: &str) -> String {
    let start = format!("Work {id} · ");
    drawer
        .labels()
        .into_iter()
        .find(|label| label.starts_with(&start))
        .unwrap()
}

#[gpui::test]
fn a_task_row_says_what_its_child_waits_for_at_every_width(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    for (delegates, activity, said) in [
        (json!(null), true, None),
        (json!({"working":1}), true, Some("1 delegate working")),
        (
            json!({"working":2,"awaited":true}),
            false,
            Some("Waiting for 2 delegates"),
        ),
        (
            json!({"working":0,"awaited":true}),
            false,
            Some("Waiting for its delegates"),
        ),
        (
            json!({"working":0,"awaited":true,"project_limit":2}),
            false,
            Some("Waiting for a project place to answer. Limit of 2 delegates at once."),
        ),
        (
            json!({"working":0,"starting":1,"awaited":true}),
            false,
            Some("Waiting for 1 task to start"),
        ),
    ] {
        drawer.hear(&json!({"reply":"resumed","thread":"parent","instance":"work","turns":[{
            "turn":1,"message":"Split this","state":"done","answer":"I gave it out.","tasks":[task("one", &delegates)]}]}));
        for width in [360., 900.] {
            drawer.win.simulate_resize(size(px(width), px(720.)));
            drawer.win.run_until_parked();
            let name = row(&mut drawer, "one");
            assert_eq!(name.contains("Reading notes"), activity, "{name}");
            for text in [
                "1 delegate working",
                "Waiting for 2 delegates",
                "Waiting for its delegates",
                "Waiting for 1 task to start",
                "Waiting for a project place to answer. Limit of 2 delegates at once.",
            ] {
                assert_eq!(name.contains(text), said == Some(text), "{name}");
            }
            assert_eq!(drawer.win.debug_bounds("task-delegates").is_some(), said.is_some());
            if let Some(line) = drawer.win.debug_bounds("task-delegates") {
                assert!(line.size.width >= px(120.) && line.right() <= px(width), "{line:?}");
            }
        }
    }
    let mut asks = task("one", &json!({"working":1,"awaited":true}));
    asks["waiting"] = json!(true);
    drawer.hear(&json!({"event":"task","thread":"parent","task":asks}));
    let name = row(&mut drawer, "one");
    assert!(
        name.contains("Waiting for you") && !name.contains("Waiting for 1 delegate"),
        "{name}"
    );
}

#[gpui::test]
fn group_pause_shows_nested_work_that_may_still_be_running(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    let mut waiting = task("one", &json!({"working":1,"awaited":true}));
    waiting["pause"] = json!({"state":"paused","revision":1});
    drawer.hear(&json!({"reply":"resumed","thread":"parent","instance":"work","turns":[{
        "turn":1,"message":"Split this","state":"done","tasks":[waiting]}]}));
    let name = row(&mut drawer, "one");
    assert!(name.contains("Waiting for 1 delegate"), "{name}");
    assert!(drawer.win.debug_bounds("task-delegates").is_some());
    for label in ["New starts paused", "Resume group work", "Stop group work"] {
        assert!(drawer.shows(label), "{:?}", drawer.labels());
    }
}

#[gpui::test]
fn the_notice_above_a_thread_opens_whichever_delegate_asks(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 420.);
    drawer.hear(
        &json!({"reply":"resumed","thread":"parent","instance":"work","more":true,"turns":[{
        "turn":3,"message":"Go on","state":"done","answer":"I gave it out before."}]}),
    );
    let list = |rows: &[Value]| {
        let mut threads = vec![json!({"thread":"parent","title":"Plan"})];
        threads.extend(rows.iter().cloned());
        json!({"event":"threads","threads":threads})
    };
    let asking = child("disk", "limits", true);
    drawer.hear(&list(&[child("limits", "parent", false), asking.clone()]));
    let one = "Waiting for you · Work limits › Work disk";
    assert!(drawer.shows(one), "{:?}", drawer.labels());
    assert!(
        drawer.shows("Work limits · Waiting for you · From turn 1"),
        "{:?}",
        drawer.labels()
    );
    drawer.hear(&list(&[
        child("limits", "parent", false),
        asking.clone(),
        child("tape", "limits", true),
    ]));
    assert!(
        drawer.shows("Waiting for you · Work limits › Work disk · 1 more"),
        "{:?}",
        drawer.labels()
    );
    drawer.hear(&list(&[
        child("limits", "parent", false),
        child("disk", "limits", false),
        child("sector", "disk", true),
    ]));
    assert!(
        drawer.shows("Waiting for you · Work limits › Work disk › Work sector"),
        "{:?}",
        drawer.labels()
    );
    drawer.click("review-waiting:limits");
    assert!(drawer.opens("sector"));
}

#[gpui::test]
fn stop_in_a_child_names_the_work_it_gave_only_while_there_is_some(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 420.);
    drawer.open_child();
    let below = |working: bool| {
        let mut low = child("low", "child", false);
        low["working"] = json!(working);
        json!({"event":"threads","threads":[
            {"thread":"parent","title":"Plan"},
            {"thread":"child","title":"Work child","working":true,
             "parent":{"access":"parent","mode":"full-access","thread":"parent","turn":1,"group":"work","task":"child"}},
            low
        ]})
    };
    drawer.hear(
        &json!({"reply":"resumed","thread":"child","title":"Work child","working":true,"mode":"full-access",
        "parent":{"access":"parent","mode":"full-access","thread":"parent","turn":1,"group":"work","task":"child"},
        "turns":[{"turn":1,"message":"Split this","state":"working","origin":"assignment"}]}),
    );
    drawer.hear(&below(false));
    let more = "Stop this task and the work it gave to other threads";
    assert!(drawer.shows("Stop task") && !drawer.shows(more));
    drawer.hear(&below(true));
    assert!(drawer.shows(more), "{:?}", drawer.labels());
}

#[gpui::test]
fn the_list_and_the_choice_of_requests_name_a_thread_two_levels_down(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = super::child_drawer(cx);
    let (view, win) = cx.add_window_view(|_, cx| {
        super::super::AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 420., false, cx)
    });
    win.simulate_resize(size(px(420.), px(760.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(
        &view,
        win,
        json!({"event":"projects","projects":[{"id":"book","name":"Book","primary":"/work/Book"}]}),
    );
    deliver(
        &view,
        win,
        json!({"event":"threads","threads":[
            {"thread":"parent","title":"Plan","project":"book"},
            child("limits", "parent", false), child("disk", "limits", true), child("tests", "parent", true)
        ]}),
    );
    win.simulate_keystrokes("ctrl-l");
    win.run_until_parked();
    super::click_drawer_control(&view, win, "project-disclosure:book");
    win.update(|_, cx| view.update(cx, |v, cx| v.toggle_details("parent", true, cx)));
    win.run_until_parked();
    let names = |win: &mut gpui::VisualTestContext| {
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        tree.nodes
            .iter()
            .filter_map(|(_, node)| node.label().map(str::to_owned))
            .collect::<Vec<_>>()
    };
    let opens = "Open attached thread Work limits";
    assert!(has(win, Role::Button, opens), "{:?}", names(win));
    assert!(has(win, Role::Button, "Open attached thread Work limits › Work disk"));
    win.simulate_keystrokes("ctrl-shift-l");
    win.run_until_parked();
    assert!(has(win, Role::Dialog, "Waiting for you"));
    let said = names(win);
    assert!(
        said.iter().any(|label| label.contains("Book · Plan › Work disk")),
        "{said:?}"
    );
    assert!(
        said.iter().any(|label| label.contains("Book · Plan › Work tests")),
        "{said:?}"
    );
}

#[gpui::test]
fn escape_returns_the_keyboard_to_the_row_opened_at_every_level(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let record = |id: &str, parent: Option<&str>, gave: &[&str]| {
        let tasks: Vec<_> = gave.iter().map(|id| task(id, &json!(null))).collect();
        let mut record = json!({"reply":"resumed","thread":id,"title":format!("Work {id}"),"mode":"full-access",
            "turns":[{"turn":1,"message":"Split this","state":"done","answer":"I gave it out.","tasks":tasks}]});
        if let Some(parent) = parent {
            record["parent"] = child(id, parent, false)["parent"].clone();
        }
        record
    };
    let records = [
        record("parent", None, &["limits", "logs"]),
        record("limits", Some("parent"), &["disk", "tape"]),
        record("disk", Some("limits"), &["sector"]),
        record("sector", Some("disk"), &[]),
    ];
    for width in [360., 900.] {
        for by_pointer in [None, Some("disk")] {
            let model = super::child_drawer(cx);
            let (view, win) = cx.add_window_view(|_, cx| {
                super::super::AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx)
            });
            win.simulate_resize(size(px(width), px(800.)));
            win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
            deliver(
                &view,
                win,
                json!({"event":"threads","threads":[
                    {"thread":"parent","title":"Plan"}, child("limits", "parent", false), child("logs", "parent", false),
                    child("disk", "limits", false), child("tape", "limits", false), child("sector", "disk", false)]}),
            );
            let show = |win: &mut gpui::VisualTestContext, at: usize| {
                let id = records[at]["thread"].as_str().unwrap();
                model.read_with(win, |m, _| assert_eq!(m.agent.state().thread(), Some(id)));
                deliver(&view, win, records[at].clone());
                if at > 0 {
                    let parent = records[at - 1].clone();
                    deliver(&view, win, json!({"reply":"task-parent","thread":id,"parent":parent}));
                }
                win.update(gpui::Window::simulate_next_frame);
                win.run_until_parked();
            };
            let row_name = |at: usize| format!("Work {} · ", records[at]["thread"].as_str().unwrap());
            let row_focused = |win: &mut gpui::VisualTestContext, at: usize| {
                let start = row_name(at);
                let tree = crowbar_ui::capture_window_tree(win).unwrap();
                let (id, _) = tree
                    .nodes
                    .iter()
                    .find(|(_, node)| {
                        node.role() == Role::Button && node.label().is_some_and(|label| label.starts_with(&start))
                    })
                    .unwrap();
                *id == tree.focus
            };
            show(win, 0);
            for (at, below) in records.iter().enumerate().skip(1) {
                if by_pointer == below["thread"].as_str() {
                    super::click_drawer_control(&view, win, "task:disk");
                } else {
                    let name = row_name(at);
                    super::focus_button_matching(win, &name, |label| label.starts_with(&name));
                    win.simulate_keystrokes("enter");
                    win.run_until_parked();
                }
                show(win, at);
            }
            for at in (0..records.len() - 1).rev() {
                win.simulate_keystrokes("escape");
                win.run_until_parked();
                show(win, at);
                let opened = records[at + 1]["thread"].as_str();
                assert_eq!(row_focused(win, at + 1), by_pointer != opened, "{width} {opened:?}");
            }
        }
    }
}
