mod continuations;
mod integration;
mod recovery;
mod routing;

use super::*;
use crate::agent::{
    AgentController, AgentEffect,
    controller::{DraftArchive, GoalAction},
};
use crowbar_protocol::lever::{GoalChange, ProjectGoals};
use gpui::Window;

const ORIGINAL: &str = "Check the map and prepare a key";

fn conversation() -> AgentController {
    let mut agent = AgentController::restore(DraftArchive::default(), 1);
    agent.handle_event(connected_before_first_model());
    agent.handle_intent(AgentIntent::DrawerOpened);
    agent.handle_event(parse_agent_event(&projects()).unwrap());
    agent.handle_event(
        parse_agent_event(&json!({"event":"threads","threads":[
            {"thread":"t-1","project":"one","conversation":true,"title":"Map","cwd":"/work/Books","turns":2},
            {"thread":"t-2","project":"one","title":"Independent","cwd":"/work/Books"}
        ]}))
        .unwrap(),
    );
    agent.handle_intent(AgentIntent::Action(ThreadAction::Open("t-1".into())));
    agent.handle_event(
        parse_agent_event(
            &json!({"reply":"resumed","thread":"t-1","cwd":"/work/Books","project":"one","turns":[
                {"turn":1,"state":"done","message":"Read the map","answer":"Read."},
                {"turn":2,"state":"done","message":ORIGINAL,"answer":"Ready."}
            ]}),
        )
        .unwrap(),
    );
    agent
}

fn page(query: &ProjectGoals, revision: u64) -> Value {
    assert_eq!(query.version, 1);
    assert_eq!(query.project, "one");
    assert_eq!(query.thread, "t-1");
    let first = json!({"goal":"g-map","revision":1,"state":"open","turn":2,"source":ORIGINAL,
        "text":"Check the map","actor":"drawer","change":"add","changed":1});
    let second = json!({"goal":"g-key","revision":revision,"state":"open","turn":2,"source":ORIGINAL,
        "text":if revision == 1 {"Prepare a key"} else {"Use the south key"},
        "actor":"terminal","change":if revision == 1 {"add"} else {"edit"},"changed":2});
    let goals = if query.goal.is_some() {
        json!([second])
    } else {
        json!([first, second])
    };
    let mut reply = json!({"reply":"project-goals","version":1,"request":query.request,"project":"one","thread":"t-1",
        "latest":{"turn":2,"message":ORIGINAL,"shortened":false},"idle":true,"goal":query.goal,"goals":goals});
    if let Some(turn) = serde_json::to_value(query).unwrap()["source_turn"].as_u64() {
        let message = if turn == 1 { "Read the map" } else { ORIGINAL };
        reply["source"] = json!({"turn":turn,"message":message,"shortened":false});
    }
    reply
}

fn act(agent: &mut AgentController, action: GoalAction) -> Vec<AgentEffect> {
    agent.handle_intent(AgentIntent::Action(ThreadAction::Goal(action)))
}

fn read(effects: Vec<AgentEffect>) -> ProjectGoals {
    let mut commands = effects.into_iter().filter_map(|effect| match effect {
        AgentEffect::SendLeverCommand(AgentCommand::DrawerThread(None)) => None,
        AgentEffect::SendLeverCommand(command) => Some(command),
        _ => None,
    });
    let Some(AgentCommand::ProjectGoals(query)) = commands.next() else {
        panic!("expected a goal query")
    };
    assert_eq!(commands.next(), None);
    query
}

