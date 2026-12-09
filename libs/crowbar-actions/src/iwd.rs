// SPDX-License-Identifier: MIT
//! The names iwd, the Wi-Fi service, answers to on the system bus.
//!
//! Names only: the bus name, the object paths, and each interface with the
//! properties and methods CrowbarOS uses of it. How a caller reaches the bus,
//! and how it reads a reply, is the caller's own.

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
}
