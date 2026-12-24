// SPDX-License-Identifier: MIT
mod compact;

use super::{QuickSettingsPopover, toggle};
use crate::{
    launcher_client::LauncherClient,
    model::Model,
    quick_status::{
        AudioQuickState, BluetoothQuickState, BrightnessState, QuickStatus, TransferQuickState, WifiQuickState,
    },
    tests::test_model,
};
use gpui::{Entity, Role, TestAppContext, VisualTestContext, px, size};

fn devices() -> QuickStatus {
    QuickStatus {
        audio: AudioQuickState {
            available: true,
            volume: 65,
            muted: false,
            sink_name: "Speakers".into(),
            mic_available: true,
            mic_muted: false,
        },
        wifi: WifiQuickState {
            available: true,
            powered: true,
            ssid: Some("Studio".into()),
        },
        bluetooth: BluetoothQuickState {
            available: true,
            powered: false,
        },
        transfer: Default::default(),
        brightness: BrightnessState {
            available: true,
            percent: 50,
        },
        display_scale: Default::default(),
        text_size: None,
    }
}

fn transfer_devices() -> QuickStatus {
    QuickStatus {
        transfer: TransferQuickState {
            available: true,
            discoverable: false,
        },
        ..devices()
    }
}

fn open(status: QuickStatus, cx: &mut TestAppContext) -> (Entity<Model>, VisualTestContext) {
    let model = test_model(LauncherClient::default(), cx);
    cx.update(|cx| {
        crate::ui::bind_keys(cx);
        toggle(model.clone(), cx);
    });
    cx.run_until_parked();
    model.update(cx, |model, _| model.quick_status = status);
    let handle = model.read_with(cx, |m, _| m.popover::<QuickSettingsPopover>().unwrap());
    handle
        .update(cx, |panel, _, _| panel.devices = super::DeviceRead::Ready)
        .unwrap();
    let win = VisualTestContext::from_window(*handle, cx);
    win.simulate_resize(size(px(800.), px(640.)));
    win.run_until_parked();
    (model, win)
}

#[gpui::test]
fn transfer_discoverability_is_named_and_keyboard_reachable(cx: &mut TestAppContext) {
    let (_, mut win) = open(transfer_devices(), cx);
    let report = crowbar_ui::assert_window_tree(&mut win);
    let transfer = report.find(Role::Switch, "Transfer").unwrap();
    assert_eq!(transfer.toggled, Some(gpui::Toggled::False));
    for _ in 0..9 {
        win.simulate_keystrokes("tab");
    }
    focused(&mut win, Role::Switch, "Transfer");
}

fn focused(win: &mut VisualTestContext, role: Role, name: &str) {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    let item = report
        .find(role, name)
        .unwrap_or_else(|| panic!("Missing {name} in {report:?}"));
    assert!(!item.hidden && item.bounds.is_some() && !item.disabled);
    assert_eq!(item.id, tree.focus, "{name}");
}

#[gpui::test]
fn keyboard_users_can_reach_each_device_and_shortcut(cx: &mut TestAppContext) {
    let (_, mut win) = open(devices(), cx);
    let report = crowbar_ui::assert_window_tree(&mut win);
    assert_eq!(report.find(Role::Slider, "Volume").unwrap().numeric_value, Some(65.));
    assert_eq!(
        report.find(Role::Slider, "Brightness").unwrap().numeric_value,
        Some(50.)
    );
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
        (Role::Slider, "Volume"),
    ] {
        win.simulate_keystrokes("tab");
        focused(&mut win, role, name);
    }
}

#[gpui::test]
fn escape_leaves_power_choices_before_dismissing_quick_settings(cx: &mut TestAppContext) {
    let (model, mut win) = open(QuickStatus::default(), cx);
    let report = crowbar_ui::assert_window_tree(&mut win);
    let buttons = report.controls.iter().filter(|c| c.role == Role::Button);
    assert_eq!(
        buttons
            .map(|c| c.name.as_str())
            .collect::<std::collections::BTreeSet<_>>(),
        [
            "Decrease text size",
            "Increase text size",
            "Lock",
            "Power",
            "Studio Settings"
        ]
        .into()
    );
    assert!(report.find(Role::Slider, "Volume").is_none());
    assert!(report.find(Role::Button, "Power Off").is_none());
    win.simulate_keystrokes("shift-tab");
    focused(&mut win, Role::Button, "Power");
    win.simulate_keystrokes("enter");
    focused(&mut win, Role::Button, "Back");
    for name in ["Suspend", "Reboot", "Power Off", "Back"] {
        win.simulate_keystrokes("down");
        focused(&mut win, Role::Button, name);
    }
    win.simulate_keystrokes("up escape");
    focused(&mut win, Role::Button, "Power");
    win.simulate_keystrokes("escape");
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
}

use serde_json::{Value, json};

