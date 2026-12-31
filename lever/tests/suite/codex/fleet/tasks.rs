mod goals;
mod handoffs;
mod lifecycle;
mod nested;

use super::super::{delegate_parent, groups};
use super::*;
use crowbar_protocol::lever::{
    DelegateAccess, DelegateStatus, FleetAssignment, FleetTaskCall, FleetTaskReceipt, FleetTaskReport,
    FleetTaskState as State, FleetWork,
};
use rusqlite::Connection;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::Duration;

struct Machine {
    lever: RunningLever,
    person: UnixStream,
    thread: String,
    directory: TempDir,
}

impl Machine {
    fn new() -> Self {
        let directory = TempDir::new();
        std::fs::write(directory.0.join("limited-tools"), "[]").unwrap();
        let (lever, person, thread) = delegate_parent(&directory.0);
        Self {
            lever,
            person,
            thread,
            directory,
        }
    }

    fn restart(&mut self) {
        self.lever.kill_and_wait();
        self.lever = start(&self.directory.0);
        self.person = handshake(&self.lever.person);
        call(&mut self.person, json!({"op":"instances"}));
        call(
            &mut self.person,
            json!({"op":"models","instance":"fixture","cwd":"/tmp"}),
        );
    }

    fn route(&self, pair: &FleetPair) -> (UnixStream, SocketAddr) {
        let mut control = handshake(&self.lever.person);
        let action = FleetRequest::AcceptTasks {
            pair: pair.reversed(),
            thread: self.thread.clone(),
            listen: loopback(),
        };
        let FleetReply::AcceptingTasks {
            pair: bound,
            thread,
            address,
        } = request(&mut control, action)
        else {
            panic!("expected an assignment route");
        };
        assert_eq!(bound, pair.reversed());
        assert_eq!(thread, self.thread);
        assert!(address.ip().is_loopback());
        write(&mut control, FleetRequest::Wait {});
        (control, address)
    }

    fn db(&self) -> Connection {
        Connection::open(self.lever.database()).unwrap()
    }

    fn tasks(&mut self) -> Vec<Value> {
        let reply = call(&mut self.person, json!({"op":"tasks","thread":self.thread}));
        reply["tasks"].as_array().unwrap().clone()
    }

    fn wait_for(&self, state: &str, count: i64) {
        let db = self.db();
        wait_until(state, || {
            db.query_row("SELECT count(*) FROM tasks WHERE state=?1", [state], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
                == count
        });
    }

    fn start_group(&mut self, key: &str, members: Vec<FleetAssignment>) -> (String, Vec<String>) {
        let action = FleetRequest::Assign {
            thread: self.thread.clone(),
            turn: 1,
            key: key.into(),
            purpose: Some("Compare the findings".into()),
            assignments: members,
        };
        let saved = request(&mut self.person, action.clone());
        assert_eq!(request(&mut self.person, action.clone()), saved);
        let mut changed = action;
        let FleetRequest::Assign { assignments, .. } = &mut changed else {
            unreachable!()
        };
        let count = assignments.len();
        assignments[0].work.brief.push_str(" changed");
        rejected(&mut self.person, changed);
        let FleetReply::Assigned {
            thread,
            turn,
            key: used,
            group,
            tasks,
        } = saved
        else {
            panic!("no group")
        };
        assert_eq!(thread, self.thread);
        assert_eq!(turn, 1);
        assert_eq!(used, key);
        assert_eq!(tasks.len(), count);
        (group, tasks)
    }

    fn status(&mut self, task: &str, address: SocketAddr, stop: bool) -> FleetTaskReceipt {
        let action = sync(&self.thread, task, address, stop);
        let receipt = receipt(request(&mut self.person, action));
        assert_eq!(receipt.id.parent, self.thread);
        assert_eq!(receipt.id.task, task);
        receipt
    }

    fn release(&self, index: usize) {
        std::fs::write(self.directory.0.join(format!("release-{index}")), "").unwrap();
    }
}

fn sync(parent: &str, task: &str, address: SocketAddr, stop: bool) -> FleetRequest {
    FleetRequest::SyncTask {
        thread: parent.into(),
        task: task.into(),
        address,
        stop,
    }
}

fn member(pair: &FleetPair, owner: &Machine, brief: &str) -> FleetAssignment {
    FleetAssignment {
        goal: None,
        pair: pair.clone(),
        thread: owner.thread.clone(),
        work: FleetWork {
            instance: "fixture".into(),
            model: "fixture".into(),
            effort: "high".into(),
            access: DelegateAccess::Commands,
            brief: brief.into(),
            purpose: Some("Check this draft".into()),
            done_when: None,
            stop_when: None,
        },
    }
}

#[test]
fn group_pause_is_unavailable_on_the_receiving_machine_but_stop_is_available() {
    use crowbar_protocol::lever::TaskSummary;

    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_route, address) = owner.route(&pair);
    let (_, tasks) = origin.start_group("incoming", vec![member(&pair, &owner, "wait")]);
    let receipt = origin.status(&tasks[0], address, false);
    assert_eq!(receipt.state, State::Working);
    let received: TaskSummary = serde_json::from_value(owner.tasks().remove(0)).unwrap();
    assert!(received.can_stop_group());
    assert_eq!(TaskSummary::group_action([&received]), None);
    origin.status(&tasks[0], address, true);
    owner.wait_for("stopped", 1);
}

