use std::{borrow::Cow, collections::HashSet, time::Instant};

use fulcrum_wire::protocol::{
    crowbar_agent_v1::{crowbar_agent_tree_bridge_v1, crowbar_agent_tree_v1},
    wayland::wl_display,
};

use super::{MAX_MESSAGE_BYTES, READER_BACKPRESSURE, TREE_NAME_BYTES, cap, read_reason};
use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    event_loop::TimerKey,
    limits::CLIENT_TREE_READS,
    log,
    model::{
        ids::{ClientId, SurfaceId, parse_window_id, window_id},
        shares::{CaptureOutlineTarget, ShareTarget},
        trees::{Reader, Tree, TreeState, Watch, WindowTree},
    },
};

mod acts;

impl State {
    /// Sets how long a read waits for the bridge and how long a window no
    /// one reads stays watched, for tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_tree_timeouts_for_test(&mut self, wait: std::time::Duration, idle: std::time::Duration) {
        self.trees.set_timeouts(wait, idle);
    }

    /// Whether Fulcrum holds a tree, or waits for one, for this window.
    #[cfg(any(test, feature = "test-support"))]
    pub fn tree_is_watched(&self, window: &str) -> bool {
        parse_window_id(window).is_some_and(|s| self.trees.watches(s))
    }

    /// Whether a bridge is bound now. A second is refused while one is.
    pub(crate) fn prepare_tree_bridge(&self, registry: u32) -> Result<(), ProtocolError> {
        if self.trees.bridge().is_some() {
            return Err(ProtocolError {
                object: registry,
                code: wl_display::error::NO_MEMORY,
                message: "a crowbar_agent_tree_bridge_v1 is already bound".into(),
            });
        }
        Ok(())
    }

    /// Called when Lever binds `crowbar_agent_tree_bridge_v1`.
    pub(crate) fn tree_bridge_bound(&mut self, client_id: ClientId, object_id: u32) {
        self.trees.set_bridge(Some((client_id, object_id)));
        log::debug!("trees: Lever's bridge is bound");
    }

    /// Why `thread` may not read `surface`'s tree now, or Ok.
    pub(super) fn tree_read_gate(&self, thread: &str, surface: SurfaceId) -> Result<(), (&'static str, &'static str)> {
        // Threads can read their own windows' trees without a share, even while locked.
        if self.thread_owns_window(thread, surface) {
            return Ok(());
        }
        if self.locked() {
            return Err(("locked", "the desktop is locked"));
        }
        let exists = self
            .window_stack()
            .iter()
            .any(|w| w.surface == surface && !self.is_agent_window(w.surface));
        if !exists {
            return Err(("not_found", "no such window"));
        }
        if !self.thread_can_see_window(thread, surface) {
            return Err(("not_shared", "no share lets this thread see the window"));
        }
        Ok(())
    }

    /// Why a reader that has its tree may not be sent a change to it now, or
    /// Ok: it needs a share a take does not use up, as a one-time share left
    /// behind by one it no longer holds is not.
    pub(super) fn tree_change_gate(
        &self,
        thread: &str,
        surface: SurfaceId,
    ) -> Result<(), (&'static str, &'static str)> {
        self.tree_read_gate(thread, surface)?;
        if self.thread_owns_window(thread, surface) {
            return Ok(());
        }
        let disp_ws = self.window_display_and_workspace_for_use(surface);
        if !self
            .shares
            .has_standing_window_share(thread, surface, disp_ws.as_ref().map(|(d, ws)| (d.as_str(), *ws)))
        {
            return Err(("not_shared", "no share that lasts lets this thread see the window"));
        }
        Ok(())
    }

    /// Whether any thread with a socket may see `surface` now.
    pub(super) fn some_thread_can_see(&self, surface: SurfaceId) -> bool {
        let threads: HashSet<&str> = self.thread_sockets.thread_ids().collect();
        threads.into_iter().any(|t| self.thread_can_see_window(t, surface))
    }

    /// What the bridge is told of a window: its process, title, and geometry.
    pub(super) fn watch_of(&self, surface: SurfaceId) -> Watch {
        let geometry = self.window_geometry(surface);
        let surface_size = self.surface(surface).map_or((0, 0), |s| s.current.size());
        let pid = self
            .xdg_surface(surface)
            .and_then(|_| self.surface(surface))
            .and_then(|s| self.client(s.client))
            .and_then(|c| c.pid)
            .unwrap_or(0);
        let title = self
            .xdg_surface(surface)
            .map_or_default(|xdg| cap(&xdg.toplevel.title, TREE_NAME_BYTES));
        let alike = if pid == 0 {
            1
        } else {
            self.window_stack()
                .iter()
                .filter(|w| !self.is_agent_window(w.surface))
                .filter(|w| {
                    self.surface(w.surface)
                        .and_then(|s| self.client(s.client))
                        .and_then(|c| c.pid)
                        == Some(pid)
                })
                .filter(|w| {
                    self.xdg_surface(w.surface)
                        .is_some_and(|x| cap(&x.toplevel.title, TREE_NAME_BYTES) == title)
                })
                .count()
                .max(1) as u32
        };
        Watch {
            pid,
            title,
            alike,
            geometry: (geometry.x, geometry.y, geometry.width, geometry.height),
            surface: surface_size,
        }
    }

    pub(super) fn send_watch(&mut self, surface: SurfaceId, watch: &Watch) {
        let Some((client_id, object)) = self.trees.bridge() else {
            return;
        };
        if let Some(client) = self.client_mut(client_id) {
            client.send(
                object,
                crowbar_agent_tree_bridge_v1::Event::Watch {
                    window_id: window_id(surface),
                    pid: watch.pid,
                    title: watch.title.clone(),
                    alike: watch.alike,
                    x: watch.geometry.0,
                    y: watch.geometry.1,
                    width: watch.geometry.2,
                    height: watch.geometry.3,
                    surface_width: watch.surface.0,
                    surface_height: watch.surface.1,
                },
            );
        }
    }

    fn watch_tree(&mut self, surface: SurfaceId) {
        if self.trees.watches(surface) {
            return;
        }
        let told = self.watch_of(surface);
        let timer = self
            .event_loop
            .set_timer(Instant::now() + self.trees.wait(), TimerKey::TreeWait(surface));
        self.trees.watch(
            surface,
            WindowTree {
                contents: Default::default(),
                state: TreeState::Waiting(timer),
                told: told.clone(),
                idle: None,
            },
        );
        log::debug!("trees: watching window {} of process {}", window_id(surface), told.pid);
        self.send_watch(surface, &told);
    }

    pub(super) fn unwatch_tree(&mut self, surface: SurfaceId) {
        let Some(tree) = self.trees.unwatch(surface) else {
            return;
        };
        if let TreeState::Waiting(timer) = tree.state {
            self.event_loop.cancel_timer(timer);
        }
        if let Some(timer) = tree.idle {
            self.event_loop.cancel_timer(timer);
        }
        for staged in self.trees.all_staged_mut().map(|(_, staged)| staged) {
            if staged.surface == Some(surface) && !staged.dropped {
                staged.drop_for("Fulcrum is not watching that window");
            }
        }
        log::debug!("trees: dropped the tree of window {}", window_id(surface));
        if let Some((client_id, object)) = self.trees.bridge()
            && let Some(client) = self.client_mut(client_id)
        {
            client.send(
                object,
                crowbar_agent_tree_bridge_v1::Event::Unwatch {
                    window_id: window_id(surface),
                },
            );
        }
    }

    pub(super) fn refuse_reader(&mut self, key: (ClientId, u32), code: &str, message: &str) {
        self.forget_reader(key);
        if let Some(client) = self.client_mut(key.0)
            && client.objects.contains_key(&key.1)
        {
            client.send(
                key.1,
                crowbar_agent_tree_v1::Event::Refused {
                    reason: read_reason(code),
                    message: cap(message, MAX_MESSAGE_BYTES),
                },
            );
        }
    }

    pub(super) fn refuse_readers_of(&mut self, surface: SurfaceId, code: &str, message: &str) {
        let keys = self.trees.reader_keys_reading(surface);
        for key in keys {
            self.refuse_reader(key, code, message);
        }
    }

    /// Forgets one reader. When it was its window's last, the window stays
    /// watched for [`crate::model::trees::TREE_IDLE`], and is then dropped.
    pub(super) fn forget_reader(&mut self, key: (ClientId, u32)) {
        let Some(reader) = self.trees.take_reader(key) else {
            return;
        };
        let surface = reader.surface;
        if self.trees.is_read(surface) {
            return;
        }
        let deadline = Instant::now() + self.trees.idle();
        let Some(tree) = self.trees.tree_mut(surface) else {
            return;
        };
        if let Some(old) = tree.idle.take() {
            self.event_loop.cancel_timer(old);
        }
        tree.idle = Some(self.event_loop.set_timer(deadline, TimerKey::TreeIdle(surface)));
    }

    /// No thread has read the window for a while: drop its tree.
    pub(crate) fn tree_idle_timer(&mut self, surface: SurfaceId) {
        let Some(tree) = self.trees.tree(surface) else {
            return;
        };
        match tree.idle {
            Some(timer) if !self.event_loop.timer_is_set(timer) => {}
            _ => return,
        }
        if !self.trees.is_read(surface) {
            self.unwatch_tree(surface);
        }
    }

    /// Whether `client` has room for about `bytes` more.
    pub(super) fn reader_has_room(&self, client_id: ClientId, bytes: usize) -> bool {
        self.client(client_id)
            .is_some_and(|c| !c.doomed && c.conn.waiting() + bytes <= READER_BACKPRESSURE)
    }

    fn reader_version(&self, key: (ClientId, u32)) -> u32 {
        self.client(key.0)
            .and_then(|c| c.objects.get(&key.1))
            .map_or(0, |object| object.version)
    }

    pub(super) fn send_tree_change(&mut self, surface: SurfaceId, previous: Option<&Tree>) {
        if !self.trees.is_read(surface) {
            return;
        }
        let Some(tree) = self.trees.current(surface).cloned() else {
            return;
        };
        let mut removed = Vec::new();
        let mut changed = Vec::new();
        let mut bytes = 0;
        let mut focus_changed = false;
        let mut commands_changed = false;
        let revision = self.trees.receiver(surface).map_or("", |_| tree.revision.as_str());
        if let Some(previous) = previous {
            removed.extend(previous.nodes.keys().copied().filter(|id| !tree.nodes.contains_key(id)));
            for id in tree.in_order() {
                let node = &tree.nodes[&id];
                if previous.nodes.get(&id) != Some(node) {
                    changed.push((id, node));
                    bytes += node.bytes();
                }
            }
            bytes += 16 * removed.len();
            focus_changed = tree.focus != previous.focus;
            commands_changed = tree.commands != previous.commands;
        }
        for (key, started, thread) in self.trees.readers_of_window(surface) {
            if !started {
                self.send_whole_tree(key, surface);
                continue;
            }
            if let Err((code, message)) = self.tree_change_gate(&thread, surface) {
                self.refuse_reader(key, code, message);
                continue;
            }
            let version = self.reader_version(key);
            let commands = commands_changed && version >= 3;
            let send_revision = version >= 5 && previous.is_none_or(|old| old.revision != revision);
            if changed.is_empty() && removed.is_empty() && !focus_changed && !commands && !send_revision {
                continue;
            }
            let size = bytes
                + if commands { tree.commands.len() + 16 } else { 0 }
                + if send_revision { revision.len() + 16 } else { 0 };
            if !self.reader_has_room(key.0, size) {
                self.refuse_reader(key, "busy", "the reader has too much waiting; read again");
                continue;
            }
            if let Some(client) = self.client_mut(key.0) {
                use crowbar_agent_tree_v1::Event;
                for &id in &removed {
                    client.send(key.1, Event::Removed { id });
                }
                for &(id, node) in &changed {
                    client.send(key.1, node.event(id));
                }
                if commands {
                    client.send(
                        key.1,
                        Event::Commands {
                            names: tree.commands.clone(),
                        },
                    );
                }
                if send_revision {
                    client.send(
                        key.1,
                        Event::Revision {
                            revision: revision.to_owned(),
                        },
                    );
                }
                client.send(key.1, Event::Done { focus: tree.focus });
            }
        }
    }

    /// Sends a reader the whole tree, followed by done. The first a read is
    /// sent is a take: it uses up a one-shot share, draws the brief outline,
    /// and is told as `share_take`; a read only a one-shot share allowed then
    /// ends.
    pub(super) fn send_whole_tree(&mut self, key: (ClientId, u32), surface: SurfaceId) {
        let Some((thread, started)) = self.trees.reader(key).map(|r| (r.thread.clone(), r.started)) else {
            return;
        };
        if let Err((code, message)) = self.tree_read_gate(&thread, surface) {
            self.refuse_reader(key, code, message);
            return;
        }
        let Some(tree) = self.trees.current(surface).cloned() else {
            return;
        };
        let version = self.reader_version(key);
        let commands = version >= 3 && !tree.commands.is_empty();
        let revision = version >= 5 && !tree.revision.is_empty() && self.trees.receiver(surface).is_some();
        let size = tree.bytes + if revision { tree.revision.len() + 16 } else { 0 };
        if !self.reader_has_room(key.0, size) {
            self.refuse_reader(key, "busy", "the reader has too much waiting; read again");
            return;
        }
        if let Some(client) = self.client_mut(key.0) {
            for id in tree.in_order() {
                client.send(key.1, tree.nodes[&id].event(id));
            }
            if commands {
                client.send(
                    key.1,
                    crowbar_agent_tree_v1::Event::Commands {
                        names: tree.commands.clone(),
                    },
                );
            }
            if revision {
                client.send(
                    key.1,
                    crowbar_agent_tree_v1::Event::Revision {
                        revision: tree.revision.clone(),
                    },
                );
            }
            client.send(key.1, crowbar_agent_tree_v1::Event::Done { focus: tree.focus });
        }
        if let Some(reader) = self.trees.reader_mut(key) {
            reader.started = true;
        }
        if started {
            return;
        }
        // Own windows spend no share and emit no take mark; outlines are suppressed while locked.
        if self.thread_owns_window(&thread, surface) {
            if !self.locked() {
                self.show_capture_outline(CaptureOutlineTarget::Window(surface));
            }
            return;
        }
        let disp_ws = self.window_display_and_workspace_for_use(surface);
        self.shares.consume_capture_once_wayland(
            &thread,
            &ShareTarget::Window(surface),
            disp_ws.as_ref().map(|(d, ws)| (d.as_str(), *ws)),
            self.workspace(),
        );
        self.show_capture_outline(CaptureOutlineTarget::Window(surface));
        self.emit_share_take(&thread, "window", Some(&window_id(surface)));
        if !self.thread_can_see_window(&thread, surface) {
            self.refuse_reader(key, "not_shared", "the one-time share was used by this read");
        }
    }

    /// Handles `crowbar_agent_ops_v1.read_tree` from a thread's socket.
    pub(crate) fn read_tree(
        &mut self,
        client_id: ClientId,
        id: fulcrum_wire::NewId,
        version: u32,
        thread: Option<String>,
        window: &str,
    ) -> Result<(), ProtocolError> {
        let held = self.trees.readers_of(client_id);
        if let Some(client) = self.client_mut(client_id) {
            client.create(
                id,
                Cow::Borrowed(crowbar_agent_tree_v1::NAME),
                Some(&crowbar_agent_tree_v1::INFO),
                version,
                ObjectKind::AgentTree,
            )?;
        }
        let key = (client_id, id.0);
        let Some(thread) = thread else {
            self.refuse_reader(key, "invalid_request", "a tree is read on a thread's socket");
            return Ok(());
        };
        if held >= CLIENT_TREE_READS {
            self.refuse_reader(key, "busy", "too many live tree reads");
            return Ok(());
        }
        let Some(surface) = parse_window_id(window.trim()) else {
            self.refuse_reader(key, "invalid_request", "window_id must be a window ID like 0x5");
            return Ok(());
        };
        if let Err((code, message)) = self.tree_read_gate(&thread, surface) {
            self.refuse_reader(key, code, message);
            return Ok(());
        }
        if self.trees.current(surface).is_none() && self.trees.bridge().is_none() {
            self.refuse_reader(
                key,
                "unavailable",
                "Lever's bridge to the accessibility bus is not running",
            );
            return Ok(());
        }
        self.trees.add_reader(
            key,
            Reader {
                thread,
                surface,
                started: false,
            },
        );
        if let Some(timer) = self.trees.tree_mut(surface).and_then(|t| t.idle.take()) {
            self.event_loop.cancel_timer(timer);
        }
        if self.trees.current(surface).is_some() {
            self.send_whole_tree(key, surface);
        } else if let Some(TreeState::Unavailable(message)) = self.trees.tree(surface).map(|t| &t.state) {
            let message = message.clone();
            self.refuse_reader(key, "unavailable", &message);
        } else {
            self.watch_tree(surface);
        }
        Ok(())
    }

    /// Handles requests on `crowbar_agent_tree_v1`.
    pub(crate) fn agent_tree_request(&mut self, client_id: ClientId, object_id: u32) {
        self.forget_reader((client_id, object_id));
    }

    /// The bridge gave no tree in time.
    pub(crate) fn tree_wait_timer(&mut self, surface: SurfaceId) {
        let Some(tree) = self.trees.tree_mut(surface) else {
            return;
        };
        if let TreeState::Waiting(timer) = tree.state {
            if self.event_loop.timer_is_set(timer) {
                return;
            }
            let message = "Lever's bridge gave no tree for the window in time";
            tree.state = TreeState::Unavailable(message.into());
            self.refuse_readers_of(surface, "unavailable", message);
        }
    }
}
