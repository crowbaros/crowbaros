use crate::commands::confirm;
use crate::connection::{Connection, Happening, PrivateInput, Typing};
use crate::ended::Ended;
use crate::render::refused;
use crowbar_protocol::lever::{
    ClientRequest, FleetAnswer, FleetCall, FleetDecision, FleetDestination, FleetMachine, FleetPair, FleetQuestion,
    FleetReply, FleetReport, FleetRequest, MachineId, Reply, SecretField, SecretValue,
};
use std::io::{self, IsTerminal};
use std::net::SocketAddr;

pub(crate) const USAGE: &str = "\
usage: crowbar-agent fleet list                         show this machine and its pairings
       crowbar-agent fleet offer NAME IP:PORT           offer a one-time code here
       crowbar-agent fleet pair NAME IP:PORT            enter the code from the offering machine
       crowbar-agent fleet route ID THREAD IP:PORT      let one peer answer questions in this thread
       crowbar-agent fleet check ID IP:PORT             verify the machine offering a route
       crowbar-agent fleet answer ID IP:PORT            read and answer one question on that machine
       crowbar-agent fleet remove ID                    revoke a pairing here

NAME is this machine's name. ID is the other machine's full public ID from fleet list.
Use a specific local IP for offer and route. Port 0 chooses a free port.
Use the address shown on the other machine for pair, check and answer.
Ctrl+C cancels a wait or closes a route. The thread stays on its own machine.";

#[derive(Debug, PartialEq)]
pub(crate) enum Action {
    List,
    Offer(String, SocketAddr),
    Pair(String, SocketAddr),
    Peer(MachineId, Operation),
}

#[derive(Debug, PartialEq)]
pub(crate) enum Operation {
    Route(String, SocketAddr),
    Check(SocketAddr),
    Answer(SocketAddr),
    Remove,
}

pub(crate) fn parse(args: &[String]) -> Result<Action, String> {
    let address = |text: &str| text.parse::<SocketAddr>().map_err(|_| "Use an IP address and port.");
    let peer = |id: &str, operation| {
        if id.len() != 43
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err("Use the full public ID from crowbar-agent fleet list.".into());
        }
        Ok(Action::Peer(MachineId(id.into()), operation))
    };
    let words: Vec<_> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["list"] => Ok(Action::List),
        ["offer", name, bind] if !name.trim().is_empty() => Ok(Action::Offer((*name).into(), address(bind)?)),
        ["pair", name, at] if !name.trim().is_empty() => Ok(Action::Pair((*name).into(), address(at)?)),
        ["route", id, thread, bind] if !thread.trim().is_empty() => {
            peer(id, Operation::Route((*thread).into(), address(bind)?))
        }
        ["check", id, at] => peer(id, Operation::Check(address(at)?)),
        ["answer", id, at] => peer(id, Operation::Answer(address(at)?)),
        ["remove", id] => peer(id, Operation::Remove),
        _ => Err("Check the fleet action and its arguments. Enter the code only at the hidden prompt.".into()),
    }
}

fn request(lever: &mut Connection, action: FleetRequest) -> io::Result<Option<FleetReply>> {
    let reply = lever.request(&ClientRequest::Fleet(Box::new(action)))?;
    match reply {
        Reply::Fleet(result) => Ok(Some(*result)),
        _ => {
            if refused(&reply).is_none() {
                eprintln!("Lever did not recognize the fleet request.");
            }
            Ok(None)
        }
    }
}

fn identity(machine: &FleetMachine) -> String {
    format!("{}  {}", machine.name.escape_debug(), machine.id.0.escape_debug())
}

fn show(pair: &FleetPair) {
    eprintln!("This machine  {}", identity(&pair.local));
    eprintln!("Destination   {}", identity(&pair.peer));
}

pub(crate) fn execute(lever: &mut Connection, action: &Action) -> io::Result<Ended> {
    if matches!(
        action,
        Action::Offer(..) | Action::Pair(..) | Action::Peer(_, Operation::Answer(_) | Operation::Remove)
    ) && !(io::stdin().is_terminal() && io::stderr().is_terminal())
    {
        eprintln!("Open a terminal to see both machine IDs and enter your choice privately.");
        return Ok(Ended::Refused);
    }
    match action {
        Action::Offer(name, listen) => {
            let Some(FleetReply::Offered {
                local,
                address,
                code,
                seconds,
            }) = request(
                lever,
                FleetRequest::Offer {
                    name: name.clone(),
                    listen: *listen,
                },
            )?
            else {
                return Ok(Ended::Failed);
            };
            eprintln!("This machine  {}", identity(&local));
            eprintln!("Pair at {address} within {seconds} seconds. Keep this one-time code private.");
            eprintln!("{}", code.as_str());
            drop(code);
            review(lever, FleetRequest::Wait {}, name, Some(local))
        }
        Action::Pair(name, address) => {
            eprintln!("Pair with the machine at {address}.");
            let code = match read_code(lever)? {
                Ok(code) => code,
                Err(ended) => return Ok(ended),
            };
            review(
                lever,
                FleetRequest::Join {
                    name: name.clone(),
                    address: *address,
                    code,
                },
                name,
                None,
            )
        }
        Action::List | Action::Peer(..) => {
            let Some(FleetReply::List { local, pairs }) = request(lever, FleetRequest::List {})? else {
                return Ok(Ended::Failed);
            };
            if let Action::Peer(id, operation) = action {
                let Some(pair) = pairs
                    .into_iter()
                    .find(|p| p.peer.id == *id && Some(&p.local) == local.as_ref())
                else {
                    eprintln!("That machine is not paired here. Check crowbar-agent fleet list.");
                    return Ok(Ended::Refused);
                };
                show(&pair);
                return use_peer(lever, pair, operation);
            }
            if let Some(local) = local {
                println!("This machine  {}", identity(&local));
            }
            if pairs.is_empty() {
                println!("No paired machines. Start with crowbar-agent fleet offer or fleet pair.");
            }
            for pair in pairs {
                println!("Paired        {}", identity(&pair.peer));
            }
            Ok(Ended::Done)
        }
    }
}

