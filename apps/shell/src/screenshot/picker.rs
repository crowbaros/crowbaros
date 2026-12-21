// SPDX-License-Identifier: MIT
use crate::{
    capture::{FrozenOutput, Selection},
    compositor::Target,
};
use crowbar_markup::{Aspect, LassoView, Point, Region};

type Position = (f64, f64);
const DRAG_THRESHOLD: f64 = 3.;

impl Target {
    fn logical_size(&self) -> Position {
        (f64::from(self.width), f64::from(self.height))
    }

    pub(super) fn lasso_view(&self, size: Point) -> LassoView {
        LassoView {
            logical_size: self.logical_size(),
            size,
        }
    }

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Anchor {
    Mouse,
    Guide,
    Keyboard,
}

#[derive(Clone, Copy)]
struct Press {
    start: Position,
    offset: Position,
    dragged: bool,
    anchor: Anchor,
    slide: Option<(Region, Position)>,
}

impl Press {
    fn new(start: Position, anchor: Anchor) -> Self {
        Self {
            start,
            offset: (0., 0.),
            dragged: anchor == Anchor::Keyboard,
            anchor,
            slide: None,
        }
    }

    fn translate(&mut self, to: Position, size: Position) -> Position {
        let Some((Region { start, end }, unit)) = self.slide else {
            return to;
        };
        let shift = |a: f64, b: f64, to: f64, limit: f64, pixel: f64| {
            let back = (a.min(b).max(0.) / pixel + 1e-9).floor();
            let forward = ((limit - a.max(b)).max(0.) / pixel + 1e-9).floor();
            ((to - b) / pixel).round().clamp(-back, forward) * pixel
        };
        let dx = shift(start.0, end.0, to.0, size.0, unit.0);
        let dy = shift(start.1, end.1, to.1, size.1, unit.1);
        self.start = (start.0 + dx, start.1 + dy);
        (end.0 + dx, end.1 + dy)
    }
}

#[derive(Default)]
pub(super) struct Loupe {
    alt: bool,
    temporary: bool,
    zoom: Option<u8>,
    partial: f32,
}

impl Loupe {
    pub(super) fn scale(&self) -> Option<u8> {
        self.zoom
    }

    pub(super) fn hold(&mut self, alt: bool) {
        if alt != self.alt {
            self.partial = 0.;
        }
        if alt && !self.alt && self.zoom.is_none() {
            self.temporary = true;
            self.zoom = Some(8);
        } else if !alt && self.temporary {
            self.temporary = false;
            self.zoom = None;
        }
        self.alt = alt;
    }

    pub(super) fn toggle(&mut self) {
        self.partial = 0.;
        self.temporary = false;
        self.zoom = self.zoom.is_none().then_some(8);
    }

    pub(super) fn scroll(&mut self, lines: f32) -> bool {
        if !lines.is_finite() || lines == 0. {
            return false;
        }
        if self.partial.signum() != lines.signum() {
            self.partial = 0.;
        }
        self.partial += lines;
        if self.partial.abs() < 1. {
            return false;
        }
        self.partial = self.partial.fract();
        self.temporary = false;
        self.zoom = match (self.scale(), lines > 0.) {
            (None, true) => Some(8),
            (Some(n), true) => Some((n * 2).min(16)),
            (Some(n), false) if n > 4 => Some(n / 2),
            _ => None,
        };
        true
    }
}

pub(super) struct Picker {
    pub target: Target,
    pub mode: Mode,
    pub annotate: bool,
    pub ask: bool,
    pub tools_at_top: bool,
    pub aspect: Aspect,
    pub pointer: Position,
    pub loupe: Loupe,
    last_mouse: Position,
    keyboard_window: Option<usize>,
    pressed: Option<Press>,
    region: Option<Selection>,
}

impl Picker {
    pub(super) fn new(target: Target, pointer: Position) -> Self {
        let (width, height) = target.logical_size();
        let pointer = (pointer.0.clamp(0., width), pointer.1.clamp(0., height));
        Self {
            target,
            mode: Mode::Smart,
            annotate: false,
            ask: false,
            tools_at_top: false,
            aspect: Aspect::Free,
            pointer,
            loupe: Loupe::default(),
            last_mouse: pointer,
            keyboard_window: None,
            pressed: None,
            region: None,
        }
    }

