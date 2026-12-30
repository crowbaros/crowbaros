mod alternatives;
mod replies;

use super::*;
use crate::agent::controller::{FolderAction, GoalCopies, GoalTarget};
use crate::agent::types::CopyResponse;
use crowbar_protocol::lever::{GoalWork, IntegrationAction as Action, ReviewCopies};
use std::sync::mpsc::Receiver;

fn goal_page(query: &ProjectGoals) -> Value {
    let mut reply = page(query, 1);
    reply["status"] = json!({"g-map":{"kind":"review","next":"Review the project.",
        "integration":{"point":"i-map","revision":1},
        "check":{"thread":"t-copy","turn":1,"id":"copied","state":"done"}},
        "g-key":{"kind":"waiting","next":"Waiting."}});
    reply
}

fn response(key: String, kind: &str, current: bool) -> AgentEvent {
    let destination = json!({"path":"/work/Books","identity":"original"});
    let receipt = json!({"point":"i-map","project":"one","destination":destination,
        "goal":{"thread":"t-1","goal":"g-map","revision":1,"current_revision":1,"state":"open","text":"Check the map"},
        "destination_revision":"original","at":2,"sources":[],"selected":[],"written":["map"],"left":[],
        "state":"applied","other_acts":0,"check":{"run":"a-map","script":"map","revision":"project",
            "name":"Proof","status":"succeeded","exit_code":0,"at":2,"changed":false,"files":"proof","goal_revision":1}});
    let mut view = json!({"type":kind,"receipt":receipt,"current":current,"check_current":current,"verified":current});
    if kind == "review" {
        view["recovery"] = json!({"destination":destination,"files":[]});
        view["revision"] = json!("project");
        view["checks"] = json!([]);
    }
    AgentEvent::CopiesChecked {
        key,
        result: Ok(CopyResponse::Integration {
            view: Box::new(serde_json::from_value(view).unwrap()),
            check: None,
        }),
    }
}

fn expect_request(commands: impl Iterator<Item = AgentCommand>, action: Action) -> String {
    let mut requests = commands.filter_map(|command| match command {
        AgentCommand::Integrate { key, request } => Some((key, request)),
        _ => None,
    });
    let (key, request) = requests.next().unwrap();
    assert!(requests.next().is_none());
    assert_eq!(request.project, "one");
    assert_eq!(
        request.goal,
        Some(GoalWork {
            goal: "g-map".into(),
            expected_revision: 1
        })
    );
    assert_eq!(request.action, action);
    key
}

fn goals(commands: &Receiver<AgentCommand>) -> ProjectGoals {
    commands
        .try_iter()
        .find_map(|command| match command {
            AgentCommand::ProjectGoals(query) => Some(query),
            _ => None,
        })
        .unwrap()
}

#[test]
fn a_late_inspection_cannot_follow_selection_or_change_a_draft() {
    let mut agent = conversation();
    agent.handle_intent(AgentIntent::DraftChanged("Keep my draft".into()));
    let query = read(act(&mut agent, GoalAction::Open));
    let effects = agent.handle_event(parse_agent_event(&goal_page(&query)).unwrap());
    let commands = effects.into_iter().filter_map(|effect| match effect {
        AgentEffect::SendLeverCommand(command) => Some(command),
        _ => None,
    });
    let key = expect_request(commands, Action::Inspect { point: "i-map".into() });
    let target = GoalTarget::from(agent.project().goals().unwrap().current().unwrap());
    act(&mut agent, GoalAction::Step { up: false });
    let late = agent.handle_event(response(key, "inspection", true));
    assert!(late.is_empty());
    assert!(agent.project().goals().unwrap().destination.is_none());
    assert!(
        act(
            &mut agent,
            GoalAction::Copies(target.clone(), GoalCopies::Result("i-map".into()))
        )
        .is_empty()
    );
    act(&mut agent, GoalAction::Step { up: true });
    assert!(
        act(
            &mut agent,
            GoalAction::Copies(target.clone(), GoalCopies::Result("i-other".into()))
        )
        .is_empty()
    );
    let opening = act(&mut agent, GoalAction::Copies(target, GoalCopies::Project));
    assert!(opening.iter().any(|effect| matches!(effect,
        AgentEffect::SendLeverCommand(AgentCommand::ManageCopies { target: ReviewCopies::Project {project, before: None}, confirmation: None, .. })
        if project == "one")));
    let picker = agent.render_snapshot().folder_picker.unwrap();
    let scope = picker.goal.as_ref().unwrap();
    assert_eq!(scope.work.goal, "g-map");
    let close = agent.handle_intent(AgentIntent::Action(ThreadAction::WorkFolder(FolderAction::Close)));
    let query = read(close);
    agent.handle_event(parse_agent_event(&goal_page(&query)).unwrap());
    assert_eq!(agent.project().goals().unwrap().current().unwrap().goal, "g-map");
    assert_eq!(agent.current_draft(), "Keep my draft");
}

