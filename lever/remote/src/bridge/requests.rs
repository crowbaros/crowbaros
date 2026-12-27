// SPDX-License-Identifier: MIT

use super::{ClientRequest as Local, Reply as Received, Session, io, lever, project, wire};
use lever::{TAKE_BACK, TurnText};
use wire::{Prompt, Reply, Request, SecretAnswer, Target, TextSource, TurnId};

fn error(message: &str) -> Reply {
    Reply::Error {
        message: message.to_owned(),
    }
}

fn refusal(reply: Received) -> Reply {
    match reply {
        Received::Error { message, .. } | Received::ThreadRefused { message, .. } => Reply::Error { message },
        Received::Closing { .. } => error("Waiting on desktop"),
        _ => error("Lever could not complete this request."),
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

impl Session<'_> {
    fn primary(&self, id: &str) -> Option<String> {
        self.projects.iter().find(|p| p.id == id).map(|p| p.primary.clone())
    }

    fn send(&self, target: Target, text: String) -> Option<Local> {
        let (thread, project, cwd, instance, model, effort, mode) = match target {
            Target::Thread { thread } => (Some(thread), None, None, None, None, None, None),
            Target::New {
                project,
                instance,
                model,
                effort,
                mode,
            } => {
                let cwd = match &project {
                    Some(id) => Some(self.primary(id)?),
                    None => None,
                };
                (None, project, cwd, Some(instance), Some(model), effort, Some(mode))
            }
        };
        Some(Local::Send {
            conversation: None,
            draft_key: None,
            request: None,
            expected_start: None,
            expected_mode: None,
            thread,
            retry: None,
            project,
            text,
            cwd,
            workspace: None,
            instance,
            mode,
            model,
            effort,
            switches: None,
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
        })
    }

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
            Request::Choices { project, thread } => return self.choices(project, thread),
            Request::ReadImage { thread, image } => return self.image(thread, image),
            Request::TurnChanges { thread, turn } => return self.changes(thread, turn),
            Request::ReadText {
                thread,
                turn,
                source,
                offset,
            } => read_text(thread, turn, source, offset),
            Request::Send { target, text } => {
                let Some(send) = self.send(target, text) else {
                    return Ok(error("This project is unavailable."));
                };
                send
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
            Request::Rename { thread, title } => Local::Rename { thread, title },
            Request::Archive { thread, .. } if self.closing.contains(&thread) => {
                return Ok(error("Waiting on desktop"));
            }
            Request::Archive { thread, archived } => Local::Archive {
                thread,
                archived: Some(archived),
            },
        };
        Ok(match self.ask(local)? {
            Received::Ok
            | Received::Archived { .. }
            | Received::ModelSet { .. }
            | Received::EffortSet { .. }
            | Received::ModeSet { .. } => Reply::Ok {},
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
            other => refusal(other),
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
                let cursor = self.recent(&thread, &record.turns, record.more)?;
                (record.turns, record.more, cursor)
            }
            reply => return Ok(refusal(reply)),
        };
        Ok(Reply::Turns {
            cursor,
            turns: turns.iter().map(|t| project::turn(&thread, t)).collect(),
            more,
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

    fn choices(&mut self, project: Option<String>, thread: Option<String>) -> io::Result<Reply> {
        let cwd = match (thread, project) {
            (Some(id), _) => self.threads.get(&id).map(|t| t.cwd.clone()),
            (_, Some(id)) => self.primary(&id),
            _ => Some(String::new()),
        };
        let Some(cwd) = cwd else {
            return Ok(error("This working folder is unavailable."));
        };
        let cwd = (!cwd.is_empty()).then_some(cwd);
        let reply = self.ask(Local::Status)?;
        let Received::Status(status) = reply else {
            return Ok(refusal(reply));
        };
        let mut instances = Vec::new();
        for harness in status.harnesses {
            let reply = self.ask(Local::Models {
                instance: Some(harness.id.clone()),
                cwd: cwd.clone(),
                refresh: false,
                include_hidden: false,
            })?;
            let Received::Models { offer, .. } = reply else {
                continue;
            };
            let mut instance = project::instance(&harness.id, &harness.name, &offer);
            for model in &mut instance.models {
                if let Received::Efforts { efforts, .. } = self.ask(Local::Efforts {
                    instance: Some(harness.id.clone()),
                    cwd: cwd.clone(),
                    model: model.id.clone(),
                })? {
                    model.efforts = project::efforts(&efforts);
                }
            }
            instances.push(instance);
        }
        Ok(Reply::Choices {
            cursor: self.stream.cursor(),
            instances,
        })
    }
}
