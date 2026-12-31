use super::*;
use crate::model::Model;
use crowbar_protocol::lever::ActivityAction;
use gpui::VisualContext;
use std::sync::mpsc::Receiver;

fn take(commands: &Receiver<AgentCommand>) -> (u64, ActivityAction) {
    let mut actions = commands.try_iter().filter_map(|command| match command {
        AgentCommand::InspectActivity { request, query } => Some((request, query)),
        AgentCommand::Stop { .. } => panic!("Activity must check Stop with Lever"),
        _ => None,
    });
    let action = actions.next().expect("an Activity request");
    assert!(actions.next().is_none());
    action
}

fn update(model: &Entity<Model>, win: &mut VisualTestContext, event: AgentEvent) {
    win.cx.update(|cx| crate::drawer::handle_agent_event(model, event, cx));
    win.run_until_parked();
}

fn report(model: &Entity<Model>, win: &mut VisualTestContext, request: u64, report: Value) {
    let event = parse_agent_event(&json!({"reply":"activity-report","request":request,"report":report})).unwrap();
    update(model, win, event);
}

fn snapshot() -> Value {
    let mut row = json!({
        "thread":"review","title":"Review","project":"book","project_name":"Books","turn":1,"outcome":"working",
        "working":true,"waiting":false,"queued":false,"waits":0,"assignments":0,"requests":[],
        "helpers":[{"id":"read","title":"Read","turn":1}],
        "processes":[{"pid":7,"role":"mcp-server","name":"server","resident_bytes":4096},
        {"pid":8,"role":"command","turn":1,"helper":"read","cpu_ms":43}]
    });
    let mut first = row.clone();
    first["assignments"] = json!(1);
    first["pending"] = json!([{"kind":"message"}]);
    first["waiting_deadlines"] = json!([{"task":"task-1","due_utc":"2001-06-01T18:00:00Z","seconds_until_due":-60}]);
    row["thread"] = json!("travel");
    row["title"] = json!("Route");
    row["project"] = json!("trip");
    row["project_name"] = json!("Trip");
    row["helpers"] = json!([]);
    row["processes"] = json!([]);
    json!({"view":"machine","threads":[first,row]})
}

fn preview() -> Value {
    json!({"view":"preview","preview":"one","targets":[
        {"thread":"review","title":"Review","turn":1,"helpers":1,"requests":0,"queued":1,"assignments":0,"waits":0},
        {"thread":"child","title":"Read sources","turn":2,"helpers":0,"requests":0,"queued":0,"assignments":0,"waits":1},
        {"thread":"proof","title":"Check captions","helpers":0,"requests":0,"queued":0,"assignments":0,"waits":0,
         "pending":[{"kind":"compaction","turn":2},{"kind":"message"}]}
    ]})
}

fn audit_dialog(win: &mut VisualTestContext, title: &str) -> crowbar_ui::TreeReport {
    let mut tree = crowbar_ui::capture_window_tree(win).unwrap();
    let nodes = tree
        .nodes
        .iter()
        .map(|(id, node)| (*id, node))
        .collect::<std::collections::HashMap<_, _>>();
    let dialog = nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Dialog && node.label() == Some(title))
        .unwrap();
    let mut pending = vec![*dialog.0];
    let mut controls = std::collections::HashSet::new();
    while let Some(id) = pending.pop() {
        if controls.insert(id) {
            pending.extend_from_slice(nodes[&id].children());
        }
    }
    assert!(controls.contains(&tree.focus), "the keyboard must stay inside {title}");
    tree.nodes.retain(|(id, _)| controls.contains(id));
    crowbar_ui::audit_tree(Some(&tree)).unwrap()
}

fn focused(win: &mut VisualTestContext) -> String {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    tree.nodes
        .iter()
        .find(|(id, _)| *id == tree.focus)
        .and_then(|(_, node)| node.label())
        .unwrap_or_default()
        .to_owned()
}