fn with_devices(cx: &mut TestAppContext, run: impl FnOnce(&mut VisualTestContext)) -> Vec<Value> {
    use crowbar_ipc::line::{read_request_line, write_json_line};
    use crowbar_protocol::launcher::MAX_SHELL_REQUEST_BYTES;
    use std::os::unix::net::{UnixListener, UnixStream};
    let (model, mut win) = open(devices(), cx);
    let home = tempfile::tempdir().unwrap();
    let socket = home.path().join("devices.sock");
    let server = UnixListener::bind(&socket).unwrap();
    model.update(cx, |m, _| {
        m.launcher_client = LauncherClient::with_socket(socket.clone());
    });
    let task = std::thread::spawn(move || {
        let mut requests = Vec::new();
        let mut volume = 65;
        let mut muted = false;
        let mut mic_muted = false;
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            let Ok(bytes) = read_request_line(&mut stream, MAX_SHELL_REQUEST_BYTES) else {
                break;
            };
            let op: Value = serde_json::from_slice(&bytes).unwrap();
            let response = match op["op"].as_str().unwrap() {
                "quick_status" => {
                    json!({"ok":true,"audio":{"available":true,"volume":volume,"muted":muted,"sink_name":"Speakers","mic_available":true,"mic_muted":mic_muted}})
                }
                "set_volume" | "step_volume" | "toggle_mute" | "toggle_mic_mute" => {
                    if op["op"] == "toggle_mute" {
                        muted = !muted;
                    } else if op["op"] == "toggle_mic_mute" {
                        mic_muted = !mic_muted;
                    } else if op["op"] == "step_volume" {
                        volume = (volume as i64 + op["delta"].as_i64().unwrap()).clamp(0, 100) as u64;
                    } else {
                        volume = op["percent"].as_u64().unwrap();
                    }
                    json!({"ok":true,"audio":{"available":true,"volume":volume,"muted":muted,"sink_name":"Speakers","mic_available":true,"mic_muted":mic_muted}})
                }
                "set_brightness" => json!({"ok":true, "brightness":{"available":true,"percent":op["percent"]}}),
                "set_text_size" => json!({"ok":true,"theme_id":"nullkeel-dark","revision":requests.len() + 1}),
                "set_wifi_power" => json!({"ok":true,"wifi":{"available":true,"powered":op["powered"]}}),
                "set_bluetooth_power" => json!({"ok":false,"error":"Radio unavailable"}),
                "transfer_status" => json!({"ok":true,"available":true,"discoverable":true}),
                "set_transfer_discoverable" => json!({"ok":true,"available":true,"discoverable":op["discoverable"]}),
                _ => json!({"ok":false,"error":"Unexpected operation"}),
            };
            requests.push(op);
            write_json_line(&mut stream, &response).unwrap();
        }
        requests
    });
    run(&mut win);
    win.run_until_parked();
    drop(UnixStream::connect(socket).unwrap());
    task.join().unwrap()
}

#[gpui::test]
fn transfer_tracks_external_changes_only_while_quick_settings_is_open(cx: &mut TestAppContext) {
    let requests = with_devices(cx, |win| {
        let advance = |win: &mut VisualTestContext| {
            win.executor().advance_clock(std::time::Duration::from_secs(1));
            win.run_until_parked();
        };
        let check = |win: &mut VisualTestContext, expected: bool| {
            let tree = crowbar_ui::assert_window_tree(win);
            assert_eq!(
                tree.find(Role::Switch, "Transfer").unwrap().toggled,
                Some(expected.into())
            );
        };
        advance(win);
        check(win, true);
        let position = center(win, Role::Switch, "Transfer");
        win.simulate_click(position, gpui::Modifiers::none());
        win.run_until_parked();
        check(win, false);
        advance(win);
        check(win, true);
        win.simulate_keystrokes("escape");
        advance(win);
    });
    assert_eq!(
        requests,
        [
            json!({"op":"transfer_status"}),
            json!({"op":"set_transfer_discoverable","discoverable":false}),
            json!({"op":"transfer_status"}),
        ]
    );
}

fn center(win: &mut VisualTestContext, role: Role, name: &str) -> gpui::Point<gpui::Pixels> {
    let scale = win.update(|w, _| w.scale_factor());
    crowbar_ui::assert_window_tree(win)
        .find(role, name)
        .unwrap()
        .center_logical(scale)
        .unwrap()
}

fn level(win: &mut VisualTestContext, name: &str) -> f64 {
    crowbar_ui::assert_window_tree(win)
        .find(Role::Slider, name)
        .unwrap()
        .numeric_value
        .unwrap()
}

#[gpui::test]
fn slider_drag_previews_then_commits_once_or_cancels_without_writing(cx: &mut TestAppContext) {
    use gpui::{MouseButton, point};
    let requests = with_devices(cx, |win| {
        let middle = center(win, Role::Slider, "Volume");
        let far_left = point(px(4.), middle.y + px(60.));
        win.simulate_mouse_move(middle, None, Default::default());
        win.simulate_mouse_down(middle, MouseButton::Left, Default::default());
        win.simulate_mouse_move(far_left, MouseButton::Left, Default::default());
        assert_eq!(level(win, "Volume"), 0.);
        win.simulate_keystrokes("escape");
        win.simulate_mouse_up(far_left, MouseButton::Left, Default::default());
        assert_eq!(level(win, "Volume"), 65.);
        win.simulate_mouse_move(middle, None, Default::default());
        win.simulate_click(middle, Default::default());
        win.run_until_parked();
        assert_eq!(level(win, "Volume"), 50.);
        win.simulate_mouse_down(middle, MouseButton::Left, Default::default());
        win.simulate_mouse_move(far_left, MouseButton::Left, Default::default());
        win.simulate_mouse_up(far_left, MouseButton::Left, Default::default());
        win.run_until_parked();
        assert_eq!(level(win, "Volume"), 0.);
    });
    assert_eq!(
        requests,
        [
            json!({"op":"set_volume","percent":50}),
            json!({"op":"set_volume","percent":0})
        ]
    );
}

