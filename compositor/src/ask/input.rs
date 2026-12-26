use std::time::Instant;

use super::*;
use crate::{State, log};

impl State {
    /// Attempts to confirm the active ask from a real human confirm chord or
    /// Yes click. Returns `true` only when the ask was ready and answered `yes`.
    pub(crate) fn ask_try_confirm(&mut self) -> bool {
        let now = Instant::now();
        if !self.ask_is_ready(now) {
            return false;
        }
        let Some(active) = self.asks.active() else {
            return false;
        };
        if let Some(own) = active.own.clone() {
            self.own_ask_granted(own);
            self.dismiss_active_ask();
            return true;
        }
        let conn_id = active.conn_id;
        let Some(act) = active.act.sent() else {
            self.dismiss_active_ask();
            return true;
        };
        let reply = decision_reply(&active.id, "yes", None, act);
        self.send_root_helper(conn_id, &reply);
        if !self.flush_root_helper(conn_id) {
            self.close_root_helper(conn_id);
            return true;
        }
        self.dismiss_active_ask();
        true
    }

    /// Refuses the active ask immediately (real human Escape or No click).
    pub(crate) fn ask_refuse(&mut self) -> bool {
        if !self.ask_live() {
            return false;
        }
        let Some(active) = self.asks.active() else {
            return false;
        };
        let conn_id = active.conn_id;
        let Some(act) = active.act.sent() else {
            if let Some(OwnAsk::Microphone { recording }) = active.own {
                self.recording_microphone_answered(recording, false);
            }
            self.dismiss_active_ask();
            return true;
        };
        let reply = decision_reply(&active.id, "no", Some("refused"), act);
        self.send_root_helper(conn_id, &reply);
        if !self.flush_root_helper(conn_id) {
            self.close_root_helper(conn_id);
            return true;
        }
        self.dismiss_active_ask();
        true
    }

    /// Scrolls the active ask's act viewport by `delta` logical pixels.
    pub(crate) fn ask_scroll_by(&mut self, delta: i32) {
        if !self.ask_live() || delta == 0 {
            return;
        }
        let Some(active) = self.asks.active_mut() else {
            return;
        };
        if active.max_scroll <= 0 {
            return;
        }
        let next = active.scroll_y.saturating_add(delta).clamp(0, active.max_scroll);
        if next == active.scroll_y {
            return;
        }
        active.scroll_y = next;
        self.render_active_ask_card(Instant::now());
        self.queue_redraw_all();
    }

    /// Jumps the active ask's scroll offset directly to `target` logical pixels.
    pub(crate) fn ask_scroll_to(&mut self, target: i32) {
        if !self.ask_live() {
            return;
        }
        let Some(active) = self.asks.active_mut() else {
            return;
        };
        let next = target.clamp(0, active.max_scroll);
        if next == active.scroll_y {
            return;
        }
        active.scroll_y = next;
        self.render_active_ask_card(Instant::now());
        self.queue_redraw_all();
    }

    /// Handles real human scroll keys (`Up`, `Down`, `PageUp`, `PageDown`,
    /// `Home`, `End`, `Space`) while an ask is shown.
    pub(crate) fn ask_handle_scroll_key(&mut self, key: u32) -> bool {
        let page = self
            .asks
            .active()
            .map_or(160, |a| (a.act_box_desktop.height - 24).max(SCROLL_STEP_LOGICAL));
        match key {
            108 => self.ask_scroll_by(SCROLL_STEP_LOGICAL),  // KEY_DOWN
            103 => self.ask_scroll_by(-SCROLL_STEP_LOGICAL), // KEY_UP
            109 | 57 => self.ask_scroll_by(page),            // KEY_PAGEDOWN | KEY_SPACE
            104 => self.ask_scroll_by(-page),                // KEY_PAGEUP
            102 => self.ask_scroll_to(0),                    // KEY_HOME
            107 => {
                let max = self.asks.active().map_or(0, |a| a.max_scroll);
                self.ask_scroll_to(max);
            } // KEY_END
            _ => return false,
        }
        true
    }

