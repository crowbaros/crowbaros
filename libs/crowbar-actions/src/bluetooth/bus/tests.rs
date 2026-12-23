// SPDX-License-Identifier: MIT
//! The port against a BlueZ in this process, over a socket pair and no bus.

use super::*;
use crate::bluetooth::{BluetoothDeviceArgs, BluetoothScanArgs, BluetoothSetArgs, get_with, pair_with};
use crate::bluetooth::{remove_with, scan_with, set_with};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use zbus::fdo::ObjectManager;
use zbus::object_server::Interface;
use zbus::zvariant::OwnedObjectPath;

const ADAPTER: &str = "/org/bluez/hci0";
const DEVICE: &str = "/org/bluez/hci0/dev_1";
const ADDRESS: &str = "02:00:00:00:00:10";

#[derive(Default)]
struct Peer {
    powered: bool,
    scanning: Option<usize>,
    paired: bool,
    trusted: bool,
    connected: bool,
    agent: Option<(usize, OwnedObjectPath)>,
    said: Vec<String>,
}

type Shared = Arc<Mutex<Peer>>;

struct Adapter(usize, Shared);

#[zbus::interface(name = "org.bluez.Adapter1")]
impl Adapter {
    #[zbus(property)]
    fn address(&self) -> String {
        "02:00:00:00:00:02".into()
    }

    #[zbus(property)]
    fn powered(&self) -> bool {
        self.1.lock().unwrap().powered
    }

    #[zbus(property)]
    fn set_powered(&mut self, on: bool) {
        self.1.lock().unwrap().powered = on;
    }

    #[zbus(property)]
    fn discovering(&self) -> bool {
        self.1.lock().unwrap().scanning.is_some()
    }

    fn start_discovery(&self) {
        self.1.lock().unwrap().scanning = Some(self.0);
    }

    fn stop_discovery(&self) {
        let mut peer = self.1.lock().unwrap();
        assert_eq!(peer.scanning.take(), Some(self.0), "one connection holds the scan");
        peer.said.push("stopped scanning".into());
    }

    fn remove_device(&self, device: ObjectPath<'_>) {
        assert_eq!(device.as_str(), DEVICE);
        self.1.lock().unwrap().paired = false;
    }
}

struct Device(usize, Shared);

#[zbus::interface(name = "org.bluez.Device1")]
impl Device {
    #[zbus(property)]
    fn adapter(&self) -> OwnedObjectPath {
        ADAPTER.try_into().unwrap()
    }

    #[zbus(property)]
    fn address(&self) -> String {
        ADDRESS.into()
    }

    #[zbus(property)]
    fn paired(&self) -> bool {
        self.1.lock().unwrap().paired
    }

    #[zbus(property)]
    fn trusted(&self) -> bool {
        self.1.lock().unwrap().trusted
    }

    #[zbus(property)]
    fn set_trusted(&mut self, on: bool) {
        self.1.lock().unwrap().trusted = on;
    }

    #[zbus(property)]
    fn connected(&self) -> bool {
        self.1.lock().unwrap().connected
    }

    async fn pair(&self, #[zbus(connection)] connection: &zbus::Connection) {
        let (owner, agent) = self.1.lock().unwrap().agent.clone().unwrap();
        assert_eq!(owner, self.0, "the connection that pairs offers the agent");
        for device in [DEVICE, "/org/bluez/hci0/dev_2"] {
            let device = ObjectPath::try_from(device).unwrap();
            let answer = connection
                .call_method(
                    None::<&str>,
                    &agent,
                    Some(bluez::AGENT_INTERFACE),
                    "RequestConfirmation",
                    &(device, 123_456u32),
                )
                .await;
            let said = match answer {
                Ok(_) => "yes".to_owned(),
                Err(zbus::Error::MethodError(name, ..)) => name.to_string(),
                Err(error) => error.to_string(),
            };
            self.1.lock().unwrap().said.push(said);
        }
        self.1.lock().unwrap().paired = true;
    }

    fn connect(&self) {
        self.1.lock().unwrap().connected = true;
    }
}

struct Agents(usize, Shared);

#[zbus::interface(name = "org.bluez.AgentManager1")]
impl Agents {
    fn register_agent(&self, agent: OwnedObjectPath, capability: String) {
        assert_eq!(capability, "NoInputNoOutput");
        self.1.lock().unwrap().agent = Some((self.0, agent));
    }

    fn unregister_agent(&self, agent: OwnedObjectPath) {
        let mut peer = self.1.lock().unwrap();
        assert_eq!(peer.agent.take(), Some((self.0, agent)));
        peer.said.push("no agent".into());
    }
}

fn bus(peer: &Shared) -> Bus {
    let peer = peer.clone();
    let servers = Mutex::new(Vec::new());
    Bus::over(Box::new(move |limit| {
        let (ours, theirs) = UnixStream::pair()?;
        let mut servers = servers.lock().unwrap();
        let (id, peer) = (servers.len(), peer.clone());
        let server = thread::spawn(move || {
            Builder::async_io_unix_stream(theirs)
                .server(zbus::Guid::generate())?
                .p2p()
                .serve_at("/", ObjectManager)?
                .serve_at(ADAPTER, Adapter(id, peer.clone()))?
                .serve_at(DEVICE, Device(id, peer.clone()))?
                .serve_at(bluez::AGENT_MANAGER_PATH, Agents(id, peer))?
                .build()
        });
        let client = Builder::async_io_unix_stream(ours)
            .p2p()
            .method_timeout(limit)
            .build()?;
        servers.push(server.join().unwrap()?);
        Ok(client)
    }))
}

#[test]
fn the_agent_serves_the_interface_bluez_calls() {
    assert_eq!(Agent::name().as_str(), bluez::AGENT_INTERFACE);
}

#[test]
fn each_call_reaches_bluez_and_the_agent_answers_for_the_chosen_device_alone() {
    let peer = Shared::default();
    let mut port = bus(&peer);
    let off = get_with(&mut port).unwrap();
    assert!(!off.adapter.unwrap().powered);
    let args = BluetoothSetArgs {
        powered: true,
        adapter: None,
    };
    assert!(set_with(&args, &mut port).unwrap().adapter.unwrap().powered);

    let args = BluetoothDeviceArgs {
        address: ADDRESS.into(),
        name: None,
    };
    let paired = pair_with(&args, &mut port).unwrap();
    let device = &paired.devices[0];
    assert!(device.paired && device.trusted && device.connected, "{device:?}");
    let removed = remove_with(&args, &mut port).unwrap();
    assert!(!removed.devices[0].paired);
    drop(port);
    for _ in 0..200 {
        if peer.lock().unwrap().said.len() == 3 {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        peer.lock().unwrap().said,
        ["yes", "org.bluez.Error.Rejected", "no agent"]
    );
}

#[test]
fn a_scan_starts_and_stops_on_one_connection() {
    let peer = Shared::default();
    peer.lock().unwrap().powered = true;
    let found = scan_with(&BluetoothScanArgs { seconds: Some(1) }, bus(&peer)).unwrap();
    assert!(!found.adapter.unwrap().scanning);
    assert_eq!(found.devices.len(), 1);
    assert_eq!(peer.lock().unwrap().said, ["stopped scanning"]);
}