fn receipt(reply: FleetReply) -> FleetTaskReceipt {
    if let FleetReply::StoppedBeforeSending { pair, receipt } = reply {
        assert!(receipt.matches(&receipt.id, &pair));
        assert_eq!(receipt.state, State::Stopped);
        assert!(receipt.child.is_none());
        assert_eq!(receipt.limits.status, DelegateStatus::Unverified);
        return *receipt;
    }
    let FleetReply::Received {
        destination,
        response: FleetReport::Task(report),
    } = reply
    else {
        panic!("expected a task report")
    };
    let FleetTaskReport::Receipt(receipt) = *report else {
        panic!("expected the saved receipt")
    };
    assert!(receipt.matches(&receipt.id, &destination.pair));
    *receipt
}

fn lose_receipt(origin: &mut Machine, task: &str, address: SocketAddr, stop: bool) {
    let proxy = TcpListener::bind(loopback()).unwrap();
    let action = sync(&origin.thread, task, proxy.local_addr().unwrap(), stop);
    write(&mut origin.person, action);
    relay(&proxy, address, false);
    assert!(read(&mut origin.person).is_err());
}

fn relay(proxy: &TcpListener, address: SocketAddr, deliver: bool) {
    forward(contact_at(proxy), address, deliver);
}

fn contact_at(proxy: &TcpListener) -> TcpStream {
    proxy.set_nonblocking(true).unwrap();
    let mut client = None;
    wait_until("paired contact at the loopback relay", || {
        client = proxy.accept().ok();
        client.is_some()
    });
    client.unwrap().0
}

fn forward(mut sender: TcpStream, address: SocketAddr, deliver: bool) {
    fn packet(stream: &mut TcpStream) -> Vec<u8> {
        let mut size = [0; 2];
        stream.read_exact(&mut size).unwrap();
        let mut bytes = vec![0; usize::from(u16::from_be_bytes(size)) + 2];
        bytes[..2].copy_from_slice(&size);
        stream.read_exact(&mut bytes[2..]).unwrap();
        bytes
    }
    let mut receiver = TcpStream::connect(address).unwrap();
    for socket in [&sender, &receiver] {
        socket.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    }
    receiver.write_all(&packet(&mut sender)).unwrap();
    sender.write_all(&packet(&mut receiver)).unwrap();
    receiver.write_all(&packet(&mut sender)).unwrap();
    let response = packet(&mut receiver);
    if deliver {
        sender.write_all(&response).unwrap();
    }
}

fn decide(receipt: &FleetTaskReceipt, address: SocketAddr) -> FleetRequest {
    FleetRequest::AnswerTask {
        thread: receipt.id.parent.clone(),
        task: receipt.id.task.clone(),
        address,
        ticket: Box::new(receipt.decision.as_ref().unwrap().ticket.clone()),
        answer: FleetAnswer::Reply {
            answers: vec!["Latest".into(), "Recovery".into()],
        },
        limits: receipt.limits,
    }
}

