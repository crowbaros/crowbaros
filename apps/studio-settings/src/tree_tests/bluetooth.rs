use super::compact::{focused, resize, visible};
use super::tests::{click_control, fake_backends, keypress, studio_bluetooth};
use crate::Settings;
use crate::bluetooth::{BluetoothBackend, Reading, Scan, reading, tell};
use crate::latest::Begun;
use crate::pages::bluetooth::action::SCAN_LIMIT;
use async_channel::Sender;
use crowbar_actions::ActionError;
use crowbar_actions::bluetooth::fake::{Asked, FakeBluez};
use crowbar_actions::bluetooth::{
    self, BluetoothAdapter, BluetoothDevice, BluetoothDeviceArgs, BluetoothSetArgs, BluetoothSnapshot, DeviceCall,
    Discovery, Fault,
};
use crowbar_ui::{assert_window_tree, capture_window_tree};
use gpui::{Entity, Role, TestAppContext, VisualTestContext, px};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const HEADPHONES: &str = "02:00:00:00:00:10";
const MOUSE: &str = "02:00:00:00:00:11";

struct Radio {
    bluez: FakeBluez,
    readings: Mutex<Option<Sender<Begun<Reading>>>>,
    late: Mutex<Option<BluetoothSnapshot>>,
}

impl Radio {
    fn change(&self, f: impl FnOnce(&mut BluetoothAdapter, &mut Vec<BluetoothDevice>)) {
        self.bluez.change(f);
    }

    fn asked(&self) -> Vec<Asked> {
        self.bluez.take_asked()
    }

    /// Sends the page a reading, as a signal from BlueZ does.
    fn tell(&self, cx: &mut VisualTestContext) {
        let readings = self.readings.lock().unwrap().clone().expect("the page follows BlueZ");
        assert!(tell(&readings, || self.fetch()));
        cx.run_until_parked();
    }

    fn is_followed(&self) -> bool {
        self.readings.lock().unwrap().is_some()
    }
}

struct Followed(Arc<Radio>);

impl Drop for Followed {
    fn drop(&mut self) {
        self.0.readings.lock().unwrap().take();
    }
}

impl BluetoothBackend for Arc<Radio> {
    fn fetch(&self) -> Result<BluetoothSnapshot, ActionError> {
        (**self).fetch()
    }

    fn set(&self, args: &BluetoothSetArgs) -> Result<BluetoothSnapshot, ActionError> {
        bluetooth::set_with(args, &mut self.bluez.clone())
    }

    fn start_scan(&self) -> Result<(Box<dyn Scan>, BluetoothSnapshot), ActionError> {
        let (scan, snapshot) = Discovery::start_with(self.bluez.clone())?;
        Ok((Box::new(scan), snapshot))
    }

    fn pair(&self, args: &BluetoothDeviceArgs) -> Result<BluetoothSnapshot, ActionError> {
        bluetooth::pair_with(args, &mut self.bluez.clone())
    }

    fn connect(&self, args: &BluetoothDeviceArgs) -> Result<BluetoothSnapshot, ActionError> {
        let connected = bluetooth::connect_with(args, &mut self.bluez.clone())?;
        Ok(self.late.lock().unwrap().take().unwrap_or(connected))
    }

    fn disconnect(&self, args: &BluetoothDeviceArgs) -> Result<BluetoothSnapshot, ActionError> {
        bluetooth::disconnect_with(args, &mut self.bluez.clone())
    }

    fn remove(&self, args: &BluetoothDeviceArgs) -> Result<BluetoothSnapshot, ActionError> {
        bluetooth::remove_with(args, &mut self.bluez.clone())
    }

    fn watch(&self, readings: Sender<Begun<Reading>>) -> Option<Box<dyn Send>> {
        *self.readings.lock().unwrap() = Some(readings);
        Some(Box::new(Followed(self.clone())))
    }
}

impl Radio {
    fn fetch(&self) -> Result<BluetoothSnapshot, ActionError> {
        bluetooth::get_with(&mut self.bluez.clone())
    }
}

