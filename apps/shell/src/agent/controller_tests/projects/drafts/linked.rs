mod recovery;

use super::*;
use crate::agent::controller::{LinkedAction as Pick, LinkedPage, LinkedView};
use crowbar_protocol::lever::{
    FleetDestination, FleetMachine, FleetPair, LinkedProject, LinkedProjectReply as Answer,
    LinkedProjectRequest as Request, LinkedThread, LinkedTurn, MachineId, OwnedThread, ProjectOffer, ProjectPlace,
    ProjectReport, ProjectStart, ProjectVisit as Operation, ThreadState, TurnState,
};

fn link() -> LinkedProject {
    let machine = |name: &str| FleetMachine {
        name: name.into(),
        id: MachineId(name.into()),
    };
    LinkedProject {
        local: "one".into(),
        destination: FleetDestination {
            pair: FleetPair {
                local: machine("Here"),
                peer: machine("Writer"),
                pairing: "agreed".into(),
            },
            address: "127.0.0.1:1234".parse().unwrap(),
        },
        place: ProjectPlace {
            owner: MachineId("Writer".into()),
            project: "there".into(),
            folder: "/work/Stories".into(),
            identity: "agreed-folder".into(),
        },
        name: "Stories".into(),
    }
}

fn choices() -> ProjectStart {
    ProjectStart {
        instance: Some("writer".into()),
        mode: Some("ask-first".into()),
        ..Default::default()
    }
}

fn thread() -> LinkedThread {
    LinkedThread {
        target: OwnedThread {
            place: link().place,
            thread: "older".into(),
        },
        title: "On the owner".into(),
        state: ThreadState::Done,
        start: choices(),
        turn: Some(1),
        waiting: false,
    }
}

fn view(ctrl: &AgentController) -> &LinkedView {
    ctrl.project().linked.view.as_deref().unwrap()
}

fn pick(ctrl: &mut AgentController, action: Pick) -> Vec<AgentEffect> {
    ctrl.handle_intent(AgentIntent::Linked(action))
}

fn request(effects: &[AgentEffect]) -> (u64, Request) {
    let mut sent = effects.iter().filter_map(|effect| match effect {
        AgentEffect::SendLeverCommand(AgentCommand::LinkedProject { serial, request }) => {
            Some((*serial, *request.clone()))
        }
        _ => None,
    });
    let first = sent.next().unwrap_or_else(|| panic!("missing request: {effects:?}"));
    assert!(sent.next().is_none());
    assert!(!has_command(effects, |cmd| matches!(
        cmd,
        AgentCommand::Send { .. } | AgentCommand::Launch(_) | AgentCommand::Stop { .. }
    )));
    first
}

fn quiet(effects: &[AgentEffect]) {
    assert!(
        !has_command(effects, |cmd| matches!(
            cmd,
            AgentCommand::LinkedProject { .. }
                | AgentCommand::Launch(_)
                | AgentCommand::Send { .. }
                | AgentCommand::Stop { .. }
        )),
        "{effects:?}"
    );
}

fn answer(ctrl: &mut AgentController, serial: u64, reply: Answer) -> Vec<AgentEffect> {
    ctrl.handle_event(AgentEvent::LinkedProject {
        serial,
        outcome: Ok(Box::new(reply)),
    })
}

fn report(ctrl: &mut AgentController, serial: u64, report: ProjectReport) -> Vec<AgentEffect> {
    answer(
        ctrl,
        serial,
        Answer::Visited {
            link: link(),
            response: Box::new(report),
        },
    )
}

fn machines(ctrl: &mut AgentController, linked: bool) {
    act(ctrl, ThreadAction::InspectProject("one".into()));
    let (serial, list) = request(&pick(ctrl, Pick::Machines));
    assert_eq!(
        list,
        Request::Links {
            local: Some("one".into())
        }
    );
    quiet(&answer(
        ctrl,
        serial,
        Answer::Links {
            links: if linked { vec![link()] } else { Vec::new() },
            pairs: vec![link().destination.pair],
        },
    ));
}

fn visit(ctrl: &mut AgentController) {
    machines(ctrl, true);
    let (serial, query) = request(&pick(ctrl, Pick::Visit("agreed".into())));
    assert_eq!(
        query,
        Request::Visit {
            link: link(),
            operation: Box::new(Operation::Threads {
                query: String::new(),
                offset: 0
            })
        }
    );
    quiet(&report(
        ctrl,
        serial,
        ProjectReport::Threads {
            start: choices(),
            threads: vec![thread()],
            next: None,
        },
    ));
}

fn stored(ctrl: &mut AgentController, key: &str, saved: bool) -> Vec<AgentEffect> {
    ctrl.handle_event(AgentEvent::DraftStorage {
        key: Some(key.into()),
        saved,
    })
}

