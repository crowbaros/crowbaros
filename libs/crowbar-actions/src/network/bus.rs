// SPDX-License-Identifier: MIT
//! iwd on the system bus.
//!
//! iwd names a network as connected from the moment it starts to join it, so
//! one counts here only once the station's state says so too. Until then it is
//! being joined. iwd takes the station away from an adapter that is off, so an
//! adapter counts without one while its radio is off.

use super::{
    CONNECT_LIMIT, HOW_TO_CHECK, NetworkName, NetworkPort, Reading, WifiNetwork, WifiSecurity, WifiStation, wired,
};
use crate::ActionError;
use crate::dbus_props::{
    ManagedObjects, PropMap, fetch_managed_objects, get_bool, get_object_path, get_string, is_service_missing,
};
use crate::iwd::{self, NamedError};
use crowbar_ipc::secret::Secret;
use serde::{Serialize, Serializer, ser::Error as _};
use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::sync::{Mutex, PoisonError, mpsc};
use std::thread;
use std::time::Duration;
use zbus::blocking::{Connection, Proxy, connection::Builder};
use zbus::zvariant::{DynamicType, ObjectPath, OwnedObjectPath, Signature, Type};

const CALL_LIMIT: Duration = Duration::from_secs(10);
const AGENT_PATH: &str = "/com/crowbaros/NetworkAgent";
const DEFAULT_ADAPTER: &str = "wlan0";
const UNKNOWN_SECURITY: &str = "unknown";

/// What iwd was asked for, which its error is told by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Doing {
    Reading,
    Powering,
    Scanning,
    Joining,
    JoiningSaved,
    JoiningOpen,
    JoiningOther,
    Leaving,
    Forgetting,
}

impl Doing {
    /// Joining a network of this security, where `saved` tells whether iwd
    /// uses a passphrase it has saved and not one it is given.
    pub(super) fn joining(security: &WifiSecurity, saved: bool) -> Self {
        match security {
            WifiSecurity::Psk if saved => Self::JoiningSaved,
            WifiSecurity::Psk => Self::Joining,
            WifiSecurity::Open => Self::JoiningOpen,
            WifiSecurity::Enterprise | WifiSecurity::Other(_) => Self::JoiningOther,
        }
    }

    pub(super) fn failed(self) -> &'static str {
        match self {
            Self::Reading => "iwd could not list the networks.",
            Self::Powering => "iwd could not change the radio. A hardware switch or rfkill may be holding it off.",
            Self::Scanning => "iwd could not scan for networks. Try again in a moment.",
            Self::Joining => "Could not connect to this Wi-Fi network. Check the passphrase and signal.",
            Self::JoiningSaved => {
                "Could not connect to this Wi-Fi network. Its saved passphrase may be out of date, or the signal weak. To use a new passphrase, forget the network and join it again."
            }
            Self::JoiningOpen => {
                "Could not connect to this Wi-Fi network. Check the signal, move closer if it is weak and try again."
            }
            Self::JoiningOther => {
                "Could not connect to this Wi-Fi network. Check its provisioning file for iwd and the signal."
            }
            Self::Leaving => "iwd could not leave the network. Try again in a moment.",
            Self::Forgetting => "iwd could not forget the network. Try again in a moment.",
        }
    }
}

pub(super) fn explain(doing: Doing, raw: &str) -> ActionError {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("serviceunknown") || lower.contains("namehasnoowner") {
        return ActionError::unavailable("Wi-Fi service (iwd) is not running.");
    }
    match NamedError::named_in(raw) {
        Some(NamedError::InProgress) => ActionError::unavailable("A Wi-Fi operation is already in progress."),
        Some(NamedError::Busy) => ActionError::unavailable("Wi-Fi adapter is busy. Try again in a moment."),
        Some(NamedError::InvalidArguments | NamedError::InvalidFormat) if doing == Doing::Joining => {
            ActionError::invalid_input("Passphrase format was rejected by the network.")
        }
        Some(NamedError::Canceled | NamedError::Aborted) => ActionError::io("Wi-Fi connection was canceled."),
        Some(NamedError::Failed) => ActionError::io(doing.failed()),
        Some(NamedError::NoAgent) if matches!(doing, Doing::Joining | Doing::JoiningSaved) => {
            ActionError::io(doing.failed())
        }
        Some(NamedError::NoAgent) if doing == Doing::JoiningOther => {
            ActionError::io("iwd needs a secret for this network that it has not saved. Check its provisioning file.")
        }
        _ if lower.contains("accessdenied") || lower.contains("permission") => {
            ActionError::permission_denied("Permission denied by iwd. Your account must belong to the netdev group.")
        }
        _ => ActionError::io("Wi-Fi request failed. Try refreshing the network list."),
    }
}

