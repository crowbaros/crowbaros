//! `zwlr_foreign_toplevel_manager_v1` on a thread's Wayland socket (#541,
//! ADR 0059).
//!
//! A second list of the windows a thread may see, beside
//! `ext_foreign_toplevel_list_v1`, for the tools written for it. It lists the
//! same windows, kept in step by the same reconcile (`capture.rs`). Its
//! `activate` gives the window the thread's Agent's keyboard, through the
//! same op as `crowbar_agent_ops_v1.give_keyboard`, and never moves the
//! person's. A handle shows `activated` while its window has the thread's
//! Agent's keyboard. Every other request (maximize, minimize, fullscreen,
//! close, and the rectangle) is dropped: arranging is the `crowbar`
//! command's (ADR 0057). No request can be refused aloud, so a refused
//! `activate` is dropped too.

use std::{borrow::Cow, collections::HashMap};

use fulcrum_wire::{
    NewId,
    protocol::{
        wayland::wl_display,
        wlr_foreign_toplevel_management_unstable_v1::{
            zwlr_foreign_toplevel_handle_v1, zwlr_foreign_toplevel_manager_v1,
        },
    },
};

use crate::{
    State,
    capture::WindowVisMeta,
    client::{ClientId, ObjectKind, ProtocolError},
    control::window_id,
    limits::CLIENT_TOPLEVEL_LISTS,
    surface::SurfaceId,
};

pub(crate) const WLR_TOPLEVEL_MANAGER_VERSION: u32 = 3;

pub(crate) type WlrManagerId = u64;
pub(crate) type WlrHandleId = u64;

struct Manager {
    client: ClientId,
    object: u32,
    version: u32,
    thread_socket: u64,
    /// The handle for each window this manager lists. `None` remembers that
    /// the client destroyed a live handle while its window stayed in sight,
    /// so the window is not announced again until it leaves and comes back,
    /// as for `ext_foreign_toplevel_list_v1`.
    handles: HashMap<SurfaceId, Option<WlrHandleId>>,
}

struct Handle {
    manager: WlrManagerId,
    client: ClientId,
    object: u32,
    thread_socket: u64,
    surface: SurfaceId,
    closed: bool,
    title: String,
    app_id: String,
    activated: bool,
}

#[derive(Default)]
pub(crate) struct WlrToplevels {
    managers: HashMap<WlrManagerId, Manager>,
    handles: HashMap<WlrHandleId, Handle>,
    next_id: u64,
}

impl WlrToplevels {
    pub(crate) fn is_empty(&self) -> bool {
        self.managers.is_empty() && self.handles.values().all(|h| h.closed)
    }

    fn next(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }
}

impl State {
    /// Checks the client's limit before a manager is bound.
    pub(crate) fn prepare_wlr_toplevel_manager(
        &mut self,
        client_id: ClientId,
        registry: u32,
    ) -> Result<WlrManagerId, ProtocolError> {
        let held = self
            .wlr_toplevels
            .managers
            .values()
            .filter(|m| m.client == client_id)
            .count();
        if held >= CLIENT_TOPLEVEL_LISTS {
            return Err(ProtocolError {
                object: registry,
                code: wl_display::error::NO_MEMORY,
                message: format!("client holds {CLIENT_TOPLEVEL_LISTS} toplevel managers"),
            });
        }
        if self
            .clients
            .get(&client_id)
            .and_then(|c| c.identity.thread_socket())
            .is_none()
        {
            return Err(ProtocolError {
                object: registry,
                code: wl_display::error::INVALID_OBJECT,
                message: "a toplevel manager is for a thread's socket alone".into(),
            });
        }
        Ok(self.wlr_toplevels.next())
    }

    /// A manager was bound: it hears of every window the thread may see.
    pub(crate) fn wlr_toplevel_manager_bound(
        &mut self,
        client_id: ClientId,
        object: u32,
        version: u32,
        manager: WlrManagerId,
    ) {
        let Some(thread_socket) = self.clients.get(&client_id).and_then(|c| c.identity.thread_socket()) else {
            return;
        };
        self.wlr_toplevels.managers.insert(
            manager,
            Manager {
                client: client_id,
                object,
                version,
                thread_socket,
                handles: HashMap::new(),
            },
        );
        let meta = self.collect_visible_window_meta();
        self.reconcile_wlr_toplevel_manager(manager, &meta);
    }

