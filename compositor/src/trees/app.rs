use std::rc::Rc;

use fulcrum_wire::{
    client::DISPLAY_ID,
    protocol::{
        crowbar_agent_v1::crowbar_agent_tree_update_v1::reason,
        crowbar_app_tree_v1::crowbar_app_tree_v1::{Request, error},
        wayland::wl_display,
    },
};

use crate::{
    State,
    client::ProtocolError,
    limits::{TREE_BYTES, TREE_COMMAND_BYTES, TREE_NODES},
    model::{
        ids::{ClientId, SurfaceId},
        trees::{Node, Receiver, Tree},
    },
};

fn invalid(object: u32, (reason, message): (u32, String)) -> ProtocolError {
    ProtocolError {
        object,
        code: if object == DISPLAY_ID {
            wl_display::error::INVALID_METHOD
        } else if reason == reason::TOO_LARGE {
            error::TOO_LARGE
        } else {
            error::INVALID_TREE
        },
        message,
    }
}

impl State {
    pub(crate) fn app_tree_request(
        &mut self,
        client: ClientId,
        object: u32,
        request: Request,
    ) -> Result<(), ProtocolError> {
        let surface = match request {
            Request::Node { surface, .. }
            | Request::Remove { surface, .. }
            | Request::Focus { surface, .. }
            | Request::Offer { surface, .. }
            | Request::Commands { surface, .. }
            | Request::Reset { surface } => self.checked_surface(client, surface),
            Request::Destroy => {
                self.trees.release_app_tree_binding(client, object);
                return Ok(());
            }
            Request::Finished { serial, accepted } => {
                self.tree_act_reply(Receiver::App(client, object), serial, Some(accepted));
                return Ok(());
            }
        };
        let too_large = |message: &str| ProtocolError {
            object,
            code: error::TOO_LARGE,
            message: message.into(),
        };
        let tree = self
            .trees
            .stage_app_tree(client, surface, object)
            .ok_or_else(|| too_large("too many surfaces with trees"))?;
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
                ..
            } => {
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
                node.validate(id).map_err(|fault| invalid(object, fault))?;
                tree.bytes += node.bytes();
                if let Some(previous) = tree.nodes.insert(id, node) {
                    tree.bytes -= previous.bytes();
                }
            }
            Request::Remove { id, .. } => {
                if let Some(previous) = tree.nodes.remove(&id) {
                    tree.bytes -= previous.bytes();
                }
            }
            Request::Focus { id, .. } => tree.focus = id,
            Request::Offer { stamp, .. } => tree.stamp = stamp,
            Request::Commands { names, .. } => {
                if names.len() > TREE_COMMAND_BYTES {
                    return Err(too_large("the window's command names are too long"));
                }
                if !names.is_empty()
                    && names
                        .split('\n')
                        .any(|name| name.is_empty() || name.chars().any(char::is_control))
                {
                    return Err(invalid(
                        object,
                        (reason::INVALID_REQUEST, "invalid command name".into()),
                    ));
                }
                tree.bytes = tree.bytes - tree.commands.len() + names.len();
                tree.commands = names;
            }
            Request::Reset { .. } => *tree = Tree::default(),
            Request::Destroy | Request::Finished { .. } => {}
        }
        if tree.nodes.len() > TREE_NODES || tree.bytes > TREE_BYTES {
            return Err(too_large("the window's tree is too large"));
        }
        Ok(())
    }

    pub(crate) fn commit_app_tree(&mut self, surface: SurfaceId) -> Result<Option<Rc<Tree>>, ProtocolError> {
        let Some((object, tree)) = self.trees.pending_app_tree(surface) else {
            return Ok(None);
        };
        Rc::make_mut(tree).finish().map_err(|fault| invalid(object, fault))?;
        Ok(Some(tree.clone()))
    }

    pub(crate) fn apply_app_tree(&mut self, surface: SurfaceId, tree: Rc<Tree>) {
        let previous = self.trees.current(surface).cloned();
        self.unwatch_tree(surface);
        self.trees.apply_app_tree(surface, tree);
        if self.surface(surface).is_some_and(|s| s.current.content.is_some()) {
            self.send_tree_change(surface, previous.as_deref());
        }
    }

    pub(crate) fn forget_app_tree(&mut self, surface: SurfaceId) {
        self.trees.forget_app_tree(surface);
    }
}
