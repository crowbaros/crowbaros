use super::compact::{focused, resize, visible};
use super::tests::{click_control, fake_backends, keypress};
use crate::Settings;
use crate::latest::Begun;
use crate::network::NetworkBackend;
use async_channel::Sender;
use crowbar_actions::ActionError;
use crowbar_actions::network::{
    self, LinkState, NetworkConnectArgs, NetworkDisconnectArgs, NetworkForgetArgs, NetworkName, NetworkPort,
    NetworkScanArgs, NetworkSnapshot, NoPassphrasePrompt, Reading, WifiNetwork, WifiSecurity, WifiState, WifiStation,
};
use crowbar_ipc::secret::Secret;
use crowbar_ui::{assert_window_tree, bind_text_input_keys, capture_window_tree};
use gpui::{Entity, Role, TestAppContext, VisualTestContext, px};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
enum Request {
    Scan(String),
    Connect(String, bool),
    Disconnect(String),
    Forget(String),
}

struct Interfaces {
    snapshot: Mutex<NetworkSnapshot>,
    requests: Mutex<Vec<Request>>,
    outcome: Mutex<Option<Result<NetworkSnapshot, String>>>,
    late: Mutex<Option<NetworkSnapshot>>,
    changes: Mutex<Option<Sender<Begun<NetworkSnapshot>>>>,
    reads: Mutex<Vec<&'static str>>,
    clock: Mutex<Instant>,
    /// What becomes of a join under way at the next wait.
    joining: Mutex<Option<fn(&mut WifiStation)>>,
}

fn station(snapshot: &mut NetworkSnapshot) -> &mut WifiStation {
    let WifiState::Available(station) = &mut snapshot.wifi else {
        unreachable!()
    };
    station
}

fn use_network(station: &mut WifiStation, name: Option<&NetworkName>) {
    station.connected_ssid = name.map(|name| name.ssid.clone());
    for net in &mut station.networks {
        net.connected = name == Some(&net.name());
        net.joining = false;
        net.known |= net.connected;
    }
}

impl Interfaces {
    fn record(&self, request: Request, effect: impl FnOnce(&mut WifiStation)) -> Result<(), ActionError> {
        self.requests.lock().unwrap().push(request);
        match self.outcome.lock().unwrap().take() {
            Some(result) => *self.snapshot.lock().unwrap() = result.map_err(ActionError::io)?,
            None => self.update(effect),
        }
        Ok(())
    }

    fn update(&self, change: impl FnOnce(&mut WifiStation)) {
        change(station(&mut self.snapshot.lock().unwrap()));
    }

    fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }

    fn change(&self, cx: &mut VisualTestContext, change: impl FnOnce(&mut WifiStation)) {
        self.update(change);
        let changes = self.changes.lock().unwrap().clone().expect("the page follows changes");
        let reading = Begun::read(|| self.snapshot.lock().unwrap().clone());
        changes.try_send(reading).unwrap();
        cx.run_until_parked();
    }
}

struct Port<'a>(&'a Interfaces);

impl NetworkPort for Port<'_> {
    fn read(&self) -> Reading {
        let NetworkSnapshot { ethernet, wifi } = self.0.snapshot.lock().unwrap().clone();
        let wifi = match wifi {
            WifiState::Available(station) => Ok(station),
            WifiState::Unavailable { reason } => Err(ActionError::unavailable(reason)),
        };
        let saved = wifi.clone().map(|station| {
            let known = station.networks.iter().filter(|net| net.known);
            known.map(WifiNetwork::name).collect()
        });
        Reading { ethernet, wifi, saved }
    }

    fn power(&self, _: &str, on: bool) -> Result<(), ActionError> {
        self.0.update(|station| station.powered = on);
        Ok(())
    }

    fn scan(&self, adapter: &str) -> Result<(), ActionError> {
        self.0.record(Request::Scan(adapter.to_owned()), |_| {})
    }

    fn connect(&self, _: &str, name: &NetworkName, passphrase: Option<Secret>) -> Result<(), ActionError> {
        self.0
            .record(Request::Connect(name.ssid.clone(), passphrase.is_some()), |station| {
                use_network(station, Some(name));
            })
    }

    fn disconnect(&self, adapter: &str) -> Result<(), ActionError> {
        self.0.record(Request::Disconnect(adapter.to_owned()), |station| {
            use_network(station, None);
        })
    }

    fn forget(&self, name: &NetworkName) -> Result<(), ActionError> {
        self.0.record(Request::Forget(name.ssid.clone()), |station| {
            for net in station.networks.iter_mut().filter(|net| net.name() == *name) {
                net.known = false;
            }
        })
    }

    fn pause(&self, time: Duration) {
        *self.0.clock.lock().unwrap() += time;
        if let Some(end) = self.0.joining.lock().unwrap().take() {
            self.0.update(end);
        }
    }

    fn now(&self) -> Instant {
        *self.0.clock.lock().unwrap()
    }
}

impl NetworkBackend for Interfaces {
    fn fetch(&self) -> NetworkSnapshot {
        self.reads.lock().unwrap().push("read");
        self.snapshot.lock().unwrap().clone()
    }

    fn scan(&self, args: &NetworkScanArgs) -> Result<NetworkSnapshot, ActionError> {
        network::scan_with(args, &Port(self))
    }

    fn connect(&self, args: &NetworkConnectArgs, passphrase: Option<Secret>) -> Result<NetworkSnapshot, ActionError> {
        let result = network::connect_with(args, passphrase, &NoPassphrasePrompt, &Port(self));
        if let Some(late) = self.late.lock().unwrap().take() {
            *self.snapshot.lock().unwrap() = late.clone();
            let changes = self.changes.lock().unwrap().clone().expect("the page follows changes");
            changes.try_send(Begun::read(|| late)).unwrap();
        }
        result
    }

