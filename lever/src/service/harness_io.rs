//! What a harness sends and the going of one: its events are read and
//! applied, an exited harness is torn down, and a stale or idle one is
//! stopped, above the parts of the service that each event reaches.

use super::slots::HarnessBatch;
use super::{HarnessKey, HarnessPollFd, Service, wire};
use crate::harness::HarnessEvent;
use crate::log::Log;

impl Service {
    /// Pollable descriptors for every running harness process.
    pub fn harness_poll_fds(&self) -> Vec<HarnessPollFd> {
        self.harnesses
            .poll_fds()
            .chain(self.title_poll_fds())
            .chain(self.image_gen_poll_fds())
            .collect()
    }

    /// Detects any harness process that exited on its own (even when a
    /// surviving child still holds its stdout pipe open, #427), drains any
    /// remaining buffered stdout without running post-batch idle reaping or
    /// queue draining, and runs full exit teardown right away.
    pub(super) fn reap_harnesses(&mut self, log: &mut Log) -> wire::Effects {
        let _cleanup = crate::sys::cleanup_pass();
        let mut effects = wire::Effects::default();
        for key in self.harnesses.exited_keys() {
            effects.extend(self.read_last_words_and_tear_down_if_exited(&key, log));
        }
        self.harvest_reaped_orphans();
        effects.extend(self.process_waits());
        effects
    }

    fn read_last_words_and_tear_down_if_exited(&mut self, key: &HarnessKey, log: &mut Log) -> wire::Effects {
        if !self.harnesses.has_exited(key) {
            return wire::Effects::default();
        }
        let mut effects = self.drain_harness_readable_only(key, log);
        let still_the_exited_one = self.harnesses.has_exited(key);
        if still_the_exited_one {
            effects.extend(self.on_harness_exited_for(key, log));
        }
        effects
    }

    /// Applies what the harnesses have read and Lever has yet to apply, for
    /// as long as one has more, and no more than eight times over.
    pub(super) fn apply_pending_harness_events(&mut self, log: &mut Log) -> wire::Effects {
        let mut effects = wire::Effects::default();
        for _ in 0..8 {
            let pending_keys = self.harnesses.keys_with_pending_events();
            if pending_keys.is_empty() {
                break;
            }
            for key in pending_keys {
                if self.harnesses.holds(&key) {
                    effects.extend(self.harness_readable_for(&key, log));
                }
            }
        }
        effects
    }

    pub(super) fn reap_stale_and_idle_harnesses(&mut self, log: &mut Log) -> Vec<wire::Broadcast> {
        let mut broadcasts = Vec::new();
        for key in self.harnesses.keys() {
            if !self.harnesses.holds(&key) {
                continue;
            }
            let stale = self.harnesses.is_env_stale(&key);
            let active = self.slot_has_active_work(&key);
            if stale && !self.slot_in_use(&key) {
                let thread_id = key.thread_id().map(str::to_string);
                self.stop_harness_slot(&key, "after harness settings changed", log);
                if let Some(thread_id) = thread_id {
                    broadcasts.extend(self.recover_recorded_thread(&thread_id, log));
                }
            } else if let HarnessKey::Probe(ref inst_id) = key
                && self.models_refresh_pending(inst_id)
                && !active
            {
                let inst_id = inst_id.clone();
                self.refresh_models_after_sign_in(&key, &inst_id, log);
            } else if self.slot_idle_remaining(&key).is_some_and(|left| left.is_zero()) && !self.check_before_idle(&key)
            {
                let thread_id = key.thread_id().map(str::to_string);
                self.stop_harness_slot(&key, "after idle timeout", log);
                if let Some(thread_id) = thread_id {
                    broadcasts.extend(self.recover_recorded_thread(&thread_id, log));
                }
            }
        }
        broadcasts
    }

