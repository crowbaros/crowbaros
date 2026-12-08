use std::time::Instant;

use super::*;
use crate::{State, event_loop::TimerKey};

impl State {
    pub(super) fn activate_ask(&mut self, pending: PendingAsk) {
        let serial = self.asks.next_serial();
        self.asks.show(ActiveAsk {
            conn_id: pending.conn_id,
            id: pending.id,
            act: pending.act,
            caller: pending.caller,
            own: pending.own,
            scroll_y: 0,
            max_scroll: 0,
            shown_from: None,
            dwell_started: None,
            dwell_generation: 0,
            dwell_timer: None,
            progress_timer: None,
            ready: false,
            hovered: None,
            pressed: None,
            dragging_scrollbar: false,
            output_number: None,
            output_origin: (0, 0),
            output_logical_size: (0, 0),
            scale_120: crate::model::output::SCALE_ONE,
            region_local: Rect::default(),
            card_rect_local: Rect::default(),
            card_rect_desktop: Rect::default(),
            yes_rect_desktop: Rect::default(),
            no_rect_desktop: Rect::default(),
            allow_rect_desktop: None,
            act_box_desktop: Rect::default(),
            hint_height: HINT_LINE,
            scrollbar_rect_desktop: None,
            shaped_act: None,
            chrome: None,
            cached_image: None,
            serial,
        });
        let thread = self.asks.active().is_some_and(|a| a.caller.is_thread());
        self.rebuild_active_ask_layout_and_render();
        if !self.locked() {
            if thread {
                // Thread asks only take keyboard focus from the Agent's surface and pointer focus over it.
                self.refresh_keyboard_focus();
                if self.ask_takes_pointer() {
                    self.leave_pointer_focus();
                    self.reset_cursor();
                }
            } else {
                self.input_taken_by_ask();
            }
        }
        self.reconcile_ask_dwell();
        self.queue_redraw_all();
    }

    pub(super) fn dismiss_active_ask(&mut self) {
        self.reset_active_ask_dwell();
        self.asks.take_active();
        self.ask_pick_next();
        if self.asks.active().is_none() {
            self.refresh_keyboard_focus();
            self.refresh_pointer_focus();
            self.queue_redraw_all();
        }
    }

    /// Shows the next ask when none shows: the person's first, then a
    /// thread's, if the Agent's surface shows to draw it over.
    pub(super) fn ask_pick_next(&mut self) {
        if self.asks.active().is_some() {
            return;
        }
        if let Some(next) = self.asks.next_person_ask() {
            self.activate_ask(next);
            return;
        }
        if self.asks.thread_asks_waiting() != 0
            && self.thread_ask_output_info().is_some()
            && let Some(next) = self.asks.next_thread_ask()
        {
            self.activate_ask(next);
        }
    }

    /// The thread's ask that shows goes back to wait, first in line, without
    /// an answer: the Agent's surface went away, or the person's own ask came.
    pub(super) fn demote_active_thread_ask(&mut self) {
        if !self.asks.active().is_some_and(|a| a.caller.is_thread()) {
            return;
        }
        self.reset_active_ask_dwell();
        let Some(active) = self.asks.take_active() else {
            return;
        };
        self.asks.thread_ask_waits_first(PendingAsk {
            conn_id: active.conn_id,
            id: active.id,
            act: active.act,
            caller: active.caller,
            own: active.own,
        });
        self.refresh_keyboard_focus();
        self.refresh_pointer_focus();
        self.queue_redraw_all();
    }

    /// Follows the Agent's surface for a thread's ask, once a turn before the
    /// displays draw: shows a waiting one when the surface shows, sends the
    /// one that shows back to wait when the surface goes, and lays it out
    /// again, with its half second afresh, when the surface moves or resizes.
    pub(crate) fn ask_track_agent_surface(&mut self) {
        match self.asks.active() {
            Some(active) if active.caller.is_thread() => {
                let Some(info) = self.active_ask_output_info() else {
                    self.demote_active_thread_ask();
                    self.ask_pick_next();
                    return;
                };
                let moved = active.output_number != Some(info.number)
                    || active.output_origin != info.origin
                    || active.output_logical_size != info.logical_size
                    || active.scale_120 != info.scale_120
                    || active.region_local != info.region;
                if moved {
                    self.reset_active_ask_dwell();
                    self.rebuild_active_ask_layout_and_render();
                    self.reconcile_ask_dwell();
                    self.queue_redraw_all();
                }
            }
            Some(_) => {}
            None => self.ask_pick_next(),
        }
    }

