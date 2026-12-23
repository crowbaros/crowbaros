// SPDX-License-Identifier: MIT
use super::bus::{Doing, Limits, explain, parse};
use super::fake_iwd::{FakeIwd, FakeNetwork, FakeState};
use super::*;
use crate::ErrorKind;
use crate::dbus_props::ManagedObjects;
use proptest::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const TYPED: &str = "test-only-passphrase";

fn secret(text: &str) -> Secret {
    let mut secret = Secret::with_capacity(text.len());
    assert!(secret.extend_from_slice(text.as_bytes()));
    secret
}

fn network(ssid: &str, security: WifiSecurity) -> WifiNetwork {
    WifiNetwork {
        ssid: ssid.into(),
        security,
        signal_dbm: Some(-50),
        connected: false,
        joining: false,
        known: false,
    }
}

fn known(ssid: &str) -> WifiNetwork {
    WifiNetwork {
        known: true,
        ..network(ssid, WifiSecurity::Psk)
    }
}

fn join(ssid: &str) -> NetworkConnectArgs {
    NetworkConnectArgs {
        ssid: ssid.into(),
        security: None,
        adapter: None,
        passphrase_file: None,
    }
}

struct Port {
    wifi: RefCell<Result<WifiStation, ActionError>>,
    saved: RefCell<Vec<NetworkName>>,
    calls: RefCell<Vec<String>>,
    asked: Cell<u32>,
    ignores: bool,
    while_asked: fn(&Port),
    while_waiting: fn(&Port),
    clock: Cell<Instant>,
    read_takes: Duration,
}

impl Port {
    fn new(networks: Vec<WifiNetwork>) -> Self {
        Self {
            saved: RefCell::new(networks.iter().filter(|net| net.known).map(WifiNetwork::name).collect()),
            wifi: RefCell::new(Ok(WifiStation {
                adapter: "wlan0".into(),
                powered: true,
                scanning: false,
                connected_ssid: networks.iter().find(|net| net.connected).map(|net| net.ssid.clone()),
                addresses: Vec::new(),
                networks,
            })),
            calls: RefCell::default(),
            asked: Cell::new(0),
            ignores: false,
            while_asked: |_| {},
            while_waiting: |_| {},
            clock: Cell::new(Instant::now()),
            read_takes: Duration::ZERO,
        }
    }

    fn change(&self, call: String, change: impl FnOnce(&mut WifiStation)) {
        self.calls.borrow_mut().push(call);
        if !self.ignores {
            change(self.wifi.borrow_mut().as_mut().unwrap());
        }
    }

    fn calls(&self) -> Vec<String> {
        self.calls.borrow().clone()
    }
}

impl NetworkPort for Port {
    fn read(&self) -> Reading {
        self.pause(self.read_takes);
        Reading {
            ethernet: Vec::new(),
            wifi: self.wifi.borrow().clone(),
            saved: Ok(self.saved.borrow().clone()),
        }
    }

    fn power(&self, adapter: &str, on: bool) -> Result<(), ActionError> {
        self.change(format!("power {adapter} {on}"), |station| station.powered = on);
        Ok(())
    }

    fn scan(&self, adapter: &str) -> Result<(), ActionError> {
        self.change(format!("scan {adapter}"), |station| station.scanning = true);
        Ok(())
    }

    fn connect(&self, adapter: &str, name: &NetworkName, passphrase: Option<Secret>) -> Result<(), ActionError> {
        let given = passphrase.is_some();
        self.change(
            format!("connect {adapter} {}/{} {given}", name.ssid, name.security.as_str()),
            |station| {
                for net in &mut station.networks {
                    net.connected = net.name() == *name;
                }
            },
        );
        Ok(())
    }

    fn disconnect(&self, adapter: &str) -> Result<(), ActionError> {
        self.change(format!("disconnect {adapter}"), |station| {
            for net in &mut station.networks {
                net.connected = false;
                net.joining = false;
            }
        });
        Ok(())
    }

    fn forget(&self, name: &NetworkName) -> Result<(), ActionError> {
        self.change(format!("forget {}/{}", name.ssid, name.security.as_str()), |_| {
            self.saved.borrow_mut().retain(|saved| saved != name);
        });
        Ok(())
    }

    fn pause(&self, time: Duration) {
        self.clock.set(self.clock.get() + time);
        if !time.is_zero() {
            (self.while_waiting)(self);
        }
    }

    fn now(&self) -> Instant {
        self.clock.get()
    }
}

impl PassphrasePort for Port {
    fn ask(&self, _: &str) -> PassphraseAnswer {
        self.asked.set(self.asked.get() + 1);
        (self.while_asked)(self);
        PassphraseAnswer::Passphrase(secret(TYPED))
    }
}

type Change = fn(&Port) -> Result<NetworkSnapshot, ActionError>;

struct Answering(fn() -> PassphraseAnswer);

impl PassphrasePort for Answering {
    fn ask(&self, _: &str) -> PassphraseAnswer {
        (self.0)()
    }
}

#[test]
fn a_network_is_asked_about_only_once_it_is_found_and_needs_a_passphrase() {
    let networks = || {
        vec![
            WifiNetwork {
                connected: true,
                ..known("Here")
            },
            known("Home"),
            network("Cafe", WifiSecurity::Open),
            network("Work", WifiSecurity::Enterprise),
            network("Old", WifiSecurity::Other("wep".into())),
            network("New", WifiSecurity::Psk),
        ]
    };
    for (ssid, asked, result) in [
        ("Here", 0, Ok(None)),
        ("Home", 0, Ok(Some("connect wlan0 Home/psk false"))),
        ("Cafe", 0, Ok(Some("connect wlan0 Cafe/open false"))),
        ("New", 1, Ok(Some("connect wlan0 New/psk true"))),
        ("Work", 0, Err((ErrorKind::Unavailable, "provisioning file"))),
        ("Old", 0, Err((ErrorKind::Unavailable, "wep"))),
        ("Gone", 0, Err((ErrorKind::Conflict, "network scan"))),
        ("", 0, Err((ErrorKind::InvalidInput, "name"))),
    ] {
        let port = Port::new(networks());
        let answer = connect_with(&join(ssid), None, &port, &port);
        assert_eq!(port.asked.get(), asked, "{ssid}");
        match result {
            Ok(call) => {
                let WifiState::Available(station) = answer.unwrap().wifi else {
                    panic!("{ssid} is joined")
                };
                assert!(station.networks.iter().any(|net| net.connected && net.ssid == ssid));
                assert_eq!(port.calls(), call.into_iter().collect::<Vec<_>>(), "{ssid}");
            }
            Err((kind, part)) => {
                let err = answer.unwrap_err();
                assert_eq!(err.kind, kind, "{ssid}");
                assert!(err.message.contains(part), "{}", err.message);
                assert!(port.calls().is_empty());
            }
        }
    }
}

