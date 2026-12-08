use std::time::{Duration, Instant};

use fulcrum_wire::protocol::{
    ext_image_copy_capture_v1::{ext_image_copy_capture_frame_v1, ext_image_copy_capture_session_v1},
    wayland::wl_output,
};

use super::{CaptureSessionId, DEFAULT_CAPTURE_PACE, STREAM_IDLE_TIMEOUT, STREAM_PARK_GRACE, monotonic_timestamp};
use crate::{
    State,
    damage::simplify,
    event_loop::{TimerId, TimerKey},
    geometry::Rect,
    image::format,
    json::quote,
    log,
    model::{
        capture::{CaptureSession, CaptureSourceKind},
        ids::{BufferId, ClientId, window_id},
        shares::{CaptureOutlineTarget, ShareTarget},
        shm::CaptureBufferKind,
    },
};

impl State {
    fn capture_pacing_interval(&self, source: CaptureSourceKind) -> Duration {
        let refresh_mhz = match source {
            CaptureSourceKind::Output(number) => self
                .outputs()
                .iter()
                .find(|o| o.number == number)
                .map(|o| o.refresh)
                .unwrap_or(0),
            CaptureSourceKind::Window(surface) => self
                .window_display_and_workspace_for_use(surface)
                .and_then(|(name, _)| self.outputs().iter().find(|o| o.name == name).map(|o| o.refresh))
                .unwrap_or(0),
            CaptureSourceKind::Closed => 0,
        };
        if refresh_mhz > 0 {
            Duration::from_nanos(1_000_000_000_000 / refresh_mhz as u64)
        } else {
            DEFAULT_CAPTURE_PACE
        }
    }

    /// Whether a session's timer handler is running for a timer the session
    /// has since replaced: the timer it holds now is still set. A turn takes
    /// the timers that ran out before it reads its clients, so a request
    /// read in the same turn can replace one that is already on its way.
    fn capture_timer_was_replaced(&self, held: Option<TimerId>) -> bool {
        held.is_some_and(|timer| self.event_loop.timer_is_set(timer))
    }

    pub(crate) fn capture_pace_timer(&mut self, session_id: CaptureSessionId) {
        let held = self.captures.sessions.get(&session_id).and_then(|s| s.pace_timer);
        if self.capture_timer_was_replaced(held) {
            return;
        }
        let pending = self.captures.sessions.get_mut(&session_id).and_then(|s| {
            s.pace_timer = None;
            s.pending_frame
                .map(|(frame_object, buffer_id)| (s.client, frame_object, buffer_id))
        });
        if let Some((client_id, frame_object, buffer_id)) = pending {
            self.execute_capture_frame(client_id, frame_object, session_id, buffer_id, true);
        }
    }

    /// Promotes a session to a live stream once a parked frame after frame 1
    /// has waited past [`STREAM_PARK_GRACE`], distinguishing real watchers
    /// from Lever's synchronous unchanged probe.
    pub(crate) fn capture_stream_promote_timer(&mut self, session_id: CaptureSessionId) {
        let held = self
            .captures
            .sessions
            .get(&session_id)
            .and_then(|s| s.stream_park_timer);
        if self.capture_timer_was_replaced(held) {
            return;
        }
        let mut cancel_idle = None;
        let mut promoted_source = None;
        if let Some(session) = self.captures.sessions.get_mut(&session_id) {
            session.stream_park_timer = None;
            if session.session_alive && !session.stopped && session.pending_frame.is_some() && !session.is_stream {
                session.is_stream = true;
                cancel_idle = session.stream_idle_timer.take();
                promoted_source = Some(session.source);
            }
        }
        if let Some(timer) = cancel_idle {
            self.event_loop.cancel_timer(timer);
        }
        if let Some(source) = promoted_source {
            if let Some(target) = self.capture_source_outline_target(source) {
                self.clear_transient_capture_outline(&target);
            }
            if self.capture_source_outline_visible(source) {
                self.queue_redraw_all();
            }
        }
    }

