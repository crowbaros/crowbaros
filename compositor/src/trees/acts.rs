use fulcrum_wire::{
    ObjectId,
    protocol::{
        crowbar_agent_v1::{
            crowbar_agent_tree_bridge_v1 as bridge,
            crowbar_agent_tree_v1::{action, state},
        },
        crowbar_app_tree_v1::crowbar_app_tree_v1 as app,
    },
};

use crate::{
    State,
    geometry::Rect,
    model::{
        ids::{SurfaceId, window_id},
        trees::{Receiver, Tree, TreeAct, TreeTarget},
    },
};

const ACTIONS: u32 = action::CLICK
    | action::FOCUS
    | action::EXPAND
    | action::COLLAPSE
    | action::INCREMENT
    | action::DECREMENT
    | action::SHOW_CONTEXT_MENU
    | action::SCROLL_INTO_VIEW
    | action::BLUR
    | action::HIDE_TOOLTIP
    | action::SHOW_TOOLTIP
    | action::SCROLL_DOWN
    | action::SCROLL_LEFT
    | action::SCROLL_RIGHT
    | action::SCROLL_UP;

fn stale() -> (&'static str, String) {
    (
        "invalid_request",
        "The window or control changed. Read its tree again.".into(),
    )
}

impl Tree {
    fn point(&self, act: &TreeAct, rect: Rect) -> Option<(i32, i32)> {
        if act.revision.is_empty() || act.revision != self.revision || self.stamp == 0 {
            return None;
        }
        if !act.command.is_empty() {
            return (act.node == 0 && act.action == 0 && self.commands.split('\n').any(|name| name == act.command))
                .then_some((rect.width / 2, rect.height / 2));
        }
        let node = self.nodes.get(&act.node)?;
        if !act.action.is_power_of_two()
            || act.action & ACTIONS & node.actions == 0
            || node.states & state::DISABLED != 0
            || node.width <= 0
            || node.height <= 0
        {
            return None;
        }
        Some((
            node.x.checked_add(node.width / 2)?,
            node.y.checked_add(node.height / 2)?,
        ))
    }
}

impl State {
    pub(crate) fn locate_tree_act(
        &self,
        surface: SurfaceId,
        rect: Rect,
        act: &TreeAct,
    ) -> Result<TreeTarget, (&'static str, String)> {
        let tree = self.trees.current(surface).ok_or_else(stale)?;
        let point = tree.point(act, rect).ok_or_else(stale)?;
        let receiver = self.trees.receiver(surface).ok_or_else(stale)?;
        if matches!(receiver, Receiver::Bridge(..))
            && self
                .trees
                .tree(surface)
                .is_none_or(|tree| tree.told != self.watch_of(surface))
        {
            return Err(stale());
        }
        Ok(TreeTarget {
            receiver,
            stamp: tree.stamp,
            point,
        })
    }

    pub(crate) fn send_tree_act(
        &mut self,
        surface: SurfaceId,
        target: TreeTarget,
        act: &TreeAct,
        serial: u32,
        prepared: bool,
    ) -> Result<(), (&'static str, String)> {
        let stamp = target.stamp;
        match target.receiver {
            Receiver::App(client, object) => {
                let surface = ObjectId(self.surface(surface).ok_or_else(stale)?.object);
                self.client_mut(client).ok_or_else(stale)?.send(
                    object,
                    app::Event::Act {
                        surface,
                        serial,
                        stamp,
                        command: act.command.clone(),
                        node: act.node,
                        action: act.action,
                    },
                );
            }
            Receiver::Bridge(client, object) => {
                let event = if prepared {
                    bridge::Event::Invoke { serial }
                } else {
                    bridge::Event::Prepare {
                        serial,
                        window_id: window_id(surface),
                        stamp,
                        node: act.node,
                        action: act.action,
                    }
                };
                self.client_mut(client).ok_or_else(stale)?.send(object, event);
            }
        }
        Ok(())
    }
}