#[test]
fn without_a_passphrase_the_refusal_says_how_to_give_one_and_a_cancel_joins_nothing() {
    let port = Port::new(vec![network("New", WifiSecurity::Psk)]);
    let err = connect_with(&join("New"), None, &NoPassphrasePrompt, &port).unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
    for part in ["request_secret", "passphrase_file", "--passphrase-file"] {
        assert!(err.message.contains(part), "{}", err.message);
    }
    for (answer, kind) in [
        (
            (|| PassphraseAnswer::Cancelled) as fn() -> PassphraseAnswer,
            ErrorKind::PermissionDenied,
        ),
        (|| PassphraseAnswer::Interrupted, ErrorKind::PermissionDenied),
        (
            || PassphraseAnswer::Passphrase(secret("short")),
            ErrorKind::InvalidInput,
        ),
    ] {
        let err = connect_with(&join("New"), None, &Answering(answer), &port).unwrap_err();
        assert_eq!(err.kind, kind);
        assert!(!err.message.contains("short"));
    }
    assert!(port.calls().is_empty());
}

#[test]
fn a_passphrase_no_one_would_use_is_refused_and_not_ignored() {
    let wep = WifiSecurity::Other("wep".into());
    for (security, part) in [
        (WifiSecurity::Open, "open"),
        (WifiSecurity::Enterprise, "802.1X"),
        (wep, "wep"),
    ] {
        for (known, joining) in [(false, false), (true, false), (false, true), (true, true)] {
            let port = Port::new(vec![WifiNetwork {
                known,
                joining,
                ..network("Cafe", security.clone())
            }]);
            let err = connect_with(&join("Cafe"), Some(secret(TYPED)), &port, &port).unwrap_err();
            assert_eq!(err.kind, ErrorKind::InvalidInput, "{security:?} {known} {joining}");
            assert!(err.message.contains(part), "{}", err.message);
            assert!(!err.message.contains("forget"), "{}", err.message);
            assert!(port.calls().is_empty());
        }
    }
    let port = Port::new(vec![known("Home")]);
    let err = connect_with(&join("Home"), Some(secret(TYPED)), &port, &port).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Conflict);
    for part in [
        "normally joins it with its saved passphrase",
        "forget the network first",
    ] {
        assert!(err.message.contains(part), "{}", err.message);
    }
    assert!(port.calls().is_empty());
}

fn being_joined() -> [WifiNetwork; 4] {
    [
        known("Home"),
        network("Home", WifiSecurity::Open),
        network("Home", WifiSecurity::Psk),
        network("Home", WifiSecurity::Enterprise),
    ]
    .map(|net| WifiNetwork { joining: true, ..net })
}

#[test]
fn a_network_being_joined_is_waited_for_and_never_asked_about_or_joined_again() {
    for net in being_joined() {
        let port = Port {
            while_waiting: |port| {
                let mut wifi = port.wifi.borrow_mut();
                let net = &mut wifi.as_mut().unwrap().networks[0];
                net.joining = false;
                net.connected = true;
            },
            ..Port::new(vec![net.clone()])
        };
        let WifiState::Available(station) = connect_with(&join("Home"), None, &port, &port).unwrap().wifi else {
            panic!("Wi-Fi is there")
        };
        assert!(station.networks[0].connected, "{net:?}");
        assert_eq!(port.asked.get(), 0, "{net:?}");
        assert!(port.calls().is_empty(), "{net:?}");
    }
}

#[test]
fn a_join_iwd_drops_and_takes_up_again_at_once_has_not_failed() {
    for net in being_joined() {
        let port = Port {
            while_waiting: |port| {
                let mut wifi = port.wifi.borrow_mut();
                let net = &mut wifi.as_mut().unwrap().networks[0];
                net.connected = !net.joining;
                net.joining = false;
            },
            ..Port::new(vec![net])
        };
        assert!(connect_with(&join("Home"), None, &port, &port).is_ok());
        assert!(port.calls().is_empty());
    }
}

#[test]
fn a_blank_adapter_or_security_is_refused_before_anything_is_read() {
    let port = Port {
        wifi: RefCell::new(Err(ActionError::unavailable("read"))),
        ..Port::new(Vec::new())
    };
    let (ssid, blank) = ("Home".to_owned(), Some(String::new()));
    let forget = |adapter: Option<String>, security: Option<&str>| NetworkForgetArgs {
        ssid: ssid.clone(),
        security: security.map(|kind| kind.to_owned().into()),
        adapter,
    };
    for result in [
        scan_with(&NetworkScanArgs { adapter: blank.clone() }, &port),
        forget_with(&forget(blank.clone(), None), None, &port),
        forget_with(&forget(None, Some("")), None, &port),
        connect_with(
            &NetworkConnectArgs {
                adapter: blank.clone(),
                ..join("Home")
            },
            None,
            &port,
            &port,
        ),
        disconnect_with(
            &NetworkDisconnectArgs {
                adapter: blank.clone(),
                ..NetworkDisconnectArgs::default()
            },
            &port,
        ),
    ] {
        assert_eq!(result.unwrap_err().kind, ErrorKind::InvalidInput);
    }
}

#[test]
fn a_saved_network_is_forgotten_with_the_radio_off_when_its_adapter_is_named() {
    let port = Port::new(vec![known("Home")]);
    port.wifi.borrow_mut().as_mut().unwrap().powered = false;
    let args = |adapter: &str| NetworkForgetArgs {
        ssid: "Home".into(),
        security: None,
        adapter: Some(adapter.into()),
    };
    let err = forget_with(&args("wlan1"), None, &port).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Conflict);
    forget_with(&args("wlan0"), None, &port).unwrap();
    assert!(port.saved.borrow().is_empty());
}

#[test]
fn a_join_under_way_that_ends_without_a_connection_is_a_failed_join() {
    for (net, part) in being_joined().into_iter().zip([
        "saved passphrase may be out of date",
        "Check the signal",
        "Check the passphrase and signal",
        "provisioning file",
    ]) {
        let port = Port {
            while_waiting: |port| port.wifi.borrow_mut().as_mut().unwrap().networks[0].joining = false,
            ..Port::new(vec![net])
        };
        let err = connect_with(&join("Home"), None, &port, &port).unwrap_err();
        assert_eq!(err.kind, ErrorKind::IoError);
        assert!(err.message.contains(part), "{}", err.message);
        assert_eq!(port.asked.get(), 0);
        assert!(port.calls().is_empty());
    }
}

#[test]
fn a_join_under_way_is_waited_for_no_longer_than_one_of_our_own() {
    for net in being_joined() {
        let port = Port::new(vec![net]);
        let began = port.now();
        let err = connect_with(&join("Home"), None, &port, &port).unwrap_err();
        assert_eq!(err.kind, ErrorKind::IoError);
        for part in ["still joining Home", "crowbar network get"] {
            assert!(err.message.contains(part), "{}", err.message);
        }
        let took = port.now() - began;
        assert!(
            (CONNECT_LIMIT..CONNECT_LIMIT + Duration::from_secs(1)).contains(&took),
            "{took:?}"
        );
        assert!(port.calls().is_empty());
    }
}

