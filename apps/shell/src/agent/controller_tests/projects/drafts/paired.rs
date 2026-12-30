use super::*;
use crate::agent::controller::{PairedAction as Pick, PairedPage, PairedView};
use crate::agent::types::{PairedAnswer as Answer, PairedJob as Job};
use crowbar_protocol::lever::{
    FleetMachine, FleetPair, MachineId, PairedOwner, PairedThread, PairedThreadRead, PairedThreadsReply as Reply,
    PairedThreadsRequest as Request, ReviewThreadMove, ThreadListing, ThreadState, ThreadTransfer,
};

fn peer(name: &str) -> PairedOwner {
    let machine = |id: &str| FleetMachine {
        id: MachineId(id.into()),
        name: "Desk".into(),
    };
    PairedOwner {
        pair: FleetPair {
            local: machine("Here"),
            peer: machine(name),
            pairing: name.into(),
        },
        address: Some("127.0.0.1:1234".parse().unwrap()),
    }
}

fn list(owner: Option<PairedOwner>, online: bool) -> ThreadListing {
    let title = owner.as_ref().map_or("Here", |p| p.pair.peer.id.0.as_str()).to_owned();
    ThreadListing {
        owner,
        online,
        threads: vec![PairedThread {
            thread: "t-same".into(),
            title,
            project: None,
            state: ThreadState::Done,
            updated: 1,
            waiting: false,
            archived: false,
        }],
        departures: Vec::new(),
    }
}

fn pick(ctrl: &mut AgentController, action: Pick) -> Vec<AgentEffect> {
    ctrl.handle_intent(AgentIntent::Paired(action))
}

fn jobs(effects: &[AgentEffect]) -> Vec<(u64, Job)> {
    assert!(!has_command(effects, |cmd| matches!(
        cmd,
        AgentCommand::Launch(_) | AgentCommand::Send { .. } | AgentCommand::Stop { .. } | AgentCommand::SetMode { .. }
    )));
    effects
        .iter()
        .filter_map(|effect| match effect {
            AgentEffect::SendLeverCommand(AgentCommand::PairedThreads { serial, job }) => Some((*serial, *job.clone())),
            _ => None,
        })
        .collect()
}

fn single(effects: &[AgentEffect]) -> (u64, Job) {
    let mut jobs = jobs(effects);
    assert_eq!(jobs.len(), 1, "{effects:?}");
    jobs.pop().unwrap()
}

fn hear(ctrl: &mut AgentController, serial: u64, answer: Answer) -> Vec<AgentEffect> {
    ctrl.handle_event(AgentEvent::PairedThreads {
        serial,
        outcome: Ok(Box::new(answer)),
    })
}

fn view(ctrl: &AgentController) -> &PairedView {
    ctrl.project().paired().unwrap()
}

fn open(ctrl: &mut AgentController) {
    let (key, job) = single(&act(ctrl, ThreadAction::PairedThreads));
    assert!(matches!(job, Job::Call(Request::Owners {})));
    let owners = Reply::Owners {
        local: Some(peer("First").pair.local),
        peers: vec![peer("First"), peer("Second")],
    };
    let loading = jobs(&hear(ctrl, key, Answer::Reply(owners)));
    assert_eq!(loading.len(), 3);
    for (serial, job) in loading.into_iter().rev() {
        let Job::List(owner) = job else { panic!() };
        let online = owner != Some(peer("Second"));
        assert!(jobs(&hear(ctrl, serial, Answer::List(list(owner, online)))).is_empty());
    }
}

#[test]
fn equal_ids_on_three_owners_never_fall_back_to_a_local_thread_or_a_previous_visit() {
    let mut ctrl = restored();
    ctrl.handle_intent(AgentIntent::DraftChanged("This draft stays here".into()));
    open(&mut ctrl);
    let names: Vec<_> = view(&ctrl)
        .owners
        .iter()
        .map(|row| row.list.as_ref().unwrap().threads[0].title.as_str())
        .collect();
    assert_eq!(names, ["Here", "First", "Second"]);
    assert_eq!(view(&ctrl).owner_label(&peer("First").pair.peer), "Desk · First");
    assert_eq!(view(&ctrl).owner_label(&peer("Second").pair.peer), "Desk · Second");
    let read = |pairing: &str| Pick::Read {
        pairing: pairing.into(),
        thread: "t-same".into(),
    };
    assert!(jobs(&pick(&mut ctrl, read("Second"))).is_empty());
    let (serial, job) = single(&pick(&mut ctrl, read("First")));
    assert_eq!(
        job,
        Job::Call(Request::Open {
            destination: peer("First").destination().unwrap(),
            thread: "t-same".into(),
            before: None
        })
    );
    let reply = |id: &str| {
        Answer::Reply(Reply::Opened {
            destination: peer(id).destination().unwrap(),
            record: Box::new(PairedThreadRead {
                row: list(Some(peer(id)), true).threads.remove(0),
                turns: Vec::new(),
                before: None,
                withheld: true,
            }),
        })
    };
    hear(&mut ctrl, serial, reply("Second"));
    assert!(view(&ctrl).error.is_some());
    assert_eq!(view(&ctrl).page, PairedPage::Index);
    let (late, _) = single(&pick(&mut ctrl, read("First")));
    act(&mut ctrl, ThreadAction::CancelMakeProject);
    open(&mut ctrl);
    assert!(hear(&mut ctrl, late, reply("First")).is_empty());
    assert_eq!(view(&ctrl).page, PairedPage::Index);
    let (now, _) = single(&pick(&mut ctrl, read("First")));
    hear(&mut ctrl, now, reply("First"));
    assert!(matches!(&view(&ctrl).page,PairedPage::Remote{record,..}if record.row.title=="First"));
    pick(&mut ctrl, Pick::Back);
    pick(&mut ctrl, Pick::Back);
    assert!(ctrl.project().paired().is_none());
    assert_eq!(ctrl.current_draft(), "This draft stays here");
    assert!(ctrl.state().thread().is_none());
}

