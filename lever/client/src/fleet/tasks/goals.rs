use super::{
    Connection, Contact, DelegateAccess, Ended, FleetAssignment, FleetReply, FleetReport, FleetTaskReport, FleetWork,
    SocketAddr, contact, identity, io, limits, options, plain, show,
};
use crate::render::refused;
use crowbar_protocol::lever::{
    ClientRequest, FleetGoal, GOAL_VERSION, LinkedGoalTask, LinkedProject, LinkedProjectRequest,
    MAX_PAIRED_BRIEF_BYTES, ProjectGoals, Reply,
};

#[derive(Debug, PartialEq)]
pub(crate) struct Choice {
    address: SocketAddr,
    send: Option<Send>,
}

#[derive(Debug, PartialEq)]
struct Send {
    target: String,
    goal: String,
    revision: u64,
    key: String,
    work: FleetWork,
}

pub(in crate::fleet) fn parse(action: &str, args: &[&str]) -> Result<Choice, String> {
    let invalid = "Use fleet goal-targets LOCAL ID IP:PORT first. Check fleet --help for the assignment arguments.";
    let [address, rest @ ..] = args else {
        return Err(invalid.into());
    };
    let address = address
        .parse()
        .map_err(|_| "Use the IP address and port shown by fleet accept.")?;
    let send = match (action, rest) {
        ("goal-targets", []) => None,
        ("assign-goal", [target, goal, revision, key, instance, model, effort, access, brief])
            if target.len() == 64 && target.bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            if brief.len() > MAX_PAIRED_BRIEF_BYTES {
                return Err("Shorten the brief to 24 KiB or less for a linked assignment.".into());
            }
            Some(Send {
                target: (*target).into(),
                goal: (*goal).into(),
                key: (*key).into(),
                revision: revision
                    .parse()
                    .ok()
                    .filter(|n| (1..=i64::MAX as u64).contains(n))
                    .ok_or("Use the current goal revision.")?,
                work: FleetWork {
                    instance: (*instance).into(),
                    model: (*model).into(),
                    effort: (*effort).into(),
                    access: DelegateAccess::parse(access)
                        .filter(|a| a.limited())
                        .ok_or("Use read-only access from fleet goal-targets.")?,
                    brief: (*brief).into(),
                    purpose: None,
                    done_when: None,
                    stop_when: None,
                },
            })
        }
        _ => return Err(invalid.into()),
    };
    Ok(Choice { address, send })
}

pub(super) fn request(lever: &mut Connection, operation: LinkedGoalTask) -> io::Result<Option<FleetReply>> {
    let action = LinkedProjectRequest::GoalTask {
        operation: Box::new(operation),
    };
    let reply = lever.request(&ClientRequest::LinkedProject(Box::new(action)))?;
    if let Reply::Fleet(answer) = reply {
        return Ok(Some(*answer));
    }
    if refused(&reply).is_none() {
        eprintln!("Lever could not verify the linked assignment. Check the project and the assignment route.");
    }
    Ok(None)
}

fn source(lever: &mut Connection, local: &str, send: &Send) -> io::Result<Option<(String, u64)>> {
    let Some((project, Some(parent))) = crate::talk::project::resolve(lever, local)? else {
        return Ok(None);
    };
    if project.id != local {
        return Ok(None);
    }
    let query = ProjectGoals {
        version: GOAL_VERSION,
        project: project.id,
        thread: parent.thread.clone(),
        goal: Some(send.goal.clone()),
        source_turn: None,
        after: None,
        request: None,
    };
    let reply = lever.request(&ClientRequest::ProjectGoals(query))?;
    if let Reply::ProjectGoals(page) = &reply
        && page.version == GOAL_VERSION
        && page.project == local
        && page.thread == parent.thread
        && page.goal.as_ref() == Some(&send.goal)
        && let Some(row) = page.goals.first().filter(|row| row.goal == send.goal)
    {
        return Ok(Some((parent.thread, row.turn)));
    }
    refused(&reply);
    Ok(None)
}

pub(in crate::fleet) fn execute(lever: &mut Connection, link: &LinkedProject, choice: &Choice) -> io::Result<Ended> {
    let address = choice.address;
    let action = LinkedGoalTask::Targets {
        link: Box::new(link.clone()),
        address,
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
        linked: Some(target),
        capacity,
        targets,
    } = *report
    else {
        return Ok(Ended::Failed);
    };
    if destination.pair != link.destination.pair || destination.address != address || target.place != link.place {
        eprintln!("The machine or folder changed. Check the saved link.");
        return Ok(Ended::Refused);
    }
    show(&destination.pair);
    println!("Thread  {} on {}", plain(&thread), identity(&destination.pair.peer));
    println!("{}", plain(&target.place.location(target.copy.as_ref())));
    limits(capacity);
    let Some(send) = &choice.send else {
        println!("Target  {}", plain(&target.id));
        options(targets);
        return Ok(Ended::Done);
    };
    if target.id != send.target || capacity.is_none() || !targets.iter().any(|t| t.offers(&send.work)) {
        eprintln!("The destination or limits changed. Check project LOCAL --status before trying again.");
        return Ok(Ended::Refused);
    }
    let Some((parent, turn)) = source(lever, &link.local, send)? else {
        eprintln!("Open the project conversation and check the goal with project LOCAL --status.");
        return Ok(Ended::Refused);
    };
    let goal = FleetGoal {
        project: link.local.clone(),
        goal: send.goal.clone(),
        revision: send.revision,
        place: target.place,
        copy: target.copy,
    };
    let assignment = FleetAssignment {
        pair: destination.pair,
        thread,
        work: send.work.clone(),
        goal: Some(Box::new(goal)),
    };
    let action = LinkedGoalTask::Assign {
        thread: parent.clone(),
        turn,
        key: send.key.clone(),
        assignment: Box::new(assignment),
    };
    let Some(FleetReply::Assigned {
        thread,
        turn: number,
        key,
        group,
        tasks,
    }) = request(lever, action)?
    else {
        return Ok(Ended::Failed);
    };
    if thread != parent || number != turn || key != send.key || tasks.len() != 1 {
        eprintln!("Check the saved assignment in the project conversation.");
        return Ok(Ended::Failed);
    }
    println!("Group {} in {} turn {turn}", plain(&group), plain(&thread));
    println!("Task {} on {}", plain(&tasks[0]), plain(&link.place.owner.0));
    contact(lever, &parent, &tasks[0], address, Contact::SendGoal)
}
