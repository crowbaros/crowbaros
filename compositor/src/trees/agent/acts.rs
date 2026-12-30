use std::time::Duration;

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
    agent_input::{AgentWindowOp, MAX_WAIT_MS},
    geometry::Rect,
    model::{
        agent_input::{PacedAction, PacedTarget},
        ids::{SurfaceId, window_id},
        trees::{Receiver, Tree, TreeAct, TreeTarget, UNKNOWN_RESULT},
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
        "The tree expired or the window or control changed. Read its tree again.".into(),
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
    pub(crate) fn agent_tree_act(&mut self, op: AgentWindowOp<'_>, act: TreeAct) -> Result<(), (&'static str, String)> {
        if op.wait_ms > MAX_WAIT_MS {
            return Err(("invalid_request", format!("wait_ms must be 0..={MAX_WAIT_MS}")));
        }
        let window = self.validate_authorized_window(op.thread, op.window_id, &[], true)?;
        let target = self.locate_tree_act(window.surface, window.rect, &act)?;
        if matches!(target.receiver, Receiver::Bridge(..)) && self.input_on_client(&window) {
            return Err(("in_use", "another action is using this app".into()));
        }
        self.pace_tree_act(op, window, act, target)
    }

    pub(crate) fn dispatch_tree_act(
        &mut self,
        paced: PacedTarget,
        act: TreeAct,
        target: TreeTarget,
        prepared: Option<u32>,
    ) {
        let prepare = prepared.is_none() && matches!(target.receiver, Receiver::Bridge(..));
        let result = (|| {
            let (window, auth) = self
                .revalidate_paced_target(&paced)
                .map_err(|(code, msg)| (code, msg.to_string()))?;
            let current = self.locate_tree_act(window.surface, window.rect, &act)?;
            if current != target {
                return Err((
                    "invalid_request",
                    "The target moved. Read the window's tree again.".to_string(),
                ));
            }
            self.validate_authorized_point(window.surface, window.rect, &auth, target.point)?;
            if matches!(target.receiver, Receiver::Bridge(..)) && self.input_on_client(&window) {
                return Err(("in_use", "another action is using this app".to_string()));
            }
            let serial = prepared.unwrap_or_else(|| self.next_serial());
            let bridge = if prepare {
                None
            } else {
                self.note_agent_tree_delivery(&paced.thread, &window, serial, target.receiver)
            };
            self.send_tree_act(window.surface, target, &act, serial, prepared.is_some())?;
            Ok((serial, bridge))
        })();
        match result {
            Ok((serial, bridge)) => {
                self.schedule_paced_op(
                    paced,
                    Duration::from_secs(if prepare { 5 } else { 2 }),
                    PacedAction::TreeReply {
                        serial,
                        bridge,
                        receiver: target.receiver,
                        preparing: prepare.then_some((act, target)),
                        drawn: false,
                        closed: false,
                    },
                );
            }
            Err((code, message)) => self.finish_agent_op(paced.reply, Err((code, &message))),
        }
    }

    pub(in crate::trees) fn tree_act_reply(&mut self, receiver: Receiver, serial: u32, accepted: Option<u32>) {
        let Some(pending) = self.take_pending_tree_reply(receiver, serial, accepted) else {
            return;
        };
        let PacedAction::TreeReply {
            preparing,
            bridge,
            drawn,
            closed,
            ..
        } = pending.action
        else {
            return;
        };
        let paced = pending.target;
        if let Some(bridge) = bridge {
            let known = accepted
                .filter(|&result| result <= 1)
                .map(|result| result == 1 && !closed);
            self.finish_bridge_selections(&bridge, &paced.thread, known);
        }
        match (accepted, preparing) {
            (None, Some((act, target))) => self.schedule_paced_op(
                paced,
                Duration::ZERO,
                PacedAction::TreeArrived(act, target, Some(serial)),
            ),
            (Some(1), None) if closed => self.finish_agent_op(paced.reply, Ok(false)),
            (Some(1), None) => self.finish_tree_act(paced, drawn),
            (Some(0), _) => self.finish_agent_op(
                paced.reply,
                Err((
                    "invalid_request",
                    "The app refused the action. Read the window's tree again.",
                )),
            ),
            _ => self.finish_agent_op(paced.reply, Err(("unavailable", UNKNOWN_RESULT))),
        }
    }

    fn locate_tree_act(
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

    fn send_tree_act(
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
