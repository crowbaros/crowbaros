use super::{Connection, Ended, confirm, identity, io, plain, show};
use crowbar_protocol::lever::{
    ClientRequest, FleetDestination, FleetMachine, FleetPair, FleetReply, FleetRequest, MachineId,
    PairedThreadsReply as Answer, PairedThreadsRequest as Request, Reply, ThreadListing,
};
use std::net::SocketAddr;

#[derive(Debug, PartialEq)]
pub(crate) enum Action {
    All,
    Connect(MachineId, SocketAddr),
    Read(MachineId, String, Option<u64>),
    Move(MachineId, String),
}

pub(super) fn share(
    lever: &mut Connection,
    pair: FleetPair,
    listen: SocketAddr,
    accept_moves: bool,
) -> io::Result<Ended> {
    let action = FleetRequest::ShareThreads {
        pair: pair.clone(),
        listen,
        accept_moves,
    };
    let Some(FleetReply::SharingThreads {
        pair: selected,
        address,
        accept_moves: accepted,
    }) = super::request(lever, action)?
    else {
        return Ok(Ended::Failed);
    };
    if pair != selected || accepted != accept_moves {
        eprintln!("The machine or sharing choice changed. Sharing cancelled.");
        return Ok(Ended::Refused);
    }
    eprintln!("Sharing the thread list and ordinary messages at {address}. Ctrl+C ends sharing.");
    if accepted {
        eprintln!("This machine also accepts moves from the selected peer. Choose access here before continuing.");
    }
    super::request(lever, FleetRequest::Wait {})?;
    Ok(Ended::Failed)
}

fn ask(lever: &mut Connection, request: Request) -> Result<Answer, String> {
    let reply = lever
        .request(&ClientRequest::PairedThreads(Box::new(request)))
        .map_err(|_| "Lever did not confirm the request. Check fleet all before trying again.")?;
    match reply {
        Reply::PairedThreads(answer) => Ok(*answer),
        Reply::Error { message, .. } => Err(message),
        _ => Err("Lever did not recognize this paired thread request.".into()),
    }
}

pub(super) fn check_removal(lever: &mut Connection, pair: &FleetPair) -> Result<Vec<String>, Ended> {
    let list = ThreadListing::load(None, |req| ask(lever, req)).map_err(|error| failed(&error))?;
    let mut pending = Vec::new();
    for departure in &list.departures {
        if departure.pending() && departure.review.destination.pair == *pair {
            let id = &departure.review.transfer.thread;
            let title = list
                .threads
                .iter()
                .find(|row| row.thread == *id)
                .map_or("", |row| row.title.as_str());
            eprintln!(
                "Unconfirmed move  {}  {}  →  {}",
                id.escape_debug(),
                title.escape_debug(),
                identity(&pair.peer)
            );
            pending.push(id.clone());
        }
    }
    if !pending.is_empty() {
        eprintln!(
            "The destination may already have these threads. Removing this pairing ends delivery and retries. The archives here stay read only."
        );
    }
    pending.sort_unstable();
    Ok(pending)
}

pub(crate) fn check_archive_delete(lever: &mut Connection, thread: &str) -> io::Result<Option<Ended>> {
    let list = match ThreadListing::load(None, |req| ask(lever, req)) {
        Ok(list) => list,
        Err(error) => return Ok(Some(failed(&error))),
    };
    let Some(departure) = list.departure(thread).filter(|entry| entry.abandoned) else {
        return Ok(None);
    };
    use std::io::IsTerminal;
    eprintln!(
        "This pairing was removed. {} may already have this thread. You can’t undo deleting the archive here.",
        identity(&departure.review.destination.pair.peer)
    );
    if !(io::stdin().is_terminal() && io::stderr().is_terminal()) {
        eprintln!("Confirm deletion in a terminal.");
        return Ok(Some(Ended::Refused));
    }
    lever.start_terminal_choice()?;
    confirm(
        lever,
        &format!("Delete the local archive for {}?", thread.escape_debug()),
        None,
    )
}

fn display(list: &ThreadListing, local: Option<&FleetMachine>) {
    let (owner, state) = match &list.owner {
        None => (local.map_or_default(identity), "This machine"),
        Some(peer) => (
            identity(&peer.pair.peer),
            if list.online {
                "Online"
            } else if peer.address.is_none() {
                "Offline · use fleet connect"
            } else {
                "Offline · last known threads"
            },
        ),
    };
    println!("{state}  {owner}");
    if list.threads.is_empty() {
        println!("  {}", if list.online { "No threads" } else { "No saved threads" });
    }
    for row in &list.threads {
        let id = row.thread.escape_debug();
        let project = row.project.as_deref().unwrap_or("No project").escape_debug();
        let title = if row.title.is_empty() {
            "Untitled thread"
        } else {
            &row.title
        }
        .escape_debug();
        if let Some(entry) = list.departure(&row.thread) {
            let peer = identity(&entry.review.destination.pair.peer);
            match &entry.received {
                Some(target) => println!("  {id}  {title}  ·  Moved to {peer}  {}", target.escape_debug()),
                None if entry.abandoned => println!(
                    "  {id}  {title}  ·  Pairing removed  ·  {peer} may have this thread  ·  read-only archive"
                ),
                None => println!("  {id}  {title}  ·  Move unconfirmed to {peer}  ·  repeat fleet move to check"),
            }
            continue;
        }
        let status = if row.archived {
            "Archived"
        } else if row.waiting {
            "Waiting on the owner"
        } else {
            row.state.as_str()
        };
        println!(
            "  {id}  {project}  ·  {title}  ·  {}  ·  {state}  {owner}",
            status.escape_debug()
        );
    }
}

