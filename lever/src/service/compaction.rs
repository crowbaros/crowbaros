use crate::harness::{CompactionStatus, ContextUsage, HarnessCommand, TurnOutcome};
use crowbar_protocol::lever::CommandKind;
use std::collections::HashSet;
use std::time::Duration;

const IDLE: Duration = Duration::from_secs(30);
pub(super) const COMPACT: &str = "/compact";

pub(super) fn is_compact(kind: CommandKind, text: &str) -> bool {
    match kind {
        CommandKind::Compact => text.trim() == COMPACT,
        CommandKind::Slash => !text.contains(['\n', '\r']) && text.split_whitespace().next() == Some(COMPACT),
        _ => false,
    }
}

pub(super) fn shows_usage(command: &HarnessCommand) -> bool {
    compact_command(command) || (command.kind == CommandKind::Slash && command.name == "context")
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
    ready: bool,
    wait_for_lower_usage: bool,
    usage: Option<ContextUsage>,
    candidate: Option<Candidate>,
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
        if let Some(id) = session {
            self.bind(id);
        } else {
            *self = Self::default();
        }
        self.advertised = commands.iter().find(|cmd| compact_command(cmd)).map(|cmd| cmd.kind);
        if self.advertised.is_none() {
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
        self.ready = false;
        self.command_turn = compact.then_some(turn);
        self.reported = None;
        self.wait_for_lower_usage |= compact;
        self.candidate = candidate;
        compact
    }

    pub(super) fn compaction(&mut self, session: &str, id: Option<String>, status: CompactionStatus) -> bool {
        self.bind(session);
        if let Some(id) = id {
            if self.finished.contains(&id) {
                return false;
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
            return false;
        }
        self.wait_for_lower_usage = true;
        true
    }

    pub(super) fn take_candidate(&mut self) -> Option<Candidate> {
        self.candidate.take()
    }

    pub(super) fn update(&mut self, session: &str, usage: Option<ContextUsage>) -> bool {
        self.bind(session);
        if usage.is_some_and(ContextUsage::below_limit) {
            self.wait_for_lower_usage = false;
        }
        self.ready = self.active.is_empty()
            && self.advertised.is_some()
            && !self.wait_for_lower_usage
            && usage.is_some_and(ContextUsage::near_limit);
        let changed = self.usage != usage;
        self.usage = usage;
        changed
    }

    pub(super) fn usage(&self) -> Option<ContextUsage> {
        self.usage
    }

    pub(super) fn wait(&self, elapsed: Duration) -> Option<Duration> {
        (self.ready && self.candidate.is_some()).then(|| IDLE.saturating_sub(elapsed))
    }
}