#[test]
fn a_passphrase_for_a_network_being_joined_is_refused_and_the_join_is_left_alone() {
    let starts_joining: fn(&Port) = |port| port.wifi.borrow_mut().as_mut().unwrap().networks[0].joining = true;
    let home = network("Home", WifiSecurity::Psk);
    let [saved, _, unsaved, _] = being_joined();
    for (net, typed) in [(saved, true), (unsaved, true), (home, false)] {
        let port = Port {
            while_asked: starts_joining,
            ..Port::new(vec![net])
        };
        let err = connect_with(&join("Home"), typed.then(|| secret(TYPED)), &port, &port).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Conflict);
        for part in ["being joined", "network disconnect"] {
            assert!(err.message.contains(part), "{}", err.message);
        }
        assert_eq!(port.asked.get(), u32::from(!typed));
        assert!(port.calls().is_empty());
    }
}

#[test]
fn every_change_is_refused_without_wifi_with_the_radio_off_or_with_another_adapter() {
    let changes: [Change; 4] = [
        |port| {
            connect_with(
                &NetworkConnectArgs {
                    adapter: Some("wlan0".into()),
                    ..join("Home")
                },
                None,
                port,
                port,
            )
        },
        |port| {
            disconnect_with(
                &NetworkDisconnectArgs {
                    adapter: Some("wlan0".into()),
                    ..Default::default()
                },
                port,
            )
        },
        |port| {
            scan_with(
                &NetworkScanArgs {
                    adapter: Some("wlan0".into()),
                },
                port,
            )
        },
        |port| {
            forget_with(
                &NetworkForgetArgs {
                    ssid: "Home".into(),
                    security: None,
                    adapter: Some("wlan0".into()),
                },
                Some(&known("Home")),
                port,
            )
        },
    ];
    let absent = ActionError::unavailable("Wi-Fi service (iwd) is not running.");
    for change in changes {
        let port = Port::new(vec![known("Home")]);
        port.wifi.borrow_mut().as_mut().unwrap().powered = false;
        let off = change(&port).unwrap_err();
        assert_eq!(off.kind, ErrorKind::Unavailable);
        assert!(off.message.contains("network set --powered true"), "{}", off.message);
        port.wifi.borrow_mut().as_mut().unwrap().powered = true;
        port.wifi.borrow_mut().as_mut().unwrap().adapter = "wlan1".into();
        assert_eq!(change(&port).unwrap_err().kind, ErrorKind::Conflict);
        *port.wifi.borrow_mut() = Err(absent.clone());
        assert_eq!(change(&port).unwrap_err(), absent);
        assert!(port.calls().is_empty());
    }
    let port = Port::new(Vec::new());
    *port.wifi.borrow_mut() = Err(absent.clone());
    assert_eq!(set_with(&NetworkSetArgs { powered: true }, &port).unwrap_err(), absent);
    assert_eq!(
        NetworkSnapshot::from(port.read()).wifi,
        WifiState::Unavailable { reason: absent.message }
    );
}

#[test]
fn leaving_checks_which_network_is_in_use_and_reaches_iwd_even_without_one() {
    let here = || {
        Port::new(vec![
            WifiNetwork {
                connected: true,
                ..known("Here")
            },
            known("Home"),
        ])
    };
    let leave = |ssid: Option<&str>, security: Option<WifiSecurity>| NetworkDisconnectArgs {
        ssid: ssid.map(str::to_owned),
        security,
        adapter: None,
    };
    for args in [
        leave(None, None),
        leave(Some("Here"), None),
        leave(Some("Here"), Some(WifiSecurity::Psk)),
    ] {
        let port = here();
        disconnect_with(&args, &port).unwrap();
        assert_eq!(port.calls(), ["disconnect wlan0"]);
        disconnect_with(&leave(None, None), &port).unwrap();
        assert_eq!(port.calls(), ["disconnect wlan0", "disconnect wlan0"]);
    }
    for (args, kind) in [
        (leave(Some("Home"), None), ErrorKind::Conflict),
        (leave(Some("Here"), Some(WifiSecurity::Open)), ErrorKind::Conflict),
        (leave(Some(""), None), ErrorKind::InvalidInput),
        (leave(None, Some(WifiSecurity::Psk)), ErrorKind::InvalidInput),
    ] {
        let port = here();
        assert_eq!(disconnect_with(&args, &port).unwrap_err().kind, kind);
        assert!(port.calls().is_empty());
    }
}

#[test]
fn a_network_still_being_joined_can_be_left_by_name_or_without_one() {
    for ssid in [None, Some("Home".to_owned())] {
        let port = Port::new(vec![
            WifiNetwork {
                joining: true,
                ..known("Home")
            },
            known("Away"),
        ]);
        let away = NetworkDisconnectArgs {
            ssid: Some("Away".into()),
            ..Default::default()
        };
        assert_eq!(disconnect_with(&away, &port).unwrap_err().kind, ErrorKind::Conflict);
        assert!(port.calls().is_empty());
        let args = NetworkDisconnectArgs {
            ssid,
            ..Default::default()
        };
        let WifiState::Available(station) = disconnect_with(&args, &port).unwrap().wifi else {
            panic!("Wi-Fi is there")
        };
        assert_eq!(port.calls(), ["disconnect wlan0"]);
        assert!(!station.networks.iter().any(WifiNetwork::in_use));
    }
}

#[test]
fn what_changed_while_the_person_typed_is_found_before_iwd_is_asked() {
    type WhileAsked = fn(&Port);
    let changes: [(WhileAsked, ErrorKind, &str); 5] = [
        (
            |port| port.wifi.borrow_mut().as_mut().unwrap().networks.clear(),
            ErrorKind::Conflict,
            "network scan",
        ),
        (
            |port| port.wifi.borrow_mut().as_mut().unwrap().powered = false,
            ErrorKind::Unavailable,
            "network set --powered true",
        ),
        (
            |port| port.wifi.borrow_mut().as_mut().unwrap().networks[0].known = true,
            ErrorKind::Conflict,
            "forget the network first",
        ),
        (
            |port| port.wifi.borrow_mut().as_mut().unwrap().networks[0].security = WifiSecurity::Open,
            ErrorKind::Conflict,
            "security",
        ),
        (
            |port| port.wifi.borrow_mut().as_mut().unwrap().adapter = "wlan1".into(),
            ErrorKind::Conflict,
            "adapter",
        ),
    ];
    for (while_asked, kind, part) in changes {
        let port = Port {
            while_asked,
            ..Port::new(vec![network("Cafe", WifiSecurity::Psk)])
        };
        let err = connect_with(&join("Cafe"), None, &port, &port).unwrap_err();
        assert_eq!(err.kind, kind, "{}", err.message);
        assert!(err.message.contains(part), "{}", err.message);
        assert_eq!(port.asked.get(), 1);
        assert!(port.calls().is_empty());
    }
}

