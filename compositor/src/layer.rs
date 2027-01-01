//! The shell's layer surfaces: `zwlr_layer_shell_v1` and
//! `zwlr_layer_surface_v1`.
//!
//! The table offers layer shell to the shell alone, so
//! every layer surface is the shell's: the wallpaper, the bar, the dock, the
//! launcher. Each sits on one output, in one of four layers. The background
//! and bottom layers are drawn below the windows, and the top and overlay
//! layers above them.
//!
//! A layer surface is placed by its anchors and margins, and may reserve an
//! exclusive zone along the edge it is anchored to. What is left is the
//! output's usable area, where windows open. Layers are ordered by when they
//! were last mapped, so a kept layer mapped anew sits above layers that were
//! already open.

use std::borrow::Cow;

use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    geometry::Rect,
    model::{
        ids::{ClientId, SurfaceId},
        layer::{
            CAPTURE_NAMESPACE, CAPTURE_NOTICE_NAMESPACE, CAPTURE_PINS_NAMESPACE, CAPTURE_STATUS_NAMESPACE,
            LayerSurface, Placement, ScreenshotOutput, floats_over_fullscreen,
        },
        surface::{Role, ShownState},
    },
};

/// The `zwlr_layer_shell_v1` version Fulcrum offers.
pub(crate) const LAYER_SHELL_VERSION: u32 = 4;

use zwlr_layer_surface_v1::anchor as edge;