fn timed_out(err: &zbus::Error) -> bool {
    matches!(err, zbus::Error::InputOutput(err) if err.kind() == ErrorKind::TimedOut)
}

fn refused(doing: Doing, err: &zbus::Error) -> ActionError {
    if timed_out(err) {
        ActionError::unavailable("Wi-Fi service (iwd) did not answer in time.")
    } else if is_service_missing(err) {
        ActionError::unavailable("Wi-Fi service (iwd) is not running.")
    } else {
        explain(doing, &err.to_string())
    }
}

fn no_bus(_: zbus::Error) -> ActionError {
    ActionError::unavailable("System D-Bus is unavailable on this machine.")
}

/// Where the last read found each adapter and network on the bus.
#[derive(Debug, Default)]
pub(super) struct Paths {
    adapters: HashMap<String, String>,
    networks: HashMap<NetworkName, String>,
    known: HashMap<NetworkName, String>,
}

/// What iwd's objects say.
#[derive(Debug)]
pub(super) struct Found {
    pub(super) wifi: Result<WifiStation, ActionError>,
    pub(super) saved: Vec<NetworkName>,
    pub(super) paths: Paths,
}

struct Adapter<'a> {
    path: &'a str,
    name: String,
    powered: bool,
    station: Option<&'a PropMap>,
}

impl Adapter<'_> {
    fn rank(&self) -> u8 {
        match (self.powered, self.station) {
            (true, Some(_)) => 0,
            (false, _) => 1,
            (true, None) => 2,
        }
    }
}

fn adapters(objects: &ManagedObjects) -> Vec<Adapter<'_>> {
    let mut found: Vec<Adapter<'_>> = objects
        .iter()
        .filter_map(|(path, interfaces)| {
            let device = interfaces.get(iwd::DEVICE_INTERFACE)?;
            Some(Adapter {
                path: path.as_str(),
                name: get_string(device, iwd::DEVICE_NAME).unwrap_or_else(|| DEFAULT_ADAPTER.into()),
                powered: get_bool(device, iwd::DEVICE_POWERED).unwrap_or(true),
                station: interfaces.get(iwd::STATION_INTERFACE),
            })
        })
        .collect();
    found.sort_by(|a, b| (a.rank(), a.path).cmp(&(b.rank(), b.path)));
    found
}

fn network_name(props: &PropMap, name: &str, security: &str) -> Option<NetworkName> {
    Some(NetworkName {
        ssid: get_string(props, name)?,
        security: get_string(props, security)
            .unwrap_or_else(|| UNKNOWN_SECURITY.into())
            .into(),
    })
}

pub(super) fn parse(
    objects: &ManagedObjects,
    signals: &HashMap<String, i16>,
    addresses: &HashMap<String, Vec<String>>,
) -> Found {
    let mut paths = Paths::default();
    for (path, interfaces) in objects {
        if let Some(known) = interfaces
            .get(iwd::KNOWN_NETWORK_INTERFACE)
            .and_then(|props| network_name(props, iwd::KNOWN_NETWORK_NAME, iwd::KNOWN_NETWORK_TYPE))
        {
            paths.known.insert(known, path.as_str().to_owned());
        }
    }
    let adapters = adapters(objects);
    for adapter in adapters.iter().rev() {
        paths.adapters.insert(adapter.name.clone(), adapter.path.to_owned());
    }
    let wifi = match adapters.first() {
        None => Err(ActionError::unavailable("No Wi-Fi adapter detected on this machine.")),
        Some(adapter) if adapter.powered && adapter.station.is_none() => Err(ActionError::unavailable(
            "The Wi-Fi adapter is not set up to join networks.",
        )),
        Some(adapter) => Ok(read_station(adapter, objects, signals, addresses, &mut paths)),
    };
    let mut saved: Vec<NetworkName> = paths.known.keys().cloned().collect();
    saved.sort_by(|a, b| (&a.ssid, a.security.as_str()).cmp(&(&b.ssid, b.security.as_str())));
    Found { wifi, saved, paths }
}

