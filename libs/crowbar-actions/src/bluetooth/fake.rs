// SPDX-License-Identifier: MIT
//! A BlueZ in memory, for tests of the actions and of the programs that call
//! them. Time passes only as the actions wait.

use super::port::{AdapterObject, BluezPort, DeviceCall, DeviceObject, Fault, Radio};
use super::{BluetoothAdapter, BluetoothDevice, BluetoothSnapshot};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// One thing the actions asked for. A device is named by its path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    Power(bool),
    StartDiscovery,
    StopDiscovery,
    RegisterAgent(String),
    UnregisterAgent,
    Trust(String),
    Call(DeviceCall, String),
    GiveUp(DeviceCall, String),
    Remove(String),
}

type Event = Box<dyn FnOnce(&mut World) + Send>;

#[derive(Default)]
struct World {
    radio: Radio,
    stopped: Option<Fault>,
    asked: Vec<Asked>,
    faults: Vec<(Asked, Fault)>,
    ignored: Vec<Asked>,
    silent: Vec<DeviceCall>,
    slow: Vec<(DeviceCall, Duration)>,
    waiting: Option<Result<(), Fault>>,
    later: Vec<(Duration, Event)>,
    now: Duration,
    own_scan: bool,
    others_scan: bool,
}

impl World {
    /// Notes what was asked for and says whether it takes effect.
    fn ask(&mut self, asked: Asked) -> Result<bool, Fault> {
        self.asked.push(asked.clone());
        if let Some(fault) = self.stopped {
            return Err(fault);
        }
        match self.faults.iter().position(|(on, _)| *on == asked) {
            Some(at) => Err(self.faults.remove(at).1),
            None => Ok(!self.ignored.contains(&asked)),
        }
    }

    fn pass(&mut self, time: Duration) {
        self.now += time;
        let (due, later) = std::mem::take(&mut self.later)
            .into_iter()
            .partition(|(at, _)| *at <= self.now);
        self.later = later;
        for (_, event) in due {
            event(self);
        }
    }

    fn show_scanning(&mut self) {
        let scanning = self.own_scan || self.others_scan;
        if let Some(object) = &mut self.radio.adapter {
            object.adapter.scanning = scanning;
        }
    }

    fn device(&mut self, path: &str) -> Result<&mut BluetoothDevice, Fault> {
        self.radio
            .devices
            .iter_mut()
            .find(|object| object.path == path)
            .map(|object| &mut object.device)
            .ok_or(Fault::Gone)
    }

    fn carry_out(&mut self, path: &str, call: DeviceCall, asked: Result<bool, Fault>) -> Result<(), Fault> {
        let takes_effect = asked?;
        let device = self.device(path)?;
        match call {
            _ if !takes_effect => {}
            DeviceCall::Pair => device.paired = true,
            DeviceCall::Connect => device.connected = true,
            DeviceCall::Disconnect => device.connected = false,
        }
        Ok(())
    }

    fn at(&mut self, time: Duration, event: Event) {
        self.later.push((self.now + time, event));
    }
}

/// A shared handle on the BlueZ in memory. A path is the address its object was
/// shown with, and stays the same when that address changes.
#[derive(Clone, Default)]
pub struct FakeBluez(Arc<Mutex<World>>);

impl FakeBluez {
    pub fn new(snapshot: BluetoothSnapshot) -> Self {
        let fake = Self::default();
        fake.show(snapshot);
        fake
    }

    fn world(&self) -> MutexGuard<'_, World> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Replaces the adapter and the devices.
    pub fn show(&self, snapshot: BluetoothSnapshot) {
        let mut world = self.world();
        world.others_scan = snapshot.adapter.as_ref().is_some_and(|adapter| adapter.scanning);
        world.radio = Radio {
            adapter: snapshot.adapter.map(|adapter| AdapterObject {
                path: adapter.address.clone(),
                blocked: false,
                adapter,
            }),
            devices: snapshot
                .devices
                .into_iter()
                .map(|device| DeviceObject {
                    path: device.address.clone(),
                    device,
                })
                .collect(),
        };
    }

    /// Changes the adapter and the devices, as another program would. A
    /// change to `scanning` is that program's own scan.
    pub fn change(&self, change: impl FnOnce(&mut BluetoothAdapter, &mut Vec<BluetoothDevice>)) {
        let mut snapshot = self.snapshot();
        let scanning = |snapshot: &BluetoothSnapshot| snapshot.adapter.as_ref().is_some_and(|a| a.scanning);
        let before = scanning(&snapshot);
        let others_scan = self.world().others_scan;
        if let Some(adapter) = &mut snapshot.adapter {
            change(adapter, &mut snapshot.devices);
        }
        let changed = scanning(&snapshot) != before;
        self.show(snapshot);
        if !changed {
            self.world().others_scan = others_scan;
        }
    }

    pub fn snapshot(&self) -> BluetoothSnapshot {
        self.world().radio.snapshot()
    }

