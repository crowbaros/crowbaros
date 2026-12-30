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
        control_point(
            node.states,
            node.actions,
            act.action,
            (node.x, node.y, node.width, node.height),
        )
    }
}

fn control_point(
    states: u32,
    offered: u32,
    action: u32,
    (x, y, width, height): (i32, i32, i32, i32),
) -> Option<(i32, i32)> {
    if !action.is_power_of_two()
        || action & ACTIONS & offered == 0
        || states & state::DISABLED != 0
        || width <= 0
        || height <= 0
    {
        return None;
    }
    Some((x.checked_add(width / 2)?, y.checked_add(height / 2)?))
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

#[cfg(kani)]
mod proofs {
    use super::*;

    /// Contract: an enabled control yields its exact representable center only for one
    /// supported, advertised act and a positive box. All other inputs are refused.
    /// Domain: all state and action masks and every signed 32-bit box on the wire.
    /// Assumptions: the caller checks the center against the window and share.
    #[kani::proof]
    fn one_offered_action_has_a_representable_center() {
        let states: u32 = kani::any();
        let offered: u32 = kani::any();
        let action: u32 = kani::any();
        let (x, y, w, h): (i32, i32, i32, i32) = kani::any();
        let center = control_point(states, offered, action, (x, y, w, h));
        let cx = i64::from(x) + i64::from(w) / 2;
        let cy = i64::from(y) + i64::from(h) / 2;
        let permitted = action.count_ones() == 1
            && action & !offered == 0
            && action & !ACTIONS == 0
            && states & state::DISABLED == 0
            && w > 0
            && h > 0
            && i32::try_from(cx).is_ok()
            && i32::try_from(cy).is_ok();
        assert_eq!(center.is_some(), permitted);
        if let Some((px, py)) = center {
            assert_eq!(i64::from(px), cx);
            assert_eq!(i64::from(py), cy);
        }
    }
}
