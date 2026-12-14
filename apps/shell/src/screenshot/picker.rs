// SPDX-License-Identifier: MIT
use crate::{capture::Selection, compositor::Target};

type Position = (f64, f64);
const DRAG_THRESHOLD: f64 = 3.;

impl Target {
    fn window_at(&self, (x, y): Position) -> Option<usize> {
        self.windows.iter().position(|&[l, t, w, h]| {
            let (l, t) = (f64::from(l), f64::from(t));
            (l..l + f64::from(w)).contains(&x) && (t..t + f64::from(h)).contains(&y)
        })
    }

    fn window(&self, index: usize) -> Option<Selection> {
        let &[l, t, w, h] = self.windows.get(index)?;
        let (l, t) = (f64::from(l), f64::from(t));
        Some(Selection::Window {
            top_left: (l, t),
            bottom_right: (l + f64::from(w), t + f64::from(h)),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Smart,
    Region,
    Window,
    Display,
}

impl Mode {
    pub(super) const ALL: [Self; 4] = [Self::Smart, Self::Region, Self::Window, Self::Display];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Smart => "Smart",
            Self::Region => "Region",
            Self::Window => "Window",
            Self::Display => "Display",
        }
    }

    pub(super) fn step(self, offset: usize) -> Self {
        Self::ALL[(self as usize + offset) % Self::ALL.len()]
    }
}

#[derive(Clone, Copy, Default)]
pub(super) enum Aspect {
    #[default]
    Free,
    Square,
    Portrait,
    Wide,
}

impl Aspect {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Free => "Free",
            Self::Square => "1:1",
            Self::Portrait => "3:4",
            Self::Wide => "16:9",
        }
    }

    pub(super) fn cycle(&mut self, reverse: bool) {
        let ratios = [Self::Free, Self::Square, Self::Portrait, Self::Wide];
        *self = ratios[(*self as usize + if reverse { 3 } else { 1 }) % ratios.len()];
    }

    fn end(self, start: Position, end: Position, target: &Target) -> Position {
        let (w, h) = (f64::from(target.width), f64::from(target.height));
        let (dx, dy) = (end.0.clamp(0., w) - start.0, end.1.clamp(0., h) - start.1);
        let ratio = match self {
            Self::Free => return (start.0 + dx, start.1 + dy),
            Self::Square => 1.,
            Self::Portrait => 0.75,
            Self::Wide => 16. / 9.,
        };
        let space_x = if dx < 0. { start.0 } else { w - start.0 };
        let space_y = if dy < 0. { start.1 } else { h - start.1 };
        let length = dx.abs().max(dy.abs() * ratio).min(space_x).min(space_y * ratio);
        (start.0 + length.copysign(dx), start.1 + (length / ratio).copysign(dy))
    }
}

#[derive(Clone, Copy)]
struct Press {
    start: Position,
    dragged: bool,
    drag_only: bool,
}

pub(super) struct Picker {
    pub target: Target,
    pub mode: Mode,
    pub annotate: bool,
    pub tools_at_top: bool,
    pub aspect: Aspect,
    pub pointer: Position,
    keyboard_window: Option<usize>,
    pressed: Option<Press>,
    region: Option<Selection>,
}

impl Picker {
    pub(super) fn new(target: Target, pointer: Position) -> Self {
        Self {
            target,
            mode: Mode::Smart,
            annotate: false,
            tools_at_top: false,
            aspect: Aspect::Free,
            pointer,
            keyboard_window: None,
            pressed: None,
            region: None,
        }
    }

