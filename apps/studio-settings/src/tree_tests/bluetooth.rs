use super::compact::{focused, resize, visible};
use super::tests::{click_control, fake_backends, keypress};
use crate::Settings;
use crate::bluetooth::{BluetoothAdapter, BluetoothBackend, BluetoothDevice, BluetoothError, BluetoothState};
use crowbar_ui::{assert_window_tree, capture_window_tree};
use gpui::{Entity, Role, TestAppContext, VisualTestContext, px};
use std::sync::{Arc, Mutex};

#[derive(Debug, PartialEq, Clone)]
enum Request {
    Power(String, bool),
    Discovery(String, bool),
    Pair(String),
    Connect(String),
    Disconnect(String),
    Forget(String, String),
}

struct Radio {
    state: Mutex<BluetoothState>,
    requests: Mutex<Vec<Request>>,
    outcome: Mutex<Option<Result<BluetoothState, String>>>,
}

impl Radio {
    fn change(&self, f: impl FnOnce(&mut BluetoothAdapter, &mut Vec<BluetoothDevice>)) {
        let mut state = self.state.lock().unwrap();
        let BluetoothState::Available { adapter, devices } = &mut *state else {
            unreachable!()
        };
        f(adapter, devices);
    }

    fn reply(&self, change: impl FnOnce(&mut BluetoothAdapter, &mut Vec<BluetoothDevice>)) {
        let mut next = self.fetch();
        let BluetoothState::Available { adapter, devices } = &mut next else {
            unreachable!()
        };
        change(adapter, devices);
        *self.outcome.lock().unwrap() = Some(Ok(next));
    }

    fn record(&self, request: Request) -> Result<(), BluetoothError> {
        self.requests.lock().unwrap().push(request);
        if let Some(next) = self.outcome.lock().unwrap().take() {
            *self.state.lock().unwrap() = next.map_err(BluetoothError::Failed)?;
        }
        Ok(())
    }

    fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

impl BluetoothBackend for Radio {
    fn fetch(&self) -> BluetoothState {
        self.state.lock().unwrap().clone()
    }

    fn set_powered(&self, path: &str, powered: bool) -> Result<(), BluetoothError> {
        self.record(Request::Power(path.to_owned(), powered))
    }

    fn set_discovery(&self, path: &str, discovering: bool) -> Result<(), BluetoothError> {
        self.record(Request::Discovery(path.to_owned(), discovering))
    }

    fn pair(&self, path: &str) -> Result<(), BluetoothError> {
        self.record(Request::Pair(path.to_owned()))
    }

    fn connect(&self, path: &str) -> Result<(), BluetoothError> {
        self.record(Request::Connect(path.to_owned()))
    }

    fn disconnect(&self, path: &str) -> Result<(), BluetoothError> {
        self.record(Request::Disconnect(path.to_owned()))
    }

    fn forget(&self, adapter_path: &str, path: &str) -> Result<(), BluetoothError> {
        self.record(Request::Forget(adapter_path.to_owned(), path.to_owned()))
    }
}

fn open<'a>(
    app: &'a mut TestAppContext,
    dir: &tempfile::TempDir,
    configure: impl FnOnce(&Radio),
) -> (Entity<Settings>, Arc<Radio>, &'a mut VisualTestContext) {
    let (paths, mut backends) = fake_backends(dir);
    let radio = Arc::new(Radio {
        state: Mutex::new(backends.bluetooth.fetch()),
        requests: Mutex::new(Vec::new()),
        outcome: Mutex::new(None),
    });
    configure(&radio);
    backends.bluetooth = radio.clone();
    app.update(crate::bind_settings_keys);
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Bluetooth");
    (view, radio, cx)
}

fn description(cx: &mut VisualTestContext, role: Role, label: &str) -> String {
    let tree = capture_window_tree(cx).unwrap();
    let audit = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    let control = audit.find(role, label).unwrap_or_else(|| panic!("missing {label}"));
    tree.nodes
        .iter()
        .find(|(id, _)| *id == control.id)
        .unwrap()
        .1
        .description()
        .unwrap()
        .to_owned()
}