#[gpui::test]
fn the_keyboard_sets_levels_and_updates_only_the_intended_device(cx: &mut TestAppContext) {
    use gpui::Toggled;
    let requests = with_devices(cx, |win| {
        win.simulate_keystrokes("tab left");
        win.run_until_parked();
        assert_eq!(level(win, "Volume"), 60.);
        win.simulate_keystrokes("tab space");
        win.run_until_parked();
        focused(win, Role::Button, "Unmute output");
        assert_eq!(level(win, "Volume"), 60.);
        win.simulate_keystrokes("tab home");
        win.run_until_parked();
        assert_eq!(level(win, "Brightness"), 5.);
        win.simulate_keystrokes("left");
        win.simulate_keystrokes("end");
        win.run_until_parked();
        assert_eq!(level(win, "Brightness"), 100.);
        win.simulate_keystrokes("tab tab");
        focused(win, Role::Button, "Increase text size");
        for name in ["Microphone", "Wi-Fi", "Bluetooth"] {
            win.simulate_keystrokes("tab enter");
            win.run_until_parked();
            let report = crowbar_ui::assert_window_tree(win);
            assert_eq!(
                report.find(Role::Switch, name).unwrap().toggled,
                Some(Toggled::False),
                "{name}"
            );
        }
        focused(win, Role::Switch, "Bluetooth");
        assert_eq!(level(win, "Volume"), 60.);
        assert_eq!(level(win, "Brightness"), 100.);
    });
    assert_eq!(
        requests,
        [
            json!({"op":"set_volume","percent":60}),
            json!({"op":"toggle_mute"}),
            json!({"op":"set_brightness","percent":5}),
            json!({"op":"set_brightness","percent":100}),
            json!({"op":"toggle_mic_mute"}),
            json!({"op":"set_wifi_power","powered":false}),
            json!({"op":"set_bluetooth_power","powered":true}),
        ]
    );
}

#[gpui::test]
fn a_second_click_on_power_cannot_choose_a_power_action(cx: &mut TestAppContext) {
    let requests = with_devices(cx, |win| {
        let point = center(win, Role::Button, "Power");
        win.simulate_click(point, Default::default());
        win.run_until_parked();
        focused(win, Role::Button, "Back");
        win.simulate_click(point, Default::default());
        win.run_until_parked();
        focused(win, Role::Button, "Power");
    });
    assert!(requests.is_empty());
}

#[gpui::test]
fn short_panels_follow_keyboard_focus_on_both_pages(cx: &mut TestAppContext) {
    let (_, mut win) = open(devices(), cx);
    win.simulate_resize(size(px(400.), px(208.)));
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
    }
    win.simulate_keystrokes("enter end");
    focused(&mut win, Role::Button, "Power Off");
    win.simulate_keystrokes("escape");
    focused(&mut win, Role::Button, "Power");
}

#[gpui::test]
fn a_failed_switch_is_named_and_can_be_retried(cx: &mut TestAppContext) {
    let requests = with_devices(cx, |win| {
        win.simulate_keystrokes("shift-tab shift-tab shift-tab shift-tab enter");
        win.run_until_parked();
        focused(win, Role::Switch, "Bluetooth");
        let report = crowbar_ui::assert_window_tree(win);
        assert!(
            report
                .find(Role::Alert, "Couldn’t turn on Bluetooth. Try again.")
                .is_some()
        );
        win.simulate_keystrokes("space");
    });
    assert_eq!(
        requests,
        [
            json!({"op":"set_bluetooth_power","powered":true}),
            json!({"op":"set_bluetooth_power","powered":true})
        ]
    );
}

#[gpui::test]
fn waited_reads_and_changes_hear_base_in_order_behind_the_panel(cx: &mut TestAppContext) {
    let mut outcomes = Vec::new();
    let requests = with_devices(cx, |win| {
        let panel = win.update(|window, _| window.root::<QuickSettingsPopover>().unwrap().unwrap());
        let model = panel.read_with(win, |p, _| p.model.clone());
        let waits = win.update(|_, cx| {
            panel.update(cx, |panel, cx| {
                panel.change(super::Change::Level(super::Level::Volume, 30), cx);
            });
            [
                super::read_devices(&model, cx),
                super::change(&model, super::Change::Wifi(false), cx),
                super::change(&model, super::Change::Bluetooth(true), cx),
            ]
        });
        assert!(waits.iter().all(|outcome| outcome.try_recv().is_err()));
        win.run_until_parked();
        outcomes = waits.iter().map(|outcome| outcome.try_recv().unwrap()).collect();
        assert!(waits.iter().all(|outcome| outcome.try_recv().is_err()));
        model.read_with(win, |m, _| {
            assert_eq!(m.quick_status.audio.volume, 30);
            assert!(m.quick_status.wifi.available && !m.quick_status.wifi.powered);
            assert!(!m.quick_status.bluetooth.available);
            assert!(m.quick_requests.pending().is_none());
        });
    });
    assert_eq!(outcomes[..2], [Ok(()), Ok(())]);
    assert!(outcomes[2].as_ref().unwrap_err().contains("Radio unavailable"));
    assert_eq!(
        requests,
        [
            json!({"op":"set_volume","percent":30}),
            json!({"op":"quick_status"}),
            json!({"op":"transfer_status"}),
            json!({"op":"set_wifi_power","powered":false}),
            json!({"op":"set_bluetooth_power","powered":true}),
        ]
    );
}

#[gpui::test]
fn a_pending_level_keeps_the_shortcut_still_and_skips_disabled_controls(cx: &mut TestAppContext) {
    let (_, mut win) = open(devices(), cx);
    win.simulate_keystrokes("tab");
    let before = center(&mut win, Role::Button, "Studio Settings");
    win.update(|window, cx| {
        let panel = window.root::<QuickSettingsPopover>().unwrap().unwrap();
        panel.update(cx, |panel, cx| {
            panel.model.update(cx, |m, _| {
                m.quick_requests.enqueue(super::DeviceRequest::Set(super::Change::Level(
                    super::Level::Volume,
                    70,
                )))
            });
            cx.notify();
        });
    });
    assert_eq!(before, center(&mut win, Role::Button, "Studio Settings"));
    let report = crowbar_ui::assert_window_tree(&mut win);
    assert!(report.find(Role::Status, "Setting volume…").is_some());
    assert!(report.find(Role::Button, "Mute output").unwrap().disabled);
    win.simulate_keystrokes("tab");
    focused(&mut win, Role::Button, "Studio Settings");
    win.simulate_keystrokes("shift-tab");
    focused(&mut win, Role::Slider, "Volume");
}

