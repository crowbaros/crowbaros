use super::*;
use crowbar_protocol::lever::{
    FleetDestination, FleetMachine, FleetPair, LinkedProject, LinkedProjectReply as Answer,
    LinkedProjectRequest as Request, MachineId, ProjectPlace, ProjectReport, ProjectStart,
};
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
