// SPDX-License-Identifier: MIT
//! The Bluetooth adapter and its devices, read and changed through BlueZ.

mod bus;
#[cfg(any(test, feature = "test-support"))]
pub mod fake;
mod port;
#[cfg(test)]
mod tests;

pub use port::{AdapterObject, BluezPort, DeviceCall, DeviceObject, Fault, Radio};

use crate::ActionError;
use bus::Bus;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// How long `bluetooth scan` looks for devices when it is not told.
pub const DEFAULT_SCAN_SECONDS: u32 = 8;
/// The longest `bluetooth scan` looks for devices.
pub const MAX_SCAN_SECONDS: u32 = 30;
/// How long a pairing may take before it is given up.
pub const PAIR_LIMIT: Duration = Duration::from_secs(60);
/// How long a connection may take before it is given up.
pub const CONNECT_LIMIT: Duration = Duration::from_secs(30);

const DISCONNECT_LIMIT: Duration = Duration::from_secs(10);
const WATCH_EVERY: Duration = Duration::from_millis(250);
const SETTLE_EVERY: Duration = Duration::from_millis(100);
const POWER_LIMIT: Duration = Duration::from_secs(3);
const SETTLE_LIMIT: Duration = Duration::from_secs(1);

/// Arguments for `bluetooth get`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BluetoothGetArgs {}

/// Arguments for `bluetooth set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BluetoothSetArgs {
    pub powered: bool,
    /// The address of the adapter that was read, so another one in its place
    /// is left alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<String>,
}

/// Arguments for `bluetooth scan`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BluetoothScanArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u32>,
}

/// Arguments for the actions on one device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BluetoothDeviceArgs {
    pub address: String,
    /// The name that was read, so another device in its place is left alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// The adapter as BlueZ reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BluetoothAdapter {
    pub name: String,
    pub address: String,
    pub powered: bool,
    /// Whether any program is looking for devices.
    pub scanning: bool,
}

/// A device the adapter is paired with or has seen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BluetoothDevice {
    pub address: String,
    pub name: String,
    /// The name of an icon for the device's kind, such as `audio-headset`.
    pub icon: Option<String>,
    pub paired: bool,
    pub trusted: bool,
    pub connected: bool,
    /// The strength of the signal, for a device seen in the current scan.
    pub signal_dbm: Option<i16>,
    pub battery_percent: Option<u8>,
}

/// The adapter and its devices: connected ones first, then paired ones, then
/// the others from the strongest signal down.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BluetoothSnapshot {
    /// `None` when the machine has no adapter.
    pub adapter: Option<BluetoothAdapter>,
    pub devices: Vec<BluetoothDevice>,
}

/// An address as BlueZ writes it, from one in any letter case.
pub fn normalize_address(address: &str) -> Result<String, ActionError> {
    let mut pairs = address.split(':');
    let six = (0..6).all(|_| {
        pairs
            .next()
            .is_some_and(|pair| pair.len() == 2 && pair.bytes().all(|b| b.is_ascii_hexdigit()))
    });
    if six && pairs.next().is_none() {
        Ok(address.to_ascii_uppercase())
    } else {
        Err(ActionError::invalid_input(
            "A Bluetooth address is six pairs of hexadecimal digits, such as 02:00:00:00:00:10. 'crowbar bluetooth get' lists them.",
        ))
    }
}

struct Target {
    address: String,
    name: Option<String>,
}

/// Where a call began, to tell whether it is still there. The device is
/// followed by its path, since it can take another address as it pairs.
struct Place {
    adapter_path: String,
    adapter_address: String,
    device: DeviceObject,
}

impl Target {
    fn new(args: &BluetoothDeviceArgs) -> Result<Self, ActionError> {
        if args.name.as_ref().is_some_and(|name| name.trim().is_empty()) {
            return Err(ActionError::invalid_input(
                "Provide the device name from 'crowbar bluetooth get' or leave it out.",
            ));
        }
        Ok(Self {
            address: normalize_address(&args.address)?,
            name: args.name.clone(),
        })
    }

