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
    if !matches!(label, "Lock" | "Power" | "Back") {
        let area = body(win);
        assert!(
            bounds.top() >= area.top() && bounds.bottom() <= area.bottom(),
            "{label} {bounds:?} outside {area:?}"
        );
    }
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
        assert!(
            value.right() <= slider.right() && value.bottom() <= slider.top() && value.top() >= body(&mut win).top(),
            "{width}x{height} {value:?} vs {slider:?}"
        );
        for name in ["Lock", "Power"] {
            assert!(row(&mut win, Role::Button, name).bottom() <= value.top());
        }
    }
}

fn desktop() -> TestAppContext {
    let platform = gpui_platform::current_platform(true);
    let cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    cx
}

#[test]
fn the_heading_has_room_for_its_name_in_the_desktop_font() {
    let mut cx = desktop();
    let (_, mut win) = open(devices(), &mut cx);
    for (width, height, font_size, inset) in [
        (213., 133., 13., 4.),
        (256., 160., 13., 4.),
        (295., 300., 13., 4.),
        (296., 300., 13., 4.),
        (320., 200., 13., 4.),
        (349., 256., 13., 4.),
        (350., 255., 13., 4.),
        (350., 256., 15., 7.),
        (360., 244., 13., 4.),
        (640., 400., 15., 7.),
    ] {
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
                .shape_line("Quick Settings".into(), px(font_size), &[run], None)
                .width()
        });
        assert!(
            title.size.width >= needed + px(inset),
            "{width}: {title:?} needs {needed:?}"
        );
        assert!(title.right() <= row(&mut win, Role::Button, "Lock").left());
    }
}

