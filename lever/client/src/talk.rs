//! Interactive session driver for `crowbar-agent`: one turn and out, or a
//! thread a line at a time, watching live events and answering requests.

use crate::connection::{Connection, Happening, Typing, plain};
use crate::onboarding;
use crate::render::{
    Answer, Subagents, answers_of, message_line, refused, show_act, show_note, show_queued, show_request,
    show_subagent, show_subagent_act, show_subagent_answer, write_answer,
};
use crowbar_ipc::protocol::{ClientRequest, Event, Reply, RequestQuestion, RequestWire, ServerMessage};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{ErrorKind, IsTerminal, Result, Write, stderr};

/// How a turn ended, as the client's exit status says it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ended {
    Done,
    /// The Agent gave no answer, the turn was interrupted, or no harness is available.
    Failed,
    /// The person stopped it.
    Stopped,
    /// This thread was still working on the turn before it.
    Refused,
}

fn current_cwd() -> Option<String> {
    std::env::current_dir()
        .ok()
        .filter(|p| p.is_absolute())
        .and_then(|p| p.to_str().map(str::to_string))
}

/// Active interactive prompt state in [`watch`].
enum Asking {
    Choice {
        request: String,
        answers: Vec<String>,
    },
    Questions {
        request: String,
        questions: Vec<RequestQuestion>,
        index: usize,
        responses: BTreeMap<String, String>,
        can_skip: bool,
    },
}

impl Asking {
    fn request_id(&self) -> &str {
        match self {
            Asking::Choice { request, .. } | Asking::Questions { request, .. } => request,
        }
    }
}

/// Resolves one typed terminal line against a structured `RequestQuestion`,
/// accepting 1-based option indices (comma-separated for `multi_select`),
/// option IDs (`option-1`), exact labels, or freeform custom text.
fn resolve_cli_question_input(q: &RequestQuestion, input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(idx) = trimmed.parse::<usize>()
        && idx >= 1
        && let Some(opt) = q.options.get(idx - 1)
    {
        return Some(opt.label.clone());
    }
    if q.multi_select && trimmed.contains(',') {
        let mut labels = Vec::new();
        let mut all_valid = true;
        for part in trimmed.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let matched = part
                .parse::<usize>()
                .ok()
                .and_then(|idx| idx.checked_sub(1).and_then(|i| q.options.get(i)))
                .or_else(|| q.options.iter().find(|o| o.id == part || o.label == part));
            if let Some(opt) = matched {
                labels.push(opt.label.clone());
            } else {
                all_valid = false;
                break;
            }
        }
        if all_valid && !labels.is_empty() {
            return Some(labels.join(", "));
        }
    }
    if let Some(opt) = q.options.iter().find(|o| o.id == trimmed) {
        return Some(opt.label.clone());
    }
    Some(trimmed.to_string())
}

fn prompt_question_step(q: &RequestQuestion, index: usize, total: usize, can_skip: bool) {
    if let Some(ref h) = q.header {
        eprintln!("Question {}/{} [{}]: {}", index + 1, total, plain(h), plain(&q.prompt));
    } else {
        eprintln!("Question {}/{}: {}", index + 1, total, plain(&q.prompt));
    }
    for (i, opt) in q.options.iter().enumerate() {
        match &opt.description {
            Some(desc) => eprintln!("  {}. {} ({})", i + 1, plain(&opt.label), plain(desc)),
            None => eprintln!("  {}. {}", i + 1, plain(&opt.label)),
        }
    }
    let hint = if q.multi_select {
        if can_skip {
            "comma-separated 1..N / custom / no to skip"
        } else {
            "comma-separated 1..N / custom"
        }
    } else if q.options.is_empty() {
        if can_skip { "custom / no to skip" } else { "custom" }
    } else if can_skip {
        "1..N / custom / no to skip"
    } else {
        "1..N / custom"
    };
    eprint!("Answer Q{}/{} [{hint}]: ", index + 1, total);
    let _ = stderr().flush();
}