    fn find(&self, radio: &Radio) -> Result<Place, ActionError> {
        let adapter = ready_adapter(radio)?;
        let device = radio.device(&self.address).ok_or_else(|| {
            ActionError::conflict(format!(
                "No Bluetooth device {} is known. Run 'crowbar bluetooth scan' and choose a device again.",
                self.address
            ))
        })?;
        if self.name.as_ref().is_some_and(|name| *name != device.device.name) {
            return Err(ActionError::conflict(format!(
                "Bluetooth device {} has changed. Run 'crowbar bluetooth get' and choose a device again.",
                self.address
            )));
        }
        Ok(Place {
            adapter_path: adapter.path.clone(),
            adapter_address: adapter.adapter.address.clone(),
            device: device.clone(),
        })
    }
}

impl Place {
    fn adapter_is_there(&self, radio: &Radio) -> bool {
        radio
            .adapter
            .as_ref()
            .is_some_and(|now| now.path == self.adapter_path && now.adapter.address == self.adapter_address)
    }

    fn device<'a>(&self, radio: &'a Radio) -> Option<&'a BluetoothDevice> {
        radio.device_at(&self.device.path)
    }

    fn check(&self, radio: &Radio) -> Result<(), ActionError> {
        if !self.adapter_is_there(radio) {
            Err(adapter_removed())
        } else if self.device(radio).is_none() {
            Err(ActionError::unavailable(
                "The Bluetooth device went out of range or was removed.",
            ))
        } else {
            Ok(())
        }
    }

    fn explain(&self, port: &mut impl BluezPort, fault: Fault) -> ActionError {
        match port.read() {
            Err(lost) => lost.into(),
            Ok(radio) if !self.adapter_is_there(&radio) => adapter_removed(),
            Ok(radio) if fault == Fault::Gone => self.check(&radio).err().unwrap_or_else(|| fault.into()),
            Ok(_) => fault.into(),
        }
    }
}

fn adapter_removed() -> ActionError {
    ActionError::unavailable("The Bluetooth adapter was removed.")
}

fn adapter_of(radio: &Radio) -> Result<&AdapterObject, ActionError> {
    radio
        .adapter
        .as_ref()
        .ok_or_else(|| ActionError::unavailable("No Bluetooth adapter was found."))
}

fn ready_adapter(radio: &Radio) -> Result<&AdapterObject, ActionError> {
    adapter_of(radio).and_then(|adapter| {
        if adapter.adapter.powered {
            Ok(adapter)
        } else {
            Err(port::off())
        }
    })
}

/// Reads until `done`, or until `limit` is over, and gives the last reading.
fn settle(
    port: &mut impl BluezPort,
    limit: Duration,
    mut done: impl FnMut(&Radio) -> bool,
) -> Result<Radio, ActionError> {
    let mut left = limit;
    loop {
        let radio = port.read()?;
        if done(&radio) || left.is_zero() {
            return Ok(radio);
        }
        port.pause(SETTLE_EVERY);
        left = left.saturating_sub(SETTLE_EVERY);
    }
}

/// Waits for BlueZ to answer a call on a device, and gives it up when the
/// adapter or the device goes or when `limit` is over.
fn carry_out(
    port: &mut impl BluezPort,
    place: &Place,
    call: DeviceCall,
    limit: Duration,
) -> Result<Result<(), Fault>, ActionError> {
    let path = &place.device.path;
    if let Err(fault) = port.begin(path, call) {
        return Err(place.explain(port, fault));
    }
    let mut left = limit;
    let stopped = loop {
        if let Some(answer) = port.answer(WATCH_EVERY.min(left)) {
            return Ok(answer);
        }
        left = left.saturating_sub(WATCH_EVERY);
        let lost = match port.read() {
            Ok(radio) => place.check(&radio).err(),
            Err(fault) => Some(fault.into()),
        };
        if let Some(lost) = lost {
            break lost;
        }
        if left.is_zero() {
            break call.ran_out();
        }
    };
    port.give_up(path, call);
    Err(stopped)
}

fn device_call(port: &mut impl BluezPort, place: &Place, call: DeviceCall, limit: Duration) -> Result<(), ActionError> {
    match carry_out(port, place, call, limit)? {
        Ok(()) => Ok(()),
        Err(fault) if call.in_effect_already(fault) => Ok(()),
        Err(fault) => Err(place.explain(port, fault)),
    }
}

/// Reads the adapter and devices of `bluetooth get` from BlueZ.
pub fn get() -> Result<BluetoothSnapshot, ActionError> {
    get_with(&mut Bus::new())
}

