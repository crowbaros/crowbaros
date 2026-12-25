//! Outputs: each display the compositor shows the desktop on, and its
//! `wl_output` global.
//!
//! A backend adds an output for each display it lights, and a test adds its
//! own. Outputs sit side by side, left to right.
//!
//! Each has a scale from 1 to 3 in steps of 0.05 (5%), kept in
//! 120ths as fractional scale counts. The desktop is in logical units: an
//! output covers its pixels over its scale, and the scene is drawn at its
//! pixels (see `scene.rs`). A client hears the scale rounded up as
//! `wl_output.scale`, and the scale itself as its surface's preferred
//! fractional scale.

use std::time::{Duration, Instant};

use fulcrum_wire::protocol::{
    wayland::{wl_display, wl_output},
    xdg_output_unstable_v1::{zxdg_output_manager_v1, zxdg_output_v1},
};

use crate::{
    State,
    client::{Client, ObjectKind, ProtocolError},
    event_loop::TimerKey,
    json::quote,
    model::{
        globals::GlobalKind,
        ids::ClientId,
        output::{Output, PLACE_LIMIT, SCALE_ONE, TrialPhase, valid_scale_120},
    },
};

/// Debounce delay before writing interactive display-scale changes to disk.
pub(crate) const LAYOUT_SAVE_DEBOUNCE: Duration = Duration::from_millis(350);

/// The `wl_output` version Fulcrum offers: name and description included.
pub(crate) const OUTPUT_VERSION: u32 = 4;

impl State {
    /// Adds an output to the right of the others, or at the farthest place a
    /// display may have, and its global. `refresh` is in millihertz.
    pub fn add_output(&mut self, name: &str, size: (i32, i32), refresh: i32) -> u64 {
        self.next_output += 1;
        let number = self.next_output;
        let x = self
            .outputs
            .iter()
            .map(Output::rect)
            .map(|rect| rect.x + rect.width)
            .max()
            .unwrap_or(0)
            .min(PLACE_LIMIT);
        let global = self.add_global(&wl_output::INFO, OUTPUT_VERSION, GlobalKind::Output(number));
        self.outputs.push(Output {
            number,
            name: name.to_string(),
            identity: name.to_string(),
            modes: vec![(size.0, size.1, refresh)],
            size,
            refresh,
            position: (x, 0),
            scale_120: SCALE_ONE,
            physical_mm: (0, 0),
            scale_explicit: false,
            mode_unconfirmed: false,
            trial: None,
            frame_retry: None,
            scale: 1,
            global,
            redraw: crate::model::redraw::Redraw::Idle,
            draws: 0,
            presented: 0,
            flipping: None,
            presenting: Vec::new(),
        });
        self.queue_redraw(number);
        self.emit_outputs_changed();
        self.agent_workspaces_outputs_changed();
        self.ask_on_outputs_changed();
        number
    }

