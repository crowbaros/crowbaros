use crate::harness::{CompactionStatus, ContextUsage, HarnessCommand, TurnOutcome};
use crowbar_protocol::lever::CommandKind;
use std::collections::HashSet;
use std::time::Duration;

const IDLE: Duration = Duration::from_secs(30);
pub(super) const COMPACT: &str = "/compact";

pub(super) fn is_compact(kind: CommandKind, text: &str) -> bool {
    match kind {
        CommandKind::Compact => text.trim() == COMPACT,
        CommandKind::Slash => crate::harness::compact_slash_command(text),
        _ => false,
    }
}

pub(super) fn shows_usage(command: &HarnessCommand) -> bool {
    compact_command(command)
        || (command.kind == CommandKind::Slash && command.name.trim_start_matches('/') == "context")
}

pub(super) fn compact_command(command: &HarnessCommand) -> bool {
    matches!(command.kind, CommandKind::Slash | CommandKind::Compact)
        && command.name.trim_start_matches('/') == "compact"
}

pub(super) struct Candidate {
    pub(super) session: String,
    pub(super) turn: u64,
    pub(super) model: Option<String>,
}

#[derive(Default)]
pub(super) struct LiveContext {
    session: Option<String>,
    advertised: Option<CommandKind>,
    command_turn: Option<u64>,
    reported: Option<CompactionStatus>,
    active: HashSet<String>,
    finished: HashSet<String>,
    usage_fresh: bool,
    wait_for_lower_usage: bool,
    usage: Option<ContextUsage>,
    candidate: Option<Candidate>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CompactionDecision {
    pub(super) accepted: bool,
    pub(super) completed: bool,
}

#[cfg(any(test, feature = "test-support"))]
impl super::Service {
    pub fn context_usage_fresh_for_test(&self, thread: &str) -> bool {
        self.harnesses
            .context(&super::HarnessKey::Thread(thread.into()))
            .is_some_and(|context| context.usage_fresh)
    }
}

impl LiveContext {
    pub(super) fn bind(&mut self, session: &str) {
        if self.session.as_deref().is_some_and(|old| old != session) {
            *self = Self::default();
        }
        if self.session.is_none() {
            self.session = Some(session.to_owned());
        }
    }

    pub(super) fn clear_active(&mut self) {
        self.active.clear();
    }

    pub(super) fn compacting(&self, turn: u64) -> bool {
        self.command_turn == Some(turn)
    }

    pub(super) fn finish(&mut self, turn: u64, outcome: &mut TurnOutcome) -> bool {
        if !self.compacting(turn) {
            return false;
        }
        self.command_turn = None;
        if !matches!(outcome, TurnOutcome::Done) {
            return false;
        }
        match self.reported.take() {
            Some(CompactionStatus::Failed) => {
                *outcome = TurnOutcome::Failed("The harness could not compact the context.".into());
            }
            Some(CompactionStatus::Cancelled) => *outcome = TurnOutcome::Stopped,
            Some(CompactionStatus::InProgress | CompactionStatus::Completed) => {}
            None => return true,
        }
        false
    }

    pub(super) fn advertised(&mut self, session: Option<&str>, commands: &[HarnessCommand]) {
        let Some(id) = session else {
            self.advertised = None;
            self.candidate = None;
            return;
        };
        self.bind(id);
        let previous = self.advertised;
        self.advertised = commands.iter().find(|cmd| compact_command(cmd)).map(|cmd| cmd.kind);
        if previous.is_some() && self.advertised.is_none() {
            self.candidate = None;
        }
    }

    pub(super) fn prompt(
        &mut self,
        session: &str,
        turn: u64,
        text: &str,
        standalone: bool,
        candidate: Option<Candidate>,
    ) -> bool {
        self.bind(session);
        let compact = self
            .advertised
            .is_some_and(|kind| (standalone || kind == CommandKind::Compact) && is_compact(kind, text));
        self.usage_fresh = false;
        self.command_turn = compact.then_some(turn);
        self.reported = None;
        self.wait_for_lower_usage |= compact;
        self.candidate = candidate;
        compact
    }

    pub(super) fn compaction(
        &mut self,
        session: &str,
        id: Option<String>,
        status: CompactionStatus,
    ) -> CompactionDecision {
        self.bind(session);
        if let Some(id) = id {
            if self.finished.contains(&id) {
                return CompactionDecision {
                    accepted: false,
                    completed: false,
                };
            }
            if status == CompactionStatus::InProgress {
                self.active.insert(id);
            } else {
                self.active.remove(&id);
                self.finished.insert(id);
            }
        }
        self.candidate = None;
        if self.command_turn.is_some() {
            self.reported = Some(status);
        }
        if status != CompactionStatus::Completed {
            return CompactionDecision {
                accepted: true,
                completed: false,
            };
        }
        self.wait_for_lower_usage = true;
        CompactionDecision {
            accepted: true,
            completed: true,
        }
    }

    pub(super) fn pending_turn(&self) -> Option<u64> {
        self.wait(Duration::ZERO)?;
        self.candidate.as_ref().map(|candidate| candidate.turn)
    }

    pub(super) fn take_candidate(&mut self) -> Option<Candidate> {
        self.candidate.take()
    }

    pub(super) fn update(&mut self, session: &str, usage: Option<ContextUsage>) -> bool {
        self.bind(session);
        if usage.is_some_and(ContextUsage::below_limit) {
            self.wait_for_lower_usage = false;
        }
        self.usage_fresh = usage.is_some();
        let changed = self.usage != usage;
        self.usage = usage;
        changed
    }

    pub(super) fn usage_after_compact(&self) -> Option<ContextUsage> {
        self.usage.filter(|usage| self.usage_fresh && usage.below_limit())
    }

    pub(super) fn usage(&self) -> Option<ContextUsage> {
        self.usage
    }

    pub(super) fn wait(&self, elapsed: Duration) -> Option<Duration> {
        (self.candidate.is_some()
            && self.active.is_empty()
            && self.advertised.is_some()
            && self.usage_fresh
            && !self.wait_for_lower_usage
            && self.usage.is_some_and(ContextUsage::near_limit))
        .then(|| IDLE.saturating_sub(elapsed))
    }
}
