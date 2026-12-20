use crate::{State, geometry::Rect, model::ids::SurfaceId};

type LayerTreeScale = (i32, i32, i32, i32);

#[derive(Clone, Copy)]
struct LayerTreeTransform {
    source_at: (i32, i32),
    root_origin: (i32, i32),
    scale: Option<LayerTreeScale>,
}

use crate::model::frame::{self, Part};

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
    pub(crate) fn layer_tree_scale(&self, id: SurfaceId) -> Option<LayerTreeScale> {
        let root = self.root_of(id);
        let layer = self.layer_of(root)?;
        if !layer.awaiting_commit {
            return None;
        }
        let (source_width, source_height) = self.surface(root)?.current.size();
        let (target_width, target_height) = (layer.rect.width, layer.rect.height);
        (source_width > 0 && source_height > 0 && (source_width, source_height) != (target_width, target_height))
            .then_some((target_width, source_width, target_height, source_height))
    }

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
                    .then(|| {
                        self.tree_hit_scaled(
                            surface.surface,
                            (surface.rect.x, surface.rect.y),
                            point,
                            0,
                            LayerTreeTransform {
                                source_at: (0, 0),
                                root_origin: (surface.rect.x, surface.rect.y),
                                scale: self.layer_tree_scale(surface.surface),
                            },
                        )
                    })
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
                        .find_map(|surface| {
                            self.tree_hit_scaled(
                                surface.surface,
                                (surface.rect.x, surface.rect.y),
                                point,
                                0,
                                LayerTreeTransform {
                                    source_at: (0, 0),
                                    root_origin: (surface.rect.x, surface.rect.y),
                                    scale: self.layer_tree_scale(surface.surface),
                                },
                            )
                        })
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

    /// The surface of a tree at a point, topmost first, with its corner.
    pub(crate) fn tree_hit(
        &self,
        id: SurfaceId,
        origin: (i32, i32),
        point: (i32, i32),
        depth: usize,
    ) -> Option<(SurfaceId, (i32, i32))> {
        self.tree_hit_scaled(
            id,
            origin,
            point,
            depth,
            LayerTreeTransform {
                source_at: (0, 0),
                root_origin: origin,
                scale: None,
            },
        )
    }

    fn tree_hit_scaled(
        &self,
        id: SurfaceId,
        origin: (i32, i32),
        point: (i32, i32),
        depth: usize,
        transform: LayerTreeTransform,
    ) -> Option<(SurfaceId, (i32, i32))> {
        let surface = self.surface(id)?;
        surface.current.content.as_ref()?;
        for member in surface.stack.iter().rev() {
            if *member == id {
                let (width, height) = surface.current.size();
                let local = (point.0 - origin.0, point.1 - origin.1);
                let (shown_width, shown_height) = transform.scale.map_or((width, height), |scale| {
                    let (_, width) = scale_layer_span(transform.source_at.0, width, scale.0, scale.1);
                    let (_, height) = scale_layer_span(transform.source_at.1, height, scale.2, scale.3);
                    (width, height)
                });
                let inside = local.0 >= 0 && local.1 >= 0 && local.0 < shown_width && local.1 < shown_height;
                let source_local = transform.scale.map_or(local, |scale| {
                    (
                        unscale_layer_dimension(local.0, scale.0, scale.1),
                        unscale_layer_dimension(local.1, scale.2, scale.3),
                    )
                });
                let accepts = surface
                    .current
                    .input
                    .as_ref()
                    .is_none_or(|region| region.contains(source_local.0, source_local.1));
                if inside && accepts {
                    return Some((id, origin));
                }
            } else if depth < crate::surface::MAX_SUBSURFACE_DEPTH
                && let Some(child) = self.surface(*member)
            {
                let child_source_at = (
                    transform.source_at.0.saturating_add(child.position.0),
                    transform.source_at.1.saturating_add(child.position.1),
                );
                let at = (
                    transform
                        .scale
                        .map_or(origin.0.saturating_add(child.position.0), |scale| {
                            transform.root_origin.0.saturating_add(scale_layer_dimension(
                                child_source_at.0,
                                scale.0,
                                scale.1,
                            ))
                        }),
                    transform
                        .scale
                        .map_or(origin.1.saturating_add(child.position.1), |scale| {
                            transform.root_origin.1.saturating_add(scale_layer_dimension(
                                child_source_at.1,
                                scale.2,
                                scale.3,
                            ))
                        }),
                );
                if let Some(hit) = self.tree_hit_scaled(
                    *member,
                    at,
                    point,
                    depth + 1,
                    LayerTreeTransform {
                        source_at: child_source_at,
                        root_origin: transform.root_origin,
                        scale: transform.scale,
                    },
                ) {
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

    pub(crate) fn surface_local_at(&self, surface: SurfaceId, origin: (f64, f64), point: (f64, f64)) -> (f64, f64) {
        let local = (point.0 - origin.0, point.1 - origin.1);
        let Some(scale) = self.layer_tree_scale(surface) else {
            return local;
        };
        (
            unscale_layer_dimension_f64(local.0, scale.0, scale.1),
            unscale_layer_dimension_f64(local.1, scale.2, scale.3),
        )
    }
}

fn unscale_layer_dimension(value: i32, target: i32, source: i32) -> i32 {
    unscale_layer_dimension_f64(f64::from(value), target, source).floor() as i32
}

fn scale_layer_dimension(value: i32, target: i32, source: i32) -> i32 {
    if source <= 0 {
        return value;
    }
    if target <= 0 {
        return 0;
    }
    (i64::from(value) * i64::from(target) / i64::from(source)) as i32
}

fn scale_layer_span(start: i32, size: i32, target: i32, source: i32) -> (i32, i32) {
    let scaled_start = scale_layer_dimension(start, target, source);
    let scaled_end = scale_layer_dimension(start.saturating_add(size), target, source);
    (scaled_start, scaled_end.saturating_sub(scaled_start))
}

fn unscale_layer_dimension_f64(value: f64, target: i32, source: i32) -> f64 {
    if target <= 0 || source <= 0 {
        return value;
    }
    value * f64::from(source) / f64::from(target)
}
