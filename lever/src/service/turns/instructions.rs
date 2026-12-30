use super::{HarnessKey, Service};
use crate::agent_home::{Instructions, Skills};
use crate::guidance::{Held, no_channel};
use crate::harness::{GivenInstructions, InstructionChannel};
use crate::log::Log;
use crate::service::wire::{Broadcast, NEW_SESSION_SOURCE, ThreadChange, store_failed, thread_updated};
use crowbar_protocol::lever::SessionInstructions;
use std::task::Poll;

#[derive(Default)]
pub(in crate::service) enum SessionStart {
    #[default]
    Unread,
    Reading,
    Read(Box<Result<Instructions, String>>),
}

impl From<Result<Instructions, String>> for SessionStart {
    fn from(read: Result<Instructions, String>) -> Self {
        Self::Read(Box::new(read))
    }
}

pub(in crate::service) struct Given {
    turn: u64,
    continues: Option<(String, Held)>,
    told: Result<(Held, Skills), String>,
}

impl Given {
    fn held(self, session: &str, forked: bool, afresh: bool) -> (Held, Skills) {
        self.told.unwrap_or_else(|reason| {
            let kept = self
                .continues
                .filter(|(earlier, _)| forked || (!afresh && earlier == session))
                .map_or_else(Held::default, |(_, held)| held);
            let reason = if kept.lists_skills() {
                format!("{reason} Lever can’t read personal skills for this session from its earlier list.")
            } else {
                reason
            };
            let held = Held {
                given: SessionInstructions {
                    withheld: Some(reason),
                    ..kept.given
                },
                digest: kept.digest,
            };
            (held, Skills::new())
        })
    }
}

impl Service {
    pub(in crate::service) fn awaits_instructions(&mut self, thread: &str, turn: u64) -> bool {
        match self.turns.working_turn(thread).map(|active| &active.instructions) {
            Some(SessionStart::Unread) => {}
            Some(SessionStart::Reading) => return true,
            Some(SessionStart::Read(_)) | None => return false,
        }
        let key = HarnessKey::Thread(thread.to_owned());
        let read = match (self.slot_instance_id(&key), self.recorded().meta(thread)) {
            (Some(instance), Ok(Some(meta))) if !self.recorded().follows_brief(thread) => {
                let context = self.definition_context(&instance, self.recorded().guided_project(thread, &meta.cwd));
                self.pending_actions.read_instructions(thread, turn, context)
            }
            _ => return false,
        };
        let start = match read {
            Poll::Pending => SessionStart::Reading,
            Poll::Ready(read) => read.into(),
        };
        let waits = matches!(start, SessionStart::Reading);
        if let Some(active) = self.turns.working_turn_mut(thread) {
            active.instructions = start;
        }
        waits
    }

    pub(in crate::service) fn keeps_other_instructions(&self, thread: &str, cwd: &str) -> bool {
        let read = match self.turns.working_turn(thread).map(|active| &active.instructions) {
            Some(SessionStart::Read(read)) => read.as_ref().as_ref(),
            _ => return false,
        };
        let text = read.ok().and_then(|read| read.text.as_deref());
        self.thread_harness(thread)
            .is_some_and(|harness| harness.keeps_other_instructions(cwd, text))
    }

    pub(in crate::service) fn restart_for_instructions(
        &mut self,
        thread: &str,
        turn: u64,
        instance: &str,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let key = HarnessKey::Thread(thread.to_owned());
        let folder = self.take_starting_session_folder(thread);
        self.stop_harness_slot(&key, "so that its next start gives the person's instructions", log);
        self.note_starting_session_folder(thread, folder);
        match self.ensure_harness(key, instance, log) {
            Ok(()) => Vec::new(),
            Err(error) => self.fail_turn(thread, turn, error, log),
        }
    }

    pub(in crate::service) fn give_instructions(
        &mut self,
        thread: &str,
        turn: u64,
        continued: Option<(&str, Option<u64>)>,
    ) {
        let given = self.hand_over(thread, turn, continued);
        if let Some(slot) = self.harnesses.given_mut(thread) {
            *slot = given;
        }
    }