fn submission(ctrl: &mut AgentController) -> (DraftArchive, String) {
    quiet(&pick(ctrl, Pick::Compose));
    quiet(&pick(ctrl, Pick::Edit("Read the last page".into())));
    let effects = pick(ctrl, Pick::Send);
    quiet(&effects);
    let drafts = archive(&effects);
    let key = drafts.linked[0].submitted.as_ref().unwrap().key.clone();
    assert!(drafts.pending.is_none());
    quiet(&stored(ctrl, "another", true));
    (drafts, key)
}

#[test]
fn suggesting_a_repository_still_requires_review_and_linking_again_verifies_the_folder() {
    let mut ctrl = restored();
    machines(&mut ctrl, false);
    quiet(&pick(&mut ctrl, Pick::Address("agreed".into())));
    quiet(&pick(&mut ctrl, Pick::Input("wrong".into())));
    quiet(&pick(&mut ctrl, Pick::Inspect));
    assert!(view(&ctrl).error.is_some());
    quiet(&pick(&mut ctrl, Pick::Input(link().destination.address.to_string())));
    let (serial, inspect) = request(&pick(&mut ctrl, Pick::Inspect));
    assert_eq!(
        inspect,
        Request::Inspect {
            destination: link().destination
        }
    );
    let offer = ProjectOffer {
        place: link().place,
        name: link().name,
        start: choices(),
        repository: Some("shared".into()),
    };
    quiet(&answer(
        &mut ctrl,
        serial,
        Answer::Inspected {
            offer,
            suggestions: vec!["one".into()],
        },
    ));
    assert!(matches!(view(&ctrl).page, LinkedPage::Offer { suggested: true, .. }));
    let (serial, command) = request(&pick(&mut ctrl, Pick::Link));
    assert_eq!(
        command,
        Request::Link {
            local: "one".into(),
            destination: link().destination,
            place: link().place
        }
    );
    let mut wrong = link();
    wrong.place.identity.push('2');
    quiet(&answer(&mut ctrl, serial, Answer::Linked { link: wrong }));
    assert!(view(&ctrl).links.is_empty());
    let (serial, _) = request(&pick(&mut ctrl, Pick::Link));
    quiet(&answer(&mut ctrl, serial, Answer::Linked { link: link() }));
    assert_eq!(view(&ctrl).links, vec![link()]);
    quiet(&pick(&mut ctrl, Pick::ReviewUnlink("agreed".into())));
    let (serial, unlink) = request(&pick(&mut ctrl, Pick::Unlink));
    assert_eq!(unlink, Request::Unlink { link: link() });
    quiet(&answer(&mut ctrl, serial, Answer::Unlinked { link: link() }));
    assert!(view(&ctrl).links.is_empty());
    assert_eq!(ctrl.project().get("one").unwrap().primary, "/work/Books");
}

#[test]
fn cancelling_or_losing_storage_before_delivery_never_releases_the_message() {
    for cancel in [true, false] {
        let mut ctrl = restored();
        visit(&mut ctrl);
        let (_, key) = submission(&mut ctrl);
        let effects = if cancel {
            pick(&mut ctrl, Pick::Back)
        } else {
            stored(&mut ctrl, &key, false)
        };
        quiet(&effects);
        let saved = archive(&effects);
        assert!(saved.linked[0].submitted.is_none());
        assert_eq!(saved.linked[0].text, "Read the last page");
        quiet(&stored(&mut ctrl, &key, true));
        assert!(!view(&ctrl).busy());
    }
}

