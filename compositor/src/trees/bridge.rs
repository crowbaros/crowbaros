use std::{
    borrow::Cow,
    hash::{Hash, Hasher},
    rc::Rc,
};

use fulcrum_wire::protocol::crowbar_agent_v1::{crowbar_agent_tree_bridge_v1, crowbar_agent_tree_update_v1};

use super::{MAX_MESSAGE_BYTES, STAGED_OPS, cap};
use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    limits::CLIENT_TREE_UPDATES,
    model::{
        ids::{ClientId, parse_window_id},
        trees::{Node, Receiver, Staged, Tree, TreeState},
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
                for ((c, _), staged) in self.trees.all_staged_mut() {
                    if *c == client_id && staged.surface == surface && !staged.dropped {
                        staged.drop_for("a newer change to the window superseded it");
                    }
                }
                let watched = surface.is_some_and(|s| self.trees.watches(s));
                let open = self.trees.open_staged_of(client_id);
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
                self.trees.stage(
                    (client_id, id.0),
                    Staged {
                        surface,
                        fault,
                        ..Staged::default()
                    },
                );
            }
            crowbar_agent_tree_bridge_v1::Request::Unavailable { window_id, message } => {
                if self.trees.bridge() != Some((client_id, object_id)) {
                    return Ok(());
                }
                let Some(surface) = parse_window_id(window_id.trim()) else {
                    return Ok(());
                };
                let Some(tree) = self.trees.tree_mut(surface) else {
                    return Ok(());
                };
                if let TreeState::Waiting(timer) = tree.state {
                    self.event_loop.cancel_timer(timer);
                }
                let message = cap(&message, MAX_MESSAGE_BYTES);
                tree.contents = Rc::default();
                tree.state = TreeState::Unavailable(message.clone());
                self.refuse_readers_of(surface, "unavailable", &message);
            }
            crowbar_agent_tree_bridge_v1::Request::Destroy => {
                if self.trees.bridge() == Some((client_id, object_id)) {
                    self.tree_bridge_gone();
                }
            }
            crowbar_agent_tree_bridge_v1::Request::Ready { serial } => {
                self.tree_act_reply(Receiver::Bridge(client_id, object_id), serial, None);
            }
            crowbar_agent_tree_bridge_v1::Request::Finished { serial, accepted } => {
                self.tree_act_reply(Receiver::Bridge(client_id, object_id), serial, Some(accepted));
            }
        }
        Ok(())
    }

    fn tree_bridge_gone(&mut self) {
        self.trees.set_bridge(None);
        self.trees.forget_all_staged();
        let surfaces: Vec<_> = self.trees.watched();
        for surface in surfaces {
            self.refuse_readers_of(
                surface,
                "unavailable",
                "Lever's bridge to the accessibility bus stopped",
            );
            if let Some(tree) = self.trees.unwatch(surface) {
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
                let Some(staged) = self.trees.staged_mut(key) else {
                    return;
                };
                if staged.fault.is_some() {
                    return;
                }
                if staged.nodes.len() + staged.removes.len() >= STAGED_OPS {
                    staged.fault = Some((reason::TOO_LARGE, "too many nodes in one change".into()));
                } else {
                    let node = Node {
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
                    };
                    match node.validate(id) {
                        Ok(()) => staged.nodes.push((id, node)),
                        Err(fault) => staged.fault = Some(fault),
                    }
                }
            }
            Request::Remove { id } => {
                let Some(staged) = self.trees.staged_mut(key) else {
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
                if let Some(staged) = self.trees.staged_mut(key) {
                    staged.replace = true;
                }
            }
            Request::Offer { stamp } => {
                if let Some(staged) = self.trees.staged_mut(key) {
                    staged.stamp = stamp;
                }
            }
            Request::Commit { focus } => {
                let Some(staged) = self.trees.take_staged(key) else {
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
                self.trees.take_staged(key);
            }
        }
    }

    /// Applies one committed change to a watched window's tree, all or none,
    /// and sends what changed to each reader of it.
    fn apply_tree_change(&mut self, client_id: ClientId, staged: Staged, focus: u32) -> Result<u32, (u32, String)> {
        use crowbar_agent_tree_update_v1::reason;
        if self.trees.bridge().map(|(c, _)| c) != Some(client_id) {
            return Err((reason::NOT_WATCHED, "this is not the bound bridge".into()));
        }
        if let Some(fault) = staged.fault {
            return Err(fault);
        }
        let Some(surface) = staged.surface else {
            return Err((reason::NOT_WATCHED, "no window named".into()));
        };
        let Some(tree) = self.trees.tree(surface) else {
            return Err((reason::NOT_WATCHED, "Fulcrum is not watching that window".into()));
        };
        // Re-check visibility at commit because a lock or share end earlier in the turn precedes unwatch.
        if !self.some_thread_can_see(surface) {
            return Err((reason::NOT_WATCHED, "no share lets a thread see that window now".into()));
        }
        let previous = self.trees.current(surface).cloned();
        let mut next = if staged.replace {
            Tree::default()
        } else {
            (*tree.contents).clone()
        };
        for id in &staged.removes {
            next.nodes.remove(id);
        }
        next.nodes.extend(staged.nodes);
        next.focus = focus;
        next.stamp = staged.stamp;
        next.finish()?;
        let count = next.nodes.len() as u32;
        let Some(tree) = self.trees.tree_mut(surface) else {
            return Err((reason::NOT_WATCHED, "Fulcrum is not watching that window".into()));
        };
        if let TreeState::Waiting(timer) = tree.state {
            self.event_loop.cancel_timer(timer);
        }
        tree.contents = Rc::new(next);
        tree.state = TreeState::Ready;
        self.send_tree_change(surface, previous.as_deref());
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
            w.minimized.hash(&mut h);
            let rect = self.window_rect(w);
            (rect.x, rect.y, rect.width, rect.height).hash(&mut h);
            if self.trees.watches(w.surface) {
                self.watch_of(w.surface).hash_into(&mut h);
            }
        }
        h.finish()
    }

    /// Ends each read whose share has ended, whose window has gone, or which
    /// the lock now refuses; drops the tree of each window no thread may see;
    /// and tells the bridge of a watched window's new title or geometry.
    pub(crate) fn reconcile_trees(&mut self) {
        if self.trees.watches_nothing() && !self.trees.has_readers() {
            self.trees.set_last_fingerprint(None);
            return;
        }
        let fingerprint = self.trees_fingerprint();
        if self.trees.last_fingerprint() == Some(fingerprint) {
            return;
        }
        self.trees.set_last_fingerprint(Some(fingerprint));
        let readers = self.trees.readers();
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
        let surfaces: Vec<_> = self.trees.watched();
        for surface in surfaces {
            let exists = self.window_stack().iter().any(|w| w.surface == surface);
            if !exists || !self.some_thread_can_see(surface) {
                self.refuse_readers_of(surface, "not_shared", "no share lets a thread see the window");
                self.unwatch_tree(surface);
                continue;
            }
            let watch = self.watch_of(surface);
            if let Some(tree) = self.trees.tree_mut(surface)
                && tree.told != watch
            {
                tree.told = watch.clone();
                let previous = tree.contents.clone();
                if tree.contents.stamp != 0 {
                    let contents = Rc::make_mut(&mut tree.contents);
                    contents.stamp = 0;
                    contents.revision.clear();
                    self.send_tree_change(surface, Some(&previous));
                }
                self.send_watch(surface, &watch);
            }
        }
    }

    /// Forgets what a client held: its reads, its staged changes, and, for
    /// Lever's connection, the bridge and every tree.
    pub(crate) fn forget_client_trees(&mut self, client_id: ClientId) {
        let keys = self.trees.reader_keys_of(client_id);
        for key in keys {
            self.forget_reader(key);
        }
        self.trees.forget_staged_of(client_id);
        if self.trees.bridge().is_some_and(|(c, _)| c == client_id) {
            self.tree_bridge_gone();
        }
    }
}
