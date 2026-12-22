use std::{
    os::unix::net::UnixStream,
    path::PathBuf,
    time::{Duration, Instant},
};

use crate::{
    event_loop::TimerId,
    model::{ids::ClientId, output::Output},
};

#[derive(Debug)]
pub(crate) struct IdleVisit {
    pub(crate) client: ClientId,
    pub(crate) permission: UnixStream,
    pub(crate) manual: bool,
    pub(crate) keyboard_only: bool,
}

#[derive(Debug)]
enum Offer {
    Waiting,
    Deferred(Instant),
    Manual(Instant),
    Attempted,
}

#[derive(Debug)]
pub(crate) struct Lock {
    art_offer: Option<(PathBuf, Duration)>,
    offer: Offer,
    art_visit: Option<IdleVisit>,
    locked: bool,
    /// For each output there was when the session locked, the first draw
    /// that shows it locked.
    locked_from: Vec<(u64, u64)>,
    /// How long without input before the session locks itself.
    idle_after: Option<Duration>,
    /// Optional suspend timeout in seconds (emits `idle_suspend` to the shell).
    suspend_after: Option<Duration>,
    last_input: Instant,
    timer: Option<TimerId>,
    /// The lock screen is not drawn yet, for as long as this at the most.
    screen_held: Option<TimerId>,
}

impl Default for Lock {
    fn default() -> Self {
        Lock {
            locked: false,
            art_offer: None,
            offer: Offer::Waiting,
            art_visit: None,
            locked_from: Vec::new(),
            idle_after: None,
            suspend_after: None,
            last_input: Instant::now(),
            timer: None,
            screen_held: None,
        }
    }
}

impl Lock {
    /// Whether the session is locked.
    pub(crate) fn locked(&self) -> bool {
        self.locked
    }

    /// The session is locked from now.
    pub(crate) fn engage(&mut self) {
        self.locked = true;
    }

    /// Every draw of `outputs` from the next on shows the session locked.
    pub(crate) fn shown_from_next_draw(&mut self, outputs: &[Output]) {
        self.locked_from = outputs.iter().map(|output| (output.number, output.draws + 1)).collect();
    }

    /// The session is locked no longer.
    pub(crate) fn release(&mut self) {
        self.locked = false;
        self.locked_from.clear();
    }

    /// Keep the lock screen from being drawn until [`Lock::show_screen`], for
    /// which `timer` is set.
    pub(crate) fn hold_screen(&mut self, timer: TimerId) {
        self.screen_held = Some(timer);
    }

    /// Whether the displays stay blank though there is a lock screen.
    pub(crate) fn screen_held(&self) -> bool {
        self.screen_held.is_some()
    }

    /// Draw the lock screen from now on. Returns the timer that was set for it
    /// if it was held.
    pub(crate) fn show_screen(&mut self) -> Option<TimerId> {
        self.screen_held.take()
    }

    /// The outputs that do not yet show the session locked, by name.
    pub(crate) fn not_shown_on(&self, outputs: &[Output]) -> Vec<String> {
        self.locked_from
            .iter()
            .filter_map(|(number, draw)| {
                outputs
                    .iter()
                    .find(|output| output.number == *number && output.presented < *draw)
                    .map(|output| output.name.clone())
            })
            .collect()
    }

    /// Locks the session after this long without input, or never, counting
    /// from now.
    pub(crate) fn lock_after_idle(&mut self, after: Option<Duration>) {
        self.idle_after = after;
        self.last_input = Instant::now();
    }

    pub(crate) fn power_timeouts(&self) -> (u32, u32) {
        let lock_secs = self
            .idle_after
            .map_or(0, |d| d.as_secs().min(u64::from(u32::MAX)) as u32);
        let suspend_secs = self
            .suspend_after
            .map_or(0, |d| d.as_secs().min(u64::from(u32::MAX)) as u32);
        (lock_secs, suspend_secs)
    }

    pub(crate) fn configure_power(&mut self, lock_after_secs: u32, suspend_after_secs: u32) {
        self.idle_after = (lock_after_secs > 0).then(|| Duration::from_secs(u64::from(lock_after_secs)));
        self.suspend_after = (suspend_after_secs > 0).then(|| Duration::from_secs(u64::from(suspend_after_secs)));
        self.last_input = Instant::now();
    }

    /// The person did something: the idle timer starts again.
    pub(crate) fn input_seen(&mut self) {
        self.last_input = Instant::now();
    }

