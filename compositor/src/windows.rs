//! Windows: the order they are stacked in, where each is, and what each
//! output shows.
//!
//! Where a toplevel goes when it maps is in `mapping.rs`. An idle window
//! on a workspace that is not showing is nowhere: it is not drawn, takes no
//! input from the person, and is on no output (see `workspaces.rs`).

use fulcrum_wire::protocol::{
    wayland::wl_surface,
    xdg_shell::{xdg_popup, xdg_surface, xdg_toplevel},
};

pub(crate) use crate::geometry::intersects;
pub use crate::model::{window_placement::LEVER_SETTINGS_APP_ID, windows::BACKGROUND};
use crate::{
    State,
    geometry::Rect,
    model::{ids::SurfaceId, modes::Mode, scene::FRAME_WIDTH, window_placement::Placement, xdg::XdgRole},
};

/// How far inside the usable area of an output a new window is put.
pub const NEW_WINDOW_OFFSET: (i32, i32) = (48, 48);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NewWindowFocus {
    TakeKeyboard,
    RaiseOnly,
    YieldToTyping,
    Leave,
}

impl State {
    pub(crate) fn tiled_peers(&self, surface: SurfaceId) -> impl Iterator<Item = &crate::model::windows::Window> {
        let workspace = self.workspace_of(surface);
        let output = self.output_for_toplevel(surface);
        let agent = workspace.is_some_and(crate::agent_workspaces::is_agent_workspace);
        self.window_stack().iter().filter(move |w| {
            Some(w.workspace) == workspace
                && matches!(w.mode, Mode::Left | Mode::Right)
                && (agent || self.output_of_window(w.surface) == output)
        })
    }

    pub(crate) fn join_tile_split(&mut self, surface: SurfaceId) {
        let split = self
            .tiled_peers(surface)
            .find(|w| w.surface != surface)
            .map(|w| w.split);
        if let Some(split) = split
            && let Some(window) = self.window_mut(surface)
        {
            window.split = split;
        }
    }

    /// Where the surface with the given xdg role draws its window geometry's
    /// corner on the desktop: a window's location, or a popup's place next
    /// to its parent.
    pub(crate) fn xdg_location(&self, surface: SurfaceId, depth: usize) -> Option<(i32, i32)> {
        if depth > crate::surface::MAX_SUBSURFACE_DEPTH {
            return None;
        }
        let xdg = self.xdg_surface(surface)?;
        if let Some(number) = xdg.toplevel.idle_output {
            return self.outputs().iter().find(|o| o.number == number).map(|o| o.position);
        }
        match xdg.role {
            XdgRole::Toplevel { .. } => self
                .windows
                .iter()
                .find(|window| {
                    window.surface == surface && !window.minimized && self.workspace_is_showing(window.workspace)
                })
                .map(|window| window.location),
            XdgRole::Popup { parent, at, .. } => {
                let parent = parent?;
                let corner = match self.layer_of(parent) {
                    Some(layer) => (layer.rect.x, layer.rect.y),
                    None => self.xdg_location(parent, depth + 1)?,
                };
                Some((corner.0 + at.x, corner.1 + at.y))
            }
            XdgRole::None => None,
        }
    }

    /// The rectangle inside an output's usable area that leaves room for a
    /// floating window's frame on every side.
    pub(crate) fn placement_bounds(&self, output: u64) -> Rect {
        let area = self.usable_area(output);
        let frame = crate::model::scene::FRAME_WIDTH;
        Rect::new(
            area.x + frame,
            area.y + frame,
            (area.width - 2 * frame).max(1),
            (area.height - 2 * frame).max(1),
        )
    }

    /// The recommended window geometry bounds for `xdg_toplevel.configure_bounds`.
    pub(crate) fn configure_bounds(&self, surface: SurfaceId, mode: crate::model::modes::Mode) -> (i32, i32) {
        if mode == crate::model::modes::Mode::Fullscreen {
            return self
                .toplevel_mode_rect(surface, mode)
                .map_or((0, 0), |rect| (rect.width, rect.height));
        }
        if let Some(area) = self.agent_area_of_toplevel(surface) {
            let frame = crate::model::scene::FRAME_WIDTH;
            return (
                (area.width - 2 * frame).max(1),
                (area.height - 2 * frame - self.bar_height(surface)).max(1),
            );
        }
        let Some(output) = self.output_for_toplevel(surface) else {
            return (0, 0);
        };
        let bounds = self.content_bounds(surface, self.placement_bounds(output));
        (bounds.width, bounds.height)
    }

