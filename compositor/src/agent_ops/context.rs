use std::{
    collections::{BTreeMap, HashSet},
    time::Instant,
};

use fulcrum_wire::protocol::crowbar_agent_v1::{crowbar_agent_context_v1, crowbar_agent_ops_v1};

use super::{CONTEXT_BACKPRESSURE_BYTES, MAX_CONTEXT_LABEL_BYTES, cap_utf8};
use crate::{
    State,
    event_loop::TimerKey,
    identity::Identity,
    model::{
        agent_ops::{ContextDisplaySnapshot, ContextSnapshot, ContextStateSnapshot, ContextWindowSnapshot},
        ids::{ClientId, SurfaceId, window_id},
        modes::Mode,
        shares::UseAuthorization,
    },
};

impl State {
    fn current_context_snapshot(&self) -> ContextSnapshot {
        let active_window = self.window_for_desktop_context().map(window_id);
        let (px, py) = (self.pointer.0.floor() as i32, self.pointer.1.floor() as i32);
        let pointer_display = self
            .outputs
            .iter()
            .find(|output| output.rect().contains(px, py))
            .map(|output| cap_utf8(&output.name, MAX_CONTEXT_LABEL_BYTES));

        let mut displays = BTreeMap::new();
        for output in &self.outputs {
            displays.insert(
                cap_utf8(&output.name, MAX_CONTEXT_LABEL_BYTES),
                ContextDisplaySnapshot {
                    width: output.size.0,
                    height: output.size.1,
                    x: output.position.0,
                    y: output.position.1,
                    scale: output.scale_120,
                },
            );
        }

        let mut windows = BTreeMap::new();
        for window in &self.windows {
            if self.is_agent_window(window.surface) {
                continue;
            }
            let requests = self.xdg.get(&window.surface).map(|xdg| &xdg.toplevel);
            let display = self
                .display_of_window(window.surface)
                .and_then(|number| self.outputs.iter().find(|output| output.number == number))
                .map(|output| cap_utf8(&output.name, MAX_CONTEXT_LABEL_BYTES));
            let mode = match window.mode {
                Mode::Floating => crowbar_agent_context_v1::window_mode::FLOATING,
                Mode::Maximized => crowbar_agent_context_v1::window_mode::MAXIMIZED,
                Mode::Fullscreen => crowbar_agent_context_v1::window_mode::FULLSCREEN,
                Mode::Left | Mode::Right => crowbar_agent_context_v1::window_mode::TILED,
            };
            let rect = self.window_rect(window);
            windows.insert(
                window_id(window.surface),
                ContextWindowSnapshot {
                    app_id: cap_utf8(requests.map_or("", |r| r.app_id.as_str()), MAX_CONTEXT_LABEL_BYTES),
                    title: cap_utf8(requests.map_or("", |r| r.title.as_str()), MAX_CONTEXT_LABEL_BYTES),
                    workspace: crate::agent_workspaces::wire_workspace(window.workspace),
                    display,
                    mode,
                    x: rect.x,
                    y: rect.y,
                    width: rect.width,
                    height: rect.height,
                    attention: window.attention,
                    thread: window
                        .thread
                        .as_deref()
                        .map(|thread| cap_utf8(thread, MAX_CONTEXT_LABEL_BYTES)),
                },
            );
        }

        ContextSnapshot {
            state: ContextStateSnapshot {
                workspace: self.workspace,
                active_window,
                locked: self.locked(),
                pointer_display,
            },
            displays,
            windows,
        }
    }