#[gpui::test]
fn rapid_level_changes_keep_the_latest_value(cx: &mut TestAppContext) {
    let requests = with_devices(cx, |win| {
        win.update(|window, cx| {
            let panel = window.root::<QuickSettingsPopover>().unwrap().unwrap();
            panel.update(cx, |panel, cx| {
                for percent in [60, 55, 50, 45] {
                    panel.change(super::Change::Level(super::Level::Volume, percent), cx);
                }
            });
        });
        win.run_until_parked();
        assert_eq!(level(win, "Volume"), 45.);
    });
    assert_eq!(
        requests,
        [
            json!({"op":"set_volume","percent":60}),
            json!({"op":"set_volume","percent":45})
        ]
    );
}

#[gpui::test]
fn reopening_and_media_keys_follow_the_last_slider_set(cx: &mut TestAppContext) {
    let mut shown = None;
    let requests = with_devices(cx, |win| {
        let panel = win.update(|window, _| window.root::<QuickSettingsPopover>().unwrap().unwrap());
        let model = panel.read_with(win, |p, _| p.model.clone());
        win.cx.update(|cx| {
            panel.update(cx, |panel, cx| {
                for percent in [60, 55, 50] {
                    panel.change(super::Change::Level(super::Level::Volume, percent), cx);
                }
            });
            toggle(model.clone(), cx);
            toggle(model.clone(), cx);
            super::handle_media_key(&model, crate::compositor::MediaKey::VolumeUp, cx);
        });
        win.run_until_parked();
        let handle = model.read_with(win, |model, _| model.popover::<QuickSettingsPopover>().unwrap());
        let mut reopened = VisualTestContext::from_window(*handle, &win.cx);
        reopened.simulate_resize(size(px(800.), px(640.)));
        shown = Some(level(&mut reopened, "Volume"));
    });
    assert_eq!(
        requests,
        [
            json!({"op":"set_volume","percent":60}),
            json!({"op":"set_volume","percent":50}),
            json!({"op":"quick_status"}),
            json!({"op":"transfer_status"}),
            json!({"op":"step_volume","delta":5}),
        ]
    );
    assert_eq!(shown, Some(55.));
}

#[gpui::test]
fn a_failed_read_hides_stale_controls_and_names_the_recovery(cx: &mut TestAppContext) {
    let (model, mut first) = open(devices(), cx);
    assert_eq!(level(&mut first, "Volume"), 65.);
    first.simulate_keystrokes("escape");
    cx.update(|cx| toggle(model.clone(), cx));
    cx.run_until_parked();
    let handle = model.read_with(cx, |m, _| m.popover::<QuickSettingsPopover>().unwrap());
    let mut win = VisualTestContext::from_window(*handle, cx);
    win.simulate_resize(size(px(800.), px(600.)));
    let report = crowbar_ui::assert_window_tree(&mut win);
    assert!(report.find(Role::Slider, "Volume").is_none());
    assert!(
        report
            .find(
                Role::Alert,
                "Couldn’t check devices. Reopen Quick Settings to try again."
            )
            .is_some()
    );
    win.simulate_keystrokes("tab");
    focused(&mut win, Role::Button, "Studio Settings");
    win.simulate_keystrokes("shift-tab enter escape");
    focused(&mut win, Role::Button, "Power");
}

#[gpui::test]
fn a_disappearing_device_cancels_its_drag_and_clears_focus(cx: &mut TestAppContext) {
    let requests = with_devices(cx, |win| {
        let middle = center(win, Role::Slider, "Volume");
        win.simulate_mouse_move(middle, None, Default::default());
        win.simulate_mouse_down(middle, gpui::MouseButton::Left, Default::default());
        win.update(|window, cx| {
            let panel = window.root::<QuickSettingsPopover>().unwrap().unwrap();
            panel.update(cx, |this, cx| {
                this.model
                    .update(cx, |model, _| model.quick_status.audio = AudioQuickState::default());
                cx.notify();
            });
        });
        win.run_until_parked();
        win.simulate_mouse_up(middle, gpui::MouseButton::Left, Default::default());
        win.simulate_keystrokes("enter tab");
        focused(win, Role::Slider, "Brightness");
    });
    assert!(requests.is_empty());
}

#[gpui::test]
fn a_slider_arrow_follows_a_pending_hardware_step(cx: &mut TestAppContext) {
    let requests = with_devices(cx, |win| {
        win.simulate_keystrokes("tab");
        win.update(|window, cx| {
            let panel = window.root::<QuickSettingsPopover>().unwrap().unwrap();
            let model = panel.read(cx).model.clone();
            super::handle_media_key(&model, crate::compositor::MediaKey::VolumeUp, cx);
            window.dispatch_keystroke(gpui::Keystroke::parse("right").unwrap(), cx);
        });
        win.run_until_parked();
        assert_eq!(level(win, "Volume"), 75.);
    });
    assert_eq!(requests[0], json!({"op":"step_volume","delta":5}));
    assert_eq!(requests.len(), 2);
}

#[gpui::test]
fn hardware_mute_during_a_drag_preserves_both_intents(cx: &mut TestAppContext) {
    use gpui::{MouseButton, MouseUpEvent, PlatformInput};
    let requests = with_devices(cx, |win| {
        let middle = center(win, Role::Slider, "Volume");
        win.simulate_mouse_move(middle, None, Default::default());
        win.simulate_mouse_down(middle, MouseButton::Left, Default::default());
        assert_eq!(level(win, "Volume"), 50.);
        win.update(|window, cx| {
            let panel = window.root::<QuickSettingsPopover>().unwrap().unwrap();
            let model = panel.read(cx).model.clone();
            super::handle_media_key(&model, crate::compositor::MediaKey::VolumeMute, cx);
            window.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position: middle,
                    modifiers: Default::default(),
                    click_count: 1,
                }),
                cx,
            );
        });
        win.run_until_parked();
        assert_eq!(level(win, "Volume"), 50.);
        assert!(
            crowbar_ui::assert_window_tree(win)
                .find(Role::Button, "Unmute output")
                .is_some()
        );
    });
    assert_eq!(
        requests,
        [json!({"op":"toggle_mute"}), json!({"op":"set_volume","percent":50})]
    );
}