    /// Moves every window that has `parent` among its ancestors to just
    /// above it, keeping their order, so a dialog is never under the window
    /// it belongs to.
    pub(crate) fn lift_children(&mut self, parent: SurfaceId) {
        if !self.windows.iter().any(|window| window.surface == parent) {
            return;
        }
        let lifted: Vec<SurfaceId> = self
            .windows
            .iter()
            .map(|window| window.surface)
            .filter(|surface| *surface != parent && self.is_ancestor_or_self(parent, *surface))
            .collect();
        if lifted.is_empty() {
            return;
        }
        let before: Vec<SurfaceId> = self.windows.iter().map(|window| window.surface).collect();
        let mut moved = Vec::new();
        let mut index = 0;
        while index < self.windows.len() {
            if lifted.contains(&self.windows[index].surface) {
                moved.push(self.windows.remove(index));
            } else {
                index += 1;
            }
        }
        if let Some(at) = self.windows.iter().position(|window| window.surface == parent) {
            self.windows.splice(at + 1..at + 1, moved);
        }
        let after: Vec<SurfaceId> = self.windows.iter().map(|window| window.surface).collect();
        if before != after {
            for surface in lifted {
                for output in self.outputs_drawing(surface) {
                    self.queue_redraw(output);
                }
            }
        }
    }

    /// The desktop rectangle a mapped xdg surface covers.
    pub(crate) fn xdg_rect(&self, surface: SurfaceId) -> Option<Rect> {
        if !self.xdg_surface(surface)?.mapped {
            return None;
        }
        let corner = self.xdg_location(surface, 0)?;
        let geometry = self.window_geometry(surface);
        Some(Rect::new(
            corner.0,
            corner.1,
            geometry.width.max(1),
            geometry.height.max(1),
        ))
    }

    /// The outputs a mapped xdg surface is on, and every surface of its
    /// tree draws on, in output order.
    pub(crate) fn outputs_showing(&self, surface: SurfaceId) -> Vec<u64> {
        let Some(rect) = self.xdg_rect(surface).or_else(|| self.layer_rect(surface)) else {
            return Vec::new();
        };
        self.outputs_meeting(surface, self.tree_rect(surface, rect))
    }

    /// The outputs a window draws on with its frame and shadow, whose client
    /// hears only of those its own tree is on, or as
    /// [`State::outputs_showing`] for any other surface.
    pub(crate) fn outputs_drawing(&self, surface: SurfaceId) -> Vec<u64> {
        let Some(window) = self.windows.iter().find(|window| window.surface == surface) else {
            return self.outputs_showing(surface);
        };
        let content = window.tile().unwrap_or_else(|| self.window_rect(window));
        let margin = match window.mode {
            Mode::Fullscreen => 0,
            Mode::Floating => FRAME_WIDTH + self.theme_colors.style().shadow,
            _ => FRAME_WIDTH,
        };
        let bar = if window.mode == Mode::Fullscreen {
            0
        } else {
            self.bar_height(surface)
        };
        let outer = crate::model::frame::outer(content, bar);
        let frame = Rect::new(
            outer.x - margin,
            outer.y - margin,
            outer.width + 2 * margin,
            outer.height + 2 * margin,
        );
        self.outputs_meeting(surface, self.tree_rect(surface, content).union(&frame))
    }

    fn outputs_meeting(&self, surface: SurfaceId, bounds: Rect) -> Vec<u64> {
        let workspace = self
            .toplevel_of(surface)
            .and_then(|toplevel| self.workspace_of(toplevel));
        self.outputs()
            .iter()
            .filter(|output| intersects(&output.rect(), &bounds))
            .filter(|output| workspace.is_none_or(|workspace| self.workspace_on_output(output.number) == workspace))
            .map(|output| output.number)
            .collect()
    }

    /// What a surface's whole tree covers, given where its window geometry
    /// is.
    pub(crate) fn tree_rect(&self, surface: SurfaceId, rect: Rect) -> Rect {
        let geometry = self.window_geometry(surface);
        let origin = (rect.x - geometry.x, rect.y - geometry.y);
        self.tree_bounds_at(surface, origin).unwrap_or(rect).union(&rect)
    }