#[test]
fn a_network_that_came_into_use_since_it_was_shown_is_not_forgotten() {
    let args = NetworkForgetArgs {
        ssid: "Library".into(),
        security: None,
        adapter: None,
    };
    let idle = known("Library");
    let used = WifiNetwork {
        connected: true,
        ..idle.clone()
    };
    for (now, shown, forgets) in [
        (&used, &idle, false),
        (&idle, &used, false),
        (&idle, &idle, true),
        (&used, &used, true),
    ] {
        let port = Port::new(vec![now.clone()]);
        let result = forget_with(&args, Some(shown), &port);
        assert_eq!(port.calls().len(), usize::from(forgets));
        match result {
            Ok(_) => assert!(forgets),
            Err(err) => assert_eq!(err.kind, ErrorKind::Conflict),
        }
    }
}

#[test]
fn waiting_for_a_change_ends_in_time_however_long_iwd_takes_to_answer() {
    for read_takes in [0, 100, 2_000, 10_000].map(Duration::from_millis) {
        let port = Port {
            ignores: true,
            read_takes,
            ..Port::new(vec![known("Home")])
        };
        let began = port.now();
        let err = set_with(&NetworkSetArgs { powered: false }, &port).unwrap_err();
        assert_eq!(err.kind, ErrorKind::IoError);
        let took = port.now() - began;
        assert!(took >= Duration::from_secs(3), "{took:?}");
        assert!(took <= Duration::from_secs(4) + read_takes * 2, "{took:?}");
    }
}

#[test]
fn a_saved_network_is_forgotten_out_of_range_and_with_the_radio_off() {
    let port = Port::new(Vec::new());
    port.saved
        .borrow_mut()
        .push(NetworkName::new("Away", WifiSecurity::Psk));
    port.wifi.borrow_mut().as_mut().unwrap().powered = false;
    let args = NetworkForgetArgs {
        ssid: "Away".into(),
        security: None,
        adapter: None,
    };
    forget_with(&args, None, &port).unwrap();
    assert_eq!(port.calls(), ["forget Away/psk"]);
    let err = forget_with(&args, None, &port).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Conflict);
    assert!(err.message.contains("not a saved network"));
}

#[test]
fn the_radio_changes_once_and_a_scan_under_way_is_left_alone() {
    let port = Port::new(Vec::new());
    for on in [true, false, false, true] {
        let WifiState::Available(station) = set_with(&NetworkSetArgs { powered: on }, &port).unwrap().wifi else {
            panic!("an adapter that is off is still there")
        };
        assert_eq!(station.powered, on);
    }
    assert_eq!(port.calls(), ["power wlan0 false", "power wlan0 true"]);
    for _ in 0..2 {
        scan_with(&NetworkScanArgs::default(), &port).unwrap();
    }
    assert_eq!(port.calls()[2..], ["scan wlan0"]);
}

#[test]
fn a_change_iwd_never_reports_is_an_error() {
    let port = Port {
        ignores: true,
        ..Port::new(vec![
            WifiNetwork {
                connected: true,
                ..known("Here")
            },
            known("Home"),
        ])
    };
    let forget = NetworkForgetArgs {
        ssid: "Home".into(),
        security: None,
        adapter: None,
    };
    for result in [
        set_with(&NetworkSetArgs { powered: false }, &port),
        connect_with(&join("Home"), None, &port, &port),
        disconnect_with(&NetworkDisconnectArgs::default(), &port),
        forget_with(&forget, None, &port),
    ] {
        let err = result.unwrap_err();
        assert_eq!(err.kind, ErrorKind::IoError);
        assert!(err.message.contains("crowbar network get"), "{}", err.message);
    }
    assert_eq!(port.calls().len(), 4);
}

fn any_security() -> impl Strategy<Value = WifiSecurity> {
    prop_oneof![
        Just(WifiSecurity::Open),
        Just(WifiSecurity::Psk),
        Just(WifiSecurity::Enterprise),
        Just(WifiSecurity::Other("wep".into())),
    ]
}

fn any_networks() -> impl Strategy<Value = Vec<WifiNetwork>> {
    prop::collection::vec(("[ab]", any_security(), any::<bool>()), 0..6).prop_map(|nets| {
        nets.into_iter()
            .map(|(ssid, security, known)| WifiNetwork {
                known,
                ..network(&ssid, security)
            })
            .collect()
    })
}

proptest! {
    #[test]
    fn only_the_one_network_the_arguments_fit_is_ever_joined_and_the_passphrase_is_never_told(
        networks in any_networks(),
        in_use in any::<prop::sample::Index>(),
        joining in any::<bool>(),
        ssid in "[ab]",
        security in prop::option::of(any_security()),
        typed in any::<bool>(),
        asked in any::<bool>(),
    ) {
        let mut networks = networks;
        if !networks.is_empty() {
            let at = in_use.index(networks.len() + 1);
            if let Some(net) = networks.get_mut(at) {
                net.connected = !joining;
                net.joining = joining;
            }
        }
        let fits: Vec<WifiNetwork> = networks
            .iter()
            .filter(|net| net.ssid == ssid && security.as_ref().is_none_or(|kind| *kind == net.security))
            .cloned()
            .collect();
        let port = Port {
            while_waiting: |port| {
                for net in &mut port.wifi.borrow_mut().as_mut().unwrap().networks {
                    net.connected |= std::mem::take(&mut net.joining);
                }
            },
            ..Port::new(networks)
        };
        let args = NetworkConnectArgs { security, ..join(&ssid) };
        let ask: &dyn PassphrasePort = if asked { &port } else { &NoPassphrasePrompt };
        let result = connect_with(&args, typed.then(|| secret(TYPED)), ask, &port);
        let told = format!("{result:?}");
        prop_assert!(!told.contains(TYPED));
        match port.calls().as_slice() {
            [] => prop_assert!(result.is_err() || fits[0].in_use()),
            [call] => {
                prop_assert_eq!(fits.len(), 1);
                prop_assert!(!fits[0].in_use());
                let secret = fits[0].needs_passphrase();
                prop_assert!(!secret || typed || asked);
                prop_assert_eq!(
                    call,
                    &format!("connect wlan0 {ssid}/{} {secret}", fits[0].security.as_str())
                );
                prop_assert!(result.is_ok());
            }
            _ => prop_assert!(false, "at most one network is joined"),
        }
        if result.is_ok() {
            prop_assert_eq!(fits.len(), 1);
            prop_assert!(!typed || fits[0].needs_passphrase());
        }
        if let [net] = fits.as_slice() && typed && net.security != WifiSecurity::Psk {
            prop_assert_eq!(result.unwrap_err().kind, ErrorKind::InvalidInput);
        }
        prop_assert!(port.asked.get() <= u32::from(!typed && asked && fits.len() == 1 && fits[0].needs_passphrase()));
    }

    #[test]
    fn a_passphrase_file_gives_back_exactly_a_line_that_wpa_takes(
        line in prop_oneof![
            prop::collection::vec(b' '..=b'~', 0..70),
            prop::collection::vec(any::<u8>(), 0..70),
        ],
        newline in any::<bool>(),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret");
        let mut held = line.clone();
        if newline {
            held.push(b'\n');
        }
        std::fs::write(&path, &held).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let read = passphrase::read_file(path.to_str().unwrap());
        let line = if newline { &line[..] } else { line.strip_suffix(b"\n").unwrap_or(&line) };
        let takes = (8..=63).contains(&line.len()) && line.iter().all(|byte| (0x20..0x7f).contains(byte));
        match read {
            Ok(secret) => {
                prop_assert!(takes);
                prop_assert_eq!(secret.as_bytes(), line);
            }
            Err(err) => {
                prop_assert!(!takes);
                prop_assert_eq!(err.kind, ErrorKind::InvalidInput);
            }
        }
    }

    #[test]
    fn no_error_repeats_what_the_bus_said(detail in "[a-z]{12}", name in "[A-Za-z.]{0,30}") {
        for doing in [Doing::Reading, Doing::Joining, Doing::JoiningSaved, Doing::JoiningOpen, Doing::JoiningOther, Doing::Scanning, Doing::Leaving, Doing::Forgetting, Doing::Powering] {
            for raw in [format!("{name}: {detail}"), format!("net.connman.iwd.Failed: {detail}")] {
                prop_assert!(!explain(doing, &raw).message.contains(&detail));
            }
        }
    }
}

