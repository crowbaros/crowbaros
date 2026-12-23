// SPDX-License-Identifier: MIT
//! What the Bluetooth actions ask of BlueZ, and what they make of its answers.

use super::{BluetoothAdapter, BluetoothDevice, BluetoothSnapshot, normalize_address};
use crate::ActionError;
use crate::bluez::{self, NamedError};
use crate::dbus_props::{ManagedObjects, PropMap, get_bool, get_i16, get_object_path, get_string, get_u8};
use std::cmp::Reverse;
use std::time::Duration;

/// A call on a device that BlueZ may take long to answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceCall {
    Pair,
    Connect,
    Disconnect,
}

impl DeviceCall {
    pub(super) fn in_effect_already(self, fault: Fault) -> bool {
        matches!(
            (self, fault),
            (Self::Pair | Self::Connect, Fault::Already) | (Self::Disconnect, Fault::NotConnected)
        )
    }

    pub(super) fn ran_out(self) -> ActionError {
        ActionError::io(match self {
            Self::Pair => {
                "Pairing took too long and was cancelled. Put the Bluetooth device in pairing mode nearby and try again."
            }
            Self::Connect => UNREACHABLE,
            Self::Disconnect => "The Bluetooth device took too long to disconnect. Try again.",
        })
    }
}

/// The adapter the actions use, with the object path BlueZ gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterObject {
    pub path: String,
    /// Whether a switch or rfkill holds the radio off.
    pub blocked: bool,
    pub adapter: BluetoothAdapter,
}

/// A device of that adapter, with the object path BlueZ gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceObject {
    pub path: String,
    pub device: BluetoothDevice,
}

/// One reading of BlueZ's objects.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Radio {
    pub adapter: Option<AdapterObject>,
    pub devices: Vec<DeviceObject>,
}

impl Radio {
    /// Reads the adapter BlueZ numbers first and its devices. A
    /// device with no address cannot be named, so it is left out.
    pub fn read(objects: &ManagedObjects) -> Self {
        let adapter = objects
            .iter()
            .filter_map(|(path, interfaces)| Some((path.as_str(), interfaces.get(bluez::ADAPTER_INTERFACE)?)))
            .min_by_key(|(path, _)| (path.len(), *path))
            .map(|(path, props)| adapter_object(path, props));
        let Some(adapter) = adapter else {
            return Self::default();
        };
        let mut devices: Vec<DeviceObject> = objects
            .iter()
            .filter_map(|(path, interfaces)| {
                let props = interfaces.get(bluez::DEVICE_INTERFACE)?;
                let ours = get_object_path(props, bluez::DEVICE_ADAPTER)? == adapter.path;
                let battery = interfaces
                    .get(bluez::BATTERY_INTERFACE)
                    .and_then(|battery| get_u8(battery, bluez::BATTERY_PERCENTAGE))
                    .filter(|percent| *percent <= 100);
                ours.then(|| device_object(path.as_str(), props, battery)).flatten()
            })
            .collect();
        devices.sort_by_cached_key(|DeviceObject { device, .. }| {
            (
                !device.connected,
                !device.paired,
                Reverse(device.signal_dbm),
                device.name.to_lowercase(),
                device.address.clone(),
            )
        });
        Self {
            adapter: Some(adapter),
            devices,
        }
    }

    /// The reading without BlueZ's object paths.
    pub fn snapshot(&self) -> BluetoothSnapshot {
        BluetoothSnapshot {
            adapter: self.adapter.as_ref().map(|object| object.adapter.clone()),
            devices: self.devices.iter().map(|object| object.device.clone()).collect(),
        }
    }

    pub(super) fn device(&self, address: &str) -> Option<&DeviceObject> {
        self.devices.iter().find(|object| object.device.address == address)
    }

    pub(super) fn device_at(&self, path: &str) -> Option<&BluetoothDevice> {
        self.devices
            .iter()
            .find(|object| object.path == path)
            .map(|object| &object.device)
    }
}

impl AdapterObject {
    /// This same adapter as a later reading has it.
    pub(super) fn in_reading<'a>(&self, radio: &'a Radio) -> Option<&'a BluetoothAdapter> {
        radio
            .adapter
            .as_ref()
            .filter(|now| now.path == self.path && now.adapter.address == self.adapter.address)
            .map(|now| &now.adapter)
    }
}