    pub(super) fn harness_writable_for(&mut self, key: &HarnessKey, log: &mut Log) -> wire::Effects {
        if let HarnessKey::Title(id) = key {
            let broadcasts = self.on_title_writable(*id, log);
            return wire::Effects {
                broadcasts,
                replies: self.drain_peer_replies(),
            };
        }
        if let HarnessKey::ImageGen(id) = key {
            let mut replies: Vec<_> = self.on_image_gen_writable(*id, log).into_iter().collect();
            let broadcasts = self.take_deferred_broadcasts();
            replies.extend(self.drain_peer_replies());
            return wire::Effects { broadcasts, replies };
        }
        let ok = self.harnesses.harness_mut(key).is_none_or(|h| h.on_writable());
        if !ok {
            let mut effects = self.drain_harness_readable_only(key, log);
            let replaced_by_the_read = self.harnesses.harness_mut(key).is_none_or(|h| h.on_writable());
            if !replaced_by_the_read {
                effects.extend(self.on_harness_exited_for(key, log));
            }
            self.collect_abandoned_fork_archives(log);
            self.recheck_deferred_fork_discards();
            effects.extend(self.release_held(log));
            effects.broadcasts.extend(self.drain_queues(&[], log));
            effects.broadcasts.extend(self.activity_changed(log));
            effects.replies.extend(self.drain_peer_replies());
            return effects;
        }
        if self.harnesses.harness(key).is_some_and(|h| !h.wants_write()) {
            self.drain_pending_orphan_archives();
        }
        wire::Effects::default()
    }