fn read_code(lever: &mut Connection) -> io::Result<Result<SecretValue, Ended>> {
    let Some(mut private) = PrivateInput::open(&[SecretField {
        name: "code".into(),
        label: "One-time code".into(),
        placeholder: None,
        secret: true,
        optional: false,
    }]) else {
        eprintln!("Could not hide the code in this terminal. Pairing cancelled.");
        return Ok(Err(Ended::Refused));
    };
    loop {
        match lever.next_with_private_input(Typing::Wanted, Some(&mut private))? {
            Happening::Server(_) => continue,
            Happening::Line(line) if line != "\x04" && !line.is_empty() => {
                eprintln!();
                return Ok(Ok(SecretValue::new(line)));
            }
            Happening::Line(_) | Happening::EndOfInput => {
                eprintln!("\nPairing cancelled.");
                return Ok(Err(Ended::Refused));
            }
            Happening::Interrupt => return Ok(Err(Ended::Stopped)),
        }
    }
}

fn review(lever: &mut Connection, action: FleetRequest, name: &str, local: Option<FleetMachine>) -> io::Result<Ended> {
    let Some(FleetReply::Review { pair }) = request(lever, action)? else {
        return Ok(Ended::Failed);
    };
    if pair.local.name != name || local.is_some_and(|here| here != pair.local) {
        eprintln!("This machine's identity changed. Pairing cancelled.");
        return Ok(Ended::Refused);
    }
    show(&pair);
    eprintln!("Compare both public IDs on the two machines. Each must show the other as its destination.");
    rustix::termios::tcflush(io::stdin(), rustix::termios::QueueSelector::IFlush)?;
    if let Some(ended) = confirm(lever, "Pair these two machines?", None)? {
        if ended != Ended::Stopped {
            request(lever, FleetRequest::Cancel {})?;
        }
        return Ok(ended);
    }
    eprintln!("Waiting for confirmation on the other machine…");
    let result = request(lever, FleetRequest::Confirm { pair: pair.clone() })?;
    if !matches!(result, Some(FleetReply::Paired { pair: saved }) if saved == pair) {
        return Ok(Ended::Failed);
    }
    eprintln!("Paired with {}.", identity(&pair.peer));
    Ok(Ended::Done)
}

fn use_peer(lever: &mut Connection, pair: FleetPair, operation: &Operation) -> io::Result<Ended> {
    match operation {
        Operation::Remove => {
            if let Some(ended) = confirm(lever, "Remove this pairing and close its routes here?", None)? {
                return Ok(ended);
            }
            let result = request(lever, FleetRequest::Revoke { pair: pair.clone() })?;
            if !matches!(result, Some(FleetReply::Revoked { pair: removed }) if removed == pair) {
                return Ok(Ended::Failed);
            }
            eprintln!("Pairing removed here. Remove it on the other machine before pairing again.");
            Ok(Ended::Done)
        }
        Operation::Route(thread, listen) => {
            let action = FleetRequest::Route {
                pair: pair.clone(),
                thread: thread.clone(),
                listen: *listen,
            };
            let Some(FleetReply::Routing {
                pair: selected,
                thread: routed,
                address,
            }) = request(lever, action)?
            else {
                return Ok(Ended::Failed);
            };
            if selected != pair || &routed != thread {
                eprintln!("The machine or thread changed. Route cancelled.");
                return Ok(Ended::Refused);
            }
            eprintln!(
                "Sharing questions from thread {} at {address}. Ctrl+C closes this route.",
                thread.escape_debug()
            );
            request(lever, FleetRequest::Wait {})?;
            Ok(Ended::Stopped)
        }
        Operation::Check(address) | Operation::Answer(address) => {
            let destination = FleetDestination {
                pair,
                address: *address,
            };
            eprintln!("Verifying the destination at {address}…");
            if matches!(operation, Operation::Check(_)) {
                if !matches!(
                    contact(lever, &destination, FleetCall::Verify {})?,
                    Some(FleetReport::Verified {})
                ) {
                    return Ok(Ended::Failed);
                }
                eprintln!("Verified {} at {address}.", identity(&destination.pair.peer));
                return Ok(Ended::Done);
            }
            match contact(lever, &destination, FleetCall::Pending {})? {
                Some(FleetReport::Question(decision)) if decision.ticket.comes_from(&destination.pair) => {
                    answer(lever, &destination, decision)
                }
                Some(FleetReport::Idle {}) => {
                    eprintln!("Verified. No question is waiting on that route.");
                    Ok(Ended::Done)
                }
                Some(FleetReport::LocalOnly {}) => {
                    eprintln!("Verified. Answer the protected request on its own machine.");
                    Ok(Ended::Refused)
                }
                _ => Ok(Ended::Failed),
            }
        }
    }
}