    fn disconnect(&self, args: &NetworkDisconnectArgs) -> Result<NetworkSnapshot, ActionError> {
        network::disconnect_with(args, &Port(self))
    }

    fn forget(&self, args: &NetworkForgetArgs, shown: &WifiNetwork) -> Result<NetworkSnapshot, ActionError> {
        network::forget_with(args, Some(shown), &Port(self))
    }

    fn follow(&self, changes: &Sender<Begun<NetworkSnapshot>>) {
        let mut held = self.changes.lock().unwrap();
        if held.is_none() {
            self.reads.lock().unwrap().push("follow");
            *held = Some(changes.clone());
        }
    }
}

fn open<'a>(
    app: &'a mut TestAppContext,
    dir: &tempfile::TempDir,
    setup: impl FnOnce(&mut NetworkSnapshot),
) -> (Entity<Settings>, Arc<Interfaces>, &'a mut VisualTestContext) {
    let (paths, mut backends) = fake_backends(dir);
    let mut snapshot = backends.network.fetch();
    setup(&mut snapshot);
    let interfaces = Arc::new(Interfaces {
        snapshot: Mutex::new(snapshot),
        requests: Mutex::new(Vec::new()),
        outcome: Mutex::new(None),
        late: Mutex::new(None),
        changes: Mutex::new(None),
        reads: Mutex::new(Vec::new()),
        clock: Mutex::new(Instant::now()),
        joining: Mutex::new(None),
    });
    backends.network = interfaces.clone();
    app.update(crate::bind_settings_keys);
    app.update(bind_text_input_keys);
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Tab, "Network");
    (view, interfaces, cx)
}

fn description(cx: &mut VisualTestContext, role: Role, name: &str) -> String {
    let report = assert_window_tree(cx);
    let control = report.find(role, name).unwrap_or_else(|| panic!("missing {name}"));
    let tree = capture_window_tree(cx).unwrap();
    let (_, node) = tree.nodes.iter().find(|(id, _)| *id == control.id).unwrap();
    node.description().unwrap().to_owned()
}

#[test]
fn connected_ethernet_comes_first_and_long_addresses_wrap() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let ipv6 = "2001:db8:ffff:ffff:ffff:ffff:ffff:ffff/64";
    let (view, _, cx) = open(&mut app, &dir, |snapshot| {
        snapshot.wifi = WifiState::Unavailable {
            reason: "No Wi-Fi adapter detected on this machine.".into(),
        };
        let mut other = snapshot.ethernet[0].clone();
        other.name = "enp0s31f6".into();
        other.state = LinkState::Down;
        other.addresses.clear();
        other.mac = None;
        snapshot.ethernet[0].addresses.push(ipv6.into());
        snapshot.ethernet.insert(0, other);
    });
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for (width, height) in [
        (209., 129.),
        (213., 133.),
        (284., 160.),
        (355., 230.),
        (356., 230.),
        (456., 330.),
        (640., 400.),
        (704., 480.),
        (980., 720.),
    ] {
        resize(cx, width, height);
        keypress(cx, "home");
        let area = scroll.bounds();
        let first = cx.debug_bounds("Ethernet connected").expect("connection state");
        let address = cx.debug_bounds("192.0.2.10/24").expect("first address");
        assert!(
            first.top() >= area.top() && address.bottom() <= area.bottom(),
            "{width}: {first:?} {address:?} in {area:?}"
        );
        for name in [
            "eth0",
            "192.0.2.10/24",
            ipv6,
            "MAC 02:00:00:00:00:01",
            "enp0s31f6",
            "Wi-Fi unavailable",
        ] {
            let bounds = cx.debug_bounds(name).unwrap_or_else(|| panic!("missing {name}"));
            assert!(bounds.top() >= first.top(), "{name} before active link");
            assert!(
                bounds.left() >= area.left() && bounds.right() <= area.right() - px(16.),
                "{name} at {width}: {bounds:?} in {area:?}"
            );
        }
        if width < 284. {
            assert!(cx.debug_bounds(ipv6).unwrap().size.height >= px(32.));
            visible(cx, Role::Status, "Wi-Fi unavailable");
            super::device_pages::compact_status_fits(cx, "Ethernet connected · Wi-Fi unavailable");
        }
    }
    let tree = assert_window_tree(cx);
    let description = description(cx, Role::Group, "Ethernet connected");
    for detail in ["eth0", "192.0.2.10/24", ipv6, "MAC 02:00:00:00:00:01"] {
        assert!(description.contains(detail));
    }
    assert!(tree.find(Role::Group, "Ethernet disconnected").is_some());
}

#[gpui::test]
fn wifi_leads_when_the_only_wired_link_is_down(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, |snapshot| {
        snapshot.ethernet[0].state = LinkState::Down;
        snapshot.ethernet[0].addresses.clear();
    });
    resize(cx, 213., 133.);
    visible(cx, Role::Group, "Wi-Fi connected");
    assert!(
        cx.debug_bounds("Wi-Fi connected").unwrap().top() < cx.debug_bounds("Ethernet disconnected").unwrap().top()
    );
    let connection = description(cx, Role::Group, "Wi-Fi connected");
    for item in ["StudioNet", "wlan0", "192.0.2.20/24"] {
        assert!(connection.contains(item));
    }
    {
        let mut snapshot = interfaces.snapshot.lock().unwrap();
        snapshot.wifi = WifiState::Unavailable {
            reason: "Wi-Fi service (iwd) is not running.".into(),
        };
        snapshot.ethernet.clear();
    }
    keypress(cx, "f5");
    let tree = assert_window_tree(cx);
    assert!(description(cx, Role::Group, "Wi-Fi unavailable").contains("iwd"));
    assert!(tree.find(Role::Status, "No Ethernet adapter").is_some());
    assert!(tree.find(Role::Status, "Not connected").is_some());
    assert!(tree.find(Role::Button, "Scan").is_none());
}

