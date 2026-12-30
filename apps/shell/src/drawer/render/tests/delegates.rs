// SPDX-License-Identifier: MIT
use super::super::tasks::access_note;
use super::retry::Drawer;
use super::{child_drawer, connected, large_text_drawer};
use crate::agent::AgentEvent;
use crate::agent::wire::parse_agent_event;
use crowbar_protocol::lever::{DelegateAccess, give_work_title, mode_can_write, same_access};
use gpui::{Role, TestAppContext, VisualTestContext, px, size};
use serde_json::{Value, json};

const MODES: [&str; 8] = [
    "full-access",
    "ask-first",
    "plan",
    "unrestricted",
    "workspace-write+network",
    "read-only+never",
    "",
    "a-mode-from-tomorrow",
];

fn task(state: &str) -> Value {
    json!({"id":"fix","group":"retry","turn":1,"position":1,"state":state,"instance":"work","model":"example",
        "access":"parent","mode":"full-access","started":1,"ended":(state != "working").then_some(5),
        "child":(state != "refused").then(|| json!({"thread":"child","turn":1}))})
}

fn parent(tasks: &[Value]) -> Value {
    parent_in("full-access", tasks)
}

fn parent_in(mode: &str, tasks: &[Value]) -> Value {
    json!({"reply":"resumed","thread":"parent","mode":mode,"turns":[
        {"turn":1,"message":"Fix the limit","state":"done","answer":"Given out","tasks":tasks}]})
}

fn open_delegate(drawer: &mut Drawer<'_>, access: DelegateAccess, independent: bool, working: bool) {
    drawer.happens(super::picker_instances(true));
    drawer.open_child();
    let link =
        json!({"thread":"parent","turn":1,"group":"retry","task":"fix","access":access,"independent":independent});
    drawer.hear(
        &json!({"reply":"resumed","thread":"child","instance":"work","model":"example","effort":"high",
        "parent":link,"mode":"full-access","working":working,"turns":[{"turn":1,"message":"Fix the limit",
        "state":if working {"working"} else {"done"}}]}),
    );
    drawer.hear(&json!({"reply":"models","instance":"work","supported":true,
        "models":[{"id":"example","name":"Example"}],"modes":[
            {"id":"plan","name":"Plan"},{"id":"ask-first","name":"Ask first"},{"id":"full-access","name":"Full access"}]}));
}

#[gpui::test]
fn an_open_delegate_tracks_only_its_own_overlap_warnings_without_moving_focus(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    open_delegate(&mut drawer, DelegateAccess::Parent, false, true);
    drawer.type_draft("Keep typing");
    let mut row = task("working");
    let event = |row: &Value| json!({"event":"task","thread":"parent","task":row});
    let warning = |kind: &str| {
        json!({"thread":"other","title":"Add a test","evidence":kind,
        "files":["worker/store.rs"],"count":1})
    };
    let expected = "worker/store.rs may also be changed by “Add a test”.";
    let reported = "worker/store.rs also edited by “Add a test”.";
    row["overlaps"] = json!([warning("expected")]);
    drawer.hear(&json!({"reply":"task-parent","thread":"child","parent":parent(&[row.clone()])}));
    assert_eq!(
        shown(drawer.win, Role::Alert, expected).len(),
        1,
        "{:?}",
        drawer.labels()
    );
    row["overlaps"] = json!([]);
    drawer.hear(&event(&row));
    assert!(!drawer.shows(expected));
    let mut other = row.clone();
    other["id"] = json!("other");
    other["child"]["thread"] = json!("other");
    other["overlaps"] = json!([warning("reported")]);
    drawer.hear(&event(&other));
    assert!(!drawer.shows(reported));
    row["overlaps"] = json!([warning("reported")]);
    drawer.hear(&event(&row));
    let bounds = shown(drawer.win, Role::Alert, reported);
    assert_eq!(bounds.len(), 1, "{:?}", drawer.labels());
    let tree = crowbar_ui::capture_window_tree(drawer.win).unwrap();
    let (_, alert) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some(reported))
        .unwrap();
    assert_eq!(alert.live(), Some(gpui::accesskit::Live::Polite));
    assert_eq!(alert.value(), Some(reported));
    let stop = shown(drawer.win, Role::Button, "Stop task")[0];
    assert!(stop.y1 <= bounds[0].y0, "{stop:?} {bounds:?}");
    assert_eq!(drawer.draft(), "Keep typing");
    assert!(drawer.composer_focused());
    row["overlaps"] = json!([]);
    drawer.hear(&event(&row));
    assert!(!drawer.shows(reported));
    row["overlaps"] = json!([warning("reported")]);
    drawer.hear(&event(&row));
    assert!(drawer.shows(reported));
    drawer.hear(&json!({"event":"deleted","thread":"parent"}));
    assert!(!drawer.shows(reported));
    assert!(drawer.composer_focused());
}

#[gpui::test]
fn an_open_delegate_keeps_the_answer_and_stop_in_reach_when_edits_overlap(cx: &mut TestAppContext) {
    question_with_warnings(
        Drawer::open(cx, 420.),
        &[(420., 480.), (360., 540.), (420., 580.), (420., 640.)],
        false,
    );
}

fn three_warnings() -> Value {
    json!([
        {"thread":"sibling","title":"Add a restart test","evidence":"reported","files":["worker/store.rs"],"count":3},
        {"thread":"parent","evidence":"unattributed","files":["worker/store.rs"],"count":1},
        {"thread":"other","title":"Handle a second attempt after a restart","evidence":"expected",
            "files":["worker/retry.rs"],"count":1}
    ])
}

