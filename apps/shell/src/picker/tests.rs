// SPDX-License-Identifier: MIT
use std::sync::Arc;

use gpui::{
    Context, Entity, FocusHandle, IntoElement, KeyDownEvent, Keystroke, Modifiers, MouseButton, ParentElement as _,
    Render, Role, TestAppContext, VisualTestContext, Window, point, px, size,
};

use proptest::prelude::*;

use super::{Around, Confirm, Event, Host, Look, Mode, Picker, Setup, Switch, input::Reply};
use crate::{
    capture::{FrozenOutput, LastRegion, Selection},
    capture_ui::{surface, window_size},
    compositor::Target,
    launcher_client::LauncherClient,
    model::Model,
    tests::test_model,
};

impl Picker {
    pub(crate) fn pointer(&self) -> (f64, f64) {
        self.aim.pointer
    }

    pub(crate) fn sampled(&self) -> (u32, u32) {
        self.frozen.pixel_at(self.aim.crosshair())
    }

    pub(crate) fn loupe_scale(&self) -> Option<u8> {
        self.aim.loupe.scale()
    }

    pub(crate) fn aspect_label(&self) -> &'static str {
        self.aim.aspect.label()
    }
}

const fn switch(id: &'static str, starts_on: bool, key: fn(&gpui::Keystroke) -> bool) -> Switch {
    Switch {
        id,
        name: id,
        label: id,
        short: id,
        hint: id,
        keys: "",
        pressed: key,
        look: Look::Check { width: 90., small: 60. },
        starts_on,
        takes: false,
        choice: None,
    }
}

const SETUP: Setup = Setup {
    name: "Film controls",
    mode_name: "Film mode",
    opens_in: Mode::Region,
    modes: &[Mode::Region, Mode::Window, Mode::Display],
    switches: &[
        switch("Sound", true, |stroke| stroke.key == "s"),
        switch("Pointer", false, |stroke| stroke.key == "p"),
    ],
    one_switch: false,
    prompt: |_, _, _| None,
    confirm: |_| Confirm {
        id: "film",
        name: "Start film",
        label: "Film",
        description: "Start filming",
    },
    shortcuts: |_| &[("Enter", "Film the selection")],
};

struct Film {
    model: Entity<Model>,
    picker: Picker,
    focus: FocusHandle,
    waiting: bool,
    heard: Vec<Event>,
}

impl Host for Film {
    fn model(&self) -> &Entity<Model> {
        &self.model
    }

    fn picker(&mut self) -> Option<&mut Picker> {
        Some(&mut self.picker)
    }

    fn ready(&self) -> bool {
        !self.waiting
    }

    fn picked(&mut self, event: Event, _: &mut Window, _: &mut Context<Self>) {
        self.heard.push(event);
    }
}

impl Render for Film {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.model.read(cx).palette();
        let around = Around {
            aside: None,
            status: self.waiting.then_some("Starting…"),
            covered: false,
        };
        surface("film", p).child(self.picker.view(around, &self.focus, p, window_size(w), cx))
    }
}

fn picker(setup: &'static Setup) -> Picker {
    let preview = crowbar_ui::render_image_from_bgra(1200, 900, vec![90; 1200 * 900 * 4]).unwrap();
    let target = Target {
        output: "Virtual-1".into(),
        width: 800,
        height: 600,
        scale_120: 180,
        pointer: Some((200., 200.)),
        windows: vec![[100, 80, 320, 240], [40, 40, 600, 400]],
        window_ids: Vec::new(),
    };
    let frozen = Arc::new(FrozenOutput::from_bgra(preview, (800., 600.)).unwrap());
    Picker::at(setup, target, frozen, (200., 200.))
}

fn film(cx: &mut TestAppContext) -> (Entity<Film>, VisualTestContext) {
    let model = test_model(LauncherClient::default(), cx);
    film_on(model, cx)
}

