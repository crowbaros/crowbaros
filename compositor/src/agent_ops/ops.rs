use std::borrow::Cow;

use fulcrum_wire::protocol::crowbar_agent_v1::{crowbar_agent_clipboard_read_v1, crowbar_agent_op_v1};

use super::MAX_PENDING_WAYLAND_OPS_PER_CLIENT;
use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    model::{agent_ops::AgentOpReplyTarget, ids::ClientId},
};

impl State {
    fn count_pending_wayland_ops_for_client(&self, client_id: ClientId) -> usize {
        let paced = self
            .agent_input
            .pending_paced
            .values()
            .filter(
                |p| matches!(p.target.reply, AgentOpReplyTarget::Wayland { client_id: cid, .. } if cid == client_id),
            )
            .count();
        let waits = self
            .agent_input
            .pending_waits
            .values()
            .filter(|p| matches!(p.reply, AgentOpReplyTarget::Wayland { client_id: cid, .. } if cid == client_id))
            .count();
        paced + waits
    }

    pub(crate) fn create_agent_op_object(
        &mut self,
        client_id: ClientId,
        ops_object: u32,
        id: fulcrum_wire::NewId,
    ) -> Result<AgentOpReplyTarget, ProtocolError> {
        let version = self
            .client(client_id)
            .and_then(|c| c.objects.get(&ops_object))
            .map_or(1, |o| o.version);
        if let Some(client) = self.client_mut(client_id) {
            client.create(
                id,
                Cow::Borrowed(crowbar_agent_op_v1::NAME),
                Some(&crowbar_agent_op_v1::INFO),
                version,
                ObjectKind::AgentOp,
            )?;
        }
        Ok(AgentOpReplyTarget::Wayland {
            client_id,
            object_id: id.0,
        })
    }

    pub(crate) fn check_wayland_op_budget(&mut self, target: AgentOpReplyTarget, thread: &str, is_wait: bool) -> bool {
        let AgentOpReplyTarget::Wayland { client_id, .. } = target else {
            return true;
        };
        if self.count_pending_wayland_ops_for_client(client_id) >= MAX_PENDING_WAYLAND_OPS_PER_CLIENT {
            self.finish_agent_op(target, Err(("busy", "too many pending Agent ops on this client")));
            return false;
        }
        if !is_wait
            && self
                .agent_input
                .pending_paced
                .values()
                .any(|p| p.target.thread == thread)
        {
            self.finish_agent_op(
                target,
                Err(("busy", "another paced input op is already in flight for this thread")),
            );
            return false;
        }
        true
    }

    /// Handles requests on `crowbar_agent_op_v1` (cancels any in-flight op on `destroy`).
    pub(crate) fn agent_op_request(
        &mut self,
        client_id: ClientId,
        object_id: u32,
        request: crowbar_agent_op_v1::Request,
    ) {
        match request {
            crowbar_agent_op_v1::Request::Destroy => {
                let wanted = AgentOpReplyTarget::Wayland { client_id, object_id };
                self.forget_queued_give_keyboard(|reply| *reply == wanted);
                self.cancel_wayland_op(client_id, object_id);
            }
        }
    }

    /// Handles requests on `crowbar_agent_clipboard_read_v1`.
    pub(crate) fn agent_clipboard_read_request(&mut self, request: crowbar_agent_clipboard_read_v1::Request) {
        match request {
            crowbar_agent_clipboard_read_v1::Request::Destroy => {}
        }
    }

    /// Cleans up all `crowbar_agent_context_v1`, `crowbar_agent_ops_v1`, and
    /// in-flight `crowbar_agent_op_v1` state owned by `client_id` on disconnect.
    pub(crate) fn forget_client_agent_ops(&mut self, client_id: ClientId) {
        self.agent_ops.forget_client(client_id);
        self.forget_queued_give_keyboard(
            |reply| matches!(reply, AgentOpReplyTarget::Wayland { client_id: cid, .. } if *cid == client_id),
        );
        self.cancel_wayland_ops_for_client(client_id);
    }
}