fn open<'a>(
    app: &'a mut TestAppContext,
    dir: &tempfile::TempDir,
    configure: impl FnOnce(&Radio),
) -> (Entity<Settings>, Arc<Radio>, &'a mut VisualTestContext) {
    let (paths, mut backends) = fake_backends(dir);
    let radio = Arc::new(Radio {
        bluez: FakeBluez::new(studio_bluetooth()),
        readings: Mutex::default(),
        late: Mutex::default(),
    });
    configure(&radio);
    backends.bluetooth = Arc::new(radio.clone());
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
        radio.bluez.show(BluetoothSnapshot::default());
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
            "Connect an adapter to use Bluetooth."
        );
    }
    resize(cx, 213., 133.);
    let reason = "Bluetooth service (bluetoothd) is not running.";
    radio.bluez.stop(Some(Fault::NoService));
    focused(cx, Role::Button, "Settings pages: Bluetooth");
    keypress(cx, "f5");
    focused(cx, Role::Button, "Settings pages: Bluetooth");
    fits(cx, &scroll, "Bluetooth guidance");
    visible(cx, Role::Status, "Unavailable");
    assert_eq!(description(cx, Role::Group, "Bluetooth unavailable"), reason);
    assert!(radio.asked().is_empty());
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
            adapter.name = name.into();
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
    assert!(radio.asked().is_empty());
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
    keypress(cx, "space");
    focused(cx, Role::Switch, "Bluetooth power");
    assert_eq!(radio.asked(), [Asked::Power(true)]);
    keypress(cx, "tab");
    focused(cx, Role::Button, "Scan");
    keypress(cx, "enter");
    focused(cx, Role::Button, "Stop scan");
    assert_eq!(radio.asked(), [Asked::StartDiscovery]);
    keypress(cx, "space");
    focused(cx, Role::Button, "Scan");
    assert_eq!(radio.asked(), [Asked::StopDiscovery]);
    click_control(cx, Role::Switch, "Bluetooth power");
    focused(cx, Role::Switch, "Bluetooth power");
    assert_eq!(radio.asked(), [Asked::Power(false)]);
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
    assert!(radio.asked().is_empty());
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
    click_control(cx, Role::Button, "Connect to Studio Headphones");
    focused(cx, Role::Button, "Studio Headphones");
    assert!(description(cx, Role::Button, "Studio Headphones").contains("Connected"));
    click_control(cx, Role::Button, "Disconnect Studio Headphones");
    focused(cx, Role::Button, "Studio Headphones");
    click_control(cx, Role::Button, "Forget Studio Headphones");
    focused(cx, Role::Button, "Refresh");
    assert_eq!(
        radio.asked(),
        [
            Asked::Call(DeviceCall::Connect, HEADPHONES.into()),
            Asked::Call(DeviceCall::Disconnect, HEADPHONES.into()),
            Asked::Remove(HEADPHONES.into())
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
    let pair = Asked::Call(DeviceCall::Pair, MOUSE.into());
    radio.bluez.fail(pair.clone(), Fault::Rejected);
    keypress(cx, "space");
    click_control(cx, Role::Button, "Error details");
    visible(cx, Role::Alert, "Bluetooth pairing was rejected or timed out.");
    keypress(cx, "escape");
    let connect = Asked::Call(DeviceCall::Connect, MOUSE.into());
    radio.bluez.fail(connect.clone(), Fault::Unreachable);
    click_control(cx, Role::Button, "Pair with Desk Mouse");
    focused(cx, Role::Button, "Desk Mouse");
    fits(cx, &scroll, "Device actions");
    visible(cx, Role::Button, "Connect to Desk Mouse");
    assert!(assert_window_tree(cx).find(Role::Button, "Error details").is_none());
    let register = Asked::RegisterAgent(MOUSE.into());
    assert_eq!(
        radio.asked(),
        [
            register.clone(),
            pair.clone(),
            Asked::UnregisterAgent,
            register,
            pair,
            Asked::Trust(MOUSE.into()),
            connect,
            Asked::UnregisterAgent
        ]
    );
}

#[gpui::test]
fn actions_recheck_the_adapter_and_device_before_writing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, radio, cx) = open(cx, &dir, |_| {});
    let changed = "Bluetooth changed. Choose Refresh and try again.";
    radio.change(|adapter, _| adapter.address = "02:00:00:00:00:03".into());
    click_control(cx, Role::Switch, "Bluetooth power");
    visible(cx, Role::Status, changed);
    assert!(radio.asked().is_empty());
    click_control(cx, Role::Button, "Studio Headphones");
    radio.change(|_, devices| devices[0].name = "Other".into());
    click_control(cx, Role::Button, "Connect to Studio Headphones");
    visible(cx, Role::Status, changed);
    assert!(radio.asked().is_empty());
    visible(cx, Role::Button, "Forget Other");
    radio.change(|_, devices| devices[0].address = "02:00:00:00:00:16".into());
    click_control(cx, Role::Button, "Forget Other");
    assert!(radio.asked().is_empty());
    click_control(cx, Role::Button, "Desk Mouse");
    radio.change(|_, devices| devices[1].paired = true);
    click_control(cx, Role::Button, "Pair with Desk Mouse");
    assert!(radio.asked().is_empty());
    visible(cx, Role::Button, "Connect to Desk Mouse");
    radio.change(|adapter, _| adapter.powered = false);
    click_control(cx, Role::Button, "Connect to Desk Mouse");
    assert!(radio.asked().is_empty());
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Connect to Desk Mouse")
            .is_none()
    );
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
            d.battery_percent = Some(battery);
            d.signal_dbm = Some(-64);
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
    assert!(radio.asked().is_empty());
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
    assert!(radio.asked().is_empty());
    keypress(cx, "escape");
    focused(cx, Role::Button, "Office Headphones");
}

