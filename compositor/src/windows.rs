//! Windows: where a toplevel goes when it maps, the order they are stacked
//! in, and what each output shows.
//!
//! A new window opens on the workspace showing, on the output the pointer is
//! on, inside the room the shell's layers leave, offset a little from the
//! last. It opens above and takes the keyboard, as on any desktop. A dialog,
//! a window with a parent, opens on its parent's workspace, centred over its
//! parent, and stays above it: raising a window raises its dialogs with it.
//! A parent that unmaps passes its dialogs to its own parent. The parent may be
//! another client's window, named through xdg-foreign (`xdg_foreign.rs`).
//! A dialog takes the keyboard only if its parent has it. A window of the
//! person's that maps while they type, soon after a thread said it was
//! starting an app, opens beneath the window their keys go to and does not
//! take it (`window_actions.rs`). A new window
//! that does not get the keyboard, as one that maps while the session is
//! locked, wants attention, which the snapshot tells the shell, until it
//! gets it. An idle window
//! on a workspace that is not showing is nowhere: it is not drawn, takes no
//! input from the person, and is on no output (see `workspaces.rs`).

use fulcrum_wire::protocol::{
    wayland::wl_surface,
    xdg_shell::{xdg_popup, xdg_surface, xdg_toplevel},
};

pub use crate::model::windows::BACKGROUND;
use crate::{
    State,
    geometry::Rect,
    identity::Identity,
    image::Image,
    model::{ids::SurfaceId, windows::Window, xdg::XdgRole},
};

/// How far inside the usable area of an output a new window is put.
pub const NEW_WINDOW_OFFSET: (i32, i32) = (48, 48);

/// The app ID of Lever Settings, which Fulcrum opens centred on the display
/// the pointer is on (ADR 0062), in the room the Agent's drawer leaves
/// beside it. Where it does not fit there, Fulcrum asks the shell to put the
/// drawer away, so the window is never under it (ADR 0066).
pub const LEVER_SETTINGS_APP_ID: &str = "com.crowbaros.LeverSettings";