    /// Ends a session's stream state after [`STREAM_IDLE_TIMEOUT`] with no
    /// waiting frame. A frame that completes in the turn this timer runs out
    /// has set a new one, and the stream lasts until that one runs out.
    pub(crate) fn capture_stream_idle_timer(&mut self, session_id: CaptureSessionId) {
        let held = self
            .captures
            .sessions
            .get(&session_id)
            .and_then(|s| s.stream_idle_timer);
        if self.capture_timer_was_replaced(held) {
            return;
        }
        let mut cleared_source = None;
        if let Some(session) = self.captures.sessions.get_mut(&session_id) {
            session.stream_idle_timer = None;
            if session.is_stream && session.pending_frame.is_none() {
                session.is_stream = false;
                cleared_source = Some(session.source);
            }
        }
        if let Some(source) = cleared_source
            && self.capture_source_outline_visible(source)
        {
            self.queue_redraw_all();
        }
    }

    pub(super) fn execute_capture_frame(
        &mut self,
        client_id: ClientId,
        frame_object: u32,
        session_id: CaptureSessionId,
        buffer_id: BufferId,
        from_pending: bool,
    ) {
        let fail_frame = |state: &mut State, reason: u32| {
            let mut cancel_pace = None;
            let mut cancel_park = None;
            let mut arm_idle = false;
            if let Some(session) = state.captures.sessions.get_mut(&session_id) {
                session.pending_frame = None;
                cancel_pace = session.pace_timer.take();
                cancel_park = session.stream_park_timer.take();
                if session.is_stream && session.session_alive && !session.stopped && session.stream_idle_timer.is_none()
                {
                    arm_idle = true;
                }
            }
            if let Some(timer) = cancel_pace {
                state.event_loop.cancel_timer(timer);
            }
            if let Some(timer) = cancel_park {
                state.event_loop.cancel_timer(timer);
            }
            if arm_idle {
                let timer = state.event_loop.set_timer(
                    Instant::now() + STREAM_IDLE_TIMEOUT,
                    TimerKey::CaptureStreamIdle(session_id),
                );
                if let Some(session) = state.captures.sessions.get_mut(&session_id) {
                    session.stream_idle_timer = Some(timer);
                } else {
                    state.event_loop.cancel_timer(timer);
                }
            }
            if let Some(client) = state.clients.get_mut(&client_id) {
                client.send(frame_object, ext_image_copy_capture_frame_v1::Event::Failed { reason });
            }
        };

        if from_pending {
            let still_pending = self
                .captures
                .sessions
                .get(&session_id)
                .is_some_and(|s| s.pending_frame == Some((frame_object, buffer_id)));
            if !still_pending {
                return;
            }
        }

        let Some((
            thread_socket,
            source,
            paint_cursors,
            last_size,
            stopped,
            session_alive,
            has_captured_first,
            last_capture_at,
            last_captured_buffer,
            active_frame,
        )) = self.captures.sessions.get(&session_id).map(|s| {
            (
                s.thread_socket,
                s.source,
                s.paint_cursors,
                s.last_size,
                s.stopped,
                s.session_alive,
                s.has_captured_first,
                s.last_capture_at,
                s.last_captured_buffer,
                s.active_frame,
            )
        })
        else {
            fail_frame(self, ext_image_copy_capture_frame_v1::failure_reason::STOPPED);
            return;
        };

        if stopped {
            fail_frame(self, ext_image_copy_capture_frame_v1::failure_reason::STOPPED);
            return;
        }

        let Some(thread_id) = self.thread_id_for_socket(thread_socket).map(str::to_string) else {
            self.stop_capture_session(session_id);
            if !from_pending {
                fail_frame(self, ext_image_copy_capture_frame_v1::failure_reason::STOPPED);
            }
            return;
        };

        let Some(current_size) = self.capture_source_size(thread_socket, source) else {
            self.stop_capture_session(session_id);
            if !from_pending {
                fail_frame(self, ext_image_copy_capture_frame_v1::failure_reason::STOPPED);
            }
            return;
        };

        if last_size != Some(current_size) {
            let session_obj = self.captures.sessions.get_mut(&session_id).map(|s| {
                s.last_size = Some(current_size);
                s.last_captured_buffer = None;
                (s.session_alive, s.object)
            });
            if let Some((true, session_obj)) = session_obj {
                self.send_session_constraints(client_id, session_obj, current_size.0 as u32, current_size.1 as u32);
            }
            fail_frame(
                self,
                ext_image_copy_capture_frame_v1::failure_reason::BUFFER_CONSTRAINTS,
            );
            return;
        }

        let Some(buffer_kind) = self.capture_buffer_kind(buffer_id, current_size) else {
            fail_frame(
                self,
                ext_image_copy_capture_frame_v1::failure_reason::BUFFER_CONSTRAINTS,
            );
            return;
        };

        let scene = match source {
            CaptureSourceKind::Output(number) => self.display_capture_scene_native(number, paint_cursors),
            CaptureSourceKind::Window(surface) => {
                self.window_capture_scene_native(surface, paint_cursors).map(|(s, _)| s)
            }
            CaptureSourceKind::Closed => None,
        };
        let Some(scene) = scene else {
            self.stop_capture_session(session_id);
            if !from_pending {
                fail_frame(self, ext_image_copy_capture_frame_v1::failure_reason::STOPPED);
            }
            return;
        };
        if scene.size != current_size {
            let session_obj = self.captures.sessions.get_mut(&session_id).map(|s| {
                s.last_size = Some(scene.size);
                s.last_captured_buffer = None;
                (s.session_alive, s.object)
            });
            if let Some((true, session_obj)) = session_obj {
                self.send_session_constraints(client_id, session_obj, scene.size.0 as u32, scene.size.1 as u32);
            }
            fail_frame(
                self,
                ext_image_copy_capture_frame_v1::failure_reason::BUFFER_CONSTRAINTS,
            );
            return;
        }

        // Pace frames after the first until the source changes and one output refresh elapses (ADR 0047).
        if has_captured_first {
            let changed = self
                .captures
                .sessions
                .get(&session_id)
                .is_none_or(|s| s.damage.changes(self, &scene));
            let now = Instant::now();
            let due = last_capture_at.map(|t| t + self.capture_pacing_interval(source));
            if !changed || due.is_some_and(|d| now < d) {
                let arm_deadline = if changed { due } else { None };
                let mut cancel_pace = None;
                let mut cancel_idle = None;
                let mut arm_park = false;
                let mut arm_pace = None;
                if let Some(session) = self.captures.sessions.get_mut(&session_id) {
                    session.pending_frame = Some((frame_object, buffer_id));
                    if session.is_stream {
                        cancel_idle = session.stream_idle_timer.take();
                    } else if session.session_alive && session.stream_park_timer.is_none() {
                        arm_park = true;
                    }
                    if let Some(deadline) = arm_deadline {
                        if session.pace_timer.is_none() {
                            arm_pace = Some(deadline);
                        }
                    } else {
                        cancel_pace = session.pace_timer.take();
                    }
                }
                if let Some(timer) = cancel_pace {
                    self.event_loop.cancel_timer(timer);
                }
                if let Some(timer) = cancel_idle {
                    self.event_loop.cancel_timer(timer);
                }
                if let Some(deadline) = arm_pace {
                    let timer = self.event_loop.set_timer(deadline, TimerKey::CapturePace(session_id));
                    if let Some(session) = self.captures.sessions.get_mut(&session_id) {
                        session.pace_timer = Some(timer);
                    } else {
                        self.event_loop.cancel_timer(timer);
                    }
                }
                if arm_park {
                    let timer = self
                        .event_loop
                        .set_timer(now + STREAM_PARK_GRACE, TimerKey::CaptureStreamPromote(session_id));
                    if let Some(session) = self.captures.sessions.get_mut(&session_id) {
                        session.stream_park_timer = Some(timer);
                    } else {
                        self.event_loop.cancel_timer(timer);
                    }
                }
                return;
            }
        }

        let mut cancel_pace = None;
        let mut cancel_park = None;
        if let Some(session) = self.captures.sessions.get_mut(&session_id) {
            session.pending_frame = None;
            cancel_pace = session.pace_timer.take();
            cancel_park = session.stream_park_timer.take();
        }
        if let Some(timer) = cancel_pace {
            self.event_loop.cancel_timer(timer);
        }
        if let Some(timer) = cancel_park {
            self.event_loop.cancel_timer(timer);
        }

        let frame_buffer_damage = active_frame
            .and_then(|fid| self.captures.frames.get_mut(&fid))
            .map(|f| std::mem::take(&mut f.buffer_damage))
            .unwrap_or_default();

        let damage_rects = match buffer_kind {
            CaptureBufferKind::Shm => {
                let image = match self.render_capture(&scene) {
                    Ok(image) => image,
                    Err(err) => {
                        log::warning!("capture frame render failed: {err}");
                        fail_frame(self, ext_image_copy_capture_frame_v1::failure_reason::UNKNOWN);
                        return;
                    }
                };
                if let Err(err) = self.write_capture_buffer(buffer_id, &image) {
                    log::warning!("capture frame buffer write failed: {err}");
                    fail_frame(
                        self,
                        ext_image_copy_capture_frame_v1::failure_reason::BUFFER_CONSTRAINTS,
                    );
                    return;
                }
                let mut tracker = self
                    .captures
                    .sessions
                    .get_mut(&session_id)
                    .map(|s| std::mem::take(&mut s.damage))
                    .unwrap_or_default();
                let rects = tracker.damage(self, &scene, 1);
                if let Some(session) = self.captures.sessions.get_mut(&session_id) {
                    session.damage = tracker;
                }
                rects
            }
            CaptureBufferKind::Dmabuf => {
                // Defer advancing `session.damage` until target acquisition and GPU draw succeed so failures preserve dirty rects.
                let target = match self.take_dmabuf_capture_target(buffer_id) {
                    Ok(target) => target,
                    Err(err) => {
                        log::warning!("capture dma-buf target failed: {err}");
                        fail_frame(
                            self,
                            ext_image_copy_capture_frame_v1::failure_reason::BUFFER_CONSTRAINTS,
                        );
                        return;
                    }
                };
                let mut next_tracker = self
                    .captures
                    .sessions
                    .get(&session_id)
                    .map(|s| s.damage.clone())
                    .unwrap_or_default();
                let rects = next_tracker.damage(self, &scene, 1);
                let whole = Rect::new(0, 0, scene.size.0, scene.size.1);
                let draw_damage = if !has_captured_first
                    || (last_captured_buffer != Some(buffer_id) && frame_buffer_damage.is_empty())
                {
                    vec![whole]
                } else {
                    let combined: Vec<Rect> = rects.iter().copied().chain(frame_buffer_damage).collect();
                    let simplified = simplify(combined, whole);
                    if simplified.is_empty() { vec![whole] } else { simplified }
                };
                let draw_result = self.render_capture_to_dmabuf_target(&target, &scene, &draw_damage);
                self.restore_dmabuf_capture_target(buffer_id, target);
                if let Err(err) = draw_result {
                    log::warning!("capture dma-buf draw failed: {err}");
                    fail_frame(self, ext_image_copy_capture_frame_v1::failure_reason::UNKNOWN);
                    return;
                }
                if let Some(session) = self.captures.sessions.get_mut(&session_id) {
                    session.damage = next_tracker;
                }
                rects
            }
        };

        let now = Instant::now();
        let (was_stream, now_stream, old_idle) = if let Some(session) = self.captures.sessions.get_mut(&session_id) {
            let was = session.is_stream;
            let promote_cadence = has_captured_first
                && session_alive
                && last_capture_at.is_some_and(|prev| now.saturating_duration_since(prev) <= STREAM_IDLE_TIMEOUT);
            let now_stream = session_alive && (was || promote_cadence);
            session.has_captured_first = true;
            session.last_capture_at = Some(now);
            session.last_captured_buffer = Some(buffer_id);
            session.is_stream = now_stream;
            let old_idle = session.stream_idle_timer.take();
            (was, now_stream, old_idle)
        } else {
            (false, false, None)
        };
        if let Some(timer) = old_idle {
            self.event_loop.cancel_timer(timer);
        }
        if now_stream {
            let idle_timer = self
                .event_loop
                .set_timer(now + STREAM_IDLE_TIMEOUT, TimerKey::CaptureStreamIdle(session_id));
            if let Some(session) = self.captures.sessions.get_mut(&session_id) {
                session.stream_idle_timer = Some(idle_timer);
            } else {
                self.event_loop.cancel_timer(idle_timer);
            }
            if !was_stream {
                if let Some(target) = self.capture_source_outline_target(source) {
                    self.clear_transient_capture_outline(&target);
                }
                if self.capture_source_outline_visible(source) {
                    self.queue_redraw_all();
                }
            }
        }

        match source {
            CaptureSourceKind::Window(surface) if self.thread_owns_window(&thread_id, surface) => {
                // Own windows spend no share and emit no take mark; outlines are suppressed while locked.
                if !now_stream && !self.locked() {
                    self.show_capture_outline(CaptureOutlineTarget::Window(surface));
                }
                if !self.window_is_shown(surface) {
                    self.nudge_offscreen_window_once(surface);
                }
            }
            CaptureSourceKind::Window(surface) => {
                let disp_ws = self.window_display_and_workspace_for_use(surface);
                self.shares.consume_capture_once_wayland(
                    &thread_id,
                    &ShareTarget::Window(surface),
                    disp_ws.as_ref().map(|(d, ws)| (d.as_str(), *ws)),
                    self.workspace(),
                );
                if !now_stream {
                    let canonical_id = window_id(surface);
                    self.show_capture_outline(CaptureOutlineTarget::Window(surface));
                    self.emit_share_take(&thread_id, "window", Some(&canonical_id));
                }
                if !self.window_is_shown(surface) {
                    self.nudge_offscreen_window_once(surface);
                }
            }
            CaptureSourceKind::Output(number) => {
                if let Some(name) = self
                    .outputs()
                    .iter()
                    .find(|o| o.number == number)
                    .map(|o| o.name.clone())
                {
                    self.shares.consume_capture_once_wayland(
                        &thread_id,
                        &ShareTarget::Display(name.clone()),
                        None,
                        self.workspace_on_output(number),
                    );
                    if !now_stream {
                        self.show_capture_outline(CaptureOutlineTarget::Display(name.clone()));
                        self.emit_share_take(&thread_id, "display", Some(&name));
                    }
                }
            }
            CaptureSourceKind::Closed => {}
        }

        let (tv_sec_hi, tv_sec_lo, tv_nsec) = monotonic_timestamp();
        if let Some(client) = self.client_mut(client_id) {
            client.send(
                frame_object,
                ext_image_copy_capture_frame_v1::Event::Transform {
                    transform: wl_output::transform::NORMAL,
                },
            );
            for rect in damage_rects {
                client.send(
                    frame_object,
                    ext_image_copy_capture_frame_v1::Event::Damage {
                        x: rect.x,
                        y: rect.y,
                        width: rect.width,
                        height: rect.height,
                    },
                );
            }
            client.send(
                frame_object,
                ext_image_copy_capture_frame_v1::Event::PresentationTime {
                    tv_sec_hi,
                    tv_sec_lo,
                    tv_nsec,
                },
            );
            client.send(frame_object, ext_image_copy_capture_frame_v1::Event::Ready);
        }

        // Defer topology reconciliation so consumed one-shot shares update without re-entering dispatch recursively.
        self.captures.force_reconcile = true;
        self.reconcile_capture_topology();
    }