#[test]
fn a_lost_receipt_reopens_only_the_owner_after_restart_and_keeps_the_local_draft() {
    let mut ctrl = restored();
    act(&mut ctrl, ThreadAction::NewInProject("one".into()));
    ctrl.handle_intent(AgentIntent::DraftChanged("Keep this here".into()));
    visit(&mut ctrl);
    let (saved, key) = submission(&mut ctrl);
    let (serial, sent) = request(&stored(&mut ctrl, &key, true));
    assert_eq!(
        sent,
        Request::Visit {
            link: link(),
            operation: Box::new(Operation::Launch {
                key: key.clone(),
                text: "Read the last page".into(),
                expected: choices(),
                require_images: false,
            })
        }
    );
    quiet(&stored(&mut ctrl, &key, true));
    quiet(&ctrl.handle_event(AgentEvent::LinkedProject {
        serial,
        outcome: Err("Lost the connection".into()),
    }));
    let mut ctrl = AgentController::restore(saved, 90);
    quiet(&ctrl.handle_event(connected(true)));
    ctrl.handle_intent(AgentIntent::DrawerOpened);
    ctrl.handle_event(AgentEvent::Projects(
        vec![],
        vec![super::saved("one", "/work/Books")],
        None,
    ));
    visit(&mut ctrl);
    quiet(&pick(&mut ctrl, Pick::Compose));
    quiet(&pick(&mut ctrl, Pick::Edit("A different message".into())));
    quiet(&pick(&mut ctrl, Pick::Send));
    let (serial, resolve) = request(&pick(&mut ctrl, Pick::Resolve));
    assert_eq!(
        resolve,
        Request::Visit {
            link: link(),
            operation: Box::new(Operation::Resolve { key: key.clone() })
        }
    );
    let accepted = report(
        &mut ctrl,
        serial,
        ProjectReport::Accepted {
            key,
            target: thread().target,
            turn: 1,
            start: choices(),
            state: TurnState::Working,
        },
    );
    assert!(archive(&accepted).linked.is_empty());
    let (serial, open) = request(&accepted);
    assert_eq!(
        open,
        Request::Visit {
            link: link(),
            operation: Box::new(Operation::Open {
                target: thread().target,
                before: None
            })
        }
    );
    quiet(&pick(&mut ctrl, Pick::Back));
    quiet(&report(
        &mut ctrl,
        serial,
        ProjectReport::Opened {
            thread: Box::new(thread()),
            turns: vec![],
            before: None,
        },
    ));
    assert_eq!(view(&ctrl).page, LinkedPage::Machines);
    act(&mut ctrl, ThreadAction::CancelMakeProject);
    assert_eq!(ctrl.current_draft(), "Keep this here");
    assert_eq!(ctrl.state().thread(), None);
}

#[test]
fn a_negative_receipt_retries_the_original_message_and_offline_results_are_incomplete() {
    let mut ctrl = restored();
    visit(&mut ctrl);
    let (_, key) = submission(&mut ctrl);
    let (serial, first) = request(&stored(&mut ctrl, &key, true));
    quiet(&report(
        &mut ctrl,
        serial,
        ProjectReport::Unavailable {
            reason: "Connection lost".into(),
        },
    ));
    let (serial, _) = request(&pick(&mut ctrl, Pick::Resolve));
    quiet(&report(&mut ctrl, serial, ProjectReport::Unknown { key }));
    let (serial, retry) = request(&pick(&mut ctrl, Pick::Send));
    assert_eq!(first, retry);
    quiet(&pick(&mut ctrl, Pick::Back));
    quiet(&report(
        &mut ctrl,
        serial,
        ProjectReport::Unavailable { reason: "Later".into() },
    ));
    quiet(&pick(&mut ctrl, Pick::Input("last".into())));
    let (serial, search) = request(&pick(&mut ctrl, Pick::Search));
    assert_eq!(
        search,
        Request::Visit {
            link: link(),
            operation: Box::new(Operation::Threads {
                query: "last".into(),
                offset: 0
            })
        }
    );
    quiet(&report(
        &mut ctrl,
        serial,
        ProjectReport::Unavailable {
            reason: "Disconnected".into(),
        },
    ));
    assert!(view(&ctrl).error.as_ref().unwrap().contains("incomplete"));
    assert_eq!(ctrl.project().linked.drafts.len(), 1);
}

#[test]
fn a_retired_receipt_can_only_be_edited_as_a_new_message() {
    let mut ctrl = restored();
    visit(&mut ctrl);
    let (_, key) = submission(&mut ctrl);
    let (serial, _) = request(&stored(&mut ctrl, &key, true));
    quiet(&report(&mut ctrl, serial, ProjectReport::Retired { key: key.clone() }));
    let peer = view(&ctrl).composer().unwrap();
    assert!(peer.can_revise() && !peer.can_retry());
    quiet(&pick(&mut ctrl, Pick::Send));
    let draft = &ctrl.project().linked.drafts[0];
    assert_eq!(draft.submitted.as_ref().unwrap().key, key);
    assert_eq!(draft.text, "Read the last page");
    let (serial, _) = request(&pick(&mut ctrl, Pick::Revise));
    quiet(&report(
        &mut ctrl,
        serial,
        ProjectReport::Threads {
            start: choices(),
            threads: vec![],
            next: None,
        },
    ));
    quiet(&pick(&mut ctrl, Pick::Edit("Read a new chapter".into())));
    let effects = pick(&mut ctrl, Pick::Send);
    quiet(&effects);
    let saved = archive(&effects);
    let sent = saved.linked[0].submitted.as_ref().unwrap();
    assert_ne!(sent.key, key);
    let (_, request) = request(&stored(&mut ctrl, &sent.key, true));
    assert_eq!(
        request,
        Request::Visit {
            link: link(),
            operation: Box::new(Operation::Launch {
                key: sent.key.clone(),
                text: "Read a new chapter".into(),
                expected: choices(),
                require_images: false,
            }),
        }
    );
}

