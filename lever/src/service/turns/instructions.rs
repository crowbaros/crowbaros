//! Gives a thread's new session the person's instructions, and records which
//! it was given.

use super::{HarnessKey, Service};
use crate::agent_home::Instructions;
use crate::guidance::{digest, no_channel};
use crate::harness::GivenInstructions;
use crate::log::Log;
use crate::service::wire::{Broadcast, NEW_SESSION_SOURCE, store_failed};
use std::task::Poll;

/// How far a turn's new session has come with the person's instructions.
#[derive(Default)]
pub(in crate::service) enum SessionStart {
    #[default]
    Unread,
    Reading,
    Read(Box<Reading>),
}

pub(in crate::service) struct Reading {
    instructions: Instructions,
    failed: bool,
    digest: String,
}

impl From<Result<Instructions, String>> for SessionStart {
    fn from(read: Result<Instructions, String>) -> Self {
        let failed = read.is_err();
        let instructions = read.unwrap_or_else(|reason| {
            let mut unread = Instructions::default();
            unread.summary.withheld = Some(reason);
            unread
        });
        Self::Read(Box::new(Reading {
            digest: String::new(),
            instructions,
            failed,
        }))
    }
}

impl Service {
    /// Reads the person's instructions for the session `turn` is about to
    /// open, and says whether the turn has to wait for them.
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

    /// Hands the harness what it takes of the instructions just before it
    /// opens a session, or continues `session`.
    pub(in crate::service) fn give_instructions(&mut self, thread: &str, session: Option<&str>) {
        let Some(SessionStart::Read(reading)) = self.turns.working_turn(thread).map(|active| &active.instructions)
        else {
            return;
        };
        let instance = self.slot_instance_id(&HarnessKey::Thread(thread.to_owned()));
        let Some(instance) = instance.and_then(|id| self.instance_config(&id)) else {
            return;
        };
        let takes = crate::factory::describe(instance.kind).takes_instructions;
        let mut withheld = (!takes && reading.instructions.text.is_some()).then(|| no_channel(&instance.name));
        let previous = session
            .filter(|session| !session.is_empty())
            .and_then(|session| self.recorded().session_instructions(session))
            .unwrap_or_default();
        let mut failed = reading.failed;
        let text = reading.instructions.text.clone().filter(|_| takes);
        let mut current = if failed {
            previous.clone()
        } else {
            digest(text.as_deref())
        };
        let given = GivenInstructions {
            text,
            changed: current != previous,
        };
        if let Some(Err(reason)) = self
            .thread_harness_mut(thread)
            .map(|harness| harness.prepare_instructions(given))
        {
            failed = true;
            current = previous;
            withheld = Some(reason);
        }
        if let Some(active) = self.turns.working_turn_mut(thread)
            && let SessionStart::Read(reading) = &mut active.instructions
        {
            reading.failed = failed;
            reading.digest = current;
            if withheld.is_some() {
                reading.instructions.summary.withheld = withheld;
            }
        }
    }

    /// Records what the session that just opened was given.
    pub(in crate::service) fn record_given_instructions(
        &mut self,
        thread: &str,
        session: &str,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let Some(active) = self.turns.working_turn_mut(thread) else {
            return Vec::new();
        };
        let SessionStart::Read(reading) = std::mem::take(&mut active.instructions) else {
            return Vec::new();
        };
        let summary = &reading.instructions.summary;
        if let Err(err) = self
            .record()
            .save_session_instructions(thread, session, &reading.digest, summary)
        {
            store_failed(log, &err);
        }
        match &summary.withheld {
            Some(reason) if reading.failed => {
                let note = format!("Lever could not give this session your instructions. {reason}");
                self.record_note(thread, NEW_SESSION_SOURCE, &note, false, log)
            }
            _ => Vec::new(),
        }
    }
}