#[test]
fn an_open_delegate_keeps_the_composer_in_view_beside_a_long_approval_and_warnings() {
    for independent in [false, true] {
        let (mut cx, model) = large_text_drawer(child_drawer);
        let mut drawer = Drawer::with_model(&mut cx, 360., model);
        drawer.happens(super::picker_instances(true));
        drawer.open_child();
        drawer.hear(&json!({"reply":"resumed","thread":"child","working":true,"mode":"full-access","instance":"work",
            "parent":{"access":"parent","thread":"parent","turn":1,"group":"retry","task":"fix","independent":independent},
            "turns":[{"turn":1,"state":"working","message":"Fix the limit","answer":"Reviewing the tests. ".repeat(40),
                "requests":[{"request":"ask","kind":"command","state":"waiting","title":"Run a command",
                    "detail":"printf 'Another line'\n".repeat(30),
                    "answers":[{"answer":"once","name":"Allow once"},{"answer":"always","name":"Always allow"},
                               {"answer":"no","name":"Reject"}]}]}]}));
        let mut row = task("working");
        row["independent"] = json!(independent);
        row["overlaps"] = three_warnings();
        drawer.hear(&json!({"reply":"task-parent","thread":"child","parent":parent(&[row])}));
        let scale = drawer.win.update(|w, _| f64::from(w.scale_factor()));
        let mut full = None;
        for height in [960., 689., 690., 700., 710., 720., 760., 560.] {
            drawer.win.simulate_resize(size(px(360.), px(height)));
            drawer.win.run_until_parked();
            let send = shown(drawer.win, Role::Button, "Send message")
                .first()
                .copied()
                .unwrap_or_else(|| panic!("Send missing at {height}: {:?}", drawer.labels()));
            let expected = *full.get_or_insert(send.y1 - send.y0);
            assert!(
                send.y1 <= f64::from(height) * scale && send.y1 - send.y0 + scale >= expected,
                "{height}, independent={independent}: {send:?}, expected {expected}"
            );
            let composer = drawer.win.debug_bounds("composer-surround").unwrap();
            assert!(composer.bottom() <= px(height), "{height}: {composer:?}");
            let stop = if independent { "Stop thread" } else { "Stop task" };
            let stop = shown(drawer.win, Role::Button, stop)[0];
            let warnings = shown(drawer.win, Role::Group, "Overlapping edits")[0];
            assert!(stop.y1 <= warnings.y0);
            for label in [
                "Allow once",
                "Always allow\nFuture commands may run without asking.",
                "Reject",
            ] {
                let button = shown(drawer.win, Role::Button, label)
                    .first()
                    .copied()
                    .unwrap_or_else(|| panic!("{label} missing at {height}: {:?}", drawer.labels()));
                assert!(
                    warnings.y1 <= button.y0 && button.y1 <= send.y0,
                    "{height}, independent={independent}: {label} {button:?} {warnings:?} {send:?}"
                );
            }
        }
    }
}

#[test]
fn an_open_delegate_keeps_large_question_options_in_reach_when_edits_overlap() {
    for independent in [false, true] {
        let (mut cx, model) = large_text_drawer(child_drawer);
        cx.update(crate::ui::bind_keys);
        cx.update(crate::composer::bind);
        question_with_warnings(
            Drawer::with_model(&mut cx, 360., model),
            &[
                (360., 540.),
                (360., 560.),
                (360., 688.),
                (360., 689.),
                (360., 700.),
                (360., 720.),
                (360., 760.),
                (760., 800.),
            ],
            independent,
        );
    }
}

fn question_with_warnings(mut drawer: Drawer<'_>, sizes: &[(f32, f32)], independent: bool) {
    drawer.win.simulate_resize(size(px(sizes[0].0), px(sizes[0].1)));
    drawer.happens(super::picker_instances(true));
    drawer.open_child();
    let options: Vec<_> = (1..=9)
        .map(|n| {
            json!({"id":format!("part-{n}"),"label":format!("Scenario {n}"),
            "description":"Exercise a restart after the second attempt while the network is unavailable."})
        })
        .collect();
    drawer.hear(
        &json!({"reply":"resumed","thread":"child","working":true,"mode":"full-access","instance":"work","model":"example","effort":"high",
        "parent":{"access":"parent","thread":"parent","turn":1,"group":"retry","task":"fix","independent":independent},
        "turns":[{"turn":1,"state":"working","message":"Fix the limit","answer":"Checking the tests. ".repeat(40),
            "requests":[{"request":"question","kind":"question","state":"waiting","title":"Scope",
                "questions":[{"id":"which","prompt":"Which scenarios should I check?", "options":options}]}]}]}),
    );
    let mut row = task("working");
    row["independent"] = json!(independent);
    drawer.hear(&json!({"reply":"task-parent","thread":"child","parent":parent(&[row.clone()])}));
    drawer.type_draft("Include the restart case.");
    let scale = drawer.win.update(|w, _| f64::from(w.scale_factor()));
    assert!(drawer.composer_focused());
    assert!(shown(drawer.win, Role::Button, "Submit answer")[0].y1 <= f64::from(sizes[0].1) * scale);
    row["overlaps"] = three_warnings();
    drawer.hear(&json!({"event":"task","thread":"parent","task":row}));
    for &(width, height) in sizes {
        drawer.win.simulate_resize(size(px(width), px(height)));
        drawer.win.run_until_parked();
        let stop_label = if independent { "Stop thread" } else { "Stop task" };
        let stop = shown(drawer.win, Role::Button, stop_label)[0];
        let warnings = shown(drawer.win, Role::Group, "Overlapping edits")[0];
        let submit = shown(drawer.win, Role::Button, "Submit answer")
            .first()
            .copied()
            .unwrap_or_else(|| panic!("Submit answer missing at {width} × {height}: {:?}", drawer.labels()));
        let details = shown(drawer.win, Role::Group, "Request details");
        let option = drawer.win.debug_bounds("first-question-option");
        let first = shown(drawer.win, Role::RadioButton, "Scenario 1")
            .first()
            .copied()
            .unwrap_or_else(|| panic!(
                "Scenario 1 missing at {width} × {height}: {stop:?} {warnings:?} {details:?} {option:?} {submit:?} {:?}",
                drawer.labels()
            ));
        assert!(
            stop.y1 <= warnings.y0
                && warnings.y1 < details[0].y0
                && details[0].y0 <= first.y0
                && first.y1 - first.y0 >= stop.y1 - stop.y0
                && first.y1 <= details[0].y1 + scale
                && details[0].y1 <= submit.y0
                && submit.x1 <= f64::from(width) * scale
                && submit.y1 - submit.y0 + scale >= stop.y1 - stop.y0
                && submit.y1 <= f64::from(height) * scale,
            "{width} × {height}, independent={independent}: {stop:?} {warnings:?} {details:?} {first:?} {submit:?}"
        );
        assert!(drawer.composer_focused());
    }
    drawer.win.simulate_keystrokes("enter");
    drawer.win.run_until_parked();
    assert!(drawer.commands.try_iter().any(|command| matches!(command,
        crate::agent::types::AgentCommand::AnswerQuestion { thread, request, .. }
            if thread == "child" && request == "question")));
}