    /// Tells a surface's client which outputs the surface is on now.
    pub(crate) fn update_outputs_of(&mut self, surface: SurfaceId) {
        let now = self.outputs_for_surface(surface);
        let Some(entered) = self.surface(surface).map(|surface| surface.entered.clone()) else {
            return;
        };
        let client_id = self.surfaces[&surface].client;
        let object = self.surfaces[&surface].object;
        if let Some(client) = self.client_mut(client_id) {
            for output in &now {
                if !entered.contains(output) {
                    for bound in client.outputs_bound(*output) {
                        client.send(
                            object,
                            wl_surface::Event::Enter {
                                output: fulcrum_wire::ObjectId(bound),
                            },
                        );
                    }
                }
            }
            for output in &entered {
                if !now.contains(output) {
                    for bound in client.outputs_bound(*output) {
                        client.send(
                            object,
                            wl_surface::Event::Leave {
                                output: fulcrum_wire::ObjectId(bound),
                            },
                        );
                    }
                }
            }
        }
        let moved = self.surface(surface).is_some_and(|known| known.entered != now);
        if let Some(surface) = self.find_surface_mut(surface) {
            surface.entered = now;
        }
        // Another output may have another scale.
        if moved {
            self.update_fractional_scales();
        }
    }

    /// Who owns each window, bottom to top.
    #[cfg(any(test, feature = "test-support"))]
    pub fn window_owners(&self) -> Vec<crate::identity::Identity> {
        self.windows
            .iter()
            .filter_map(|window| {
                let client = self.surface(window.surface)?.client;
                Some(self.client(client)?.identity)
            })
            .collect()
    }

    /// Where each window is on the desktop, bottom to top.
    #[cfg(any(test, feature = "test-support"))]
    pub fn window_rects(&self) -> Vec<Rect> {
        self.windows
            .iter()
            .filter(|window| !window.minimized && self.workspace_is_showing(window.workspace))
            .map(|window| self.window_rect(window))
            .collect()
    }

    /// The layer surface a popup belongs to, through its parents.
    pub(crate) fn layer_of_popup(&self, surface: SurfaceId) -> Option<SurfaceId> {
        let mut at = surface;
        for _ in 0..=crate::surface::MAX_SUBSURFACE_DEPTH {
            if self.layer_of(at).is_some() {
                return Some(at);
            }
            match self.xdg_surface(at)?.role {
                XdgRole::Popup { parent, .. } => at = parent?,
                _ => return None,
            }
        }
        None
    }

    /// The mapped popups of the layer surfaces on an output, drawn above
    /// every layer.
    pub(crate) fn layer_popups(&self, output: u64) -> Vec<SurfaceId> {
        self.popups
            .iter()
            .copied()
            .filter(|popup| {
                self.xdg[popup].mapped
                    && self
                        .layer_of_popup(*popup)
                        .and_then(|layer| self.layer_of(layer))
                        .is_some_and(|layer| layer.output == output)
            })
            .collect()
    }

    /// Every surface of a tree that has frame callbacks waiting, with the
    /// tree's popups.
    pub(crate) fn surfaces_of_window(&self, root: SurfaceId) -> Vec<SurfaceId> {
        let mut found = Vec::new();
        self.collect_tree(root, &mut found, 0);
        for popup in &self.popups {
            if self.toplevel_of(*popup) == Some(root) || self.layer_of_popup(*popup) == Some(root) {
                self.collect_tree(*popup, &mut found, 0);
            }
        }
        found
    }

    fn collect_tree(&self, id: SurfaceId, found: &mut Vec<SurfaceId>, depth: usize) {
        let Some(surface) = self.surface(id) else {
            return;
        };
        found.push(id);
        if depth < crate::surface::MAX_SUBSURFACE_DEPTH {
            for child in surface.stack.iter().filter(|child| **child != id) {
                self.collect_tree(*child, found, depth + 1);
            }
        }
    }