    /// Holds the radio off, as rfkill does.
    pub fn block(&self) {
        if let Some(object) = &mut self.world().radio.adapter {
            object.blocked = true;
        }
    }

    /// Answers everything with `fault`, or answers again.
    pub fn stop(&self, fault: Option<Fault>) {
        self.world().stopped = fault;
    }

    /// Answers the next `asked` with `fault`.
    pub fn fail(&self, asked: Asked, fault: Fault) {
        self.world().faults.push((asked, fault));
    }

    /// Answers that `asked` was done, and does nothing.
    pub fn ignore(&self, asked: Asked) {
        self.world().ignored.push(asked);
    }

    /// Never answers `call`.
    pub fn never_answer(&self, call: DeviceCall) {
        self.world().silent.push(call);
    }

    /// Answers the next `call` once the actions have waited for `time`.
    pub fn answer_after(&self, call: DeviceCall, time: Duration) {
        self.world().slow.push((call, time));
    }

    /// Changes the objects once the actions have waited for `time` from now.
    pub fn after(&self, time: Duration, event: impl FnOnce(&mut Radio) + Send + 'static) {
        self.world().at(time, Box::new(|world| event(&mut world.radio)));
    }

    /// Answers everything with `fault` once the actions have waited for
    /// `time` from now.
    pub fn stop_after(&self, time: Duration, fault: Fault) {
        self.world()
            .at(time, Box::new(move |world| world.stopped = Some(fault)));
    }

    /// What was asked for since the last time this was read.
    pub fn take_asked(&self) -> Vec<Asked> {
        std::mem::take(&mut self.world().asked)
    }

    /// How long the actions have waited.
    pub fn waited(&self) -> Duration {
        self.world().now
    }
}

impl BluezPort for FakeBluez {
    fn read(&mut self) -> Result<Radio, Fault> {
        let world = self.world();
        world.stopped.map_or_else(|| Ok(world.radio.clone()), Err)
    }

    fn set_powered(&mut self, _: &str, powered: bool) -> Result<(), Fault> {
        let mut world = self.world();
        if !world.ask(Asked::Power(powered))? {
            return Ok(());
        }
        if !powered {
            world.own_scan = false;
            world.others_scan = false;
        }
        world.show_scanning();
        world.radio.adapter.as_mut().ok_or(Fault::Gone)?.adapter.powered = powered;
        Ok(())
    }

    fn start_discovery(&mut self, _: &str) -> Result<(), Fault> {
        let mut world = self.world();
        world.ask(Asked::StartDiscovery)?;
        world.own_scan = true;
        world.show_scanning();
        Ok(())
    }

    fn stop_discovery(&mut self, _: &str) {
        let mut world = self.world();
        let _ = world.ask(Asked::StopDiscovery);
        world.own_scan = false;
        world.show_scanning();
    }

    fn register_agent(&mut self, device: &str) -> Result<(), Fault> {
        self.world().ask(Asked::RegisterAgent(device.to_owned())).map(drop)
    }

    fn unregister_agent(&mut self) {
        let _ = self.world().ask(Asked::UnregisterAgent);
    }

    fn trust(&mut self, device: &str) -> Result<(), Fault> {
        let mut world = self.world();
        world.ask(Asked::Trust(device.to_owned()))?;
        world.device(device)?.trusted = true;
        Ok(())
    }

    fn begin(&mut self, device: &str, call: DeviceCall) -> Result<(), Fault> {
        let mut world = self.world();
        let answer = world.ask(Asked::Call(call, device.to_owned()));
        world.waiting = None;
        if let Some(at) = world.silent.iter().position(|silent| *silent == call) {
            world.silent.remove(at);
            return Ok(());
        }
        if let Some(at) = world.slow.iter().position(|(slow, _)| *slow == call) {
            let (_, time) = world.slow.remove(at);
            let device = device.to_owned();
            world.at(
                time,
                Box::new(move |world| world.waiting = Some(world.carry_out(&device, call, answer))),
            );
            return Ok(());
        }
        world.waiting = Some(world.carry_out(device, call, answer));
        Ok(())
    }

    fn answer(&mut self, wait: Duration) -> Option<Result<(), Fault>> {
        let mut world = self.world();
        let answer = world.waiting.take();
        if answer.is_none() {
            world.pass(wait);
        }
        answer
    }

    fn give_up(&mut self, device: &str, call: DeviceCall) {
        let _ = self.world().ask(Asked::GiveUp(call, device.to_owned()));
    }

    fn remove(&mut self, _: &str, device: &str) -> Result<(), Fault> {
        let mut world = self.world();
        let takes_effect = world.ask(Asked::Remove(device.to_owned()))?;
        world.device(device)?;
        world
            .radio
            .devices
            .retain(|object| !takes_effect || object.path != device);
        Ok(())
    }

    fn pause(&mut self, time: Duration) {
        self.world().pass(time);
    }
}