fn contact(
    lever: &mut Connection,
    selected: &FleetDestination,
    operation: FleetCall,
) -> io::Result<Option<FleetReport>> {
    let action = FleetRequest::Contact {
        destination: selected.clone(),
        operation,
    };
    match request(lever, action)? {
        Some(FleetReply::Received { destination, response }) if destination == *selected => Ok(Some(response)),
        Some(_) => {
            eprintln!("Lever could not confirm the selected destination. Check both machines.");
            Ok(None)
        }
        None => Ok(None),
    }
}

fn choice(q: &FleetQuestion, line: &str) -> Option<String> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let number = |text: &str| {
        text.trim()
            .parse::<usize>()
            .ok()?
            .checked_sub(1)
            .and_then(|i| q.choices.get(i))
            .map(|c| c.label.as_str())
    };
    if q.multi_select
        && line.contains(',')
        && let Some(labels) = line.split(',').map(number).collect::<Option<Vec<_>>>()
    {
        return Some(labels.join(", "));
    }
    Some(number(line).unwrap_or(line).to_owned())
}

fn answer(lever: &mut Connection, destination: &FleetDestination, decision: FleetDecision) -> io::Result<Ended> {
    let ticket = decision.ticket;
    eprintln!("Verified question from {}", identity(&destination.pair.peer));
    eprintln!(
        "Thread {}  Turn {}  Request {}",
        ticket.thread.escape_debug(),
        ticket.turn,
        ticket.request.escape_debug()
    );
    if let Some(subagent) = &ticket.subagent {
        eprintln!("Subagent {}", subagent.escape_debug());
    }
    eprintln!("Question  {}", decision.title.escape_debug());
    eprintln!("Your answer goes into that thread. Keep credentials private. /cancel leaves it waiting.");
    if decision.can_decline {
        eprintln!("Use /decline to decline the whole request.");
    }
    let mut answers = Vec::new();
    let mut decline = false;
    for (index, q) in decision.questions.iter().enumerate() {
        if let Some(header) = &q.header {
            eprintln!("  {}", header.escape_debug());
        }
        eprintln!(
            "  {}/{}  {}",
            index + 1,
            decision.questions.len(),
            q.prompt.escape_debug()
        );
        for (i, option) in q.choices.iter().enumerate() {
            eprint!("    {}. {}", i + 1, option.label.escape_debug());
            if let Some(description) = &option.description {
                eprint!(" ({})", description.escape_debug());
            }
            eprintln!();
        }
        let prompt = match (q.choices.is_empty(), q.multi_select) {
            (true, _) => "Your answer",
            (false, true) => "Numbers separated by commas or your answer",
            (false, false) => "Number or your answer",
        };
        loop {
            eprint!("{prompt}: ");
            match lever.next(Typing::Wanted)? {
                Happening::Server(_) => continue,
                Happening::Interrupt => return Ok(Ended::Stopped),
                Happening::EndOfInput => return Ok(Ended::Refused),
                Happening::Line(line) if line.trim() == "/cancel" => {
                    eprintln!("Cancelled. No answer sent.");
                    return Ok(Ended::Refused);
                }
                Happening::Line(line) if line.trim() == "/decline" => {
                    if decision.can_decline {
                        decline = true;
                        break;
                    }
                    eprintln!("This request cannot be declined. Use /cancel to leave it waiting.");
                }
                Happening::Line(line) => {
                    if let Some(answer) = choice(q, &line) {
                        answers.push(answer);
                        break;
                    }
                }
            }
        }
        if decline {
            break;
        }
    }
    let answer = if decline {
        FleetAnswer::Decline {}
    } else {
        FleetAnswer::Reply { answers }
    };
    let operation = FleetCall::Answer {
        ticket: ticket.clone(),
        answer,
    };
    match contact(lever, destination, operation)? {
        Some(FleetReport::Answered { ticket: received }) if received == ticket => {
            eprintln!(
                "Answer received by {} for thread {}.",
                identity(&destination.pair.peer),
                ticket.thread.escape_debug()
            );
            Ok(Ended::Done)
        }
        Some(FleetReport::Stale {}) => {
            eprintln!("That request or route changed. Check the current question before answering again.");
            Ok(Ended::Refused)
        }
        Some(FleetReport::Invalid {}) => {
            eprintln!("The machine could not accept that answer. Check the question there.");
            Ok(Ended::Refused)
        }
        _ => Ok(Ended::Failed),
    }
}