/// [`get`] through a given port.
pub fn get_with(port: &mut impl BluezPort) -> Result<BluetoothSnapshot, ActionError> {
    Ok(port.read()?.snapshot())
}

/// Reads over one connection, for a program that reads after every change.
pub struct Reader(Bus);

impl Default for Reader {
    fn default() -> Self {
        Self(Bus::new())
    }
}

impl Reader {
    pub fn read(&mut self) -> Result<BluetoothSnapshot, ActionError> {
        get_with(&mut self.0)
    }
}

/// Turns the adapter on or off and waits until BlueZ reports it.
pub fn set(args: &BluetoothSetArgs) -> Result<BluetoothSnapshot, ActionError> {
    set_with(args, &mut Bus::new())
}

/// [`set`] through a given port.
pub fn set_with(args: &BluetoothSetArgs, port: &mut impl BluezPort) -> Result<BluetoothSnapshot, ActionError> {
    let guard = args.adapter.as_deref().map(normalize_address).transpose()?;
    let radio = port.read()?;
    let AdapterObject { path, blocked, adapter } = adapter_of(&radio)?.clone();
    if guard.is_some_and(|address| address != adapter.address) {
        return Err(ActionError::conflict(
            "The Bluetooth adapter has changed. Run 'crowbar bluetooth get' and try again.",
        ));
    }
    if adapter.powered == args.powered {
        return Ok(radio.snapshot());
    }
    if args.powered && blocked {
        return Err(port::blocked());
    }
    let same = |radio: &Radio| {
        radio
            .adapter
            .as_ref()
            .filter(|now| now.path == path && now.adapter.address == adapter.address)
            .map(|now| now.adapter.powered)
    };
    let did_not = || {
        let state = if args.powered { "on" } else { "off" };
        ActionError::io(format!("Bluetooth did not turn {state}. Try again."))
    };
    if let Err(fault) = port.set_powered(&path, args.powered) {
        return Err(match port.read() {
            Err(lost) => lost.into(),
            Ok(radio) if same(&radio).is_none() => adapter_removed(),
            Ok(_) if matches!(fault, Fault::Unreachable | Fault::Other) => did_not(),
            Ok(_) => fault.into(),
        });
    }
    let radio = settle(port, POWER_LIMIT, |radio| same(radio) != Some(!args.powered))?;
    match same(&radio) {
        None => Err(adapter_removed()),
        Some(powered) if powered == args.powered => Ok(radio.snapshot()),
        Some(_) => Err(did_not()),
    }
}

/// A scan of this program's own. BlueZ keeps it going only while the
/// connection that started it stays open, so it lasts as long as this value
/// and ends when it is dropped. Another program's scan is left alone.
pub struct Discovery<P: BluezPort = Bus> {
    port: P,
    adapter: AdapterObject,
    stopped: bool,
}

impl Discovery {
    /// Starts looking for devices.
    pub fn start() -> Result<(Self, BluetoothSnapshot), ActionError> {
        Self::start_with(Bus::new())
    }
}

impl<P: BluezPort> Discovery<P> {
    /// [`Discovery::start`] through a given port.
    pub fn start_with(mut port: P) -> Result<(Self, BluetoothSnapshot), ActionError> {
        let radio = port.read()?;
        let adapter = ready_adapter(&radio)?.clone();
        let mut tries = SETTLE_LIMIT;
        while let Err(fault) = port.start_discovery(&adapter.path) {
            if fault == Fault::Busy && !tries.is_zero() {
                port.pause(SETTLE_EVERY);
                tries = tries.saturating_sub(SETTLE_EVERY);
                continue;
            }
            return Err(match port.read() {
                Err(lost) => lost.into(),
                Ok(radio) if adapter.in_reading(&radio).is_none() => adapter_removed(),
                Ok(_) if matches!(fault, Fault::Unreachable | Fault::Other) => {
                    ActionError::io("The scan for Bluetooth devices did not start. Try again.")
                }
                Ok(_) => fault.into(),
            });
        }
        let mut discovery = Self {
            port,
            adapter,
            stopped: false,
        };
        let started = &discovery.adapter;
        let radio = settle(&mut discovery.port, SETTLE_LIMIT, |radio| {
            started.in_reading(radio).is_none_or(|adapter| adapter.scanning)
        })?;
        discovery.check(&radio)?;
        Ok((discovery, radio.snapshot()))
    }