#[gpui::test]
fn device_discovery_keeps_the_focused_shortcut_visible(cx: &mut TestAppContext) {
    let requests = with_devices(cx, |win| {
        win.simulate_resize(size(px(400.), px(208.)));
        let panel = win.update(|window, _| window.root::<QuickSettingsPopover>().unwrap().unwrap());
        panel.update(win, |panel, cx| {
            panel.devices = super::DeviceRead::Checking;
            cx.notify();
        });
        win.simulate_keystrokes("tab");
        focused(win, Role::Button, "Studio Settings");
        let model = panel.read_with(win, |p, _| p.model.clone());
        win.cx
            .update(|cx| super::input::dispatch(&model, super::DeviceRequest::Read, cx));
        win.run_until_parked();
        focused(win, Role::Button, "Studio Settings");
        assert!(center(win, Role::Button, "Studio Settings").y < px(192.));
    });
    assert_eq!(
        requests,
        [json!({"op":"quick_status"}), json!({"op":"transfer_status"})]
    );
}

#[gpui::test]
fn a_shorter_display_keeps_the_active_control_in_view(cx: &mut TestAppContext) {
    let (_, mut win) = open(devices(), cx);
    win.simulate_keystrokes("shift-tab shift-tab shift-tab");
    focused(&mut win, Role::Button, "Studio Settings");
    win.simulate_resize(size(px(400.), px(208.)));
    focused(&mut win, Role::Button, "Studio Settings");
    assert!(center(&mut win, Role::Button, "Studio Settings").y < px(192.));
}

#[test]
fn status_and_media_keys_use_the_same_non_color_cues() {
    use super::{Control, OsdKind};
    use crowbar_ui::Icon;

    let mut status = devices();
    for off in [true, false] {
        status.audio.muted = off;
        status.audio.mic_muted = off;
        status.wifi.powered = !off;
        status.bluetooth.powered = !off;
        assert_eq!(
            Control::Wifi.icon(&status),
            if off { Icon::WifiOff } else { Icon::Wifi }
        );
        assert_eq!(
            Control::Bluetooth.icon(&status),
            if off { Icon::BluetoothOff } else { Icon::Bluetooth }
        );
        for (control, kind, on_icon, off_icon) in [
            (Control::Mute, OsdKind::Volume, Icon::Volume, Icon::Muted),
            (
                Control::Microphone,
                OsdKind::Microphone,
                Icon::Microphone,
                Icon::MicrophoneOff,
            ),
        ] {
            let expected = if off { off_icon } else { on_icon };
            assert_eq!(control.icon(&status), expected);
            assert_eq!(kind.icon(off), expected);
        }
    }
}