fn fits(cx: &mut VisualTestContext, scroll: &gpui::ScrollHandle, target: &'static str) {
    let area = scroll.bounds();
    let rect = cx.debug_bounds(target).unwrap_or_else(|| panic!("missing {target}"));
    assert!(
        rect.left() >= area.left()
            && rect.right() <= area.right() - px(16.)
            && rect.top() >= area.top()
            && rect.bottom() <= area.bottom(),
        "{target} at {rect:?} outside {area:?}"
    );
}

#[test]
fn the_short_bluetooth_page_distinguishes_a_missing_adapter_from_an_unavailable_service() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (view, radio, cx) = open(&mut app, &dir, |radio| {
        *radio.state.lock().unwrap() = crate::bluetooth::parse_bluez_objects(&Default::default());
    });
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for (width, height) in [(209., 129.), (213., 133.), (355., 200.), (456., 320.), (640., 400.)] {
        resize(cx, width, height);
        let tree = assert_window_tree(cx);
        assert!(tree.find(Role::Switch, "Bluetooth power").is_none());
        assert!(tree.find(Role::Button, "Scan").is_none());
        visible(cx, Role::Status, "No adapter");
        fits(cx, &scroll, "Bluetooth guidance");
        super::device_pages::compact_status_fits(cx, "No Bluetooth adapter detected");
        assert_eq!(
            description(cx, Role::Group, "No Bluetooth adapter"),
            "Connect an adapter, then choose Refresh."
        );
    }
    resize(cx, 213., 133.);
    let reason = "Bluetooth service (bluetoothd) is not running.";
    *radio.state.lock().unwrap() = BluetoothState::Unavailable(reason.into());
    focused(cx, Role::Button, "Settings pages: Bluetooth");
    keypress(cx, "f5");
    focused(cx, Role::Button, "Settings pages: Bluetooth");
    fits(cx, &scroll, "Bluetooth guidance");
    visible(cx, Role::Status, "Unavailable");
    assert_eq!(description(cx, Role::Group, "Bluetooth unavailable"), reason);
    assert!(radio.requests().is_empty());
}

#[test]
fn the_first_screen_keeps_power_and_scan_available_above_long_adapter_names() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let name = "Studio Workshop and Conference Room Bluetooth Adapter";
    let (view, radio, cx) = open(&mut app, &dir, |radio| {
        radio.change(|adapter, devices| {
            adapter.alias = name.into();
            devices.clear();
        });
    });
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for (width, height) in [
        (209., 129.),
        (213., 133.),
        (284., 160.),
        (355., 220.),
        (356., 230.),
        (456., 330.),
        (640., 400.),
        (704., 480.),
        (980., 720.),
    ] {
        resize(cx, width, height);
        keypress(cx, "home");
        visible(cx, Role::Switch, "Bluetooth power");
        visible(cx, Role::Button, "Scan");
        fits(cx, &scroll, "Bluetooth controls");
        let details = description(cx, Role::Switch, "Bluetooth power");
        assert!(details.contains(name));
        assert!(details.contains("02:00:00:00:00:02"));
    }
    assert!(radio.requests().is_empty());
}

#[gpui::test]
fn keyboard_power_and_discovery_controls_follow_the_reported_state(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, radio, cx) = open(cx, &dir, |radio| {
        radio.change(|adapter, devices| {
            adapter.powered = false;
            devices.clear();
        });
    });
    resize(cx, 213., 133.);
    let tree = assert_window_tree(cx);
    assert_eq!(
        tree.find(Role::Switch, "Bluetooth power").unwrap().toggled,
        Some(gpui::Toggled::False)
    );
    assert!(tree.find(Role::Button, "Scan").is_none());
    keypress(cx, "tab");
    keypress(cx, "tab");
    focused(cx, Role::Switch, "Bluetooth power");
    radio.reply(|adapter, _| adapter.powered = true);
    keypress(cx, "space");
    focused(cx, Role::Switch, "Bluetooth power");
    assert_eq!(radio.requests(), [Request::Power("/org/bluez/hci0".into(), true)]);
    keypress(cx, "tab");
    focused(cx, Role::Button, "Scan");
    radio.reply(|adapter, _| adapter.discovering = true);
    keypress(cx, "enter");
    focused(cx, Role::Button, "Stop scan");
    radio.reply(|adapter, _| adapter.discovering = false);
    keypress(cx, "space");
    focused(cx, Role::Button, "Scan");
    radio.reply(|adapter, _| adapter.powered = false);
    click_control(cx, Role::Switch, "Bluetooth power");
    focused(cx, Role::Switch, "Bluetooth power");
    assert_eq!(
        radio.requests(),
        [
            Request::Power("/org/bluez/hci0".into(), true),
            Request::Discovery("/org/bluez/hci0".into(), true),
            Request::Discovery("/org/bluez/hci0".into(), false),
            Request::Power("/org/bluez/hci0".into(), false)
        ]
    );
}