    fn hand_over(&mut self, thread: &str, turn: u64, continued: Option<(&str, Option<u64>)>) -> Option<Given> {
        let active = self.turns.working_turn_mut(thread)?;
        let SessionStart::Read(read) = std::mem::take(&mut active.instructions) else {
            return None;
        };
        let instance = self.slot_instance_id(&HarnessKey::Thread(thread.to_owned()))?;
        let instance = self.instance_config(&instance)?;
        let channel = crate::factory::describe(instance.kind).instructions;
        let (text, told, skills) = match *read {
            Ok(Instructions { text, .. }) if channel == InstructionChannel::Missing => {
                let given = SessionInstructions {
                    withheld: text.map(|_| no_channel(&instance.name)),
                    ..Default::default()
                };
                (
                    None,
                    Ok(Held {
                        given,
                        ..Default::default()
                    }),
                    Skills::new(),
                )
            }
            Ok(read) => {
                let digest = read.digest();
                (
                    read.text,
                    Ok(Held {
                        given: read.summary,
                        digest,
                    }),
                    read.skills,
                )
            }
            Err(reason) => (None, Err(reason), Skills::new()),
        };
        let continues = continued
            .filter(|(session, _)| channel == InstructionChannel::History && !session.is_empty())
            .map(|(session, through)| {
                let held = self.recorded().session_instructions(session, through);
                (session.to_owned(), held.unwrap_or_default())
            });
        let earlier = continues.as_ref().map_or("", |(_, held)| held.digest.as_str());
        let given = GivenInstructions {
            text,
            changed: told.as_ref().is_ok_and(|told| told.digest != earlier),
        };
        let prepared = self.thread_harness_mut(thread)?.prepare_instructions(given);
        Some(Given {
            turn,
            continues,
            told: prepared.and(told).map(|held| (held, skills)),
        })
    }

    pub(in crate::service) fn forget_given_instructions(&mut self, thread: &str, turn: u64) {
        if let Some(slot) = self.harnesses.given_mut(thread) {
            slot.take_if(|given| given.turn == turn);
        }
    }

    pub(in crate::service) fn record_given_instructions(
        &mut self,
        thread: &str,
        session: &str,
        afresh: bool,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let Some(given) = self.harnesses.given_mut(thread).and_then(Option::take) else {
            self.harnesses.set_skills(thread, session, Skills::new());
            return Vec::new();
        };
        let forked = self
            .thread_harness(thread)
            .is_some_and(|harness| harness.forked_session(session));
        let turn = given.turn;
        let failed = given.told.is_err();
        let (held, skills) = given.held(session, forked, afresh);
        self.harnesses.set_skills(thread, session, skills);
        let mut broadcasts = Vec::new();
        if self.recorded().started_instructions(thread).unwrap_or_default() != held {
            broadcasts.push(thread_updated(thread, ThreadChange::default()));
        }
        if let Err(err) = self.record().save_session_instructions(thread, turn, session, &held) {
            store_failed(log, &err);
        }
        if let Some(reason) = held.given.withheld.filter(|_| failed) {
            let kept = if held.given.sources.is_empty() {
                ""
            } else {
                " Earlier text stays in the session’s history."
            };
            let note =
                format!("Lever could not give this session your instructions or personal skills. {reason}{kept}");
            let after_turn = !self.turns.has_working_turn(thread);
            broadcasts.extend(self.record_note(thread, NEW_SESSION_SOURCE, &note, after_turn, log));
        }
        broadcasts
    }

    pub(in crate::service) fn release_uninstructed_session(&mut self, thread: &str) {
        if !self.opened_without_instructions(thread) {
            return;
        }
        if let Some(harness) = self.thread_harness_mut(thread) {
            harness.forget_session(thread);
        }
        self.catalog.forget_session_folder(thread);
    }

    fn opened_without_instructions(&self, thread: &str) -> bool {
        self.pending_actions.has_agent_home()
            && self
                .thread_harness(thread)
                .is_some_and(|harness| harness.session_for_thread(thread).is_some())
            && self
                .slot_instance_id(&HarnessKey::Thread(thread.to_owned()))
                .and_then(|instance| self.instance_config(&instance))
                .is_some_and(|instance| {
                    crate::factory::describe(instance.kind).instructions == InstructionChannel::EachStart
                })
    }
}
