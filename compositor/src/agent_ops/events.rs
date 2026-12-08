use fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_ops_v1;

use crate::{State, identity::Identity, json::quote, model::ids::ClientId};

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

    pub(crate) fn agent_ops_watcher_count(&self, client_id: ClientId) -> usize {
        self.agent_ops.ops_watchers_of(client_id)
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
