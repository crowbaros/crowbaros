// SPDX-License-Identifier: MIT
//! Network inspection and Wi-Fi management via `ip -j` and `iwd` D-Bus (`net.connman.iwd`).
//!
//! Passphrases are delivered to `iwd` strictly in memory through a temporary
//! `net.connman.iwd.Agent` D-Bus callback and are never written to logs, error
//! strings, files, or command-line arguments.

pub(crate) use crate::dbus_props::ManagedObjects;
use crate::dbus_props::{PropMap, fetch_managed_objects, get_bool, get_object_path, get_string, is_service_missing};
use crowbar_actions::iwd;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use zbus::blocking::{Connection, Proxy};
use zvariant::{ObjectPath, OwnedObjectPath};

const IWD_DEST: &str = iwd::BUS_NAME;
const IWD_AGENT_PATH: &str = "/com/crowbaros/StudioSettings/IwdAgent";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LinkState {
    Up,
    Down,
    Unknown,
}

impl LinkState {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Up => "Connected",
            Self::Down => "Disconnected",
            Self::Unknown => "Unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EthernetInterface {
    pub(crate) name: String,
    pub(crate) state: LinkState,
    pub(crate) addresses: Vec<String>,
    pub(crate) mac: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WifiSecurity {
    Open,
    Psk,
    Enterprise,
    Unknown(String),
}

impl WifiSecurity {
    pub(crate) fn from_iwd(kind: &str) -> Self {
        match kind.to_ascii_lowercase().as_str() {
            "open" => Self::Open,
            "psk" | "wep" => Self::Psk,
            "8021x" => Self::Enterprise,
            other => Self::Unknown(other.to_string()),
        }
    }

    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Psk => "WPA",
            Self::Enterprise => "802.1X",
            Self::Unknown(_) => "Secured",
        }
    }

    pub(crate) fn needs_passphrase(&self) -> bool {
        matches!(self, Self::Psk)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WifiNetwork {
    pub(crate) path: String,
    pub(crate) ssid: String,
    pub(crate) security: WifiSecurity,
    /// Signal strength in dBm (converted from iwd's hundredths of dBm).
    pub(crate) signal_dbm: Option<i16>,
    pub(crate) connected: bool,
    pub(crate) known: bool,
    pub(crate) known_network_path: Option<String>,
}

impl WifiNetwork {
    pub(crate) fn signal_label(&self) -> String {
        match self.signal_dbm {
            Some(dbm) => format!("{dbm} dBm · {}", signal_quality(dbm)),
            None => "Signal unknown".into(),
        }
    }
}

pub(crate) fn signal_quality(dbm: i16) -> &'static str {
    if dbm >= -55 {
        "Excellent"
    } else if dbm >= -67 {
        "Good"
    } else if dbm >= -78 {
        "Fair"
    } else {
        "Weak"
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WifiStation {
    pub(crate) device_path: String,
    pub(crate) device_name: String,
    pub(crate) powered: bool,
    pub(crate) state: String,
    pub(crate) scanning: bool,
    pub(crate) connected_ssid: Option<String>,
    pub(crate) addresses: Vec<String>,
    pub(crate) networks: Vec<WifiNetwork>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WifiState {
    Available(WifiStation),
    Unavailable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NetworkSnapshot {
    pub(crate) ethernet: Vec<EthernetInterface>,
    pub(crate) wifi: WifiState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NetworkError {
    Failed(String),
}

impl NetworkError {
    pub(crate) fn message(&self) -> &str {
        match self {
            Self::Failed(msg) => msg,
        }
    }
}

/// Port abstracting OS network inspection (`ip -j`) and Wi-Fi management (`iwd` D-Bus).
pub(crate) trait NetworkBackend: Send + Sync {
    fn fetch(&self) -> NetworkSnapshot;
    fn scan(&self, device_path: &str) -> Result<(), NetworkError>;
    fn connect(&self, network_path: &str, passphrase: Option<String>) -> Result<(), NetworkError>;
    fn disconnect(&self, device_path: &str) -> Result<(), NetworkError>;
    fn forget(&self, known_network_path: &str) -> Result<(), NetworkError>;
}

/// Live OS implementation backed by `ip -j` and `net.connman.iwd`.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct SystemNetworkBackend;

impl NetworkBackend for SystemNetworkBackend {
    fn fetch(&self) -> NetworkSnapshot {
        fetch_network()
    }

    fn scan(&self, device_path: &str) -> Result<(), NetworkError> {
        scan_wifi(device_path)?;
        // Give iwd a brief window to populate newly discovered networks before the follow-up fetch.
        std::thread::sleep(std::time::Duration::from_millis(600));
        Ok(())
    }

    fn connect(&self, network_path: &str, passphrase: Option<String>) -> Result<(), NetworkError> {
        connect_wifi(network_path, passphrase)
    }

    fn disconnect(&self, device_path: &str) -> Result<(), NetworkError> {
        disconnect_wifi(device_path)
    }

    fn forget(&self, known_network_path: &str) -> Result<(), NetworkError> {
        forget_wifi(known_network_path)
    }
}

#[derive(Debug, Deserialize)]
struct IpLinkJson {
    ifname: String,
    #[serde(default)]
    operstate: String,
    #[serde(default)]
    link_type: String,
    #[serde(default)]
    address: Option<String>,
    #[serde(default)]
    flags: Vec<String>,
    #[serde(default)]
    addr_info: Vec<IpAddrInfoJson>,
}

#[derive(Debug, Deserialize)]
struct IpAddrInfoJson {
    family: String,
    local: String,
    prefixlen: u8,
    #[serde(default)]
    scope: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InterfaceInfo {
    pub(crate) name: String,
    pub(crate) state: LinkState,
    pub(crate) addresses: Vec<String>,
    pub(crate) mac: Option<String>,
    pub(crate) is_wireless: bool,
}

pub(crate) fn parse_ip_addr_json(raw: &str, wireless_ifaces: &HashSet<String>) -> Result<Vec<InterfaceInfo>, String> {
    let links: Vec<IpLinkJson> =
        serde_json::from_str(raw).map_err(|e| format!("Could not parse `ip -j addr` output: {e}"))?;
    let mut out = Vec::new();
    for link in links {
        if link.link_type == "loopback" || link.ifname == "lo" {
            continue;
        }
        // Keep only Ethernet-class links (includes wired NICs and Wi-Fi radios).
        if link.link_type != "ether" {
            continue;
        }
        let has_carrier = link.flags.iter().any(|f| f == "LOWER_UP") && !link.flags.iter().any(|f| f == "NO-CARRIER");
        let state = match link.operstate.to_ascii_uppercase().as_str() {
            "UP" => LinkState::Up,
            "DOWN" | "LOWERLAYERDOWN" | "NOTPRESENT" => LinkState::Down,
            _ if has_carrier => LinkState::Up,
            _ => LinkState::Unknown,
        };
        let mut addresses = Vec::new();
        for addr in link.addr_info {
            if addr.scope == "link" || addr.scope == "host" {
                continue;
            }
            if addr.family == "inet" || addr.family == "inet6" {
                addresses.push(format!("{}/{}", addr.local, addr.prefixlen));
            }
        }
        let is_wireless = wireless_ifaces.contains(&link.ifname);
        out.push(InterfaceInfo {
            name: link.ifname,
            state,
            addresses,
            mac: link.address,
            is_wireless,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn detect_wireless_interfaces() -> HashSet<String> {
    let mut names = HashSet::new();
    if let Ok(entries) = std::fs::read_dir("/sys/class/net") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if Path::new("/sys/class/net").join(&name).join("wireless").is_dir() {
                names.insert(name);
            }
        }
    }
    names
}

fn fetch_interfaces(extra_wireless: &HashSet<String>) -> Vec<InterfaceInfo> {
    let mut wireless = detect_wireless_interfaces();
    wireless.extend(extra_wireless.iter().cloned());
    let Ok(output) = Command::new("ip").args(["-j", "addr", "show"]).output() else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_ip_addr_json(&stdout, &wireless).unwrap_or_default()
}

pub(crate) fn parse_iwd_objects(
    objects: &ManagedObjects,
    ordered_signals: &HashMap<String, i16>,
    iface_addrs: &HashMap<String, Vec<String>>,
) -> WifiState {
    let mut stations: Vec<(&str, &PropMap, &PropMap)> = Vec::new();
    for (path, ifaces) in objects {
        if let (Some(device), Some(station)) = (ifaces.get(iwd::DEVICE_INTERFACE), ifaces.get(iwd::STATION_INTERFACE)) {
            stations.push((path.as_str(), device, station));
        }
    }
    stations.sort_by_key(|(path, _, _)| *path);

    let Some((device_path, device_props, station_props)) = stations.into_iter().next() else {
        return WifiState::Unavailable("No Wi-Fi adapter detected on this machine.".into());
    };

    let device_name = get_string(device_props, iwd::DEVICE_NAME).unwrap_or_else(|| "wlan0".into());
    let powered = get_bool(device_props, iwd::DEVICE_POWERED).unwrap_or(true);
    let state = get_string(station_props, iwd::STATION_STATE).unwrap_or_else(|| "disconnected".into());
    let scanning = get_bool(station_props, iwd::STATION_SCANNING).unwrap_or(false);
    let connected_path = get_object_path(station_props, iwd::STATION_CONNECTED_NETWORK);

    let mut networks = Vec::new();
    let mut connected_ssid = None;
    for (path, ifaces) in objects {
        let Some(net_props) = ifaces.get(iwd::NETWORK_INTERFACE) else {
            continue;
        };
        if let Some(net_dev) = get_object_path(net_props, iwd::NETWORK_DEVICE)
            && net_dev != device_path
        {
            continue;
        }
        let Some(ssid) = get_string(net_props, iwd::NETWORK_NAME) else {
            continue;
        };
        let security =
            WifiSecurity::from_iwd(&get_string(net_props, iwd::NETWORK_TYPE).unwrap_or_else(|| "psk".into()));
        let known_network_path = get_object_path(net_props, iwd::NETWORK_KNOWN_NETWORK);
        let known = known_network_path.is_some();
        let connected = get_bool(net_props, iwd::NETWORK_CONNECTED).unwrap_or(false)
            || connected_path.as_deref() == Some(path.as_str());
        if connected {
            connected_ssid = Some(ssid.clone());
        }
        let signal_dbm = ordered_signals.get(path.as_str()).map(|s| *s / 100);
        networks.push(WifiNetwork {
            path: path.as_str().to_string(),
            ssid,
            security,
            signal_dbm,
            connected,
            known,
            known_network_path,
        });
    }

    networks.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| b.signal_dbm.cmp(&a.signal_dbm))
            .then_with(|| a.ssid.to_lowercase().cmp(&b.ssid.to_lowercase()))
    });

    let addresses = iface_addrs.get(&device_name).cloned().unwrap_or_default();

    WifiState::Available(WifiStation {
        device_path: device_path.to_string(),
        device_name,
        powered,
        state,
        scanning,
        connected_ssid,
        addresses,
        networks,
    })
}

pub(crate) fn map_iwd_error(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("serviceunknown") || lower.contains("namehasnoowner") {
        "Wi-Fi service (iwd) is not running.".into()
    } else if lower.contains("net.connman.iwd.inprogress") {
        "A Wi-Fi operation is already in progress.".into()
    } else if lower.contains("net.connman.iwd.busy") {
        "Wi-Fi adapter is busy. Try again in a moment.".into()
    } else if lower.contains("net.connman.iwd.invalidarguments") || lower.contains("net.connman.iwd.invalidformat") {
        "Passphrase format was rejected by the network.".into()
    } else if lower.contains("net.connman.iwd.canceled") || lower.contains("net.connman.iwd.aborted") {
        "Wi-Fi connection was canceled.".into()
    } else if lower.contains("net.connman.iwd.failed") {
        "Could not connect to this Wi-Fi network. Check the passphrase and signal.".into()
    } else if lower.contains("accessdenied") || lower.contains("permission") {
        "Permission denied by iwd. Your account must belong to the netdev group.".into()
    } else {
        "Wi-Fi request failed. Try refreshing the network list.".into()
    }
}

pub(crate) fn fetch_network() -> NetworkSnapshot {
    let mut iwd_device_names = HashSet::new();
    let iwd_data = fetch_iwd_raw();
    if let Ok((objects, _)) = &iwd_data {
        for ifaces in objects.values() {
            if let Some(dev) = ifaces.get(iwd::DEVICE_INTERFACE)
                && let Some(name) = get_string(dev, iwd::DEVICE_NAME)
            {
                iwd_device_names.insert(name);
            }
        }
    }

    let interfaces = fetch_interfaces(&iwd_device_names);
    let mut iface_addrs = HashMap::new();
    let mut ethernet = Vec::new();
    for iface in interfaces {
        iface_addrs.insert(iface.name.clone(), iface.addresses.clone());
        if !iface.is_wireless {
            ethernet.push(EthernetInterface {
                name: iface.name,
                state: iface.state,
                addresses: iface.addresses,
                mac: iface.mac,
            });
        }
    }

    let wifi = match iwd_data {
        Ok((objects, ordered)) => parse_iwd_objects(&objects, &ordered, &iface_addrs),
        Err(reason) => WifiState::Unavailable(reason),
    };

    NetworkSnapshot { ethernet, wifi }
}

fn fetch_iwd_raw() -> Result<(ManagedObjects, HashMap<String, i16>), String> {
    let conn = Connection::system().map_err(|_| "System D-Bus is unavailable on this machine.".to_string())?;
    let objects = fetch_managed_objects(&conn, IWD_DEST).map_err(|err| {
        if is_service_missing(&err) {
            "Wi-Fi service (iwd) is not running.".to_string()
        } else {
            map_iwd_error(&err.to_string())
        }
    })?;

    let mut ordered = HashMap::new();
    for (path, ifaces) in &objects {
        if ifaces.contains_key(iwd::STATION_INTERFACE)
            && let Ok(station_proxy) = Proxy::new(&conn, IWD_DEST, path.as_str(), iwd::STATION_INTERFACE)
            && let Ok(list) =
                station_proxy.call::<_, _, Vec<(OwnedObjectPath, i16)>>(iwd::STATION_GET_ORDERED_NETWORKS, &())
        {
            for (net_path, strength) in list {
                ordered.insert(net_path.as_str().to_string(), strength);
            }
        }
    }

    Ok((objects, ordered))
}

pub(crate) fn scan_wifi(device_path: &str) -> Result<(), NetworkError> {
    let conn = Connection::system().map_err(|e| NetworkError::Failed(map_iwd_error(&e.to_string())))?;
    let proxy = Proxy::new(&conn, IWD_DEST, device_path, iwd::STATION_INTERFACE)
        .map_err(|e| NetworkError::Failed(map_iwd_error(&e.to_string())))?;
    match proxy.call::<_, _, ()>(iwd::STATION_SCAN, &()) {
        Ok(()) => Ok(()),
        Err(err) if err.to_string().contains("InProgress") => Ok(()),
        Err(err) => Err(NetworkError::Failed(map_iwd_error(&err.to_string()))),
    }
}

pub(crate) fn disconnect_wifi(device_path: &str) -> Result<(), NetworkError> {
    let conn = Connection::system().map_err(|e| NetworkError::Failed(map_iwd_error(&e.to_string())))?;
    let proxy = Proxy::new(&conn, IWD_DEST, device_path, iwd::STATION_INTERFACE)
        .map_err(|e| NetworkError::Failed(map_iwd_error(&e.to_string())))?;
    proxy
        .call::<_, _, ()>(iwd::STATION_DISCONNECT, &())
        .map_err(|e| NetworkError::Failed(map_iwd_error(&e.to_string())))
}

pub(crate) fn forget_wifi(known_network_path: &str) -> Result<(), NetworkError> {
    let conn = Connection::system().map_err(|e| NetworkError::Failed(map_iwd_error(&e.to_string())))?;
    let proxy = Proxy::new(&conn, IWD_DEST, known_network_path, iwd::KNOWN_NETWORK_INTERFACE)
        .map_err(|e| NetworkError::Failed(map_iwd_error(&e.to_string())))?;
    proxy
        .call::<_, _, ()>(iwd::KNOWN_NETWORK_FORGET, &())
        .map_err(|e| NetworkError::Failed(map_iwd_error(&e.to_string())))
}

struct IwdPassphraseAgent {
    passphrase: Mutex<Option<String>>,
}

#[zbus::interface(name = "net.connman.iwd.Agent")]
impl IwdPassphraseAgent {
    fn release(&self) {
        if let Ok(mut guard) = self.passphrase.lock() {
            guard.take();
        }
    }

    fn request_passphrase(&self, network: ObjectPath<'_>) -> zbus::fdo::Result<String> {
        let _ = network;
        let mut guard = self
            .passphrase
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .take()
            .ok_or_else(|| zbus::fdo::Error::Failed("No passphrase supplied".into()))
    }

    fn cancel(&self, reason: String) {
        let _ = reason;
        if let Ok(mut guard) = self.passphrase.lock() {
            guard.take();
        }
    }
}

pub(crate) fn connect_wifi(network_path: &str, passphrase: Option<String>) -> Result<(), NetworkError> {
    let conn = Connection::system().map_err(|e| NetworkError::Failed(map_iwd_error(&e.to_string())))?;

    let mut agent_registered = false;
    if let Some(secret) = passphrase {
        let agent = IwdPassphraseAgent {
            passphrase: Mutex::new(Some(secret)),
        };
        conn.object_server()
            .at(IWD_AGENT_PATH, agent)
            .map_err(|e| NetworkError::Failed(map_iwd_error(&e.to_string())))?;
        let mgr = Proxy::new(&conn, IWD_DEST, iwd::AGENT_MANAGER_PATH, iwd::AGENT_MANAGER_INTERFACE)
            .map_err(|e| NetworkError::Failed(map_iwd_error(&e.to_string())))?;
        let path =
            ObjectPath::try_from(IWD_AGENT_PATH).map_err(|e| NetworkError::Failed(map_iwd_error(&e.to_string())))?;
        mgr.call::<_, _, ()>(iwd::AGENT_MANAGER_REGISTER_AGENT, &(path,))
            .map_err(|e| NetworkError::Failed(map_iwd_error(&e.to_string())))?;
        agent_registered = true;
    }

    let net_proxy = Proxy::new(&conn, IWD_DEST, network_path, iwd::NETWORK_INTERFACE)
        .map_err(|e| NetworkError::Failed(map_iwd_error(&e.to_string())))?;
    let connect_result = net_proxy.call::<_, _, ()>(iwd::NETWORK_CONNECT, &());

    if agent_registered {
        if let Ok(mgr) = Proxy::new(&conn, IWD_DEST, iwd::AGENT_MANAGER_PATH, iwd::AGENT_MANAGER_INTERFACE)
            && let Ok(path) = ObjectPath::try_from(IWD_AGENT_PATH)
        {
            let _ = mgr.call::<_, _, ()>(iwd::AGENT_MANAGER_UNREGISTER_AGENT, &(path,));
        }
        let _ = conn.object_server().remove::<IwdPassphraseAgent, _>(IWD_AGENT_PATH);
    }

    connect_result.map_err(|e| NetworkError::Failed(map_iwd_error(&e.to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zvariant::{OwnedValue, Value};

    #[test]
    fn the_passphrase_agent_serves_the_interface_iwd_calls() {
        use zbus::object_server::Interface;
        assert_eq!(IwdPassphraseAgent::name().as_str(), iwd::AGENT_INTERFACE);
    }

    fn owned_str(s: &str) -> OwnedValue {
        Value::from(s).try_to_owned().unwrap()
    }

    fn owned_bool(b: bool) -> OwnedValue {
        Value::from(b).try_to_owned().unwrap()
    }

    fn owned_path(p: &str) -> OwnedValue {
        Value::from(ObjectPath::try_from(p).unwrap()).try_to_owned().unwrap()
    }

    #[test]
    fn parses_ethernet_and_separates_wireless_and_loopback() {
        let json = r#"[
            {"ifname":"lo","operstate":"UNKNOWN","link_type":"loopback","flags":["LOOPBACK","UP"],"addr_info":[{"family":"inet","local":"127.0.0.1","prefixlen":8,"scope":"host"}]},
            {"ifname":"eth0","operstate":"UP","link_type":"ether","address":"52:54:00:12:34:56","flags":["BROADCAST","UP","LOWER_UP"],"addr_info":[
                {"family":"inet","local":"10.0.2.15","prefixlen":24,"scope":"global"},
                {"family":"inet6","local":"fe80::5054:ff:fe12:3456","prefixlen":64,"scope":"link"}
            ]},
            {"ifname":"enp2s0","operstate":"DOWN","link_type":"ether","address":"aa:bb:cc:dd:ee:ff","flags":["NO-CARRIER","BROADCAST"],"addr_info":[]},
            {"ifname":"wlan0","operstate":"UP","link_type":"ether","address":"11:22:33:44:55:66","flags":["UP","LOWER_UP"],"addr_info":[
                {"family":"inet","local":"192.0.2.42","prefixlen":24,"scope":"global"}
            ]}
        ]"#;
        let wireless = HashSet::from(["wlan0".to_string()]);
        let parsed = parse_ip_addr_json(json, &wireless).unwrap();
        assert_eq!(parsed.len(), 3);
        let eth0 = parsed.iter().find(|i| i.name == "eth0").unwrap();
        assert_eq!(eth0.state, LinkState::Up);
        assert_eq!(eth0.addresses, vec!["10.0.2.15/24"]);
        assert!(!eth0.is_wireless);

        let enp = parsed.iter().find(|i| i.name == "enp2s0").unwrap();
        assert_eq!(enp.state, LinkState::Down);
        assert!(enp.addresses.is_empty());

        let wlan0 = parsed.iter().find(|i| i.name == "wlan0").unwrap();
        assert!(wlan0.is_wireless);
        assert_eq!(wlan0.addresses, vec!["192.0.2.42/24"]);
    }

    #[test]
    fn parses_iwd_objects_with_ordered_networks_and_known_flag() {
        let mut objects: ManagedObjects = HashMap::new();
        let dev_path = OwnedObjectPath::try_from("/net/connman/iwd/0/2").unwrap();
        let net1 = OwnedObjectPath::try_from("/net/connman/iwd/0/2/net_studio").unwrap();
        let net2 = OwnedObjectPath::try_from("/net/connman/iwd/0/2/net_cafe").unwrap();
        let known1 = OwnedObjectPath::try_from("/net/connman/iwd/known_studio").unwrap();

        objects.insert(
            dev_path.clone(),
            HashMap::from([
                (
                    "net.connman.iwd.Device".into(),
                    HashMap::from([
                        ("Name".into(), owned_str("wlan0")),
                        ("Powered".into(), owned_bool(true)),
                    ]),
                ),
                (
                    "net.connman.iwd.Station".into(),
                    HashMap::from([
                        ("State".into(), owned_str("connected")),
                        ("Scanning".into(), owned_bool(false)),
                        ("ConnectedNetwork".into(), owned_path(net1.as_str())),
                    ]),
                ),
            ]),
        );
        objects.insert(
            net1.clone(),
            HashMap::from([(
                "net.connman.iwd.Network".into(),
                HashMap::from([
                    ("Name".into(), owned_str("StudioNet")),
                    ("Type".into(), owned_str("psk")),
                    ("Connected".into(), owned_bool(true)),
                    ("Device".into(), owned_path(dev_path.as_str())),
                    ("KnownNetwork".into(), owned_path(known1.as_str())),
                ]),
            )]),
        );
        objects.insert(
            net2.clone(),
            HashMap::from([(
                "net.connman.iwd.Network".into(),
                HashMap::from([
                    ("Name".into(), owned_str("GuestOpen")),
                    ("Type".into(), owned_str("open")),
                    ("Connected".into(), owned_bool(false)),
                    ("Device".into(), owned_path(dev_path.as_str())),
                ]),
            )]),
        );

        let ordered = HashMap::from([(net1.as_str().to_string(), -5200), (net2.as_str().to_string(), -7100)]);
        let addrs = HashMap::from([("wlan0".to_string(), vec!["192.0.2.10/24".to_string()])]);

        let WifiState::Available(station) = parse_iwd_objects(&objects, &ordered, &addrs) else {
            panic!("expected available Wi-Fi station");
        };
        assert_eq!(station.device_name, "wlan0");
        assert_eq!(station.connected_ssid.as_deref(), Some("StudioNet"));
        assert_eq!(station.addresses, vec!["192.0.2.10/24"]);
        assert_eq!(station.networks.len(), 2);
        assert_eq!(station.networks[0].ssid, "StudioNet");
        assert!(station.networks[0].connected);
        assert!(station.networks[0].known);
        assert_eq!(station.networks[0].signal_dbm, Some(-52));
        assert_eq!(station.networks[1].ssid, "GuestOpen");
        assert_eq!(station.networks[1].security, WifiSecurity::Open);
        assert!(!station.networks[1].security.needs_passphrase());
    }

    #[test]
    fn empty_iwd_objects_yields_calm_unavailable_state() {
        let state = parse_iwd_objects(&HashMap::new(), &HashMap::new(), &HashMap::new());
        match state {
            WifiState::Unavailable(msg) => assert!(msg.contains("No Wi-Fi adapter")),
            WifiState::Available(_) => panic!("expected unavailable state without adapter"),
        }
    }

    #[test]
    fn maps_iwd_errors_without_echoing_raw_details_or_secrets() {
        let err = map_iwd_error("net.connman.iwd.Failed: secret-passphrase-123");
        assert!(!err.contains("secret-passphrase-123"));
        assert!(err.contains("Could not connect"));
        assert!(map_iwd_error("org.freedesktop.DBus.Error.AccessDenied").contains("netdev"));
        assert!(map_iwd_error("org.freedesktop.DBus.Error.ServiceUnknown").contains("iwd"));
    }

    #[test]
    fn every_error_iwd_names_is_told_to_the_person_in_these_words() {
        const NOT_RUNNING: &str = "Wi-Fi service (iwd) is not running.";
        const IN_PROGRESS: &str = "A Wi-Fi operation is already in progress.";
        const BUSY: &str = "Wi-Fi adapter is busy. Try again in a moment.";
        const REJECTED: &str = "Passphrase format was rejected by the network.";
        const CANCELED: &str = "Wi-Fi connection was canceled.";
        const FAILED: &str = "Could not connect to this Wi-Fi network. Check the passphrase and signal.";
        const DENIED: &str = "Permission denied by iwd. Your account must belong to the netdev group.";
        const OTHER: &str = "Wi-Fi request failed. Try refreshing the network list.";

        for (name, said) in [
            ("net.connman.iwd.InProgress", IN_PROGRESS),
            ("net.connman.iwd.Busy", BUSY),
            ("net.connman.iwd.InvalidArguments", REJECTED),
            ("net.connman.iwd.InvalidFormat", REJECTED),
            ("net.connman.iwd.Canceled", CANCELED),
            ("net.connman.iwd.Aborted", CANCELED),
            ("net.connman.iwd.Failed", FAILED),
        ] {
            for raw in [
                name.to_owned(),
                name.to_ascii_lowercase(),
                name.to_ascii_uppercase(),
                format!("{name}: Operation failed"),
                format!("connecting ended with {name}"),
                format!("{name}Again"),
                format!("x{name}"),
            ] {
                assert_eq!(map_iwd_error(&raw), said, "{raw:?}");
            }
        }

        for (raw, said) in [
            ("", OTHER),
            ("net.connman.iwd", OTHER),
            ("net.connman.iwd.", OTHER),
            ("net.connman.Failed", OTHER),
            ("net.connman.iwd.Fail", OTHER),
            ("net.connman.iwd.NotConnected", OTHER),
            ("net.connman.iwd.NoAgent", OTHER),
            ("net.connman.iwd. Failed", OTHER),
            ("net.connman.iwdx.Failed", OTHER),
            ("net.connman.iwd.Error.Failed", OTHER),
            ("net.connman.iwd.Agent.Error.Canceled", OTHER),
            ("net.connman.iwd.FA\u{130}LED", OTHER),
            ("org.bluez.Error.Failed", OTHER),
            ("org.bluez.Error.InProgress", OTHER),
            ("org.freedesktop.DBus.Error.NoReply", OTHER),
            ("org.freedesktop.DBus.Error.ServiceUnknown", NOT_RUNNING),
            ("org.freedesktop.DBus.Error.NameHasNoOwner", NOT_RUNNING),
            ("ORG.FREEDESKTOP.DBUS.ERROR.NAMEHASNOOWNER", NOT_RUNNING),
            (
                "org.freedesktop.DBus.Error.ServiceUnknown: net.connman.iwd.Failed",
                NOT_RUNNING,
            ),
            ("org.freedesktop.DBus.Error.AccessDenied", DENIED),
            ("Permission denied", DENIED),
            ("net.connman.iwd.Failed: permission", FAILED),
            ("net.connman.iwd.Busy: AccessDenied", BUSY),
            ("net.connman.iwd.Failed, then net.connman.iwd.InProgress", IN_PROGRESS),
            ("net.connman.iwd.Failed, then net.connman.iwd.Busy", BUSY),
            ("net.connman.iwd.Busy, then net.connman.iwd.InProgress", IN_PROGRESS),
            ("net.connman.iwd.Aborted, then net.connman.iwd.InvalidFormat", REJECTED),
            (
                "net.connman.iwd.Canceled, then net.connman.iwd.InvalidArguments",
                REJECTED,
            ),
            ("net.connman.iwd.InvalidFormat, then net.connman.iwd.Busy", BUSY),
            ("net.connman.iwd.Failed, then net.connman.iwd.Aborted", CANCELED),
            ("net.connman.iwd.Failed, then net.connman.iwd.Canceled", CANCELED),
        ] {
            assert_eq!(map_iwd_error(raw), said, "{raw:?}");
        }
    }
}
