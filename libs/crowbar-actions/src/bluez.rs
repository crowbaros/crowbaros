// SPDX-License-Identifier: MIT
//! The names BlueZ, the Bluetooth service, answers to on the system bus.
//!
//! Names only: the bus name, the object paths, each interface with the
//! properties and methods CrowbarOS uses of it, and the errors CrowbarOS tells
//! from the rest. How a caller reaches the bus, how it reads a reply, and
//! what it says of an error, is the caller's own.

/// BlueZ's name on the system bus.
pub const BUS_NAME: &str = "org.bluez";

/// The object that lists every other with its interfaces and properties.
pub const OBJECT_MANAGER_PATH: &str = "/";

/// The object that holds [`AGENT_MANAGER_INTERFACE`].
pub const AGENT_MANAGER_PATH: &str = "/org/bluez";

/// A Bluetooth adapter.
pub const ADAPTER_INTERFACE: &str = "org.bluez.Adapter1";
/// The adapter's name as the machine gives it.
pub const ADAPTER_NAME: &str = "Name";
/// The adapter's name as other devices see it.
pub const ADAPTER_ALIAS: &str = "Alias";
/// The adapter's Bluetooth address.
pub const ADAPTER_ADDRESS: &str = "Address";
/// Whether the adapter's radio is on. It can be set.
pub const ADAPTER_POWERED: &str = "Powered";
/// What the adapter's radio is doing, where BlueZ is new enough to say.
pub const ADAPTER_POWER_STATE: &str = "PowerState";
/// The [`ADAPTER_POWER_STATE`] of a radio that a switch or rfkill holds off.
pub const POWER_STATE_OFF_BLOCKED: &str = "off-blocked";
/// Whether the adapter is looking for devices.
pub const ADAPTER_DISCOVERING: &str = "Discovering";
/// Starts looking for devices.
pub const ADAPTER_START_DISCOVERY: &str = "StartDiscovery";
/// Stops looking for devices.
pub const ADAPTER_STOP_DISCOVERY: &str = "StopDiscovery";
/// Forgets the device at an object path, and its pairing.
pub const ADAPTER_REMOVE_DEVICE: &str = "RemoveDevice";

/// A device an adapter has seen or paired with.
pub const DEVICE_INTERFACE: &str = "org.bluez.Device1";
/// The object path of the adapter that knows the device.
pub const DEVICE_ADAPTER: &str = "Adapter";
/// The device's Bluetooth address.
pub const DEVICE_ADDRESS: &str = "Address";
/// The device's name as the person may have changed it.
pub const DEVICE_ALIAS: &str = "Alias";
/// The device's name as it gives it.
pub const DEVICE_NAME: &str = "Name";
/// The name of an icon for the device's kind.
pub const DEVICE_ICON: &str = "Icon";
/// Whether the device is paired.
pub const DEVICE_PAIRED: &str = "Paired";
/// Whether the device may connect without being asked. It can be set.
pub const DEVICE_TRUSTED: &str = "Trusted";
/// Whether the device is connected.
pub const DEVICE_CONNECTED: &str = "Connected";
/// The strength of the device's signal.
pub const DEVICE_RSSI: &str = "RSSI";
/// Pairs with the device.
pub const DEVICE_PAIR: &str = "Pair";
/// Gives up a pairing under way with the device.
pub const DEVICE_CANCEL_PAIRING: &str = "CancelPairing";
/// Connects to the device.
pub const DEVICE_CONNECT: &str = "Connect";
/// Disconnects from the device.
pub const DEVICE_DISCONNECT: &str = "Disconnect";

/// A device's battery, on the same object as its [`DEVICE_INTERFACE`].
pub const BATTERY_INTERFACE: &str = "org.bluez.Battery1";
/// The battery's charge, in percent.
pub const BATTERY_PERCENTAGE: &str = "Percentage";