#[gpui::test]
fn machine_activity_is_optional_visits_the_selected_owner_and_retains_the_draft(cx: &mut TestAppContext) {
    bind(cx);
    for width in [360., 920.] {
        let model = new_thread_before_inventory(cx);
        let (tx, commands) = CommandSender::capture_commands();
        model.update(cx, |m, _| {
            m.agent_tx = Some(tx);
            m.agent.handle_event(
                parse_agent_event(&json!({"event":"threads","threads":[
                    {"thread":"review","title":"Review","working":true,"turns":1},
                    {"thread":"travel","title":"Route","working":true,"turns":1}
                ]}))
                .unwrap(),
            );
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
        let window = win.window_handle();
        model.update(win, |m, _| m.agent_window = Some(window));
        win.simulate_resize(size(px(width), px(640.)));
        deliver(
            &view,
            win,
            json!({"event":"projects","projects":[
                {"id":"book","name":"Books","primary":"/tmp/North/Books"},
                {"id":"trip","name":"Books","primary":"/tmp/South/Books"}
            ]}),
        );
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Keep my notes");
        assert!(!has(win, Role::Dialog, "Activity"));
        win.simulate_keystrokes("ctrl-shift-a");
        let (request, query) = take(&commands);
        assert_eq!(query, ActivityAction::Read);
        let mut namesakes = snapshot();
        namesakes["threads"][1]["project_name"] = json!("Books");
        report(&model, win, request, namesakes);
        assert!(has(
            win,
            Role::Status,
            "2 working · 0 waiting · 0 finished · 0 requests"
        ));
        assert_eq!(focused(win), "Open Review");
        let dialog = audit_dialog(win, "Activity");
        for label in ["Open Review", "Refresh", "Close"] {
            dialog.assert_visible(Role::Button, label);
        }
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let description = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Open Review"))
            .unwrap()
            .1
            .description()
            .unwrap();
        for label in [
            "North/Books",
            "review",
            "MCP server · PID 7",
            "Checking folders for a message",
            "Subagent read",
            "CPU time 43 ms",
            "Resident memory unknown",
            "Waiting assignment task-1 · Due 2001-06-01T18:00:00Z · 1m 0s overdue",
        ] {
            assert!(description.contains(label), "{description}");
        }
        win.simulate_keystrokes("down");
        assert_eq!(focused(win), "Open Route");
        assert!(
            crowbar_ui::capture_window_tree(win)
                .unwrap()
                .nodes
                .iter()
                .any(|(_, node)| {
                    node.label() == Some("Open Route")
                        && node.description().is_some_and(|text| text.contains("South/Books"))
                })
        );
        for _ in 0..6 {
            win.executor().advance_clock(std::time::Duration::from_secs(1));
            win.run_until_parked();
        }
        let (request, _) = take(&commands);
        let mut reordered = snapshot();
        reordered["threads"].as_array_mut().unwrap().reverse();
        report(&model, win, request, reordered);
        assert_eq!(focused(win), "Open Route");
        win.simulate_keystrokes("escape");
        win.simulate_input(" here");
        assert_eq!(
            model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
            "Keep my notes here"
        );
        win.simulate_keystrokes("ctrl-shift-a");
        let (request, _) = take(&commands);
        report(&model, win, request, snapshot());
        win.simulate_keystrokes("down enter");
        win.run_until_parked();
        assert!(!has(win, Role::Dialog, "Activity"));
        assert!(
            commands
                .try_iter()
                .any(|cmd| matches!(cmd, AgentCommand::Select { thread: Some(id) } if id == "travel"))
        );
    }
}

#[gpui::test]
fn machine_activity_reviews_only_on_request_and_discards_a_preview_across_reconnect(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (tx, commands) = CommandSender::capture_commands();
    model.update(cx, |m, _| m.agent_tx = Some(tx));
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 900., false, cx));
    let window = win.window_handle();
    model.update(win, |m, _| m.agent_window = Some(window));
    win.simulate_resize(size(px(900.), px(720.)));
    win.run_until_parked();
    click_drawer_control(&view, win, "show-activity");
    let (request, _) = take(&commands);
    report(&model, win, request, snapshot());
    win.simulate_keystrokes("tab enter");
    let (stale, action) = take(&commands);
    assert_eq!(
        action,
        ActivityAction::Preview {
            thread: "review".into()
        }
    );
    update(&model, win, AgentEvent::Disconnected);
    assert!(!has(win, Role::Button, "Open Review"));
    update(&model, win, connected_before_first_model());
    let (fresh, action) = take(&commands);
    assert_eq!(action, ActivityAction::Read);
    report(&model, win, stale, preview());
    assert!(!has(win, Role::Button, "Stop work"));
    report(&model, win, fresh, snapshot());
    click_drawer_control(&view, win, "activity-preview:review");
    let (request, action) = take(&commands);
    assert_eq!(
        action,
        ActivityAction::Preview {
            thread: "review".into()
        }
    );
    report(&model, win, request, preview());
    assert!(has(win, Role::Dialog, "What will stop"));
    assert_eq!(focused(win), "Cancel");
    let dialog = audit_dialog(win, "What will stop");
    for label in ["Cancel", "Stop work"] {
        dialog.assert_visible(Role::Button, label);
    }
    win.simulate_keystrokes("escape");
    let (request, action) = take(&commands);
    assert_eq!(action, ActivityAction::Read);
    report(&model, win, request, snapshot());
    assert_eq!(focused(win), "Preview Stop for Review");
    win.simulate_keystrokes("enter");
    let (request, _) = take(&commands);
    report(&model, win, request, preview());
    win.simulate_keystrokes("tab enter");
    let (request, action) = take(&commands);
    assert_eq!(
        action,
        ActivityAction::Stop {
            thread: "review".into(),
            preview: "one".into()
        }
    );
    report(
        &model,
        win,
        request,
        json!({"view":"unavailable","reason":"The work changed."}),
    );
    assert!(has(win, Role::Status, "The work changed."));
    assert!(!has(win, Role::Button, "Stop work"));
}