#[gpui::test]
fn an_open_delegate_discards_warnings_when_the_parent_is_unavailable(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    let mut row = task("working");
    row["overlaps"] = json!([{"thread":"parent","evidence":"unattributed","files":["notes.md"],"count":1}]);
    let warning = "notes.md changed while the parent worked too. Lever can’t tell who changed it.";
    let earlier = json!({"reply":"task-parent","thread":"child","parent":{"thread":"parent","more":true,
        "earlier_tasks":[row],"turns":[{"turn":2,"message":"Next","state":"done"}]}});
    open_delegate(&mut drawer, DelegateAccess::Parent, false, true);
    drawer.hear(&earlier);
    assert!(drawer.shows(warning));
    row["overlaps"] = json!([]);
    drawer.hear(&json!({"event":"task","thread":"parent","task":row}));
    assert!(!drawer.shows(warning));
    open_delegate(&mut drawer, DelegateAccess::Parent, false, true);
    drawer.hear(&earlier);
    assert!(drawer.shows(warning));
    drawer.happens(AgentEvent::Disconnected);
    assert!(!drawer.shows(warning));
    drawer.happens(connected());
    open_delegate(&mut drawer, DelegateAccess::Parent, false, true);
    drawer.hear(&json!({"reply":"task-parent","thread":"child"}));
    drawer.hear(&earlier);
    assert!(!drawer.shows(warning));
}

#[test]
fn an_open_delegate_keeps_stop_on_the_keyboard_above_several_warnings_at_large_text() {
    use crate::agent::types::AgentCommand;
    let (mut cx, model) = large_text_drawer(child_drawer);
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let mut drawer = Drawer::with_model(&mut cx, 360., model);
    drawer.win.simulate_resize(size(px(360.), px(540.)));
    open_delegate(&mut drawer, DelegateAccess::Parent, true, true);
    let mut row = task("working");
    row["independent"] = json!(true);
    row["overlaps"] = json!([
        {"thread":"sibling","title":"Add a restart test","evidence":"reported","files":["worker/store.rs"],"count":3},
        {"thread":"parent","evidence":"unattributed","files":["worker/store.rs"],"count":1},
        {"thread":"other","title":"Handle a second attempt after a restart","evidence":"expected",
          "files":["worker/retry.rs"],"count":1}
    ]);
    drawer.hear(&json!({"reply":"task-parent","thread":"child","parent":parent(&[row])}));
    let stop = shown(drawer.win, Role::Button, "Stop thread")[0];
    let warnings = shown(drawer.win, Role::Group, "Overlapping edits")[0];
    let scale = drawer.win.update(|w, _| f64::from(w.scale_factor()));
    assert!(
        stop.x1 <= 360. * scale && stop.y1 <= warnings.y0 && warnings.y1 < 320. * scale,
        "{stop:?} {warnings:?}"
    );
    assert!(drawer.composer_focused());
    super::focus_button(drawer.win, "Stop thread");
    drawer.win.simulate_keystrokes("tab end");
    drawer.win.run_until_parked();
    let tree = crowbar_ui::capture_window_tree(drawer.win).unwrap();
    assert!(
        tree.nodes
            .iter()
            .any(|(id, node)| { *id == tree.focus && node.label() == Some("Overlapping edits") })
    );
    let last = "worker/retry.rs may also be changed by “Handle a second attempt after a restart”.";
    let shown = shown(drawer.win, Role::Alert, last)[0];
    assert!(
        shown.y1 <= warnings.y1 + scale && shown.y1 > warnings.y0,
        "{shown:?} {warnings:?}"
    );
    drawer.win.simulate_keystrokes("shift-tab");
    drawer.win.simulate_keystrokes("enter");
    drawer.win.run_until_parked();
    assert!(drawer.commands.try_iter().any(|command| matches!(command,
        AgentCommand::Stop { thread, .. } if thread == "child")));
}

#[gpui::test]
fn an_open_delegate_restores_focus_when_the_warning_being_read_clears(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    open_delegate(&mut drawer, DelegateAccess::Parent, false, true);
    drawer.type_draft("Keep typing");
    let mut row = task("working");
    row["overlaps"] = Value::Array(
        (1..=6)
            .map(|i| {
                json!({"thread":format!("other-{i}"),"title":format!("Step {i}"),
                "evidence":"expected","files":["worker/store.rs"],"count":1})
            })
            .collect(),
    );
    drawer.hear(&json!({"reply":"task-parent","thread":"child","parent":parent(&[row.clone()])}));
    super::focus_button(drawer.win, "Stop task");
    drawer.win.simulate_keystrokes("tab end");
    drawer.win.run_until_parked();
    let tree = crowbar_ui::capture_window_tree(drawer.win).unwrap();
    assert!(
        tree.nodes
            .iter()
            .any(|(id, node)| *id == tree.focus && node.label() == Some("Overlapping edits"))
    );
    row["overlaps"] = json!([]);
    drawer.hear(&json!({"event":"task","thread":"parent","task":row}));
    assert!(!drawer.shows("Overlapping edits"));
    assert!(drawer.composer_focused());
    assert_eq!(drawer.draft(), "Keep typing");
}

