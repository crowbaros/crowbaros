use super::pixel_bytes;
use crate::{
    State,
    model::{ids::SurfaceId, surface::Role},
};

impl State {
    /// The subsurface object is gone: the surface leaves its parent, and
    /// may be given a role again.
    pub(super) fn unparent(&mut self, id: SurfaceId) {
        let Some(surface) = self.find_surface_mut(id) else {
            return;
        };
        let parent = surface.parent.take();
        surface.role = Role::None;
        surface.cached = None;
        surface.pending_position = None;
        if let Some(parent) = parent.and_then(|parent| self.find_surface_mut(parent)) {
            parent.stack.retain(|surface| *surface != id);
            if let Some(pending) = &mut parent.pending_stack {
                pending.retain(|surface| *surface != id);
            }
        }
    }

    /// A surface is destroyed, by its client or with it. Its frame
    /// callbacks are destroyed too; `tell` says whether its client is still
    /// there to hear of it.
    pub(crate) fn destroy_surface(&mut self, id: SurfaceId, tell: bool) {
        if tell {
            self.answer_unmapped_frames(id);
        }
        let root = self.root_of(id);
        let is_icon_child = root != id && (self.drag_icon() == Some(root) || self.is_visible_agent_drag_icon(root));
        let outputs = self.outputs_showing(root);
        // Clear entered outputs before `forget_xdg` unmaps so destroy never emits `wl_surface.leave`.
        if let Some(surface) = self.find_surface_mut(id) {
            surface.entered.clear();
        }
        self.forget_pointer_focus_on(id);
        self.forget_xdg(id);
        self.launches_mut().forget(id);
        self.forget_layer(id);
        self.drop_focus_from(id);
        self.unparent(id);
        for output in outputs {
            self.queue_redraw(output);
        }
        if self.cursor_surface() == Some(id) {
            self.reset_cursor();
        }
        self.forget_held(id, tell);
        self.forget_app_tree(id);
        let Some(mut surface) = self.surfaces.remove(&id) else {
            return;
        };
        self.drag_surface_destroyed(id);
        if is_icon_child {
            self.queue_redraw_all();
        }
        if let Some(client) = self.client_mut(surface.client) {
            client.pixel_bytes = client
                .pixel_bytes
                .saturating_sub(pixel_bytes(surface.current.content.as_ref()));
        }
        self.let_go(surface.current.content.take());
        if tell {
            // Content of a surface that is gone will not be shown.
            let feedback: Vec<u32> = surface
                .current
                .presentation
                .iter()
                .chain(&surface.pending.presentation)
                .chain(surface.cached.iter().flat_map(|cached| &cached.presentation))
                .copied()
                .collect();
            self.discard_feedback(surface.client, feedback);
        }
        for child in surface.stack.iter().filter(|child| **child != id) {
            if let Some(child) = self.find_surface_mut(*child) {
                child.parent = None;
            }
        }
        if tell && let Some(client) = self.client_mut(surface.client) {
            let callbacks = surface
                .current
                .frames
                .iter()
                .chain(&surface.pending.frames)
                .chain(surface.cached.iter().flat_map(|cached| &cached.frames));
            for callback in callbacks {
                client.destroy(*callback);
            }
        }
    }
}