/// Sends one message of the person's, and writes the answer as it comes, until
/// the turn ends. With no thread yet, the message starts one, and `thread` is
/// then its ID.
fn turn(
    lever: &mut Connection,
    thread: &mut Option<String>,
    instance: Option<&str>,
    model: Option<&str>,
    mode: Option<&str>,
    message: &str,
    subagents: &mut Subagents,
) -> Result<Ended> {
    let req = ClientRequest::Send {
        thread: thread.clone(),
        text: message.to_string(),
        cwd: if thread.is_none() { current_cwd() } else { None },
        instance: if thread.is_none() {
            instance.map(str::to_string)
        } else {
            None
        },
        mode: mode.map(str::to_string),
        model: model.map(str::to_string),
        effort: None,
        shares: Vec::new(),
    };
    let reply = lever.request(&req).inspect_err(|error| {
        // Ctrl-C before Lever said the turn began. Leaving stops no turn, and this one may yet begin.
        if error.kind() == ErrorKind::Interrupted {
            eprintln!(
                "crowbar-agent: Left before Lever answered. The message was sent, and the Agent may still answer it: `crowbar-agent --list` shows the thread if it began one, and `--resume` what became of it."
            );
        }
    })?;
    if let Some(code) = refused(&reply) {
        return Ok(if code == "working" {
            Ended::Refused
        } else {
            Ended::Failed
        });
    }
    let (begun, active_turn) = match reply {
        Reply::Sent { thread, turn } => (thread, Some(turn)),
        Reply::Steered { thread, turn } => {
            eprintln!("crowbar-agent: The Agent took your message into the turn it is working on.");
            (thread, Some(turn))
        }
        Reply::Queued {
            thread: begun, queued, ..
        } => {
            eprintln!(
                "crowbar-agent: The Agent is working on this thread. Your message waits, and goes as its own turn when the turns before it end. Ctrl-C takes it back."
            );
            *thread = Some(begun.clone());
            let Some(turn) = wait_to_go(lever, &begun, &queued)? else {
                return Ok(Ended::Stopped);
            };
            let mut last = Ended::Done;
            let ended = watch(
                lever,
                &begun,
                WatchStart {
                    turn: Some(turn),
                    answer: Answer::new(),
                    typing: Typing::Waits,
                    waiting: Vec::new(),
                },
                subagents,
                &mut last,
            );
            return ended.map(|ended| ended.unwrap_or(last));
        }
        _ => return Ok(Ended::Failed),
    };
    // How the turn ended, though the person leaves while a request of its waits.
    let mut last = Ended::Done;
    let ended = watch(
        lever,
        &begun,
        WatchStart {
            turn: active_turn,
            answer: Answer::new(),
            typing: Typing::Waits,
            waiting: Vec::new(),
        },
        subagents,
        &mut last,
    );
    *thread = Some(begun);
    ended.map(|ended| ended.unwrap_or(last))
}

/// Waits for a message that waits behind a turn to go, and says the turn it
/// went as, or `None` when a Stop dropped it or it was taken back. Ctrl-C
/// takes it back.
fn wait_to_go(lever: &mut Connection, thread: &str, queued_id: &str) -> Result<Option<u64>> {
    let mut went = false;
    loop {
        let msg = match lever.next(Typing::Waits)? {
            Happening::Server(msg) => *msg,
            Happening::Interrupt => {
                let reply = lever.request(&ClientRequest::Unqueue {
                    thread: thread.to_string(),
                    queued: queued_id.to_string(),
                })?;
                match refused(&reply) {
                    None => {
                        eprintln!("Taken back.");
                        return Ok(None);
                    }
                    // It went already: its turn is followed, and Ctrl-C stops it.
                    Some("no-queued") => continue,
                    // The thread is gone, or Lever cannot say: there is nothing to wait for here.
                    Some(_) => return Ok(None),
                }
            }
            Happening::EndOfInput | Happening::Line(_) => continue,
        };
        let ServerMessage::Event(event) = msg else {
            continue;
        };
        match event {
            Event::Deleted { thread: tid } if tid == thread => {
                eprintln!("Not sent: the thread was deleted.");
                return Ok(None);
            }
            Event::Queued {
                thread: tid, queued, ..
            } if tid == thread && queued.id == queued_id => match queued.state.as_str() {
                "sent" => went = true,
                "dropped" => {
                    eprintln!("Not sent: the turn before it was stopped.");
                    return Ok(None);
                }
                "removed" => {
                    eprintln!("Taken back.");
                    return Ok(None);
                }
                _ => {}
            },
            Event::Message { thread: tid, turn, .. } if went && tid == thread => return Ok(Some(turn)),
            _ => {}
        }
    }
}

