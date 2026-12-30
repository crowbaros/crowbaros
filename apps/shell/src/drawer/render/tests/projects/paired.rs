use super::super::focus_button;
use super::*;
use crate::agent::types::{PairedAnswer as Answer, PairedJob as Job};
use crowbar_protocol::lever::{
    FleetMachine, FleetPair, MachineId, PairedOwner, PairedThread, PairedThreadRead, PairedThreadsReply as Reply,
    PairedThreadsRequest as Request, ReviewThreadMove, ThreadListing, ThreadState, ThreadTransfer,
};
use std::sync::mpsc::Receiver;

fn owner() -> PairedOwner {
    let machine = |letter: &str| FleetMachine {
        name: "Desk".into(),
        id: MachineId(letter.repeat(43)),
    };
    PairedOwner {
        pair: FleetPair {
            local: machine("A"),
            peer: machine("B"),
            pairing: "pair".into(),
        },
        address: Some("127.0.0.1:1234".parse().unwrap()),
    }
}

fn take(commands: &Receiver<AgentCommand>) -> (u64, Job) {
    commands
        .try_iter()
        .find_map(|c| match c {
            AgentCommand::PairedThreads { serial, job } => Some((serial, *job)),
            _ => None,
        })
        .expect("paired request")
}

fn answer(view: &Entity<AgentSurface>, win: &mut VisualTestContext, serial: u64, answer: Answer) {
    deliver_event(
        view,
        win,
        AgentEvent::PairedThreads {
            serial,
            outcome: Ok(Box::new(answer)),
        },
    );
}

fn fill(view: &Entity<AgentSurface>, win: &mut VisualTestContext, commands: &Receiver<AgentCommand>, online: bool) {
    let (serial, job) = take(commands);
    assert!(matches!(job, Job::Call(Request::Owners {})));
    let reply = Reply::Owners {
        local: Some(owner().pair.local),
        peers: vec![owner()],
    };
    answer(view, win, serial, Answer::Reply(reply));
    for expected in [None, Some(owner())] {
        let (serial, Job::List(peer)) = take(commands) else {
            panic!("missing inventory")
        };
        assert_eq!(peer, expected);
        let local = peer.is_none();
        let row = PairedThread {
            thread: "t-same".into(),
            title: if local { "Check the draft" } else { "Remote edit" }.into(),
            project: None,
            state: ThreadState::Done,
            updated: 1,
            waiting: false,
            archived: false,
        };
        answer(
            view,
            win,
            serial,
            Answer::List(ThreadListing {
                owner: peer,
                threads: vec![row],
                departures: vec![],
                online: local || online,
            }),
        );
    }
}

fn choose(win: &mut VisualTestContext, label: &str) {
    focus_button(win, label);
    win.simulate_keystrokes("enter");
    win.run_until_parked();
}