    /// The thread IDs whose asks wait or show, in order, each once: what the
    /// shell shows in the mark.
    pub(crate) fn ask_waiting_threads(&self) -> Vec<String> {
        self.asks.waiting_threads()
    }

    /// A Stop: every thread's ask, shown or waiting, is answered `no`.
    pub(crate) fn refuse_thread_asks(&mut self, reason: &str) {
        for ask in self.asks.take_thread_asks() {
            let reply = decision_reply(&ask.id, "no", Some(reason), &ask.act);
            self.send_root_helper(ask.conn_id, &reply);
            if !self.flush_root_helper(ask.conn_id) {
                self.close_root_helper(ask.conn_id);
            }
        }
        if let Some(active) = self.asks.active().filter(|a| a.caller.is_thread()) {
            let conn_id = active.conn_id;
            let reply = decision_reply(&active.id, "no", Some(reason), &active.act);
            self.send_root_helper(conn_id, &reply);
            if !self.flush_root_helper(conn_id) {
                self.close_root_helper(conn_id);
                return;
            }
            self.dismiss_active_ask();
        }
    }

    pub(super) fn reset_active_ask_dwell(&mut self) {
        self.asks.reset_dwell(&mut self.event_loop);
    }

    /// Starts or updates the half-second wait when the active ask is visible,
    /// unchanged, uncovered, and scrolled to its end.
    pub(super) fn reconcile_ask_dwell(&mut self) {
        let visible = !self.locked() && !self.asks.covered();
        let Some(active) = self.asks.active_mut() else {
            return;
        };
        let can_dwell = visible && active.output_number.is_some() && active.scroll_y >= active.max_scroll;
        if !can_dwell {
            self.reset_active_ask_dwell();
            self.render_active_ask_card(Instant::now());
            return;
        }
        if active.dwell_started.is_some() || active.shown_from.is_some() {
            return;
        }
        // Start the 500ms dwell clock at frame presentation (`ask_frame_presented`), not draw time, so slow/dropped frames don't shorten it.
        let output = active.output_number;
        let next_draw = self
            .outputs()
            .iter()
            .find(|candidate| Some(candidate.number) == output)
            .map(|output| output.draws + 1);
        if let Some(active) = self.asks.active_mut() {
            active.shown_from = next_draw;
            active.ready = false;
        }
        self.render_active_ask_card(Instant::now());
        self.queue_redraw_all();
    }

    /// The display `number` has shown a frame. If it is the first to hold the
    /// ask as it is now, the half-second wait starts here.
    pub(crate) fn ask_frame_presented(&mut self, number: u64) {
        if self.locked() || self.asks.covered() {
            return;
        }
        let presented = self
            .outputs()
            .iter()
            .find(|output| output.number == number)
            .map_or(0, |output| output.presented);
        let Some(active) = self.asks.active_mut() else {
            return;
        };
        if active.output_number != Some(number)
            || active.dwell_started.is_some()
            || active.shown_from.is_none_or(|draw| presented < draw)
        {
            return;
        }
        active.shown_from = None;
        active.dwell_generation = active.dwell_generation.wrapping_add(1);
        let generation = active.dwell_generation;
        let start = Instant::now();
        active.dwell_started = Some(start);
        active.ready = false;
        active.dwell_timer = Some(
            self.event_loop
                .set_timer(start + ASK_DWELL, TimerKey::AskDwell(generation)),
        );
        active.progress_timer = Some(
            self.event_loop
                .set_timer(start + ASK_PROGRESS_TICK, TimerKey::AskProgress(generation)),
        );
    }

    pub(crate) fn ask_dwell_timer(&mut self, generation: u64) {
        let now = Instant::now();
        let matches = self.asks.active().is_some_and(|a| a.dwell_generation == generation);
        if !matches {
            return;
        }
        if self.ask_is_ready(now) {
            if let Some(active) = self.asks.active_mut() {
                active.dwell_timer = None;
                if let Some(progress) = active.progress_timer.take() {
                    self.event_loop.cancel_timer(progress);
                }
                active.ready = true;
            }
            self.render_active_ask_card(now);
            self.queue_redraw_all();
        } else if let Some(active) = self.asks.active_mut()
            && let Some(start) = active.dwell_started
        {
            let remaining = ASK_DWELL.saturating_sub(now.saturating_duration_since(start));
            let timer = self.event_loop.set_timer(
                now + remaining.max(Duration::from_millis(1)),
                TimerKey::AskDwell(generation),
            );
            active.dwell_timer = Some(timer);
        }
    }

