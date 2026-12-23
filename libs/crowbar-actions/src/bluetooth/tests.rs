// SPDX-License-Identifier: MIT
use super::fake::{Asked, FakeBluez};
use super::*;
use crate::ErrorKind;
use crate::bluez;
use crate::dbus_props::ManagedObjects;
use proptest::prelude::*;
use std::collections::HashMap;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const ADAPTER: &str = "02:00:00:00:00:02";
const DEVICE: &str = "02:00:00:00:00:1A";
const NAME: &str = "Studio Headphones";
const REMOVED: &str = "The Bluetooth adapter was removed.";

fn device(paired: bool, connected: bool) -> BluetoothDevice {
    BluetoothDevice {
        address: DEVICE.into(),
        name: NAME.into(),
        icon: Some("audio-headset".into()),
        paired,
        trusted: paired,
        connected,
        signal_dbm: Some(-50),
        battery_percent: None,
    }
}

fn snapshot(powered: bool, devices: Vec<BluetoothDevice>) -> BluetoothSnapshot {
    BluetoothSnapshot {
        adapter: Some(BluetoothAdapter {
            name: "Desk".into(),
            address: ADAPTER.into(),
            powered,
            scanning: false,
        }),
        devices,
    }
}

fn bluez(paired: bool, connected: bool) -> FakeBluez {
    FakeBluez::new(snapshot(true, vec![device(paired, connected)]))
}

fn args() -> BluetoothDeviceArgs {
    BluetoothDeviceArgs {
        address: DEVICE.into(),
        name: Some(NAME.into()),
    }
}

fn power(powered: bool) -> BluetoothSetArgs {
    BluetoothSetArgs { powered, adapter: None }
}

fn asked(call: DeviceCall) -> Asked {
    Asked::Call(call, DEVICE.into())
}

type DeviceAct = fn(&BluetoothDeviceArgs, &mut FakeBluez) -> Result<BluetoothSnapshot, ActionError>;
const DEVICE_ACTS: [DeviceAct; 4] = [pair_with, connect_with, disconnect_with, remove_with];

/// A BlueZ that loses its adapter or stops as it is asked to take an agent.
struct LosesOnAgent(FakeBluez, BluetoothSnapshot, Option<Fault>);

impl BluezPort for LosesOnAgent {
    fn read(&mut self) -> Result<Radio, Fault> {
        self.0.read()
    }
    fn set_powered(&mut self, adapter: &str, powered: bool) -> Result<(), Fault> {
        self.0.set_powered(adapter, powered)
    }
    fn start_discovery(&mut self, adapter: &str) -> Result<(), Fault> {
        self.0.start_discovery(adapter)
    }
    fn stop_discovery(&mut self, adapter: &str) {
        self.0.stop_discovery(adapter);
    }
    fn register_agent(&mut self, _: &str) -> Result<(), Fault> {
        self.0.show(self.1.clone());
        self.0.stop(self.2);
        Err(Fault::Other)
    }
    fn unregister_agent(&mut self) {
        self.0.unregister_agent();
    }
    fn trust(&mut self, device: &str) -> Result<(), Fault> {
        self.0.trust(device)
    }
    fn begin(&mut self, device: &str, call: DeviceCall) -> Result<(), Fault> {
        self.0.begin(device, call)
    }
    fn answer(&mut self, wait: Duration) -> Option<Result<(), Fault>> {
        self.0.answer(wait)
    }
    fn give_up(&mut self, device: &str, call: DeviceCall) {
        self.0.give_up(device, call);
    }
    fn remove(&mut self, adapter: &str, device: &str) -> Result<(), Fault> {
        self.0.remove(adapter, device)
    }
    fn pause(&mut self, time: Duration) {
        self.0.pause(time);
    }
}

#[derive(Debug, Clone, Copy)]
enum Loss {
    Adapter,
    Device,
    Service,
}

type Interfaces<'a> = &'a [(&'a str, &'a [(&'a str, Value<'a>)])];

