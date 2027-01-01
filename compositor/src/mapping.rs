//! A window's coming and going: where a toplevel goes when it maps, and who
//! is told when it maps and when it unmaps.
//!
//! A new window opens on the workspace showing, on the output the pointer is
//! on, inside the room the shell's layers leave. It opens above and takes
//! the keyboard, as on any desktop. A dialog opens on its parent's workspace,
//! centred over its parent, and stays above it. Raising a window raises
//! its dialogs with it. Raising a dialog raises the windows it belongs
//! to beneath it. A parent that is not mapped is no parent. A parent that
//! unmaps passes its dialogs to its own parent. The parent may be another
//! client's window, named through xdg-foreign (`xdg_foreign.rs`).
//! A dialog takes the keyboard only if its parent has it. A window of the
//! person's that maps while they type, soon after a thread said it was
//! starting an app, opens beneath the window their keys go to and does not
//! take it (`window_actions.rs`). A new window
//! that does not get the keyboard, as one that maps while the session is
//! locked, wants attention, which the snapshot tells the shell, until it
//! gets it.

use crate::{
    State,
    geometry::Rect,
    identity::Identity,
    model::{
        ids::SurfaceId,
        modes::Mode,
        window_placement::{choose_slot, content_origin, is_guide, outer_frame},
        windows::{ResizeAnchor, Window},
        xdg::XdgRole,
    },
    windows::{LEVER_SETTINGS_APP_ID, NEW_WINDOW_OFFSET, NewWindowFocus, clamp_location, fit_axis},
};

impl State {
    /// A configured xdg surface committed its first buffer.
    pub(crate) fn map_xdg(&mut self, surface: SurfaceId) {
        let role = self.xdg[&surface].role;
        if let Some(xdg) = self.find_xdg_mut(surface) {
            xdg.mapped = true;
        }
        if self.idle_art_client(self.xdg[&surface].client) {
            self.update_outputs_of(surface);
            self.queue_redraw_all();
            return;
        }
        let launched = matches!(role, XdgRole::Toplevel { .. }) && self.opens_for_the_person(surface);
        if let XdgRole::Toplevel { .. } = role
            && !self.place_new_toplevel(surface, launched)
        {
            self.reconcile_toplevel_activated(surface);
            return;
        }
        self.update_outputs_of(surface);
        self.queue_redraw_for(surface);
        self.launches_mut().forget(surface);
        if launched {
            self.bring_launched_window(surface);
        } else {
            self.focus_new_window(surface);
        }
        let needs_size_configure = self.windows.iter().any(|window| {
            window.surface == surface
                && (window.restore.is_some()
                    || self.xdg_surface(surface).is_some_and(|xdg| {
                        xdg.sent_mode != Some(window.mode)
                            || window
                                .fitted
                                .is_some_and(|rect| xdg.sent_size != Some((rect.width, rect.height)))
                    }))
        });
        let needs_focus_configure = self.xdg_surface(surface).is_some_and(|xdg| {
            matches!(xdg.role, XdgRole::Toplevel { .. })
                && xdg.sent_activated != Some(self.keyboard_focus_surface() == Some(surface))
        });
        if needs_size_configure || needs_focus_configure {
            self.configure(surface);
        }
        self.window_shown(surface);
        // Mark unfocused human windows as needing attention, but not thread windows (shown in their agent workspace).
        let focused = self.keyboard_focus_surface().map(|focus| self.root_of(focus)) == Some(surface);
        if !launched && let Some(window) = self.window_mut(surface) {
            window.attention = !focused && window.thread.is_none();
        }
    }