    pub(crate) fn new_window_focus(&self, surface: SurfaceId) -> NewWindowFocus {
        if self.locked() {
            return NewWindowFocus::Leave;
        }
        let Some(xdg) = self.xdg_surface(surface) else {
            return NewWindowFocus::Leave;
        };
        if !matches!(xdg.role, XdgRole::Toplevel { .. }) {
            return NewWindowFocus::Leave;
        }
        let parent = xdg.toplevel.parent;
        let is_thread = self.window_thread(surface).is_some() || self.thread_of_surface_client(surface).is_some();
        if xdg.mapped {
            if !self.windows.iter().any(|window| window.surface == surface) || !self.window_is_shown(surface) {
                return NewWindowFocus::Leave;
            }
        } else if let Some(parent) = parent {
            let Some(parent_workspace) = self.workspace_of(parent) else {
                return NewWindowFocus::Leave;
            };
            if !self.workspace_is_showing(parent_workspace)
                || !self
                    .parent_output(surface)
                    .is_some_and(|output| self.workspace_on_output(output) == parent_workspace)
            {
                return NewWindowFocus::Leave;
            }
        } else if !is_thread
            && !self
                .output_for_new_window()
                .is_some_and(|output| self.workspace_on_output(output) == self.workspace())
        {
            return NewWindowFocus::Leave;
        }
        match parent {
            None if is_thread => NewWindowFocus::RaiseOnly,
            None if self.holds_keyboard_for_a_starting_app() => NewWindowFocus::YieldToTyping,
            None => NewWindowFocus::TakeKeyboard,
            Some(parent) => {
                let parent_has_keyboard = self
                    .desktop_keyboard_focus()
                    .map(|focus| self.root_of(focus))
                    .is_some_and(|root| root == parent || self.toplevel_of(root) == Some(parent));
                if parent_has_keyboard {
                    NewWindowFocus::TakeKeyboard
                } else {
                    NewWindowFocus::Leave
                }
            }
        }
    }

    fn will_take_keyboard_at_map(&self, surface: SurfaceId) -> bool {
        if self
            .xdg_surface(surface)
            .is_none_or(|xdg| xdg.mapped || self.idle_art_client(xdg.client))
        {
            return false;
        }
        if self.exclusive_layer_keyboard_focus().is_some() || (self.ask_live() && !self.ask_is_threads()) {
            return false;
        }
        self.new_window_focus(surface) == NewWindowFocus::TakeKeyboard
            || (!self.locked() && self.opens_for_the_person(surface))
    }

    /// Sends a configure for the surface's role, then its serial.
    pub(crate) fn configure(&mut self, surface: SurfaceId) {
        let serial = self.next_serial();
        let activated = self.keyboard_focus_surface() == Some(surface) || self.will_take_keyboard_at_map(surface);
        let size = if matches!(
            self.xdg_surface(surface).map(|xdg| xdg.role),
            Some(XdgRole::Toplevel { .. })
        ) {
            self.configure_size(surface)
        } else {
            (0, 0)
        };
        let mode = self.mode_of(surface);
        let resizing = self.resizing(surface);
        let suspended = self.is_minimized(surface) && !self.is_window_offscreen_active(surface);
        let pending_mode = {
            let requests = &self.xdg[&surface].toplevel;
            match mode {
                crate::model::modes::Mode::Floating if !self.windows.iter().any(|w| w.surface == surface) => {
                    if requests.fullscreen {
                        crate::model::modes::Mode::Fullscreen
                    } else if requests.maximized {
                        crate::model::modes::Mode::Maximized
                    } else {
                        mode
                    }
                }
                _ => mode,
            }
        };
        let bounds = if matches!(
            self.xdg_surface(surface).map(|xdg| xdg.role),
            Some(XdgRole::Toplevel { .. })
        ) {
            self.configure_bounds(surface, pending_mode)
        } else {
            (0, 0)
        };
        let xdg = self.xdg_mut(surface);
        xdg.sent.push(serial);
        let decoration = xdg.decoration.filter(|_| std::mem::take(&mut xdg.configure_decoration));
        let (client, object, role) = (xdg.client, xdg.object, xdg.role);
        if matches!(role, XdgRole::Toplevel { .. }) {
            xdg.record_sent_configure(activated, pending_mode, size);
        }
        let Some(client) = self.client_mut(client) else {
            return;
        };
        match role {
            XdgRole::Toplevel { object: toplevel } => {
                if let Some(id) = decoration {
                    use fulcrum_wire::protocol::xdg_decoration_unstable_v1::zxdg_toplevel_decoration_v1 as decoration;
                    client.send(
                        id,
                        decoration::Event::Configure {
                            mode: decoration::mode::SERVER_SIDE,
                        },
                    );
                }
                let version = client.objects.get(&toplevel).map_or(1, |object| object.version);
                let mut states = Vec::new();
                let mut state = |value: u32| states.extend_from_slice(&value.to_ne_bytes());
                use crate::model::modes::Mode;
                use xdg_toplevel::state;
                match pending_mode {
                    Mode::Floating => {}
                    Mode::Maximized => state(state::MAXIMIZED),
                    Mode::Fullscreen => state(state::FULLSCREEN),
                    // The tiled states came with version 2.
                    Mode::Left | Mode::Right if version >= 2 => {
                        let side = if pending_mode == Mode::Left {
                            state::TILED_LEFT
                        } else {
                            state::TILED_RIGHT
                        };
                        for value in [side, state::TILED_TOP, state::TILED_BOTTOM] {
                            state(value);
                        }
                    }
                    Mode::Left | Mode::Right => state(state::MAXIMIZED),
                }
                if activated {
                    state(state::ACTIVATED);
                }
                if resizing {
                    state(state::RESIZING);
                }
                if version >= 6 && suspended {
                    state(state::SUSPENDED);
                }
                if version >= 4 {
                    client.send(
                        toplevel,
                        xdg_toplevel::Event::ConfigureBounds {
                            width: bounds.0,
                            height: bounds.1,
                        },
                    );
                }
                if version >= 5 {
                    let capabilities: Vec<u8> = [
                        xdg_toplevel::wm_capabilities::MAXIMIZE,
                        xdg_toplevel::wm_capabilities::FULLSCREEN,
                        xdg_toplevel::wm_capabilities::MINIMIZE,
                    ]
                    .iter()
                    .flat_map(|capability| capability.to_ne_bytes())
                    .collect();
                    client.send(toplevel, xdg_toplevel::Event::WmCapabilities { capabilities });
                }
                client.send(
                    toplevel,
                    xdg_toplevel::Event::Configure {
                        width: size.0,
                        height: size.1,
                        states,
                    },
                );
            }
            XdgRole::Popup { object: popup, at, .. } => {
                client.send(
                    popup,
                    xdg_popup::Event::Configure {
                        x: at.x,
                        y: at.y,
                        width: at.width,
                        height: at.height,
                    },
                );
            }
            XdgRole::None => {}
        }
        client.send(object, xdg_surface::Event::Configure { serial });
    }

