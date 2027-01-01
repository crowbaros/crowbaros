mod titles;

use super::*;
use crowbar_protocol::lever::{
    DelegateAccess, DelegateStatus, FleetAssignment, FleetChild, FleetLimits, FleetMachine, FleetPair,
    FleetResultNotice, FleetTaskId, FleetTaskReceipt, FleetTaskState as State, FleetTaskView, FleetWork, MachineId,
};

pub(super) fn pair(peer: &str) -> FleetPair {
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

pub(super) fn work() -> FleetWork {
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
    let choices: Vec<_> = peers.iter().map(|&peer| (peer, DelegateAccess::Commands)).collect();
    assign_on_turn(store, 1, &choices)
}

fn assign_on_turn(store: &Store, turn: u64, peers: &[(&str, DelegateAccess)]) -> Vec<FleetTaskReceipt> {
    let members = peers
        .iter()
        .map(|&(id, access)| FleetAssignment {
            goal: None,
            pair: pair(id),
            thread: "owner".into(),
            work: FleetWork { access, ..work() },
        })
        .collect();
    let request = DelegateGroup::for_fleet(
        "parent".into(),
        turn,
        "references".into(),
        None,
        FleetGroup::Outgoing(members),
    );
    let plans: Vec<_> = peers
        .iter()
        .map(|&(_, access)| DelegatePlan::Paired { access })
        .collect();
    let (_, tasks) = store
        .begin_group(&request, &folder(), &plans, admission(true, 12))
        .unwrap();
    assert_eq!(tasks.len(), peers.len());
    tasks
        .into_iter()
        .zip(peers)
        .map(|(task, &(_, access))| {
            let saved = stored(store, &task.id);
            assert_eq!(saved.work, FleetWork { access, ..work() });
            assert!(task.child.is_none());
            assert_eq!(saved.summary.status(), Some(State::Unsent));
            FleetTaskReceipt {
                check: None,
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
                notice: None,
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
fn equal_targets_keep_their_own_machines_limits_across_a_group_report() {
    use DelegateAccess::{Commands, CommandsWithScratch, FilesOnly};
    for named in [false, true] {
        let store = store_in_temp("paired-targets");
        begin_thread(&store, "parent", "Draft");
        if named {
            let target = serde_json::json!({"instance":"work","model":"example","effort":"high","access":"files-only"});
            store.set_turn_delegate("parent", 1, &target.to_string()).unwrap();
        }
        store.finish_turn("parent", 1, &TurnState::Done, None, 11).unwrap();
        let turn = store
            .create_turn("parent", "Next", Some(TurnOrigin::Harness), 12)
            .unwrap();
        store.bind_turn_reference("parent", turn, "background-report").unwrap();
        store.finish_turn("parent", turn, &TurnState::Done, None, 13).unwrap();
        let peers = [("B", Commands), ("B", FilesOnly), ("C", CommandsWithScratch)];
        let mut receipts = assign_on_turn(&store, turn, &peers);
        let mut ready = None;
        for receipt in &mut receipts {
            receipt.child = None;
            receipt.state = State::Refused;
            let contact = contact(&store, receipt);
            ready = store.reconcile_fleet(contact, receipt, 14).unwrap().unwrap().ready;
        }
        let mut target = ready.unwrap();
        target.tasks = receipts.iter().map(|receipt| receipt.id.task.clone()).collect();
        let (returned, _) = store.begin_result_turn(&target, "Results", 15, &[]).unwrap();
        let limits = store.report_limits("parent", returned).unwrap();
        let access: Vec<_> = limits.iter().map(|limit| limit.access).collect();
        assert_eq!(access, named.then_some(FilesOnly).as_slice());

        let local = limits::launch(&store, &limits::task(), "local");
        store.finish_turn("local", 1, &TurnState::Failed, None, 16).unwrap();
        store.finish_task("local", 1, 16).unwrap();
        let choices = store.standing_choices("parent", returned).unwrap();
        assert_eq!(choices.len(), 4);
        let choice = |task: &str| choices.iter().find(|choice| choice.task == task).unwrap();
        for (receipt, (_, grant)) in receipts.iter().zip(peers) {
            assert_eq!(choice(&receipt.id.task).target.access, grant);
        }
        let access = |task: &str| choice(task).effective(&choices).target.access;
        assert_eq!(access(&local), Commands);
        for (receipt, expected) in receipts.iter().zip([FilesOnly, FilesOnly, CommandsWithScratch]) {
            assert_eq!(access(&receipt.id.task), expected);
        }
    }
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
    let mut results = store.group_results(&report, &[]).unwrap();
    assert_eq!(results.len(), 1);
    let result = results.pop().unwrap();
    assert!(result.untrusted_evidence);
    assert_eq!(result.answer.as_deref(), Some("Checked."));
    let conditions = result.conditions.unwrap();
    assert_eq!(conditions.done_when, work().done_when);
    assert_eq!(conditions.stop_when, work().stop_when);
    receipt.result = result.answer;
    let mut previous = update.assignment.1;
    for notice in [FleetResultNotice::Withheld, FleetResultNotice::Deleted] {
        let old = receipt.clone();
        receipt.notice = Some(notice);
        receipt.result = Some(notice.text().into());
        let generation = contact(&store, &receipt);
        let update = store.reconcile_fleet(generation, &receipt, 21).unwrap().unwrap();
        assert!(update.ready.is_none());
        let current = update.assignment.1;
        assert_eq!(current.excerpt, receipt.result);
        assert!(current.supersedes(&previous));
        previous.group_stopped = true;
        assert!(!previous.supersedes(&current));
        previous = current;
        let next = contact(&store, &receipt);
        assert!(store.reconcile_fleet(next, &receipt, 22).unwrap().is_none());
        assert!(store.reconcile_fleet(next, &old, 23).is_err());
        assert_eq!(store.group_results(&report, &[]).unwrap()[0].answer, receipt.result);
    }
}

#[test]
fn a_late_detachment_can_hide_an_answer_but_never_replace_it_or_restore_control() {
    for notice in [FleetResultNotice::Withheld, FleetResultNotice::Deleted] {
        let store = store_in_temp("paired-notice");
        let mut receipt = assign(&store, &["B"]).pop().unwrap();
        receipt.state = State::Done;
        receipt.result = Some("Checked.".into());
        let first = store
            .reconcile_fleet(contact(&store, &receipt), &receipt, 14)
            .unwrap()
            .unwrap();
        let report = first.ready.unwrap();
        let previous = first.assignment.1;
        receipt.independent = true;
        receipt.result = Some("Other text".into());
        let next = contact(&store, &receipt);
        assert!(store.reconcile_fleet(next, &receipt, 15).is_err());
        receipt.notice = Some(notice);
        receipt.result = Some(notice.text().into());
        let changed = store.reconcile_fleet(next, &receipt, 16).unwrap().unwrap();
        assert!(changed.ready.is_none());
        let current = changed.assignment.1;
        assert!(current.independent && current.supersedes(&previous));
        assert!(!previous.supersedes(&current));
        assert_eq!(store.group_results(&report, &[]).unwrap()[0].answer, receipt.result);
        receipt.independent = false;
        assert!(store.reconcile_fleet(contact(&store, &receipt), &receipt, 17).is_err());
    }
}

#[test]
fn closing_an_unconfirmed_member_is_final_and_releases_its_parent_branch_and_project_places() {
    let store = store_in_temp("paired-closed");
    begin_thread(&store, "parent", "Draft");
    store
        .conn
        .execute_batch(
            "INSERT INTO projects(id,name) VALUES ('book','Book');
         UPDATE threads SET project_state='chosen',project_id='book' WHERE id='parent';",
        )
        .unwrap();
    let mut receipts = assign_on_turn(
        &store,
        1,
        &[("B", DelegateAccess::Commands), ("C", DelegateAccess::Commands)],
    );
    let mut missing = receipts.pop().unwrap();
    let mut done = receipts.pop().unwrap();
    let places = || {
        let taken = store.places_taken("parent").unwrap();
        (
            taken.parent,
            taken.branch,
            store.project_capacity("book", 3).unwrap().active,
        )
    };
    assert_eq!(places(), (2, 2, 2));
    let queue = || store.project_queue("book", None, &[], |_, _| None).unwrap();
    let unsent = queue();
    assert!(
        unsent.tasks.iter().all(|task| task.label().contains("fleet sync")),
        "{unsent:?}"
    );
    assert_eq!((unsent.running, unsent.waiting, unsent.waiting_with_place), (0, 2, 2));
    assert!(unsent.summary().contains("2 waiting tasks hold places."));
    let close = || store.end_fleet_wait(&stored(&store, &missing.id.task), State::OutcomeUnknown, 17);
    assert!(close().is_err());
    let first = contact(&store, &missing);
    store.reconcile_fleet(first, &missing, 13).unwrap().unwrap();
    assert!(close().is_err());
    done.state = State::Done;
    done.result = Some("Checked.".into());
    let success = store
        .reconcile_fleet(contact(&store, &done), &done, 14)
        .unwrap()
        .unwrap();
    assert!(success.ready.is_none());
    assert_eq!(places(), (1, 1, 1));
    let stale = contact(&store, &missing);
    let unconfirmed = queue();
    assert_eq!(
        (unconfirmed.running, unconfirmed.waiting, unconfirmed.waiting_with_place),
        (0, 1, 1)
    );
    assert!(
        unconfirmed.tasks[0].label().contains("Awaiting confirmation"),
        "{unconfirmed:?}"
    );
    let closed = close().unwrap();
    assert!(close().is_err());
    assert_eq!(places(), (0, 0, 0));
    let report = closed.ready.unwrap();
    let results = store.group_results(&report, &[]).unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].answer.as_deref(), Some("Checked."));
    assert_eq!(
        results[1].task.fleet.as_deref().unwrap().status(),
        Some(State::OutcomeUnknown)
    );
    assert!(results[1].answer.is_none());
    missing.state = State::Done;
    missing.result = Some("Late.".into());
    assert!(store.reconcile_fleet(stale, &missing, 18).is_err());
    assert_eq!(
        stored(&store, &missing.id.task).summary.status(),
        Some(State::OutcomeUnknown)
    );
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
        goal: None,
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
    store.delete_thread("child", 16).unwrap();
    let (saved, same) = store.prior_group(&request).unwrap().unwrap();
    assert!(same);
    assert!(matches!(
        saved.tasks[0].outcome,
        crowbar_protocol::lever::DelegateOutcome::Refused { .. }
    ));
    assert!(matches!(store.fleet_result(&task.id),
        Ok(IncomingResult::Deleted { child: FleetChild { thread, turn: 1 }, independent: false }) if thread == "child"
    ));
    store.delete_thread("owner", 17).unwrap();
    assert!(matches!(
        store.incoming_assignment(&id, Some(&work())),
        Ok(IncomingAssignment::Closed(State::Unconfirmed))
    ));
    assert!(store.incoming_assignment(&replacement, None).is_err());
    let forgotten: bool = store
        .conn
        .query_row(
            "SELECT task IS NULL AND summary IS NULL AND deleted_child IS NULL FROM fleet_inbox",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(forgotten);
}

#[test]
fn an_existing_pairing_reconciles_a_member_saved_without_a_goal_or_check() {
    let store = store_in_temp("original-fleet-record");
    let mut receipt = assign(&store, &["B"]).pop().unwrap();
    let id = &receipt.id;
    let old = format!(
        r#"{{"origin":"{}","destination":"{}","pairing":"{}","parent":"parent","turn":1,"group":"{}","task":"{}","position":0,"thread":"owner"}}"#,
        id.origin.0, id.destination.0, id.pairing, id.group, id.task
    );
    assert_eq!(serde_json::to_string(id).unwrap(), old);
    let summary =
        serde_json::json!({"direction":"outgoing","machine":pair("B").peer,"thread":"owner","state":"unsent"});
    store
        .conn
        .execute(
            "UPDATE fleet_outbox SET binding=?1,summary=?2 WHERE task=?3",
            rusqlite::params![old, summary.to_string(), id.task],
        )
        .unwrap();
    let saved = stored(&store, &id.task);
    assert_eq!(saved.id, *id);
    assert_eq!(saved.summary.status(), Some(State::Unsent));
    receipt.state = State::Done;
    receipt.result = Some("Finding".into());
    let sequence = contact(&store, &receipt);
    let result = store.reconcile_fleet(sequence, &receipt, 13).unwrap().unwrap();
    assert_eq!(result.assignment.1.excerpt.as_deref(), Some("Finding"));
    assert!(
        store
            .reconcile_fleet(contact(&store, &receipt), &receipt, 14)
            .unwrap()
            .is_none()
    );
}

fn handoff(offer: &str, pair: FleetPair, thread: &str, work: FleetWork) -> DelegateGroup {
    DelegateGroup::for_fleet(
        "parent".into(),
        1,
        "hand-off".into(),
        None,
        FleetGroup::Handoff {
            offer: offer.into(),
            assignment: Box::new(FleetAssignment {
                goal: None,
                pair,
                thread: thread.into(),
                work,
            }),
        },
    )
}

#[test]
fn the_store_for_linked_goal_receipts_leaves_the_previous_fleet_database_alone() {
    let dir = tempfile::tempdir().unwrap();
    let earlier: String = schema::SCHEMA
        .split_inclusive('\n')
        .filter(|line| {
            !line.contains("linked_after_completion")
                && !line.contains("linked_prior_denials")
                && !line.contains("proposed_goal")
        })
        .collect();
    assert_ne!(earlier, schema::SCHEMA);
    let previous = dir.path().join(schema::file_name(76, &earlier));
    rusqlite::Connection::open(&previous)
        .unwrap()
        .execute_batch(&earlier)
        .unwrap();
    let old = Store::open(&previous, 1).unwrap();
    let receipt = assign(&old, &["B"]).pop().unwrap();
    let offered = handoff("first", pair("B"), "owner", work());
    let plans = [DelegatePlan::Paired {
        access: DelegateAccess::Commands,
    }];
    let (saved, _) = old
        .begin_group(&offered, &folder(), &plans, admission(false, 13))
        .unwrap();
    let task = &saved.tasks[0].task;
    old.fleet_contact(&stored(&old, task), false).unwrap();
    old.close().unwrap();
    let bytes = std::fs::read(&previous).unwrap();

    let path = database_in(dir.path());
    assert_ne!(path, previous);
    assert_ne!(path, dir.path().join(schema::file_name(76, schema::SCHEMA)));
    let current = Store::open(&path, 2).unwrap();
    assert!(current.list_threads().unwrap().is_empty());
    current.close().unwrap();
    assert_eq!(std::fs::read(&previous).unwrap(), bytes);
    let reopened = Store::open(&previous, 3).unwrap();
    assert_eq!(stored(&reopened, &receipt.id.task).id, receipt.id);
    assert_eq!(
        reopened.open_handoffs("parent", &pair("B"), "owner").unwrap(),
        std::slice::from_ref(task)
    );
    assert!(stored(&reopened, task).id.goal.is_none());
    reopened.close().unwrap();
}

#[test]
fn a_moved_archive_and_its_pending_delivery_are_inaccessible_to_a_reader_that_can_restore_any_archive() {
    let fixture = store_in_temp("paired-delivery");
    let root = fixture.path().parent().unwrap();
    let earlier = root.join(schema::file_name(75, schema::SCHEMA));
    let old = Store::open(&earlier, 1).unwrap();
    let turn = begin_thread(&old, "t-book", "Earlier book");
    old.finish_turn("t-book", turn, &TurnState::Done, None, 11).unwrap();
    old.close().unwrap();
    let untouched = std::fs::read(&earlier).unwrap();
    let current = database_in(root);
    let source = Store::open(&current, 12).unwrap();
    assert!(source.list_threads().unwrap().is_empty());
    let turn = begin_thread(&source, "t-book", "New book");
    source.finish_turn("t-book", turn, &TurnState::Done, None, 14).unwrap();
    let destination = crowbar_protocol::lever::FleetDestination {
        pair: pair("B"),
        address: "127.0.0.1:1234".parse().unwrap(),
    };
    let (review, _) = source
        .thread_move_review(&destination, "t-book", "writer", |_| Ok(()))
        .unwrap();
    let delivery = source.release_thread(&review, |_| Ok(())).unwrap();
    source.close().unwrap();
    let source = Store::open(&current, 15).unwrap();
    let restore = || {
        source
            .conn
            .execute("UPDATE threads SET archived=0 WHERE id='t-book'", [])
    };
    let remove = || source.conn.execute("DELETE FROM threads WHERE id='t-book'", []);
    assert!(restore().is_err());
    assert!(remove().is_err());
    assert_eq!(source.pending_delivery(&review).unwrap(), delivery);
    source.confirm_departure(&review.transfer, "t-arrived").unwrap();
    assert!(restore().is_err());
    assert_eq!(remove().unwrap(), 1);
    assert!(source.departure("t-book").unwrap().is_none());
    source.close().unwrap();
    assert_eq!(std::fs::read(&earlier).unwrap(), untouched);
    discard(fixture);
}

#[test]
fn moving_a_thread_syncs_each_commit_before_the_peer_can_rely_on_it() {
    let source = store_in_temp("paired-source");
    let target = store_in_temp("paired-target");
    let turn = begin_thread(&source, "t-book", "Book");
    source.finish_turn("t-book", turn, &TurnState::Done, None, 12).unwrap();
    let level = |store: &Store| -> i64 {
        store
            .conn
            .pragma_query_value(None, "synchronous", |row| row.get(0))
            .unwrap()
    };
    let usual = level(&source);
    for store in [&source, &target] {
        assert_eq!(level(store), usual);
        store
            .conn
            .execute_batch(
                "CREATE TEMP TABLE commits(stage TEXT,level INTEGER);
             CREATE TEMP TRIGGER record_move BEFORE INSERT ON main.meta
             WHEN NEW.key GLOB 'thread_departure:*' OR NEW.key GLOB 'thread_arrival:*'
             BEGIN
                INSERT INTO commits SELECT substr(NEW.key,8,instr(NEW.key,':')-8),synchronous FROM pragma_synchronous;
             END;
             CREATE TEMP TRIGGER record_receipt BEFORE UPDATE ON main.meta WHEN NEW.key GLOB 'thread_departure:*'
             BEGIN
                INSERT INTO commits SELECT 'confirmation',synchronous FROM pragma_synchronous;
             END;",
            )
            .unwrap();
    }
    let destination = crowbar_protocol::lever::FleetDestination {
        pair: pair("B"),
        address: "127.0.0.1:1234".parse().unwrap(),
    };
    let (review, _) = source
        .thread_move_review(&destination, "t-book", "writer", |_| Ok(()))
        .unwrap();
    let mut stale = review.clone();
    stale.turns += 1;
    assert!(source.release_thread(&stale, |_| Ok(())).is_err());
    assert_eq!(level(&source), usual);
    let bytes = source.release_thread(&review, |_| Ok(())).unwrap();
    assert_eq!(level(&source), usual);
    let history = serde_json::from_slice(&bytes).unwrap();
    let mut changed = review.transfer.clone();
    changed.revision.clear();
    let receive = |transfer| target.receive_thread(transfer, &history, "/tmp", "writer", "Writer", 13);
    assert!(receive(&changed).is_err());
    assert_eq!(level(&target), usual);
    let imported = receive(&review.transfer).unwrap();
    assert_eq!(level(&target), usual);
    source.confirm_departure(&review.transfer, &imported).unwrap();
    assert_eq!(level(&source), usual);
    for (store, stage) in [(&source, "departure"), (&target, "arrival"), (&source, "confirmation")] {
        let sync: i64 = store
            .conn
            .query_row("SELECT level FROM commits WHERE stage=?1", [stage], |row| row.get(0))
            .unwrap();
        assert!(sync >= 2, "{stage} used synchronous={sync}");
    }
    discard(source);
    discard(target);
}

#[test]
fn handoff_recovery_selects_only_contacted_members_of_the_exact_parent_pairing_and_destination() {
    let store = store_in_temp("handoff-recovery");
    let terminal = assign(&store, &["B"]).pop().unwrap();
    let manual = contact(&store, &terminal);
    assert!(store.observe_handoff(manual, &terminal, 13).is_err());
    let original = handoff("first", pair("B"), "owner", work());
    let plans = [DelegatePlan::Paired {
        access: DelegateAccess::Commands,
    }];
    let (receipt, _) = store
        .begin_group(&original, &folder(), &plans, admission(false, 13))
        .unwrap();
    let id = &receipt.tasks[0].task;
    let outgoing = stored(&store, id);
    let mut working = FleetTaskReceipt {
        id: outgoing.id.clone(),
        ..terminal
    };
    let open = |parent, pair: &FleetPair, thread| store.open_handoffs(parent, pair, thread).unwrap();
    assert!(open("parent", &pair("B"), "owner").is_empty());
    assert!(store.observe_handoff(0, &working, 13).is_err());
    let generation = contact(&store, &working);
    let current = handoff("next", pair("B"), "owner", work());
    let (retry, same) = store.prior_group(&current).unwrap().unwrap();
    assert!(same);
    assert_eq!(&retry.tasks[0].task, id);
    let mut changed = pair("B");
    changed.pairing.push_str("-new");
    for different in [
        handoff("next", changed.clone(), "owner", work()),
        handoff("next", pair("C"), "owner", work()),
        handoff("next", pair("B"), "other", work()),
        handoff(
            "next",
            pair("B"),
            "owner",
            FleetWork {
                brief: "Different".into(),
                ..work()
            },
        ),
    ] {
        assert!(!store.prior_group(&different).unwrap().unwrap().1);
    }
    assert_eq!(open("parent", &pair("B"), "owner"), std::slice::from_ref(id));
    assert!(open("other", &pair("B"), "owner").is_empty());
    assert!(open("parent", &pair("C"), "owner").is_empty());
    assert!(open("parent", &changed, "owner").is_empty());
    assert!(open("parent", &pair("B"), "other").is_empty());
    store.reconcile_fleet(generation, &working, 14).unwrap().unwrap();
    assert!(store.observe_handoff(generation, &working, 15).unwrap().is_none());
    assert_eq!(stored(&store, id).contact, generation);
    working.state = State::LocalDecision;
    let changed = store.observe_handoff(generation, &working, 16).unwrap().unwrap();
    assert!(changed.ready.is_none());
    assert_eq!(stored(&store, id).contact, generation + 1);
    assert!(store.observe_handoff(generation, &working, 17).is_err());
    let done = FleetTaskReceipt {
        state: State::Done,
        result: Some("Checked.".into()),
        ..working
    };
    let finished = store.observe_handoff(generation + 1, &done, 18).unwrap().unwrap();
    assert!(finished.ready.is_some());
    assert_eq!(finished.assignment.1.excerpt.as_deref(), Some("Checked."));
    assert_eq!(stored(&store, id).contact, generation + 2);
    assert!(store.observe_handoff(generation + 2, &done, 19).is_err());
    assert!(matches!(
        finished.assignment.1.fleet.as_deref(),
        Some(FleetTaskView::Outgoing { handoff: true, .. })
    ));
    assert!(open("parent", &pair("B"), "owner").is_empty());
}

#[test]
fn a_later_parent_stop_withdraws_unpaused_work_before_contact() {
    let store = store_in_temp("unsent-pair");
    let receipt = assign(&store, &["B"]).pop().unwrap();
    store.finish_turn("parent", 1, &TurnState::Done, None, 11).unwrap();
    let later = store.create_turn("parent", "Next", None, 12).unwrap();
    store.stop_tasks(Some("parent"), Some(later), None).unwrap();
    let pending = stored(&store, &receipt.id.task);
    assert_eq!(pending.summary.status(), Some(State::Stopped));
    assert!(pending.stopped && pending.ended);
    let rows = store.group_tasks("parent", &receipt.id.group).unwrap();
    assert!(rows[0].group_stopped);
}

#[test]
fn group_pause_a_later_stop_keeps_unsent_paired_work_until_resume_or_group_stop() {
    use crowbar_protocol::lever::{GroupAction, TaskSummary};

    for resume in [false, true] {
        let store = store_in_temp("paused-pair");
        let receipt = assign(&store, &["B"]).pop().unwrap();
        let group = &receipt.id.group;
        let task = &receipt.id.task;
        store.set_group_pause("parent", group, true).unwrap().unwrap();
        store.finish_turn("parent", 1, &TurnState::Done, None, 11).unwrap();
        let later = store.create_turn("parent", "Next", None, 12).unwrap();
        store.stop_tasks(Some("parent"), Some(later), None).unwrap();
        let pending = stored(&store, task);
        assert_eq!(pending.summary.status(), Some(State::Unsent));
        assert!(!pending.stopped && !pending.ended);
        assert!(store.group_paused(group).unwrap());
        let rows = store.group_tasks("parent", group).unwrap();
        assert!(!rows[0].group_stopped);
        assert!(rows[0].can_stop_group());
        assert_eq!(TaskSummary::group_action(&rows), Some(GroupAction::Resume));
        assert_eq!(TaskSummary::group_status(&rows), Some("Group paused"));
        if resume {
            store.set_group_pause("parent", group, false).unwrap().unwrap();
            let rows = store.group_tasks("parent", group).unwrap();
            assert!(!rows[0].group_stopped);
            assert!(rows[0].can_stop_group());
            assert_eq!(TaskSummary::group_action(&rows), Some(GroupAction::Pause));
            assert_eq!(contact(&store, &receipt), 1);
        } else {
            let stop = store.group_to_stop("parent", group, true).unwrap().unwrap();
            store.stop_group(&stop, 13).unwrap();
            assert_eq!(stored(&store, task).summary.status(), Some(State::Stopped));
        }
    }
}

#[test]
fn a_suppressed_paired_group_loses_stop_when_only_independent_work_remains() {
    for peers in [&["B"][..], &["B", "C"][..]] {
        let store = store_in_temp("independent-pair");
        let mut receipts = assign(&store, peers);
        let group = receipts[0].id.group.clone();
        for receipt in &receipts {
            store
                .reconcile_fleet(contact(&store, receipt), receipt, 11)
                .unwrap()
                .unwrap();
        }
        for pause in [true, false] {
            store.set_group_pause("parent", &group, pause).unwrap().unwrap();
        }
        store.finish_turn("parent", 1, &TurnState::Done, None, 12).unwrap();
        let later = store.create_turn("parent", "Next", None, 13).unwrap();
        store.stop_tasks(Some("parent"), Some(later), None).unwrap();
        for (index, receipt) in receipts.iter_mut().enumerate() {
            let before = store.group_tasks("parent", &group).unwrap();
            assert_eq!(before.len(), peers.len());
            assert!(
                before
                    .iter()
                    .all(|task| task.group_work_pending && task.can_stop_group())
            );
            receipt.independent = true;
            store
                .reconcile_fleet(contact(&store, receipt), receipt, 14)
                .unwrap()
                .unwrap();
            let attached = index + 1 < peers.len();
            for by_person in [true, false] {
                assert_eq!(
                    store.group_to_stop("parent", &group, by_person).unwrap().is_some(),
                    attached
                );
            }
            let after = store.group_tasks("parent", &group).unwrap();
            assert_eq!(after.len(), peers.len());
            for (task, old) in after.iter().zip(before) {
                assert_eq!(task.group_work_pending, attached);
                assert_eq!(task.can_stop_group(), attached);
                if !attached {
                    assert!(task.supersedes(&old));
                }
            }
        }
    }
}