    fn drain_harness_readable_only(&mut self, key: &HarnessKey, log: &mut Log) -> wire::Effects {
        let before = self.harnesses.session_wait(key);
        let previous = self
            .harnesses
            .harness(key)
            .and_then(|h| h.scheduled_session())
            .map(str::to_owned);
        let (harnesses, recorded) = self.harnesses_beside_record();
        let check_schedule = |turn| {
            let Some(thread) = key.thread_id() else {
                return Err("Could not identify the thread requesting this schedule.".into());
            };
            let (current, _) = recorded.tool_caller(thread, false, None, "This turn was stopped.")?;
            if current != turn {
                return Err("The turn requesting this schedule has ended.".into());
            }
            recorded.check_time_wait(thread, turn)
        };
        let Some(HarnessBatch {
            events,
            probes,
            generation: batch_gen,
            instance_id,
        }) = harnesses.read(key, &check_schedule)
        else {
            return wire::Effects::default();
        };
        // Persist probe sessions as ignored before handling events in case an event ends the harness.
        for probe in probes {
            self.ignore_session(&instance_id, &probe, "probe", log);
        }
        let mut effects = wire::Effects::default();
        if let Some(thread) = key.thread_id() {
            let session = self
                .harnesses
                .harness(key)
                .and_then(|h| h.scheduled_session())
                .map(str::to_owned);
            if previous != session {
                if let Some(owner) = session.as_deref()
                    && let Err(error) = self.record().set_session_schedule(thread, owner, true)
                {
                    wire::store_failed(log, &error);
                    return self.kill_harness_slot(key, "could not save which session scheduled work", log);
                }
                if let Some(old) = previous
                    && let Err(error) = self.record().set_session_schedule(thread, &old, false)
                {
                    wire::store_failed(log, &error);
                }
            }
            self.schedule_recorded(key);
        }
        let after = self.harnesses.session_wait(key);
        if before != after {
            if let Some(old) = before
                && after.as_ref().is_none_or(|new| new.wait != old.wait)
            {
                effects.broadcasts.push(self.session_wait_event(&old, "ended"));
            }
            if let Some(new) = after {
                effects.broadcasts.push(self.session_wait_event(&new, "waiting"));
            }
        }
        self.in_harness_batch = Some(Default::default());
        let mut only_words = true;
        for ev in events {
            let recipient_may_change = matches!(
                ev,
                HarnessEvent::SessionReady { .. }
                    | HarnessEvent::ModelSet { .. }
                    | HarnessEvent::ModeSet { .. }
                    | HarnessEvent::AccessChanged { .. }
                    | HarnessEvent::CatalogUpdated { .. }
            );
            only_words &= matches!(
                ev,
                HarnessEvent::TextChunk { .. } | HarnessEvent::SubagentMessage { .. }
            );
            match ev {
                HarnessEvent::Exited => {
                    effects.extend(self.on_harness_exited_for(key, log));
                    break;
                }
                other => effects.extend(self.apply_harness_event(key, other, log)),
            }
            if recipient_may_change && let Some(thread) = key.thread_id() {
                effects
                    .broadcasts
                    .extend(self.check_private_recipients(Some(thread), log));
            }
            let kill_why = self.harnesses.take_kill_wanted(key);
            if let Some(why) = kill_why {
                effects.extend(self.kill_harness_slot(key, why, log));
            }
            // Stop processing remaining events from the batch if the slot was replaced or stopped.
            if !self.harnesses.is_generation(key, batch_gen) {
                break;
            }
        }
        let stops = self.in_harness_batch.take().unwrap_or_default();
        if self.harnesses.is_generation(key, batch_gen) {
            for id in stops {
                if let Some(child) = self.recorded().working_subagent(&id)
                    && child.stop_asked.is_some()
                {
                    let thread = child.thread_id.clone();
                    let session = child.harness_session_id.clone();
                    self.cancel_late_subagent(&thread, &id, &session);
                }
            }
        }
        if let Some(thread) = key.thread_id() {
            self.look_at_reported_pictures(thread);
            self.settle_captures(thread, None, false);
            if !only_words {
                effects.broadcasts.extend(self.show_settled_videos(thread));
            }
        }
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
        if let HarnessKey::ImageGen(id) = key {
            let mut replies = self.on_image_gen_readable(*id, log);
            let broadcasts = self.take_deferred_broadcasts();
            replies.extend(self.drain_peer_replies());
            return wire::Effects { broadcasts, replies };
        }
        // Mark file writes before draining harness events so a turn's own edits are not misattributed (#591).
        self.mark_own_turn_changes();
        let mut effects = self.drain_harness_readable_only(key, log);
        // Tear down exited harness groups even without stdout EOF (surviving child) before reaping/draining (#427).
        effects.extend(self.read_last_words_and_tear_down_if_exited(key, log));
        effects.extend(self.finish_stopped_groups(log));
        self.collect_abandoned_fork_archives(log);
        self.recheck_deferred_fork_discards();
        effects.extend(self.release_held(log));
        // Flush held prompts after the batch in case a withdrawn request or ended subagent unblocked one.
        effects.broadcasts.extend(self.send_held_prompts(log));
        self.refresh_idle_timers();
        effects.broadcasts.extend(self.reap_stale_and_idle_harnesses(log));
        effects.broadcasts.extend(self.drain_queues(&[], log));
        effects.broadcasts.extend(self.keep_sides_within_parents(log));
        effects.broadcasts.extend(self.private_receipts(log));
        self.tell_threads_above(&mut effects.broadcasts, log);
        effects.broadcasts.extend(self.activity_changed(log));
        effects.replies.extend(self.drain_peer_replies());
        effects
    }

    /// Reads pending events from all running harnesses (convenience for
    /// in-process tests).
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn harness_readable(&mut self, log: &mut Log) -> wire::Effects {
        let mut effects = wire::Effects::default();
        for key in self.harnesses.keys() {
            effects.extend(self.harness_readable_for(&key, log));
        }
        for id in self.title_run_ids() {
            effects.broadcasts.extend(self.on_title_readable(id, log));
        }
        for id in self.image_gen_run_ids() {
            effects.replies.extend(self.on_image_gen_readable(id, log));
        }
        effects.broadcasts.extend(self.take_deferred_broadcasts());
        effects.replies.extend(self.drain_peer_replies());
        effects
    }
}