fn saved_and_open(snapshot: &mut NetworkSnapshot) {
    let networks = &mut station(snapshot).networks;
    let saved = WifiNetwork {
        ssid: "Library".into(),
        known: true,
        ..networks[1].clone()
    };
    let open = WifiNetwork {
        ssid: "Visitor".into(),
        security: WifiSecurity::Open,
        signal_dbm: None,
        ..networks[1].clone()
    };
    networks.extend([saved, open]);
}

#[gpui::test]
fn tab_reaches_scan_each_network_and_only_the_open_actions(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, saved_and_open);
    resize(cx, 213., 133.);
    keypress(cx, "tab");
    focused(cx, Role::Button, "Full screen");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Scan");
    keypress(cx, "space");
    assert_eq!(interfaces.requests(), [Request::Scan("wlan0".into())]);
    keypress(cx, "tab");
    focused(cx, Role::Button, "StudioNet");
    assert_eq!(
        description(cx, Role::Button, "StudioNet"),
        "Current · WPA · -48 dBm · Excellent"
    );
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Disconnect Wi-Fi").is_none());
    assert!(tree.find(Role::Button, "Connect to CoffeeShop").is_none());
    assert!(tree.find(Role::Button, "Forget Library").is_none());
    keypress(cx, "enter");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Disconnect StudioNet");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Forget StudioNet");
    keypress(cx, "escape");
    focused(cx, Role::Button, "StudioNet");
    assert!(assert_window_tree(cx).find(Role::Button, "Forget StudioNet").is_none());
    for (name, details) in [
        ("CoffeeShop", "Available · WPA · -62 dBm · Good"),
        ("Library", "Saved · WPA · -62 dBm · Good"),
        ("Visitor", "Available · Open · Signal unknown"),
    ] {
        keypress(cx, "tab");
        focused(cx, Role::Button, name);
        assert_eq!(description(cx, Role::Button, name), details);
    }
    keypress(cx, "space");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Connect to Visitor");
    keypress(cx, "enter");
    assert_eq!(
        interfaces.requests(),
        [Request::Scan("wlan0".into()), Request::Connect("Visitor".into(), false)]
    );
    assert!(
        assert_window_tree(cx)
            .find(Role::PasswordInput, "Wi-Fi passphrase")
            .is_none()
    );
}

#[gpui::test]
fn opening_another_network_hides_the_previous_actions_and_acts_on_the_selected_one(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, saved_and_open);
    click_control(cx, Role::Button, "StudioNet");
    visible(cx, Role::Button, "Disconnect StudioNet");
    click_control(cx, Role::Button, "Library");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Disconnect StudioNet").is_none());
    assert!(tree.find(Role::Button, "Forget StudioNet").is_none());
    click_control(cx, Role::Button, "Connect to Library");
    assert!(
        assert_window_tree(cx)
            .find(Role::PasswordInput, "Wi-Fi passphrase")
            .is_none()
    );
    click_control(cx, Role::Button, "Disconnect Library");
    click_control(cx, Role::Button, "Forget Library");
    assert_eq!(
        interfaces.requests(),
        [
            Request::Connect("Library".into(), false),
            Request::Disconnect("wlan0".into()),
            Request::Forget("Library".into()),
        ]
    );
}

#[gpui::test]
fn an_empty_list_distinguishes_scanning_off_and_ready(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, |snapshot| {
        let station = station(snapshot);
        station.networks.clear();
        station.connected_ssid = None;
        station.scanning = true;
    });
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Scanning…").unwrap().disabled);
    assert!(
        tree.find(Role::Status, "No networks found. Choose Scan to look again.")
            .is_none()
    );
    interfaces.update(|st| {
        st.scanning = false;
        st.powered = false;
    });
    keypress(cx, "f5");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Group, "Wi-Fi off").is_some());
    assert!(tree.find(Role::Button, "Scan").is_none());
    interfaces.update(|st| st.powered = true);
    keypress(cx, "f5");
    visible(cx, Role::Status, "No networks found. Choose Scan to look again.");
    visible(cx, Role::Button, "Scan");
    assert!(interfaces.requests().is_empty());
}

#[gpui::test]
fn the_connection_prompt_keeps_the_network_name_but_omits_the_passphrase(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, _, cx) = open(cx, &dir, |_| {});
    resize(cx, 1000., 900.);
    click_control(cx, Role::Button, "CoffeeShop");
    click_control(cx, Role::Button, "Connect to CoffeeShop");
    let ready = assert_window_tree(cx);
    ready.assert_visible(Role::Group, "Connect to CoffeeShop");
    ready.assert_visible(Role::Status, "Enter the passphrase for CoffeeShop.");
    assert!(ready.assert_visible(Role::PasswordInput, "Wi-Fi passphrase").focused);
    assert!(
        ready
            .assert_visible(Role::Button, "Submit passphrase for CoffeeShop")
            .disabled
    );
    cx.simulate_input("example only");
    for shown in [false, true] {
        let current = assert_window_tree(cx);
        let show = current.assert_visible(Role::Button, "Show passphrase");
        assert_eq!(show.toggled, Some(shown.into()));
        assert!(
            !current
                .assert_visible(Role::Button, "Submit passphrase for CoffeeShop")
                .disabled
        );
        crowbar_ui::assert_window_omits(cx, "example only");
        show.click(cx);
    }
    assert_window_tree(cx).assert_visible(Role::Button, "Cancel").click(cx);
    assert!(
        assert_window_tree(cx)
            .find(Role::PasswordInput, "Wi-Fi passphrase")
            .is_none()
    );
    crowbar_ui::assert_window_omits(cx, "example only");
}