#[gpui::test]
fn a_blank_thread_reaches_the_owner_list_and_review_by_keyboard_at_large_text(cx: &mut TestAppContext) {
    bind(cx);
    for (width, theme) in [(320., nullkeel_light()), (360., nullkeel_dark())] {
        let model = new_thread_before_inventory(cx);
        let (tx, sent) = CommandSender::capture_commands();
        model.update(cx, |m, _| {
            let mut catalog = crate::theme_catalog::showing(&theme);
            catalog.active.text_size = super::super::text_size(20);
            m.themes = Some(catalog);
            m.agent_tx = Some(tx);
        });
        let (view, win) =
            cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., width, false, cx));
        win.simulate_resize(size(px(width), px(560.)));
        win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
        win.simulate_input("Local draft stays");
        win.simulate_keystrokes("alt-t");
        assert!(has(win, Role::Dialog, "Paired threads"));
        fill(&view, win, &sent, false);
        let search = view.read_with(win, |v, _| v.project_search.clone());
        win.update(|w, cx| assert!(search.focus_handle(cx).is_focused(w)));
        assert!(!has(win, Role::Button, "Read"));
        assert!(has(
            win,
            Role::Group,
            "Check the draft · This machine · No project · t-same · Done"
        ));
        let machine = owner().pair.peer.id.0;
        let remote = format!("Remote edit · Desk · {machine} · Offline · last known · No project · t-same · Done");
        assert!(has(win, Role::Group, &remote));
        win.simulate_input("Remote edit");
        assert!(!has(win, Role::Button, "Open here"));
        win.simulate_keystrokes("ctrl-a backspace");
        choose(win, "Refresh");
        fill(&view, win, &sent, true);
        assert!(has(
            win,
            Role::Group,
            &remote.replace("Offline · last known", "Read only")
        ));
        choose(win, "Read");
        let (
            key,
            Job::Call(Request::Open {
                destination,
                thread,
                before: None,
            }),
        ) = take(&sent)
        else {
            panic!("expected a remote read")
        };
        assert_eq!(destination, owner().destination().unwrap());
        assert_eq!(thread, "t-same");
        let record = PairedThreadRead {
            row: PairedThread {
                thread,
                title: "Remote edit".into(),
                project: None,
                state: ThreadState::Done,
                updated: 1,
                waiting: false,
                archived: false,
            },
            turns: Vec::new(),
            before: None,
            withheld: true,
        };
        answer(
            &view,
            win,
            key,
            Answer::Reply(Reply::Opened {
                destination: destination.clone(),
                record: Box::new(record),
            }),
        );
        assert!(has(win, Role::Dialog, "Read on the owner"));
        assert!(!has(win, Role::Button, "Move…"));
        win.simulate_keystrokes("escape");
        choose(win, "Move…");
        assert!(has(win, Role::Dialog, "Choose a destination"));
        choose(win, "Review move");
        let (key, job) = take(&sent);
        assert_eq!(
            job,
            Job::Call(Request::Review {
                destination: destination.clone(),
                thread: "t-same".into()
            })
        );
        let pair = &destination.pair;
        let review = Box::new(ReviewThreadMove {
            destination: destination.clone(),
            transfer: ThreadTransfer {
                source: pair.local.id.clone(),
                destination: pair.peer.id.clone(),
                pairing: pair.pairing.clone(),
                thread: "t-same".into(),
                instance: "writer".into(),
                revision: "0".repeat(64),
            },
            source_revision: "1".repeat(64),
            title: "Check the draft".into(),
            project: None,
            turns: 4,
            withheld: 1,
        });
        answer(
            &view,
            win,
            key,
            Answer::Reply(Reply::Review {
                review: review.clone(),
                retry: false,
            }),
        );
        assert!(has(win, Role::Dialog, "Move this thread?"));
        assert!(has(
            win,
            Role::Label,
            "After the move, you can’t use Undo on this thread’s past file changes."
        ));
        win.simulate_keystrokes("enter");
        assert!(
            !sent
                .try_iter()
                .any(|cmd| matches!(cmd, AgentCommand::PairedThreads { .. }))
        );
        focus_button(win, "Move thread");
        let bounds = control_bounds(&view, win, "paired-confirm").expect("visible confirmation");
        assert!(
            bounds.left() >= px(0.)
                && bounds.right() <= px(width)
                && bounds.top() >= px(0.)
                && bounds.bottom() <= px(560.),
            "{bounds:?}"
        );
        win.simulate_keystrokes("enter");
        let (key, job) = take(&sent);
        assert_eq!(job, Job::Call(Request::Move { review: review.clone() }));
        answer(
            &view,
            win,
            key,
            Answer::Reply(Reply::Moved {
                transfer: review.transfer,
                thread: "t-arrived".into(),
            }),
        );
        assert!(has(win, Role::Dialog, "Thread moved"));
        win.simulate_keystrokes("escape");
        fill(&view, win, &sent, true);
        win.simulate_keystrokes("escape");
        win.update(|w, cx| {
            assert!(view.read(cx).input.focus_handle(cx).is_focused(w));
            assert_eq!(model.read(cx).agent.current_draft(), "Local draft stays");
        });
    }
}

