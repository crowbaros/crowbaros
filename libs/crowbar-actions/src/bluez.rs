// SPDX-License-Identifier: MIT
//! The names BlueZ, the Bluetooth service, answers to on the system bus.
//!
//! Names only: the bus name, the object paths, and each interface with the
//! properties and methods CrowbarOS uses of it. How a caller reaches the bus,
//! and how it reads a reply, is the caller's own.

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
}