#[gpui::test]
fn the_keyboard_can_show_hide_cancel_and_submit_a_masked_connection(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, |_| {});
    resize(cx, 213., 133.);
    for attempt in 0..2 {
        click_control(cx, Role::Button, "Refresh");
        keypress(cx, "shift-tab");
        focused(cx, Role::Button, "CoffeeShop");
        keypress(cx, "space");
        keypress(cx, "tab");
        focused(cx, Role::Button, "Connect to CoffeeShop");
        keypress(cx, "enter");
        focused(cx, Role::PasswordInput, "Wi-Fi passphrase");
        let tree = assert_window_tree(cx);
        assert!(
            tree.find(Role::Button, "Submit passphrase for CoffeeShop")
                .unwrap()
                .disabled
        );
        assert_eq!(
            tree.find(Role::Button, "Show passphrase").unwrap().toggled,
            Some(gpui::Toggled::False)
        );
        cx.simulate_input("example only");
        keypress(cx, "tab");
        focused(cx, Role::Button, "Show passphrase");
        keypress(cx, "space");
        let tree = assert_window_tree(cx);
        assert_eq!(
            tree.find(Role::Button, "Show passphrase").unwrap().toggled,
            Some(gpui::Toggled::True)
        );
        assert!(
            tree.find(Role::PasswordInput, "Wi-Fi passphrase")
                .unwrap()
                .value
                .is_none()
        );
        keypress(cx, "enter");
        assert_eq!(
            assert_window_tree(cx)
                .find(Role::Button, "Show passphrase")
                .unwrap()
                .toggled,
            Some(gpui::Toggled::False)
        );
        keypress(cx, "tab");
        focused(cx, Role::Button, "Cancel");
        if attempt == 1 {
            keypress(cx, "tab");
            focused(cx, Role::Button, "Submit passphrase for CoffeeShop");
        }
        keypress(cx, "enter");
        focused(cx, Role::Button, "Scan");
        assert!(
            assert_window_tree(cx)
                .find(Role::PasswordInput, "Wi-Fi passphrase")
                .is_none()
        );
        assert_eq!(interfaces.requests().len(), attempt);
    }
    assert_eq!(interfaces.requests(), [Request::Connect("CoffeeShop".into(), true)]);
}

#[gpui::test]
fn a_failed_connection_keeps_the_network_available_for_retry(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, |_| {});
    *interfaces.outcome.lock().unwrap() = Some(Err("Check the passphrase.".into()));
    for attempt in 1..=2 {
        click_control(cx, Role::Button, "CoffeeShop");
        click_control(cx, Role::Button, "Connect to CoffeeShop");
        focused(cx, Role::PasswordInput, "Wi-Fi passphrase");
        assert!(
            assert_window_tree(cx)
                .find(Role::Button, "Submit passphrase for CoffeeShop")
                .unwrap()
                .disabled
        );
        cx.simulate_input("example only");
        keypress(cx, "enter");
        focused(cx, Role::Button, "Scan");
        assert_eq!(interfaces.requests().len(), attempt);
        if attempt == 1 {
            resize(cx, 213., 133.);
            click_control(cx, Role::Button, "Error details");
            visible(cx, Role::Alert, "Check the passphrase.");
            keypress(cx, "escape");
            resize(cx, 980., 720.);
        }
    }
    assert!(assert_window_tree(cx).find(Role::Button, "Error details").is_none());
    resize(cx, 213., 133.);
    visible(cx, Role::Status, "Connected");
    super::device_pages::compact_status_fits(cx, "Connected to CoffeeShop.");
}

#[test]
fn long_wireless_names_wrap_without_hiding_focused_controls_or_the_form() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let long = "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW";
    let (view, interfaces, cx) = open(&mut app, &dir, |snapshot| {
        station(snapshot).networks[1].ssid = long.into();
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
        click_control(cx, Role::Button, "Refresh");
        keypress(cx, "shift-tab");
        let area = scroll.bounds();
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        let control = |cx: &mut VisualTestContext, role, label: &str| {
            focused(cx, role, label);
            let bounds = assert_window_tree(cx).find(role, label).unwrap().bounds.unwrap();
            assert!(
                bounds.x0 >= f64::from(f32::from(area.left())) * scale
                    && bounds.x1 <= f64::from(f32::from(area.right() - px(16.))) * scale
                    && bounds.y0 >= f64::from(f32::from(area.top())) * scale
                    && bounds.y1 <= f64::from(f32::from(area.bottom())) * scale,
                "{width}: {label} at {bounds:?} in {area:?}"
            );
        };
        control(cx, Role::Button, long);
        if width <= 213. {
            assert!(cx.debug_bounds(long).unwrap().size.height > px(20.));
        }
        keypress(cx, "enter");
        keypress(cx, "tab");
        control(cx, Role::Button, &format!("Connect to {long}"));
        keypress(cx, "enter");
        control(cx, Role::PasswordInput, "Wi-Fi passphrase");
        cx.simulate_input("example only");
        for name in ["Show passphrase", "Cancel", &format!("Submit passphrase for {long}")] {
            keypress(cx, "tab");
            control(cx, Role::Button, name);
        }
        keypress(cx, "escape");
        control(cx, Role::Button, "Scan");
    }
    assert!(interfaces.requests().is_empty());
}

#[gpui::test]
fn refreshing_signal_strength_keeps_the_selected_network_through_a_reorder(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, saved_and_open);
    click_control(cx, Role::Button, "Library");
    interfaces.update(|st| {
        st.networks[2].signal_dbm = Some(-45);
        st.networks.swap(1, 2);
    });
    keypress(cx, "f5");
    focused(cx, Role::Button, "Refresh");
    assert_eq!(
        description(cx, Role::Button, "Library"),
        "Saved · WPA · -45 dBm · Excellent"
    );
    visible(cx, Role::Button, "Forget Library");
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Connect to CoffeeShop")
            .is_none()
    );
    interfaces.update(|st| {
        st.networks.remove(1);
    });
    keypress(cx, "f5");
    focused(cx, Role::Button, "Refresh");
    assert!(assert_window_tree(cx).find(Role::Button, "Forget Library").is_none());
    assert!(interfaces.requests().is_empty());
}