fn objects(list: &[(&str, Interfaces<'_>)]) -> ManagedObjects {
    let owned = |value: &Value<'_>| -> OwnedValue { value.try_to_owned().unwrap() };
    list.iter()
        .map(|(path, interfaces)| {
            let interfaces = interfaces.iter().map(|(name, props)| {
                let props: HashMap<_, _> = props
                    .iter()
                    .map(|(key, value)| ((*key).to_owned(), owned(value)))
                    .collect();
                ((*name).to_owned(), props)
            });
            (OwnedObjectPath::try_from(*path).unwrap(), interfaces.collect())
        })
        .collect()
}

fn path(path: &str) -> Value<'_> {
    ObjectPath::try_from(path).unwrap().into()
}

#[test]
fn the_first_adapter_is_the_one_with_the_lowest_number() {
    let adapter = |address: &'static str| [("Address", Value::from(address))];
    let (second, tenth) = (adapter("02:00:00:00:00:03"), adapter("02:00:00:00:00:0B"));
    let radio = Radio::read(&objects(&[
        ("/org/bluez/hci10", &[(bluez::ADAPTER_INTERFACE, &tenth)]),
        ("/org/bluez/hci2", &[(bluez::ADAPTER_INTERFACE, &second)]),
    ]));
    assert_eq!(radio.snapshot().adapter.unwrap().address, "02:00:00:00:00:03");
}

#[test]
fn a_battery_level_that_is_no_percentage_is_left_out() {
    let hci = "/org/bluez/hci0";
    for (level, percent) in [(0u8, Some(0)), (100, Some(100)), (101, None), (u8::MAX, None)] {
        let radio = Radio::read(&objects(&[
            (hci, &[(bluez::ADAPTER_INTERFACE, &[("Address", ADAPTER.into())])]),
            (
                "/org/bluez/hci0/dev_1",
                &[
                    (
                        bluez::DEVICE_INTERFACE,
                        &[("Adapter", path(hci)), ("Address", DEVICE.into())],
                    ),
                    (bluez::BATTERY_INTERFACE, &[("Percentage", level.into())]),
                ],
            ),
        ]));
        assert_eq!(radio.snapshot().devices[0].battery_percent, percent, "{level}");
    }
}

#[test]
fn a_device_that_vanishes_as_it_connects_is_out_of_range_and_as_it_disconnects_is_gone() {
    let mut fake = bluez(true, false);
    fake.ignore(asked(DeviceCall::Connect));
    fake.after(SETTLE_EVERY, |radio| radio.devices.clear());
    let error = connect_with(&args(), &mut fake).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unavailable);
    assert!(error.message.contains("out of range"), "{error}");
    assert_eq!(fake.waited(), SETTLE_EVERY);
    let mut fake = bluez(true, true);
    fake.ignore(asked(DeviceCall::Disconnect));
    fake.after(SETTLE_EVERY, |radio| radio.devices.clear());
    assert!(disconnect_with(&args(), &mut fake).unwrap().devices.is_empty());
    let mut fake = bluez(true, true);
    fake.never_answer(DeviceCall::Disconnect);
    fake.after(WATCH_EVERY, |radio| radio.devices.clear());
    assert!(disconnect_with(&args(), &mut fake).unwrap().devices.is_empty());
}

#[test]
fn a_reading_lists_the_first_adapters_devices_from_the_connected_ones_to_the_weakest_signal() {
    let first = "/org/bluez/hci0";
    let radio = Radio::read(&objects(&[
        ("/org/bluez", &[(bluez::AGENT_MANAGER_INTERFACE, &[])]),
        (
            "/org/bluez/hci1",
            &[(bluez::ADAPTER_INTERFACE, &[("Alias", "Second".into())])],
        ),
        (
            first,
            &[(
                bluez::ADAPTER_INTERFACE,
                &[
                    ("Name", "machine".into()),
                    ("Alias", "Desk".into()),
                    ("Address", ADAPTER.into()),
                    ("Powered", true.into()),
                    ("Discovering", true.into()),
                    ("PowerState", "on".into()),
                ],
            )],
        ),
        (
            "/org/bluez/hci0/dev_1",
            &[(
                bluez::DEVICE_INTERFACE,
                &[
                    ("Adapter", path(first)),
                    ("Address", "02:00:00:00:00:11".into()),
                    ("Alias", "Far Mouse".into()),
                    ("RSSI", (-90i16).into()),
                ],
            )],
        ),
        (
            "/org/bluez/hci0/dev_2",
            &[(
                bluez::DEVICE_INTERFACE,
                &[
                    ("Adapter", path(first)),
                    ("Address", "02:00:00:00:00:12".into()),
                    ("Alias", " ".into()),
                    ("RSSI", (-40i16).into()),
                ],
            )],
        ),
        (
            "/org/bluez/hci0/dev_3",
            &[(
                bluez::DEVICE_INTERFACE,
                &[
                    ("Adapter", path(first)),
                    ("Address", "02:00:00:00:00:13".into()),
                    ("Name", "Keyboard".into()),
                    ("Paired", true.into()),
                    ("Trusted", true.into()),
                ],
            )],
        ),
        (
            "/org/bluez/hci0/dev_4",
            &[
                (
                    bluez::DEVICE_INTERFACE,
                    &[
                        ("Adapter", path(first)),
                        ("Address", "02:00:00:00:00:1a".into()),
                        ("Alias", NAME.into()),
                        ("Icon", "audio-headset".into()),
                        ("Paired", true.into()),
                        ("Connected", true.into()),
                    ],
                ),
                (bluez::BATTERY_INTERFACE, &[("Percentage", 85u8.into())]),
            ],
        ),
        (
            "/org/bluez/hci0/dev_5",
            &[(
                bluez::DEVICE_INTERFACE,
                &[("Adapter", path(first)), ("Alias", "No address".into())],
            )],
        ),
        (
            "/org/bluez/hci1/dev_6",
            &[(
                bluez::DEVICE_INTERFACE,
                &[
                    ("Adapter", path("/org/bluez/hci1")),
                    ("Address", "02:00:00:00:00:16".into()),
                ],
            )],
        ),
    ]));
    assert!(!radio.adapter.as_ref().unwrap().blocked);
    let shown = radio.snapshot();
    assert_eq!(
        shown.adapter,
        Some(BluetoothAdapter {
            name: "Desk".into(),
            address: ADAPTER.into(),
            powered: true,
            scanning: true,
        })
    );
    let names: Vec<_> = shown.devices.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, [NAME, "Keyboard", "02:00:00:00:00:12", "Far Mouse"]);
    assert_eq!(
        shown.devices[0],
        BluetoothDevice {
            trusted: false,
            signal_dbm: None,
            battery_percent: Some(85),
            ..device(true, true)
        }
    );
}