#[gpui::test]
fn an_open_delegate_can_choose_only_its_mode_and_keeps_the_confirmed_choice_on_refusal(cx: &mut TestAppContext) {
    use crate::agent::types::AgentCommand;
    let mut drawer = Drawer::open(cx, 360.);
    open_delegate(&mut drawer, DelegateAccess::Parent, false, false);
    drawer.type_draft("Keep this draft");
    let choices = |drawer: &Drawer<'_>| {
        drawer
            .commands
            .try_iter()
            .filter_map(|command| match command {
                AgentCommand::SetMode { thread, mode } => Some((thread, mode)),
                AgentCommand::Send { .. } | AgentCommand::SetModel { .. } | AgentCommand::SetEffort { .. } => {
                    panic!("{command:?}")
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    super::focus_button(drawer.win, "Full access");
    drawer.win.simulate_keystrokes("enter");
    drawer.win.run_until_parked();
    assert!(!drawer.shows("Effort"));
    assert!(!drawer.shows("Search Models"));
    super::focus_button(drawer.win, "Ask first");
    drawer.win.simulate_keystrokes("enter");
    drawer.win.run_until_parked();
    assert_eq!(choices(&drawer), [("child".into(), "ask-first".into())]);
    drawer.hear(&json!({"reply":"mode-set","thread":"child","mode":"ask-first"}));
    assert_eq!(drawer.draft(), "Keep this draft");
    assert!(drawer.composer_focused());
    drawer.hear(&json!({"event":"thread-updated","thread":"child","mode":"plan"}));
    assert_eq!(shown(drawer.win, Role::Button, "Plan").len(), 1);
    drawer.hear(&json!({"event":"thread-updated","thread":"child","mode":"ask-first"}));
    drawer.click("mode");
    drawer.click("picker-mode:full-access");
    assert_eq!(choices(&drawer), [("child".into(), "full-access".into())]);
    let reason = "This child can’t have more access than its parent. Change the parent’s access first or make this thread independent.";
    drawer.hear(&json!({"reply":"error","code":"invalid-mode","message":reason}));
    assert!(drawer.shows(reason), "{:?}", drawer.labels());
    assert_eq!(shown(drawer.win, Role::Button, "Ask first").len(), 1);
    assert_eq!(drawer.draft(), "Keep this draft");
}

#[gpui::test]
fn an_open_delegate_can_choose_a_mode_by_keyboard_when_the_offer_arrives_after_enter(cx: &mut TestAppContext) {
    use crate::agent::types::AgentCommand;
    let mut drawer = Drawer::open(cx, 360.);
    drawer.happens(super::picker_instances(true));
    drawer.open_child();
    drawer.hear(
        &json!({"reply":"resumed","thread":"child","instance":"work","model":"example",
        "parent":{"thread":"parent","turn":1,"group":"retry","task":"fix","access":"parent"},
        "mode":"full-access","turns":[{"turn":1,"message":"Fix the limit","state":"done"}]}),
    );
    drawer.win.simulate_keystrokes("tab enter");
    drawer.win.run_until_parked();
    assert!(drawer.win.debug_bounds("picker-panel").is_some());
    assert!(!drawer.shows("Search Models"));
    drawer.hear(&json!({"reply":"models","instance":"work","supported":true,
        "models":[{"id":"example","name":"Example"}],"modes":[
            {"id":"ask-first","name":"Ask first"},{"id":"full-access","name":"Full access"}]}));
    let tree = crowbar_ui::capture_window_tree(drawer.win).unwrap();
    assert!(
        tree.nodes.iter().any(|(id, node)| {
            *id == tree.focus && node.label() == Some("Full access") && node.toggled() == Some(gpui::Toggled::True)
        }),
        "{:?}",
        drawer.labels()
    );
    drawer.win.simulate_keystrokes("shift-tab enter");
    drawer.win.run_until_parked();
    assert!(drawer.commands.try_iter().any(|command| matches!(command,
        AgentCommand::SetMode { thread, mode } if thread == "child" && mode == "ask-first")));
    assert!(drawer.composer_focused());
}

#[gpui::test]
fn an_open_delegate_returns_focus_to_the_draft_when_work_starts_during_a_mode_choice(cx: &mut TestAppContext) {
    use crate::agent::types::AgentCommand;
    let mut drawer = Drawer::open(cx, 360.);
    open_delegate(&mut drawer, DelegateAccess::Parent, false, false);
    drawer.type_draft("Keep this draft");
    drawer.win.simulate_keystrokes("tab enter shift-tab");
    drawer.win.run_until_parked();
    let tree = crowbar_ui::capture_window_tree(drawer.win).unwrap();
    assert!(
        tree.nodes
            .iter()
            .any(|(id, node)| *id == tree.focus && node.label() == Some("Ask first"))
    );
    drawer.hear(&json!({"event":"message","thread":"child","turn":2,"text":"Continue the test"}));
    assert!(
        drawer.win.debug_bounds("picker-panel").is_none(),
        "{:?}",
        drawer.labels()
    );
    assert!(drawer.composer_focused());
    assert_eq!(drawer.draft(), "Keep this draft");
    assert!(
        !drawer
            .commands
            .try_iter()
            .any(|command| matches!(command, AgentCommand::SetMode { .. }))
    );
}

#[gpui::test]
fn an_independent_delegate_can_leave_a_mode_missing_from_a_late_offer(cx: &mut TestAppContext) {
    use crate::agent::types::AgentCommand;
    let mut drawer = Drawer::open(cx, 360.);
    drawer.happens(super::picker_instances(true));
    drawer.open_child();
    drawer.hear(
        &json!({"reply":"resumed","thread":"child","instance":"work","model":"example",
        "parent":{"thread":"parent","turn":1,"group":"retry","task":"fix","access":"parent","independent":true},
        "mode":"read-only+never","turns":[{"turn":1,"message":"Fix the limit","state":"done"}]}),
    );
    drawer.win.simulate_keystrokes("tab enter");
    drawer.win.run_until_parked();
    assert!(drawer.win.debug_bounds("picker-panel").is_some());
    drawer.hear(&json!({"reply":"models","instance":"work","supported":true,
        "models":[{"id":"example","name":"Example"}],"modes":[
            {"id":"ask-first","name":"Ask first"},{"id":"full-access","name":"Full access"}]}));
    let tree = crowbar_ui::capture_window_tree(drawer.win).unwrap();
    assert!(
        tree.nodes.iter().any(|(id, node)| {
            *id == tree.focus && node.label() == Some("Ask first") && node.toggled() == Some(gpui::Toggled::False)
        }),
        "{:?}",
        drawer.labels()
    );
    drawer.win.simulate_keystrokes("enter");
    drawer.win.run_until_parked();
    assert!(drawer.commands.try_iter().any(|command| matches!(command,
        AgentCommand::SetMode { thread, mode } if thread == "child" && mode == "ask-first")));
    assert!(drawer.composer_focused());
}

#[gpui::test]
fn an_open_delegate_leaves_space_between_file_paths_and_send(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    open_delegate(&mut drawer, DelegateAccess::Parent, false, false);
    let scale = drawer.win.update(|w, _| f64::from(w.scale_factor()));
    let paths = shown(drawer.win, Role::Button, "Insert file paths only")[0];
    let send = shown(drawer.win, Role::Button, "Send message")[0];
    assert!(paths.x1 + 4. * scale <= send.x0, "{paths:?} {send:?}");
}

#[gpui::test]
fn an_open_delegate_keeps_the_fixed_harness_status_on_the_left_while_it_is_off(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 420.);
    open_delegate(&mut drawer, DelegateAccess::Parent, false, false);
    drawer.happens(super::picker_instances(false));
    let scale = drawer.win.update(|w, _| f64::from(w.scale_factor()));
    let status = shown(drawer.win, Role::Status, "Work (Off)")[0];
    let settings = shown(drawer.win, Role::Button, "Lever Settings")[0];
    let send = shown(drawer.win, Role::Button, "Send message")[0];
    assert!(
        status.x0 <= 50. * scale && status.x1 <= settings.x0 && settings.x1 + 4. * scale <= send.x0,
        "{status:?} {settings:?} {send:?}"
    );
    assert!(drawer.win.debug_bounds("composer-access").is_none());
}

#[test]
fn an_open_delegate_explains_fixed_access_on_a_short_window_with_large_text() {
    let (mut cx, model) = large_text_drawer(child_drawer);
    let mut drawer = Drawer::with_model(&mut cx, 360., model);
    for access in DelegateAccess::ALL.into_iter().filter(|access| access.limited()) {
        open_delegate(&mut drawer, access, false, true);
        for height in [480., 560., 700., 760.] {
            drawer.win.simulate_resize(size(px(360.), px(height)));
            drawer.win.run_until_parked();
            let limit = drawer
                .win
                .debug_bounds("child-access-limit")
                .unwrap_or_else(|| panic!("Missing {access:?} explanation at {height}: {:?}", drawer.labels()));
            assert!(limit.size.height > px(0.) && limit.bottom() < px(height), "{limit:?}");
            assert!(drawer.win.debug_bounds("composer-access").is_none());
            assert!(!shown(drawer.win, Role::Button, "Stop task").is_empty());
            let scale = drawer.win.update(|w, _| f64::from(w.scale_factor()));
            let send = shown(drawer.win, Role::Button, "Send message")[0];
            assert!(send.y1 <= f64::from(height) * scale, "{access:?} at {height}: {send:?}");
        }
    }
}

#[gpui::test]
fn an_open_delegates_mode_control_depends_on_the_assigned_access_even_after_promotion(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    for access in DelegateAccess::ALL {
        for independent in [false, true] {
            open_delegate(&mut drawer, access, independent, false);
            assert_eq!(
                drawer.win.debug_bounds("composer-access").is_some(),
                !access.limited(),
                "{access:?} {independent}"
            );
            assert_eq!(
                drawer.win.debug_bounds("child-access-limit").is_some(),
                access.limited(),
                "{access:?} {independent}"
            );
            if access.limited() {
                let tree = crowbar_ui::capture_window_tree(drawer.win).unwrap();
                assert!(tree.nodes.iter().any(|(_, node)| {
                    node.label() == Some(access.label())
                        && node
                            .description()
                            .is_some_and(|text| text.contains(access.description()))
                }));
            } else {
                drawer.click("mode");
                for name in ["Plan", "Ask first", "Full access"] {
                    assert!(
                        !shown(drawer.win, Role::Button, name).is_empty(),
                        "{name}: {:?}",
                        drawer.labels()
                    );
                }
                drawer.win.simulate_keystrokes("escape");
                drawer.win.run_until_parked();
            }
        }
    }
}

fn row(drawer: &mut Drawer<'_>) -> String {
    let labels = drawer.labels();
    let row = labels.iter().find(|label| label.starts_with("Task 2 · "));
    row.unwrap_or_else(|| panic!("{labels:?}")).clone()
}

#[test]
fn a_note_on_access_never_promises_more_than_the_thread_can_do() {
    for access in DelegateAccess::ALL {
        for mode in MODES {
            for independent in [false, true] {
                let of = |parent| access_note(access, mode, independent, parent);
                let note = of(Some(mode));
                for parent in MODES.map(Some).into_iter().chain([None]) {
                    let shared = parent.is_some_and(|parent| same_access(parent, mode)) && !mode.is_empty();
                    assert_eq!(
                        of(parent).contains("Has its parent’s access"),
                        shared && !access.limited() && !independent,
                        "{access:?} {mode} under {parent:?}"
                    );
                }
                let edits = !access.limited() && mode_can_write(mode);
                assert_eq!(
                    note.contains("Can change files"),
                    edits && independent,
                    "{access:?} {mode} {note}"
                );
                assert!(!note.contains(": ."), "{note}");
                assert!(
                    !note.contains("no longer limits") || independent && !access.limited(),
                    "{note}"
                );
            }
        }
    }
}

#[gpui::test]
fn every_row_shows_whether_its_thread_can_edit(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    for access in DelegateAccess::ALL {
        for mode in MODES {
            for state in ["working", "done", "refused"] {
                let mut task = task(state);
                task["access"] = json!(access);
                task["mode"] = json!(mode);
                drawer.hear(&parent(&[task]));
                let edits = !access.limited() && mode_can_write(mode);
                let label = row(&mut drawer);
                let given = state != "refused";
                assert_eq!(
                    label.contains(&access_note(access, mode, false, Some("full-access"))),
                    given,
                    "{label}"
                );
                for (chip, shown) in [("task-can-edit", edits), ("task-read-only", !edits)] {
                    let chip = drawer.win.debug_bounds(chip);
                    assert_eq!(chip.is_some(), given && shown, "{access:?} {mode} {state}");
                    assert!(chip.is_none_or(|chip| chip.right() < px(360.)), "{chip:?}");
                }
            }
        }
    }
}

#[gpui::test]
fn a_child_has_its_parents_access_only_while_the_two_are_the_same(cx: &mut TestAppContext) {
    let why = "This child has less access than this thread.";
    let mut drawer = Drawer::open(cx, 440.);
    let mut kept = task("working");
    kept["mode"] = json!("ask-first");
    kept["why"] = json!(why);
    drawer.hear(&parent(&[kept.clone()]));
    let label = row(&mut drawer);
    assert!(label.contains(&format!("Access: Ask first. · {why}")), "{label}");
    assert!(!label.contains("parent’s access"), "{label}");
    drawer.hear(&json!({"event":"thread-updated","thread":"parent","mode":"ask-first"}));
    let label = row(&mut drawer);
    assert!(label.contains("Has its parent’s access: Ask first."), "{label}");
    kept["mode"] = json!("plan");
    drawer.hear(&json!({"event":"task","thread":"parent","task":kept}));
    let label = row(&mut drawer);
    assert!(label.contains("Access: Plan."), "{label}");

    drawer.open_child();
    let described = |drawer: &mut Drawer<'_>| {
        let tree = crowbar_ui::capture_window_tree(drawer.win).unwrap();
        let mode = tree.nodes.iter().find(|(_, node)| node.label() == Some("Ask first"));
        mode.unwrap().1.description().unwrap().to_owned()
    };
    for (parent, says) in [
        ("full-access", "Access: Ask first."),
        ("ask-first", "Has its parent’s access: Ask first."),
    ] {
        let link = json!({"thread":"parent","turn":1,"group":"retry","task":"fix","access":"parent"});
        drawer.hear(&json!({"event":"threads","threads":[
            {"thread":"parent","title":"Fix it","mode":parent},
            {"thread":"child","title":"Task 2","mode":"ask-first","parent":link}]}));
        drawer.hear(&json!({"reply":"resumed","thread":"child","mode":"ask-first","parent":link,"turns":[]}));
        assert_eq!(described(&mut drawer), says);
    }
}

#[gpui::test]
fn the_mark_for_the_access_shows_whole_or_not_at_all(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 320.);
    let mut task = task("working");
    task["purpose"] = json!("Add a restart test");
    let (mut whole, mut hidden) = (0, 0);
    for waiting in [false, true] {
        task["waiting"] = json!(waiting);
        drawer.hear(&parent(&[task.clone()]));
        for width in (320..720).step_by(3) {
            drawer.win.simulate_resize(size(px(width as f32), px(720.)));
            drawer.win.run_until_parked();
            let mark = drawer.win.debug_bounds("task-can-edit").unwrap();
            let room = drawer.win.debug_bounds("task-beside-title").unwrap();
            if mark.top() >= room.bottom() {
                hidden += 1;
                assert!(waiting, "{width}: {mark:?} below {room:?}");
            } else {
                whole += 1;
                assert!(mark.right() <= room.right(), "{width}: {mark:?} in {room:?}");
            }
        }
    }
    assert!(whole > (320..720).step_by(3).len() && hidden > 0, "{whole} {hidden}");
}

