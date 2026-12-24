// SPDX-License-Identifier: MIT
use crate::agent::controller::ProjectPanel;
use crowbar_ui::Typeface;
use gpui::{Pixels, Size, px};
use std::time::{Duration, Instant};

const SAME_GESTURE: Duration = Duration::from_millis(500);
pub(super) const SNAP_ROOM: Pixels = px(2.);
const ROUNDING: Pixels = px(0.1);

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Sheet {
    pub(super) panel: ProjectPanel,
    pub(super) room: Size<Pixels>,
    pub(super) faces: [Typeface; 2],
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct View {
    pub(super) top: Pixels,
    pub(super) bottom: Pixels,
    pub(super) end: Pixels,
    pub(super) width: Pixels,
    pub(super) line: Pixels,
}

impl View {
    fn too_small(&self) -> bool {
        self.bottom - self.top + ROUNDING < self.line * 2.
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reading {
    Unmeasured,
    TooSmall,
    Partial,
    Whole,
}

#[derive(Default)]
pub(super) struct ReviewGate {
    sheet: Option<Sheet>,
    view: View,
    read_to: Pixels,
    shown_since: Option<Instant>,
    busy_since: Option<Instant>,
    pressed: Option<Reading>,
}

pub(super) fn rested(since: Instant, now: Instant) -> bool {
    now.saturating_duration_since(since) >= SAME_GESTURE
}

impl ReviewGate {
    pub(super) fn laid_out(&mut self, sheet: Sheet, view: View, now: Instant) -> bool {
        let before = self.reading(&sheet);
        if before == Reading::Unmeasured || self.view.width != view.width {
            self.read_to = px(0.);
            self.shown_since = Some(now);
            self.busy_since = Some(now);
            self.pressed = None;
        }
        self.view = view;
        if !view.too_small() && view.top <= self.next_line() {
            self.read_to = self.read_to.max(view.bottom.min(view.end));
        }
        let changed = before != self.reading_now();
        self.sheet = Some(sheet);
        changed
    }

    fn next_line(&self) -> Pixels {
        (self.read_to - self.view.line).max(px(0.))
    }

    pub(super) fn ahead(&self) -> Pixels {
        self.next_line() - SNAP_ROOM - self.view.top
    }

    fn reading_now(&self) -> Reading {
        if self.read_to >= self.view.end {
            Reading::Whole
        } else if self.view.too_small() {
            Reading::TooSmall
        } else {
            Reading::Partial
        }
    }

    pub(super) fn reading(&self, sheet: &Sheet) -> Reading {
        if self.sheet.as_ref() == Some(sheet) {
            self.reading_now()
        } else {
            Reading::Unmeasured
        }
    }

    pub(super) fn press(&mut self, sheet: &Sheet, now: Instant) {
        let reading = self.reading(sheet);
        let since = match reading {
            Reading::Partial => self.shown_since,
            _ => self.busy_since,
        };
        self.pressed = since.is_some_and(|since| rested(since, now)).then_some(reading);
        self.busy_since = Some(now);
    }

    pub(super) fn release(&mut self, sheet: &Sheet) -> Reading {
        let pressed = self.pressed.take();
        pressed
            .filter(|_| self.reading(sheet) != Reading::Unmeasured)
            .unwrap_or(Reading::Unmeasured)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;
    use proptest::prelude::*;

    const LINE: u16 = 10;
    const END: u16 = 100;
    const PADDING: f32 = 6.;
    const SLIP: f32 = 0.01;

    #[derive(Clone, Copy, Debug)]
    enum Step {
        Open(u64),
        Resize(u8),
        Lay(u16, u16),
        Down,
        Up,
        Wait(u64),
    }

    fn step() -> impl Strategy<Value = Step> {
        prop_oneof![
            (0..3_u64).prop_map(Step::Open),
            (1..3_u8).prop_map(Step::Resize),
            (0..END, 0..=END).prop_map(|(top, height)| Step::Lay(top, top + height)),
            (0..=1_u16).prop_map(|half| Step::Lay(half * 45, 55 + half * 45)),
            Just(Step::Lay(0, END)),
            Just(Step::Down),
            Just(Step::Up),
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

    fn view(top: u16, bottom: u16, end: u16, line: u16) -> View {
        View {
            top: px(f32::from(top)),
            bottom: px(f32::from(bottom)),
            end: px(f32::from(end)),
            width: px(300.),
            line: px(f32::from(line)),
        }
    }

    fn every_line_was_in_view(frames: &[(u16, u16)]) -> bool {
        (0..=END - LINE).all(|line| {
            frames
                .iter()
                .any(|(top, bottom)| *top <= line && line + LINE <= *bottom && bottom - top >= 2 * LINE)
        })
    }

    fn runs(past: &[(u64, Sheet, Step)], now: &Sheet, read: fn(&[(u16, u16)]) -> bool) -> bool {
        let Some(down) = past
            .iter()
            .rposition(|(_, _, step)| matches!(step, Step::Down | Step::Up))
        else {
            return false;
        };
        let (pressed_at, pressed_on, last) = &past[down];
        let opened = past[..down]
            .iter()
            .rposition(|(_, _, step)| matches!(step, Step::Open(_)))
            .map_or(0, |open| open + 1);
        let laid = |(at, sheet, step): &(u64, Sheet, Step)| match step {
            Step::Lay(top, bottom) => Some((*at, sheet.clone(), (*top, *bottom))),
            _ => None,
        };
        let mut frames: Vec<_> = past[opened..down].iter().filter_map(laid).collect();
        let first = frames.iter().rposition(|(_, sheet, _)| sheet != pressed_on);
        frames.drain(..first.map_or(0, |other| other + 1));
        let rested = |at: u64| pressed_at - at >= 500;
        let views: Vec<_> = frames.iter().map(|(_, _, view)| *view).collect();
        matches!(last, Step::Down)
            && pressed_on == now
            && !past[down..].iter().any(|(_, sheet, step)| {
                matches!(step, Step::Open(_)) || matches!(step, Step::Lay(..)) && sheet != pressed_on
            })
            && read(&views)
            && frames.first().is_some_and(|(at, _, _)| rested(*at))
            && past[..down]
                .iter()
                .filter(|(_, _, step)| matches!(step, Step::Down))
                .all(|(at, _, _)| rested(*at))
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(4000))]
        #[test]
        fn run_needs_a_rested_press_on_a_review_whose_every_line_was_in_view(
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
                    Step::Lay(top, bottom) => {
                        gate.laid_out(current.clone(), view(top, bottom, END, LINE), now);
                    }
                    Step::Down => gate.press(&current, now),
                    Step::Up => {
                        let whole = gate.release(&current) == Reading::Whole;
                        prop_assert!(!whole || runs(&past, &current, every_line_was_in_view));
                        prop_assert!(whole || !runs(&past, &current, |views| views.contains(&(0, END))));
                    }
                    Step::Wait(more) => at += more,
                }
                past.push((at, current.clone(), step));
            }
        }

        #[test]
        fn going_on_from_the_last_line_read_shows_every_line_in_few_steps(
            scale in (20..=60_u8).prop_map(|step| f32::from(step) / 20.),
            line in 8..40_u8,
            lines in 1..200_u16,
            room in 0..400_u16,
            from in 0..8000_u16,
        ) {
            let snap = |at: f32| (at * scale).round() / scale;
            let (line, room) = (snap(f32::from(line)), snap(f32::from(room)));
            let end = line * f32::from(lines);
            let most = (end + 2. * PADDING - room).max(0.);
            let (mut gate, now, sheet) = (ReviewGate::default(), Instant::now(), sheet(0, 1));
            let mut offset = f32::from(from).min(most);
            let mut seen = vec![false; usize::from(lines)];
            let mut last = None;
            for _ in 0..=2 * lines + 2 {
                let top = snap(offset) - PADDING;
                let shown = View { top: px(top), bottom: px(top + room), end: px(end), width: px(300.), line: px(line) };
                gate.laid_out(sheet.clone(), shown, now);
                for (n, seen) in (0..lines).map(f32::from).zip(&mut seen) {
                    *seen |= top <= n * line + SLIP && (n + 1.) * line <= top + room + SLIP;
                }
                if gate.reading(&sheet) != Reading::Partial {
                    break;
                }
                prop_assert!(last.is_none_or(|last| top > last), "stayed at {top}");
                last = (gate.read_to > px(0.)).then_some(top);
                offset = (offset + f32::from(gate.ahead())).clamp(0., most);
            }
            let expected = if room + SLIP < 2. * line { Reading::TooSmall } else { Reading::Whole };
            prop_assert_eq!(gate.reading(&sheet), expected);
            prop_assert!(expected == Reading::TooSmall || seen.iter().all(|seen| *seen));
        }
    }

    #[test]
    fn a_review_laid_out_at_another_width_is_read_again() {
        let (mut gate, start, sheet) = (ReviewGate::default(), Instant::now(), sheet(0, 1));
        gate.laid_out(sheet.clone(), view(0, END, END, LINE), start);
        assert_eq!(gate.reading(&sheet), Reading::Whole);
        let narrow = View {
            width: px(200.),
            ..view(0, END, 2 * END, LINE)
        };
        assert!(gate.laid_out(sheet.clone(), narrow, start + SAME_GESTURE));
        gate.press(&sheet, start + SAME_GESTURE);
        assert_eq!(gate.release(&sheet), Reading::Unmeasured);
        assert_eq!(gate.reading(&sheet), Reading::Partial);
    }
}
