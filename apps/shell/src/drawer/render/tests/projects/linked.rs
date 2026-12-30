mod recovery;

use super::*;
use crowbar_protocol::lever::{
    FleetDestination, FleetMachine, FleetPair, LinkedProject, LinkedProjectReply as Answer,
    LinkedProjectRequest as Request, LinkedThread, MachineId, OwnedThread, ProjectPlace, ProjectReport, ProjectStart,
    ProjectVisit, ThreadState,
};
use gpui::EntityInputHandler;
use std::sync::mpsc::Receiver;
use std::time::Duration;

fn link() -> LinkedProject {
    let machine = |name: &str| FleetMachine {
        name: name.into(),
        id: MachineId(name.into()),
    };
    LinkedProject {
        local: "one".into(),
        destination: FleetDestination {
            pair: FleetPair {
                local: machine("Reader"),
                peer: machine("Writer"),
                pairing: "agreed".into(),
            },
            address: "127.0.0.1:1234".parse().unwrap(),
        },
        place: ProjectPlace {
            owner: MachineId("Writer".into()),
            project: "two".into(),
            folder: "/work/Stories".into(),
            identity: "folder".into(),
        },
        name: "Stories".into(),
    }
}

fn request(sent: &Receiver<AgentCommand>) -> (u64, Request) {
    sent.try_iter()
        .find_map(|command| match command {
            AgentCommand::LinkedProject { serial, request } => Some((serial, *request)),
            _ => None,
        })
        .unwrap()
}

fn deliver_linked(view: &Entity<AgentSurface>, win: &mut VisualTestContext, serial: u64, answer: Answer) {
    deliver_event(
        view,
        win,
        AgentEvent::LinkedProject {
            serial,
            outcome: Ok(Box::new(answer)),
        },
    );
}

fn visited(response: ProjectReport) -> Answer {
    Answer::Visited {
        link: link(),
        response: Box::new(response),
    }
}

fn results(threads: Vec<LinkedThread>) -> Answer {
    visited(ProjectReport::Threads {
        start: ProjectStart {
            instance: Some("writer".into()),
            mode: Some("read-only".into()),
            ..Default::default()
        },
        threads,
        next: None,
    })
}

fn search_request(sent: &Receiver<AgentCommand>, query: &str) -> u64 {
    let (serial, action) = request(sent);
    assert_eq!(
        action,
        Request::Visit {
            link: link(),
            operation: Box::new(ProjectVisit::Threads {
                query: query.into(),
                offset: 0
            }),
        }
    );
    serial
}

fn owner_search(
    cx: &mut TestAppContext,
    width: f32,
) -> (Entity<AgentSurface>, &mut VisualTestContext, Receiver<AgentCommand>) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (tx, sent) = CommandSender::capture_commands();
    model.update(cx, |m, _| m.agent_tx = Some(tx));
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., width, false, cx));
    win.simulate_resize(size(px(width), px(960.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    win.simulate_input("Private local edit");
    win.simulate_keystrokes("ctrl-p down down down enter");
    assert!(has(win, Role::Button, "Paired machines"));
    win.simulate_keystrokes("alt-m");
    let (serial, list) = request(&sent);
    assert_eq!(
        list,
        Request::Links {
            local: Some("one".into())
        }
    );
    deliver_linked(
        &view,
        win,
        serial,
        Answer::Links {
            links: vec![link()],
            pairs: vec![link().destination.pair],
        },
    );
    click_drawer_control(&view, win, "linked-visit:Writer");
    deliver_linked(&view, win, search_request(&sent, ""), results(Vec::new()));
    (view, win, sent)
}

#[gpui::test]
fn escape_returns_to_the_machines_after_clicking_search_with_the_owner_offline(cx: &mut TestAppContext) {
    let (view, win, sent) = owner_search(cx, 360.);
    click_drawer_control(&view, win, "linked-new");
    win.simulate_input("Draft for Writer");
    win.simulate_keystrokes("escape");
    win.simulate_input("ending");
    win.simulate_keystrokes("enter");
    let row = LinkedThread {
        target: OwnedThread {
            place: link().place,
            thread: "chapter".into(),
        },
        title: "Check the ending".into(),
        state: ThreadState::Done,
        start: ProjectStart::default(),
        turn: Some(2),
        waiting: false,
    };
    deliver_linked(&view, win, search_request(&sent, "ending"), results(vec![row.clone()]));
    click_drawer_control(&view, win, "linked-open:chapter");
    let (serial, open) = request(&sent);
    assert_eq!(
        open,
        Request::Visit {
            link: link(),
            operation: Box::new(ProjectVisit::Open {
                target: row.target.clone(),
                before: None
            }),
        }
    );
    deliver_linked(
        &view,
        win,
        serial,
        visited(ProjectReport::Opened {
            thread: Box::new(row),
            turns: Vec::new(),
            before: None,
        }),
    );
    win.simulate_keystrokes("escape");
    click_drawer_control(&view, win, "linked-search");
    let serial = search_request(&sent, "ending");
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    assert!(control_bounds(&view, win, "linked-busy").is_some());
    let reason = "Results are incomplete. The machine is unavailable or the connection closed. Check the address and the other machine.";
    deliver_linked(
        &view,
        win,
        serial,
        visited(ProjectReport::Unavailable { reason: reason.into() }),
    );
    assert!(has(win, Role::Alert, reason));
    assert!(has(win, Role::Dialog, "Stories on Writer"));
    assert!(control_bounds(&view, win, "linked-open:chapter").is_none());
    click_drawer_control(&view, win, "linked-new");
    win.simulate_keystrokes("escape");
    assert!(has(win, Role::Alert, reason));
    assert!(control_bounds(&view, win, "linked-open:chapter").is_none());
    view.read_with(win, |v, cx| assert_eq!(v.project_search.read(cx).text(), "ending"));
    win.simulate_keystrokes("escape");
    assert!(has(win, Role::Dialog, "Paired machines"));
    assert!(control_bounds(&view, win, "linked-unlink:Writer").is_some());
    assert!(control_bounds(&view, win, "linked-query").is_none());
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert_eq!(agent.current_draft(), "Private local edit");
        let drafts = &agent.project().linked.drafts;
        assert_eq!(drafts.len(), 1);
        assert!(drafts[0].belongs_to(&link()));
        assert_eq!(drafts[0].text, "Draft for Writer");
    });
    assert!(
        sent.try_iter()
            .all(|command| !matches!(command, AgentCommand::LinkedProject { .. }))
    );
}

