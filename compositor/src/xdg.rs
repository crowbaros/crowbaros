//! xdg-shell: `xdg_wm_base`, `xdg_positioner`, `xdg_surface`, `xdg_toplevel`,
//! and `xdg_popup`.
//!
//! A client makes an `xdg_surface` for a surface with no role, then gives it
//! the toplevel or popup role, and commits with no buffer. The compositor
//! answers with a configure. Once the client has acknowledged one, a commit
//! with a buffer maps the surface: a toplevel becomes a window, and a popup
//! shows next to its parent. A commit with no buffer unmaps it, and the
//! client starts again from its first commit.
//!
//! What a window may ask for (moving, resizing, maximizing, full screen) is
//! recorded here and carried out with the window manager (CrowbarOS issue
//! 78).

use std::borrow::Cow;

use fulcrum_wire::{
    ObjectId,
    protocol::xdg_decoration_unstable_v1::{
        zxdg_decoration_manager_v1 as manager, zxdg_toplevel_decoration_v1 as decoration,
    },
    protocol::xdg_shell::{xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base},
};

use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    geometry::Rect,
    model::{
        ids::{ClientId, PositionerId, SurfaceId},
        surface::Role,
        xdg::{Positioner, ProgramKnown, ToplevelRequests, XdgRole, XdgSurface},
    },
};

/// The `xdg_wm_base` version Fulcrum offers.
pub(crate) const XDG_WM_BASE_VERSION: u32 = 6;

