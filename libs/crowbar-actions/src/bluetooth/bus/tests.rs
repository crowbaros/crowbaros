// SPDX-License-Identifier: MIT
//! The port against a BlueZ in this process, over a socket pair and no bus.

use super::*;
use crate::bluetooth::{BluetoothDeviceArgs, BluetoothScanArgs, BluetoothSetArgs, get_with, pair_with};
use crate::bluetooth::{remove_with, scan_with, set_with};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use zbus::fdo::ObjectManager;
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
    silent: bool,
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
    async fn register_agent(&self, agent: OwnedObjectPath, capability: String) {
        assert_eq!(capability, "NoInputNoOutput");
        let silent = {
            let mut peer = self.1.lock().unwrap();
            peer.agent = Some((self.0, agent));
            peer.silent
        };
        if silent {
            std::future::pending::<()>().await;
        }
    }

    fn unregister_agent(&self, agent: OwnedObjectPath) {
        let mut peer = self.1.lock().unwrap();
        assert_eq!(peer.agent.take(), Some((self.0, agent)));
        peer.said.push("no agent".into());
    }
}

fn bus(peer: &Shared) -> Bus {
    on_open(peer, |_| {})
}

fn on_open(peer: &Shared, ready: impl Fn(&Connection) + Send + 'static) -> Bus {
    let peer = peer.clone();
    let servers = Mutex::new(Vec::new());
    Bus::over(Box::new(move |limit, agent| {
        let (ours, theirs) = UnixStream::pair()?;
        let mut servers = servers.lock().unwrap();
        let (id, peer) = (servers.len(), peer.clone());
        let server = thread::spawn(move || {
            Builder::async_io_unix_stream(theirs)
                .server(zbus::Guid::generate())?
                .method_timeout(QUICK_LIMIT)
                .p2p()
                .serve_at("/", ObjectManager)?
                .serve_at(ADAPTER, Adapter(id, peer.clone()))?
                .serve_at(DEVICE, Device(id, peer.clone()))?
                .serve_at(bluez::AGENT_MANAGER_PATH, Agents(id, peer))?
                .build()
        });
        let client = open(Builder::async_io_unix_stream(ours).p2p(), limit, agent)?;
        let server = server.join().unwrap()?;
        ready(&server);
        servers.push(server);
        Ok(client)
    }))
}

fn hears(peer: &Shared, expected: &[&str]) {
    for _ in 0..2000 {
        if peer.lock().unwrap().said.len() == expected.len() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(peer.lock().unwrap().said, expected);
}

#[test]
fn the_pairing_connection_can_answer_as_soon_as_it_opens() {
    let peer = Shared::default();
    let mut port = on_open(&peer, |server| {
        let device = ObjectPath::try_from(DEVICE).unwrap();
        server
            .call_method(
                None::<&str>,
                AGENT_PATH,
                Some(bluez::AGENT_INTERFACE),
                "RequestConfirmation",
                &(device, 123_456u32),
            )
            .unwrap();
    });
    port.register_agent(DEVICE).unwrap();
    port.unregister_agent();
    hears(&peer, &["no agent"]);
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
    hears(&peer, &["yes", "org.bluez.Error.Rejected", "no agent"]);
}

#[test]
fn a_bluez_that_never_answers_for_the_agent_is_given_up_long_before_a_pairing_is() {
    let peer = Shared::default();
    {
        let mut peer = peer.lock().unwrap();
        peer.powered = true;
        peer.silent = true;
    }
    let mut port = bus(&peer);
    get_with(&mut port).unwrap();
    port.agent_limit = Duration::from_millis(50);
    let args = BluetoothDeviceArgs {
        address: ADDRESS.into(),
        name: None,
    };
    let start = Instant::now();
    let error = pair_with(&args, &mut port).unwrap_err();
    assert!(start.elapsed() < SLOW_LIMIT / 3, "{:?}", start.elapsed());
    assert_eq!(error, Fault::TimedOut.into());
    hears(&peer, &["no agent"]);
    assert!(!peer.lock().unwrap().paired);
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

#[test]
fn a_scan_bluez_does_not_stop_ends_with_its_connection() {
    let peer = Shared::default();
    let mut bus = bus(&peer);
    bus.start_discovery(ADAPTER).unwrap();
    bus.stop_discovery("/org/bluez/hci9");
    assert!(bus.quick.is_none());
    bus.start_discovery(ADAPTER).unwrap();
    bus.stop_discovery(ADAPTER);
    assert!(bus.quick.is_some());
    assert!(peer.lock().unwrap().scanning.is_none());
}
