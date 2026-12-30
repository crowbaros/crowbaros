mod home;
mod preferences;
mod projects;
mod tasks;
mod threads;

use crate::commands::confirm;
use crate::connection::{Connection, Happening, PrivateInput, Typing, plain};
use crate::ended::Ended;
use crate::render::refused;
use crowbar_protocol::lever::{
    ClientRequest, FleetAnswer, FleetCall, FleetDecision, FleetDestination, FleetMachine, FleetPair, FleetQuestion,
    FleetReply, FleetReport, FleetRequest, MachineId, Reply, SecretValue,
};
use std::io::{self, IsTerminal};
use std::net::SocketAddr;

pub(crate) const USAGE: &str = "\
usage: crowbar-agent fleet list                         show this machine and its pairings
       crowbar-agent fleet offer NAME IP:PORT           offer a one-time code here
       crowbar-agent fleet pair NAME IP:PORT            enter the code from the offering machine
       crowbar-agent fleet listen ID IP:PORT            let one peer verify this machine
       crowbar-agent fleet route ID THREAD IP:PORT      let one peer answer questions in this thread
       crowbar-agent fleet check ID IP:PORT             verify the selected machine
       crowbar-agent fleet answer ID IP:PORT            read and answer one question on that machine
       crowbar-agent fleet accept ID THREAD IP:PORT     accept read-only assignments in this thread
       crowbar-agent fleet targets ID IP:PORT           show verified targets and limits
       crowbar-agent fleet handoffs PARENT ID IP:PORT THREAD
                                                        offer this destination to the parent Agent
       crowbar-agent fleet assign PARENT TURN KEY MEMBER [MEMBER ...]
       crowbar-agent fleet sync PARENT TASK IP:PORT     send or check a saved assignment
       crowbar-agent fleet decide PARENT TASK IP:PORT   answer a question after checking current limits
       crowbar-agent fleet stop PARENT TASK IP:PORT     ask to stop only that assignment
       crowbar-agent fleet close PARENT TASK            end the local wait for an unconfirmed assignment
       crowbar-agent fleet remove ID                    revoke a pairing here

       crowbar-agent fleet share-threads ID IP:PORT [--accept-moves]
       crowbar-agent fleet connect ID IP:PORT           remember a verified thread route
       crowbar-agent fleet all                          list threads here and on every paired machine
       crowbar-agent fleet read ID THREAD [BEFORE]      read on the named owner
       crowbar-agent fleet move THREAD ID               review a move from here to the named machine

       crowbar-agent fleet share-project ID PROJECT IP:PORT
       crowbar-agent fleet inspect ID IP:PORT
       crowbar-agent fleet link LOCAL ID IP:PORT PROJECT
       crowbar-agent fleet links [LOCAL]
       crowbar-agent fleet receipt PARENT TASK IP:PORT  check a linked task without starting or stopping it
       crowbar-agent fleet goal-targets LOCAL ID IP:PORT
       crowbar-agent fleet assign-goal LOCAL ID IP:PORT TARGET GOAL REV KEY INSTANCE MODEL EFFORT ACCESS BRIEF
       crowbar-agent fleet unlink LOCAL ID
       crowbar-agent fleet threads LOCAL ID [QUERY]
       crowbar-agent fleet open LOCAL ID THREAD [BEFORE]
       crowbar-agent fleet launch LOCAL ID KEY MESSAGE [--require-images]
       crowbar-agent fleet reply LOCAL ID THREAD KEY MESSAGE
       crowbar-agent fleet resolve LOCAL ID KEY
       crowbar-agent fleet stop LOCAL ID THREAD TURN
       crowbar-agent fleet save-project LOCAL [--action ACTION]... [--expect REV]
       crowbar-agent fleet use-project LOCAL ID REV [--from-local]

       crowbar-agent fleet share-home ID IP:PORT PATH... [--removed PATH]...
       crowbar-agent fleet inspect-home ID IP:PORT
       crowbar-agent fleet sync-home ID IP:PORT [--project LOCAL] [PATH...]