    /// Removes an output and its global.
    pub fn remove_output(&mut self, number: u64) {
        let Some(index) = self.outputs.iter().position(|output| output.number == number) else {
            return;
        };
        if self.outputs[index].trial.is_some() {
            self.layout.clear_pending(number);
            self.finish_output_trial(number, true);
        }
        let pending = self.layout.take_pending();
        let mut flushed_removed = false;
        for id in pending {
            if id == number {
                let output = &self.outputs[index];
                self.layout.stage(&output.identity, self.layout.placement(output));
                flushed_removed = true;
            } else {
                self.layout.mark_pending(id);
            }
        }
        if flushed_removed {
            self.layout.flush();
        }
        if !self.layout.has_pending()
            && let Some(timer) = self.layout.take_timer()
        {
            self.cancel_timer(timer);
        }
        let had_idle_view = self.idle_view(number).is_some();
        let output = self.outputs.remove(index);
        if let Some(retry) = output.frame_retry {
            self.cancel_timer(retry);
        }
        if self.outputs.is_empty() || (had_idle_view && !self.showing_idle_art()) {
            self.defer_idle_art();
        }
        self.clear_output_redraw(number);
        self.forget_output_first_draws(number);
        self.shares_display_removed(&output.name);
        self.agent_input_display_removed();
        self.emit_outputs_changed();
        self.remove_global(output.global);
        // The frame it was showing never will be.
        let mut by_client: std::collections::HashMap<ClientId, Vec<u32>> = std::collections::HashMap::new();
        for (client, feedback) in &output.presenting {
            by_client.entry(*client).or_default().push(*feedback);
        }
        for (client, feedbacks) in by_client {
            self.discard_feedback(client, feedbacks);
        }
        self.usable.remove(&number);
        let closed: Vec<_> = self
            .layers
            .iter()
            .filter(|layer| layer.output == number)
            .map(|layer| layer.surface)
            .collect();
        for surface in closed {
            self.close_layer(surface);
        }
        if let Some(first) = self.outputs.first().map(|output| output.number) {
            let area = self.usable_area(first);
            let bounds: Vec<_> = self.outputs.iter().map(Output::rect).collect();
            let splits: std::collections::HashMap<_, _> = self
                .windows
                .iter()
                .filter(|w| w.tile().is_some() && bounds[0].contains(w.location.0, w.location.1))
                .map(|w| (w.workspace, w.split))
                .collect();
            let mut relocated = Vec::new();
            for window in &mut self.windows {
                // Agent workspaces need no display and move together below.
                if crate::agent_workspaces::is_agent_workspace(window.workspace) {
                    continue;
                }
                if !bounds
                    .iter()
                    .any(|rect| rect.contains(window.location.0, window.location.1))
                {
                    window.location = (
                        area.x + crate::windows::NEW_WINDOW_OFFSET.0,
                        area.y + crate::windows::NEW_WINDOW_OFFSET.1,
                    );
                    if window.tile().is_some()
                        && let Some(split) = splits.get(&window.workspace)
                    {
                        window.split = *split;
                    }
                    relocated.push(window.surface);
                }
            }
            for surface in relocated {
                let resizing = self.resizing(surface);
                self.cancel_grab_for(surface);
                self.fit_moved_window(surface);
                if resizing && self.mode_of(surface) == crate::model::modes::Mode::Floating {
                    self.configure(surface);
                }
            }
        }
        self.agent_workspaces_outputs_changed();
        let windows: Vec<_> = self.window_stack().iter().map(|window| window.surface).collect();
        for surface in windows {
            self.update_outputs_of(surface);
        }
        self.update_fractional_scales();
        self.prune_cursors_to_active_scales();
        self.ask_on_outputs_changed();
        self.queue_redraw_all();
    }

    /// Changes an output's size, as when its mode changes or the window the
    /// nested backend draws into is resized. The outputs to its right move
    /// along, each client is told, and the layer surfaces are placed again.
    pub fn resize_output(&mut self, number: u64, size: (i32, i32)) {
        self.reshape_output(number, |output| output.size = size);
    }

    /// An output now shows another mode: width, height, and refresh in
    /// millihertz.
    pub(crate) fn set_output_mode(&mut self, number: u64, mode: (i32, i32, i32), requested_scale: Option<u32>) {
        self.clear_frame_retry(number);
        let scale = requested_scale.or_else(|| {
            self.outputs
                .iter()
                .find(|output| output.number == number && !output.scale_explicit)
                .map(|output| crate::default_scale::default_scale_120((mode.0, mode.1), output.physical_mm))
        });
        if let Some(scale) = scale {
            self.load_cursors_for_scale(scale);
        }
        self.reset_output_pacing(number);
        self.reshape_output(number, |output| {
            output.size = (mode.0, mode.1);
            output.refresh = mode.2;
            if let Some(scale) = scale {
                output.set_scale(scale, requested_scale.is_some());
            }
        });
    }

    pub(crate) fn retake_output_modes(
        &mut self,
        backend: &mut dyn crate::state::Backend,
        number: u64,
        modes: impl IntoIterator<Item = (i32, i32, i32)>,
    ) -> Vec<(i32, i32, i32)> {
        if self
            .outputs
            .iter()
            .any(|output| output.number == number && output.trial.is_some())
        {
            return Vec::new();
        }
        let mut attempts = modes.into_iter();
        while let Some(mode) = attempts.next() {
            match backend.set_mode(self, number, mode) {
                Ok(()) => {
                    self.set_output_mode(number, mode, None);
                    return attempts.collect();
                }
                Err(error) => {
                    self.preserve_saved_mode(number);
                    crate::log::warning!("could not show output {number} in its new mode: {error}");
                }
            }
        }
        Vec::new()
    }

    pub(crate) fn preserve_saved_mode(&mut self, number: u64) {
        if let Some(output) = self.outputs.iter_mut().find(|o| o.number == number) {
            output.mode_unconfirmed = true;
        }
    }