#[test]
fn a_passphrase_file_must_be_a_private_regular_file_of_ones_own() {
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name).to_str().unwrap().to_owned();
    let write = |name: &str, mode: u32| {
        std::fs::write(at(name), TYPED).unwrap();
        std::fs::set_permissions(at(name), std::fs::Permissions::from_mode(mode)).unwrap();
        at(name)
    };
    for mode in [0o600, 0o400] {
        assert_eq!(
            passphrase::read_file(&write(&format!("good-{mode}"), mode))
                .unwrap()
                .as_bytes(),
            TYPED.as_bytes()
        );
    }
    let good = write("good", 0o600);
    std::os::unix::fs::symlink(&good, at("link")).unwrap();
    std::fs::create_dir(at("folder")).unwrap();
    std::fs::set_permissions(at("folder"), std::fs::Permissions::from_mode(0o700)).unwrap();
    rustix::fs::mknodat(
        rustix::fs::CWD,
        at("pipe"),
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::from_raw_mode(0o600),
        0,
    )
    .unwrap();
    let mut refused = vec![at("link"), at("folder"), at("pipe"), at("absent"), TYPED.to_owned()];
    refused.extend([0o640, 0o604, 0o620, 0o610].map(|mode| write(&format!("open-{mode}"), mode)));
    refused.push("/dev/null".into());
    for path in refused {
        let err = passphrase::read_file(&path).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput, "{path}");
        assert!(
            !err.message.contains(TYPED) && !err.message.contains(&path),
            "{}",
            err.message
        );
    }
}

#[test]
fn the_answer_is_written_without_a_bus_path_and_reads_back_the_same() {
    let port = Port::new(vec![known("Home"), network("Cafe", WifiSecurity::Open)]);
    let snapshot = NetworkSnapshot::from(port.read());
    let value = serde_json::to_value(&snapshot).unwrap();
    assert_eq!(
        value["wifi"],
        serde_json::json!({
            "status": "available", "adapter": "wlan0", "powered": true, "scanning": false, "addresses": [],
            "networks": [
                {"ssid": "Home", "security": "psk", "signal_dbm": -50, "connected": false, "joining": false, "known": true},
                {"ssid": "Cafe", "security": "open", "signal_dbm": -50, "connected": false, "joining": false, "known": false}
            ]
        })
    );
    assert_eq!(serde_json::from_value::<NetworkSnapshot>(value).unwrap(), snapshot);
}

#[test]
fn parses_ethernet_and_separates_wireless_and_loopback() {
    let json = r#"[
        {"ifname":"lo","operstate":"UNKNOWN","link_type":"loopback","flags":["LOOPBACK","UP"],"addr_info":[{"family":"inet","local":"127.0.0.1","prefixlen":8,"scope":"host"}]},
        {"ifname":"eth0","operstate":"UP","link_type":"ether","address":"52:54:00:12:34:56","flags":["BROADCAST","UP","LOWER_UP"],"addr_info":[
            {"family":"inet","local":"10.0.2.15","prefixlen":24,"scope":"global"},
            {"family":"inet6","local":"fe80::5054:ff:fe12:3456","prefixlen":64,"scope":"link"}
        ]},
        {"ifname":"enp2s0","operstate":"DOWN","link_type":"ether","address":"aa:bb:cc:dd:ee:ff","flags":["NO-CARRIER","BROADCAST"],"addr_info":[]},
        {"ifname":"usb0","operstate":"UNKNOWN","link_type":"ether","flags":["UP","LOWER_UP"]},
        {"ifname":"tun0","operstate":"UNKNOWN","link_type":"none"},
        {"ifname":"wlan0","operstate":"UP","link_type":"ether","address":"11:22:33:44:55:66","flags":["UP","LOWER_UP"],"addr_info":[
            {"family":"inet","local":"192.0.2.42","prefixlen":24,"scope":"global"}
        ]}
    ]"#;
    let found = wired::parse(json, &HashSet::from(["wlan0".to_owned()]));
    let link = |name: &str, state, addresses: &[&str], mac: Option<&str>| EthernetInterface {
        name: name.into(),
        state,
        addresses: addresses.iter().map(|address| (*address).to_owned()).collect(),
        mac: mac.map(str::to_owned),
    };
    assert_eq!(
        found.wired,
        [
            link("enp2s0", LinkState::Down, &[], Some("aa:bb:cc:dd:ee:ff")),
            link("eth0", LinkState::Up, &["10.0.2.15/24"], Some("52:54:00:12:34:56")),
            link("usb0", LinkState::Up, &[], None),
        ]
    );
    assert_eq!(found.addresses["wlan0"], ["192.0.2.42/24"]);
    assert_eq!(wired::parse("not json", &HashSet::new()), wired::Interfaces::default());
}

fn text(value: &str) -> OwnedValue {
    Value::from(value).try_to_owned().unwrap()
}

fn flag(value: bool) -> OwnedValue {
    Value::from(value).try_to_owned().unwrap()
}

fn path(value: &str) -> OwnedValue {
    Value::from(ObjectPath::try_from(value).unwrap())
        .try_to_owned()
        .unwrap()
}

fn put(objects: &mut ManagedObjects, at: &str, interface: &str, props: Vec<(&str, OwnedValue)>) {
    objects
        .entry(OwnedObjectPath::try_from(at).unwrap())
        .or_default()
        .insert(
            interface.into(),
            props
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        );
}

const DEVICE: &str = "/net/connman/iwd/0/2";
const STUDIO: &str = "/net/connman/iwd/0/2/net_studio";