fn film_on(model: Entity<Model>, cx: &mut TestAppContext) -> (Entity<Film>, VisualTestContext) {
    let window = cx.add_window(|w, cx| {
        let focus = cx.focus_handle();
        w.focus(&focus, cx);
        Film {
            model,
            picker: picker(&SETUP),
            focus,
            waiting: false,
            heard: Vec::new(),
        }
    });
    let view = window.root(cx).unwrap();
    let win = VisualTestContext::from_window(*window, cx);
    win.simulate_resize(size(px(800.), px(600.)));
    win.run_until_parked();
    (view, win)
}

fn drag(win: &mut VisualTestContext, start: (f32, f32), end: (f32, f32)) {
    let end = point(px(end.0), px(end.1));
    win.simulate_mouse_down(point(px(start.0), px(start.1)), MouseButton::Left, Modifiers::default());
    win.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
    win.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    win.run_until_parked();
}

#[gpui::test]
fn a_caller_gets_only_the_modes_it_offers(cx: &mut TestAppContext) {
    let (view, mut win) = film(cx);
    win.simulate_keystrokes("m");
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    for mode in ["Region", "Window", "Display"] {
        assert!(tree.find(Role::MenuItemRadio, mode).is_some(), "{mode}");
    }
    assert!(tree.find(Role::MenuItemRadio, "Smart").is_none());
    for (keys, mode) in [
        ("end", Mode::Display),
        ("up", Mode::Window),
        ("down", Mode::Display),
        ("right", Mode::Region),
        ("left", Mode::Display),
        ("home", Mode::Region),
        ("shift-tab", Mode::Display),
    ] {
        win.simulate_keystrokes(keys);
        win.simulate_keystrokes("enter");
        win.run_until_parked();
        assert_eq!(view.read_with(&win, |v, _| v.picker.mode()), mode, "{keys}");
        win.simulate_keystrokes("m");
        win.run_until_parked();
    }
}

#[gpui::test]
fn a_caller_gets_its_own_switches_and_words(cx: &mut TestAppContext) {
    let (view, mut win) = film(cx);
    let on = |win: &VisualTestContext| view.read_with(win, |v, _| ["Sound", "Pointer"].map(|id| v.picker.is_on(id)));
    assert_eq!(on(&win), [true, false]);
    win.simulate_keystrokes("p");
    assert_eq!(on(&win), [true, true]);
    let sound = win.debug_bounds("Sound").unwrap().center();
    win.simulate_click(sound, Modifiers::default());
    assert_eq!(on(&win), [false, true]);
    assert!(win.debug_bounds("Edit before saving").is_none());
    assert!(win.debug_bounds("Ask Agent").is_none());
    win.simulate_keystrokes("w");
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Group, "Film controls").is_some());
    assert!(tree.find(Role::Button, "Start film").is_some());
    let capture = win.debug_bounds("Start film").unwrap().center();
    win.simulate_click(capture, Modifiers::default());
    let window = Selection::Window {
        index: 0,
        top_left: (100., 80.),
        bottom_right: (420., 320.),
    };
    assert_eq!(view.read_with(&win, |v, _| v.heard.clone()), [Event::Took(window)]);
}

#[gpui::test]
fn a_taken_region_is_the_one_the_next_picker_recalls(cx: &mut TestAppContext) {
    let (view, mut win) = film(cx);
    drag(&mut win, (150., 140.), (450., 340.));
    win.simulate_keystrokes("enter");
    let region = Selection::Region {
        start: (150., 140.),
        end: (450., 340.),
    };
    let model = view.read_with(&win, |v, _| {
        assert_eq!(v.heard, [Event::Began, Event::Took(region)]);
        v.model.clone()
    });
    let (next, mut win) = film_on(model, cx);
    assert_eq!(next.read_with(&win, |v, _| v.picker.aim.selection()), None);
    win.simulate_keystrokes("r");
    assert_eq!(next.read_with(&win, |v, _| v.picker.aim.selection()), Some(region));
}