#[test]
fn an_offline_reply_draft_is_editable_but_never_becomes_a_new_launch() {
    let mut ctrl = restored();
    visit(&mut ctrl);
    let (serial, _) = request(&pick(&mut ctrl, Pick::Open("older".into())));
    quiet(&report(
        &mut ctrl,
        serial,
        ProjectReport::Opened {
            thread: Box::new(thread()),
            turns: vec![],
            before: None,
        },
    ));
    quiet(&pick(&mut ctrl, Pick::Compose));
    quiet(&pick(&mut ctrl, Pick::Edit("Continue this thread".into())));
    quiet(&pick(&mut ctrl, Pick::Back));
    quiet(&pick(&mut ctrl, Pick::Back));
    let (serial, _) = request(&pick(&mut ctrl, Pick::Open("older".into())));
    quiet(&report(
        &mut ctrl,
        serial,
        ProjectReport::Unavailable {
            reason: "Offline".into(),
        },
    ));
    let peer = view(&ctrl).composer().unwrap();
    assert_eq!(peer.target(), Some(&thread().target));
    assert!(peer.start().is_none());
    assert_eq!(
        peer.draft(&ctrl.project().linked.drafts).unwrap().text,
        "Continue this thread"
    );
    quiet(&pick(&mut ctrl, Pick::Edit("Continue this thread tomorrow".into())));
    quiet(&pick(&mut ctrl, Pick::Send));
    let saved = &ctrl.project().linked.drafts[0];
    assert!(saved.submitted.is_none());
    assert_eq!(saved.text, "Continue this thread tomorrow");
    assert_eq!(saved.thread.as_deref(), Some("older"));
    quiet(&pick(&mut ctrl, Pick::Back));
    quiet(&pick(&mut ctrl, Pick::Compose));
    let peer = view(&ctrl).composer().unwrap();
    assert!(peer.target().is_none());
    assert!(peer.draft(&ctrl.project().linked.drafts).is_none());
}

#[test]
fn a_matching_local_thread_id_never_receives_the_remote_reply_stop_or_transcript() {
    let mut ctrl = restored();
    let mut local = listed_thread("older", "Read on", "/work/Books");
    local.project = Some("one".into());
    ctrl.handle_event(AgentEvent::Threads {
        threads: vec![local],
        finished: false,
    });
    act(&mut ctrl, ThreadAction::Open("older".into()));
    ctrl.handle_event(
        crate::agent::wire::parse_agent_event(&serde_json::json!({
            "reply":"resumed","thread":"older","turns":[]
        }))
        .unwrap(),
    );
    ctrl.handle_intent(AgentIntent::DraftChanged("Private local edit".into()));
    visit(&mut ctrl);
    let (serial, _) = request(&pick(&mut ctrl, Pick::Open("older".into())));
    let turns = vec![LinkedTurn {
        turn: 1,
        state: TurnState::Done,
        message: "Only there".into(),
        answer: "Remote record".into(),
        partial: false,
    }];
    quiet(&report(
        &mut ctrl,
        serial,
        ProjectReport::Opened {
            thread: Box::new(thread()),
            turns,
            before: None,
        },
    ));
    let (saved, key) = submission(&mut ctrl);
    assert!(!serde_json::to_string(&saved).unwrap().contains("Remote record"));
    assert_eq!(saved.followups.get("older").unwrap(), "Private local edit");
    let (serial, reply) = request(&stored(&mut ctrl, &key, true));
    assert_eq!(
        reply,
        Request::Visit {
            link: link(),
            operation: Box::new(Operation::Reply {
                key: key.clone(),
                target: thread().target,
                text: "Read the last page".into(),
                expected: choices(),
            })
        }
    );
    let (serial, _) = request(&report(
        &mut ctrl,
        serial,
        ProjectReport::Accepted {
            key,
            target: thread().target,
            turn: 2,
            start: choices(),
            state: TurnState::Working,
        },
    ));
    let working = LinkedThread {
        state: ThreadState::Working,
        turn: Some(2),
        ..thread()
    };
    quiet(&report(
        &mut ctrl,
        serial,
        ProjectReport::Opened {
            thread: Box::new(working),
            turns: vec![],
            before: None,
        },
    ));
    let (_, stop) = request(&pick(&mut ctrl, Pick::Stop));
    assert_eq!(
        stop,
        Request::Visit {
            link: link(),
            operation: Box::new(Operation::Stop {
                target: thread().target,
                turn: 2
            })
        }
    );
    act(&mut ctrl, ThreadAction::CancelMakeProject);
    assert_eq!(ctrl.current_draft(), "Private local edit");
    assert_eq!(ctrl.state().thread(), Some("older"));
    assert!(ctrl.state().turns().is_empty());
}
