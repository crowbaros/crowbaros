mod contact;

use super::*;
use crate::agent::controller::PairedGoalAction as Pick;
use crate::agent::types::{GoalsEvent, PairedGoalAnswer};
use crowbar_protocol::lever::{
    DelegateAccess, DelegateCapacity, DelegateModel, FleetCopy, FleetDestination, FleetMachine, FleetPair, FleetTarget,
    FleetTaskReport, LinkedGoalTask, LinkedProject, LinkedProjectRequest as Request, LinkedTarget, MachineId,
    ProjectPlace,
};
use std::net::SocketAddr;

fn link() -> LinkedProject {
    let machine = |name: &str| FleetMachine {
        name: name.into(),
        id: MachineId(name.into()),
    };
    LinkedProject {
        local: "one".into(),
        destination: FleetDestination {
            pair: FleetPair {
                local: machine("Desk"),
                peer: machine("Writer"),
                pairing: "pair".into(),
            },
            address: "127.0.0.1:1234".parse().unwrap(),
        },
        place: ProjectPlace {
            owner: MachineId("Writer".into()),
            project: "two".into(),
            folder: "/work/Book".into(),
            identity: "primary".into(),
        },
        name: "Stories".into(),
    }
}

fn offer() -> PairedGoalAnswer {
    PairedGoalAnswer::Targets(Box::new(FleetTaskReport::Targets {
        linked: Some(Box::new(LinkedTarget {
            id: "b".repeat(64),
            place: link().place,
            copy: Some(FleetCopy {
                id: "copy".into(),
                folder: "/work/Draft".into(),
                identity: "draft".into(),
            }),
        })),
        thread: "offered".into(),
        capacity: Some(DelegateCapacity {
            limit: 2,
            active: 0,
            available: 2,
            branch: None,
            project: None,
            depth: None,
        }),
        targets: vec![FleetTarget {
            instance: "reader".into(),
            models: vec![DelegateModel {
                id: "fixture".into(),
                efforts: Some(vec!["high".into()]),
            }],
            access: vec![DelegateAccess::Commands],
        }],
    }))
}

fn response(serial: u64, result: Result<PairedGoalAnswer, String>) -> AgentEvent {
    AgentEvent::Goals(GoalsEvent::Paired { serial, result })
}

fn paired(agent: &mut AgentController, action: Pick) -> Vec<AgentEffect> {
    act(agent, GoalAction::Paired(action))
}

fn sent(effects: Vec<AgentEffect>) -> Option<(u64, Request, Option<SocketAddr>)> {
    let mut commands = effects.into_iter().filter_map(|effect| match effect {
        AgentEffect::SendLeverCommand(AgentCommand::PairedGoal {
            serial,
            request,
            send_to,
        }) => Some((serial, *request, send_to)),
        _ => None,
    });
    let first = commands.next();
    assert!(commands.next().is_none());
    first
}

fn reviewed() -> AgentController {
    let mut agent = loaded();
    let goal = GoalTarget::from(agent.project().goals().unwrap().current().unwrap());
    let (serial, request, None) = sent(paired(&mut agent, Pick::SendTo(goal))).unwrap() else {
        panic!()
    };
    assert_eq!(
        request,
        Request::Links {
            local: Some("one".into())
        }
    );
    agent.handle_event(response(serial, Ok(PairedGoalAnswer::Links(vec![link()]))));
    assert!(sent(paired(&mut agent, Pick::Machine("pair".into()))).is_none());
    paired(&mut agent, Pick::Address("127.0.0.1:4567".into()));
    let (serial, request, None) = sent(paired(&mut agent, Pick::Check)).unwrap() else {
        panic!()
    };
    assert!(matches!(request,Request::GoalTask{operation} if matches!(*operation,LinkedGoalTask::Targets{..})));
    agent.handle_event(response(serial, Ok(offer())));
    assert!(sent(paired(&mut agent, Pick::Send)).is_none());
    paired(&mut agent, Pick::Choose(0));
    paired(&mut agent, Pick::Brief("Read the map".into(), None));
    agent
}

#[test]
fn a_late_offer_cannot_replace_the_reviewed_choice_or_start_a_new_assignment() {
    let mut agent = reviewed();
    let (serial, request, address) = sent(paired(&mut agent, Pick::Send)).unwrap();
    assert_eq!(address, Some("127.0.0.1:4567".parse().unwrap()));
    assert!(sent(paired(&mut agent, Pick::Send)).is_none());
    agent.handle_event(response(serial.wrapping_sub(1), Ok(offer())));
    assert!(sent(paired(&mut agent, Pick::Send)).is_none());
    agent.handle_event(response(serial, Err("No confirmation.".into())));
    paired(&mut agent, Pick::Change);
    paired(&mut agent, Pick::Choose(0));
    let (again, retried, at) = sent(paired(&mut agent, Pick::Send)).unwrap();
    assert_eq!((request, address), (retried, at));
    let query = read(act(&mut agent, GoalAction::Back));
    agent.handle_event(response(
        again,
        Ok(PairedGoalAnswer::Saved {
            task: "sent".into(),
            contact: Err("Unavailable".into()),
        }),
    ));
    agent.handle_event(parse_agent_event(&page(&query, 1)).unwrap());
    assert!(agent.project().goals().unwrap().paired.is_none());
    assert!(!agent.project().has_goal_drafts());
}