struct WatchStart {
    turn: Option<u64>,
    answer: Answer,
    typing: Typing,
    waiting: Vec<(u64, RequestWire)>,
}

fn event_thread(event: &Event) -> Option<&str> {
    match event {
        Event::Archived { thread, .. }
        | Event::Deleted { thread }
        | Event::ThreadUpdated { thread, .. }
        | Event::TitleFailed { thread, .. }
        | Event::Message { thread, .. }
        | Event::TurnContext { thread, .. }
        | Event::TurnShares { thread, .. }
        | Event::ShareRequest { thread, .. }
        | Event::Text { thread, .. }
        | Event::Steered { thread, .. }
        | Event::Queued { thread, .. }
        | Event::Act { thread, .. }
        | Event::Note { thread, .. }
        | Event::Request { thread, .. }
        | Event::Subagent { thread, .. }
        | Event::SubagentText { thread, .. }
        | Event::SubagentAct { thread, .. }
        | Event::Done { thread, .. }
        | Event::Stopped { thread, .. }
        | Event::Failed { thread, .. }
        | Event::Interrupted { thread, .. } => Some(thread.as_str()),
        Event::Commands { thread, .. } => thread.as_deref(),
        Event::Wait { wait, .. } => Some(wait.thread.as_str()),
        Event::Activity { .. }
        | Event::Threads { .. }
        | Event::Models(_)
        | Event::FreeModels { .. }
        | Event::Instances(_)
        | Event::Unknown => None,
    }
}