    pub(crate) fn opening_placement(
        &self,
        surface: SurfaceId,
        area: Rect,
        bounds: Rect,
    ) -> Option<(Placement, Option<(i32, i32)>)> {
        let xdg = self.xdg_surface(surface)?;
        let requests = &xdg.toplevel;
        if requests.fullscreen
            || requests.maximized
            || self.parent_output(surface).is_some()
            || requests.app_id == LEVER_SETTINGS_APP_ID
            || (self.client(xdg.client)?.identity != crate::identity::Identity::App && !self.is_agent_toplevel(surface))
            || self.thread_of_surface_client(surface).is_some()
        {
            return None;
        }
        let placement = self.window_placement().opening(&requests.app_id)?;
        let size = placement.apply_size.then(|| {
            crate::model::window_placement::content_size(
                placement.resolve(area),
                self.bar_height(surface),
                bounds,
                requests.min_size,
                requests.max_size,
            )
        });
        Some((placement, size))
    }

    /// The size a toplevel's configure asks for: its mode's, or the size it
    /// floated at when it leaves a mode, or else none, which leaves it to
    /// the client.
    pub(crate) fn configure_size(&mut self, surface: SurfaceId) -> (i32, i32) {
        let window = self.windows.iter().find(|window| window.surface == surface);
        let mode = match window {
            Some(window) => window.mode,
            // Before placement, derive initial mode from pre-commit xdg_toplevel requests.
            None => match self.xdg_surface(surface).map(|xdg| &xdg.toplevel) {
                Some(requests) if requests.fullscreen => Mode::Fullscreen,
                Some(requests) if requests.maximized => Mode::Maximized,
                _ => Mode::Floating,
            },
        };
        if let Some(rect) = self.toplevel_mode_rect(surface, mode) {
            return (rect.width, rect.height);
        }
        if window.is_none()
            && mode == Mode::Floating
            && let Some(output) = self.output_for_new_window()
        {
            let area = self.usable_area(output);
            let bounds = self.content_bounds(surface, self.placement_bounds(output));
            return self
                .opening_placement(surface, area, bounds)
                .and_then(|(_, size)| size)
                .unwrap_or_default();
        }
        let minimized = self.is_minimized(surface);
        self.window_mut(surface)
            .and_then(|window| {
                window.requested.or_else(|| {
                    if minimized {
                        window.restore
                    } else {
                        window.restore.take()
                    }
                })
            })
            .unwrap_or((0, 0))
    }

