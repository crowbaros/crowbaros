use fulcrum_sys::xkb::{KeymapNames, Modifiers};
use fulcrum_wire::{ObjectId, protocol::wayland::wl_keyboard};

use super::*;
use crate::{
    State,
    geometry::Rect,
    model::{
        agent_input::{FocusHolder, SealedKeymap},
        ids::{ClientId, PrimarySourceId, SourceId, SurfaceId},
    },
};

impl State {
    /// Returns the active Agent drag icon surface for `thread`, if any.
    pub(crate) fn agent_drag_icon(&self, thread: &str) -> Option<SurfaceId> {
        self.agent_input
            .threads
            .get(thread)
            .and_then(|st| st.active_drag.as_ref())
            .and_then(|drag| drag.icon)
    }

    /// Returns whether `root` is currently an active Agent drag icon over a
    /// window on the visible workspace.
    pub(crate) fn is_visible_agent_drag_icon(&self, root: SurfaceId) -> bool {
        self.agent_drag_window_for_icon(root)
            .is_some_and(|window| self.window_is_shown(window))
    }

    /// Returns the window an active Agent drag icon rides over, if `root` is one.
    pub(crate) fn agent_drag_window_for_icon(&self, root: SurfaceId) -> Option<SurfaceId> {
        self.agent_input.threads.values().find_map(|st| {
            let drag = st.active_drag.as_ref()?;
            (drag.icon == Some(root)).then_some(drag.window)
        })
    }

    /// Returns active Agent drag icon surfaces shown on `output` so their
    /// frame callbacks are answered alongside the window they ride over.
    pub(crate) fn agent_drag_icons_on_output(&self, output: u64) -> Vec<SurfaceId> {
        self.agent_input
            .threads
            .values()
            .filter_map(|st| {
                let drag = st.active_drag.as_ref()?;
                let icon = drag.icon?;
                let on_output = self
                    .windows
                    .iter()
                    .find(|w| w.surface == drag.window && self.window_is_shown(w.surface))
                    .is_some_and(|_| self.output_of_window(drag.window) == Some(output));
                on_output.then_some(icon)
            })
            .collect()
    }

    /// Returns active Agent drag icon surfaces belonging to windows on a hidden
    /// `workspace` so off-screen frame passes answer their callbacks too.
    pub(crate) fn agent_drag_icons_on_workspace(&self, workspace: u32) -> Vec<SurfaceId> {
        self.agent_input
            .threads
            .values()
            .filter_map(|st| {
                let drag = st.active_drag.as_ref()?;
                let icon = drag.icon?;
                (self.workspace_of(drag.window) == Some(workspace)).then_some(icon)
            })
            .collect()
    }

    pub(super) fn claim_window_owner(&mut self, surface: SurfaceId, thread: &str) {
        let prev = self.agent_input.window_owner.insert(surface, thread.to_string());
        if self.window_is_shown(surface) {
            if prev.as_deref() != Some(thread) {
                self.queue_redraw_all();
            }
        } else {
            self.activate_offscreen_window(surface);
        }
    }

    /// Whether `surface` should pace Agent input so the person can follow along.
    /// Returns `false` when the window is off the visible workspace or fully
    /// covered by other mapped windows on screen (out of sight => full speed).
    pub(crate) fn should_pace_window(&self, surface: SurfaceId) -> bool {
        !self.locked() && self.is_window_visibly_on_screen(surface) && !self.is_window_fully_covered(surface)
    }

    /// Whether the lock holds `thread`'s input in `surface`: in every window
    /// but the ones the thread opened, whose work goes on while the desktop
    /// is locked (ADR 0046).
    pub(crate) fn locked_for(&self, thread: &str, surface: SurfaceId) -> bool {
        self.locked() && !self.thread_owns_window(thread, surface)
    }