#[gpui::test]
fn an_open_prompt_survives_a_reorder_but_never_follows_another_network(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, |_| {});
    click_control(cx, Role::Button, "CoffeeShop");
    click_control(cx, Role::Button, "Connect to CoffeeShop");
    cx.simulate_input("example only");
    interfaces.update(|st| st.networks.reverse());
    keypress(cx, "f5");
    assert!(
        !assert_window_tree(cx)
            .find(Role::Button, "Submit passphrase for CoffeeShop")
            .unwrap()
            .disabled
    );
    interfaces.update(|st| st.networks[0].ssid = "Other".into());
    keypress(cx, "f5");
    focused(cx, Role::Button, "Refresh");
    assert!(
        assert_window_tree(cx)
            .find(Role::PasswordInput, "Wi-Fi passphrase")
            .is_none()
    );
    click_control(cx, Role::Button, "Other");
    click_control(cx, Role::Button, "Connect to Other");
    focused(cx, Role::PasswordInput, "Wi-Fi passphrase");
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Submit passphrase for Other")
            .unwrap()
            .disabled
    );
    assert!(interfaces.requests().is_empty());
}

#[gpui::test]
fn a_replaced_network_or_adapter_cannot_receive_a_stale_action(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, saved_and_open);
    click_control(cx, Role::Button, "CoffeeShop");
    click_control(cx, Role::Button, "Connect to CoffeeShop");
    cx.simulate_input("example only");
    interfaces.update(|st| st.networks[1].security = WifiSecurity::Open);
    keypress(cx, "enter");
    assert!(interfaces.requests().is_empty());
    keypress(cx, "f5");
    click_control(cx, Role::Button, "Library");
    interfaces.update(|st| st.networks[2].known = false);
    click_control(cx, Role::Button, "Forget Library");
    assert!(interfaces.requests().is_empty());
    interfaces.update(|st| st.networks[2].known = true);
    keypress(cx, "f5");
    let library = NetworkName::new("Library", WifiSecurity::Psk);
    interfaces.update(|st| use_network(st, Some(&library)));
    click_control(cx, Role::Button, "Forget Library");
    assert!(interfaces.requests().is_empty());
    let studio = NetworkName::new("StudioNet", WifiSecurity::Psk);
    interfaces.update(|st| use_network(st, Some(&studio)));
    keypress(cx, "f5");
    click_control(cx, Role::Button, "StudioNet");
    interfaces.update(|st| use_network(st, None));
    click_control(cx, Role::Button, "Disconnect StudioNet");
    assert!(interfaces.requests().is_empty());
    keypress(cx, "f5");
    interfaces.update(|st| st.adapter = "wlan1".into());
    click_control(cx, Role::Button, "Scan");
    assert!(interfaces.requests().is_empty());
}

#[gpui::test]
fn a_network_being_joined_can_be_disconnected(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, |snapshot| {
        saved_and_open(snapshot);
        let station = station(snapshot);
        use_network(station, None);
        station.networks[2].joining = true;
    });
    assert_eq!(
        description(cx, Role::Button, "Library"),
        "Connecting · WPA · -62 dBm · Good"
    );
    click_control(cx, Role::Button, "Library");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Connect to Library").is_none());
    click_control(cx, Role::Button, "Disconnect Library");
    assert_eq!(interfaces.requests(), [Request::Disconnect("wlan0".into())]);
    assert_eq!(description(cx, Role::Button, "Library"), "Saved · WPA · -62 dBm · Good");
}

#[gpui::test]
fn a_network_joined_elsewhere_is_named_while_it_is_joined(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, saved_and_open);
    click_control(cx, Role::Button, "StudioNet");
    click_control(cx, Role::Button, "Disconnect StudioNet");
    visible(cx, Role::Status, "Wi-Fi disconnected.");
    interfaces.change(cx, |station| station.networks[2].joining = true);
    visible(cx, Role::Group, "Connecting to Library…");
    visible(cx, Role::Status, "Connecting to Library…");
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "Wi-Fi disconnected.")
            .is_none()
    );
    resize(cx, 213., 133.);
    visible(cx, Role::Status, "Connecting…");
}

#[gpui::test]
fn choosing_a_network_that_is_being_joined_waits_for_it_and_shows_no_error(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, saved_and_open);
    for (index, name) in [(2, "Library"), (3, "Visitor")] {
        click_control(cx, Role::Button, name);
        interfaces.update(|station| {
            use_network(station, None);
            station.networks[index].joining = true;
        });
        *interfaces.joining.lock().unwrap() = Some(|station| {
            let name = station.joining().map(WifiNetwork::name);
            use_network(station, name.as_ref());
        });
        click_control(cx, Role::Button, &format!("Connect to {name}"));
        visible(cx, Role::Status, &format!("Connected to {name}."));
        assert!(description(cx, Role::Button, name).starts_with("Current"));
    }
    assert!(interfaces.requests().is_empty());
}

