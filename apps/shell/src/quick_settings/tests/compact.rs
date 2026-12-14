// SPDX-License-Identifier: MIT

use super::{center, devices, focused, level, open, with_devices};
use crate::ui::BAR_HEIGHT;
use gpui::{
    Bounds, FontWeight, MouseButton, Pixels, Role, ScrollDelta, ScrollEvent, TestAppContext, TestDispatcher, TextRun,
    VisualTestContext, font, point, px, size,
};

fn resize(win: &mut VisualTestContext, width: f32, height: f32) {
    win.simulate_resize(size(px(width), px(height)));
    win.run_until_parked();
}

fn row(win: &mut VisualTestContext, role: Role, label: &str) -> Bounds<Pixels> {
    let scale = win.update(|w, _| f64::from(w.scale_factor()));
    let report = crowbar_ui::assert_window_tree(win);
    let item = report.find(role, label).unwrap_or_else(|| panic!("Missing {label}"));
    let b = item.bounds.unwrap_or_else(|| panic!("{label} missing bounds"));
    let coord = |v: f64| px((v / scale) as f32);
    let bounds = Bounds::from_corners(point(coord(b.x0), coord(b.y0)), point(coord(b.x1), coord(b.y1)));
    let frame = win.debug_bounds("Quick Settings panel").unwrap();
    let size = win.update(|w, _| w.viewport_size());
    assert!(
        frame.top() >= px(BAR_HEIGHT)
            && frame.bottom() <= size.height
            && frame.left() >= px(0.)
            && frame.right() <= size.width
    );
    assert!(
        !item.hidden
            && frame.left() <= bounds.left()
            && frame.top() <= bounds.top()
            && frame.right() >= bounds.right()
            && frame.bottom() >= bounds.bottom(),
        "{label} {bounds:?} outside {frame:?}"
    );
    if matches!(role, Role::Slider | Role::Switch | Role::Button) {
        assert!(bounds.size.height >= px(24.), "{label}: {bounds:?}");
    }
    bounds
}

#[gpui::test]
fn the_first_level_fits_before_scrolling_or_focusing_it(cx: &mut TestAppContext) {
    let mut status = devices();
    status.audio.volume = 100;
    status.audio.muted = true;
    status.audio.sink_name = "The main display's studio monitor and headphones".repeat(4);
    let (_, mut win) = open(status, cx);
    for (width, height) in [(213., 133.), (256., 160.), (320., 200.), (640., 400.), (213., 133.)] {
        resize(&mut win, width, height);
        let slider = row(&mut win, Role::Slider, "Volume");
        let mute = row(&mut win, Role::Button, "Unmute output");
        assert!(slider.size.width >= px(122.) && slider.left() >= mute.right());
        let value = win.debug_bounds("Volume readout").unwrap();
        assert!(value.right() <= slider.right() && value.bottom() <= slider.top());
        for name in ["Lock", "Power"] {
            assert!(row(&mut win, Role::Button, name).bottom() <= value.top());
        }
    }
}

#[test]
fn the_heading_has_room_for_its_name_in_the_desktop_font() {
    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let (_, mut win) = open(devices(), &mut cx);
    for (width, height) in [(320., 200.), (213., 133.), (256., 160.), (360., 244.), (640., 400.)] {
        resize(&mut win, width, height);
        let title = win.debug_bounds("Quick Settings heading").unwrap();
        let needed = win.update(|w, _| {
            let mut face = font(crowbar_ui::FONT_UI);
            face.weight = FontWeight::BOLD;
            let run = TextRun {
                font: face,
                len: "Quick Settings".len(),
                ..Default::default()
            };
            w.text_system()
                .shape_line("Quick Settings".into(), px(13.), &[run], None)
                .width()
        });
        assert!(
            title.size.width >= needed + px(4.),
            "{width}: {title:?} needs {needed:?}"
        );
        assert!(title.right() <= row(&mut win, Role::Button, "Lock").left());
    }
}

#[gpui::test]
fn the_heading_stays_in_view_while_tab_visits_the_controls(cx: &mut TestAppContext) {
    let (_, mut win) = open(devices(), cx);
    resize(&mut win, 213., 133.);
    let heading = win.debug_bounds("Quick Settings heading").unwrap();
    for (role, name) in [
        (Role::Slider, "Volume"),
        (Role::Button, "Mute output"),
        (Role::Slider, "Brightness"),
        (Role::Switch, "Microphone"),
        (Role::Switch, "Wi-Fi"),
        (Role::Switch, "Bluetooth"),
        (Role::Button, "Studio Settings"),
        (Role::Button, "Lock"),
        (Role::Button, "Power"),
    ] {
        win.simulate_keystrokes("tab");
        focused(&mut win, role, name);
        row(&mut win, role, name);
        assert_eq!(win.debug_bounds("Quick Settings heading"), Some(heading), "{name}");
    }
    win.simulate_keystrokes("enter");
    focused(&mut win, Role::Button, "Back");
    for name in ["Suspend", "Reboot", "Power Off"] {
        win.simulate_keystrokes("tab");
        focused(&mut win, Role::Button, name);
        let back = row(&mut win, Role::Button, "Back");
        assert!(row(&mut win, Role::Button, name).top() >= back.bottom());
    }
    win.simulate_keystrokes("escape");
    focused(&mut win, Role::Button, "Power");
}

#[gpui::test]
fn scrolling_away_from_a_level_keeps_the_arrows_from_changing_it(cx: &mut TestAppContext) {
    let requests = with_devices(cx, |win| {
        resize(win, 320., 200.);
        win.simulate_keystrokes("tab");
        let position = center(win, Role::Slider, "Volume");
        win.simulate_mouse_move(position, None, Default::default());
        win.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Lines(point(0., -12.)),
            ..Default::default()
        });
        win.run_until_parked();
        row(win, Role::Button, "Studio Settings");
        win.simulate_keystrokes("left");
        win.run_until_parked();
        win.simulate_keystrokes("tab");
        focused(win, Role::Slider, "Volume");
        assert_eq!(level(win, "Volume"), 65.);
    });
    assert!(requests.is_empty());
}

#[gpui::test]
fn the_small_slider_accepts_a_click_and_cancels_a_drag_at_resize(cx: &mut TestAppContext) {
    let requests = with_devices(cx, |win| {
        resize(win, 213., 133.);
        let middle = row(win, Role::Slider, "Volume").center();
        win.simulate_mouse_move(middle, None, Default::default());
        win.simulate_click(middle, Default::default());
        win.run_until_parked();
        assert_eq!(level(win, "Volume"), 50.);
        win.simulate_mouse_down(middle, MouseButton::Left, Default::default());
        win.simulate_mouse_move(point(px(4.), middle.y), MouseButton::Left, Default::default());
        assert_eq!(level(win, "Volume"), 0.);
        resize(win, 320., 200.);
        win.simulate_mouse_up(middle, MouseButton::Left, Default::default());
        win.run_until_parked();
        assert_eq!(level(win, "Volume"), 50.);
    });
    assert_eq!(requests, [serde_json::json!({"op":"set_volume","percent":50})]);
}