    pub(crate) fn ask_progress_timer(&mut self, generation: u64) {
        let now = Instant::now();
        let covered = self.asks.covered();
        let Some(active) = self.asks.active_mut() else {
            return;
        };
        if active.dwell_generation != generation {
            return;
        }
        active.progress_timer = None;
        if active.ready || active.dwell_started.is_none() || self.lock.locked() || covered {
            return;
        }
        if let Some(start) = active.dwell_started {
            if now.saturating_duration_since(start) >= ASK_DWELL {
                active.ready = true;
                if let Some(dwell) = active.dwell_timer.take() {
                    self.event_loop.cancel_timer(dwell);
                }
            } else {
                let timer = self
                    .event_loop
                    .set_timer(now + ASK_PROGRESS_TICK, TimerKey::AskProgress(generation));
                if let Some(active) = self.asks.active_mut() {
                    active.progress_timer = Some(timer);
                }
            }
        }
        self.render_active_ask_card(now);
        self.queue_redraw_all();
    }

    /// Whether an ask can be answered now: the person's, open on the
    /// unlocked desktop, or a thread's, shown over the Agent's surface.
    pub(crate) fn ask_live(&self) -> bool {
        if self.locked() {
            return false;
        }
        match self.asks.active() {
            Some(active) if active.caller.is_thread() => !self.asks.covered() && active.output_number.is_some(),
            Some(_) => true,
            None => false,
        }
    }

    /// Whether the ask has the keyboard: the person's always, a thread's
    /// while the Agent's surface is where the keyboard is on the desktop.
    pub(crate) fn ask_takes_keyboard(&self) -> bool {
        if !self.ask_live() {
            return false;
        }
        match self.asks.active() {
            Some(active) if active.caller.is_thread() => {
                // Let exclusive keyboard layers like the launcher keep focus over a thread ask.
                if self.exclusive_layer_keyboard_focus().is_some() {
                    return false;
                }
                let agent = self.agent_surface();
                agent.is_some() && self.desktop_keyboard_focus().map(|focus| self.root_of(focus)) == agent
            }
            Some(_) => true,
            None => false,
        }
    }

    /// Whether the ask has the pointer: the person's always, a thread's
    /// while the pointer is over the Agent's surface, or a press began on it.
    pub(crate) fn ask_takes_pointer(&self) -> bool {
        if !self.ask_live() {
            return false;
        }
        match self.asks.active() {
            Some(active) if active.caller.is_thread() => {
                let region = Rect::new(
                    active.output_origin.0 + active.region_local.x,
                    active.output_origin.1 + active.region_local.y,
                    active.region_local.width,
                    active.region_local.height,
                );
                let (px, py) = (self.pointer_at().0.floor() as i32, self.pointer_at().1.floor() as i32);
                // Let an in-progress grab, drag, or button press keep the pointer until it ends.
                let busy = self.grab.is_some() || self.dragging() || self.any_button_held();
                active.pressed.is_some() || active.dragging_scrollbar || (rect_contains(region, px, py) && !busy)
            }
            Some(_) => true,
            None => false,
        }
    }

    /// The Agent's surface takes the keyboard, as a click on it would give
    /// it: a thread's ask over it then has the keyboard.
    pub(crate) fn ask_give_agent_surface_the_keyboard(&mut self) {
        let Some(agent) = self.agent_surface() else {
            return;
        };
        if self.desktop_keyboard_focus().map(|focus| self.root_of(focus)) == Some(agent) {
            return;
        }
        if self.is_agent_window(agent) {
            self.focus_window(agent);
        } else {
            self.set_keyboard_focus(Some(agent));
        }
    }

    /// Whether the ask that shows is a thread's.
    pub(crate) fn ask_is_threads(&self) -> bool {
        self.asks.active().is_some_and(|a| a.caller.is_thread())
    }

    /// Whether the active ask has met every condition for a real yes at `now`.
    pub(crate) fn ask_is_ready(&self, now: Instant) -> bool {
        if self.locked() || self.asks.covered() {
            return false;
        }
        let Some(active) = self.asks.active() else {
            return false;
        };
        active.output_number.is_some()
            && active.scroll_y >= active.max_scroll
            && active
                .dwell_started
                .is_some_and(|start| now.saturating_duration_since(start) >= ASK_DWELL)
    }

