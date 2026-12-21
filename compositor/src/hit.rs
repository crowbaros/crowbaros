use crate::{
    State,
    geometry::{Rect, TreePlacement},
    model::ids::SurfaceId,
};

use crate::model::{
    frame::{self, Part},
    layer::LayerSurface,
    surface::Role,
};

enum Hit {
    Surface(SurfaceId, (i32, i32)),
    Frame(SurfaceId, Part),
}

impl From<(SurfaceId, (i32, i32))> for Hit {
    fn from((surface, origin): (SurfaceId, (i32, i32))) -> Self {
        Self::Surface(surface, origin)
    }
}

impl State {
    /// The surface under a point of the desktop, and where its corner is:
    /// the shell's overlay and top layers, then popups and windows from the
    /// top down, then its bottom and background layers. A surface's input
    /// region decides which of its points count.
    pub(crate) fn surface_under(&self, x: f64, y: f64) -> Option<(SurfaceId, (f64, f64))> {
        match self.desktop_hit(x, y)? {
            Hit::Surface(surface, (x, y)) => Some((surface, (f64::from(x), f64::from(y)))),
            Hit::Frame(..) => None,
        }
    }

    pub(crate) fn frame_under_pointer(&self) -> Option<(SurfaceId, Part)> {
        if self.locked() || self.ask_takes_pointer() || self.dragging() || self.any_button_held() {
            return None;
        }
        let (x, y) = self.pointer_at();
        match self.desktop_hit(x, y)? {
            Hit::Frame(surface, part) => {
                if let Some(crate::model::grabs::Grab::Control {
                    window, part: pressed, ..
                }) = self.pointer_grab()
                    && (window, pressed) != (surface, part)
                {
                    return None;
                }
                Some((surface, part))
            }
            Hit::Surface(..) => None,
        }
    }

    /// Whether `(x, y)` lies over bare desktop space: no hit, or a
    /// `BACKGROUND` / `BOTTOM` layer surface. Never true while locked or
    /// over a window, frame, popup, `TOP` layer, or `OVERLAY` layer.
    pub(crate) fn is_bare_desktop(&self, x: f64, y: f64) -> bool {
        use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_shell_v1::layer;
        if self.locked() {
            return false;
        }
        match self.desktop_hit(x, y) {
            None => true,
            Some(Hit::Frame(..)) => false,
            Some(Hit::Surface(surface, _)) => {
                let root = self.root_of(surface);
                self.layer_of(root)
                    .is_some_and(|l| matches!(l.layer(), layer::BACKGROUND | layer::BOTTOM))
            }
        }
    }

