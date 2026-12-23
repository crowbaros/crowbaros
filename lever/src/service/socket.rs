//! The service's public edge. The socket loop is handed each reply and event
//! as the typed frame the service built, and a peer's connection makes it
//! JSON as it is sent.

use super::instances::sanitize_snapshot_for_surface;
use super::{HarnessKey, Service};
use crate::channel::{self, Channel, DispatchResult, EventFrame, PeerProcess, RequestDispatcher};
use crate::log::Log;
use crowbar_protocol::lever::{Event, InstancesSnapshot, Reply};
use serde_json::Value;

impl RequestDispatcher for Service {
    type Broadcast = channel::Broadcast;

    fn dispatch_request(
        &mut self,
        peer_id: u64,
        channel: Channel,
        peer: Option<PeerProcess>,
        request: &Value,
        log: &mut Log,
    ) -> DispatchResult<channel::Broadcast> {
        let outcome = self.answer_request_from(peer_id, channel.is_person, channel.is_tool, peer, request, log);
        DispatchResult {
            reply: outcome.reply,
            subscribe: outcome.subscribe,
            broadcasts: outcome.broadcasts,
        }
    }
}

/// What the socket loop calls. Each returns its frames as the wire
/// contract's types.
impl Service {
    /// The thread list, for the peers that watch it. A list watch is a
    /// metadata-only subscription; it never starts the harness.
    pub(crate) fn thread_list_snapshot(&self, finished: bool) -> Result<EventFrame, String> {
        Ok(Event::Threads {
            threads: self.thread_summaries(true, None)?,
            finished,
        }
        .into())
    }

    pub(crate) fn add_pending_requests(&self, threads: &mut [crowbar_protocol::lever::ThreadSummary]) {
        self.recorded().add_pending_requests(threads);
    }

    pub(crate) fn thread_list_changes(
        &mut self,
        changes: &[&channel::Broadcast],
        finished: bool,
        watching: bool,
    ) -> Result<Option<EventFrame>, String> {
        let names = self.take_renamed_instances();
        let mut ids = self.recorded().take_list_changes()?;
        if !watching {
            return Ok(None);
        }
        if !names.is_empty() {
            ids.extend(self.recorded().threads_for_instances(&names)?);
        }
        for change in changes {
            if super::names_a_thread(&change.thread_id) {
                ids.insert(change.thread_id.clone());
            }
            if let EventFrame::Event(event) = &change.message
                && let Event::Task { task, .. } = event.as_ref()
                && let Some(child) = &task.child
            {
                ids.insert(child.thread.clone());
            }
        }
        if ids.is_empty() {
            return Ok(None);
        }
        let threads = self.thread_summaries(true, Some(&ids))?;
        for thread in &threads {
            ids.remove(&thread.thread);
        }
        let mut removed: Vec<_> = ids.into_iter().collect();
        removed.sort();
        Ok(Some(
            Event::ThreadChanges {
                threads,
                removed,
                finished,
            }
            .into(),
        ))
    }

    /// Whether `reply` answers a `resume` that waited on its thread's
    /// history, and subscribes its peer to the thread.
    pub fn is_held_resume(reply: &channel::PeerReply) -> bool {
        reply.subscribe.is_some() && matches!(reply.message.as_reply(), Some(Reply::Resumed(_)))
    }

    /// The reply to a `resume` that waited on its thread's history, read
    /// again as the record stands now.
    pub fn resume_again(&self, reply: &channel::PeerReply) -> channel::PeerReply {
        let thread_id = reply.subscribe.as_deref().unwrap_or_default();
        let outcome = self.resume_from_store(thread_id);
        channel::PeerReply {
            peer_id: reply.peer_id,
            message: outcome.reply.unwrap_or_else(|| reply.message.clone()),
            subscribe: outcome.subscribe,
        }
    }

    /// An `instances` event as a peer on the surface socket is sent it:
    /// without what only the person may read.
    pub fn instances_event_for_surface(snapshot: &InstancesSnapshot) -> EventFrame {
        Event::Instances(sanitize_snapshot_for_surface(snapshot.clone())).into()
    }

    /// Drains any deferred peer replies queued by a request handler (such as
    /// `answer-share` or `stop` unblocking a paused MCP tool peer).
    pub fn take_reply_frames(&mut self) -> Vec<channel::PeerReply> {
        self.drain_peer_replies()
    }

    /// What Lever does each time it wakes: tears down any exited harness,
    /// saves what the database did not take before, carries out a Stop a
    /// harness did not, and stops harnesses that have been idle for their
    /// timeout.
    pub fn frames_on_wake(&mut self, log: &mut Log) -> channel::Effects {
        self.wake(log)
    }

    /// Rechecks saved matches for peers ready to receive a page after
    /// ordinary replies and events have gone out.
    pub fn search_replies(&mut self, peers: &mut [channel::Peer], log: &mut Log) -> Vec<channel::PeerReply> {
        self.collect_searches(log, |id| {
            peers
                .iter_mut()
                .find(|p| p.id() == id)
                .is_some_and(channel::Peer::ready_for_search)
        })
    }

    /// Detects any harness process that exited on its own and runs its exit
    /// teardown right away.
    pub fn reap_exited_harnesses(&mut self, log: &mut Log) -> channel::Effects {
        self.reap_harnesses(log)
    }

    /// Reads pending events from the harness in the slot `key`.
    pub fn frames_on_harness_readable_for(&mut self, key: &HarnessKey, log: &mut Log) -> channel::Effects {
        self.harness_readable_for(key, log)
    }

    /// Writes what waits for the harness in the slot `key`.
    pub fn frames_on_harness_writable_for(&mut self, key: &HarnessKey, log: &mut Log) -> channel::Effects {
        self.harness_writable_for(key, log)
    }

    /// Drains queued events on Lever's persistent Fulcrum Wayland connection
    /// and resolves any in-turn waits woken by desktop window events.
    pub fn frames_on_fulcrum_wayland_readable(&mut self) -> channel::Effects {
        self.cancel_expired_desktop_work();
        self.fulcrum_wayland_readable()
    }

    /// Collects completed background discovery for `instance_id`.
    pub fn frames_on_discovery_ready_for(&mut self, instance_id: &str, log: &mut Log) -> channel::Effects {
        self.discovery_ready_for(instance_id, log)
    }

    /// Handles a wake from the keyring watcher: re-probes any instance that
    /// declares `sensitive_env` so locked instances recover at unlock.
    pub fn frames_on_keyring_changed(&mut self, log: &mut Log) -> channel::Effects {
        self.keyring_changed(log)
    }

    /// Re-reads Lever's settings file when `inotify` reports a change and
    /// applies any changes without stopping active turns.
    pub fn frames_on_settings_changed(&mut self, log: &mut Log) -> channel::Effects {
        let effects = self.settings_changed(log);
        self.cancel_expired_desktop_work();
        effects
    }

    /// Collects completed background probe results and broadcasts the
    /// updated instance snapshot.
    pub fn frames_on_probe_ready(&mut self, log: &mut Log) -> channel::Effects {
        self.probe_ready(log)
    }

    /// Drains completed off-loop captures and finishes what waited on them.
    pub fn frames_on_capture_ready(&mut self, log: &mut Log) -> channel::Effects {
        self.cancel_expired_desktop_work();
        self.capture_ready(log)
    }

    /// Called by Lever's main poll loop whenever any wait descriptor becomes
    /// readable.
    pub fn frames_on_wait_fds_ready(&mut self) -> channel::Effects {
        self.cancel_expired_desktop_work();
        self.wait_fds_ready()
    }
}