#[gpui::test]
fn a_form_closed_by_a_change_elsewhere_says_why_and_keeps_nothing_typed(cx: &mut TestAppContext) {
    type Change = fn(&mut WifiStation);
    let dir = tempfile::tempdir().unwrap();
    let (view, interfaces, cx) = open(cx, &dir, |_| {});
    let before = interfaces.snapshot.lock().unwrap().clone();
    for (change, status, notice) in [
        (
            (|st| drop(st.networks.remove(1))) as Change,
            "CoffeeShop is no longer available.",
            "Not in range",
        ),
        (
            |st| {
                let name = st.networks[1].name();
                use_network(st, Some(&name));
            },
            "Wi-Fi is already connected to CoffeeShop.",
            "Wi-Fi connected",
        ),
        (|st| st.powered = false, "Wi-Fi is off.", "Wi-Fi off"),
        (
            |st| st.adapter = "wlan1".into(),
            "The Wi-Fi adapter has changed. Choose the network again.",
            "Adapter changed",
        ),
    ] {
        click_control(cx, Role::Button, "CoffeeShop");
        click_control(cx, Role::Button, "Connect to CoffeeShop");
        cx.simulate_input("example only");
        interfaces.change(cx, change);
        assert!(
            assert_window_tree(cx)
                .find(Role::PasswordInput, "Wi-Fi passphrase")
                .is_none()
        );
        visible(cx, Role::Status, status);
        assert!(cx.read(|cx| view.read(cx).pages.network.has_no_passphrase(cx)));
        resize(cx, 213., 133.);
        visible(cx, Role::Status, notice);
        resize(cx, 980., 720.);
        *interfaces.snapshot.lock().unwrap() = before.clone();
        keypress(cx, "f5");
    }
    assert!(interfaces.requests().is_empty());
}

#[gpui::test]
fn why_a_form_closed_during_a_scan_stays_when_the_scan_ends(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, |_| {});
    click_control(cx, Role::Button, "CoffeeShop");
    click_control(cx, Role::Button, "Connect to CoffeeShop");
    interfaces.change(cx, |station| station.scanning = true);
    interfaces.change(cx, |station| drop(station.networks.remove(1)));
    visible(cx, Role::Status, "CoffeeShop is no longer available.");
    interfaces.change(cx, |station| station.scanning = false);
    visible(cx, Role::Status, "CoffeeShop is no longer available.");
}

#[gpui::test]
fn a_late_reading_is_not_shown_and_the_page_reads_again(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, interfaces, cx) = open(cx, &dir, saved_and_open);
    let late = Begun::read(|| interfaces.fetch());
    click_control(cx, Role::Button, "Library");
    click_control(cx, Role::Button, "Connect to Library");
    interfaces.update(|station| station.networks[1].signal_dbm = Some(-80));
    view.update(cx, |settings, cx| settings.sync_network(late, cx));
    cx.run_until_parked();
    visible(cx, Role::Status, "Connected to Library.");
    assert!(description(cx, Role::Button, "Library").starts_with("Current"));
    assert!(description(cx, Role::Button, "CoffeeShop").contains("-80 dBm"));
}

fn shows_error(cx: &mut VisualTestContext, message: &str) {
    resize(cx, 213., 133.);
    click_control(cx, Role::Button, "Error details");
    visible(cx, Role::Alert, message);
    keypress(cx, "escape");
    resize(cx, 980., 720.);
}

#[gpui::test]
fn an_error_on_the_page_names_no_command(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, saved_and_open);
    interfaces.update(|st| st.powered = false);
    click_control(cx, Role::Button, "Scan");
    shows_error(cx, "Wi-Fi is off. Turn it on and try again.");
    interfaces.update(|st| st.powered = true);
    keypress(cx, "f5");
    for (network, action, message) in [
        (
            "Library",
            "Connect to Library",
            "iwd does not report a connection to Library. Choose Refresh to check.",
        ),
        (
            "Library",
            "Forget Library",
            "iwd has not reported that it forgot Library. Choose Refresh to check.",
        ),
        (
            "StudioNet",
            "Disconnect StudioNet",
            "iwd has not reported that it left the network. Choose Refresh to check.",
        ),
    ] {
        let unchanged = interfaces.snapshot.lock().unwrap().clone();
        *interfaces.outcome.lock().unwrap() = Some(Ok(unchanged));
        if assert_window_tree(cx).find(Role::Button, action).is_none() {
            click_control(cx, Role::Button, network);
        }
        click_control(cx, Role::Button, action);
        shows_error(cx, message);
        keypress(cx, "f5");
    }
    assert_eq!(interfaces.requests().len(), 3);
}

#[gpui::test]
fn a_network_forgotten_elsewhere_during_a_click_is_not_forgotten_again(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton};
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, saved_and_open);
    click_control(cx, Role::Button, "Library");
    let tree = assert_window_tree(cx);
    let forget = tree.find(Role::Button, "Forget Library").unwrap();
    let position = forget.center_logical(cx.update(|w, _| w.scale_factor())).unwrap();
    cx.simulate_mouse_move(position, None, Modifiers::none());
    cx.simulate_mouse_down(position, MouseButton::Left, Modifiers::none());
    interfaces.change(cx, |station| station.networks[2].known = false);
    interfaces.change(cx, |station| station.networks[2].known = true);
    cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert!(interfaces.requests().is_empty());
    click_control(cx, Role::Button, "Forget Library");
    assert_eq!(interfaces.requests(), [Request::Forget("Library".into())]);
}

#[gpui::test]
fn changing_only_signal_and_order_does_not_block_the_selected_connection(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, saved_and_open);
    click_control(cx, Role::Button, "Library");
    interfaces.update(|st| {
        st.networks[2].signal_dbm = None;
        st.networks.reverse();
    });
    click_control(cx, Role::Button, "Connect to Library");
    assert_eq!(interfaces.requests(), [Request::Connect("Library".into(), false)]);
}

fn fits_page(cx: &mut VisualTestContext, scroll: &gpui::ScrollHandle, selector: &'static str) {
    let area = scroll.bounds();
    let control = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    assert!(
        control.top() >= area.top()
            && control.bottom() <= area.bottom()
            && control.left() >= area.left()
            && control.right() <= area.right() - px(16.),
        "{selector} at {control:?} outside {area:?}"
    );
}