    pub(crate) fn configure_art(&mut self, socket: PathBuf, after: Duration) {
        self.art_offer = Some((socket, after));
        self.offer = Offer::Waiting;
    }

    pub(crate) fn defer_idle_offer(&mut self) {
        self.offer = Offer::Deferred(Instant::now());
    }

    pub(crate) fn request_screensaver(&mut self) -> Result<(), &'static str> {
        if self.art_offer.is_none() {
            return Err("The screensaver is unavailable in this image.");
        }
        if self.art_visit.is_some() || self.manual_pending() {
            return Err("The screensaver is already starting or playing.");
        }
        self.offer = Offer::Manual(Instant::now() + Duration::from_secs(2));
        Ok(())
    }

    pub(crate) fn manual_pending(&self) -> bool {
        matches!(self.offer, Offer::Manual(_))
    }

    pub(crate) fn take_manual_offer(&mut self, eligible: bool, held: bool) -> Option<PathBuf> {
        let Offer::Manual(until) = self.offer else { return None };
        if !eligible || Instant::now() >= until {
            self.defer_idle_offer();
            return None;
        }
        if held {
            return None;
        }
        self.offer = Offer::Attempted;
        self.art_offer.as_ref().map(|(path, _)| path.clone())
    }

    pub(crate) fn keyboard_only(&self) -> bool {
        self.art_visit.as_ref().is_some_and(|visit| visit.keyboard_only)
    }

    pub(crate) fn manual_visit(&self) -> bool {
        self.art_visit.as_ref().is_some_and(|visit| visit.manual)
    }

    pub(crate) fn idle_art_deadline(&self) -> Option<Instant> {
        if self.locked {
            return None;
        }
        if self.art_visit.is_some() {
            return self.suspend_deadline();
        }
        let since = match self.offer {
            Offer::Waiting => self.last_input,
            Offer::Deferred(since) => since,
            Offer::Manual(until) => return Some(until),
            Offer::Attempted => return None,
        };
        let deadline = since.checked_add(self.art_offer.as_ref()?.1)?;
        self.suspend_deadline()
            .is_none_or(|suspend| deadline < suspend)
            .then_some(deadline)
    }

    pub(crate) fn take_idle_offer(&mut self, eligible: bool) -> Option<PathBuf> {
        if self.art_visit.is_some() || Instant::now() < self.idle_art_deadline()? {
            return None;
        }
        if self.manual_pending() || !eligible {
            self.defer_idle_offer();
            return None;
        }
        self.offer = Offer::Attempted;
        self.art_offer.as_ref().map(|(path, _)| path.clone())
    }

    pub(crate) fn rearm_idle_offer(&mut self) -> bool {
        let changed = !matches!(self.offer, Offer::Waiting);
        self.offer = Offer::Waiting;
        changed
    }

    pub(crate) fn idle_client(&self) -> Option<ClientId> {
        self.art_visit.as_ref().map(|v| v.client)
    }

    pub(crate) fn idle_visit_mut(&mut self) -> &mut Option<IdleVisit> {
        &mut self.art_visit
    }

    pub(crate) fn suspend_deadline(&self) -> Option<Instant> {
        self.suspend_after.and_then(|after| self.last_input.checked_add(after))
    }

    /// The idle timer there was, which the lock keeps no longer.
    pub(crate) fn take_idle_timer(&mut self) -> Option<TimerId> {
        self.timer.take()
    }

    /// When the session locks itself if the person does nothing more, or
    /// `None` while it is locked, as there is nothing left for the timer to
    /// do until unlock, or while it never locks itself.
    pub(crate) fn idle_deadline(&self) -> Option<Instant> {
        if self.locked {
            return None;
        }
        self.idle_after.map(|after| self.last_input + after)
    }

    /// Keeps the timer set for [`Lock::idle_deadline`].
    pub(crate) fn set_idle_timer(&mut self, timer: TimerId) {
        self.timer = Some(timer);
    }

    /// Whether the time without input has run out, or `None` when the
    /// session never locks itself.
    pub(crate) fn idle_ran_out(&self) -> Option<bool> {
        self.idle_after.map(|after| self.last_input.elapsed() >= after)
    }
}

/// The namespace of the shell's layer surface that is its lock screen.
pub const LOCK_NAMESPACE: &str = "crowbaros-lock";
