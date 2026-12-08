//! Harness slot management, spawn/fallback, idle timeout calculation, and exit cleanup.

use super::turns::WorkingSubagent;
use super::wire::{Broadcast, Effects, PeerReply, TurnEnd, subagent_event, turn_ended, unix_now};
use super::{HarnessKey, ManagedHarness, Service, session_owned_by_other_in};
use crate::harness::{Harness, HarnessConfig, HarnessLaunchOptions, HarnessSpawnError};
use crate::log::{Event, Log};
use crate::store::SubagentRecord;
use crowbar_protocol::lever::{SubagentState, TurnState};
use std::time::{Duration, Instant};

/// Maximum idle time for the short-lived probe harness used for non-thread
/// catalog (`models`, `efforts`, `commands`) and idle-thread `delete` calls.
const MAX_PROBE_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

impl Service {
    pub(super) fn thread_harness(&self, thread_id: &str) -> Option<&dyn Harness> {
        self.harnesses
            .get(&HarnessKey::Thread(thread_id.to_string()))
            .map(|s| s.harness.as_ref())
    }

    pub(super) fn thread_harness_mut(&mut self, thread_id: &str) -> Option<&mut Box<dyn Harness>> {
        self.harnesses
            .get_mut(&HarnessKey::Thread(thread_id.to_string()))
            .map(|s| &mut s.harness)
    }

    pub(super) fn probe_harness(&self, instance_id: &str) -> Option<&dyn Harness> {
        self.harnesses
            .get(&HarnessKey::Probe(instance_id.to_string()))
            .map(|s| s.harness.as_ref())
    }

    pub(super) fn probe_harness_mut(&mut self, instance_id: &str) -> Option<&mut Box<dyn Harness>> {
        self.harnesses
            .get_mut(&HarnessKey::Probe(instance_id.to_string()))
            .map(|s| &mut s.harness)
    }

    pub(super) fn slot_instance_id(&self, key: &HarnessKey) -> Option<String> {
        self.harnesses
            .get(key)
            .map(|s| s.instance_id.clone())
            .or_else(|| key.probe_instance_id().map(str::to_string))
    }

    pub(super) fn any_free_models_stale_for(&self, instance_id: &str) -> bool {
        self.harnesses
            .values()
            .any(|s| s.instance_id == instance_id && s.free_models_stale)
    }

    /// The harness processes Lever has running, a title's run among them:
    /// what ending another harness's processes, or reaping orphans, must
    /// leave alone.
    pub(super) fn active_harness_pids(&self, exclude: Option<&HarnessKey>) -> Vec<u32> {
        self.harnesses
            .iter()
            .filter(|(k, _)| exclude != Some(*k))
            .filter_map(|(_, s)| s.harness.pid())
            .chain(self.title_run_pids())
            .collect()
    }

    /// Whether `session_id` is currently owned or being loaded by any running
    /// harness of the same instance for a thread other than `thread_id`.
    pub(super) fn session_owned_or_loading_elsewhere(
        &self,
        instance_id: &str,
        thread_id: &str,
        session_id: &str,
    ) -> bool {
        self.harnesses.iter().any(|(key, slot)| {
            if slot.instance_id != instance_id || key.thread_id() == Some(thread_id) {
                return false;
            }
            slot.harness
                .thread_for_session(session_id)
                .is_some_and(|owner| owner != thread_id)
                || slot.harness.is_loading_session(session_id)
        })
    }

    /// Whether `session_id` is currently owned by any running harness of the
    /// same instance for a thread other than `thread_id`.
    pub(super) fn session_owned_by_other(&self, instance_id: &str, thread_id: &str, session_id: &str) -> bool {
        session_owned_by_other_in(&self.harnesses, instance_id, thread_id, session_id)
    }

    /// Resolves the harness instance owning `thread_id` from its live slot,
    /// falling back to the stored thread record.
    pub(super) fn live_thread_instance(&self, thread_id: &str) -> Option<String> {
        if let Some(id) = self.slot_instance_id(&HarnessKey::Thread(thread_id.to_string())) {
            return Some(id);
        }
        self.recorded()
            .meta(thread_id)
            .ok()
            .flatten()
            .and_then(|meta| self.resolve_thread_instance(&meta))
    }

    /// All live child/subagent session IDs belonging to threads on `instance_id`.
    pub(super) fn harness_children_for_instance(&self, instance_id: &str) -> Vec<String> {
        self.turns
            .harness_children_where(|tid| self.live_thread_instance(tid).as_deref() == Some(instance_id))
    }

