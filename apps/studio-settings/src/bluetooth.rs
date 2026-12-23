// SPDX-License-Identifier: MIT
//! What the Bluetooth page asks of the Bluetooth actions, and how it follows
//! changes made elsewhere.

use crate::latest::Begun;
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
    /// Sends a reading after each change to BlueZ's objects, until the value
    /// returned is dropped. The page tells whether it shows anything new.
    fn watch(&self, readings: Sender<Begun<Reading>>) -> Option<Box<dyn Send>>;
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

    fn watch(&self, readings: Sender<Begun<Reading>>) -> Option<Box<dyn Send>> {
        let mut reader = Reader::default();
        let watcher = ObjectWatcher::spawn(bluez::BUS_NAME, move || {
            tell(&readings, || {
                let read = reader.read();
                if read.is_err() {
                    reader = Reader::default();
                }
                read
            })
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

/// Sends every reading, even one like the last, since the page's own actions
/// change what it shows in between. Returns false once nobody listens.
pub(crate) fn tell(
    readings: &Sender<Begun<Reading>>,
    read: impl FnOnce() -> Result<BluetoothSnapshot, ActionError>,
) -> bool {
    readings.send_blocking(Begun::read(|| reading(read()))).is_ok()
}