fn read_station(
    adapter: &Adapter<'_>,
    objects: &ManagedObjects,
    signals: &HashMap<String, i16>,
    addresses: &HashMap<String, Vec<String>>,
    paths: &mut Paths,
) -> WifiStation {
    let state = adapter
        .station
        .and_then(|station| get_string(station, iwd::STATION_STATE))
        .unwrap_or_default();
    let joined = state == "connected" || state.contains("roaming");
    let joining = state.starts_with("connecting");
    let current = adapter
        .station
        .and_then(|station| get_object_path(station, iwd::STATION_CONNECTED_NETWORK));
    let mut networks = Vec::new();
    for (path, interfaces) in objects {
        let Some(props) = interfaces.get(iwd::NETWORK_INTERFACE) else {
            continue;
        };
        if get_object_path(props, iwd::NETWORK_DEVICE).is_some_and(|device| device != adapter.path) {
            continue;
        }
        let Some(name) = network_name(props, iwd::NETWORK_NAME, iwd::NETWORK_TYPE) else {
            continue;
        };
        let current = current.as_deref() == Some(path.as_str());
        let known = get_object_path(props, iwd::NETWORK_KNOWN_NETWORK);
        networks.push(WifiNetwork {
            ssid: name.ssid.clone(),
            security: name.security.clone(),
            signal_dbm: signals.get(path.as_str()).map(|strength| strength / 100),
            connected: joined && current,
            joining: joining && current,
            known: known.is_some(),
        });
        if let Some(known) = known {
            paths
                .known
                .retain(|saved, path| saved.ssid != name.ssid || *path != known);
            paths.known.insert(name.clone(), known);
        }
        paths.networks.insert(name, path.as_str().to_owned());
    }
    networks.sort_by(|a, b| {
        b.in_use()
            .cmp(&a.in_use())
            .then_with(|| b.signal_dbm.cmp(&a.signal_dbm))
            .then_with(|| a.ssid.to_lowercase().cmp(&b.ssid.to_lowercase()))
            .then_with(|| (&a.ssid, a.security.as_str()).cmp(&(&b.ssid, b.security.as_str())))
    });
    WifiStation {
        adapter: adapter.name.clone(),
        powered: adapter.powered,
        scanning: adapter
            .station
            .and_then(|station| get_bool(station, iwd::STATION_SCANNING))
            .unwrap_or(false),
        connected_ssid: networks.iter().find(|net| net.connected).map(|net| net.ssid.clone()),
        addresses: addresses.get(&adapter.name).cloned().unwrap_or_default(),
        networks,
    }
}

struct Answer(Secret);

impl Type for Answer {
    const SIGNATURE: &'static Signature = <str as Type>::SIGNATURE;
}

impl Serialize for Answer {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let text = std::str::from_utf8(self.0.as_bytes()).map_err(|_| S::Error::custom("not text"))?;
        serializer.serialize_str(text)
    }
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "net.connman.iwd.Agent.Error")]
enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Canceled(String),
}

struct PassphraseAgent {
    network: String,
    passphrase: Mutex<Option<Secret>>,
}

impl PassphraseAgent {
    fn take(&self) -> Option<Secret> {
        self.passphrase.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

#[zbus::interface(name = "net.connman.iwd.Agent")]
impl PassphraseAgent {
    fn release(&self) {
        self.take();
    }

    fn request_passphrase(&self, network: ObjectPath<'_>) -> Result<Answer, AgentError> {
        (network.as_str() == self.network)
            .then(|| self.take())
            .flatten()
            .map(Answer)
            .ok_or_else(|| AgentError::Canceled("No passphrase for this network".into()))
    }

    fn cancel(&self, _reason: String) {
        self.take();
    }
}

struct Registered<'a> {
    connection: &'a Connection,
}

impl<'a> Registered<'a> {
    fn agent(connection: &'a Connection, limit: Duration) -> zbus::Result<Self> {
        let registered = Self { connection };
        let manager = registered.manager()?;
        let path = ObjectPath::try_from(AGENT_PATH)?;
        let (answer, answered) = mpsc::channel();
        thread::Builder::new()
            .name("crowbar-iwd-agent".into())
            .spawn(move || answer.send(manager.call::<_, _, ()>(iwd::AGENT_MANAGER_REGISTER_AGENT, &(path,))))?;
        if let Ok(answer) = answered.recv_timeout(limit) {
            return answer.map(|()| registered);
        }
        drop(registered);
        let _ = connection.clone().close();
        Err(std::io::Error::from(ErrorKind::TimedOut).into())
    }