#[gpui::test]
fn tab_opens_one_device_at_a_time_and_escape_returns_to_its_name(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, radio, cx) = open(cx, &dir, |_| {});
    resize(cx, 213., 133.);
    for _ in 0..4 {
        keypress(cx, "tab");
    }
    focused(cx, Role::Button, "Studio Headphones");
    let details = description(cx, Role::Button, "Studio Headphones");
    for item in ["Paired", "90%", "02:00:00:00:00:10"] {
        assert!(details.contains(item));
    }
    let closed = assert_window_tree(cx);
    assert!(closed.find(Role::Button, "Forget Studio Headphones").is_none());
    assert!(closed.find(Role::Button, "Connect to Studio Headphones").is_none());
    keypress(cx, "enter");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Connect to Studio Headphones");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Forget Studio Headphones");
    keypress(cx, "escape");
    focused(cx, Role::Button, "Studio Headphones");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Desk Mouse");
    keypress(cx, "space");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Pair with Desk Mouse");
    let mouse = assert_window_tree(cx);
    assert!(mouse.find(Role::Button, "Forget Desk Mouse").is_none());
    assert!(mouse.find(Role::Button, "Connect to Studio Headphones").is_none());
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, "Desk Mouse");
    assert!(radio.requests().is_empty());
}

#[gpui::test]
fn connecting_disconnecting_and_forgetting_act_on_the_selected_device(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, radio, cx) = open(cx, &dir, |_| {});
    click_control(cx, Role::Button, "Desk Mouse");
    visible(cx, Role::Button, "Pair with Desk Mouse");
    click_control(cx, Role::Button, "Studio Headphones");
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Pair with Desk Mouse")
            .is_none()
    );
    radio.reply(|_, devices| devices[0].connected = true);
    click_control(cx, Role::Button, "Connect to Studio Headphones");
    focused(cx, Role::Button, "Studio Headphones");
    assert!(description(cx, Role::Button, "Studio Headphones").contains("Connected"));
    radio.reply(|_, devices| devices[0].connected = false);
    click_control(cx, Role::Button, "Disconnect Studio Headphones");
    focused(cx, Role::Button, "Studio Headphones");
    radio.reply(|_, devices| {
        devices.remove(0);
    });
    click_control(cx, Role::Button, "Forget Studio Headphones");
    focused(cx, Role::Button, "Refresh");
    assert_eq!(
        radio.requests(),
        [
            Request::Connect("/org/bluez/hci0/dev_1".into()),
            Request::Disconnect("/org/bluez/hci0/dev_1".into()),
            Request::Forget("/org/bluez/hci0".into(), "/org/bluez/hci0/dev_1".into())
        ]
    );
}

#[gpui::test]
fn retrying_after_a_pairing_error_reveals_the_newly_paired_device(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, radio, cx) = open(cx, &dir, |_| {});
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    resize(cx, 213., 133.);
    click_control(cx, Role::Button, "Refresh");
    keypress(cx, "shift-tab");
    keypress(cx, "enter");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Pair with Desk Mouse");
    *radio.outcome.lock().unwrap() = Some(Err("Pairing timed out.".into()));
    keypress(cx, "space");
    click_control(cx, Role::Button, "Error details");
    visible(cx, Role::Alert, "Pairing timed out.");
    keypress(cx, "escape");
    radio.reply(|_, devices| {
        devices[1].paired = true;
        devices.reverse();
    });
    click_control(cx, Role::Button, "Pair with Desk Mouse");
    focused(cx, Role::Button, "Desk Mouse");
    fits(cx, &scroll, "Device actions");
    visible(cx, Role::Button, "Connect to Desk Mouse");
    assert!(assert_window_tree(cx).find(Role::Button, "Error details").is_none());
    assert_eq!(
        radio.requests(),
        [
            Request::Pair("/org/bluez/hci0/dev_2".into()),
            Request::Pair("/org/bluez/hci0/dev_2".into())
        ]
    );
}