impl State {
    pub(crate) fn layer_shell_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        version: u32,
        request: zwlr_layer_shell_v1::Request,
    ) -> Result<(), ProtocolError> {
        let zwlr_layer_shell_v1::Request::GetLayerSurface {
            id,
            surface,
            output,
            layer,
            namespace,
        } = request
        else {
            return Ok(());
        };
        let fail = |code, message: String| ProtocolError { object, code, message };
        if layer > zwlr_layer_shell_v1::layer::OVERLAY {
            return Err(fail(
                zwlr_layer_shell_v1::error::INVALID_LAYER,
                format!("unknown layer {layer}"),
            ));
        }
        let surface_id = self.checked_surface(client_id, surface);
        if self.surfaces[&surface_id].role != Role::None {
            return Err(fail(
                zwlr_layer_shell_v1::error::ROLE,
                format!("wl_surface#{} already has a role", surface.0),
            ));
        }
        if self.surfaces[&surface_id].current.content.is_some() {
            return Err(fail(
                zwlr_layer_shell_v1::error::ALREADY_CONSTRUCTED,
                format!("wl_surface#{} already has a buffer", surface.0),
            ));
        }
        let named = output.map(
            |output| match self.connected_client(client_id).objects[&output.0].kind {
                ObjectKind::Output(number) => number,
                _ => unreachable!("the dispatch checked the argument's interface"),
            },
        );
        let is_card = namespace == CAPTURE_NOTICE_NAMESPACE;
        let pinned = self.screenshot_output.and_then(ScreenshotOutput::for_card);
        let overlay_is_up = self.layers.iter().any(|layer| layer.namespace == CAPTURE_NAMESPACE);
        if is_card
            && (named.is_none() || !overlay_is_up)
            && matches!(self.screenshot_output, Some(ScreenshotOutput::Preview(..)))
        {
            self.screenshot_output = None;
        }
        let there = |number: &u64| self.outputs().iter().any(|output| output.number == *number);
        let output = match named {
            Some(number) if there(&number) => number,
            Some(_) if is_card => self.output_for_new_window().unwrap_or(0),
            Some(_) => 0,
            // Default `None` output to the summon/first output; close immediately if none exist.
            None if namespace == CAPTURE_NAMESPACE => match self.screenshot_output {
                Some(ScreenshotOutput::Capture(number, since)) if there(&number) => {
                    self.screenshot_output = Some(ScreenshotOutput::Preview(number, Some(since)));
                    number
                }
                _ => 0,
            },
            None if namespace == CAPTURE_STATUS_NAMESPACE => self.output_for_new_window().unwrap_or(0),
            None if is_card => pinned
                .filter(there)
                .or_else(|| self.output_for_new_window())
                .unwrap_or(0),
            None if namespace == crate::agent::AGENT_NAMESPACE => self.output_for_agent_surface().unwrap_or(0),
            None if floats_over_fullscreen(&namespace) => self.output_for_mark_overlay().unwrap_or(0),
            None if namespace == crate::model::clipboard::QUOTE_NAMESPACE
                || namespace == crate::model::clipboard::QUOTE_LANDING_NAMESPACE =>
            {
                self.output_for_quote_surface().unwrap_or(0)
            }
            None => self.outputs().first().map_or(0, |output| output.number),
        };
        let client = self.dispatching_client(client_id);
        client.create(
            id,
            Cow::Borrowed(zwlr_layer_surface_v1::NAME),
            Some(&zwlr_layer_surface_v1::INFO),
            version,
            ObjectKind::Layer(surface_id),
        )?;
        if let Some(surface) = self.find_surface_mut(surface_id) {
            surface.role = Role::Layer;
        }
        let placement = Placement {
            layer,
            ..Default::default()
        };
        self.layers.push(LayerSurface {
            surface: surface_id,
            client: client_id,
            object: id.0,
            output,
            namespace,
            pending: placement,
            current: placement,
            configure_size: (0, 0),
            rect: Rect::default(),
            sent: Vec::new(),
            pending_resize: None,
            configured: false,
            initial_commit: false,
            mapped: false,
        });
        if output == 0 {
            self.close_layer(surface_id);
        }
        Ok(())
    }

    fn layer_mut(&mut self, surface: SurfaceId) -> Option<&mut LayerSurface> {
        self.layers.iter_mut().find(|layer| layer.surface == surface)
    }

    pub(crate) fn layer_surface_request(
        &mut self,
        object: u32,
        surface: SurfaceId,
        request: zwlr_layer_surface_v1::Request,
    ) -> Result<(), ProtocolError> {
        use zwlr_layer_surface_v1::{Request, error};
        let fail = |code, message: &str| ProtocolError {
            object,
            code,
            message: message.to_string(),
        };
        if matches!(request, Request::Destroy) {
            self.forget_layer(surface);
            return Ok(());
        }
        if let Request::GetPopup { popup } = request {
            let client = self.layer_of(surface).map(|layer| layer.client);
            let popup_surface = client.and_then(|client| match self.connected_client(client).objects[&popup.0].kind {
                ObjectKind::Popup(popup) => Some(popup),
                _ => None,
            });
            if let Some(popup) = popup_surface {
                self.adopt_popup(popup, surface);
            }
            return Ok(());
        }
        let Some(layer) = self.layer_mut(surface) else {
            return Ok(());
        };
        match request {
            Request::SetSize { width, height } => layer.pending.size = (width, height),
            Request::SetAnchor { anchor } => {
                if anchor > (edge::TOP | edge::BOTTOM | edge::LEFT | edge::RIGHT) {
                    return Err(fail(error::INVALID_ANCHOR, "an unknown anchor"));
                }
                layer.pending.anchor = anchor;
            }
            Request::SetExclusiveZone { zone } => layer.pending.exclusive_zone = zone,
            Request::SetMargin {
                top,
                right,
                bottom,
                left,
            } => layer.pending.margin = (top, right, bottom, left),
            Request::SetKeyboardInteractivity { keyboard_interactivity } => {
                if keyboard_interactivity > zwlr_layer_surface_v1::keyboard_interactivity::ON_DEMAND {
                    return Err(fail(
                        error::INVALID_KEYBOARD_INTERACTIVITY,
                        "an unknown keyboard interactivity",
                    ));
                }
                layer.pending.keyboard = keyboard_interactivity;
            }
            Request::SetLayer { layer: kind } => {
                if kind > zwlr_layer_shell_v1::layer::OVERLAY {
                    return Err(ProtocolError {
                        object,
                        code: zwlr_layer_shell_v1::error::INVALID_LAYER,
                        message: format!("unknown layer {kind}"),
                    });
                }
                layer.pending.layer = kind;
            }
            Request::AckConfigure { serial } => {
                let Some(at) = layer.sent.iter().position(|sent| *sent == serial) else {
                    return Err(fail(
                        error::INVALID_SURFACE_STATE,
                        "an acknowledgement of a serial never sent",
                    ));
                };
                layer.sent.drain(..=at);
                layer.configured = true;
            }
            Request::SetExclusiveEdge { .. } => {}
            Request::Destroy | Request::GetPopup { .. } => unreachable!("handled above"),
        }
        Ok(())
    }

    pub(crate) fn layer_input_cleared(&mut self, surface: SurfaceId) {
        if self.desktop_keyboard_focus() == Some(surface)
            && self
                .layer_of(surface)
                .is_some_and(|layer| layer.mapped && layer.namespace == CAPTURE_PINS_NAMESPACE)
        {
            self.drop_window_focus_from(surface);
        }
    }

    /// After a commit on a layer surface: the placement becomes current,
    /// the output is arranged again, and the initial commit after setup or unmapping gets a configure.
    pub(crate) fn layer_committed(&mut self, surface: SurfaceId, detached: bool) -> Result<(), ProtocolError> {
        let has_buffer = self
            .surface(surface)
            .is_some_and(|surface| surface.current.content.is_some());
        let Some(layer) = self.layer_mut(surface) else {
            return Ok(());
        };
        let object = layer.object;
        let placement = layer.pending;
        let horizontal = edge::LEFT | edge::RIGHT;
        let vertical = edge::TOP | edge::BOTTOM;
        if (placement.size.0 == 0 && placement.anchor & horizontal != horizontal)
            || (placement.size.1 == 0 && placement.anchor & vertical != vertical)
        {
            return Err(ProtocolError {
                object,
                code: zwlr_layer_surface_v1::error::INVALID_SIZE,
                message: "a size of zero needs the surface anchored to both opposite edges".into(),
            });
        }
        let pins = layer.namespace == CAPTURE_PINS_NAMESPACE;
        let moving_cards = pins && layer.mapped && has_buffer && layer.current == placement;
        let focus_changed = layer.mapped != has_buffer
            || (has_buffer && (layer.current.keyboard != placement.keyboard || layer.current.layer != placement.layer));
        layer.current = placement;
        if !layer.initial_commit {
            if has_buffer {
                return Err(ProtocolError {
                    object,
                    code: zwlr_layer_surface_v1::error::INVALID_SURFACE_STATE,
                    message: "a buffer was committed before the first configure".into(),
                });
            }
            layer.initial_commit = true;
            let output = layer.output;
            self.arrange(output, false);
            self.configure_layer(surface);
            return Ok(());
        }
        if !layer.configured && has_buffer {
            return Err(ProtocolError {
                object,
                code: zwlr_layer_surface_v1::error::INVALID_SURFACE_STATE,
                message: "a buffer was committed before a configure was acknowledged".into(),
            });
        }
        let was_mapped = layer.mapped;
        let newly_mapped = has_buffer && !was_mapped;
        layer.mapped = has_buffer;
        if (was_mapped || detached) && !has_buffer {
            layer.initial_commit = false;
            layer.configured = false;
            layer.sent.clear();
            layer.pending_resize = None;
        }
        let output = layer.output;
        let takes_keys = layer.takes_keys();
        let asks_for_every_key = layer.asks_for_every_key();
        if newly_mapped
            && layer.namespace == CAPTURE_NAMESPACE
            && let Some(ScreenshotOutput::Preview(_, since)) = &mut self.screenshot_output
        {
            *since = None;
        }
        if newly_mapped && let Some(pos) = self.layers.iter().position(|entry| entry.surface == surface) {
            let entry = self.layers.remove(pos);
            if pins {
                self.layers.insert(0, entry);
            } else {
                self.layers.push(entry);
            }
        }
        if !has_buffer {
            self.forget_surface_first_draws(surface);
            if let Some(state) = self.find_surface_mut(surface) {
                state.first_counted_commit = None;
                if was_mapped && state.shown == ShownState::Shown {
                    state.shown = ShownState::ReshowPending;
                }
            }
        }
        if !moving_cards {
            self.rearrange(output);
        }
        if !has_buffer {
            self.drop_layer_focus(surface, pins);
            self.shares_agent_surface_check();
        } else if focus_changed {
            if !takes_keys && self.desktop_keyboard_focus() == Some(surface) {
                self.forget_desktop_keyboard_focus();
            }
            if asks_for_every_key && self.is_lock_screen(surface) {
                self.set_keyboard_focus(Some(surface));
            }
            self.refresh_keyboard_focus();
            self.lock_layer_shown(surface);
        }
        if newly_mapped {
            self.layer_shown(surface);
        }
        self.queue_redraw(output);
        Ok(())
    }

    /// Places an output's layer surfaces again after the output changed, and
    /// configures each one whose size that changed.
    pub(crate) fn rearrange(&mut self, output: u64) {
        self.arrange(output, true);
    }

    pub(crate) fn apply_layer_resize(&mut self, surface: SurfaceId, serial: u32) {
        if let Some(layer) = self.layer_mut(surface)
            && layer.pending_resize == Some(serial)
        {
            layer.pending_resize = None;
        }
    }

    fn configure_layer(&mut self, surface: SurfaceId) {
        let serial = self.next_serial();
        let Some(layer) = self.layer_mut(surface) else {
            return;
        };
        if layer.mapped {
            layer.pending_resize = Some(serial);
        }
        layer.sent.push(serial);
        let (client, object, (width, height)) = (layer.client, layer.object, layer.configure_size);
        if let Some(client) = self.client_mut(client) {
            client.send(
                object,
                zwlr_layer_surface_v1::Event::Configure { serial, width, height },
            );
        }
    }

    /// Places every layer surface of an output, and works out its usable
    /// area.
    fn arrange(&mut self, output: u64, configure_changes: bool) {
        let Some(full) = self
            .outputs()
            .iter()
            .find(|candidate| candidate.number == output)
            .map(crate::model::output::Output::rect)
        else {
            return;
        };
        let mut usable = full;
        let mut changed = Vec::new();
        for kind in 0..=zwlr_layer_shell_v1::layer::OVERLAY {
            for layer in self
                .layers
                .iter_mut()
                .filter(|layer| layer.output == output && layer.initial_commit && layer.current.layer == kind)
            {
                let placement = layer.current;
                let bounds = if placement.exclusive_zone == -1 { full } else { usable };
                layer.rect = place(&placement, bounds);
                let size = (layer.rect.width as u32, layer.rect.height as u32);
                if configure_changes && layer.configured && size != layer.configure_size {
                    changed.push(layer.surface);
                }
                layer.configure_size = size;
                if layer.mapped
                    && placement.anchor & (edge::LEFT | edge::RIGHT) == edge::RIGHT
                    && let Some(surface) = self.surfaces.get(&layer.surface)
                {
                    let width = surface.current.size().0;
                    layer.rect.x += layer.rect.width - width;
                    layer.rect.width = width;
                }
                if placement.exclusive_zone > 0 {
                    usable = reserve(usable, &placement);
                }
            }
        }
        self.usable.insert(output, usable);
        self.refit_windows(output);
        self.agent_workspaces_outputs_changed();
        let windows: Vec<SurfaceId> = self.window_stack().iter().map(|window| window.surface).collect();
        for surface in windows {
            self.update_outputs_of(surface);
        }
        for surface in changed {
            self.configure_layer(surface);
        }
    }

    /// A layer surface is gone, or its client is.
    pub(crate) fn forget_layer(&mut self, surface: SurfaceId) {
        let Some(index) = self.layers.iter().position(|layer| layer.surface == surface) else {
            return;
        };
        self.answer_unmapped_frames(surface);
        let layer = self.layers.remove(index);
        self.drag_surface_unmapped(surface);
        if let Some(surface) = self.find_surface_mut(surface)
            && surface.role == Role::Layer
        {
            surface.role = Role::None;
        }
        self.drop_layer_focus(surface, layer.namespace == CAPTURE_PINS_NAMESPACE);
        self.shares_agent_surface_check();
        self.forget_popups_of(surface);
        self.arrange(layer.output, false);
        self.queue_redraw(layer.output);
    }

    /// The output a layer surface is on went away: it is closed, and the
    /// shell may make it again on another.
    pub(crate) fn close_layer(&mut self, surface: SurfaceId) {
        let Some(layer) = self.layer_mut(surface) else {
            return;
        };
        layer.mapped = false;
        let (client, object) = (layer.client, layer.object);
        let pins = layer.namespace == CAPTURE_PINS_NAMESPACE;
        if let Some(client) = self.client_mut(client) {
            client.send(object, zwlr_layer_surface_v1::Event::Closed);
        }
        self.answer_unmapped_frames(surface);
        self.drag_surface_unmapped(surface);
        self.drop_layer_focus(surface, pins);
        self.shares_agent_surface_check();
    }

    fn drop_layer_focus(&mut self, surface: SurfaceId, pins: bool) {
        if pins {
            self.drop_window_focus_from(surface);
        } else {
            self.drop_focus_from(surface);
        }
    }

    /// Each mapped layer surface's namespace and place, in stacking order.
    #[cfg(any(test, feature = "test-support"))]
    pub fn layer_rects_by_namespace(&self) -> Vec<(String, Rect)> {
        self.layers
            .iter()
            .filter(|layer| layer.mapped)
            .map(|layer| (layer.namespace.clone(), layer.rect))
            .collect()
    }
}