#[gpui::test]
fn pointer_refresh_follows_a_reordered_device_and_drops_a_replaced_one(cx: &mut TestAppContext) {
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
    assert!(radio.asked().is_empty());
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
    radio.change(|_, devices| devices[0].address = "02:00:00:00:00:13".into());
    keypress(cx, "f5");
    cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    focused(cx, Role::Button, "Refresh");
    assert!(radio.asked().is_empty());
    click_control(cx, Role::Button, "Studio Headphones");
    click_control(cx, Role::Button, "Forget Studio Headphones");
    assert_eq!(radio.asked(), [Asked::Remove("02:00:00:00:00:13".into())]);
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
        state.finish_refresh(Begun::read(|| reading(radio.fetch())));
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
    assert!(radio.asked().is_empty(), "{label} was sent");
}

#[gpui::test]
fn a_refresh_between_frames_cannot_turn_a_scan_press_into_stop(cx: &mut TestAppContext) {
    release_after_refresh(cx, Role::Button, "Scan", |adapter| adapter.scanning = true);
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
    radio.change(|adapter, _| adapter.scanning = true);
    keypress(cx, "f5");
    visible(cx, Role::Button, "Stop scan");
    cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert!(radio.asked().is_empty());
    click_control(cx, Role::Button, "Stop scan");
    visible(cx, Role::Button, "Error details");
    assert!(radio.asked().is_empty());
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
    assert!(radio.asked().is_empty());
    assert!(assert_window_tree(cx).find(Role::Button, "Studio Headphones").is_none());
    click_control(cx, Role::Switch, "Bluetooth power");
    assert_eq!(radio.asked(), [Asked::Power(true)]);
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
            devices[1].battery_percent = Some(100);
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
    assert!(radio.asked().is_empty());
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
        radio.asked(),
        [
            Asked::Call(DeviceCall::Connect, HEADPHONES.into()),
            Asked::Call(DeviceCall::Connect, MOUSE.into())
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
    assert!(radio.asked().is_empty());
}

#[test]
fn a_short_window_opens_on_controls_and_the_first_device_before_adapter_details() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (view, radio, cx) = open(&mut app, &dir, |radio| {
        radio.change(|adapter, devices| {
            adapter.name = "Studio Workshop and Conference Room Adapter".into();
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
    assert!(radio.asked().is_empty());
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
    assert!(radio.asked().is_empty());
}

#[gpui::test]
fn the_page_holds_its_scan_until_it_is_stopped_left_powered_off_or_over(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, radio, cx) = open(cx, &dir, |_| {});
    let scan = |cx: &mut VisualTestContext| {
        click_control(cx, Role::Button, "Scan");
        visible(cx, Role::Button, "Stop scan");
        assert_eq!(radio.asked(), [Asked::StartDiscovery]);
    };
    scan(cx);
    keypress(cx, "f5");
    radio.tell(cx);
    assert!(radio.asked().is_empty());
    click_control(cx, Role::Button, "Stop scan");
    focused(cx, Role::Button, "Scan");
    assert_eq!(radio.asked(), [Asked::StopDiscovery]);

    scan(cx);
    click_control(cx, Role::Tab, "Sound");
    assert_eq!(radio.asked(), [Asked::StopDiscovery]);
    click_control(cx, Role::Tab, "Bluetooth");

    scan(cx);
    click_control(cx, Role::Switch, "Bluetooth power");
    assert_eq!(radio.asked(), [Asked::Power(false), Asked::StopDiscovery]);
    click_control(cx, Role::Switch, "Bluetooth power");
    assert_eq!(radio.asked(), [Asked::Power(true)]);

    scan(cx);
    cx.executor().advance_clock(SCAN_LIMIT / 2);
    cx.run_until_parked();
    click_control(cx, Role::Button, "Stop scan");
    assert_eq!(radio.asked(), [Asked::StopDiscovery]);
    scan(cx);
    cx.executor().advance_clock(SCAN_LIMIT / 4 * 3);
    cx.run_until_parked();
    assert!(radio.asked().is_empty());
    cx.executor().advance_clock(SCAN_LIMIT / 4);
    cx.run_until_parked();
    assert_eq!(radio.asked(), [Asked::StopDiscovery]);
    visible(cx, Role::Button, "Scan");
    assert_eq!(
        cx.read(|cx| view.read(cx).pages.bluetooth.state.footer_status()),
        "Bluetooth on · Ready"
    );
}

#[gpui::test]
fn the_end_of_the_pages_scan_keeps_an_error_and_the_open_row(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, radio, cx) = open(cx, &dir, |_| {});
    click_control(cx, Role::Button, "Scan");
    click_control(cx, Role::Button, "Desk Mouse");
    radio
        .bluez
        .fail(Asked::Call(DeviceCall::Pair, MOUSE.into()), Fault::Rejected);
    click_control(cx, Role::Button, "Pair with Desk Mouse");
    let said = "Bluetooth pairing was rejected or timed out.";
    visible(cx, Role::Status, said);
    radio.asked();
    cx.executor().advance_clock(SCAN_LIMIT);
    cx.run_until_parked();
    assert_eq!(radio.asked(), [Asked::StopDiscovery]);
    visible(cx, Role::Button, "Scan");
    visible(cx, Role::Status, said);
    focused(cx, Role::Button, "Pair with Desk Mouse");
}

#[gpui::test]
fn a_late_reading_is_not_shown_and_the_page_reads_again(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, radio, cx) = open(cx, &dir, |_| {});
    let late = Begun::read(|| reading(radio.fetch()));
    click_control(cx, Role::Switch, "Bluetooth power");
    radio.change(|adapter, _| adapter.name = "Renamed".into());
    view.update(cx, |settings, cx| settings.sync_bluetooth(late, cx));
    cx.run_until_parked();
    let power = assert_window_tree(cx)
        .find(Role::Switch, "Bluetooth power")
        .unwrap()
        .toggled;
    assert_eq!(power, Some(gpui::Toggled::False));
    assert!(description(cx, Role::Switch, "Bluetooth power").contains("Renamed"));
}

#[gpui::test]
fn only_the_pages_own_scan_is_stopped_and_the_page_says_when_another_goes_on(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, radio, cx) = open(cx, &dir, |_| {});
    let status = |cx: &VisualTestContext| cx.read(|cx| view.read(cx).pages.bluetooth.state.footer_status());
    radio.change(|adapter, _| adapter.scanning = true);
    radio.tell(cx);
    click_control(cx, Role::Button, "Stop scan");
    let others = "Another program is scanning. Only that program can stop its scan.";
    visible(cx, Role::Status, others);
    assert!(radio.asked().is_empty());
    radio.change(|adapter, _| adapter.scanning = false);
    radio.tell(cx);
    click_control(cx, Role::Button, "Scan");
    assert!(assert_window_tree(cx).find(Role::Status, others).is_none());
    assert_eq!(radio.asked(), [Asked::StartDiscovery]);
    radio.change(|adapter, _| adapter.scanning = false);
    radio.change(|adapter, _| adapter.scanning = true);
    click_control(cx, Role::Button, "Stop scan");
    assert_eq!(radio.asked(), [Asked::StopDiscovery]);
    assert_eq!(status(cx), "Another program is still scanning.");
    visible(cx, Role::Button, "Stop scan");
}