#[test]
fn a_machine_with_no_adapter_is_an_answer_and_a_stopped_service_is_not() {
    let none = objects(&[("/org/bluez", &[(bluez::AGENT_MANAGER_INTERFACE, &[])])]);
    assert_eq!(Radio::read(&none), Radio::default());
    let mut fake = FakeBluez::default();
    assert_eq!(get_with(&mut fake).unwrap(), BluetoothSnapshot::default());
    fake.stop(Some(Fault::NoService));
    let error = get_with(&mut fake).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unavailable);
    assert_eq!(error.message, "Bluetooth service (bluetoothd) is not running.");
}

#[test]
fn every_change_is_refused_as_unavailable_with_no_adapter_no_service_or_no_power() {
    let off = || FakeBluez::new(snapshot(false, vec![device(false, false)]));
    let stopped = || {
        let fake = bluez(false, false);
        fake.stop(Some(Fault::NoService));
        fake
    };
    let unchanged = |fake: &FakeBluez, result: Result<BluetoothSnapshot, ActionError>, said: &str| {
        let error = result.unwrap_err();
        assert_eq!(error.kind, ErrorKind::Unavailable);
        assert!(error.message.contains(said), "{error}");
        assert_eq!(fake.take_asked(), []);
    };
    for (mut fake, said) in [
        (FakeBluez::default(), "No Bluetooth adapter"),
        (stopped(), "bluetoothd"),
        (off(), "Turn on Bluetooth"),
    ] {
        for act in DEVICE_ACTS {
            let result = act(&args(), &mut fake);
            unchanged(&fake, result, said);
        }
        let result = scan_with(&BluetoothScanArgs::default(), fake.clone());
        unchanged(&fake, result, said);
        if !said.starts_with("Turn on") {
            let result = set_with(&power(true), &mut fake);
            unchanged(&fake, result, said);
        }
    }
}