    /// Called when the desktop locks: hides the ask and resets its dwell wait.
    pub(crate) fn ask_on_lock(&mut self) {
        if self.asks.active().is_some() {
            self.reset_active_ask_dwell();
            if let Some(active) = self.asks.active_mut() {
                active.hovered = None;
                active.pressed = None;
                active.dragging_scrollbar = false;
            }
        }
    }

    /// Called when the desktop unlocks: re-shows any active ask with a fresh
    /// half-second wait.
    pub(crate) fn ask_on_unlock(&mut self) {
        if self.asks.active().is_some() {
            // Claim input focus on unlock for asks that arrived while locked.
            if self.ask_is_threads() {
                self.refresh_keyboard_focus();
            } else {
                self.input_taken_by_ask();
            }
            self.rebuild_active_ask_layout_and_render();
            self.reconcile_ask_dwell();
            self.queue_redraw_all();
        }
    }

    /// Called when outputs are added, removed, moved, resized, or rescaled.
    pub(crate) fn ask_on_outputs_changed(&mut self) {
        let Some(active) = self.asks.active() else {
            return;
        };
        let target = self.active_ask_output_info();
        let changed = match target {
            Some(info) => {
                active.output_number != Some(info.number)
                    || active.output_origin != info.origin
                    || active.output_logical_size != info.logical_size
                    || active.scale_120 != info.scale_120
                    || active.region_local != info.region
            }
            None => active.output_number.is_some(),
        };
        if changed {
            self.reset_active_ask_dwell();
            self.rebuild_active_ask_layout_and_render();
            self.reconcile_ask_dwell();
            self.queue_redraw_all();
        }
    }

    pub(super) fn send_root_helper(&mut self, id: u64, message: &str) {
        self.asks.queue_reply(id, message);
    }

    pub(super) fn flush_root_helper(&mut self, id: u64) -> bool {
        self.asks.flush(&mut self.event_loop, id)
    }

    pub(super) fn close_root_helper(&mut self, id: u64) {
        self.asks.close_connection(&mut self.event_loop, id);
        if self.asks.shows_ask_from(id) {
            self.dismiss_active_ask();
        }
    }

    /// Snapshot of the active ask card for integration tests.
    #[doc(hidden)]
    pub fn ask_test_state(&self) -> Option<AskTestState> {
        let active = self.asks.active()?;
        Some(AskTestState {
            id: active.id.clone(),
            thread: match &active.caller {
                AskCaller::Person => None,
                AskCaller::Thread(thread) => Some(thread.clone()),
            },
            act: active.act.clone(),
            ready: active.ready && self.ask_is_ready(Instant::now()),
            scrollable: active.max_scroll > 0,
            scroll_y: active.scroll_y,
            max_scroll: active.max_scroll,
            card_rect: active.card_rect_desktop,
            yes_rect: active.yes_rect_desktop,
            no_rect: active.no_rect_desktop,
            allow_rect: active.allow_rect_desktop,
            act_box_rect: active.act_box_desktop,
            output: active.output_number,
            region: Rect::new(
                active.output_origin.0 + active.region_local.x,
                active.output_origin.1 + active.region_local.y,
                active.region_local.width,
                active.region_local.height,
            ),
            hint_rect: Rect::new(
                active.card_rect_desktop.x + 20,
                active.act_box_desktop.y + active.act_box_desktop.height + 10,
                active.card_rect_desktop.width - 40,
                active.hint_height,
            ),
        })
    }

    /// The thread IDs whose asks wait or show, for tests.
    #[doc(hidden)]
    pub fn ask_waiting_threads_for_tests(&self) -> Vec<String> {
        self.ask_waiting_threads()
    }

    /// The ask is covered while no display shows it though the desktop is
    /// unlocked: the backend says so when another virtual terminal takes the
    /// displays, and again when they are back. The wait stops while it is
    /// covered and starts afresh when it is shown again.
    pub fn ask_set_covered(&mut self, covered: bool) {
        if self.asks.covered() == covered {
            return;
        }
        self.asks.set_covered(covered);
        if covered {
            self.reset_active_ask_dwell();
            if let Some(active) = self.asks.active_mut() {
                active.hovered = None;
                active.pressed = None;
                active.dragging_scrollbar = false;
            }
        } else {
            self.reconcile_ask_dwell();
        }
        self.render_active_ask_card(Instant::now());
        self.queue_redraw_all();
    }
}