    /// Whether `child_sid` is a live child/subagent session on `instance_id`.
    pub(super) fn instance_has_harness_child(&self, instance_id: &str, child_sid: &str) -> bool {
        self.turns.contains_harness_child_where(child_sid, |tid| {
            self.live_thread_instance(tid).as_deref() == Some(instance_id)
        })
    }

    /// Whether `child_sid` is currently owned by another thread on the same
    /// harness instance as `thread_id`.
    pub(super) fn subagent_owned_by_other_in_instance(&self, thread_id: &str, child_sid: &str) -> bool {
        let Some(instance_id) = self.live_thread_instance(thread_id) else {
            return false;
        };
        self.turns.subagent_owned_by_other_where(thread_id, child_sid, |tid| {
            self.live_thread_instance(tid).as_deref() == Some(instance_id.as_str())
        })
    }

    pub(super) fn clear_idle_since(&mut self, key: &HarnessKey) {
        if let Some(slot) = self.harnesses.get_mut(key) {
            slot.idle_since = None;
        }
    }

    pub(super) fn request_kill_for_thread(&mut self, thread_id: &str, why: &'static str) {
        if let Some(slot) = self.harnesses.get_mut(&HarnessKey::Thread(thread_id.to_string())) {
            slot.kill_wanted = Some(why);
        }
    }

    pub(super) fn holds_prompt_during_subagent_request(&self, thread_id: &str) -> bool {
        self.thread_harness(thread_id)
            .is_some_and(|h| h.capabilities().holds_prompt_during_subagent_request)
    }

    pub(super) fn subagent_request_holds_prompt(&self, thread_id: &str) -> bool {
        self.holds_prompt_during_subagent_request(thread_id) && self.turns.has_waiting_subagent_request(thread_id)
    }

    pub(super) fn slot_has_active_work(&self, key: &HarnessKey) -> bool {
        self.turns.has_active_work_for(key)
            || key.thread_id().is_some_and(|tid| {
                self.terminal_reads.has_work_for_thread(tid)
                    || self.captures.has_work_for_thread(tid)
                    || self.waits.has_work_for_thread(tid)
                    || self.pending_actions.has_work_for_thread(tid)
            })
            || self.catalog.has_active_work_for(key)
            || self.discovery.has_active_work_for(key)
            || self.harnesses.get(key).is_some_and(|s| s.harness.probing_models())
    }

    fn harness_label(&self, key: &HarnessKey, instance_id: Option<&str>, pid: Option<u32>) -> String {
        let name = instance_id
            .and_then(|id| self.instance_config(id))
            .map(|c| c.name.as_str())
            .or(instance_id)
            .unwrap_or("harness");
        match (pid, key.thread_id()) {
            (Some(pid), Some(tid)) => format!("{name} (process {pid}) for {tid}"),
            (Some(pid), None) => format!("{name} (process {pid})"),
            (None, Some(tid)) => format!("{name} for {tid}"),
            (None, None) => name.to_string(),
        }
    }

    fn slot_idle_timeout(&self, key: &HarnessKey) -> Duration {
        match key {
            HarnessKey::Thread(_) => self.idle_timeout,
            HarnessKey::Probe(_) | HarnessKey::Title(_) => self.idle_timeout.min(MAX_PROBE_IDLE_TIMEOUT),
        }
    }

    /// How long `key` may still sit idle, when it is idle.
    pub(super) fn slot_idle_remaining(&self, key: &HarnessKey) -> Option<Duration> {
        let slot = self.harnesses.get(key)?;
        let since = slot.idle_since?;
        if self.slot_has_active_work(key) {
            return None;
        }
        Some(self.slot_idle_timeout(key).saturating_sub(since.elapsed()))
    }

    pub(super) fn ensure_harness(&mut self, key: HarnessKey, instance_id: &str, log: &mut Log) -> Result<(), String> {
        self.ensure_harness_with_config(key, instance_id, None, log)
    }