/// Writes a turn's answer and acts as they come, until the turn and any of
/// its subagents end. Ctrl-C stops the turn (and any working subagents):
/// Lever is asked to, and their end is waited for. A second Ctrl-C does not
/// wait. A request of the thread (or a subagent) is shown as it comes, and
/// on a terminal its answer is asked for, one request at a time: `waiting`
/// are those that already wait. With no turn and no working subagent, what
/// is watched is what waits, until nothing does. `last` is how the thread
/// last ended, and a turn followed here that ends changes it, though the
/// person leaves after.
fn watch(
    lever: &mut Connection,
    thread: &str,
    start: WatchStart,
    subagents: &mut Subagents,
    last: &mut Ended,
) -> Result<Option<Ended>> {
    let WatchStart {
        mut turn,
        mut answer,
        typing,
        waiting,
    } = start;
    let prompted = std::io::stdin().is_terminal();
    // Only requests are watched here, not a turn or subagent of the person's:
    // Ctrl-C turns down the one asked for, by stopping its own turn, and the
    // prompt comes back at once, unless a turn followed goes on, which is
    // followed to its end.
    let only_requests = turn.is_none() && !subagents.working_on(thread);
    let mut stopping = false;
    // Whether the whole thread was told to stop, not only the turn followed.
    let mut thread_stopped = false;
    // The request whose answer is asked for here, and the answers it offers.
    let mut asking: Option<Asking> = None;
    // The request taken up here, until Lever says how it ended: no other
    // is asked for before.
    let mut taken: Option<(u64, RequestWire)> = None;
    // Requests that wait, by ID, and those still to be asked here, in order.
    let mut open: Vec<String> = Vec::new();
    let mut queued: VecDeque<(u64, RequestWire)> = VecDeque::new();
    // A Stop asked here ends the watch as stopped, though the turn had
    // ended before: what was stopped is its subagents.
    let stopped_or = |stopping: bool, ended: Ended| {
        if stopping && ended != Ended::Failed {
            Ended::Stopped
        } else {
            ended
        }
    };
    for (req_turn, request) in waiting {
        open.push(plain(&request.id).into_owned());
        if prompted {
            queued.push_back((req_turn, request));
        } else {
            let sub_title = subagents.title_for_request(&request);
            show_request(&mut answer, &request, thread, false, sub_title)?;
        }
    }
    // How the turn ended, once it has while a request asked for here or a
    // subagent still works: those finish before the prompt comes back.
    let mut ended: Option<Ended> = None;
    // How the turn the watch began on ended: what the run says, whatever
    // turn the harness begins after it.
    let own = turn;
    let mut own_end: Option<Ended> = None;
    loop {
        if (turn.is_none() || ended.is_some()) && (!prompted || open.is_empty()) && !subagents.working_on(thread) {
            answer.end()?;
            return Ok(Some(stopped_or(stopping, own_end.or(ended).unwrap_or(*last))));
        }
        if asking.is_none()
            && taken.is_none()
            && !stopping
            && let Some((req_turn, request)) = queued.pop_front()
        {
            let sub_title = subagents.title_for_request(&request);
            show_request(&mut answer, &request, thread, true, sub_title)?;
            let req_id = plain(&request.id).into_owned();
            let answers = answers_of(&request);
            if request.kind == "question" && !request.questions.is_empty() {
                asking = Some(Asking::Questions {
                    request: req_id,
                    questions: request.questions.clone(),
                    index: 0,
                    responses: BTreeMap::new(),
                    can_skip: answers.iter().any(|a| a == "no"),
                });
            } else {
                asking = Some(Asking::Choice {
                    request: req_id,
                    answers,
                });
            }
            taken = Some((req_turn, request));
        }
        let now = if stopping {
            Typing::Waits
        } else if asking.is_some() {
            Typing::Wanted
        } else {
            typing
        };
        let msg = match lever.next(now)? {
            Happening::Server(msg) => *msg,
            Happening::Interrupt if stopping => return Ok(Some(Ended::Stopped)),
            Happening::Interrupt => {
                let was_asking = asking.take().is_some();
                if was_asking {
                    eprintln!();
                }
                if only_requests {
                    // The request asked for is turned down, by stopping its own turn, or
                    // else the turn followed is stopped. What else waits, and is not of
                    // the turn stopped, says how to answer it, and is asked for no more.
                    let running = turn.filter(|_| ended.is_none());
                    // A request answered here, whose answer Lever has yet to confirm,
                    // is not the one Ctrl-C is for.
                    let asked_turn = taken.as_ref().filter(|_| was_asking).map(|(t, _)| *t);
                    let stopped = asked_turn.or(running);
                    // With neither, there is nothing to stop.
                    if let Some(stopped) = stopped {
                        lever.stop(thread, stopped)?;
                    }
                    for (_, request) in queued.drain(..).filter(|(req_turn, _)| Some(*req_turn) != stopped) {
                        let sub_title = subagents.title_for_request(&request);
                        show_request(&mut answer, &request, thread, false, sub_title)?;
                    }
                    open.clear();
                    taken = None;
                    // A turn followed that goes on is followed to its end, which
                    // brings the prompt back, and when it is the turn stopped, its
                    // end is waited for as the person's own turn's is. Otherwise
                    // the prompt comes back now.
                    if running.is_some() {
                        stopping = running == stopped;
                        continue;
                    }
                    answer.end()?;
                    return Ok(Some(ended.unwrap_or(*last)));
                }
                stopping = true;
                // By its number, so a stop that comes after this turn ended does not reach the one after it.
                // Once it has, what holds the watch is the thread's subagents, of
                // whichever turn: the thread is stopped.
                match turn.filter(|_| ended.is_none()) {
                    Some(turn) => lever.stop(thread, turn)?,
                    None => {
                        lever.send(&ClientRequest::Stop {
                            thread: thread.to_string(),
                            turn: None,
                        })?;
                        thread_stopped = true;
                    }
                }
                continue;
            }
            Happening::EndOfInput => {
                if asking.take().is_some() {
                    eprintln!();
                }
                answer.end()?;
                return Ok(None);
            }
            Happening::Line(line) => {
                match asking.take() {
                    Some(Asking::Choice { request, answers }) => {
                        let chosen = line.trim();
                        if answers.iter().any(|a| a == chosen) {
                            lever.send(&ClientRequest::Answer {
                                thread: thread.to_string(),
                                request,
                                answer: chosen.to_string(),
                                responses: None,
                            })?;
                        } else {
                            eprint!("Answer [{}]: ", answers.join("/"));
                            let _ = stderr().flush();
                            asking = Some(Asking::Choice { request, answers });
                        }
                    }
                    Some(Asking::Questions {
                        request,
                        questions,
                        mut index,
                        mut responses,
                        can_skip,
                    }) => {
                        let trimmed = line.trim();
                        if can_skip && trimmed.eq_ignore_ascii_case("no") {
                            lever.send(&ClientRequest::Answer {
                                thread: thread.to_string(),
                                request,
                                answer: "no".to_string(),
                                responses: None,
                            })?;
                        } else if let Some(q) = questions.get(index)
                            && let Some(resolved) = resolve_cli_question_input(q, trimmed)
                        {
                            responses.insert(q.id.clone(), resolved);
                            index += 1;
                            if index < questions.len() {
                                prompt_question_step(&questions[index], index, questions.len(), can_skip);
                                asking = Some(Asking::Questions {
                                    request,
                                    questions,
                                    index,
                                    responses,
                                    can_skip,
                                });
                            } else {
                                lever.send(&ClientRequest::Answer {
                                    thread: thread.to_string(),
                                    request,
                                    answer: "reply".to_string(),
                                    responses: Some(responses),
                                })?;
                            }
                        } else if let Some(q) = questions.get(index) {
                            prompt_question_step(q, index, questions.len(), can_skip);
                            asking = Some(Asking::Questions {
                                request,
                                questions,
                                index,
                                responses,
                                can_skip,
                            });
                        }
                    }
                    None => {}
                }
                continue;
            }
        };
        let event = match msg {
            // What Lever said of an answer sent from here. One it refused
            // leaves the request to be asked for again, unless it waits no more:
            // Lever says so of it next.
            ServerMessage::Reply(reply) => {
                if let Some(code) = refused(&reply)
                    && code != "no-request"
                    && asking.is_none()
                    && let Some((req_turn, request)) = taken.take()
                    && open.iter().any(|r| r == &plain(&request.id))
                {
                    queued.push_front((req_turn, request));
                }
                continue;
            }
            ServerMessage::Event(event) => event,
        };
        if event_thread(&event) != Some(thread) {
            continue;
        }
        // Subagents and acts are handled uniformly across `watch` and `repl`.
        if subagents.handle_shared_event(&mut answer, &event)? {
            continue;
        }
        if let Event::Queued { queued, .. } = &event {
            show_queued(&mut answer, queued, thread)?;
            continue;
        }
        // A request is its thread's, whichever turn or subagent asked it.
        if let Event::Request {
            turn: req_turn,
            request,
            ..
        } = event
        {
            let id = plain(&request.id).into_owned();
            let sub_title = subagents.title_for_request(&request);
            if request.state == "waiting" {
                if !open.contains(&id) {
                    open.push(id);
                }
                // On a terminal, asked for when no other is.
                if prompted && !stopping {
                    queued.push_back((req_turn, request));
                } else {
                    show_request(&mut answer, &request, thread, false, sub_title)?;
                }
                continue;
            }
            open.retain(|r| r != &id);
            queued.retain(|(_, r)| plain(&r.id) != id);
            if taken.as_ref().is_some_and(|(_, r)| plain(&r.id) == id) {
                taken = None;
            }
            if asking.as_ref().is_some_and(|a| a.request_id() == id) {
                asking = None;
                eprintln!();
            }
            show_request(&mut answer, &request, thread, false, sub_title)?;
            continue;
        }
        // A turn that begins while only requests are watched, as one another
        // client sends, is watched from its message on, as is one the harness
        // begins after the turn watched ended, as when a subagent reports.
        if let Event::Message {
            turn: msg_turn,
            text,
            origin,
            ..
        } = &event
        {
            if (only_requests || origin.as_deref() == Some("harness")) && (turn.is_none() || ended.is_some()) {
                answer.end()?;
                answer.write(&format!("\n{}\n", message_line(origin.as_deref(), text)))?;
                turn = Some(*msg_turn);
                ended = None;
            }
            continue;
        }
        let end = match event {
            Event::Text {
                turn: ev_turn, text, ..
            } if Some(ev_turn) == turn => {
                answer.write(&plain(&text))?;
                continue;
            }
            Event::Note {
                turn: ev_turn, note, ..
            } if Some(ev_turn) == turn => {
                show_note(&mut answer, &note)?;
                continue;
            }
            // A message the Agent took into the turn, where it took it.
            Event::Steered {
                turn: ev_turn, steer, ..
            } if Some(ev_turn) == turn && ended.is_none() => {
                answer.end()?;
                answer.write(&format!("> {}\n", plain(&steer.text)))?;
                continue;
            }
            Event::Done { turn: ev_turn, .. } if Some(ev_turn) == turn && ended.is_none() => {
                answer.end()?;
                Ended::Done
            }
            Event::Stopped { turn: ev_turn, .. } if Some(ev_turn) == turn && ended.is_none() => {
                answer.end()?;
                eprintln!("Stopped.");
                Ended::Stopped
            }
            Event::Failed {
                turn: ev_turn, message, ..
            } if Some(ev_turn) == turn && ended.is_none() => {
                answer.end()?;
                eprintln!("crowbar-agent: The Agent gave no answer: {}", plain(&message));
                Ended::Failed
            }
            Event::Interrupted { turn: ev_turn, .. } if Some(ev_turn) == turn && ended.is_none() => {
                answer.end()?;
                eprintln!("Interrupted.");
                Ended::Failed
            }
            _ => continue,
        };
        *last = end;
        if own.is_some() && turn == own {
            own_end.get_or_insert(end);
        }
        // The turn followed has ended stopped while an older turn's subagent
        // still holds the watch: Ctrl-C was for all the watch shows, so the
        // thread is stopped.
        if stopping && !thread_stopped && subagents.working_on(thread) {
            lever.send(&ClientRequest::Stop {
                thread: thread.to_string(),
                turn: None,
            })?;
            thread_stopped = true;
        }
        // On a terminal, a request that still waits is asked for first, and
        // any working subagent keeps the watch open until it finishes.
        if (stopping || !prompted || open.is_empty()) && !subagents.working_on(thread) {
            return Ok(Some(stopped_or(stopping, own_end.unwrap_or(end))));
        }
        ended = Some(end);
    }
}

