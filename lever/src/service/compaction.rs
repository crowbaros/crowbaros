use crate::harness::{ContextUsage, HarnessCommand};
use crowbar_protocol::lever::CommandKind;
use std::time::Duration;

const IDLE: Duration = Duration::from_secs(30);
pub(super) const COMPACT: &str = "/compact";

pub(super) fn is_compact(text: &str) -> bool {
    text.split_whitespace()
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case(COMPACT))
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
    advertised: bool,
    awaiting_boundary: bool,
    last_compaction: Option<String>,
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

    pub(super) fn awaiting_boundary(&self) -> bool {
        self.awaiting_boundary
    }

    pub(super) fn advertised(&mut self, session: Option<&str>, commands: &[HarnessCommand]) {
        if let Some(id) = session {
            self.bind(id);
        } else {
            *self = Self::default();
        }
        self.advertised = commands.iter().any(compact_command);
        if !self.advertised {
            self.candidate = None;
        }
    }

    pub(super) fn prompt(&mut self, session: &str, text: &str, candidate: Option<Candidate>) {
        self.bind(session);
        self.ready = false;
        self.awaiting_boundary = self.advertised && is_compact(text);
        self.wait_for_lower_usage |= self.awaiting_boundary;
        self.candidate = candidate;
    }

    pub(super) fn compacted(&mut self, session: &str, id: Option<String>) -> bool {
        self.bind(session);
        if id.is_some() && id == self.last_compaction {
            return false;
        }
        self.last_compaction = id;
        self.wait_for_lower_usage = true;
        self.candidate = None;
        self.awaiting_boundary = false;
        true
    }

    pub(super) fn take_candidate(&mut self) -> Option<Candidate> {
        self.candidate.take()
    }

    pub(super) fn update(&mut self, session: &str, usage: Option<ContextUsage>) -> bool {
        self.bind(session);
        if let Some(sample) = usage
            && sample.compact_at.is_some()
            && !sample.near_limit()
        {
            self.wait_for_lower_usage = false;
        }
        self.ready = self.advertised && !self.wait_for_lower_usage && usage.is_some_and(ContextUsage::near_limit);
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