    fn manager(&self) -> zbus::Result<Proxy<'static>> {
        Proxy::new(
            self.connection,
            iwd::BUS_NAME,
            iwd::AGENT_MANAGER_PATH,
            iwd::AGENT_MANAGER_INTERFACE,
        )
    }
}

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        if let Ok(manager) = self.manager()
            && let Ok(path) = ObjectPath::try_from(AGENT_PATH)
        {
            let _ = manager.call_noreply(iwd::AGENT_MANAGER_UNREGISTER_AGENT, &(path,));
        }
    }
}

type Connector = Box<dyn Fn() -> zbus::Result<Builder<'static>>>;

/// How long iwd has to answer a call, and to join a network.
#[derive(Debug, Clone, Copy)]
pub(super) struct Limits {
    pub(super) call: Duration,
    pub(super) connect: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            call: CALL_LIMIT,
            connect: CONNECT_LIMIT,
        }
    }
}

/// The machine's own network, through `ip` and iwd.
pub struct SystemNetwork {
    connector: Connector,
    limits: Limits,
    connection: OnceCell<Connection>,
    paths: RefCell<Paths>,
}

impl Default for SystemNetwork {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemNetwork {
    pub fn new() -> Self {
        Self::through(Box::new(Builder::system), Limits::default())
    }

    pub(super) fn through(connector: Connector, limits: Limits) -> Self {
        Self {
            connector,
            limits,
            connection: OnceCell::new(),
            paths: RefCell::default(),
        }
    }

    fn bus(&self) -> Result<&Connection, ActionError> {
        if self.connection.get().is_none() {
            let opened = (self.connector)().and_then(|bus| bus.method_timeout(self.limits.call).build());
            let _ = self.connection.set(opened.map_err(no_bus)?);
        }
        self.connection
            .get()
            .ok_or_else(|| ActionError::internal("The system bus was not kept open."))
    }

    fn objects(&self) -> Result<(ManagedObjects, HashMap<String, i16>), ActionError> {
        let bus = self.bus()?;
        let objects = fetch_managed_objects(bus, iwd::BUS_NAME).map_err(|err| refused(Doing::Reading, &err))?;
        let mut signals = HashMap::new();
        for (path, interfaces) in &objects {
            if interfaces.contains_key(iwd::STATION_INTERFACE)
                && let Ok(ordered) = self.call::<_, Vec<(OwnedObjectPath, i16)>>(
                    Doing::Reading,
                    path.as_str(),
                    iwd::STATION_INTERFACE,
                    iwd::STATION_GET_ORDERED_NETWORKS,
                    &(),
                )
            {
                signals.extend(
                    ordered
                        .into_iter()
                        .map(|(path, strength)| (path.as_str().to_owned(), strength)),
                );
            }
        }
        Ok((objects, signals))
    }

    fn call<B, R>(&self, doing: Doing, path: &str, interface: &str, method: &str, body: &B) -> Result<R, ActionError>
    where
        B: Serialize + DynamicType,
        R: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
    {
        Proxy::new(self.bus()?, iwd::BUS_NAME, path, interface)
            .and_then(|proxy| proxy.call(method, body))
            .map_err(|err| refused(doing, &err))
    }

    fn path(&self, of: impl FnOnce(&Paths) -> Option<&String>) -> Result<String, ActionError> {
        of(&self.paths.borrow())
            .cloned()
            .ok_or_else(|| ActionError::conflict("The network or adapter is gone. Run 'crowbar network get' again."))
    }

    fn adapter(&self, name: &str) -> Result<String, ActionError> {
        self.path(|paths| paths.adapters.get(name))
    }

    fn bus_to_join(&self, path: &str, passphrase: Option<Secret>) -> zbus::Result<Connection> {
        let mut bus = (self.connector)()?.method_timeout(self.limits.connect);
        if let Some(passphrase) = passphrase {
            let agent = PassphraseAgent {
                network: path.to_owned(),
                passphrase: Mutex::new(Some(passphrase)),
            };
            bus = bus.serve_at(AGENT_PATH, agent)?;
        }
        bus.build()
    }

