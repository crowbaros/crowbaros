// SPDX-License-Identifier: MIT
use crate::agent::controller::ProjectPanel;
use crowbar_ui::Typeface;
use gpui::{Pixels, Size};
use std::time::{Duration, Instant};

const SAME_GESTURE: Duration = Duration::from_millis(500);

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Sheet {
    pub(super) panel: ProjectPanel,
    pub(super) room: Size<Pixels>,
    pub(super) faces: [Typeface; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reading {
    Unmeasured,
    Partial,
    Whole,
}

#[derive(Default)]
pub(super) struct ReviewGate {
    opened: Option<(ProjectPanel, Instant)>,
    shown: Option<(Sheet, Reading)>,
    busy_since: Option<Instant>,
    pressed: Option<Reading>,
    pressed_after_opening: bool,
}

fn rested(since: Instant, now: Instant) -> bool {
    now.saturating_duration_since(since) >= SAME_GESTURE
}

impl ReviewGate {
    pub(super) fn laid_out(&mut self, sheet: Sheet, end_in_view: bool, now: Instant) -> bool {
        if self.opened.as_ref().is_none_or(|(panel, _)| *panel != sheet.panel) {
            self.opened = Some((sheet.panel.clone(), now));
            self.pressed_after_opening = false;
        }
        let fresh = self.reading(&sheet) == Reading::Unmeasured;
        if fresh {
            self.busy_since = Some(now);
            self.pressed = None;
        } else if !end_in_view || self.reading(&sheet) == Reading::Whole {
            return false;
        }
        let reading = if end_in_view { Reading::Whole } else { Reading::Partial };
        self.shown = Some((sheet, reading));
        true
    }

    pub(super) fn reading(&self, sheet: &Sheet) -> Reading {
        match &self.shown {
            Some((shown, reading)) if shown == sheet => *reading,
            _ => Reading::Unmeasured,
        }
    }

    pub(super) fn press(&mut self, sheet: &Sheet, now: Instant) {
        let at_rest = self.busy_since.is_some_and(|since| rested(since, now));
        self.pressed = at_rest.then_some(self.reading(sheet));
        self.busy_since = Some(now);
        self.pressed_after_opening = self
            .opened
            .as_ref()
            .is_some_and(|(panel, since)| *panel == sheet.panel && rested(*since, now));
    }

    pub(super) fn release(&mut self, sheet: &Sheet) -> Reading {
        self.pressed_after_opening = false;
        let pressed = self.pressed.take();
        pressed
            .filter(|_| self.reading(sheet) != Reading::Unmeasured)
            .unwrap_or(Reading::Unmeasured)
    }

    pub(super) fn release_stop(&mut self, panel: &ProjectPanel) -> bool {
        self.pressed = None;
        std::mem::take(&mut self.pressed_after_opening)
            && self.opened.as_ref().is_some_and(|(opened, _)| opened == panel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{px, size};
    use proptest::prelude::*;

    #[derive(Clone, Copy, Debug)]
    enum Step {
        Open(u64),
        Resize(u8),
        Lay(bool),
        Down,
        Up,
        UpOnStop,
        Wait(u64),
    }

    fn step() -> impl Strategy<Value = Step> {
        prop_oneof![
            (0..3_u64).prop_map(Step::Open),
            (1..3_u8).prop_map(Step::Resize),
            any::<bool>().prop_map(Step::Lay),
            Just(Step::Lay(true)),
            Just(Step::Down),
            Just(Step::Up),
            Just(Step::UpOnStop),
            (0..900_u64).prop_map(Step::Wait),
            Just(Step::Wait(500)),
        ]
    }

    fn sheet(panel: u64, room: u8) -> Sheet {
        let palette = crate::theme::nullkeel_palettes().next().unwrap().1;
        Sheet {
            panel: ProjectPanel::Run(panel),
            room: size(px(f32::from(room)), px(100.)),
            faces: [palette.mono, palette.interface],
        }
    }

    fn shown_whole_and_rested(past: &[(u64, Sheet, Step)], now: &Sheet) -> bool {
        let Some(down) = past
            .iter()
            .rposition(|(_, _, step)| matches!(step, Step::Down | Step::Up | Step::UpOnStop))
        else {
            return false;
        };
        let (pressed_at, pressed_on, last) = &past[down];
        let opened = past[..down]
            .iter()
            .rposition(|(_, _, step)| matches!(step, Step::Open(_)))
            .map_or(0, |open| open + 1);
        let laid = |(at, sheet, step): &(u64, Sheet, Step)| match step {
            Step::Lay(end) => Some((*at, sheet.clone(), *end)),
            _ => None,
        };
        let mut frames: Vec<_> = past[opened..down].iter().filter_map(laid).collect();
        let first = frames.iter().rposition(|(_, sheet, _)| sheet != pressed_on);
        frames.drain(..first.map_or(0, |other| other + 1));
        let rested = |at: u64| pressed_at - at >= 500;
        matches!(last, Step::Down)
            && pressed_on == now
            && !past[down..].iter().any(|(_, sheet, step)| {
                matches!(step, Step::Open(_)) || matches!(step, Step::Lay(_)) && sheet != pressed_on
            })
            && frames.iter().any(|(_, _, end)| *end)
            && frames.first().is_some_and(|(at, _, _)| rested(*at))
            && past[..down]
                .iter()
                .filter(|(_, _, step)| matches!(step, Step::Down))
                .all(|(at, _, _)| rested(*at))
    }

    fn began_half_a_second_after_opening(past: &[(u64, Sheet, Step)]) -> bool {
        let opened = past
            .iter()
            .rposition(|(_, _, step)| matches!(step, Step::Open(_)))
            .map_or(0, |open| open + 1);
        let mut since = past[opened..]
            .iter()
            .skip_while(|(_, _, step)| !matches!(step, Step::Lay(_)));
        let Some((shown_at, _, _)) = since.next() else {
            return false;
        };
        since
            .filter(|(_, _, step)| matches!(step, Step::Down | Step::Up | Step::UpOnStop))
            .last()
            .is_some_and(|(at, _, step)| matches!(step, Step::Down) && at - shown_at >= 500)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(4000))]
        #[test]
        fn run_needs_a_rested_press_on_a_review_shown_to_its_end_and_stop_only_a_panel_open_long_enough(
            steps in prop::collection::vec(step(), 0..24)
        ) {
            let start = Instant::now();
            let (mut gate, mut at, mut current) = (ReviewGate::default(), 0, sheet(0, 1));
            let mut past = Vec::new();
            for step in steps {
                let now = start + Duration::from_millis(at);
                match step {
                    Step::Open(panel) => {
                        gate = ReviewGate::default();
                        current.panel = ProjectPanel::Run(panel);
                    }
                    Step::Resize(room) => current.room.width = px(f32::from(room)),
                    Step::Lay(end) => {
                        gate.laid_out(current.clone(), end, now);
                    }
                    Step::Down => gate.press(&current, now),
                    Step::Up => {
                        let expected = shown_whole_and_rested(&past, &current);
                        prop_assert_eq!(gate.release(&current) == Reading::Whole, expected);
                    }
                    Step::UpOnStop => {
                        let expected = began_half_a_second_after_opening(&past);
                        prop_assert_eq!(gate.release_stop(&current.panel), expected);
                    }
                    Step::Wait(more) => at += more,
                }
                past.push((at, current.clone(), step));
            }
        }
    }
}
