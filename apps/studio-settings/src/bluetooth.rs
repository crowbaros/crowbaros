// SPDX-License-Identifier: MIT
//! Bluetooth adapter and device management via BlueZ D-Bus (`org.bluez`).

pub(crate) use crate::dbus_props::ManagedObjects;
use crate::dbus_props::{
    PropMap, fetch_managed_objects, get_bool, get_i16, get_object_path, get_string, get_u8, is_service_missing,
};
use crowbar_actions::bluez;
use zbus::blocking::{Connection, Proxy};
use zvariant::{ObjectPath, Value};

const BLUEZ_DEST: &str = bluez::BUS_NAME;
const BLUEZ_AGENT_PATH: &str = "/com/crowbaros/StudioSettings/BluezAgent";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BluetoothAdapter {
    pub(crate) path: String,
    pub(crate) name: String,
    pub(crate) alias: String,
    pub(crate) address: String,
    pub(crate) powered: bool,
    pub(crate) discovering: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BluetoothDevice {
    pub(crate) path: String,
    pub(crate) adapter_path: String,
    pub(crate) address: String,
    pub(crate) name: String,
    pub(crate) icon: Option<String>,
    pub(crate) paired: bool,
    pub(crate) trusted: bool,
    pub(crate) connected: bool,
    pub(crate) rssi: Option<i16>,
    pub(crate) battery_percentage: Option<u8>,
}

impl BluetoothDevice {
    pub(crate) fn status_label(&self) -> &'static str {
        if self.connected {
            "Connected"
        } else if self.paired {
            "Paired"
        } else {
            "Available"
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BluetoothState {
    Available {
        adapter: BluetoothAdapter,
        devices: Vec<BluetoothDevice>,
    },
    Unavailable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BluetoothError {
    Failed(String),
}

impl BluetoothError {
    pub(crate) fn message(&self) -> &str {
        match self {
            Self::Failed(msg) => msg,
        }
    }
}

/// Port abstracting BlueZ Bluetooth adapter and device management.
pub(crate) trait BluetoothBackend: Send + Sync {
    fn fetch(&self) -> BluetoothState;
    fn set_powered(&self, adapter_path: &str, powered: bool) -> Result<(), BluetoothError>;
    fn set_discovery(&self, adapter_path: &str, discover: bool) -> Result<(), BluetoothError>;
    fn pair(&self, device_path: &str) -> Result<(), BluetoothError>;
    fn connect(&self, device_path: &str) -> Result<(), BluetoothError>;
    fn disconnect(&self, device_path: &str) -> Result<(), BluetoothError>;
    fn forget(&self, adapter_path: &str, device_path: &str) -> Result<(), BluetoothError>;
}

/// Live OS implementation backed by `org.bluez` on the system D-Bus.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct SystemBluetoothBackend;

impl BluetoothBackend for SystemBluetoothBackend {
    fn fetch(&self) -> BluetoothState {
        fetch_bluetooth()
    }

    fn set_powered(&self, adapter_path: &str, powered: bool) -> Result<(), BluetoothError> {
        set_powered(adapter_path, powered)
    }

    fn set_discovery(&self, adapter_path: &str, discover: bool) -> Result<(), BluetoothError> {
        set_discovery(adapter_path, discover)
    }

    fn pair(&self, device_path: &str) -> Result<(), BluetoothError> {
        pair_device(device_path)
    }

    fn connect(&self, device_path: &str) -> Result<(), BluetoothError> {
        connect_device(device_path)
    }

    fn disconnect(&self, device_path: &str) -> Result<(), BluetoothError> {
        disconnect_device(device_path)
    }

    fn forget(&self, adapter_path: &str, device_path: &str) -> Result<(), BluetoothError> {
        forget_device(adapter_path, device_path)
    }
}

pub(crate) fn parse_bluez_objects(objects: &ManagedObjects) -> BluetoothState {
    let mut adapters: Vec<(&str, &PropMap)> = objects
        .iter()
        .filter_map(|(path, ifaces)| ifaces.get(bluez::ADAPTER_INTERFACE).map(|props| (path.as_str(), props)))
        .collect();
    adapters.sort_by_key(|(path, _)| *path);

    let Some((adapter_path, adapter_props)) = adapters.into_iter().next() else {
        return BluetoothState::Unavailable("No Bluetooth adapter detected on this machine.".into());
    };

    let name = get_string(adapter_props, bluez::ADAPTER_NAME).unwrap_or_else(|| "Bluetooth".into());
    let alias = get_string(adapter_props, bluez::ADAPTER_ALIAS).unwrap_or_else(|| name.clone());
    let address = get_string(adapter_props, bluez::ADAPTER_ADDRESS).unwrap_or_default();
    let powered = get_bool(adapter_props, bluez::ADAPTER_POWERED).unwrap_or(false);
    let discovering = get_bool(adapter_props, bluez::ADAPTER_DISCOVERING).unwrap_or(false);

    let adapter = BluetoothAdapter {
        path: adapter_path.to_string(),
        name,
        alias,
        address,
        powered,
        discovering,
    };

    let mut devices = Vec::new();
    for (path, ifaces) in objects {
        let Some(dev_props) = ifaces.get(bluez::DEVICE_INTERFACE) else {
            continue;
        };
        let dev_adapter = get_object_path(dev_props, bluez::DEVICE_ADAPTER).unwrap_or_default();
        if dev_adapter != adapter_path {
            continue;
        }
        let dev_address = get_string(dev_props, bluez::DEVICE_ADDRESS).unwrap_or_default();
        let dev_name = get_string(dev_props, bluez::DEVICE_ALIAS)
            .or_else(|| get_string(dev_props, bluez::DEVICE_NAME))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| dev_address.clone());
        let battery_percentage = ifaces
            .get(bluez::BATTERY_INTERFACE)
            .and_then(|b| get_u8(b, bluez::BATTERY_PERCENTAGE));

        devices.push(BluetoothDevice {
            path: path.as_str().to_string(),
            adapter_path: dev_adapter,
            address: dev_address,
            name: dev_name,
            icon: get_string(dev_props, bluez::DEVICE_ICON),
            paired: get_bool(dev_props, bluez::DEVICE_PAIRED).unwrap_or(false),
            trusted: get_bool(dev_props, bluez::DEVICE_TRUSTED).unwrap_or(false),
            connected: get_bool(dev_props, bluez::DEVICE_CONNECTED).unwrap_or(false),
            rssi: get_i16(dev_props, bluez::DEVICE_RSSI),
            battery_percentage,
        });
    }

    devices.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| b.paired.cmp(&a.paired))
            .then_with(|| b.rssi.cmp(&a.rssi))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    BluetoothState::Available { adapter, devices }
}

pub(crate) fn map_bluez_error(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("serviceunknown") || lower.contains("namehasnoowner") {
        "Bluetooth service (bluetoothd) is not running.".into()
    } else if lower.contains("org.bluez.error.notready") {
        "Turn on Bluetooth before scanning or connecting.".into()
    } else if lower.contains("org.bluez.error.inprogress") {
        "A Bluetooth operation is already in progress.".into()
    } else if lower.contains("org.bluez.error.alreadyexists") {
        "This device is already paired.".into()
    } else if lower.contains("org.bluez.error.authenticationfailed")
        || lower.contains("org.bluez.error.authenticationrejected")
    {
        "Bluetooth pairing was rejected or timed out.".into()
    } else if lower.contains("org.bluez.error.failed") {
        "Could not reach this Bluetooth device. Make sure it is powered on and nearby.".into()
    } else if lower.contains("accessdenied") || lower.contains("permission") {
        "Permission denied by BlueZ. Your account must belong to the bluetooth group.".into()
    } else {
        "Bluetooth request failed. Try refreshing the device list.".into()
    }
}

pub(crate) fn fetch_bluetooth() -> BluetoothState {
    let Ok(conn) = Connection::system() else {
        return BluetoothState::Unavailable("System D-Bus is unavailable on this machine.".into());
    };
    match fetch_managed_objects(&conn, BLUEZ_DEST) {
        Ok(objects) => parse_bluez_objects(&objects),
        Err(err) if is_service_missing(&err) => {
            BluetoothState::Unavailable("Bluetooth service (bluetoothd) is not running.".into())
        }
        Err(err) => BluetoothState::Unavailable(map_bluez_error(&err.to_string())),
    }
}

pub(crate) fn set_powered(adapter_path: &str, powered: bool) -> Result<(), BluetoothError> {
    let conn = Connection::system().map_err(|e| BluetoothError::Failed(map_bluez_error(&e.to_string())))?;
    let proxy = Proxy::new(&conn, BLUEZ_DEST, adapter_path, "org.freedesktop.DBus.Properties")
        .map_err(|e| BluetoothError::Failed(map_bluez_error(&e.to_string())))?;
    proxy
        .call::<_, _, ()>(
            "Set",
            &(bluez::ADAPTER_INTERFACE, bluez::ADAPTER_POWERED, Value::from(powered)),
        )
        .map_err(|e| BluetoothError::Failed(map_bluez_error(&e.to_string())))
}

pub(crate) fn set_discovery(adapter_path: &str, discover: bool) -> Result<(), BluetoothError> {
    let conn = Connection::system().map_err(|e| BluetoothError::Failed(map_bluez_error(&e.to_string())))?;
    let proxy = Proxy::new(&conn, BLUEZ_DEST, adapter_path, bluez::ADAPTER_INTERFACE)
        .map_err(|e| BluetoothError::Failed(map_bluez_error(&e.to_string())))?;
    let method = if discover {
        bluez::ADAPTER_START_DISCOVERY
    } else {
        bluez::ADAPTER_STOP_DISCOVERY
    };
    match proxy.call::<_, _, ()>(method, &()) {
        Ok(()) => Ok(()),
        Err(err) if err.to_string().contains("InProgress") => Ok(()),
        Err(err) => Err(BluetoothError::Failed(map_bluez_error(&err.to_string()))),
    }
}

struct BluezAgent;

#[zbus::interface(name = "org.bluez.Agent1")]
impl BluezAgent {
    fn release(&self) {}

    fn request_confirmation(&self, device: ObjectPath<'_>, passkey: u32) {
        let _ = (device, passkey);
    }

    fn request_authorization(&self, device: ObjectPath<'_>) {
        let _ = device;
    }

    fn authorize_service(&self, device: ObjectPath<'_>, uuid: String) {
        let _ = (device, uuid);
    }

    fn cancel(&self) {}
}

pub(crate) fn pair_device(device_path: &str) -> Result<(), BluetoothError> {
    let conn = Connection::system().map_err(|e| BluetoothError::Failed(map_bluez_error(&e.to_string())))?;

    let mut agent_registered = false;
    if conn.object_server().at(BLUEZ_AGENT_PATH, BluezAgent).is_ok()
        && let Ok(mgr) = Proxy::new(
            &conn,
            BLUEZ_DEST,
            bluez::AGENT_MANAGER_PATH,
            bluez::AGENT_MANAGER_INTERFACE,
        )
        && let Ok(path) = ObjectPath::try_from(BLUEZ_AGENT_PATH)
        && mgr
            .call::<_, _, ()>(
                bluez::AGENT_MANAGER_REGISTER_AGENT,
                &(path, bluez::AGENT_CAPABILITY_NO_INPUT_NO_OUTPUT),
            )
            .is_ok()
    {
        agent_registered = true;
    }

    let dev_proxy = Proxy::new(&conn, BLUEZ_DEST, device_path, bluez::DEVICE_INTERFACE)
        .map_err(|e| BluetoothError::Failed(map_bluez_error(&e.to_string())))?;
    let pair_result = dev_proxy.call::<_, _, ()>(bluez::DEVICE_PAIR, &());

    if pair_result.is_ok() {
        if let Ok(props) = Proxy::new(&conn, BLUEZ_DEST, device_path, "org.freedesktop.DBus.Properties") {
            let _ = props.call::<_, _, ()>(
                "Set",
                &(bluez::DEVICE_INTERFACE, bluez::DEVICE_TRUSTED, Value::from(true)),
            );
        }
        let _ = dev_proxy.call::<_, _, ()>(bluez::DEVICE_CONNECT, &());
    }

    if agent_registered {
        if let Ok(mgr) = Proxy::new(
            &conn,
            BLUEZ_DEST,
            bluez::AGENT_MANAGER_PATH,
            bluez::AGENT_MANAGER_INTERFACE,
        ) && let Ok(path) = ObjectPath::try_from(BLUEZ_AGENT_PATH)
        {
            let _ = mgr.call::<_, _, ()>(bluez::AGENT_MANAGER_UNREGISTER_AGENT, &(path,));
        }
        let _ = conn.object_server().remove::<BluezAgent, _>(BLUEZ_AGENT_PATH);
    }

    pair_result.map_err(|e| BluetoothError::Failed(map_bluez_error(&e.to_string())))
}

pub(crate) fn connect_device(device_path: &str) -> Result<(), BluetoothError> {
    let conn = Connection::system().map_err(|e| BluetoothError::Failed(map_bluez_error(&e.to_string())))?;
    let proxy = Proxy::new(&conn, BLUEZ_DEST, device_path, bluez::DEVICE_INTERFACE)
        .map_err(|e| BluetoothError::Failed(map_bluez_error(&e.to_string())))?;
    proxy
        .call::<_, _, ()>(bluez::DEVICE_CONNECT, &())
        .map_err(|e| BluetoothError::Failed(map_bluez_error(&e.to_string())))
}

pub(crate) fn disconnect_device(device_path: &str) -> Result<(), BluetoothError> {
    let conn = Connection::system().map_err(|e| BluetoothError::Failed(map_bluez_error(&e.to_string())))?;
    let proxy = Proxy::new(&conn, BLUEZ_DEST, device_path, bluez::DEVICE_INTERFACE)
        .map_err(|e| BluetoothError::Failed(map_bluez_error(&e.to_string())))?;
    proxy
        .call::<_, _, ()>(bluez::DEVICE_DISCONNECT, &())
        .map_err(|e| BluetoothError::Failed(map_bluez_error(&e.to_string())))
}

pub(crate) fn forget_device(adapter_path: &str, device_path: &str) -> Result<(), BluetoothError> {
    let conn = Connection::system().map_err(|e| BluetoothError::Failed(map_bluez_error(&e.to_string())))?;
    let proxy = Proxy::new(&conn, BLUEZ_DEST, adapter_path, bluez::ADAPTER_INTERFACE)
        .map_err(|e| BluetoothError::Failed(map_bluez_error(&e.to_string())))?;
    let path =
        ObjectPath::try_from(device_path).map_err(|e| BluetoothError::Failed(map_bluez_error(&e.to_string())))?;
    proxy
        .call::<_, _, ()>(bluez::ADAPTER_REMOVE_DEVICE, &(path,))
        .map_err(|e| BluetoothError::Failed(map_bluez_error(&e.to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use zvariant::{OwnedObjectPath, OwnedValue};

    #[test]
    fn the_pairing_agent_serves_the_interface_bluez_calls() {
        use zbus::object_server::Interface;
        assert_eq!(BluezAgent::name().as_str(), bluez::AGENT_INTERFACE);
    }

    fn owned_str(s: &str) -> OwnedValue {
        Value::from(s).try_to_owned().unwrap()
    }

    fn owned_bool(b: bool) -> OwnedValue {
        Value::from(b).try_to_owned().unwrap()
    }

    fn owned_i16(n: i16) -> OwnedValue {
        Value::from(n).try_to_owned().unwrap()
    }

    fn owned_u8(n: u8) -> OwnedValue {
        Value::from(n).try_to_owned().unwrap()
    }

    fn owned_path(p: &str) -> OwnedValue {
        Value::from(ObjectPath::try_from(p).unwrap()).try_to_owned().unwrap()
    }

    #[test]
    fn parses_adapter_and_sorts_connected_paired_nearby_devices() {
        let mut objects: ManagedObjects = HashMap::new();
        let adapter_path = OwnedObjectPath::try_from("/org/bluez/hci0").unwrap();
        let dev_nearby = OwnedObjectPath::try_from("/org/bluez/hci0/dev_AA").unwrap();
        let dev_paired = OwnedObjectPath::try_from("/org/bluez/hci0/dev_BB").unwrap();
        let dev_connected = OwnedObjectPath::try_from("/org/bluez/hci0/dev_CC").unwrap();

        objects.insert(
            adapter_path.clone(),
            HashMap::from([(
                "org.bluez.Adapter1".into(),
                HashMap::from([
                    ("Name".into(), owned_str("crowbaros")),
                    ("Alias".into(), owned_str("CrowbarOS")),
                    ("Address".into(), owned_str("10:20:30:40:50:60")),
                    ("Powered".into(), owned_bool(true)),
                    ("Discovering".into(), owned_bool(false)),
                ]),
            )]),
        );
        objects.insert(
            dev_nearby,
            HashMap::from([(
                "org.bluez.Device1".into(),
                HashMap::from([
                    ("Adapter".into(), owned_path("/org/bluez/hci0")),
                    ("Address".into(), owned_str("AA:AA:AA:AA:AA:AA")),
                    ("Alias".into(), owned_str("Nearby Mouse")),
                    ("Paired".into(), owned_bool(false)),
                    ("Connected".into(), owned_bool(false)),
                    ("RSSI".into(), owned_i16(-62)),
                ]),
            )]),
        );
        objects.insert(
            dev_paired,
            HashMap::from([(
                "org.bluez.Device1".into(),
                HashMap::from([
                    ("Adapter".into(), owned_path("/org/bluez/hci0")),
                    ("Address".into(), owned_str("BB:BB:BB:BB:BB:BB")),
                    ("Alias".into(), owned_str("Keychron K3")),
                    ("Paired".into(), owned_bool(true)),
                    ("Trusted".into(), owned_bool(true)),
                    ("Connected".into(), owned_bool(false)),
                ]),
            )]),
        );
        objects.insert(
            dev_connected,
            HashMap::from([
                (
                    "org.bluez.Device1".into(),
                    HashMap::from([
                        ("Adapter".into(), owned_path("/org/bluez/hci0")),
                        ("Address".into(), owned_str("CC:CC:CC:CC:CC:CC")),
                        ("Alias".into(), owned_str("Studio Headphones")),
                        ("Paired".into(), owned_bool(true)),
                        ("Trusted".into(), owned_bool(true)),
                        ("Connected".into(), owned_bool(true)),
                    ]),
                ),
                (
                    "org.bluez.Battery1".into(),
                    HashMap::from([("Percentage".into(), owned_u8(85))]),
                ),
            ]),
        );

        let BluetoothState::Available { adapter, devices } = parse_bluez_objects(&objects) else {
            panic!("expected available adapter");
        };
        assert_eq!(adapter.alias, "CrowbarOS");
        assert!(adapter.powered);
        assert_eq!(devices.len(), 3);
        assert_eq!(devices[0].name, "Studio Headphones");
        assert_eq!(devices[0].battery_percentage, Some(85));
        assert_eq!(devices[0].status_label(), "Connected");
        assert_eq!(devices[1].name, "Keychron K3");
        assert_eq!(devices[1].status_label(), "Paired");
        assert_eq!(devices[2].name, "Nearby Mouse");
        assert_eq!(devices[2].status_label(), "Available");
    }

    #[test]
    fn no_adapter_in_bluez_tree_yields_calm_unavailable_state() {
        let mut objects: ManagedObjects = HashMap::new();
        objects.insert(
            OwnedObjectPath::try_from("/org/bluez").unwrap(),
            HashMap::from([("org.bluez.AgentManager1".into(), HashMap::new())]),
        );
        match parse_bluez_objects(&objects) {
            BluetoothState::Unavailable(msg) => assert!(msg.contains("No Bluetooth adapter")),
            BluetoothState::Available { .. } => panic!("expected unavailable without hci adapter"),
        }
    }

    #[test]
    fn maps_bluez_errors_cleanly() {
        assert!(map_bluez_error("org.bluez.Error.NotReady").contains("Turn on Bluetooth"));
        assert!(map_bluez_error("org.freedesktop.DBus.Error.AccessDenied").contains("bluetooth group"));
        assert!(map_bluez_error("org.freedesktop.DBus.Error.ServiceUnknown").contains("bluetoothd"));
    }

    #[test]
    fn every_error_bluez_names_is_told_to_the_person_in_these_words() {
        const NOT_RUNNING: &str = "Bluetooth service (bluetoothd) is not running.";
        const NOT_READY: &str = "Turn on Bluetooth before scanning or connecting.";
        const IN_PROGRESS: &str = "A Bluetooth operation is already in progress.";
        const ALREADY_PAIRED: &str = "This device is already paired.";
        const REJECTED: &str = "Bluetooth pairing was rejected or timed out.";
        const UNREACHABLE: &str = "Could not reach this Bluetooth device. Make sure it is powered on and nearby.";
        const DENIED: &str = "Permission denied by BlueZ. Your account must belong to the bluetooth group.";
        const OTHER: &str = "Bluetooth request failed. Try refreshing the device list.";

        for (name, said) in [
            ("org.bluez.Error.NotReady", NOT_READY),
            ("org.bluez.Error.InProgress", IN_PROGRESS),
            ("org.bluez.Error.AlreadyExists", ALREADY_PAIRED),
            ("org.bluez.Error.AuthenticationFailed", REJECTED),
            ("org.bluez.Error.AuthenticationRejected", REJECTED),
            ("org.bluez.Error.Failed", UNREACHABLE),
        ] {
            for raw in [
                name.to_owned(),
                name.to_ascii_lowercase(),
                name.to_ascii_uppercase(),
                format!("{name}: Resource Not Ready"),
                format!("pairing ended with {name}"),
                format!("{name}Again"),
                format!("x{name}"),
            ] {
                assert_eq!(map_bluez_error(&raw), said, "{raw:?}");
            }
        }

        for (raw, said) in [
            ("", OTHER),
            ("org.bluez.Error", OTHER),
            ("org.bluez.Error.", OTHER),
            ("org.bluez.Failed", OTHER),
            ("org.bluez.Error.Fail", OTHER),
            ("org.bluez.Error.NotSupported", OTHER),
            ("org.bluez.Error.NotAuthorized", OTHER),
            ("org.bluez.Error. Failed", OTHER),
            ("org.bluezx.Error.Failed", OTHER),
            ("org.bluez.Error.FA\u{130}LED", OTHER),
            ("net.connman.iwd.Failed", OTHER),
            ("net.connman.iwd.InProgress", OTHER),
            ("org.freedesktop.DBus.Error.NoReply", OTHER),
            ("org.freedesktop.DBus.Error.ServiceUnknown", NOT_RUNNING),
            ("org.freedesktop.DBus.Error.NameHasNoOwner", NOT_RUNNING),
            ("ORG.FREEDESKTOP.DBUS.ERROR.NAMEHASNOOWNER", NOT_RUNNING),
            (
                "org.freedesktop.DBus.Error.ServiceUnknown: org.bluez.Error.Failed",
                NOT_RUNNING,
            ),
            ("org.freedesktop.DBus.Error.AccessDenied", DENIED),
            ("Permission denied", DENIED),
            ("org.bluez.Error.Failed: permission", UNREACHABLE),
            ("org.bluez.Error.NotReady: AccessDenied", NOT_READY),
            ("org.bluez.Error.Failed, then org.bluez.Error.NotReady", NOT_READY),
            ("org.bluez.Error.Failed, then org.bluez.Error.InProgress", IN_PROGRESS),
            (
                "org.bluez.Error.AuthenticationRejected, then org.bluez.Error.AlreadyExists",
                ALREADY_PAIRED,
            ),
            (
                "org.bluez.Error.Failed, then org.bluez.Error.AuthenticationFailed",
                REJECTED,
            ),
            (
                "org.bluez.Error.AlreadyExists, then org.bluez.Error.InProgress",
                IN_PROGRESS,
            ),
            ("org.bluez.Error.InProgress, then org.bluez.Error.NotReady", NOT_READY),
        ] {
            assert_eq!(map_bluez_error(raw), said, "{raw:?}");
        }
    }
}