#[gpui::test]
fn a_linked_search_preserves_new_input_and_composition_and_ignores_a_late_failure_after_back(cx: &mut TestAppContext) {
    let (view, win, sent) = owner_search(cx, 760.);
    let field = view.read_with(win, |v, _| v.project_search.clone());
    win.simulate_input("ending");
    click_drawer_control(&view, win, "linked-search");
    let serial = search_request(&sent, "ending");
    win.update(|w, cx| assert!(field.focus_handle(cx).is_focused(w)));
    win.simulate_input(" next");
    win.update(|w, cx| field.update(cx, |f, cx| f.replace_and_mark_text_in_range(None, "かん", None, w, cx)));
    win.run_until_parked();
    deliver_event(
        &view,
        win,
        AgentEvent::LinkedProject {
            serial,
            outcome: Err("The connection closed.".into()),
        },
    );
    assert!(control_bounds(&view, win, "linked-error").is_some());
    win.update(|w, cx| {
        assert!(field.focus_handle(cx).is_focused(w));
        assert!(field.read(cx).is_composing());
        assert_eq!(field.read(cx).text(), "ending nextかん");
    });
    for key in ["enter", "escape"] {
        win.simulate_keystrokes(key);
        assert!(has(win, Role::Dialog, "Stories on Writer"));
        win.update(|w, cx| {
            assert!(field.focus_handle(cx).is_focused(w));
            assert!(field.read(cx).is_composing());
            assert_eq!(field.read(cx).text(), "ending nextかん");
        });
    }
    assert!(
        sent.try_iter()
            .all(|command| !matches!(command, AgentCommand::LinkedProject { .. }))
    );
    win.update(|w, cx| field.update(cx, |f, cx| f.unmark_text(w, cx)));
    click_drawer_control(&view, win, "linked-search");
    let serial = search_request(&sent, "ending nextかん");
    win.simulate_keystrokes("escape");
    assert!(has(win, Role::Dialog, "Paired machines"));
    click_drawer_control(&view, win, "linked-visit:Writer");
    let current = search_request(&sent, "");
    win.simulate_input("new search");
    deliver_event(
        &view,
        win,
        AgentEvent::LinkedProject {
            serial,
            outcome: Err("Old connection closed".into()),
        },
    );
    assert!(control_bounds(&view, win, "linked-error").is_none());
    assert!(control_bounds(&view, win, "linked-busy").is_some());
    deliver_linked(&view, win, current, results(Vec::new()));
    win.update(|w, cx| {
        assert!(field.focus_handle(cx).is_focused(w));
        assert_eq!(field.read(cx).text(), "new search");
    });
}