    pub(super) fn send_session_constraints(&mut self, client_id: ClientId, object: u32, width: u32, height: u32) {
        let dmabuf = self
            .capture_dmabuf_constraints()
            .map(|(device, formats)| (device.to_ne_bytes().to_vec(), formats.to_vec()));
        if let Some(client) = self.client_mut(client_id) {
            client.send(
                object,
                ext_image_copy_capture_session_v1::Event::BufferSize { width, height },
            );
            client.send(
                object,
                ext_image_copy_capture_session_v1::Event::ShmFormat {
                    format: format::ARGB8888,
                },
            );
            client.send(
                object,
                ext_image_copy_capture_session_v1::Event::ShmFormat {
                    format: format::XRGB8888,
                },
            );
            if let Some((device, formats)) = dmabuf {
                client.send(
                    object,
                    ext_image_copy_capture_session_v1::Event::DmabufDevice { device },
                );
                for (fourcc, modifiers) in formats {
                    let encoded: Vec<u8> = modifiers.into_iter().flat_map(u64::to_ne_bytes).collect();
                    client.send(
                        object,
                        ext_image_copy_capture_session_v1::Event::DmabufFormat {
                            format: fourcc,
                            modifiers: encoded,
                        },
                    );
                }
            }
            client.send(object, ext_image_copy_capture_session_v1::Event::Done);
        }
    }