    fn emit_full_context(&mut self, client_id: ClientId, object_id: u32, snap: &ContextSnapshot) {
        let Some(client) = self.clients.get_mut(&client_id) else {
            return;
        };
        client.send(
            object_id,
            crowbar_agent_context_v1::Event::State {
                workspace: snap.state.workspace,
                active_window: snap.state.active_window.clone(),
                locked: u32::from(snap.state.locked),
                pointer_display: snap.state.pointer_display.clone(),
            },
        );
        for (name, d) in &snap.displays {
            client.send(
                object_id,
                crowbar_agent_context_v1::Event::Display {
                    name: name.clone(),
                    width: d.width,
                    height: d.height,
                    x: d.x,
                    y: d.y,
                    scale: d.scale,
                },
            );
        }
        for (id, w) in &snap.windows {
            client.send(
                object_id,
                crowbar_agent_context_v1::Event::Window {
                    id: id.clone(),
                    app_id: w.app_id.clone(),
                    title: w.title.clone(),
                    workspace: w.workspace,
                    display: w.display.clone(),
                    mode: w.mode,
                    x: w.x,
                    y: w.y,
                    width: w.width,
                    height: w.height,
                    attention: u32::from(w.attention),
                    thread: w.thread.clone(),
                },
            );
        }
        client.send(object_id, crowbar_agent_context_v1::Event::Done);
    }

    fn emit_context_diff(
        &mut self,
        client_id: ClientId,
        object_id: u32,
        prev: &ContextSnapshot,
        curr: &ContextSnapshot,
        force_done: bool,
    ) -> bool {
        let state_changed = prev.state != curr.state;
        let removed_displays: Vec<&String> = prev
            .displays
            .keys()
            .filter(|name| !curr.displays.contains_key(*name))
            .collect();
        let changed_displays: Vec<(&String, &ContextDisplaySnapshot)> = curr
            .displays
            .iter()
            .filter(|(name, d)| prev.displays.get(*name) != Some(*d))
            .collect();
        let removed_windows: Vec<&String> = prev
            .windows
            .keys()
            .filter(|id| !curr.windows.contains_key(*id))
            .collect();
        let changed_windows: Vec<(&String, &ContextWindowSnapshot)> = curr
            .windows
            .iter()
            .filter(|(id, w)| prev.windows.get(*id) != Some(*w))
            .collect();

        let any_change = state_changed
            || !removed_displays.is_empty()
            || !changed_displays.is_empty()
            || !removed_windows.is_empty()
            || !changed_windows.is_empty();

        if !any_change && !force_done {
            return false;
        }
        let Some(client) = self.clients.get_mut(&client_id) else {
            return false;
        };
        if state_changed {
            client.send(
                object_id,
                crowbar_agent_context_v1::Event::State {
                    workspace: curr.state.workspace,
                    active_window: curr.state.active_window.clone(),
                    locked: u32::from(curr.state.locked),
                    pointer_display: curr.state.pointer_display.clone(),
                },
            );
        }
        for name in removed_displays {
            client.send(
                object_id,
                crowbar_agent_context_v1::Event::DisplayRemoved { name: name.clone() },
            );
        }
        for (name, d) in changed_displays {
            client.send(
                object_id,
                crowbar_agent_context_v1::Event::Display {
                    name: name.clone(),
                    width: d.width,
                    height: d.height,
                    x: d.x,
                    y: d.y,
                    scale: d.scale,
                },
            );
        }
        for id in removed_windows {
            client.send(
                object_id,
                crowbar_agent_context_v1::Event::WindowClosed { id: id.clone() },
            );
        }
        for (id, w) in changed_windows {
            client.send(
                object_id,
                crowbar_agent_context_v1::Event::Window {
                    id: id.clone(),
                    app_id: w.app_id.clone(),
                    title: w.title.clone(),
                    workspace: w.workspace,
                    display: w.display.clone(),
                    mode: w.mode,
                    x: w.x,
                    y: w.y,
                    width: w.width,
                    height: w.height,
                    attention: u32::from(w.attention),
                    thread: w.thread.clone(),
                },
            );
        }
        client.send(object_id, crowbar_agent_context_v1::Event::Done);
        any_change
    }