/// Where a program offers an agent that answers while a device pairs.
pub const AGENT_MANAGER_INTERFACE: &str = "org.bluez.AgentManager1";
/// Offers the agent at an object path, with what it can show and take.
pub const AGENT_MANAGER_REGISTER_AGENT: &str = "RegisterAgent";
/// Withdraws the agent at an object path.
pub const AGENT_MANAGER_UNREGISTER_AGENT: &str = "UnregisterAgent";
/// What an agent with no screen and no keys says it can show and take.
pub const AGENT_CAPABILITY_NO_INPUT_NO_OUTPUT: &str = "NoInputNoOutput";

/// The interface an agent serves for BlueZ to call.
pub const AGENT_INTERFACE: &str = "org.bluez.Agent1";

/// An error BlueZ names that CrowbarOS tells from the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NamedError {
    /// The adapter is not ready, as when its radio is off.
    NotReady,
    /// What was asked for is under way already.
    InProgress,
    /// What was to be made is there already, as a pairing is.
    AlreadyExists,
    /// Pairing failed.
    AuthenticationFailed,
    /// Pairing was refused.
    AuthenticationRejected,
    /// What was asked for failed, with no closer name.
    Failed,
    /// Pairing was given up.
    AuthenticationCanceled,
    /// Pairing had no answer in time.
    AuthenticationTimeout,
    /// The device did not answer.
    ConnectionAttemptFailed,
    /// The device is connected already.
    AlreadyConnected,
    /// The device is not connected.
    NotConnected,
    /// The object asked for is not there.
    DoesNotExist,
    /// The caller may not do that.
    NotAuthorized,
    /// A switch or rfkill holds the radio off.
    Blocked,
}

impl NamedError {
    /// Every error, in the order [`NamedError::named_in`] looks for them.
    pub const ALL: [Self; 14] = [
        Self::NotReady,
        Self::InProgress,
        Self::AlreadyExists,
        Self::AuthenticationFailed,
        Self::AuthenticationRejected,
        Self::Failed,
        Self::AuthenticationCanceled,
        Self::AuthenticationTimeout,
        Self::ConnectionAttemptFailed,
        Self::AlreadyConnected,
        Self::NotConnected,
        Self::DoesNotExist,
        Self::NotAuthorized,
        Self::Blocked,
    ];