    pub(crate) fn wlr_toplevel_manager_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        manager: WlrManagerId,
        request: zwlr_foreign_toplevel_manager_v1::Request,
    ) {
        let zwlr_foreign_toplevel_manager_v1::Request::Stop = request;
        self.wlr_toplevels.managers.remove(&manager);
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.send(object, zwlr_foreign_toplevel_manager_v1::Event::Finished);
            // `finished` is a destructor: the object is gone.
            client.destroy(object);
        }
    }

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
                if closed {
                    return;
                }
                let Some(thread) = self.thread_id_for_socket(thread_socket).map(str::to_string) else {
                    return;
                };
                self.give_keyboard_in_order(&thread, &window_id(surface), None);
            }
            zwlr_foreign_toplevel_handle_v1::Request::Destroy => self.forget_wlr_toplevel_handle(handle),
            // Arranging is not this protocol's on a thread's socket.
            _ => {}
        }
    }

    pub(crate) fn forget_wlr_toplevel_manager(&mut self, manager: WlrManagerId) {
        self.wlr_toplevels.managers.remove(&manager);
    }

    pub(crate) fn forget_wlr_toplevel_handle(&mut self, handle: WlrHandleId) {
        let Some(gone) = self.wlr_toplevels.handles.remove(&handle) else {
            return;
        };
        for manager in self.wlr_toplevels.managers.values_mut() {
            if manager.handles.get(&gone.surface) == Some(&Some(handle)) {
                if gone.closed {
                    manager.handles.remove(&gone.surface);
                } else {
                    manager.handles.insert(gone.surface, None);
                }
            }
        }
    }

    /// Keeps every manager in step with the windows its thread may see.
    pub(crate) fn reconcile_wlr_toplevels(&mut self, meta: &[WindowVisMeta]) {
        let managers: Vec<WlrManagerId> = self.wlr_toplevels.managers.keys().copied().collect();
        for manager in managers {
            self.reconcile_wlr_toplevel_manager(manager, meta);
        }
        // A handle outlives a manager the client stopped or destroyed, and
        // is still told when its window goes from the thread's sight.
        let orphans: Vec<(WlrHandleId, u64, SurfaceId)> = self
            .wlr_toplevels
            .handles
            .iter()
            .filter(|(_, h)| !h.closed && !self.wlr_toplevels.managers.contains_key(&h.manager))
            .map(|(&id, h)| (id, h.thread_socket, h.surface))
            .collect();
        for (handle, thread_socket, surface) in orphans {
            let visible = self.thread_id_for_socket(thread_socket).is_some_and(|thread| {
                meta.iter()
                    .find(|m| m.surface == surface)
                    .is_some_and(|m| self.thread_can_see_meta(thread, m))
            });
            if visible {
                continue;
            }
            if let Some(h) = self.wlr_toplevels.handles.get_mut(&handle) {
                h.closed = true;
                let (cid, obj) = (h.client, h.object);
                if let Some(client) = self.clients.get_mut(&cid) {
                    client.send(obj, zwlr_foreign_toplevel_handle_v1::Event::Closed);
                }
            }
        }
    }

    fn reconcile_wlr_toplevel_manager(&mut self, manager_id: WlrManagerId, meta: &[WindowVisMeta]) {
        let Some((client_id, manager_object, version, thread_socket)) = self
            .wlr_toplevels
            .managers
            .get(&manager_id)
            .map(|m| (m.client, m.object, m.version, m.thread_socket))
        else {
            return;
        };
        let Some(thread) = self.thread_id_for_socket(thread_socket).map(str::to_string) else {
            return;
        };
        let keyboard_window = self.agent_input.threads.get(&thread).and_then(|st| st.keyboard_window);
        let visible: Vec<&WindowVisMeta> = meta.iter().filter(|m| self.thread_can_see_meta(&thread, m)).collect();

        // Windows the thread can no longer see are closed.
        let gone: Vec<(SurfaceId, Option<WlrHandleId>)> = self.wlr_toplevels.managers[&manager_id]
            .handles
            .iter()
            .filter(|(surface, _)| !visible.iter().any(|m| m.surface == **surface))
            .map(|(&surface, &handle)| (surface, handle))
            .collect();
        for (surface, handle) in gone {
            if let Some(manager) = self.wlr_toplevels.managers.get_mut(&manager_id) {
                manager.handles.remove(&surface);
            }
            let Some(handle) = handle else {
                continue;
            };
            if let Some(h) = self.wlr_toplevels.handles.get_mut(&handle)
                && !h.closed
            {
                h.closed = true;
                let (cid, obj) = (h.client, h.object);
                if let Some(client) = self.clients.get_mut(&cid) {
                    client.send(obj, zwlr_foreign_toplevel_handle_v1::Event::Closed);
                }
            }
        }

        for m in visible {
            let activated = keyboard_window == Some(m.surface);
            let existing = self.wlr_toplevels.managers[&manager_id]
                .handles
                .get(&m.surface)
                .copied();
            if let Some(handle) = existing {
                // A handle the client destroyed: not announced again yet.
                let Some(handle) = handle else {
                    continue;
                };
                let Some(h) = self.wlr_toplevels.handles.get_mut(&handle) else {
                    continue;
                };
                let (title, app_id, state) = (h.title != m.title, h.app_id != m.app_id, h.activated != activated);
                if !(title || app_id || state) {
                    continue;
                }
                h.title = m.title.clone();
                h.app_id = m.app_id.clone();
                h.activated = activated;
                let (cid, obj) = (h.client, h.object);
                if let Some(client) = self.clients.get_mut(&cid) {
                    if title {
                        client.send(
                            obj,
                            zwlr_foreign_toplevel_handle_v1::Event::Title { title: m.title.clone() },
                        );
                    }
                    if app_id {
                        client.send(
                            obj,
                            zwlr_foreign_toplevel_handle_v1::Event::AppId {
                                app_id: m.app_id.clone(),
                            },
                        );
                    }
                    if state {
                        client.send(
                            obj,
                            zwlr_foreign_toplevel_handle_v1::Event::State {
                                state: state_array(activated),
                            },
                        );
                    }
                    client.send(obj, zwlr_foreign_toplevel_handle_v1::Event::Done);
                }
                continue;
            }
            let handle = self.wlr_toplevels.next();
            let object = match self.clients.get_mut(&client_id) {
                Some(client) => match client.create_server_object(
                    Cow::Borrowed(zwlr_foreign_toplevel_handle_v1::NAME),
                    Some(&zwlr_foreign_toplevel_handle_v1::INFO),
                    version,
                    ObjectKind::WlrToplevelHandle(handle),
                ) {
                    Ok(object) => object,
                    Err(_) => continue,
                },
                None => return,
            };
            self.wlr_toplevels.handles.insert(
                handle,
                Handle {
                    manager: manager_id,
                    client: client_id,
                    object,
                    thread_socket,
                    surface: m.surface,
                    closed: false,
                    title: m.title.clone(),
                    app_id: m.app_id.clone(),
                    activated,
                },
            );
            if let Some(manager) = self.wlr_toplevels.managers.get_mut(&manager_id) {
                manager.handles.insert(m.surface, Some(handle));
            }
            if let Some(client) = self.clients.get_mut(&client_id) {
                client.send(
                    manager_object,
                    zwlr_foreign_toplevel_manager_v1::Event::Toplevel {
                        toplevel: NewId(object),
                    },
                );
                client.send(
                    object,
                    zwlr_foreign_toplevel_handle_v1::Event::Title { title: m.title.clone() },
                );
                client.send(
                    object,
                    zwlr_foreign_toplevel_handle_v1::Event::AppId {
                        app_id: m.app_id.clone(),
                    },
                );
                client.send(
                    object,
                    zwlr_foreign_toplevel_handle_v1::Event::State {
                        state: state_array(activated),
                    },
                );
                client.send(object, zwlr_foreign_toplevel_handle_v1::Event::Done);
            }
        }
    }
}

/// A handle's state: `activated` while its window has the thread's Agent's
/// keyboard, and nothing else.
fn state_array(activated: bool) -> Vec<u8> {
    if activated {
        zwlr_foreign_toplevel_handle_v1::state::ACTIVATED.to_ne_bytes().to_vec()
    } else {
        Vec::new()
    }
}