impl State {
    /// Where the surface with the given xdg role draws its window geometry's
    /// corner on the desktop: a window's location, or a popup's place next
    /// to its parent.
    pub(crate) fn xdg_location(&self, surface: SurfaceId, depth: usize) -> Option<(i32, i32)> {
        if depth > crate::surface::MAX_SUBSURFACE_DEPTH {
            return None;
        }
        match self.xdg.get(&surface)?.role {
            XdgRole::Toplevel { .. } => self
                .windows
                .iter()
                .find(|window| window.surface == surface && self.workspace_is_showing(window.workspace))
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

    /// The output a new window opens on: the one the pointer is on, or the
    /// first.
    pub(crate) fn output_for_new_window(&self) -> Option<u64> {
        let (x, y) = (self.pointer.0 as i32, self.pointer.1 as i32);
        self.outputs
            .iter()
            .find(|output| output.rect().contains(x, y))
            .or_else(|| self.outputs.first())
            .map(|output| output.number)
    }

    /// The output a toplevel is on, or will open on: its current output if
    /// mapped, else its mapped parent's output, else the output the pointer is
    /// on.
    pub(crate) fn output_for_toplevel(&self, surface: SurfaceId) -> Option<u64> {
        if self.windows.iter().any(|window| window.surface == surface) {
            return self.output_of_window(surface);
        }
        self.parent_output(surface).or_else(|| self.output_for_new_window())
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
            return ((area.width - 2 * frame).max(1), (area.height - 2 * frame).max(1));
        }
        let Some(output) = self.output_for_toplevel(surface) else {
            return (0, 0);
        };
        let bounds = self.placement_bounds(output);
        (bounds.width, bounds.height)
    }

    /// A configured xdg surface committed its first buffer.
    pub(crate) fn map_xdg(&mut self, surface: SurfaceId) {
        let role = self.xdg[&surface].role;
        if let Some(xdg) = self.xdg.get_mut(&surface) {
            xdg.mapped = true;
        }
        if let XdgRole::Toplevel { .. } = role {
            let thread = self.thread_of_surface_client(surface);
            let over = self.place_over_parent(surface);
            // Ensure every thread with a window has an agent workspace even if its first window opens as a dialog.
            let made = thread.as_deref().map(|thread| self.ensure_agent_workspace(thread));
            let agent = if over.is_none() { made } else { None };
            let output = over
                .map(|(output, _, _)| output)
                .or_else(|| self.output_for_new_window());
            if output.is_none() && agent.is_none() {
                return;
            }
            let workspace = agent.unwrap_or_else(|| over.map_or(self.workspace, |(_, _, workspace)| workspace));
            let (area, bounds) = match (agent, output) {
                (Some(id), _) => {
                    let (Some(area), Some(bounds)) = (self.agent_workspace_rect(id), self.agent_placement_bounds(id))
                    else {
                        return;
                    };
                    (area, bounds)
                }
                (None, Some(output)) => (self.usable_area(output), self.placement_bounds(output)),
                (None, None) => return,
            };
            let size = self.window_geometry(surface);
            let client = self.surfaces[&surface].client;
            let centred = agent.is_none()
                && self.clients.get(&client).is_some_and(|c| c.identity == Identity::App)
                && self.xdg[&surface].toplevel.app_id == LEVER_SETTINGS_APP_ID;
            let location = match over {
                Some((_, location, _)) => location,
                None if centred => {
                    let Some(output) = output else {
                        return;
                    };
                    let (room, bounds) = match self.room_beside_drawer(output, size.width) {
                        Some(room) => room,
                        None => {
                            // Dismiss the drawer when settings does not fit beside it.
                            if self.drawer_on(output).is_some() {
                                crate::log::info!("lever settings wants the drawer's room");
                                self.control_event("put_agent_away");
                            }
                            (area, bounds)
                        }
                    };
                    let desired = (
                        room.x + (room.width - size.width) / 2,
                        room.y + (room.height - size.height) / 2,
                    );
                    clamp_location(desired, (size.width, size.height), bounds)
                }
                None => {
                    let showing = self
                        .windows
                        .iter()
                        .filter(|window| window.workspace == workspace)
                        .count();
                    let step = 32 * (showing as i32 % 8);
                    let desired = (area.x + NEW_WINDOW_OFFSET.0 + step, area.y + NEW_WINDOW_OFFSET.1 + step);
                    clamp_location(desired, (size.width, size.height), bounds)
                }
            };
            let requests = &self.xdg[&surface].toplevel;
            let mode = if requests.fullscreen {
                crate::model::modes::Mode::Fullscreen
            } else if requests.maximized {
                crate::model::modes::Mode::Maximized
            } else {
                crate::model::modes::Mode::Floating
            };
            let restore = if mode == crate::model::modes::Mode::Floating {
                self.fit_new_window_size(surface, bounds)
            } else {
                None
            };
            self.windows.push(Window {
                surface,
                location,
                workspace,
                mode: crate::model::modes::Mode::Floating,
                floating: None,
                restore,
                fitted: None,
                requested: None,
                attention: false,
                thread,
            });
            // A parent that maps again goes back under its dialogs' feet.
            self.lift_children(surface);
            if let Some(rect) = self.toplevel_mode_rect(surface, mode)
                && let Some(window) = self.windows.iter_mut().find(|window| window.surface == surface)
            {
                window.floating = Some(Rect::new(location.0, location.1, rect.width, rect.height));
                window.mode = mode;
                window.location = (rect.x, rect.y);
                window.fitted = Some(rect);
            }
            let client = self.surfaces[&surface].client;
            crate::log::debug!(
                "window mapped client={client} app_id={} at={},{}",
                self.xdg[&surface].toplevel.app_id,
                location.0,
                location.1
            );
        }
        self.update_outputs_of(surface);
        self.queue_redraw_for(surface);
        self.focus_new_window(surface);
        if self
            .windows
            .iter()
            .any(|window| window.surface == surface && window.restore.is_some())
        {
            self.configure(surface);
        }
        self.window_shown(surface);
        // Mark unfocused human windows as needing attention, but not thread windows (shown in their agent workspace).
        let focused = self.seat.keyboard_focus.map(|focus| self.root_of(focus)) == Some(surface);
        if let Some(window) = self.windows.iter_mut().find(|window| window.surface == surface) {
            window.attention = !focused && window.thread.is_none();
        }
    }

    /// The rectangle the Agent's drawer covers on an output, while it shows
    /// there.
    fn drawer_on(&self, output: u64) -> Option<Rect> {
        self.mapped_layers()
            .filter(|layer| layer.namespace == crate::agent::AGENT_NAMESPACE && layer.output == output)
            .last()
            .map(|layer| layer.rect)
            .filter(|rect| !rect.is_empty())
    }

    /// The room on an output a window `width` wide is centred in so that the
    /// Agent's drawer covers none of it, with the bounds its corner is kept
    /// in: the wider side of the usable area the drawer leaves. The whole
    /// usable area while no drawer shows there, and none when the window,
    /// with its frame, is wider than the room beside the drawer.
    fn room_beside_drawer(&self, output: u64, width: i32) -> Option<(Rect, Rect)> {
        let area = self.usable_area(output);
        let Some(drawer) = self.drawer_on(output) else {
            return Some((area, self.placement_bounds(output)));
        };
        let left = Rect::new(area.x, area.y, (drawer.x - area.x).clamp(0, area.width), area.height);
        let right_x = (drawer.x + drawer.width).clamp(area.x, area.x + area.width);
        let right = Rect::new(right_x, area.y, area.x + area.width - right_x, area.height);
        let room = if left.width >= right.width { left } else { right };
        let frame = crate::model::scene::FRAME_WIDTH;
        if width + 2 * frame > room.width {
            return None;
        }
        let bounds = Rect::new(
            room.x + frame,
            room.y + frame,
            room.width - 2 * frame,
            (room.height - 2 * frame).max(1),
        );
        Some((room, bounds))
    }

    /// The output a dialog's mapped parent is centred on, or `None` if it has
    /// no mapped parent.
    fn parent_output(&self, surface: SurfaceId) -> Option<u64> {
        let parent = self.xdg.get(&surface)?.toplevel.parent?;
        let parent = self.windows.iter().find(|window| window.surface == parent)?;
        let over = self.window_rect(parent);
        let (center_x, center_y) = (over.x + over.width / 2, over.y + over.height / 2);
        self.outputs
            .iter()
            .find(|output| output.rect().contains(center_x, center_y))
            .or_else(|| self.outputs.first())
            .map(|output| output.number)
    }

    /// If a newly mapped floating window is larger than `bounds`, returns the
    /// size to ask its client for, respecting its min/max size hints. Returns
    /// `None` if it already fits or its hints prevent shrinking further.
    fn fit_new_window_size(&self, surface: SurfaceId, bounds: Rect) -> Option<(i32, i32)> {
        let size = self.window_geometry(surface);
        if size.width <= bounds.width && size.height <= bounds.height {
            return None;
        }
        let (min, max) = self
            .xdg
            .get(&surface)
            .map_or(((0, 0), (0, 0)), |xdg| (xdg.toplevel.min_size, xdg.toplevel.max_size));
        let target = (
            fit_axis(size.width, bounds.width, min.0, max.0),
            fit_axis(size.height, bounds.height, min.1, max.1),
        );
        (target != (size.width, size.height)).then_some(target)
    }

    /// Where a dialog opens: on its parent's workspace, which need not be
    /// the one showing, centred over its parent's window, kept inside the
    /// usable area of the output the parent's centre is on. None for a
    /// window with no parent mapped.
    fn place_over_parent(&self, surface: SurfaceId) -> Option<(u64, (i32, i32), u32)> {
        let parent = self.xdg.get(&surface)?.toplevel.parent?;
        let parent = self.windows.iter().find(|window| window.surface == parent)?;
        let over = self.window_rect(parent);
        let (center_x, center_y) = (over.x + over.width / 2, over.y + over.height / 2);
        let output = self
            .outputs
            .iter()
            .find(|output| output.rect().contains(center_x, center_y))
            .or_else(|| self.outputs.first())?
            .number;
        let bounds = self.placement_bounds(output);
        let size = self.window_geometry(surface);
        let desired = (center_x - size.width / 2, center_y - size.height / 2);
        let location = clamp_location(desired, (size.width, size.height), bounds);
        Some((output, location, parent.workspace))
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
                for output in self.outputs_showing(surface) {
                    self.queue_redraw(output);
                }
            }
        }
    }

    /// A new window opens above and takes the keyboard. A dialog, a window
    /// with a parent, does so only if its parent has the keyboard, so that
    /// it opens from the window the person is using. While the session is
    /// locked, no new window does.
    fn focus_new_window(&mut self, surface: SurfaceId) {
        if self.locked() || !self.windows.iter().any(|window| window.surface == surface) {
            return;
        }
        // Keep hidden windows from stealing keyboard focus from what the person is currently viewing.
        if !self.window_is_shown(surface) {
            return;
        }
        let takes = match self.xdg.get(&surface).and_then(|xdg| xdg.toplevel.parent) {
            // Thread windows open in their agent workspace and never steal the human keyboard (`agent_workspaces.rs`).
            None if self.window_thread(surface).is_some() => {
                self.raise(surface);
                false
            }
            // Protect ongoing typing after `starting_app` by leaving newly mapped windows beneath the active window (ADR 0057).
            None if self.holds_keyboard_for_a_starting_app() => {
                if let Some(typed_in) = self
                    .seat
                    .desktop_keyboard_focus
                    .and_then(|focus| self.window_of_focus(focus))
                {
                    crate::log::info!(
                        "window mapped while the person types after a thread started an app: it leaves their keyboard where it is"
                    );
                    self.raise(typed_in);
                }
                false
            }
            None => true,
            Some(parent) => self
                .seat
                .desktop_keyboard_focus
                .map(|focus| self.root_of(focus))
                .is_some_and(|root| root == parent || self.toplevel_of(root) == Some(parent)),
        };
        if takes {
            self.raise(surface);
            self.set_keyboard_focus(Some(surface));
        }
    }

    /// An xdg surface unmapped or went away: drawn away where it was.
    pub(crate) fn unmap_xdg(&mut self, surface: SurfaceId) {
        let was_mapped = self.xdg.get(&surface).is_some_and(|xdg| xdg.mapped);
        if !was_mapped {
            return;
        }
        let was_shown = self.window_is_shown(surface);
        let was_regular_window =
            self.windows.iter().any(|window| window.surface == surface) && !self.is_agent_window(surface);
        let outputs = self.outputs_showing(surface);
        if let Some(xdg) = self.xdg.get_mut(&surface) {
            xdg.mapped = false;
        }
        let thread = self.window_thread(surface).map(str::to_string);
        let workspace = self.workspace_of(surface);
        self.windows.retain(|window| window.surface != surface);
        self.agent_window_closed(thread.as_deref(), workspace);
        self.pass_children_up(surface);
        self.drag_surface_unmapped(surface);
        if was_regular_window {
            self.drop_window_focus_from(surface);
        } else {
            self.drop_focus_from(surface);
        }
        self.shares_window_closed(surface, was_shown);
        self.update_outputs_of(surface);
        for output in outputs {
            self.queue_redraw(output);
        }
    }

    /// A toplevel unmapped: its children are managed as though its own
    /// parent, or none, were theirs, as xdg-shell has it. Mapping it again
    /// does not bring them back, and no import holds their parent now.
    fn pass_children_up(&mut self, surface: SurfaceId) {
        let Some(grandparent) = self.xdg.get(&surface).map(|xdg| xdg.toplevel.parent) else {
            return;
        };
        let children: Vec<SurfaceId> = self
            .xdg
            .iter()
            .filter(|(_, xdg)| xdg.toplevel.parent == Some(surface))
            .map(|(child, _)| *child)
            .collect();
        for child in children {
            if let Some(xdg) = self.xdg.get_mut(&child) {
                xdg.toplevel.parent = grandparent;
            }
            self.foreign.parent_changed(child);
        }
    }

    /// The desktop rectangle a mapped xdg surface covers.
    pub(crate) fn xdg_rect(&self, surface: SurfaceId) -> Option<Rect> {
        if !self.xdg.get(&surface)?.mapped {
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
        let bounds = self.tree_rect(surface, rect);
        let workspace = self
            .toplevel_of(surface)
            .and_then(|toplevel| self.workspace_of(toplevel));
        self.outputs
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
        let Some(entered) = self.surfaces.get(&surface).map(|surface| surface.entered.clone()) else {
            return;
        };
        let client_id = self.surfaces[&surface].client;
        let object = self.surfaces[&surface].object;
        if let Some(client) = self.clients.get_mut(&client_id) {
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
        let moved = self.surfaces.get(&surface).is_some_and(|known| known.entered != now);
        if let Some(surface) = self.surfaces.get_mut(&surface) {
            surface.entered = now;
        }
        // Another output may have another scale.
        if moved {
            self.update_fractional_scales();
        }
    }

    /// Who owns each window, bottom to top.
    pub fn window_owners(&self) -> Vec<Identity> {
        self.windows
            .iter()
            .filter_map(|window| {
                let client = self.surfaces.get(&window.surface)?.client;
                Some(self.clients.get(&client)?.identity)
            })
            .collect()
    }

    /// Where each window is on the desktop, bottom to top.
    pub fn window_rects(&self) -> Vec<Rect> {
        self.windows
            .iter()
            .filter(|window| self.workspace_is_showing(window.workspace))
            .map(|window| self.window_rect(window))
            .collect()
    }

    /// Draws everything an output shows with the CPU renderer: the
    /// background, the shell's lower layers, the windows bottom to top with
    /// their popups, and the shell's upper layers.
    pub fn render_output(&self, number: u64) -> Option<Image> {
        let scene = self.scene(number)?;
        Some(self.draw_scene(&scene))
    }

    /// The layer surface a popup belongs to, through its parents.
    pub(crate) fn layer_of_popup(&self, surface: SurfaceId) -> Option<SurfaceId> {
        let mut at = surface;
        for _ in 0..=crate::surface::MAX_SUBSURFACE_DEPTH {
            if self.layer_of(at).is_some() {
                return Some(at);
            }
            match self.xdg.get(&at)?.role {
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
        let Some(surface) = self.surfaces.get(&id) else {
            return;
        };
        found.push(id);
        if depth < crate::surface::MAX_SUBSURFACE_DEPTH {
            for child in surface.stack.iter().filter(|child| **child != id) {
                self.collect_tree(*child, found, depth + 1);
            }
        }
    }

    /// Sends a configure for the surface's role, then its serial.
    pub(crate) fn configure(&mut self, surface: SurfaceId) {
        let serial = self.next_serial();
        let activated = self.keyboard_focus_surface() == Some(surface);
        let size = if matches!(
            self.xdg.get(&surface).map(|xdg| xdg.role),
            Some(XdgRole::Toplevel { .. })
        ) {
            self.configure_size(surface)
        } else {
            (0, 0)
        };
        let mode = self.mode_of(surface);
        let resizing = self.resizing(surface);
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
            self.xdg.get(&surface).map(|xdg| xdg.role),
            Some(XdgRole::Toplevel { .. })
        ) {
            self.configure_bounds(surface, pending_mode)
        } else {
            (0, 0)
        };
        let xdg = self.xdg_mut(surface);
        xdg.sent.push(serial);
        let (client, object, role) = (xdg.client, xdg.object, xdg.role);
        let Some(client) = self.clients.get_mut(&client) else {
            return;
        };
        match role {
            XdgRole::Toplevel { object: toplevel } => {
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
}

/// Keeps a window of `size` inside `bounds`. On an axis where the window is
/// larger than `bounds`, it is pinned to the top or left edge of `bounds`.
pub(crate) fn clamp_location(desired: (i32, i32), size: (i32, i32), bounds: Rect) -> (i32, i32) {
    let x = desired.0.min(bounds.x + bounds.width - size.0).max(bounds.x);
    let y = desired.1.min(bounds.y + bounds.height - size.1).max(bounds.y);
    (x, y)
}

/// Shrinks `dim` to `limit` when it overflows, honouring the client's `min`
/// and `max` hints and never growing a dimension that already fits or exceeds
/// `dim`.
fn fit_axis(dim: i32, limit: i32, min: i32, max: i32) -> i32 {
    if dim <= limit {
        return dim;
    }
    let fitted = if max > 0 { limit.min(max) } else { limit };
    fitted.max(min).max(1).min(dim)
}

pub(crate) fn intersects(a: &Rect, b: &Rect) -> bool {
    !a.is_empty()
        && !b.is_empty()
        && i64::from(a.x) < i64::from(b.x) + i64::from(b.width)
        && i64::from(b.x) < i64::from(a.x) + i64::from(a.width)
        && i64::from(a.y) < i64::from(b.y) + i64::from(b.height)
        && i64::from(b.y) < i64::from(a.y) + i64::from(a.height)
}