#[gpui::test]
fn display_scale_row_steps_with_buttons_keyboard_wheel_and_clamps(cx: &mut TestAppContext) {
    use crate::compositor::{Compositor, CompositorClient, test_support};
    use crate::quick_status::{DisplayScaleQuickState, OutputScale};
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex};

    let configured: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let configured_peer = configured.clone();
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let peer = std::thread::spawn(move || {
        test_support::exchange_versions(&mut theirs);
        while let Ok(frame) =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| test_support::read_frame(&mut theirs)))
        {
            let req: Value = serde_json::from_str(&frame).unwrap();
            let reply = match req["op"].as_str().unwrap_or("") {
                "outputs" => json!({
                    "reply": "outputs",
                    "outputs": [
                        {"name":"DP-1","identity":"Mon 1","width":2560,"height":1440,"refresh":60000,"x":0,"y":0,"scale":120,"modes":[]},
                        {"name":"HDMI-A-1","identity":"Mon 2","width":1920,"height":1080,"refresh":60000,"x":2560,"y":0,"scale":150,"modes":[]}
                    ]
                }),
                "configure_output" => {
                    configured_peer.lock().unwrap().push(req);
                    json!({"reply":"ok"})
                }
                _ => json!({"reply":"ok"}),
            };
            let _ = std::io::Write::write_all(&mut theirs, &test_support::framed(&reply.to_string()));
        }
    });

    let mut status = devices();
    status.display_scale = DisplayScaleQuickState {
        outputs: vec![
            OutputScale {
                name: "DP-1".into(),
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
                scale_120: 120,
            },
            OutputScale {
                name: "HDMI-A-1".into(),
                x: 2560,
                y: 0,
                width: 1920,
                height: 1080,
                scale_120: 150,
            },
        ],
    };

    let (model, mut win) = open(status, cx);
    let adapter = Arc::new(Compositor::new(ours, None).unwrap());
    model.update(cx, |m, _| {
        m.compositor = CompositorClient::from_adapter(adapter);
    });

    let report = crowbar_ui::assert_window_tree(&mut win);
    assert!(report.find(Role::Button, "Decrease display scale").unwrap().disabled);
    assert!(!report.find(Role::Button, "Increase display scale").unwrap().disabled);

    let plus = center(&mut win, Role::Button, "Increase display scale");
    win.simulate_click(plus, gpui::Modifiers::none());
    win.run_until_parked();
    assert_eq!(
        model.read_with(cx, |m, _| m.quick_status.display_scale.scale_of("DP-1")),
        Some(126)
    );

    let panel = win.update(|window, _| window.root::<QuickSettingsPopover>().unwrap().unwrap());
    win.update(|window, cx| {
        let handle = panel.update(cx, |p, cx| p.controls.handle(super::Control::DisplayScaleUp, cx));
        window.focus(&handle, cx);
    });
    win.simulate_keystrokes("right");
    win.run_until_parked();
    assert_eq!(
        model.read_with(cx, |m, _| m.quick_status.display_scale.scale_of("DP-1")),
        Some(132)
    );
    win.simulate_keystrokes("left");
    win.run_until_parked();
    assert_eq!(
        model.read_with(cx, |m, _| m.quick_status.display_scale.scale_of("DP-1")),
        Some(126)
    );
    win.simulate_keystrokes("end");
    win.run_until_parked();
    assert_eq!(
        model.read_with(cx, |m, _| m.quick_status.display_scale.scale_of("DP-1")),
        Some(360)
    );
    assert!(
        crowbar_ui::assert_window_tree(&mut win)
            .find(Role::Button, "Increase display scale")
            .unwrap()
            .disabled
    );
    focused(&mut win, Role::Button, "Decrease display scale");

    let row_pos = center(&mut win, Role::Button, "Decrease display scale");
    win.simulate_event(gpui::ScrollEvent {
        position: row_pos,
        delta: gpui::ScrollDelta::Lines(gpui::point(0., -1.)),
        ..Default::default()
    });
    win.run_until_parked();
    assert_eq!(
        model.read_with(cx, |m, _| m.quick_status.display_scale.scale_of("DP-1")),
        Some(354)
    );

    panel.update(&mut win, |p, cx| {
        p.target_output = Some("HDMI-A-1".into());
        cx.notify();
    });
    win.run_until_parked();
    let plus = center(&mut win, Role::Button, "Increase display scale");
    win.simulate_click(plus, gpui::Modifiers::none());
    win.run_until_parked();
    assert_eq!(
        model.read_with(cx, |m, _| m.quick_status.display_scale.scale_of("HDMI-A-1")),
        Some(156)
    );

    win.simulate_resize(size(px(280.), px(210.)));
    win.run_until_parked();
    let _ = crowbar_ui::assert_window_tree(&mut win);

    let sent = configured.lock().unwrap().clone();
    assert!(
        sent.iter().any(|r| r["name"] == "DP-1" && r["scale"] == 126),
        "{sent:?}"
    );
    assert!(
        sent.iter().any(|r| r["name"] == "DP-1" && r["scale"] == 360),
        "{sent:?}"
    );
    assert!(
        sent.iter().any(|r| r["name"] == "DP-1" && r["scale"] == 354),
        "{sent:?}"
    );
    assert!(
        sent.iter().any(|r| r["name"] == "HDMI-A-1" && r["scale"] == 156),
        "{sent:?}"
    );

    model.update(cx, |m, _| m.compositor = CompositorClient::disconnected());
    let _ = peer.join();
}

#[gpui::test]
fn text_size_row_steps_with_buttons_keys_and_wheel_and_stops_at_both_ends(cx: &mut TestAppContext) {
    fn size(win: &mut VisualTestContext) -> u8 {
        let panel = win.update(|window, _| window.root::<QuickSettingsPopover>().unwrap().unwrap());
        panel.read_with(win, |panel, cx| panel.text_size(cx).px())
    }
    fn disabled(win: &mut VisualTestContext, name: &str) -> bool {
        let report = crowbar_ui::assert_window_tree(win);
        report.find(Role::Button, name).unwrap().disabled
    }
    let requests = with_devices(cx, |win| {
        assert_eq!(size(win), 13);
        assert!(!disabled(win, "Decrease text size") && !disabled(win, "Increase text size"));
        let plus = center(win, Role::Button, "Increase text size");
        win.simulate_click(plus, gpui::Modifiers::none());
        win.run_until_parked();
        assert_eq!(size(win), 14);

        let panel = win.update(|window, _| window.root::<QuickSettingsPopover>().unwrap().unwrap());
        win.update(|window, cx| {
            let handle = panel.update(cx, |p, cx| p.controls.handle(super::Control::TextSizeUp, cx));
            window.focus(&handle, cx);
        });
        for (key, expected) in [("right", 15), ("left", 14), ("end", 20)] {
            win.simulate_keystrokes(key);
            win.run_until_parked();
            assert_eq!(size(win), expected, "{key}");
        }
        assert!(disabled(win, "Increase text size"));
        focused(win, Role::Button, "Decrease text size");
        win.simulate_keystrokes("right");
        win.run_until_parked();
        assert_eq!(size(win), 20);

        let row = center(win, Role::Button, "Decrease text size");
        win.simulate_event(gpui::ScrollEvent {
            position: row,
            delta: gpui::ScrollDelta::Lines(gpui::point(0., -1.)),
            ..Default::default()
        });
        win.run_until_parked();
        assert_eq!(size(win), 18);

        win.simulate_keystrokes("home");
        win.run_until_parked();
        assert_eq!(size(win), 11);
        assert!(disabled(win, "Decrease text size"));
        focused(win, Role::Button, "Increase text size");
        win.simulate_keystrokes("left");
        win.run_until_parked();
        assert_eq!(size(win), 11);

        win.simulate_resize(size_of_compact_panel());
        win.run_until_parked();
        let _ = crowbar_ui::assert_window_tree(win);
    });
    assert_eq!(
        requests,
        [14, 15, 14, 20, 18, 11].map(|px| json!({"op":"set_text_size","px":px}))
    );
}

fn size_of_compact_panel() -> gpui::Size<gpui::Pixels> {
    size(px(280.), px(210.))
}

