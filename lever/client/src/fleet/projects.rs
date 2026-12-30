use super::{Connection, Ended, identity, io, plain, refused, show};
use crowbar_protocol::lever::{
    ClientRequest, FleetDestination, FleetPair, FleetReply, FleetRequest, LinkedProject, LinkedProjectReply as Answer,
    LinkedProjectRequest as Request, LinkedThread, MachineId, OwnedThread, ProjectOffer, ProjectPlace, ProjectReport,
    ProjectStart, ProjectVisit, Reply, ThreadState,
};
use std::net::SocketAddr;

#[derive(Debug, PartialEq)]
pub(crate) enum Action {
    List(Option<String>),
    Save(super::preferences::Save),
    Share(MachineId, String, SocketAddr),
    Inspect(MachineId, SocketAddr),
    Link(String, MachineId, SocketAddr, String),
    Saved(String, MachineId, Visit),
}

#[derive(Debug, PartialEq)]
pub(crate) enum Visit {
    Goal(Box<super::tasks::goals::Choice>),
    Unlink,
    Use(String, bool),
    Threads(String),
    Open(String, Option<u64>),
    Launch(String, String, bool),
    Reply(String, String, String),
    Resolve(String),
    Stop(String, u64),
}

pub(super) fn parse(words: &[&str]) -> Result<Action, String> {
    let bad = || "Check the fleet action and its arguments. Enter the code only at the hidden prompt.".to_string();
    let peer = |id: &str| {
        if id.len() == 43
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            Ok(MachineId(id.to_owned()))
        } else {
            Err("Use the full public ID from crowbar-agent fleet list.".to_owned())
        }
    };
    let address = |text: &str| text.parse::<SocketAddr>().map_err(|_| "Use an IP address and port.");
    let number = |text: &str| text.parse::<u64>().ok().filter(|n| *n > 0).ok_or_else(bad);
    if words.iter().any(|part| part.trim().is_empty()) {
        return Err(bad());
    }
    match words {
        ["save-project", local, rest @ ..] => super::preferences::parse(local, rest).map(Action::Save),
        ["links"] => Ok(Action::List(None)),
        ["links", local] => Ok(Action::List(Some((*local).into()))),
        ["share-project", id, project, bind] => Ok(Action::Share(peer(id)?, (*project).into(), address(bind)?)),
        ["inspect", id, at] => Ok(Action::Inspect(peer(id)?, address(at)?)),
        ["link", local, id, at, project] => Ok(Action::Link(
            (*local).into(),
            peer(id)?,
            address(at)?,
            (*project).into(),
        )),
        [action, local, id, rest @ ..] => {
            let operation = match (*action, rest) {
                ("use-project", [revision] | [revision, "--from-local"])
                    if crowbar_protocol::lever::is_definition_revision(revision) =>
                {
                    Visit::Use((*revision).into(), rest.len() == 2)
                }
                ("goal-targets" | "assign-goal", _) => Visit::Goal(Box::new(super::tasks::goals::parse(action, rest)?)),
                ("unlink", []) => Visit::Unlink,
                ("threads", []) => Visit::Threads(String::new()),
                ("threads", [query]) => Visit::Threads((*query).into()),
                ("open", [thread]) => Visit::Open((*thread).into(), None),
                ("open", [thread, before]) => Visit::Open((*thread).into(), Some(number(before)?)),
                ("launch", [key, text]) => Visit::Launch((*key).into(), (*text).into(), false),
                ("launch", [key, text, "--require-images"]) => Visit::Launch((*key).into(), (*text).into(), true),
                ("reply", [thread, key, text]) => Visit::Reply((*thread).into(), (*key).into(), (*text).into()),
                ("resolve", [key]) => Visit::Resolve((*key).into()),
                ("stop", [thread, turn]) => Visit::Stop((*thread).into(), number(turn)?),
                _ => return Err(bad()),
            };
            Ok(Action::Saved((*local).into(), peer(id)?, operation))
        }
        _ => Err(bad()),
    }
}

pub(super) fn request(lever: &mut Connection, request: Request) -> io::Result<Option<Answer>> {
    let reply = lever.request(&ClientRequest::LinkedProject(Box::new(request)))?;
    match reply {
        Reply::LinkedProject(answer) => Ok(Some(*answer)),
        _ => {
            if refused(&reply).is_none() {
                eprintln!("Lever could not verify the linked project.");
            }
            Ok(None)
        }
    }
}