/// Where a layer surface goes inside `bounds`, by its anchors, margins, and
/// size. A size of zero stretches between the anchored edges.
fn place(placement: &Placement, bounds: Rect) -> Rect {
    let (top, right, bottom, left) = placement.margin;
    let anchored = |side| placement.anchor & side != 0;
    let width = if placement.size.0 == 0 {
        bounds.width - left - right
    } else {
        placement.size.0 as i32
    };
    let height = if placement.size.1 == 0 {
        bounds.height - top - bottom
    } else {
        placement.size.1 as i32
    };
    let x = match (anchored(edge::LEFT), anchored(edge::RIGHT)) {
        (true, false) => bounds.x + left,
        (false, true) => bounds.x + bounds.width - right - width,
        (true, true) if placement.size.0 == 0 => bounds.x + left,
        _ => bounds.x + (bounds.width - width) / 2,
    };
    let y = match (anchored(edge::TOP), anchored(edge::BOTTOM)) {
        (true, false) => bounds.y + top,
        (false, true) => bounds.y + bounds.height - bottom - height,
        (true, true) if placement.size.1 == 0 => bounds.y + top,
        _ => bounds.y + (bounds.height - height) / 2,
    };
    Rect::new(x, y, width.max(0), height.max(0))
}

/// The usable area after a layer reserves its exclusive zone along the one
/// edge it is anchored to. A layer anchored to two opposite edges, or to no
/// edge, or to a corner, reserves nothing, as in wlroots.
fn reserve(usable: Rect, placement: &Placement) -> Rect {
    let (top, right, bottom, left) = placement.margin;
    let zone = placement.exclusive_zone;
    let all = edge::TOP | edge::BOTTOM | edge::LEFT | edge::RIGHT;
    let edge_of = match placement.anchor {
        a if a == edge::TOP || a == all & !edge::BOTTOM => Some(edge::TOP),
        a if a == edge::BOTTOM || a == all & !edge::TOP => Some(edge::BOTTOM),
        a if a == edge::LEFT || a == all & !edge::RIGHT => Some(edge::LEFT),
        a if a == edge::RIGHT || a == all & !edge::LEFT => Some(edge::RIGHT),
        _ => None,
    };
    match edge_of {
        Some(edge::TOP) => Rect::new(
            usable.x,
            usable.y + zone + top,
            usable.width,
            usable.height - zone - top,
        ),
        Some(edge::BOTTOM) => Rect::new(usable.x, usable.y, usable.width, usable.height - zone - bottom),
        Some(edge::LEFT) => Rect::new(
            usable.x + zone + left,
            usable.y,
            usable.width - zone - left,
            usable.height,
        ),
        Some(edge::RIGHT) => Rect::new(usable.x, usable.y, usable.width - zone - right, usable.height),
        _ => usable,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::{
        agent::{AGENT_NAMESPACE, MARK_NAMESPACE},
        json::{Value, parse_object},
        lock::LOCK_NAMESPACE,
        model::{
            clipboard::{QUOTE_LANDING_NAMESPACE, QUOTE_NAMESPACE},
            layer::{
                LAUNCHER_NAMESPACE, NOTIFICATIONS_NAMESPACE, RECORDING_CAMERA_NAMESPACE, RECORDING_COUNTDOWN_NAMESPACE,
                RECORDING_FLOATING_MARK_NAMESPACE, RECORDING_MARK_NAMESPACE, RECORDING_MENU_NAMESPACE,
            },
        },
    };

    #[test]
    fn the_layers_fulcrum_knows_by_name_match_the_shared_list() {
        let written = parse_object(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/shell-layers/namespaces.json"
        )))
        .unwrap();
        let known = [
            ("agent", AGENT_NAMESPACE),
            ("launcher", LAUNCHER_NAMESPACE),
            ("mark", MARK_NAMESPACE),
            ("lock", LOCK_NAMESPACE),
            ("capture", CAPTURE_NAMESPACE),
            ("capture_notice", CAPTURE_NOTICE_NAMESPACE),
            ("capture_status", CAPTURE_STATUS_NAMESPACE),
            ("capture_pins", CAPTURE_PINS_NAMESPACE),
            ("notifications", NOTIFICATIONS_NAMESPACE),
            ("recording_camera", RECORDING_CAMERA_NAMESPACE),
            ("recording_countdown", RECORDING_COUNTDOWN_NAMESPACE),
            ("recording_floating_mark", RECORDING_FLOATING_MARK_NAMESPACE),
            ("recording_mark", RECORDING_MARK_NAMESPACE),
            ("recording_menu", RECORDING_MENU_NAMESPACE),
            ("quote", QUOTE_NAMESPACE),
            ("quote_landing", QUOTE_LANDING_NAMESPACE),
        ]
        .map(|(surface, namespace)| (surface.to_string(), Value::String(namespace.to_string())));
        assert_eq!(written, BTreeMap::from(known));
    }

    fn placement(size: (u32, u32), anchor: u32, zone: i32) -> Placement {
        Placement {
            size,
            anchor,
            exclusive_zone: zone,
            ..Default::default()
        }
    }

    #[test]
    fn a_bar_stretches_across_the_top_and_reserves_its_height() {
        let output = Rect::new(0, 0, 1280, 800);
        let bar = placement((0, 44), edge::TOP | edge::LEFT | edge::RIGHT, 44);
        assert_eq!(place(&bar, output), Rect::new(0, 0, 1280, 44));
        assert_eq!(reserve(output, &bar), Rect::new(0, 44, 1280, 756));
    }

    #[test]
    fn a_dock_anchored_to_the_bottom_alone_is_centred_and_reserves_its_height() {
        let output = Rect::new(0, 0, 1280, 800);
        let dock = placement((400, 96), edge::BOTTOM, 96);
        assert_eq!(place(&dock, output), Rect::new(440, 704, 400, 96));
        assert_eq!(reserve(output, &dock), Rect::new(0, 0, 1280, 704));
    }

    #[test]
    fn a_corner_or_a_whole_screen_reserves_nothing() {
        let output = Rect::new(0, 0, 100, 100);
        for anchor in [
            edge::TOP | edge::LEFT,
            edge::TOP | edge::BOTTOM | edge::LEFT | edge::RIGHT,
            0,
        ] {
            assert_eq!(reserve(output, &placement((10, 10), anchor, 10)), output);
        }
    }

    #[test]
    fn margins_move_a_layer_in_from_its_edge() {
        let output = Rect::new(0, 0, 100, 100);
        let mut layer = placement((10, 10), edge::RIGHT, 0);
        layer.margin = (0, 5, 0, 0);
        assert_eq!(place(&layer, output), Rect::new(85, 45, 10, 10));
    }
}
