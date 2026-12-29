//! Interactive session driver for `crowbar-agent`: one turn and out, or a
//! thread a line at a time, watching live events and answering requests.

pub(crate) mod project;

use crate::cli::RetryChoice;
use crate::connection::{Connection, Happening, Typing, plain};
use crate::ended::Ended;
use crate::onboarding::{self, Selection};
use crate::render::{
    Answer, ThreadActivity, answers_of, message_line, no_answer, refused, show_act, show_delegate, show_move,
    show_note, show_pending_move, show_request, show_subagent, switched_on, task_origin, write_answer,
};
use crate::thread_choice::{Picked, ThreadPicker};
use crowbar_protocol::lever::{
    CHOOSE_ACCESS, CONTINUE_MESSAGE, ClientRequest, ErrorCode, Event, PendingMoveWire, QueuedState, Reply,
    RequestQuestion, RequestState, RequestWire, SendDelegate, SendRetry, ServerMessage, SubagentState, Switches,
    THREAD_CHOICE, TOOL_KEEP_NOTE, TOOL_REQUEST_THREAD, ThreadMoveWire, TurnFailure, TurnOrigin, TurnState, TurnWire,
};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::io::{Error, ErrorKind, IsTerminal, Result, Write, stderr};

enum Asking {
    Private {
        request: String,
        input: Box<crate::connection::PrivateInput>,
    },
    Choice {
        request: String,
        answers: Vec<String>,
    },
    Thread {
        request: String,
        picker: ThreadPicker,
    },
    Note {
        request: String,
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
            Asking::Note { request }
            | Asking::Choice { request, .. }
            | Asking::Thread { request, .. }
            | Asking::Questions { request, .. }
            | Asking::Private { request, .. } => request,
        }
    }
}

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

enum NextSelection {
    Keep,
    Clear,
    RefreshProject,
}

struct TurnOutcome {
    ended: Ended,
    selection: NextSelection,
}

fn build_send_request(
    thread: Option<&str>,
    cwd: Option<String>,
    selection: &Selection<'_>,
    delegate: Option<SendDelegate>,
    message: &str,
) -> ClientRequest {
    ClientRequest::Send {
        goal: None,
        conversation: None,
        request: None,
        draft_key: None,
        expected_mode: None,
        expected_start: if thread.is_none() {
            selection.project.clone()
        } else {
            None
        },
        project: None,
        thread: thread.map(str::to_string),
        retry: None,
        text: message.to_string(),
        cwd: if thread.is_none() { cwd } else { None },
        workspace: None,
        instance: selection.instance.map(str::to_string),
        mode: selection.mode_id().map(str::to_owned),
        model: selection.model.map(str::to_string),
        effort: None,
        switches: thread.is_none().then(Switches::new),
        shares: Vec::new(),
        images: Vec::new(),
        documents: Vec::new(),
        delegate: delegate.map(Box::new),
    }
}

/// Sends one message of the person's, and writes the answer as it comes, until
/// the turn ends. With no thread yet, the message starts one, and `thread` is
/// then its ID.
fn turn(
    lever: &mut Connection,
    thread: &mut Option<String>,
    selection: &Selection<'_>,
    delegate: Option<SendDelegate>,
    message: &str,
    activity: &mut ThreadActivity,
) -> Result<TurnOutcome> {
    let req = build_send_request(
        thread.as_deref(),
        thread.is_none().then(crate::connection::current_cwd).transpose()?,
        selection,
        delegate,
        message,
    );
    send(lever, thread, &req, activity)
}

fn send(
    lever: &mut Connection,
    thread: &mut Option<String>,
    req: &ClientRequest,
    activity: &mut ThreadActivity,
) -> Result<TurnOutcome> {
    let reply = deliver(lever, req)?;
    after_delivery(lever, thread, reply, activity)
}

fn deliver(lever: &mut Connection, req: &ClientRequest) -> Result<Reply> {
    lever.request(req).inspect_err(|error| {
        if error.kind() == ErrorKind::Interrupted {
            if matches!(req, ClientRequest::Send { expected_mode: Some(mode), .. } if mode == CHOOSE_ACCESS) {
                eprintln!("crowbar-agent: Left before Lever answered. We could not confirm whether Lever accepted the message. Check again with the same key.");
                return;
            }
            eprintln!(
                "crowbar-agent: Left before Lever answered. The message was sent, and the Agent may still answer it: `crowbar-agent --list` shows the thread if it began one, and `--resume` what became of it."
            );
        }
    })
}

fn after_delivery(
    lever: &mut Connection,
    thread: &mut Option<String>,
    reply: Reply,
    activity: &mut ThreadActivity,
) -> Result<TurnOutcome> {
    if let Some(code) = refused(&reply) {
        return Ok(TurnOutcome {
            ended: match code {
                ErrorCode::Working => Ended::Refused,
                ErrorCode::ProjectChanged => Ended::ProjectChanged,
                _ => Ended::Failed,
            },
            selection: if thread.is_none()
                && matches!(
                    code,
                    ErrorCode::ProjectError
                        | ErrorCode::InvalidModel
                        | ErrorCode::InvalidEffort
                        | ErrorCode::InvalidSwitch
                        | ErrorCode::InvalidMode
                ) {
                NextSelection::RefreshProject
            } else {
                NextSelection::Keep
            },
        });
    }
    let mut answer = Answer::new();
    let (begun, active_turn) = match reply {
        Reply::Sent { thread, turn, switches } => {
            show_switched_on(&switches);
            (thread, Some(turn))
        }
        Reply::Queued {
            thread: begun,
            queued,
            state,
            ..
        } => {
            *thread = Some(begun.clone());
            match wait_to_go(lever, &begun, &queued, state, activity)? {
                Waited::Went(turn) => (begun, Some(turn)),
                Waited::Taken(turn, text) => {
                    eprintln!("crowbar-agent: The Agent took your message into the turn it is working on.");
                    answer.steer(&text)?;
                    (begun, Some(turn))
                }
                Waited::Ended(ended) => {
                    return Ok(TurnOutcome {
                        ended,
                        selection: NextSelection::Clear,
                    });
                }
            }
        }
        _ => {
            return Ok(TurnOutcome {
                ended: Ended::Failed,
                selection: NextSelection::Keep,
            });
        }
    };
    // Capture the turn's outcome even if the user leaves (Ctrl-D) while a request or subagent remains.
    let mut last = Ended::Done;
    let ended = watch(
        lever,
        &begun,
        WatchStart {
            turn: active_turn,
            waiting_turn: None,
            answer,
            typing: Typing::Waits,
            waiting: Vec::new(),
        },
        activity,
        &mut last,
    );
    *thread = Some(begun);
    ended.map(|ended| TurnOutcome {
        ended: ended.unwrap_or(last),
        selection: NextSelection::Clear,
    })
}

enum Waited {
    Went(u64),
    Taken(u64, String),
    Ended(Ended),
}