    /// Handles real human pointer motion while an ask is active.
    pub(crate) fn ask_pointer_motion(&mut self) {
        if !self.ask_live() {
            return;
        }
        if self.identity_check_shows() {
            self.identity_check_pointer_motion();
            return;
        }
        let (px, py) = (self.pointer_at().0.floor() as i32, self.pointer_at().1.floor() as i32);
        let scrollbar_target = self.asks.active().and_then(|active| {
            if !active.dragging_scrollbar {
                return None;
            }
            let track = active.scrollbar_rect_desktop?;
            if track.height <= 0 || active.max_scroll <= 0 {
                return Some(0);
            }
            let rel = (py - track.y).clamp(0, track.height);
            Some((i64::from(rel) * i64::from(active.max_scroll) / i64::from(track.height)) as i32)
        });
        if let Some(target) = scrollbar_target {
            self.ask_scroll_to(target);
            return;
        }
        let hovered = self.ask_button_at(px, py);
        let changed = self.asks.active_mut().is_some_and(|active| {
            if active.hovered != hovered {
                active.hovered = hovered;
                true
            } else {
                false
            }
        });
        if changed {
            self.render_active_ask_card(Instant::now());
            self.queue_redraw_all();
        }
    }

    /// Handles a real human pointer button event while an ask is active.
    pub(crate) fn ask_pointer_button(&mut self, button: u32, pressed: bool) {
        if !self.ask_live() || button != BTN_LEFT {
            return;
        }
        if self.identity_check_shows() {
            self.identity_check_pointer_button(pressed);
            return;
        }
        let (px, py) = (self.pointer_at().0.floor() as i32, self.pointer_at().1.floor() as i32);
        if pressed {
            if let Some(track) = self.asks.active().and_then(|a| a.scrollbar_rect_desktop)
                && track.contains(px, py)
            {
                if let Some(active) = self.asks.active_mut() {
                    active.dragging_scrollbar = true;
                    active.pressed = None;
                }
                let max = self.asks.active().map_or(0, |a| a.max_scroll);
                if track.height > 0 && max > 0 {
                    let rel = (py - track.y).clamp(0, track.height);
                    let target = (i64::from(rel) * i64::from(max) / i64::from(track.height)) as i32;
                    self.ask_scroll_to(target);
                }
                return;
            }
            let hit = self.ask_button_at(px, py);
            let ready = self.ask_is_ready(Instant::now());
            // No and Allow (which raises its own ask) do not require dwell.
            if let Some(active) = self.asks.active_mut() {
                active.pressed = hit.filter(|button| *button != AskButton::Yes || ready);
                active.hovered = hit;
            }
            self.render_active_ask_card(Instant::now());
            self.queue_redraw_all();
        } else {
            let was_dragging = self.asks.active_mut().is_some_and(|active| {
                let d = active.dragging_scrollbar;
                active.dragging_scrollbar = false;
                d
            });
            if was_dragging {
                return;
            }
            let hit = self.ask_button_at(px, py);
            let clicked = self
                .asks
                .active_mut()
                .and_then(|active| active.pressed.take())
                .filter(|pressed_btn| Some(*pressed_btn) == hit);
            match clicked {
                Some(AskButton::No) => {
                    self.ask_refuse();
                }
                Some(AskButton::Yes) => {
                    if !self.ask_try_confirm() {
                        self.render_active_ask_card(Instant::now());
                        self.queue_redraw_all();
                    }
                }
                Some(AskButton::Allow) => {
                    let thread = match self.asks.active().map(|a| &a.caller) {
                        Some(AskCaller::Thread(thread)) => Some(thread.clone()),
                        _ => None,
                    };
                    if let Some(thread) = thread
                        && let Err(reason) = self.raise_root_allowance_ask(&thread)
                    {
                        log::warning!("raised no root allowance ask for {thread}: {reason}");
                    }
                    self.render_active_ask_card(Instant::now());
                    self.queue_redraw_all();
                }
                None => {
                    self.render_active_ask_card(Instant::now());
                    self.queue_redraw_all();
                }
            }
        }
    }

    /// Handles a real human pointer wheel event while an ask is active.
    pub(crate) fn ask_pointer_axis(&mut self, vertical: f64) {
        if !self.ask_live() || vertical == 0.0 {
            return;
        }
        let sign = if self.input_config().natural_scroll { -1.0 } else { 1.0 };
        let pixels = (vertical * sign * 3.0).round() as i32;
        let step = if pixels == 0 {
            if vertical * sign > 0.0 {
                SCROLL_STEP_LOGICAL
            } else {
                -SCROLL_STEP_LOGICAL
            }
        } else {
            pixels
        };
        self.ask_scroll_by(step);
    }

    fn ask_button_at(&self, x: i32, y: i32) -> Option<AskButton> {
        let active = self.asks.active()?;
        if active.yes_rect_desktop.contains(x, y) {
            Some(AskButton::Yes)
        } else if active.no_rect_desktop.contains(x, y) {
            Some(AskButton::No)
        } else if active.allow_rect_desktop.is_some_and(|rect| rect.contains(x, y)) {
            Some(AskButton::Allow)
        } else {
            None
        }
    }
}