    fn desktop_hit(&self, x: f64, y: f64) -> Option<Hit> {
        use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_shell_v1::layer;
        let point = (x.floor() as i32, y.floor() as i32);
        // While locked, restrict pointer hit-testing to the lock screen layer.
        if self.locked() {
            let hit = self.layers.iter().rev().find_map(|surface| {
                (surface.mapped && self.is_lock_screen(surface.surface))
                    .then(|| self.layer_hit(surface, (x, y)))
                    .flatten()
            })?;
            return Some(hit.into());
        }
        let layers = |kinds: [u32; 2]| {
            kinds
                .into_iter()
                .find_map(|kind| {
                    self.layers
                        .iter()
                        .rev()
                        .filter(|surface| surface.layer() == kind && self.layer_is_shown(surface))
                        .find_map(|surface| self.layer_hit(surface, (x, y)))
                })
                .map(Hit::from)
        };
        // Keep hit-testing stacking synced with `scene.rs`: fullscreen windows and above sit over TOP layers with their popups.
        let on_point = self
            .outputs()
            .iter()
            .find(|output| output.rect().contains(point.0, point.1))
            .map_or(self.workspace(), |output| self.workspace_on_output(output.number));
        let showing: Vec<&crate::model::windows::Window> = self
            .window_stack()
            .iter()
            .filter(|window| window.workspace == on_point && !window.minimized)
            .collect();
        let split = showing
            .iter()
            .rposition(|window| window.mode == crate::model::modes::Mode::Fullscreen)
            .unwrap_or(showing.len());
        let (below, above) = showing.split_at(split);
        let popup_hit = |of: &dyn Fn(Option<SurfaceId>) -> bool| {
            self.popups
                .iter()
                .rev()
                .find_map(|popup| {
                    if !self.xdg_surface(*popup).is_some_and(|xdg| xdg.mapped) || !of(self.toplevel_of(*popup)) {
                        return None;
                    }
                    let corner = self.xdg_location(*popup, 0)?;
                    let geometry = self.window_geometry(*popup);
                    self.tree_hit(*popup, (corner.0 - geometry.x, corner.1 - geometry.y), point, 0)
                })
                .map(Hit::from)
        };
        let windows_hit = |windows: &[&crate::model::windows::Window]| {
            windows.iter().rev().find_map(|window| {
                let tile = window.tile();
                let part = frame::hit(
                    tile.unwrap_or_else(|| self.window_rect(window)),
                    self.bar_height(window.surface),
                    window.mode,
                    point,
                );
                if let Some(part) = part.filter(|p| !matches!(p, Part::Resize(_))) {
                    return Some(Hit::Frame(window.surface, part));
                }
                if tile.is_none_or(|r| r.contains(point.0, point.1))
                    && let Some(hit) = self.tree_hit(window.surface, self.window_origin(window), point, 0)
                {
                    return Some(hit.into());
                }
                if tile.is_some()
                    && part.is_some()
                    && windows.iter().any(|other| {
                        other.mode != window.mode
                            && other.tile().is_some_and(|bounds| {
                                frame::outer(bounds, self.bar_height(other.surface)).contains(point.0, point.1)
                                    && (point.1 < bounds.y
                                        || self
                                            .tree_hit(other.surface, self.window_origin(other), point, 0)
                                            .is_some())
                            })
                    })
                {
                    return None;
                }
                part.map(|part| Hit::Frame(window.surface, part))
            })
        };
        let among = |windows: &[&crate::model::windows::Window], toplevel: Option<SurfaceId>| {
            windows.iter().any(|window| Some(window.surface) == toplevel)
        };
        popup_hit(&|toplevel| toplevel.is_none())
            .or_else(|| layers([layer::OVERLAY, layer::OVERLAY]))
            .or_else(|| popup_hit(&|toplevel| among(above, toplevel)))
            .or_else(|| windows_hit(above))
            .or_else(|| layers([layer::TOP, layer::TOP]))
            .or_else(|| popup_hit(&|toplevel| among(below, toplevel)))
            .or_else(|| windows_hit(below))
            .or_else(|| layers([layer::BOTTOM, layer::BACKGROUND]))
    }

    fn layer_hit(&self, layer: &LayerSurface, point: (f64, f64)) -> Option<(SurfaceId, (i32, i32))> {
        let placement = self.layer_placement(layer, (layer.rect.x, layer.rect.y));
        self.placed_tree_hit(layer.surface, placement, point, 0)
    }

    /// The surface of a tree at a point, topmost first, with its corner.
    pub(crate) fn tree_hit(
        &self,
        id: SurfaceId,
        origin: (i32, i32),
        point: (i32, i32),
        depth: usize,
    ) -> Option<(SurfaceId, (i32, i32))> {
        self.placed_tree_hit(
            id,
            TreePlacement::new(origin),
            (f64::from(point.0), f64::from(point.1)),
            depth,
        )
    }

    fn placed_tree_hit(
        &self,
        id: SurfaceId,
        placement: TreePlacement,
        point: (f64, f64),
        depth: usize,
    ) -> Option<(SurfaceId, (i32, i32))> {
        let surface = self.surface(id)?;
        surface.current.content.as_ref()?;
        for member in surface.stack.iter().rev() {
            if *member == id {
                let size = surface.current.size();
                let rect = placement.rect(size);
                if !rect.contains(point.0.floor() as i32, point.1.floor() as i32) {
                    continue;
                }
                let local = rect.source_point(size, (point.0 - f64::from(rect.x), point.1 - f64::from(rect.y)));
                if surface
                    .current
                    .input
                    .as_ref()
                    .is_none_or(|region| region.contains(local.0.floor() as i32, local.1.floor() as i32))
                {
                    return Some((id, (rect.x, rect.y)));
                }
            } else if depth < crate::surface::MAX_SUBSURFACE_DEPTH
                && let Some(child) = self.surface(*member)
                && let Some(hit) = self.placed_tree_hit(*member, placement.child(child.position), point, depth + 1)
            {
                return Some(hit);
            }
        }
        None
    }

