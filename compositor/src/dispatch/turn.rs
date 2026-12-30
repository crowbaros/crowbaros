//! One turn of the event loop: what is ready reaches the code that carries
//! it out, and what is queued is sent.

use std::{io, os::fd::AsFd, time::Duration};

use fulcrum_wire::protocol::wayland::wl_display;

use crate::{
    State,
    client::ProtocolError,
    event_loop::{Readiness, TimerKey, Token},
    model::ids::ClientId,
};

/// How many times one client's socket is read in one turn of the loop,
/// before other work gets its turn.
const READS_PER_TURN: usize = 8;

impl State {
    fn agent_input_pace_tick(&mut self, pace_id: u64) {
        #[cfg(any(test, feature = "test-support"))]
        if self.keep_agent_tick_for_tests(pace_id) {
            return;
        }
        self.run_agent_pace_tick(pace_id);
    }

    /// Holds every paced step of the Agent's input from now on, or runs the
    /// steps held and lets the pace go on.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn hold_agent_pace_for_tests(&mut self, hold: bool) {
        for pace_id in self.hold_agent_ticks_for_tests(hold) {
            self.run_agent_pace_tick(pace_id);
        }
    }

    /// Runs the paced steps held now, each once, and says whether there were
    /// any.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn step_agent_pace_for_tests(&mut self) -> bool {
        let held = self.hold_agent_ticks_for_tests(true);
        for &pace_id in &held {
            self.run_agent_pace_tick(pace_id);
        }
        !held.is_empty()
    }

    fn run_agent_pace_tick(&mut self, pace_id: u64) {
        if let Some((paced, act, target, prepared)) = self.advance_agent_pace(pace_id) {
            self.dispatch_tree_act(paced, act, target, prepared);
        }
    }

    /// Runs until [`State::stop`].
    pub fn run(&mut self) -> io::Result<()> {
        while self.running() {
            self.turn(None)?;
        }
        Ok(())
    }

    /// One turn of the loop: waits for at most `limit`, or until something
    /// is ready, handles it, and sends what is queued.
    pub fn turn(&mut self, limit: Option<Duration>) -> io::Result<()> {
        let (ready, timers) = self.event_loop.wait(limit)?;
        let turn_start = if !ready.is_empty() || !timers.is_empty() {
            crate::timing::begin_turn()
        } else {
            None
        };
        self.serial = self.serial.wrapping_add(1);
        for (token, readiness) in ready {
            match token {
                Token::Listener(index) => self.accept(index),
                Token::Client(id) => self.client_ready(id, readiness),
                Token::Waker => {
                    for job in self.take_remote_jobs() {
                        job(self);
                    }
                }
                Token::ControlListener => self.accept_control(crate::model::control::ChannelKind::Shell),
                Token::AuthorityListener => self.accept_control(crate::model::control::ChannelKind::Authority),
                Token::Control(id) => self.control_ready(id, readiness),
                Token::Clipboard => self.clipboard_ready(),
                Token::Quote => self.quote_ready(),
                Token::IdlePermission(id) => self.idle_permission_ready(id),
                Token::ThreadListener(sock_id) => self.accept_thread_socket(sock_id),
                Token::RootHelperListener => self.accept_root_helper(),
                Token::RootHelper(id) => self.root_helper_ready(id, readiness),
                Token::Held(surface) => self.release_held(surface),
                Token::Backend(source) => {
                    if let Some(mut backend) = self.backend.take() {
                        backend.ready(self, source);
                        if self.backend.is_none() {
                            self.backend = Some(backend);
                        }
                    }
                }
            }
        }
        for timer in timers {
            match timer {
                TimerKey::RetryListener(index) => self.retry_listener(index),
                TimerKey::RetryThreadListener(sock_id) => self.retry_thread_listener(sock_id),
                TimerKey::FrameWait(output, draw) => self.wait_over(output, Some(draw)),
                TimerKey::DrawDeadline(output, generation) => self.draw_deadline(output, generation),
                TimerKey::OffscreenFrameWait(workspace, draw) => self.offscreen_wait_over(workspace, draw),
                TimerKey::Clipboard(generation) => self.clipboard_timeout(generation),
                TimerKey::Quote(generation) => self.quote_timeout(generation),
                TimerKey::IdleLock => {
                    if let Some(path) = self.idle_timer()
                        && let Some(visit) = self.invite_idle_player(&path, false)
                    {
                        self.begin_idle_art(visit);
                    }
                }
                TimerKey::IdleArtGone(id) => {
                    if self.idle_art_client(id) {
                        self.disconnect(id);
                    }
                }
                TimerKey::LockShown(id) => self.answer_lock_anyway(id),
                TimerKey::LockScreenHeld => self.show_lock_screen(),
                TimerKey::CaptureOutline(id) => self.capture_outline_expired(id),
                TimerKey::AgentInputWait(id) => self.agent_input_wait_timeout(id),
                TimerKey::AgentInputPace(id) => self.agent_input_pace_tick(id),
                TimerKey::BridgeDelivery(client) => self.bridge_delivery_expired(client),
                TimerKey::CapturePace(session_id) => self.capture_pace_timer(session_id),
                TimerKey::CaptureStreamPromote(session_id) => self.capture_stream_promote_timer(session_id),
                TimerKey::CaptureStreamIdle(session_id) => self.capture_stream_idle_timer(session_id),
                TimerKey::HumanHoldCheck => self.human_hold_timer_expired(),
                TimerKey::AskDwell(generation) => self.ask_dwell_timer(generation),
                TimerKey::AskProgress(generation) => self.ask_progress_timer(generation),
                TimerKey::IdentityCheckRepeat => self.identity_check_repeats(),
                TimerKey::IdentityCheckLeft => self.identity_check_left_long_enough(),
                TimerKey::CloseWait(number) => self.close_wait_over(number),
                TimerKey::TreeWait(surface) => self.tree_wait_timer(surface),
                TimerKey::TreeIdle(surface) => self.tree_idle_timer(surface),
                TimerKey::VirtualInput(queue) => self.virtual_input_timer(queue),
                TimerKey::YoloDeadline => self.yolo_deadline_timer(),
                TimerKey::LayoutSave => self.layout_save_timer_expired(),
                TimerKey::OutputTrial(number) => self.output_trial_expired(number),
                TimerKey::RetryFrame(number) => self.retry_frame(number),
            }
        }
        self.pointer_follows_scene();
        let _ = self.flush_clients();
        crate::timing::note_clients_flushed(turn_start);
        self.reconcile_turn();
        self.run_due_draws();
        self.run_due_offscreen_draws();
        self.pointer_follows_scene();
        let disconnected = self.flush_clients();
        if disconnected {
            self.reconcile_turn();
        }
        if disconnected || self.redraws.any_due() {
            self.run_due_draws();
            self.run_due_offscreen_draws();
            if disconnected {
                self.pointer_follows_scene();
            }
            let _ = self.flush_clients();
        }
        self.answer_locks_shown();
        crate::timing::end_turn(turn_start);
        Ok(())
    }

    fn reconcile_turn(&mut self) {
        if self.lock_screen_held() && !self.recorder_holds_session() {
            self.show_lock_screen();
        }
        self.reconcile_idle_art();
        if let Some(path) = self.manual_screensaver()
            && let Some(visit) = self.invite_idle_player(&path, true)
        {
            self.begin_idle_art(visit);
        }
        self.agent_input_reconcile_owners();
        self.reconcile_microphone_asks();
        self.reconcile_capture_state();
        self.reconcile_trees();
        self.tell_shell_of_changes();
        self.tell_agent_of_changes();
        self.tell_lever_of_asks();
    }

    pub(crate) fn client_ready(&mut self, id: ClientId, readiness: Readiness) {
        if readiness.readable || readiness.hung_up {
            for _ in 0..READS_PER_TURN {
                let left = self.descriptors_left();
                let Some(client) = self.client_mut(id) else {
                    return;
                };
                if client.doomed {
                    break;
                }
                let waiting = client.conn.queued_fds();
                match client.conn.fill() {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(error) => {
                        client.fail(&error);
                        // What arrived before the close is still read.
                    }
                }
                let arrived = client.conn.queued_fds() > waiting;
                self.take_messages(id);
                if !self.client(id).is_some() {
                    break;
                }
                // Check fd reserve after dispatching buffered requests so freed fds count first; disconnect on excess so dead clients free fds now.
                if arrived && let Err(over) = self.may_keep_descriptors(id, left) {
                    self.refuse_descriptors(id, over);
                    break;
                }
                if self.client(id).is_none_or(|client| client.doomed) {
                    break;
                }
            }
        }
        if readiness.writable
            && let Some(client) = self.client_mut(id)
            && let Err(error) = client.conn.flush()
        {
            client.fail(&error);
        }
    }

    /// Closes the descriptors a client sent that no request has taken, and
    /// ends the client with a protocol error, unless it is ended already. The
    /// client goes now, and what its requests took with it, not when the
    /// turn ends: until it does, the shell's reserve is short by what it
    /// holds.
    pub(crate) fn refuse_descriptors(&mut self, id: ClientId, over: crate::model::limits::OverBudget) {
        if let Some(client) = self.client_mut(id) {
            client.conn.fds().clear();
            client.post_error(ProtocolError {
                object: 1,
                code: wl_display::error::NO_MEMORY,
                message: format!("no descriptor is taken: {over}"),
            });
            let _ = client.conn.flush();
            self.disconnect(id);
        }
    }

    pub(crate) fn take_messages(&mut self, id: ClientId) {
        loop {
            let Some(client) = self.client_mut(id) else {
                return;
            };
            if client.doomed {
                return;
            }
            let incoming = match client.conn.next_message() {
                Ok(Some(incoming)) => incoming,
                Ok(None) => return,
                Err(error) => {
                    client.post_error(ProtocolError {
                        object: 1,
                        code: wl_display::error::INVALID_METHOD,
                        message: format!("unreadable message: {error}"),
                    });
                    return;
                }
            };
            if let Err(error) = self.dispatch(id, incoming)
                && let Some(client) = self.client_mut(id)
            {
                client.post_error(error);
            }
        }
    }

    /// Sends what is queued for every client, watches the sockets that are
    /// full, and lets go of the clients that are done. Returns whether any
    /// client disconnected.
    pub(crate) fn flush_clients(&mut self) -> bool {
        let mut gone = Vec::new();
        for (id, client) in &mut self.clients {
            let flushed = match client.conn.flush() {
                Ok(flushed) => flushed,
                Err(error) => {
                    client.fail(&error);
                    true
                }
            };
            if client.doomed {
                gone.push(*id);
                continue;
            }
            if flushed == client.watching_writes {
                let watch = !flushed;
                if self
                    .event_loop
                    .set_writable(client.conn.stream().as_fd(), Token::Client(*id), watch)
                    .is_ok()
                {
                    client.watching_writes = watch;
                }
            }
        }
        let disconnected = !gone.is_empty();
        for id in gone {
            self.disconnect(id);
        }
        disconnected
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;

    use super::*;
    use crate::{client::Client, identity::Identity};

    /// An app refused for the reserve goes at once, with the descriptors
    /// its requests took. If it stayed until the turn ended, each app
    /// refused in the turn would leave the shell that much short.
    #[test]
    fn an_app_refused_for_the_reserve_goes_at_once() {
        use std::os::fd::OwnedFd;

        use fulcrum_wire::socket::Connection;

        use crate::{event_loop::Readiness, limits::RESERVE};

        let words = |words: &[u32]| -> Vec<u8> { words.iter().flat_map(|word| word.to_ne_bytes()).collect() };
        let sync = words(&[1, 12 << 16, 2]);
        let unknown = words(&[1, (8 << 16) | 9]);
        for (sent, why) in [
            (sync.clone(), "the refused app is still held"),
            (
                [sync, unknown].concat(),
                "the app a request of its own ended is still held",
            ),
        ] {
            let mut state = State::new().unwrap();
            let (stream, peer) = UnixStream::pair().unwrap();
            state.clients.insert(1, Client::new(1, stream, Identity::App).unwrap());
            let before = state.descriptors_held();
            state.set_descriptor_limit(before + RESERVE);

            let descriptor: OwnedFd = std::fs::File::open("/dev/null").unwrap().into();
            let mut peer = Connection::new(peer).unwrap();
            peer.queue(sent, vec![descriptor]).unwrap();
            assert!(peer.flush().unwrap());

            state.client_ready(
                1,
                Readiness {
                    readable: true,
                    writable: false,
                    hung_up: false,
                },
            );

            assert!(!state.clients.contains_key(&1), "{why}");
            assert_eq!(state.descriptors_held(), before - 1);
        }
    }
}