#[gpui::test]
fn files_a_finished_task_changed_show_when_lever_learns_of_them(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    let changed = "Changed worker/store.rs and 1 other file.";
    let unknown = "Cargo.lock changed while this thread worked. Lever can’t tell who changed it.";
    let shared = "worker/store.rs also edited by “Add a test”.";
    let mut done = task("done");
    drawer.hear(&parent(&[done.clone()]));
    assert!(!row(&mut drawer).contains("worker/store.rs"));
    done["changes"] = json!({"reported":["worker/store.rs"],"reported_count":2,
        "unattributed":["Cargo.lock"],"unattributed_count":1});
    drawer.hear(&json!({"event":"task","thread":"parent","task":done}));
    let label = row(&mut drawer);
    assert!(label.contains(&format!("{changed} · {unknown}")), "{label}");
    assert!(drawer.win.debug_bounds("task-more-files").is_none());
    done["overlaps"] = json!([{"thread":"t-2","title":"Add a test","evidence":"reported",
        "files":["worker/store.rs"],"count":1}]);
    drawer.hear(&json!({"event":"task","thread":"parent","task":done}));
    let label = row(&mut drawer);
    assert!(label.contains(&format!("{changed} · {unknown} · {shared}")), "{label}");
    let more = drawer.win.debug_bounds("task-more-files").unwrap();
    assert!(more.right() <= px(360.), "{more:?}");
    done["changes"] = json!({"reported":["worker/store.rs"],"reported_count":2});
    drawer.hear(&json!({"event":"task","thread":"parent","task":done}));
    let label = row(&mut drawer);
    assert!(
        !label.contains("Cargo.lock") && label.contains(&format!("{changed} · {shared}")),
        "{label}"
    );
    assert!(drawer.win.debug_bounds("task-more-files").is_none());
}