    pub(crate) fn surface_local_at(&self, id: SurfaceId, origin: (f64, f64), point: (f64, f64)) -> (f64, f64) {
        let local = (point.0 - origin.0, point.1 - origin.1);
        let Some(surface) = self.surface(id) else { return local };
        if !matches!(surface.role, Role::Layer | Role::Subsurface) {
            return local;
        }
        let root = self.root_of(id);
        let Some(layer) = self.layer_of(root).filter(|layer| layer.pending_resize.is_some()) else {
            return local;
        };
        let mut placement = self.layer_placement(layer, (layer.rect.x, layer.rect.y));
        let mut at = id;
        while at != root {
            let Some(child) = self.surface(at) else { return local };
            placement = placement.child(child.position);
            let Some(parent) = child.parent else { return local };
            at = parent;
        }
        let size = surface.current.size();
        placement.rect(size).source_point(size, local)
    }

    /// Returns the topmost mapped window on `workspace` whose surface tree (or
    /// mapped popup) hits `point`, matching `logical_scene` stacking order.
    pub(crate) fn topmost_window_on_workspace_at(&self, workspace: u32, point: (i32, i32)) -> Option<SurfaceId> {
        let on_ws: Vec<&crate::model::windows::Window> = self
            .windows
            .iter()
            .filter(|w| w.workspace == workspace && !w.minimized)
            .collect();
        for window in on_ws.iter().rev() {
            for popup in self.popups.iter().rev() {
                if !self.xdg_surface(*popup).is_some_and(|xdg| xdg.mapped)
                    || self.toplevel_of(*popup) != Some(window.surface)
                {
                    continue;
                }
                if let Some(corner) = self.xdg_location_any_workspace(*popup, 0) {
                    let geometry = self.window_geometry(*popup);
                    if self
                        .tree_hit(*popup, (corner.0 - geometry.x, corner.1 - geometry.y), point, 0)
                        .is_some()
                    {
                        return Some(window.surface);
                    }
                }
            }
            if window.tile().is_some_and(|r| !r.contains(point.0, point.1)) {
                continue;
            }
            let origin = self.window_origin(window);
            if self.tree_hit(window.surface, origin, point, 0).is_some() {
                return Some(window.surface);
            }
        }
        None
    }

    /// Resolves `(x, y)` in window-local logical coordinates to the hit surface
    /// within `window`'s popups or surface tree, returning `(surface, surface_desktop_origin, (sx, sy))`.
    pub(crate) fn hit_window_local(
        &self,
        window: SurfaceId,
        rect: Rect,
        local: (i32, i32),
    ) -> (SurfaceId, (i32, i32), (f64, f64)) {
        let desktop = (rect.x + local.0, rect.y + local.1);
        for popup in self.popups.iter().rev() {
            if !self.xdg_surface(*popup).is_some_and(|xdg| xdg.mapped) || self.toplevel_of(*popup) != Some(window) {
                continue;
            }
            if let Some(corner) = self.xdg_location_any_workspace(*popup, 0) {
                let geometry = self.window_geometry(*popup);
                let pop_origin = (corner.0 - geometry.x, corner.1 - geometry.y);
                if let Some((hit, hit_origin)) = self.tree_hit(*popup, pop_origin, desktop, 0) {
                    return (
                        hit,
                        hit_origin,
                        (f64::from(desktop.0 - hit_origin.0), f64::from(desktop.1 - hit_origin.1)),
                    );
                }
            }
        }
        let Some(win) = self.windows.iter().find(|w| w.surface == window) else {
            return (window, (rect.x, rect.y), (f64::from(local.0), f64::from(local.1)));
        };
        let origin = self.window_origin(win);
        if let Some((hit, hit_origin)) = self.tree_hit(window, origin, desktop, 0) {
            return (
                hit,
                hit_origin,
                (f64::from(desktop.0 - hit_origin.0), f64::from(desktop.1 - hit_origin.1)),
            );
        }
        (
            window,
            origin,
            (f64::from(desktop.0 - origin.0), f64::from(desktop.1 - origin.1)),
        )
    }
}
