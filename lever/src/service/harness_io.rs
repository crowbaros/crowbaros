//! What a harness sends and the going of one: its events are read and
//! applied, an exited harness is torn down, and a stale or idle one is
//! stopped, above the parts of the service that each event reaches.

use super::{HarnessKey, HarnessPollFd, Service, wire};
use crate::harness::HarnessEvent;
use crate::log::Log;

impl Service {
    /// Pollable descriptors for every running harness process.
    pub fn harness_poll_fds(&self) -> Vec<HarnessPollFd> {
        self.harnesses
            .iter()
            .map(|(key, slot)| HarnessPollFd {
                key: key.clone(),
                stdout_fd: slot.harness.stdout_fd(),
                stdin_fd: slot.harness.wants_write().then(|| slot.harness.stdin_fd()).flatten(),
            })
            .chain(self.title_poll_fds())
            .collect()
    }

    /// Detects any harness process that exited on its own (even when a
    /// surviving child still holds its stdout pipe open, #427), drains any
    /// remaining buffered stdout without running post-batch idle reaping or
    /// queue draining, and runs full exit teardown right away.
    pub(super) fn reap_harnesses(&mut self, log: &mut Log) -> wire::Effects {
        let mut effects = wire::Effects::default();
        let exited_keys: Vec<HarnessKey> = self
            .harnesses
            .iter_mut()
            .filter_map(|(k, slot)| slot.harness.has_exited().then(|| k.clone()))
            .collect();
        for key in exited_keys {
            if self.harnesses.contains_key(&key) {
                effects.extend(self.drain_harness_readable_only(&key, log));
            }
            if self.harnesses.contains_key(&key) {
                effects.extend(self.on_harness_exited_for(&key, log));
            }
        }
        self.harvest_reaped_orphans();
        effects.extend(self.process_waits());
        effects
    }

    /// Applies what the harnesses have read and Lever has yet to apply, for
    /// as long as one has more, and no more than eight times over.
    pub(super) fn apply_pending_harness_events(&mut self, log: &mut Log) -> wire::Effects {
        let mut effects = wire::Effects::default();
        for _ in 0..8 {
            let pending_keys: Vec<HarnessKey> = self
                .harnesses
                .iter()
                .filter(|(_, slot)| slot.harness.has_pending_events())
                .map(|(k, _)| k.clone())
                .collect();
            if pending_keys.is_empty() {
                break;
            }
            for key in pending_keys {
                if self.harnesses.contains_key(&key) {
                    effects.extend(self.harness_readable_for(&key, log));
                }
            }
        }
        effects
    }

    pub(super) fn reap_stale_and_idle_harnesses(&mut self, log: &mut Log) {
        let keys: Vec<HarnessKey> = self.harnesses.keys().cloned().collect();
        for key in keys {
            let Some(slot) = self.harnesses.get(&key) else {
                continue;
            };
            let stale = slot.env_stale;
            let active = self.slot_has_active_work(&key);
            if stale && !active {
                self.stop_harness_slot(&key, "after harness settings changed", log);
            } else if let HarnessKey::Probe(ref inst_id) = key
                && self.models_refresh_pending(inst_id)
                && !active
            {
                let inst_id = inst_id.clone();
                self.refresh_models_after_sign_in(&key, &inst_id, log);
            } else if self.slot_idle_remaining(&key).is_some_and(|left| left.is_zero()) {
                self.stop_harness_slot(&key, "after idle timeout", log);
            }
        }
    }

    pub(super) fn harness_writable_for(&mut self, key: &HarnessKey, log: &mut Log) -> wire::Effects {
        if let HarnessKey::Title(id) = key {
            let broadcasts = self.on_title_writable(*id, log);
            return wire::Effects {
                broadcasts,
                replies: self.drain_peer_replies(),
            };
        }
        let ok = self.harnesses.get_mut(key).is_none_or(|s| s.harness.on_writable());
        if !ok {
            let mut effects = self.on_harness_exited_for(key, log);
            effects.broadcasts.extend(self.drain_queues(log));
            effects.broadcasts.extend(self.activity_changed());
            effects.replies.extend(self.drain_peer_replies());
            return effects;
        }
        wire::Effects::default()
    }

    fn drain_harness_readable_only(&mut self, key: &HarnessKey, log: &mut Log) -> wire::Effects {
        let (events, probes, batch_gen, instance_id) = match self.harnesses.get_mut(key) {
            Some(slot) => {
                let events = slot.harness.on_readable();
                let probes = slot.harness.take_new_probe_sessions();
                (events, probes, slot.generation, slot.instance_id.clone())
            }
            None => return wire::Effects::default(),
        };
        // Persist probe sessions as ignored before handling events in case an event ends the harness.
        for probe in probes {
            self.ignore_session(&instance_id, &probe, "probe", log);
        }
        let mut effects = wire::Effects::default();
        self.in_harness_batch = true;
        for ev in events {
            match ev {
                HarnessEvent::Exited => {
                    effects.extend(self.on_harness_exited_for(key, log));
                    break;
                }
                other => effects.extend(self.apply_harness_event(key, other, log)),
            }
            let kill_why = self.harnesses.get_mut(key).and_then(|s| s.kill_wanted.take());
            if let Some(why) = kill_why {
                effects.extend(self.kill_harness_slot(key, why, log));
            }
            // Stop processing remaining events from the batch if the slot was replaced or stopped.
            if self.harnesses.get(key).is_none_or(|s| s.generation != batch_gen) {
                break;
            }
        }
        self.in_harness_batch = false;
        effects
    }

    pub(super) fn harness_readable_for(&mut self, key: &HarnessKey, log: &mut Log) -> wire::Effects {
        if let HarnessKey::Title(id) = key {
            let broadcasts = self.on_title_readable(*id, log);
            return wire::Effects {
                broadcasts,
                replies: self.drain_peer_replies(),
            };
        }
        // Mark file writes before draining harness events so a turn's own edits are not misattributed (#591).
        self.mark_own_turn_changes();
        let mut effects = self.drain_harness_readable_only(key, log);
        // Tear down exited harness groups even without stdout EOF (surviving child) before reaping/draining (#427).
        if self.harnesses.get_mut(key).is_some_and(|s| s.harness.has_exited()) {
            effects.extend(self.on_harness_exited_for(key, log));
        }
        // Flush held prompts after the batch in case a withdrawn request or ended subagent unblocked one.
        effects.broadcasts.extend(self.send_held_prompts(log));
        self.refresh_idle_timers();
        self.reap_stale_and_idle_harnesses(log);
        effects.broadcasts.extend(self.drain_queues(log));
        effects.broadcasts.extend(self.activity_changed());
        effects.replies.extend(self.drain_peer_replies());
        effects
    }

    /// Reads pending events from all running harnesses (convenience for
    /// in-process tests).
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn harness_readable(&mut self, log: &mut Log) -> wire::Effects {
        let keys: Vec<HarnessKey> = self.harnesses.keys().cloned().collect();
        let mut effects = wire::Effects::default();
        for key in keys {
            effects.extend(self.harness_readable_for(&key, log));
        }
        for id in self.title_run_ids() {
            effects.broadcasts.extend(self.on_title_readable(id, log));
        }
        effects.replies.extend(self.drain_peer_replies());
        effects
    }
}