#[gpui::test]
fn machine_activity_scrolls_a_long_process_list_to_its_stop_and_keeps_the_original_budget(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (tx, commands) = CommandSender::capture_commands();
    model.update(cx, |m, _| m.agent_tx = Some(tx));
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    let window = win.window_handle();
    model.update(win, |m, _| m.agent_window = Some(window));
    win.simulate_resize(size(px(360.), px(480.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_keystrokes("ctrl-shift-a");
    let (request, _) = take(&commands);
    let mut data = snapshot();
    data["threads"][0]["processes"] = (1..=24)
        .map(|pid| {
            json!({
                "pid":pid, "role":"command", "project":"earlier", "name":"worker"
            })
        })
        .collect();
    data["projects"] = json!([
        {"project":"earlier","cpu_ms":51,"memory_bytes":4096},
        {"project":"book","cpu_ms":7,"memory_bytes":2048}
    ]);
    report(&model, win, request, data);
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let (_, button) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Open Review"))
        .unwrap();
    let description = button.description().unwrap();
    assert!(description.contains("Started in earlier"));
    assert!(description.contains("earlier · CPU time 51 ms"));
    assert!(description.contains("Project · CPU time 7 ms"));
    let button = |win: &mut VisualTestContext| {
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        control_bounds(&view, win, "activity-preview:review").unwrap()
    };
    let first = button(win);
    assert!(first.top() > px(480.));
    win.simulate_keystrokes("pagedown");
    assert!(button(win).top() < first.top());
    win.simulate_keystrokes("tab");
    let preview = button(win);
    assert!(preview.top() > px(0.) && preview.bottom() < px(480.), "{preview:?}");
    assert_eq!(focused(win), "Preview Stop for Review");
    win.simulate_keystrokes("shift-tab");
    assert_eq!(focused(win), "Open Review");
    assert!(button(win).top() > px(480.));
}
