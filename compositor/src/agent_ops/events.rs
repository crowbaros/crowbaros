use std::{collections::HashSet, time::Instant};

use fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_ops_v1;

use crate::{
    State,
    event_loop::TimerKey,
    identity::Identity,
    json::quote,
    model::{
        ids::{ClientId, SurfaceId, window_id},
        shares::UseAuthorization,
    },
};

impl State {
    /// Resolves the thread ID for a client connected on a thread's Wayland socket.
    pub(crate) fn thread_id_for_client(&self, client_id: ClientId) -> Option<String> {
        let client = self.client(client_id)?;
        let Identity::Thread(sock_id) = client.identity else {
            return None;
        };
        self.thread_id_for_socket(sock_id).map(str::to_string)
    }

    /// Called when a client binds `crowbar_agent_ops_v1`.
    pub(crate) fn agent_ops_bound(&mut self, client_id: ClientId, object_id: u32) {
        let Some(thread) = self.thread_id_for_client(client_id) else {
            return;
        };
        self.agent_ops.watch_ops((client_id, object_id), thread.clone());
        if self.agent_input.global_stop
            && let Some(client) = self.client_mut(client_id)
        {
            client.send(object_id, crowbar_agent_ops_v1::Event::Stop { active: 1 });
        }
        self.reconcile_agent_hold_events();
        self.schedule_human_hold_timer();
    }

    /// Emits `crowbar_agent_ops_v1.share_take` to every bound ops object on
    /// `thread`'s socket.
    pub(crate) fn notify_thread_share_take(&mut self, thread: &str, kind: &str, target: Option<&str>) {
        let targets = self.agent_ops.ops_watchers_for(thread);
        for (client_id, object_id) in targets {
            if let Some(client) = self.client_mut(client_id) {
                client.send(
                    object_id,
                    crowbar_agent_ops_v1::Event::ShareTake {
                        kind: kind.to_string(),
                        target: target.map(str::to_string),
                    },
                );
            }
        }
    }

    /// Emits `crowbar_agent_ops_v1.stop(active)` to every bound ops object.
    pub(crate) fn notify_agent_stop(&mut self, active: bool) {
        let targets = self.agent_ops.ops_watchers();
        let active = u32::from(active);
        for (client_id, object_id) in targets {
            if let Some(client) = self.client_mut(client_id) {
                client.send(object_id, crowbar_agent_ops_v1::Event::Stop { active });
            }
        }
    }

    /// Whether the single human-hold expiration timer is currently armed.
    pub fn has_human_hold_timer(&self) -> bool {
        self.agent_ops.has_hold_timer()
    }

    pub(crate) fn agent_ops_watcher_count(&self, client_id: ClientId) -> usize {
        self.agent_ops.ops_watchers_of(client_id)
    }

    /// Schedules the single earliest human-hold expiration timer so bound
    /// clients receive `hold(window_id, 0)` promptly even on an idle desktop.
    pub(crate) fn schedule_human_hold_timer(&mut self) {
        if let Some(timer) = self.agent_ops.take_hold_timer() {
            self.cancel_timer(timer);
        }
        if self.agent_ops.nobody_hears_holds() {
            return;
        }
        if let Some(earliest) = self.agent_input.next_human_hold_expiry() {
            let timer = self.set_timer(earliest, TimerKey::HumanHoldCheck);
            self.agent_ops.set_hold_timer(timer);
        }
    }

    /// Event-loop timer callback when the earliest human hold deadline arrives.
    pub(crate) fn human_hold_timer_expired(&mut self) {
        self.agent_ops.take_hold_timer();
        self.reconcile_agent_hold_events();
        self.schedule_human_hold_timer();
    }

    /// Synchronizes `crowbar_agent_ops_v1.hold(window_id, 1|0)` with currently
    /// active human step-in holds on windows concerning each bound thread.
    pub(crate) fn reconcile_agent_hold_events(&mut self) {
        if self.agent_ops.nobody_hears_holds() {
            return;
        }
        let now = Instant::now();
        let held_pkeys: HashSet<crate::model::agent_input::ProcessKey> = self.agent_input.active_human_hold_keys(now);

        let mut desired: HashSet<(ClientId, u32, SurfaceId)> = HashSet::new();
        if !held_pkeys.is_empty() && self.agent_ops.has_ops_watchers() {
            let held_windows: Vec<SurfaceId> = self
                .window_stack()
                .iter()
                .filter(|w| {
                    !self.is_agent_window(w.surface)
                        && self
                            .app_surface_process_key(w.surface)
                            .is_some_and(|pk| held_pkeys.contains(&pk))
                })
                .map(|w| w.surface)
                .collect();
            let watchers = self.agent_ops.ops_watchers_with_threads();
            for (client_id, object_id, thread) in watchers {
                for &surface in &held_windows {
                    let owned =
                        self.agent_input.window_owner.get(&surface).map(String::as_str) == Some(thread.as_str());
                    let authorized = !matches!(self.authorize_window_use(&thread, surface), UseAuthorization::Denied);
                    if owned || authorized {
                        desired.insert((client_id, object_id, surface));
                    }
                }
            }
        }

        let ended = self.agent_ops.holds_ended(&desired);
        for key @ (client_id, object_id, surface) in ended {
            self.agent_ops.hold_over(key);
            if self.agent_ops.watches_ops((client_id, object_id))
                && let Some(client) = self.client_mut(client_id)
            {
                client.send(
                    object_id,
                    crowbar_agent_ops_v1::Event::Hold {
                        window_id: window_id(surface),
                        active: 0,
                    },
                );
            }
        }

        let started = self.agent_ops.holds_started(&desired);
        let any_started = !started.is_empty();
        for key @ (client_id, object_id, surface) in started {
            self.agent_ops.hold_reported(key);
            if let Some(client) = self.client_mut(client_id) {
                client.send(
                    object_id,
                    crowbar_agent_ops_v1::Event::Hold {
                        window_id: window_id(surface),
                        active: 1,
                    },
                );
            }
        }
        if any_started && !self.agent_ops.has_hold_timer() {
            self.schedule_human_hold_timer();
        }
    }

    pub(crate) fn emit_share_take(&mut self, thread: &str, kind: &str, target: Option<&str>) {
        let target_json = target.map_or_else(|| "null".to_string(), quote);
        let fields = format!(
            r#""thread":{},"kind":{},"target":{target_json}"#,
            quote(thread),
            quote(kind)
        );
        self.control_event_with("share_take", &fields);
        self.notify_thread_share_take(thread, kind, target);
    }
}
