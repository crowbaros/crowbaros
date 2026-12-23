use super::*;
use crate::agent::{
    AgentController, CommandSender, ThreadAction,
    types::{AgentCommand, LaunchOutcome},
};
use crowbar_protocol::lever::LaunchThread;
use std::sync::mpsc::Receiver;

fn drawer(cx: &mut TestAppContext) -> (Entity<AgentSurface>, &mut VisualTestContext, Receiver<AgentCommand>) {
    bind(cx);
    let model = drawer_test_model(cx);
    let (tx, rx) = CommandSender::capture_commands();
    model.update(cx, |m, _| {
        m.agent = AgentController::restore(Default::default(), 12);
        let mut connected = connected_before_first_model();
        let AgentEvent::Connected { status, .. } = &mut connected else {
            unreachable!()
        };
        status.harnesses = vec!["Work".into()];
        status.harness_ids = vec!["work".into()];
        status.models_chosen = true;
        m.agent.handle_event(connected);
        m.agent.handle_intent(AgentIntent::DrawerOpened);
        m.agent.handle_intent(AgentIntent::Action(ThreadAction::New));
        m.agent_tx = Some(tx);
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(540.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    let mut list = projects();
    list["projects"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"notes","name":"Field Notes","primary":"/work/Notes"}));
    deliver(&view, win, list);
    (view, win, rx)
}

fn launches(rx: &Receiver<AgentCommand>) -> Vec<LaunchThread> {
    rx.try_iter()
        .filter_map(|command| match command {
            AgentCommand::Launch(request) => Some(*request),
            AgentCommand::Send { .. } | AgentCommand::Select { thread: Some(_) } => panic!("Unexpected {command:?}"),
            _ => None,
        })
        .collect()
}

fn choose(view: &Entity<AgentSurface>, win: &mut VisualTestContext, text: &str, search: &str) {
    win.simulate_input(text);
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert!(has(win, Role::Dialog, "Start in background…"));
    win.update(|w, cx| assert!(view.read(cx).project_search.focus_handle(cx).is_focused(w)));
    win.simulate_input(search);
    win.run_until_parked();
}

#[gpui::test]
fn named_launch_requires_a_deliberate_choice_between_matching_folders(cx: &mut TestAppContext) {
    for (search, select, expected) in [
        ("Field Notes", "enter", Some("notes")),
        ("Books", "down enter", Some("one")),
        ("Books", "click", Some("two")),
        ("Books", "other", Some("two")),
        ("No project", "enter", None),
    ] {
        let (view, win, rx) = drawer(cx);
        choose(&view, win, "/launch Check the ending", search);
        if search == "Books" {
            assert!(has(win, Role::Button, "Books, /work/Books"));
            assert!(has(win, Role::Button, "Books, /other/Books"));
            win.simulate_keystrokes("enter");
            assert!(launches(&rx).is_empty());
            assert!(has(win, Role::Status, "Choose a destination or narrow the search."));
        }
        match select {
            "click" => click_drawer_control(&view, win, "launch-in:two"),
            "other" => {
                win.simulate_keystrokes("ctrl-a");
                win.simulate_input("other");
                win.simulate_keystrokes("enter");
            }
            keys => win.simulate_keystrokes(keys),
        }
        win.run_until_parked();
        assert_eq!(
            launches(&rx),
            [LaunchThread {
                switches: Some(Default::default()),
                request_id: Some(format!("{:032x}", 12)),
                message: Some("Check the ending".into()),
                project: expected.map(str::to_owned),
                plain_talk: expected.is_none(),
                ..Default::default()
            }],
            "{search} {select}"
        );
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    }
}

#[gpui::test]
fn a_missing_or_replaced_launch_destination_never_hands_enter_to_a_neighbor(cx: &mut TestAppContext) {
    for change in ["removed", "replaced", "duplicate"] {
        let (view, win, rx) = drawer(cx);
        choose(&view, win, "/launch", "Field Notes");
        let mut list = projects();
        let notes = |id, path| json!({"id":id,"name":"Field Notes","primary":path});
        list["projects"]
            .as_array_mut()
            .unwrap()
            .push(notes("other", "/second/Notes"));
        match change {
            "duplicate" => list["projects"]
                .as_array_mut()
                .unwrap()
                .push(notes("notes", "/work/Notes")),
            "replaced" => list["projects"][2] = notes("notes", "/changed/Notes"),
            _ => {}
        }
        deliver(&view, win, list);
        win.simulate_keystrokes("enter");
        assert!(launches(&rx).is_empty(), "{change}");
        assert!(has(win, Role::Dialog, "Start in background…"));
        win.simulate_keystrokes("escape");
        assert_eq!(
            view.read_with(win, |v, cx| v.model.read(cx).agent.current_draft().to_owned()),
            "/launch"
        );
    }
}

#[gpui::test]
fn offline_dismiss_restores_the_command_and_enter_explains_why_it_cannot_launch(cx: &mut TestAppContext) {
    let (view, win, rx) = drawer(cx);
    let command = "/launch Check the ending";
    choose(&view, win, command, "Field Notes");
    win.simulate_keystrokes("enter");
    let first = launches(&rx);
    let key = first[0].request_id.clone().unwrap();
    deliver_event(&view, win, AgentEvent::Disconnected);
    deliver_event(
        &view,
        win,
        AgentEvent::LaunchFinished {
            key,
            outcome: LaunchOutcome::Unconfirmed,
        },
    );
    click_drawer_control(&view, win, "dismiss-launch");
    assert!(!has(win, Role::Alert, "Launch unconfirmed."));
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert!(launches(&rx).is_empty());
    assert!(has(win, Role::Alert, "The Agent is not reachable right now."));
    assert_eq!(
        view.read_with(win, |v, cx| v.model.read(cx).agent.current_draft().to_owned()),
        command
    );
}

#[gpui::test]
fn a_retry_returns_a_keyboard_link_and_keeps_the_composer_focused_until_followed(cx: &mut TestAppContext) {
    let (view, win, rx) = drawer(cx);
    choose(&view, win, "/launch Check the ending", "Field Notes");
    win.simulate_keystrokes("enter");
    let first = launches(&rx);
    let key = first[0].request_id.clone().unwrap();
    win.simulate_input("Keep this draft");
    deliver_event(
        &view,
        win,
        AgentEvent::LaunchFinished {
            key: key.clone(),
            outcome: LaunchOutcome::Unconfirmed,
        },
    );
    assert!(has(win, Role::Alert, "Launch unconfirmed."));
    click_drawer_control(&view, win, "retry-launch");
    assert_eq!(launches(&rx), first);
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    deliver_event(
        &view,
        win,
        AgentEvent::LaunchFinished {
            key: key.clone(),
            outcome: LaunchOutcome::Refused("Try again shortly.".into()),
        },
    );
    assert!(has(win, Role::Alert, "Launch unconfirmed. Try again shortly."));
    click_drawer_control(&view, win, "retry-launch");
    assert_eq!(launches(&rx), first);
    assert!(!has(win, Role::Alert, "Launch unconfirmed. Try again shortly."));
    deliver_event(
        &view,
        win,
        AgentEvent::LaunchFinished {
            key,
            outcome: LaunchOutcome::Started {
                thread: "t-fresh".into(),
                title: "Index".into(),
            },
        },
    );
    assert!(launches(&rx).is_empty());
    win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
    assert!(has(win, Role::Link, "Open thread · Index"));
    let nodes = crowbar_ui::capture_window_tree(win).unwrap().nodes.len();
    assert!((0..nodes).any(|_| {
        win.simulate_keystrokes("tab");
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        tree.nodes
            .iter()
            .any(|(id, node)| *id == tree.focus && node.label() == Some("Open thread · Index"))
    }));
    win.simulate_keystrokes("enter");
    let selected: Vec<_> = rx
        .try_iter()
        .filter_map(|cmd| match cmd {
            AgentCommand::Select { thread } => thread,
            _ => None,
        })
        .collect();
    assert_eq!(selected, ["t-fresh"]);
    deliver(&view, win, json!({"reply":"resumed","thread":"t-fresh","turns":[]}));
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert!(agent.render_snapshot().back_from_visit);
        assert_eq!(agent.unsent_drafts()[0].text, "Keep this draft");
    });
}
