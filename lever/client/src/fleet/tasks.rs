pub(super) mod goals;

use super::{Connection, Ended, answer, identity, io, machine_id, plain, request, show};
use crowbar_protocol::lever::{
    DelegateAccess, DelegateCapacity, DelegateStatus, FleetAnswer, FleetAssignment, FleetDestination, FleetPair,
    FleetReply, FleetReport, FleetRequest, FleetTarget, FleetTaskReceipt, FleetTaskReport, FleetTaskState, FleetTicket,
    FleetWork, LinkedGoalTask, MachineId,
};
use std::net::SocketAddr;

#[derive(Debug, PartialEq)]
pub(crate) struct Member {
    machine: MachineId,
    address: SocketAddr,
    thread: String,
    work: FleetWork,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Command {
    Assign(String, u64, String, Vec<Member>),
    Contact(Contact, String, String, SocketAddr),
    Close(String, String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Contact {
    SendGoal,
    Sync,
    Receipt,
    Stop,
    Decide,
}

pub(super) fn parse(words: &[&str]) -> Result<Command, String> {
    let address = |at: &str| at.parse().map_err(|_| "Use an IP address and port.".to_owned());
    if words.iter().any(|word| word.trim().is_empty()) {
        return Err("Give every argument a value.".into());
    }
    match words {
        ["assign", thread, turn, key, rest @ ..] if matches!(rest.len(), 8 | 16 | 24) => {
            let turn = turn
                .parse::<u64>()
                .ok()
                .filter(|turn| *turn > 0)
                .ok_or("Choose an existing parent turn.")?;
            let mut members = Vec::new();
            for [id, at, owner, instance, model, effort, access, brief] in rest.as_chunks::<8>().0 {
                let access = DelegateAccess::parse(access)
                    .filter(|a| a.limited())
                    .ok_or("Choose read-only access from fleet targets.")?;
                members.push(Member {
                    machine: machine_id(id)?,
                    address: address(at)?,
                    thread: (*owner).into(),
                    work: FleetWork {
                        instance: (*instance).into(),
                        model: (*model).into(),
                        effort: (*effort).into(),
                        brief: (*brief).into(),
                        access,
                        purpose: None,
                        done_when: None,
                        stop_when: None,
                    },
                });
            }
            Ok(Command::Assign((*thread).into(), turn, (*key).into(), members))
        }
        ["close", thread, task] => Ok(Command::Close((*thread).into(), (*task).into())),
        [action, thread, task, at] => {
            let operation = match *action {
                "sync" => Contact::Sync,
                "receipt" => Contact::Receipt,
                "stop" => Contact::Stop,
                "decide" => Contact::Decide,
                _ => return Err("Check the assignment arguments with crowbar-agent fleet --help.".into()),
            };
            Ok(Command::Contact(
                operation,
                (*thread).into(),
                (*task).into(),
                address(at)?,
            ))
        }
        _ => Err("Check the assignment arguments with crowbar-agent fleet --help.".into()),
    }
}

pub(super) fn accept(lever: &mut Connection, pair: FleetPair, thread: &str, listen: SocketAddr) -> io::Result<Ended> {
    let action = FleetRequest::AcceptTasks {
        pair: pair.clone(),
        thread: thread.into(),
        listen,
    };
    let Some(FleetReply::AcceptingTasks {
        pair: other,
        thread: owner,
        address,
    }) = request(lever, action)?
    else {
        return Ok(Ended::Failed);
    };
    if other != pair || owner != thread {
        eprintln!("The machine or thread changed. Route cancelled.");
        return Ok(Ended::Refused);
    }
    eprintln!(
        "Accepting read-only assignments in thread {} at {address}.",
        thread.escape_debug()
    );
    eprintln!(
        "This peer can start work, read its results, answer ordinary questions and request Stop. Ctrl+C closes the route."
    );
    request(lever, FleetRequest::Wait {})?;
    Ok(Ended::Failed)
}

fn limits(capacity: Option<DelegateCapacity>) {
    let Some(capacity) = capacity else {
        eprintln!("The destination could not confirm its capacity.");
        return;
    };
    eprintln!(
        "Destination has {} of {} places in use, {} available.",
        capacity.active, capacity.limit, capacity.available
    );
    if let Some(depth) = capacity.depth {
        eprintln!("Delegation level {} of {}.", depth.level, depth.levels);
    }
    if let Some(branch) = capacity.branch {
        eprintln!("Branch has {} of {} places in use.", branch.active, branch.limit);
    }
    if let Some(project) = capacity.project {
        eprintln!(
            "Project has {} of {} places in use, {} queued.",
            project.active, project.limit, project.queued
        );
    }
}

fn check_targets(lever: &mut Connection, selected: &FleetDestination, choice: Option<&Member>) -> io::Result<Ended> {
    let action = FleetRequest::TaskTargets {
        destination: selected.clone(),
    };
    let Some(FleetReply::Received {
        destination,
        response: FleetReport::Task(report),
    }) = request(lever, action)?
    else {
        return Ok(Ended::Failed);
    };
    let FleetTaskReport::Targets {
        thread,
        capacity,
        targets,
        ..
    } = *report
    else {
        return Ok(Ended::Failed);
    };
    if &destination != selected || choice.is_some_and(|member| member.thread != thread) {
        eprintln!("This route belongs to another machine or thread. Nothing sent.");
        return Ok(Ended::Refused);
    }
    eprintln!(
        "Verified thread {} on {}.",
        thread.escape_debug(),
        identity(&destination.pair.peer)
    );
    limits(capacity);
    if let Some(member) = choice {
        if capacity.is_none() || !targets.iter().any(|target| target.offers(&member.work)) {
            eprintln!(
                "This destination cannot verify the selected harness, Model, effort and access. Check fleet targets."
            );
            return Ok(Ended::Refused);
        }
    } else {
        options(targets);
    }
    Ok(Ended::Done)
}

fn options(targets: Vec<FleetTarget>) {
    if targets.is_empty() {
        println!("No verified read-only targets. Check the thread and Lever Settings on that machine.");
    } else {
        for target in targets {
            for model in target.models {
                for effort in model.efforts.into_iter().flatten() {
                    for access in &target.access {
                        println!(
                            "{}  {}  {}  {}  {}",
                            target.instance.escape_debug(),
                            model.id.escape_debug(),
                            effort.escape_debug(),
                            access.id(),
                            access.description()
                        );
                    }
                }
            }
        }
    }
}

pub(super) fn targets(lever: &mut Connection, selected: FleetDestination) -> io::Result<Ended> {
    check_targets(lever, &selected, None)
}

pub(super) fn execute(lever: &mut Connection, command: &Command) -> io::Result<Ended> {
    match command {
        Command::Assign(thread, turn, key, members) => assign(lever, thread, *turn, key, members),
        Command::Close(thread, task) => {
            let action = FleetRequest::CloseTask {
                thread: thread.clone(),
                task: task.clone(),
            };
            if matches!(request(lever, action)?, Some(FleetReply::ClosedTask { thread: parent, task: member })
                if &parent == thread && &member == task)
            {
                println!("{} · Outcome unknown", task.escape_debug());
                eprintln!("The local wait ended. No Stop was sent. Work may still be running on the assigned machine.");
                return Ok(Ended::Done);
            }
            Ok(Ended::Refused)
        }
        Command::Contact(operation, thread, task, address) => contact(lever, thread, task, *address, *operation),
    }
}

fn assign(lever: &mut Connection, thread: &str, turn: u64, key: &str, members: &[Member]) -> io::Result<Ended> {
    let Some(FleetReply::List { local, pairs }) = request(lever, FleetRequest::List {})? else {
        return Ok(Ended::Failed);
    };
    let mut assignments = Vec::new();
    for member in members {
        let Some(pair) = pairs
            .iter()
            .find(|pair| Some(&pair.local) == local.as_ref() && pair.peer.id == member.machine)
        else {
            eprintln!("That machine is not paired here. Check fleet list.");
            return Ok(Ended::Refused);
        };
        show(pair);
        let selected = FleetDestination {
            pair: pair.clone(),
            address: member.address,
        };
        let ended = check_targets(lever, &selected, Some(member))?;
        if ended != Ended::Done {
            return Ok(ended);
        }
        assignments.push(FleetAssignment {
            goal: None,
            pair: pair.clone(),
            thread: member.thread.clone(),
            work: member.work.clone(),
        });
    }
    let action = FleetRequest::Assign {
        thread: thread.into(),
        turn,
        key: key.into(),
        purpose: None,
        assignments,
    };
    let Some(FleetReply::Assigned {
        thread: parent,
        turn: number,
        key: saved,
        group,
        tasks,
    }) = request(lever, action)?
    else {
        return Ok(Ended::Failed);
    };
    if parent != thread || number != turn || saved != key || tasks.len() != members.len() {
        eprintln!("The saved group did not match this request. Check the parent thread.");
        return Ok(Ended::Failed);
    }
    println!(
        "Group {} in {} turn {turn}",
        group.escape_debug(),
        thread.escape_debug()
    );
    for (task, member) in tasks.iter().zip(members) {
        println!("Task {} on {}", task.escape_debug(), member.machine.0.escape_debug());
    }
    let mut result = Ended::Done;
    for (task, member) in tasks.iter().zip(members) {
        let ended = contact(lever, thread, task, member.address, Contact::Sync)?;
        if ended != Ended::Done {
            result = ended;
        }
    }
    Ok(result)
}

pub(crate) fn goal_delivery_advice(thread: &str, task: &str) -> String {
    let parent = plain(thread);
    let task = plain(task);
    format!(
        "  crowbar-agent fleet receipt {parent} {task} IP:PORT\n  Retrying delivery may start the saved assignment if it never arrived.\n  crowbar-agent fleet sync {parent} {task} IP:PORT"
    )
}

impl Contact {
    fn unconfirmed(self, thread: &str, task: &str) {
        match self {
            Self::SendGoal => {
                eprintln!("Assignment unconfirmed. Check the receipt on the same machine first.");
                eprintln!("{}", goal_delivery_advice(thread, task));
            }
            Self::Receipt => eprintln!("Could not check the receipt. No assignment or Stop was sent."),
            Self::Decide => eprintln!("Could not check the question. No assignment or answer was sent."),
            Self::Stop | Self::Sync => {
                let action = if self == Self::Stop { "Stop" } else { "Assignment" };
                eprintln!(
                    "{action} unconfirmed. For an open assignment use fleet sync {} {} IP:PORT with the same machine.",
                    thread.escape_debug(),
                    task.escape_debug()
                );
            }
        }
    }
}

fn contact(
    lever: &mut Connection,
    thread: &str,
    task: &str,
    address: SocketAddr,
    operation: Contact,
) -> io::Result<Ended> {
    let reply = match operation {
        Contact::SendGoal => goals::request(
            lever,
            LinkedGoalTask::Sync {
                thread: thread.into(),
                task: task.into(),
                address,
            },
        ),
        Contact::Receipt => goals::request(
            lever,
            LinkedGoalTask::Status {
                thread: thread.into(),
                task: task.into(),
                address,
            },
        ),
        Contact::Decide => request(
            lever,
            FleetRequest::TaskQuestion {
                thread: thread.into(),
                task: task.into(),
                address,
            },
        ),
        Contact::Stop | Contact::Sync => request(
            lever,
            FleetRequest::SyncTask {
                thread: thread.into(),
                task: task.into(),
                address,
                stop: operation == Contact::Stop,
            },
        ),
    }
    .inspect_err(|_| operation.unconfirmed(thread, task))?;
    if let Some(FleetReply::StoppedBeforeSending { pair, receipt }) = &reply {
        if operation == Contact::Receipt
            || receipt.id.parent != thread
            || receipt.id.task != task
            || !receipt.matches(&receipt.id, pair)
            || receipt.state != FleetTaskState::Stopped
            || receipt.child.is_some()
        {
            return Ok(Ended::Failed);
        }
        println!("{} · Stopped before sending", task.escape_debug());
        return Ok(Ended::Done);
    }
    let Some(FleetReply::Received {
        destination,
        response: FleetReport::Task(report),
    }) = reply
    else {
        operation.unconfirmed(thread, task);
        return Ok(Ended::Failed);
    };
    let FleetTaskReport::Receipt(receipt) = *report else {
        return Ok(Ended::Failed);
    };
    if destination.address != address
        || matches!(operation, Contact::Receipt | Contact::SendGoal) && receipt.id.goal.is_none()
        || receipt.id.parent != thread
        || receipt.id.task != task
        || !receipt.matches(&receipt.id, &destination.pair)
    {
        eprintln!("This receipt does not match the saved assignment.");
        return Ok(Ended::Failed);
    }
    show(&destination.pair);
    let child = receipt.child.as_ref().map_or_else(String::new, |c| {
        format!(" · child {} turn {}", c.thread.escape_debug(), c.turn)
    });
    println!(
        "{} · {}{child} · {}",
        task.escape_debug(),
        receipt.id.group.escape_debug(),
        receipt.state.label()
    );
    if let Some(goal) = &receipt.id.goal {
        println!(
            "Goal {} · revision {} · {} on {}",
            plain(&goal.goal),
            goal.revision,
            plain(&goal.location()),
            identity(&destination.pair.peer)
        );
        if let Some(check) = receipt.check {
            println!(
                "{} on {}. No local check.",
                check.label(),
                identity(&destination.pair.peer)
            );
        } else if receipt.state == FleetTaskState::Done && receipt.notice.is_none() {
            println!("No test command confirmed for this assignment.");
        }
        if receipt.state == FleetTaskState::LocalDecision {
            eprintln!("Answer on the assigned machine. A reply here cannot approve this request.");
        }
    }
    if receipt.independent {
        eprintln!("This thread is independent. It can only be controlled on its own machine.");
    }
    eprintln!("Destination target is {}.", receipt.limits.status.label());
    limits(receipt.limits.capacity);
    if let Some(text) = &receipt.result {
        println!("{}", plain(text));
    }
    if operation == Contact::Decide {
        let Some(question) = receipt.decision.as_deref() else {
            eprintln!("No ordinary question is available for this assignment.");
            return Ok(Ended::Refused);
        };
        if receipt.limits.status != DelegateStatus::Available {
            eprintln!("The question is still waiting. Check the destination’s limits before answering.");
            return Ok(Ended::Refused);
        }
        return answer(lever, &destination, question.clone(), Some(&receipt));
    }
    if operation == Contact::Stop && !receipt.state.ended() {
        if receipt.independent {
            return Ok(Ended::Refused);
        }
        eprintln!("Stop is unconfirmed. Check again with fleet sync.");
    }
    Ok(match receipt.state {
        FleetTaskState::Refused => Ended::Refused,
        FleetTaskState::Unconfirmed | FleetTaskState::Failed | FleetTaskState::Interrupted => Ended::Failed,
        _ => Ended::Done,
    })
}

pub(super) fn send_answer(
    lever: &mut Connection,
    destination: &FleetDestination,
    receipt: &FleetTaskReceipt,
    ticket: FleetTicket,
    answer: FleetAnswer,
) -> io::Result<Ended> {
    let action = FleetRequest::AnswerTask {
        thread: receipt.id.parent.clone(),
        task: receipt.id.task.clone(),
        address: destination.address,
        ticket: Box::new(ticket.clone()),
        answer,
        limits: receipt.limits,
    };
    if let Some(FleetReply::Received {
        destination: got,
        response: FleetReport::Task(report),
    }) = request(lever, action)?
        && got == *destination
        && let FleetTaskReport::Receipt(updated) = *report
        && updated.matches(&receipt.id, &destination.pair)
        && updated.child == receipt.child
    {
        if updated.answered.as_ref() == Some(&ticket) {
            eprintln!(
                "Answer received by {} for thread {}.",
                identity(&destination.pair.peer),
                ticket.thread.escape_debug()
            );
            return Ok(Ended::Done);
        }
        eprintln!("The request or limits changed. Check the assignment again before answering.");
        limits(updated.limits.capacity);
        return Ok(Ended::Refused);
    }
    eprintln!("Answer unconfirmed. Check the request on its own machine before trying again.");
    Ok(Ended::Failed)
}