#[gpui::test]
fn actions_recheck_the_adapter_and_device_before_writing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, radio, cx) = open(cx, &dir, |_| {});
    radio.change(|adapter, _| adapter.address = "02:00:00:00:00:03".into());
    click_control(cx, Role::Switch, "Bluetooth power");
    assert!(radio.requests().is_empty());
    keypress(cx, "f5");
    radio.change(|adapter, _| adapter.discovering = true);
    click_control(cx, Role::Button, "Scan");
    assert!(radio.requests().is_empty());
    keypress(cx, "f5");
    click_control(cx, Role::Button, "Studio Headphones");
    radio.change(|_, devices| devices[0].name = "Other".into());
    click_control(cx, Role::Button, "Connect to Studio Headphones");
    assert!(radio.requests().is_empty());
    keypress(cx, "f5");
    visible(cx, Role::Button, "Forget Other");
    radio.change(|_, devices| devices[0].address = "02:00:00:00:00:16".into());
    click_control(cx, Role::Button, "Forget Other");
    assert!(radio.requests().is_empty());
    keypress(cx, "f5");
    click_control(cx, Role::Button, "Desk Mouse");
    radio.change(|_, devices| devices[1].paired = true);
    click_control(cx, Role::Button, "Pair with Desk Mouse");
    assert!(radio.requests().is_empty());
    keypress(cx, "f5");
    radio.change(|adapter, _| adapter.powered = false);
    click_control(cx, Role::Button, "Connect to Desk Mouse");
    assert!(radio.requests().is_empty());
}

#[gpui::test]
fn refreshing_a_moved_device_keeps_its_focused_action_and_updates_battery(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, radio, cx) = open(cx, &dir, |_| {});
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    resize(cx, 213., 133.);
    for _ in 0..4 {
        keypress(cx, "tab");
    }
    focused(cx, Role::Button, "Studio Headphones");
    keypress(cx, "space");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Connect to Studio Headphones");
    let action = assert_window_tree(cx)
        .find(Role::Button, "Connect to Studio Headphones")
        .unwrap()
        .id;
    for (key, battery) in [(true, 85), (false, 80)] {
        radio.change(|_, devices| {
            let d = devices.iter_mut().find(|d| d.paired).unwrap();
            d.battery_percentage = Some(battery);
            d.rssi = Some(-64);
            devices.reverse();
        });
        if key {
            keypress(cx, "f5");
        } else {
            click_control(cx, Role::Button, "Refresh");
        }
        focused(cx, Role::Button, "Connect to Studio Headphones");
        assert_eq!(
            action,
            assert_window_tree(cx)
                .find(Role::Button, "Connect to Studio Headphones")
                .unwrap()
                .id
        );
        assert!(description(cx, Role::Button, "Studio Headphones").contains(&format!("{battery}%")));
        fits(cx, &scroll, "Selected Bluetooth device");
    }
    keypress(cx, "tab");
    focused(cx, Role::Button, "Forget Studio Headphones");
    radio.change(|_, devices| devices[0].connected = true);
    keypress(cx, "f5");
    focused(cx, Role::Button, "Studio Headphones");
    visible(cx, Role::Button, "Disconnect Studio Headphones");
    radio.change(|_, devices| {
        devices.remove(0);
    });
    keypress(cx, "f5");
    focused(cx, Role::Button, "Refresh");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Forget Studio Headphones").is_none());
    assert!(tree.find(Role::Button, "Pair with Desk Mouse").is_none());
    assert!(radio.requests().is_empty());
}

