//! Harness slot management, spawn/fallback, idle timeout calculation, and exit cleanup.

use super::wire::PeerReply;
use super::{HarnessKey, ManagedHarness, Service, session_owned_by_other_in};
use crate::harness::{Harness, HarnessConfig, HarnessLaunchOptions, HarnessSpawnError};
use crate::log::{Event, Log};
use std::time::Duration;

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

    /// Whether any harness runs.
    pub(super) fn any_harness_runs(&self) -> bool {
        !self.harnesses.is_empty()
    }

    /// Whether [`Self::ensure_harness`] would start a harness in the slot
    /// `key`: it holds none, or one that is stale and that nothing needs.
    pub(super) fn harness_would_start(&self, key: &HarnessKey) -> bool {
        !self.harnesses.contains_key(key)
            || (self.harnesses.get(key).is_some_and(|s| s.env_stale) && !self.slot_has_active_work(key))
    }

    pub(super) fn any_free_models_stale_for(&self, instance_id: &str) -> bool {
        self.harnesses
            .values()
            .any(|s| s.instance_id == instance_id && s.free_models_stale)
    }

    /// Whether a running harness of the instance offers modes.
    pub(super) fn any_harness_supports_modes_for(&self, instance_id: &str) -> bool {
        self.harnesses
            .values()
            .any(|s| s.instance_id == instance_id && s.harness.capabilities().supports_modes)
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
        self.recorded()
            .subagent_sessions_of(|tid| self.live_thread_instance(tid).as_deref() == Some(instance_id))
    }

    /// Whether `child_sid` is a live child/subagent session on `instance_id`.
    pub(super) fn instance_has_harness_child(&self, instance_id: &str, child_sid: &str) -> bool {
        self.recorded().is_subagent_session_of(child_sid, |tid| {
            self.live_thread_instance(tid).as_deref() == Some(instance_id)
        })
    }

    /// Whether `child_sid` is currently owned by another thread on the same
    /// harness instance as `thread_id`.
    pub(super) fn subagent_owned_by_other_in_instance(&self, thread_id: &str, child_sid: &str) -> bool {
        let Some(instance_id) = self.live_thread_instance(thread_id) else {
            return false;
        };
        self.recorded()
            .subagent_session_is_anothers(thread_id, child_sid, |tid| {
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
        self.holds_prompt_during_subagent_request(thread_id) && self.recorded().subagent_request_waits(thread_id)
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

    /// How long until the first idle harness has sat idle for its timeout.
    pub(super) fn next_idle_wait(&self) -> Option<Duration> {
        self.harnesses
            .keys()
            .filter_map(|key| self.slot_idle_remaining(key))
            .min()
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
            self.record().harness_started(tid);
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

    /// Stops every harness.
    pub(super) fn stop_harness_slots(&mut self, reason: &str, log: &mut Log) {
        let keys: Vec<HarnessKey> = self.harnesses.keys().cloned().collect();
        for key in keys {
            self.stop_harness_slot(&key, reason, log);
        }
    }

    /// Stops any idle harness slots for `instance_id` and marks active ones
    /// `env_stale` so the next harness process reads updated settings/secrets
    /// without interrupting an active turn.
    pub(super) fn mark_instance_slots_stale(&mut self, instance_id: &str, log: &mut Log) {
        let keys: Vec<HarnessKey> = self.harnesses.keys().cloned().collect();
        for key in keys {
            let affects = self
                .harnesses
                .get(&key)
                .is_some_and(|slot| slot.instance_id == instance_id);
            if !affects {
                continue;
            }
            if !self.slot_has_active_work(&key) {
                self.stop_harness_slot(&key, "after harness settings changed", log);
            } else if let Some(slot) = self.harnesses.get_mut(&key) {
                slot.env_stale = true;
            }
        }
    }

    /// Stops any idle harness slots for `instance_id` and marks active ones
    /// stale, and their free hosted Models with them, after that setting
    /// changed.
    pub(super) fn mark_instance_slots_free_models_stale(&mut self, instance_id: &str, log: &mut Log) {
        let keys: Vec<HarnessKey> = self.harnesses.keys().cloned().collect();
        for key in keys {
            let matches_inst = self
                .harnesses
                .get(&key)
                .is_some_and(|slot| slot.instance_id == instance_id);
            if !matches_inst {
                continue;
            }
            if !self.slot_has_active_work(&key) {
                self.stop_harness_slot(&key, "after free hosted Models setting changed", log);
            } else if let Some(slot) = self.harnesses.get_mut(&key) {
                slot.env_stale = true;
                slot.free_models_stale = true;
            }
        }
    }

    /// Takes a harness out of its slot and ends every process under it. The
    /// harness instance it ran is returned, when the slot held one.
    pub(super) fn kill_slot(&mut self, key: &HarnessKey, why: &str, log: &mut Log) -> Option<String> {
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
        stopped_instance
    }

    /// Ends a thread's harness, when it has one, and every process in the
    /// thread's group. The harness instance it ran is returned, when it had
    /// one.
    pub(super) fn end_thread_slot(&mut self, thread_id: &str, reason: &str, log: &mut Log) -> Option<String> {
        let key = HarnessKey::Thread(thread_id.to_string());
        let keep = self.active_harness_pids(Some(&key));
        let mut stopped_instance = None;
        if let Some(slot) = self.harnesses.remove(&key) {
            let pid = slot.harness.pid();
            let inst_id = slot.instance_id;
            slot.harness.kill_tree(&keep);
            let who = self.harness_label(&key, Some(&inst_id), pid);
            let _ = log.write(Event::Harness, &format!("stopped {who} {reason}"));
            stopped_instance = Some(inst_id);
        }
        self.cgroups.kill_thread_group(thread_id, &keep);
        if stopped_instance.is_none() {
            self.mcp.remove_harness(&key);
        }
        stopped_instance
    }

    /// Takes a harness that exited out of its slot and ends what is left
    /// under it. The harness instance it ran is returned, when the slot held
    /// one.
    pub(super) fn reap_exited_slot(&mut self, key: &HarnessKey, log: &mut Log) -> Option<String> {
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
        stopped_instance
    }

    fn cleanup_slot_ephemeral(&mut self, key: &HarnessKey, instance_id: Option<&str>) {
        self.mcp.remove_harness(key);
        self.discovery.lose_live_list_for(key);
        match key {
            HarnessKey::Thread(tid) => {
                self.record().harness_stopped(tid);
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

    /// Forgets what Lever kept of a harness that is gone, and fails each
    /// request that waited on its answer.
    pub(super) fn forget_gone_slot(
        &mut self,
        key: &HarnessKey,
        instance_id: Option<&str>,
        why: &str,
    ) -> Vec<PeerReply> {
        self.cleanup_slot_ephemeral(key, instance_id);
        let replies = self.fail_pending_peer_requests_for(key, why);
        if let Some(tid) = key.thread_id() {
            self.catalog.modes_in_flight.retain(|(t, _)| t != tid);
        }
        replies
    }

    pub(super) fn fail_pending_peer_requests_for(&mut self, key: &HarnessKey, message: &str) -> Vec<PeerReply> {
        let mut replies = Vec::new();
        self.record().deletes_failed(key, message, &mut replies);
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
}
