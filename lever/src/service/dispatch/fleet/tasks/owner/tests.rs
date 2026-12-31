use super::*;
use crate::fleet::{Failure, Update};
use crate::service::dispatch::fleet::tests::projects::task_target;
use crate::store::{Admission, BranchLimits, CheckedFolder, DelegatePlan};
use crowbar_protocol::lever::{
    DelegateAccess, DelegationSettings, FleetAssignment, FleetCall, FleetDestination, FleetReply, FleetRequest,
    FleetTaskId, FleetWork,
};
use std::net::Ipv4Addr;
use std::sync::mpsc;

fn inspect(service: &mut Service, route: &Route, peer: u64) -> mpsc::Receiver<FleetReport> {
    let (reply, result) = mpsc::channel();
    let id = FleetTaskId {
        goal: None,
        origin: route.pair.peer.id.clone(),
        destination: route.pair.local.id.clone(),
        pairing: route.pair.pairing.clone(),
        parent: "parent".into(),
        thread: route.thread.clone(),
        turn: 1,
        group: format!("group-{peer}"),
        task: format!("task-{peer}"),
        position: 0,
    };
    service.inspect_fleet_member(
        peer,
        IncomingTask {
            route: route.clone(),
            call: Box::new(FleetTaskCall::Status { id }),
            reply,
        },
    );
    result
}

fn saturate(service: &mut Service, route: &Route) {
    let pending: Vec<_> = (1..=8).map(|peer| inspect(service, route, peer)).collect();
    assert!(
        pending
            .iter()
            .all(|check| matches!(check.try_recv(), Err(mpsc::TryRecvError::Empty)))
    );
    assert!(!service.has_project_check_room());
}

#[test]
fn a_saturated_destination_reports_a_temporary_failure_to_a_status_check() {
    let (mut service, _log, route, _dir) = task_target();
    saturate(&mut service, &route);
    let report = inspect(&mut service, &route, 9).try_recv().unwrap();
    assert_eq!(
        serde_json::to_value(report).unwrap(),
        serde_json::json!({"report":"task","outcome":"busy"})
    );
}

const ROUTE: u64 = 10;

fn submit(service: &mut Service, request: FleetRequest) {
    assert!(service.submit_fleet(ROUTE, request).reply.is_none());
}