#[gpui::test]
fn refreshing_a_renamed_device_keeps_the_open_action_focused(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, radio, cx) = open(cx, &dir, |_| {});
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    resize(cx, 213., 133.);
    for key in ["tab", "tab", "tab", "tab", "enter", "tab", "tab"] {
        keypress(cx, key);
    }
    focused(cx, Role::Button, "Forget Studio Headphones");
    let action = assert_window_tree(cx)
        .find(Role::Button, "Forget Studio Headphones")
        .unwrap()
        .id;
    for name in ["02:00:00:00:00:10", "Office Headphones"] {
        radio.change(|_, devices| devices[0].name = name.into());
        if name == "Office Headphones" {
            click_control(cx, Role::Button, "Refresh");
        } else {
            keypress(cx, "f5");
        }
        let label = format!("Forget {name}");
        focused(cx, Role::Button, &label);
        assert_eq!(assert_window_tree(cx).find(Role::Button, &label).unwrap().id, action);
        fits(cx, &scroll, "Selected Bluetooth device");
    }
    assert!(radio.requests().is_empty());
    keypress(cx, "escape");
    focused(cx, Role::Button, "Office Headphones");
}

#[gpui::test]
fn a_reused_path_without_an_address_cannot_inherit_a_different_devices_actions(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, radio, cx) = open(cx, &dir, |radio| {
        radio.change(|_, devices| devices[0].address.clear());
    });
    click_control(cx, Role::Button, "Studio Headphones");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Connect to Studio Headphones");
    radio.change(|_, devices| devices[0].name = "Office Headphones".into());
    keypress(cx, "f5");
    focused(cx, Role::Button, "Refresh");
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Connect to Office Headphones")
            .is_none()
    );
    assert!(radio.requests().is_empty());
}

#[gpui::test]
fn pointer_refresh_follows_a_reordered_device_and_drops_a_reused_path(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, radio, cx) = open(cx, &dir, |_| {});
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    resize(cx, 213., 133.);
    click_control(cx, Role::Button, "Refresh");
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, "Desk Mouse");
    radio.change(|_, devices| devices.reverse());
    click_control(cx, Role::Button, "Refresh");
    focused(cx, Role::Button, "Desk Mouse");
    fits(cx, &scroll, "Desk Mouse");
    keypress(cx, "enter");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Pair with Desk Mouse");
    radio.change(|_, devices| devices[0].address = "02:00:00:00:00:16".into());
    click_control(cx, Role::Button, "Refresh");
    focused(cx, Role::Button, "Refresh");
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Pair with Desk Mouse")
            .is_none()
    );
    assert!(description(cx, Role::Button, "Desk Mouse").contains("02:00:00:00:00:16"));
    assert!(radio.requests().is_empty());
}

#[gpui::test]
fn a_pointer_press_cannot_forget_a_replacement_on_the_same_row(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton};
    let dir = tempfile::tempdir().unwrap();
    let (_, radio, cx) = open(cx, &dir, |_| {});
    click_control(cx, Role::Button, "Studio Headphones");
    let tree = assert_window_tree(cx);
    let forget = tree.find(Role::Button, "Forget Studio Headphones").unwrap();
    let position = forget.center_logical(cx.update(|w, _| w.scale_factor())).unwrap();
    cx.simulate_mouse_move(position, None, Modifiers::none());
    cx.simulate_mouse_down(position, MouseButton::Left, Modifiers::none());
    radio.change(|_, devices| devices[0].path = "/org/bluez/hci0/dev_3".into());
    keypress(cx, "f5");
    cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    focused(cx, Role::Button, "Refresh");
    assert!(radio.requests().is_empty());
    click_control(cx, Role::Button, "Studio Headphones");
    click_control(cx, Role::Button, "Forget Studio Headphones");
    assert_eq!(
        radio.requests(),
        [Request::Forget(
            "/org/bluez/hci0".into(),
            "/org/bluez/hci0/dev_3".into()
        )]
    );
}

fn release_after_refresh(cx: &mut TestAppContext, role: Role, label: &str, change: impl FnOnce(&mut BluetoothAdapter)) {
    use gpui::{Modifiers, MouseButton};
    let dir = tempfile::tempdir().unwrap();
    let (view, radio, cx) = open(cx, &dir, |_| {});
    resize(cx, 213., 133.);
    let tree = assert_window_tree(cx);
    let control = tree.find(role, label).unwrap();
    let position = control.center_logical(cx.update(|w, _| w.scale_factor())).unwrap();
    cx.simulate_mouse_move(position, None, Modifiers::none());
    cx.simulate_mouse_down(position, MouseButton::Left, Modifiers::none());
    radio.change(|adapter, _| change(adapter));
    view.update(cx, |settings, cx| {
        let state = &mut settings.pages.bluetooth.state;
        assert!(state.begin_refresh());
        state.finish_refresh(radio.fetch());
        cx.notify();
    });
    cx.run_until_parked();
    if role == Role::Button {
        visible(cx, Role::Button, "Stop scan");
    } else {
        assert_eq!(
            assert_window_tree(cx).find(role, label).unwrap().toggled,
            Some(gpui::Toggled::False)
        );
    }
    cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert!(radio.requests().is_empty(), "{label} sent {:?}", radio.requests());
}

