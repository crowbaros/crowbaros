use super::super::wire::{PeerReply, ReplyFrame, RequestOutcome, error_outcome, error_reply, guidance_refused};
use crate::agent_home::{self, Instructions, Skill, Skills};
use crate::guidance::{Held, Inspection};
use crate::harness::InstructionPrefix;
use crowbar_protocol::lever::{AgentHomeRequest, DefinitionContext, ErrorCode, Reply};
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc;
use std::task::Poll;

#[derive(Default)]
pub(super) struct Definitions {
    home: Option<PathBuf>,
    pending: Option<Pending>,
    finished: Option<(mpsc::Sender<Finished>, mpsc::Receiver<Finished>)>,
    inspecting: usize,
    reading_skills: usize,
}

const MAX_INSPECTIONS: usize = 4;

pub(in crate::service) type InstructionsRead = Result<SessionPrompt, String>;

#[derive(Default)]
pub(in crate::service) struct SessionPrompt {
    pub(in crate::service) text: Option<String>,
    pub(in crate::service) held: Held,
    pub(in crate::service) skills: Skills,
}

impl SessionPrompt {
    fn prepare(read: Instructions, prefix: Option<InstructionPrefix>) -> InstructionsRead {
        let digest = read.digest();
        let text = match (prefix, read.text) {
            (Some(load), Some(text)) => Some(format!("{}\n\n{text}", load()?)),
            (_, text) => text,
        };
        Ok(Self {
            text,
            held: Held {
                given: read.summary,
                digest,
            },
            skills: read.skills,
        })
    }
}

pub(in crate::service) struct SessionRead {
    pub(in crate::service) thread: String,
    pub(in crate::service) turn: u64,
    pub(in crate::service) read: InstructionsRead,
}

pub(in crate::service) struct SkillLookup {
    pub(in crate::service) peer: u64,
    pub(in crate::service) thread: String,
    pub(in crate::service) auth: String,
    pub(in crate::service) token: String,
    pub(in crate::service) session: String,
    pub(in crate::service) turn: u64,
    pub(in crate::service) skill: Skill,
    pub(in crate::service) offset: usize,
}

pub(in crate::service) struct SkillRead {
    pub(in crate::service) lookup: SkillLookup,
    pub(in crate::service) page: Result<String, &'static str>,
}

enum Finished {
    Session(SessionRead),
    Inspection(u64, ReplyFrame),
    Skill(Box<SkillRead>),
}

struct Pending {
    peer: Option<u64>,
    result: mpsc::Receiver<ReplyFrame>,
}

const UNAVAILABLE: &str = "Could not open the Agent's home. Check the account's home folder and try again.";

impl Definitions {
    pub(super) fn set_person_home(&mut self, home: PathBuf) {
        self.home = Some(home);
    }

    pub(super) fn start(&mut self, peer: u64, request: AgentHomeRequest, wake: Option<&UnixStream>) -> RequestOutcome {
        if self.pending.is_some() {
            return error_outcome(ErrorCode::Working, "The Agent's home is busy. Try again in a moment.");
        }
        let Some(home) = self.home.clone() else {
            return error_outcome(ErrorCode::StorageError, UNAVAILABLE);
        };
        let Some(mut wake) = wake.and_then(|socket| socket.try_clone().ok()) else {
            return error_outcome(ErrorCode::StorageError, UNAVAILABLE);
        };
        let (send, result) = mpsc::sync_channel(1);
        if std::thread::Builder::new()
            .name("agent-home".into())
            .spawn(move || {
                let reply = match crate::agent_home::run(&home, request) {
                    Ok(answer) => Reply::AgentHome(answer).into(),
                    Err(error) => error_reply(error.code, &error.message),
                };
                let _ = send.send(reply);
                let _ = wake.write_all(&[1]);
            })
            .is_err()
        {
            return error_outcome(ErrorCode::StorageError, UNAVAILABLE);
        }
        self.pending = Some(Pending {
            peer: Some(peer),
            result,
        });
        RequestOutcome::default()
    }

    pub(super) fn home(&self) -> Option<&PathBuf> {
        self.home.as_ref().filter(|home| !agent_home::is_empty(home))
    }

