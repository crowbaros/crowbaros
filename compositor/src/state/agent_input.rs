//! What the modules outside the Agent's input ask of it and tell it: whose
//! hands are in a window, what a thread's Agent holds, and whether the
//! person stopped it.

use crate::{
    State,
    model::{
        agent_input::{AgentThread, FocusHolder},
        ids::{ClientId, SurfaceId},
    },
};

impl State {
    pub(crate) fn human_selection_available(&self, client: ClientId) -> bool {
        !self.agent_input.bridge_in_use(client)
    }

    /// Whether the person stopped every Agent's input, with Super+Escape or
    /// the mark's stop.
    pub(crate) fn agent_input_stopped(&self) -> bool {
        self.agent_input.is_stopped()
    }

    /// The windows the Agent uses now, as the shell is told of them.
    pub(crate) fn agent_active_uses_json(&self) -> String {
        self.agent_input.active_uses_json()
    }

    /// The thread whose Agent has its hands in a window.
    pub(crate) fn window_owner(&self, surface: SurfaceId) -> Option<&String> {
        self.agent_input.window_owner(surface)
    }

    /// What is kept for a thread's Agent: its pointer, keyboard, drag, and
    /// selections.
    pub(crate) fn agent_thread(&self, thread: &str) -> Option<&AgentThread> {
        self.agent_input.thread(thread)
    }

    /// Whether an op of an Agent's waits on a window: for its next frame, or
    /// for the next step of a paced one.
    pub(crate) fn agent_op_pending_on(&self, surface: SurfaceId) -> bool {
        self.agent_input.has_pending_on(surface)
    }

    /// The person's selections are the ones a client was last offered.
    pub(crate) fn person_holds_selection_for(&mut self, client_id: ClientId) {
        self.agent_input.set_selection_holder(client_id, FocusHolder::Human);
    }

    /// The keymap each client's keyboards were last sent for a virtual
    /// keyboard, by the keymap's number.
    pub(crate) fn agent_client_keymap_ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.agent_input.client_keymap_ids()
    }

    /// Notes a serial Fulcrum gave an event of the person's own.
    pub(crate) fn record_human_serial(&mut self, serial: u32) {
        self.agent_input.record_human_serial(serial);
    }

    /// Returns the active Agent drag icon surface for `thread`, if any.
    pub(crate) fn agent_drag_icon(&self, thread: &str) -> Option<SurfaceId> {
        self.agent_input.active_drag_icon(thread)
    }

    /// Returns the window an active Agent drag icon rides over, if `root` is one.
    pub(crate) fn agent_drag_window_for_icon(&self, root: SurfaceId) -> Option<SurfaceId> {
        self.agent_input.drag_window_for_icon(root)
    }
}