    pub(super) fn ensure_harness_with_config(
        &mut self,
        key: HarnessKey,
        instance_id: &str,
        pre_resolved: Option<HarnessConfig>,
        log: &mut Log,
    ) -> Result<(), String> {
        if self.harnesses.contains_key(&key) {
            if self.harnesses.get(&key).is_some_and(|s| s.env_stale) && !self.slot_has_active_work(&key) {
                self.stop_harness_slot(&key, "after harness settings changed", log);
            } else {
                return Ok(());
            }
        }
        let cfg = match pre_resolved {
            Some(cfg) => cfg,
            None => self
                .resolve_harness_config(instance_id)
                .map_err(|err| err.message().to_string())?,
        };
        let free_hosted_models = self.free_hosted_models_for(instance_id);
        self.refresh_actions();
        let thread_id = key.thread_id().map(str::to_string);
        let cgroup_dir = thread_id
            .as_deref()
            .and_then(|tid| self.cgroups.prepare_thread_group(tid, log));
        let wayland_display = thread_id
            .as_deref()
            .and_then(|tid| self.thread_wayland_socket(tid, log));
        self.sync_fulcrum_wayland_generation();
        let mcp_server = self.mcp.register_harness(&key, self.actions.permission_specs());

        let spawn_opts = HarnessLaunchOptions {
            free_hosted_models,
            mcp_server: mcp_server.clone(),
            thread_id: thread_id.clone(),
            cgroup_dir: cgroup_dir.clone(),
            wayland_display: wayland_display.clone(),
            unsaved: false,
        };
        let (harness, in_cgroup) = match self.harness_factory.spawn(&cfg, spawn_opts) {
            Ok(harness) => (harness, cgroup_dir.is_some()),
            Err(HarnessSpawnError::Cgroup(io_err)) => {
                if let Some(tid) = thread_id.as_deref() {
                    self.cgroups.note_spawn_placement_failed(tid, &io_err, log);
                }
                match self.harness_factory.spawn(
                    &cfg,
                    HarnessLaunchOptions {
                        free_hosted_models,
                        mcp_server,
                        thread_id: thread_id.clone(),
                        cgroup_dir: None,
                        wayland_display,
                        unsaved: false,
                    },
                ) {
                    Ok(harness) => (harness, false),
                    Err(err) => {
                        self.mcp.remove_harness(&key);
                        return Err(err.to_string());
                    }
                }
            }
            Err(HarnessSpawnError::Harness(msg)) => {
                self.mcp.remove_harness(&key);
                if let Some(tid) = thread_id.as_deref() {
                    self.cgroups.remove_if_empty(tid);
                }
                return Err(msg);
            }
        };

        if !in_cgroup && let (Some(tid), Some(pid)) = (thread_id.as_deref(), harness.pid()) {
            self.cgroups
                .record_fallback_process(tid, pid, harness.start_time().unwrap_or(0));
        }

        let who = self.harness_label(&key, Some(instance_id), harness.pid());
        let _ = log.write(Event::Harness, &format!("started {who}"));

        self.next_harness_gen = self.next_harness_gen.wrapping_add(1);
        let generation = self.next_harness_gen;
        if let Some(tid) = thread_id.as_deref() {
            self.turns.take_session_reset(tid);
        }
        let slot_in_cgroup = in_cgroup && harness.is_in_cgroup();
        self.harnesses.insert(
            key,
            ManagedHarness {
                instance_id: instance_id.to_string(),
                harness,
                generation,
                idle_since: None,
                env_stale: false,
                free_models_stale: false,
                kill_wanted: None,
                live_list_unanswered: false,
                in_cgroup: slot_in_cgroup,
            },
        );
        Ok(())
    }

    /// Records the harness child's fallback process group when the child
    /// spawns lazily after `ensure_harness` (for example in `ensure_session`)
    /// without cgroup placement.
    pub(super) fn sync_fallback_pid(&mut self, key: &HarnessKey) {
        let Some(tid) = key.thread_id() else {
            return;
        };
        let Some(slot) = self.harnesses.get(key) else {
            return;
        };
        if let Some(pid) = slot.harness.pid()
            && (!slot.in_cgroup || !slot.harness.is_in_cgroup())
        {
            self.cgroups
                .record_fallback_process(tid, pid, slot.harness.start_time().unwrap_or(0));
        }
    }

    pub(super) fn stop_harness_slot(&mut self, key: &HarnessKey, reason: &str, log: &mut Log) {
        let keep = self.active_harness_pids(Some(key));
        let mut stopped_instance = None;
        if let Some(slot) = self.harnesses.remove(key) {
            let pid = slot.harness.pid();
            let inst_id = slot.instance_id;
            slot.harness.stop();
            if let Some(tid) = key.thread_id() {
                self.cgroups.remove_if_empty(tid);
                self.cgroups.prune_fallback_groups(tid, &keep);
            }
            let who = self.harness_label(key, Some(&inst_id), pid);
            let _ = log.write(Event::Harness, &format!("stopped {who} {reason}"));
            stopped_instance = Some(inst_id);
        }
        self.cleanup_slot_ephemeral(key, stopped_instance.as_deref());
    }