fn machine(state: &str) -> ManagedObjects {
    let mut objects = ManagedObjects::new();
    put(
        &mut objects,
        DEVICE,
        "net.connman.iwd.Device",
        vec![("Name", text("wlan0")), ("Powered", flag(true))],
    );
    put(
        &mut objects,
        DEVICE,
        "net.connman.iwd.Station",
        vec![
            ("State", text(state)),
            ("Scanning", flag(false)),
            ("ConnectedNetwork", path(STUDIO)),
        ],
    );
    put(
        &mut objects,
        STUDIO,
        "net.connman.iwd.Network",
        vec![
            ("Name", text("StudioNet")),
            ("Type", text("psk")),
            ("Connected", flag(true)),
            ("Device", path(DEVICE)),
            ("KnownNetwork", path("/net/connman/iwd/known_studio")),
        ],
    );
    put(
        &mut objects,
        "/net/connman/iwd/0/2/net_cafe",
        "net.connman.iwd.Network",
        vec![
            ("Name", text("GuestOpen")),
            ("Type", text("open")),
            ("Connected", flag(false)),
            ("Device", path(DEVICE)),
        ],
    );
    put(
        &mut objects,
        "/net/connman/iwd/0/9/net_other",
        "net.connman.iwd.Network",
        vec![
            ("Name", text("OtherAdapter")),
            ("Type", text("psk")),
            ("Device", path("/net/connman/iwd/0/9")),
        ],
    );
    for (at, name) in [("known_studio", "StudioNet"), ("known_away", "Away")] {
        put(
            &mut objects,
            &format!("/net/connman/iwd/{at}"),
            "net.connman.iwd.KnownNetwork",
            vec![("Name", text(name)), ("Type", text("psk"))],
        );
    }
    objects
}

fn read(objects: &ManagedObjects) -> Result<WifiStation, ActionError> {
    let signals = HashMap::from([
        (STUDIO.to_owned(), -5200),
        ("/net/connman/iwd/0/2/net_cafe".to_owned(), -4100),
    ]);
    let addresses = HashMap::from([("wlan0".to_owned(), vec!["192.0.2.10/24".to_owned()])]);
    parse(objects, &signals, &addresses).wifi
}

#[test]
fn iwds_objects_give_the_networks_of_the_adapter_and_every_saved_one() {
    let station = read(&machine("connected")).unwrap();
    assert_eq!(
        station,
        WifiStation {
            adapter: "wlan0".into(),
            powered: true,
            scanning: false,
            connected_ssid: Some("StudioNet".into()),
            addresses: vec!["192.0.2.10/24".into()],
            networks: vec![
                WifiNetwork {
                    signal_dbm: Some(-52),
                    connected: true,
                    ..known("StudioNet")
                },
                WifiNetwork {
                    signal_dbm: Some(-41),
                    ..network("GuestOpen", WifiSecurity::Open)
                },
            ],
        }
    );
    let found = parse(&machine("connected"), &HashMap::new(), &HashMap::new());
    assert_eq!(
        found.saved,
        [
            NetworkName::new("Away", WifiSecurity::Psk),
            NetworkName::new("StudioNet", WifiSecurity::Psk)
        ]
    );
}

#[test]
fn a_network_saved_under_a_providers_name_is_saved_under_its_own() {
    let mut objects = machine("connected");
    for (at, name, provider) in [("net_pass", "Airport", "Provider"), ("net_same", "Station", "Station")] {
        let known = format!("/net/connman/iwd/known_{at}");
        put(
            &mut objects,
            &format!("{DEVICE}/{at}"),
            "net.connman.iwd.Network",
            vec![
                ("Name", text(name)),
                ("Type", text("8021x")),
                ("Device", path(DEVICE)),
                ("KnownNetwork", path(&known)),
            ],
        );
        put(
            &mut objects,
            &known,
            "net.connman.iwd.KnownNetwork",
            vec![("Name", text(provider)), ("Type", text("hotspot"))],
        );
    }
    let saved = parse(&objects, &HashMap::new(), &HashMap::new()).saved;
    let hotspot = WifiSecurity::Other("hotspot".into());
    assert_eq!(
        saved,
        [
            NetworkName::new("Airport", WifiSecurity::Enterprise),
            NetworkName::new("Away", WifiSecurity::Psk),
            NetworkName::new("Provider", hotspot),
            NetworkName::new("Station", WifiSecurity::Enterprise),
            NetworkName::new("StudioNet", WifiSecurity::Psk),
        ]
    );
}

#[test]
fn a_network_still_being_joined_is_not_connected_yet() {
    for (state, connected) in [
        ("connecting", false),
        ("connecting (auto)", false),
        ("disconnecting", false),
        ("disconnected", false),
        ("connected", true),
        ("roaming", true),
    ] {
        let station = read(&machine(state)).unwrap();
        assert_eq!(station.connected_ssid.is_some(), connected, "{state}");
        assert_eq!(station.networks.iter().any(|net| net.connected), connected, "{state}");
        let joining = station.networks.iter().find(|net| net.joining).map(WifiNetwork::name);
        let expected = NetworkName::new("StudioNet", WifiSecurity::Psk);
        assert_eq!(joining, state.starts_with("connecting").then_some(expected), "{state}");
    }
}

#[test]
fn an_adapter_that_is_off_is_found_without_its_station_and_one_that_is_on_comes_first() {
    let mut objects = ManagedObjects::new();
    assert!(read(&objects).unwrap_err().message.contains("No Wi-Fi adapter"));
    let device = |name: &str, on: bool| vec![("Name", text(name)), ("Powered", flag(on))];
    put(&mut objects, DEVICE, "net.connman.iwd.Device", device("wlan0", false));
    let station = read(&objects).unwrap();
    assert!(!station.powered && station.networks.is_empty());
    assert_eq!(station.adapter, "wlan0");

    let second = "/net/connman/iwd/1/4";
    put(&mut objects, second, "net.connman.iwd.Device", device("wlan1", true));
    assert_eq!(read(&objects).unwrap().adapter, "wlan0");
    put(&mut objects, second, "net.connman.iwd.Station", vec![]);
    assert_eq!(read(&objects).unwrap().adapter, "wlan1");

    objects.remove(&OwnedObjectPath::try_from(DEVICE).unwrap());
    objects
        .get_mut(&OwnedObjectPath::try_from(second).unwrap())
        .unwrap()
        .remove("net.connman.iwd.Station");
    assert_eq!(read(&objects).unwrap_err().kind, ErrorKind::Unavailable);
}

