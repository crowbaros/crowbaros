use super::compact::{focused, resize, visible};
use super::tests::{click_control, fake_backends, keypress};
use crate::Settings;
use crate::network::{LinkState, NetworkBackend, NetworkError, NetworkSnapshot, WifiSecurity, WifiState, WifiStation};
use crowbar_ui::{assert_window_tree, bind_text_input_keys, capture_window_tree};
use gpui::{Entity, Role, TestAppContext, VisualTestContext, px};
use std::sync::{Arc, Mutex};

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
}

fn station(snapshot: &mut NetworkSnapshot) -> &mut WifiStation {
    let WifiState::Available(station) = &mut snapshot.wifi else {
        unreachable!()
    };
    station
}

impl Interfaces {
    fn record(&self, request: Request) -> Result<(), NetworkError> {
        self.requests.lock().unwrap().push(request);
        if let Some(result) = self.outcome.lock().unwrap().take() {
            *self.snapshot.lock().unwrap() = result.map_err(NetworkError::Failed)?;
        }
        Ok(())
    }

    fn update(&self, change: impl FnOnce(&mut WifiStation)) {
        change(station(&mut self.snapshot.lock().unwrap()));
    }

    fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

impl NetworkBackend for Interfaces {
    fn fetch(&self) -> NetworkSnapshot {
        self.snapshot.lock().unwrap().clone()
    }

    fn scan(&self, device: &str) -> Result<(), NetworkError> {
        self.record(Request::Scan(device.to_owned()))
    }

    fn connect(&self, path: &str, passphrase: Option<String>) -> Result<(), NetworkError> {
        self.record(Request::Connect(path.to_owned(), passphrase.is_some()))
    }

    fn disconnect(&self, device: &str) -> Result<(), NetworkError> {
        self.record(Request::Disconnect(device.to_owned()))
    }

    fn forget(&self, path: &str) -> Result<(), NetworkError> {
        self.record(Request::Forget(path.to_owned()))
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
        snapshot.wifi = WifiState::Unavailable("No Wi-Fi adapter detected on this machine.".into());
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
        snapshot.wifi = WifiState::Unavailable("Wi-Fi service (iwd) is not running.".into());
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
    let saved = crate::network::WifiNetwork {
        path: "/example/saved".into(),
        ssid: "Library".into(),
        known: true,
        known_network_path: Some("/example/known".into()),
        ..networks[1].clone()
    };
    let open = crate::network::WifiNetwork {
        path: "/example/open".into(),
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
    assert_eq!(interfaces.requests(), [Request::Scan("/net/connman/iwd/0/1".into())]);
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
        [
            Request::Scan("/net/connman/iwd/0/1".into()),
            Request::Connect("/example/open".into(), false)
        ]
    );
    assert!(
        assert_window_tree(cx)
            .find(Role::PasswordInput, "Wi-Fi passphrase")
            .is_none()
    );
}

#[gpui::test]
fn opening_another_network_hides_the_previous_actions_and_uses_the_selected_paths(cx: &mut TestAppContext) {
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
    click_control(cx, Role::Button, "Forget Library");
    click_control(cx, Role::Button, "StudioNet");
    click_control(cx, Role::Button, "Disconnect StudioNet");
    assert_eq!(
        interfaces.requests(),
        [
            Request::Connect("/example/saved".into(), false),
            Request::Forget("/example/known".into()),
            Request::Disconnect("/net/connman/iwd/0/1".into()),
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
    assert_eq!(
        interfaces.requests(),
        [Request::Connect("/net/connman/iwd/0/1/net_2".into(), true)]
    );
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
fn an_open_prompt_survives_a_reorder_but_never_follows_a_reused_path(cx: &mut TestAppContext) {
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
    interfaces.update(|st| st.networks[2].known_network_path = Some("/example/other".into()));
    click_control(cx, Role::Button, "Forget Library");
    assert!(interfaces.requests().is_empty());
    keypress(cx, "f5");
    click_control(cx, Role::Button, "StudioNet");
    interfaces.update(|st| st.connected_ssid = Some("Elsewhere".into()));
    click_control(cx, Role::Button, "Disconnect StudioNet");
    assert!(interfaces.requests().is_empty());
    keypress(cx, "f5");
    interfaces.update(|st| st.device_name = "wlan1".into());
    click_control(cx, Role::Button, "Scan");
    assert!(interfaces.requests().is_empty());
}

#[gpui::test]
fn replacing_a_saved_connection_during_a_click_does_not_forget_the_replacement(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton};
    let dir = tempfile::tempdir().unwrap();
    let (_, interfaces, cx) = open(cx, &dir, saved_and_open);
    click_control(cx, Role::Button, "Library");
    let tree = assert_window_tree(cx);
    let forget = tree.find(Role::Button, "Forget Library").unwrap();
    let position = forget.center_logical(cx.update(|w, _| w.scale_factor())).unwrap();
    cx.simulate_mouse_move(position, None, Modifiers::none());
    cx.simulate_mouse_down(position, MouseButton::Left, Modifiers::none());
    interfaces.update(|station| station.networks[2].known_network_path = Some("/example/replacement".into()));
    keypress(cx, "f5");
    cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    focused(cx, Role::Button, "Refresh");
    assert!(interfaces.requests().is_empty());
    click_control(cx, Role::Button, "Forget Library");
    assert_eq!(interfaces.requests(), [Request::Forget("/example/replacement".into())]);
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
    assert_eq!(
        interfaces.requests(),
        [Request::Connect("/example/saved".into(), false)]
    );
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
        net.known_network_path = Some("/example/known".into());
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
    assert_eq!(
        interfaces.requests(),
        [Request::Connect("/example/saved".into(), false)]
    );
    focused(cx, Role::Button, "Library");
    fits_page(cx, &scroll, "Library");
    fits_page(cx, &scroll, "Network actions");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Disconnect Library");
}

#[test]
fn a_scan_still_in_progress_explains_how_to_read_results() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (view, interfaces, cx) = open(&mut app, &dir, |_| {});
    let scroll = cx.read(|cx| view.read(cx).navigation.content.clone());
    let mut scanning = interfaces.fetch();
    station(&mut scanning).scanning = true;
    *interfaces.outcome.lock().unwrap() = Some(Ok(scanning));
    resize(cx, 213., 133.);
    keypress(cx, "tab");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Scan");
    keypress(cx, "enter");
    assert_eq!(interfaces.requests(), [Request::Scan("/net/connman/iwd/0/1".into())]);
    visible(cx, Role::Status, "Scanning…");
    for (width, height) in [(213., 133.), (209., 129.), (355., 133.), (356., 133.), (456., 330.)] {
        resize(cx, width, height);
        fits_page(cx, &scroll, "Scan guidance");
    }
    assert!(assert_window_tree(cx).find(Role::Button, "Scanning…").unwrap().disabled);
    interfaces.update(|st| {
        st.scanning = false;
        st.networks[1].ssid = "Library".into();
    });
    keypress(cx, "f5");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Status, "Choose Refresh to see results.").is_none());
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
    visible(cx, Role::Status, "Choose Refresh to see results.");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Scanning…").unwrap().disabled);
    assert!(tree.find(Role::Button, "StudioNet").is_none());
    assert!(tree.find(Role::Button, "Error details").is_none());
}