    fn capture_source_outline_target(&self, source: CaptureSourceKind) -> Option<CaptureOutlineTarget> {
        match source {
            CaptureSourceKind::Window(surface) => Some(CaptureOutlineTarget::Window(surface)),
            CaptureSourceKind::Output(number) => self
                .outputs()
                .iter()
                .find(|o| o.number == number)
                .map(|o| CaptureOutlineTarget::Display(o.name.clone())),
            CaptureSourceKind::Closed => None,
        }
    }

    pub(super) fn capture_source_outline_visible(&self, source: CaptureSourceKind) -> bool {
        match source {
            CaptureSourceKind::Output(_) => !self.locked(),
            CaptureSourceKind::Window(surface) => !self.locked() && self.window_is_shown(surface),
            CaptureSourceKind::Closed => false,
        }
    }

    /// Returns whether `session` currently counts as an active capture stream
    /// (holding a standing outline and reporting to the shell's Looking mark).
    ///
    /// A session becomes a stream when either a frame after frame 1 stays
    /// parked waiting for a change past [`STREAM_PARK_GRACE`] (100 ms) or a
    /// subsequent frame completes within [`STREAM_IDLE_TIMEOUT`] (2 s) of the
    /// previous frame, and clears immediately on session close/stop or after
    /// [`STREAM_IDLE_TIMEOUT`] idle with no waiting frame.
    fn session_holds_stream_outline(session: &CaptureSession) -> bool {
        session.session_alive
            && !session.stopped
            && !matches!(session.source, CaptureSourceKind::Closed)
            && session.is_stream
    }

