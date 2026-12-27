use super::*;
use crate::agent::{
    AgentController,
    controller::{DraftArchive, LinkedDraft, LinkedSubmission},
};

#[gpui::test]
fn a_hidden_title_has_the_same_fallback_on_the_list_record_and_reply(cx: &mut TestAppContext) {
    let (view, win, sent) = owner_search(cx, 360.);
    let row = LinkedThread {
        target: OwnedThread {
            place: link().place,
            thread: "chapter".into(),
        },
        title: String::new(),
        state: ThreadState::Done,
        start: ProjectStart::default(),
        turn: Some(2),
        waiting: false,
    };
    click_drawer_control(&view, win, "linked-search");
    deliver_linked(&view, win, search_request(&sent, ""), results(vec![row.clone()]));
    assert!(has(win, Role::Button, "Untitled thread · Writer"));
    click_drawer_control(&view, win, "linked-open:chapter");
    let (serial, _) = request(&sent);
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
    assert!(has(win, Role::Dialog, "Untitled thread · Writer"));
    click_drawer_control(&view, win, "linked-reply");
    assert!(has(win, Role::Heading, "Reply to Untitled thread · chapter"));
    assert!(has(win, Role::Dialog, "Reply on Writer"));
    assert!(
        sent.try_iter()
            .all(|command| !matches!(command, AgentCommand::LinkedProject { .. }))
    );
}

fn draft() -> LinkedDraft {
    LinkedDraft {
        local: link().local,
        pairing: link().destination.pair.pairing,
        place: link().place,
        thread: None,
        text: "Draft for the old folder".into(),
        require_images: false,
        submitted: None,
    }
}

fn recover(
    cx: &mut TestAppContext,
    drafts: Vec<LinkedDraft>,
    links: Vec<LinkedProject>,
    pairs: Vec<FleetPair>,
) -> (Entity<AgentSurface>, &mut VisualTestContext, Receiver<AgentCommand>) {
    bind(cx);
    let model = drawer_test_model(cx);
    let (tx, sent) = CommandSender::capture_commands();
    let archive = DraftArchive {
        linked: drafts,
        ..Default::default()
    };
    assert!(archive.valid());
    model.update(cx, |m, _| {
        m.agent = AgentController::restore(archive, 1);
        m.agent.handle_event(connected_before_first_model());
        m.agent.handle_event(parse_agent_event(&projects()).unwrap());
        m.agent.handle_intent(AgentIntent::DrawerOpened);
        m.agent
            .handle_intent(AgentIntent::Action(ThreadAction::NewInProject("one".into())));
        m.agent
            .handle_intent(AgentIntent::DraftChanged("Private local edit".into()));
        m.agent
            .handle_intent(AgentIntent::Action(ThreadAction::InspectProject("one".into())));
        m.agent_tx = Some(tx);
    });
    let (view, win) = cx.add_window_view(|_, cx| AgentSurface::new(model, "Virtual-1".into(), 0., 640., false, cx));
    win.simulate_resize(size(px(640.), px(960.)));
    win.update(|w, cx| w.focus(&view.read(cx).focus.clone(), cx));
    win.run_until_parked();
    click_drawer_control(&view, win, "project-machines");
    let (serial, list) = request(&sent);
    assert_eq!(
        list,
        Request::Links {
            local: Some("one".into())
        }
    );
    deliver_linked(&view, win, serial, Answer::Links { links, pairs });
    assert!(has(win, Role::Dialog, "Paired machines"));
    (view, win, sent)
}

fn no_work(sent: &Receiver<AgentCommand>) {
    assert!(sent.try_iter().all(|command| !matches!(
        command,
        AgentCommand::LinkedProject { .. }
            | AgentCommand::Launch(_)
            | AgentCommand::Send { .. }
            | AgentCommand::Stop { .. }
    )));
}

fn replacement(cx: &mut TestAppContext, replacement: LinkedProject) {
    let other = LinkedDraft {
        local: "two".into(),
        text: "Private to another project".into(),
        ..draft()
    };
    let drafts = vec![draft(), other];
    let (view, win, sent) = recover(
        cx,
        drafts.clone(),
        vec![replacement.clone()],
        vec![replacement.destination.pair.clone()],
    );
    assert!(control_bounds(&view, win, "linked-recover:1").is_none());
    assert!(win.read_from_clipboard().is_none());
    click_drawer_control(&view, win, "linked-recover:0");
    assert!(has(win, Role::Dialog, "Saved draft"));
    assert!(!has(win, Role::Button, "Send to Writer"));
    assert!(win.read_from_clipboard().is_none());
    click_drawer_control(&view, win, "linked-copy-draft");
    assert_eq!(win.read_from_clipboard().unwrap().text(), Some(draft().text));
    win.simulate_keystrokes("escape");
    no_work(&sent);
    click_drawer_control(&view, win, "linked-visit:Writer");
    let (serial, query) = request(&sent);
    assert_eq!(
        query,
        Request::Visit {
            link: replacement.clone(),
            operation: Box::new(ProjectVisit::Threads {
                query: String::new(),
                offset: 0
            }),
        }
    );
    deliver_linked(
        &view,
        win,
        serial,
        Answer::Visited {
            link: replacement,
            response: Box::new(ProjectReport::Threads {
                start: ProjectStart::default(),
                threads: vec![],
                next: None,
            }),
        },
    );
    assert!(has(win, Role::Button, "New thread on Writer"));
    click_drawer_control(&view, win, "linked-new");
    view.read_with(win, |v, cx| {
        assert!(v.linked_input().read(cx).text().is_empty());
        let agent = &v.model.read(cx).agent;
        assert_eq!(agent.current_draft(), "Private local edit");
        assert_eq!(agent.project().linked.drafts, drafts);
    });
    no_work(&sent);
}

