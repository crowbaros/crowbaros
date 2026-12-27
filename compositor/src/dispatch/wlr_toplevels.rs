//! Requests on `zwlr_foreign_toplevel_handle_v1`: a thread asks for one of
//! its windows to be activated or closed.

use fulcrum_wire::protocol::wlr_foreign_toplevel_management_unstable_v1::zwlr_foreign_toplevel_handle_v1;

use crate::{
    State,
    model::ids::{WlrHandleId, window_id},
};

impl State {
    pub(crate) fn wlr_toplevel_handle_request(
        &mut self,
        handle: WlrHandleId,
        request: zwlr_foreign_toplevel_handle_v1::Request,
    ) {
        match request {
            zwlr_foreign_toplevel_handle_v1::Request::Activate { seat: _ } => {
                let Some((thread_socket, surface, closed)) = self
                    .wlr_toplevels
                    .handles
                    .get(&handle)
                    .map(|h| (h.thread_socket, h.surface, h.closed))
                else {
                    return;
                };
                let Some(thread) = self.thread_id_for_socket(thread_socket).map(str::to_string) else {
                    return;
                };
                if closed {
                    self.keyboard_lost_in_order(&thread);
                    return;
                }
                self.give_keyboard_in_order(&thread, &window_id(surface), None);
            }
            zwlr_foreign_toplevel_handle_v1::Request::Destroy => self.forget_wlr_toplevel_handle(handle),
            // Arranging is not this protocol's on a thread's socket.
            _ => {}
        }
    }
}