#[test]
fn an_incomplete_paste_cannot_send_the_previous_brief_after_going_back() {
    let mut agent = reviewed();
    let text = "Read the map";
    paired(
        &mut agent,
        Pick::Brief(text.into(), Some(crate::agent::controller::PasteFailure::TooLong)),
    );
    let query = read(act(&mut agent, GoalAction::Back));
    agent.handle_event(parse_agent_event(&page(&query, 1)).unwrap());
    let query = read(act(&mut agent, GoalAction::Resume));
    agent.handle_event(parse_agent_event(&page(&query, 1)).unwrap());
    assert!(sent(paired(&mut agent, Pick::Send)).is_none());
    paired(&mut agent, Pick::Brief("Read the map and key".into(), None));
    assert!(sent(paired(&mut agent, Pick::Send)).is_some());
}

#[test]
fn a_brief_is_restored_but_cannot_follow_a_goal_to_another_revision() {
    let mut agent = reviewed();
    let query = read(act(&mut agent, GoalAction::Back));
    agent.handle_event(parse_agent_event(&page(&query, 1)).unwrap());
    let query = read(act(&mut agent, GoalAction::Resume));
    let mut changed = page(&query, 1);
    changed["goals"][0]["revision"] = json!(2);
    agent.handle_event(parse_agent_event(&changed).unwrap());
    assert!(sent(paired(&mut agent, Pick::Send)).is_none());
    let goals = agent.project().goals().unwrap();
    assert_eq!(goals.paired.as_ref().unwrap().brief, "Read the map");
    assert!(goals.error.as_ref().unwrap().contains("goal changed"));
}

fn next(d: &Drawer<'_>) -> (u64, Request, Option<SocketAddr>) {
    sent(d.commands.try_iter().map(AgentEffect::SendLeverCommand).collect()).unwrap()
}

#[gpui::test]
fn the_drawer_reviews_a_copy_and_keeps_the_conversation_draft_and_focus_during_updates(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("l");
    let (serial, _, None) = next(&d) else { panic!() };
    deliver_event(
        &d.view,
        d.win,
        response(serial, Ok(PairedGoalAnswer::Links(vec![link()]))),
    );
    d.click("goal-machine:pair");
    d.win.simulate_input("127.0.0.1:4567");
    d.keys("enter");
    let (serial, _, None) = next(&d) else { panic!() };
    deliver_event(&d.view, d.win, response(serial, Ok(offer())));
    assert!(has(d.win, Role::Button, "Choose"));
    d.click("goal-harness:0");
    focus_is(d.win, "Assignment brief");
    d.win.simulate_input("Read the key");
    d.win.run_until_parked();
    deliver(
        &d.view,
        d.win,
        json!({"event":"goals-changed","version":1,"project":"one","thread":"t-1"}),
    );
    d.receive(1);
    focus_is(d.win, "Assignment brief");
    d.keys("ctrl-enter");
    let (serial, Request::GoalTask { operation }, Some(address)) = next(&d) else {
        panic!()
    };
    assert_eq!(address, "127.0.0.1:4567".parse::<SocketAddr>().unwrap());
    let LinkedGoalTask::Assign {
        thread,
        turn,
        assignment,
        ..
    } = *operation
    else {
        panic!()
    };
    assert_eq!((thread.as_str(), turn), ("t-1", 2));
    assert_eq!(assignment.work.brief, "Read the key");
    assert_eq!(assignment.work.access, DelegateAccess::Commands);
    assert_eq!(assignment.thread, "offered");
    let scope = assignment.goal.unwrap();
    assert_eq!((scope.goal.as_str(), scope.revision), ("g-map", 1));
    assert_eq!(scope.copy.unwrap().id, "copy");
    deliver_event(
        &d.view,
        d.win,
        response(
            serial,
            Ok(PairedGoalAnswer::Saved {
                task: "remote".into(),
                contact: Err("No confirmation.".into()),
            }),
        ),
    );
    d.receive(1);
    assert!(has(d.win, Role::List, "Project goals"));
    d.keys("escape");
    assert_eq!(
        d.view.read_with(d.win, |v, cx| v.input.read(cx).text()),
        "Conversation draft"
    );
}