Share up to 16 exact paths from home list. Use --removed for recorded removals.
Share from a terminal. Compare each change with sync-home or in Lever Settings.
Use --project with the receiving project for project paths. use-project --from-local
applies the preferences already saved under that project's own ID.

For move, THREAD belongs to this machine. Review both IDs and type yes in a terminal.
Share-threads lets one peer read ordinary messages. Add --accept-moves to receive threads too.
Use connect with the address from share-threads. Use fleet all to check each owner.
Offline machines show their last saved threads.
For project commands, LOCAL is a project ID here. PROJECT and THREAD belong to the folder owner.
Run link in a terminal. Check the folder and its ID against inspect, then type yes at the prompt.
Use a new KEY for each message. If a receipt is missing, use resolve with the same KEY.

For a goal use the address from fleet accept. Inspect it with goal-targets before assign-goal.
Use the displayed TARGET and the GOAL and REV from project LOCAL --status.
Keep the goal brief within 24 KiB. It travels with the choices and IDs. The conversation stays here.

Give one to three members. Each MEMBER is
ID IP:PORT THREAD INSTANCE MODEL EFFORT ACCESS BRIEF
Use one argument for the brief. Choose read-only access from fleet targets.
Keep handoffs open to review new assignments in the parent and follow results and Stop.
Close sends nothing. The remote task may still be running. Check its outcome on that machine.
NAME is this machine's name. ID is the other machine's full public ID from fleet list.
Use a specific local IP for offer, listen, route, accept, share-threads, share-project and share-home. Port 0 chooses a free port.
Use the address shown on the other machine for pair, check and answer.
Ctrl+C cancels a wait or closes a route. Check fleet all after an interrupted move.";

#[derive(Debug, PartialEq)]
pub(crate) enum Action {
    List,
    Threads(threads::Action),
    Project(projects::Action),
    Task(tasks::Command),
    Offer(String, SocketAddr),
    Pair(String, SocketAddr),
    Peer(MachineId, Operation),
}

#[derive(Debug, PartialEq)]
pub(crate) enum Operation {
    Home(home::Command),
    Listen(SocketAddr),
    ShareThreads(SocketAddr, bool),
    Accept(String, SocketAddr),
    Targets(SocketAddr),
    Handoffs(String, SocketAddr, String),
    Route(String, SocketAddr),
    Check(SocketAddr),
    Answer(SocketAddr),
    Remove,
}

fn machine_id(id: &str) -> Result<MachineId, String> {
    if id.len() != 43
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err("Use the full public ID from crowbar-agent fleet list.".into());
    }
    Ok(MachineId(id.into()))
}

