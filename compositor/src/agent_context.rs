//! The desktop context for the Agent (`crowbar_agent_v1`).
//!
//! `crowbar_agent_context_v1` is offered on Lever's own Wayland connection
//! and on each thread's Wayland socket: it delivers the initial desktop
//! context snapshot on bind and incremental change batches thereafter,
//! without ever carrying window contents.

use std::collections::BTreeMap;

use fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_context_v1;

use crate::{
    State,
    model::{
        agent_ops::{ContextDisplaySnapshot, ContextSnapshot, ContextStateSnapshot, ContextWindowSnapshot},
        ids::{ClientId, window_id},
        modes::Mode,
    },
};

pub(crate) const AGENT_CONTEXT_VERSION: u32 = crowbar_agent_context_v1::VERSION;
const CONTEXT_VISITING_VERSION: u32 = 3;
const CONTEXT_MINIMIZED_VERSION: u32 = 2;

/// Backpressure ceiling for spontaneous `crowbar_agent_context_v1` pushes.
/// Well below `fulcrum_wire::MAX_BYTES_OUT` (1 MiB) so a momentarily busy
/// client (such as Lever blocking in a paced op) cannot be disconnected and
/// lose its active Shares and Allowances from unread title/geometry bursts.
const CONTEXT_BACKPRESSURE_BYTES: usize = 64 * 1024;

const MAX_CONTEXT_LABEL_BYTES: usize = 1024;

fn cap_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

impl State {
    fn current_context_snapshot(&self) -> ContextSnapshot {
        let active_window = self.window_for_desktop_context().map(window_id);
        let (px, py) = (self.pointer_at().0.floor() as i32, self.pointer_at().1.floor() as i32);
        let pointer_display = self
            .outputs()
            .iter()
            .find(|output| output.rect().contains(px, py))
            .map(|output| cap_utf8(&output.name, MAX_CONTEXT_LABEL_BYTES));

        let mut displays = BTreeMap::new();
        for output in self.outputs() {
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
        for window in self.window_stack() {
            if self.is_agent_window(window.surface) {
                continue;
            }
            let requests = self.xdg_surface(window.surface).map(|xdg| &xdg.toplevel);
            let display = self
                .display_of_window(window.surface)
                .and_then(|number| self.outputs().iter().find(|output| output.number == number))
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
                    minimized: window.minimized,
                },
            );
        }

        ContextSnapshot {
            state: ContextStateSnapshot {
                workspace: self.workspace(),
                active_window,
                locked: self.locked(),
                pointer_display,
            },
            visiting: self.visiting_thread().map(str::to_owned),
            displays,
            windows,
        }
    }

    fn emit_full_context(&mut self, client_id: ClientId, object_id: u32, snap: &ContextSnapshot) {
        let Some(client) = self.client_mut(client_id) else {
            return;
        };
        let version = client.objects.get(&object_id).map_or(1, |object| object.version);
        client.send(
            object_id,
            crowbar_agent_context_v1::Event::State {
                workspace: snap.state.workspace,
                active_window: snap.state.active_window.clone(),
                locked: u32::from(snap.state.locked),
                pointer_display: snap.state.pointer_display.clone(),
            },
        );
        if version >= CONTEXT_VISITING_VERSION {
            client.send(
                object_id,
                crowbar_agent_context_v1::Event::Visiting {
                    thread: snap.visiting.clone(),
                },
            );
        }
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
            if version >= CONTEXT_MINIMIZED_VERSION {
                client.send(
                    object_id,
                    crowbar_agent_context_v1::Event::WindowMinimized {
                        id: id.clone(),
                        minimized: u32::from(w.minimized),
                    },
                );
            }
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
        let version = self
            .client(client_id)
            .and_then(|client| client.objects.get(&object_id))
            .map_or(1, |object| object.version);
        let state_changed = prev.state != curr.state;
        let visit_changed = version >= CONTEXT_VISITING_VERSION && prev.visiting != curr.visiting;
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
            .filter(|(id, w)| prev.windows.get(*id).is_none_or(|p| !p.same_v1(w)))
            .collect();
        let changed_minimized: Vec<(&String, bool)> = if version >= CONTEXT_MINIMIZED_VERSION {
            curr.windows
                .iter()
                .filter(|(id, w)| prev.windows.get(*id).is_none_or(|p| p.minimized != w.minimized))
                .map(|(id, w)| (id, w.minimized))
                .collect()
        } else {
            Vec::new()
        };

        let any_change = state_changed
            || visit_changed
            || !removed_displays.is_empty()
            || !changed_displays.is_empty()
            || !removed_windows.is_empty()
            || !changed_windows.is_empty()
            || !changed_minimized.is_empty();

        if !any_change && !force_done {
            return false;
        }
        let Some(client) = self.client_mut(client_id) else {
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
        if visit_changed {
            client.send(
                object_id,
                crowbar_agent_context_v1::Event::Visiting {
                    thread: curr.visiting.clone(),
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
        for (id, minimized) in changed_minimized {
            client.send(
                object_id,
                crowbar_agent_context_v1::Event::WindowMinimized {
                    id: id.clone(),
                    minimized: u32::from(minimized),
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
        self.agent_ops.context_told((client_id, object_id), snap);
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
                if let Some(prev) = self.agent_ops.last_context((client_id, object_id)).cloned() {
                    self.emit_context_diff(client_id, object_id, &prev, &curr, true);
                } else {
                    self.emit_full_context(client_id, object_id, &curr);
                }
                self.agent_ops.context_told((client_id, object_id), curr);
            }
            crowbar_agent_context_v1::Request::Destroy => {
                self.agent_ops.forget_context((client_id, object_id));
            }
        }
    }

    /// Called once per event-loop turn to push incremental desktop context
    /// updates and reconcile human-hold expiration events for bound Agent
    /// watchers.
    pub(crate) fn tell_agent_of_changes(&mut self) {
        self.reconcile_agent_hold_events();
        if !self.agent_ops.has_context_watchers() {
            return;
        }
        let curr = self.current_context_snapshot();
        let watchers = self.agent_ops.context_watchers();
        for key @ (client_id, object_id) in watchers {
            let Some(client) = self.client(client_id) else {
                continue;
            };
            if client.doomed || client.conn.waiting() >= CONTEXT_BACKPRESSURE_BYTES {
                // Keep previous snapshot so the next diff or refresh catches up after backpressure clears.
                continue;
            }
            if self.agent_ops.last_context(key) == Some(&curr) {
                continue;
            }
            let Some(prev) = self.agent_ops.forget_context(key) else {
                continue;
            };
            self.emit_context_diff(client_id, object_id, &prev, &curr, false);
            self.agent_ops.context_told(key, curr.clone());
        }
    }

    pub(crate) fn agent_context_watcher_count(&self, client_id: ClientId) -> usize {
        self.agent_ops.context_watchers_of(client_id)
    }
}
