// SPDX-License-Identifier: MIT
use super::retry::Drawer;
use gpui::{Role, TestAppContext, px};
use serde_json::{Value, json};

const TOLD: &str = "Lever told the Agent: “Check the ending” finished. 1 other task is still running.";

fn task(id: &str, position: u64, state: &str, report: &str) -> Value {
    json!({"id":id,"group":"council","group_purpose":"Check the book","purpose":format!("Check the {id}"),
        "report":report,"turn":1,"position":position,"state":state,"instance":"work","model":"example",
        "started":1,"ended":(state == "done").then_some(2),"at":0,"order":position + 1})
}

fn working(report: &str) -> Value {
    json!({"reply":"resumed","thread":"parent","instance":"work","turns":[{
        "turn":1,"message":"Run the council","state":"working","answer":"I gave it to two reviewers.",
        "tasks":[task("ending", 0, "working", report), task("names", 1, "working", report)]
    }]})
}

#[gpui::test]
fn a_notice_shows_as_levers_beside_the_group_that_says_how_it_reports(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    drawer.hear(&working("each"));
    assert!(drawer.shows("Reports each result"), "{:?}", drawer.labels());
    drawer.hear(
        &json!({"event":"note","thread":"parent","turn":1,"note":"n-1","text":TOLD,
        "told":{"at":27,"order":3}}),
    );
    assert_eq!(drawer.labels().iter().filter(|label| *label == TOLD).count(), 1);
    let tree = crowbar_ui::capture_window_tree(drawer.win).unwrap();
    let row = tree.nodes.iter().find(|(_, node)| node.label() == Some(TOLD)).unwrap();
    assert_eq!(row.1.role(), Role::Label);
    let bounds = drawer.win.debug_bounds("told-agent").unwrap();
    assert!(bounds.right() <= px(360.) && bounds.size.height > px(18.), "{bounds:?}");
    let mut waiting = task("ending", 0, "done", "each");
    waiting["return_pending"] = json!(true);
    drawer.hear(&json!({"event":"task","thread":"parent","task":waiting}));
    assert!(drawer.win.debug_bounds("task-group-status").is_some());
    drawer.hear(&json!({"event":"task","thread":"parent","task":task("ending", 0, "done", "each")}));
    assert!(drawer.win.debug_bounds("task-group-status").is_none());
    assert!(drawer.shows("Reports each result"));
    drawer.hear(&json!({"event":"task","thread":"parent","task":task("names", 1, "done", "each")}));
    assert!(!drawer.shows("Reports each result"));
}

#[gpui::test]
fn a_group_that_waits_for_all_of_its_work_says_so(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    drawer.hear(&working("group"));
    assert!(drawer.shows("Reports when all finish"), "{:?}", drawer.labels());
}
