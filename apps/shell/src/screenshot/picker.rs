// SPDX-License-Identifier: MIT
use crate::{capture::Selection, compositor::Target};

type Position = (f64, f64);

impl Target {
    fn window_at(&self, (x, y): Position) -> Option<Selection> {
        self.windows.iter().find_map(|&[l, t, w, h]| {
            let l = f64::from(l);
            let t = f64::from(t);
            let r = l + f64::from(w);
            let b = t + f64::from(h);
            (x >= l && y >= t && x < r && y < b).then_some(Selection::Window {
                top_left: (l, t),
                bottom_right: (r, b),
            })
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

pub(super) struct Picker {
    pub target: Target,
    pub mode: Mode,
    pub annotate: bool,
    pub aspect: Aspect,
    pub pointer: Position,
    pressed: Option<Position>,
    region: Option<Selection>,
}

impl Picker {
    pub(super) fn new(target: Target, pointer: Position) -> Self {
        Self {
            target,
            mode: Mode::Smart,
            annotate: false,
            aspect: Aspect::Free,
            pointer,
            pressed: None,
            region: None,
        }
    }

    pub(super) fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        self.pressed = None;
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

    pub(super) fn press(&mut self, position: Position) {
        self.pointer = position;
        self.pressed = Some(position);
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
        match self.mode {
            Mode::Display => Some(Selection::Display),
            Mode::Window => self.target.window_at(self.pointer),
            Mode::Region => self.pressed.map(region).or(self.region),
            Mode::Smart => {
                if let Some(start) = self.pressed
                    && (self.pointer.0 - start.0).abs().max((self.pointer.1 - start.1).abs()) >= 3.
                {
                    return Some(region(start));
                }
                Some(self.target.window_at(self.pointer).unwrap_or(Selection::Display))
            }
        }
    }

    pub(super) fn release(&mut self, position: Position) -> Option<Selection> {
        self.pressed?;
        self.pointer = position;
        let selection = self.selection();
        self.pressed = None;
        if self.mode == Mode::Region {
            self.region = selection;
            None
        } else {
            selection
        }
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
    fn smart_drag_across_windows_commits_the_lit_region_on_release() {
        let mut p = picker();
        p.press((90., 50.));
        p.pointer = (440., 480.);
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
        p.pointer = (0., 0.);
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
}