fn text(props: &PropMap, key: &str) -> Option<String> {
    get_string(props, key).filter(|text| !text.trim().is_empty())
}

fn adapter_object(path: &str, props: &PropMap) -> AdapterObject {
    AdapterObject {
        path: path.to_owned(),
        blocked: get_string(props, bluez::ADAPTER_POWER_STATE)
            .is_some_and(|state| state == bluez::POWER_STATE_OFF_BLOCKED),
        adapter: BluetoothAdapter {
            name: text(props, bluez::ADAPTER_ALIAS)
                .or_else(|| text(props, bluez::ADAPTER_NAME))
                .unwrap_or_else(|| "Bluetooth".into()),
            address: get_string(props, bluez::ADAPTER_ADDRESS)
                .unwrap_or_default()
                .to_ascii_uppercase(),
            powered: get_bool(props, bluez::ADAPTER_POWERED).unwrap_or(false),
            scanning: get_bool(props, bluez::ADAPTER_DISCOVERING).unwrap_or(false),
        },
    }
}

fn device_object(path: &str, props: &PropMap, battery_percent: Option<u8>) -> Option<DeviceObject> {
    let address = normalize_address(&get_string(props, bluez::DEVICE_ADDRESS)?).ok()?;
    let is = |key| get_bool(props, key).unwrap_or(false);
    Some(DeviceObject {
        path: path.to_owned(),
        device: BluetoothDevice {
            name: text(props, bluez::DEVICE_ALIAS)
                .or_else(|| text(props, bluez::DEVICE_NAME))
                .unwrap_or_else(|| address.clone()),
            address,
            icon: get_string(props, bluez::DEVICE_ICON),
            paired: is(bluez::DEVICE_PAIRED),
            trusted: is(bluez::DEVICE_TRUSTED),
            connected: is(bluez::DEVICE_CONNECTED),
            signal_dbm: get_i16(props, bluez::DEVICE_RSSI),
            battery_percent,
        },
    })
}

/// Why BlueZ did not do what it was asked. It keeps none of the bus's own
/// text, so none reaches a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// The system bus cannot be reached.
    NoBus,
    /// BlueZ is not running.
    NoService,
    /// BlueZ stopped before it answered.
    Interrupted,
    /// BlueZ did not answer in time.
    TimedOut,
    /// The person may not use BlueZ.
    Denied,
    /// The object asked for is not there.
    Gone,
    /// The radio is off.
    Off,
    /// A switch or rfkill holds the radio off.
    Blocked,
    /// Something else is under way.
    Busy,
    /// What was asked for is so already.
    Already,
    /// The device is not connected.
    NotConnected,
    /// The device refused to pair or did not answer.
    Rejected,
    /// The device could not be reached, or BlueZ gave no closer reason.
    Unreachable,
    /// Anything else.
    Other,
}

const UNREACHABLE: &str = "Could not reach this Bluetooth device. Make sure it is powered on and nearby.";

pub(super) fn off() -> ActionError {
    ActionError::unavailable("Turn on Bluetooth before scanning or connecting.")
}

pub(super) fn blocked() -> ActionError {
    ActionError::unavailable("Bluetooth is blocked by a switch or by rfkill on this machine. Unblock it and try again.")
}