fn place(name: &str, place: &ProjectPlace) {
    println!(
        "Project       {}  {}",
        name.escape_debug(),
        place.project.escape_debug()
    );
    println!("Folder        {}", place.folder.escape_debug());
    println!("Folder ID     {}", place.identity.escape_debug());
}

fn choices(start: &ProjectStart) {
    let label = |value: &Option<String>| value.as_deref().unwrap_or("owner’s default").escape_debug().to_string();
    println!(
        "Harness       {}  Model  {}  Effort  {}  Access  {}",
        label(&start.instance),
        label(&start.model),
        label(&start.effort),
        label(&start.mode)
    );
    for (name, enabled) in &start.switches {
        let state = if *enabled { "on" } else { "off" };
        println!("Switch        {}  {state}", name.escape_debug());
    }
}

fn summary(thread: &LinkedThread) {
    println!(
        "Thread {}  {}  {}{}",
        thread.target.thread.escape_debug(),
        thread.state.as_str().escape_debug(),
        thread.title.escape_debug(),
        if thread.waiting {
            "  •  Answer on the owning machine"
        } else {
            ""
        }
    );
    if let Some(number) = thread.turn {
        println!("Turn {number}");
    }
    choices(&thread.start);
}

fn saved(link: &LinkedProject, paired: bool) {
    println!("This machine  {}", link.local.escape_debug());
    println!(
        "Owner         {}  {}{}",
        identity(&link.destination.pair.peer),
        link.destination.address,
        if paired { "" } else { "  •  Pairing unavailable" }
    );
    place(&link.name, &link.place);
}

fn share(lever: &mut Connection, pair: FleetPair, project: &str, listen: SocketAddr) -> io::Result<Ended> {
    let request = FleetRequest::ShareProject {
        pair: pair.clone(),
        project: project.into(),
        listen,
    };
    let Some(FleetReply::SharingProject {
        pair: selected,
        project: shared,
        address,
    }) = super::request(lever, request)?
    else {
        return Ok(Ended::Failed);
    };
    if pair != selected || shared != project {
        eprintln!("The machine or folder changed. Sharing cancelled.");
        return Ok(Ended::Refused);
    }
    eprintln!(
        "Sharing project {} at {address}. This peer can read threads, start work, reply and stop a turn in this folder.",
        project.escape_debug()
    );
    eprintln!("Ctrl+C closes this route. Accepted work stays here.");
    super::request(lever, FleetRequest::Wait {})?;
    Ok(Ended::Failed)
}

fn inspect(lever: &mut Connection, destination: &FleetDestination) -> io::Result<Option<ProjectOffer>> {
    let Some(Answer::Inspected { offer, suggestions }) = request(
        lever,
        Request::Inspect {
            destination: destination.clone(),
        },
    )?
    else {
        return Ok(None);
    };
    if offer.place.owner != destination.pair.peer.id {
        eprintln!("The owning machine changed. Check the pairing.");
        return Ok(None);
    }
    place(&offer.name, &offer.place);
    choices(&offer.start);
    for local in suggestions {
        println!("Matching repository here  {}", local.escape_debug());
    }
    Ok(Some(offer))
}