    pub(crate) fn output_trial_active(&self) -> bool {
        self.outputs.iter().any(|output| output.trial.is_some())
    }

    pub(crate) fn schedule_output_revert(&mut self, number: u64, after: Duration) {
        let retry = self.set_timer(Instant::now() + after, TimerKey::OutputTrial(number));
        if let Some(trial) = self
            .outputs
            .iter_mut()
            .find(|o| o.number == number)
            .and_then(|o| o.trial.as_mut())
        {
            trial.phase = TrialPhase::Restoring;
            let previous = std::mem::replace(&mut trial.timer, retry);
            self.cancel_timer(previous);
        } else {
            self.cancel_timer(retry);
        }
    }

    pub(crate) fn schedule_frame_retry(&mut self, number: u64) {
        if let Some(index) = self
            .outputs
            .iter()
            .position(|output| output.number == number && output.frame_retry.is_none())
        {
            let at = Instant::now() + Duration::from_millis(100);
            self.outputs[index].frame_retry = Some(self.set_timer(at, TimerKey::RetryFrame(number)));
        }
    }

    pub(crate) fn retry_frame(&mut self, number: u64) {
        if let Some(output) = self.outputs.iter().find(|output| output.number == number)
            && output.frame_retry.is_some_and(|timer| !self.timer_is_set(timer))
            && output.trial.as_ref().is_none_or(|trial| !trial.reverting())
        {
            self.queue_redraw(number);
        }
    }

    fn clear_frame_retry(&mut self, number: u64) {
        if let Some(retry) = self
            .outputs
            .iter_mut()
            .find(|output| output.number == number)
            .and_then(|output| output.frame_retry.take())
        {
            self.cancel_timer(retry);
        }
    }

    pub(crate) fn output_mode_shown(&mut self, number: u64) {
        self.clear_frame_retry(number);
        if let Some(output) = self.outputs.iter_mut().find(|output| output.number == number)
            && let Some(trial) = &output.trial
            && trial.reverting()
            && output.mode() != trial.applied
        {
            let restored = output.mode() == trial.previous;
            output.mode_unconfirmed |= !restored;
            self.finish_output_trial(number, restored);
        }
    }

    pub(crate) fn finish_output_trial(&mut self, number: u64, restore_positions: bool) {
        let Some(trial) = self
            .outputs
            .iter_mut()
            .find(|output| output.number == number)
            .and_then(|output| output.trial.take())
        else {
            return;
        };
        self.cancel_timer(trial.timer);
        if restore_positions {
            for (other, position) in trial.positions {
                self.set_output_position(other, position);
            }
        }
    }

    /// Takes the modes an output's monitor offers now: width, height, and
    /// refresh in millihertz.
    pub fn set_output_modes(&mut self, number: u64, modes: Vec<(i32, i32, i32)>) {
        let Some(output) = self.outputs.iter_mut().find(|output| output.number == number) else {
            return;
        };
        output.modes = modes;
        let Some(trial) = &output.trial else {
            return;
        };
        if !output.modes.contains(&trial.previous) {
            output.mode_unconfirmed = true;
            self.finish_output_trial(number, false);
        } else if !trial.reverting() && !output.modes.contains(&output.mode()) {
            self.schedule_output_revert(number, Duration::ZERO);
        }
    }

    /// Names the monitor an output shows on, the modes it can show, and its
    /// physical size in millimetres, where (0, 0) is none reported. It gives
    /// the output the scale and place the layout keeps for the monitor (see
    /// [`State::layout_key`]), and where the layout keeps no scale, one
    /// picked from its density (see `default_scale.rs`). That one is not
    /// kept: only what the person sets is.
    pub fn identify_output(
        &mut self,
        number: u64,
        identity: &str,
        modes: Vec<(i32, i32, i32)>,
        physical_mm: (u32, u32),
    ) {
        let Some(name) = self
            .outputs
            .iter()
            .find(|output| output.number == number)
            .map(|o| o.name.clone())
        else {
            return;
        };
        let key = self.layout_key(identity, &name);
        let Some(output) = self.outputs.iter_mut().find(|output| output.number == number) else {
            return;
        };
        output.identity.clone_from(&key);
        output.physical_mm = physical_mm;
        if !modes.is_empty() {
            output.modes = modes;
        }
        let default = crate::default_scale::default_scale_120(output.size, physical_mm);
        let placement = self.layout.get(&key).cloned().unwrap_or_default();
        let mut kept = false;
        if let Some(scale) = placement.scale_120 {
            match self.apply_output_scale(number, scale, true) {
                Ok(()) => kept = true,
                Err(error) => crate::log::warning!("the layout's scale was not taken: {error}"),
            }
        }
        if !kept {
            match self.apply_output_scale(number, default, false) {
                Ok(()) => crate::log::info!(
                    "output scale from its density name={name} scale={default} physical={}x{}mm",
                    physical_mm.0,
                    physical_mm.1
                ),
                Err(error) => crate::log::warning!("default output scale was not taken: {error}"),
            }
        }
        if let Some(position) = placement.position {
            self.set_output_position(number, position);
        }
    }