fn next(service: &mut Service) -> Update {
    let mut ready: Vec<_> = service
        .peers
        .fleet
        .fds()
        .map(|fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    assert_eq!(ready.len(), 1);
    assert_eq!(crate::sys::poll(&mut ready, 10_000).unwrap(), 1);
    service.peers.fleet.collect().pop().unwrap()
}

fn received(service: &mut Service) -> FleetReply {
    let Update::Reply { result, .. } = next(service) else {
        panic!("expected a reply")
    };
    result.unwrap()
}

fn connect(origin: &mut Service, owner: &mut Service, thread: &str) -> FleetDestination {
    let listen = (Ipv4Addr::LOCALHOST, 0).into();
    submit(
        owner,
        FleetRequest::Offer {
            name: "Desk".into(),
            listen,
        },
    );
    let FleetReply::Offered { address, code, .. } = received(owner) else {
        panic!("expected a pairing code")
    };
    submit(owner, FleetRequest::Wait {});
    submit(
        origin,
        FleetRequest::Join {
            name: "Book".into(),
            address,
            code,
        },
    );
    let FleetReply::Review { pair } = received(origin) else {
        panic!("expected a pair")
    };
    assert_eq!(received(owner), FleetReply::Review { pair: pair.reversed() });
    submit(origin, FleetRequest::Confirm { pair: pair.clone() });
    submit(owner, FleetRequest::Confirm { pair: pair.reversed() });
    assert!(matches!(received(origin), FleetReply::Paired { .. }));
    assert!(matches!(received(owner), FleetReply::Paired { .. }));
    submit(
        owner,
        FleetRequest::AcceptTasks {
            pair: pair.reversed(),
            thread: thread.into(),
            listen,
        },
    );
    let FleetReply::AcceptingTasks { address, .. } = received(owner) else {
        panic!("expected a listening owner")
    };
    submit(owner, FleetRequest::Wait {});
    FleetDestination { pair, address }
}

fn handoff(origin: &mut Service, log: &mut Log, assignment: FleetAssignment, key: &str) -> FleetTaskId {
    let parent = "t-first";
    let access = assignment.work.access;
    let group = DelegateGroup::for_fleet(
        parent.into(),
        1,
        key.into(),
        None,
        FleetGroup::Handoff {
            offer: "open".into(),
            assignment: Box::new(assignment),
        },
    );
    let folder = CheckedFolder {
        cwd: origin.recorded().meta(parent).unwrap().unwrap().cwd,
        identity: "folder".into(),
    };
    let admission = Admission {
        by_person: false,
        limits: BranchLimits::default(),
        project_limit: DelegationSettings::DEFAULT_PER_PROJECT,
        now: 2,
    };
    let saved = origin
        .record()
        .begin_group(&group, &folder, &[DelegatePlan::Paired { access }], admission, log)
        .unwrap();
    let task = origin
        .recorded()
        .outgoing_task(parent, &saved.receipt.tasks[0].task)
        .unwrap()
        .unwrap();
    origin.record().fleet_contact(&task, false).unwrap();
    task.id
}

fn work_for(destination: &FleetDestination, thread: &str) -> FleetAssignment {
    FleetAssignment {
        goal: None,
        pair: destination.pair.clone(),
        thread: thread.into(),
        work: FleetWork {
            instance: "fixture".into(),
            model: "example".into(),
            effort: "high".into(),
            access: DelegateAccess::Commands,
            brief: "Check the draft".into(),
            purpose: None,
            done_when: None,
            stop_when: None,
        },
    }
}

fn deliver_start(origin: &mut Service, owner: &mut Service, log: &mut Log, start: FleetRequest) {
    submit(origin, start);
    let Update::Incoming {
        peer,
        route,
        call: FleetCall::Task(call),
        reply,
    } = next(owner)
    else {
        panic!("expected a Start")
    };
    assert!(matches!(call.as_ref(), FleetTaskCall::Start { .. }));
    let mut effects = wire::Effects::default();
    owner.receive_fleet_task(peer, IncomingTask { route, call, reply }, log, &mut effects);
}

fn completed_checks(service: &mut Service) -> Vec<(Option<u64>, ProjectCheck, ProjectResult)> {
    let mut completed = Vec::new();
    loop {
        let mut ready: Vec<_> = service
            .project_check_fds()
            .map(|fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        if ready.is_empty() {
            return completed;
        }
        assert!(crate::sys::poll(&mut ready, 10_000).unwrap() > 0);
        completed.extend(service.checked_projects());
    }
}

#[test]
fn a_start_at_a_saturated_destination_can_be_retried_with_the_same_id() {
    let (mut origin, mut log, _parent, _from) = task_target();
    let (mut owner, mut owner_log, target, _to) = task_target();
    let destination = connect(&mut origin, &mut owner, &target.thread);
    let assignment = work_for(&destination, &target.thread);
    let id = handoff(&mut origin, &mut log, assignment.clone(), "retry");
    let work = assignment.work;
    let start = super::super::request(
        destination,
        FleetTaskCall::Start {
            id: id.clone(),
            work: work.clone(),
        },
    );
    saturate(&mut owner, &target);
    deliver_start(&mut origin, &mut owner, &mut owner_log, start.clone());
    assert!(matches!(
        next(&mut origin),
        Update::Reply {
            result: Err(Failure::Busy),
            ..
        }
    ));
    assert!(matches!(
        owner.recorded().incoming_task(&id, Some(&work)).unwrap(),
        IncomingAssignment::Unknown
    ));
    assert_eq!(completed_checks(&mut owner).len(), 8);
    deliver_start(&mut origin, &mut owner, &mut owner_log, start);
    let mut checks = completed_checks(&mut owner);
    assert_eq!(checks.len(), 1);
    let (_, ProjectCheck::Assign(check), result) = checks.pop().unwrap() else {
        panic!("the same Start should enter the destination's assignment checks")
    };
    assert!(check.incoming.is_some());
    let child = "t-reviewed";
    let plan = DelegatePlan::Limited {
        child: child.into(),
        name: "Fixture".into(),
        access: work.access,
        continuation_key: None,
        session_id: None,
        tools: crate::store::DelegateTools::None,
        why: None,
    };
    let admission = Admission {
        by_person: true,
        limits: BranchLimits::default(),
        project_limit: DelegationSettings::DEFAULT_PER_PROJECT,
        now: 2,
    };
    owner
        .record()
        .begin_group(
            &check.request,
            result.folder().unwrap(),
            &[plan],
            admission,
            &mut owner_log,
        )
        .unwrap();
    assert!(
        matches!(owner.recorded().incoming_task(&id, Some(&work)).unwrap(), IncomingAssignment::Accepted(task) if task.child.as_ref().unwrap().thread == child)
    );
}

#[test]
fn a_busy_status_check_does_not_interrupt_a_siblings_pending_stop() {
    let (mut origin, mut log, parent, _from) = task_target();
    let (mut owner, mut owner_log, target, _to) = task_target();
    let destination = connect(&mut origin, &mut owner, &target.thread);
    let assignment = work_for(&destination, &target.thread);
    let first = handoff(&mut origin, &mut log, assignment.clone(), "one");
    let second = handoff(&mut origin, &mut log, assignment, "two");
    let offer = FleetReply::Received {
        destination,
        response: FleetReport::Task(Box::new(FleetTaskReport::Targets {
            linked: None,
            thread: target.thread.clone(),
            capacity: None,
            targets: Vec::new(),
        })),
    };
    assert!(origin.offered_handoffs(ROUTE, parent.thread.clone(), &target.thread, &offer));
    assert!(
        origin
            .handle_handoff_route(ROUTE, &FleetRequest::Wait {})
            .unwrap()
            .reply
            .is_none()
    );
    let mut effects = wire::Effects::default();
    origin.follow_handoffs(&mut effects);
    let Update::Incoming {
        peer,
        route,
        call: FleetCall::Task(call),
        reply,
    } = next(&mut owner)
    else {
        panic!("expected status")
    };
    let FleetTaskCall::Status { id } = call.as_ref() else {
        panic!("expected status")
    };
    let sibling = if id == &first {
        second
    } else {
        assert_eq!(id, &second);
        first
    };
    let stop = origin
        .recorded()
        .group_to_stop(&parent.thread, &sibling.group, true)
        .unwrap()
        .unwrap();
    origin.stop_group(stop, &mut log);
    saturate(&mut owner, &target);
    owner.receive_fleet_task(peer, IncomingTask { route, call, reply }, &mut owner_log, &mut effects);
    let Update::Reply {
        peer,
        result,
        suggestions,
    } = next(&mut origin)
    else {
        panic!("expected a busy status check")
    };
    assert_eq!(result, Err(Failure::Busy));
    origin.complete_fleet_contact(peer, result, suggestions, &mut effects);
    assert!(effects.replies.is_empty());
    origin.follow_handoffs(&mut effects);
    let Update::Incoming {
        call: FleetCall::Task(call),
        ..
    } = next(&mut owner)
    else {
        panic!("expected Stop")
    };
    assert_eq!(*call, FleetTaskCall::Stop { id: sibling });
}
