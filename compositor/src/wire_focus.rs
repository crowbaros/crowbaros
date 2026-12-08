//! Who a client's keyboard, pointer, and selections are with on the wire:
//! the person, or a thread's Agent.
//!
//! A client hears `enter` and `leave` for one of them at a time. The seat
//! gives a client the person's, and the Agent's input gives it a thread's
//! (ADR 0046); each asks here, so neither sends a client an `enter` the
//! other has not left.

use std::sync::Arc;

use fulcrum_sys::xkb::{Keyboard, KeymapNames, Modifiers};
use fulcrum_wire::{
    ObjectId,
    protocol::wayland::{wl_keyboard, wl_pointer},
};

use crate::{
    State,
    model::{
        agent_input::{FocusHolder, SealedKeymap},
        ids::{ClientId, PrimarySourceId, SourceId, SurfaceId},
    },
};

impl State {
    /// Determines whether a `set_selection` request from `client_id` with
    /// `serial` belongs to an Agent thread (returning `Some(thread)`) or to the
    /// person (`None`).
    pub(crate) fn agent_thread_for_selection(&self, client_id: ClientId, serial: u32) -> Option<String> {
        if let Some(thread) = self.agent_input.thread_for_serial(serial) {
            return Some(thread.to_string());
        }
        if self.agent_input.is_human_serial(serial) {
            return None;
        }
        if serial == 0 {
            return self.agent_selection_holder_for_client(client_id);
        }
        None
    }

