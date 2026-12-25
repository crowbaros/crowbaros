use std::fmt::Write as _;
use std::time::{Duration, Instant};

use fulcrum_wire::protocol::{ext_image_copy_capture_v1::ext_image_copy_capture_frame_v1, wayland::wl_output};

use super::{
    CaptureSessionId, DEFAULT_CAPTURE_PACE, RECORDER_CAPTURE_FLOOR, STREAM_IDLE_TIMEOUT, STREAM_PARK_GRACE,
    monotonic_timestamp,
};
use crate::{
    State,
    damage::simplify,
    event_loop::{TimerId, TimerKey},
    geometry::Rect,
    identity::CaptureOwner,
    json::quote,
    log,
    model::{
        capture::CaptureSourceKind,
        ids::{BufferId, ClientId, window_id},
        scene::Scene,
        shares::{CaptureOutlineTarget, ShareTarget},
        shm::CaptureBufferKind,
    },
};

impl State {
    /// When a session may take its next frame. A thread's waits one refresh of
    /// the display. The recorder keeps its own time, so its frame waits only
    /// for a change and [`RECORDER_CAPTURE_FLOOR`], and a video misses no
    /// refresh.
    fn capture_due(&self, owner: CaptureOwner, source: CaptureSourceKind, last: Instant) -> Instant {
        last + match owner {
            CaptureOwner::Thread(_) => self.capture_pacing_interval(source),
            CaptureOwner::Recorder | CaptureOwner::ThreadRecording(_) => RECORDER_CAPTURE_FLOOR,
        }
    }