#[test]
fn moving_in_a_goal_list_repaints_and_late_reads_cannot_restore_a_lost_owner() {
    let mut agent = conversation();
    let query = read(act(&mut agent, GoalAction::Open));
    agent.handle_event(parse_agent_event(&page(&query, 1)).unwrap());
    let moved = act(&mut agent, GoalAction::Step { up: false });
    assert!(moved.iter().any(|effect| matches!(effect, AgentEffect::NotifyDrawer)));
    assert_eq!(agent.project().goals().unwrap().current().unwrap().goal, "g-key");
    let newer = read(act(&mut agent, GoalAction::Reload));
    agent.handle_event(parse_agent_event(&page(&newer, 2)).unwrap());
    agent.handle_event(parse_agent_event(&page(&query, 1)).unwrap());
    assert_eq!(agent.project().goals().unwrap().current().unwrap().revision, 2);
    let lost = read(act(&mut agent, GoalAction::Reload));
    agent.handle_event(parse_agent_event(&json!({"event":"projects","projects":[]})).unwrap());
    agent.handle_event(parse_agent_event(&page(&lost, 1)).unwrap());
    assert!(agent.project().goals().is_none());
    assert!(act(&mut agent, GoalAction::Open).is_empty());
}

fn focus_is(win: &mut VisualTestContext, name: &str) {
    win.run_until_parked();
    win.update(Window::simulate_next_frame);
    win.run_until_parked();
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let (_, node) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
    assert_eq!(node.label(), Some(name));
}