    /// Returns the Agent thread currently owning `client_id`'s offered
    /// clipboard/primary selection, if any.
    pub(crate) fn agent_selection_holder_for_client(&self, client_id: ClientId) -> Option<String> {
        match self.agent_input.client_selection_holder.get(&client_id) {
            Some(FocusHolder::Agent(thread)) => Some(thread.clone()),
            Some(FocusHolder::Human) => None,
            None => match self.agent_input.client_keyboard_focus.get(&client_id) {
                Some((_, FocusHolder::Agent(thread))) => Some(thread.clone()),
                _ => None,
            },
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
                self.agent_input.client_selection_holder.remove(&client_id),
                Some(FocusHolder::Agent(_))
            ) {
                self.offer_source_to_client(client_id, None);
                self.offer_primary_source_to_client(client_id, None);
            }
            return;
        }
        if self.agent_input.client_selection_holder.get(&client_id) == Some(&FocusHolder::Human) {
            return;
        }
        self.offer_selection(client_id);
        self.offer_primary_selection(client_id);
        self.agent_input
            .client_selection_holder
            .insert(client_id, FocusHolder::Human);
    }

    /// Ensures `client_id` is currently offered ONLY `thread`'s isolated
    /// clipboard and primary selection (never the person's).
    pub(crate) fn ensure_agent_selection_offer(&mut self, thread: &str, client_id: ClientId) {
        let wanted = FocusHolder::Agent(thread.to_string());
        if self.agent_input.client_selection_holder.get(&client_id) == Some(&wanted) {
            return;
        }
        let (clip, prim) = self
            .agent_input
            .threads
            .get(thread)
            .map(|t| (t.clipboard, t.primary))
            .unwrap_or((None, None));
        self.offer_source_to_client(client_id, clip);
        self.offer_primary_source_to_client(client_id, prim);
        self.agent_input.client_selection_holder.insert(client_id, wanted);
    }

    fn clients_holding_agent_selection(&self, thread: &str) -> Vec<ClientId> {
        let mut clients: Vec<ClientId> = self
            .agent_input
            .client_selection_holder
            .iter()
            .filter(|(_, holder)| matches!(holder, FocusHolder::Agent(t) if t == thread))
            .map(|(cid, _)| *cid)
            .collect();
        for (cid, (_, holder)) in &self.agent_input.client_keyboard_focus {
            if matches!(holder, FocusHolder::Agent(t) if t == thread)
                && !matches!(
                    self.agent_input.client_selection_holder.get(cid),
                    Some(FocusHolder::Human)
                )
                && !clients.contains(cid)
            {
                clients.push(*cid);
            }
        }
        clients
    }

    /// Stores a new clipboard `SourceId` on `thread`'s isolated Agent clipboard
    /// without touching the person's clipboard or clipboard history.
    pub(crate) fn set_agent_clipboard(&mut self, thread: &str, new: Option<SourceId>) {
        let old = {
            let entry = self.agent_input.threads.entry(thread.to_string()).or_default();
            std::mem::replace(&mut entry.clipboard, new)
        };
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
        let old = {
            let entry = self.agent_input.threads.entry(thread.to_string()).or_default();
            std::mem::replace(&mut entry.primary, new)
        };
        if let Some(old) = old.filter(|old| Some(*old) != new) {
            self.cancel_primary_source(old);
        }
        for client_id in self.clients_holding_agent_selection(thread) {
            self.offer_primary_source_to_client(client_id, new);
        }
    }

    /// Clears a destroyed clipboard `SourceId` from any Agent thread that held it.
    pub(crate) fn forget_agent_clipboard_source(&mut self, source: SourceId) {
        let affected: Vec<String> = self
            .agent_input
            .threads
            .iter_mut()
            .filter_map(|(thread, st)| {
                if st.clipboard == Some(source) {
                    st.clipboard = None;
                    Some(thread.clone())
                } else {
                    None
                }
            })
            .collect();
        for thread in affected {
            for client_id in self.clients_holding_agent_selection(&thread) {
                self.offer_source_to_client(client_id, None);
            }
        }
    }

    /// Clears a destroyed primary selection source from any Agent thread that held it.
    pub(crate) fn forget_agent_primary_source(&mut self, source: PrimarySourceId) {
        let affected: Vec<String> = self
            .agent_input
            .threads
            .iter_mut()
            .filter_map(|(thread, st)| {
                if st.primary == Some(source) {
                    st.primary = None;
                    Some(thread.clone())
                } else {
                    None
                }
            })
            .collect();
        for thread in affected {
            for client_id in self.clients_holding_agent_selection(&thread) {
                self.offer_primary_source_to_client(client_id, None);
            }
        }
    }

    /// Sends a true `wl_keyboard.leave` on `client_id` if `client_id` currently
    /// has a wire keyboard focus entered.
    pub(crate) fn leave_client_keyboard(&mut self, client_id: ClientId) {
        let Some((surface, _)) = self.agent_input.client_keyboard_focus.remove(&client_id) else {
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
        let Some((surface, _)) = self.agent_input.client_pointer_focus.remove(&client_id) else {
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
            .client_pointer_focus
            .get(&client_id)
            .is_some_and(|(surface, holder)| {
                let root = self.root_of(*surface);
                self.toplevel_of(root).unwrap_or(root) == from
                    && matches!(holder, crate::model::agent_input::FocusHolder::Agent(t) if t == thread)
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
        if let Some(st) = self.agent_input.threads.get_mut(thread) {
            st.pointer_window = None;
            st.pointer_pos = None;
        }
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
        if self.agent_input.client_keyboard_focus.get(&client_id) == Some(&(focus, FocusHolder::Human)) {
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
        self.agent_input
            .client_selection_holder
            .insert(client_id, FocusHolder::Human);
        let serial = self.next_serial();
        self.agent_input.record_human_serial(serial);
        for keyboard in self.objects_of(client_id, true) {
            self.send_keyboard_enter(client_id, keyboard, focus, serial);
        }
        self.agent_input
            .client_keyboard_focus
            .insert(client_id, (focus, FocusHolder::Human));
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
        let modifiers = self
            .ensure_agent_keyboard(thread)
            .map(|kb| kb.modifiers())
            .unwrap_or_default();
        let serial = self.next_serial();
        self.agent_input.record_serial(serial, thread);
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
        let modifiers = self
            .ensure_agent_keyboard(thread)
            .map(|kb| kb.modifiers())
            .unwrap_or_default();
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
        let wanted = (surface, FocusHolder::Agent(thread.to_string()));
        if self.agent_input.client_keyboard_focus.get(&client_id) == Some(&wanted) {
            self.ensure_agent_selection_offer(thread, client_id);
            if keymap_changed {
                let serial = self.next_serial();
                self.agent_input.record_serial(serial, thread);
                self.send_keyboard_modifiers(client_id, serial, modifiers);
            }
            return;
        }
        self.leave_client_keyboard(client_id);
        let (clip, prim) = self
            .agent_input
            .threads
            .get(thread)
            .map(|t| (t.clipboard, t.primary))
            .unwrap_or((None, None));
        self.offer_source_to_client(client_id, clip);
        self.offer_primary_source_to_client(client_id, prim);
        self.agent_input
            .client_selection_holder
            .insert(client_id, FocusHolder::Agent(thread.to_string()));
        let serial = self.next_serial();
        self.agent_input.record_serial(serial, thread);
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
        self.agent_input.client_keyboard_focus.insert(client_id, wanted);
    }

    /// Makes the keymap `client_id`'s `wl_keyboard`s read keys in the
    /// person's (`None`) or a virtual keyboard's. Returns whether it sent one.
    pub(crate) fn ensure_client_keymap(&mut self, client_id: ClientId, keymap: Option<&Arc<SealedKeymap>>) -> bool {
        let current = self.agent_input.client_keymap.get(&client_id).map(|k| k.id);
        if current == keymap.map(|k| k.id) {
            return false;
        }
        let sent = match keymap {
            Some(keymap) => keymap.file.try_clone().ok().map(|file| (file, keymap.size)),
            None => self.seat.keyboard.as_ref().and_then(|keyboard| keyboard.keymap().ok()),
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
        match keymap {
            Some(keymap) => {
                self.agent_input.client_keymap.insert(client_id, keymap.clone());
            }
            None => {
                self.agent_input.client_keymap.remove(&client_id);
            }
        }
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

    pub(crate) fn ensure_agent_keyboard(&mut self, thread: &str) -> Option<&mut Keyboard> {
        let layout = self.input_config().layout.clone();
        let entry = self.agent_input.threads.entry(thread.to_string()).or_default();
        if entry.keyboard.is_none() {
            let names = KeymapNames {
                layout,
                ..Default::default()
            };
            entry.keyboard = Keyboard::new(&names)
                .or_else(|_| Keyboard::new(&KeymapNames::default()))
                .ok();
        }
        entry.keyboard.as_mut()
    }

    /// Rebuilds per-thread Agent xkb states when the person changes keyboard layout.
    pub(crate) fn agent_input_layout_changed(&mut self) {
        for thread in self.agent_input.threads.values_mut() {
            thread.keyboard = None;
        }
    }

    /// Cleans up Agent focus tracking when a surface is destroyed or unmapped.
    pub(crate) fn agent_input_surface_removed(&mut self, surface: SurfaceId) {
        // Clear any virtual keymap alongside the thread's keyboard focus when the surface leaves.
        let left: Vec<ClientId> = self
            .agent_input
            .client_keyboard_focus
            .iter()
            .filter(|(_, (s, holder))| *s == surface && matches!(holder, FocusHolder::Agent(_)))
            .map(|(cid, _)| *cid)
            .collect();
        self.agent_input.client_keyboard_focus.retain(|_, (s, _)| *s != surface);
        self.agent_input.client_pointer_focus.retain(|_, (s, _)| *s != surface);
        for client_id in left {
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
        .threads
        .get(thread)
        .is_some_and(|st| st.held_buttons.iter().any(|&(held, _)| held == window))
}