    /// What the layout keeps a monitor by, on the connector `name`: its
    /// identity, or its identity and the connector's name where the layout
    /// keeps a place under that or another output already shows a monitor
    /// of that identity, so that monitors reporting one identity keep a
    /// place each. A monitor already shown on `name` keeps the key it was
    /// given.
    pub fn layout_key(&self, identity: &str, name: &str) -> String {
        let qualified = format!("{identity} {name}");
        if let Some(output) = self.outputs.iter().find(|output| output.name == name)
            && (output.identity == identity || output.identity == qualified)
        {
            return output.identity.clone();
        }
        if self.layout.get(&qualified).is_some() {
            return qualified;
        }
        let shared = self
            .outputs
            .iter()
            .any(|output| output.name != name && output.identity == identity);
        if shared { qualified } else { identity.to_owned() }
    }

    /// The mode the layout keeps under `key` (see [`State::layout_key`]),
    /// for a backend to light a monitor in.
    pub fn saved_mode(&self, key: &str) -> Option<(i32, i32, i32)> {
        self.layout.get(key)?.mode
    }

    /// Keeps the layout of displays in a file, and reads what it holds.
    pub fn keep_layout_in(&mut self, path: &std::path::Path) {
        if let Some(timer) = self.layout.take_timer() {
            self.cancel_timer(timer);
        }
        self.layout = crate::layout::Layout::load(path);
    }

    /// Schedules debounced persistence of `number`'s current display placement.
    pub(crate) fn schedule_output_layout_persist(&mut self, number: u64) {
        self.layout.mark_pending(number);
        let debounce = self.layout.save_debounce().unwrap_or(LAYOUT_SAVE_DEBOUNCE);
        let timer = self.set_timer(Instant::now() + debounce, TimerKey::LayoutSave);
        if let Some(previous) = self.layout.replace_timer(timer) {
            self.cancel_timer(previous);
        }
    }