    pub(super) fn kill_harness_slot(&mut self, key: &HarnessKey, why: &str, log: &mut Log) -> Effects {
        let keep = self.active_harness_pids(Some(key));
        let mut stopped_instance = None;
        if let Some(slot) = self.harnesses.remove(key) {
            let pid = slot.harness.pid();
            let inst_id = slot.instance_id;
            slot.harness.kill_tree(&keep);
            if let Some(tid) = key.thread_id() {
                self.cgroups.kill_thread_group(tid, &keep);
            }
            let who = self.harness_label(key, Some(&inst_id), pid);
            let _ = log.write(
                Event::Harness,
                &format!("stopped {who} and every process under it: {why}"),
            );
            stopped_instance = Some(inst_id);
        } else if let Some(tid) = key.thread_id() {
            self.cgroups.kill_thread_group(tid, &keep);
        }
        self.after_harness_gone_for(key, stopped_instance.as_deref(), "The harness was stopped.", log)
    }

    pub(super) fn end_thread_processes(&mut self, thread_id: &str, reason: &str, log: &mut Log) -> Effects {
        let key = HarnessKey::Thread(thread_id.to_string());
        let keep = self.active_harness_pids(Some(&key));
        let mut stopped_instance = None;
        let had_harness = self.harnesses.contains_key(&key);
        if let Some(slot) = self.harnesses.remove(&key) {
            let pid = slot.harness.pid();
            let inst_id = slot.instance_id;
            slot.harness.kill_tree(&keep);
            let who = self.harness_label(&key, Some(&inst_id), pid);
            let _ = log.write(Event::Harness, &format!("stopped {who} {reason}"));
            stopped_instance = Some(inst_id);
        }
        self.cgroups.kill_thread_group(thread_id, &keep);
        if had_harness {
            self.after_harness_gone_for(&key, stopped_instance.as_deref(), reason, log)
        } else {
            self.mcp.remove_harness(&key);
            Effects::default()
        }
    }

    pub(super) fn on_harness_exited_for(&mut self, key: &HarnessKey, log: &mut Log) -> Effects {
        let keep = self.active_harness_pids(Some(key));
        let mut stopped_instance = None;
        if let Some(slot) = self.harnesses.remove(key) {
            let pid = slot.harness.pid();
            let fault = slot.harness.fault();
            let inst_id = slot.instance_id;
            slot.harness.kill_tree(&keep);
            if let Some(tid) = key.thread_id() {
                self.cgroups.kill_thread_group(tid, &keep);
            }
            let who = self.harness_label(key, Some(&inst_id), pid);
            let what = match fault {
                Some(fault) => format!("{who} was stopped: it {fault}"),
                None => format!("{who} exited unexpectedly"),
            };
            let _ = log.write(Event::Harness, &what);
            stopped_instance = Some(inst_id);
        } else if let Some(tid) = key.thread_id() {
            self.cgroups.kill_thread_group(tid, &keep);
        }
        self.after_harness_gone_for(
            key,
            stopped_instance.as_deref(),
            "The harness exited unexpectedly.",
            log,
        )
    }

    fn cleanup_slot_ephemeral(&mut self, key: &HarnessKey, instance_id: Option<&str>) {
        self.mcp.remove_harness(key);
        self.lose_live_list_for(key);
        match key {
            HarnessKey::Thread(tid) => {
                self.turns.clear_thread_harness_ephemeral(tid);
                self.drop_thread_capture_sessions(tid);
                self.discovery.clear_history_load_for(tid);
            }
            HarnessKey::Probe(inst_id) => {
                if let Some(cat) = self.catalog.by_instance.get_mut(inst_id) {
                    cat.probe_wanted = false;
                    cat.models_refresh_pending = false;
                }
            }
            HarnessKey::Title(_) => {}
        }
        if let Some(inst_id) = instance_id
            && !self.harnesses.values().any(|s| s.instance_id == inst_id)
        {
            self.catalog.clear_on_all_harnesses_stopped_for(inst_id);
        }
        if self.harnesses.is_empty() {
            self.catalog.clear_thread_ephemeral_on_all_stopped();
        }
    }

