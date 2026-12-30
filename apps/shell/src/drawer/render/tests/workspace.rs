// SPDX-License-Identifier: MIT
mod preview;

use super::{
    child_drawer, click_drawer_control, focus_button, press_and_hold,
    projects::{control_bounds, has},
    visible_turns::wheel_at,
};
use crate::{
    agent::wire::parse_agent_event,
    compositor::{
        Client, CompositorClient, Snapshot,
        test_support::{PATIENCE, exchange_versions, framed, patient, read_frame},
    },
    drawer::AgentSurface,
    model::Model,
};
use gpui::{Entity, Focusable, Role, TestAppContext, VisualTestContext, px, size};
use serde_json::{Value, json};
use std::{
    io::Write,
    os::unix::net::UnixStream,
    sync::Arc,
    time::{Duration, Instant},
};

fn children() -> Value {
    let child = |thread: &str, task: &str| {
        json!({
            "thread":thread, "title":"Chapter", "mode":"full-access",
            "parent":{"access":"parent","thread":"parent","turn":2,"group":"versions","task":task}
        })
    };
    json!({"event":"threads","threads":[
        {"thread":"parent","title":"Compare versions","mode":"full-access"},
        child("one","left"),child("two","right")
    ]})
}

fn versions() -> Value {
    let task = |id: &str, thread: &str, position: usize| {
        json!({
            "id":id,"purpose":id,"group":"versions","turn":2,"position":position,"state":"done",
            "access":"parent","mode":"full-access","child":{"thread":thread,"turn":1},
            "instance":"work","model":"example","started":2,"ended":3
        })
    };
    json!({"reply":"resumed","thread":"parent","mode":"full-access","turns":[
        {"turn":1,"state":"done","message":"Read the chapter","answer":"A line from the chapter.\n\n".repeat(45)},
        {"turn":2,"state":"done","message":"Compare versions","answer":"Both are ready.\n\nCompare the endings.\n\nChoose the clearer one.",
         "tasks":[task("left","one",0), task("right","two",1)]},
        {"turn":3,"state":"done","message":"Which ending should I use?","answer":"The second ending is shorter."}
    ]})
}

fn desktop() -> Snapshot {
    let editor = |id: &str, thread: &str| Client {
        address: id.into(),
        thread: Some(thread.into()),
        class: "com.crowbaros.Editor".into(),
        title: "chapter.txt".into(),
        ..Default::default()
    };
    Snapshot {
        connected: true,
        workspace: 4,
        clients: vec![editor("0x3", "two"), editor("0x1", "one"), editor("0x2", "two")],
        ..Default::default()
    }
}

fn arrangement(action: &str, window: Option<&str>, visiting: Option<&str>) -> Value {
    json!({"op":"arrange_agent_workspace","action":action,"thread":"two","window":window,"workspace":4,"visiting":visiting})
}

fn expect(peer: &mut UnixStream, request: Value, reply: Value) {
    loop {
        let received: Value = serde_json::from_str(&read_frame(peer)).unwrap();
        if received["op"] == "focus_agent" {
            peer.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
            continue;
        }
        assert_eq!(received, request);
        peer.write_all(&framed(&reply.to_string())).unwrap();
        break;
    }
}

fn recheck(peer: &mut UnixStream, desktop: &Snapshot) {
    let windows: Vec<_> = desktop
        .clients
        .iter()
        .map(|w| {
            json!({
                "id":w.address,"thread":w.thread,"title":w.title,"app_id":w.class,"workspace":w.workspace.id,"minimized":w.minimized
            })
        })
        .collect();
    expect(
        peer,
        json!({"op":"snapshot"}),
        json!({
            "reply":"snapshot","workspace":desktop.workspace,"visiting":desktop.visiting,
            "active":null,"locked":desktop.locked,"windows":windows
        }),
    );
}