    fn place_new_toplevel(&mut self, surface: SurfaceId, launched: bool) -> bool {
        if let Some(parent) = self.xdg[&surface].toplevel.parent {
            self.auto_restore_for_prompt(parent);
            self.closing_window_opened(parent, surface);
        }
        let thread = self.thread_of_surface_client(surface);
        let over = self.place_over_parent(surface);
        let made = thread.as_deref().map(|thread| self.ensure_agent_workspace(thread));
        let agent = made.filter(|_| over.is_none() && !launched);
        let output = over
            .map(|(output, _, _)| output)
            .or_else(|| self.output_for_new_window());
        if output.is_none() && agent.is_none() {
            return false;
        }
        let workspace = agent.unwrap_or_else(|| over.map_or(self.workspace(), |(_, _, workspace)| workspace));
        let (area, bounds) = match (agent, output) {
            (Some(id), _) => {
                let (Some(area), Some(bounds)) = (self.agent_workspace_rect(id), self.agent_placement_bounds(id))
                else {
                    return false;
                };
                (area, bounds)
            }
            (None, Some(output)) => (self.usable_area(output), self.placement_bounds(output)),
            (None, None) => return false,
        };
        let bounds = self.content_bounds(surface, bounds);
        let size = self.window_geometry(surface);
        let client = self.live_surface(surface).client;
        let centred = agent.is_none()
            && self.client(client).is_some_and(|c| c.identity == Identity::App)
            && self.xdg[&surface].toplevel.app_id == LEVER_SETTINGS_APP_ID;
        let requests = &self.xdg[&surface].toplevel;
        let mode = if requests.fullscreen {
            Mode::Fullscreen
        } else if requests.maximized {
            Mode::Maximized
        } else {
            Mode::Floating
        };
        let opening = self.opening_placement(surface, area, bounds);
        let fit = opening
            .and_then(|(_, size)| size)
            .or_else(|| self.fit_new_window_size(surface, bounds));
        let target = fit.unwrap_or((size.width, size.height));
        let fallback = (area.x + NEW_WINDOW_OFFSET.0, area.y + NEW_WINDOW_OFFSET.1);
        let mut resize_anchor = None;
        let location = match over {
            Some((_, location, _)) => location,
            None if centred => {
                let Some(output) = output else {
                    return false;
                };
                let (room, bounds) = match self.room_beside_drawer(output, size.width) {
                    Some((room, bounds)) => (room, self.content_bounds(surface, bounds)),
                    None => {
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
            None if agent.is_some() => {
                let count = self.windows.iter().filter(|w| w.workspace == workspace).count();
                let step = 32 * (count % 8) as i32;
                clamp_location((fallback.0 + step, fallback.1 + step), target, bounds)
            }
            None if mode != Mode::Floating => clamp_location(fallback, target, bounds),
            None => {
                let bar = self.bar_height(surface);
                let frame = outer_frame(Rect::new(fallback.0, fallback.1, target.0, target.1), bar);
                let desired = opening.map_or((frame.x, frame.y), |(placement, _)| {
                    let rect = placement.resolve(area);
                    (rect.x, rect.y)
                });
                let occupied = if is_guide(&requests.app_id) {
                    Vec::new()
                } else {
                    self.occupied_slots(workspace, output)
                };
                let slot = choose_slot(desired, (frame.width, frame.height), area, &occupied);
                let content = content_origin(slot, bar);
                let committed = (size.width, size.height);
                if let Some((placement, _)) = opening
                    && let Some(output) = output
                    && target != committed
                {
                    let base = clamp_location(content_origin(desired, bar), target, bounds);
                    resize_anchor = Some(ResizeAnchor::Opening {
                        output,
                        placement,
                        stagger: (content.0 - base.0, content.1 - base.1),
                    });
                    clamp_location(content, committed, bounds)
                } else {
                    clamp_location(content, target, bounds)
                }
            }
        };
        let restore = fit.filter(|&target| mode == Mode::Floating && target != (size.width, size.height));
        let icon = self.frame_icon(&self.xdg[&surface].toplevel.app_id);
        let icon_serial = self.next_icon_serial();
        self.windows.push(Window {
            surface,
            location,
            workspace,
            mode: crate::model::modes::Mode::Floating,
            minimized: false,
            floating: None,
            restore,
            icon,
            icon_serial,
            split: None,
            resize_anchor,
            fitted: None,
            requested: None,
            attention: false,
            thread,
        });
        self.check_workspace_preview_window(surface);
        if let Some(rect) = self.toplevel_mode_rect(surface, mode)
            && let Some(window) = self.window_mut(surface)
        {
            window.floating = Some(Rect::new(location.0, location.1, target.0, target.1));
            window.mode = mode;
            window.location = (rect.x, rect.y);
            window.fitted = Some(rect);
        }
        let client = self.live_surface(surface).client;
        crate::log::debug!(
            "window mapped client={client} app_id={} at={},{}",
            self.xdg[&surface].toplevel.app_id,
            location.0,
            location.1
        );
        true
    }

    fn occupied_slots(&self, workspace: u32, output: Option<u64>) -> Vec<(i32, i32)> {
        self.window_stack()
            .iter()
            .filter(|window| {
                window.workspace == workspace
                    && window.mode == Mode::Floating
                    && !window.minimized
                    && self.display_of_window(window.surface) == output
                    && self.window_is_shown(window.surface)
                    && self
                        .xdg_surface(window.surface)
                        .is_none_or(|xdg| !is_guide(&xdg.toplevel.app_id))
            })
            .map(|window| {
                let frame = outer_frame(self.window_rect(window), self.bar_height(window.surface));
                (frame.x, frame.y)
            })
            .collect()
    }

    fn reconcile_toplevel_activated(&mut self, surface: SurfaceId) {
        if self.xdg_surface(surface).is_some_and(|xdg| {
            matches!(xdg.role, XdgRole::Toplevel { .. })
                && xdg.sent_activated != Some(self.keyboard_focus_surface() == Some(surface))
        }) {
            self.configure(surface);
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

    /// If a newly mapped floating window is larger than `bounds`, returns the
    /// size to ask its client for, respecting its min/max size hints. Returns
    /// `None` if it already fits or its hints prevent shrinking further.
    fn fit_new_window_size(&self, surface: SurfaceId, bounds: Rect) -> Option<(i32, i32)> {
        let size = self.window_geometry(surface);
        if size.width <= bounds.width && size.height <= bounds.height {
            return None;
        }
        let (min, max) = self
            .xdg_surface(surface)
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
        let parent = self.xdg_surface(surface)?.toplevel.parent?;
        let parent = self.windows.iter().find(|window| window.surface == parent)?;
        let over = self.window_rect(parent);
        let (center_x, center_y) = (over.x + over.width / 2, over.y + over.height / 2);
        let output = self
            .outputs()
            .iter()
            .find(|output| output.rect().contains(center_x, center_y))
            .or_else(|| self.outputs().first())?
            .number;
        let bounds = self.content_bounds(surface, self.placement_bounds(output));
        let size = self.window_geometry(surface);
        let desired = (center_x - size.width / 2, center_y - size.height / 2);
        let location = clamp_location(desired, (size.width, size.height), bounds);
        Some((output, location, parent.workspace))
    }

    /// A new window opens above and takes the keyboard. A dialog, a window
    /// with a parent, does so only if its parent has the keyboard, so that
    /// it opens from the window the person is using. While the session is
    /// locked, no new window does.
    fn focus_new_window(&mut self, surface: SurfaceId) {
        match self.new_window_focus(surface) {
            NewWindowFocus::TakeKeyboard => {
                self.raise(surface);
                self.set_keyboard_focus(Some(surface));
            }
            NewWindowFocus::RaiseOnly => {
                self.raise(surface);
            }
            NewWindowFocus::YieldToTyping => {
                if let Some(typed_in) = self
                    .desktop_keyboard_focus()
                    .and_then(|focus| self.window_of_focus(focus))
                {
                    crate::log::info!(
                        "window mapped while the person types after a thread started an app: it leaves their keyboard where it is"
                    );
                    self.raise(typed_in);
                }
            }
            NewWindowFocus::Leave => {}
        }
    }

    /// An xdg surface unmapped or went away: drawn away where it was.
    pub(crate) fn unmap_xdg(&mut self, surface: SurfaceId) {
        let Some(client) = self.xdg_surface(surface).filter(|xdg| xdg.mapped).map(|xdg| xdg.client) else {
            return;
        };
        self.answer_unmapped_frames(surface);
        if self.idle_art_client(client) {
            let xdg = self.xdg_mut(surface);
            xdg.mapped = false;
            xdg.clear_sent_configure();
            self.update_outputs_of(surface);
            self.queue_redraw_all();
            return;
        }
        let was_shown = self.window_is_shown(surface);
        let was_regular_window =
            self.windows.iter().any(|window| window.surface == surface) && !self.is_agent_window(surface);
        let outputs = self.outputs_showing(surface);
        let framed = self.shown_frame(surface);
        if let Some(xdg) = self.find_xdg_mut(surface) {
            xdg.mapped = false;
            xdg.clear_sent_configure();
        }
        let thread = self.window_thread(surface).map(str::to_string);
        let workspace = self.workspace_of(surface);
        self.windows.retain(|window| window.surface != surface);
        self.closing_window_went(surface);
        self.agent_window_closed(thread.as_deref(), workspace);
        self.pass_children_up(surface);
        self.drag_surface_unmapped(surface);
        if was_regular_window {
            self.drop_window_focus_from(surface);
        } else {
            self.drop_focus_from(surface);
        }
        self.shares_window_closed(surface, was_shown);
        self.agent_input_window_closed(surface, was_shown);
        self.shares_agent_surface_check();
        self.update_outputs_of(surface);
        for output in outputs {
            self.queue_redraw(output);
        }
        self.queue_redraw_if_reframed(surface, framed);
    }

    /// A toplevel unmapped: its children are managed as though its own
    /// parent, or none, were theirs, as xdg-shell has it. Mapping it again
    /// does not bring them back. A parent that crossed between clients
    /// through an import is still held by that import: the child's own, or
    /// else the one that held the unmapped window's parent. A child that
    /// would cross two imports to reach its new parent is left with none.
    fn pass_children_up(&mut self, surface: SurfaceId) {
        let Some(grandparent) = self.xdg_surface(surface).map(|xdg| xdg.toplevel.parent) else {
            return;
        };
        let holders = self.foreign.given.get(&surface).cloned();
        let children: Vec<SurfaceId> = self
            .xdg
            .iter()
            .filter(|(_, xdg)| xdg.toplevel.parent == Some(surface))
            .map(|(child, _)| *child)
            .collect();
        for child in children {
            if let Some(xdg) = self.find_xdg_mut(child) {
                xdg.toplevel.parent = grandparent;
            }
            let own = self.foreign.given.contains_key(&child);
            match &holders {
                _ if grandparent.is_none() => self.foreign.parent_changed(child),
                Some(_) if own => {
                    if let Some(xdg) = self.find_xdg_mut(child) {
                        xdg.toplevel.parent = None;
                    }
                    self.foreign.parent_changed(child);
                }
                _ if own => {}
                Some(holders) => {
                    self.foreign.given.insert(child, holders.clone());
                }
                None => self.foreign.parent_changed(child),
            }
            self.queue_redraw_for_frame(child);
        }
    }
}
