// SPDX-License-Identifier: MIT

use super::{
    ClientRequest as Local, Reply as Received, Session, commands,
    delegation::{NO_THREAD, WAIT_ENDED},
    details, diffs, history, io, lever, project, quotes,
    side::{error, refusal},
    wire,
};
use lever::{LaunchWorkspace, TAKE_BACK, TurnText};
use wire::{Place, Prompt, Quote, Reply, Request, SecretAnswer, Target, TaskPage, TextSource, TurnId};

pub(super) const GONE: &str = "This project is unavailable.";

pub(super) fn accepted(reply: Received) -> Reply {
    match reply {
        Received::Sent { thread, .. } => Reply::Sent { thread },
        Received::Queued {
            thread,
            turn,
            queued,
            state,
        } => Reply::Queued {
            thread,
            turn: TurnId(turn),
            id: queued,
            state: project::queued_state(&state),
        },
        other => refusal(other),
    }
}

fn read_text(thread: String, turn: TurnId, source: TextSource, offset: u32) -> Local {
    let (text, act, thought, subagent, index) = match source {
        TextSource::Message {} => (TurnText::Message, None, None, None, None),
        TextSource::Answer {} => (TurnText::Answer, None, None, None, None),
        TextSource::Work { id } => (TurnText::Act, Some(id), None, None, None),
        TextSource::Thought { id } => (TurnText::Thought, None, Some(id), None, None),
        TextSource::SubagentMessage { subagent, index } => (
            TurnText::SubagentMessage,
            None,
            None,
            Some(subagent),
            Some(u64::from(index)),
        ),
        TextSource::SubagentWork { subagent, id } => (TurnText::SubagentAct, Some(id), None, Some(subagent), None),
    };
    Local::ReadText {
        thread,
        turn: turn.0,
        text,
        act,
        thought,
        subagent,
        index,
        offset: u64::from(offset),
    }
}

pub(super) fn send(
    target: Target,
    text: String,
    quotes: &[Quote],
    primary: impl Fn(&str) -> Option<String>,
) -> Result<Local, &'static str> {
    let mut workspace = None;
    let (thread, project, cwd, instance, model, effort, mode, switches) = match target {
        Target::Thread { thread } => (Some(thread), None, None, None, None, None, None, None),
        Target::New {
            project,
            instance,
            model,
            effort,
            mode,
            place,
            switches,
        } => {
            workspace = match (place, &project) {
                (None, _) => None,
                (Some(Place::Folder {}), Some(_)) => Some(LaunchWorkspace::Root { folder: None }),
                _ => return Err(GONE),
            };
            let cwd = match &project {
                Some(id) => Some(primary(id).ok_or(GONE)?),
                None => None,
            };
            (
                None,
                project,
                cwd,
                Some(instance),
                Some(model),
                effort,
                Some(mode),
                switches,
            )
        }
    };
    Ok(Local::Send {
        secrets: Default::default(),
        goal: None,
        conversation: None,
        draft_key: None,
        request: None,
        expected_start: None,
        expected_mode: None,
        thread,
        retry: None,
        project,
        text: quotes::message(text, quotes)?,
        has_quotes: !quotes.is_empty(),
        cwd,
        workspace,
        instance,
        mode,
        model,
        effort,
        switches,
        shares: Vec::new(),
        images: Vec::new(),
        documents: Vec::new(),
        delegate: None,
    })
}