#[test]
fn a_lost_receipt_and_a_new_route_keep_one_child_question_and_attributed_result() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (route, address) = owner.route(&pair);
    let assignment = member(&pair, &owner, "Review questions");
    let destination = FleetDestination {
        pair: pair.clone(),
        address,
    };
    let action = FleetRequest::TaskTargets {
        destination: destination.clone(),
    };
    let FleetReply::Received {
        response: FleetReport::Task(report),
        ..
    } = request(&mut origin.person, action)
    else {
        panic!("missing offers")
    };
    let FleetTaskReport::Targets {
        thread,
        capacity,
        targets,
        ..
    } = *report
    else {
        panic!("expected targets")
    };
    assert_eq!(thread, owner.thread);
    assert_eq!(capacity.unwrap().active, 0);
    assert!(targets.iter().any(|target| target.offers(&assignment.work)));
    rejected(
        &mut origin.person,
        contact(&destination, FleetCall::Task(Box::new(FleetTaskCall::Targets {}))),
    );
    let (group, tasks) = origin.start_group("draft", vec![assignment]);
    let task = &tasks[0];
    lose_receipt(&mut origin, task, address, false);
    assert_eq!(origin.tasks()[0]["fleet"]["unconfirmed"], true);
    let db = owner.db();
    wait_until("assigned question waiting at its destination", || {
        db.query_row("SELECT count(*) FROM requests WHERE state='waiting'", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap()
            == 1
    });
    let first = origin.status(task, address, false);
    assert_eq!(first.state, State::Question);
    assert_eq!(first.id.group, group);
    assert_eq!(first.id.origin, pair.local.id);
    assert_eq!(first.id.destination, pair.peer.id);
    let child = &first.child.as_ref().unwrap().thread;
    unrelated_thread(&origin.lever, child);
    let record = resume(&mut owner.person, child);
    assert_eq!(record["parent"]["fleet"]["task"], *task);
    assert_eq!(record["parent"]["fleet"]["machine"]["id"], pair.local.id.0);
    assert_eq!(record["turns"][0]["message"], "Review questions");
    assert_eq!(record["mode"], "read-only+never");
    assert!(!record.to_string().contains("Private parent question"));
    let visible = serde_json::to_string(&first).unwrap();
    for private in ["One detail.", "Private parent", "choice-2", "/tmp"] {
        assert!(!visible.contains(private));
    }
    drop(route);
    let (_route, address) = owner.route(&pair);
    let fresh = origin.status(task, address, false);
    assert_eq!(fresh.child, first.child);
    assert_eq!(fresh.id, first.id);
    let question = fresh.decision.as_ref().unwrap();
    let old = first.decision.as_ref().unwrap();
    assert_eq!(question.ticket.request, old.ticket.request);
    assert_ne!(question.ticket.route, old.ticket.route);
    rejected(&mut origin.person, decide(&first, address));
    let retry = origin.status(task, address, false);
    assert_eq!(retry.decision, fresh.decision);
    let disabled = json!({"disabled":["fixture"]});
    let settings = json!({"op":"set-delegation","expected":{},"delegation":disabled});
    assert_eq!(call(&mut owner.person, settings)["reply"], "ok");
    let held = receipt(request(&mut origin.person, decide(&retry, address)));
    assert_eq!(held.limits.status, DelegateStatus::DelegationOff);
    assert_eq!(held.decision, fresh.decision);
    assert!(held.answered.is_none());
    let settings = json!({"op":"set-delegation","expected":disabled,"delegation":{}});
    assert_eq!(call(&mut owner.person, settings)["reply"], "ok");
    let restored = origin.status(task, address, false);
    assert_eq!(restored.limits.status, DelegateStatus::Available);
    let answer = decide(&restored, address);
    let confirmed = receipt(request(&mut origin.person, answer.clone()));
    assert_eq!(confirmed.answered.as_ref(), Some(&question.ticket));
    rejected(&mut origin.person, answer);
    owner.wait_for("done", 1);
    let done = origin.status(task, address, false);
    assert_eq!(done.child, first.child);
    assert_eq!(done.state, State::Done);
    assert!(done.result.as_deref().unwrap().ends_with("Reviewed."));
    assert_eq!(origin.status(task, address, true), done);
    assert_eq!(resume(&mut origin.person, child)["turns"], json!([]));
    let record = resume(&mut owner.person, child);
    assert_eq!(record["turns"][0]["requests"][0]["state"], "answered");
    assert_eq!(owner.tasks().len(), 1);
    assert_eq!(
        std::fs::read_to_string(owner.directory.0.join("reviews")).unwrap(),
        "Review questions\n"
    );
    assert_eq!(
        resume(&mut owner.person, &owner.thread)["turns"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(!origin.directory.0.join("reviews").exists());
}

#[test]
fn reverse_completion_across_same_named_peers_keeps_partial_results_and_one_report() {
    let mut origin = Machine::new();
    let first = Machine::new();
    let second = Machine::new();
    let a = pair_machines(&origin.lever, &first.lever);
    let b = pair_machines(&origin.lever, &second.lever);
    assert_eq!(a.peer.name, b.peer.name);
    assert_ne!(a.peer.id, b.peer.id);
    let (offline, one) = first.route(&a);
    let (_online, two) = second.route(&b);
    let members = vec![member(&a, &first, "part 1"), member(&b, &second, "part 2")];
    let (group, tasks) = origin.start_group("both", members);
    let mut watcher = handshake(&origin.lever.person);
    resume(&mut watcher, &origin.thread);
    let left = origin.status(&tasks[0], one, false);
    let right = origin.status(&tasks[1], two, false);
    assert_eq!(left.state, State::Working);
    assert_eq!(right.state, State::Working);
    drop(offline);
    rejected(&mut origin.person, sync(&origin.thread, &tasks[0], two, false));
    second.release(2);
    second.wait_for("done", 1);
    let done = origin.status(&tasks[1], two, false);
    assert_eq!(done.result.as_deref(), Some("Finding 2"));
    assert_eq!(origin.status(&tasks[1], two, false), done);
    let history = origin.tasks();
    assert_eq!(history[0]["fleet"]["unconfirmed"], true);
    assert_eq!(history[1]["excerpt"], "Finding 2");
    assert_eq!(
        resume(&mut origin.person, &origin.thread)["turns"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    first.release(1);
    first.wait_for("done", 1);
    let (_back, one) = first.route(&a);
    assert_eq!(
        origin.status(&tasks[0], one, false).result.as_deref(),
        Some("Finding 1")
    );
    let delivered = groups::report(&mut watcher, &origin.thread, 1);
    assert_eq!(delivered.len(), 2);
    for (index, pair) in [&a, &b].into_iter().enumerate() {
        assert_eq!(delivered[index]["group"], group);
        assert_eq!(delivered[index]["id"], tasks[index]);
        assert_eq!(delivered[index]["fleet"]["machine"]["id"], pair.peer.id.0);
        assert_eq!(delivered[index]["answer"], format!("Finding {}", index + 1));
    }
    assert_eq!(origin.status(&tasks[1], two, false), done);
    origin.restart();
    assert_eq!(origin.status(&tasks[0], one, false).child, left.child);
    assert_eq!(origin.status(&tasks[1], two, false).child, right.child);
    assert_eq!(
        resume(&mut origin.person, &origin.thread)["turns"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn a_group_stop_survives_restart_spares_an_independent_child_and_leaves_another_group_running() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (route, address) = owner.route(&pair);
    let (group, tasks) = origin.start_group(
        "two",
        vec![member(&pair, &owner, "wait"), member(&pair, &owner, "part 1")],
    );
    let (_, other) = origin.start_group("other", vec![member(&pair, &owner, "part 2")]);
    let stopped = origin.status(&tasks[0], address, false);
    let detached = origin.status(&tasks[1], address, false);
    let live = origin.status(&other[0], address, false);
    wait_until("three assignments working", || {
        owner.directory.0.join("ready-1").exists()
            && owner.directory.0.join("ready-2").exists()
            && std::fs::read_to_string(owner.directory.0.join("reviews")).is_ok_and(|text| text.lines().count() == 3)
    });
    let home = owner
        .tasks()
        .into_iter()
        .find(|task| task["fleet"]["task"] == tasks[1])
        .unwrap();
    let promoted = call(
        &mut owner.person,
        json!({"op":"promote","thread":home["child"]["thread"],"task":home["id"]}),
    );
    assert_eq!(promoted["reply"], "ok", "{promoted}");
    drop(route);
    let requested = call(
        &mut origin.person,
        json!({"op":"stop-group","thread":origin.thread,"group":group}),
    );
    assert_eq!(requested["reply"], "ok", "{requested}");
    let saved = origin.tasks();
    let rows: Vec<_> = saved.iter().filter(|task| task["group"] == group).collect();
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter().all(|row| row["group_stopped"] == true
            && row["fleet"]["state"] == "stopping"
            && row.get("ended").is_none())
    );
    assert_eq!(owner.tasks().iter().filter(|t| t["state"] == "working").count(), 3);
    origin.restart();
    let (_back, address) = owner.route(&pair);
    lose_receipt(&mut origin, &tasks[0], address, false);
    owner.wait_for("stopped", 1);
    let row = origin.tasks().into_iter().find(|task| task["id"] == tasks[0]).unwrap();
    assert_eq!(row["fleet"]["state"], "stopping");
    assert_eq!(row["fleet"]["unconfirmed"], true);
    let confirmed = origin.status(&tasks[0], address, false);
    assert_eq!(confirmed.state, State::Stopped);
    assert_eq!(confirmed.child, stopped.child);
    let independent = origin.status(&tasks[1], address, false);
    assert!(independent.independent);
    assert_eq!(independent.child, detached.child);
    assert_eq!(independent.state, State::Working);
    let other_live = origin.status(&other[0], address, false);
    assert_eq!(other_live.child, live.child);
    assert_eq!(other_live.state, State::Working);
    owner.release(1);
    owner.release(2);
    owner.wait_for("done", 2);
    assert_eq!(
        origin.status(&tasks[1], address, false).result.as_deref(),
        Some("Finding 1")
    );
    assert_eq!(
        origin.status(&other[0], address, false).result.as_deref(),
        Some("Finding 2")
    );
    let db = origin.db();
    let delivery: String = db
        .query_row("SELECT delivery FROM task_groups WHERE id=?1", [&group], |r| r.get(0))
        .unwrap();
    assert_eq!(delivery, "suppressed");
    assert_eq!(
        resume(&mut origin.person, &origin.thread)["turns"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn a_member_stop_does_not_stop_its_sibling_and_a_stopped_parent_cannot_follow_a_new_pairing() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_route, address) = owner.route(&pair);
    let (_, tasks) = origin.start_group(
        "pair",
        vec![member(&pair, &owner, "wait"), member(&pair, &owner, "wait")],
    );
    lose_receipt(&mut origin, &tasks[0], address, false);
    let second = origin.status(&tasks[1], address, false);
    owner.wait_for("working", 2);
    let row = owner
        .tasks()
        .into_iter()
        .find(|task| task["fleet"]["task"] == tasks[0])
        .unwrap();
    let stopping = origin.status(&tasks[0], address, true);
    assert!(matches!(stopping.state, State::Stopping | State::Stopped));
    assert_eq!(row["child"]["thread"], stopping.child.unwrap().thread);
    owner.wait_for("stopped", 1);
    assert_eq!(origin.status(&tasks[0], address, false).state, State::Stopped);
    assert_eq!(origin.status(&tasks[1], address, false).state, State::Working);
    let stop = call(&mut origin.person, json!({"op":"stop","thread":origin.thread}));
    assert_eq!(stop["reply"], "ok", "{stop}");
    revoke(&owner.lever, &pair.reversed());
    rejected(&mut origin.person, sync(&origin.thread, &tasks[1], address, false));
    revoke(&origin.lever, &pair);
    let renewed = pair_machines(&origin.lever, &owner.lever);
    assert_eq!(renewed.peer, pair.peer);
    assert_ne!(renewed.pairing, pair.pairing);
    let (_new, address) = owner.route(&renewed);
    rejected(&mut origin.person, sync(&origin.thread, &tasks[1], address, false));
    let row = origin.tasks().into_iter().find(|task| task["id"] == tasks[1]).unwrap();
    assert_eq!(row["fleet"]["state"], "stopping");
    assert_eq!(row["fleet"]["unconfirmed"], true);
    assert!(row.get("ended").is_none());
    let child = &second.child.unwrap().thread;
    let record = resume(&mut owner.person, child);
    assert_eq!(record["turns"][0]["state"], "working");
    assert_eq!(
        call(&mut owner.person, json!({"op":"stop","thread":child}))["reply"],
        "ok"
    );
    owner.wait_for("stopped", 2);
    assert_eq!(
        resume(&mut origin.person, &origin.thread)["turns"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn assignment_and_project_routes_on_one_pairing_refuse_each_others_calls() {
    use crowbar_protocol::lever::{LinkedProjectReply, LinkedProjectRequest::Inspect};

    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_accept, address) = owner.route(&pair);
    let destination = FleetDestination {
        pair: pair.clone(),
        address,
    };
    let project = projects::project(&owner.lever, &owner.directory.0.join("Manuscript"), None);
    call(
        &mut owner.person,
        json!({"op":"models","instance":"fixture","cwd":"/tmp"}),
    );
    let (_share, shared) = projects::share(&owner.lever, &pair.reversed(), &project);
    let wrong = projects::ask(
        &origin.lever,
        Inspect {
            destination: destination.clone(),
        },
    )
    .unwrap_err();
    assert!(wrong.contains("does not share a project"), "{wrong}");
    let inspected = projects::ask(
        &origin.lever,
        Inspect {
            destination: shared.clone(),
        },
    )
    .unwrap();
    assert!(matches!(inspected, LinkedProjectReply::Inspected { offer, .. } if offer.place.project == project));
    write(
        &mut origin.person,
        FleetRequest::TaskTargets {
            destination: shared.clone(),
        },
    );
    let targets = read(&mut origin.person).unwrap_err();
    let (_, tasks) = origin.start_group("review", vec![member(&pair, &owner, "wait")]);
    let task = &tasks[0];
    write(&mut origin.person, sync(&origin.thread, task, shared.address, false));
    let send = read(&mut origin.person).unwrap_err();
    assert!(owner.tasks().is_empty());
    assert_eq!(
        resume(&mut owner.person, &owner.thread)["turns"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(origin.tasks()[0]["fleet"]["unconfirmed"], true);
    let offered = request(&mut origin.person, FleetRequest::TaskTargets { destination });
    assert!(
        matches!(&offered, FleetReply::Received { response: FleetReport::Task(report), .. }
        if matches!(report.as_ref(), FleetTaskReport::Targets { targets, .. }
        if targets.iter().any(|target| target.offers(&member(&pair, &owner, "wait").work)))),
        "{offered:?}"
    );
    assert_eq!(origin.status(task, address, false).state, State::Working);
    assert_eq!(owner.tasks().len(), 1);
    for error in [targets, send] {
        assert!(
            error.contains("assignment route") && error.contains("fleet accept"),
            "{error}"
        );
    }
}

#[test]
fn a_question_route_never_accepts_work_and_the_owner_refuses_an_unverified_choice() {
    let mut origin = Machine::new();
    let mut owner = Machine::new();
    let pair = pair_machines(&origin.lever, &owner.lever);
    let (_questions, questions) = route(&owner.lever, &pair.reversed(), &owner.thread);
    let (_work, address) = owner.route(&pair);
    let mut choice = member(&pair, &owner, "Private review");
    choice.work.access = DelegateAccess::Parent;
    let action = FleetRequest::Assign {
        thread: origin.thread.clone(),
        turn: 1,
        key: "parent".into(),
        purpose: None,
        assignments: vec![choice.clone()],
    };
    rejected(&mut origin.person, action);
    choice.work.access = DelegateAccess::Commands;
    let mut mismatch = choice.clone();
    mismatch.work.model = "missing".into();
    let mut unavailable = choice.clone();
    unavailable.work.access = DelegateAccess::CommandsWithScratch;
    let (_, tasks) = origin.start_group("choices", vec![mismatch, unavailable, choice]);
    rejected(
        &mut origin.person,
        sync(&origin.thread, &tasks[0], questions.address, false),
    );
    assert!(owner.tasks().is_empty());
    for task in &tasks[..2] {
        let denied = origin.status(task, address, false);
        assert_eq!(denied.state, State::Refused);
        assert!(denied.child.is_none());
        assert_eq!(origin.status(task, address, false), denied);
    }
    let cancelled = origin.status(&tasks[2], address, true);
    assert_eq!(cancelled.state, State::Stopped);
    assert!(cancelled.child.is_none());
    assert_eq!(origin.status(&tasks[2], address, false), cancelled);
    assert!(owner.tasks().is_empty());
    assert!(!owner.directory.0.join("reviews").exists());
    assert!(!origin.directory.0.join("reviews").exists());
}
