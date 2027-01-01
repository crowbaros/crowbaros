use std::borrow::Cow;

use fulcrum_wire::protocol::wayland::{wl_subcompositor, wl_subsurface};

use super::MAX_SUBSURFACE_DEPTH;
use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    model::{
        ids::{ClientId, SurfaceId},
        surface::Role,
    },
};

impl State {
    pub(crate) fn subcompositor_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        request: wl_subcompositor::Request,
    ) -> Result<(), ProtocolError> {
        let wl_subcompositor::Request::GetSubsurface { id, surface, parent } = request else {
            return Ok(());
        };
        let fail = |code, message: String| ProtocolError { object, code, message };
        let child = self.checked_surface(client_id, surface);
        let parent = self.checked_surface(client_id, parent);
        if self.surfaces[&child].role != Role::None {
            return Err(fail(
                wl_subcompositor::error::BAD_SURFACE,
                format!("wl_surface#{} already has a role", surface.0),
            ));
        }
        let mut depth = 0;
        let mut at = Some(parent);
        while let Some(ancestor) = at {
            if ancestor == child {
                return Err(fail(
                    wl_subcompositor::error::BAD_PARENT,
                    format!("wl_surface#{} is its own ancestor", surface.0),
                ));
            }
            depth += 1;
            at = self.surface(ancestor).and_then(|surface| surface.parent);
        }
        if depth >= MAX_SUBSURFACE_DEPTH {
            return Err(fail(
                wl_subcompositor::error::BAD_PARENT,
                format!("subsurfaces nested deeper than {MAX_SUBSURFACE_DEPTH}"),
            ));
        }
        let client = self.dispatching_client(client_id);
        client.create(
            id,
            Cow::Borrowed(wl_subsurface::NAME),
            Some(&wl_subsurface::INFO),
            1,
            ObjectKind::Subsurface(child),
        )?;
        let child_surface = self.surface_mut(child);
        child_surface.role = Role::Subsurface;
        child_surface.parent = Some(parent);
        child_surface.sync = true;
        child_surface.position = (0, 0);
        // A new subsurface is the top of its parent's stack, at once.
        let parent_surface = self.surface_mut(parent);
        parent_surface.stack.push(child);
        if let Some(pending) = &mut parent_surface.pending_stack {
            pending.push(child);
        }
        Ok(())
    }

    pub(crate) fn subsurface_request(
        &mut self,
        object: u32,
        id: SurfaceId,
        request: wl_subsurface::Request,
        client_id: ClientId,
    ) -> Result<(), ProtocolError> {
        let Some(parent) = self.surface(id).and_then(|surface| surface.parent) else {
            // A subsurface whose parent is gone is inert.
            if matches!(request, wl_subsurface::Request::Destroy) {
                self.unparent(id);
            }
            return Ok(());
        };
        match request {
            wl_subsurface::Request::Destroy => {
                self.answer_unmapped_frames(id);
                self.unparent(id);
                self.drag_surface_unmapped(id);
                let root = self.root_of(parent);
                if self.drag_icon() == Some(root) || self.is_visible_agent_drag_icon(root) {
                    self.queue_redraw_all();
                }
            }
            wl_subsurface::Request::SetPosition { x, y } => {
                self.surface_mut(id).pending_position = Some((x, y));
            }
            wl_subsurface::Request::PlaceAbove { sibling } | wl_subsurface::Request::PlaceBelow { sibling } => {
                let above = matches!(request, wl_subsurface::Request::PlaceAbove { .. });
                let sibling_id = self.checked_surface(client_id, sibling);
                let Some(parent_surface) = self.surface(parent) else {
                    return Ok(());
                };
                let mut stack = parent_surface
                    .pending_stack
                    .clone()
                    .unwrap_or_else(|| parent_surface.stack.clone());
                if sibling_id == id || !stack.contains(&sibling_id) {
                    return Err(ProtocolError {
                        object,
                        code: wl_subsurface::error::BAD_SURFACE,
                        message: format!("wl_surface#{} is not a sibling or the parent", sibling.0),
                    });
                }
                stack.retain(|surface| *surface != id);
                if let Some(at) = stack.iter().position(|surface| *surface == sibling_id) {
                    stack.insert(if above { at + 1 } else { at }, id);
                }
                self.surface_mut(parent).pending_stack = Some(stack);
            }
            wl_subsurface::Request::SetSync => self.surface_mut(id).sync = true,
            wl_subsurface::Request::SetDesync => {
                self.surface_mut(id).sync = false;
                if !self.is_synchronized(id)
                    && let Some(held) = self.surface_mut(id).cached.take()
                    && self.apply_cached(id, held)?
                {
                    let root = self.root_of(id);
                    if self.drag_icon() == Some(root) || self.is_visible_agent_drag_icon(root) {
                        self.queue_redraw_all();
                    }
                }
            }
        }
        Ok(())
    }
}
