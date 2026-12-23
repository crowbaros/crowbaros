// SPDX-License-Identifier: MIT
//! The names iwd, the Wi-Fi service, answers to on the system bus.
//!
//! Names only: the bus name, the object paths, each interface with the
//! properties and methods CrowbarOS uses of it, and the errors CrowbarOS tells
//! from the rest. How a caller reaches the bus, how it reads a reply, and
//! what it says of an error, is the caller's own.

/// iwd's name on the system bus.
pub const BUS_NAME: &str = "net.connman.iwd";

/// The object that lists every other with its interfaces and properties.
pub const OBJECT_MANAGER_PATH: &str = "/";

/// The object that holds [`AGENT_MANAGER_INTERFACE`].
pub const AGENT_MANAGER_PATH: &str = "/net/connman/iwd";

/// A wireless adapter.
pub const DEVICE_INTERFACE: &str = "net.connman.iwd.Device";
/// The adapter's interface name, such as `wlan0`.
pub const DEVICE_NAME: &str = "Name";
/// Whether the adapter's radio is on. It can be set.
pub const DEVICE_POWERED: &str = "Powered";

/// An adapter in station mode, on the same object as its [`DEVICE_INTERFACE`].
pub const STATION_INTERFACE: &str = "net.connman.iwd.Station";
/// The station's state, such as `connected` or `disconnected`.
pub const STATION_STATE: &str = "State";
/// Whether the station is scanning.
pub const STATION_SCANNING: &str = "Scanning";
/// The object path of the network the station is connected to.
pub const STATION_CONNECTED_NETWORK: &str = "ConnectedNetwork";
/// Lists the networks in range with the strength of each.
pub const STATION_GET_ORDERED_NETWORKS: &str = "GetOrderedNetworks";
/// Starts a scan.
pub const STATION_SCAN: &str = "Scan";
/// Leaves the network the station is connected to.
pub const STATION_DISCONNECT: &str = "Disconnect";

/// A network in range of an adapter.
pub const NETWORK_INTERFACE: &str = "net.connman.iwd.Network";
/// The network's SSID.
pub const NETWORK_NAME: &str = "Name";
/// The network's security, such as `psk` or `open`.
pub const NETWORK_TYPE: &str = "Type";
/// Whether the adapter is connected to the network.
pub const NETWORK_CONNECTED: &str = "Connected";
/// The object path of the adapter that sees the network.
pub const NETWORK_DEVICE: &str = "Device";
/// The object path of what iwd remembers of the network, where it does.
pub const NETWORK_KNOWN_NETWORK: &str = "KnownNetwork";
/// Connects to the network.
pub const NETWORK_CONNECT: &str = "Connect";

/// A network iwd remembers.
pub const KNOWN_NETWORK_INTERFACE: &str = "net.connman.iwd.KnownNetwork";
/// The network's SSID.
pub const KNOWN_NETWORK_NAME: &str = "Name";
/// The network's security, as [`NETWORK_TYPE`] gives it.
pub const KNOWN_NETWORK_TYPE: &str = "Type";
/// Forgets the network and its passphrase.
pub const KNOWN_NETWORK_FORGET: &str = "Forget";

/// Where a program offers an agent that answers for a passphrase.
pub const AGENT_MANAGER_INTERFACE: &str = "net.connman.iwd.AgentManager";
/// Offers the agent at an object path.
pub const AGENT_MANAGER_REGISTER_AGENT: &str = "RegisterAgent";
/// Withdraws the agent at an object path.
pub const AGENT_MANAGER_UNREGISTER_AGENT: &str = "UnregisterAgent";

/// The interface an agent serves for iwd to call.
pub const AGENT_INTERFACE: &str = "net.connman.iwd.Agent";

/// An error iwd names that CrowbarOS tells from the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NamedError {
    /// What was asked for is under way already.
    InProgress,
    /// The adapter is busy with something else.
    Busy,
    /// An argument was refused.
    InvalidArguments,
    /// An argument was not in the form it must have.
    InvalidFormat,
    /// What was asked for was canceled.
    Canceled,
    /// What was asked for was given up.
    Aborted,
    /// What was asked for failed, with no closer name.
    Failed,
    /// iwd needs a secret and no agent is there to ask for it.
    NoAgent,
    /// The station is on no network that it could leave.
    NotConnected,
}

impl NamedError {
    /// Every error, in the order [`NamedError::named_in`] looks for them.
    pub const ALL: [Self; 9] = [
        Self::InProgress,
        Self::Busy,
        Self::InvalidArguments,
        Self::InvalidFormat,
        Self::Canceled,
        Self::Aborted,
        Self::Failed,
        Self::NoAgent,
        Self::NotConnected,
    ];

    /// The error's name on the bus.
    pub const fn name(self) -> &'static str {
        match self {
            Self::InProgress => "net.connman.iwd.InProgress",
            Self::Busy => "net.connman.iwd.Busy",
            Self::InvalidArguments => "net.connman.iwd.InvalidArguments",
            Self::InvalidFormat => "net.connman.iwd.InvalidFormat",
            Self::Canceled => "net.connman.iwd.Canceled",
            Self::Aborted => "net.connman.iwd.Aborted",
            Self::Failed => "net.connman.iwd.Failed",
            Self::NoAgent => "net.connman.iwd.NoAgent",
            Self::NotConnected => "net.connman.iwd.NotConnected",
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
        assert_eq!(BUS_NAME, "net.connman.iwd");
        for interface in [
            DEVICE_INTERFACE,
            STATION_INTERFACE,
            NETWORK_INTERFACE,
            KNOWN_NETWORK_INTERFACE,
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
            (NamedError::InProgress, "net.connman.iwd.InProgress"),
            (NamedError::Busy, "net.connman.iwd.Busy"),
            (NamedError::InvalidArguments, "net.connman.iwd.InvalidArguments"),
            (NamedError::InvalidFormat, "net.connman.iwd.InvalidFormat"),
            (NamedError::Canceled, "net.connman.iwd.Canceled"),
            (NamedError::Aborted, "net.connman.iwd.Aborted"),
            (NamedError::Failed, "net.connman.iwd.Failed"),
            (NamedError::NoAgent, "net.connman.iwd.NoAgent"),
            (NamedError::NotConnected, "net.connman.iwd.NotConnected"),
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
            "net.connman.iwd",
            "net.connman.iwd.",
            "net.connman.iwd.Fail",
            "net.connman.iwd. Failed",
            "net.connman.iwd.Fa\u{130}LED",
            "org.freedesktop.DBus.Error.ServiceUnknown",
            "org.freedesktop.DBus.Error.AccessDenied",
            "org.bluez.Error.Failed",
            "org.bluez.Error.InProgress",
            "net.connman.Failed",
            "net.connman.iwdx.Failed",
            "net.connman.iwd.Error.Failed",
            "net.connman.iwd.NotFound",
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