fn tab_to(d: &mut Drawer<'_>, id: &str, label: &str) {
    for _ in 0..12 {
        d.keys("tab");
        d.win.update(Window::simulate_next_frame);
        d.win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(d.win).unwrap();
        if tree
            .nodes
            .iter()
            .any(|(id, node)| *id == tree.focus && node.label() == Some(label))
        {
            break;
        }
    }
    focus_is(d.win, label);
    let rect = control_bounds(&d.view, d.win, id).unwrap();
    assert!(
        rect.left() >= px(0.) && rect.top() >= px(0.) && rect.right() <= px(360.) && rect.bottom() <= px(720.),
        "{id} {rect:?}"
    );
}

#[gpui::test]
fn the_linked_machine_and_limits_can_be_chosen_by_keyboard_at_large_text_in_both_themes(cx: &mut TestAppContext) {
    bind(cx);
    for theme in [nullkeel_light(), nullkeel_dark()] {
        let mut d = Drawer::configured(cx, |model| {
            let mut catalog = crate::theme_catalog::showing(&theme);
            catalog.active.text_size = super::super::super::super::text_size(20);
            model.themes = Some(catalog);
        });
        d.keys("l");
        let (serial, _, None) = next(&d) else { panic!() };
        deliver_event(
            &d.view,
            d.win,
            response(serial, Ok(PairedGoalAnswer::Links(vec![link()]))),
        );
        tab_to(&mut d, "goal-machine:pair", "Choose Writer");
        d.keys("enter");
        d.win.simulate_input("127.0.0.1:4567");
        d.keys("enter");
        let (serial, _, None) = next(&d) else { panic!() };
        let mut remote = offer();
        let PairedGoalAnswer::Targets(report) = &mut remote else {
            panic!()
        };
        let FleetTaskReport::Targets {
            linked: Some(target), ..
        } = report.as_mut()
        else {
            panic!()
        };
        target.copy.as_mut().unwrap().folder = format!("/work/{}", "early editions/".repeat(40));
        deliver_event(&d.view, d.win, response(serial, Ok(remote)));
        tab_to(&mut d, "goal-harness:0", "Choose");
        d.keys("enter");
        d.win.update(Window::simulate_next_frame);
        d.win.run_until_parked();
        focus_is(d.win, "Assignment brief");
        let field = control_bounds(&d.view, d.win, "goal-brief").expect("brief in view before typing");
        let clip = d.view.read_with(d.win, |v, _| v.project_review_scroll().bounds());
        assert!(
            field.top() >= clip.top() && field.bottom() <= clip.bottom(),
            "{field:?} {clip:?}"
        );
        d.win.simulate_input("Read the index");
        d.win.run_until_parked();
        tab_to(&mut d, "goal-send", "Send assignment");
        d.keys("enter");
        let (_, Request::GoalTask { operation }, Some(_)) = next(&d) else {
            panic!()
        };
        assert!(
            matches!(*operation, LinkedGoalTask::Assign { assignment, .. } if assignment.work.brief == "Read the index")
        );
    }
}

fn pending_stop(d: &mut Drawer<'_>) -> Value {
    deliver(
        &d.view,
        d.win,
        json!({"event":"goals-changed","version":1,"project":"one","thread":"t-1"}),
    );
    let query = read(d.commands.try_iter().map(AgentEffect::SendLeverCommand).collect());
    let mut data = page(&query, 1);
    data["goals"].as_array_mut().unwrap().truncate(1);
    let goal = &mut data["goals"][0];
    goal["revision"] = json!(2);
    goal["state"] = json!("stopped");
    goal["change"] = json!("stop");
    goal["pending_stops"] = json!(["t-1"]);
    data["status"] = json!({"g-map":{"kind":"stopped","next":"Check what took effect.",
    "tasks":[{"id":"remote","thread":"t-1","turn":2,"group":"review","state":"working","paired":{
        "origin":link().destination.pair.local,"revision":1,"instance":"reader","model":"fixture","effort":"high",
        "access":"commands","view":{
            "direction":"outgoing","machine":link().destination.pair.peer,"thread":"offered",
            "child":{"thread":"t-2","turn":1},"state":"stopping","unconfirmed":true,
            "goal":{"project":"one","goal":"g-map","revision":1,"place":link().place,
                "copy":{"id":"copy","folder":format!("/work/{}", "edition".repeat(60)), "identity":"draft"}}
        }
    }}]}});
    data
}