impl State {
    pub(crate) fn decoration_manager_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        request: manager::Request,
    ) -> Result<(), ProtocolError> {
        let manager::Request::GetToplevelDecoration { id, toplevel } = request else {
            return Ok(());
        };
        let ObjectKind::Toplevel(surface) = self.clients[&client_id].objects[&toplevel.0].kind else {
            unreachable!("dispatch checks the toplevel interface")
        };
        let fail = |code, message: &str| ProtocolError {
            object,
            code,
            message: message.into(),
        };
        let Some(xdg) = self.xdg_surface(surface) else {
            return Err(fail(decoration::error::ORPHANED, "missing toplevel"));
        };
        if xdg.decoration.is_some() {
            return Err(fail(decoration::error::ALREADY_CONSTRUCTED, "duplicate decoration"));
        }
        if self
            .surface(surface)
            .is_none_or(|s| s.current.content.is_some() || s.pending.buffer.flatten().is_some())
        {
            return Err(fail(
                decoration::error::UNCONFIGURED_BUFFER,
                "decoration requested after buffer",
            ));
        }
        self.dispatching_client(client_id).create(
            id,
            Cow::Borrowed(decoration::NAME),
            Some(&decoration::INFO),
            1,
            ObjectKind::Decoration(surface),
        )?;
        let xdg = self.xdg_mut(surface);
        xdg.decoration = Some(id.0);
        xdg.client_frame = false;
        xdg.drop_frame = false;
        xdg.configure_decoration = true;
        let committed = xdg.initial_commit;
        if let Some(object) = self.surface_mut(surface).kde_client_frame {
            self.kde_server_mode(client_id, object, surface);
        }
        if committed {
            self.configure(surface);
        }
        Ok(())
    }

    pub(crate) fn decoration_request(
        &mut self,
        object: u32,
        surface: SurfaceId,
        request: decoration::Request,
    ) -> Result<(), ProtocolError> {
        let Some(xdg) = self.find_xdg_mut(surface) else {
            return Ok(());
        };
        match request {
            decoration::Request::Destroy => {
                xdg.decoration = None;
                xdg.drop_frame = true;
            }
            decoration::Request::SetMode { mode }
                if !matches!(mode, decoration::mode::CLIENT_SIDE | decoration::mode::SERVER_SIDE) =>
            {
                return Err(ProtocolError {
                    object,
                    code: decoration::error::INVALID_MODE,
                    message: "invalid decoration mode".into(),
                });
            }
            decoration::Request::SetMode { .. } | decoration::Request::UnsetMode => {
                xdg.configure_decoration = true;
                if xdg.initial_commit {
                    self.configure(surface);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn wm_base_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        version: u32,
        request: xdg_wm_base::Request,
    ) -> Result<(), ProtocolError> {
        let fail = |code, message: String| ProtocolError { object, code, message };
        match request {
            xdg_wm_base::Request::Destroy => {
                if self
                    .xdg
                    .values()
                    .any(|xdg| xdg.client == client_id && xdg.wm_base == object)
                {
                    return Err(fail(
                        xdg_wm_base::error::DEFUNCT_SURFACES,
                        "xdg_wm_base destroyed before its surfaces".into(),
                    ));
                }
                Ok(())
            }
            xdg_wm_base::Request::CreatePositioner { id } => {
                self.next_resource += 1;
                let positioner = self.next_resource;
                let client = self.dispatching_client(client_id);
                client.create(
                    id,
                    Cow::Borrowed(xdg_positioner::NAME),
                    Some(&xdg_positioner::INFO),
                    version,
                    ObjectKind::Positioner(positioner),
                )?;
                self.positioners.insert(positioner, Positioner::default());
                Ok(())
            }
            xdg_wm_base::Request::GetXdgSurface { id, surface } => {
                let surface_id = self.surface_object(client_id, surface);
                let target = &self.surfaces[&surface_id];
                if target.role != Role::None || self.xdg_surface(surface_id).is_some() {
                    return Err(fail(
                        xdg_wm_base::error::ROLE,
                        format!("wl_surface#{} already has a role", surface.0),
                    ));
                }
                if target.current.content.is_some() {
                    return Err(fail(
                        xdg_wm_base::error::INVALID_SURFACE_STATE,
                        format!("wl_surface#{} already has a buffer", surface.0),
                    ));
                }
                let client = self.dispatching_client(client_id);
                client.create(
                    id,
                    Cow::Borrowed(xdg_surface::NAME),
                    Some(&xdg_surface::INFO),
                    version,
                    ObjectKind::XdgSurface(surface_id),
                )?;
                self.xdg.insert(
                    surface_id,
                    XdgSurface {
                        client: client_id,
                        object: id.0,
                        wm_base: object,
                        role: XdgRole::None,
                        toplevel: ToplevelRequests::default(),
                        decoration: None,
                        client_frame: false,
                        drop_frame: false,
                        configure_decoration: false,
                        pending_geometry: None,
                        geometry: None,
                        sent: Vec::new(),
                        configured: false,
                        initial_commit: false,
                        sent_activated: None,
                        sent_mode: None,
                        sent_size: None,
                        mapped: false,
                        program: ProgramKnown::NotAsked,
                    },
                );
                Ok(())
            }
            xdg_wm_base::Request::Pong { .. } => Ok(()),
        }
    }

    fn surface_object(&self, client_id: ClientId, object: ObjectId) -> SurfaceId {
        match self.clients[&client_id].objects[&object.0].kind {
            ObjectKind::Surface(surface) => surface,
            _ => unreachable!("the dispatch checked the argument's interface"),
        }
    }

    pub(crate) fn positioner_request(
        &mut self,
        object: u32,
        positioner: PositionerId,
        request: xdg_positioner::Request,
    ) -> Result<(), ProtocolError> {
        let fail = |message: &str| ProtocolError {
            object,
            code: xdg_positioner::error::INVALID_INPUT,
            message: message.to_string(),
        };
        if matches!(request, xdg_positioner::Request::Destroy) {
            self.positioners.remove(&positioner);
            return Ok(());
        }
        let Some(state) = self.positioners.get_mut(&positioner) else {
            return Ok(());
        };
        match request {
            xdg_positioner::Request::Destroy => return Ok(()),
            xdg_positioner::Request::SetSize { width, height } => {
                if width <= 0 || height <= 0 {
                    return Err(fail("a positioner's size must be positive"));
                }
                state.size = Some((width, height));
            }
            xdg_positioner::Request::SetAnchorRect { x, y, width, height } => {
                if width < 0 || height < 0 {
                    return Err(fail("an anchor rectangle's size must not be negative"));
                }
                state.anchor_rect = Some(Rect::new(x, y, width, height));
            }
            xdg_positioner::Request::SetAnchor { anchor } => {
                if anchor > xdg_positioner::anchor::BOTTOM_RIGHT {
                    return Err(fail("an unknown anchor"));
                }
                state.anchor = anchor;
            }
            xdg_positioner::Request::SetGravity { gravity } => {
                if gravity > xdg_positioner::gravity::BOTTOM_RIGHT {
                    return Err(fail("an unknown gravity"));
                }
                state.gravity = gravity;
            }
            xdg_positioner::Request::SetOffset { x, y } => state.offset = (x, y),
            xdg_positioner::Request::SetConstraintAdjustment { .. }
            | xdg_positioner::Request::SetReactive
            | xdg_positioner::Request::SetParentSize { .. }
            | xdg_positioner::Request::SetParentConfigure { .. } => {}
        }
        Ok(())
    }

    pub(crate) fn xdg_surface_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        version: u32,
        surface: SurfaceId,
        request: xdg_surface::Request,
    ) -> Result<(), ProtocolError> {
        let fail = |code, message: String| ProtocolError { object, code, message };
        match request {
            xdg_surface::Request::Destroy => {
                if self.xdg_surface(surface).is_some_and(|xdg| xdg.role != XdgRole::None) {
                    return Err(fail(
                        xdg_surface::error::DEFUNCT_ROLE_OBJECT,
                        "xdg_surface destroyed before its role object".into(),
                    ));
                }
                self.xdg.remove(&surface);
                Ok(())
            }
            xdg_surface::Request::GetToplevel { id } => {
                self.give_role(surface, object)?;
                let client = self.dispatching_client(client_id);
                client.create(
                    id,
                    Cow::Borrowed(xdg_toplevel::NAME),
                    Some(&xdg_toplevel::INFO),
                    version,
                    ObjectKind::Toplevel(surface),
                )?;
                self.surface_mut(surface).role = Role::Toplevel;
                self.xdg_mut(surface).role = XdgRole::Toplevel { object: id.0 };
                self.ask_program_of(client_id);
                Ok(())
            }
            xdg_surface::Request::GetPopup { id, parent, positioner } => {
                self.give_role(surface, object)?;
                let parent = match parent {
                    Some(parent) => match self.clients[&client_id].objects[&parent.0].kind {
                        ObjectKind::XdgSurface(parent) => Some(parent),
                        _ => unreachable!("the dispatch checked the argument's interface"),
                    },
                    None => None,
                };
                let positioner = match self.clients[&client_id].objects[&positioner.0].kind {
                    ObjectKind::Positioner(positioner) => self.positioners[&positioner],
                    _ => unreachable!("the dispatch checked the argument's interface"),
                };
                let Some(at) = positioner.place() else {
                    return Err(ProtocolError {
                        object,
                        code: xdg_wm_base::error::INVALID_POSITIONER,
                        message: "a popup's positioner needs a size and an anchor rectangle".into(),
                    });
                };
                let client = self.dispatching_client(client_id);
                client.create(
                    id,
                    Cow::Borrowed(xdg_popup::NAME),
                    Some(&xdg_popup::INFO),
                    version,
                    ObjectKind::Popup(surface),
                )?;
                self.surface_mut(surface).role = Role::Popup;
                self.xdg_mut(surface).role = XdgRole::Popup {
                    object: id.0,
                    parent,
                    at,
                };
                self.popups.push(surface);
                Ok(())
            }
            xdg_surface::Request::SetWindowGeometry { x, y, width, height } => {
                if width <= 0 || height <= 0 {
                    return Err(fail(
                        xdg_surface::error::INVALID_SIZE,
                        "a window geometry's size must be positive".into(),
                    ));
                }
                self.xdg_mut(surface).pending_geometry = Some(Rect::new(x, y, width, height));
                Ok(())
            }
            xdg_surface::Request::AckConfigure { serial } => {
                let xdg = self.xdg_mut(surface);
                let Some(at) = xdg.sent.iter().position(|sent| *sent == serial) else {
                    return Err(fail(
                        xdg_surface::error::INVALID_SERIAL,
                        format!("serial {serial} was never sent"),
                    ));
                };
                xdg.sent.drain(..=at);
                xdg.configured = true;
                Ok(())
            }
        }
    }

    fn give_role(&mut self, surface: SurfaceId, object: u32) -> Result<(), ProtocolError> {
        let xdg = self.xdg_mut(surface);
        if xdg.role != XdgRole::None {
            return Err(ProtocolError {
                object,
                code: xdg_surface::error::ALREADY_CONSTRUCTED,
                message: "the xdg_surface already has a role".into(),
            });
        }
        if self.surfaces[&surface].role != Role::None {
            return Err(ProtocolError {
                object,
                code: xdg_wm_base::error::ROLE,
                message: "the surface already has a role".into(),
            });
        }
        Ok(())
    }

    pub(crate) fn toplevel_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        surface: SurfaceId,
        request: xdg_toplevel::Request,
    ) -> Result<(), ProtocolError> {
        let fail = |code, message: &str| ProtocolError {
            object,
            code,
            message: message.to_string(),
        };
        match request {
            xdg_toplevel::Request::Destroy => {
                if let Some(object) = self.xdg_surface(surface).and_then(|x| x.decoration) {
                    return Err(ProtocolError {
                        object,
                        code: decoration::error::ORPHANED,
                        message: "decoration outlived its toplevel".into(),
                    });
                }
                self.unmap_xdg(surface);
                self.forget_foreign_toplevel(surface);
                self.launches_mut().forget(surface);
                if let Some(xdg) = self.find_xdg_mut(surface) {
                    xdg.role = XdgRole::None;
                    xdg.clear_sent_configure();
                }
            }
            xdg_toplevel::Request::SetParent { parent } => {
                let parent = parent.map(|parent| match self.clients[&client_id].objects[&parent.0].kind {
                    ObjectKind::Toplevel(parent) => parent,
                    _ => unreachable!("the dispatch checked the argument's interface"),
                });
                // Ignore cyclic parents without kicking the client because xdg-foreign chains span other clients.
                if let Some(parent) = parent
                    && self.is_ancestor_or_self(surface, parent)
                {
                    if self.loop_all_of(client_id, parent, surface) {
                        return Err(fail(
                            xdg_toplevel::error::INVALID_PARENT,
                            "a toplevel would be its own ancestor",
                        ));
                    }
                    crate::log::debug!("surface {surface} would be its own ancestor; parent not set");
                    return Ok(());
                }
                let parent = parent.filter(|parent| self.xdg_surface(*parent).is_some_and(|xdg| xdg.mapped));
                self.xdg_mut(surface).toplevel.parent = parent;
                self.foreign.parent_changed(surface);
                if let Some(parent) = parent {
                    if self.xdg_surface(surface).is_some_and(|xdg| xdg.mapped) {
                        self.sync_reparented_minimized(surface, parent);
                    }
                    self.lift_children(parent);
                }
                self.queue_redraw_for_frame(surface);
            }
            xdg_toplevel::Request::SetTitle { title } => self.xdg_mut(surface).toplevel.title = title,
            xdg_toplevel::Request::SetAppId { app_id } => {
                if self.xdg[&surface].toplevel.app_id != app_id {
                    if self.xdg[&surface].mapped {
                        let icon = self.frame_icon(&app_id);
                        self.set_frame_icon(surface, icon);
                    }
                    self.xdg_mut(surface).toplevel.app_id = app_id;
                }
            }
            xdg_toplevel::Request::SetMaxSize { width, height }
            | xdg_toplevel::Request::SetMinSize { width, height }
                if width < 0 || height < 0 =>
            {
                return Err(fail(
                    xdg_toplevel::error::INVALID_SIZE,
                    "a size limit must not be negative",
                ));
            }
            xdg_toplevel::Request::SetMaxSize { width, height } => {
                self.xdg_mut(surface).toplevel.max_size = (width, height);
            }
            xdg_toplevel::Request::SetMinSize { width, height } => {
                self.xdg_mut(surface).toplevel.min_size = (width, height);
            }
            xdg_toplevel::Request::SetMaximized => {
                self.xdg_mut(surface).toplevel.maximized = true;
                if self.mode_of(surface) != crate::model::modes::Mode::Fullscreen {
                    self.set_mode(surface, crate::model::modes::Mode::Maximized);
                }
            }
            xdg_toplevel::Request::UnsetMaximized => {
                self.xdg_mut(surface).toplevel.maximized = false;
                if self.mode_of(surface) == crate::model::modes::Mode::Maximized {
                    self.set_mode(surface, crate::model::modes::Mode::Floating);
                }
            }
            xdg_toplevel::Request::SetFullscreen { output } if self.idle_art_client(client_id) => {
                let target = output
                    .and_then(|output| {
                        let object = self.client(client_id)?.objects.get(&output.0)?;
                        match object.kind {
                            ObjectKind::Output(number) => Some(number),
                            _ => None,
                        }
                    })
                    .or_else(|| self.outputs().first().map(|o| o.number));
                let xdg = self.xdg_mut(surface);
                xdg.toplevel.fullscreen = true;
                xdg.toplevel.idle_output = target;
                if xdg.mapped {
                    self.configure(surface);
                    self.update_outputs_of(surface);
                    self.queue_redraw_all();
                }
            }
            xdg_toplevel::Request::SetFullscreen { .. } => {
                self.xdg_mut(surface).toplevel.fullscreen = true;
                self.set_mode(surface, crate::model::modes::Mode::Fullscreen);
            }
            xdg_toplevel::Request::UnsetFullscreen => {
                let idle_art = self.idle_art_client(client_id);
                self.xdg_mut(surface).toplevel.fullscreen = false;
                self.xdg_mut(surface).toplevel.idle_output = None;
                if self.mode_of(surface) == crate::model::modes::Mode::Fullscreen {
                    self.set_mode(surface, crate::model::modes::Mode::Floating);
                }
                if idle_art {
                    self.update_outputs_of(surface);
                    self.queue_redraw_all();
                }
            }
            xdg_toplevel::Request::Resize { edges, .. } if edges > xdg_toplevel::resize_edge::BOTTOM_RIGHT => {
                return Err(fail(xdg_toplevel::error::INVALID_RESIZE_EDGE, "an unknown edge"));
            }
            xdg_toplevel::Request::Move { .. } => {
                if let Some(button) = self.button_held_on(surface) {
                    self.start_move(surface, button);
                }
            }
            xdg_toplevel::Request::Resize { edges, .. } => {
                if let Some(button) = self.button_held_on(surface) {
                    self.start_resize(surface, button, edges);
                }
            }
            xdg_toplevel::Request::ShowWindowMenu { .. } => {}
            xdg_toplevel::Request::SetMinimized => {
                if !self.locked() {
                    self.minimize_window(surface);
                }
            }
        }
        Ok(())
    }

    /// Whether the windows from `parent` up its parents to `surface`, the
    /// loop that making `parent` the parent of `surface` would close, are
    /// all the client's own. Windows above `surface` are not in the loop.
    fn loop_all_of(&self, client_id: ClientId, parent: SurfaceId, surface: SurfaceId) -> bool {
        self.lineage(parent)
            .take_while(|at| *at != surface)
            .all(|at| self.xdg_surface(at).is_none_or(|xdg| xdg.client == client_id))
    }

    pub(crate) fn popup_request(
        &mut self,
        object: u32,
        surface: SurfaceId,
        request: xdg_popup::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            xdg_popup::Request::Destroy => {
                let has_children = self.popups.iter().any(|popup| {
                    matches!(self.xdg_surface(*popup).map(|xdg| xdg.role), Some(XdgRole::Popup { parent: Some(parent), .. }) if parent == surface)
                });
                if has_children {
                    return Err(ProtocolError {
                        object,
                        code: xdg_wm_base::error::NOT_THE_TOPMOST_POPUP,
                        message: "a popup destroyed before the popups above it".into(),
                    });
                }
                self.unmap_xdg(surface);
                self.popups.retain(|popup| *popup != surface);
                if let Some(xdg) = self.find_xdg_mut(surface) {
                    xdg.role = XdgRole::None;
                }
            }
            xdg_popup::Request::Grab { .. } => {}
            xdg_popup::Request::Reposition { positioner, token } => {
                let client = self.xdg[&surface].client;
                let placed = match self.clients[&client].objects[&positioner.0].kind {
                    ObjectKind::Positioner(positioner) => self.positioners[&positioner].place(),
                    _ => None,
                };
                if let Some(at) = placed
                    && let Some(xdg) = self.find_xdg_mut(surface)
                    && let XdgRole::Popup { at: current, .. } = &mut xdg.role
                {
                    *current = at;
                    let (popup_object, xdg_object) = (Self::popup_object(xdg), xdg.object);
                    let serial = self.next_serial();
                    self.xdg_mut(surface).sent.push(serial);
                    if let Some(client) = self.client_mut(client) {
                        client.send(popup_object, xdg_popup::Event::Repositioned { token });
                        client.send(
                            popup_object,
                            xdg_popup::Event::Configure {
                                x: at.x,
                                y: at.y,
                                width: at.width,
                                height: at.height,
                            },
                        );
                        client.send(xdg_object, xdg_surface::Event::Configure { serial });
                    }
                }
            }
        }
        Ok(())
    }

    fn popup_object(xdg: &XdgSurface) -> u32 {
        match xdg.role {
            XdgRole::Popup { object, .. } => object,
            _ => 0,
        }
    }

    /// After a commit on a surface with an `xdg_surface`: the first commit
    /// asks for a configure, and a commit after the configure maps or unmaps.
    pub(crate) fn xdg_committed(&mut self, surface: SurfaceId) -> Result<(), ProtocolError> {
        let Some(xdg) = self.find_xdg_mut(surface) else {
            return Ok(());
        };
        let object = xdg.object;
        if xdg.role == XdgRole::None {
            return Err(ProtocolError {
                object,
                code: xdg_surface::error::NOT_CONSTRUCTED,
                message: "an xdg_surface committed before it had a role".into(),
            });
        }
        if let Some(geometry) = xdg.pending_geometry.take() {
            xdg.geometry = Some(geometry);
        }
        let has_buffer = self.surfaces[&surface].current.content.is_some();
        let xdg = self.xdg_mut(surface);
        let drop_frame = std::mem::take(&mut xdg.drop_frame);
        if drop_frame {
            xdg.client_frame = true;
        }
        if !xdg.initial_commit {
            if has_buffer {
                return Err(ProtocolError {
                    object,
                    code: xdg_surface::error::UNCONFIGURED_BUFFER,
                    message: "a buffer was committed before the first configure".into(),
                });
            }
            xdg.initial_commit = true;
            self.note_window_the_person_opens(surface);
            self.configure(surface);
            return Ok(());
        }
        if !xdg.configured {
            if has_buffer {
                return Err(ProtocolError {
                    object,
                    code: xdg_surface::error::UNCONFIGURED_BUFFER,
                    message: "a buffer was committed before a configure was acknowledged".into(),
                });
            }
            return Ok(());
        }
        let mapped = xdg.mapped;
        if drop_frame && mapped && has_buffer {
            self.fit_moved_window(surface);
            self.queue_redraw_for(surface);
        }
        self.anchor_resized(surface);
        match (has_buffer, mapped) {
            (true, false) => self.map_xdg(surface),
            (false, true) => {
                self.unmap_xdg(surface);
                // An unmapped surface starts again from its first commit.
                let xdg = self.xdg_mut(surface);
                xdg.initial_commit = false;
                xdg.configured = false;
            }
            _ => {}
        }
        Ok(())
    }

    /// The xdg surfaces of a client that is gone, or a surface destroyed:
    /// their windows and popups go, and child popups are told they are done.
    pub(crate) fn forget_xdg(&mut self, surface: SurfaceId) {
        self.unmap_xdg(surface);
        self.forget_foreign_toplevel(surface);
        self.popups.retain(|popup| *popup != surface);
        self.xdg.remove(&surface);
        self.forget_popups_of(surface);
    }

    /// A layer surface takes a popup made with no parent as its own.
    pub(crate) fn adopt_popup(&mut self, popup: SurfaceId, layer: SurfaceId) {
        if let Some(xdg) = self.find_xdg_mut(popup)
            && let XdgRole::Popup { parent, .. } = &mut xdg.role
            && parent.is_none()
        {
            *parent = Some(layer);
        }
    }

    /// The popups whose parent is gone are told they are done.
    pub(crate) fn forget_popups_of(&mut self, parent_surface: SurfaceId) {
        let children: Vec<SurfaceId> = self
            .popups
            .iter()
            .copied()
            .filter(|popup| {
                matches!(self.xdg_surface(*popup).map(|xdg| xdg.role),
                    Some(XdgRole::Popup { parent: Some(parent), .. }) if parent == parent_surface)
            })
            .collect();
        for child in children {
            let xdg = &self.xdg[&child];
            let (client, object) = (xdg.client, Self::popup_object(xdg));
            if let Some(client) = self.client_mut(client) {
                client.send(object, xdg_popup::Event::PopupDone);
            }
            self.unmap_xdg(child);
        }
    }

    /// What each window is, bottom to top: for the tests, and for the shell
    /// once it can ask.
    #[cfg(any(test, feature = "test-support"))]
    pub fn window_requests(&self) -> Vec<ToplevelRequests> {
        self.window_stack()
            .iter()
            .filter_map(|window| self.xdg_surface(window.surface))
            .map(|xdg| xdg.toplevel.clone())
            .collect()
    }
}