pub(super) fn execute(lever: &mut Connection, action: &Action) -> io::Result<Ended> {
    if let Action::Save(save) = action {
        return super::preferences::save(lever, save);
    }
    let local = match action {
        Action::Saved(local, ..) => Some(local.clone()),
        Action::List(local) => local.clone(),
        _ => None,
    };
    let Some(Answer::Links { links, pairs }) = request(lever, Request::Links { local })? else {
        return Ok(Ended::Failed);
    };
    let id = match action {
        Action::Save(_) => return Ok(Ended::Refused),
        Action::List(_) => {
            if links.is_empty() {
                println!("No linked projects. Inspect a project shared by a paired machine.");
            }
            for link in links {
                saved(&link, pairs.contains(&link.destination.pair));
            }
            return Ok(Ended::Done);
        }
        Action::Saved(local, id, operation) => {
            let Some(link) = links
                .into_iter()
                .find(|link| link.local == *local && link.place.owner == *id && link.destination.pair.peer.id == *id)
            else {
                eprintln!("No saved link to this machine. Use crowbar-agent fleet links.");
                return Ok(Ended::Refused);
            };
            let paired = pairs.contains(&link.destination.pair);
            saved(&link, paired);
            if *operation == Visit::Unlink {
                let answer = request(lever, Request::Unlink { link: link.clone() })?;
                if !matches!(answer,Some(Answer::Unlinked {link:removed}) if removed==link) {
                    return Ok(Ended::Failed);
                }
                println!("Unlinked. The projects and their threads stay on their own machines.");
                return Ok(Ended::Done);
            }
            if !paired {
                eprintln!("The pairing changed. Results are incomplete. Check this link on both machines.");
                return Ok(Ended::Refused);
            }
            return run(lever, &link, operation);
        }
        Action::Share(id, ..) | Action::Inspect(id, _) | Action::Link(_, id, ..) => id,
    };
    let Some(pair) = pairs.into_iter().find(|pair| pair.peer.id == *id) else {
        eprintln!("That machine is not paired here. Check crowbar-agent fleet list.");
        return Ok(Ended::Refused);
    };
    show(&pair);
    let address = match action {
        Action::Share(_, project, listen) => return share(lever, pair, project, *listen),
        Action::Inspect(_, address) | Action::Link(_, _, address, _) => *address,
        _ => return Ok(Ended::Refused),
    };
    let destination = FleetDestination { pair, address };
    let Some(offer) = inspect(lever, &destination)? else {
        return Ok(Ended::Failed);
    };
    if let Action::Link(local, _, _, project) = action {
        if offer.place.project != *project {
            eprintln!("The machine shared a different project. Check its ID before linking.");
            return Ok(Ended::Refused);
        }
        let question = format!(
            "Link local project {} to {} on {}?",
            local.escape_debug(),
            offer.place.folder.escape_debug(),
            destination.pair.peer.name.escape_debug()
        );
        lever.start_terminal_choice()?;
        if let Some(ended) = super::confirm(lever, &question, None)? {
            return Ok(ended);
        }
        let action = Request::Link {
            local: local.clone(),
            destination: destination.clone(),
            place: offer.place.clone(),
        };
        if !matches!(request(lever,action)?,Some(Answer::Linked {link}) if link.local==*local && link.destination==destination && link.place==offer.place)
        {
            return Ok(Ended::Failed);
        }
        println!(
            "Linked to {} here. Files and thread history stay on their own machines.",
            local.escape_debug()
        );
    }
    Ok(Ended::Done)
}

fn receipt_command(link: &LinkedProject, key: &str) {
    eprintln!(
        "Check the receipt with crowbar-agent fleet resolve {} {} {}",
        link.local.escape_debug(),
        link.place.owner.0.escape_debug(),
        key.escape_debug()
    );
}

fn visit(lever: &mut Connection, link: &LinkedProject, operation: ProjectVisit) -> io::Result<Option<ProjectReport>> {
    if !operation.valid_at(&link.place) {
        eprintln!(
            "Check the thread, message or key. Use up to 128 letters, digits, dots, hyphens or underscores for a key."
        );
        return Ok(None);
    }
    let action = Request::Visit {
        link: link.clone(),
        operation: Box::new(operation.clone()),
    };
    let result = request(lever, action).inspect_err(|_| {
        if let Some(key) = operation.key() {
            eprintln!("No answer from Lever. The owner may still be processing the message.");
            receipt_command(link, key);
        }
    })?;
    let Some(Answer::Visited {
        link: verified,
        response,
    }) = result
    else {
        return Ok(None);
    };
    if verified != *link || !operation.accepts(&link.place, &response) {
        eprintln!("The destination or receipt changed. Check the original machine.");
        return Ok(None);
    }
    if let ProjectReport::Unavailable { reason } = *response {
        eprintln!("{}", plain(&reason));
        if let Some(key) = operation.key() {
            receipt_command(link, key);
        }
        return Ok(None);
    }
    Ok(Some(*response))
}