#[gpui::test]
fn a_waiting_caller_hears_nothing_and_keeps_the_aim(cx: &mut TestAppContext) {
    let (view, mut win) = film(cx);
    drag(&mut win, (150., 140.), (450., 340.));
    let aim = view.read_with(&win, |v, _| v.picker.aim.selection());
    view.update(&mut win, |v, cx| {
        v.waiting = true;
        v.heard.clear();
        cx.notify();
    });
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Status, "Starting…").is_some());
    win.simulate_keystrokes("enter right d escape");
    drag(&mut win, (20., 20.), (90., 90.));
    view.read_with(&win, |v, _| {
        assert!(v.heard.is_empty());
        assert_eq!(v.picker.aim.selection(), aim);
    });
}

#[gpui::test]
fn escape_closes_the_sheet_then_the_drag_then_tells_the_caller(cx: &mut TestAppContext) {
    let (view, mut win) = film(cx);
    win.simulate_keystrokes("?");
    win.run_until_parked();
    assert!(win.debug_bounds("Hide shortcuts").is_some());
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    assert!(win.debug_bounds("Hide shortcuts").is_none());
    let at = point(px(160.), px(150.));
    win.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    win.simulate_keystrokes("escape");
    assert!(!view.read_with(&win, |v, _| v.picker.dragging()));
    win.simulate_keystrokes("escape");
    assert_eq!(
        view.read_with(&win, |v, _| v.heard.clone()),
        [Event::Began, Event::Cancelled]
    );
}

fn press(key: &'static str, held: bool) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: Keystroke::parse(key).unwrap(),
        is_held: held,
        prefer_character_input: false,
    }
}

#[test]
fn a_picker_that_opens_in_window_has_one_ready_to_take() {
    static WINDOW: Setup = Setup {
        opens_in: Mode::Window,
        switches: &[],
        ..SETUP
    };
    let start = picker(&WINDOW);
    let aim = super::Aim::new(start.aim.target, WINDOW.opens_in, (790., 590.));
    assert!(matches!(aim.selection(), Some(Selection::Window { .. })));
}

#[test]
fn a_key_held_since_before_a_sheet_opened_stays_under_it() {
    let mut picker = picker(&SETUP);
    let key = |picker: &mut Picker, held| picker.key(&press("x", held), None, Default::default());
    assert!(matches!(key(&mut picker, false), Reply::Ignored));
    picker.show_modes();
    assert!(matches!(key(&mut picker, true), Reply::Handled));
}

proptest! {
    #[test]
    fn no_key_reaches_a_mode_the_caller_does_not_offer(
        modes in prop::sample::subsequence(vec![Mode::Smart, Mode::Region, Mode::Window, Mode::Display], 1..=4),
        opens_in in any::<prop::sample::Index>(),
        keys in prop::collection::vec(prop::sample::select(vec![
            "r", "d", "w", "m", "tab", "shift-tab", "left", "right", "up", "down", "home", "end", "enter",
            "space", "escape", "ctrl-a",
        ]), 1..24),
    ) {
        let modes: &'static [Mode] = modes.leak();
        let setup: &'static Setup = Box::leak(Box::new(Setup {
            name: SETUP.name,
            mode_name: SETUP.mode_name,
            opens_in: modes[opens_in.index(modes.len())],
            modes,
            switches: &[],
            one_switch: false,
            prompt: SETUP.prompt,
            confirm: SETUP.confirm,
            shortcuts: SETUP.shortcuts,
        }));
        let mut picker = picker(setup);
        let last = LastRegion {
            output: "Virtual-1".into(),
            size: (800, 600),
            selection: Selection::Region { start: (10., 10.), end: (90., 90.) },
        };
        for key in keys {
            let reply = picker.key(&press(key, false), Some(&last), Default::default());
            prop_assert!(modes.contains(&picker.mode()), "{key} reached {:?}", picker.mode());
            if key == "ctrl-a" && !modes.contains(&Mode::Display) {
                prop_assert!(!matches!(reply, Reply::Tell(_)));
            }
        }
    }
}
