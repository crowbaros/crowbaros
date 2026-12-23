// SPDX-License-Identifier: MIT
//! What the Bluetooth page asks of the Bluetooth actions, and how it follows
//! changes made elsewhere.

use async_channel::Sender;
use crowbar_actions::bluetooth::{
    self, BluetoothDeviceArgs, BluetoothSetArgs, BluetoothSnapshot, BluezPort, Discovery, Reader,
};
use crowbar_actions::dbus_props::watch::ObjectWatcher;
use crowbar_actions::{ActionError, bluez};

/// The adapter and devices as the page shows them, or why they cannot be read.
pub(crate) type Reading = Result<BluetoothSnapshot, String>;

/// A scan the page started. It ends when this is stopped or dropped.
pub(crate) trait Scan: Send {
    fn stop(self: Box<Self>) -> Result<BluetoothSnapshot, ActionError>;
}

impl<P: BluezPort + Send> Scan for Discovery<P> {
    fn stop(self: Box<Self>) -> Result<BluetoothSnapshot, ActionError> {
        Self::stop(*self)
    }
}

pub(crate) trait BluetoothBackend: Send + Sync {
    fn fetch(&self) -> Result<BluetoothSnapshot, ActionError>;
    fn set(&self, args: &BluetoothSetArgs) -> Result<BluetoothSnapshot, ActionError>;
    fn start_scan(&self) -> Result<(Box<dyn Scan>, BluetoothSnapshot), ActionError>;
    fn pair(&self, args: &BluetoothDeviceArgs) -> Result<BluetoothSnapshot, ActionError>;
    fn connect(&self, args: &BluetoothDeviceArgs) -> Result<BluetoothSnapshot, ActionError>;
    fn disconnect(&self, args: &BluetoothDeviceArgs) -> Result<BluetoothSnapshot, ActionError>;
    fn remove(&self, args: &BluetoothDeviceArgs) -> Result<BluetoothSnapshot, ActionError>;
    /// Sends a reading after each change to what the page shows, until the
    /// value returned is dropped.
    fn watch(&self, readings: Sender<Reading>) -> Option<Box<dyn Send>>;
}

/// The actions, on BlueZ.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct SystemBluetoothBackend;

impl BluetoothBackend for SystemBluetoothBackend {
    fn fetch(&self) -> Result<BluetoothSnapshot, ActionError> {
        bluetooth::get()
    }

    fn set(&self, args: &BluetoothSetArgs) -> Result<BluetoothSnapshot, ActionError> {
        bluetooth::set(args)
    }

    fn start_scan(&self) -> Result<(Box<dyn Scan>, BluetoothSnapshot), ActionError> {
        let (scan, snapshot) = Discovery::start()?;
        Ok((Box::new(scan), snapshot))
    }

    fn pair(&self, args: &BluetoothDeviceArgs) -> Result<BluetoothSnapshot, ActionError> {
        bluetooth::pair(args)
    }

    fn connect(&self, args: &BluetoothDeviceArgs) -> Result<BluetoothSnapshot, ActionError> {
        bluetooth::connect(args)
    }

    fn disconnect(&self, args: &BluetoothDeviceArgs) -> Result<BluetoothSnapshot, ActionError> {
        bluetooth::disconnect(args)
    }

    fn remove(&self, args: &BluetoothDeviceArgs) -> Result<BluetoothSnapshot, ActionError> {
        bluetooth::remove(args)
    }

    fn watch(&self, readings: Sender<Reading>) -> Option<Box<dyn Send>> {
        let mut reader = Reader::default();
        let mut told = None;
        let watcher = ObjectWatcher::spawn(bluez::BUS_NAME, move || {
            let read = reader.read();
            if read.is_err() {
                reader = Reader::default();
            }
            tell(&mut told, reading(read), &readings)
        });
        match watcher {
            Ok(watcher) => Some(Box::new(watcher)),
            Err(err) => {
                log::warn!("STUDIO event=bluetooth-watch-failed {err}");
                None
            }
        }
    }
}

/// Leaves out what the page does not show, so a change to it alone, such as a
/// signal that moves several times a second, is no change to the page.
pub(crate) fn reading(read: Result<BluetoothSnapshot, ActionError>) -> Reading {
    let mut snapshot = read.map_err(|error| error.message)?;
    for device in &mut snapshot.devices {
        device.signal_dbm = None;
        device.icon = None;
        device.trusted = false;
    }
    Ok(snapshot)
}

/// Sends `reading` unless the last one sent shows the same devices, in any
/// order. Returns false once nobody listens.
fn tell(told: &mut Option<Reading>, reading: Reading, readings: &Sender<Reading>) -> bool {
    let mut shown = reading.clone();
    if let Ok(snapshot) = &mut shown {
        snapshot.devices.sort_by(|a, b| a.address.cmp(&b.address));
    }
    if told.as_ref() == Some(&shown) {
        return !readings.is_closed();
    }
    *told = Some(shown);
    readings.send_blocking(reading).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_actions::bluetooth::BluetoothDevice;

    fn device(last: u8, signal_dbm: i16) -> BluetoothDevice {
        BluetoothDevice {
            address: format!("02:00:00:00:00:{last:02X}"),
            name: format!("Device {last}"),
            icon: None,
            paired: false,
            trusted: false,
            connected: false,
            signal_dbm: Some(signal_dbm),
            battery_percent: None,
        }
    }

    #[test]
    fn a_signal_that_moves_or_reorders_the_devices_is_not_told_and_a_new_battery_level_is() {
        let (tx, rx) = async_channel::unbounded();
        let mut told = None;
        let mut snapshot = BluetoothSnapshot {
            adapter: None,
            devices: vec![device(1, -40), device(2, -60)],
        };
        assert!(tell(&mut told, reading(Ok(snapshot.clone())), &tx));
        for signal in -90..-60 {
            snapshot.devices.reverse();
            snapshot.devices[0].signal_dbm = Some(signal);
            assert!(tell(&mut told, reading(Ok(snapshot.clone())), &tx));
        }
        assert_eq!(rx.len(), 1);
        snapshot.devices[0].battery_percent = Some(80);
        assert!(tell(&mut told, reading(Ok(snapshot.clone())), &tx));
        let stopped = || reading(Err(ActionError::unavailable("Bluetooth stopped.")));
        assert!(tell(&mut told, stopped(), &tx));
        assert!(tell(&mut told, stopped(), &tx));
        assert_eq!(rx.len(), 3);
        drop(rx);
        assert!(!tell(&mut told, stopped(), &tx));
    }
}
