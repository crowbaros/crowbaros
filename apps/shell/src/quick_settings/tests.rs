// SPDX-License-Identifier: MIT
use super::{QuickSettingsPopover, toggle};
use crate::{
    launcher_client::LauncherClient,
    model::Model,
    quick_status::{AudioQuickState, BluetoothQuickState, BrightnessState, QuickStatus, WifiQuickState},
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
        brightness: BrightnessState {
            available: true,
            percent: 50,
        },
    }
}

fn open(status: QuickStatus, cx: &mut TestAppContext) -> (Entity<Model>, VisualTestContext) {
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |model, _| model.quick_status = status);
    cx.update(|cx| {
        crate::ui::bind_keys(cx);
        toggle(model.clone(), cx);
    });
    cx.run_until_parked();
    let handle = model.read_with(cx, |m, _| m.popover::<QuickSettingsPopover>().unwrap());
    let win = VisualTestContext::from_window(*handle, cx);
    win.simulate_resize(size(px(800.), px(640.)));
    win.run_until_parked();
    (model, win)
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
    assert_eq!(report.controls.iter().filter(|c| c.role == Role::Button).count(), 3);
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