    /// Whether a surface is a window some display shows: its workspace
    /// shows there, and it is on that display. A display that shows an
    /// Agent's workspace in place of the person's does not show the
    /// person's windows on it. With no display, a window on the workspace
    /// showing counts as shown, as it always has.
    pub(crate) fn window_is_shown(&self, surface: SurfaceId) -> bool {
        let Some(window) = self.windows.iter().find(|window| window.surface == surface) else {
            return false;
        };
        if window.minimized {
            return false;
        }
        if self.outputs().is_empty() {
            return self.workspace_is_showing(window.workspace);
        }
        self.workspace_is_showing(window.workspace) && !self.outputs_showing(surface).is_empty()
    }

    /// Where a mapped xdg surface draws its window geometry's corner in
    /// workspace coordinates, regardless of whether its workspace is currently
    /// showing on a display.
    pub(crate) fn xdg_location_any_workspace(&self, surface: SurfaceId, depth: usize) -> Option<(i32, i32)> {
        if depth > crate::surface::MAX_SUBSURFACE_DEPTH {
            return None;
        }
        match self.xdg_surface(surface)?.role {
            XdgRole::Toplevel { .. } => self
                .window_stack()
                .iter()
                .find(|window| window.surface == surface)
                .map(|window| window.location),
            XdgRole::Popup { parent, at, .. } => {
                let parent = parent?;
                let corner = match self.layer_of(parent) {
                    Some(layer) => (layer.rect.x, layer.rect.y),
                    None => self.xdg_location_any_workspace(parent, depth + 1)?,
                };
                Some((corner.0 + at.x, corner.1 + at.y))
            }
            XdgRole::None => None,
        }
    }

    /// Whether a window on a hidden workspace is currently being driven or
    /// waited on by the Agent, or recorded, so Fulcrum keeps its output membership and
    /// progresses its frames off screen.
    pub(crate) fn is_window_offscreen_active(&self, surface: SurfaceId) -> bool {
        // Keep thread windows active off-screen or while locked so long jobs finish.
        if self.window_thread(surface).is_some() {
            return self.locked() || self.outputs_showing(surface).is_empty();
        }
        if self.locked() || self.window_is_shown(surface) {
            return false;
        }
        if self.is_window_recorded(surface) {
            return true;
        }
        if self.agent_input_stopped() {
            return false;
        }
        self.window_owner(surface).is_some()
            || self.agent_op_pending_on(surface)
            || self.has_active_window_capture(surface)
    }

    /// The outputs a surface should consider itself entered on: the visible
    /// outputs showing it, or for an actively Agent-driven hidden-workspace
    /// window (and its popups), the outputs its workspace-coordinate tree
    /// intersects so clients keep output membership and preferred scale
    /// without waking physical displays.
    pub(crate) fn outputs_for_surface(&self, surface: SurfaceId) -> Vec<u64> {
        let visible = self.outputs_showing(surface);
        if !visible.is_empty() {
            return visible;
        }
        if !self.xdg_surface(surface).is_some_and(|xdg| xdg.mapped) {
            return Vec::new();
        }
        let Some(toplevel) = self.toplevel_of(surface) else {
            return Vec::new();
        };
        if !self.is_window_offscreen_active(toplevel) {
            return Vec::new();
        }
        let Some(corner) = self.xdg_location_any_workspace(surface, 0) else {
            return Vec::new();
        };
        let geometry = self.window_geometry(surface);
        let rect = crate::geometry::Rect::new(corner.0, corner.1, geometry.width.max(1), geometry.height.max(1));
        let bounds = self.tree_rect(surface, rect);
        self.outputs()
            .iter()
            .filter(|output| crate::windows::intersects(&output.rect(), &bounds))
            .map(|output| output.number)
            .collect()
    }

    /// Updates `wl_surface.enter` / `leave` for a toplevel and all of its
    /// mapped popups.
    pub(crate) fn update_outputs_of_window_tree(&mut self, surface: SurfaceId) {
        self.update_outputs_of(surface);
        let popups: Vec<SurfaceId> = self
            .popups
            .iter()
            .copied()
            .filter(|popup| {
                self.xdg_surface(*popup).is_some_and(|xdg| xdg.mapped) && self.toplevel_of(*popup) == Some(surface)
            })
            .collect();
        for popup in popups {
            self.update_outputs_of(popup);
        }
    }