#[gpui::test]
fn a_refresh_between_frames_cannot_turn_a_scan_press_into_stop(cx: &mut TestAppContext) {
    release_after_refresh(cx, Role::Button, "Scan", |adapter| adapter.discovering = true);
}

#[gpui::test]
fn a_refresh_between_frames_cannot_turn_a_power_off_press_into_power_on(cx: &mut TestAppContext) {
    release_after_refresh(cx, Role::Switch, "Bluetooth power", |adapter| adapter.powered = false);
}

#[gpui::test]
fn a_scan_press_cannot_stop_discovery_that_started_during_the_click(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton};
    let dir = tempfile::tempdir().unwrap();
    let (_, radio, cx) = open(cx, &dir, |_| {});
    resize(cx, 213., 133.);
    let tree = assert_window_tree(cx);
    let scan = tree.find(Role::Button, "Scan").unwrap();
    let position = scan.center_logical(cx.update(|w, _| w.scale_factor())).unwrap();
    cx.simulate_mouse_move(position, None, Modifiers::none());
    cx.simulate_mouse_down(position, MouseButton::Left, Modifiers::none());
    radio.change(|adapter, _| adapter.discovering = true);
    keypress(cx, "f5");
    visible(cx, Role::Button, "Stop scan");
    cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert!(radio.requests().is_empty());
    radio.reply(|adapter, _| adapter.discovering = false);
    click_control(cx, Role::Button, "Stop scan");
    assert_eq!(radio.requests(), [Request::Discovery("/org/bluez/hci0".into(), false)]);
}

#[gpui::test]
fn a_power_press_cannot_reverse_an_external_power_change(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton};
    let dir = tempfile::tempdir().unwrap();
    let (_, radio, cx) = open(cx, &dir, |_| {});
    resize(cx, 213., 133.);
    let tree = assert_window_tree(cx);
    let power = tree.find(Role::Switch, "Bluetooth power").unwrap();
    let position = power.center_logical(cx.update(|w, _| w.scale_factor())).unwrap();
    cx.simulate_mouse_move(position, None, Modifiers::none());
    cx.simulate_mouse_down(position, MouseButton::Left, Modifiers::none());
    radio.change(|adapter, _| adapter.powered = false);
    keypress(cx, "f5");
    assert!(assert_window_tree(cx).find(Role::Button, "Scan").is_none());
    cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert!(radio.requests().is_empty());
    assert!(assert_window_tree(cx).find(Role::Button, "Studio Headphones").is_none());
    radio.reply(|adapter, _| adapter.powered = true);
    click_control(cx, Role::Switch, "Bluetooth power");
    assert_eq!(radio.requests(), [Request::Power("/org/bluez/hci0".into(), true)]);
}

#[test]
fn the_device_name_status_and_actions_stay_together_in_short_windows() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let name = "Workshop and Conference Room Speaker";
    let (view, radio, cx) = open(&mut app, &dir, |radio| {
        radio.change(|_, devices| {
            devices[1].name = name.into();
            devices[1].paired = true;
            devices[1].connected = true;
            devices[1].battery_percentage = Some(100);
        });
    });
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for (width, height) in [
        (209., 129.),
        (213., 133.),
        (284., 160.),
        (355., 230.),
        (356., 133.),
        (456., 133.),
        (640., 400.),
        (704., 480.),
        (980., 720.),
    ] {
        resize(cx, width, height);
        keypress(cx, "ctrl-l");
        keypress(cx, "enter");
        click_control(cx, Role::Button, "Refresh");
        keypress(cx, "shift-tab");
        focused(cx, Role::Button, name);
        for label in [name, "Connected · 100% battery"] {
            fits(cx, &scroll, label);
        }
        if height <= 133. {
            let title = cx.debug_bounds(name).unwrap();
            let details = cx.debug_bounds("Connected · 100% battery").unwrap();
            assert!(
                title.size.height <= px(26.) && details.size.height <= px(13.),
                "{width}: {title:?} {details:?}"
            );
        }
        keypress(cx, "enter");
        for action in ["Disconnect", "Forget"] {
            keypress(cx, "tab");
            focused(cx, Role::Button, &format!("{action} {name}"));
            fits(cx, &scroll, "Selected Bluetooth device");
        }
        keypress(cx, "escape");
        focused(cx, Role::Button, name);
    }
    assert!(radio.requests().is_empty());
}