#[gpui::test]
fn reading_and_editing_goals_by_keyboard_keeps_the_draft_and_requires_no_model(cx: &mut TestAppContext) {
    bind(cx);
    for theme in [nullkeel_light(), nullkeel_dark()] {
        let model = drawer_test_model(cx);
        let (tx, commands) = CommandSender::capture_commands();
        model.update(cx, |m, _| {
            m.agent = conversation();
            m.agent_tx = Some(tx);
            let mut catalog = crate::theme_catalog::showing(&theme);
            catalog.active.text_size = super::super::text_size(20);
            m.themes = Some(catalog);
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
        win.simulate_resize(size(px(360.), px(720.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Keep this draft");
        win.run_until_parked();
        assert!(has(win, Role::Button, "Project goals"));
        let _ = commands.try_iter().count();
        let receive = |win: &mut VisualTestContext, history: Option<&str>, revision| {
            win.run_until_parked();
            let AgentCommand::ProjectGoals(query) = commands.try_recv().unwrap() else {
                panic!("expected a goal query")
            };
            assert_eq!(query.goal.as_deref(), history);
            deliver(&view, win, page(&query, revision));
            assert!(
                commands
                    .try_iter()
                    .all(|command| command == AgentCommand::DrawerThread(None))
            );
        };
        win.simulate_keystrokes("ctrl-shift-g");
        receive(win, None, 1);
        assert!(has(win, Role::List, "Project goals"));
        for label in [
            "New goal",
            "Message",
            "Correct",
            "Edit",
            "History",
            "Finish",
            "Stop goal",
        ] {
            assert!(has(win, Role::Button, label), "{label}");
        }
        for name in [
            "goal-add",
            "goal-message",
            "goal-correct",
            "goal-edit",
            "goal-history",
            "goal-finish",
            "goal-stop",
        ] {
            let b = control_bounds(&view, win, name).unwrap();
            assert!(
                b.left() >= px(0.) && b.right() <= px(360.) && b.bottom() <= px(720.),
                "{name} {b:?}"
            );
        }
        win.simulate_keystrokes("down h");
        receive(win, Some("g-key"), 1);
        assert!(has(win, Role::List, "Goal revisions"));
        win.simulate_keystrokes("escape");
        receive(win, None, 1);
        win.simulate_keystrokes("enter");
        focus_is(win, "Goal");
        win.simulate_keystrokes("ctrl-a");
        win.simulate_input("My key");
        deliver(
            &view,
            win,
            json!({"event":"goals-changed","version":1,"project":"one","thread":"t-1"}),
        );
        receive(win, None, 2);
        win.simulate_keystrokes("ctrl-enter");
        focus_is(win, "Goal");
        assert!(has(
            win,
            Role::Alert,
            "Revision 2 was saved elsewhere. Go back to edit it. Your draft stays here."
        ));
        assert_eq!(view.read_with(win, |v, cx| v.goal_form().words(cx).text), "My key");
        assert!(commands.try_recv().is_err());
        win.simulate_keystrokes("escape");
        receive(win, None, 2);
        win.simulate_keystrokes("n");
        focus_is(win, "Goal");
        assert_eq!(view.read_with(win, |v, cx| v.goal_form().words(cx).text), ORIGINAL);
        win.simulate_keystrokes("ctrl-a");
        win.simulate_input("Check labels");
        win.simulate_keystrokes("tab");
        focus_is(win, "Done when");
        win.simulate_input("All checked");
        win.simulate_keystrokes("tab");
        focus_is(win, "Stop when");
        win.simulate_input("Before printing");
        win.simulate_keystrokes("ctrl-enter");
        win.run_until_parked();
        let AgentCommand::ChangeGoal(request) = commands.try_recv().unwrap() else {
            panic!("expected one goal change")
        };
        assert_eq!(
            request.change,
            GoalChange::Add {
                turn: 2,
                text: "Check labels".into(),
                done_when: Some("All checked".into()),
                stop_when: Some("Before printing".into()),
            }
        );
        assert_eq!(
            (request.project.as_str(), request.thread.as_str(), request.key.len()),
            ("one", "t-1", 32)
        );
        assert!(commands.try_recv().is_err());
        win.simulate_keystrokes("escape");
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        win.simulate_input(" here");
        model.read_with(win, |m, _| {
            assert_eq!(m.agent.current_draft(), "Keep this draft here");
            assert!(!m.agent.state().sending());
            assert!(!m.agent.state().harness_started());
        });
    }
}

#[test]
fn a_lost_save_retries_its_exact_key_only_after_the_same_conversation_is_confirmed() {
    use crate::agent::controller::GoalWords;

    let mut agent = conversation();
    let open = GoalAction::Record {
        thread: "t-1".into(),
        turn: 1,
    };
    let query = read(act(&mut agent, open));
    assert!(!agent.project().goals().unwrap().editing());
    agent.handle_event(parse_agent_event(&page(&query, 1)).unwrap());
    let panel = agent.project().goals().unwrap();
    assert!(panel.editing());
    assert_eq!(panel.edit.as_ref().unwrap().words.text, "Read the map");
    let save = GoalAction::Save(GoalWords {
        text: "Read the legend".into(),
        ..Default::default()
    });
    let command = |effects: Vec<AgentEffect>| {
        let mut commands = effects.into_iter().filter_map(|effect| match effect {
            AgentEffect::SendLeverCommand(command) => Some(command),
            _ => None,
        });
        let Some(AgentCommand::ChangeGoal(request)) = commands.next() else {
            panic!("expected one goal change")
        };
        assert_eq!(commands.next(), None);
        request
    };
    let request = command(act(&mut agent, save.clone()));
    assert!(matches!(&request.change, GoalChange::Add { turn: 1, text, .. } if text == "Read the legend"));
    assert!(act(&mut agent, save).is_empty());
    agent.handle_event(AgentEvent::Disconnected);
    assert!(agent.project().goals().unwrap().rows.is_empty());
    assert!(act(&mut agent, GoalAction::Retry).is_empty());
    let mut connected = connected_before_first_model();
    let AgentEvent::Connected { preserved_thread, .. } = &mut connected else {
        unreachable!()
    };
    *preserved_thread = Some("t-1".into());
    let effects = agent.handle_event(connected);
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, AgentEffect::SendLeverCommand(AgentCommand::ChangeGoal(_))))
    );
    let reconnect = effects
        .into_iter()
        .find_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::ProjectGoals(query)) => Some(query),
            _ => None,
        })
        .unwrap();
    assert_ne!(query.request, reconnect.request);
    agent.handle_event(parse_agent_event(&page(&query, 1)).unwrap());
    assert!(act(&mut agent, GoalAction::Retry).is_empty());
    agent.handle_event(parse_agent_event(&page(&reconnect, 2)).unwrap());
    let retried = command(act(&mut agent, GoalAction::Retry));
    assert_eq!(retried, request);
    let saved = json!({"reply":"goal-changed","version":1,"key":request.key,"project":"one","thread":"t-1",
        "replayed":true,"goal":{"goal":"g-new","turn":1,"source":"Read the map","text":"Read the legend",
        "revision":1,"actor":"drawer","change":"add","state":"open","changed":3}});
    let next = read(agent.handle_event(parse_agent_event(&saved).unwrap()));
    let mut current = page(&next, 2);
    current["goals"].as_array_mut().unwrap().push(saved["goal"].clone());
    agent.handle_event(parse_agent_event(&current).unwrap());
    let panel = agent.project().goals().unwrap();
    assert!(!panel.retry && !panel.saving() && !panel.editing());
    assert_eq!(panel.current().unwrap().goal, "g-new");
    assert!(act(&mut agent, GoalAction::Retry).is_empty());
}