#[gpui::test]
fn the_text_size_readout_shows_the_newest_saved_size_whichever_arrives_first(cx: &mut TestAppContext) {
    use crate::quick_status::SavedTextSize;
    use crowbar_theme::typography::TextSize;

    let size = |px| TextSize::new(px).unwrap();
    let appearance = |revision, px| {
        let mut update = crate::theme_catalog::fallback(true, None);
        update.saved.revision = revision;
        update.saved.preferences.text_size = size(px);
        update.saved.catalog.active.text_size = size(px);
        update
    };
    let (model, mut win) = open(devices(), cx);
    let panel = win.update(|window, _| window.root::<QuickSettingsPopover>().unwrap().unwrap());
    let shown = |win: &mut VisualTestContext| panel.read_with(win, |panel, cx| panel.text_size(cx).px());
    assert_eq!(shown(&mut win), 13);

    let reply = |model: &Entity<Model>, cx: &mut TestAppContext, px, revision| {
        model.update(cx, |m, _| {
            let seen = m.appearance_revision;
            m.quick_status.text_size_saved(size(px), revision, seen);
        });
    };
    reply(&model, cx, 18, 7);
    assert_eq!(shown(&mut win), 18);
    cx.update(|cx| assert!(crate::apply_appearance(&model, appearance(6, 14), cx)));
    assert_eq!(shown(&mut win), 18, "an older appearance leaves the newer saved size");
    cx.update(|cx| assert!(crate::apply_appearance(&model, appearance(7, 18), cx)));
    assert_eq!(model.read_with(cx, |m, _| m.quick_status.text_size), None);
    assert_eq!(shown(&mut win), 18);

    cx.update(|cx| assert!(crate::apply_appearance(&model, appearance(9, 15), cx)));
    reply(&model, cx, 20, 8);
    assert_eq!(model.read_with(cx, |m, _| m.quick_status.text_size), None);
    assert_eq!(shown(&mut win), 15, "a late reply cannot replace a newer appearance");

    reply(&model, cx, 16, 11);
    reply(&model, cx, 12, 10);
    assert_eq!(
        model.read_with(cx, |m, _| m.quick_status.text_size),
        Some(SavedTextSize {
            size: size(16),
            revision: 11
        })
    );
    assert_eq!(shown(&mut win), 16);
    cx.update(|cx| assert!(crate::apply_appearance(&model, appearance(12, 14), cx)));
    assert_eq!(shown(&mut win), 14, "a newer commit from elsewhere wins");
}

#[gpui::test]
fn osd_overlay_sets_empty_input_region_and_keeps_percentage_visible_at_compact_300_scale(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |m, _| {
        m.osd_state = Some(
            crate::quick_status::OsdState::new(
                crate::quick_status::OsdKind::DisplayScale,
                300,
                false,
                std::time::Instant::now(),
                1,
            )
            .with_detail(Some("HDMI-A-1".into())),
        );
    });
    let model_for_view = model.clone();
    let (overlay, win) = cx.add_window_view(move |_, _| super::OsdOverlay {
        model: model_for_view,
        input_region_scheduled: false,
        input_region_set: false,
    });
    win.simulate_resize(size(px(213.), px(44.)));
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    assert!(overlay.read_with(win, |o, _| o.input_region_set));
    let pill = win.debug_bounds("osd-pill").unwrap();
    let value = win.debug_bounds("osd-value").unwrap();
    assert!(pill.left() >= px(0.) && pill.right() <= px(213.), "pill={pill:?}");
    assert!(
        value.left() >= pill.left() && value.right() <= pill.right() && value.size.width > px(0.),
        "value={value:?} pill={pill:?}"
    );
}

#[gpui::test]
fn the_volume_and_scale_readout_holds_its_value_on_one_line_at_every_text_size(cx: &mut TestAppContext) {
    use crate::quick_status::{OsdKind, OsdState};
    use crate::ui::text_sizes;

    let model = test_model(LauncherClient::default(), cx);
    let model_for_view = model.clone();
    let (_, win) = cx.add_window_view(move |_, _| super::OsdOverlay {
        model: model_for_view,
        input_region_scheduled: false,
        input_region_set: false,
    });
    for (kind, percent) in [(OsdKind::Volume, 100), (OsdKind::DisplayScale, 300)] {
        model.update(win, |m, _| {
            m.osd_state = Some(OsdState::new(kind, percent, false, std::time::Instant::now(), 1));
        });
        for width in [213., 640.] {
            let mut heights = Vec::new();
            for pixels in text_sizes::WALK {
                let p = crate::ui::display_palette(text_sizes::set(&model, pixels, win), width + 16.);
                win.simulate_resize(size(px(width), px(44.)));
                win.update(|w, _| w.refresh());
                win.run_until_parked();
                let asked = win.update(|w, _| w.bounds().size);
                win.simulate_resize(asked);
                win.run_until_parked();
                let frame = win.update(|w, _| w.viewport_size());
                let pill = win.debug_bounds("osd-pill").unwrap();
                let value = win.debug_bounds("osd-value").unwrap();
                let at = format!("{kind:?} at {pixels} px in {width}: value={value:?} pill={pill:?} in {frame:?}");
                assert_eq!(frame.height, p.grow(38.) + px(6.), "{at}");
                assert!(
                    pill.top() >= px(0.) && pill.bottom() <= frame.height && pill.right() <= frame.width,
                    "{at}"
                );
                assert!(
                    value.top() >= pill.top()
                        && value.bottom() <= pill.bottom()
                        && value.left() >= pill.left()
                        && value.right() <= pill.right(),
                    "{at}"
                );
                assert!(value.size.height < text_sizes::line(p.interface.px(12.)) * 1.5, "{at}");
                heights.push(f64::from(f32::from(pill.size.height)));
            }
            assert!(text_sizes::grows_unless_cramped(&heights, width + 16.), "{heights:?}");
        }
    }
}