impl Session<'_> {
    fn pending(&mut self, thread: &str, prompt: &str, secret: Option<&SecretAnswer>) -> io::Result<bool> {
        self.check_status()?;
        Ok(self
            .stream
            .snapshot()
            .threads
            .iter()
            .find(|t| t.id == thread)
            .is_some_and(|t| {
                t.pending.iter().any(|p| match p {
                    Prompt::Permission { id, .. } | Prompt::Questions { id, .. } => secret.is_none() && id == prompt,
                    Prompt::Secret { id, fields, .. } => {
                        id == prompt
                            && match secret {
                                None => false,
                                Some(SecretAnswer::Decline {}) => true,
                                Some(SecretAnswer::Provide { values }) => {
                                    values.len() <= lever::MAX_SECRET_FIELDS
                                        && values.iter().all(|(name, value)| {
                                            fields.iter().any(|field| field.name == *name)
                                                && lever::valid_secret_field(value.as_str())
                                        })
                                }
                            }
                    }
                })
            }))
    }

    pub(super) fn dispatch(&mut self, request: Request) -> io::Result<Reply> {
        let local = match request {
            Request::Projects {} => {
                return Ok(Reply::Projects {
                    cursor: self.stream.cursor(),
                    projects: self.stream.snapshot().projects.clone(),
                });
            }
            Request::Threads { archived } => {
                let threads = self
                    .stream
                    .snapshot()
                    .threads
                    .iter()
                    .filter(|t| t.archived == archived)
                    .cloned()
                    .collect();
                return Ok(Reply::Threads {
                    cursor: self.stream.cursor(),
                    threads,
                });
            }
            Request::Turns { thread, before } => {
                return self.turns(thread, before);
            }
            Request::Choices { .. }
            | Request::Search { .. }
            | Request::Delete { .. }
            | Request::DelegateTargets { .. }
            | Request::TaskEvidence { .. }
            | Request::BeginUpload { .. }
            | Request::AppendUpload { .. }
            | Request::CancelUpload { .. } => {
                return Ok(error("Lever could not complete this request."));
            }
            Request::Waits {} => return self.waits(),
            Request::EndWait { thread, wait } => return self.end_wait(&thread, wait),
            Request::Tasks { thread, before } => return self.tasks(thread, before),
            Request::ReadImage { thread, image } => return self.image(thread, image),
            Request::TurnChanges { thread, turn } => return self.changes(thread, turn),
            Request::ReadDiff(read) => {
                let diff = diffs::diff(&read, |request| self.ask(request))?;
                let cursor = self.stream.cursor();
                return Ok(diff.map_or_else(|refused| refused, |diff| Reply::Diff { cursor, diff }));
            }
            Request::ReadText {
                thread,
                turn,
                source,
                offset,
            } => read_text(thread, turn, source, offset),
            Request::Send {
                mut target,
                text,
                quotes,
                ..
            } => {
                if let Err(refused) = self.only_asked_switches(&mut target)? {
                    return Ok(error(refused));
                }
                match send(target, text, &quotes, |id| self.projects.primary(id)) {
                    Ok(send) => send,
                    Err(refused) => return Ok(error(refused)),
                }
            }
            Request::Stop { thread, turn } => Local::Stop {
                thread,
                turn: Some(turn.0),
            },
            Request::Answer {
                thread,
                prompt,
                answer,
                responses,
            } => {
                if answer == TAKE_BACK || !self.pending(&thread, &prompt, None)? {
                    return Ok(error("This question is unavailable."));
                }
                Local::Answer {
                    thread,
                    request: prompt,
                    answer,
                    responses: (!responses.is_empty()).then_some(responses),
                }
            }
            Request::AnswerSecret { thread, prompt, answer } => {
                if !self.pending(&thread, &prompt, Some(&answer))? {
                    return Ok(error("This private request is unavailable."));
                }
                let values = match answer {
                    SecretAnswer::Decline {} => None,
                    SecretAnswer::Provide { values } => Some(values),
                };
                let reply = self.ask(Local::AnswerSecret {
                    thread,
                    request: prompt,
                    values,
                })?;
                return Ok(match reply {
                    Received::Ok => Reply::Ok {},
                    _ => error("Lever could not accept this private answer."),
                });
            }
            Request::Seen { thread } => Local::Seen { thread },
            Request::MarkUnread { thread } => Local::MarkUnread { thread },
            Request::SetModel {
                thread,
                instance,
                model,
            } => Local::SetModel {
                thread,
                instance: Some(instance),
                model,
            },
            Request::SetEffort { thread, effort } => Local::SetEffort { thread, effort },
            Request::SetMode { thread, mode } => Local::SetMode { thread, mode },
            Request::SetSwitch { thread, switch, on } => return self.set_switch(thread, switch, on),
            Request::Rename { thread, title } => Local::Rename { thread, title },
            Request::Archive { thread, .. } if self.closing.contains(&thread) => {
                return Ok(error("Waiting on desktop"));
            }
            Request::Archive { thread, archived } => Local::Archive {
                thread,
                archived: Some(archived),
            },
            Request::Commands { thread, instance } => {
                let Some(ask) = commands::ask(thread, instance) else {
                    return Ok(error("Name a thread or a harness, not both."));
                };
                let received = self.ask(ask)?;
                self.offered.told(&received);
                return Ok(commands::reply(&received, self.stream.cursor()).unwrap_or_else(|| refusal(received)));
            }
            Request::Unqueue { thread, queued } => Local::Unqueue { thread, queued },
            Request::StopCommand { thread, work } => Local::StopCommand { thread, act: work },
            Request::WithdrawTask { thread, task } => Local::WithdrawTask { thread, task },
            Request::StopGroup { thread, group } => Local::StopGroup { thread, group },
            Request::RegenerateTitle { thread } => Local::RegenerateTitle { thread },
            Request::Finish {
                thread,
                turns,
                finished,
            } => Local::FinishThread {
                thread,
                turns: u64::from(turns),
                finished,
            },
            Request::Fork {
                thread,
                key,
                turn,
                part,
                before,
            } => {
                let reply = self.ask(history::fork(thread.clone(), key, turn, part, before))?;
                let in_copy = self.threads.get(&thread).is_some_and(|source| source.copy.is_some());
                return Ok(history::forked(reply, in_copy));
            }
            Request::Retry { thread, turn, repeat } => {
                match send(Target::Thread { thread }, String::new(), &[], |_| None) {
                    Ok(send) => history::retry(send, turn, repeat),
                    Err(refused) => return Ok(error(refused)),
                }
            }
            request => {
                return Ok(match self.projects.request(request) {
                    Ok(local) => {
                        let reply = self.ask(local)?;
                        self.projects.reply(reply, self.stream.cursor())
                    }
                    Err(message) => error(message),
                });
            }
        };
        Ok(match self.ask(local)? {
            Received::Ok
            | Received::Archived { .. }
            | Received::ModelSet { .. }
            | Received::EffortSet { .. }
            | Received::ModeSet { .. }
            | Received::ThreadFinished { .. } => Reply::Ok {},
            Received::Text(text) => {
                let next = text.offset.saturating_add(text.slice.len() as u64);
                let next_offset = if next < text.bytes {
                    let Ok(next) = u32::try_from(next) else {
                        return Ok(error("This text is too long."));
                    };
                    Some(next)
                } else {
                    None
                };
                Reply::Text {
                    cursor: self.stream.cursor(),
                    text: text.slice,
                    next_offset,
                }
            }
            other => accepted(other),
        })
    }

    pub(super) fn only_asked_switches(&mut self, target: &mut Target) -> io::Result<Result<(), &'static str>> {
        let Target::New {
            project,
            instance,
            model,
            place,
            switches,
            ..
        } = target
        else {
            return Ok(Ok(()));
        };
        let Some(asked) = switches.take() else {
            return Ok(Ok(()));
        };
        if !asked.keys().all(|id| details::known_switch(id)) {
            return Ok(Err("This switch is unavailable."));
        }
        if !asked.values().any(|on| *on) {
            return Ok(Ok(()));
        }
        if matches!(place, Some(Place::Copy { .. })) {
            *switches = Some(asked);
            return Ok(Ok(()));
        }
        self.check_status()?;
        let none = lever::ProjectStart::default();
        let project = project.as_deref().and_then(|id| self.projects.find(id));
        let defaults = lever::StartDefaults {
            project: project.map_or(&none, |project| &project.start),
            settings: &self.status.new_thread,
            last: &lever::LastPick::default(),
            default_instance: self.status.default_instance.as_deref(),
        };
        *switches = Some(details::only_asked(asked, defaults, instance, model));
        Ok(Ok(()))
    }

    fn set_switch(&mut self, thread: String, switch: String, on: bool) -> io::Result<Reply> {
        if !details::known_switch(&switch) {
            return Ok(error("This switch is unavailable."));
        }
        let ask = Local::SetSwitch {
            thread: thread.clone(),
            switch,
            on,
        };
        Ok(match self.ask(ask)? {
            Received::SwitchesSet { thread: id, switches } if id == thread => {
                self.read_changed(&thread, |opened| opened.switches = Some(switches))?;
                self.refresh.insert(thread);
                Reply::Ok {}
            }
            reply => details::switch_refusal(reply),
        })
    }

    fn turns(&mut self, thread: String, before: Option<TurnId>) -> io::Result<Reply> {
        let ask = match before {
            Some(id) => Local::ReadTurns {
                thread: thread.clone(),
                before: id.0,
            },
            None => Local::Resume {
                thread: thread.clone(),
                conversation: None,
            },
        };
        let (turns, more, cursor) = match self.ask(ask)? {
            Received::Turns(page) if page.thread == thread => (page.turns, page.more, self.stream.cursor()),
            Received::Resumed(record) if record.thread == thread => {
                self.read_changed(&thread, |opened| *opened = project::Opened::read(&record))?;
                let cursor = self.recent(&thread, &record.turns, record.more)?;
                (record.turns, record.more, cursor)
            }
            reply => return Ok(refusal(reply)),
        };
        let mut turns: Vec<_> = turns.iter().map(|t| self.turn_record(&thread, t)).collect();
        details::keep_retry(&mut turns, &self.stream.snapshot().turns);
        Ok(Reply::Turns { cursor, turns, more })
    }

    fn waits(&mut self) -> io::Result<Reply> {
        if let Some(refused) = self.refresh_waits()? {
            return Ok(refusal(refused));
        }
        Ok(Reply::Waits {
            cursor: self.stream.cursor(),
            waits: self.stream.snapshot().waits.clone().unwrap_or_default(),
        })
    }

    fn end_wait(&mut self, thread: &str, wait: String) -> io::Result<Reply> {
        if let Some(refused) = self.refresh_waits()? {
            return Ok(refusal(refused));
        }
        let snapshot = self.stream.snapshot();
        let mut waits = snapshot.waits.iter().flatten();
        if !waits.any(|known| known.id == wait && known.thread == thread) {
            return Ok(error(WAIT_ENDED));
        }
        Ok(match self.ask(Local::EndWait { wait })? {
            Received::Ok => Reply::Ok {},
            Received::Error {
                code: lever::ErrorCode::NoWait,
                ..
            } => error(WAIT_ENDED),
            other => refusal(other),
        })
    }

    fn tasks(&mut self, thread: String, before: Option<TaskPage>) -> io::Result<Reply> {
        if !self.threads.contains_key(&thread) {
            return Ok(error(NO_THREAD));
        }
        let request = Local::Tasks {
            thread: thread.clone(),
            before: before.map(|page| page.0),
            watch: true,
        };
        Ok(match self.ask(request)? {
            Received::Tasks(page) if page.thread == thread => {
                self.delegation.forget(&thread);
                Reply::Tasks {
                    cursor: self.stream.cursor(),
                    thread,
                    tasks: page.tasks.iter().map(project::task).collect(),
                    before: page.before.map(TaskPage),
                }
            }
            other => refusal(other),
        })
    }

    fn image(&mut self, thread: String, image: String) -> io::Result<Reply> {
        let Some(turn) = project::image_turn(&image).filter(|_| self.threads.contains_key(&thread)) else {
            return Ok(error("This image is unavailable."));
        };
        let page = self.ask(Local::ReadTurns {
            thread: thread.clone(),
            before: turn + 1,
        })?;
        let Received::Turns(page) = page else {
            return Ok(refusal(page));
        };
        if page.thread != thread {
            return Ok(error("This image is unavailable."));
        }
        Ok(
            match project::image(&thread, &image, &page.turns, self.stream.cursor()) {
                project::Image::Ready(reply) => reply,
                project::Image::Fetch(request) => {
                    project::image_reply(&image, self.ask(*request)?, self.stream.cursor())
                }
            },
        )
    }

    fn changes(&mut self, thread: String, turn: TurnId) -> io::Result<Reply> {
        let mut summary = self
            .stream
            .snapshot()
            .turns
            .iter()
            .find(|t| t.thread == thread && t.turn == turn)
            .and_then(|t| t.changes);
        if summary.is_none()
            && let Some(before) = turn.0.checked_add(1)
        {
            let page = self.ask(Local::ReadTurns {
                thread: thread.clone(),
                before,
            })?;
            if let Received::Turns(page) = page
                && page.thread == thread
            {
                summary = page
                    .turns
                    .iter()
                    .find(|t| t.turn == turn.0)
                    .and_then(|t| t.changes)
                    .map(project::changes);
            }
        }
        let reply = self.ask(Local::ReadChanges {
            thread: thread.clone(),
            turn: turn.0,
            file: None,
        })?;
        let Received::Changes {
            thread: id,
            turn: number,
            files: Some(files),
            ..
        } = reply
        else {
            return Ok(refusal(reply));
        };
        if id != thread || number != turn.0 {
            return Ok(error("These changes are unavailable."));
        }
        let summary = self
            .stream
            .snapshot()
            .turns
            .iter()
            .find(|t| t.thread == thread && t.turn == turn)
            .and_then(|t| t.changes)
            .or(summary)
            .unwrap_or(wire::Changes {
                files: files.len() as u32,
                incomplete: true,
                with_others: 0,
            });
        Ok(Reply::TurnChanges {
            cursor: self.stream.cursor(),
            summary,
            files: files.iter().map(project::file).collect(),
        })
    }
}
