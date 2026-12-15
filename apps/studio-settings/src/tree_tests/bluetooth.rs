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
        })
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