#[gpui::test]
fn the_osd_asks_for_no_size_until_its_layer_has_a_width(cx: &mut TestAppContext) {
    use crate::quick_status::OsdKind;
    use crate::ui::text_sizes;
    use crowbar_theme::typography::TextSize;

    let model = test_model(LauncherClient::default(), cx);
    for stop in TextSize::STOPS {
        let p = text_sizes::set(&model, stop.px(), cx);
        for kind in [OsdKind::Volume, OsdKind::Microphone, OsdKind::Brightness] {
            cx.update(|cx| super::show_osd(&model, kind, 50, true, cx));
            let osd = model.read_with(cx, |m, _| m.osd.unwrap());
            let mut win = VisualTestContext::from_window(osd, cx);
            win.run_until_parked();
            assert_eq!(
                win.update(|w, _| w.bounds().size),
                size(px(0.), super::osd_height(p)),
                "{kind:?} at {stop:?}"
            );
            for width in [213., 583., 584., 1264.] {
                win.simulate_resize(size(px(width), super::osd_height(p)));
                win.update(|w, _| w.refresh());
                win.run_until_parked();
                let shown = crate::ui::display_palette(p, width + 16.);
                assert_eq!(
                    win.update(|w, _| w.bounds().size),
                    size(px(width), super::osd_height(shown)),
                    "{kind:?} at {stop:?} in {width}"
                );
            }
            cx.update(|cx| super::close_osd(&model, cx));
            cx.run_until_parked();
        }
    }
}

#[gpui::test]
fn quick_settings_reads_outputs_on_open_and_syncs_display_scale_events(cx: &mut TestAppContext) {
    use crate::compositor::{Compositor, CompositorClient, test_support};
    use crowbar_ipc::line::{read_request_line, write_json_line};
    use crowbar_protocol::launcher::MAX_SHELL_REQUEST_BYTES;
    use serde_json::{Value, json};
    use std::io::Write;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let launcher_sock = dir.path().join("launcher.sock");
    let server = UnixListener::bind(&launcher_sock).unwrap();
    let launcher_peer = std::thread::spawn(move || {
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            let Ok(bytes) = read_request_line(&mut stream, MAX_SHELL_REQUEST_BYTES) else {
                break;
            };
            let op: Value = serde_json::from_slice(&bytes).unwrap();
            let response = match op["op"].as_str().unwrap_or("") {
                "quick_status" => {
                    json!({"ok": true, "audio": {"available": true, "volume": 65, "muted": false, "sink_name": "Speakers", "mic_available": true, "mic_muted": false}})
                }
                "transfer_status" => json!({"ok": true, "available": false, "discoverable": false}),
                _ => json!({"ok": false, "error": "unexpected"}),
            };
            write_json_line(&mut stream, &response).unwrap();
        }
    });

    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let peer = std::thread::spawn(move || {
        test_support::exchange_versions(&mut theirs);
        while let Ok(frame) =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| test_support::read_frame(&mut theirs)))
        {
            let req: Value = serde_json::from_str(&frame).unwrap();
            let reply = match req["op"].as_str().unwrap_or("") {
                "outputs" => json!({
                    "reply": "outputs",
                    "outputs": [
                        {
                            "name": "DP-1",
                            "identity": "DP-1",
                            "x": 0,
                            "y": 0,
                            "width": 1920,
                            "height": 1080,
                            "refresh": 60000,
                            "scale": 120,
                            "modes": [{"width": 1920, "height": 1080, "refresh": 60000}]
                        },
                        {
                            "name": "HDMI-A-1",
                            "identity": "HDMI-A-1",
                            "x": 1920,
                            "y": 0,
                            "width": 1920,
                            "height": 1080,
                            "refresh": 60000,
                            "scale": 150,
                            "modes": [{"width": 1920, "height": 1080, "refresh": 60000}]
                        }
                    ]
                }),
                _ => json!({"reply": "ok"}),
            };
            theirs.write_all(&test_support::framed(&reply.to_string())).unwrap();
        }
    });

    let model = test_model(LauncherClient::with_socket(launcher_sock.clone()), cx);
    let adapter = Arc::new(Compositor::new(ours, None).unwrap());
    model.update(cx, |m, _| {
        m.compositor = CompositorClient::from_adapter(adapter);
    });
    cx.update(|cx| {
        crate::ui::bind_keys(cx);
        toggle(model.clone(), cx);
    });
    cx.run_until_parked();
    let handle = model.read_with(cx, |m, _| m.popover::<QuickSettingsPopover>().unwrap());
    let mut win = VisualTestContext::from_window(handle.into(), cx);
    win.run_until_parked();

    let outputs = model.read_with(cx, |m, _| m.quick_status.display_scale.outputs.clone());
    assert_eq!(outputs.len(), 2);
    assert_eq!(outputs[0].scale_120, 120);
    assert_eq!(outputs[1].scale_120, 150);

    let panel = win.update(|window, _| window.root::<QuickSettingsPopover>().unwrap().unwrap());
    let target_name = win.update(|window, cx| {
        let status = model.read(cx).quick_status.clone();
        panel.update(cx, |p, cx| {
            p.resolve_target_output(&status, window, cx).map(|o| o.name.clone())
        })
    });
    assert_eq!(target_name.as_deref(), Some("DP-1"));

    model.update(cx, |m, _| {
        assert!(m.quick_status.display_scale.update_scale("DP-1", 168));
    });
    panel.update(&mut win, |_, cx| cx.notify());
    win.run_until_parked();
    assert_eq!(
        model.read_with(cx, |m, _| m.quick_status.display_scale.scale_of("DP-1")),
        Some(168)
    );
    let _ = crowbar_ui::assert_window_tree(&mut win);

    model.update(cx, |m, _| m.compositor = CompositorClient::disconnected());
    let _ = peer.join();
    drop(UnixStream::connect(launcher_sock).unwrap());
    launcher_peer.join().unwrap();
}