#[test]
fn identical_device_names_keep_their_addresses_and_actions_distinct() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (view, radio, cx) = open(&mut app, &dir, |radio| {
        radio.change(|_, devices| {
            devices[1].name = devices[0].name.clone();
            devices[1].paired = true;
        });
    });
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    resize(cx, 209., 129.);
    for _ in 0..3 {
        keypress(cx, "tab");
    }
    for suffix in ["10", "11"] {
        let address = format!("02:00:00:00:00:{suffix}");
        let name = format!("Studio Headphones · {address}");
        keypress(cx, "tab");
        focused(cx, Role::Button, &name);
        keypress(cx, "space");
        keypress(cx, "tab");
        focused(cx, Role::Button, &format!("Connect to {name}"));
        fits(cx, &scroll, "Selected Bluetooth device");
        keypress(cx, "enter");
        keypress(cx, "escape");
        focused(cx, Role::Button, &name);
    }
    assert_eq!(
        radio.requests(),
        [
            Request::Connect("/org/bluez/hci0/dev_1".into()),
            Request::Connect("/org/bluez/hci0/dev_2".into())
        ]
    );
}

#[test]
fn two_short_devices_fit_in_both_tab_directions_at_high_scale() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (view, radio, cx) = open(&mut app, &dir, |_| {});
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    resize(cx, 213., 133.);
    for _ in 0..5 {
        keypress(cx, "tab");
    }
    focused(cx, Role::Button, "Desk Mouse");
    for label in ["Studio Headphones", "Paired · 90% battery", "Desk Mouse", "Available"] {
        fits(cx, &scroll, label);
    }
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, "Studio Headphones");
    for label in ["Studio Headphones", "Paired · 90% battery", "Desk Mouse", "Available"] {
        fits(cx, &scroll, label);
    }
    assert!(radio.requests().is_empty());
}

#[test]
fn a_short_window_opens_on_controls_and_the_first_device_before_adapter_details() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (view, radio, cx) = open(&mut app, &dir, |radio| {
        radio.change(|adapter, devices| {
            adapter.alias = "Studio Workshop and Conference Room Adapter".into();
            devices[0].connected = true;
        });
    });
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for (width, height) in [(209., 129.), (213., 133.), (356., 133.), (456., 133.), (640., 133.)] {
        resize(cx, width, height);
        keypress(cx, "home");
        for name in ["Bluetooth controls", "Studio Headphones", "Connected · 90% battery"] {
            fits(cx, &scroll, name);
        }
        keypress(cx, "end");
        fits(cx, &scroll, "02:00:00:00:00:02");
    }
    assert!(radio.requests().is_empty());
}

#[gpui::test]
fn a_compact_connection_count_cannot_be_mistaken_for_the_focused_device_state(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, radio, cx) = open(cx, &dir, |radio| radio.change(|_, devices| devices[0].connected = true));
    resize(cx, 213., 133.);
    click_control(cx, Role::Button, "Refresh");
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, "Desk Mouse");
    visible(cx, Role::Status, "1 connected");
    super::device_pages::compact_status_fits(cx, "Bluetooth on · 1 connected");
    radio.change(|_, devices| devices[1].connected = true);
    keypress(cx, "f5");
    focused(cx, Role::Button, "Desk Mouse");
    visible(cx, Role::Status, "2 connected");
    super::device_pages::compact_status_fits(cx, "Bluetooth on · 2 connected");
    assert!(radio.requests().is_empty());
}