#[gpui::test]
fn a_group_with_an_unfinished_answer_links_to_the_one_it_has_whatever_its_access(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 440.);
    for access in ["parent", "files-only"] {
        let mut failed = task("failed");
        failed["id"] = json!("test");
        failed["position"] = json!(0);
        failed["child"] = json!({"thread":"other","turn":1});
        let mut done = task("done");
        done["access"] = json!(access);
        drawer.hear(&parent(&[failed, done]));
        assert!(
            drawer.shows("Read partial result · Task 2"),
            "{access} {:?}",
            drawer.labels()
        );
    }
}

#[test]
fn the_status_of_a_waiting_task_stays_inside_its_row_at_large_text() {
    let (mut cx, model) = large_text_drawer(child_drawer);
    let mut waiting = task("working");
    waiting["purpose"] = json!("Add a test for a restart after two failed attempts");
    waiting["waiting"] = json!(true);
    waiting["started"] = json!(crate::agent::unix_now() - 570);
    model.update(&mut cx, |m, _| {
        m.agent.handle_event(parse_agent_event(&parent(&[waiting])).unwrap());
    });
    let (_, win) =
        cx.add_window_view(|_, cx| super::super::AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(900.)));
    win.run_until_parked();
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let bounds = |role: Role, prefix: &str| {
        let found = tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == role && node.label().is_some_and(|label| label.starts_with(prefix)));
        found.unwrap_or_else(|| panic!("{prefix}")).1.bounds().unwrap()
    };
    let row = bounds(Role::Button, "Add a test for a restart");
    let status = bounds(Role::Label, "9m ");
    assert!(status.x1 <= row.x1, "{status:?} in {row:?}");
}