/// A thread that was resumed, as it stood.
struct Resumed {
    /// The turn that is still working, if one is.
    working: Option<u64>,
    /// Subagents of this thread that are still working, by Lever ID.
    working_subagents: HashSet<String>,
    /// Known titles of this thread's subagents, by Lever ID.
    subagent_titles: HashMap<String, String>,
    /// The answer as far as it was written.
    answer: Answer,
    /// How its newest turn ended, if it has.
    last: Ended,
    /// The requests of the thread that wait for the person, paired with their turn.
    waiting: Vec<(u64, RequestWire)>,
}

/// Follows a thread that is already there, and shows it as it stands.
/// Nothing when there is no such thread.
fn resume(lever: &mut Connection, thread: &str) -> Result<Option<Resumed>> {
    let reply = lever.request(&ClientRequest::Resume {
        thread: thread.to_string(),
    })?;
    if refused(&reply).is_some() {
        return Ok(None);
    }
    let Reply::Resumed(resumed) = reply else {
        return Ok(None);
    };
    let mut answer = Answer::new();
    let mut working_subagents = HashSet::new();
    let mut subagent_titles = HashMap::new();
    for turn in &resumed.turns {
        for sub in &turn.subagents {
            let sid = plain(&sub.id).into_owned();
            let title = plain(&sub.title).into_owned();
            if !sid.is_empty() && !title.is_empty() {
                subagent_titles.insert(sid.clone(), title);
            }
            if !sid.is_empty() && sub.state == "working" {
                working_subagents.insert(sid);
            }
        }
    }
    for turn in &resumed.turns {
        answer.write(&format!("{}\n", message_line(turn.origin.as_deref(), &turn.message)))?;
        for act in &turn.acts {
            show_act(&mut answer, act)?;
        }
        for sub in &turn.subagents {
            let sub_title = plain(&sub.title);
            show_subagent(&mut answer, sub)?;
            for act in &sub.acts {
                show_subagent_act(&mut answer, Some(sub_title.as_ref()), act)?;
            }
            for msg in &sub.messages {
                if msg.role == "answer" {
                    show_subagent_answer(&mut answer, Some(sub_title.as_ref()), &plain(&msg.text))?;
                }
            }
        }
        for request in &turn.requests {
            // One that waits is shown as the thread is watched, and answered there.
            if request.state != "waiting" {
                let sub_title = request
                    .subagent
                    .as_deref()
                    .and_then(|id| subagent_titles.get(plain(id).as_ref()))
                    .map(String::as_str);
                show_request(&mut answer, request, thread, false, sub_title)?;
            }
        }
        for note in &turn.notes {
            show_note(&mut answer, note)?;
        }
        write_answer(&mut answer, turn)?;
        if !turn.queued.is_empty() {
            answer.end()?;
        }
        for queued in &turn.queued {
            show_queued(&mut answer, queued, thread)?;
        }
        match turn.state.as_str() {
            // Its answer goes on from here.
            "working" => break,
            "stopped" => {
                answer.end()?;
                eprintln!("(stopped)");
            }
            "interrupted" => {
                answer.end()?;
                eprintln!("(interrupted)");
            }
            "failed" => {
                answer.end()?;
                let err = turn.error.as_deref().map(plain).unwrap_or_default();
                eprintln!("(the Agent gave no answer: {err})");
            }
            _ => answer.end()?,
        }
    }
    let newest = resumed.turns.last().map(|turn| turn.state.as_str()).unwrap_or_default();
    let working = resumed
        .turns
        .last()
        .filter(|_| newest == "working")
        .map(|turn| turn.turn);
    let last = if matches!(newest, "failed" | "interrupted") {
        Ended::Failed
    } else {
        Ended::Done
    };
    let waiting = resumed
        .turns
        .into_iter()
        .flat_map(|turn| {
            let number = turn.turn;
            turn.requests
                .into_iter()
                .filter(|request| request.state == "waiting")
                .map(move |request| (number, request))
        })
        .collect();
    Ok(Some(Resumed {
        working,
        working_subagents,
        subagent_titles,
        answer,
        last,
        waiting,
    }))
}