#[test]
fn the_panel_and_its_controls_grow_to_hold_their_text_below_the_bar_at_every_size() {
    use crate::ui::{bar_strip, text_sizes};
    use gpui::Font;

    let mut cx = desktop();
    let (model, mut win) = open(devices(), &mut cx);
    let scale = f64::from(win.update(|w, _| w.scale_factor()));
    for (width, height) in [(800., 640.), (400., 300.), (213., 133.)] {
        let (mut switches, mut steps, mut panels) = (Vec::new(), Vec::new(), Vec::new());
        for pixels in text_sizes::WALK {
            let p = text_sizes::set(&model, pixels, &mut win);
            let text = p.text_size();
            resize(&mut win, width, height);
            let report = crowbar_ui::assert_window_tree(&mut win);
            text_sizes::assert_apart(
                &mut win,
                &report,
                &[Role::Button, Role::Switch, Role::Slider, Role::Heading],
            );
            let frame = win.debug_bounds("Quick Settings panel").unwrap();
            assert!(
                frame.top() >= px(bar_strip(text, width))
                    && frame.bottom() <= px(height)
                    && frame.left() >= px(0.)
                    && frame.right() <= px(width),
                "{pixels} px in {width}x{height}: {frame:?}"
            );
            if height < 640. {
                continue;
            }
            let wifi = report.find(Role::Switch, "Wi-Fi").unwrap().bounds.unwrap();
            let name = text_sizes::shaped(&mut win, "Wi-Fi", p.interface.font(), p.interface.px(13.));
            assert!(
                wifi.width() >= name && wifi.height() >= f64::from(text.grow(32.)) * scale,
                "{pixels}: {wifi:?} needs {name}"
            );
            let plus = report.find(Role::Button, "Increase text size").unwrap().bounds.unwrap();
            let emphasis = Font {
                weight: p.interface.emphasis(),
                ..p.interface.font()
            };
            let glyph = text_sizes::shaped(&mut win, "+", emphasis, p.interface.px(14.));
            assert!(plus.width() >= glyph && plus.height() >= glyph, "{pixels}: {plus:?}");
            let readout = win.debug_bounds("Text Size readout").unwrap();
            let needed = text_sizes::shaped(
                &mut win,
                &format!("{pixels} px"),
                p.interface.font(),
                p.interface.px(13.),
            );
            assert!(
                f64::from(f32::from(readout.size.width)) * scale + 0.5 >= needed
                    && readout.right() <= frame.right()
                    && readout.size.height == px(text.scale(18.)),
                "{pixels}: {readout:?} needs {needed}"
            );
            switches.push(wifi.height());
            steps.push(plus.height());
            panels.push(f64::from(f32::from(frame.size.width)));
        }
        for measures in [&switches, &steps, &panels] {
            assert!(measures.is_empty() || text_sizes::grows(measures), "{measures:?}");
        }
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
        (Role::Button, "Decrease text size"),
        (Role::Button, "Increase text size"),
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

fn body(win: &mut VisualTestContext) -> Bounds<Pixels> {
    win.update(|w, cx| {
        let panel = w.root::<super::QuickSettingsPopover>().unwrap().unwrap();
        panel.read(cx).scroll.handle.bounds()
    })
}

#[gpui::test]
fn the_scroll_view_leaves_room_for_the_whole_focus_ring(cx: &mut TestAppContext) {
    let (_, mut win) = open(devices(), cx);
    for (width, height) in [(213., 133.), (320., 200.), (640., 400.)] {
        resize(&mut win, width, height);
        for (role, name) in [
            (Role::Slider, "Volume"),
            (Role::Button, "Mute output"),
            (Role::Slider, "Brightness"),
            (Role::Button, "Decrease text size"),
            (Role::Button, "Increase text size"),
            (Role::Switch, "Microphone"),
            (Role::Switch, "Wi-Fi"),
            (Role::Switch, "Bluetooth"),
            (Role::Button, "Studio Settings"),
        ] {
            win.simulate_keystrokes("tab");
            let rect = row(&mut win, role, name);
            let area = body(&mut win);
            let margin = px(4.);
            assert!(
                rect.top() >= area.top() + margin
                    && rect.bottom() <= area.bottom() - margin
                    && rect.left() >= area.left() + margin
                    && rect.right() <= area.right() - margin,
                "{name}: {rect:?} in {area:?}"
            );
        }
        win.simulate_keystrokes("tab tab");
    }
}

#[test]
fn opening_on_a_short_screen_does_not_show_half_an_unavailable_line() {
    let mut cx = desktop();
    let mut status = devices();
    status.brightness.available = false;
    status.audio.mic_available = false;
    status.wifi.available = false;
    status.bluetooth.available = false;
    let (_, mut win) = open(status, &mut cx);
    resize(&mut win, 213., 133.);
    let report = crowbar_ui::assert_window_tree(&mut win);
    let note = report
        .controls
        .iter()
        .find(|c| c.role == Role::Status && c.name.contains("unavailable"))
        .unwrap();
    let scale = win.update(|w, _| f64::from(w.scale_factor()));
    assert!(
        note.hidden || note.bounds.is_none_or(|rect| rect.height() / scale >= 16.),
        "{note:?}"
    );
    win.simulate_keystrokes("tab tab tab tab tab");
    focused(&mut win, Role::Button, "Studio Settings");
    let status = row(&mut win, Role::Status, "Microphone, Wi-Fi and Bluetooth unavailable");
    assert_eq!(status.size.height, px(16.));
    assert!(status.bottom() < row(&mut win, Role::Button, "Studio Settings").top());
}

#[gpui::test]
fn a_failed_switch_and_its_feedback_fit_together_at_high_scale(cx: &mut TestAppContext) {
    let requests = with_devices(cx, |win| {
        resize(win, 213., 133.);
        win.simulate_keystrokes("shift-tab shift-tab shift-tab shift-tab enter");
        win.run_until_parked();
        focused(win, Role::Switch, "Bluetooth");
        let toggle = row(win, Role::Switch, "Bluetooth");
        let alert = row(win, Role::Alert, "Couldn’t turn on Bluetooth. Try again.");
        assert!(
            alert.top() >= toggle.bottom() && alert.size.height >= px(14.) && alert.size.height <= px(16.),
            "{alert:?} {toggle:?}"
        );
        win.simulate_keystrokes("space");
    });
    assert_eq!(
        requests,
        vec![serde_json::json!({"op":"set_bluetooth_power","powered":true}); 2]
    );
}

#[gpui::test]
fn a_muted_level_stays_legible_during_a_request_and_after_a_failure(cx: &mut TestAppContext) {
    use crate::quick_settings::{Change, DeviceRequest, Level};
    let mut status = devices();
    status.audio.muted = true;
    status.audio.volume = 100;
    let (_, mut win) = open(status, cx);
    resize(&mut win, 213., 133.);
    win.simulate_keystrokes("tab");
    let panel = win.update(|w, _| w.root::<super::QuickSettingsPopover>().unwrap().unwrap());
    let slider = row(&mut win, Role::Slider, "Volume");
    let change = Change::Level(Level::Volume, 95);
    panel.update(&mut win, |panel, cx| {
        panel
            .model
            .update(cx, |m, _| m.quick_requests.enqueue(DeviceRequest::Set(change.clone())));
        cx.notify();
    });
    win.run_until_parked();
    let pending = row(&mut win, Role::Status, "Setting volume…");
    assert!(
        pending.size.width >= px(95.) && pending.bottom() <= slider.top(),
        "{pending:?}"
    );
    panel.update(&mut win, |panel, cx| {
        panel.model.update(cx, |m, _| m.quick_requests.advance());
        panel.error = Some(change);
        panel.reveal = true;
        cx.notify();
    });
    win.run_until_parked();
    let alert = row(&mut win, Role::Alert, "Couldn’t set the volume. Try again.");
    assert!(
        alert.size.height >= px(14.) && alert.size.height <= px(16.),
        "{alert:?}"
    );
    assert_eq!(row(&mut win, Role::Slider, "Volume"), slider);
    assert_eq!(level(&mut win, "Volume"), 100.);
}

#[test]
fn each_unavailable_message_and_the_settings_shortcut_fit_together() {
    let mut cx = desktop();
    let (model, mut win) = open(devices(), &mut cx);
    resize(&mut win, 213., 133.);
    let panel = win.update(|w, _| w.root::<super::QuickSettingsPopover>().unwrap().unwrap());
    for missing in 1..16 {
        model.update(&mut cx, |m, _| {
            let status = &mut m.quick_status;
            status.audio.available = missing & 1 == 0;
            status.audio.mic_available = missing & 2 == 0;
            status.wifi.available = missing & 4 == 0;
            status.bluetooth.available = missing & 8 == 0;
        });
        panel.update(&mut cx, |_, cx| cx.notify());
        win.run_until_parked();
        win.simulate_keystrokes("end shift-tab shift-tab");
        focused(&mut win, Role::Button, "Studio Settings");
        let report = crowbar_ui::assert_window_tree(&mut win);
        let note = report
            .controls
            .iter()
            .find(|c| c.role == Role::Status && c.name.contains("unavailable"))
            .unwrap();
        let alert = row(&mut win, Role::Status, &note.name);
        assert_eq!(alert.size.height, px(16.), "{}", note.name);
        assert!(alert.bottom() < row(&mut win, Role::Button, "Studio Settings").top());
    }
    panel.update(&mut cx, |panel, cx| {
        panel.devices = crate::quick_settings::DeviceRead::Failed;
        panel.reveal = true;
        cx.notify();
    });
    win.run_until_parked();
    let alert = row(
        &mut win,
        Role::Alert,
        "Couldn’t check devices. Reopen Quick Settings to try again.",
    );
    assert_eq!(alert.size.height, px(16.));
    row(&mut win, Role::Button, "Studio Settings");
}

#[gpui::test]
fn a_pointer_without_a_wheel_can_scroll_without_changing_a_level(cx: &mut TestAppContext) {
    let requests = with_devices(cx, |win| {
        resize(win, 213., 133.);
        win.simulate_keystrokes("tab");
        let track = win.debug_bounds("Quick Settings scroll track").unwrap();
        let start = point(track.center().x, track.top() + px(6.));
        let end = point(track.center().x, track.bottom() - px(4.));
        let volume = row(win, Role::Slider, "Volume");
        assert!(track.left() >= volume.right() + px(4.));
        win.simulate_mouse_move(start, None, Default::default());
        win.simulate_mouse_down(start, MouseButton::Left, Default::default());
        win.simulate_mouse_move(end, MouseButton::Left, Default::default());
        win.simulate_mouse_up(end, MouseButton::Left, Default::default());
        win.run_until_parked();
        row(win, Role::Button, "Studio Settings");
        win.simulate_keystrokes("left enter");
        win.run_until_parked();
        assert_eq!(level(win, "Volume"), 65.);
        win.simulate_click(start, Default::default());
        win.run_until_parked();
        row(win, Role::Switch, "Wi-Fi");
        win.simulate_keystrokes("tab");
        focused(win, Role::Slider, "Volume");
        assert_eq!(row(win, Role::Slider, "Volume"), volume);
        resize(win, 800., 600.);
        let remaining = win.debug_bounds("Quick Settings scroll track");
        assert!(remaining.is_none(), "{remaining:?}, body {:?}", body(win));
    });
    assert!(requests.is_empty());
}

#[test]
fn switch_progress_fits_beside_the_device_name() {
    use crate::quick_settings::{Change, DeviceRequest};
    let mut cx = desktop();
    let (model, mut win) = open(devices(), &mut cx);
    resize(&mut win, 213., 133.);
    let panel = win.update(|w, _| w.root::<super::QuickSettingsPopover>().unwrap().unwrap());
    for (keys, change, name, progress, caption) in [
        (
            "tab tab tab tab tab tab",
            Change::Microphone,
            "Microphone",
            "Updating microphone…",
            "Updating…",
        ),
        ("tab", Change::Wifi(false), "Wi-Fi", "Turning off…", "Turning off…"),
        (
            "tab",
            Change::Bluetooth(true),
            "Bluetooth",
            "Turning on…",
            "Turning on…",
        ),
    ] {
        win.simulate_keystrokes(keys);
        focused(&mut win, Role::Switch, name);
        let before = row(&mut win, Role::Switch, name);
        model.update(&mut cx, |m, _| m.quick_requests.enqueue(DeviceRequest::Set(change)));
        panel.update(&mut cx, |_, cx| cx.notify());
        win.run_until_parked();
        let state = row(&mut win, Role::Status, progress);
        let needed = win.update(|w, _| {
            let run = TextRun {
                font: font(crowbar_ui::FONT_UI),
                len: caption.len(),
                ..Default::default()
            };
            w.text_system()
                .shape_line(caption.into(), px(12.), &[run], None)
                .width()
        });
        assert!(
            state.size.width >= needed && state.size.height == px(16.),
            "{name}: {state:?}, needs {needed:?}"
        );
        assert_eq!(before, row(&mut win, Role::Switch, name));
        model.update(&mut cx, |m, _| m.quick_requests.advance());
        panel.update(&mut cx, |_, cx| cx.notify());
        win.run_until_parked();
    }
}

#[gpui::test]
fn the_idle_scrollbar_stands_out_against_the_panel(cx: &mut TestAppContext) {
    use crowbar_theme::builtin::{nullkeel_dark, nullkeel_light};
    let (model, mut win) = open(devices(), cx);
    resize(&mut win, 213., 133.);
    for theme in [nullkeel_light(), nullkeel_dark()] {
        model.update(cx, |m, _| m.themes = Some(crate::theme_catalog::showing(&theme)));
        cx.update(gpui::App::refresh_windows);
        win.run_until_parked();
        let track = win.debug_bounds("Quick Settings scroll track").unwrap();
        win.update(|w, cx| {
            let scale = w.scale_factor();
            let canvas = model.read(cx).palette().canvas;
            let grip = w
                .painted_quads()
                .iter()
                .find(|q| {
                    let b = q.bounds;
                    b.origin.x.0 >= f32::from(track.left()) * scale
                        && b.right().0 <= f32::from(track.right()) * scale
                        && b.size.height.0 >= 16. * scale
                        && b.size.width.0 >= 4. * scale
                })
                .and_then(|q| q.background.as_solid())
                .unwrap();
            let ink = u32::from(gpui::rgb(canvas).blend(grip.to_rgb())) >> 8;
            let contrast = crowbar_theme::contrast_ratio(canvas, ink);
            assert!(
                contrast >= 3.,
                "{theme:?}: {ink:06x} against {canvas:06x} gives {contrast:.2}"
            );
        });
    }
}

#[gpui::test]
fn wheeling_over_the_scrollbar_moves_the_list_and_clears_slider_focus(cx: &mut TestAppContext) {
    let requests = with_devices(cx, |win| {
        resize(win, 213., 133.);
        win.simulate_keystrokes("tab");
        let position = win.debug_bounds("Quick Settings scroll track").unwrap().center();
        win.simulate_mouse_move(position, None, Default::default());
        for (step, name, role) in [(-20., "Studio Settings", Role::Button), (20., "Volume", Role::Slider)] {
            win.simulate_event(ScrollEvent {
                position,
                delta: ScrollDelta::Lines(point(0., step)),
                ..Default::default()
            });
            win.run_until_parked();
            row(win, role, name);
            win.simulate_keystrokes("left");
            win.run_until_parked();
        }
        assert_eq!(level(win, "Volume"), 65.);
    });
    assert!(requests.is_empty());
}

#[gpui::test]
fn leaving_the_window_clears_the_shortcut_highlight_after_scrolling(cx: &mut TestAppContext) {
    let (model, mut win) = open(devices(), cx);
    resize(&mut win, 213., 133.);
    let position = body(&mut win).center();
    win.simulate_mouse_move(position, None, Default::default());
    win.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0., -20.)),
        ..Default::default()
    });
    win.run_until_parked();
    let shortcut = row(&mut win, Role::Button, "Studio Settings");
    win.simulate_mouse_move(shortcut.center(), None, Default::default());
    win.run_until_parked();
    win.update(|w, cx| {
        assert!(!w.is_window_hovered());
        let hover = gpui::rgba((model.read(cx).palette().text << 8) | 0x12);
        assert!(
            !w.painted_quads()
                .iter()
                .any(|q| q.background.as_solid() == Some(hover.into()))
        );
    });
}

#[gpui::test]
fn the_first_pointer_move_after_scrolling_refreshes_the_row_underneath(cx: &mut TestAppContext) {
    let (_, mut win) = open(devices(), cx);
    resize(&mut win, 213., 133.);
    let position = center(&mut win, Role::Slider, "Volume");
    win.simulate_mouse_move(position, None, Default::default());
    win.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0., -20.)),
        ..Default::default()
    });
    win.run_until_parked();
    let shortcut = row(&mut win, Role::Button, "Studio Settings");
    assert!(shortcut.contains(&position), "{shortcut:?} at {position:?}");
    let handle = win.update(|w, _| w.window_handle());
    let before = win.frame_wake_count(handle);
    win.simulate_mouse_move(point(px(205.), px(5.)), None, Default::default());
    win.run_until_parked();
    let after = win.frame_wake_count(handle);
    assert!(after > before);
    win.simulate_mouse_move(point(px(204.), px(6.)), None, Default::default());
    win.run_until_parked();
    assert_eq!(win.frame_wake_count(handle), after);
}