    /// The error's name on the bus.
    pub const fn name(self) -> &'static str {
        match self {
            Self::NotReady => "org.bluez.Error.NotReady",
            Self::InProgress => "org.bluez.Error.InProgress",
            Self::AlreadyExists => "org.bluez.Error.AlreadyExists",
            Self::AuthenticationFailed => "org.bluez.Error.AuthenticationFailed",
            Self::AuthenticationRejected => "org.bluez.Error.AuthenticationRejected",
            Self::Failed => "org.bluez.Error.Failed",
            Self::AuthenticationCanceled => "org.bluez.Error.AuthenticationCanceled",
            Self::AuthenticationTimeout => "org.bluez.Error.AuthenticationTimeout",
            Self::ConnectionAttemptFailed => "org.bluez.Error.ConnectionAttemptFailed",
            Self::AlreadyConnected => "org.bluez.Error.AlreadyConnected",
            Self::NotConnected => "org.bluez.Error.NotConnected",
            Self::DoesNotExist => "org.bluez.Error.DoesNotExist",
            Self::NotAuthorized => "org.bluez.Error.NotAuthorized",
            Self::Blocked => "org.bluez.Error.Blocked",
        }
    }

    /// The first error of [`NamedError::ALL`] whose name `text` holds, in
    /// any ASCII letter case and anywhere in it. So `text` may be a name or
    /// a message with a name in it, and a longer name that holds an error's
    /// name is taken for that error.
    pub fn named_in(text: &str) -> Option<Self> {
        let text = text.to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|error| text.contains(&error.name().to_ascii_lowercase()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_interface_is_named_under_the_bus_name_and_the_agent_manager_is_at_its_path() {
        assert_eq!(BUS_NAME, "org.bluez");
        for interface in [
            ADAPTER_INTERFACE,
            DEVICE_INTERFACE,
            BATTERY_INTERFACE,
            AGENT_MANAGER_INTERFACE,
            AGENT_INTERFACE,
        ] {
            let name = interface.strip_prefix(BUS_NAME).and_then(|rest| rest.strip_prefix('.'));
            assert!(
                name.is_some_and(|name| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric())),
                "{interface}"
            );
        }
        assert_eq!(AGENT_MANAGER_PATH, format!("/{}", BUS_NAME.replace('.', "/")));
        assert_eq!(OBJECT_MANAGER_PATH, "/");
    }

    #[test]
    fn each_named_error_has_its_name_and_is_found_in_any_letter_case_with_text_around_it() {
        let named = [
            (NamedError::NotReady, "org.bluez.Error.NotReady"),
            (NamedError::InProgress, "org.bluez.Error.InProgress"),
            (NamedError::AlreadyExists, "org.bluez.Error.AlreadyExists"),
            (NamedError::AuthenticationFailed, "org.bluez.Error.AuthenticationFailed"),
            (
                NamedError::AuthenticationRejected,
                "org.bluez.Error.AuthenticationRejected",
            ),
            (NamedError::Failed, "org.bluez.Error.Failed"),
            (
                NamedError::AuthenticationCanceled,
                "org.bluez.Error.AuthenticationCanceled",
            ),
            (
                NamedError::AuthenticationTimeout,
                "org.bluez.Error.AuthenticationTimeout",
            ),
            (
                NamedError::ConnectionAttemptFailed,
                "org.bluez.Error.ConnectionAttemptFailed",
            ),
            (NamedError::AlreadyConnected, "org.bluez.Error.AlreadyConnected"),
            (NamedError::NotConnected, "org.bluez.Error.NotConnected"),
            (NamedError::DoesNotExist, "org.bluez.Error.DoesNotExist"),
            (NamedError::NotAuthorized, "org.bluez.Error.NotAuthorized"),
            (NamedError::Blocked, "org.bluez.Error.Blocked"),
        ];
        assert_eq!(NamedError::ALL, named.map(|(error, _)| error));
        for (error, name) in named {
            assert_eq!(error.name(), name);
            assert!(name.starts_with(&format!("{BUS_NAME}.")), "{name}");
            for text in [
                name.to_owned(),
                name.to_ascii_lowercase(),
                name.to_ascii_uppercase(),
                format!("{name}: said why"),
                format!("it ended with {name}"),
                format!("{name}Again"),
                format!("x{name}"),
            ] {
                assert_eq!(NamedError::named_in(&text), Some(error), "{text:?}");
            }
        }
    }

    #[test]
    fn a_name_of_another_service_or_of_no_known_error_is_none_and_the_first_in_order_wins() {
        for text in [
            "",
            "org.bluez.Error",
            "org.bluez.Error.",
            "org.bluez.Error.Fail",
            "org.bluez.Error. Failed",
            "org.bluez.Error.Fa\u{130}LED",
            "org.freedesktop.DBus.Error.ServiceUnknown",
            "org.freedesktop.DBus.Error.AccessDenied",
            "net.connman.iwd.Failed",
            "net.connman.iwd.InProgress",
            "org.bluez.Failed",
            "org.bluezx.Error.Failed",
            "org.bluez.Error.NotSupported",
        ] {
            assert_eq!(NamedError::named_in(text), None, "{text:?}");
        }
        for (at, earlier) in NamedError::ALL.into_iter().enumerate() {
            for later in &NamedError::ALL[at..] {
                let text = format!("{}, then {}", later.name(), earlier.name());
                assert_eq!(NamedError::named_in(&text), Some(earlier), "{text:?}");
            }
        }
    }
}