proptest! {
    #[test]
    fn an_address_in_any_letter_case_becomes_the_one_bluez_writes(bytes: [u8; 6], upper: [bool; 12]) {
        let written = bytes.map(|b| format!("{b:02X}")).join(":");
        let mut digit = 0;
        let typed: String = written.chars().map(|c| {
            if c == ':' {
                return c;
            }
            digit += 1;
            if upper[digit - 1] { c } else { c.to_ascii_lowercase() }
        }).collect();
        prop_assert_eq!(normalize_address(&typed).unwrap(), written);
    }

    #[test]
    fn nothing_but_an_address_is_taken_for_one(text in "[0-9a-gA-G:\\-é ]{0,20}") {
        let is_address = text.len() == 17
            && text.char_indices().all(|(at, c)| if at % 3 == 2 { c == ':' } else { c.is_ascii_hexdigit() });
        match normalize_address(&text) {
            Ok(address) => {
                prop_assert!(is_address);
                prop_assert_eq!(address, text.to_uppercase());
            }
            Err(error) => {
                prop_assert!(!is_address);
                prop_assert_eq!(error.kind, ErrorKind::InvalidInput);
            }
        }
    }

    #[test]
    fn a_message_is_the_same_whatever_the_bus_wrote_beside_the_error(
        name in prop_oneof![
            "org\\.bluez\\.Error\\.[A-Za-z]{1,12}",
            "org\\.freedesktop\\.DBus\\.Error\\.[A-Za-z.]{1,20}",
            ".{0,30}",
            prop::sample::select(bluez::NamedError::ALL.map(|error| error.name().to_owned()).to_vec()),
        ],
        detail in ".{0,40}",
    ) {
        prop_assume!(!detail.to_lowercase().contains("rfkill"));
        let error = ActionError::from(Fault::named(&name, &detail));
        prop_assert_eq!(error, ActionError::from(Fault::named(&name, "")));
    }

    #[test]
    fn a_device_is_changed_only_when_it_is_the_one_chosen_and_is_not_so_already(
        act in 0..4usize,
        paired: bool,
        connected: bool,
        known: bool,
        guard in prop::option::of(any::<bool>()),
        lower: bool,
    ) {
        let connected = connected && paired;
        let there = if known { vec![device(paired, connected)] } else { Vec::new() };
        let before = snapshot(true, there);
        let mut fake = FakeBluez::new(before.clone());
        let chosen = BluetoothDeviceArgs {
            address: if lower { DEVICE.to_lowercase() } else { DEVICE.into() },
            name: guard.map(|right| if right { NAME.into() } else { "Desk Mouse".into() }),
        };
        let result = DEVICE_ACTS[act](&chosen, &mut fake);
        let writes = fake.take_asked();
        if !known || guard == Some(false) || (act == 1 && !paired) {
            prop_assert_eq!(result.unwrap_err().kind, ErrorKind::Conflict);
            prop_assert_eq!(writes, []);
            return Ok(());
        }
        let after = result.unwrap();
        prop_assert_eq!(&after, &fake.snapshot());
        let now = after.devices.first();
        let (in_effect, expected) = match act {
            0 => (paired, vec![
                Asked::RegisterAgent(DEVICE.into()),
                asked(DeviceCall::Pair),
                Asked::Trust(DEVICE.into()),
                asked(DeviceCall::Connect),
                Asked::UnregisterAgent,
            ]),
            1 => (connected, vec![asked(DeviceCall::Connect)]),
            2 => (!connected, vec![asked(DeviceCall::Disconnect)]),
            _ => (!paired, vec![Asked::Remove(DEVICE.into())]),
        };
        if in_effect {
            prop_assert_eq!(writes, []);
            prop_assert_eq!(after, before);
        } else {
            prop_assert_eq!(writes, expected);
            prop_assert_eq!(
                now.map(|d| (d.paired, d.trusted, d.connected)),
                [Some((true, true, true)), Some((true, true, true)), Some((true, true, false)), None][act]
            );
        }
    }

    #[test]
    fn a_device_that_takes_another_address_as_it_pairs_is_followed_to_the_end(
        changes_ms in 1..20_000u64,
        pairs_ms in 1..10_000u64,
        connects_ms in 1..10_000u64,
    ) {
        const IDENTITY: &str = "02:00:00:00:00:2B";
        let mut fake = bluez(false, false);
        let changes = Duration::from_millis(changes_ms);
        fake.after(changes, |radio| radio.devices[0].device.address = IDENTITY.into());
        fake.answer_after(DeviceCall::Pair, Duration::from_millis(pairs_ms));
        fake.answer_after(DeviceCall::Connect, Duration::from_millis(connects_ms));
        let after = pair_with(&args(), &mut fake).unwrap();
        let found = &after.devices[0];
        prop_assert!(found.paired && found.trusted && found.connected);
        prop_assert_eq!(&found.address, if fake.waited() >= changes { IDENTITY } else { DEVICE });
        prop_assert_eq!(fake.take_asked(), [
            Asked::RegisterAgent(DEVICE.into()),
            asked(DeviceCall::Pair),
            Asked::Trust(DEVICE.into()),
            asked(DeviceCall::Connect),
            Asked::UnregisterAgent,
        ]);
    }

    #[test]
    fn losing_the_adapter_the_device_or_the_service_ends_a_pairing_soon_and_leaves_nothing_behind(
        loss in prop::sample::select(vec![Loss::Adapter, Loss::Device, Loss::Service]),
        during in prop::sample::select(vec![DeviceCall::Pair, DeviceCall::Connect]),
        after_ms in 1..25_000u64,
    ) {
        let mut fake = bluez(false, false);
        let time = Duration::from_millis(after_ms);
        fake.never_answer(during);
        let handle = fake.clone();
        match loss {
            Loss::Adapter => fake.after(time, |radio| *radio = Radio::default()),
            Loss::Device => fake.after(time, |radio| radio.devices.clear()),
            Loss::Service => fake.stop_after(time, Fault::NoService),
        }
        let error = pair_with(&args(), &mut fake).unwrap_err();
        prop_assert_eq!(error.kind, ErrorKind::Unavailable);
        let said = match loss {
            Loss::Adapter => REMOVED,
            Loss::Device => "went out of range or was removed",
            Loss::Service => "bluetoothd",
        };
        prop_assert!(error.message.contains(said));
        prop_assert!(handle.waited() <= time + WATCH_EVERY);
        let writes = handle.take_asked();
        prop_assert_eq!(&writes[..2], &[Asked::RegisterAgent(DEVICE.into()), asked(DeviceCall::Pair)]);
        prop_assert_eq!(
            &writes[writes.len() - 2..],
            &[Asked::GiveUp(during, DEVICE.into()), Asked::UnregisterAgent]
        );
    }
}