#[gpui::test]
fn a_paired_child_shows_its_origin_without_squeezing_the_access_or_stop_controls(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    drawer.open_child();
    let id = "A".repeat(43);
    drawer.hear(
        &json!({"reply":"resumed","thread":"child","working":true,"instance":"work","model":"Sonnet 5.5",
        "effort":"high","mode":"read-only+never",
        "parent":{"thread":"parent","turn":1,"group":"check","task":"test","access":"files-only",
            "fleet":{"direction":"incoming","machine":{"name":"Book","id":id},
                "parent":"t-source","turn":2,"group":"remote","task":"member","position":1}},
        "turns":[{"turn":1,"state":"working","message":"Check it"}]}),
    );
    let locations = shown(drawer.win, Role::Label, "From Book · AAAAAAAA");
    let [location] = locations.as_slice() else {
        panic!("{:?}", drawer.labels())
    };
    let access = shown(drawer.win, Role::Label, "Files only")[0];
    let stop = shown(drawer.win, Role::Button, "Stop task")[0];
    let scale = drawer.win.update(|w, _| f64::from(w.scale_factor()));
    assert!(
        location.width() >= 240. * scale && location.x1 <= 360. * scale,
        "{location:?}"
    );
    assert!(location.y0 >= stop.y1 && access.x1 < stop.x0 && stop.x1 <= 360. * scale);
    let tree = crowbar_ui::capture_window_tree(drawer.win).unwrap();
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.label() == Some("From Book · AAAAAAAA")
            && node
                .description()
                .is_some_and(|desc| desc.contains(&id) && desc.contains("t-source"))
    }));
}

#[gpui::test]
fn a_long_name_for_the_access_leaves_room_for_the_model_and_the_buttons(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 360.);
    drawer.open_child();
    drawer.hear(
        &json!({"reply":"resumed","thread":"child","working":true,"instance":"work","model":"Sonnet 5.5",
        "effort":"high","mode":"read-only+never",
        "parent":{"thread":"parent","turn":1,"group":"check","task":"test","access":"commands-with-scratch"},
        "turns":[{"turn":1,"state":"working","message":"Check it"}]}),
    );
    let access = shown(drawer.win, Role::Label, "Commands and scratch space");
    let model = shown(drawer.win, Role::Label, "work · Sonnet 5.5 · High");
    let detach = shown(drawer.win, Role::Button, "Detach from parent…");
    let labels = drawer.labels();
    let ([access], [detach]) = (access.as_slice(), detach.as_slice()) else {
        panic!("{labels:?}")
    };
    assert!(access.x1 <= detach.x0, "{access:?} {detach:?}");
    assert!(access.width() > 60., "{access:?}");
    let [model] = model.as_slice() else {
        panic!("{labels:?}")
    };
    assert!(model.width() > 30. && model.x1 <= access.x0, "{model:?} {access:?}");
}

fn finished_child(drawer: &mut Drawer<'_>, access: &str, independent: bool, turns: &Value) {
    drawer.open_child();
    drawer.hear(
        &json!({"reply":"resumed","thread":"child","cwd":"/work/project","mode":"full-access","turns":turns,
        "parent":{"thread":"parent","turn":1,"group":"retry","task":"fix","access":access,"independent":independent}}),
    );
}

fn answered(turn: u64, assignment: bool, acts: &Value) -> Value {
    json!({"turn":turn,"state":"done","message":"Check the limit","answer":"It resets.","acts":acts,
        "origin":assignment.then_some("assignment")})
}

fn edit(state: &str) -> Value {
    json!([{"act":"a","kind":"edit","title":"worker/store.rs","state":state}])
}

