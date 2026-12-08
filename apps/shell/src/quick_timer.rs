// SPDX-License-Identifier: MIT
//! The quick timer the calendar popover counts down.

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QuickTimer {
    pub(crate) preset_secs: u32,
    pub(crate) remaining_secs: u32,
    pub(crate) running: bool,
    pub(crate) finished: bool,
}

impl Default for QuickTimer {
    fn default() -> Self {
        Self::with_preset(300)
    }
}

impl QuickTimer {
    pub(crate) fn with_preset(secs: u32) -> Self {
        Self {
            preset_secs: secs,
            remaining_secs: secs,
            running: false,
            finished: false,
        }
    }

    pub(crate) fn select_preset(&mut self, secs: u32) {
        self.preset_secs = secs;
        self.remaining_secs = secs;
        self.running = false;
        self.finished = false;
    }

    pub(crate) fn toggle(&mut self) {
        if self.remaining_secs == 0 {
            self.remaining_secs = self.preset_secs;
            self.finished = false;
        }
        self.running = !self.running;
    }

    pub(crate) fn reset(&mut self) {
        self.remaining_secs = self.preset_secs;
        self.running = false;
        self.finished = false;
    }

    pub(crate) fn tick_one_second(&mut self) -> bool {
        if !self.running {
            return false;
        }
        if self.remaining_secs > 1 {
            self.remaining_secs -= 1;
            true
        } else {
            self.remaining_secs = 0;
            self.running = false;
            self.finished = true;
            true
        }
    }

    pub(crate) fn formatted(&self) -> String {
        let mins = self.remaining_secs / 60;
        let secs = self.remaining_secs % 60;
        format!("{mins:02}:{secs:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_timer_counts_down_and_stops_at_zero() {
        let mut timer = QuickTimer::with_preset(2);
        assert_eq!(timer.formatted(), "00:02");
        assert!(!timer.tick_one_second());
        timer.toggle();
        assert!(timer.tick_one_second());
        assert_eq!(timer.formatted(), "00:01");
        assert!(timer.tick_one_second());
        assert_eq!(timer.formatted(), "00:00");
        assert!(!timer.running);
        assert!(timer.finished);
        assert!(!timer.tick_one_second());
        timer.reset();
        assert_eq!(timer.formatted(), "00:02");
        assert!(!timer.finished);
    }
}
