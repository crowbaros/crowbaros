use crate::{State, geometry::Rect, model::ids::SurfaceId};

impl State {
    /// The surface under a point of the desktop, and where its corner is:
    /// the shell's overlay and top layers, then popups and windows from the
    /// top down, then its bottom and background layers. A surface's input
    /// region decides which of its points count.
    pub(crate) fn surface_under(&self, x: f64, y: f64) -> Option<(SurfaceId, (f64, f64))> {
        use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_shell_v1::layer;
        let point = (x.floor() as i32, y.floor() as i32);
        // While locked, restrict pointer hit-testing to the lock screen layer.
        if self.locked() {
            let hit = self.layers.iter().rev().find_map(|surface| {
                (surface.mapped && self.is_lock_screen(surface.surface))
                    .then(|| self.tree_hit(surface.surface, (surface.rect.x, surface.rect.y), point, 0))
                    .flatten()
            })?;
            return Some((hit.0, (f64::from(hit.1.0), f64::from(hit.1.1))));
        }
        let layers = |kinds: [u32; 2]| {
            kinds.into_iter().find_map(|kind| {
                self.layers
                    .iter()
                    .rev()
                    .filter(|surface| surface.mapped && surface.layer() == kind)
                    .find_map(|surface| self.tree_hit(surface.surface, (surface.rect.x, surface.rect.y), point, 0))
            })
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
            self.popups.iter().rev().find_map(|popup| {
                if !self.xdg_surface(*popup).is_some_and(|xdg| xdg.mapped) || !of(self.toplevel_of(*popup)) {
                    return None;
                }
                let corner = self.xdg_location(*popup, 0)?;
                let geometry = self.window_geometry(*popup);
                self.tree_hit(*popup, (corner.0 - geometry.x, corner.1 - geometry.y), point, 0)
            })
        };
        let windows_hit = |windows: &[&crate::model::windows::Window]| {
            windows.iter().rev().find_map(|window| {
                let geometry = self.window_geometry(window.surface);
                let origin = (window.location.0 - geometry.x, window.location.1 - geometry.y);
                self.tree_hit(window.surface, origin, point, 0)
            })
        };
        let among = |windows: &[&crate::model::windows::Window], toplevel: Option<SurfaceId>| {
            windows.iter().any(|window| Some(window.surface) == toplevel)
        };
        let hit = popup_hit(&|toplevel| toplevel.is_none())
            .or_else(|| layers([layer::OVERLAY, layer::OVERLAY]))
            .or_else(|| popup_hit(&|toplevel| among(above, toplevel)))
            .or_else(|| windows_hit(above))
            .or_else(|| layers([layer::TOP, layer::TOP]))
            .or_else(|| popup_hit(&|toplevel| among(below, toplevel)))
            .or_else(|| windows_hit(below))
            .or_else(|| layers([layer::BOTTOM, layer::BACKGROUND]))?;
        Some((hit.0, (f64::from(hit.1.0), f64::from(hit.1.1))))
    }

    /// The surface of a tree at a point, topmost first, with its corner.
    pub(crate) fn tree_hit(
        &self,
        id: SurfaceId,
        origin: (i32, i32),
        point: (i32, i32),
        depth: usize,
    ) -> Option<(SurfaceId, (i32, i32))> {
        let surface = self.surface(id)?;
        surface.current.content.as_ref()?;
        for member in surface.stack.iter().rev() {
            if *member == id {
                let (width, height) = surface.current.size();
                let local = (point.0 - origin.0, point.1 - origin.1);
                let inside = local.0 >= 0 && local.1 >= 0 && local.0 < width && local.1 < height;
                let accepts = surface
                    .current
                    .input
                    .as_ref()
                    .is_none_or(|region| region.contains(local.0, local.1));
                if inside && accepts {
                    return Some((id, origin));
                }
            } else if depth < crate::surface::MAX_SUBSURFACE_DEPTH
                && let Some(child) = self.surface(*member)
            {
                let at = (origin.0 + child.position.0, origin.1 + child.position.1);
                if let Some(hit) = self.tree_hit(*member, at, point, depth + 1) {
                    return Some(hit);
                }
            }
        }
        None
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