fn workspace_alert(win: &mut VisualTestContext, message: &str) {
    let start = Instant::now();
    loop {
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        if let Some((_, node)) = tree
            .nodes
            .iter()
            .find(|(_, n)| n.role() == Role::Alert && n.label() == Some(message))
        {
            let bounds = node.bounds().unwrap();
            let (size, scale) = win.update(|w, _| (w.viewport_size(), f64::from(w.scale_factor())));
            assert!(bounds.width() > 0. && bounds.height() > 0.);
            assert!(bounds.x0 >= 0. && bounds.x1 <= f64::from(f32::from(size.width)) * scale);
            assert!(bounds.y0 >= 0. && bounds.y1 <= f64::from(f32::from(size.height)) * scale);
            return;
        }
        assert!(start.elapsed() < PATIENCE, "Missing workspace alert: {message}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn short_parent() -> Value {
    let mut parent = versions();
    parent["turns"][0]["answer"] = json!("Read.");
    parent
}

fn parent_surface(
    cx: &mut TestAppContext,
    popped: bool,
    parent: Value,
) -> (Entity<Model>, Entity<AgentSurface>, &mut VisualTestContext, UnixStream) {
    let model = child_drawer(cx);
    with_parent(cx, model, popped, parent)
}

fn with_parent(
    cx: &mut TestAppContext,
    model: Entity<Model>,
    popped: bool,
    parent: Value,
) -> (Entity<Model>, Entity<AgentSurface>, &mut VisualTestContext, UnixStream) {
    cx.executor().allow_parking();
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let (ours, mut peer) = UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(PATIENCE)).unwrap();
    let compositor = patient(ours, None);
    exchange_versions(&mut peer);
    model.update(cx, |m, _| {
        m.compositor = CompositorClient::from_adapter(Arc::new(compositor));
        m.snapshot = desktop();
        for event in [children(), parent] {
            m.agent.handle_event(parse_agent_event(&event).unwrap());
        }
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 427., popped, cx));
    win.simulate_resize(size(px(427.), px(936.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    (model, view, win, peer)
}

#[gpui::test]
fn a_popped_out_visit_names_the_global_way_back_before_the_window_can_disappear(cx: &mut TestAppContext) {
    let (model, _view, win, mut peer) = parent_surface(cx, true, short_parent());
    win.simulate_input("Keep this draft");
    win.run_until_parked();
    for workspace in 1..=9 {
        model.update(win, |m, _| m.snapshot.workspace = workspace);
        let label = format!("Visit workspace for right. Press Super+{workspace} to return.");
        assert!(has(win, Role::Button, &label), "Missing {label}");
        assert!(has(win, Role::Label, &format!("Press Super+{workspace} to return.")));
    }
    focus_button(win, "Visit workspace for right. Press Super+9 to return.");
    press_and_hold(win, "enter");
    let mut live = desktop();
    live.workspace = 9;
    recheck(&mut peer, &live);
    let mut visit = arrangement("visit", Some("0x2"), None);
    visit["workspace"] = json!(9);
    expect(&mut peer, visit, json!({"reply":"ok"}));
    for visiting in [Some("two"), None] {
        model.update(win, |m, _| m.snapshot.visiting = visiting.map(str::to_owned));
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        assert_eq!(
            model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
            "Keep this draft"
        );
        assert_eq!(
            has(win, Role::Button, "Return to workspace 9 from right"),
            visiting.is_some()
        );
    }
}

#[gpui::test]
fn a_changed_owner_or_an_unavailable_desktop_explains_why_visit_failed(cx: &mut TestAppContext) {
    let (model, view, win, mut peer) = parent_surface(cx, false, short_parent());
    win.run_until_parked();
    assert!(!has(win, Role::Label, "Press Super+4 to return."));
    let changed = "The window or workspace changed. Check the task and try again.";
    let unavailable = "The desktop is unavailable. Try again.";
    let visit = "task-workspace:right";
    click_drawer_control(&view, win, visit);
    let mut live = desktop();
    live.clients[2].thread = Some("one".into());
    recheck(&mut peer, &live);
    workspace_alert(win, changed);
    click_drawer_control(&view, win, visit);
    expect(
        &mut peer,
        json!({"op":"snapshot"}),
        json!({"reply":"error","message":"desktop unavailable"}),
    );
    workspace_alert(win, unavailable);
    assert!(!has(win, Role::Alert, changed));
    win.executor().advance_clock(Duration::from_secs(6));
    win.run_until_parked();
    assert!(!has(win, Role::Alert, unavailable));
    model.update(win, |m, _| m.compositor = CompositorClient::disconnected());
    click_drawer_control(&view, win, visit);
    workspace_alert(win, unavailable);
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
}

#[gpui::test]
fn opening_the_child_drops_the_parents_notice_and_any_pending_reply(cx: &mut TestAppContext) {
    for pending in [false, true] {
        let (model, view, win, mut peer) = parent_surface(cx, false, short_parent());
        win.run_until_parked();
        let unavailable = "The desktop is unavailable. Try again.";
        let refuse = |peer: &mut UnixStream| {
            expect(
                peer,
                json!({"op":"snapshot"}),
                json!({"reply":"error","message":"desktop unavailable"}),
            );
        };
        click_drawer_control(&view, win, "task-workspace:right");
        if !pending {
            refuse(&mut peer);
            workspace_alert(win, unavailable);
        }
        click_drawer_control(&view, win, "task:right");
        model.update(win, |m, cx| {
            let child = json!({"reply":"resumed","thread":"two","parent":children()["threads"][2]["parent"],
                "turns":[{"turn":1,"message":"Check the ending","origin":"assignment","state":"done","answer":"Ready."}]});
            m.agent.handle_event(parse_agent_event(&child).unwrap());
            assert_eq!(m.agent.state().thread(), Some("two"));
            cx.notify();
        });
        win.update(|w, _| w.refresh());
        win.run_until_parked();
        if pending {
            refuse(&mut peer);
        }
        assert!(!has(win, Role::Alert, unavailable));
        view.read_with(win, |v, _| assert!(v.scroll.workspace_feedback.waiting.is_none()));
    }
}

#[gpui::test]
fn an_assigned_window_is_checked_again_without_leaving_the_parents_place(cx: &mut TestAppContext) {
    let (model, view, win, mut peer) = parent_surface(cx, false, versions());
    win.simulate_input("Keep this draft");
    view.update(win, |v, cx| {
        v.input.update(cx, |input, cx| input.restore_selection((0, 4), cx));
    });
    win.run_until_parked();
    let middle = view.read_with(win, |v, _| v.scroll.active.bounds().center());
    wheel_at(win, middle, -4096.);
    wheel_at(win, middle, 28.);
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    let place = |win: &mut VisualTestContext| view.read_with(win, |v, _| v.scroll.active.position(true).unwrap());
    let before = place(win);
    assert!(!before.1.at_bottom);
    let paint = |win: &mut VisualTestContext, snapshot: &Snapshot| {
        model.update(win, |m, _| m.snapshot = snapshot.clone());
        win.update(|w, _| w.refresh());
        win.run_until_parked();
    };
    let visit = "task-workspace:right";
    let bring = "task-bring:right:0x3";
    let ok = json!({"reply":"ok"});
    let mut live = desktop();
    let area = view.read_with(win, |v, _| v.scroll.active.bounds());
    for control in [visit, bring] {
        let target = control_bounds(&view, win, control).unwrap();
        assert!(
            target.top() >= area.top() && target.bottom() <= area.bottom(),
            "{control} {target:?} in {area:?}"
        );
    }
    click_drawer_control(&view, win, visit);
    expect(
        &mut peer,
        json!({"op":"snapshot"}),
        json!({"reply":"error","message":"desktop unavailable"}),
    );
    click_drawer_control(&view, win, visit);
    live.clients[2].thread = Some("one".into());
    recheck(&mut peer, &live);
    click_drawer_control(&view, win, bring);
    live.clients.remove(0);
    recheck(&mut peer, &live);
    live = desktop();
    click_drawer_control(&view, win, visit);
    recheck(&mut peer, &live);
    expect(&mut peer, arrangement("visit", Some("0x2"), None), ok.clone());
    live.visiting = Some("two".into());
    paint(win, &live);
    click_drawer_control(&view, win, visit);
    recheck(&mut peer, &live);
    expect(&mut peer, arrangement("return", None, Some("two")), ok.clone());
    live.visiting = None;
    paint(win, &live);
    assert_eq!(place(win), before);
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.current_draft(), "Keep this draft");
        assert_eq!(m.agent.state().thread(), Some("parent"));
    });
    win.update(|w, cx| {
        let input = view.read(cx).input.read(cx);
        assert_eq!(input.selection(), (0, 4));
        assert!(input.focus_handle(cx).is_focused(w));
    });
    focus_button(win, "Visit workspace for right");
    press_and_hold(win, "space");
    recheck(&mut peer, &live);
    expect(&mut peer, arrangement("visit", Some("0x2"), None), ok.clone());
    live.visiting = Some("two".into());
    paint(win, &live);
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(
        tree.nodes
            .iter()
            .any(|(id, node)| *id == tree.focus && node.label() == Some("Return to workspace 4 from right"))
    );
    let name = "Bring here 0x3 · Editor — chapter.txt · right";
    focus_button(win, name);
    let before_refusal = place(win);
    press_and_hold(win, "enter");
    recheck(&mut peer, &live);
    expect(
        &mut peer,
        arrangement("bring_here", Some("0x3"), Some("two")),
        json!({"reply":"error","message":"no such window"}),
    );
    let refused = "Couldn’t confirm the move. Check the window before trying again.";
    workspace_alert(win, refused);
    assert_eq!(place(win), before_refusal);
    assert_eq!(
        model.read_with(win, |m, _| m.agent.current_draft().to_owned()),
        "Keep this draft"
    );
    view.read_with(win, |v, cx| assert_eq!(v.input.read(cx).selection(), (0, 4)));
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(
        tree.nodes
            .iter()
            .any(|(id, node)| *id == tree.focus && node.label() == Some(name))
    );
    press_and_hold(win, "enter");
    recheck(&mut peer, &live);
    expect(
        &mut peer,
        arrangement("bring_here", Some("0x3"), Some("two")),
        ok.clone(),
    );
    live.clients[0].workspace.id = 4;
    live.visiting = None;
    paint(win, &live);
    assert!(!has(win, Role::Alert, refused));
    assert!(control_bounds(&view, win, bring).is_none());
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    click_drawer_control(&view, win, visit);
    recheck(&mut peer, &live);
    expect(&mut peer, arrangement("visit", Some("0x2"), None), ok.clone());
    live.visiting = Some("two".into());
    live.clients.retain(|client| client.thread.as_deref() == Some("one"));
    paint(win, &live);
    assert!(control_bounds(&view, win, bring).is_none());
    win.simulate_keystrokes("ctrl-shift-w");
    expect(&mut peer, arrangement("return", None, Some("two")), ok);
    live.visiting = None;
    paint(win, &live);
    assert!(control_bounds(&view, win, visit).is_none());
    assert!(control_bounds(&view, win, "task:right").is_some());
    for locked in [true, false] {
        live = desktop();
        live.connected = locked;
        live.locked = locked;
        paint(win, &live);
        assert!(control_bounds(&view, win, visit).is_none());
        assert!(control_bounds(&view, win, bring).is_none());
        assert!(control_bounds(&view, win, "task:right").is_some());
    }
    paint(win, &desktop());
    let center = control_bounds(&view, win, visit).unwrap().center();
    win.simulate_mouse_down(center, gpui::MouseButton::Left, Default::default());
    let mut updated = children();
    updated["threads"][2]["parent"]["task"] = json!("later");
    model.update(win, |m, _| m.agent.handle_event(parse_agent_event(&updated).unwrap()));
    paint(win, &desktop());
    win.simulate_mouse_up(center, gpui::MouseButton::Left, Default::default());
    win.run_until_parked();
    assert!(control_bounds(&view, win, visit).is_none());
    assert!(control_bounds(&view, win, "task:right").is_some());
    assert_eq!(
        model
            .read_with(win, |m, _| m.agent.state().thread().map(str::to_owned))
            .as_deref(),
        Some("parent")
    );
}

#[gpui::test]
fn task_workspace_regression_wide_drawer_returns_from_a_sibling_even_after_its_last_window_closes(
    cx: &mut TestAppContext,
) {
    use crate::agent::{AgentIntent, ThreadAction};
    cx.executor().allow_parking();
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    let (ours, mut peer) = UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(PATIENCE)).unwrap();
    let compositor = patient(ours, None);
    exchange_versions(&mut peer);
    let mut live = desktop();
    model.update(cx, |m, _| {
        m.compositor = CompositorClient::from_adapter(Arc::new(compositor));
        m.snapshot = live.clone();
        let parent = short_parent();
        m.agent.handle_event(parse_agent_event(&children()).unwrap());
        m.agent.handle_intent(AgentIntent::Action(ThreadAction::Open("one".into())));
        for event in [
            json!({"reply":"resumed","thread":"one","parent":children()["threads"][1]["parent"],
                   "turns":[{"turn":1,"message":"First version","origin":"assignment","state":"done","answer":"Ready."}]}),
            json!({"reply":"task-parent","thread":"one","parent":{"thread":"parent","turns":parent["turns"]}}),
            children(),
        ] {
            m.agent.handle_event(parse_agent_event(&event).unwrap());
        }
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1000., false, cx));
    win.simulate_resize(size(px(1000.), px(950.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.run_until_parked();
    let ok = json!({"reply":"ok"});
    let paint = |win: &mut VisualTestContext, snapshot: &Snapshot| {
        model.update(win, |m, _| m.snapshot = snapshot.clone());
        win.update(|w, _| w.refresh());
        win.run_until_parked();
    };
    for empty in [false, true] {
        click_drawer_control(&view, win, "task-workspace:right");
        recheck(&mut peer, &live);
        expect(&mut peer, arrangement("visit", Some("0x2"), None), ok.clone());
        live.visiting = Some("two".into());
        if empty {
            live.clients.retain(|client| client.thread.as_deref() == Some("one"));
        }
        paint(win, &live);
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.label() == Some("Return to workspace 4"))
        );
        if empty {
            click_drawer_control(&view, win, "agent-workspace");
            expect(
                &mut peer,
                arrangement("return", None, Some("two")),
                json!({"reply":"error","message":"the workspace changed"}),
            );
            workspace_alert(
                win,
                "Couldn’t confirm the return. Check your workspace before trying again.",
            );
            win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
            click_drawer_control(&view, win, "agent-workspace");
        } else {
            win.simulate_keystrokes("ctrl-shift-w");
        }
        expect(&mut peer, arrangement("return", None, Some("two")), ok.clone());
        live.visiting = None;
        paint(win, &live);
        model.read_with(win, |m, _| assert_eq!(m.agent.state().thread(), Some("one")));
    }
}

#[gpui::test]
fn task_workspace_regression_the_chosen_minimized_window_is_identified(cx: &mut TestAppContext) {
    let model = child_drawer(cx);
    model.update(cx, |m, _| {
        m.snapshot = desktop();
        m.snapshot.clients[0].minimized = true;
        for event in [children(), short_parent()] {
            m.agent.handle_event(parse_agent_event(&event).unwrap());
        }
    });
    let (_, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 427., false, cx));
    win.simulate_resize(size(px(427.), px(936.)));
    win.run_until_parked();
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    for (window, minimized) in [("0x3", true), ("0x2", false)] {
        let label = tree
            .nodes
            .iter()
            .filter_map(|(_, node)| node.label())
            .find(|label| label.starts_with("Bring here") && label.contains(window))
            .unwrap();
        assert_eq!(label.contains("Minimized"), minimized, "{label}");
    }
}