#[gpui::test]
fn evidence_that_cannot_be_read_says_so_unless_the_task_can_have_none(cx: &mut TestAppContext) {
    let mut drawer = Drawer::open(cx, 440.);
    let reads = json!([]);
    let clean = json!([answered(1, true, &reads)]);
    let edited = json!([answered(1, true, &edit("done"))]);
    let follow_up = json!([answered(1, true, &reads), answered(2, false, &edit("done"))]);
    let failed = json!([answered(1, true, &edit("failed"))]);
    let earlier = json!([answered(1, true, &edit("done")), answered(2, true, &reads)]);
    let wrote = |paths: &[&str]| {
        let detail = json!(
            paths
                .iter()
                .map(|path| json!({"path":path,"diff":"+1"}))
                .collect::<Vec<_>>()
        );
        json!([answered(
            1,
            true,
            &json!([{"act":"a","kind":"edit","title":"Change files","state":"done",
            "detail":detail.to_string()}])
        )])
    };
    let outside = wrote(&["/tmp/notes.md", "/work/project-old/store.rs"]);
    let both = wrote(&["/tmp/notes.md", "/work/project/worker/store.rs"]);
    let elsewhere = json!({"changes":{"reported":["/tmp/notes.md"],"reported_count":1},
        "overlaps":[{"thread":"t-2","evidence":"reported","files":["/tmp/shared.md"],"count":1}]});
    let more_elsewhere = json!({"changes":{"reported":["/tmp/notes.md"],"reported_count":2}});
    let one_inside = json!({"changes":{"reported":["/tmp/notes.md","worker/store.rs"],"reported_count":2}});
    let changes = |kind: &str| json!({"changes":{kind:["worker/store.rs"],format!("{kind}_count"):1}});
    let overlap = |evidence: &str| json!({"overlaps":[{"thread":"t-2","evidence":evidence,"files":["worker/store.rs"],"count":1}]});
    let nothing = json!({});
    for (case, access, independent, turns, record, can_have) in [
        ("changed nothing", "parent", false, &clean, &nothing, true),
        ("less access", "files-only", false, &clean, &nothing, true),
        ("less access, independent", "files-only", true, &clean, &nothing, true),
        ("independent", "parent", true, &clean, &nothing, false),
        (
            "reported a change",
            "parent",
            false,
            &clean,
            &changes("reported"),
            false,
        ),
        (
            "another change",
            "parent",
            false,
            &clean,
            &changes("unattributed"),
            true,
        ),
        ("shared a file", "parent", false, &clean, &overlap("reported"), false),
        ("may share a file", "parent", false, &clean, &overlap("expected"), true),
        ("edited", "parent", false, &edited, &nothing, false),
        ("edited later", "parent", false, &follow_up, &nothing, false),
        ("could not edit", "parent", false, &failed, &nothing, true),
        ("edited in an earlier task", "parent", false, &earlier, &nothing, true),
        ("edited outside the folder", "parent", false, &outside, &elsewhere, true),
        ("edited in and outside it", "parent", false, &both, &nothing, false),
        ("reported one inside", "parent", false, &clean, &one_inside, false),
        ("names cut short", "parent", false, &clean, &more_elsewhere, false),
    ] {
        let mut task = task("done");
        task["access"] = json!(access);
        task["independent"] = json!(independent);
        task["child"]["turn"] = json!(if case.contains("earlier") { 2 } else { 1 });
        for (field, value) in record.as_object().unwrap() {
            task[field] = value.clone();
        }
        let record = json!({"reply":"task-parent","thread":"child","parent":parent(&[task])});
        finished_child(&mut drawer, access, independent, turns);
        drawer.hear(&record);
        assert_eq!(drawer.shows("Checking the folder…"), can_have, "{case}");
        drawer.hear(&json!({"reply":"task-evidence","thread":"child"}));
        assert_eq!(drawer.shows("Evidence unavailable"), can_have, "{case}");
        assert_eq!(drawer.shows("Try again"), can_have, "{case}");
        finished_child(&mut drawer, access, independent, turns);
        drawer.hear(&record);
        drawer.hear(&json!({"reply":"task-evidence","thread":"child",
            "evidence":{"task":"fix","outcome":"done","assigned":{"turn":1,"answer_bytes":6},"checked":140}}));
        assert!(drawer.shows("No observation for this turn"), "{case}");
    }
    for (independent, turns, can_have) in [(false, &clean, true), (false, &edited, false), (true, &clean, false)] {
        finished_child(&mut drawer, "parent", independent, turns);
        drawer.happens(AgentEvent::Disconnected);
        assert_eq!(
            drawer.shows("Offline · Check on reconnect"),
            can_have,
            "{independent} {turns}"
        );
        drawer.happens(connected());
    }
}

fn card(title: &str, detail: &str) -> Value {
    json!({"reply":"resumed","thread":"parent","title":"Fix the limit","working":true,
        "turns":[{"turn":1,"state":"working","message":"Fix the limit",
        "requests":[{"request":"give","title":title,"kind":"other","detail":detail,
            "state":"waiting","answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":"Decline"}]}]}]})
}

fn shown(win: &mut VisualTestContext, role: Role, label: &str) -> Vec<gpui::accesskit::Rect> {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    tree.nodes
        .iter()
        .filter(|(_, node)| node.role() == role && node.label() == Some(label))
        .filter_map(|(_, node)| node.bounds())
        .collect()
}

#[test]
fn the_card_for_giving_work_fits_every_width_and_keeps_the_whole_brief() {
    let lines: String = (0..700).map(|line| format!("- step {line}\n")).collect();
    let detail =
        format!("Codex · gpt-5.4 · high\n/work/tide\nAccess: Full access\n\n{lines}\nExpected to change: a.rs");
    for large in [false, true] {
        for title in [
            give_work_title(1),
            give_work_title(3),
            crowbar_protocol::lever::HANDOFF_TITLE.into(),
        ] {
            let (mut cx, model) = if large {
                large_text_drawer(child_drawer)
            } else {
                let mut cx = TestAppContext::single();
                let model = child_drawer(&mut cx);
                (cx, model)
            };
            model.update(&mut cx, |m, _| {
                m.agent.handle_event(parse_agent_event(&card(&title, &detail)).unwrap());
            });
            let (view, win) = cx.add_window_view(|_, cx| {
                super::super::AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx)
            });
            for (width, height) in [
                (360., 480.),
                (360., 960.),
                (428., 860.),
                (640., 860.),
                (900., 860.),
                (1280., 960.),
            ] {
                win.simulate_resize(size(px(width), px(height)));
                win.run_until_parked();
                let place = format!("{width} by {height}, {title}, large text {large}");
                let brief = shown(win, Role::Label, &detail);
                let [brief] = brief.as_slice() else {
                    panic!("{place}: {brief:?}")
                };
                let scale = win.update(|w, _| f64::from(w.scale_factor()));
                assert!(
                    brief.x0 >= 0. && brief.x1 <= f64::from(width) * scale,
                    "{place}: {brief:?}"
                );
                view.read_with(win, |view, _| {
                    let frame = view.frame.borrow();
                    for id in ["answer:give:once", "answer:give:no"] {
                        let (_, at, _) = frame.controls.iter().find(|(name, _, _)| name == id).unwrap();
                        assert!(
                            at.right() <= px(width) && at.bottom() <= px(height),
                            "{place}: {id} {at:?}"
                        );
                    }
                });
                let collapse = format!("Collapse {title}");
                assert_eq!(shown(win, Role::Button, &collapse).len(), 1, "{place}");
                assert_eq!(
                    shown(
                        win,
                        Role::Label,
                        if title == crowbar_protocol::lever::HANDOFF_TITLE {
                            "A Model on the other machine can receive the brief and files it reads there. You can’t recall them."
                        } else {
                            "A Model can receive the brief and files it reads. You can’t recall them."
                        }
                    )
                    .len(),
                    1,
                    "{place}"
                );
            }
        }
    }
}
