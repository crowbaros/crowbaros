use super::*;
use crate::agent::controller::{GoalTarget, GoalWords};

#[test]
fn a_goal_link_waits_for_the_matching_page_and_never_substitutes_another_goal() {
    let mut agent = conversation();
    let first = read(act(&mut agent, GoalAction::View("g-key".into())));
    let mut partial = page(&first, 1);
    partial["goals"].as_array_mut().unwrap().truncate(1);
    partial["next"] = json!(1);
    let next = read(agent.handle_event(parse_agent_event(&partial).unwrap()));
    assert_eq!(next.after, Some(1));
    assert!(!agent.project().goals().unwrap().ready);
    let mut last = page(&next, 2);
    last["goals"].as_array_mut().unwrap().remove(0);
    agent.handle_event(parse_agent_event(&last).unwrap());
    let current = agent.project().goals().unwrap().current().unwrap();
    assert_eq!((current.goal.as_str(), current.revision), ("g-key", 2));
    agent.handle_intent(AgentIntent::Action(ThreadAction::CancelMakeProject));
    for action in [GoalAction::View("g-missing".into()), GoalAction::Reload] {
        let query = read(act(&mut agent, action));
        agent.handle_event(parse_agent_event(&page(&query, 2)).unwrap());
        let panel = agent.project().goals().unwrap();
        assert!(panel.current().is_none());
        assert!(panel.error.as_deref().unwrap().contains("unavailable"));
    }
    act(&mut agent, GoalAction::Step { up: false });
    let panel = agent.project().goals().unwrap();
    assert!(panel.error.is_none());
    assert_eq!(panel.current().unwrap().goal, "g-map");
}

#[test]
fn an_unfinished_correction_is_separate_from_a_wording_edit_and_retries_only_its_own_key() {
    let mut agent = conversation();
    let query = read(act(&mut agent, GoalAction::Open));
    agent.handle_event(parse_agent_event(&page(&query, 1)).unwrap());
    let target = GoalTarget::from(agent.project().goals().unwrap().current().unwrap());
    act(&mut agent, GoalAction::Correct(target.clone()));
    let words = GoalWords {
        text: "Use the south map".into(),
        ..Default::default()
    };
    act(&mut agent, GoalAction::Typed(words.clone(), Default::default()));
    let back = read(act(&mut agent, GoalAction::Back));
    agent.handle_event(parse_agent_event(&page(&back, 1)).unwrap());
    act(&mut agent, GoalAction::Edit(target.clone()));
    let edit = agent.project().goals().unwrap().edit.as_ref().unwrap();
    assert!(!edit.correct);
    assert_eq!(edit.words.text, "Check the map");
    let back = read(act(&mut agent, GoalAction::Back));
    agent.handle_event(parse_agent_event(&page(&back, 1)).unwrap());
    act(&mut agent, GoalAction::Correct(target));
    let edit = agent.project().goals().unwrap().edit.as_ref().unwrap();
    assert!(edit.correct);
    assert_eq!(edit.words, words);
    let save = |effects: Vec<AgentEffect>| {
        effects
            .into_iter()
            .find_map(|e| match e {
                AgentEffect::SendLeverCommand(AgentCommand::ChangeGoal(request)) => Some(request),
                _ => None,
            })
            .unwrap()
    };
    let correction = save(act(&mut agent, GoalAction::Save(words)));
    let reload = read(agent.handle_event(AgentEvent::Error {
        request: Some(correction.key.clone()),
        code: crate::agent::types::DISCONNECTED.into(),
        message: "Lost receipt".into(),
    }));
    agent.handle_event(parse_agent_event(&page(&reload, 2)).unwrap());
    assert_eq!(save(act(&mut agent, GoalAction::Retry)), correction);
    assert!(act(&mut agent, GoalAction::Retry).is_empty());
}