    /// Called when a client binds `crowbar_agent_context_v1`.
    pub(crate) fn agent_context_bound(&mut self, client_id: ClientId, object_id: u32) {
        let snap = self.current_context_snapshot();
        self.emit_full_context(client_id, object_id, &snap);
        self.agent_ops.context_watchers.insert((client_id, object_id), snap);
    }

    /// Handles requests on `crowbar_agent_context_v1`.
    pub(crate) fn agent_context_request(
        &mut self,
        client_id: ClientId,
        object_id: u32,
        request: crowbar_agent_context_v1::Request,
    ) {
        match request {
            crowbar_agent_context_v1::Request::Refresh => {
                let curr = self.current_context_snapshot();
                if let Some(prev) = self.agent_ops.context_watchers.get(&(client_id, object_id)).cloned() {
                    self.emit_context_diff(client_id, object_id, &prev, &curr, true);
                } else {
                    self.emit_full_context(client_id, object_id, &curr);
                }
                self.agent_ops.context_watchers.insert((client_id, object_id), curr);
            }
            crowbar_agent_context_v1::Request::Destroy => {
                self.agent_ops.context_watchers.remove(&(client_id, object_id));
            }
        }
    }

    /// Called once per event-loop turn to push incremental desktop context
    /// updates and reconcile human-hold expiration events for bound Agent
    /// watchers.
    pub(crate) fn tell_agent_of_changes(&mut self) {
        self.reconcile_agent_hold_events();
        if self.agent_ops.context_watchers.is_empty() {
            return;
        }
        let curr = self.current_context_snapshot();
        let watchers: Vec<(ClientId, u32)> = self.agent_ops.context_watchers.keys().copied().collect();
        for key @ (client_id, object_id) in watchers {
            let Some(client) = self.clients.get(&client_id) else {
                continue;
            };
            if client.doomed || client.conn.waiting() >= CONTEXT_BACKPRESSURE_BYTES {
                // Keep previous snapshot so the next diff or refresh catches up after backpressure clears.
                continue;
            }
            if self.agent_ops.context_watchers.get(&key) == Some(&curr) {
                continue;
            }
            let Some(prev) = self.agent_ops.context_watchers.remove(&key) else {
                continue;
            };
            self.emit_context_diff(client_id, object_id, &prev, &curr, false);
            self.agent_ops.context_watchers.insert(key, curr.clone());
        }
    }

    /// Resolves the thread ID for a client connected on a thread's Wayland socket.
    pub(crate) fn thread_id_for_client(&self, client_id: ClientId) -> Option<String> {
        let client = self.clients.get(&client_id)?;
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
        self.agent_ops
            .ops_watchers
            .insert((client_id, object_id), thread.clone());
        if self.agent_input.global_stop
            && let Some(client) = self.clients.get_mut(&client_id)
        {
            client.send(object_id, crowbar_agent_ops_v1::Event::Stop { active: 1 });
        }
        self.reconcile_agent_hold_events();
        self.schedule_human_hold_timer();
    }