#[test]
fn an_error_bluez_names_is_told_to_the_person_in_these_words() {
    const UNREACHABLE: &str = "Could not reach this Bluetooth device. Make sure it is powered on and nearby.";
    const REJECTED: &str = "Bluetooth pairing was rejected or timed out.";
    const DENIED: &str = "Permission denied by BlueZ. Your account must belong to the bluetooth group.";
    const NOT_RUNNING: &str = "Bluetooth service (bluetoothd) is not running.";
    const OTHER: &str = "Bluetooth request failed. Try again.";
    for (name, detail, kind, said) in [
        (
            "org.bluez.Error.NotReady",
            "",
            ErrorKind::Unavailable,
            "Turn on Bluetooth before scanning or connecting.",
        ),
        (
            "org.bluez.Error.InProgress",
            "",
            ErrorKind::Unavailable,
            "A Bluetooth operation is already in progress.",
        ),
        ("org.bluez.Error.AuthenticationFailed", "", ErrorKind::IoError, REJECTED),
        (
            "org.bluez.Error.AuthenticationRejected",
            "",
            ErrorKind::IoError,
            REJECTED,
        ),
        (
            "org.bluez.Error.AuthenticationTimeout",
            "",
            ErrorKind::IoError,
            REJECTED,
        ),
        (
            "org.bluez.Error.Failed",
            "br-connection-page-timeout",
            ErrorKind::IoError,
            UNREACHABLE,
        ),
        (
            "org.bluez.Error.ConnectionAttemptFailed",
            "",
            ErrorKind::IoError,
            UNREACHABLE,
        ),
        ("org.bluez.Error.NotAuthorized", "", ErrorKind::PermissionDenied, DENIED),
        ("org.bluez.Error.NotSupported", "", ErrorKind::IoError, OTHER),
        (
            "org.freedesktop.DBus.Error.AccessDenied",
            "",
            ErrorKind::PermissionDenied,
            DENIED,
        ),
        (
            "org.freedesktop.DBus.Error.ServiceUnknown",
            "",
            ErrorKind::Unavailable,
            NOT_RUNNING,
        ),
        (
            "org.freedesktop.DBus.Error.NameHasNoOwner",
            "",
            ErrorKind::Unavailable,
            NOT_RUNNING,
        ),
        (
            "org.freedesktop.DBus.Error.Spawn.ChildExited",
            "",
            ErrorKind::Unavailable,
            NOT_RUNNING,
        ),
        (
            "org.freedesktop.DBus.Error.UnknownObject",
            "",
            ErrorKind::Conflict,
            "The Bluetooth device is gone or has changed. Scan and try again.",
        ),
        (
            "org.freedesktop.DBus.Error.NoReply",
            "",
            ErrorKind::Unavailable,
            "Bluetooth service (bluetoothd) stopped. Try again.",
        ),
        ("org.example.Error.Failed", "", ErrorKind::IoError, OTHER),
    ] {
        let error = ActionError::from(Fault::named(name, detail));
        assert_eq!((error.kind, error.message.as_str()), (kind, said), "{name}");
    }
    for (name, detail) in [
        ("org.bluez.Error.Failed", "Blocked through rfkill"),
        ("org.bluez.Error.Blocked", ""),
    ] {
        assert_eq!(Fault::named(name, detail), Fault::Blocked);
    }
}

#[test]
fn an_error_of_the_connection_is_a_missing_bus_or_a_late_answer() {
    let of = |kind: std::io::ErrorKind| Fault::from(zbus::Error::InputOutput(std::sync::Arc::new(kind.into())));
    assert_eq!(of(std::io::ErrorKind::TimedOut), Fault::TimedOut);
    assert_eq!(of(std::io::ErrorKind::ConnectionRefused), Fault::NoBus);
}