#[gpui::test]
fn losing_the_adapter_while_a_device_pairs_shows_no_adapter_with_the_reason_and_refresh_works(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, radio, cx) = open(cx, &dir, |_| {});
    let before = radio.fetch().unwrap();
    click_control(cx, Role::Button, "Scan");
    click_control(cx, Role::Button, "Desk Mouse");
    radio.bluez.never_answer(DeviceCall::Pair);
    radio
        .bluez
        .after(Duration::from_secs(3), |radio| *radio = bluetooth::Radio::default());
    click_control(cx, Role::Button, "Pair with Desk Mouse");
    assert!(radio.bluez.waited() < Duration::from_secs(4));
    assert_eq!(
        radio.asked(),
        [
            Asked::StartDiscovery,
            Asked::RegisterAgent(MOUSE.into()),
            Asked::Call(DeviceCall::Pair, MOUSE.into()),
            Asked::GiveUp(DeviceCall::Pair, MOUSE.into()),
            Asked::UnregisterAgent,
            Asked::StopDiscovery
        ]
    );
    visible(cx, Role::Status, "The Bluetooth adapter was removed.");
    assert_eq!(
        description(cx, Role::Group, "No Bluetooth adapter"),
        "Connect an adapter to use Bluetooth."
    );
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Switch, "Bluetooth power").is_none());
    assert!(!tree.find(Role::Button, "Refresh").unwrap().disabled);
    focused(cx, Role::Button, "Refresh");
    radio.bluez.show(before);
    radio.tell(cx);
    visible(cx, Role::Button, "Scan");
    keypress(cx, "enter");
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "The Bluetooth adapter was removed.")
            .is_none()
    );
    click_control(cx, Role::Button, "Desk Mouse");
    click_control(cx, Role::Button, "Pair with Desk Mouse");
    assert!(description(cx, Role::Button, "Desk Mouse").contains("Connected"));
}