    fn spawn(
        &mut self,
        name: &str,
        wake: Option<&UnixStream>,
        work: impl FnOnce() -> Finished + Send + 'static,
    ) -> bool {
        let Some(mut wake) = wake.and_then(|socket| socket.try_clone().ok()) else {
            return false;
        };
        let sender = self.finished.get_or_insert_with(mpsc::channel).0.clone();
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let _ = sender.send(work());
                let _ = wake.write_all(&[1]);
            })
            .is_ok()
    }

    pub(super) fn read_for_session(
        &mut self,
        thread: &str,
        turn: u64,
        context: DefinitionContext,
        prefix: Option<InstructionPrefix>,
        wake: Option<&UnixStream>,
    ) -> Poll<InstructionsRead> {
        let Some(home) = self.home().cloned() else {
            return Poll::Ready(Ok(SessionPrompt::default()));
        };
        let thread = thread.to_owned();
        let started = self.spawn("session-instructions", wake, move || {
            let read = agent_home::instructions(&home, &context)
                .map_err(|error| error.message)
                .and_then(|read| SessionPrompt::prepare(read, prefix));
            Finished::Session(SessionRead { thread, turn, read })
        });
        if started {
            Poll::Pending
        } else {
            Poll::Ready(Err(UNAVAILABLE.into()))
        }
    }

    pub(super) fn inspect(&mut self, peer: u64, inspection: Inspection, wake: Option<&UnixStream>) -> RequestOutcome {
        let target = inspection.target.clone();
        if self.inspecting >= MAX_INSPECTIONS {
            return guidance_refused(
                target,
                ErrorCode::Working,
                "Lever is busy with other checks. Try again in a moment.",
            );
        }
        let home = self.home.clone();
        let started = self.spawn("guidance", wake, move || {
            Finished::Inspection(peer, Reply::Guidance(inspection.run(home.as_deref())).into())
        });
        if started {
            self.inspecting += 1;
            RequestOutcome::default()
        } else {
            guidance_refused(target, ErrorCode::StorageError, UNAVAILABLE)
        }
    }

    pub(super) fn read_skill(&mut self, lookup: SkillLookup, wake: Option<&UnixStream>) -> Result<(), &'static str> {
        if self.reading_skills >= MAX_INSPECTIONS {
            return Err("Lever is busy reading skills. Try again in a moment.");
        }
        let home = self.home.clone().ok_or(UNAVAILABLE)?;
        if !self.spawn("personal-skill", wake, move || {
            let page = lookup
                .skill
                .read(&home)
                .map_err(|_| "Could not read this version of the skill. Check the Agent's home.")
                .and_then(|text| crate::mcp::skills::page(&lookup.skill.path, &text, lookup.offset));
            Finished::Skill(Box::new(SkillRead { lookup, page }))
        }) {
            return Err(UNAVAILABLE);
        }
        self.reading_skills += 1;
        Ok(())
    }

    pub(super) fn forget(&mut self, peer: u64) {
        if let Some(pending) = &mut self.pending
            && pending.peer == Some(peer)
        {
            pending.peer = None;
        }
    }

    pub(super) fn completed(&mut self, sessions: &mut Vec<SessionRead>, skills: &mut Vec<SkillRead>) -> Vec<PeerReply> {
        let mut replies: Vec<_> = self.edited().into_iter().collect();
        for finished in self.finished.iter().flat_map(|(_, receiver)| receiver.try_iter()) {
            match finished {
                Finished::Session(read) => sessions.push(read),
                Finished::Skill(read) => {
                    self.reading_skills -= 1;
                    skills.push(*read);
                }
                Finished::Inspection(peer_id, message) => {
                    self.inspecting -= 1;
                    replies.push(PeerReply {
                        peer_id,
                        message,
                        subscribe: None,
                    });
                }
            }
        }
        replies
    }

    fn edited(&mut self) -> Option<PeerReply> {
        let message = match self.pending.as_ref()?.result.try_recv() {
            Ok(reply) => reply,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => error_reply(ErrorCode::StorageError, UNAVAILABLE),
        };
        Some(PeerReply {
            peer_id: self.pending.take()?.peer?,
            message,
            subscribe: None,
        })
    }
}