/// `crowbar-agent [--resume ID] [--harness ID] [--model M] "<request>"`: one turn, and out.
pub fn once(
    lever: &mut Connection,
    resumed: Option<&str>,
    instance: Option<&str>,
    model: Option<&str>,
    mode: Option<&str>,
    message: &str,
) -> Result<Ended> {
    // Lever says so itself when there is no such thread, so the thread's
    // record is not asked for only to be dropped.
    let mut thread = resumed.map(str::to_string);
    turn(
        lever,
        &mut thread,
        instance,
        model,
        mode,
        message,
        &mut Subagents::default(),
    )
}

/// How a thread the person left ends: as a failure when its newest turn got no answer.
fn left(last: Ended) -> Ended {
    if last == Ended::Failed {
        Ended::Failed
    } else {
        Ended::Done
    }
}

/// `crowbar-agent [--resume ID] [--harness ID] [--model M]`: a thread, a line at a time. A
/// thread starts with its first message, so leaving at once leaves none behind.
/// Ctrl-D leaves, and so does Ctrl-C between turns.
pub fn repl(
    lever: &mut Connection,
    resumed: Option<&str>,
    instance: Option<&str>,
    model: Option<&str>,
    mode: Option<&str>,
) -> Result<Ended> {
    let prompted = std::io::stdin().is_terminal();
    let mut thread = None;
    let mut pending_instance = instance.map(str::to_string);
    let mut pending_model = model.map(str::to_string);
    let mut pending_mode = mode.map(str::to_string);
    let mut last = Ended::Done;
    let mut subagents = Subagents::default();
    if let Some(resumed) = resumed {
        let Some(stood) = resume(lever, resumed)? else {
            return Ok(Ended::Failed);
        };
        last = stood.last;
        subagents.titles = stood.subagent_titles;
        subagents.working = stood
            .working_subagents
            .into_iter()
            .map(|id| (id, resumed.to_string()))
            .collect();
        if stood.working.is_some() || !stood.waiting.is_empty() || subagents.working_on(resumed) {
            // Ctrl-D leaves a turn or subagent that was working when the
            // thread was resumed, as it leaves one that begins after.
            let Some(ended) = watch(
                lever,
                resumed,
                WatchStart {
                    turn: stood.working,
                    answer: stood.answer,
                    typing: Typing::UntilItEnds,
                    waiting: stood.waiting,
                },
                &mut subagents,
                &mut last,
            )?
            else {
                return Ok(left(last));
            };
            last = ended;
        }
        thread = Some(resumed.to_string());
    } else if let Some(ended) = onboarding::ensure_model_choice(lever, instance, prompted)? {
        return Ok(ended);
    }
    loop {
        if prompted {
            eprint!("> ");
        }
        let line = loop {
            match lever.next(Typing::Wanted)? {
                Happening::Line(line) => break line,
                Happening::EndOfInput | Happening::Interrupt => {
                    if prompted {
                        eprintln!();
                    }
                    return Ok(left(last));
                }
                Happening::Server(msg) => match *msg {
                    ServerMessage::Reply(_) => {}
                    ServerMessage::Event(event) => {
                        let mut answer = Answer::new();
                        if subagents.handle_shared_event(&mut answer, &event)? {
                            continue;
                        }
                        match event {
                            Event::Message {
                                thread: tid,
                                turn: msg_turn,
                                text,
                                origin,
                                ..
                            } => {
                                answer.write(&format!("\n{}\n", message_line(origin.as_deref(), &text)))?;
                                let watched = watch(
                                    lever,
                                    &tid,
                                    WatchStart {
                                        turn: Some(msg_turn),
                                        answer,
                                        typing: Typing::UntilItEnds,
                                        waiting: Vec::new(),
                                    },
                                    &mut subagents,
                                    &mut last,
                                )?;
                                let Some(ended) = watched else {
                                    return Ok(left(last));
                                };
                                last = ended;
                                if prompted {
                                    eprint!("> ");
                                }
                            }
                            Event::Text { text, .. } => {
                                answer.write(&plain(&text))?;
                                answer.end()?;
                            }
                            Event::Note { note, .. } => {
                                show_note(&mut answer, &note)?;
                            }
                            // A request that comes while the prompt waits, as one after
                            // its turn does, is asked for here on a terminal, as one in a
                            // turn is, and the prompt comes back when nothing waits.
                            Event::Request {
                                thread: asked,
                                turn: req_turn,
                                request,
                            } if request.state == "waiting" && prompted => {
                                eprintln!();
                                let watched = watch(
                                    lever,
                                    &asked,
                                    WatchStart {
                                        turn: None,
                                        answer,
                                        typing: Typing::UntilItEnds,
                                        waiting: vec![(req_turn, request)],
                                    },
                                    &mut subagents,
                                    &mut last,
                                )?;
                                // A turn followed meanwhile ends as the thread's newest.
                                let Some(ended) = watched else {
                                    return Ok(left(last));
                                };
                                last = ended;
                                eprint!("> ");
                            }
                            Event::Request {
                                thread: tid, request, ..
                            } => {
                                let sub_title = subagents.title_for_request(&request);
                                show_request(&mut answer, &request, &tid, false, sub_title)?;
                            }
                            _ => {}
                        }
                    }
                },
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        last = turn(
            lever,
            &mut thread,
            pending_instance.as_deref(),
            pending_model.as_deref(),
            pending_mode.as_deref(),
            &line,
            &mut subagents,
        )?;
        if thread.is_some() {
            pending_instance = None;
            pending_model = None;
            pending_mode = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_ipc::protocol::RequestQuestionOption;

    #[test]
    fn resolves_cli_structured_question_inputs_for_single_multi_and_custom() {
        let single = RequestQuestion {
            id: "q-1".into(),
            header: Some("Color".into()),
            prompt: "Pick a color".into(),
            multi_select: false,
            options: vec![
                RequestQuestionOption {
                    id: "option-1".into(),
                    label: "Blue".into(),
                    description: None,
                    preview: None,
                },
                RequestQuestionOption {
                    id: "option-2".into(),
                    label: "Green".into(),
                    description: None,
                    preview: None,
                },
            ],
        };
        assert_eq!(resolve_cli_question_input(&single, ""), None);
        assert_eq!(resolve_cli_question_input(&single, "1").as_deref(), Some("Blue"));
        assert_eq!(
            resolve_cli_question_input(&single, "option-2").as_deref(),
            Some("Green")
        );
        assert_eq!(resolve_cli_question_input(&single, "Purple").as_deref(), Some("Purple"));

        let multi = RequestQuestion {
            id: "q-2".into(),
            header: Some("Checks".into()),
            prompt: "Select checks".into(),
            multi_select: true,
            options: vec![
                RequestQuestionOption {
                    id: "option-1".into(),
                    label: "Fmt".into(),
                    description: None,
                    preview: None,
                },
                RequestQuestionOption {
                    id: "option-2".into(),
                    label: "Clippy".into(),
                    description: None,
                    preview: None,
                },
                RequestQuestionOption {
                    id: "option-3".into(),
                    label: "Test".into(),
                    description: None,
                    preview: None,
                },
            ],
        };
        assert_eq!(resolve_cli_question_input(&multi, "1, 3").as_deref(), Some("Fmt, Test"));
        assert_eq!(
            resolve_cli_question_input(&multi, "option-2, Test").as_deref(),
            Some("Clippy, Test")
        );
        assert_eq!(
            resolve_cli_question_input(&multi, "custom note").as_deref(),
            Some("custom note")
        );
    }
}
