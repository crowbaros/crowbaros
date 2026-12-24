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
fn an_interrupted_task_says_that_the_other_results_still_return(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    let mut tasks = [
        task("ending", 0, "done", "each"),
        task("names", 1, "interrupted", "each"),
    ];
    tasks[0]["return_pending"] = json!(true);
    tasks[0]["recovery"] = json!({"state":"returning","revision":2});
    tasks[1]["ended"] = json!(2);
    tasks[1]["child"] = json!({"thread":"child","turn":1});
    tasks[1]["recovery"] = json!({"state":"unsent","revision":2});
    drawer.hear(&json!({"reply":"resumed","thread":"parent","instance":"work","turns":[{
        "turn":1,"message":"Run the council","state":"done","answer":"I gave it to two reviewers.","tasks":tasks}]}));
    let comes = "The other results still return to the parent.";
    assert!(drawer.shows(comes), "{:?}", drawer.labels());
    assert!(drawer.shows("Resume · Check the names"), "{:?}", drawer.labels());
    assert!(drawer.win.debug_bounds("task-group-status").is_some());
    let mut told = tasks[0].clone();
    told["return_pending"] = json!(false);
    told["recovery"] = json!({"state":"claimed","turn":2,"revision":2});
    drawer.hear(&json!({"event":"task","thread":"parent","task":told}));
    assert!(!drawer.shows(comes));
    assert!(drawer.shows("You can return progress to the parent without repeating any work."));
    assert!(drawer.shows("Resume · Check the names"));
    assert!(drawer.win.debug_bounds("task-group-status").is_none());
}

#[gpui::test]
fn a_group_that_waits_for_all_of_its_work_says_so(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    drawer.hear(&working("group"));
    assert!(drawer.shows("Reports when all finish"), "{:?}", drawer.labels());
}
