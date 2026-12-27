//! Lock: a state of the compositor, in which it shows the shell's
//! lock screen and nothing else.
//!
//! The shell's request, the idle timer, and the shell request and idle timer lock the session.
//! While it is locked, the lock screen hears the person's keys at once, so
//! that they type their password with nothing first.
//!
//! While it is locked, the shell's lock screen is the only thing drawn: its
//! layer surfaces whose namespace is [`LOCK_NAMESPACE`]. It may have one on
//! each display. A display without one is blank, as one just plugged in is. Input
//! goes to the lock screen alone: nothing else can be under the pointer or
//! have the keyboard, and no chord of the compositor's acts.
//!
//! The pointer reaches the lock surface under it. The keyboard goes to one
//! that asks for exclusive keyboard interactivity, and to nobody while none
//! does, so a click on one that does not ask only tells the shell. The shell
//! moves the keyboard by asking on the new surface and no longer on the old
//! one, in either order. Where several ask as the session locks, the last
//! mapped has it, and from then on the one that asked or was clicked last.
//! When that one goes or stops asking, the last mapped of the others that ask
//! has it at once.
//!
//! The person's recorder is told, and each of its sessions stops, before `lock`
//! returns. The recorder lets go of the microphone and then ends those
//! sessions, and the displays stay blank until it has, or for
//! [`LOCK_SCREEN_HELD_WITHIN`], so that a stuck recorder keeps nobody from the
//! lock screen. Else one that shows says that nothing listens.
//!
//! A `lock` on the control channel is answered once every display shows the
//! session locked: each has shown a frame drawn since, blank or the lock
//! screen. The suspend hook waits for that answer, so the machine never
//! sleeps with the desktop on screen for whoever wakes it to see. Until the
//! answer, the connection hears nothing else, so its replies keep their
//! order. A display that shows no frame within [`LOCK_SHOWN_WITHIN`], as one
//! switched off, holds the answer no longer: it comes then, still `ok`, as
//! the session is locked, and the log names the display.
//!
//! An unlock authority ends it: a privileged part of Base, at a socket and
//! user ID of its own (`--unlock-socket`, `--unlock-uid`), that checks the
//! person's password and says `unlock`. Once there is one, the shell's word
//! is not enough, and the compositor can start locked (`--start-locked`).
//! Without one, the shell's request ends it, and the compositor starts
//! unlocked. The `lock` and `unlock` messages are in `control/requests.rs`.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

pub use crate::model::lock::LOCK_NAMESPACE;
use crate::{State, event_loop::TimerKey, log, model::ids::SurfaceId};

/// What a locked display shows where no lock screen is: a near-black blue
/// (`#030B13`), whatever the person's theme and wallpaper.
pub const LOCKED_BACKGROUND: u32 = 0xff03_0b13;

/// The longest a `lock` waits for its answer: for every display to show the
/// session locked. One that shows no frame by then, as one switched off,
/// does not hold it longer.
pub const LOCK_SHOWN_WITHIN: Duration = Duration::from_secs(1);

/// The longest the lock screen waits for the recorder to end the sessions the
/// lock stopped.
pub const LOCK_SCREEN_HELD_WITHIN: Duration = Duration::from_millis(300);

impl State {
    /// Shows the lock screen from now on, if it was held.
    pub(crate) fn show_lock_screen(&mut self) {
        if let Some(timer) = self.lock.show_screen() {
            self.cancel_timer(timer);
            self.queue_redraw_all();
            if let Some(surface) = self.keyboard_focus_surface() {
                self.lock_layer_shown(surface);
            }
        }
    }

    /// Offers a private display connection after eligible idle time.
    /// The lock and power deadlines continue independently.
    pub fn offer_idle_art(&mut self, socket: PathBuf, after: Duration) {
        self.end_idle_art();
        self.lock.configure_art(socket, after);
        self.arm_idle_timer();
    }

    fn may_show_idle_art(&self) -> bool {
        !self.locked()
            && !self.outputs.is_empty()
            && !self.ask_or_cover_active()
            && !self
                .screenshot_output
                .is_some_and(crate::model::layer::ScreenshotOutput::preparing)
            && !self.capturing_desktop()
            && self
                .lock
                .suspend_deadline()
                .is_none_or(|deadline| Instant::now() < deadline)
            && !self.idle_inhibited()
    }