#[gpui::test]
fn the_machine_control_leaves_the_folder_order_alone_and_waits_for_pastes_before_sending(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (tx, sent) = CommandSender::capture_commands();
    model.update(cx, |m, _| m.agent_tx = Some(tx));
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(740.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, projects());
    win.simulate_input("Private local edit");
    win.simulate_keystrokes("ctrl-p down down down enter");
    assert!(has(win, Role::Button, "Paired machines"));
    win.simulate_keystrokes("up");
    focus_outline(&view, win, "project-terminal:one:1");
    win.simulate_keystrokes("alt-m");
    let (old, list) = request(&sent);
    assert_eq!(
        list,
        Request::Links {
            local: Some("one".into())
        }
    );
    assert!(has(win, Role::Dialog, "Paired machines"));
    win.simulate_keystrokes("escape");
    click_drawer_control(&view, win, "project-machines");
    let (serial, list) = request(&sent);
    assert_eq!(
        list,
        Request::Links {
            local: Some("one".into())
        }
    );
    let links = Answer::Links {
        links: vec![link()],
        pairs: vec![link().destination.pair],
    };
    deliver_linked(&view, win, old, links.clone());
    assert!(!has(win, Role::Button, "Open on Writer"));
    deliver_linked(&view, win, serial, links);
    click_drawer_control(&view, win, "linked-visit:Writer");
    let (serial, visit) = request(&sent);
    assert!(matches!(visit, Request::Visit { link: found, .. } if found == link()));
    let start = ProjectStart {
        instance: Some("writer".into()),
        mode: Some("read-only".into()),
        ..Default::default()
    };
    deliver_linked(
        &view,
        win,
        serial,
        Answer::Visited {
            link: link(),
            response: Box::new(ProjectReport::Threads {
                start,
                threads: vec![],
                next: None,
            }),
        },
    );
    click_drawer_control(&view, win, "linked-new");
    assert!(has(win, Role::Dialog, "New thread on Writer"));
    win.simulate_input("See");
    let field = view.read_with(win, |v, _| v.linked_input().clone());
    win.update(|w, cx| field.update(cx, |f, cx| f.replace_and_mark_text_in_range(None, "かん", None, w, cx)));
    win.simulate_keystrokes("ctrl-enter escape");
    assert!(has(win, Role::Dialog, "New thread on Writer"));
    assert!(field.read_with(win, |f, _| f.is_composing()));
    win.update(|w, cx| field.update(cx, |f, cx| f.replace_text_in_range(None, "", w, cx)));
    field.update(win, |field, cx| {
        let delay = cx.background_executor().timer(Duration::from_secs(2));
        let read = cx.background_executor().spawn(async move {
            delay.await;
            Some(" page four".into())
        });
        field.receive_comment_paste(read, cx);
    });
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-enter");
    let tree = crowbar_ui::assert_window_tree(win);
    assert!(tree.find(Role::Button, "Send to Writer").unwrap().disabled);
    assert!(tree.find(Role::Status, "Pasting text…").is_some());
    assert!(model.read_with(win, |m, _| {
        m.agent.project().linked.view.as_ref().unwrap().error.is_none()
    }));
    win.executor().advance_clock(Duration::from_secs(3));
    win.run_until_parked();
    assert_eq!(field.read_with(win, |field, _| field.text()), "See page four");
    assert!(
        !crowbar_ui::assert_window_tree(win)
            .find(Role::Button, "Send to Writer")
            .unwrap()
            .disabled
    );
    win.simulate_keystrokes("shift-f10");
    assert!(field.read_with(win, |field, _| field.has_context_menu()));
    win.simulate_keystrokes("escape");
    assert!(has(win, Role::Dialog, "New thread on Writer"));
    win.simulate_keystrokes("escape escape escape");
    click_drawer_control(&view, win, "project-close");
    model.read_with(win, |m, _| {
        assert_eq!(m.agent.current_draft(), "Private local edit");
        assert_eq!(m.agent.project().linked.drafts[0].text, "See page four");
    });
}

#[gpui::test]
fn a_linked_thread_explains_why_messages_wait_and_only_offers_stop_on_a_working_turn(cx: &mut TestAppContext) {
    let (view, win, sent) = owner_search(cx, 360.);
    let mut row = LinkedThread {
        target: OwnedThread {
            place: link().place,
            thread: "chapter".into(),
        },
        title: String::new(),
        state: ThreadState::Working,
        start: ProjectStart::default(),
        turn: Some(1),
        waiting: false,
    };
    click_drawer_control(&view, win, "linked-search");
    deliver_linked(&view, win, search_request(&sent, ""), results(vec![row.clone()]));
    for (control, turn) in [("linked-open:chapter", Some(1)), ("linked-refresh", None)] {
        row.turn = turn;
        click_drawer_control(&view, win, control);
        let (serial, _) = request(&sent);
        deliver_linked(
            &view,
            win,
            serial,
            visited(ProjectReport::Opened {
                thread: Box::new(row.clone()),
                turns: Vec::new(),
                before: None,
            }),
        );
        assert!(has(win, Role::Status, "Shared messages appear when work ends."));
        assert_eq!(has(win, Role::Button, "Stop on Writer"), turn.is_some());
    }
}