    /// Gives iwd's own answer to the join, or the error that kept it from
    /// being asked.
    fn join(&self, path: &str, doing: Doing, passphrase: Option<Secret>) -> Result<zbus::Result<()>, ActionError> {
        let secret = passphrase.is_some();
        let bus = self.bus_to_join(path, passphrase).map_err(no_bus)?;
        let _agent = secret
            .then(|| Registered::agent(&bus, self.limits.call))
            .transpose()
            .map_err(|err| refused(doing, &err))?;
        Ok(Proxy::new(&bus, iwd::BUS_NAME, path, iwd::NETWORK_INTERFACE)
            .and_then(|proxy| proxy.call(iwd::NETWORK_CONNECT, &())))
    }

    fn give_up(&self, adapter: &str, network: &NetworkName) -> ActionError {
        let late = format!(
            "Wi-Fi did not connect to {network} within {} seconds",
            self.limits.connect.as_secs()
        );
        ActionError::io(match self.disconnect(adapter) {
            Ok(()) => format!(
                "{late}, so iwd was asked to stop. It joins no network by itself now until you join one or turn Wi-Fi off and on. Check the signal and try again, or join another network."
            ),
            Err(_) => format!("{late} and could not be asked to stop, so iwd may still be joining it. {HOW_TO_CHECK}"),
        })
    }
}

impl NetworkPort for SystemNetwork {
    fn read(&self) -> Reading {
        let objects = self.objects();
        let wireless: HashSet<String> = objects
            .iter()
            .flat_map(|(objects, _)| adapters(objects))
            .map(|adapter| adapter.name)
            .collect();
        let interfaces = wired::read(wireless);
        let (wifi, saved) = match objects {
            Ok((objects, signals)) => {
                let found = parse(&objects, &signals, &interfaces.addresses);
                self.paths.replace(found.paths);
                (found.wifi, Ok(found.saved))
            }
            Err(err) => (Err(err.clone()), Err(err)),
        };
        Reading {
            ethernet: interfaces.wired,
            wifi,
            saved,
        }
    }

    fn power(&self, adapter: &str, on: bool) -> Result<(), ActionError> {
        let path = self.adapter(adapter)?;
        Proxy::new(self.bus()?, iwd::BUS_NAME, path, iwd::DEVICE_INTERFACE)
            .map_err(|err| refused(Doing::Powering, &err))?
            .set_property(iwd::DEVICE_POWERED, on)
            .map_err(|err| refused(Doing::Powering, &err.into()))
    }

    fn scan(&self, adapter: &str) -> Result<(), ActionError> {
        let path = self.adapter(adapter)?;
        let started = Proxy::new(self.bus()?, iwd::BUS_NAME, path, iwd::STATION_INTERFACE)
            .and_then(|proxy| proxy.call::<_, _, ()>(iwd::STATION_SCAN, &()));
        match started {
            Err(err) if NamedError::named_in(&err.to_string()) == Some(NamedError::InProgress) => Ok(()),
            started => started.map_err(|err| refused(Doing::Scanning, &err)),
        }
    }

    fn connect(&self, adapter: &str, network: &NetworkName, passphrase: Option<Secret>) -> Result<(), ActionError> {
        let path = self.path(|paths| paths.networks.get(network))?;
        let doing = Doing::joining(&network.security, passphrase.is_none());
        self.join(&path, doing, passphrase)?.map_err(|err| {
            if timed_out(&err) {
                self.give_up(adapter, network)
            } else {
                refused(doing, &err)
            }
        })
    }

    fn disconnect(&self, adapter: &str) -> Result<(), ActionError> {
        let path = self.adapter(adapter)?;
        let left = Proxy::new(self.bus()?, iwd::BUS_NAME, path, iwd::STATION_INTERFACE)
            .and_then(|proxy| proxy.call::<_, _, ()>(iwd::STATION_DISCONNECT, &()));
        match left {
            Err(err) if NamedError::named_in(&err.to_string()) == Some(NamedError::NotConnected) => Ok(()),
            left => left.map_err(|err| refused(Doing::Leaving, &err)),
        }
    }

    fn forget(&self, network: &NetworkName) -> Result<(), ActionError> {
        let path = self.path(|paths| paths.known.get(network))?;
        self.call(
            Doing::Forgetting,
            &path,
            iwd::KNOWN_NETWORK_INTERFACE,
            iwd::KNOWN_NETWORK_FORGET,
            &(),
        )
    }
}