    pub(crate) fn begin_idle_art(&mut self, visit: crate::model::lock::IdleVisit) {
        if visit.manual {
            self.queue_redraw_all();
        }
        *self.lock.idle_visit_mut() = Some(visit);
        self.arm_idle_timer();
    }

    pub(crate) fn start_screensaver(&mut self) -> Result<(), &'static str> {
        if !self.may_show_idle_art() || self.lock.idle_ran_out() == Some(true) {
            return Err("The desktop cannot show the screensaver right now.");
        }
        self.lock.request_screensaver()?;
        self.arm_idle_timer();
        Ok(())
    }

    pub(crate) fn manual_screensaver(&mut self) -> Option<PathBuf> {
        if !self.lock.manual_pending() {
            return None;
        }
        let eligible = self.may_show_idle_art() && self.lock.idle_ran_out() != Some(true);
        let path = self.lock.take_manual_offer(eligible, self.has_input_held());
        if !self.lock.manual_pending() {
            self.arm_idle_timer();
        }
        path
    }

    pub(crate) fn reconcile_idle_art(&mut self) {
        if self.lock.idle_client().is_some() && !self.may_show_idle_art() {
            self.defer_idle_art();
        }
    }

    pub(crate) fn defer_idle_art(&mut self) {
        if self.lock.idle_client().is_some() || self.lock.manual_pending() {
            self.end_idle_art();
            self.lock.defer_idle_offer();
            self.arm_idle_timer();
        }
    }

    fn reset_idle_art(&mut self) -> bool {
        let visible = self.showing_idle_art();
        self.end_idle_art();
        if self.lock.rearm_idle_offer() {
            self.arm_idle_timer();
        }
        visible
    }

    /// Locks the session: `by` says what asked, for the log.
    pub fn lock(&mut self, by: &str) {
        if self.lock.locked() {
            return;
        }
        log::info!("session locked by={by}");
        self.grab = None;
        self.cancel_drag();
        self.forget_drag_press();
        self.end_idle_art();
        self.lock.engage();
        self.recorder_lock_changed();
        if self.recorder_holds_session() {
            let timer = self.set_timer(Instant::now() + LOCK_SCREEN_HELD_WITHIN, TimerKey::LockScreenHeld);
            self.lock.hold_screen(timer);
        }
        self.ask_on_lock();
        self.clear_clipboard_history();
        self.screenshot_output = None;
        self.shares_on_lock();
        self.agent_input_on_lock();
        self.arm_idle_timer();
        self.lock.shown_from_next_draw(&self.outputs);
        self.refresh_keyboard_focus();
        if let Some(surface) = self.keyboard_focus_surface() {
            self.lock_layer_shown(surface);
        }
        self.forget_pointer_focus();
        self.set_client_cursor(None);
        self.refresh_pointer_focus();
        self.control_event("locked");
        self.queue_redraw_all();
    }

    /// Unlocks the desktop, as the unlock authority, or the shell where there
    /// is none, asks. The window that had the keyboard has it back, or the
    /// Agent's surface if it had it.
    pub fn unlock(&mut self) {
        if !self.lock.locked() {
            return;
        }
        log::info!("session unlocked");
        if let Some(timer) = self.lock.show_screen() {
            self.cancel_timer(timer);
        }
        self.lock.release();
        self.recorder_lock_changed();
        self.agent_input_on_unlock();
        self.ask_on_unlock();
        let before = self
            .desktop_keyboard_focus()
            .map(|focus| self.root_of(focus))
            .filter(|focus| {
                (self.agent_surface() == Some(*focus) && self.is_agent_surface_visible())
                    || self.window_is_shown(*focus)
            });
        self.set_keyboard_focus(before);
        self.refresh_pointer_focus();
        self.control_event("unlocked");
        self.input_seen();
        self.arm_idle_timer();
        self.queue_redraw_all();
    }

    /// A layer surface was shown, or asks for other keys. A lock screen shown
    /// while the session is locked, and given the keyboard, says so in the log.
    pub(crate) fn lock_layer_shown(&self, surface: SurfaceId) {
        if self.locked()
            && !self.lock_screen_held()
            && self.is_lock_screen(surface)
            && self.keyboard_focus_surface() == Some(surface)
        {
            log::info!("lock screen shown");
        }
    }

    /// Whether every display shows the session locked, or it is not locked:
    /// each output there was when it locked has shown a frame drawn since,
    /// blank or the lock screen. An output added since draws nothing else.
    pub(crate) fn lock_shown(&self) -> bool {
        self.lock_not_shown_on().is_empty()
    }

    /// The outputs that do not yet show the session locked, by name.
    pub(crate) fn lock_not_shown_on(&self) -> Vec<String> {
        let mut waiting = self.lock.not_shown_on(&self.outputs);
        if self.locked() && !self.mirrors_show_lock() {
            waiting.push("mirror".into());
        }
        waiting
    }

    /// Locks the session after this long without input, or never. The idle
    /// timer counts from now, or from the unlock while the session is locked.
    pub fn lock_after_idle(&mut self, after: Option<Duration>) {
        self.lock.lock_after_idle(after);
        self.reset_idle_art();
        self.arm_idle_timer();
    }

    /// Locks the session after this long without input, counting from now,
    /// and leaves a visit of the screensaver as it is, for tests.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn lock_after_idle_during_art_for_tests(&mut self, after: Duration) {
        self.lock.lock_after_idle(Some(after));
        self.arm_idle_timer();
    }

    pub(crate) fn power_timeouts(&self) -> (u32, u32) {
        self.lock.power_timeouts()
    }

    pub(crate) fn configure_power(&mut self, lock_after_secs: u32, suspend_after_secs: u32) {
        self.lock.configure_power(lock_after_secs, suspend_after_secs);
        self.reset_idle_art();
        self.arm_idle_timer();
    }

    /// The person did something: the idle timer starts again.
    pub(crate) fn input_seen(&mut self) -> bool {
        self.lock.input_seen();
        self.reset_idle_art()
    }

    pub(crate) fn key_or_button_seen(&mut self, pressed: bool) -> bool {
        if !pressed && self.lock.manual_pending() {
            self.lock.input_seen();
            return false;
        }
        self.input_seen()
    }

    pub(crate) fn ignore_pointer_for_art(&self) -> bool {
        self.lock.keyboard_only() && self.showing_idle_art()
    }

    pub(crate) fn pointer_input_seen(&mut self) -> bool {
        self.ignore_pointer_for_art() || self.input_seen()
    }

    pub(crate) fn pointer_motion_seen(&mut self) -> bool {
        if self.lock.manual_pending() || self.starting_screensaver() {
            return false;
        }
        self.pointer_input_seen()
    }

    /// Sets the idle timer in place of the one there was, or none while the
    /// session is locked: there is nothing left for it to do until unlock.
    pub(crate) fn arm_idle_timer(&mut self) {
        if let Some(timer) = self.lock.take_idle_timer() {
            self.cancel_timer(timer);
        }
        if let Some(deadline) = self
            .lock
            .idle_deadline()
            .into_iter()
            .chain(self.lock.idle_art_deadline())
            .min()
        {
            let timer = self.set_timer(deadline, TimerKey::IdleLock);
            self.lock.set_idle_timer(timer);
        }
    }

    /// The idle timer ran out: the session locks if nothing happened since,
    /// unless a shown surface inhibits idle. The timer is set again while
    /// the session is not locked.
    pub(crate) fn idle_timer(&mut self) -> Option<PathBuf> {
        if self.lock.idle_ran_out() == Some(true) {
            if self.idle_inhibited() {
                self.input_seen();
            } else {
                self.lock("idle");
            }
            self.arm_idle_timer();
            return None;
        }
        self.reconcile_idle_art();
        let eligible = self.may_show_idle_art() && !self.has_input_held();
        let offer = self.lock.take_idle_offer(eligible);
        self.arm_idle_timer();
        offer
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use super::*;
    use crate::state::{Backend, Drawn};

    struct Mirrored(Rc<Cell<bool>>);

    impl Backend for Mirrored {
        fn draw(&mut self, _: &State, _: u64) -> Drawn {
            Drawn::Flip
        }

        fn mirrors_show_lock(&self) -> bool {
            self.0.get()
        }
    }

    #[test]
    fn the_lock_reply_waits_for_the_mirror_after_the_source_flips() {
        let mut state = State::new().unwrap();
        let output = state.add_output("TEST-1", (640, 480), 60_000);
        let shown = Rc::new(Cell::new(false));
        state.set_backend(Mirrored(shown.clone()));
        assert!(state.lock_shown());
        state.lock("test");
        state.run_due_draws();
        state.frame_shown(output);
        assert_eq!(state.lock_not_shown_on(), ["mirror"]);
        shown.set(true);
        assert!(state.lock_shown());
    }
}