#[gpui::test]
fn goal_integration_opens_the_saved_project_result_by_keyboard_and_restores_the_draft(cx: &mut TestAppContext) {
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
        win.simulate_input("Keep my draft");
        win.simulate_keystrokes("ctrl-shift-g");
        win.run_until_parked();
        deliver(&view, win, goal_page(&goals(&commands)));
        let key = expect_request(commands.try_iter(), Action::Inspect { point: "i-map".into() });
        deliver_event(&view, win, response(key, "inspection", true));
        let verified = "Verified in project\n/work/Books\nProof · Succeeded · Goal revision 1";
        assert!(has(win, Role::Status, verified));
        assert!(has(win, Role::Button, "Review result"));
        assert!(has(win, Role::Button, "Compare copies"));
        deliver_event(&view, win, AgentEvent::FilesEdited(None));
        assert!(!has(win, Role::Status, verified));
        win.simulate_keystrokes("v");
        win.run_until_parked();
        let key = expect_request(commands.try_iter(), Action::Review { point: "i-map".into() });
        deliver_event(&view, win, response(key, "review", true));
        assert!(has(win, Role::Status, "Verified in project"));
        win.simulate_resize(size(px(360.), px(390.)));
        win.run_until_parked();
        let scroll = view.read_with(win, |v, _| v.project_review_scroll().clone());
        assert!(scroll.max_offset().y > px(0.));
        win.simulate_keystrokes("pagedown");
        assert!(scroll.offset().y < px(0.));
        win.simulate_keystrokes("pageup");
        assert_eq!(scroll.offset().y, px(0.));
        win.simulate_resize(size(px(360.), px(720.)));
        win.run_until_parked();
        deliver_event(&view, win, AgentEvent::FilesEdited(None));
        assert!(!has(win, Role::Status, "Verified in project"));
        assert!(has(win, Role::Button, "Review again"));
        win.simulate_keystrokes("shift-tab enter");
        win.run_until_parked();
        let key = expect_request(commands.try_iter(), Action::Review { point: "i-map".into() });
        deliver_event(&view, win, response(key, "review", false));
        assert!(has(
            win,
            Role::Status,
            "Applied · destination changed. Review the files before continuing."
        ));
        assert!(!has(win, Role::Button, "Apply selection"));
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        deliver(&view, win, goal_page(&goals(&commands)));
        let key = expect_request(commands.try_iter(), Action::Inspect { point: "i-map".into() });
        deliver_event(&view, win, response(key, "inspection", false));
        win.simulate_keystrokes("escape");
        win.run_until_parked();
        win.update(|w, cx| assert!(view.read(cx).input.focus_handle(cx).is_focused(w)));
        model.read_with(win, |m, _| assert_eq!(m.agent.current_draft(), "Keep my draft"));
    }
}