    /// Ends this scan. The adapter still reads as scanning when another
    /// program is looking for devices too.
    pub fn stop(mut self) -> Result<BluetoothSnapshot, ActionError> {
        Ok(self.finish()?.snapshot())
    }

    fn finish(&mut self) -> Result<Radio, ActionError> {
        self.end();
        let started = &self.adapter;
        settle(&mut self.port, SETTLE_LIMIT, |radio| {
            started.in_reading(radio).is_none_or(|adapter| !adapter.scanning)
        })
    }

    fn check(&self, radio: &Radio) -> Result<(), ActionError> {
        match self.adapter.in_reading(radio) {
            None => Err(adapter_removed()),
            Some(adapter) if !adapter.powered => Err(ActionError::unavailable("Bluetooth was turned off.")),
            Some(_) => Ok(()),
        }
    }

    fn end(&mut self) {
        if !std::mem::replace(&mut self.stopped, true) {
            self.port.stop_discovery(&self.adapter.path);
        }
    }
}

impl<P: BluezPort> Drop for Discovery<P> {
    fn drop(&mut self) {
        self.end();
    }
}

/// Looks for devices for a while and answers with those it found.
pub fn scan(args: &BluetoothScanArgs) -> Result<BluetoothSnapshot, ActionError> {
    scan_with(args, Bus::new())
}

/// [`scan`] through a given port.
pub fn scan_with(args: &BluetoothScanArgs, port: impl BluezPort) -> Result<BluetoothSnapshot, ActionError> {
    let seconds = args.seconds.unwrap_or(DEFAULT_SCAN_SECONDS);
    if !(1..=MAX_SCAN_SECONDS).contains(&seconds) {
        return Err(ActionError::invalid_input(format!(
            "Scan for 1 to {MAX_SCAN_SECONDS} seconds."
        )));
    }
    let (mut discovery, mut found) = Discovery::start_with(port)?;
    let mut left = Duration::from_secs(seconds.into());
    while !left.is_zero() {
        discovery.port.pause(WATCH_EVERY);
        left = left.saturating_sub(WATCH_EVERY);
        let radio = discovery.port.read()?;
        discovery.check(&radio)?;
        found = radio.snapshot();
    }
    let after = discovery.finish()?;
    discovery.check(&after)?;
    Ok(BluetoothSnapshot {
        adapter: after.snapshot().adapter,
        devices: found.devices,
    })
}

/// Pairs with a device, trusts it to connect by itself and connects to it. A
/// device that pairs and does not connect is a success with `connected`
/// false. The address in the answer can differ from the one given.
pub fn pair(args: &BluetoothDeviceArgs) -> Result<BluetoothSnapshot, ActionError> {
    pair_with(args, &mut Bus::new())
}

/// [`pair`] through a given port.
pub fn pair_with(args: &BluetoothDeviceArgs, port: &mut impl BluezPort) -> Result<BluetoothSnapshot, ActionError> {
    let target = Target::new(args)?;
    let radio = port.read()?;
    let place = target.find(&radio)?;
    if place.device.device.paired {
        return Ok(radio.snapshot());
    }
    if let Err(fault) = port.register_agent(&place.device.path) {
        port.unregister_agent();
        return Err(match port.read() {
            Err(lost) => lost.into(),
            Ok(radio) => match place.check(&radio) {
                Err(lost) => lost,
                Ok(()) if matches!(fault, Fault::Already | Fault::Unreachable | Fault::Other) => ActionError {
                    message: "BlueZ did not let CrowbarOS answer for the pairing. Nothing was paired.".into(),
                    ..fault.into()
                },
                Ok(()) => fault.into(),
            },
        });
    }
    let paired = pair_and_connect(port, &place);
    port.unregister_agent();
    let connected = paired?;
    let is_paired = |radio: &Radio| place.device(radio).is_some_and(|now| now.paired);
    let radio = settle(port, SETTLE_LIMIT, |radio| {
        let shown = |now: &BluetoothDevice| now.paired && (now.connected || !connected);
        !place.adapter_is_there(radio) || place.device(radio).is_some_and(shown)
    })?;
    place.check(&radio)?;
    if is_paired(&radio) {
        Ok(radio.snapshot())
    } else {
        Err(ActionError::io("The Bluetooth device did not stay paired. Try again."))
    }
}