fn failed(message: &str) -> Ended {
    eprintln!("{}", plain(message));
    Ended::Failed
}

pub(super) fn execute(lever: &mut Connection, action: &Action) -> io::Result<Ended> {
    let (local, peers) = match ask(lever, Request::Owners {}) {
        Ok(Answer::Owners { local, peers }) => (local, peers),
        Err(error) => return Ok(failed(&error)),
        _ => return Ok(failed("Lever did not return the paired machines.")),
    };
    let id = match action {
        Action::All => {
            let mut ended = Ended::Done;
            for owner in std::iter::once(None).chain(peers.into_iter().map(Some)) {
                let machine = owner.as_ref().map(|p| identity(&p.pair.peer));
                match ThreadListing::load(owner, |r| ask(lever, r)) {
                    Ok(list) => display(&list, local.as_ref()),
                    Err(error) => {
                        eprintln!("{}", machine.as_deref().unwrap_or("This machine"));
                        ended = failed(&error);
                    }
                }
            }
            return Ok(ended);
        }
        Action::Connect(id, _) | Action::Read(id, ..) | Action::Move(id, _) => id,
    };
    let Some(peer) = peers
        .into_iter()
        .find(|p| p.pair.peer.id == *id && Some(&p.pair.local) == local.as_ref())
    else {
        eprintln!("That machine is not paired here. Check crowbar-agent fleet list.");
        return Ok(Ended::Refused);
    };
    if let Action::Connect(_, address) = action {
        let to = FleetDestination {
            pair: peer.pair,
            address: *address,
        };
        return Ok(match ThreadListing::refresh(to, |r| ask(lever, r)) {
            Ok(list) => {
                display(&list, local.as_ref());
                Ended::Done
            }
            Err(error) => failed(&error),
        });
    }
    let Some(destination) = peer.destination() else {
        eprintln!("Use fleet connect with the address from fleet share-threads on the other machine.");
        return Ok(Ended::Refused);
    };
    match action {
        Action::Read(_, thread, before) => Ok(read(lever, destination, thread, *before)),
        Action::Move(_, thread) => move_thread(lever, destination, thread),
        _ => Ok(Ended::Refused),
    }
}

fn read(lever: &mut Connection, destination: FleetDestination, thread: &str, before: Option<u64>) -> Ended {
    let request = Request::Open {
        destination: destination.clone(),
        thread: thread.into(),
        before,
    };
    let record = match ask(lever, request) {
        Ok(Answer::Opened {
            destination: from,
            record,
        }) if from == destination && record.row.thread == thread => record,
        Err(error) => return failed(&error),
        _ => return failed("Check the original owner and thread ID."),
    };
    println!(
        "Read only  ·  {}  ·  {}  ·  {}",
        identity(&destination.pair.peer),
        thread.escape_debug(),
        record.row.project.as_deref().unwrap_or("No project").escape_debug()
    );
    if record.withheld {
        println!("Private or large messages stay on the owner.");
    }
    if record.row.waiting {
        println!("Answer the pending request on the owner.");
    }
    for turn in &record.turns {
        println!(
            "Turn {}  ·  {}\nYou  {}\nAgent  {}",
            turn.turn,
            turn.state.as_str().escape_debug(),
            plain(&turn.message),
            plain(&turn.answer)
        );
        if turn.partial {
            println!("Open on the owner for the full text.");
        }
    }
    if let Some(n) = record.before {
        println!(
            "Earlier messages  ·  crowbar-agent fleet read {} {} {n}",
            destination.pair.peer.id.0.escape_debug(),
            thread.escape_debug()
        );
    }
    Ended::Done
}

fn move_thread(lever: &mut Connection, destination: FleetDestination, thread: &str) -> io::Result<Ended> {
    let request = Request::Review {
        destination: destination.clone(),
        thread: thread.into(),
    };
    let pair = &destination.pair;
    show(pair);
    let (review, retry) = match ask(lever, request) {
        Ok(Answer::Review { review, retry })
            if review.destination == destination
                && review.transfer.goes_to(pair)
                && review.transfer.thread == thread =>
        {
            (review, retry)
        }
        Ok(Answer::Moved {
            transfer,
            thread: target,
        }) if transfer.goes_to(pair) && transfer.thread == thread => {
            println!("Already moved to {}  {}", identity(&pair.peer), target.escape_debug());
            return Ok(Ended::Done);
        }
        Err(error) => return Ok(failed(&error)),
        _ => return Ok(failed("The owner or thread changed. Review the move again.")),
    };
    eprintln!(
        "Thread        {}  {}  ·  {}",
        thread.escape_debug(),
        review.title.escape_debug(),
        review.project.as_deref().unwrap_or("No project").escape_debug()
    );
    eprintln!("{}", review.counts());
    eprintln!("Keep a read-only archive here. Files, requests and permissions stay here.");
    eprintln!(
        "Continue under No project with {} or the local default if unavailable. Choose access on the destination.",
        review.transfer.instance.escape_debug()
    );
    let question = if retry {
        "Check the receipt and finish this move if needed?"
    } else {
        "Move this thread to the destination?"
    };
    lever.start_terminal_choice()?;
    if let Some(ended) = confirm(lever, question, None)? {
        return Ok(ended);
    }
    let expected = review.transfer.clone();
    Ok(match ask(lever, Request::Move { review }) {
        Ok(Answer::Moved { transfer, thread }) if transfer == expected => {
            println!("Moved to {}  {}", identity(&pair.peer), thread.escape_debug());
            Ended::Done
        }
        Err(error) => failed(&error),
        _ => failed("Move not confirmed. Check fleet all before trying again."),
    })
}