#[gpui::test]
fn editing_before_first_contact_removes_send_but_keeps_the_original_assignment_visible(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    let mut data = pending_stop(&mut d);
    let goal = &mut data["goals"][0];
    goal["state"] = json!("open");
    goal["change"] = json!("edit");
    goal["pending_stops"] = json!([]);
    let status = &mut data["status"]["g-map"];
    status["kind"] = json!("waiting");
    let paired = &mut status["tasks"][0]["paired"];
    paired["view"]["state"] = json!("unsent");
    paired["view"]["unconfirmed"] = json!(false);
    paired["view"].as_object_mut().unwrap().remove("child");
    deliver(&d.view, d.win, data);
    assert!(has(d.win, Role::Status, "On Writer · Writer · Not sent"));
    assert!(!has(d.win, Role::Button, "Send saved task"));
    assert!(!has(d.win, Role::Button, "Reconnect"));
    assert!(has(d.win, Role::Button, "Send to machine"));
}

#[gpui::test]
fn a_pending_stop_opens_a_visible_address_field_and_contacts_only_the_recorded_parent_and_task(
    cx: &mut TestAppContext,
) {
    let mut d = Drawer::open(cx);
    let data = pending_stop(&mut d);
    deliver(&d.view, d.win, data);
    assert!(has(d.win, Role::Status, "On Writer · Writer · Stop requested"));
    tab_to(&mut d, "goal-reconnect:remote", "Follow up Stop");
    d.keys("enter");
    assert!(has(d.win, Role::Button, "Send Stop and check"));
    assert!(has(d.win, Role::Label, "Enter send Stop · Esc back"));
    let field = control_bounds(&d.view, d.win, "goal-address").expect("address visible on entering the form");
    assert!(
        field.top() >= px(0.) && field.bottom() < px(720.) && field.size.height > px(20.),
        "{field:?}"
    );
    d.win.simulate_input("127.0.0.1:9001");
    d.keys("enter");
    let (_, Request::GoalTask { operation }, None) = next(&d) else {
        panic!()
    };
    assert_eq!(
        *operation,
        LinkedGoalTask::Sync {
            thread: "t-1".into(),
            task: "remote".into(),
            address: "127.0.0.1:9001".parse().unwrap()
        }
    );
}

#[gpui::test]
fn a_long_linked_folder_keeps_the_address_in_view_and_the_first_keystroke_in_its_field(cx: &mut TestAppContext) {
    let mut d = Drawer::open(cx);
    d.keys("l");
    let (serial, _, None) = next(&d) else { panic!() };
    let mut selected = link();
    selected.place.folder = format!("/work/{}", "the next chapter/".repeat(96));
    deliver_event(
        &d.view,
        d.win,
        response(serial, Ok(PairedGoalAnswer::Links(vec![selected.clone()]))),
    );
    assert!(control_bounds(&d.view, d.win, "goal-machine:pair").is_none());
    tab_to(&mut d, "goal-machine:pair", "Choose Writer");
    d.keys("enter");
    d.win.update(Window::simulate_next_frame);
    d.win.run_until_parked();
    let bounds = control_bounds(&d.view, d.win, "goal-address").expect("the address field");
    let clip = d.view.read_with(d.win, |v, _| v.project_review_scroll().bounds());
    assert!(
        bounds.top() >= clip.top() && bounds.bottom() <= clip.bottom(),
        "{bounds:?} {clip:?}"
    );
    d.win.simulate_input("127.0.0.1:4200");
    d.keys("enter");
    let (_, Request::GoalTask { operation }, None) = next(&d) else {
        panic!()
    };
    assert_eq!(
        *operation,
        LinkedGoalTask::Targets {
            address: "127.0.0.1:4200".parse().unwrap(),
            link: Box::new(selected),
        }
    );
}

#[test]
fn a_stowed_brief_can_retry_the_same_assignment_after_lever_disconnects_during_send() {
    let mut agent = reviewed();
    let (serial, original, address) = sent(paired(&mut agent, Pick::Send)).unwrap();
    agent.handle_intent(AgentIntent::Action(ThreadAction::CancelMakeProject));
    assert!(agent.project().goals().is_none());
    agent.handle_event(AgentEvent::Disconnected);
    agent.handle_event(response(serial, Err("No confirmation.".into())));
    let mut connected = connected_before_first_model();
    let AgentEvent::Connected { preserved_thread, .. } = &mut connected else {
        panic!()
    };
    *preserved_thread = Some("t-1".into());
    assert!(sent(agent.handle_event(connected)).is_none());
    let query = read(act(&mut agent, GoalAction::Open));
    let refreshed = agent.handle_event(parse_agent_event(&page(&query, 1)).unwrap());
    assert!(sent(refreshed).is_none());
    let form = agent.project().goals().unwrap().paired.as_ref().unwrap();
    assert!(form.writing());
    assert_eq!(form.brief, "Read the map");
    let (next, retry, at) = sent(paired(&mut agent, Pick::Send)).unwrap();
    assert_ne!(next, serial);
    assert_eq!((retry, at), (original, address));
    agent.handle_event(response(serial, Err("No confirmation.".into())));
    assert!(sent(paired(&mut agent, Pick::Send)).is_none());
}