#[test]
fn every_error_iwd_names_is_told_in_these_words_and_as_this_kind() {
    const NOT_RUNNING: (&str, ErrorKind) = ("Wi-Fi service (iwd) is not running.", ErrorKind::Unavailable);
    const IN_PROGRESS: (&str, ErrorKind) = ("A Wi-Fi operation is already in progress.", ErrorKind::Unavailable);
    const BUSY: (&str, ErrorKind) = ("Wi-Fi adapter is busy. Try again in a moment.", ErrorKind::Unavailable);
    const REJECTED: (&str, ErrorKind) = (
        "Passphrase format was rejected by the network.",
        ErrorKind::InvalidInput,
    );
    const CANCELED: (&str, ErrorKind) = ("Wi-Fi connection was canceled.", ErrorKind::IoError);
    const FAILED: (&str, ErrorKind) = (
        "Could not connect to this Wi-Fi network. Check the passphrase and signal.",
        ErrorKind::IoError,
    );
    const DENIED: (&str, ErrorKind) = (
        "Permission denied by iwd. Your account must belong to the netdev group.",
        ErrorKind::PermissionDenied,
    );
    const OTHER: (&str, ErrorKind) = (
        "Wi-Fi request failed. Try refreshing the network list.",
        ErrorKind::IoError,
    );
    for (raw, said) in [
        ("net.connman.iwd.InProgress", IN_PROGRESS),
        ("net.connman.iwd.Busy", BUSY),
        ("net.connman.iwd.InvalidArguments", REJECTED),
        ("net.connman.iwd.InvalidFormat", REJECTED),
        ("net.connman.iwd.Canceled", CANCELED),
        ("net.connman.iwd.Aborted", CANCELED),
        ("NET.CONNMAN.IWD.FAILED", FAILED),
        ("net.connman.iwd.Failed: Operation failed", FAILED),
        ("", OTHER),
        ("net.connman.iwd.NotConnected", OTHER),
        ("net.connman.iwd.NoAgent", FAILED),
        ("org.bluez.Error.Failed", OTHER),
        ("org.freedesktop.DBus.Error.NoReply", OTHER),
        ("org.freedesktop.DBus.Error.ServiceUnknown", NOT_RUNNING),
        ("ORG.FREEDESKTOP.DBUS.ERROR.NAMEHASNOOWNER", NOT_RUNNING),
        (
            "org.freedesktop.DBus.Error.ServiceUnknown: net.connman.iwd.Failed",
            NOT_RUNNING,
        ),
        ("org.freedesktop.DBus.Error.AccessDenied", DENIED),
        ("Permission denied", DENIED),
        ("net.connman.iwd.Busy: AccessDenied", BUSY),
    ] {
        let err = explain(Doing::Joining, raw);
        assert_eq!((err.message.as_str(), err.kind), said, "{raw:?}");
    }
    for raw in ["net.connman.iwd.Failed", "net.connman.iwd.NoAgent"] {
        let err = explain(Doing::JoiningSaved, raw);
        assert_eq!(err.kind, ErrorKind::IoError);
        assert!(err.message.contains("forget the network"), "{}", err.message);
    }
    assert_eq!(
        explain(Doing::JoiningOther, "net.connman.iwd.NoAgent").message,
        "iwd needs a secret for this network that it has not saved. Check its provisioning file."
    );
    for doing in [
        Doing::Reading,
        Doing::JoiningOpen,
        Doing::JoiningOther,
        Doing::Scanning,
        Doing::Leaving,
        Doing::Forgetting,
        Doing::Powering,
    ] {
        assert_eq!(
            explain(doing, "org.freedesktop.DBus.Error.AccessDenied").message,
            DENIED.0
        );
        for raw in ["net.connman.iwd.Failed", "net.connman.iwd.InvalidArguments"] {
            assert!(
                !explain(doing, raw).message.to_lowercase().contains("passphrase"),
                "{doing:?}"
            );
        }
    }
}

fn stand_in(security: WifiSecurity) -> (tempfile::TempDir, FakeIwd) {
    let dir = tempfile::tempdir().unwrap();
    let state = FakeState {
        powered: true,
        networks: vec![FakeNetwork {
            ssid: "Home".into(),
            security,
            known: false,
            passphrase: TYPED.into(),
        }],
        ..FakeState::default()
    };
    let iwd = FakeIwd::listen(&dir.path().join("bus"), state).unwrap();
    (dir, iwd)
}

fn client(iwd: &FakeIwd, connect: Duration) -> SystemNetwork {
    let limits = Limits {
        connect,
        ..Limits::default()
    };
    client_within(iwd, limits)
}

fn client_within(iwd: &FakeIwd, limits: Limits) -> SystemNetwork {
    let address = iwd.address().to_owned();
    SystemNetwork::through(
        Box::new(move || zbus::blocking::connection::Builder::address(address.as_str())),
        limits,
    )
}