#[gpui::test]
fn the_open_page_follows_a_change_made_elsewhere_and_keeps_the_open_device_focused(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, radio, cx) = open(cx, &dir, |_| {});
    click_control(cx, Role::Button, "Studio Headphones");
    keypress(cx, "tab");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Forget Studio Headphones");
    radio.change(|_, devices| devices[0].battery_percent = Some(40));
    radio.tell(cx);
    focused(cx, Role::Button, "Forget Studio Headphones");
    assert!(description(cx, Role::Button, "Studio Headphones").contains("40%"));
    radio.change(|_, devices| devices[0].connected = true);
    radio.tell(cx);
    focused(cx, Role::Button, "Studio Headphones");
    visible(cx, Role::Button, "Disconnect Studio Headphones");
    radio.change(|_, devices| devices[1].paired = true);
    radio.tell(cx);
    focused(cx, Role::Button, "Studio Headphones");
    visible(cx, Role::Button, "Disconnect Studio Headphones");
    assert!(description(cx, Role::Button, "Desk Mouse").contains("Paired"));
    radio.change(|adapter, _| adapter.powered = false);
    radio.tell(cx);
    assert_eq!(
        assert_window_tree(cx)
            .find(Role::Switch, "Bluetooth power")
            .unwrap()
            .toggled,
        Some(gpui::Toggled::False)
    );
    radio.bluez.stop(Some(Fault::NoService));
    radio.tell(cx);
    visible(cx, Role::Group, "Bluetooth unavailable");
    radio.bluez.stop(None);
    radio.tell(cx);
    visible(cx, Role::Switch, "Bluetooth power");
    assert!(radio.asked().is_empty());
}

#[gpui::test]
fn devices_found_during_a_scan_go_below_and_a_moving_signal_changes_nothing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, radio, cx) = open(cx, &dir, |_| {});
    click_control(cx, Role::Button, "Scan");
    click_control(cx, Role::Button, "Desk Mouse");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Pair with Desk Mouse");
    let top = |cx: &mut VisualTestContext, name: &str| {
        let tree = assert_window_tree(cx);
        tree.find(Role::Button, name).unwrap().bounds.unwrap().y0
    };
    let place = top(cx, "Desk Mouse");
    radio.change(|_, devices| {
        let mut found = devices[1].clone();
        found.address = "02:00:00:00:00:12".into();
        found.name = "A Speaker".into();
        found.signal_dbm = Some(-20);
        devices.insert(0, found);
    });
    radio.tell(cx);
    assert_eq!(top(cx, "Desk Mouse"), place);
    assert!(top(cx, "A Speaker") > place);
    focused(cx, Role::Button, "Pair with Desk Mouse");
    let notified = std::rc::Rc::new(std::cell::Cell::new(0));
    let count = notified.clone();
    let _watching = cx.update(|_, cx| cx.observe(&view, move |_, _| count.set(count.get() + 1)));
    for signal in -90..-60 {
        radio.change(|_, devices| {
            devices.reverse();
            devices[0].signal_dbm = Some(signal);
        });
        radio.tell(cx);
    }
    assert_eq!(notified.get(), 0);
    assert_eq!(top(cx, "Desk Mouse"), place);
    focused(cx, Role::Button, "Pair with Desk Mouse");
    radio.change(|_, devices| devices[0].battery_percent = Some(60));
    radio.tell(cx);
    assert!(notified.get() > 0);
}