/// Waits until a message sent while the thread worked is taken into the turn,
/// goes as a turn of its own, or will do neither. Ctrl-C takes back one that
/// waits for its own turn, and leaves one the harness already has.
fn wait_to_go(
    lever: &mut Connection,
    thread: &str,
    queued_id: &str,
    mut state: QueuedState,
    activity: &mut ThreadActivity,
) -> Result<Waited> {
    let mut went = false;
    if state.awaits_harness() {
        eprintln!(
            "crowbar-agent: The Agent is working on this thread. It reads your message when its current step ends."
        );
    } else {
        waits_behind();
    }
    loop {
        let msg = match lever.next(Typing::Waits)? {
            Happening::Server(msg) => *msg,
            Happening::Interrupt if state.awaits_harness() => {
                eprintln!(
                    "crowbar-agent: Left before the Agent read your message. It may still read it: `crowbar-agent --resume {}` shows what became of it.",
                    plain(thread)
                );
                return Ok(Waited::Ended(Ended::Stopped));
            }
            Happening::Interrupt => {
                let reply = lever.request(&ClientRequest::Unqueue {
                    thread: thread.to_string(),
                    queued: queued_id.to_string(),
                })?;
                match refused(&reply) {
                    None => {
                        eprintln!("Taken back.");
                        return Ok(Waited::Ended(Ended::Stopped));
                    }
                    // Already promoted to a turn; keep waiting for its Message event so watch() follows it.
                    Some(ErrorCode::NoQueued) => continue,
                    // Thread gone or unrecoverable error; stop waiting.
                    Some(_) => return Ok(Waited::Ended(Ended::Stopped)),
                }
            }
            Happening::EndOfInput | Happening::Line(_) => continue,
        };
        let ServerMessage::Event(event) = msg else {
            continue;
        };
        match event {
            Event::ThreadUpdated {
                thread: tid,
                mode: Some(mode),
                ..
            } if tid == thread => {
                activity.observed_mode = Some((tid, mode));
            }
            Event::Deleted { thread: tid, .. } if tid == thread => {
                eprintln!("Not sent: the thread was deleted.");
                return Ok(Waited::Ended(Ended::Stopped));
            }
            Event::Queued {
                thread: tid, queued, ..
            } if tid == thread && queued.id == queued_id => {
                match queued.state {
                    QueuedState::Sent => went = true,
                    QueuedState::Uncertain => {
                        eprintln!(
                            "Delivery uncertain. The Agent may have your message, and Lever won't send it again. Check the thread first."
                        );
                        return Ok(Waited::Ended(Ended::Failed));
                    }
                    QueuedState::Dropped => {
                        eprintln!("Not sent: the turn was stopped.");
                        return Ok(Waited::Ended(Ended::Stopped));
                    }
                    QueuedState::Removed => {
                        eprintln!("Taken back.");
                        return Ok(Waited::Ended(Ended::Stopped));
                    }
                    QueuedState::Queued if state.awaits_harness() => waits_behind(),
                    QueuedState::Queued
                    | QueuedState::Confirming
                    | QueuedState::Steering
                    | QueuedState::Going
                    | QueuedState::Other(_) => {}
                }
                state = queued.state;
            }
            Event::Steered {
                thread: tid,
                turn,
                queued: Some(taken),
                steer,
            } if tid == thread && taken == queued_id => return Ok(Waited::Taken(turn, steer.text)),
            Event::Message { thread: tid, turn, .. } if went && tid == thread => return Ok(Waited::Went(turn)),
            Event::Failed {
                thread: tid,
                message,
                failure: Some(failure),
                retry: Some(_),
                ..
            } if tid == thread && failure.stops_queue() => {
                still_waits(thread, &no_answer(Some(&failure), Some(&message)));
            }
            Event::Interrupted {
                thread: tid, failure, ..
            } if tid == thread => {
                let why = failure.as_ref().and_then(TurnFailure::reason);
                still_waits(thread, why.as_deref().unwrap_or("The turn before it was interrupted."));
            }
            _ => {}
        }
    }
}

fn waits_behind() {
    eprintln!(
        "crowbar-agent: The Agent is working on this thread. Your message waits, and goes as its own turn when the turns before it end. Ctrl-C takes it back."
    );
}

fn still_waits(thread: &str, why: &str) {
    eprintln!(
        "crowbar-agent: Your message still waits. {} It goes once you send the message before it again with `crowbar-agent retry {}`, or send another. Ctrl-C takes it back.",
        plain(why),
        plain(thread)
    );
}

struct WatchStart {
    turn: Option<u64>,
    waiting_turn: Option<u64>,
    answer: Answer,
    typing: Typing,
    waiting: Vec<(u64, RequestWire)>,
}

fn ask_note() {
    eprint!("Keep it [yes/no]: ");
    let _ = stderr().flush();
}

