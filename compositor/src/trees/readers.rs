use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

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
        trees::{Reader, TreeState, Watch, WindowTree},
    },
};

impl State {
    /// Sets how long a read waits for the bridge and how long a window no
    /// one reads stays watched, for tests.
    pub fn set_tree_timeouts_for_test(&mut self, wait: Duration, idle: Duration) {
        self.trees.timeouts = Some((wait, idle));
    }

    /// Whether Fulcrum holds a tree, or waits for one, for this window.
    pub fn tree_is_watched(&self, window: &str) -> bool {
        parse_window_id(window).is_some_and(|s| self.trees.windows.contains_key(&s))
    }

    /// Whether a bridge is bound now. A second is refused while one is.
    pub(crate) fn prepare_tree_bridge(&self, registry: u32) -> Result<(), ProtocolError> {
        if self.trees.bridge.is_some() {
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
        self.trees.bridge = Some((client_id, object_id));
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
            .windows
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
        let threads: HashSet<&str> = self
            .thread_sockets
            .sockets
            .values()
            .map(|s| s.thread_id.as_str())
            .collect();
        threads.into_iter().any(|t| self.thread_can_see_window(t, surface))
    }

    /// What the bridge is told of a window: its process, title, and geometry.
    pub(super) fn watch_of(&self, surface: SurfaceId) -> Watch {
        let geometry = self.window_geometry(surface);
        let surface_size = self.surfaces.get(&surface).map_or((0, 0), |s| s.current.size());
        let pid = self
            .xdg
            .get(&surface)
            .and_then(|_| self.surfaces.get(&surface))
            .and_then(|s| self.clients.get(&s.client))
            .and_then(|c| c.pid)
            .unwrap_or(0);
        let title = self
            .xdg
            .get(&surface)
            .map(|xdg| cap(&xdg.toplevel.title, TREE_NAME_BYTES))
            .unwrap_or_default();
        let alike = if pid == 0 {
            1
        } else {
            self.windows
                .iter()
                .filter(|w| !self.is_agent_window(w.surface))
                .filter(|w| {
                    self.surfaces
                        .get(&w.surface)
                        .and_then(|s| self.clients.get(&s.client))
                        .and_then(|c| c.pid)
                        == Some(pid)
                })
                .filter(|w| {
                    self.xdg
                        .get(&w.surface)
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
        let Some((client_id, object)) = self.trees.bridge else {
            return;
        };
        if let Some(client) = self.clients.get_mut(&client_id) {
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
        if self.trees.windows.contains_key(&surface) {
            return;
        }
        let told = self.watch_of(surface);
        let timer = self
            .event_loop
            .set_timer(Instant::now() + self.trees.wait(), TimerKey::TreeWait(surface));
        self.trees.windows.insert(
            surface,
            WindowTree {
                nodes: HashMap::new(),
                focus: 0,
                bytes: 0,
                state: TreeState::Waiting(timer),
                told: told.clone(),
                idle: None,
            },
        );
        log::debug!("trees: watching window {} of process {}", window_id(surface), told.pid);
        self.send_watch(surface, &told);
    }

    pub(super) fn unwatch_tree(&mut self, surface: SurfaceId) {
        let Some(tree) = self.trees.windows.remove(&surface) else {
            return;
        };
        if let TreeState::Waiting(timer) = tree.state {
            self.event_loop.cancel_timer(timer);
        }
        if let Some(timer) = tree.idle {
            self.event_loop.cancel_timer(timer);
        }
        for staged in self.trees.staged.values_mut() {
            if staged.surface == Some(surface) && !staged.dropped {
                staged.drop_for("Fulcrum is not watching that window");
            }
        }
        log::debug!("trees: dropped the tree of window {}", window_id(surface));
        if let Some((client_id, object)) = self.trees.bridge
            && let Some(client) = self.clients.get_mut(&client_id)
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
        if let Some(client) = self.clients.get_mut(&key.0)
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
        let keys: Vec<_> = self
            .trees
            .readers
            .iter()
            .filter(|(_, r)| r.surface == surface)
            .map(|(k, _)| *k)
            .collect();
        for key in keys {
            self.refuse_reader(key, code, message);
        }
    }

    /// Forgets one reader. When it was its window's last, the window stays
    /// watched for [`TREE_IDLE`], and is then dropped.
    pub(super) fn forget_reader(&mut self, key: (ClientId, u32)) {
        let Some(reader) = self.trees.readers.remove(&key) else {
            return;
        };
        let surface = reader.surface;
        if self.trees.readers.values().any(|r| r.surface == surface) {
            return;
        }
        let deadline = Instant::now() + self.trees.idle();
        let Some(tree) = self.trees.windows.get_mut(&surface) else {
            return;
        };
        if let Some(old) = tree.idle.take() {
            self.event_loop.cancel_timer(old);
        }
        tree.idle = Some(self.event_loop.set_timer(deadline, TimerKey::TreeIdle(surface)));
    }

    /// No thread has read the window for a while: drop its tree.
    pub(crate) fn tree_idle_timer(&mut self, surface: SurfaceId) {
        let Some(tree) = self.trees.windows.get(&surface) else {
            return;
        };
        match tree.idle {
            Some(timer) if !self.event_loop.timer_is_set(timer) => {}
            _ => return,
        }
        if !self.trees.readers.values().any(|r| r.surface == surface) {
            self.unwatch_tree(surface);
        }
    }

    /// Whether `client` has room for about `bytes` more.
    pub(super) fn reader_has_room(&self, client_id: ClientId, bytes: usize) -> bool {
        self.clients
            .get(&client_id)
            .is_some_and(|c| !c.doomed && c.conn.waiting() + bytes <= READER_BACKPRESSURE)
    }

    /// Sends a reader the whole tree, followed by done. The first a read is
    /// sent is a take: it uses up a one-shot share, draws the brief outline,
    /// and is told as `share_take`; a read only a one-shot share allowed then
    /// ends.
    pub(super) fn send_whole_tree(&mut self, key: (ClientId, u32), surface: SurfaceId) {
        let Some((thread, started)) = self.trees.readers.get(&key).map(|r| (r.thread.clone(), r.started)) else {
            return;
        };
        if let Err((code, message)) = self.tree_read_gate(&thread, surface) {
            self.refuse_reader(key, code, message);
            return;
        }
        let Some(tree) = self.trees.windows.get(&surface) else {
            return;
        };
        if !self.reader_has_room(key.0, tree.bytes) {
            self.refuse_reader(key, "busy", "the reader has too much waiting; read again");
            return;
        }
        let events: Vec<_> = tree
            .in_order()
            .into_iter()
            .filter_map(|id| tree.nodes.get(&id).map(|n| n.event(id)))
            .collect();
        let focus = tree.focus;
        if let Some(client) = self.clients.get_mut(&key.0) {
            for event in events {
                client.send(key.1, event);
            }
            client.send(key.1, crowbar_agent_tree_v1::Event::Done { focus });
        }
        if let Some(reader) = self.trees.readers.get_mut(&key) {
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
            self.workspace,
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
        let held = self.trees.readers.keys().filter(|(c, _)| *c == client_id).count();
        if let Some(client) = self.clients.get_mut(&client_id) {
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
        if self.trees.bridge.is_none() {
            self.refuse_reader(
                key,
                "unavailable",
                "Lever's bridge to the accessibility bus is not running",
            );
            return Ok(());
        }
        self.trees.readers.insert(
            key,
            Reader {
                thread,
                surface,
                started: false,
            },
        );
        self.watch_tree(surface);
        if let Some(timer) = self.trees.windows.get_mut(&surface).and_then(|t| t.idle.take()) {
            self.event_loop.cancel_timer(timer);
        }
        match &self.trees.windows[&surface].state {
            TreeState::Ready => self.send_whole_tree(key, surface),
            TreeState::Unavailable(message) => {
                let message = message.clone();
                self.refuse_reader(key, "unavailable", &message);
            }
            TreeState::Waiting(_) => {}
        }
        Ok(())
    }

    /// Handles requests on `crowbar_agent_tree_v1`.
    pub(crate) fn agent_tree_request(&mut self, client_id: ClientId, object_id: u32) {
        self.forget_reader((client_id, object_id));
    }

    /// The bridge gave no tree in time.
    pub(crate) fn tree_wait_timer(&mut self, surface: SurfaceId) {
        let Some(tree) = self.trees.windows.get_mut(&surface) else {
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