    pub(super) fn toggle_edit(&mut self) {
        self.annotate = !self.annotate;
        self.ask = false;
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

    pub(super) fn crosshair(&self) -> Position {
        if let Some(press) = self.pressed
            && press.dragged
            && matches!(self.mode, Mode::Smart | Mode::Region)
        {
            return self.aspect.end(press.start, self.pointer, self.target.logical_size());
        }
        self.pointer
    }

    fn aim(&mut self, position: Position) {
        self.keyboard_window = None;
        let size = self.target.logical_size();
        let mut position = (position.0.clamp(0., size.0), position.1.clamp(0., size.1));
        if let Some(press) = &mut self.pressed {
            position = press.translate(position, size);
            let (width, height) = Region {
                start: press.start,
                end: position,
            }
            .size();
            press.dragged |= width.max(height) >= DRAG_THRESHOLD;
        }
        self.pointer = position;
    }

    pub(super) fn move_to(&mut self, position: Position) {
        if position == self.last_mouse {
            return;
        }
        self.last_mouse = position;
        let offset = self.pressed.map_or((0., 0.), |p| p.offset);
        self.aim((position.0 + offset.0, position.1 + offset.1));
    }

    fn track_corner(&mut self) {
        if let Some(press) = &mut self.pressed {
            press.offset = (self.pointer.0 - self.last_mouse.0, self.pointer.1 - self.last_mouse.1);
        }
    }

    pub(super) fn nudge(&mut self, delta: (i32, i32), frozen: &FrozenOutput) {
        if !matches!(self.mode, Mode::Smart | Mode::Region) {
            return;
        }
        let nudge_corner = |start, end| {
            let moved = frozen.nudge(end, delta, true);
            self.aspect
                .nudged_end(start, moved, self.target.logical_size(), delta.0 != 0)
        };
        let corner = if self.mode == Mode::Region
            && !self.dragging()
            && let Some(Selection::Region { start, end }) = self.region
        {
            let end = nudge_corner(start, end);
            self.region = Some(Selection::Region { start, end });
            end
        } else if let Some(press) = self.pressed
            && press.slide.is_none()
        {
            nudge_corner(press.start, self.crosshair())
        } else {
            frozen.nudge(self.crosshair(), delta, self.dragging())
        };
        self.aim(corner);
        self.track_corner();
        self.loupe.temporary = false;
        self.loupe.zoom.get_or_insert(8);
    }

    pub(super) fn enter(&mut self, frozen: &FrozenOutput) -> Option<Selection> {
        if let Some(press) = self.pressed {
            return if press.anchor == Anchor::Keyboard {
                self.selection()
            } else {
                None
            };
        }
        if self.mode == Mode::Region && self.region.is_none() {
            self.pointer = frozen.nudge(self.pointer, (0, 0), false);
            self.pressed = Some(Press::new(self.pointer, Anchor::Keyboard));
            self.track_corner();
            return None;
        }
        self.selection()
    }

    pub(super) fn cycle_aspect(&mut self, reverse: bool, frozen: &FrozenOutput) {
        self.aspect.cycle(reverse);
        if self.pressed.is_some_and(|press| press.slide.is_some()) {
            self.space(true, frozen);
        }
    }

    pub(super) fn space(&mut self, held: bool, frozen: &FrozenOutput) {
        let corner = self.crosshair();
        if let Some(press) = &mut self.pressed {
            if matches!(self.mode, Mode::Smart | Mode::Region) {
                self.pointer = corner;
                press.slide = held.then(|| {
                    let region = Region {
                        start: press.start,
                        end: corner,
                    };
                    (region, frozen.pixel_size())
                });
                self.track_corner();
            }
        } else if held {
            self.tools_at_top = !self.tools_at_top;
        }
    }

    fn begin_drag(&mut self, position: Position, anchor: Anchor) {
        if self.pressed.take().is_some() || position != self.last_mouse {
            self.last_mouse = position;
            self.aim(position);
        }
        self.pressed = Some(Press::new(self.pointer, anchor));
        self.track_corner();
    }

    pub(super) fn press(&mut self, position: Position) {
        self.begin_drag(position, Anchor::Mouse);
    }

    pub(super) fn press_guide(&mut self, position: Position) {
        if matches!(self.mode, Mode::Smart | Mode::Region) {
            self.begin_drag(position, Anchor::Guide);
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
            end: self.crosshair(),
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
        if self.pressed?.anchor == Anchor::Keyboard {
            return None;
        }
        self.move_to(position);
        if self.pressed?.anchor == Anchor::Guide && !self.pressed?.dragged {
            self.pressed = None;
            return None;
        }
        if self.mode == Mode::Region
            && let Some(region @ Selection::Region { start, end }) = self.region
            && !self.pressed?.dragged
            && (Region { start, end }).contains(position)
        {
            self.pressed = None;
            return Some(region);
        }
        let selection = self.selection();
        self.pressed = None;
        if let Some(Selection::Region { start, end }) = selection {
            let (width, height) = Region { start, end }.size();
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
    use proptest::prelude::*;

    fn picker() -> Picker {
        Picker::new(
            Target {
                output: "Virtual-1".into(),
                width: 800,
                height: 600,
                scale_120: 150,
                pointer: None,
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

    fn frozen(width: u32, height: u32, logical_size: Position) -> FrozenOutput {
        let pixels = vec![0; (width * height * 4) as usize];
        let preview = crowbar_ui::render_image_from_bgra(width, height, pixels).unwrap();
        FrozenOutput::from_bgra(preview, logical_size).unwrap()
    }

    #[test]
    fn sliding_to_one_pixel_from_the_edge_keeps_the_crop_at_125_percent() {
        let mut p = picker();
        let output = frozen(1000, 750, p.target.logical_size());
        p.set_mode(Mode::Region);
        p.press((100., 100.));
        p.move_to((200., 200.));
        p.space(true, &output);
        let to = (101., 200.);
        p.move_to(to);
        let moved = output.pixel_rect(p.selection().unwrap()).unwrap();
        assert_eq!((moved.x, moved.y, moved.width, moved.height), (1, 125, 125, 125));
        p.space(false, &output);
        p.release(to);
        assert_eq!(output.pixel_rect(p.selection().unwrap()), Some(moved));
    }

    proptest! {
        #[test]
        fn sliding_in_whole_native_pixels_never_resizes_a_region(
            width in 80u32..=240,
            height in 60u32..=180,
            left in 0u32..160,
            top in 0u32..120,
            w in 12u32..=40,
            h in 12u32..=30,
            reverse_x in any::<bool>(),
            reverse_y in any::<bool>(),
            moves in prop::collection::vec((0u32..=80, 0u32..=60), 1..30),
        ) {
            let output = frozen(width, height, (80., 60.));
            let (dx, dy) = output.pixel_size();
            let span = |from: u32, length: u32, step: f64, reverse: bool| {
                let start = f64::from(from) / 4.;
                let (a, b) = (start * step, (start + f64::from(length)) * step);
                if reverse { (b, a) } else { (a, b) }
            };
            let (x1, x2) = span(left, w, dx, reverse_x);
            let (y1, y2) = span(top, h, dy, reverse_y);
            for aspect in [Aspect::Free, Aspect::Square, Aspect::Portrait, Aspect::Wide] {
                let mut p = picker();
                p.target.width = 80;
                p.target.height = 60;
                p.aspect = aspect;
                p.press((x1, y1));
                p.move_to((x2, y2));
                let original = output.pixel_rect(p.selection().unwrap()).unwrap();
                let expected = (original.width, original.height);
                if matches!(aspect, Aspect::Free) {
                    prop_assert_eq!(expected, (w + u32::from(left % 4 != 0), h + u32::from(top % 4 != 0)));
                }
                p.space(true, &output);
                for &(x, y) in &moves {
                    p.move_to((f64::from(x), f64::from(y)));
                    let rect = output.pixel_rect(p.selection().unwrap()).unwrap();
                    prop_assert_eq!((rect.width, rect.height), expected, "{}", aspect.label());
                }
                p.space(false, &output);
                let selection = p.selection().unwrap();
                let rect = output.pixel_rect(selection).unwrap();
                prop_assert_eq!((rect.width, rect.height), expected);
                let Selection::Region { start, end } = selection else { unreachable!() };
                let (width, height) = Region { start, end }.size();
                let large_enough = width.min(height) >= DRAG_THRESHOLD;
                prop_assert!(large_enough || !matches!(aspect, Aspect::Free));
                prop_assert_eq!(p.release(p.last_mouse), large_enough.then_some(selection));
            }
        }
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
