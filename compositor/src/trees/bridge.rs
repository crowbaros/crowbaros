use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    hash::{Hash, Hasher},
};

use fulcrum_wire::protocol::crowbar_agent_v1::{
    crowbar_agent_tree_bridge_v1, crowbar_agent_tree_update_v1, crowbar_agent_tree_v1,
};

use super::{MAX_MESSAGE_BYTES, STAGED_OPS, cap, clone_node_event, valid_role};
use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    limits::{CLIENT_TREE_UPDATES, TREE_BYTES, TREE_NAME_BYTES, TREE_NODES, TREE_VALUE_BYTES},
    model::{
        ids::{ClientId, parse_window_id},
        trees::{Node, Staged, TreeState},
    },
};

impl State {
    /// Handles requests on `crowbar_agent_tree_bridge_v1`.
    pub(crate) fn tree_bridge_request(
        &mut self,
        client_id: ClientId,
        object_id: u32,
        version: u32,
        request: crowbar_agent_tree_bridge_v1::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            crowbar_agent_tree_bridge_v1::Request::Update { id, window_id } => {
                if let Some(client) = self.client_mut(client_id) {
                    client.create(
                        id,
                        Cow::Borrowed(crowbar_agent_tree_update_v1::NAME),
                        Some(&crowbar_agent_tree_update_v1::INFO),
                        version,
                        ObjectKind::AgentTreeUpdate,
                    )?;
                }
                let surface = parse_window_id(window_id.trim());
                // Drop any incomplete staged change from the same bridge/window when a new one starts.
                for ((c, _), staged) in &mut self.trees.staged {
                    if *c == client_id && staged.surface == surface && !staged.dropped {
                        staged.drop_for("a newer change to the window superseded it");
                    }
                }
                let watched = surface.is_some_and(|s| self.trees.windows.contains_key(&s));
                let open = self
                    .trees
                    .staged
                    .iter()
                    .filter(|((c, _), staged)| *c == client_id && !staged.dropped)
                    .count();
                let fault = if surface.is_none() {
                    Some((
                        crowbar_agent_tree_update_v1::reason::INVALID_REQUEST,
                        "no such window".into(),
                    ))
                } else if !watched {
                    // Reject changes started after unwatch permanently even if the window is re-watched before commit.
                    Some((
                        crowbar_agent_tree_update_v1::reason::NOT_WATCHED,
                        "Fulcrum is not watching that window".into(),
                    ))
                } else if open >= CLIENT_TREE_UPDATES {
                    Some((
                        crowbar_agent_tree_update_v1::reason::INVALID_REQUEST,
                        format!("a bridge may have {CLIENT_TREE_UPDATES} changes open at once"),
                    ))
                } else {
                    None
                };
                self.trees.staged.insert(
                    (client_id, id.0),
                    Staged {
                        surface,
                        fault,
                        ..Staged::default()
                    },
                );
            }
            crowbar_agent_tree_bridge_v1::Request::Unavailable { window_id, message } => {
                if self.trees.bridge != Some((client_id, object_id)) {
                    return Ok(());
                }
                let Some(surface) = parse_window_id(window_id.trim()) else {
                    return Ok(());
                };
                let Some(tree) = self.trees.windows.get_mut(&surface) else {
                    return Ok(());
                };
                if let TreeState::Waiting(timer) = tree.state {
                    self.event_loop.cancel_timer(timer);
                }
                let message = cap(&message, MAX_MESSAGE_BYTES);
                tree.nodes.clear();
                tree.bytes = 0;
                tree.focus = 0;
                tree.state = TreeState::Unavailable(message.clone());
                self.refuse_readers_of(surface, "unavailable", &message);
            }
            crowbar_agent_tree_bridge_v1::Request::Destroy => {
                if self.trees.bridge == Some((client_id, object_id)) {
                    self.tree_bridge_gone();
                }
            }
        }
        Ok(())
    }

    fn tree_bridge_gone(&mut self) {
        self.trees.bridge = None;
        self.trees.staged.clear();
        let surfaces: Vec<_> = self.trees.windows.keys().copied().collect();
        for surface in surfaces {
            self.refuse_readers_of(
                surface,
                "unavailable",
                "Lever's bridge to the accessibility bus stopped",
            );
            if let Some(tree) = self.trees.windows.remove(&surface) {
                if let TreeState::Waiting(timer) = tree.state {
                    self.event_loop.cancel_timer(timer);
                }
                if let Some(timer) = tree.idle {
                    self.event_loop.cancel_timer(timer);
                }
            }
        }
    }

    /// Handles requests on `crowbar_agent_tree_update_v1`.
    pub(crate) fn tree_update_request(
        &mut self,
        client_id: ClientId,
        object_id: u32,
        request: crowbar_agent_tree_update_v1::Request,
    ) {
        use crowbar_agent_tree_update_v1::{Request, reason};
        let key = (client_id, object_id);
        match request {
            Request::Node {
                id,
                parent,
                index,
                role,
                name,
                value,
                states,
                actions,
                x,
                y,
                width,
                height,
            } => {
                let Some(staged) = self.trees.staged.get_mut(&key) else {
                    return;
                };
                if staged.fault.is_some() {
                    return;
                }
                if staged.nodes.len() + staged.removes.len() >= STAGED_OPS {
                    staged.fault = Some((reason::TOO_LARGE, "too many nodes in one change".into()));
                } else if id == 0 || parent == id {
                    staged.fault = Some((reason::INVALID_REQUEST, format!("node {id} has a bad ID or parent")));
                } else if !valid_role(&role) {
                    staged.fault = Some((reason::INVALID_REQUEST, format!("node {id} has a bad role")));
                } else if name.len() > TREE_NAME_BYTES || value.len() > TREE_VALUE_BYTES {
                    staged.fault = Some((reason::TOO_LARGE, format!("node {id}'s name or value is too long")));
                } else if width < 0 || height < 0 {
                    staged.fault = Some((reason::INVALID_REQUEST, format!("node {id} has a negative size")));
                } else {
                    staged.nodes.push((
                        id,
                        Node {
                            parent,
                            index,
                            role,
                            name,
                            value,
                            states,
                            actions,
                            x,
                            y,
                            width,
                            height,
                        },
                    ));
                }
            }
            Request::Remove { id } => {
                let Some(staged) = self.trees.staged.get_mut(&key) else {
                    return;
                };
                if staged.fault.is_some() {
                    return;
                }
                if staged.nodes.len() + staged.removes.len() >= STAGED_OPS {
                    staged.fault = Some((reason::TOO_LARGE, "too many nodes in one change".into()));
                } else {
                    staged.removes.push(id);
                }
            }
            Request::Replace => {
                if let Some(staged) = self.trees.staged.get_mut(&key) {
                    staged.replace = true;
                }
            }
            Request::Commit { focus } => {
                let Some(staged) = self.trees.staged.remove(&key) else {
                    return;
                };
                let outcome = self.apply_tree_change(client_id, staged, focus);
                if let Some(client) = self.client_mut(client_id) {
                    match outcome {
                        Ok(nodes) => client.send(object_id, crowbar_agent_tree_update_v1::Event::Applied { nodes }),
                        Err((reason, message)) => client.send(
                            object_id,
                            crowbar_agent_tree_update_v1::Event::Refused {
                                reason,
                                message: cap(&message, MAX_MESSAGE_BYTES),
                            },
                        ),
                    }
                }
            }
            Request::Destroy => {
                self.trees.staged.remove(&key);
            }
        }
    }

    /// Applies one committed change to a watched window's tree, all or none,
    /// and sends what changed to each reader of it.
    fn apply_tree_change(&mut self, client_id: ClientId, staged: Staged, focus: u32) -> Result<u32, (u32, String)> {
        use crowbar_agent_tree_update_v1::reason;
        if self.trees.bridge.map(|(c, _)| c) != Some(client_id) {
            return Err((reason::NOT_WATCHED, "this is not the bound bridge".into()));
        }
        if let Some(fault) = staged.fault {
            return Err(fault);
        }
        let Some(surface) = staged.surface else {
            return Err((reason::NOT_WATCHED, "no window named".into()));
        };
        let Some(tree) = self.trees.windows.get(&surface) else {
            return Err((reason::NOT_WATCHED, "Fulcrum is not watching that window".into()));
        };
        // Re-check visibility at commit because a lock or share end earlier in the turn precedes unwatch.
        if !self.some_thread_can_see(surface) {
            return Err((reason::NOT_WATCHED, "no share lets a thread see that window now".into()));
        }
        let mut nodes = if staged.replace {
            HashMap::new()
        } else {
            tree.nodes.clone()
        };
        for id in &staged.removes {
            nodes.remove(id);
        }
        let mut touched = Vec::with_capacity(staged.nodes.len());
        for (id, node) in staged.nodes {
            touched.push(id);
            nodes.insert(id, node);
        }
        let roots: Vec<u32> = nodes.iter().filter(|(_, n)| n.parent == 0).map(|(&id, _)| id).collect();
        if roots.len() != 1 {
            return Err((
                reason::INVALID_REQUEST,
                format!("a tree has one root, and this one has {}", roots.len()),
            ));
        }
        let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
        for (&id, node) in &nodes {
            if node.parent != 0 {
                children.entry(node.parent).or_default().push(id);
            }
        }
        let mut reached = HashSet::with_capacity(nodes.len());
        let mut queue = VecDeque::from([roots[0]]);
        while let Some(id) = queue.pop_front() {
            if reached.insert(id)
                && let Some(kids) = children.get(&id)
            {
                queue.extend(kids.iter().copied());
            }
        }
        nodes.retain(|id, _| reached.contains(id));
        if nodes.len() > TREE_NODES {
            return Err((reason::TOO_LARGE, format!("a tree holds at most {TREE_NODES} nodes")));
        }
        let bytes: usize = nodes.values().map(Node::bytes).sum();
        if bytes > TREE_BYTES {
            return Err((reason::TOO_LARGE, format!("a tree holds at most {TREE_BYTES} bytes")));
        }
        let focus = if nodes.contains_key(&focus) { focus } else { 0 };

        let Some(tree) = self.trees.windows.get_mut(&surface) else {
            return Err((reason::NOT_WATCHED, "Fulcrum is not watching that window".into()));
        };
        let removed: Vec<u32> = tree
            .nodes
            .keys()
            .filter(|id| !nodes.contains_key(id))
            .copied()
            .collect();
        let mut changed: Vec<u32> = touched
            .into_iter()
            .filter(|id| nodes.contains_key(id) && tree.nodes.get(id) != nodes.get(id))
            .collect();
        changed.sort_unstable();
        changed.dedup();
        let focus_changed = tree.focus != focus;
        let was_ready = matches!(tree.state, TreeState::Ready);
        if let TreeState::Waiting(timer) = tree.state {
            self.event_loop.cancel_timer(timer);
        }
        tree.nodes = nodes;
        tree.bytes = bytes;
        tree.focus = focus;
        tree.state = TreeState::Ready;
        let count = tree.nodes.len() as u32;

        // Parents before children, so a reader can build the tree as it goes.
        let order: BTreeMap<u32, usize> = tree.in_order().into_iter().enumerate().map(|(i, id)| (id, i)).collect();
        changed.sort_by_key(|id| order.get(id).copied().unwrap_or(usize::MAX));
        let events: Vec<_> = changed
            .iter()
            .filter_map(|id| tree.nodes.get(id).map(|n| n.event(*id)))
            .collect();
        let change_bytes: usize = changed
            .iter()
            .filter_map(|id| tree.nodes.get(id))
            .map(Node::bytes)
            .sum();

        let keys: Vec<_> = self
            .trees
            .readers
            .iter()
            .filter(|(_, r)| r.surface == surface)
            .map(|(k, r)| (*k, r.started, r.thread.clone()))
            .collect();
        for (key, started, thread) in keys {
            if !started || !was_ready {
                self.send_whole_tree(key, surface);
                continue;
            }
            // Check per-reader shares because another thread's share may still cover the window after this reader's ended.
            if let Err((code, message)) = self.tree_change_gate(&thread, surface) {
                self.refuse_reader(key, code, message);
                continue;
            }
            if events.is_empty() && removed.is_empty() && !focus_changed {
                continue;
            }
            if !self.reader_has_room(key.0, change_bytes + 16 * removed.len()) {
                self.refuse_reader(key, "busy", "the reader has too much waiting; read again");
                continue;
            }
            if let Some(client) = self.client_mut(key.0) {
                for id in &removed {
                    client.send(key.1, crowbar_agent_tree_v1::Event::Removed { id: *id });
                }
                for event in &events {
                    client.send(key.1, clone_node_event(event));
                }
                client.send(key.1, crowbar_agent_tree_v1::Event::Done { focus });
            }
        }
        Ok(count)
    }

    fn trees_fingerprint(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.locked().hash(&mut h);
        self.workspace().hash(&mut h);
        self.shares.state_fingerprint().hash(&mut h);
        for thread_id in self.thread_sockets.thread_ids() {
            thread_id.hash(&mut h);
        }
        for o in self.outputs() {
            o.name.hash(&mut h);
            o.position.hash(&mut h);
            o.size.hash(&mut h);
        }
        self.window_stack().len().hash(&mut h);
        for w in self.window_stack() {
            w.surface.hash(&mut h);
            w.workspace.hash(&mut h);
            let rect = self.window_rect(w);
            (rect.x, rect.y, rect.width, rect.height).hash(&mut h);
            if self.trees.windows.contains_key(&w.surface) {
                self.watch_of(w.surface).hash_into(&mut h);
            }
        }
        h.finish()
    }

    /// Ends each read whose share has ended, whose window has gone, or which
    /// the lock now refuses; drops the tree of each window no thread may see;
    /// and tells the bridge of a watched window's new title or geometry.
    pub(crate) fn reconcile_trees(&mut self) {
        if self.trees.windows.is_empty() && self.trees.readers.is_empty() {
            self.trees.last_fingerprint = None;
            return;
        }
        let fingerprint = self.trees_fingerprint();
        if self.trees.last_fingerprint == Some(fingerprint) {
            return;
        }
        self.trees.last_fingerprint = Some(fingerprint);
        let readers: Vec<_> = self
            .trees
            .readers
            .iter()
            .map(|(k, r)| (*k, r.thread.clone(), r.surface, r.started))
            .collect();
        for (key, thread, surface, started) in readers {
            let gate = if started {
                self.tree_change_gate(&thread, surface)
            } else {
                self.tree_read_gate(&thread, surface)
            };
            if let Err((code, message)) = gate {
                self.refuse_reader(key, code, message);
            }
        }
        let surfaces: Vec<_> = self.trees.windows.keys().copied().collect();
        for surface in surfaces {
            let exists = self.window_stack().iter().any(|w| w.surface == surface);
            if !exists || !self.some_thread_can_see(surface) {
                self.refuse_readers_of(surface, "not_shared", "no share lets a thread see the window");
                self.unwatch_tree(surface);
                continue;
            }
            let watch = self.watch_of(surface);
            if let Some(tree) = self.trees.windows.get_mut(&surface)
                && tree.told != watch
            {
                tree.told = watch.clone();
                self.send_watch(surface, &watch);
            }
        }
    }

    /// Forgets what a client held: its reads, its staged changes, and, for
    /// Lever's connection, the bridge and every tree.
    pub(crate) fn forget_client_trees(&mut self, client_id: ClientId) {
        let keys: Vec<_> = self
            .trees
            .readers
            .keys()
            .filter(|(c, _)| *c == client_id)
            .copied()
            .collect();
        for key in keys {
            self.forget_reader(key);
        }
        self.trees.staged.retain(|(c, _), _| *c != client_id);
        if self.trees.bridge.is_some_and(|(c, _)| c == client_id) {
            self.tree_bridge_gone();
        }
    }
}