#[test]
fn power_is_set_once_and_only_on_the_adapter_that_was_chosen() {
    for (before, wanted) in [(false, true), (true, false), (true, true), (false, false)] {
        let mut fake = FakeBluez::new(snapshot(before, Vec::new()));
        let mut chosen = power(wanted);
        chosen.adapter = Some(ADAPTER.to_lowercase());
        let after = set_with(&chosen, &mut fake).unwrap();
        assert_eq!(after.adapter.unwrap().powered, wanted);
        let writes = if before == wanted {
            vec![]
        } else {
            vec![Asked::Power(wanted)]
        };
        assert_eq!(fake.take_asked(), writes);

        chosen.adapter = Some(DEVICE.into());
        assert_eq!(set_with(&chosen, &mut fake).unwrap_err().kind, ErrorKind::Conflict);
        chosen.adapter = Some("hci0".into());
        assert_eq!(set_with(&chosen, &mut fake).unwrap_err().kind, ErrorKind::InvalidInput);
        assert_eq!(fake.take_asked(), []);
    }
}

#[test]
fn a_radio_that_is_blocked_lost_or_slow_is_never_reported_as_on() {
    let off = || FakeBluez::new(snapshot(false, Vec::new()));
    let turn_on = |mut fake: FakeBluez| set_with(&power(true), &mut fake).unwrap_err();

    let fake = off();
    fake.block();
    let error = turn_on(fake.clone());
    assert_eq!(error.kind, ErrorKind::Unavailable);
    assert!(error.message.contains("rfkill"));
    assert_eq!(fake.take_asked(), []);

    for (fault, kind, said) in [
        (Fault::Blocked, ErrorKind::Unavailable, "rfkill"),
        (Fault::Unreachable, ErrorKind::IoError, "did not turn on"),
        (Fault::Denied, ErrorKind::PermissionDenied, "bluetooth group"),
    ] {
        let fake = off();
        fake.fail(Asked::Power(true), fault);
        let error = turn_on(fake);
        assert_eq!(error.kind, kind);
        assert!(error.message.contains(said), "{error}");
    }
}

#[test]
fn a_scan_lasts_as_long_as_asked_and_answers_with_what_it_found() {
    let fake = FakeBluez::new(snapshot(true, Vec::new()));
    fake.after(Duration::from_secs(2), |radio| {
        radio.devices.push(DeviceObject {
            path: DEVICE.into(),
            device: device(false, false),
        });
    });
    let found = scan_with(&BluetoothScanArgs { seconds: Some(3) }, fake.clone()).unwrap();
    assert_eq!(found.devices, [device(false, false)]);
    assert!(!found.adapter.unwrap().scanning);
    assert_eq!(fake.waited(), Duration::from_secs(3));
    assert_eq!(fake.take_asked(), [Asked::StartDiscovery, Asked::StopDiscovery]);
    scan_with(&BluetoothScanArgs::default(), fake.clone()).unwrap();
    assert_eq!(fake.waited(), Duration::from_secs(3 + u64::from(DEFAULT_SCAN_SECONDS)));
    for seconds in [0, MAX_SCAN_SECONDS + 1, u32::MAX] {
        let error = scan_with(&BluetoothScanArgs { seconds: Some(seconds) }, fake.clone()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidInput);
    }
}

#[test]
fn another_programs_scan_goes_on_and_the_answer_says_so() {
    let mut scanning = snapshot(true, Vec::new());
    scanning.adapter.as_mut().unwrap().scanning = true;
    let fake = FakeBluez::new(scanning);
    let after = scan_with(&BluetoothScanArgs { seconds: Some(1) }, fake.clone()).unwrap();
    assert!(after.adapter.unwrap().scanning);
    assert_eq!(fake.take_asked(), [Asked::StartDiscovery, Asked::StopDiscovery]);
}