    /// Targets that currently have a live, non-stopped capture stream open
    /// (ADR 0047: a watched window or display keeps its outline while the
    /// stream is open).
    pub(crate) fn open_capture_stream_targets(&self) -> Vec<CaptureOutlineTarget> {
        if self.locked() {
            return Vec::new();
        }
        let mut targets = Vec::new();
        for session in self.captures.sessions.values() {
            if !Self::session_holds_stream_outline(session) {
                continue;
            }
            if let Some(target) = self.capture_source_outline_target(session.source)
                && !targets.contains(&target)
            {
                targets.push(target);
            }
        }
        targets
    }

    /// Deterministic JSON array of currently active capture streams for the
    /// shell's control channel (`shares_changed` / `list_shares`).
    pub(crate) fn active_streams_json(&self) -> String {
        if self.locked() {
            return "[]".to_string();
        }
        let mut entries: Vec<(String, &'static str, String)> = Vec::new();
        for session in self.captures.sessions.values() {
            if !Self::session_holds_stream_outline(session) {
                continue;
            }
            let Some(thread_id) = self.thread_id_for_socket(session.thread_socket) else {
                continue;
            };
            let entry = match session.source {
                CaptureSourceKind::Window(surface) => (thread_id.to_string(), "window", window_id(surface)),
                CaptureSourceKind::Output(number) => {
                    let Some(name) = self
                        .outputs()
                        .iter()
                        .find(|o| o.number == number)
                        .map(|o| o.name.clone())
                    else {
                        continue;
                    };
                    (thread_id.to_string(), "display", name)
                }
                CaptureSourceKind::Closed => continue,
            };
            entries.push(entry);
        }
        entries.sort();
        entries.dedup();
        if entries.is_empty() {
            return "[]".to_string();
        }
        let mut out = String::from("[");
        for (idx, (thread, kind, target)) in entries.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            out.push_str(&format!(
                r#"{{"thread":{},"kind":{},"target":{}}}"#,
                quote(thread),
                quote(kind),
                quote(target)
            ));
        }
        out.push(']');
        out
    }

    #[doc(hidden)]
    pub fn has_open_capture_stream(&self) -> bool {
        !self.locked() && self.captures.sessions.values().any(Self::session_holds_stream_outline)
    }

    /// Capture render counters `(dmabuf_draws, shm_draws, gpu_readbacks)` for tests.
    #[doc(hidden)]
    pub fn capture_draw_counts(&self) -> (u64, u64, u64) {
        (
            self.captures.dmabuf_draws,
            self.captures.shm_draws,
            self.captures.gpu_readbacks,
        )
    }
}
