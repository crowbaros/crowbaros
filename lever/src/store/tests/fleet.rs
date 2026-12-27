use super::*;
use crowbar_protocol::lever::{
    DelegateAccess, DelegateStatus, FleetAssignment, FleetChild, FleetLimits, FleetMachine, FleetPair, FleetTaskId,
    FleetTaskReceipt, FleetTaskState as State, FleetTaskView, FleetWork, MachineId,
};

fn pair(peer: &str) -> FleetPair {
    let machine = |id: &str| FleetMachine {
        id: MachineId(id.repeat(43)),
        name: "Desk".into(),
    };
    FleetPair {
        local: machine("A"),
        peer: machine(peer),
        pairing: format!("with-{peer}"),
    }
}

fn work() -> FleetWork {
    FleetWork {
        instance: "work".into(),
        model: "example".into(),
        effort: "high".into(),
        access: DelegateAccess::Commands,
        brief: "Check the references.".into(),
        purpose: Some("References".into()),
        done_when: Some("Every claim has a source.".into()),
        stop_when: Some("A source is missing.".into()),
    }
}

fn folder() -> CheckedFolder {
    CheckedFolder {
        cwd: "/tmp".into(),
        identity: "folder".into(),
    }
}

fn assign(store: &Store, peers: &[&str]) -> Vec<FleetTaskReceipt> {
    begin_thread(store, "parent", "Draft");
    let members = peers
        .iter()
        .map(|id| FleetAssignment {
            pair: pair(id),
            thread: "owner".into(),
            work: work(),
        })
        .collect();
    let request = DelegateGroup::for_fleet(
        "parent".into(),
        1,
        "references".into(),
        None,
        FleetGroup::Outgoing(members),
    );
    let plans: Vec<_> = peers
        .iter()
        .map(|_| DelegatePlan::Paired {
            access: DelegateAccess::Commands,
        })
        .collect();
    let (_, tasks) = store
        .begin_group(&request, &folder(), &plans, admission(true, 12))
        .unwrap();
    tasks
        .into_iter()
        .map(|task| {
            let saved = stored(store, &task.id);
            assert_eq!(saved.work, work());
            assert!(task.child.is_none());
            assert_eq!(saved.summary.status(), Some(State::Unsent));
            FleetTaskReceipt {
                id: saved.id,
                state: State::Working,
                child: Some(FleetChild {
                    thread: "parent".into(),
                    turn: 1,
                }),
                limits: FleetLimits {
                    status: DelegateStatus::Available,
                    capacity: None,
                },
                independent: false,
                result: None,
                decision: None,
                answered: None,
            }
        })
        .collect()
}

fn stored(store: &Store, task: &str) -> OutgoingTask {
    store.fleet_outgoing("parent", task).unwrap().unwrap()
}

fn contact(store: &Store, receipt: &FleetTaskReceipt) -> i64 {
    store.fleet_contact(&stored(store, &receipt.id.task), false).unwrap().0
}

#[test]
fn only_the_current_contact_can_confirm_a_child_and_an_ended_result_cannot_be_replaced() {
    let store = store_in_temp("paired-contact");
    let mut receipt = assign(&store, &["B"]).pop().unwrap();
    assert!(store.reconcile_fleet(0, &receipt, 13).is_err());
    let stale = contact(&store, &receipt);
    let fresh = contact(&store, &receipt);
    assert!(store.reconcile_fleet(stale, &receipt, 14).is_err());
    assert!(store.reconcile_fleet(fresh, &receipt, 15).unwrap().is_some());
    assert!(store.reconcile_fleet(fresh, &receipt, 16).is_err());
    let current = contact(&store, &receipt);
    let mut wrong = receipt.clone();
    wrong.child.as_mut().unwrap().turn += 1;
    assert!(store.reconcile_fleet(current, &wrong, 17).is_err());
    receipt.state = State::Done;
    receipt.result = Some("Checked.".into());
    let update = store.reconcile_fleet(current, &receipt, 18).unwrap().unwrap();
    assert_eq!(update.assignment.1.excerpt.as_deref(), Some("Checked."));
    let report = update.ready.unwrap();
    let next = contact(&store, &receipt);
    assert!(store.reconcile_fleet(next, &receipt, 19).unwrap().is_none());
    receipt.result = Some("Changed.".into());
    assert!(store.reconcile_fleet(next, &receipt, 20).is_err());
    let mut results = store.group_results(&report).unwrap();
    assert_eq!(results.len(), 1);
    let result = results.pop().unwrap();
    assert!(result.untrusted_evidence);
    assert_eq!(result.answer.as_deref(), Some("Checked."));
    let conditions = result.conditions.unwrap();
    assert_eq!(conditions.done_when, work().done_when);
    assert_eq!(conditions.stop_when, work().stop_when);
}