    /// Returns `true` when every visible on-screen pixel of `surface` is
    /// covered by mapped windows stacked above it on the active workspace.
    pub(crate) fn is_window_fully_covered(&self, surface: SurfaceId) -> bool {
        let showing: Vec<&crate::model::windows::Window> = self
            .windows
            .iter()
            .filter(|w| self.window_is_shown(w.surface))
            .collect();
        let Some(pos) = showing.iter().position(|w| w.surface == surface) else {
            return true;
        };
        let rect = self.window_rect(showing[pos]);
        if rect.width <= 0 || rect.height <= 0 {
            return true;
        }
        let mut remaining: Vec<Rect> = self
            .outputs
            .iter()
            .filter_map(|o| {
                let clipped = rect.intersection(&o.rect());
                (!clipped.is_empty()).then_some(clipped)
            })
            .collect();
        if remaining.is_empty() {
            return true;
        }
        // Match `logical_scene` paint order: every window after `pos` in `showing` paints above `showing[pos]`.
        for cover in &showing[pos + 1..] {
            if !self
                .surfaces
                .get(&cover.surface)
                .is_some_and(|s| s.current.content.is_some())
            {
                continue;
            }
            let cover_rect = self.window_rect(cover);
            if cover_rect.is_empty() {
                continue;
            }
            let mut next = Vec::with_capacity(remaining.len());
            for piece in remaining {
                subtract_rect(piece, cover_rect, &mut next);
            }
            remaining = next;
            if remaining.is_empty() {
                return true;
            }
            if remaining.len() > 64 {
                // Keep rectangle subtraction bounded on pathological stacks.
                return false;
            }
        }
        remaining.is_empty()
    }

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
        let Some(object) = self.surfaces.get(&surface).map(|s| s.object) else {
            return;
        };
        let serial = self.next_serial();
        for keyboard in self.objects_of(client_id, true) {
            if let Some(client) = self.clients.get_mut(&client_id) {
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
        let Some(object) = self.surfaces.get(&surface).map(|s| s.object) else {
            return;
        };
        let serial = self.next_serial();
        for pointer in self.objects_of(client_id, false) {
            if let Some(client) = self.clients.get_mut(&client_id) {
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

    /// Ensures the person's seat keyboard focus surface is entered on its client
    /// with the person's clipboard/primary selection offered (restoring from any
    /// prior Agent keyboard or pointer hold on that same client).
    pub(crate) fn ensure_human_keyboard_focus(&mut self, focus: SurfaceId) {
        let Some(client_id) = self.surfaces.get(&focus).map(|s| s.client) else {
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
        let Some(object) = self.surfaces.get(&surface).map(|s| s.object) else {
            return;
        };
        let modifiers = self
            .ensure_agent_keyboard(thread)
            .map(|kb| kb.modifiers())
            .unwrap_or_default();
        let serial = self.next_serial();
        self.agent_input.record_serial(serial, thread);
        if let Some(client) = self.clients.get_mut(&client_id) {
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
    pub(super) fn ensure_agent_keyboard_focus(&mut self, thread: &str, client_id: ClientId, surface: SurfaceId) {
        let modifiers = self
            .ensure_agent_keyboard(thread)
            .map(|kb| kb.modifiers())
            .unwrap_or_default();
        self.ensure_agent_keyboard_focus_with(thread, client_id, surface, None, modifiers);
    }

    /// As [`Self::ensure_agent_keyboard_focus`], with the keymap the keys
    /// will be read in: the person's (`None`), or a thread's virtual
    /// keyboard's. Sends the client that keymap first when it has another.
    pub(super) fn ensure_agent_keyboard_focus_with(
        &mut self,
        thread: &str,
        client_id: ClientId,
        surface: SurfaceId,
        keymap: Option<&Arc<SealedKeymap>>,
        modifiers: Modifiers,
    ) {
        let Some(object) = self.surfaces.get(&surface).map(|s| s.object) else {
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
            if let Some(client) = self.clients.get_mut(&client_id) {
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
            if let Some(client) = self.clients.get_mut(&client_id) {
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

    pub(super) fn send_keyboard_modifiers(&mut self, client_id: ClientId, serial: u32, modifiers: Modifiers) {
        for keyboard in self.objects_of(client_id, true) {
            if let Some(client) = self.clients.get_mut(&client_id) {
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

    pub(super) fn ensure_agent_keyboard(&mut self, thread: &str) -> Option<&mut Keyboard> {
        let layout = self.seat.input.layout.clone();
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

    /// Overrides the human-input hold quiet period (for tests).
    pub fn set_human_hold_duration(&mut self, duration: Duration) {
        self.agent_input.human_hold_duration = duration;
    }

    /// Gives every client with a window titled `title` the peer process ID
    /// `pid` (for tests: in-process test clients all share the test's own
    /// PID, which Fulcrum groups by connection instead).
    pub fn set_peer_pid_of_window(&mut self, title: &str, pid: u32) {
        let clients: Vec<ClientId> = self
            .windows
            .iter()
            .filter(|w| self.xdg.get(&w.surface).is_some_and(|xdg| xdg.toplevel.title == title))
            .filter_map(|w| self.surfaces.get(&w.surface).map(|s| s.client))
            .collect();
        for id in clients {
            if let Some(client) = self.clients.get_mut(&id) {
                client.pid = Some(pid);
            }
        }
    }
}

/// Subtracts `cover` from `piece`, appending up to four non-overlapping
/// remaining sub-rectangles to `out`.
pub(super) fn subtract_rect(piece: Rect, cover: Rect, out: &mut Vec<Rect>) {
    let inter = piece.intersection(&cover);
    if inter.is_empty() {
        out.push(piece);
        return;
    }
    let px2 = piece.x.saturating_add(piece.width);
    let py2 = piece.y.saturating_add(piece.height);
    let ix2 = inter.x.saturating_add(inter.width);
    let iy2 = inter.y.saturating_add(inter.height);
    if inter.y > piece.y {
        out.push(Rect::new(piece.x, piece.y, piece.width, inter.y - piece.y));
    }
    if iy2 < py2 {
        out.push(Rect::new(piece.x, iy2, piece.width, py2 - iy2));
    }
    if inter.x > piece.x {
        out.push(Rect::new(piece.x, inter.y, inter.x - piece.x, inter.height));
    }
    if ix2 < px2 {
        out.push(Rect::new(ix2, inter.y, px2 - ix2, inter.height));
    }
}