fn requests(iwd: &FakeIwd, last: &str) -> Vec<String> {
    for _ in 0..200 {
        if iwd.state().requests.iter().any(|request| request == last) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    iwd.state().requests.clone()
}

#[test]
fn iwd_gets_the_passphrase_once_for_the_network_being_joined_and_the_agent_is_withdrawn() {
    let (_dir, iwd) = stand_in(WifiSecurity::Psk);
    let net = client(&iwd, Duration::from_secs(20));
    let joined = connect_with(&join("Home"), Some(secret(TYPED)), &NoPassphrasePrompt, &net).unwrap();
    let WifiState::Available(station) = joined.wifi else {
        panic!("Wi-Fi is there")
    };
    assert_eq!(station.connected_ssid.as_deref(), Some("Home"));
    assert_eq!(
        (station.adapter.as_str(), station.networks[0].signal_dbm),
        ("wlan7", Some(-40))
    );
    assert_eq!(
        requests(&iwd, "unregister"),
        [
            "register",
            "connect 0",
            "answered other=false right=true again=false",
            "unregister"
        ]
    );
}

#[test]
fn a_wrong_passphrase_is_a_plain_failure_and_the_agent_is_withdrawn() {
    let (_dir, iwd) = stand_in(WifiSecurity::Psk);
    let net = client(&iwd, Duration::from_secs(20));
    let err = connect_with(
        &join("Home"),
        Some(secret("wrong-passphrase")),
        &NoPassphrasePrompt,
        &net,
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::IoError);
    assert_eq!(
        err.message,
        "Could not connect to this Wi-Fi network. Check the passphrase and signal."
    );
    assert_eq!(requests(&iwd, "unregister").last().unwrap(), "unregister");
    assert_eq!(iwd.state().connected, None);
}

#[test]
fn a_saved_passphrase_that_no_longer_fits_is_explained_each_time_iwd_refuses_it() {
    let (_dir, iwd) = stand_in(WifiSecurity::Psk);
    iwd.state().networks[0].known = true;
    iwd.state().stale = true;
    let net = client(&iwd, Duration::from_secs(20));
    for _ in 0..2 {
        let err = connect_with(&join("Home"), None, &NoPassphrasePrompt, &net).unwrap_err();
        assert_eq!(err.kind, ErrorKind::IoError);
        for part in ["saved passphrase may be out of date", "forget the network"] {
            assert!(err.message.contains(part), "{}", err.message);
        }
    }
    assert_eq!(iwd.state().requests, ["connect 0", "connect 0"]);
}

#[test]
fn a_join_iwd_began_itself_is_stopped_and_an_idle_station_is_told_to_stay_off() {
    let (_dir, iwd) = stand_in(WifiSecurity::Psk);
    iwd.state().networks[0].known = true;
    iwd.state().joining = Some(0);
    let net = client(&iwd, Duration::from_secs(20));
    let named = NetworkDisconnectArgs {
        ssid: Some("Home".into()),
        ..Default::default()
    };
    disconnect_with(&named, &net).unwrap();
    assert_eq!(iwd.state().joining, None);
    disconnect_with(&NetworkDisconnectArgs::default(), &net).unwrap();
    assert_eq!(iwd.state().requests, ["disconnect", "disconnect"]);
}

#[test]
fn a_join_that_never_ends_is_given_up_and_iwd_is_asked_to_stop() {
    let (_dir, iwd) = stand_in(WifiSecurity::Psk);
    iwd.state().stuck = true;
    let net = client(&iwd, Duration::from_millis(400));
    let err = connect_with(&join("Home"), Some(secret(TYPED)), &NoPassphrasePrompt, &net).unwrap_err();
    assert_eq!(err.kind, ErrorKind::IoError);
    for part in ["asked to stop", "joins no network by itself"] {
        assert!(err.message.contains(part), "{}", err.message);
    }
    let requests = requests(&iwd, "unregister");
    for request in ["disconnect", "unregister"] {
        assert!(requests.iter().any(|made| made == request), "{requests:?}");
    }
    assert!(CONNECT_LIMIT < Duration::from_secs(60));
}

#[test]
fn a_join_iwd_cannot_be_asked_to_stop_is_said_to_go_on() {
    let (_dir, iwd) = stand_in(WifiSecurity::Psk);
    iwd.state().stuck = true;
    iwd.state().silent = vec!["Disconnect"];
    let limits = Limits {
        call: Duration::from_millis(400),
        connect: Duration::from_millis(400),
    };
    let net = client_within(&iwd, limits);
    let err = connect_with(&join("Home"), Some(secret(TYPED)), &NoPassphrasePrompt, &net).unwrap_err();
    iwd.state().stuck = false;
    assert_eq!(err.kind, ErrorKind::IoError);
    for part in ["may still be joining", "crowbar network get"] {
        assert!(err.message.contains(part), "{}", err.message);
    }
    for part in ["was asked to stop", "by itself"] {
        assert!(!err.message.contains(part), "{}", err.message);
    }
    assert!(iwd.state().requests.iter().any(|made| made == "unanswered Disconnect"));
}

#[test]
fn an_iwd_that_does_not_take_the_agent_is_given_up_long_before_a_join_would_be() {
    let (_dir, iwd) = stand_in(WifiSecurity::Psk);
    iwd.state().silent = vec!["RegisterAgent"];
    let limits = Limits {
        call: Duration::from_millis(400),
        connect: Duration::from_secs(60),
    };
    let net = client_within(&iwd, limits);
    let began = Instant::now();
    let err = connect_with(&join("Home"), Some(secret(TYPED)), &NoPassphrasePrompt, &net).unwrap_err();
    assert!(began.elapsed() < Duration::from_secs(30), "{:?}", began.elapsed());
    assert_eq!(err.kind, ErrorKind::Unavailable);
    assert_eq!(err.message, "Wi-Fi service (iwd) did not answer in time.");
    assert_eq!(requests(&iwd, "unregister"), ["unanswered RegisterAgent", "unregister"]);
    let Limits { call, connect } = Limits::default();
    assert_eq!((call, connect), (Duration::from_secs(10), CONNECT_LIMIT));
}

#[test]
fn a_failed_join_speaks_of_a_passphrase_only_where_the_network_takes_one() {
    for (security, part) in [
        (WifiSecurity::Open, "Check the signal"),
        (WifiSecurity::Enterprise, "provisioning file"),
    ] {
        let (_dir, iwd) = stand_in(security);
        iwd.state().networks[0].known = true;
        iwd.state().stale = true;
        let net = client(&iwd, Duration::from_secs(20));
        let err = connect_with(&join("Home"), None, &NoPassphrasePrompt, &net).unwrap_err();
        assert_eq!(err.kind, ErrorKind::IoError);
        assert!(err.message.contains(part), "{}", err.message);
        assert!(!err.message.contains("passphrase"), "{}", err.message);
    }
}

#[test]
fn an_ip_that_never_ends_is_stopped_and_counts_as_one_that_failed() {
    const LINKS: &str = r#"[{"ifname":"eth0","operstate":"UP","link_type":"ether"}]"#;
    let dir = tempfile::tempdir().unwrap();
    let started = dir.path().join("pid");
    let ip = |rest: &str| {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", &format!("echo $$ > \"$0\"; echo '{LINKS}'; {rest}")])
            .arg(&started);
        command
    };
    let read = |rest: &str, limit| wired::read_from(ip(rest), limit, &HashSet::new());
    assert_eq!(read("exit 0", Duration::from_secs(30)).wired.len(), 1);
    assert_eq!(read("exit 1", Duration::from_secs(30)), wired::Interfaces::default());
    let began = Instant::now();
    let limit = Duration::from_secs(1);
    assert_eq!(read("exec sleep 60", limit), wired::Interfaces::default());
    assert!(began.elapsed() < Duration::from_secs(30), "{:?}", began.elapsed());
    let pid = std::fs::read_to_string(&started).unwrap();
    assert!(!std::path::Path::new("/proc").join(pid.trim()).exists());
}

#[test]
fn the_other_changes_reach_iwd_and_are_read_back() {
    let (_dir, iwd) = stand_in(WifiSecurity::Open);
    let net = client(&iwd, Duration::from_secs(20));
    let wifi = |snapshot: NetworkSnapshot| match snapshot.wifi {
        WifiState::Available(station) => station,
        WifiState::Unavailable { reason } => panic!("{reason}"),
    };
    let joined = wifi(connect_with(&join("Home"), None, &NoPassphrasePrompt, &net).unwrap());
    assert!(joined.networks[0].connected && joined.networks[0].known);
    let left = wifi(disconnect_with(&NetworkDisconnectArgs::default(), &net).unwrap());
    assert_eq!(left.connected_ssid, None);
    scan_with(&NetworkScanArgs::default(), &net).unwrap();
    let off = wifi(set_with(&NetworkSetArgs { powered: false }, &net).unwrap());
    assert!(!off.powered && off.networks.is_empty());
    let args = NetworkForgetArgs {
        ssid: "Home".into(),
        security: Some(WifiSecurity::Open),
        adapter: None,
    };
    forget_with(&args, None, &net).unwrap();
    let on = wifi(set_with(&NetworkSetArgs { powered: true }, &net).unwrap());
    assert!(on.powered && !on.networks[0].known);
    assert_eq!(
        iwd.state().requests,
        [
            "connect 0",
            "disconnect",
            "scan",
            "powered false",
            "forget 0",
            "powered true"
        ]
    );
}

#[test]
fn a_bus_that_is_not_there_leaves_wifi_unavailable_and_get_still_answers() {
    let net = SystemNetwork::through(
        Box::new(|| zbus::blocking::connection::Builder::address("unix:path=/nonexistent/bus")),
        Limits::default(),
    );
    let WifiState::Unavailable { reason } = NetworkSnapshot::from(net.read()).wifi else {
        panic!("there is no bus")
    };
    assert_eq!(reason, "System D-Bus is unavailable on this machine.");
}