#[test]
fn losing_one_pair_invalidates_its_pending_contact_without_stopping_an_independent_sibling() {
    let store = store_in_temp("paired-revoke");
    let mut receipts = assign(&store, &["B", "C"]);
    assert_eq!(store.places_taken("parent").unwrap().parent, 2);
    receipts[1].independent = true;
    for receipt in &receipts {
        let generation = contact(&store, receipt);
        assert!(store.reconcile_fleet(generation, receipt, 13).unwrap().is_some());
    }
    let taken = store.places_taken("parent").unwrap();
    assert_eq!((taken.parent, taken.branch), (1, 1));
    let first = &receipts[0];
    let changed = store.fleet_revoked(&pair("B")).unwrap();
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].1.id, first.id.task);
    let view = changed[0].1.fleet.as_deref().unwrap();
    assert_eq!(view.status(), Some(State::Unconfirmed));
    assert!(matches!(view,FleetTaskView::Outgoing {child,..} if child==&first.child));
    assert!(store.reconcile_fleet(1, first, 14).is_err());
    let stop = store.group_to_stop("parent", &first.id.group, true).unwrap().unwrap();
    let rows = store.stop_group(&stop, 15).unwrap();
    assert_eq!(rows[0].fleet.as_deref().unwrap().status(), Some(State::Stopping));
    assert_eq!(rows[1].fleet.as_deref().unwrap().status(), Some(State::Working));
    assert!(stored(&store, &rows[0].id).stopped);
    assert!(!stored(&store, &rows[1].id).stopped);
}

#[test]
fn the_owner_keeps_the_member_and_group_position_bound_after_deletion() {
    let store = store_in_temp("paired-owner");
    begin_thread(&store, "owner", "Read here");
    let pair = pair("B");
    let id = FleetTaskId {
        origin: pair.local.id.clone(),
        destination: pair.peer.id.clone(),
        pairing: pair.pairing.clone(),
        parent: "parent".into(),
        turn: 4,
        group: "draft".into(),
        task: "references".into(),
        position: 1,
        thread: "owner".into(),
    };
    let request = DelegateGroup::for_fleet(
        "owner".into(),
        1,
        "review".into(),
        None,
        FleetGroup::Incoming {
            pair: Box::new(pair.reversed()),
            id: Box::new(id.clone()),
            work: Box::new(work()),
        },
    );
    let plan = limits::limited("child", DelegateAccess::Commands);
    store
        .begin_group(&request, &folder(), &[plan], admission(true, 12))
        .unwrap();
    let IncomingAssignment::Accepted(task) = store.incoming_assignment(&id, Some(&work())).unwrap() else {
        panic!("missing task")
    };
    assert_eq!(task.child.unwrap().thread, "child");
    let changed = FleetWork {
        brief: "A different brief".into(),
        ..work()
    };
    assert!(store.incoming_assignment(&id, Some(&changed)).is_err());
    let moved = FleetTaskId {
        position: 0,
        ..id.clone()
    };
    let replacement = FleetTaskId {
        task: "replacement".into(),
        ..id.clone()
    };
    for altered in [&moved, &replacement] {
        assert!(store.incoming_assignment(altered, None).is_err());
    }
    store.finish_turn("child", 1, &TurnState::Done, None, 13).unwrap();
    store.finish_task("child", 1, 14).unwrap();
    store.finish_turn("owner", 1, &TurnState::Done, None, 15).unwrap();
    store.delete_thread("owner", 16).unwrap();
    assert!(matches!(
        store.incoming_assignment(&id, Some(&work())),
        Ok(IncomingAssignment::Closed(State::Unconfirmed))
    ));
    assert!(store.incoming_assignment(&replacement, None).is_err());
    let forgotten: bool = store
        .conn
        .query_row("SELECT task IS NULL AND summary IS NULL FROM fleet_inbox", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert!(forgotten);
}
