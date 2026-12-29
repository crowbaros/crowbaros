// SPDX-License-Identifier: MIT
use super::{CatalogState, Log, ModelCatalog, Service};
use crate::service::wire::{ACTIVITY, Broadcast, Effects};
use crowbar_protocol::lever::{Event as WireEvent, has_command_candidate};
use std::collections::HashMap;
use std::time::{Duration, Instant};

const COMMAND_GRACE: Duration = Duration::from_millis(250);
const PROBE_LIMIT: Duration = Duration::from_secs(5);

struct Opening {
    session: String,
    turn: u64,
    afresh: bool,
    catalog: Option<ModelCatalog>,
    current_model: Option<String>,
    deadline: Instant,
}

#[derive(Default)]
pub(super) struct CommandWaits {
    probes: HashMap<String, Instant>,
    sessions: HashMap<String, Opening>,
}

impl CatalogState {
    pub(in crate::service) fn note_offer_read(&mut self, instance: &str, home: bool) {
        let waiting = self.command_waits.probes.get_mut(instance);
        if !home && waiting.is_none() {
            return;
        }
        let ready = Instant::now() + COMMAND_GRACE;
        if let Some(deadline) = waiting {
            *deadline = (*deadline).min(ready);
        }
        self.instance_mut(instance).commands_ready_at.get_or_insert(ready);
    }
}

impl CommandWaits {
    pub(super) fn wait_for_probe(&mut self, instance: &str, ready: Option<Instant>) {
        let deadline = ready.unwrap_or_else(|| Instant::now() + PROBE_LIMIT);
        self.probes.entry(instance.to_owned()).or_insert(deadline);
    }

    pub(super) fn commands_received(&mut self, instance: &str) {
        self.probes.remove(instance);
    }
}

impl Service {
    pub(in crate::service) fn next_command_wait(&self) -> Option<Duration> {
        let now = Instant::now();
        self.catalog
            .command_waits
            .probes
            .values()
            .copied()
            .chain(self.catalog.command_waits.sessions.values().map(|open| open.deadline))
            .min()
            .map(|at| at.saturating_duration_since(now))
    }

    pub(super) fn probing_commands(&self, instance: &str) -> bool {
        self.catalog
            .instance(instance)
            .is_some_and(|c| c.commands_ready_at.is_some() || c.probes.iter().any(|p| p.target.model.is_none()))
            || self
                .probe_harness(instance)
                .is_some_and(crate::harness::Harness::probing_models)
    }

    pub(in crate::service) fn session_opened(
        &mut self,
        thread: String,
        session: String,
        afresh: bool,
        catalog: Option<ModelCatalog>,
        current_model: Option<String>,
        log: &mut Log,
    ) -> Effects {
        if let Some(active) = self.turns.working_turn(&thread)
            && !active.harness_command
            && !active.has_quotes
            && self.catalog.commands_for(&thread).is_none()
            && has_command_candidate(&active.message)
            && (afresh
                || active.move_commit.is_some()
                || active.handoff_pending
                || active.handoff_prompt.is_some()
                || active.task_context.is_some()
                || active.launch.is_some()
                || self.recorded().has_private_outcomes(&thread))
            && let Some(turn) = self.turns.turn_waiting_for_session(&thread)
        {
            self.catalog.command_waits.sessions.insert(
                thread,
                Opening {
                    session,
                    turn,
                    afresh,
                    catalog,
                    current_model,
                    deadline: Instant::now() + COMMAND_GRACE,
                },
            );
            return Effects::default();
        }
        self.on_session_ready(&thread, &session, afresh, catalog, current_model, log)
    }

    fn finish_opening(&mut self, thread: &str, open: Opening, log: &mut Log) -> Effects {
        if self.thread_harness(thread).and_then(|h| h.session_for_thread(thread)) != Some(open.session.as_str()) {
            return Effects::default();
        }
        self.on_session_ready(
            thread,
            &open.session,
            open.afresh,
            open.catalog,
            open.current_model,
            log,
        )
    }

    pub(in crate::service) fn finish_ended_command_wait(
        &mut self,
        thread: &str,
        turn: u64,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let sessions = &mut self.catalog.command_waits.sessions;
        if sessions.get(thread).is_some_and(|open| open.turn == turn)
            && let Some(open) = sessions.remove(thread)
            && !self.turns.has_working_turn(thread)
        {
            let effects = self.finish_opening(thread, open, log);
            self.reply_later_all(effects.replies);
            return effects.broadcasts;
        }
        Vec::new()
    }

    pub(in crate::service) fn finish_command_waits(&mut self, log: &mut Log) -> Effects {
        let mut effects = Effects::default();
        let now = Instant::now();
        let waits = &self.catalog.command_waits;
        let finished: Vec<_> = waits
            .probes
            .iter()
            .filter(|(instance, deadline)| now >= **deadline || !self.probing_commands(instance))
            .map(|(instance, _)| instance.clone())
            .collect();
        for instance in finished {
            self.catalog.command_waits.commands_received(&instance);
            effects.broadcasts.push(Broadcast {
                thread_id: ACTIVITY.to_owned(),
                message: WireEvent::Commands {
                    thread: None,
                    instance: Some(instance),
                    commands: Vec::new(),
                }
                .into(),
            });
        }
        let sessions: Vec<_> = self
            .catalog
            .command_waits
            .sessions
            .extract_if(|thread, open| now >= open.deadline || self.catalog.thread_commands.contains_key(thread))
            .collect();
        for (thread, open) in sessions {
            if self.turns.turn_waiting_for_session(&thread) == Some(open.turn) {
                effects.extend(self.finish_opening(&thread, open, log));
            }
        }
        effects
    }
}