fn event_thread(event: &Event) -> Option<&str> {
    match event {
        Event::Archived { thread, .. }
        | Event::Deleted { thread, .. }
        | Event::PromptSuggestion { thread, .. }
        | Event::ThreadUpdated { thread, .. }
        | Event::ThreadMoved { thread, .. }
        | Event::TitleFailed { thread, .. }
        | Event::Message { thread, .. }
        | Event::TurnChanges { thread, .. }
        | Event::TurnShares { thread, .. }
        | Event::ShareRequest { thread, .. }
        | Event::Text { thread, .. }
        | Event::Steered { thread, .. }
        | Event::Queued { thread, .. }
        | Event::Act { thread, .. }
        | Event::ActOutput { thread, .. }
        | Event::Thought { thread, .. }
        | Event::Compaction { thread, .. }
        | Event::Note { thread, .. }
        | Event::NoteGone { thread, .. }
        | Event::Request { thread, .. }
        | Event::Task { thread, .. }
        | Event::Subagent { thread, .. }
        | Event::SubagentText { thread, .. }
        | Event::SubagentAct { thread, .. }
        | Event::Video { thread, .. }
        | Event::Done { thread, .. }
        | Event::Stopped { thread, .. }
        | Event::Failed { thread, .. }
        | Event::Interrupted { thread, .. } => Some(thread.as_str()),
        Event::Commands { thread, .. } => thread.as_deref(),
        Event::Wait { wait, .. } => Some(wait.thread.as_str()),
        Event::Activity { .. }
        | Event::Projects { .. }
        | Event::ThreadChanges { .. }
        | Event::ProjectScript(_)
        | Event::GoalsChanged { .. }
        | Event::NotesChanged { .. }
        | Event::FilesEdited { .. }
        | Event::Threads { .. }
        | Event::Models(_)
        | Event::FreeModels { .. }
        | Event::Instances(_)
        | Event::CapabilityStatus(_)
        | Event::Closed { .. }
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
    activity: &mut ThreadActivity,
    last: &mut Ended,
) -> Result<Option<Ended>> {
    let WatchStart {
        mut turn,
        mut waiting_turn,
        mut answer,
        mut typing,
        waiting,
    } = start;
    let prompted = std::io::stdin().is_terminal();
    // When watching only requests, Ctrl-C cancels the prompted request's turn instead of aborting the whole watch.
    let only_requests = turn.is_none() && !activity.working_on(thread);
    let mut stopping = false;
    let mut thread_stopped = false;
    let mut asking: Option<Asking> = None;
    let mut discarding: Option<Box<crate::connection::PrivateInput>> = None;
    // In-flight request awaiting Lever's Reply so refused answers re-queue and prompts serialize.
    let mut taken: Option<(u64, RequestWire)> = None;
    let mut open: Vec<String> = Vec::new();
    let mut queued: VecDeque<(u64, RequestWire)> = VecDeque::new();
    // Report Stopped if Ctrl-C cancelled lingering subagents after the main turn finished.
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
            if request.secret.is_some() {
                lever.end_piped_input();
                typing = Typing::Waits;
            }
            let sub_title = activity.title_for_request(&request);
            show_request(&mut answer, &request, thread, false, sub_title)?;
        }
    }
    let mut ended: Option<Ended> = None;
    // Preserve the initial turn's outcome even if the harness starts a follow-up turn after it.
    let own = waiting_turn.or(turn);
    let mut own_end: Option<Ended> = None;
    loop {
        if discarding.is_none()
            && (turn.is_none() || ended.is_some())
            && (!prompted || open.is_empty())
            && !activity.working_on(thread)
        {
            answer.end()?;
            return Ok(Some(stopped_or(stopping, own_end.or(ended).unwrap_or(*last))));
        }
        if asking.is_none()
            && discarding.is_none()
            && taken.is_none()
            && !stopping
            && let Some((req_turn, request)) = queued.pop_front()
        {
            let sub_title = activity.title_for_request(&request);
            show_request(&mut answer, &request, thread, true, sub_title)?;
            let req_id = plain(&request.id).into_owned();
            let answers = answers_of(&request);
            if request.kind == CHOOSE_ACCESS && answers.is_empty() {
                continue;
            }
            if let Some(secret) = &request.secret {
                if let Some(entry) = crate::connection::PrivateInput::open(&secret.fields) {
                    asking = Some(Asking::Private {
                        request: req_id,
                        input: Box::new(entry),
                    });
                } else {
                    eprintln!("  Could not secure terminal input. Declining.");
                    lever.send(&ClientRequest::AnswerSecret {
                        thread: thread.to_owned(),
                        request: req_id,
                        values: None,
                    })?;
                }
            } else if request.kind == TOOL_REQUEST_THREAD {
                asking = Some(Asking::Thread {
                    request: req_id,
                    picker: ThreadPicker::open(lever, thread, request.choice.as_deref())?,
                });
            } else if request.kind == TOOL_KEEP_NOTE {
                ask_note();
                asking = Some(Asking::Note { request: req_id });
            } else if request.kind == "question" && !request.questions.is_empty() {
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
        debug_assert!(asking.is_none() || taken.is_some());
        let now = if stopping {
            Typing::Waits
        } else if asking.is_some() || discarding.is_some() {
            Typing::Wanted
        } else {
            typing
        };
        let private = match asking.as_mut() {
            Some(Asking::Private { input, .. }) => Some(input.as_mut()),
            _ => discarding.as_deref_mut(),
        };
        let msg = match lever.next_with_private_input(now, private).inspect_err(|_| {
            let _ = activity.leave(&mut answer);
            if asking.is_some() {
                eprintln!();
            }
        })? {
            Happening::Server(msg) => *msg,
            Happening::Interrupt if stopping => {
                activity.leave(&mut answer)?;
                return Ok(Some(Ended::Stopped));
            }
            Happening::Interrupt => {
                discarding = None;
                let was_asking = asking.take().is_some();
                if was_asking {
                    eprintln!();
                }
                if only_requests {
                    let running = turn.filter(|_| ended.is_none());
                    // Only cancel `taken`'s turn if still prompting (`was_asking`), not if its answer is already in flight.
                    let asked_turn = taken.as_ref().filter(|_| was_asking).map(|(t, _)| *t);
                    let stopped = asked_turn.or(running);
                    if let Some(stopped) = stopped {
                        lever.stop(thread, stopped).inspect_err(|_| {
                            let _ = activity.leave(&mut answer);
                        })?;
                    }
                    for (_, request) in queued.drain(..).filter(|(req_turn, _)| Some(*req_turn) != stopped) {
                        let sub_title = activity.title_for_request(&request);
                        show_request(&mut answer, &request, thread, false, sub_title)?;
                    }
                    open.clear();
                    taken = None;
                    // Keep watching any still-running turn; set `stopping` only if that turn itself was stopped.
                    if running.is_some() {
                        stopping = running == stopped;
                        continue;
                    }
                    answer.end()?;
                    return Ok(Some(ended.unwrap_or(*last)));
                }
                stopping = true;
                // Target the active turn number so a late stop never hits the next turn; stop the thread if only subagents remain.
                let sent = match turn.filter(|_| ended.is_none()) {
                    Some(turn) => lever.stop(thread, turn),
                    None => {
                        thread_stopped = true;
                        lever.send(&ClientRequest::Stop {
                            thread: thread.to_string(),
                            turn: None,
                        })
                    }
                };
                sent.inspect_err(|_| {
                    let _ = activity.leave(&mut answer);
                })?;
                continue;
            }
            Happening::EndOfInput => {
                if asking.take().is_some() {
                    eprintln!();
                }
                activity.leave(&mut answer)?;
                return Ok(None);
            }
            Happening::Line(line) => {
                if discarding.take().is_some() {
                    eprintln!();
                    continue;
                }
                match asking.take() {
                    Some(Asking::Private { request, mut input }) => {
                        if let Some(message) = input.accept(thread, &request, line) {
                            drop(input);
                            lever.send(&message)?;
                        } else {
                            asking = Some(Asking::Private { request, input });
                        }
                    }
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
                    Some(Asking::Thread { request, mut picker }) => match picker.accept(&line) {
                        Some(picked) => {
                            let (answer, chosen) = match picked {
                                Picked::Thread(id) => ("once", Some(BTreeMap::from([(THREAD_CHOICE.into(), id)]))),
                                Picked::None => ("no", None),
                            };
                            lever.send(&ClientRequest::Answer {
                                thread: thread.to_string(),
                                request,
                                answer: answer.into(),
                                responses: chosen,
                            })?;
                        }
                        None => asking = Some(Asking::Thread { request, picker }),
                    },
                    Some(Asking::Note { request }) => {
                        let answer = match line.trim().to_ascii_lowercase().as_str() {
                            "yes" => "once",
                            "no" => "no",
                            _ => {
                                ask_note();
                                asking = Some(Asking::Note { request });
                                continue;
                            }
                        };
                        lever.send(&ClientRequest::Answer {
                            thread: thread.to_string(),
                            request,
                            answer: answer.into(),
                            responses: None,
                        })?;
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
        let event = match msg.into_event() {
            // Re-queue the prompt if Lever refused our answer while the request is still open (except "no-request").
            Err(reply) => {
                if let Some(code) = refused(&reply)
                    && *code != ErrorCode::NoRequest
                    && !(code == &ErrorCode::StorageError && taken.as_ref().is_some_and(|(_, r)| r.secret.is_some()))
                    && asking.is_none()
                    && let Some((req_turn, request)) = taken.take()
                    && open.iter().any(|r| r == &plain(&request.id))
                {
                    queued.push_front((req_turn, request));
                }
                continue;
            }
            Ok(event) => event,
        };
        if event_thread(&event) != Some(thread) {
            continue;
        }
        if activity.handle_shared_event(&mut answer, &event)? {
            continue;
        }
        if let Event::ThreadUpdated {
            thread,
            mode: Some(mode),
            ..
        } = &event
        {
            activity.observed_mode = Some((thread.clone(), mode.clone()));
        }
        if let Event::Queued { queued, .. } = &event {
            activity.show_queued(&mut answer, queued, thread)?;
            continue;
        }
        if let Event::ThreadMoved { moved, .. } = &event {
            show_move(&mut answer, moved)?;
            continue;
        }
        // Accept requests from any turn or subagent on this thread, not only the watched turn.
        if let Event::Request {
            turn: req_turn,
            request,
            ..
        } = event
        {
            let id = plain(&request.id).into_owned();
            let sub_title = activity.title_for_request(&request);
            if request.state == RequestState::Waiting {
                if !open.contains(&id) {
                    open.push(id);
                }
                if prompted && !stopping {
                    queued.push_back((req_turn, request));
                } else {
                    if !prompted && request.secret.is_some() {
                        lever.end_piped_input();
                        typing = Typing::Waits;
                    }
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
                match asking.take() {
                    Some(Asking::Private { mut input, .. }) => {
                        if input.discard_pending() {
                            discarding = Some(input);
                        }
                    }
                    Some(_) => lever.start_terminal_choice()?,
                    None => {}
                }
                eprintln!();
            }
            show_request(&mut answer, &request, thread, false, sub_title)?;
            if discarding.is_some() {
                eprintln!("  Input discarded. Press Enter to continue.");
            }
            continue;
        }
        if let Event::Message {
            turn: msg_turn,
            text,
            origin,
            sender,
            delegate,
            ..
        } = &event
        {
            let overlaps = matches!(origin, Some(TurnOrigin::Harness))
                && turn.is_some_and(|number| number < *msg_turn)
                && ended.is_none()
                && waiting_turn.is_none();
            if overlaps
                || (only_requests || sender.is_some() || origin.as_ref().is_some_and(starts_unasked))
                    && (turn.is_none() || ended.is_some())
            {
                if overlaps {
                    waiting_turn = turn;
                }
                answer.end()?;
                answer.write(&format!("\n{}\n", message_line(origin.as_ref(), sender.as_ref(), text)))?;
                if let Some(delegate) = delegate {
                    show_delegate(&mut answer, delegate)?;
                }
                turn = Some(*msg_turn);
                ended = None;
            } else if Some(*msg_turn) == turn
                && let Some(delegate) = delegate
            {
                show_delegate(&mut answer, delegate)?;
            }
            continue;
        }
        let ends = |number| Some(number) == waiting_turn || Some(number) == turn && ended.is_none();
        let (finished, end) = match event {
            Event::Text {
                turn: ev_turn, text, ..
            } if Some(ev_turn) == turn => {
                answer.text(&plain(&text))?;
                continue;
            }
            Event::Note {
                turn: ev_turn, note, ..
            } if Some(ev_turn) == turn => {
                show_note(&mut answer, &note)?;
                continue;
            }
            Event::Steered {
                turn: ev_turn, steer, ..
            } if Some(ev_turn) == turn && ended.is_none() => {
                answer.steer_from(steer.sender.as_ref(), &steer.text)?;
                continue;
            }
            Event::Done { turn: ev_turn, .. } if ends(ev_turn) => {
                answer.end()?;
                (ev_turn, Ended::Done)
            }
            Event::Stopped { turn: ev_turn, .. } if ends(ev_turn) => {
                answer.end()?;
                eprintln!("Stopped.");
                (ev_turn, Ended::Stopped)
            }
            Event::Failed {
                turn: ev_turn,
                message,
                failure,
                retry,
                ..
            } if ends(ev_turn) => {
                answer.end()?;
                eprintln!(
                    "crowbar-agent: The Agent gave no answer: {}",
                    no_answer(failure.as_ref(), Some(&message))
                );
                activity.unanswered(
                    thread,
                    &TurnState::Failed,
                    failure.as_ref(),
                    Some(&message),
                    retry.as_ref(),
                );
                (ev_turn, Ended::Failed)
            }
            Event::Interrupted {
                turn: ev_turn,
                failure,
                retry,
                ..
            } if ends(ev_turn) => {
                answer.end()?;
                match failure.as_ref().and_then(TurnFailure::reason) {
                    Some(reason) => eprintln!("Interrupted. {}", plain(&reason)),
                    None => eprintln!("Interrupted."),
                }
                activity.unanswered(thread, &TurnState::Interrupted, failure.as_ref(), None, retry.as_ref());
                (ev_turn, Ended::Failed)
            }
            _ => continue,
        };
        *last = end;
        if Some(finished) == own {
            own_end.get_or_insert(end);
        }
        if Some(finished) == waiting_turn {
            waiting_turn = None;
            continue;
        }
        if let Some(prompt) = waiting_turn.take() {
            turn = Some(prompt);
            answer.write(&format!("[Turn {prompt}]\n"))?;
            continue;
        }
        // Active turn stopped, so escalate to a thread-wide stop if an older turn's subagent still runs.
        if stopping && !thread_stopped && activity.working_on(thread) {
            lever.send(&ClientRequest::Stop {
                thread: thread.to_string(),
                turn: None,
            })?;
            thread_stopped = true;
        }
        if discarding.is_none() && (stopping || !prompted || open.is_empty()) && !activity.working_on(thread) {
            return Ok(Some(stopped_or(stopping, own_end.unwrap_or(end))));
        }
        ended = Some(end);
    }
}

/// A thread that was resumed, as it stood.
struct Resumed {
    /// The turn that is still working, if one is.
    working: Option<u64>,
    waiting_turn: Option<u64>,
    /// The answer as far as it was written.
    answer: Answer,
    /// How its newest turn ended, if it has.
    last: Ended,
    /// The requests of the thread that wait for the person, paired with their turn.
    waiting: Vec<(u64, RequestWire)>,
}

#[derive(Debug, PartialEq, Eq)]
enum ResumedItem<'a> {
    Move(&'a ThreadMoveWire),
    Turn(&'a TurnWire),
    PendingMove(&'a PendingMoveWire),
}

fn resumed_timeline<'a>(
    turns: &'a [TurnWire],
    moves: &'a [ThreadMoveWire],
    pending_move: Option<&'a PendingMoveWire>,
) -> Vec<ResumedItem<'a>> {
    let mut items = Vec::with_capacity(turns.len() + moves.len() + usize::from(pending_move.is_some()));
    let mut placed = HashSet::new();
    let mut working = false;
    for turn in turns {
        for (idx, moved) in moves.iter().enumerate() {
            if moved.turn == turn.turn {
                items.push(ResumedItem::Move(moved));
                placed.insert(idx);
            }
        }
        items.push(ResumedItem::Turn(turn));
        working |= turn.state == TurnState::Working;
    }
    if !working {
        for (idx, moved) in moves.iter().enumerate() {
            if !placed.contains(&idx) {
                items.push(ResumedItem::Move(moved));
            }
        }
        if let Some(pending) = pending_move {
            items.push(ResumedItem::PendingMove(pending));
        }
    }
    items
}

/// Reads whole each text of `turn` that Lever sent cut short. A text Lever
/// no longer has as it was cut, because the harness changed it since, is
/// left cut, ending with an ellipsis: an event that follows says what it
/// became.
fn read_cut_texts(lever: &mut Connection, thread: &str, turn: &mut TurnWire) -> Result<()> {
    for cut in std::mem::take(&mut turn.cut) {
        let Some(text) = turn.text_mut(cut.name()) else {
            continue;
        };
        let mut whole = std::mem::take(text);
        while (whole.len() as u64) < cut.bytes {
            let request = ClientRequest::ReadText {
                thread: thread.to_string(),
                turn: turn.turn,
                text: cut.text,
                act: cut.act.clone(),
                thought: cut.thought.clone(),
                subagent: cut.subagent.clone(),
                index: cut.index,
                offset: whole.len() as u64,
            };
            let follows = match lever.request(&request)? {
                Reply::Text(slice) => {
                    let follows = slice.thread == thread
                        && slice.turn == turn.turn
                        && slice.text == cut.text
                        && slice.act == cut.act
                        && slice.thought == cut.thought
                        && slice.subagent == cut.subagent
                        && slice.index == cut.index
                        && slice.offset == whole.len() as u64
                        && slice.bytes == cut.bytes
                        && !slice.slice.is_empty();
                    if follows {
                        whole.push_str(&slice.slice);
                    }
                    follows
                }
                _ => false,
            };
            if !follows {
                whole.push('…');
                break;
            }
        }
        if let Some(text) = turn.text_mut(cut.name()) {
            *text = whole;
        }
    }
    Ok(())
}

fn show_switched_on(switches: &Switches) {
    if let Some(names) = switched_on(switches) {
        eprintln!("Switched on: {names}");
    }
}

/// Follows a thread that is already there, and shows it as it stands.
/// Nothing when there is no such thread.
fn resume(
    lever: &mut Connection,
    thread: &str,
    project: Option<&str>,
    activity: &mut ThreadActivity,
) -> Result<Option<Resumed>> {
    let reply = lever.request(&ClientRequest::Resume {
        thread: thread.to_string(),
        conversation: project.map(str::to_owned),
    })?;
    if refused(&reply).is_some() {
        return Ok(None);
    }
    let Reply::Resumed(mut resumed) = reply else {
        return Ok(None);
    };
    if let Some(id) = resumed.mode.as_deref() {
        if project.is_some() {
            activity.observed_mode = Some((thread.to_owned(), id.to_owned()));
        } else {
            onboarding::show_access(id);
        }
    }
    show_switched_on(&resumed.switches);
    if resumed.copy.as_ref().is_some_and(|copy| copy.copy_removed) {
        eprintln!("{}", crowbar_protocol::lever::COPY_REMOVED);
    }
    let mut more = resumed.more;
    while more {
        let Some(before) = resumed.turns.first().map(|turn| turn.turn) else {
            break;
        };
        let reply = lever.request(&ClientRequest::ReadTurns {
            thread: thread.to_string(),
            before,
        })?;
        if refused(&reply).is_some() {
            return Ok(None);
        }
        let Reply::Turns(part) = reply else {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "Lever did not send the thread's older turns",
            ));
        };
        let in_order = part.turns.windows(2).all(|pair| pair[0].turn < pair[1].turn);
        if part.thread != thread || !in_order || part.turns.last().is_some_and(|turn| turn.turn >= before) {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "Lever sent turns that are not older",
            ));
        }
        more = part.more && !part.turns.is_empty();
        let mut turns = part.turns;
        turns.append(&mut resumed.turns);
        resumed.turns = turns;
    }
    for turn in &mut resumed.turns {
        read_cut_texts(lever, thread, turn)?;
    }
    let mut answer = Answer::new();
    if let Some(parent) = &resumed.parent {
        eprintln!("[task] {}", task_origin(parent));
    }
    for turn in &resumed.turns {
        for sub in &turn.subagents {
            let sid = plain(&sub.id).into_owned();
            let title = plain(&sub.title).into_owned();
            if !sid.is_empty() && !title.is_empty() {
                activity.titles.insert(sid.clone(), title);
            }
            if !sid.is_empty() && sub.state == SubagentState::Working {
                activity.working.insert(sid, thread.to_string());
            }
        }
    }
    let mut active = resumed
        .turns
        .iter()
        .rev()
        .filter(|turn| turn.state == TurnState::Working);
    let working = active.next().map(|turn| turn.turn);
    let waiting_turn = active.next().map(|turn| turn.turn);
    let latest = resumed.turns.last().map(|turn| turn.turn);
    for item in resumed_timeline(&resumed.turns, &resumed.moves, resumed.pending_move.as_ref()) {
        match item {
            ResumedItem::Move(moved) => show_move(&mut answer, moved)?,
            ResumedItem::PendingMove(pending) => show_pending_move(&mut answer, pending)?,
            ResumedItem::Turn(turn) => {
                answer.write(&format!(
                    "{}\n",
                    message_line(turn.origin.as_ref(), turn.sender.as_ref(), &turn.message)
                ))?;
                if let Some(delegate) = &turn.delegate {
                    show_delegate(&mut answer, delegate)?;
                }
                for act in &turn.acts {
                    show_act(&mut answer, thread, None, act)?;
                }
                activity.show_tasks(&mut answer, thread, &turn.tasks)?;
                for sub in &turn.subagents {
                    show_subagent(&mut answer, sub)?;
                    for act in &sub.acts {
                        show_act(&mut answer, thread, Some(&sub.title), act)?;
                    }
                    activity.resume_subagent_answers(&mut answer, sub)?;
                }
                for request in &turn.requests {
                    if request.state != RequestState::Waiting {
                        let sub_title = request
                            .subagent
                            .as_deref()
                            .and_then(|id| activity.titles.get(plain(id).as_ref()))
                            .map(String::as_str);
                        show_request(&mut answer, request, thread, false, sub_title)?;
                    }
                }
                for note in turn.notes.iter().filter(|note| note.told.is_none()) {
                    show_note(&mut answer, note)?;
                }
                write_answer(&mut answer, turn)?;
                if !turn.queued.is_empty() && turn.state != TurnState::Working {
                    answer.end()?;
                }
                for queued in &turn.queued {
                    activity.show_queued(&mut answer, queued, thread)?;
                }
                match &turn.state {
                    TurnState::Working if Some(turn.turn) == latest => {}
                    TurnState::Working => answer.end()?,
                    TurnState::Stopped => {
                        answer.end()?;
                        eprintln!("(stopped)");
                    }
                    TurnState::Interrupted => {
                        answer.end()?;
                        match turn.failure.as_ref().and_then(TurnFailure::reason) {
                            Some(reason) => eprintln!("(interrupted: {})", plain(&reason)),
                            None => eprintln!("(interrupted)"),
                        }
                    }
                    TurnState::Failed => {
                        answer.end()?;
                        let why = no_answer(turn.failure.as_ref(), turn.error.as_deref());
                        eprintln!("(the Agent gave no answer: {why})");
                    }
                    TurnState::Done | TurnState::Other(_) => answer.end()?,
                }
            }
        }
    }
    if let Some(prompt) = working.filter(|turn| Some(*turn) != latest) {
        answer.write(&format!("[Turn {prompt}]\n"))?;
    }
    let newest = resumed.current();
    if let Some(turn) = newest {
        activity.unanswered(
            thread,
            &turn.state,
            turn.failure.as_ref(),
            turn.error.as_deref(),
            turn.retry.as_ref(),
        );
    }
    let last = if matches!(
        newest.map(|turn| &turn.state),
        Some(TurnState::Failed | TurnState::Interrupted)
    ) {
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
                .filter(|request| request.state == RequestState::Waiting)
                .map(move |request| (number, request))
        })
        .collect();
    Ok(Some(Resumed {
        working,
        waiting_turn,
        answer,
        last,
        waiting,
    }))
}

/// `crowbar-agent [--resume ID] [--harness ID] [--model M] [--delegate TARGET] "<request>"`: one turn, and out.
pub(crate) fn once(
    lever: &mut Connection,
    resumed: Option<&str>,
    instance: Option<&str>,
    model: Option<&str>,
    mode: Option<&str>,
    delegate: Option<&str>,
    message: &str,
) -> Result<Ended> {
    // Skip `resume()` round-trip here; `Send` validates the thread ID directly on Lever.
    let mut selection = Selection {
        instance,
        model,
        mode: mode.map(str::to_owned),
        ..Default::default()
    };
    if resumed.is_none() {
        if let Some(ended) = onboarding::ensure_model_choice(lever, &mut selection, false, true)? {
            return Ok(ended);
        }
    } else if let Some(id) = mode {
        onboarding::show_access(id);
    }
    let mut thread = resumed.map(str::to_string);
    let target = delegate.map(|name| SendDelegate::Named { name: name.to_string() });
    turn(
        lever,
        &mut thread,
        &selection,
        target,
        message,
        &mut ThreadActivity::default(),
    )
    .map(|outcome| outcome.ended)
}

pub(crate) fn retry(lever: &mut Connection, thread: &str, choice: &RetryChoice) -> Result<Ended> {
    retry_in(lever, thread, choice, &mut ThreadActivity::default(), None)
}

fn retry_move(
    lever: &mut Connection,
    record: &crowbar_protocol::lever::ResumedWire,
    instance: &str,
    model: Option<&str>,
) -> Result<Option<Box<crowbar_protocol::lever::RetryMove>>> {
    let Some(mode) = record.mode.as_deref() else {
        return Ok(None);
    };
    if record.instance.as_deref() == Some(instance) || record.current().is_some_and(|turn| turn.delegate.is_some()) {
        return Ok(None);
    }
    let Reply::Instances(snapshot) = lever.request(&ClientRequest::Instances)? else {
        return Ok(None);
    };
    let Some(target) = snapshot
        .instances
        .iter()
        .find(|i| i.config.id == instance && i.retry_mode(mode).is_some())
    else {
        return Ok(None);
    };
    let reply = lever.request(&ClientRequest::Models {
        instance: Some(instance.to_owned()),
        cwd: Some(record.cwd.clone()),
        refresh: false,
        include_hidden: false,
    })?;
    let Reply::Models { offer, .. } = reply else {
        return Ok(None);
    };
    let found = target
        .retry_models(mode, &offer)
        .filter(|m| model.is_none_or(|id| m.id == id))
        .min_by_key(|m| Some(&m.id) != offer.default_model.as_ref());
    Ok(found.map(|chosen| {
        Box::new(crowbar_protocol::lever::RetryMove {
            instance: instance.to_owned(),
            model: chosen.id.clone(),
            cwd: record.cwd.clone(),
            mode: mode.to_owned(),
        })
    }))
}

fn retry_in(
    lever: &mut Connection,
    thread: &str,
    choice: &RetryChoice,
    activity: &mut ThreadActivity,
    mut project: Option<&mut project::Destination>,
) -> Result<Ended> {
    let reply = lever.request(&ClientRequest::Resume {
        thread: thread.to_string(),
        conversation: project.as_ref().map(|p| p.id().to_owned()),
    })?;
    let Reply::Resumed(record) = reply else {
        refused(&reply);
        return Ok(Ended::Failed);
    };
    let Some((turn, offer)) = record.current().and_then(|turn| Some((turn.turn, turn.retry.clone()?))) else {
        return Ok(nothing_to_retry());
    };
    if let Some(destination) = project.as_mut()
        && !destination.check_retry(record.mode.as_deref())
    {
        return Ok(Ended::Refused);
    }
    if let Some(says) = offer.leaves_out() {
        eprintln!("{says}");
    }
    let mut next = SendRetry {
        turn,
        ..Default::default()
    };
    if *choice != RetryChoice::Now {
        let failure = record.current().and_then(|turn| turn.failure.as_ref());
        if record.parent.as_ref().is_some_and(|parent| !parent.independent)
            || record.side.as_ref().is_some_and(|side| !side.independent)
        {
            eprintln!("This assignment stays on its harness so the parent can track its work and access.");
            return Ok(Ended::Refused);
        }
        if record.pending_move.is_some()
            || !failure.is_some_and(|failure| {
                failure.cause == crowbar_protocol::lever::FailureCause::UsageLimit
                    && failure.instance == record.instance
            })
        {
            eprintln!("Choose an unanswered message at the current harness’s usage limit.");
            return Ok(Ended::Refused);
        }
        match choice {
            RetryChoice::AtReset => {
                let Some(at) = crate::render::future_reset(failure) else {
                    eprintln!("There is no upcoming reset time for this message. You can retry now.");
                    return Ok(Ended::Refused);
                };
                next.at = Some(at);
            }
            RetryChoice::Harness { instance, model } => {
                let Some(target) = retry_move(lever, &record, instance, model.as_deref())? else {
                    eprintln!("Choose another signed-in harness with a Model that supports this folder and access.");
                    return Ok(Ended::Refused);
                };
                next.move_to = Some(target);
            }
            RetryChoice::Now => {}
        }
    }
    let mut ask = offer.ask;
    loop {
        let repeat = ask.is_some();
        if let Some(ask) = ask.take() {
            eprintln!("{}", plain(&ask));
            eprintln!("To go on instead, send a message such as: {CONTINUE_MESSAGE}");
            if let Some(ended) = crate::commands::confirm(lever, "Send the message again?", None)? {
                return Ok(ended);
            }
        }
        if let Some(target) = next.move_to.as_deref() {
            let name = plain(&target.instance);
            eprintln!("{name} gets a shortened history and uses its own plan.");
            let question = format!("Move to {name} and retry with {}?", plain(&target.model));
            if let Some(ended) = crate::commands::confirm(lever, &question, None)? {
                return Ok(ended);
            }
        }
        let mut request = build_send_request(Some(thread), None, &Selection::default(), None, "");
        if let ClientRequest::Send {
            retry,
            conversation,
            expected_mode,
            workspace,
            ..
        } = &mut request
        {
            if let Some(destination) = project.as_ref() {
                *conversation = Some(destination.id().to_owned());
                expected_mode.clone_from(&record.mode);
                *workspace = destination.expected_workspace();
            }
            next.repeat = repeat;
            *retry = Some(next.clone());
        }
        match deliver(lever, &request)? {
            Reply::Ok if let Some(at) = next.at => {
                eprintln!(
                    "Retry scheduled for {}. Find it with `crowbar-agent waits` and cancel with `crowbar-agent end-wait ID`.",
                    crate::sys::local_stamp(at)
                );
                return Ok(Ended::Done);
            }
            Reply::Error {
                code: ErrorCode::MayRepeat,
                message,
                ..
            } if !repeat => ask = Some(message),
            reply => {
                return after_delivery(lever, &mut Some(thread.to_string()), reply, activity)
                    .map(|outcome| outcome.ended);
            }
        }
    }
}

fn nothing_to_retry() -> Ended {
    eprintln!("There is no unanswered message to send again in this thread.");
    Ended::Refused
}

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
pub(crate) fn repl(
    lever: &mut Connection,
    resumed: Option<&str>,
    instance: Option<&str>,
    model: Option<&str>,
    mode: Option<&str>,
) -> Result<Ended> {
    lines(
        lever,
        resumed,
        Selection {
            instance,
            model,
            mode: mode.map(str::to_owned),
            ..Default::default()
        },
        None,
    )
}

fn follow(
    lever: &mut Connection,
    thread: &str,
    project: Option<&str>,
    typing: Typing,
    activity: &mut ThreadActivity,
    last: &mut Ended,
) -> Result<Option<Ended>> {
    let Some(stood) = resume(lever, thread, project, activity)? else {
        *last = Ended::Failed;
        return Ok(None);
    };
    *last = stood.last;
    if stood.working.is_none() && stood.waiting.is_empty() && !activity.working_on(thread) {
        return Ok(Some(stood.last));
    }
    watch(
        lever,
        thread,
        WatchStart {
            turn: stood.working,
            waiting_turn: stood.waiting_turn,
            answer: stood.answer,
            typing,
            waiting: stood.waiting,
        },
        activity,
        last,
    )
}

fn lines(
    lever: &mut Connection,
    resumed: Option<&str>,
    mut selection: Selection<'_>,
    mut project: Option<project::Destination>,
) -> Result<Ended> {
    let prompted = std::io::stdin().is_terminal();
    let mut thread = None;
    let mut last = Ended::Done;
    let mut activity = ThreadActivity::for_lines(prompted);
    if let Some(resumed) = resumed {
        let Some(ended) = follow(
            lever,
            resumed,
            project.as_ref().map(project::Destination::id),
            Typing::UntilItEnds,
            &mut activity,
            &mut last,
        )?
        else {
            return Ok(left(last));
        };
        last = ended;
        thread = Some(resumed.to_string());
    } else if project.is_none()
        && let Some(ended) = onboarding::ensure_model_choice(lever, &mut selection, prompted, false)?
    {
        return Ok(ended);
    }
    let mut refresh_project = false;
    loop {
        if prompted {
            eprint!("> ");
        }
        let mut answer = Answer::new();
        let mut streaming = None;
        let line = loop {
            if let Some((id, mode)) = activity.observed_mode.take()
                && thread.as_deref() == Some(&id)
                && let Some(destination) = project.as_mut()
            {
                destination.observe_access(&mode);
            }
            match lever.next(Typing::Wanted).inspect_err(|_| {
                let _ = activity.leave(&mut answer);
            })? {
                Happening::Line(line) => {
                    answer.end()?;
                    break line;
                }
                Happening::EndOfInput | Happening::Interrupt => {
                    activity.leave(&mut answer)?;
                    if prompted {
                        eprintln!();
                    }
                    return Ok(left(last));
                }
                Happening::Server(msg) => match msg.into_event() {
                    Err(_) => {}
                    Ok(event) => {
                        if let Event::Task { thread: parent, .. } = &event
                            && thread.as_deref() != Some(parent.as_str())
                        {
                            continue;
                        }
                        if activity.handle_shared_event(&mut answer, &event)? {
                            continue;
                        }
                        match event {
                            Event::Message {
                                thread: tid,
                                turn: msg_turn,
                                text,
                                origin,
                                sender,
                                delegate,
                                ..
                            } => {
                                answer.end()?;
                                answer.write(&format!(
                                    "\n{}\n",
                                    message_line(origin.as_ref(), sender.as_ref(), &text)
                                ))?;
                                if let Some(delegate) = &delegate {
                                    show_delegate(&mut answer, delegate)?;
                                }
                                let watched = watch(
                                    lever,
                                    &tid,
                                    WatchStart {
                                        turn: Some(msg_turn),
                                        waiting_turn: None,
                                        answer,
                                        typing: Typing::UntilItEnds,
                                        waiting: Vec::new(),
                                    },
                                    &mut activity,
                                    &mut last,
                                )?;
                                let Some(ended) = watched else {
                                    return Ok(left(last));
                                };
                                answer = Answer::new();
                                streaming = None;
                                last = ended;
                                if prompted {
                                    eprint!("> ");
                                }
                            }
                            Event::Text { thread, turn, text } => {
                                let source = (thread, turn);
                                if streaming.as_ref() != Some(&source) {
                                    answer.end()?;
                                    streaming = Some(source);
                                }
                                answer.text(&plain(&text))?;
                            }
                            Event::Done { thread, turn }
                            | Event::Stopped { thread, turn }
                            | Event::Failed { thread, turn, .. }
                            | Event::Interrupted { thread, turn, .. }
                                if streaming.as_ref().is_some_and(|(id, n)| id == &thread && *n == turn) =>
                            {
                                answer.end()?;
                                streaming = None;
                            }
                            Event::Note { note, .. } => {
                                show_note(&mut answer, &note)?;
                            }
                            Event::ThreadUpdated {
                                thread: tid,
                                cwd: Some(_),
                                ..
                            }
                            | Event::Archived {
                                thread: tid,
                                archived: true,
                            } if project.is_some() && thread.as_deref() == Some(tid.as_str()) => {
                                answer.end()?;
                                eprintln!("The conversation changed. Open the project again to check its destination.");
                                return Ok(left(last));
                            }
                            Event::ThreadUpdated {
                                thread: tid,
                                mode: Some(mode),
                                ..
                            } if project.is_some() && thread.as_deref() == Some(tid.as_str()) => {
                                activity.observed_mode = Some((tid, mode));
                            }
                            Event::ThreadMoved { thread: tid, moved } if thread.as_deref() == Some(tid.as_str()) => {
                                show_move(&mut answer, &moved)?;
                            }
                            Event::Deleted { thread: tid, warning } if thread.as_deref() == Some(tid.as_str()) => {
                                answer.end()?;
                                if project.is_some() {
                                    eprintln!("The conversation was deleted. Open the project again to start another.");
                                    return Ok(left(last));
                                }
                                streaming = None;
                                thread = None;
                                match warning {
                                    Some(why) => eprintln!(
                                        "\ncrowbar-agent: The thread was deleted: {} Your next message starts a new thread.",
                                        plain(&why)
                                    ),
                                    None => eprintln!(
                                        "\ncrowbar-agent: The thread was deleted. Your next message starts a new thread."
                                    ),
                                }
                                if prompted {
                                    eprint!("> ");
                                }
                            }
                            Event::Request {
                                thread: asked,
                                turn: req_turn,
                                request,
                            } if request.state == RequestState::Waiting && prompted => {
                                answer.end()?;
                                eprintln!();
                                let watched = watch(
                                    lever,
                                    &asked,
                                    WatchStart {
                                        turn: None,
                                        waiting_turn: None,
                                        answer,
                                        typing: Typing::UntilItEnds,
                                        waiting: vec![(req_turn, request)],
                                    },
                                    &mut activity,
                                    &mut last,
                                )?;
                                let Some(ended) = watched else {
                                    return Ok(left(last));
                                };
                                answer = Answer::new();
                                streaming = None;
                                last = ended;
                                eprint!("> ");
                            }
                            Event::Request {
                                thread: tid, request, ..
                            } => {
                                let sub_title = activity.title_for_request(&request);
                                if !prompted && request.secret.is_some() {
                                    lever.end_piped_input();
                                }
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
        let mut words = line.split_whitespace();
        last = if words.next() == Some("/retry") {
            match (&thread, crate::cli::retry_choice(&words.collect::<Vec<_>>())) {
                (Some(thread), Some(choice)) => retry_in(lever, thread, &choice, &mut activity, project.as_mut())?,
                (None, _) => nothing_to_retry(),
                (_, None) => {
                    eprintln!("Use /retry, /retry --at-reset or /retry --harness ID [--model M].");
                    Ended::Refused
                }
            }
        } else if let Some(destination) = project.as_mut() {
            destination.send(lever, &mut thread, line, &mut activity)?
        } else {
            if refresh_project
                && let Some(ended) = onboarding::ensure_model_choice(lever, &mut selection, prompted, false)?
            {
                if ended != Ended::Failed {
                    return Ok(ended);
                }
                last = ended;
                continue;
            }
            let outcome = turn(lever, &mut thread, &selection, None, &line, &mut activity)?;
            refresh_project = matches!(outcome.selection, NextSelection::RefreshProject);
            if matches!(outcome.selection, NextSelection::Clear) {
                selection = Selection::default();
            }
            outcome.ended
        };
        if last == Ended::ProjectChanged {
            return Ok(last);
        }
    }
}

/// Whether a turn with this origin began without the person's message here, so
/// that a terminal which has nothing left to show goes on with it.
fn starts_unasked(origin: &TurnOrigin) -> bool {
    origin.is_assignment()
        || matches!(
            origin,
            TurnOrigin::Harness | TurnOrigin::TaskResult | TurnOrigin::Launch
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::lever::RequestQuestionOption;

    #[test]
    fn a_terminal_follows_every_turn_an_assignment_starts() {
        for origin in TurnOrigin::KNOWN {
            let expected = *origin != TurnOrigin::Wait;
            assert_eq!(super::starts_unasked(origin), expected, "{origin}");
        }
        assert!(!super::starts_unasked(&TurnOrigin::from("something-new")));
    }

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
            answer: None,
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
            answer: None,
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

    fn stub_turn(number: u64, state: TurnState) -> TurnWire {
        TurnWire {
            turn: number,
            changes: None,
            message: format!("turn {number}"),
            answer: format!("answer {number}"),
            videos: Vec::new(),
            state,
            error: None,
            failure: None,
            retry: None,
            started: None,
            ended: None,
            mode: None,
            origin: None,
            sender: None,
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            acts: Vec::new(),
            thoughts: Vec::new(),
            compactions: Vec::new(),
            requests: Vec::new(),
            share_requests: Vec::new(),
            notes: Vec::new(),
            subagents: Vec::new(),
            tasks: Vec::new(),
            steered: Vec::new(),
            queued: Vec::new(),
            cut: Vec::new(),
        }
    }

    #[test]
    fn steering_inside_a_fence_leaves_the_rest_of_the_example_literal() {
        let mut turn = stub_turn(3, TurnState::Done);
        let start = "```md\n";
        let link = "[Title](crowbar-thread://t-abc)";
        turn.answer = format!("{start}{link}\n```\n{link}");
        turn.steered
            .push(serde_json::from_value(serde_json::json!({"text": "More", "at": start.len()})).unwrap());
        let mut answer = Answer::new();
        write_answer(&mut answer, &turn).unwrap();
        answer.end().unwrap();
        assert_eq!(
            String::from_utf8(answer.transcript).unwrap(),
            format!("{start}> More\n{link}\n```\nTitle (t-abc)\n")
        );
    }

    #[test]
    fn a_steer_starts_a_new_line_before_a_fence_and_after_its_closing_mark() {
        let mut turn = stub_turn(3, TurnState::Done);
        let lead = "Here is the example.";
        let link = "[Title](crowbar-thread://t-abc)";
        let fenced = format!("~~~md\n{link}\n~~~");
        turn.answer = format!("{lead}{fenced}{link}");
        for at in [lead.len(), lead.len() + fenced.len()] {
            turn.steered
                .push(serde_json::from_value(serde_json::json!({"text": "More", "at": at})).unwrap());
        }
        let mut answer = Answer::new();
        write_answer(&mut answer, &turn).unwrap();
        answer.end().unwrap();
        assert_eq!(
            String::from_utf8(answer.transcript).unwrap(),
            format!("{lead}\n> More\n{fenced}\n> More\nTitle (t-abc)\n")
        );
    }

    #[test]
    fn a_resumed_answer_keeps_steering_offsets_and_finishes_a_streaming_thread_link() {
        let mut turn = stub_turn(3, TurnState::Working);
        let first = "\x1b[First](crowbar-thread://t-1)";
        let steering = "[Keep this message](crowbar-thread://t-2)";
        turn.answer = format!("{first}See [Next](crowbar-th");
        turn.steered.push(
            serde_json::from_value(serde_json::json!({
                "text": steering, "at": first.len()
            }))
            .unwrap(),
        );
        let original = turn.clone();
        let mut answer = Answer::new();
        write_answer(&mut answer, &turn).unwrap();
        answer.text("read://t-3)").unwrap();
        answer.end().unwrap();
        assert_eq!(
            String::from_utf8(answer.transcript).unwrap(),
            format!("␛First (t-1)\n> {steering}\nSee Next (t-3)\n")
        );
        assert_eq!(turn, original);
    }

    #[test]
    fn what_lever_told_the_agent_leaves_the_answer_and_the_steers_whole() {
        let mut turn = stub_turn(3, TurnState::Done);
        turn.answer = "One.Two.Three.".into();
        let told = |id: &str, at: u64, order: u64| serde_json::json!({"note":id,"text":"Lever told the Agent: “Check” finished.","told":{"at":at,"order":order}});
        for note in [
            serde_json::json!({"note":"first","text":"Cache warm"}),
            told("second", 4, 2),
            told("third", 8, 5),
        ] {
            turn.notes.push(serde_json::from_value(note).unwrap());
        }
        turn.steered
            .push(serde_json::from_value(serde_json::json!({"text": "More", "at": 4, "order": 3})).unwrap());
        let mut answer = Answer::new();
        write_answer(&mut answer, &turn).unwrap();
        answer.end().unwrap();
        assert_eq!(
            String::from_utf8(answer.transcript).unwrap(),
            "One.\n> More\nTwo.Three.\n"
        );
    }

    #[test]
    fn a_cut_text_lever_no_longer_has_as_it_was_stays_cut_with_an_ellipsis() {
        let (mut lever, handle, _quiet) = crate::connection::mock_lever(
            1,
            vec![
                r#"{"reply":"error","code":"invalid-request","message":"Expected offset to be within the text."}"#
                    .to_string(),
            ],
        );
        let mut turn = stub_turn(3, TurnState::Done);
        turn.answer = "They".into();
        turn.cut = vec![serde_json::from_value(serde_json::json!({ "text": "answer", "bytes": 10 })).unwrap()];
        read_cut_texts(&mut lever, "t-1", &mut turn).unwrap();
        assert_eq!(turn.answer, "They…");
        assert!(turn.cut.is_empty());
        drop(lever);
        assert_eq!(
            handle.join().unwrap(),
            vec![ClientRequest::ReadText {
                thread: "t-1".into(),
                turn: 3,
                text: crowbar_protocol::lever::TurnText::Answer,
                act: None,
                thought: None,
                subagent: None,
                index: None,
                offset: 4,
            }]
        );
    }

    fn stub_move(turn: u64, failed: bool) -> ThreadMoveWire {
        ThreadMoveWire {
            turn,
            from_instance: "opencode".into(),
            from_harness_name: "OpenCode".into(),
            from_kind: None,
            from_accent: None,
            from_model: Some("openai/gpt-5".into()),
            to_instance: "claude-code".into(),
            to_harness_name: "Claude Code".into(),
            to_kind: None,
            to_accent: None,
            to_model: Some("sonnet".into()),
            mode_changed_to: Some("ask-first".into()),
            failed,
            error: failed.then(|| "spawn failed".into()),
        }
    }

    fn stub_pending() -> PendingMoveWire {
        PendingMoveWire {
            from_instance: "claude-code".into(),
            from_harness_name: "Claude Code".into(),
            from_kind: None,
            from_accent: None,
            from_model: Some("sonnet".into()),
            to_instance: "opencode".into(),
            to_harness_name: "OpenCode".into(),
            to_kind: None,
            to_accent: None,
            to_model: Some("openai/gpt-5".into()),
            mode_changed_to: Some("ask-first".into()),
            pre_pending_mode: Some("accept-edits".into()),
        }
    }

    #[test]
    fn builds_send_requests_keeping_instance_on_existing_threads() {
        assert_eq!(
            build_send_request(
                Some("t-1"),
                Some("/tmp/work".into()),
                &Selection {
                    instance: Some("claude-code"),
                    model: Some("sonnet"),
                    ..Default::default()
                },
                None,
                "continue",
            ),
            ClientRequest::Send {
                goal: None,
                conversation: None,
                request: None,
                draft_key: None,
                expected_mode: None,
                expected_start: None,
                project: None,
                thread: Some("t-1".into()),
                retry: None,
                text: "continue".into(),
                cwd: None,
                workspace: None,
                instance: Some("claude-code".into()),
                mode: None,
                model: Some("sonnet".into()),
                effort: None,
                switches: Default::default(),
                shares: Vec::new(),
                images: Vec::new(),
                documents: Vec::new(),
                delegate: None,
            }
        );

        assert_eq!(
            build_send_request(
                None,
                Some("/tmp/work".into()),
                &Selection {
                    instance: Some("opencode"),
                    model: Some("openai/gpt-5"),
                    mode: Some("plan".into()),
                    ..Default::default()
                },
                Some(SendDelegate::Named {
                    name: "codex/gpt-5.4/high".into(),
                }),
                "start",
            ),
            ClientRequest::Send {
                goal: None,
                conversation: None,
                request: None,
                draft_key: None,
                expected_mode: None,
                expected_start: None,
                project: None,
                thread: None,
                retry: None,
                text: "start".into(),
                cwd: Some("/tmp/work".into()),
                workspace: None,
                instance: Some("opencode".into()),
                mode: Some("plan".into()),
                model: Some("openai/gpt-5".into()),
                effort: None,
                switches: Some(Switches::new()),
                shares: Vec::new(),
                images: Vec::new(),
                documents: Vec::new(),
                delegate: Some(Box::new(SendDelegate::Named {
                    name: "codex/gpt-5.4/high".into(),
                })),
            }
        );
    }

    #[test]
    fn places_committed_moves_before_anchored_turns_and_pending_move_at_foot() {
        let turns = vec![stub_turn(1, TurnState::Done), stub_turn(2, TurnState::Done)];
        let moves = vec![stub_move(2, false), stub_move(3, true)];
        let pending = stub_pending();
        let timeline = resumed_timeline(&turns, &moves, Some(&pending));
        assert_eq!(
            timeline,
            vec![
                ResumedItem::Turn(&turns[0]),
                ResumedItem::Move(&moves[0]),
                ResumedItem::Turn(&turns[1]),
                ResumedItem::Move(&moves[1]),
                ResumedItem::PendingMove(&pending),
            ]
        );

        let working_turns = vec![stub_turn(1, TurnState::Done), stub_turn(2, TurnState::Working)];
        let working_timeline = resumed_timeline(&working_turns, &moves, Some(&pending));
        assert_eq!(
            working_timeline,
            vec![
                ResumedItem::Turn(&working_turns[0]),
                ResumedItem::Move(&moves[0]),
                ResumedItem::Turn(&working_turns[1]),
            ]
        );
    }

    #[test]
    fn once_passes_instance_on_resumed_thread_and_handles_live_thread_moved_event() {
        let (mut lever, handle, _quiet) = crate::connection::mock_lever(
            1,
            vec![
                r#"{"reply":"sent","thread":"t-1","turn":2}"#.to_string(),
                r#"{"event":"thread-moved","thread":"t-1","turn":2,"from_instance":"opencode","from_harness_name":"OpenCode","from_model":"openai/gpt-5","to_instance":"claude-code","to_harness_name":"Claude Code","to_model":"sonnet","mode_changed_to":"ask-first"}"#.to_string(),
                r#"{"event":"text","thread":"t-1","turn":2,"text":"Moved and ready."}"#.to_string(),
                r#"{"event":"done","thread":"t-1","turn":2}"#.to_string(),
            ],
        );
        let ended = once(
            &mut lever,
            Some("t-1"),
            Some("claude-code"),
            Some("sonnet"),
            None,
            None,
            "continue here",
        )
        .unwrap();
        assert_eq!(ended, Ended::Done);
        drop(lever);
        assert_eq!(
            handle.join().unwrap(),
            vec![ClientRequest::Send {
                goal: None,
                conversation: None,
                request: None,
                draft_key: None,
                expected_mode: None,
                expected_start: None,
                project: None,
                thread: Some("t-1".into()),
                retry: None,
                text: "continue here".into(),
                cwd: None,
                workspace: None,
                instance: Some("claude-code".into()),
                mode: None,
                model: Some("sonnet".into()),
                effort: None,
                switches: Default::default(),
                shares: Vec::new(),
                images: Vec::new(),
                documents: Vec::new(),
                delegate: None,
            }]
        );
    }

    #[test]
    fn turn_reports_not_accepted_when_lever_refuses_move() {
        let (mut lever, handle, _quiet) = crate::connection::mock_lever(
            1,
            vec![
                r#"{"reply":"error","code":"working","message":"This thread is already working on a turn."}"#
                    .to_string(),
            ],
        );
        let mut thread = Some("t-1".to_string());
        let outcome = turn(
            &mut lever,
            &mut thread,
            &Selection {
                instance: Some("claude-code"),
                model: Some("sonnet"),
                ..Default::default()
            },
            None,
            "move now",
            &mut ThreadActivity::default(),
        )
        .unwrap();
        assert_eq!(outcome.ended, Ended::Refused);
        assert!(matches!(outcome.selection, NextSelection::Keep));
        drop(lever);
        handle.join().unwrap();

        let (mut lever, handle, _quiet) = crate::connection::mock_lever(
            1,
            vec![
                r#"{"reply":"error","code":"needs-history","message":"Turn OpenCode back on to load this thread's history before moving it."}"#
                    .to_string(),
            ],
        );
        let outcome = turn(
            &mut lever,
            &mut thread,
            &Selection {
                instance: Some("claude-code"),
                model: Some("sonnet"),
                ..Default::default()
            },
            None,
            "move now",
            &mut ThreadActivity::default(),
        )
        .unwrap();
        assert_eq!(outcome.ended, Ended::Failed);
        assert!(matches!(outcome.selection, NextSelection::Keep));
        drop(lever);
        handle.join().unwrap();
    }

    #[test]
    fn once_passes_named_delegate_and_resumed_turn_keeps_matching_delegate_label() {
        let (mut lever, handle, _quiet) = crate::connection::mock_lever(
            1,
            vec![
                r#"{"reply":"sent","thread":"t-1","turn":2}"#.to_string(),
                r#"{"event":"message","thread":"t-1","turn":2,"text":"check diff","delegate":{"instance":"codex","name":"Codex","model":"gpt-5.4","effort":"high","access":"commands"}}"#.to_string(),
                r#"{"event":"text","thread":"t-1","turn":2,"text":"All good."}"#.to_string(),
                r#"{"event":"done","thread":"t-1","turn":2}"#.to_string(),
            ],
        );
        let ended = once(
            &mut lever,
            Some("t-1"),
            None,
            None,
            None,
            Some("codex/gpt-5.4/high"),
            "check diff",
        )
        .unwrap();
        assert_eq!(ended, Ended::Done);
        drop(lever);
        assert_eq!(
            handle.join().unwrap(),
            vec![ClientRequest::Send {
                goal: None,
                conversation: None,
                request: None,
                draft_key: None,
                expected_mode: None,
                expected_start: None,
                project: None,
                thread: Some("t-1".into()),
                retry: None,
                text: "check diff".into(),
                cwd: None,
                workspace: None,
                instance: None,
                mode: None,
                model: None,
                effort: None,
                switches: Default::default(),
                shares: Vec::new(),
                images: Vec::new(),
                documents: Vec::new(),
                delegate: Some(Box::new(SendDelegate::Named {
                    name: "codex/gpt-5.4/high".into(),
                })),
            }]
        );

        let (mut lever, handle, _quiet) = crate::connection::mock_lever(
            1,
            vec![
                r#"{"reply":"resumed","thread":"t-1","title":"Demo","cwd":"/tmp","instance":"opencode","session_instance":"opencode","harness_name":"OpenCode","started":1,"updated":2,"working":false,"mode":"full-access","turns":[{"turn":1,"message":"check diff","answer":"done","state":"done","delegate":{"instance":"codex","name":"Codex","model":"gpt-5.4","effort":"high","access":"commands"}}]}"#.to_string(),
            ],
        );
        let stood = resume(&mut lever, "t-1", None, &mut ThreadActivity::default())
            .unwrap()
            .unwrap();
        assert_eq!(stood.last, Ended::Done);
        drop(lever);
        handle.join().unwrap();
    }

    #[test]
    fn resume_renders_resumed_thread_with_moves_and_pending_move() {
        let (mut lever, handle, _quiet) = crate::connection::mock_lever(
            1,
            vec![
                r#"{"reply":"resumed","thread":"t-1","title":"Demo","cwd":"/tmp","instance":"opencode","session_instance":"claude-code","harness_name":"OpenCode","started":1,"updated":2,"working":false,"mode":"ask-first","model":"openai/gpt-5","pending_move":{"from_instance":"claude-code","from_harness_name":"Claude Code","from_model":"sonnet","to_instance":"opencode","to_harness_name":"OpenCode","to_model":"openai/gpt-5","mode_changed_to":"ask-first","pre_pending_mode":"accept-edits"},"moves":[{"turn":2,"from_instance":"opencode","from_harness_name":"OpenCode","from_model":"openai/gpt-5","to_instance":"claude-code","to_harness_name":"Claude Code","to_model":"sonnet"}],"turns":[{"turn":1,"message":"first","answer":"one","state":"done"},{"turn":2,"message":"second","answer":"two","state":"done"}]}"#.to_string(),
            ],
        );
        let stood = resume(&mut lever, "t-1", None, &mut ThreadActivity::default())
            .unwrap()
            .unwrap();
        assert_eq!(stood.working, None);
        assert_eq!(stood.last, Ended::Done);
        assert_eq!(stood.answer.transcript, b"> first\none\n> second\ntwo\n");
        drop(lever);
        assert_eq!(
            handle.join().unwrap(),
            vec![ClientRequest::Resume {
                thread: "t-1".into(),
                conversation: None
            }]
        );
    }
}