    fn after_harness_gone_for(
        &mut self,
        key: &HarnessKey,
        instance_id: Option<&str>,
        why: &str,
        log: &mut Log,
    ) -> Effects {
        self.cleanup_slot_ephemeral(key, instance_id);

        let mut replies = self.fail_pending_peer_requests_for(key, why);
        let Some(tid) = key.thread_id() else {
            return Effects {
                broadcasts: Vec::new(),
                replies,
            };
        };

        self.catalog.modes_in_flight.retain(|(t, _)| t != tid);
        let mut broadcasts = self.withdraw_requests(|w| w.thread_id == tid, log);
        broadcasts.extend(self.withdraw_waiting_shares(|w| w.thread_id == tid, why));
        self.cancel_terminal_reads(|r| r.thread_id == tid, why, true);
        broadcasts.extend(self.cancel_waits(|t, _, _| t == tid, why, true));
        self.captures.cancel_for_thread(tid, why);
        replies.extend(self.drain_peer_replies());

        let mut remaining_steers = Vec::new();
        for pending in self.turns.take_pending_steers() {
            if pending.thread_id == tid {
                let effects = self.queue_untaken(pending, log);
                replies.extend(effects.replies);
                broadcasts.extend(effects.broadcasts);
            } else {
                remaining_steers.push(pending);
            }
        }
        self.turns.keep_pending_steers(remaining_steers);

        let now = unix_now();
        let sub_ids: Vec<String> = self
            .turns
            .working_subagents_by_id()
            .filter(|(_, s)| s.thread_id == tid)
            .map(|(id, _)| id.clone())
            .collect();
        let mut ended_subs: Vec<WorkingSubagent> = sub_ids
            .into_iter()
            .filter_map(|id| self.turns.take_working_subagent(&id))
            .collect();
        ended_subs.sort_by(|a, b| a.thread_id.cmp(&b.thread_id).then(a.subagent_id.cmp(&b.subagent_id)));
        for sub in ended_subs {
            let state = if sub.stop_asked.is_some() {
                SubagentState::Stopped
            } else {
                SubagentState::Interrupted
            };
            broadcasts.extend(self.record().subagent_ended(
                &sub.thread_id,
                sub.turn,
                &sub.subagent_id,
                state.clone(),
                None,
                log,
            ));
            let record = SubagentRecord {
                id: sub.subagent_id,
                title: sub.title,
                state,
                error: None,
                started: sub.started,
                ended: Some(now),
                messages: Vec::new(),
                acts: Vec::new(),
            };
            broadcasts.push(Broadcast {
                thread_id: sub.thread_id.clone(),
                message: subagent_event(&sub.thread_id, sub.turn, &record),
            });
        }

        if let Some(active) = self.turns.take_working_turn(tid) {
            let (state, end) = if active.stop_asked.is_some() {
                (TurnState::Stopped, TurnEnd::Stopped)
            } else {
                (TurnState::Interrupted, TurnEnd::Interrupted)
            };
            broadcasts.extend(self.end_turn(tid, active.turn, state, None, log));
            broadcasts.push(Broadcast {
                thread_id: tid.to_string(),
                message: turn_ended(end, tid, active.turn),
            });
        }

        Effects { broadcasts, replies }
    }

    pub(super) fn fail_pending_peer_requests_for(&mut self, key: &HarnessKey, message: &str) -> Vec<PeerReply> {
        let mut replies = Vec::new();
        self.turns.fail_pending_deletes_for(key, message, &mut replies);
        match key {
            HarnessKey::Thread(tid) => {
                self.catalog.fail_pending_for_thread(tid, message, &mut replies);
                self.discovery.fail_pending_for_thread(tid, message, &mut replies);
            }
            HarnessKey::Probe(inst_id) => {
                self.catalog.fail_pending_probe(inst_id, message, &mut replies);
            }
            HarnessKey::Title(_) => {}
        }
        replies
    }

    pub(super) fn refresh_idle_timers(&mut self) {
        let keys: Vec<HarnessKey> = self.harnesses.keys().cloned().collect();
        for key in keys {
            let active = self.slot_has_active_work(&key);
            if let Some(slot) = self.harnesses.get_mut(&key) {
                if !active {
                    if slot.idle_since.is_none() {
                        slot.idle_since = Some(Instant::now());
                    }
                } else {
                    slot.idle_since = None;
                }
            }
        }
    }
}