#[gpui::test]
fn a_goal_visits_only_the_loaded_assignment_and_its_current_workspace(cx: &mut TestAppContext) {
    use crate::drawer::workspace::{Action, Choice};
    use crowbar_protocol::lever::GoalTask;

    let (model, _view, win, _peer) = parent_surface(cx, true, short_parent());
    model.read_with(win, |m, _| {
        let task = json!({"thread":"parent","id":"right","group":"versions","turn":2,"state":"done",
            "child":{"thread":"two","turn":1}});
        let choice = |data: &Value, snapshot: &Snapshot| {
            let task: GoalTask = serde_json::from_value(data.clone()).unwrap();
            Choice::for_goal(m.agent.state(), &task, snapshot)
        };
        let mut current = desktop();
        let visit = choice(&task, &current).unwrap();
        assert!(matches!(&visit.action, Action::Visit(window) if window == "0x2"));
        for (field, value) in [
            ("thread", json!("other")),
            ("id", json!("left")),
            ("group", json!("other")),
            ("turn", json!(1)),
            ("child", json!({"thread":"one","turn":1})),
            ("child", json!({"thread":"two","turn":2})),
            ("child", Value::Null),
        ] {
            let mut stale = task.clone();
            stale[field] = value;
            assert!(choice(&stale, &current).is_none());
        }
        current.clients.clear();
        assert!(choice(&task, &current).is_none());
        assert!(visit.requests(&current).is_none());
        current.visiting = Some("two".into());
        assert!(matches!(choice(&task, &current).unwrap().action, Action::Return));
        current.locked = true;
        assert!(choice(&task, &current).is_none());
    });
}

#[gpui::test]
fn workspace_previews_require_a_current_assignment_and_a_visible_window(cx: &mut TestAppContext) {
    let (model, view, win, _peer) = parent_surface(cx, false, short_parent());
    win.run_until_parked();
    for task in ["left", "right"] {
        assert!(control_bounds(&view, win, &format!("task-preview:{task}")).is_some());
        assert!(has(win, Role::Button, &format!("Preview workspace for {task}")));
    }
    let mut live = desktop();
    for client in &mut live.clients {
        if client.thread.as_deref() == Some("two") {
            client.minimized = true;
        }
    }
    model.update(win, |m, _| m.snapshot = live);
    win.update(|w, _| w.refresh());
    win.run_until_parked();
    assert!(control_bounds(&view, win, "task-preview:right").is_none());
    assert!(control_bounds(&view, win, "task-workspace:right").is_some());
    let mut updated = children();
    updated["threads"][1]["parent"]["access"] = json!("files-only");
    model.update(win, |m, _| m.agent.handle_event(parse_agent_event(&updated).unwrap()));
    win.update(|w, _| w.refresh());
    win.run_until_parked();
    assert!(control_bounds(&view, win, "task-preview:left").is_none());
    assert!(control_bounds(&view, win, "task:left").is_some());
}
