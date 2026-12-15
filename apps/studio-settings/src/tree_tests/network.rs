use super::compact::{resize, visible};
use super::tests::{click_control, fake_backends, keypress};
use crate::Settings;
use crate::network::{LinkState, NetworkBackend, NetworkError, NetworkSnapshot, WifiState};
use crowbar_ui::{assert_window_tree, bind_text_input_keys, capture_window_tree};
use gpui::{Entity, Role, TestAppContext, VisualTestContext, px};
use std::sync::{Arc, Mutex};

struct Interfaces {
    snapshot: Mutex<NetworkSnapshot>,
}

impl NetworkBackend for Interfaces {
    fn fetch(&self) -> NetworkSnapshot {
        self.snapshot.lock().unwrap().clone()
    }

    fn scan(&self, _: &str) -> Result<(), NetworkError> {
        unreachable!()
    }

    fn connect(&self, _: &str, _: Option<String>) -> Result<(), NetworkError> {
        unreachable!()
    }

    fn disconnect(&self, _: &str) -> Result<(), NetworkError> {
        unreachable!()
    }

    fn forget(&self, _: &str) -> Result<(), NetworkError> {
        unreachable!()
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
            "02:00:00:00:00:01",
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
    for detail in ["eth0", "192.0.2.10/24", ipv6, "02:00:00:00:00:01"] {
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