impl Fault {
    /// Reads an error by its name on the bus and the text beside it.
    pub fn named(name: &str, detail: &str) -> Self {
        if let Some(error) = NamedError::named_in(name) {
            return match error {
                NamedError::Failed if detail.to_ascii_lowercase().contains("rfkill") => Self::Blocked,
                NamedError::Blocked => Self::Blocked,
                NamedError::NotReady => Self::Off,
                NamedError::InProgress => Self::Busy,
                NamedError::AlreadyExists | NamedError::AlreadyConnected => Self::Already,
                NamedError::NotConnected => Self::NotConnected,
                NamedError::DoesNotExist => Self::Gone,
                NamedError::NotAuthorized => Self::Denied,
                NamedError::AuthenticationFailed
                | NamedError::AuthenticationRejected
                | NamedError::AuthenticationCanceled
                | NamedError::AuthenticationTimeout => Self::Rejected,
                NamedError::Failed | NamedError::ConnectionAttemptFailed => Self::Unreachable,
            };
        }
        let Some(error) = name.strip_prefix("org.freedesktop.DBus.Error.") else {
            return Self::Other;
        };
        match error {
            "ServiceUnknown" | "NameHasNoOwner" => Self::NoService,
            "NoReply" | "Disconnected" => Self::Interrupted,
            "Timeout" | "TimedOut" => Self::TimedOut,
            "AccessDenied" => Self::Denied,
            "UnknownObject" | "UnknownInterface" | "UnknownMethod" => Self::Gone,
            _ if error.starts_with("Spawn.") => Self::NoService,
            _ => Self::Other,
        }
    }
}

impl From<zbus::Error> for Fault {
    fn from(error: zbus::Error) -> Self {
        use zbus::DBusError;
        match error {
            zbus::Error::MethodError(name, detail, _) => Self::named(&name, detail.as_deref().unwrap_or_default()),
            zbus::Error::FDO(error) => Self::named(&error.name(), error.description().unwrap_or_default()),
            zbus::Error::InputOutput(error) if error.kind() == std::io::ErrorKind::TimedOut => Self::TimedOut,
            zbus::Error::InputOutput(_)
            | zbus::Error::Connection(..)
            | zbus::Error::Address(_)
            | zbus::Error::Handshake(_) => Self::NoBus,
            _ => Self::Other,
        }
    }
}

impl From<Fault> for ActionError {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::NoBus => Self::unavailable("System D-Bus is unavailable on this machine."),
            Fault::NoService => Self::unavailable("Bluetooth service (bluetoothd) is not running."),
            Fault::Interrupted => Self::unavailable("Bluetooth service (bluetoothd) stopped. Try again."),
            Fault::TimedOut => Self::io("Bluetooth service (bluetoothd) did not answer in time. Try again."),
            Fault::Denied => {
                Self::permission_denied("Permission denied by BlueZ. Your account must belong to the bluetooth group.")
            }
            Fault::Gone => Self::conflict("The Bluetooth device is gone or has changed. Scan and try again."),
            Fault::Off => off(),
            Fault::Blocked => blocked(),
            Fault::Busy => Self::unavailable("A Bluetooth operation is already in progress."),
            Fault::Already => Self::conflict("This device is already paired or connected."),
            Fault::NotConnected => Self::conflict("This device is not connected."),
            Fault::Rejected => Self::io("Bluetooth pairing was rejected or timed out."),
            Fault::Unreachable => Self::io(UNREACHABLE),
            Fault::Other => Self::io("Bluetooth request failed. Try again."),
        }
    }
}

/// What the actions ask of BlueZ. Adapters and devices are named by the
/// paths a [`Radio`] gives. One value keeps one connection for pairing and
/// one for a scan, since BlueZ ties an agent and a scan to the connection
/// that asked for them.
pub trait BluezPort {
    fn read(&mut self) -> Result<Radio, Fault>;
    fn set_powered(&mut self, adapter: &str, powered: bool) -> Result<(), Fault>;
    fn start_discovery(&mut self, adapter: &str) -> Result<(), Fault>;
    /// Stops this port's own discovery.
    fn stop_discovery(&mut self, adapter: &str);
    /// Offers an agent that says yes for `device` and no for any other.
    fn register_agent(&mut self, device: &str) -> Result<(), Fault>;
    fn unregister_agent(&mut self);
    fn trust(&mut self, device: &str) -> Result<(), Fault>;
    /// Makes a call whose answer [`BluezPort::answer`] gives.
    fn begin(&mut self, device: &str, call: DeviceCall) -> Result<(), Fault>;
    /// Waits up to `wait` for the answer to the call begun last.
    fn answer(&mut self, wait: Duration) -> Option<Result<(), Fault>>;
    /// Ends a call that has had no answer.
    fn give_up(&mut self, device: &str, call: DeviceCall);
    fn remove(&mut self, adapter: &str, device: &str) -> Result<(), Fault>;
    fn pause(&mut self, time: Duration);
}