#[test]
fn only_the_matching_review_can_retire_a_local_thread_and_only_once() {
    let mut ctrl = reading_local();
    open(&mut ctrl);
    let peer = peer("First");
    let id = "t-same";
    assert!(jobs(&pick(&mut ctrl, Pick::Choose(id.into()))).is_empty());
    assert!(jobs(&pick(&mut ctrl, Pick::Review("Second".into()))).is_empty());
    let (key, job) = single(&pick(&mut ctrl, Pick::Review("First".into())));
    assert_eq!(
        job,
        Job::Call(Request::Review {
            destination: peer.destination().unwrap(),
            thread: id.into()
        })
    );
    let review = Box::new(ReviewThreadMove {
        destination: peer.destination().unwrap(),
        transfer: ThreadTransfer {
            source: peer.pair.local.id,
            destination: peer.pair.peer.id,
            pairing: peer.pair.pairing,
            thread: id.into(),
            instance: "writer".into(),
            revision: "a".repeat(64),
        },
        source_revision: "c".repeat(64),
        title: "Here".into(),
        project: None,
        turns: 1,
        withheld: 1,
    });
    let offered = Answer::Reply(Reply::Review {
        review: review.clone(),
        retry: false,
    });
    assert!(jobs(&hear(&mut ctrl, key, offered.clone())).is_empty());
    assert!(jobs(&pick(&mut ctrl, Pick::Back)).is_empty());
    assert!(jobs(&pick(&mut ctrl, Pick::Confirm(key))).is_empty());
    pick(&mut ctrl, Pick::Choose(id.into()));
    let (next, _) = single(&pick(&mut ctrl, Pick::Review("First".into())));
    hear(&mut ctrl, next, offered);
    assert!(jobs(&pick(&mut ctrl, Pick::Confirm(key))).is_empty());
    let (receipt, send) = single(&pick(&mut ctrl, Pick::Confirm(next)));
    assert_eq!(send, Job::Call(Request::Move { review: review.clone() }));
    assert!(jobs(&pick(&mut ctrl, Pick::Confirm(next))).is_empty());
    ctrl.handle_event(AgentEvent::Lifecycle {
        thread: id.into(),
        deleted: false,
        warning: None,
        announced: true,
    });
    assert!(view(&ctrl).moving());
    let check = ctrl.handle_event(AgentEvent::PairedThreads {
        serial: receipt,
        outcome: Err("Move not confirmed".into()),
    });
    assert_eq!(single(&check).1, Job::Call(Request::Owners {}));
    assert_eq!(view(&ctrl).page, PairedPage::Index);
    assert!(view(&ctrl).error.as_deref().unwrap().contains("not confirmed"));
    assert!(jobs(&pick(&mut ctrl, Pick::Confirm(next))).is_empty());
}

fn reading_local() -> AgentController {
    let mut ctrl = restored();
    ctrl.handle_event(AgentEvent::Threads {
        threads: vec![listed_thread("t-same", "Local", "/work/Books")],
        finished: false,
    });
    act(&mut ctrl, ThreadAction::Open("t-same".into()));
    ctrl.handle_event(
        crate::agent::wire::parse_agent_event(&serde_json::json!({"reply":"resumed","thread":"t-same","turns":[]}))
            .unwrap(),
    );
    ctrl
}

#[test]
fn a_draft_on_the_selected_thread_stays_in_the_composer() {
    let mut ctrl = reading_local();
    ctrl.handle_intent(AgentIntent::DraftChanged("Finish editing".into()));
    open(&mut ctrl);
    assert!(jobs(&pick(&mut ctrl, Pick::Choose("t-same".into()))).is_empty());
    assert_eq!(view(&ctrl).page, PairedPage::Index);
    assert!(view(&ctrl).error.as_deref().unwrap().contains("unsent draft"));
    pick(&mut ctrl, Pick::Back);
    assert_eq!(ctrl.current_draft(), "Finish editing");
}

#[test]
fn losing_the_owner_during_a_read_updates_only_that_section_to_offline() {
    let mut ctrl = restored();
    open(&mut ctrl);
    let read = Pick::Read {
        pairing: "First".into(),
        thread: "t-same".into(),
    };
    let (serial, _) = single(&pick(&mut ctrl, read.clone()));
    let effects = ctrl.handle_event(AgentEvent::PairedThreads {
        serial,
        outcome: Err("Owner unavailable".into()),
    });
    let (refresh, job) = single(&effects);
    assert_eq!(view(&ctrl).error.as_deref(), Some("Owner unavailable"));
    let owner = Some(peer("First"));
    assert_eq!(job, Job::List(owner.clone()));
    assert!(jobs(&pick(&mut ctrl, read.clone())).is_empty());
    hear(&mut ctrl, refresh, Answer::List(list(owner, false)));
    assert!(jobs(&pick(&mut ctrl, read)).is_empty());
    assert!(view(&ctrl).here().unwrap().online);
    assert_eq!(view(&ctrl).page, PairedPage::Index);
    assert!(ctrl.state().thread().is_none());
}