#[gpui::test]
fn reverse_tab_from_the_filter_reaches_paired_threads_without_displacing_activity(cx: &mut TestAppContext) {
    bind(cx);
    let model = new_thread_before_inventory(cx);
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(700.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    deliver(&view, win, waiting_threads(true, false));
    win.simulate_keystrokes("ctrl-l");
    click_drawer_control(&view, win, "filter");
    for (keystrokes, expected) in [
        ("tab", "Open 1 waiting request"),
        ("shift-tab shift-tab", "Find work or a command (Ctrl+K)"),
        ("shift-tab", "Paired threads (Alt+T)"),
    ] {
        win.simulate_keystrokes(keystrokes);
        let tree = crowbar_ui::capture_window_tree(win).unwrap();
        let (_, node) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
        assert_eq!(node.label(), Some(expected));
        assert!(!node.is_disabled());
    }
    win.simulate_keystrokes("enter");
    assert!(has(win, Role::Dialog, "Paired threads"));
}

#[gpui::test]
fn an_unconfirmed_move_without_its_pairing_offers_only_a_read_or_a_reviewed_delete(cx: &mut TestAppContext) {
    bind(cx);
    for confirm in [false, true] {
        review_archive_delete(cx, confirm);
    }
}

fn review_archive_delete(cx: &mut TestAppContext, confirm: bool) {
    let model = new_thread_before_inventory(cx);
    let (tx, commands) = CommandSender::capture_commands();
    model.update(cx, |m, _| m.agent_tx = Some(tx));
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 360., false, cx));
    win.simulate_resize(size(px(360.), px(720.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    if !confirm {
        deliver(
            &view,
            win,
            json!({"event":"threads","threads":[
                {"thread":"t-notes","title":"Notes","turns":1,"state":"done","archived":true,"moved_away":true}
            ]}),
        );
    }
    win.simulate_keystrokes("alt-t");
    let (serial, _) = take(&commands);
    let destination = owner().destination().unwrap();
    let pair = &destination.pair;
    answer(
        &view,
        win,
        serial,
        Answer::Reply(Reply::Owners {
            local: Some(pair.local.clone()),
            peers: Vec::new(),
        }),
    );
    let (serial, Job::List(None)) = take(&commands) else {
        panic!("missing local list")
    };
    let row = PairedThread {
        thread: "t-notes".into(),
        title: "Notes".into(),
        project: None,
        state: ThreadState::Done,
        updated: 1,
        waiting: false,
        archived: true,
    };
    let transfer = ThreadTransfer {
        source: pair.local.id.clone(),
        destination: pair.peer.id.clone(),
        pairing: pair.pairing.clone(),
        thread: row.thread.clone(),
        instance: "writer".into(),
        revision: "0".repeat(64),
    };
    let review = ReviewThreadMove {
        destination,
        transfer,
        source_revision: "1".repeat(64),
        title: row.title.clone(),
        project: None,
        turns: 1,
        withheld: 0,
    };
    let departure = crowbar_protocol::lever::ThreadDeparture {
        review,
        received: None,
        abandoned: true,
    };
    answer(
        &view,
        win,
        serial,
        Answer::List(ThreadListing {
            owner: None,
            online: true,
            threads: vec![row],
            departures: vec![departure],
        }),
    );
    assert!(has(win, Role::Button, "Read archive"));
    for hidden in ["Check move", "Move…", "Restore thread"] {
        assert!(!has(win, Role::Button, hidden));
    }
    choose(win, "Delete archive…");
    assert!(has(win, Role::Button, "Delete thread"));
    let deletion = |cmd: &AgentCommand| {
        matches!(
            cmd,
            AgentCommand::Lifecycle { .. } | AgentCommand::DeleteMovedArchive(_)
        )
    };
    assert!(!commands.try_iter().any(|cmd| deletion(&cmd)));
    choose(win, if confirm { "Delete thread" } else { "Cancel" });
    let mut sent = commands.try_iter().filter(deletion);
    if confirm {
        assert!(matches!(sent.next(), Some(AgentCommand::DeleteMovedArchive(id)) if id == "t-notes"));
    }
    assert!(sent.next().is_none());
}