#[test]
fn the_network_name_stays_with_the_focused_connection_form() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (view, interfaces, cx) = open(&mut app, &dir, |_| {});
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for ssid in [
        "CoffeeShop",
        "Workshop and Conference Rooms",
        "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW",
    ] {
        interfaces.update(|st| st.networks[1].ssid = ssid.into());
        for (width, height) in [(213., 133.), (209., 129.), (356., 133.)] {
            resize(cx, width, height);
            click_control(cx, Role::Button, "Refresh");
            keypress(cx, "shift-tab");
            focused(cx, Role::Button, ssid);
            keypress(cx, "enter");
            keypress(cx, "tab");
            keypress(cx, "enter");
            focused(cx, Role::PasswordInput, "Wi-Fi passphrase");
            fits_page(cx, &scroll, "Connection form");
            visible(cx, Role::Status, "Enter passphrase");
            super::device_pages::compact_status_fits(cx, &format!("Enter the passphrase for {ssid}."));
            cx.simulate_input("example only");
            for action in ["Show passphrase", "Cancel", &format!("Submit passphrase for {ssid}")] {
                keypress(cx, "tab");
                focused(cx, Role::Button, action);
                fits_page(cx, &scroll, "Connection form");
            }
            keypress(cx, "escape");
            focused(cx, Role::Button, "Scan");
        }
    }
    assert!(interfaces.requests().is_empty());
}

#[test]
fn opening_a_long_network_reveals_its_name_and_actions_together() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (view, interfaces, cx) = open(&mut app, &dir, |snapshot| {
        let net = &mut station(snapshot).networks[1];
        net.known = true;
    });
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for ssid in ["Workshop and Conference Rooms", "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW"] {
        interfaces.update(|st| st.networks[1].ssid = ssid.into());
        for (width, height) in [(213., 133.), (209., 129.), (356., 133.)] {
            resize(cx, width, height);
            click_control(cx, Role::Button, "Refresh");
            keypress(cx, "shift-tab");
            focused(cx, Role::Button, ssid);
            keypress(cx, "enter");
            for _ in 0..3 {
                fits_page(cx, &scroll, ssid);
                fits_page(cx, &scroll, "Network actions");
                keypress(cx, "tab");
            }
            keypress(cx, "shift-tab");
            focused(cx, Role::Button, &format!("Forget {ssid}"));
            fits_page(cx, &scroll, ssid);
            fits_page(cx, &scroll, "Network actions");
            keypress(cx, "escape");
            focused(cx, Role::Button, ssid);
        }
    }
    assert!(interfaces.requests().is_empty());
}

#[test]
fn wide_networks_pair_the_details_and_keep_the_field_and_actions_together() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(&mut app, &dir, |_| {});
    for width in [456., 640., 704., 980., 1280.] {
        resize(cx, width, 720.);
        let title = cx.debug_bounds("CoffeeShop").unwrap();
        let details = cx.debug_bounds("Available · WPA · -62 dBm · Good").unwrap();
        assert!(
            details.left() > title.left() && details.top() < title.bottom(),
            "{width}: {details:?} below {title:?}"
        );
        click_control(cx, Role::Button, "CoffeeShop");
        click_control(cx, Role::Button, "Connect to CoffeeShop");
        let form = cx.debug_bounds("Connection form").unwrap();
        assert!(form.size.width <= px(620.), "{width}: {form:?}");
        let tree = assert_window_tree(cx);
        let field = tree
            .find(Role::PasswordInput, "Wi-Fi passphrase")
            .unwrap()
            .bounds
            .unwrap();
        let submit = tree
            .find(Role::Button, "Submit passphrase for CoffeeShop")
            .unwrap()
            .bounds
            .unwrap();
        assert!(
            submit.y0 < field.y1 && submit.x0 > field.x1,
            "{width}: {submit:?} below {field:?}"
        );
        keypress(cx, "escape");
    }
    assert!(interfaces.requests().is_empty());
}

#[test]
fn two_short_networks_stay_readable_while_tabbing_in_either_direction() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (view, interfaces, cx) = open(&mut app, &dir, saved_and_open);
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    for (width, height) in [(213., 133.), (209., 129.)] {
        resize(cx, width, height);
        click_control(cx, Role::Button, "Refresh");
        for _ in 0..5 {
            keypress(cx, "shift-tab");
        }
        focused(cx, Role::Button, "Scan");
        keypress(cx, "tab");
        keypress(cx, "tab");
        focused(cx, Role::Button, "CoffeeShop");
        let pair = |cx: &mut VisualTestContext| {
            for selector in [
                "StudioNet",
                "Current · WPA · Excellent",
                "CoffeeShop",
                "Available · WPA · Good",
            ] {
                fits_page(cx, &scroll, selector);
            }
        };
        pair(cx);
        keypress(cx, "tab");
        focused(cx, Role::Button, "Library");
        keypress(cx, "shift-tab");
        keypress(cx, "shift-tab");
        focused(cx, Role::Button, "StudioNet");
        pair(cx);
    }
    assert!(interfaces.requests().is_empty());
}

#[gpui::test]
fn a_saved_network_moves_to_the_top_after_a_click_without_losing_its_actions(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, interfaces, cx) = open(cx, &dir, saved_and_open);
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    let mut connected = interfaces.fetch();
    let wifi = station(&mut connected);
    wifi.connected_ssid = Some("Library".into());
    wifi.networks[0].connected = false;
    wifi.networks[2].connected = true;
    wifi.networks.swap(0, 2);
    *interfaces.outcome.lock().unwrap() = Some(Ok(connected));
    resize(cx, 213., 133.);
    click_control(cx, Role::Button, "Refresh");
    keypress(cx, "shift-tab");
    keypress(cx, "shift-tab");
    focused(cx, Role::Button, "Library");
    click_control(cx, Role::Button, "Library");
    click_control(cx, Role::Button, "Connect to Library");
    assert_eq!(interfaces.requests(), [Request::Connect("Library".into(), false)]);
    focused(cx, Role::Button, "Library");
    fits_page(cx, &scroll, "Library");
    fits_page(cx, &scroll, "Network actions");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Disconnect Library");
}