#[test]
fn a_scan_that_cannot_go_on_is_stopped_and_says_why() {
    let args = BluetoothScanArgs { seconds: Some(5) };
    type Event = fn(&mut Radio);
    let gone: Event = |radio| *radio = Radio::default();
    let off: Event = |radio| radio.adapter.as_mut().unwrap().adapter.powered = false;
    for (event, said) in [(gone, REMOVED), (off, "Bluetooth was turned off.")] {
        let fake = bluez(false, false);
        fake.after(Duration::from_secs(1), event);
        let error = scan_with(&args, fake.clone()).unwrap_err();
        assert_eq!((error.kind, error.message.as_str()), (ErrorKind::Unavailable, said));
        assert_eq!(fake.waited(), Duration::from_secs(1));
        assert_eq!(fake.take_asked(), [Asked::StartDiscovery, Asked::StopDiscovery]);
    }
    let replaced: Event = |radio| radio.adapter.as_mut().unwrap().adapter.address = "02:00:00:00:00:03".into();
    for (event, said) in [(gone, REMOVED), (replaced, REMOVED), (off, "Bluetooth was turned off.")] {
        let mut scanning = snapshot(true, vec![device(false, false)]);
        scanning.adapter.as_mut().unwrap().scanning = true;
        let fake = FakeBluez::new(scanning);
        fake.after(Duration::from_secs(5) + SETTLE_EVERY, event);
        let error = scan_with(&args, fake.clone()).unwrap_err();
        assert_eq!((error.kind, error.message.as_str()), (ErrorKind::Unavailable, said));
        assert_eq!(fake.take_asked(), [Asked::StartDiscovery, Asked::StopDiscovery]);
    }
    let fake = bluez(false, false);
    fake.fail(Asked::StartDiscovery, Fault::Busy);
    assert!(scan_with(&args, fake.clone()).is_ok());
    fake.fail(Asked::StartDiscovery, Fault::Unreachable);
    let error = scan_with(&args, fake).unwrap_err();
    assert_eq!(error.kind, ErrorKind::IoError);
    assert!(error.message.contains("did not start"));
}

#[test]
fn a_dropped_discovery_stops_and_a_stopped_one_is_not_stopped_twice() {
    let fake = bluez(false, false);
    let (discovery, started) = Discovery::start_with(fake.clone()).unwrap();
    assert!(started.adapter.unwrap().scanning);
    drop(discovery);
    assert_eq!(fake.take_asked(), [Asked::StartDiscovery, Asked::StopDiscovery]);
    let (discovery, _) = Discovery::start_with(fake.clone()).unwrap();
    assert!(!discovery.stop().unwrap().adapter.unwrap().scanning);
    assert_eq!(fake.take_asked(), [Asked::StartDiscovery, Asked::StopDiscovery]);
}

#[test]
fn a_device_that_pairs_and_does_not_connect_is_paired_and_reported_as_not_connected() {
    for silent in [false, true] {
        let mut fake = bluez(false, false);
        if silent {
            fake.never_answer(DeviceCall::Connect);
        } else {
            fake.fail(asked(DeviceCall::Connect), Fault::Unreachable);
        }
        let after = pair_with(&args(), &mut fake).unwrap();
        assert_eq!((after.devices[0].paired, after.devices[0].connected), (true, false));
        assert_eq!(fake.take_asked().last(), Some(&Asked::UnregisterAgent));
        assert_eq!(fake.waited(), if silent { CONNECT_LIMIT } else { Duration::ZERO });
    }
}

#[test]
fn a_pairing_waits_for_bluez_to_show_the_connection_it_took() {
    let mut fake = bluez(false, false);
    fake.ignore(asked(DeviceCall::Connect));
    fake.after(SETTLE_EVERY * 2, |radio| radio.devices[0].device.connected = true);
    let after = pair_with(&args(), &mut fake).unwrap();
    assert!(after.devices[0].connected);
    let mut fake = bluez(false, false);
    fake.ignore(asked(DeviceCall::Connect));
    let after = pair_with(&args(), &mut fake).unwrap();
    assert_eq!((after.devices[0].paired, after.devices[0].connected), (true, false));
    assert_eq!(fake.waited(), SETTLE_LIMIT);
}

#[test]
fn a_pairing_agent_refused_for_a_lost_adapter_or_service_says_what_was_lost() {
    for (radio, stopped, said) in [
        (BluetoothSnapshot::default(), None, REMOVED),
        (
            snapshot(true, Vec::new()),
            Some(Fault::NoService),
            "Bluetooth service (bluetoothd) is not running.",
        ),
    ] {
        let mut fake = LosesOnAgent(bluez(false, false), radio, stopped);
        let error = pair_with(&args(), &mut fake).unwrap_err();
        assert_eq!((error.kind, error.message.as_str()), (ErrorKind::Unavailable, said));
    }
}

#[test]
fn a_pairing_with_no_answer_is_cancelled_at_its_limit() {
    let mut fake = bluez(false, false);
    fake.never_answer(DeviceCall::Pair);
    let error = pair_with(&args(), &mut fake).unwrap_err();
    assert_eq!(error.kind, ErrorKind::IoError);
    assert!(error.message.contains("too long"));
    assert_eq!(fake.waited(), PAIR_LIMIT);
    assert_eq!(
        fake.take_asked(),
        [
            Asked::RegisterAgent(DEVICE.into()),
            asked(DeviceCall::Pair),
            Asked::GiveUp(DeviceCall::Pair, DEVICE.into()),
            Asked::UnregisterAgent,
        ]
    );
}