    fn capture_pacing_interval(&self, source: CaptureSourceKind) -> Duration {
        let refresh_mhz = match source {
            CaptureSourceKind::Output(number) | CaptureSourceKind::Region(number, _) => self
                .outputs()
                .iter()
                .find(|o| o.number == number)
                .map_or(0, |o| o.refresh),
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
        held.is_some_and(|timer| self.timer_is_set(timer))
    }

    pub(crate) fn capture_pace_timer(&mut self, session_id: CaptureSessionId) {
        let held = self.captures.session(session_id).and_then(|s| s.pace_timer);
        if self.capture_timer_was_replaced(held) {
            return;
        }
        if let Some((client_id, frame_object, buffer_id)) = self.captures.take_pace_fired(session_id) {
            self.execute_capture_frame(client_id, frame_object, session_id, buffer_id, true);
        }
    }

    /// Promotes a session to a live stream once a parked frame after frame 1
    /// has waited past [`STREAM_PARK_GRACE`], distinguishing real watchers
    /// from Lever's synchronous unchanged probe.
    pub(crate) fn capture_stream_promote_timer(&mut self, session_id: CaptureSessionId) {
        let held = self.captures.session(session_id).and_then(|s| s.stream_park_timer);
        if self.capture_timer_was_replaced(held) {
            return;
        }
        let (cancel_idle, promoted_source) = self.captures.promote_stream(session_id);
        if let Some(timer) = cancel_idle {
            self.cancel_timer(timer);
        }
        if let Some(source) = promoted_source {
            if let Some(target) = source.outline_target(self.outputs()) {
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
        let held = self.captures.session(session_id).and_then(|s| s.stream_idle_timer);
        if self.capture_timer_was_replaced(held) {
            return;
        }
        if let Some(source) = self.captures.expire_stream_idle(session_id)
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
        self.settle_recording_of(session_id);
        let fail_frame = |state: &mut State, reason: u32| {
            let (cancel_pace, cancel_park, arm_idle) = state.captures.fail_pending_frame(session_id);
            if let Some(timer) = cancel_pace {
                state.cancel_timer(timer);
            }
            if let Some(timer) = cancel_park {
                state.cancel_timer(timer);
            }
            if arm_idle {
                let timer = state.set_timer(
                    Instant::now() + STREAM_IDLE_TIMEOUT,
                    TimerKey::CaptureStreamIdle(session_id),
                );
                if !state.captures.set_stream_idle_timer(session_id, timer) {
                    state.cancel_timer(timer);
                }
            }
            if let Some(client) = state.client_mut(client_id) {
                client.send(frame_object, ext_image_copy_capture_frame_v1::Event::Failed { reason });
            }
        };

        if from_pending {
            let still_pending = self
                .captures
                .session(session_id)
                .is_some_and(|s| s.pending_frame == Some((frame_object, buffer_id)));
            if !still_pending {
                return;
            }
        }

        let Some((
            owner,
            source,
            paint_cursors,
            last_size,
            stopped,
            has_captured_first,
            last_capture_at,
            last_captured_buffer,
            active_frame,
        )) = self.captures.session(session_id).map(|s| {
            (
                s.owner,
                s.source,
                s.paint_cursors,
                s.last_size,
                s.stopped,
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

        let Some(current_size) = self.capture_source_size(owner, source) else {
            self.stop_capture_session(session_id);
            if !from_pending {
                fail_frame(self, ext_image_copy_capture_frame_v1::failure_reason::STOPPED);
            }
            return;
        };

        if last_size != Some(current_size) {
            if let Some((true, session_obj)) = self.captures.update_session_size(session_id, current_size) {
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

        let Some(scene) = self.capture_scene(owner, source, paint_cursors) else {
            self.stop_capture_session(session_id);
            if !from_pending {
                fail_frame(self, ext_image_copy_capture_frame_v1::failure_reason::STOPPED);
            }
            return;
        };
        if scene.size != current_size {
            if let Some((true, session_obj)) = self.captures.update_session_size(session_id, scene.size) {
                self.send_session_constraints(client_id, session_obj, scene.size.0 as u32, scene.size.1 as u32);
            }
            fail_frame(
                self,
                ext_image_copy_capture_frame_v1::failure_reason::BUFFER_CONSTRAINTS,
            );
            return;
        }

        // Pace frames after the first until the source changes and the session's next frame is due.
        if has_captured_first {
            let changed = self.capture_changed(session_id, source, &scene);
            let now = Instant::now();
            let due = last_capture_at.map(|last| self.capture_due(owner, source, last));
            if !changed || due.is_some_and(|d| now < d) {
                let arm_deadline = if changed { due } else { None };
                let plan = self
                    .captures
                    .park_frame(session_id, frame_object, buffer_id, arm_deadline);
                if let Some(timer) = plan.cancel_pace {
                    self.cancel_timer(timer);
                }
                if let Some(timer) = plan.cancel_idle {
                    self.cancel_timer(timer);
                }
                if let Some(deadline) = plan.arm_pace {
                    let timer = self.set_timer(deadline, TimerKey::CapturePace(session_id));
                    if !self.captures.set_pace_timer(session_id, timer) {
                        self.cancel_timer(timer);
                    }
                }
                if plan.arm_park {
                    let grace = self.captures.park_grace().unwrap_or(STREAM_PARK_GRACE);
                    let timer = self.set_timer(now + grace, TimerKey::CaptureStreamPromote(session_id));
                    if !self.captures.set_stream_park_timer(session_id, timer) {
                        self.cancel_timer(timer);
                    }
                }
                return;
            }
        }

        let (cancel_pace, cancel_park) = self.captures.begin_frame_capture(session_id);
        if let Some(timer) = cancel_pace {
            self.cancel_timer(timer);
        }
        if let Some(timer) = cancel_park {
            self.cancel_timer(timer);
        }

        let frame_buffer_damage = active_frame.map_or_default(|fid| self.captures.take_frame_buffer_damage(fid));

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
                let mut tracker = self.captures.take_session_damage(session_id);
                let rects = tracker.damage(self, &scene, 1);
                self.captures.set_session_damage(session_id, tracker);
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
                let mut next_tracker = self.captures.session(session_id).map_or_default(|s| s.damage.clone());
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
                self.captures.set_session_damage(session_id, next_tracker);
                rects
            }
        };

        let now = Instant::now();
        let (was_stream, now_stream, old_idle) =
            self.captures
                .complete_frame(session_id, buffer_id, now, STREAM_IDLE_TIMEOUT);
        if let Some(timer) = old_idle {
            self.cancel_timer(timer);
        }
        if now_stream {
            let idle_timer = self.set_timer(now + STREAM_IDLE_TIMEOUT, TimerKey::CaptureStreamIdle(session_id));
            if !self.captures.set_stream_idle_timer(session_id, idle_timer) {
                self.cancel_timer(idle_timer);
            }
            if !was_stream {
                if let Some(target) = source.outline_target(self.outputs()) {
                    self.clear_transient_capture_outline(&target);
                }
                if self.capture_source_outline_visible(source) {
                    self.queue_redraw_all();
                }
            }
        }

        match owner {
            CaptureOwner::Thread(socket) => self.thread_took_frame(socket, source, now_stream),
            CaptureOwner::Recorder | CaptureOwner::ThreadRecording(_) => {
                if let Some(surface) = source.window() {
                    self.nudge_offscreen_window_once(surface);
                }
            }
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

        if let CaptureOwner::Thread(_) = owner {
            // Defer topology reconciliation so consumed one-shot shares update without re-entering dispatch recursively.
            self.captures.request_reconcile();
            self.reconcile_capture_topology();
        }
    }

    /// Whether a session's source shows something else than its last frame. A
    /// surface that reaches out of a region may change outside it alone, and
    /// that is no change: it is noted as seen, so that it is not looked at again.
    fn capture_changed(&mut self, session_id: CaptureSessionId, source: CaptureSourceKind, scene: &Scene) -> bool {
        let Some(session) = self.captures.session(session_id) else {
            return true;
        };
        if !session.damage.changes(self, scene) {
            return false;
        }
        if !matches!(source, CaptureSourceKind::Region(..)) {
            return true;
        }
        let mut seen = session.damage.clone();
        if !seen.damage(self, scene, 1).is_empty() {
            return true;
        }
        self.captures.set_session_damage(session_id, seen);
        false
    }

    /// Spends the one-time share a thread's frame used, and shows the person
    /// what was taken.
    fn thread_took_frame(&mut self, thread_socket: u64, source: CaptureSourceKind, now_stream: bool) {
        let Some(thread_id) = self.thread_id_for_socket(thread_socket).map(str::to_string) else {
            return;
        };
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
            CaptureSourceKind::Region(..) | CaptureSourceKind::Closed => {}
        }
    }

    /// Deterministic JSON array of currently active capture streams for the
    /// shell's control channel (`shares_changed` / `list_shares`).
    pub(crate) fn active_streams_json(&self) -> String {
        if self.locked() {
            return "[]".to_string();
        }
        let mut entries: Vec<(String, &'static str, String)> = Vec::new();
        for (owner, source) in self.captures.active_stream_sessions() {
            let thread = match owner {
                CaptureOwner::Thread(socket) => self.thread_id_for_socket(socket),
                CaptureOwner::ThreadRecording(recording) => self.recording_thread(recording),
                CaptureOwner::Recorder => None,
            };
            let Some(thread_id) = thread else {
                continue;
            };
            let entry = match source {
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
                CaptureSourceKind::Region(..) | CaptureSourceKind::Closed => continue,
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
            let _ = write!(
                out,
                r#"{{"thread":{},"kind":{},"target":{}}}"#,
                quote(thread),
                quote(kind),
                quote(target)
            );
        }
        out.push(']');
        out
    }

    /// Sets how long a parked frame waits before it makes a stream, or puts
    /// back what ships, for tests.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn set_stream_park_grace_for_tests(&mut self, grace: Option<Duration>) {
        self.captures.set_park_grace(grace);
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn has_open_capture_stream(&self) -> bool {
        !self.locked() && self.captures.has_open_stream()
    }

    /// Capture render counters `(dmabuf_draws, shm_draws, gpu_readbacks)` for tests.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn capture_draw_counts(&self) -> (u64, u64, u64) {
        (
            self.captures.dmabuf_draws(),
            self.captures.shm_draws(),
            self.captures.gpu_readbacks(),
        )
    }

    /// Reconciles every active `ext_foreign_toplevel_list_v1`, orphaned
    /// `ext_foreign_toplevel_handle_v1`, and `ext_image_copy_capture_session_v1`
    /// with current windows, outputs, shares, and lock state, and advances any
    /// parked paced capture frames whose sources changed.
    ///
    /// Topology reconciliation is skipped on ticks where the capture
    /// fingerprint has not changed. Parked-frame checks run only for sessions
    /// that currently have a parked frame and no active refresh-pace timer.
    pub(crate) fn reconcile_capture_state(&mut self) {
        self.reconcile_capture_topology();

        // Skip parked sessions waiting on `capture_pace_timer`; it wakes them when their refresh interval elapses.
        for (session_id, client_id, frame_object, buffer_id) in self.captures.unpaced_pending_sessions() {
            self.execute_capture_frame(client_id, frame_object, session_id, buffer_id, true);
        }
    }

    /// Returns whether a capture outline is currently active (for tests),
    /// either from a recent single capture or from a live capture stream.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn has_active_capture_outline(&self) -> bool {
        self.shares.has_outlines() || self.has_open_capture_stream()
    }
}
