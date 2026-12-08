//! What the service hands the socket loop: each reply and event as the JSON
//! that goes on the wire, made once here from the typed frame the service
//! built.

use super::{HarnessKey, Service, wire};
use crate::channel::{Channel, DispatchResult, PeerProcess, RequestDispatcher};
use crate::log::Log;
use serde_json::Value;

/// One broadcast event targeted at peers subscribed to `thread_id`.
pub struct Broadcast {
    pub thread_id: String,
    pub message: Value,
}

/// One deferred reply targeted at a specific peer connection.
pub struct PeerReply {
    pub peer_id: u64,
    pub message: Value,
    pub subscribe: Option<String>,
}

/// Outbound messages produced by harness activity or timers.
#[derive(Default)]
pub struct Effects {
    pub broadcasts: Vec<Broadcast>,
    pub replies: Vec<PeerReply>,
}

/// Result of handling one request from a peer.
pub struct RequestOutcome {
    /// Immediate reply, or `None` when the reply waits on the harness.
    pub reply: Option<Value>,
    /// Thread ID to subscribe the requesting peer to, if any.
    pub subscribe: Option<String>,
    /// Broadcasts to emit to subscribed peers after the reply is queued.
    pub broadcasts: Vec<Broadcast>,
}

impl From<wire::Broadcast> for Broadcast {
    fn from(broadcast: wire::Broadcast) -> Self {
        Self {
            thread_id: broadcast.thread_id,
            message: wire::to_wire(&broadcast.message),
        }
    }
}

impl From<wire::PeerReply> for PeerReply {
    fn from(reply: wire::PeerReply) -> Self {
        Self {
            peer_id: reply.peer_id,
            message: wire::to_wire(&reply.message),
            subscribe: reply.subscribe,
        }
    }
}

impl From<wire::Effects> for Effects {
    fn from(effects: wire::Effects) -> Self {
        Self {
            broadcasts: broadcasts(effects.broadcasts),
            replies: replies(effects.replies),
        }
    }
}

impl From<wire::RequestOutcome> for RequestOutcome {
    fn from(outcome: wire::RequestOutcome) -> Self {
        Self {
            reply: outcome.reply.as_ref().map(wire::to_wire),
            subscribe: outcome.subscribe,
            broadcasts: broadcasts(outcome.broadcasts),
        }
    }
}

fn broadcasts(typed: Vec<wire::Broadcast>) -> Vec<Broadcast> {
    typed.into_iter().map(Broadcast::from).collect()
}

fn replies(typed: Vec<wire::PeerReply>) -> Vec<PeerReply> {
    typed.into_iter().map(PeerReply::from).collect()
}

impl RequestDispatcher for Service {
    type Broadcast = Broadcast;

    fn dispatch_request(
        &mut self,
        peer_id: u64,
        channel: Channel,
        peer: Option<PeerProcess>,
        request: &Value,
        log: &mut Log,
    ) -> DispatchResult<Broadcast> {
        let outcome = self.handle_request_from(peer_id, channel.is_person, channel.is_tool, peer, request, log);
        DispatchResult {
            reply: outcome.reply,
            subscribe: outcome.subscribe,
            broadcasts: outcome.broadcasts,
        }
    }
}

impl Service {
    /// Handles one request from a peer.
    pub fn handle_request(
        &mut self,
        peer_id: u64,
        is_person: bool,
        is_tool: bool,
        value: &Value,
        log: &mut Log,
    ) -> RequestOutcome {
        self.answer_request(peer_id, is_person, is_tool, value, log).into()
    }

    /// Handles a request from the process `peer`, when Lever knows which
    /// process sent it (`SO_PEERCRED`).
    pub fn handle_request_from(
        &mut self,
        peer_id: u64,
        is_person: bool,
        is_tool: bool,
        peer: Option<PeerProcess>,
        value: &Value,
        log: &mut Log,
    ) -> RequestOutcome {
        self.answer_request_from(peer_id, is_person, is_tool, peer, value, log)
            .into()
    }

    /// The thread list, for the peers that watch it. A list watch is a
    /// metadata-only subscription; it never starts the harness.
    pub fn thread_list_event(&self) -> Option<Value> {
        self.thread_list_frame().as_ref().map(wire::to_wire)
    }

    /// Drains any deferred peer replies queued by a request handler (such as
    /// `answer-share` or `stop` unblocking a paused MCP tool peer).
    pub fn take_peer_replies(&mut self) -> Vec<PeerReply> {
        replies(self.drain_peer_replies())
    }

    /// What Lever does each time it wakes: tears down any exited harness,
    /// saves what the database did not take before, carries out a Stop a
    /// harness did not, and stops harnesses that have been idle for their
    /// timeout.
    pub fn on_wake(&mut self, log: &mut Log) -> Effects {
        self.wake(log).into()
    }

    /// Detects any harness process that exited on its own and runs its exit
    /// teardown right away.
    pub fn reap_exited_harnesses(&mut self, log: &mut Log) -> Effects {
        self.reap_harnesses(log).into()
    }

    /// Reads pending events from the harness in the slot `key`.
    pub fn on_harness_readable_for(&mut self, key: &HarnessKey, log: &mut Log) -> Effects {
        self.harness_readable_for(key, log).into()
    }

    /// Reads pending events from all running harnesses (convenience for
    /// in-process tests).
    pub fn on_harness_readable(&mut self, log: &mut Log) -> Effects {
        self.harness_readable(log).into()
    }

    /// Writes what waits for the harness in the slot `key`.
    pub fn on_harness_writable_for(&mut self, key: &HarnessKey, log: &mut Log) -> Effects {
        self.harness_writable_for(key, log).into()
    }

    /// Drains queued events on Lever's persistent Fulcrum Wayland connection
    /// and resolves any in-turn waits woken by desktop window events.
    pub fn on_fulcrum_wayland_readable(&mut self) -> Effects {
        self.fulcrum_wayland_readable().into()
    }

    /// Collects completed background discovery for `instance_id`.
    pub fn on_discovery_ready_for(&mut self, instance_id: &str, log: &mut Log) -> Effects {
        self.discovery_ready_for(instance_id, log).into()
    }

    /// Collects completed background discovery across all instances
    /// (convenience for tests).
    pub fn on_discovery_ready(&mut self, log: &mut Log) -> Effects {
        self.discovery_ready(log).into()
    }

    /// Handles a wake from the keyring watcher: re-probes any instance that
    /// declares `sensitive_env` so locked instances recover at unlock.
    pub fn on_keyring_changed(&mut self, log: &mut Log) -> Effects {
        self.keyring_changed(log).into()
    }

    /// Re-reads Lever's settings file when `inotify` reports a change and
    /// applies any changes without stopping active turns.
    pub fn on_settings_changed(&mut self, log: &mut Log) -> Effects {
        self.settings_changed(log).into()
    }

    /// Collects completed background probe results and broadcasts the
    /// updated instance snapshot.
    pub fn on_probe_ready(&mut self, log: &mut Log) -> Effects {
        self.probe_ready(log).into()
    }

    /// Drains completed off-loop captures and finishes what waited on them.
    pub fn on_capture_ready(&mut self, log: &mut Log) -> Effects {
        self.capture_ready(log).into()
    }

    /// Called by Lever's main poll loop whenever any wait descriptor becomes
    /// readable.
    pub fn on_wait_fds_ready(&mut self) -> Effects {
        self.wait_fds_ready().into()
    }
}
