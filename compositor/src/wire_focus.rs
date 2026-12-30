//! Who a client's keyboard, pointer, and selections are with on the wire:
//! the person, or a thread's Agent.
//!
//! A client hears `enter` and `leave` for one of them at a time. The seat
//! gives a client the person's, and the Agent's input gives it a thread's; each asks here, so
//! neither sends a client an `enter` the
//! other has not left.

use std::sync::Arc;

use fulcrum_sys::xkb::{Keyboard, Modifiers};
use fulcrum_wire::{
    ObjectId,
    protocol::wayland::{wl_keyboard, wl_pointer},
};

use crate::{
    State,
    model::{
        agent_input::{BridgeSelections, FocusHolder, SealedKeymap, Selection},
        ids::{ClientId, PrimarySourceId, SourceId, SurfaceId},
    },
};

impl State {
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn hold_bridge_delivery_for_tests(&mut self, hold: bool) {
        for client in self.agent_input.hold_bridge_delivery_for_tests(hold) {
            self.bridge_delivery_expired(client);
        }
    }

    pub(crate) fn bridge_delivery_expired(&mut self, client: ClientId) {
        if !self.agent_input.expire_bridge_delivery(client) {
            return;
        }
        match self.agent_input.selection_holder(client) {
            Some(FocusHolder::Human) if self.keyboard_client() == Some(client) => {
                self.offer_selection(client);
                self.offer_primary_selection(client);
            }
            None => {
                if let Some(thread) = self.agent_input.agent_selection_holder(client) {
                    self.ensure_agent_selection_offer(&thread, client);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn restore_primary_offer(&mut self, client_id: ClientId) {
        if let Some(thread) = self.agent_selection_holder_for_client(client_id) {
            let current = self.agent_thread(&thread).and_then(|state| state.primary);
            self.offer_primary_source_to_client(client_id, current);
        } else if self.keyboard_client() == Some(client_id) {
            self.offer_primary_selection(client_id);
            self.person_holds_selection_for(client_id);
        }
    }

    pub(crate) fn restore_clipboard_offer(&mut self, client_id: ClientId) {
        if let Some(thread) = self.agent_selection_holder_for_client(client_id) {
            let current = self.agent_thread(&thread).and_then(|state| state.clipboard);
            self.offer_source_to_client(client_id, current);
        } else if self.keyboard_client() == Some(client_id) {
            self.offer_selection(client_id);
            self.person_holds_selection_for(client_id);
        }
    }

    pub(crate) fn selection_writer(
        &mut self,
        client: ClientId,
        serial: u32,
        selection: Selection,
    ) -> Option<FocusHolder> {
        self.client(client)?;
        self.agent_input.selection_writer(client, serial, selection)
    }

    /// Returns the Agent thread currently owning `client_id`'s offered
    /// clipboard/primary selection, if any.
    pub(crate) fn agent_selection_holder_for_client(&mut self, client_id: ClientId) -> Option<String> {
        let thread = self.agent_input.agent_selection_holder(client_id)?;
        self.ensure_agent_selection_offer(&thread, client_id);
        Some(thread)
    }

    pub(crate) fn pending_bridge_write(&mut self, client: ClientId, serial: u32) -> Option<&mut BridgeSelections> {
        self.agent_input.pending_bridge_write(client, serial)
    }

    pub(crate) fn finish_bridge_selections(&mut self, bridge: &BridgeSelections, thread: &str, accepted: Option<bool>) {
        let until = self.agent_input.finish_bridge_delivery(bridge, thread, accepted);
        self.set_timer(until, crate::event_loop::TimerKey::BridgeDelivery(bridge.client));
        let accepted = accepted == Some(true);
        if let Some((serial, source)) = bridge.clipboard {
            if accepted
                && source.is_none_or(|id| self.has_clipboard_source(id))
                && matches!(self.selection_writer(bridge.client, serial, Selection::Clipboard),
                    Some(FocusHolder::Agent(owner)) if owner == thread)
            {
                self.set_agent_clipboard(thread, source);
            } else {
                if let Some(id) = source {
                    self.cancel_source(id);
                }
                self.restore_clipboard_offer(bridge.client);
            }
        }
        if let Some((serial, source)) = bridge.primary {
            if accepted
                && source.is_none_or(|id| self.has_primary_source(id))
                && matches!(self.selection_writer(bridge.client, serial, Selection::Primary),
                    Some(FocusHolder::Agent(owner)) if owner == thread)
            {
                self.set_agent_primary_selection(thread, source);
            } else {
                if let Some(id) = source {
                    self.cancel_primary_source(id);
                }
                self.restore_primary_offer(bridge.client);
            }
        }
    }

    /// Ensures `client_id` holds the person's clipboard and primary selection
    /// when `client_id` has the person's keyboard focus. If `client_id` does
    /// NOT have the person's keyboard focus (e.g., an exclusive layer holds the
    /// keyboard), clears any prior Agent selection offer without exposing the
    /// person's clipboard to an unfocused client.
    pub(crate) fn ensure_human_selection_offer(&mut self, client_id: ClientId) {
        if self.keyboard_client() != Some(client_id) {
            if matches!(
                self.agent_input.remove_selection_holder(client_id),
                Some(FocusHolder::Agent(_))
            ) {
                self.offer_source_to_client(client_id, None);
                self.offer_primary_source_to_client(client_id, None);
            }
            return;
        }
        if self.agent_input.selection_holder(client_id) == Some(&FocusHolder::Human) {
            return;
        }
        self.offer_selection(client_id);
        self.offer_primary_selection(client_id);
        self.agent_input.set_selection_holder(client_id, FocusHolder::Human);
    }

    pub(crate) fn withdraw_agent_selection(&mut self, client_id: ClientId) {
        if self.keyboard_client() == Some(client_id) {
            self.ensure_human_selection_offer(client_id);
        } else {
            self.agent_input.remove_selection_holder(client_id);
            self.offer_source_to_client(client_id, None);
            self.offer_primary_source_to_client(client_id, None);
        }
    }

    /// Ensures `client_id` is currently offered ONLY `thread`'s isolated
    /// clipboard and primary selection (never the person's).
    pub(crate) fn ensure_agent_selection_offer(&mut self, thread: &str, client_id: ClientId) {
        let wanted = FocusHolder::Agent(thread.to_string());
        if self.agent_input.selection_holder(client_id) == Some(&wanted) {
            return;
        }
        let (clip, prim) = self
            .agent_input
            .thread(thread)
            .map_or((None, None), |t| (t.clipboard, t.primary));
        self.offer_source_to_client(client_id, clip);
        self.offer_primary_source_to_client(client_id, prim);
        self.agent_input.set_selection_holder(client_id, wanted);
    }

    fn clients_holding_agent_selection(&mut self, thread: &str) -> Vec<ClientId> {
        let clients = self.agent_input.clients_holding_agent_selection(thread);
        let (clip, primary) = self
            .agent_input
            .thread(thread)
            .map_or((None, None), |state| (state.clipboard, state.primary));
        clients
            .into_iter()
            .filter_map(|(client, first)| {
                if first {
                    self.offer_source_to_client(client, clip);
                    self.offer_primary_source_to_client(client, primary);
                    None
                } else {
                    Some(client)
                }
            })
            .collect()
    }

    /// Stores a new clipboard `SourceId` on `thread`'s isolated Agent clipboard
    /// without touching the person's clipboard or clipboard history.
    pub(crate) fn set_agent_clipboard(&mut self, thread: &str, new: Option<SourceId>) {
        let old = self.agent_input.replace_thread_clipboard(thread, new);
        if let Some(old) = old.filter(|old| Some(*old) != new) {
            self.cancel_source(old);
        }
        for client_id in self.clients_holding_agent_selection(thread) {
            self.offer_source_to_client(client_id, new);
        }
    }

    /// Stores a new primary selection on `thread`'s isolated Agent primary
    /// selection without touching the person's primary selection.
    pub(crate) fn set_agent_primary_selection(&mut self, thread: &str, new: Option<PrimarySourceId>) {
        let old = self.agent_input.replace_thread_primary(thread, new);
        if let Some(old) = old.filter(|old| Some(*old) != new) {
            self.cancel_primary_source(old);
        }
        for client_id in self.clients_holding_agent_selection(thread) {
            self.offer_primary_source_to_client(client_id, new);
        }
    }

    /// Clears a destroyed clipboard `SourceId` from any Agent thread that held it.
    pub(crate) fn forget_agent_clipboard_source(&mut self, source: SourceId) {
        for thread in self.agent_input.clear_clipboard_source(source) {
            for client_id in self.clients_holding_agent_selection(&thread) {
                self.offer_source_to_client(client_id, None);
            }
        }
    }

    /// Clears a destroyed primary selection source from any Agent thread that held it.
    pub(crate) fn forget_agent_primary_source(&mut self, source: PrimarySourceId) {
        for thread in self.agent_input.clear_primary_source(source) {
            for client_id in self.clients_holding_agent_selection(&thread) {
                self.offer_primary_source_to_client(client_id, None);
            }
        }
    }

    /// Sends a true `wl_keyboard.leave` on `client_id` if `client_id` currently
    /// has a wire keyboard focus entered.
    pub(crate) fn leave_client_keyboard(&mut self, client_id: ClientId) {
        let Some((surface, _)) = self.agent_input.take_keyboard_focus(client_id) else {
            return;
        };
        let Some(object) = self.surface(surface).map(|s| s.object) else {
            return;
        };
        let serial = self.next_serial();
        for keyboard in self.objects_of(client_id, true) {
            if let Some(client) = self.client_mut(client_id) {
                client.send(
                    keyboard,
                    wl_keyboard::Event::Leave {
                        serial,
                        surface: ObjectId(object),
                    },
                );
            }
        }
    }

    /// Sends a true `wl_pointer.leave` on `client_id` if `client_id` currently
    /// has a wire pointer focus entered.
    pub(crate) fn leave_client_pointer(&mut self, client_id: ClientId) {
        self.cancel_client_gesture(client_id);

        let Some((surface, _)) = self.agent_input.take_pointer_focus(client_id) else {
            return;
        };
        let Some(object) = self.surface(surface).map(|s| s.object) else {
            return;
        };
        let serial = self.next_serial();
        for pointer in self.objects_of(client_id, false) {
            if let Some(client) = self.client_mut(client_id) {
                let version = client.objects.get(&pointer).map_or(1, |o| o.version);
                client.send(
                    pointer,
                    wl_pointer::Event::Leave {
                        serial,
                        surface: ObjectId(object),
                    },
                );
                if version >= 5 {
                    client.send(pointer, wl_pointer::Event::Frame);
                }
            }
        }
    }

    /// The Agent's pointer leaves the window it was in when a virtual pointer
    /// takes it to another, or to none.
    pub(crate) fn leave_virtual_pointer(&mut self, thread: &str, from: Option<SurfaceId>, to: Option<SurfaceId>) {
        let Some(from) = from.filter(|from| Some(*from) != to) else {
            return;
        };
        let Some(client_id) = self.surface(from).map(|s| s.client) else {
            return;
        };
        let held_by_thread = self
            .agent_input
            .pointer_focus(client_id)
            .is_some_and(|(surface, holder)| {
                let root = self.root_of(*surface);
                self.toplevel_of(root).unwrap_or(root) == from && matches!(holder, FocusHolder::Agent(t) if t == thread)
            });
        if held_by_thread {
            self.leave_client_pointer(client_id);
        }
    }

    /// The Agent's pointer is in no window, and its drawn pointer goes.
    pub(crate) fn virtual_pointer_in_no_window(&mut self, thread: &str, from: Option<SurfaceId>) {
        // Suppress pointer leave while a button pressed in that window remains held for its release.
        let held_there = from.is_some_and(|window| st_holds_any_button(self, thread, window));
        if !held_there {
            self.leave_virtual_pointer(thread, from, None);
        }
        self.agent_input.clear_thread_pointer(thread);
        if from.is_some_and(|from| self.window_is_shown(from)) {
            self.queue_redraw_all();
        }
    }

    /// Ensures the person's seat keyboard focus surface is entered on its client
    /// with the person's clipboard/primary selection offered (restoring from any
    /// prior Agent keyboard or pointer hold on that same client).
    pub(crate) fn ensure_human_keyboard_focus(&mut self, focus: SurfaceId) {
        let Some(client_id) = self.surface(focus).map(|s| s.client) else {
            return;
        };
        // Restore the person's keymap in case a thread's virtual keyboard changed this client's keymap.
        let keymap_changed = self.ensure_client_keymap(client_id, None);
        if self.agent_input.client_has_human_keyboard_focus(client_id, focus) {
            self.ensure_human_selection_offer(client_id);
            if keymap_changed {
                let serial = self.next_serial();
                self.agent_input.record_human_serial(serial);
                let modifiers = self.seat.modifiers();
                self.send_keyboard_modifiers(client_id, serial, modifiers);
            }
            return;
        }
        self.leave_client_keyboard(client_id);
        self.offer_selection(client_id);
        self.offer_primary_selection(client_id);
        self.agent_input.set_selection_holder(client_id, FocusHolder::Human);
        let serial = self.next_serial();
        self.agent_input.record_human_serial(serial);
        for keyboard in self.objects_of(client_id, true) {
            self.send_keyboard_enter(client_id, keyboard, focus, serial);
        }
        self.agent_input
            .set_keyboard_focus(client_id, focus, FocusHolder::Human);
    }

    /// Sends Agent `wl_keyboard.enter` + `modifiers` on a single newly created
    /// `wl_keyboard` object when an Agent thread already holds wire focus on
    /// `client_id`.
    pub(crate) fn send_agent_keyboard_enter_on(
        &mut self,
        thread: &str,
        client_id: ClientId,
        keyboard: u32,
        surface: SurfaceId,
    ) {
        let Some(object) = self.surface(surface).map(|s| s.object) else {
            return;
        };
        let modifiers = self.ensure_agent_keyboard(thread).map_or_default(Keyboard::modifiers);
        let serial = self.next_serial();
        self.agent_input.record_serial(client_id, serial, thread);
        if let Some(client) = self.client_mut(client_id) {
            client.send(
                keyboard,
                wl_keyboard::Event::Enter {
                    serial,
                    surface: ObjectId(object),
                    keys: Vec::new(),
                },
            );
            client.send(
                keyboard,
                wl_keyboard::Event::Modifiers {
                    serial,
                    mods_depressed: modifiers.depressed,
                    mods_latched: modifiers.latched,
                    mods_locked: modifiers.locked,
                    group: modifiers.group,
                },
            );
        }
    }

    /// Ensures `client_id` has wire keyboard focus on `surface` for Agent
    /// `thread`, sending a true `leave` if another surface (human or Agent) was
    /// entered on that client and offering ONLY `thread`'s isolated clipboard
    /// and primary selection.
    pub(crate) fn ensure_agent_keyboard_focus(&mut self, thread: &str, client_id: ClientId, surface: SurfaceId) {
        let modifiers = self.ensure_agent_keyboard(thread).map_or_default(Keyboard::modifiers);
        self.ensure_agent_keyboard_focus_with(thread, client_id, surface, None, modifiers);
    }

    /// As [`Self::ensure_agent_keyboard_focus`], with the keymap the keys
    /// will be read in: the person's (`None`), or a thread's virtual
    /// keyboard's. Sends the client that keymap first when it has another.
    pub(crate) fn ensure_agent_keyboard_focus_with(
        &mut self,
        thread: &str,
        client_id: ClientId,
        surface: SurfaceId,
        keymap: Option<&Arc<SealedKeymap>>,
        modifiers: Modifiers,
    ) {
        let Some(object) = self.surface(surface).map(|s| s.object) else {
            return;
        };
        let keymap_changed = self.ensure_client_keymap(client_id, keymap);
        if self
            .agent_input
            .client_has_agent_keyboard_focus(client_id, surface, thread)
        {
            self.ensure_agent_selection_offer(thread, client_id);
            if keymap_changed {
                let serial = self.next_serial();
                self.agent_input.record_serial(client_id, serial, thread);
                self.send_keyboard_modifiers(client_id, serial, modifiers);
            }
            return;
        }
        self.leave_client_keyboard(client_id);
        let (clip, prim) = self
            .agent_input
            .thread(thread)
            .map_or((None, None), |t| (t.clipboard, t.primary));
        self.offer_source_to_client(client_id, clip);
        self.offer_primary_source_to_client(client_id, prim);
        self.agent_input
            .set_selection_holder(client_id, FocusHolder::Agent(thread.to_string()));
        let serial = self.next_serial();
        self.agent_input.record_serial(client_id, serial, thread);
        for keyboard in self.objects_of(client_id, true) {
            if let Some(client) = self.client_mut(client_id) {
                client.send(
                    keyboard,
                    wl_keyboard::Event::Enter {
                        serial,
                        surface: ObjectId(object),
                        keys: Vec::new(),
                    },
                );
                client.send(
                    keyboard,
                    wl_keyboard::Event::Modifiers {
                        serial,
                        mods_depressed: modifiers.depressed,
                        mods_latched: modifiers.latched,
                        mods_locked: modifiers.locked,
                        group: modifiers.group,
                    },
                );
            }
        }
        self.agent_input
            .set_keyboard_focus(client_id, surface, FocusHolder::Agent(thread.to_string()));
    }

    /// Makes the keymap `client_id`'s `wl_keyboard`s read keys in the
    /// person's (`None`) or a virtual keyboard's. Returns whether it sent one.
    pub(crate) fn ensure_client_keymap(&mut self, client_id: ClientId, keymap: Option<&Arc<SealedKeymap>>) -> bool {
        let current = self.agent_input.client_keymap_id(client_id);
        if current == keymap.map(|k| k.id) {
            return false;
        }
        let sent = match keymap {
            Some(keymap) => keymap.file.try_clone().ok().map(|file| (file, keymap.size)),
            None => self.seat.keymap(),
        };
        let Some((file, size)) = sent else {
            return false;
        };
        for keyboard in self.objects_of(client_id, true) {
            let Ok(file) = file.try_clone() else {
                continue;
            };
            if let Some(client) = self.client_mut(client_id) {
                client.send(
                    keyboard,
                    wl_keyboard::Event::Keymap {
                        format: wl_keyboard::keymap_format::XKB_V1,
                        fd: file,
                        size,
                    },
                );
            }
        }
        self.agent_input.set_client_keymap(client_id, keymap.cloned());
        true
    }

    pub(crate) fn send_keyboard_modifiers(&mut self, client_id: ClientId, serial: u32, modifiers: Modifiers) {
        for keyboard in self.objects_of(client_id, true) {
            if let Some(client) = self.client_mut(client_id) {
                client.send(
                    keyboard,
                    wl_keyboard::Event::Modifiers {
                        serial,
                        mods_depressed: modifiers.depressed,
                        mods_latched: modifiers.latched,
                        mods_locked: modifiers.locked,
                        group: modifiers.group,
                    },
                );
            }
        }
    }

    pub(crate) fn ensure_agent_keyboard(&mut self, thread: &str) -> Option<&Keyboard> {
        let layout = self.input_config().layout.clone();
        self.agent_input.ensure_thread_keyboard(thread, layout)
    }

    /// Rebuilds per-thread Agent xkb states when the person changes keyboard layout.
    pub(crate) fn agent_input_layout_changed(&mut self) {
        self.agent_input.clear_thread_keyboards();
    }

    /// Cleans up Agent focus tracking when a surface is destroyed or unmapped.
    pub(crate) fn agent_input_surface_removed(&mut self, surface: SurfaceId) {
        // Clear any virtual keymap alongside the thread's keyboard focus when the surface leaves.
        for client_id in self.agent_input.remove_surface_focus(surface) {
            self.ensure_client_keymap(client_id, None);
        }
    }

    pub(crate) fn send_keyboard_enter(&mut self, client_id: ClientId, keyboard: u32, surface: SurfaceId, serial: u32) {
        let Some(object) = self.surface(surface).map(|surface| surface.object) else {
            return;
        };
        let (keys, modifiers) = (self.seat.keys_array(), self.seat.modifiers());
        if let Some(client) = self.client_mut(client_id) {
            client.send(
                keyboard,
                wl_keyboard::Event::Enter {
                    serial,
                    surface: ObjectId(object),
                    keys,
                },
            );
            client.send(
                keyboard,
                wl_keyboard::Event::Modifiers {
                    serial,
                    mods_depressed: modifiers.depressed,
                    mods_latched: modifiers.latched,
                    mods_locked: modifiers.locked,
                    group: modifiers.group,
                },
            );
        }
    }
}

fn st_holds_any_button(state: &State, thread: &str, window: SurfaceId) -> bool {
    state
        .agent_input
        .thread(thread)
        .is_some_and(|st| st.held_buttons.iter().any(|&(held, _)| held == window))
}