pub(crate) fn parse(args: &[String]) -> Result<Action, String> {
    let address = |text: &str| text.parse::<SocketAddr>().map_err(|_| "Use an IP address and port.");
    let peer = |id: &str, operation| Ok(Action::Peer(machine_id(id)?, operation));
    let words: Vec<_> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["share-home", id, bind, files @ ..] => peer(id, Operation::Home(home::share(address(bind)?, files)?)),
        ["inspect-home", id, at] => peer(id, Operation::Home(home::Command::Inspect(address(at)?))),
        ["sync-home", id, at, files @ ..] => peer(id, Operation::Home(home::sync(address(at)?, files)?)),
        ["share-threads", id, bind] => peer(id, Operation::ShareThreads(address(bind)?, false)),
        ["share-threads", id, bind, "--accept-moves"] => peer(id, Operation::ShareThreads(address(bind)?, true)),
        ["all"] => Ok(Action::Threads(threads::Action::All)),
        ["connect", id, at] => Ok(Action::Threads(threads::Action::Connect(machine_id(id)?, address(at)?))),
        ["read", id, thread, rest @ ..] if !thread.trim().is_empty() => {
            let before = match rest {
                [] => None,
                [n] => Some(
                    n.parse::<u64>()
                        .ok()
                        .filter(|n| (1..=i64::MAX as u64).contains(n))
                        .ok_or("Use a positive turn number for BEFORE.")?,
                ),
                _ => return Err("Use fleet read ID THREAD [BEFORE].".into()),
            };
            Ok(Action::Threads(threads::Action::Read(
                machine_id(id)?,
                (*thread).into(),
                before,
            )))
        }
        ["move", thread, id] if !thread.trim().is_empty() => Ok(Action::Threads(threads::Action::Move(
            machine_id(id)?,
            (*thread).into(),
        ))),
        ["accept", id, thread, bind] if !thread.trim().is_empty() => {
            peer(id, Operation::Accept((*thread).into(), address(bind)?))
        }
        ["targets", id, at] => peer(id, Operation::Targets(address(at)?)),
        ["handoffs", parent, id, at, thread] if !parent.trim().is_empty() && !thread.trim().is_empty() => peer(
            id,
            Operation::Handoffs((*parent).into(), address(at)?, (*thread).into()),
        ),
        ["stop", _, _, _] | ["assign" | "sync" | "receipt" | "decide" | "close", ..] => {
            tasks::parse(&words).map(Action::Task)
        }

        ["list"] => Ok(Action::List),
        ["offer", name, bind] if !name.trim().is_empty() => Ok(Action::Offer((*name).into(), address(bind)?)),
        ["pair", name, at] if !name.trim().is_empty() => Ok(Action::Pair((*name).into(), address(at)?)),
        ["listen", id, bind] => peer(id, Operation::Listen(address(bind)?)),
        ["route", id, thread, bind] if !thread.trim().is_empty() => {
            peer(id, Operation::Route((*thread).into(), address(bind)?))
        }
        ["check", id, at] => peer(id, Operation::Check(address(at)?)),
        ["answer", id, at] => peer(id, Operation::Answer(address(at)?)),
        ["remove", id] => peer(id, Operation::Remove),
        _ => projects::parse(&words).map(Action::Project),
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
    if matches!(action, Action::Project(projects::Action::Link(..)))
        && !(io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal())
    {
        eprintln!("Run fleet link in a terminal to review the machine and folder IDs before confirming.");
        return Ok(Ended::Refused);
    }
    if matches!(
        action,
        Action::Threads(threads::Action::Move(..))
            | Action::Task(tasks::Command::Contact(tasks::Contact::Decide, ..))
            | Action::Offer(..)
            | Action::Pair(..)
            | Action::Peer(_, Operation::Answer(_) | Operation::Remove)
    ) && !(io::stdin().is_terminal() && io::stderr().is_terminal())
    {
        eprintln!("Open a terminal to see both machine IDs and enter your choice privately.");
        return Ok(Ended::Refused);
    }
    match action {
        Action::Threads(action) => threads::execute(lever, action),
        Action::Project(action) => projects::execute(lever, action),
        Action::Task(command) => tasks::execute(lever, command),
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
    let Some(mut private) = PrivateInput::pairing() else {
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
    lever.start_terminal_choice()?;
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
        Operation::Home(command) => home::execute(lever, pair, command),
        Operation::ShareThreads(listen, receive) => threads::share(lever, pair, *listen, *receive),
        Operation::Accept(thread, listen) => tasks::accept(lever, pair, thread, *listen),
        Operation::Targets(address) => tasks::targets(
            lever,
            FleetDestination {
                pair,
                address: *address,
            },
        ),
        Operation::Handoffs(parent, address, thread) => tasks::handoffs(
            lever,
            FleetDestination {
                pair,
                address: *address,
            },
            parent,
            thread,
        ),
        Operation::Remove => {
            let abandon_moves = match threads::check_removal(lever, &pair) {
                Ok(ids) => ids,
                Err(ended) => return Ok(ended),
            };
            lever.start_terminal_choice()?;
            if let Some(ended) = confirm(lever, "Remove this pairing and close its routes here?", None)? {
                return Ok(ended);
            }
            let result = request(
                lever,
                FleetRequest::Revoke {
                    pair: pair.clone(),
                    abandon_moves,
                },
            )?;
            if !matches!(result, Some(FleetReply::Revoked { pair: removed }) if removed == pair) {
                return Ok(Ended::Failed);
            }
            eprintln!("Pairing removed here. Remove it on the other machine before pairing again.");
            Ok(Ended::Done)
        }
        Operation::Listen(listen) => {
            let action = FleetRequest::Listen {
                pair: pair.clone(),
                listen: *listen,
            };
            let Some(FleetReply::Listening {
                pair: selected,
                address,
            }) = request(lever, action)?
            else {
                return Ok(Ended::Failed);
            };
            if selected != pair {
                eprintln!("The selected machine changed. Verification cancelled.");
                return Ok(Ended::Refused);
            }
            eprintln!("Listening at {address} for identity checks only. Ctrl+C stops listening.");
            request(lever, FleetRequest::Wait {})?;
            Ok(Ended::Failed)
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
            Ok(Ended::Failed)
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
                Some(FleetReport::Question(decision)) if decision.is_for(&destination.pair) => {
                    answer(lever, &destination, *decision, None)
                }
                Some(FleetReport::Question(_)) => {
                    eprintln!("The question was incomplete or came from another machine. No answer sent.");
                    Ok(Ended::Refused)
                }
                Some(FleetReport::VerificationOnly {}) => {
                    eprintln!(
                        "Verified. The owner must open a thread with crowbar-agent fleet route to share questions."
                    );
                    Ok(Ended::Refused)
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
    let label =
        |part: &str| number(part).or_else(|| q.choices.iter().find(|c| c.label == part).map(|c| c.label.as_str()));
    if q.multi_select
        && line.contains(',')
        && let Some(labels) = line
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(label)
            .collect::<Option<Vec<_>>>()
        && !labels.is_empty()
    {
        return Some(labels.join(", "));
    }
    Some(number(line).unwrap_or(line).to_owned())
}

fn prompt_text(text: &str) -> String {
    plain(text).replace('\n', "\n    ")
}

fn answer(
    lever: &mut Connection,
    destination: &FleetDestination,
    decision: FleetDecision,
    assignment: Option<&crowbar_protocol::lever::FleetTaskReceipt>,
) -> io::Result<Ended> {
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
    if !decision.questions.first().is_some_and(|q| q.prompt == decision.title) {
        eprintln!("Question  {}", prompt_text(&decision.title));
    }
    eprintln!("Your answer goes into that thread. Keep credentials private. /cancel leaves it waiting.");
    if decision.can_decline {
        eprintln!("Use /decline to decline the whole request.");
    }
    let mut answers = Vec::new();
    let mut decline = false;
    for (index, q) in decision.questions.iter().enumerate() {
        if let Some(header) = &q.header {
            eprintln!("  {}", prompt_text(header));
        }
        eprintln!(
            "  {}/{}  {}",
            index + 1,
            decision.questions.len(),
            prompt_text(&q.prompt)
        );
        if !q.choices.is_empty() {
            eprintln!("  Choices");
        }
        for (i, option) in q.choices.iter().enumerate() {
            let choice_text = |text: &str| plain(text).replace('\n', "\n       ");
            eprint!("    {}. {}", i + 1, choice_text(&option.label));
            if let Some(description) = &option.description {
                eprint!(" ({})", choice_text(description));
            }
            eprintln!();
        }
        let prompt = match (q.choices.is_empty(), q.multi_select) {
            (true, _) => "Your answer",
            (false, true) => "Numbers separated by commas or your answer",
            (false, false) => "Number or your answer",
        };
        lever.start_terminal_choice()?;
        loop {
            eprint!("{prompt}: ");
            match lever.next(Typing::Wanted)? {
                Happening::Server(_) => continue,
                Happening::Interrupt => return Ok(Ended::Stopped),
                Happening::EndOfInput => {
                    eprintln!("\nCancelled. No answer sent.");
                    return Ok(Ended::Refused);
                }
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
    if let Some(receipt) = assignment {
        return tasks::send_answer(lever, destination, receipt, ticket, answer);
    }
    let operation = FleetCall::Answer {
        ticket: ticket.clone(),
        answer,
    };
    let response = contact(lever, destination, operation).inspect_err(|_| {
        eprintln!(
            "No receipt. Check the request on {} before trying again.",
            identity(&destination.pair.peer)
        );
    })?;
    match response {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Command, command};
    use crowbar_protocol::lever::FleetChoice;

    fn read(args: &[&str]) -> Result<Command, String> {
        command(&args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn a_code_an_ambiguous_peer_or_a_malformed_fleet_command_never_becomes_a_message() {
        let id = "A".repeat(43);
        assert!(matches!(read(&["fleet", "--help"]), Ok(Command::FleetHelp)));
        assert!(matches!(read(&["fleet", "list"]), Ok(Command::Fleet(Action::List))));
        assert!(matches!(read(&["fleet", "check", &id, "127.0.0.1:1234"]),
            Ok(Command::Fleet(Action::Peer(MachineId(key), Operation::Check(_)))) if key == id));
        assert!(matches!(read(&["--", "fleet", "list"]), Ok(Command::Once { .. })));
        for args in [
            &["fleet", "pair", "Reader", "127.0.0.1:1234", "private-code"][..],
            &["fleet", "check", "Reader", "127.0.0.1:1234"],
            &["fleet", "answer", &id, "example.org:1234"],
            &["fleet", "route", &id, "", "127.0.0.1:0"],
            &["fleet", "remove"],
            &["fleet", "launch"],
        ] {
            let why = read(args).unwrap_err();
            assert!(!why.contains("private-code"));
        }
    }

    #[test]
    fn a_linked_brief_is_limited_in_bytes_before_contacting_the_machine() {
        let peer = "A".repeat(43);
        let target = "a".repeat(64);
        let assign = |brief: &str| {
            read(&[
                "fleet",
                "assign-goal",
                "project",
                &peer,
                "127.0.0.1:4200",
                &target,
                "goal",
                "1",
                "key",
                "reader",
                "fixture",
                "high",
                "commands",
                brief,
            ])
        };
        let mut brief = "é".repeat(12 * 1024);
        assert!(matches!(assign(&brief), Ok(Command::Fleet(Action::Project(_)))));
        brief.push('a');
        assert!(assign(&brief).unwrap_err().contains("24 KiB"));
    }

    #[test]
    fn a_home_command_chooses_exact_paths_and_distinguishes_a_recorded_removal() {
        let id = "A".repeat(43);
        let at = "127.0.0.1:4200";
        let first = "global/instructions/style.md";
        let second = "project/book/skills/check/SKILL.md";
        let share = ["fleet", "share-home", &id, at, first, "--removed", second];
        let Ok(Command::Fleet(Action::Peer(_, Operation::Home(home::Command::Share(_, paths))))) = read(&share) else {
            panic!()
        };
        assert_eq!(
            paths
                .iter()
                .map(|(p, removed)| (p.to_string(), *removed))
                .collect::<Vec<_>>(),
            [(first.to_owned(), false), (second.to_owned(), true)]
        );
        let sync = ["fleet", "sync-home", &id, at, "--project", "here", second];
        assert!(matches!(
            read(&sync),
            Ok(Command::Fleet(Action::Peer(_, Operation::Home(home::Command::Sync(_, Some(local), files)))))
                if local == "here" && files.len() == 1 && files[0].to_string() == second
        ));
        for invalid in [
            &share[..4],
            &share[..6],
            &sync[..5],
            &["fleet", "share-home", &id, at, first, "--removed", first],
            &["fleet", "sync-home", &id, at, first, first],
            &["fleet", "share-home", &id, at, "global/instructions/../private-code"],
            &["fleet", "sync-home", &id, at, "--project", "../private-code"],
            &["fleet", "inspect-home", &id, at, first],
            &["fleet", "use-project", "here", &id, "HEAD", "--from-local"],
        ] {
            assert!(!read(invalid).unwrap_err().contains("private-code"));
        }
        let files: Vec<_> = (0..=crowbar_protocol::lever::MAX_SHARED_DEFINITIONS)
            .map(|n| format!("global/instructions/file-{n}.md"))
            .collect();
        for op in ["share-home", "sync-home"] {
            let mut args = vec!["fleet", op, &id, at];
            args.extend(files.iter().map(String::as_str));
            assert!(read(&args).is_err());
            args.pop();
            assert!(read(&args).is_ok());
        }
    }

    #[test]
    fn paired_tasks_require_an_exact_target_and_one_to_three_complete_members() {
        let desk = "A".repeat(43);
        let at = "127.0.0.1:4200";
        let machine = MachineId(desk.clone());
        assert!(matches!(read(&["fleet","accept",&desk,"owner",at]),
            Ok(Command::Fleet(Action::Peer(id,Operation::Accept(thread,_)))) if id==machine && thread=="owner"));
        assert!(matches!(read(&["fleet","targets",&desk,at]),
            Ok(Command::Fleet(Action::Peer(id,Operation::Targets(_)))) if id==machine));
        assert!(matches!(read(&["fleet","handoffs","parent",&desk,at,"owner"]),
            Ok(Command::Fleet(Action::Peer(id,Operation::Handoffs(parent,_,thread))))
                if id == machine && parent == "parent" && thread == "owner"));
        for invalid in [
            ["fleet", "handoffs", "", &desk, at, "owner"],
            ["fleet", "handoffs", "parent", &desk, at, ""],
            ["fleet", "handoffs", "parent", "Desk", at, "owner"],
            ["fleet", "handoffs", "parent", &desk, "example.org:1234", "owner"],
        ] {
            assert!(read(&invalid).is_err());
        }
        let mut words = vec!["fleet", "assign", "parent", "1", "draft"];
        assert!(read(&words).is_err());
        for count in 1..=4 {
            words.extend([
                &desk,
                at,
                "owner",
                "work",
                "example",
                "high",
                "commands",
                "Check this draft",
            ]);
            if count <= 3 {
                assert!(
                    matches!(read(&words), Ok(Command::Fleet(Action::Task(tasks::Command::Assign(thread,1,key,members))))
                    if thread=="parent" && key=="draft" && members.len()==count)
                );
                assert!(read(&words[..words.len() - 1]).is_err());
                let mut changed = words.clone();
                changed[words.len() - 2] = "parent";
                assert!(read(&changed).is_err());
                changed[words.len() - 2] = "commands";
                changed[words.len() - 8] = "Desk";
                assert!(read(&changed).is_err());
            } else {
                assert!(read(&words).is_err());
            }
        }
        assert!(matches!(
            read(&["fleet", "stop", "local", &desk, "thread", "1"]),
            Ok(Command::Fleet(Action::Project(_)))
        ));
        for action in ["sync", "receipt", "stop", "decide"] {
            assert!(matches!(
                read(&["fleet", action, "parent", "task", at]),
                Ok(Command::Fleet(Action::Task(_)))
            ));
            assert!(read(&["fleet", action, "task", at]).is_err());
        }
        assert!(matches!(read(&["fleet", "close", "parent", "task"]),
            Ok(Command::Fleet(Action::Task(tasks::Command::Close(thread, task)))) if thread == "parent" && task == "task"));
        assert!(read(&["fleet", "close", "parent", "task", at]).is_err());
        assert!(read(&["fleet", "close", "parent"]).is_err());
    }

    #[test]
    fn numbered_answers_keep_the_order_of_the_choices_the_person_made() {
        let question = FleetQuestion {
            header: None,
            prompt: "Pick drafts".into(),
            multi_select: true,
            choices: ["First", "Second"]
                .map(|label| FleetChoice {
                    label: label.into(),
                    description: None,
                })
                .into(),
        };
        assert_eq!(choice(&question, "2, 1").as_deref(), Some("Second, First"));
        assert_eq!(choice(&question, "2, First,").as_deref(), Some("Second, First"));
        assert_eq!(choice(&question, "1,2,").as_deref(), Some("First, Second"));
        assert_eq!(choice(&question, "2").as_deref(), Some("Second"));
        assert_eq!(choice(&question, "Another draft").as_deref(), Some("Another draft"));
        assert_eq!(choice(&question, " "), None);
    }
}