    /// Sets how long a change of scale waits before it is written to the file
    /// the layout is kept in now, for tests.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn set_layout_save_debounce_for_tests(&mut self, debounce: Option<Duration>) {
        self.layout.set_save_debounce(debounce);
    }

    /// Handles expiry of the debounced display layout save timer, ignoring a
    /// stale timer that was replaced earlier in the same turn.
    pub(crate) fn layout_save_timer_expired(&mut self) {
        if self.layout.save_timer().is_some_and(|id| self.timer_is_set(id)) {
            return;
        }
        self.flush_pending_layout_persist();
    }

    /// Flushes any debounced display layout changes to disk immediately.
    pub(crate) fn flush_pending_layout_persist(&mut self) {
        if let Some(timer) = self.layout.take_timer() {
            self.cancel_timer(timer);
        }
        let pending = self.layout.take_pending();
        if pending.is_empty() {
            return;
        }
        let mut staged = false;
        for number in pending {
            let Some(output) = self
                .outputs
                .iter()
                .find(|output| output.number == number && output.trial.is_none())
            else {
                continue;
            };
            self.layout.stage(&output.identity, self.layout.placement(output));
            staged = true;
        }
        if staged {
            self.layout.flush();
        }
    }

    /// Puts an output's top-left corner at a place on the desktop. The
    /// others stay where they are.
    pub fn set_output_position(&mut self, number: u64, position: (i32, i32)) {
        let Some(output) = self.outputs.iter_mut().find(|output| output.number == number) else {
            return;
        };
        if output.position == position {
            return;
        }
        output.position = position;
        self.send_xdg_output_changes(number);
        let bound: Vec<(ClientId, u32)> = self
            .clients
            .iter()
            .flat_map(|(id, client)| client.outputs_bound(number).into_iter().map(|object| (*id, object)))
            .collect();
        for (client, object) in bound {
            self.output_bound(client, object, number);
        }
        self.rearrange(number);
        let windows: Vec<_> = self.window_stack().iter().map(|window| window.surface).collect();
        for surface in windows {
            self.update_outputs_of(surface);
        }
        self.update_fractional_scales();
        self.prune_cursors_to_active_scales();
        self.ask_on_outputs_changed();
        self.queue_redraw_all();
    }

    /// Sets an output's scale, in 120ths: from 120 to 360 in steps of 6 (5%).
    /// The desktop it covers changes as a resize's does.
    pub fn set_output_scale(&mut self, number: u64, scale_120: u32) -> Result<(), String> {
        if self.output_trial_active() {
            return Err("confirm or revert the display mode first".into());
        }
        self.apply_output_scale(number, scale_120, true)
    }

    fn apply_output_scale(&mut self, number: u64, scale_120: u32, explicit: bool) -> Result<(), String> {
        if !valid_scale_120(scale_120) {
            return Err(format!(
                "a scale is from 1 to 3 in steps of 0.05, not {}",
                f64::from(scale_120) / 120.0
            ));
        }
        self.load_cursors_for_scale(scale_120);
        self.reshape_output(number, |output| output.set_scale(scale_120, explicit));
        self.prune_cursors_to_active_scales();
        Ok(())
    }

    /// An output's size or scale changes: the outputs to its right move
    /// along, no farther than a display may be placed, each client is told,
    /// and what is on it is placed again.
    fn reshape_output(&mut self, number: u64, change: impl FnOnce(&mut Output)) {
        let Some(index) = self.outputs.iter().position(|output| output.number == number) else {
            return;
        };
        let shape = |output: &Output| (output.rect(), output.size, output.scale_120, output.refresh);
        let before = shape(&self.outputs[index]);
        let old = before.0;
        change(&mut self.outputs[index]);
        let new = self.outputs[index].rect();
        if shape(&self.outputs[index]) == before {
            return;
        }
        let mut changed = vec![number];
        let shift = new.width - old.width;
        let shifted = |x: i32| (x + shift).clamp(-PLACE_LIMIT, PLACE_LIMIT);
        for output in &mut self.outputs {
            if output.number != number && output.position.0 >= old.x + old.width {
                output.position.0 = shifted(output.position.0);
                changed.push(output.number);
            }
        }
        if shift != 0
            && let Some(trial) = self
                .outputs
                .iter_mut()
                .filter(|output| output.number != number)
                .find_map(|output| output.trial.as_mut())
        {
            for (other, position) in &mut trial.positions {
                if changed[1..].contains(other) {
                    position.0 = shifted(position.0);
                }
            }
        }
        for number in &changed {
            self.send_xdg_output_changes(*number);
            let bound: Vec<(ClientId, u32)> = self
                .clients
                .iter()
                .flat_map(|(id, client)| client.outputs_bound(*number).into_iter().map(|object| (*id, object)))
                .collect();
            for (client, object) in bound {
                self.output_bound(client, object, *number);
            }
        }
        let numbers: Vec<u64> = self.outputs.iter().map(|output| output.number).collect();
        for number in numbers {
            self.rearrange(number);
        }
        let area = self.usable_area(number);
        let bounds: Vec<_> = self.outputs.iter().map(Output::rect).collect();
        for window in &mut self.windows {
            let (x, y) = window.location;
            if old.contains(x, y) && !bounds.iter().any(|bound| bound.contains(x, y)) {
                window.location = (
                    area.x + crate::windows::NEW_WINDOW_OFFSET.0,
                    area.y + crate::windows::NEW_WINDOW_OFFSET.1,
                );
            }
        }
        let windows: Vec<_> = self.window_stack().iter().map(|window| window.surface).collect();
        for surface in windows {
            self.update_outputs_of(surface);
        }
        self.update_fractional_scales();
        self.prune_cursors_to_active_scales();
        self.ask_on_outputs_changed();
        self.queue_redraw_all();
    }

    pub(crate) fn xdg_output_manager_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        version: u32,
        request: zxdg_output_manager_v1::Request,
    ) -> Result<(), ProtocolError> {
        let zxdg_output_manager_v1::Request::GetXdgOutput { id, output } = request else {
            return Ok(());
        };
        let client = self.dispatching_client(client_id);
        let Some(ObjectKind::Output(number)) = client.objects.get(&output.0).map(|o| &o.kind) else {
            return Err(ProtocolError {
                object,
                code: wl_display::error::INVALID_OBJECT,
                message: "xdg-output requires a wl_output".into(),
            });
        };
        let number = *number;
        client.create(
            id,
            std::borrow::Cow::Borrowed(zxdg_output_v1::NAME),
            Some(&zxdg_output_v1::INFO),
            version,
            ObjectKind::XdgOutput(number),
        )?;
        if let Some(output) = self.outputs.iter().find(|o| o.number == number).cloned() {
            let client = self.dispatching_client(client_id);
            if version >= 2 {
                client.send(
                    id.0,
                    zxdg_output_v1::Event::Name {
                        name: output.name.clone(),
                    },
                );
                client.send(
                    id.0,
                    zxdg_output_v1::Event::Description {
                        description: format!("CrowbarOS {}", output.name),
                    },
                );
            }
            send_xdg_geometry(client, id.0, &output);
        }
        Ok(())
    }

    fn send_xdg_output_changes(&mut self, number: u64) {
        let Some(output) = self.outputs.iter().find(|o| o.number == number) else {
            return;
        };
        for client in self.clients.values_mut() {
            let bound: Vec<_> = client
                .objects
                .iter()
                .filter_map(|(&id, obj)| matches!(obj.kind, ObjectKind::XdgOutput(n) if n == number).then_some(id))
                .collect();
            for id in bound {
                send_xdg_geometry(client, id, output);
            }
        }
    }

    /// Tells a client's `wl_output` what the output is: when it is bound,
    /// and again when the output changes.
    pub(crate) fn output_bound(&mut self, client_id: ClientId, object: u32, number: u64) {
        let Some(output) = self.outputs.iter().find(|output| output.number == number).cloned() else {
            return;
        };
        let Some(client) = self.client_mut(client_id) else {
            return;
        };
        let version = client.objects.get(&object).map_or(1, |object| object.version);
        client.send(
            object,
            wl_output::Event::Geometry {
                x: output.position.0,
                y: output.position.1,
                physical_width: 0,
                physical_height: 0,
                subpixel: wl_output::subpixel::UNKNOWN as i32,
                make: "CrowbarOS".into(),
                model: output.name.clone(),
                transform: wl_output::transform::NORMAL as i32,
            },
        );
        client.send(
            object,
            wl_output::Event::Mode {
                flags: wl_output::mode::CURRENT | wl_output::mode::PREFERRED,
                width: output.size.0,
                height: output.size.1,
                refresh: output.refresh,
            },
        );
        if version >= 2 {
            client.send(object, wl_output::Event::Scale { factor: output.scale });
        }
        if version >= 4 {
            client.send(
                object,
                wl_output::Event::Name {
                    name: output.name.clone(),
                },
            );
            client.send(
                object,
                wl_output::Event::Description {
                    description: format!("CrowbarOS {}", output.name),
                },
            );
        }
        if version >= 2 {
            client.send(object, wl_output::Event::Done);
        }
    }

    /// Broadcasts the current connected output names to every shell control
    /// connection when a display is plugged in or removed.
    pub(crate) fn emit_outputs_changed(&mut self) {
        let names: Vec<String> = self.outputs.iter().map(|o| quote(&o.name)).collect();
        let fields = format!(r#""outputs":[{}]"#, names.join(","));
        self.control_event_with("outputs", &fields);
    }

    /// Broadcasts an interactive display scale change to every shell control
    /// connection.
    pub(crate) fn emit_display_scale(&mut self, output: &str, scale_120: u32) {
        let fields = format!(r#""output":{},"scale_120":{scale_120}"#, quote(output));
        self.control_event_with("display_scale", &fields);
    }
}

fn send_xdg_geometry(client: &mut Client, object: u32, output: &Output) {
    let (x, y) = output.position;
    let (width, height) = output.logical_size();
    client.send(object, zxdg_output_v1::Event::LogicalPosition { x, y });
    client.send(object, zxdg_output_v1::Event::LogicalSize { width, height });
    client.send(object, zxdg_output_v1::Event::Done);
}