    /// Emits `crowbar_agent_ops_v1.share_take` to every bound ops object on
    /// `thread`'s socket.
    pub(crate) fn notify_thread_share_take(&mut self, thread: &str, kind: &str, target: Option<&str>) {
        let targets: Vec<(ClientId, u32)> = self
            .agent_ops
            .ops_watchers
            .iter()
            .filter(|(_, t)| t.as_str() == thread)
            .map(|(&key, _)| key)
            .collect();
        for (client_id, object_id) in targets {
            if let Some(client) = self.clients.get_mut(&client_id) {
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
        let targets: Vec<(ClientId, u32)> = self.agent_ops.ops_watchers.keys().copied().collect();
        let active = u32::from(active);
        for (client_id, object_id) in targets {
            if let Some(client) = self.clients.get_mut(&client_id) {
                client.send(object_id, crowbar_agent_ops_v1::Event::Stop { active });
            }
        }
    }

    /// Whether the single human-hold expiration timer is currently armed.
    pub fn has_human_hold_timer(&self) -> bool {
        self.agent_ops.hold_timer.is_some()
    }

    pub(crate) fn agent_context_watcher_count(&self, client_id: ClientId) -> usize {
        self.agent_ops
            .context_watchers
            .keys()
            .filter(|(cid, _)| *cid == client_id)
            .count()
    }

    pub(crate) fn agent_ops_watcher_count(&self, client_id: ClientId) -> usize {
        self.agent_ops
            .ops_watchers
            .keys()
            .filter(|(cid, _)| *cid == client_id)
            .count()
    }

    /// Schedules the single earliest human-hold expiration timer so bound
    /// clients receive `hold(window_id, 0)` promptly even on an idle desktop.
    pub(crate) fn schedule_human_hold_timer(&mut self) {
        if let Some(timer) = self.agent_ops.hold_timer.take() {
            self.event_loop.cancel_timer(timer);
        }
        if self.agent_ops.ops_watchers.is_empty() && self.agent_ops.reported_holds.is_empty() {
            return;
        }
        if let Some(earliest) = self.agent_input.next_human_hold_expiry() {
            let timer = self.event_loop.set_timer(earliest, TimerKey::HumanHoldCheck);
            self.agent_ops.hold_timer = Some(timer);
        }
    }

    /// Event-loop timer callback when the earliest human hold deadline arrives.
    pub(crate) fn human_hold_timer_expired(&mut self) {
        self.agent_ops.hold_timer = None;
        self.reconcile_agent_hold_events();
        self.schedule_human_hold_timer();
    }

    /// Synchronizes `crowbar_agent_ops_v1.hold(window_id, 1|0)` with currently
    /// active human step-in holds on windows concerning each bound thread.
    pub(crate) fn reconcile_agent_hold_events(&mut self) {
        if self.agent_ops.ops_watchers.is_empty() && self.agent_ops.reported_holds.is_empty() {
            return;
        }
        let now = Instant::now();
        let held_pkeys: HashSet<crate::model::agent_input::ProcessKey> = self.agent_input.active_human_hold_keys(now);

        let mut desired: HashSet<(ClientId, u32, SurfaceId)> = HashSet::new();
        if !held_pkeys.is_empty() && !self.agent_ops.ops_watchers.is_empty() {
            let held_windows: Vec<SurfaceId> = self
                .windows
                .iter()
                .filter(|w| {
                    !self.is_agent_window(w.surface)
                        && self
                            .app_surface_process_key(w.surface)
                            .is_some_and(|pk| held_pkeys.contains(&pk))
                })
                .map(|w| w.surface)
                .collect();
            let watchers: Vec<(ClientId, u32, String)> = self
                .agent_ops
                .ops_watchers
                .iter()
                .map(|(&(cid, oid), t)| (cid, oid, t.clone()))
                .collect();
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

        let ended: Vec<(ClientId, u32, SurfaceId)> =
            self.agent_ops.reported_holds.difference(&desired).copied().collect();
        for key @ (client_id, object_id, surface) in ended {
            self.agent_ops.reported_holds.remove(&key);
            if self.agent_ops.ops_watchers.contains_key(&(client_id, object_id))
                && let Some(client) = self.clients.get_mut(&client_id)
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

        let started: Vec<(ClientId, u32, SurfaceId)> =
            desired.difference(&self.agent_ops.reported_holds).copied().collect();
        let any_started = !started.is_empty();
        for key @ (client_id, object_id, surface) in started {
            self.agent_ops.reported_holds.insert(key);
            if let Some(client) = self.clients.get_mut(&client_id) {
                client.send(
                    object_id,
                    crowbar_agent_ops_v1::Event::Hold {
                        window_id: window_id(surface),
                        active: 1,
                    },
                );
            }
        }
        if any_started && self.agent_ops.hold_timer.is_none() {
            self.schedule_human_hold_timer();
        }
    }
}