#[gpui::test]
fn a_new_pairing_cannot_receive_the_previous_pairings_draft(cx: &mut TestAppContext) {
    let mut next = link();
    next.destination.pair.pairing = "paired-again".into();
    replacement(cx, next);
}

#[gpui::test]
fn a_replacement_folder_at_the_same_path_cannot_receive_the_previous_draft(cx: &mut TestAppContext) {
    let mut next = link();
    next.place.identity = "new-folder".into();
    replacement(cx, next);
}

#[gpui::test]
fn a_revoked_pairing_keeps_an_unconfirmed_reply_local_and_discard_needs_confirmation(cx: &mut TestAppContext) {
    let reply = LinkedDraft {
        thread: Some("chapter".into()),
        submitted: Some(LinkedSubmission {
            key: "a".repeat(32),
            expected: ProjectStart::default(),
        }),
        ..draft()
    };
    let (view, win, sent) = recover(cx, vec![reply.clone()], vec![link()], vec![]);
    assert!(!has(win, Role::Button, "Open on Writer"));
    click_drawer_control(&view, win, "linked-recover:0");
    assert!(has(win, Role::Dialog, "Saved draft"));
    assert!(control_bounds(&view, win, "linked-resolve").is_none());
    assert!(control_bounds(&view, win, "linked-send").is_none());
    click_drawer_control(&view, win, "linked-discard-draft");
    win.simulate_keystrokes("escape");
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.project().linked.drafts, [reply]);
    });
    click_drawer_control(&view, win, "linked-discard-draft");
    click_drawer_control(&view, win, "linked-confirm-discard");
    assert!(has(win, Role::Dialog, "Paired machines"));
    assert!(control_bounds(&view, win, "linked-recover:0").is_none());
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert!(agent.project().linked.drafts.is_empty());
        assert_eq!(agent.current_draft(), "Private local edit");
    });
    no_work(&sent);
}

#[gpui::test]
fn a_retired_reply_on_a_current_link_can_be_recovered_without_unlinking_or_retargeting_it(cx: &mut TestAppContext) {
    let key = "d".repeat(32);
    let reply = LinkedDraft {
        thread: Some("chapter".into()),
        text: "Copy this reply".into(),
        submitted: Some(LinkedSubmission {
            key: key.clone(),
            expected: ProjectStart::default(),
        }),
        ..draft()
    };
    let (view, win, sent) = recover(
        cx,
        vec![draft(), reply.clone()],
        vec![link()],
        vec![link().destination.pair],
    );
    click_drawer_control(&view, win, "linked-visit:Writer");
    deliver_linked(&view, win, search_request(&sent, ""), results(Vec::new()));
    click_drawer_control(&view, win, "linked-draft:chapter");
    let gone = visited(ProjectReport::Unavailable {
        reason: "This thread is no longer available.".into(),
    });
    let (serial, read) = request(&sent);
    deliver_linked(&view, win, serial, gone.clone());
    assert!(control_bounds(&view, win, "linked-discard-draft").is_none());
    click_drawer_control(&view, win, "linked-resolve");
    let (serial, resolve) = request(&sent);
    assert_eq!(
        resolve,
        Request::Visit {
            link: link(),
            operation: Box::new(ProjectVisit::Resolve { key: key.clone() }),
        }
    );
    deliver_linked(&view, win, serial, visited(ProjectReport::Retired { key }));
    click_drawer_control(&view, win, "linked-revise");
    let (serial, retry) = request(&sent);
    assert_eq!(retry, read);
    deliver_linked(&view, win, serial, gone);
    assert!(control_bounds(&view, win, "linked-retry").is_none());
    assert!(control_bounds(&view, win, "linked-send").is_none());
    click_drawer_control(&view, win, "linked-copy-draft");
    assert_eq!(win.read_from_clipboard().unwrap().text(), Some(reply.text.clone()));
    click_drawer_control(&view, win, "linked-discard-draft");
    win.simulate_keystrokes("escape");
    view.read_with(win, |v, cx| {
        assert_eq!(v.model.read(cx).agent.project().linked.drafts, [draft(), reply]);
    });
    click_drawer_control(&view, win, "linked-discard-draft");
    click_drawer_control(&view, win, "linked-confirm-discard");
    assert!(has(win, Role::Dialog, "Stories on Writer"));
    assert!(control_bounds(&view, win, "linked-draft:chapter").is_none());
    assert!(has(win, Role::Button, "Continue draft on Writer"));
    view.read_with(win, |v, cx| {
        let agent = &v.model.read(cx).agent;
        assert_eq!(agent.project().linked.drafts, [draft()]);
        assert_eq!(agent.current_draft(), "Private local edit");
    });
    no_work(&sent);
}