#[test]
fn an_editor_cannot_restore_a_goal_whose_source_is_gone() {
    use crate::agent::controller::{GoalTarget, GoalWords};

    let mut agent = conversation();
    let query = read(act(&mut agent, GoalAction::Open));
    let mut original = page(&query, 1);
    original["goals"][0]["turn"] = json!(1);
    original["goals"][0]["source"] = json!("Read the map");
    agent.handle_event(parse_agent_event(&original).unwrap());
    let target = GoalTarget::from(agent.project().goals().unwrap().current().unwrap());
    act(&mut agent, GoalAction::Edit(target.clone()));
    assert!(agent.project().goals().unwrap().editing());
    let query = read(act(&mut agent, GoalAction::Reload));
    let mut changed = page(&query, 1);
    changed["goals"].as_array_mut().unwrap().remove(0);
    let effects = agent.handle_event(parse_agent_event(&changed).unwrap());
    assert!(effects.iter().any(|e| matches!(e, AgentEffect::ProjectFormOpened)));
    let panel = agent.project().goals().unwrap();
    assert!(panel.edit.is_none());
    assert!(panel.error.is_some());
    assert_eq!(panel.current().unwrap().goal, "g-key");
    assert!(act(&mut agent, GoalAction::Finish(target)).is_empty());
    let stale = GoalAction::Save(GoalWords {
        text: "Replace".into(),
        ..Default::default()
    });
    assert!(act(&mut agent, stale).is_empty());
}

#[test]
fn a_refused_save_keeps_the_words_but_requires_another_confirmed_read_before_showing_them() {
    use crate::agent::controller::{GoalTarget, GoalWords};

    let mut agent = conversation();
    let query = read(act(&mut agent, GoalAction::Open));
    agent.handle_event(parse_agent_event(&page(&query, 1)).unwrap());
    act(&mut agent, GoalAction::Step { up: false });
    let target = GoalTarget::from(agent.project().goals().unwrap().current().unwrap());
    act(&mut agent, GoalAction::Edit(target));
    let words = GoalWords {
        text: "My draft".into(),
        ..Default::default()
    };
    let saved = act(&mut agent, GoalAction::Save(words.clone()));
    let request = saved
        .into_iter()
        .find_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::ChangeGoal(change)) => Some(change.key),
            _ => None,
        })
        .unwrap();
    let error = json!({"reply":"error","code":"project-error","request":request,"message":"Check this goal."});
    let query = read(agent.handle_event(parse_agent_event(&error).unwrap()));
    let panel = agent.project().goals().unwrap();
    assert!(!panel.editing() && panel.rows.is_empty());
    assert!(act(&mut agent, GoalAction::Save(words.clone())).is_empty());
    agent.handle_event(parse_agent_event(&page(&query, 2)).unwrap());
    let panel = agent.project().goals().unwrap();
    assert!(panel.editing());
    assert_eq!(panel.edit.as_ref().unwrap().words, words);
    assert_eq!(panel.conflict().unwrap().revision, 2);
    assert!(act(&mut agent, GoalAction::Save(words)).is_empty());
}