#[test]
fn a_scan_in_progress_shows_what_it_finds_with_no_refresh() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(&mut app, &dir, |_| {});
    let mut scanning = interfaces.fetch();
    station(&mut scanning).scanning = true;
    *interfaces.outcome.lock().unwrap() = Some(Ok(scanning));
    resize(cx, 213., 133.);
    keypress(cx, "tab");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Scan");
    keypress(cx, "enter");
    assert_eq!(interfaces.requests(), [Request::Scan("wlan0".into())]);
    visible(cx, Role::Status, "Scanning…");
    for (width, height) in [(213., 133.), (209., 129.), (355., 133.), (356., 133.), (456., 330.)] {
        resize(cx, width, height);
        visible(cx, Role::Button, "Scanning…");
    }
    assert!(assert_window_tree(cx).find(Role::Button, "Scanning…").unwrap().disabled);
    interfaces.change(cx, |st| {
        st.scanning = false;
        st.networks[1].ssid = "Library".into();
    });
    let tree = assert_window_tree(cx);
    assert!(!tree.find(Role::Button, "Scan").unwrap().disabled);
    assert!(tree.find(Role::Button, "Library").is_some());
    assert_eq!(interfaces.requests().len(), 1);
}

#[gpui::test]
fn a_scan_started_elsewhere_reuses_the_current_results(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, |_| {});
    interfaces.update(|st| {
        st.scanning = true;
        st.networks.clear();
        st.connected_ssid = None;
    });
    click_control(cx, Role::Button, "Scan");
    assert!(interfaces.requests().is_empty());
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Scanning…").unwrap().disabled);
    assert!(tree.find(Role::Button, "StudioNet").is_none());
    assert!(tree.find(Role::Button, "Error details").is_none());
}

#[gpui::test]
fn the_page_follows_changes_before_it_first_reads(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, |_| {});
    assert_eq!(*interfaces.reads.lock().unwrap(), ["follow", "read"]);
    let coffee = NetworkName::new("CoffeeShop", WifiSecurity::Psk);
    interfaces.change(cx, |station| use_network(station, Some(&coffee)));
    assert!(description(cx, Role::Button, "CoffeeShop").starts_with("Current"));
    assert!(description(cx, Role::Button, "StudioNet").starts_with("Saved"));
    visible(cx, Role::Status, "Wi-Fi connected · CoffeeShop");
    interfaces.change(cx, |station| station.powered = false);
    assert!(assert_window_tree(cx).find(Role::Group, "Wi-Fi off").is_some());
    keypress(cx, "f5");
    assert_eq!(*interfaces.reads.lock().unwrap(), ["follow", "read", "read"]);
}

#[gpui::test]
fn a_change_elsewhere_keeps_the_open_row_the_focus_and_the_typed_passphrase(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, saved_and_open);
    let library = NetworkName::new("Library", WifiSecurity::Psk);
    click_control(cx, Role::Button, "Library");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Connect to Library");
    interfaces.change(cx, |station| {
        station.networks[0].signal_dbm = Some(-80);
        station.networks.reverse();
        station.scanning = true;
    });
    focused(cx, Role::Button, "Connect to Library");
    interfaces.change(cx, |station| use_network(station, Some(&library)));
    focused(cx, Role::Button, "Library");
    visible(cx, Role::Button, "Disconnect Library");

    click_control(cx, Role::Button, "CoffeeShop");
    click_control(cx, Role::Button, "Connect to CoffeeShop");
    cx.simulate_input("example only");
    interfaces.change(cx, |station| {
        station.scanning = false;
        use_network(station, None);
        station.networks.reverse();
    });
    focused(cx, Role::PasswordInput, "Wi-Fi passphrase");
    keypress(cx, "enter");
    assert_eq!(interfaces.requests(), [Request::Connect("CoffeeShop".into(), true)]);
}

#[gpui::test]
fn an_error_stays_through_a_change_elsewhere(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, saved_and_open);
    *interfaces.outcome.lock().unwrap() = Some(Err("Check the passphrase.".into()));
    click_control(cx, Role::Button, "Visitor");
    click_control(cx, Role::Button, "Connect to Visitor");
    interfaces.change(cx, |station| station.scanning = true);
    resize(cx, 213., 133.);
    click_control(cx, Role::Button, "Error details");
    visible(cx, Role::Alert, "Check the passphrase.");
}

#[gpui::test]
fn a_change_that_overtakes_the_pages_own_is_what_shows(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, saved_and_open);
    let mut late = interfaces.snapshot.lock().unwrap().clone();
    use_network(station(&mut late), None);
    *interfaces.late.lock().unwrap() = Some(late);
    click_control(cx, Role::Button, "Visitor");
    click_control(cx, Role::Button, "Connect to Visitor");
    assert_eq!(interfaces.requests(), [Request::Connect("Visitor".into(), false)]);
    assert!(description(cx, Role::Button, "Visitor").starts_with("Available"));
    assert!(assert_window_tree(cx).find(Role::Group, "Wi-Fi disconnected").is_some());
}

#[gpui::test]
fn a_network_no_longer_saved_is_not_joined_without_its_passphrase(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, saved_and_open);
    click_control(cx, Role::Button, "Library");
    interfaces.update(|station| station.networks[2].known = false);
    click_control(cx, Role::Button, "Connect to Library");
    assert!(interfaces.requests().is_empty());
    resize(cx, 213., 133.);
    click_control(cx, Role::Button, "Error details");
    visible(cx, Role::Alert, "Wi-Fi changed. Choose Refresh and try again.");
}