#[test]
fn nothing_is_paired_when_bluez_refuses_the_agent_or_the_device_refuses_to_pair() {
    let mut fake = bluez(false, false);
    for fault in [Fault::Other, Fault::Already, Fault::Unreachable] {
        fake.fail(Asked::RegisterAgent(DEVICE.into()), fault);
        let error = pair_with(&args(), &mut fake).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Unavailable);
        assert!(error.message.contains("Nothing was paired"), "{error}");
        assert_eq!(
            fake.take_asked(),
            [Asked::RegisterAgent(DEVICE.into()), Asked::UnregisterAgent]
        );
    }

    fake.fail(asked(DeviceCall::Pair), Fault::Rejected);
    let error = pair_with(&args(), &mut fake).unwrap_err();
    assert_eq!(error.message, "Bluetooth pairing was rejected or timed out.");
    assert_eq!(
        fake.take_asked(),
        [
            Asked::RegisterAgent(DEVICE.into()),
            asked(DeviceCall::Pair),
            Asked::UnregisterAgent
        ]
    );
    assert!(!fake.snapshot().devices[0].paired);
}

#[test]
fn a_change_that_happened_just_before_the_call_is_a_success_and_a_lost_adapter_is_not() {
    for (act, call, fault, connected) in [
        (connect_with as DeviceAct, DeviceCall::Connect, Fault::Already, false),
        (disconnect_with, DeviceCall::Disconnect, Fault::NotConnected, true),
    ] {
        let mut fake = bluez(true, connected);
        fake.fail(asked(call), fault);
        fake.after(SETTLE_EVERY, move |radio| {
            radio.devices[0].device.connected = !connected;
        });
        assert_eq!(act(&args(), &mut fake).unwrap().devices[0].connected, !connected);

        let mut fake = bluez(true, connected);
        fake.never_answer(call);
        fake.after(Duration::from_secs(1), |radio| *radio = Radio::default());
        assert_eq!(act(&args(), &mut fake).unwrap_err(), ActionError::unavailable(REMOVED));

        let mut fake = bluez(true, connected);
        fake.never_answer(call);
        assert_eq!(act(&args(), &mut fake).unwrap_err().kind, ErrorKind::IoError);
        assert!(fake.waited() <= CONNECT_LIMIT);
    }
}

#[test]
fn an_unpaired_device_is_not_connected_and_a_blank_name_or_bad_address_reads_nothing() {
    let mut fake = bluez(false, false);
    let error = connect_with(&args(), &mut fake).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Conflict);
    assert!(error.message.contains("not paired"));
    fake.stop(Some(Fault::NoService));
    for act in DEVICE_ACTS {
        for (address, name) in [(DEVICE, Some(" ")), ("studio", None), ("", None)] {
            let chosen = BluetoothDeviceArgs {
                address: address.into(),
                name: name.map(Into::into),
            };
            assert_eq!(act(&chosen, &mut fake).unwrap_err().kind, ErrorKind::InvalidInput);
        }
    }
}

#[test]
fn success_waits_until_bluez_reports_the_change() {
    let off = || FakeBluez::new(snapshot(false, Vec::new()));
    let mut fake = off();
    fake.ignore(Asked::Power(true));
    fake.after(Duration::from_secs(1), |radio| {
        radio.adapter.as_mut().unwrap().adapter.powered = true;
    });
    assert!(set_with(&power(true), &mut fake).unwrap().adapter.unwrap().powered);
    assert_eq!(fake.waited(), Duration::from_secs(1));

    let mut fake = off();
    fake.ignore(Asked::Power(true));
    let error = set_with(&power(true), &mut fake).unwrap_err();
    assert_eq!((error.kind, fake.waited()), (ErrorKind::IoError, POWER_LIMIT));

    for (act, write, connected) in [
        (pair_with as DeviceAct, asked(DeviceCall::Pair), None),
        (connect_with, asked(DeviceCall::Connect), Some(false)),
        (disconnect_with, asked(DeviceCall::Disconnect), Some(true)),
        (remove_with, Asked::Remove(DEVICE.into()), Some(false)),
    ] {
        let mut fake = bluez(connected.is_some(), connected == Some(true));
        fake.ignore(write);
        let error = act(&args(), &mut fake).unwrap_err();
        assert_eq!((error.kind, fake.waited()), (ErrorKind::IoError, SETTLE_LIMIT));
    }
}