#[gpui::test]
fn the_message_target_is_removable_and_correction_is_a_distinct_keyboard_action(cx: &mut TestAppContext) {
    bind(cx);
    for theme in [nullkeel_light(), nullkeel_dark()] {
        let model = drawer_test_model(cx);
        let (tx, commands) = CommandSender::capture_commands();
        model.update(cx, |m, _| {
            m.agent = conversation();
            m.agent_tx = Some(tx);
            let mut catalog = crate::theme_catalog::showing(&theme);
            catalog.active.text_size = super::super::super::text_size(20);
            m.themes = Some(catalog);
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(720.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Keep this draft");
        win.run_until_parked();
        let _ = commands.try_iter().count();
        let reply = |win: &mut VisualTestContext, revision| {
            win.run_until_parked();
            let query = commands
                .try_iter()
                .find_map(|command| match command {
                    AgentCommand::ProjectGoals(query) => Some(query),
                    _ => None,
                })
                .unwrap();
            deliver(&view, win, page(&query, revision));
            assert!(
                commands
                    .try_iter()
                    .all(|command| command == AgentCommand::DrawerThread(None))
            );
        };
        win.simulate_keystrokes("ctrl-shift-g");
        reply(win, 1);
        win.simulate_keystrokes("down m");
        win.run_until_parked();
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        assert!(has(win, Role::Link, "Goal · Revision 1 · Prepare a key"));
        assert!(has(win, Role::Button, "Remove goal target"));
        click_drawer_control(&view, win, "staged-goal");
        reply(win, 2);
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.project().goals().unwrap().current().unwrap().goal, "g-key");
        });
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        assert!(has(win, Role::Link, "Goal · Revision 1 · Prepare a key"));
        click_drawer_control(&view, win, "remove-staged-goal");
        assert!(!has(win, Role::Button, "Remove goal target"));
        win.simulate_keystrokes("ctrl-shift-g");
        reply(win, 2);
        win.simulate_keystrokes("down c");
        focus_is(win, "Goal");
        assert!(has(
            win,
            Role::Status,
            "Correcting this goal stops earlier work on it. Check what already took effect before sending another message."
        ));
        win.simulate_keystrokes("ctrl-a");
        win.simulate_input("Use the north key");
        win.simulate_keystrokes("ctrl-enter");
        win.run_until_parked();
        let AgentCommand::ChangeGoal(saved) = commands.try_recv().unwrap() else {
            panic!("expected a correction")
        };
        assert!(
            matches!(saved.change, GoalChange::Correct {goal,expected_revision:2,text,..}
            if goal == "g-key" && text == "Use the north key")
        );
        assert!(commands.try_recv().is_err());
        win.simulate_keystrokes("escape");
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.current_draft(), "Keep this draft");
            assert!(!m.agent.state().harness_started());
        });
    }
}

#[gpui::test]
fn a_reply_links_to_a_goal_and_its_actual_assignment_even_after_correction(cx: &mut TestAppContext) {
    bind(cx);
    let model = drawer_test_model(cx);
    let (tx, commands) = CommandSender::capture_commands();
    model.update(cx, |m, _| {
        m.agent = conversation();
        m.agent_tx = Some(tx);
        m.agent.handle_event(
            parse_agent_event(&json!({
                "reply":"resumed","thread":"t-1","cwd":"/work/Books","project":"one","turns":[
                    {"turn":1,"state":"done","message":"Read the map","answer":"Ready."},
                    {"turn":2,"state":"done","message":ORIGINAL,"answer":"[Map](crowbar-thread://t-1#goal-g-map)"}
                ]
            }))
            .unwrap(),
        );
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 420., false, cx));
    win.simulate_resize(size(px(420.), px(960.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Keep this draft");
    win.run_until_parked();
    assert!(has(win, Role::Link, "Open goal g-map"));
    click_drawer_control(&view, win, "goal-link:g-map");
    let query = commands
        .try_iter()
        .find_map(|command| match command {
            AgentCommand::ProjectGoals(query) => Some(query),
            _ => None,
        })
        .unwrap();
    let mut reply = page(&query, 1);
    reply["goals"][0]["revision"] = json!(2);
    reply["goals"][0]["change"] = json!("correct");
    reply["goals"][0]["routes"] = json!([{
        "revision":1,"source_turn":2,"task":"k-1","destination":{"thread":"t-2","turn":3},
        "instance":"reviewer","copy":"c-one","mode":"read-only","state":"done","sent":true,"review":true
    }]);
    deliver(&view, win, reply);
    assert!(has(win, Role::Link, "Open assignment 1 · Turn 3"));
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.role() == Role::Label
            && node.label().is_some_and(|line| {
                line.starts_with("Revision 1 · Sent · reviewer · Copy c-one") && line.contains("Review before relying")
            })
    }));
    click_drawer_control(&view, win, "goal-route:g-map:2:0");
    let visit = commands
        .try_iter()
        .find_map(|command| match command {
            AgentCommand::OpenGoalSource(visit) => Some(visit),
            _ => None,
        })
        .unwrap();
    assert_eq!((visit.goal.as_str(), visit.revision), ("g-map", 2));
    assert_eq!((visit.link.thread.as_str(), visit.link.turn), ("t-2", 3));
    assert_eq!(
        visit.link.target,
        crowbar_protocol::lever::GoalDestination::Route {
            index: 0,
            history: false
        }
    );
    model.read_with(win, |m, _| assert_eq!(m.agent.state().thread(), Some("t-1")));
    deliver(
        &view,
        win,
        json!({
            "reply":"history-source","request":visit.request,
            "source":{"thread":"t-2","cwd":"/work/Books","turns":[
                {"turn":3,"state":"done","message":"Check the map","answer":"Checked."}
            ]}
        }),
    );
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.state().thread(), Some("t-2"));
        assert_eq!(m.agent.draft_for("t-1"), Some("Keep this draft"));
        assert!(m.agent.project().goals().is_none());
    });
    assert!(has(win, Role::Button, "Back to where you left off"));
    assert!(
        !commands
            .try_iter()
            .any(|cmd| matches!(cmd, AgentCommand::Select { .. }))
    );
}