fn run(lever: &mut Connection, link: &LinkedProject, action: &Visit) -> io::Result<Ended> {
    let owner = &link.place.owner.0;
    let target = |id: &String| OwnedThread {
        place: link.place.clone(),
        thread: id.clone(),
    };
    let operation = match action {
        Visit::Use(revision, from_local) => return super::preferences::apply(lever, link, revision, *from_local),
        Visit::Goal(choice) => return super::tasks::goals::execute(lever, link, choice),
        Visit::Unlink => return Ok(Ended::Refused),
        Visit::Threads(query) => {
            let mut offset = 0;
            loop {
                let operation = ProjectVisit::Threads {
                    query: query.clone(),
                    offset,
                };
                let Some(ProjectReport::Threads { start, threads, next }) = visit(lever, link, operation)? else {
                    return Ok(Ended::Refused);
                };
                if offset == 0 {
                    choices(&start);
                    if threads.is_empty() && next.is_none() {
                        println!("No matching threads in this shared folder.");
                    }
                }
                for thread in threads {
                    summary(&thread);
                }
                let Some(more) = next else { return Ok(Ended::Done) };
                offset = more;
            }
        }
        Visit::Open(thread, before) => ProjectVisit::Open {
            target: target(thread),
            before: *before,
        },
        Visit::Stop(thread, turn) => ProjectVisit::Stop {
            target: target(thread),
            turn: *turn,
        },
        Visit::Resolve(key) => ProjectVisit::Resolve { key: key.clone() },
        Visit::Launch(key, text, require_images) => {
            let Some(offer) = inspect(lever, &link.destination)?.filter(|offer| offer.place == link.place) else {
                eprintln!("The linked folder is unavailable or changed. No work started here.");
                return Ok(Ended::Refused);
            };
            ProjectVisit::Launch {
                key: key.clone(),
                text: text.clone(),
                expected: offer.start,
                require_images: *require_images,
            }
        }
        Visit::Reply(thread, key, text) => {
            let target = target(thread);
            let Some(ProjectReport::Opened { thread, .. }) = visit(
                lever,
                link,
                ProjectVisit::Open {
                    target: target.clone(),
                    before: None,
                },
            )?
            else {
                return Ok(Ended::Refused);
            };
            summary(&thread);
            ProjectVisit::Reply {
                key: key.clone(),
                target,
                text: text.clone(),
                expected: thread.start,
            }
        }
    };
    let Some(report) = visit(lever, link, operation)? else {
        return Ok(Ended::Refused);
    };
    match report {
        ProjectReport::Opened { thread, turns, before } => {
            summary(&thread);
            if thread.state == ThreadState::Working {
                println!("Shared messages appear when work ends.");
            } else if turns.is_empty() {
                println!("No messages are available to share. Check this thread on its machine.");
            }
            for turn in turns {
                println!(
                    "Turn {}  {}\nYou    {}\nAgent  {}",
                    turn.turn,
                    turn.state.as_str().escape_debug(),
                    plain(&turn.message),
                    plain(&turn.answer)
                );
                if turn.partial {
                    println!("Open this turn on its machine to read the full text.");
                }
            }
            if let Some(number) = before {
                println!("For earlier turns, add {number} to the open command.");
            }
        }
        ProjectReport::Accepted {
            key,
            target,
            turn,
            start,
            state,
        } => {
            println!(
                "Accepted {}  Thread {}  Turn {turn}  {}",
                key.escape_debug(),
                target.thread.escape_debug(),
                state.as_str().escape_debug()
            );
            choices(&start);
            println!(
                "Return with crowbar-agent fleet open {} {} {}",
                link.local.escape_debug(),
                owner.escape_debug(),
                target.thread.escape_debug()
            );
        }
        ProjectReport::Stopping { target, turn } => println!(
            "Stop requested for thread {} turn {turn}.",
            target.thread.escape_debug()
        ),
        ProjectReport::Retired { key } => {
            eprintln!(
                "Key {} was accepted. Its thread is no longer available here.",
                key.escape_debug()
            );
            return Ok(Ended::Refused);
        }
        ProjectReport::Unknown { key } => {
            eprintln!(
                "No receipt yet for {}. Retry only the same message with this key.",
                key.escape_debug()
            );
            return Ok(Ended::Refused);
        }
        _ => return Ok(Ended::Failed),
    }
    Ok(Ended::Done)
}