    pub(super) fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        self.pressed = None;
        self.keyboard_window = (mode == Mode::Window).then(|| self.target.window_at(self.pointer).unwrap_or(0));
    }

    pub(super) fn restore(&mut self, last: Option<&crate::capture::LastRegion>) {
        self.set_mode(Mode::Region);
        if let Some(last) = last
            && last.output == self.target.output
            && last.size == (self.target.width, self.target.height)
        {
            self.region = Some(last.selection);
        }
    }

    pub(super) fn step_window(&mut self, reverse: bool) {
        let n = self.target.windows.len();
        if n > 0 && self.mode == Mode::Window {
            let index = self.keyboard_window.or_else(|| self.target.window_at(self.pointer));
            self.keyboard_window = Some(match (index, reverse) {
                (Some(i), true) => (i + n - 1) % n,
                (Some(i), false) => (i + 1) % n,
                (None, true) => n - 1,
                (None, false) => 0,
            });
        }
    }

    pub(super) fn move_to(&mut self, position: Position) {
        self.pointer = position;
        self.keyboard_window = None;
        if let Some(press) = &mut self.pressed {
            let (x, y) = press.start;
            press.dragged |= (position.0 - x).abs().max((position.1 - y).abs()) >= DRAG_THRESHOLD;
        }
    }

    pub(super) fn press(&mut self, position: Position) {
        self.move_to(position);
        self.pressed = Some(Press {
            start: position,
            dragged: false,
            drag_only: false,
        });
    }

    pub(super) fn press_guide(&mut self, position: Position) {
        if matches!(self.mode, Mode::Smart | Mode::Region) {
            self.move_to(position);
            self.pressed = Some(Press {
                start: position,
                dragged: false,
                drag_only: true,
            });
        }
    }

    pub(super) fn dragging(&self) -> bool {
        self.pressed.is_some()
    }

    pub(super) fn cancel_drag(&mut self) -> bool {
        self.pressed.take().is_some()
    }

    pub(super) fn selection(&self) -> Option<Selection> {
        let region = |start| Selection::Region {
            start,
            end: self.aspect.end(start, self.pointer, &self.target),
        };
        let window = || {
            let point = self.pressed.filter(|p| !p.dragged).map_or(self.pointer, |p| p.start);
            self.keyboard_window
                .or_else(|| self.target.window_at(point))
                .and_then(|index| self.target.window(index))
        };
        match self.mode {
            Mode::Display => Some(Selection::Display),
            Mode::Window => window(),
            Mode::Region => self
                .pressed
                .filter(|p| p.dragged)
                .map(|p| region(p.start))
                .or(self.region),
            Mode::Smart => {
                if let Some(Press {
                    start, dragged: true, ..
                }) = self.pressed
                {
                    return Some(region(start));
                }
                Some(window().unwrap_or(Selection::Display))
            }
        }
    }

    pub(super) fn release(&mut self, position: Position) -> Option<Selection> {
        self.pressed?;
        self.move_to(position);
        if self.pressed?.drag_only && !self.pressed?.dragged {
            self.pressed = None;
            return None;
        }
        if self.mode == Mode::Region
            && let Some(region @ Selection::Region { start: a, end: b }) = self.region
            && !self.pressed?.dragged
            && (a.0.min(b.0)..a.0.max(b.0)).contains(&position.0)
            && (a.1.min(b.1)..a.1.max(b.1)).contains(&position.1)
        {
            self.pressed = None;
            return Some(region);
        }
        let selection = self.selection();
        self.pressed = None;
        if let Some(Selection::Region { start, end }) = selection {
            let (width, height) = ((end.0 - start.0).abs(), (end.1 - start.1).abs());
            if width.min(height) < DRAG_THRESHOLD {
                return None;
            }
            if self.mode == Mode::Region {
                self.region = selection;
                return None;
            }
        }
        selection
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picker() -> Picker {
        Picker::new(
            Target {
                output: "Virtual-1".into(),
                width: 800,
                height: 600,
                scale_120: 150,
                windows: vec![[20, 20, 100, 80], [0, 0, 200, 200]],
            },
            (20., 20.),
        )
    }

    #[test]
    fn smart_click_picks_the_frontmost_window_or_the_display_in_open_space() {
        let mut picker = picker();
        for (position, expected) in [
            (
                (20., 20.),
                Selection::Window {
                    top_left: (20., 20.),
                    bottom_right: (120., 100.),
                },
            ),
            (
                (120., 20.),
                Selection::Window {
                    top_left: (0., 0.),
                    bottom_right: (200., 200.),
                },
            ),
            ((300., 80.), Selection::Display),
        ] {
            picker.press(position);
            assert_eq!(picker.selection(), Some(expected));
            assert_eq!(picker.release(position), Some(expected));
            assert_eq!(picker.release(position), None);
        }
    }

    #[test]
    fn a_click_stays_on_the_pressed_window_when_a_tiny_movement_crosses_its_edge() {
        for (x, index) in [(119., 0), (199., 1)] {
            let mut p = picker();
            let window = p.target.window(index);
            p.press((x, 50.));
            p.move_to((x + 1., 50.));
            assert_eq!(p.selection(), window);
            assert_eq!(p.release((x + 2., 50.)), window);
        }
    }

    #[test]
    fn a_drag_returning_near_its_anchor_keeps_smart_selection_open() {
        for end in [(101., 100.4), (200., 101.), (102., 300.)] {
            let mut p = picker();
            p.press((100., 100.));
            p.move_to((300., 300.));
            assert!(p.release(end).is_none());
            assert!(!p.dragging());
        }
    }

    #[test]
    fn a_stray_click_outside_a_manual_region_does_not_erase_it() {
        let mut p = picker();
        p.set_mode(Mode::Region);
        p.press((20., 20.));
        p.release((180., 120.));
        let original = p.selection();
        p.press((70., 70.));
        assert_eq!(p.selection(), original);
        assert_eq!(p.release((70., 70.)), original);
        p.press((350., 350.));
        assert!(p.release((350., 350.)).is_none());
        assert_eq!(original, p.selection());
        p.press((250., 250.));
        p.move_to((340., 430.));
        assert!(p.release((250.5, 251.)).is_none());
        assert_eq!(original, p.selection());
    }

    #[test]
    fn smart_drag_across_windows_commits_the_lit_region_on_release() {
        let mut p = picker();
        p.press((90., 50.));
        p.move_to((440., 480.));
        let lit = p.selection();
        assert_eq!(
            lit,
            Some(Selection::Region {
                start: (90., 50.),
                end: (440., 480.)
            })
        );
        assert_eq!(p.release(p.pointer), lit);
        p.press((90., 50.));
        assert!(p.cancel_drag());
        assert!(p.release((130., 200.)).is_none());
    }

    #[test]
    fn tab_changes_aspect_inside_the_output_even_during_a_reversed_drag() {
        let mut p = picker();
        p.press((60., 200.));
        p.move_to((0., 0.));
        p.aspect.cycle(false);
        assert_eq!(
            p.selection(),
            Some(Selection::Region {
                start: (60., 200.),
                end: (0., 140.)
            })
        );
        p.aspect.cycle(true);
        assert_eq!(
            p.release((0., 0.)),
            Some(Selection::Region {
                start: (60., 200.),
                end: (0., 0.)
            })
        );
    }

    #[test]
    fn manual_regions_wait_for_enter_and_restore_only_on_the_same_output() {
        let mut p = picker();
        p.set_mode(Mode::Region);
        p.press((7., 12.));
        assert!(p.release((42., 50.)).is_none());
        let last = crate::capture::LastRegion {
            output: p.target.output.clone(),
            size: (800, 600),
            selection: p.selection().unwrap(),
        };
        let mut another = picker();
        another.target.width = 400;
        another.restore(Some(&last));
        assert!(another.selection().is_none());
        another.target.width = 800;
        another.restore(Some(&last));
        assert_eq!(another.selection(), p.selection());
    }

    #[test]
    fn keyboard_window_navigation_reaches_overlapping_windows_until_the_pointer_moves() {
        let mut p = picker();
        p.set_mode(Mode::Window);
        assert_eq!(p.selection(), p.target.window(0));
        p.step_window(true);
        assert_eq!(p.selection(), p.target.window(1));
        p.step_window(false);
        assert_eq!(p.selection(), p.target.window(0));
        p.move_to((160., 155.));
        assert_eq!(p.selection(), p.target.window(1));
        p.move_to((460., 255.));
        assert_eq!(p.selection(), None);
    }
}