    /// A window moved between an Agent's workspace and the person's: kept
    /// inside the room where it landed, and fitted to its mode there.
    pub(crate) fn fit_moved_window(&mut self, surface: SurfaceId) {
        let Some(window) = self.window_stack().iter().find(|window| window.surface == surface) else {
            return;
        };
        let (mode, workspace, location) = (window.mode, window.workspace, window.location);
        let size = self.window_geometry(surface);
        let bounds = if crate::agent_workspaces::is_agent_workspace(workspace) {
            self.agent_placement_bounds(workspace)
        } else {
            self.output_of_window(surface)
                .map(|output| self.placement_bounds(output))
        };
        let Some(bounds) = bounds.map(|b| self.content_bounds(surface, b)) else {
            return;
        };
        let target = self.toplevel_mode_rect(surface, mode);
        let Some(window) = self.window_mut(surface) else {
            return;
        };
        window.resize_anchor = None;
        match target {
            Some(rect) => {
                window.location = (rect.x, rect.y);
                window.fitted = Some(rect);
                if let Some(floating) = window.floating.as_mut() {
                    let (x, y) = crate::windows::clamp_location(
                        (floating.x, floating.y),
                        (floating.width, floating.height),
                        bounds,
                    );
                    (floating.x, floating.y) = (x, y);
                }
            }
            None => {
                window.location = crate::windows::clamp_location(location, (size.width, size.height), bounds);
            }
        }
        if target.is_some() {
            self.configure(surface);
        }
    }

    /// Puts a window on top of the others, and its dialogs above it. A
    /// dialog brings the windows it belongs to up beneath it, so no other
    /// window sits between them.
    pub(crate) fn raise(&mut self, surface: SurfaceId) {
        let lineage: Vec<SurfaceId> = self
            .lineage(surface)
            .filter(|at| self.windows.iter().any(|window| window.surface == *at))
            .collect();
        let Some(&root) = lineage.last() else {
            return;
        };
        self.raise_one(root);
        if lineage.len() < 2 {
            return;
        }
        let Some(at) = self.windows.iter().position(|window| window.surface == root) else {
            return;
        };
        let rank: std::collections::HashMap<SurfaceId, usize> = lineage
            .iter()
            .enumerate()
            .map(|(from_surface, member)| (*member, lineage.len() - from_surface))
            .collect();
        let depth = |state: &Self, window: SurfaceId| {
            state
                .lineage(window)
                .find_map(|ancestor| rank.get(&ancestor).copied())
                .unwrap_or(0)
        };
        let before: Vec<SurfaceId> = self.windows[at..].iter().map(|window| window.surface).collect();
        let keys: Vec<usize> = before.iter().map(|window| depth(self, *window)).collect();
        let mut keyed: Vec<_> = keys.into_iter().zip(self.windows.drain(at..)).collect();
        keyed.sort_by_key(|(key, _)| *key);
        self.windows.extend(keyed.into_iter().map(|(_, window)| window));
        if self.windows[at..].iter().map(|window| window.surface).ne(before) {
            for output in self.outputs_drawing(surface) {
                self.queue_redraw(output);
            }
        }
    }

    fn raise_one(&mut self, surface: SurfaceId) {
        let Some(index) = self.window_stack().iter().position(|window| window.surface == surface) else {
            return;
        };
        if index + 1 < self.window_stack().len() {
            let window = self.windows.remove(index);
            self.windows.push(window);
            for output in self.outputs_drawing(surface) {
                self.queue_redraw(output);
            }
        }
        self.lift_children(surface);
    }
}

pub(crate) use crate::model::window_placement::fit_axis;

/// Keeps a window of `size` inside `bounds`. On an axis where the window is
/// larger than `bounds`, it is pinned to the top or left edge of `bounds`.
pub(crate) fn clamp_location(desired: (i32, i32), size: (i32, i32), bounds: Rect) -> (i32, i32) {
    let x = desired.0.min(bounds.x + bounds.width - size.0).max(bounds.x);
    let y = desired.1.min(bounds.y + bounds.height - size.1).max(bounds.y);
    (x, y)
}
