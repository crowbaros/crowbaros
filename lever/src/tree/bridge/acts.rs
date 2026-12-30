use super::*;
use fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_tree_v1::state;

pub(in crate::tree) struct Prepared {
    pub(in crate::tree) window_id: String,
    stamp: u32,
    node: u32,
    action: u32,
    key: NodeKey,
    index: i32,
    pub(in crate::tree) until: Instant,
}

impl Prepared {
    pub(in crate::tree) fn belongs_to(&self, name: &str) -> bool {
        self.key.0 == name
    }
}

impl<B: Bus> BridgeCore<B> {
    pub(in crate::tree) fn prepare(&mut self, window_id: &str, stamp: u32, node: u32, action: u32) -> Option<Prepared> {
        let window = self.windows.get(window_id)?;
        let target = window.sent.get(&node)?;
        if stamp == 0
            || stamp != window.stamp
            || !action.is_power_of_two()
            || action & vocab::INVOKABLE == 0
            || target.actions & action == 0
            || target.states & state::DISABLED != 0
            || target.width <= 0
            || target.height <= 0
        {
            return None;
        }
        let mut path = vec![target];
        let mut parent = target.parent;
        while parent != 0 {
            let ancestor = window.sent.get(&parent)?;
            path.push(ancestor);
            parent = ancestor.parent;
        }
        let frame = match_frame(&mut self.bus, &window.watch).ok()?;
        if !frame.0.starts_with(':') || Some(&frame) != window.frame.as_ref() {
            return None;
        }
        let mut key = frame;
        let mut live = self.bus.node(&key).ok()?;
        let (offset, scale) = frame_transform(live.extents?, &window.watch)?;
        for expected in path.into_iter().rev() {
            if expected.parent != 0 {
                let child = live.children.get(expected.index as usize)?;
                if child.0 != key.0 || window.ids.get(child) != Some(&expected.id) {
                    return None;
                }
                key = child.clone();
                live = self.bus.node(&key).ok()?;
            }
            let binding = window.bindings.get(&expected.id)?;
            if live.name_unavailable
                || (expected.parent != 0 && !live.states.showing())
                || live.role != binding.role
                || live.actions != binding.actions
                || long_name(&live.name) != binding.long_name
                || describe(&live, expected.id, expected.parent, expected.index, offset, scale) != *expected
            {
                return None;
            }
        }
        let mut choices = live
            .actions
            .iter()
            .enumerate()
            .filter(|(_, name)| vocab::actions(std::slice::from_ref(name), live.states, false) & action != 0);
        let (index, _) = choices.next()?;
        if choices.next().is_some() {
            return None;
        }
        Some(Prepared {
            window_id: window_id.to_owned(),
            stamp,
            node,
            action,
            key,
            index: index as i32,
            until: Instant::now() + Duration::from_millis(250),
        })
    }

    pub(in crate::tree) fn invoke(&mut self, prepared: Prepared) -> u32 {
        if Instant::now() >= prepared.until || !self.alive() {
            return 0;
        }
        let Some(live) = self.prepare(&prepared.window_id, prepared.stamp, prepared.node, prepared.action) else {
            return 0;
        };
        if Instant::now() >= prepared.until || live.key != prepared.key || live.index != prepared.index {
            return 0;
        }
        self.bus.do_action(&live.key, live.index).map_or(2, u32::from)
    }
}