#[gpui::test]
fn the_scan_status_follows_the_read_after_starting_or_stopping_discovery(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, radio, cx) = open(cx, &dir, |_| {});
    resize(cx, 213., 133.);
    click_control(cx, Role::Button, "Scan");
    focused(cx, Role::Button, "Scan");
    visible(cx, Role::Status, "Bluetooth on");
    super::device_pages::compact_status_fits(cx, "Bluetooth on · Ready");
    radio.change(|adapter, _| adapter.discovering = true);
    keypress(cx, "f5");
    click_control(cx, Role::Button, "Stop scan");
    focused(cx, Role::Button, "Stop scan");
    visible(cx, Role::Status, "Scanning…");
    assert_eq!(
        radio.requests(),
        [
            Request::Discovery("/org/bluez/hci0".into(), true),
            Request::Discovery("/org/bluez/hci0".into(), false),
        ]
    );
}

#[gpui::test]
fn an_empty_scan_shows_the_refresh_hint_once_in_each_layout(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, radio, cx) = open(cx, &dir, |radio| {
        radio.change(|adapter, devices| {
            adapter.discovering = true;
            devices.clear();
        });
    });
    visible(cx, Role::Status, "No devices found yet.");
    assert_eq!(
        cx.read(|cx| view.read(cx).pages.bluetooth.state.footer_status()),
        "Scanning for nearby devices. Choose Refresh to see results."
    );
    resize(cx, 213., 133.);
    visible(cx, Role::Status, "Choose Refresh to see nearby devices.");
    visible(cx, Role::Status, "Scanning…");
    assert!(radio.requests().is_empty());
}

#[test]
fn scanning_leaves_the_first_result_in_view_on_a_short_screen() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (view, radio, cx) = open(&mut app, &dir, |radio| {
        radio.change(|adapter, _| adapter.discovering = true);
    });
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for (width, height) in [(209., 129.), (213., 133.), (356., 133.)] {
        resize(cx, width, height);
        keypress(cx, "home");
        visible(cx, Role::Button, "Stop scan");
        visible(cx, Role::Status, "Scanning…");
        for label in ["Bluetooth controls", "Studio Headphones", "Paired · 90% battery"] {
            fits(cx, &scroll, label);
        }
    }
    assert!(radio.requests().is_empty());
}

#[test]
fn opening_devices_with_the_same_long_name_keeps_their_addresses_beside_the_actions() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let name = "Studio Conference Room Wireless Headset with Noise Cancellation";
    let (view, radio, cx) = open(&mut app, &dir, |radio| {
        radio.change(|_, devices| {
            for device in devices {
                device.name = name.into();
                device.paired = true;
            }
        });
    });
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for (width, height) in [(209., 129.), (213., 133.), (213., 152.), (284., 160.)] {
        resize(cx, width, height);
        keypress(cx, "ctrl-l");
        keypress(cx, "enter");
        click_control(cx, Role::Button, "Refresh");
        for address in ["02:00:00:00:00:11", "02:00:00:00:00:10"] {
            let label = format!("{name} · {address}");
            keypress(cx, "shift-tab");
            focused(cx, Role::Button, &label);
            keypress(cx, "enter");
            for action in ["Connect to", "Forget"] {
                keypress(cx, "tab");
                focused(cx, Role::Button, &format!("{action} {label}"));
                fits(cx, &scroll, "Selected Bluetooth device");
                fits(cx, &scroll, address);
            }
            keypress(cx, "escape");
            focused(cx, Role::Button, &label);
        }
    }
    assert!(radio.requests().is_empty());
}

#[test]
fn opening_a_device_at_high_scale_leaves_no_fragment_of_the_previous_device_above_it() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (view, radio, cx) = open(&mut app, &dir, |_| {});
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    resize(cx, 213., 133.);
    for _ in 0..5 {
        keypress(cx, "tab");
    }
    focused(cx, Role::Button, "Desk Mouse");
    keypress(cx, "enter");
    for key in ["tab", "shift-tab"] {
        keypress(cx, key);
        fits(cx, &scroll, "Selected Bluetooth device");
        let previous = cx.debug_bounds("Paired · 90% battery").unwrap();
        assert!(previous.bottom() <= scroll.bounds().top(), "{previous:?}");
    }
    assert!(radio.requests().is_empty());
}