/// Says whether BlueZ took the connection too.
fn pair_and_connect(port: &mut impl BluezPort, place: &Place) -> Result<bool, ActionError> {
    device_call(port, place, DeviceCall::Pair, PAIR_LIMIT)?;
    let _ = port.trust(&place.device.path);
    if let Err(error) = device_call(port, place, DeviceCall::Connect, CONNECT_LIMIT) {
        let radio = port.read()?;
        return place.check(&radio).map(|()| false).map_err(|_| error);
    }
    Ok(true)
}

/// Connects to a paired device.
pub fn connect(args: &BluetoothDeviceArgs) -> Result<BluetoothSnapshot, ActionError> {
    connect_with(args, &mut Bus::new())
}

/// [`connect`] through a given port.
pub fn connect_with(args: &BluetoothDeviceArgs, port: &mut impl BluezPort) -> Result<BluetoothSnapshot, ActionError> {
    link(args, port, true)
}

/// Disconnects from a device and keeps its pairing.
pub fn disconnect(args: &BluetoothDeviceArgs) -> Result<BluetoothSnapshot, ActionError> {
    disconnect_with(args, &mut Bus::new())
}

/// [`disconnect`] through a given port.
pub fn disconnect_with(
    args: &BluetoothDeviceArgs,
    port: &mut impl BluezPort,
) -> Result<BluetoothSnapshot, ActionError> {
    link(args, port, false)
}

fn link(
    args: &BluetoothDeviceArgs,
    port: &mut impl BluezPort,
    connect: bool,
) -> Result<BluetoothSnapshot, ActionError> {
    let target = Target::new(args)?;
    let radio = port.read()?;
    let place = target.find(&radio)?;
    let device = &place.device.device;
    if device.connected == connect {
        return Ok(radio.snapshot());
    }
    if connect && !device.paired {
        return Err(ActionError::conflict(format!(
            "Bluetooth device {} is not paired. Pair it first.",
            device.address
        )));
    }
    let (call, limit) = if connect {
        (DeviceCall::Connect, CONNECT_LIMIT)
    } else {
        (DeviceCall::Disconnect, DISCONNECT_LIMIT)
    };
    device_call(port, &place, call, limit)?;
    let is_done = |radio: &Radio| place.device(radio).map_or(!connect, |now| now.connected == connect);
    let radio = settle(port, SETTLE_LIMIT, |radio| {
        !place.adapter_is_there(radio) || is_done(radio)
    })?;
    if !place.adapter_is_there(&radio) {
        return Err(adapter_removed());
    }
    if is_done(&radio) {
        return Ok(radio.snapshot());
    }
    Err(ActionError::io(if connect {
        "The Bluetooth device did not stay connected. Try again."
    } else {
        "The Bluetooth device is still connected. Try again."
    }))
}

/// Forgets a paired device, so it has to pair again.
pub fn remove(args: &BluetoothDeviceArgs) -> Result<BluetoothSnapshot, ActionError> {
    remove_with(args, &mut Bus::new())
}

/// [`remove`] through a given port.
pub fn remove_with(args: &BluetoothDeviceArgs, port: &mut impl BluezPort) -> Result<BluetoothSnapshot, ActionError> {
    let target = Target::new(args)?;
    let radio = port.read()?;
    let place = target.find(&radio)?;
    if !place.device.device.paired {
        return Ok(radio.snapshot());
    }
    let removed = port.remove(&place.adapter_path, &place.device.path);
    if let Err(fault) = removed
        && fault != Fault::Gone
    {
        return Err(place.explain(port, fault));
    }
    let is_paired = |radio: &Radio| place.device(radio).is_some_and(|now| now.paired);
    let radio = settle(port, SETTLE_LIMIT, |radio| {
        !place.adapter_is_there(radio) || !is_paired(radio)
    })?;
    if !place.adapter_is_there(&radio) {
        Err(adapter_removed())
    } else if is_paired(&radio) {
        Err(ActionError::io("The Bluetooth device is still paired. Try again."))
    } else {
        Ok(radio.snapshot())
    }
}