#[gpui::test]
fn the_page_follows_bluez_only_while_it_is_open_and_reads_again_on_return(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, radio, cx) = open(cx, &dir, |_| {});
    assert!(radio.is_followed());
    click_control(cx, Role::Tab, "Sound");
    assert!(!radio.is_followed());
    radio.change(|_, devices| devices[0].connected = true);
    click_control(cx, Role::Tab, "Bluetooth");
    assert!(radio.is_followed());
    assert!(description(cx, Role::Button, "Studio Headphones").contains("Connected"));
}

#[gpui::test]
fn a_change_made_elsewhere_during_the_pages_own_is_read_again_after_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, radio, cx) = open(cx, &dir, |_| {});
    click_control(cx, Role::Button, "Studio Headphones");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Connect to Studio Headphones");
    let mut late = radio.fetch().unwrap();
    late.devices[0].connected = true;
    *radio.late.lock().unwrap() = Some(late);
    radio.change(|_, devices| devices[1].battery_percent = Some(15));
    let elsewhere = reading(radio.fetch());
    cx.update(|window, cx| {
        window.dispatch_keystroke(gpui::Keystroke::parse("space").unwrap(), cx);
        view.update(cx, |settings, cx| {
            settings.sync_bluetooth(Begun::read(|| elsewhere), cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(radio.asked(), [Asked::Call(DeviceCall::Connect, HEADPHONES.into())]);
    assert!(description(cx, Role::Button, "Studio Headphones").contains("Connected"));
    assert!(description(cx, Role::Button, "Desk Mouse").contains("15%"));
}

#[gpui::test]
fn a_device_that_drops_right_after_the_page_connects_it_is_shown_as_it_was_last_told(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, radio, cx) = open(cx, &dir, |_| {});
    radio.tell(cx);
    click_control(cx, Role::Button, "Studio Headphones");
    click_control(cx, Role::Button, "Connect to Studio Headphones");
    visible(cx, Role::Button, "Disconnect Studio Headphones");
    radio.change(|_, devices| devices[0].connected = false);
    radio.tell(cx);
    visible(cx, Role::Button, "Connect to Studio Headphones");
}

#[gpui::test]
fn a_failed_change_keeps_its_error_through_a_change_made_elsewhere(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, radio, cx) = open(cx, &dir, |_| {});
    click_control(cx, Role::Button, "Studio Headphones");
    let connect = Asked::Call(DeviceCall::Connect, HEADPHONES.into());
    radio.bluez.fail(connect, Fault::Unreachable);
    click_control(cx, Role::Button, "Connect to Studio Headphones");
    let said = "Could not reach this Bluetooth device. Make sure it is powered on and nearby.";
    visible(cx, Role::Status, said);
    radio.change(|_, devices| devices[1].battery_percent = Some(15));
    radio.tell(cx);
    visible(cx, Role::Status, said);
    visible(cx, Role::Button, "Connect to Studio Headphones");
    click_control(cx, Role::Button, "Connect to Studio Headphones");
    assert!(assert_window_tree(cx).find(Role::Status, said).is_none());
}

#[gpui::test]
fn an_empty_scan_says_so_once_in_each_layout(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, radio, cx) = open(cx, &dir, |radio| {
        radio.change(|adapter, devices| {
            adapter.scanning = true;
            devices.clear();
        });
    });
    visible(cx, Role::Status, "No devices found yet.");
    assert_eq!(
        cx.read(|cx| view.read(cx).pages.bluetooth.state.footer_status()),
        "Scanning for nearby devices…"
    );
    resize(cx, 213., 133.);
    visible(cx, Role::Status, "No devices found yet.");
    visible(cx, Role::Status, "Scanning…");
    assert!(radio.asked().is_empty());
}

#[test]
fn scanning_leaves_the_first_result_in_view_on_a_short_screen() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (view, radio, cx) = open(&mut app, &dir, |radio| {
        radio.change(|adapter, _| adapter.scanning = true);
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
    assert!(radio.asked().is_empty());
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
    assert!(radio.asked().is_empty());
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
    assert!(radio.asked().is_empty());
}
