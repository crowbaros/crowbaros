// SPDX-License-Identifier: MIT
//! The machine's network: its wired interfaces, and Wi-Fi through `iwd`.
//!
//! Every change checks what it was asked for against a fresh read first. The
//! person's Settings, `crowbar` and the Agent all come through here, so each
//! gets the same checks. A network is named by its SSID and its security,
//! which is how iwd itself tells networks apart.
//!
//! This library holds a passphrase only in a [`Secret`]. It goes to iwd in the
//! answer to iwd's own question, and never into an argument, an answer or an
//! error. The bus library's copy of that one answer is not wiped, nor is iwd's.

mod bus;
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub mod fake_iwd;
mod passphrase;
#[cfg(test)]
mod tests;
mod way_out;
mod wired;

pub use bus::SystemNetwork;
pub use passphrase::{MAX_PASSPHRASE, MIN_PASSPHRASE, NoPassphrasePrompt, PassphraseAnswer, PassphrasePort};
pub use way_out::{WayOutWatcher, has_a_way_out};

use crate::ActionError;
use crate::text::printable;
use bus::Doing;
use crowbar_ipc::secret::Secret;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::{Duration, Instant};

/// How long iwd has to join a network before it is asked to stop. Lever gives
/// a whole action 170 seconds.
pub const CONNECT_LIMIT: Duration = Duration::from_secs(45);

/// How an error that finds the radio off ends: the command that turns it on.
/// A caller with a window of its own says it in other words.
pub const HOW_TO_TURN_ON: &str = "Turn it on with 'crowbar network set --powered true'.";
/// How an error for a change iwd did not report in time ends: the command
/// that reads the state again.
pub const HOW_TO_CHECK: &str = "Run 'crowbar network get' to check it.";

const SETTLE_LIMIT: Duration = Duration::from_secs(3);
const SETTLE_EVERY: Duration = Duration::from_millis(100);
const JOIN_EVERY: Duration = Duration::from_millis(500);
const SCAN_START: Duration = Duration::from_millis(600);
const MAX_ADAPTERS: usize = 8;

/// Whether a wired interface has a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkState {
    Up,
    Down,
    Unknown,
}

/// A wired interface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EthernetInterface {
    pub name: String,
    pub state: LinkState,
    /// Each address with its prefix length.
    pub addresses: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac: Option<String>,
}

/// A network's security, written as iwd writes it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum WifiSecurity {
    /// `open`, which takes no passphrase.
    Open,
    /// `psk`, which takes a WPA passphrase.
    Psk,
    /// `8021x`, which takes a provisioning file.
    Enterprise,
    /// Any other, which CrowbarOS cannot join for the first time.
    Other(String),
}

impl WifiSecurity {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Open => "open",
            Self::Psk => "psk",
            Self::Enterprise => "8021x",
            Self::Other(kind) => kind,
        }
    }
}

impl From<String> for WifiSecurity {
    fn from(kind: String) -> Self {
        match kind.to_ascii_lowercase().as_str() {
            "open" => Self::Open,
            "psk" => Self::Psk,
            "8021x" => Self::Enterprise,
            other => Self::Other(other.to_owned()),
        }
    }
}

impl From<WifiSecurity> for String {
    fn from(security: WifiSecurity) -> Self {
        security.as_str().to_owned()
    }
}

/// What tells one network from another.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NetworkName {
    pub ssid: String,
    pub security: WifiSecurity,
}

impl NetworkName {
    pub fn new(ssid: impl Into<String>, security: WifiSecurity) -> Self {
        Self {
            ssid: ssid.into(),
            security,
        }
    }
}

impl fmt::Display for NetworkName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&printable(&self.ssid))
    }
}

/// A network in range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifiNetwork {
    pub ssid: String,
    pub security: WifiSecurity,
    /// The signal's strength in dBm, where iwd gives one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal_dbm: Option<i16>,
    pub connected: bool,
    /// Whether the adapter is joining the network and is not on it yet.
    pub joining: bool,
    /// Whether iwd has the network saved, and its passphrase with it.
    pub known: bool,
}

impl WifiNetwork {
    pub fn name(&self) -> NetworkName {
        NetworkName::new(self.ssid.clone(), self.security.clone())
    }

    /// Whether the adapter is on the network or joining it.
    pub fn in_use(&self) -> bool {
        self.connected || self.joining
    }

    /// Whether joining the network takes a passphrase from the person.
    pub fn needs_passphrase(&self) -> bool {
        self.security == WifiSecurity::Psk && !self.known
    }
}

/// The Wi-Fi adapter in use, and what it sees.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifiStation {
    pub adapter: String,
    /// Whether the radio is on.
    pub powered: bool,
    pub scanning: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connected_ssid: Option<String>,
    /// The adapter's addresses, each with its prefix length.
    pub addresses: Vec<String>,
    /// The network in use first, then the strongest.
    pub networks: Vec<WifiNetwork>,
}

impl WifiStation {
    /// The network the adapter is joining and is not on yet.
    pub fn joining(&self) -> Option<&WifiNetwork> {
        self.networks.iter().find(|net| net.joining)
    }

    fn is_on(&self, name: &NetworkName) -> bool {
        self.networks.iter().any(|net| net.connected && net.name() == *name)
    }

    fn uses(&self, name: &NetworkName) -> bool {
        self.networks.iter().any(|net| net.in_use() && net.name() == *name)
    }
}

/// Wi-Fi, or why there is none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum WifiState {
    Available(WifiStation),
    Unavailable { reason: String },
}

/// The answer of every network action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkSnapshot {
    pub ethernet: Vec<EthernetInterface>,
    pub wifi: WifiState,
}

/// Arguments for `network get`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkGetArgs {}

/// Arguments for `network set`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkSetArgs {
    pub powered: bool,
}

/// Arguments for `network scan`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkScanArgs {
    /// The adapter the caller read, which must still be the one in use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<String>,
}

/// Arguments for `network connect`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkConnectArgs {
    pub ssid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security: Option<WifiSecurity>,
    /// The adapter the caller read, which must still be the one in use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<String>,
    /// The absolute path of a private file that holds the passphrase.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passphrase_file: Option<String>,
}

/// Arguments for `network disconnect`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkDisconnectArgs {
    /// The network the caller means to leave, which must still be in use or
    /// being joined.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security: Option<WifiSecurity>,
    /// The adapter the caller read, which must still be the one in use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<String>,
}

/// Arguments for `network forget`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkForgetArgs {
    pub ssid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security: Option<WifiSecurity>,
    /// The adapter the caller read, which must still be the one in use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<String>,
}

/// One read of the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    pub ethernet: Vec<EthernetInterface>,
    pub wifi: Result<WifiStation, ActionError>,
    /// The networks iwd has saved, in range or not.
    pub saved: Result<Vec<NetworkName>, ActionError>,
}

impl From<Reading> for NetworkSnapshot {
    fn from(reading: Reading) -> Self {
        Self {
            ethernet: reading.ethernet,
            wifi: match reading.wifi {
                Ok(station) => WifiState::Available(station),
                Err(err) => WifiState::Unavailable { reason: err.message },
            },
        }
    }
}

/// What the actions ask of the machine. Each call names only what the last
/// [`NetworkPort::read`] gave.
pub trait NetworkPort {
    fn read(&self) -> Reading;
    fn power(&self, adapter: &str, on: bool) -> Result<(), ActionError>;
    fn scan(&self, adapter: &str) -> Result<(), ActionError>;
    /// Joins a network and returns once iwd has, or within
    /// [`CONNECT_LIMIT`]. `passphrase` answers iwd if it asks for one.
    fn connect(&self, adapter: &str, network: &NetworkName, passphrase: Option<Secret>) -> Result<(), ActionError>;
    fn disconnect(&self, adapter: &str) -> Result<(), ActionError>;
    fn forget(&self, network: &NetworkName) -> Result<(), ActionError>;
    /// Waits before the next read.
    fn pause(&self, time: Duration) {
        std::thread::sleep(time);
    }
    /// The time that a wait for iwd is measured by.
    fn now(&self) -> Instant {
        Instant::now()
    }
}

fn station<'a>(reading: &'a Reading, adapter: Option<&str>) -> Result<&'a WifiStation, ActionError> {
    let station = reading.wifi.as_ref().map_err(Clone::clone)?;
    if adapter.is_some_and(|adapter| adapter != station.adapter) {
        return Err(ActionError::conflict(format!(
            "The Wi-Fi adapter in use is now {}. Run 'crowbar network get' and choose again.",
            printable(&station.adapter)
        )));
    }
    Ok(station)
}

fn powered<'a>(reading: &'a Reading, adapter: Option<&str>) -> Result<&'a WifiStation, ActionError> {
    let station = station(reading, adapter)?;
    if station.powered {
        Ok(station)
    } else {
        Err(ActionError::unavailable(format!("Wi-Fi is off. {HOW_TO_TURN_ON}")))
    }
}

fn named(ssid: &str) -> Result<(), ActionError> {
    if ssid.is_empty() {
        return Err(ActionError::invalid_input("Provide the network's name."));
    }
    Ok(())
}

fn not_blank(adapter: Option<&str>, security: Option<&WifiSecurity>) -> Result<(), ActionError> {
    if adapter.is_some_and(str::is_empty) || security.is_some_and(|security| security.as_str().is_empty()) {
        return Err(ActionError::invalid_input(
            "Give the adapter and the security as 'crowbar network get' shows them, or leave them out.",
        ));
    }
    Ok(())
}

fn choose<'a, T>(
    networks: &'a [T],
    name: impl Fn(&T) -> NetworkName,
    ssid: &str,
    security: Option<&WifiSecurity>,
    missing: impl FnOnce(&str) -> String,
) -> Result<&'a T, ActionError> {
    let shown = printable(ssid);
    let mut kinds: Vec<String> = Vec::new();
    let mut found = Vec::new();
    for network in networks {
        let name = name(network);
        if name.ssid != ssid {
            continue;
        }
        let kind = printable(name.security.as_str());
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
        if security.is_none_or(|security| *security == name.security) {
            found.push(network);
        }
    }
    let kinds = kinds.join(" or ");
    match found.as_slice() {
        [network] => Ok(network),
        [] if kinds.is_empty() => Err(ActionError::conflict(missing(&shown))),
        [] => Err(ActionError::conflict(format!(
            "The security of {shown} is {kinds}, not the one asked for. Run 'crowbar network get' and choose again."
        ))),
        _ if security.is_none() && kinds.contains(" or ") => Err(ActionError::conflict(format!(
            "More than one network is named {shown}. Set its security to {kinds}."
        ))),
        _ => Err(ActionError::conflict(format!(
            "More than one network is named {shown}, and CrowbarOS cannot tell them apart."
        ))),
    }
}

fn settled(
    net: &dyn NetworkPort,
    late: impl FnOnce() -> ActionError,
    done: impl Fn(&Reading) -> bool,
) -> Result<Reading, ActionError> {
    let deadline = net.now() + SETTLE_LIMIT;
    loop {
        let reading = net.read();
        if done(&reading) {
            return Ok(reading);
        }
        if net.now() >= deadline {
            return Err(late());
        }
        net.pause(SETTLE_EVERY);
    }
}

/// Reads the wired interfaces, Wi-Fi, and the networks in range.
pub fn get() -> NetworkSnapshot {
    SystemNetwork::new().read().into()
}

/// Turns the Wi-Fi radio on or off.
pub fn set(args: &NetworkSetArgs) -> Result<NetworkSnapshot, ActionError> {
    set_with(args, &SystemNetwork::new())
}

/// Turns the radio on or off through `net`. Off means that no adapter that
/// can join networks is left on.
pub fn set_with(args: &NetworkSetArgs, net: &dyn NetworkPort) -> Result<NetworkSnapshot, ActionError> {
    let mut reading = net.read();
    for _ in 0..MAX_ADAPTERS {
        let current = station(&reading, None)?;
        if current.powered == args.powered {
            return Ok(reading.into());
        }
        let adapter = current.adapter.clone();
        net.power(&adapter, args.powered)?;
        reading = settled(
            net,
            || {
                ActionError::io(format!(
                    "iwd has not turned the radio {}. {HOW_TO_CHECK}",
                    if args.powered { "on" } else { "off" }
                ))
            },
            |reading| {
                reading
                    .wifi
                    .as_ref()
                    .is_ok_and(|now| now.powered == args.powered || now.adapter != adapter)
            },
        )?;
    }
    Err(ActionError::io("Could not change every Wi-Fi adapter."))
}

/// Starts a scan and reads what is in range as it begins.
pub fn scan(args: &NetworkScanArgs) -> Result<NetworkSnapshot, ActionError> {
    scan_with(args, &SystemNetwork::new())
}

/// Starts a scan through `net`, unless one is under way.
pub fn scan_with(args: &NetworkScanArgs, net: &dyn NetworkPort) -> Result<NetworkSnapshot, ActionError> {
    not_blank(args.adapter.as_deref(), None)?;
    let reading = net.read();
    let station = powered(&reading, args.adapter.as_deref())?;
    if station.scanning {
        return Ok(reading.into());
    }
    net.scan(&station.adapter)?;
    net.pause(SCAN_START);
    Ok(net.read().into())
}

/// Joins a network in range. `typed` is a passphrase the caller already took
/// from the person. Without one, `ask` is asked when the network needs it.
pub fn connect(
    args: &NetworkConnectArgs,
    typed: Option<Secret>,
    ask: &dyn PassphrasePort,
) -> Result<NetworkSnapshot, ActionError> {
    connect_with(args, typed, ask, &SystemNetwork::new())
}

/// Joins a network through `net`. It must be in range and the only one the
/// arguments fit, and is checked again once `ask` has answered, since a
/// person can take minutes to type. A network iwd is joining already is waited
/// for and not joined again. Success means iwd reports it as the network in
/// use.
pub fn connect_with(
    args: &NetworkConnectArgs,
    typed: Option<Secret>,
    ask: &dyn PassphrasePort,
    net: &dyn NetworkPort,
) -> Result<NetworkSnapshot, ActionError> {
    named(&args.ssid)?;
    not_blank(args.adapter.as_deref(), args.security.as_ref())?;
    let mut given = match (typed, &args.passphrase_file) {
        (Some(typed), _) => Some(typed),
        (None, Some(path)) => Some(passphrase::read_file(path)?),
        (None, None) => None,
    };
    if let Some(given) = &given {
        passphrase::check(given)?;
    }
    let reading = net.read();
    let (adapter, network) = joinable(&reading, args, given.is_some())?;
    let name = network.name();
    if network.connected {
        return Ok(reading.into());
    }
    if network.joining {
        return joined(adapter, network, net);
    }
    if network.needs_passphrase() && given.is_none() {
        given = Some(asked(&name, ask)?);
        let same = NetworkConnectArgs {
            security: Some(name.security.clone()),
            adapter: Some(adapter.to_owned()),
            ..args.clone()
        };
        joinable(&net.read(), &same, true)?;
    }
    net.connect(adapter, &name, given)?;
    settled(
        net,
        || ActionError::io(format!("iwd does not report a connection to {name}. {HOW_TO_CHECK}")),
        |reading| reading.wifi.as_ref().is_ok_and(|now| now.is_on(&name)),
    )
    .map(Into::into)
}

fn joined(adapter: &str, network: &WifiNetwork, net: &dyn NetworkPort) -> Result<NetworkSnapshot, ActionError> {
    let name = network.name();
    let deadline = net.now() + CONNECT_LIMIT;
    let mut stopped = false;
    loop {
        net.pause(JOIN_EVERY);
        let reading = net.read();
        let station = powered(&reading, Some(adapter))?;
        if station.is_on(&name) {
            return Ok(reading.into());
        }
        let stopped_before = std::mem::replace(&mut stopped, !station.uses(&name));
        if stopped && stopped_before {
            return Err(ActionError::io(Doing::joining(&name.security, network.known).failed()));
        }
        if net.now() >= deadline {
            return Err(ActionError::io(format!(
                "iwd is still joining {name} after {} seconds. {HOW_TO_CHECK}",
                CONNECT_LIMIT.as_secs()
            )));
        }
    }
}

fn joinable<'a>(
    reading: &'a Reading,
    args: &NetworkConnectArgs,
    given: bool,
) -> Result<(&'a str, &'a WifiNetwork), ActionError> {
    let station = powered(reading, args.adapter.as_deref())?;
    let network = choose(
        &station.networks,
        WifiNetwork::name,
        &args.ssid,
        args.security.as_ref(),
        |ssid| format!("{ssid} is not in range. Run 'crowbar network scan' and look again."),
    )?;
    let name = network.name();
    if given {
        takes_passphrase(network)?;
    }
    match &network.security {
        _ if network.in_use() => Ok((&station.adapter, network)),
        WifiSecurity::Enterprise if !network.known => Err(ActionError::unavailable(format!(
            "{name} uses 802.1X, which a passphrase alone cannot join. It needs a provisioning file for iwd first."
        ))),
        WifiSecurity::Other(kind) if !network.known => Err(ActionError::unavailable(format!(
            "CrowbarOS cannot join {name}, whose security is {}.",
            printable(kind)
        ))),
        _ => Ok((&station.adapter, network)),
    }
}

fn takes_passphrase(network: &WifiNetwork) -> Result<(), ActionError> {
    let name = network.name();
    let none = match &network.security {
        WifiSecurity::Psk if network.joining => {
            return Err(ActionError::conflict(format!(
                "{name} is being joined already. 'crowbar network disconnect' stops that."
            )));
        }
        WifiSecurity::Psk if network.known || network.connected => {
            return Err(ActionError::conflict(format!(
                "{name} is saved, and iwd normally joins it with its saved passphrase. Leave the passphrase out, or forget the network first to use a new one."
            )));
        }
        WifiSecurity::Psk => return Ok(()),
        WifiSecurity::Open => "is open and takes no passphrase".into(),
        WifiSecurity::Enterprise => "uses 802.1X, which takes a provisioning file for iwd and no passphrase".into(),
        WifiSecurity::Other(kind) => format!("has the security {}, which takes no passphrase here", printable(kind)),
    };
    Err(ActionError::invalid_input(format!(
        "{name} {none}. Leave the passphrase out."
    )))
}

fn asked(name: &NetworkName, ask: &dyn PassphrasePort) -> Result<Secret, ActionError> {
    match ask.ask(&name.ssid) {
        PassphraseAnswer::Passphrase(typed) => passphrase::check(&typed).map(|()| typed),
        PassphraseAnswer::Cancelled | PassphraseAnswer::Interrupted => Err(ActionError::permission_denied(
            "Cancelled at the passphrase. Nothing changed.",
        )),
        PassphraseAnswer::NoTerminal => Err(ActionError::invalid_input(format!(
            "{name} needs a passphrase. An Agent asks for it with request_secret and gives the path it returns as passphrase_file. At a terminal, run 'crowbar network connect' and type it when asked, or give a private file with --passphrase-file. Never put the passphrase itself in an argument."
        ))),
    }
}

/// Leaves the network in use, or stops joining one.
pub fn disconnect(args: &NetworkDisconnectArgs) -> Result<NetworkSnapshot, ActionError> {
    disconnect_with(args, &SystemNetwork::new())
}

/// Leaves the network in use through `net`, or stops joining one. A network
/// the caller names must be that one. iwd is asked even with none in use, since
/// it then joins no network by itself.
pub fn disconnect_with(args: &NetworkDisconnectArgs, net: &dyn NetworkPort) -> Result<NetworkSnapshot, ActionError> {
    if let Some(ssid) = &args.ssid {
        named(ssid)?;
    } else if args.security.is_some() {
        return Err(ActionError::invalid_input(
            "Provide the network's name with its security.",
        ));
    }
    not_blank(args.adapter.as_deref(), args.security.as_ref())?;
    let reading = net.read();
    let station = powered(&reading, args.adapter.as_deref())?;
    let current = station.networks.iter().find(|net| net.in_use());
    if let Some(ssid) = &args.ssid
        && !current.is_some_and(|net| {
            net.ssid == *ssid && args.security.as_ref().is_none_or(|security| *security == net.security)
        })
    {
        return Err(ActionError::conflict(format!(
            "{} is not the network in use. Run 'crowbar network get' and choose again.",
            printable(ssid)
        )));
    }
    let left = current.map(WifiNetwork::name);
    net.disconnect(&station.adapter)?;
    settled(
        net,
        || ActionError::io(format!("iwd has not reported that it left the network. {HOW_TO_CHECK}")),
        |reading| {
            let uses = |name| reading.wifi.as_ref().is_ok_and(|now| now.uses(name));
            reading.saved.is_ok() && !left.as_ref().is_some_and(uses)
        },
    )
    .map(Into::into)
}

/// Removes a saved network and its passphrase from iwd. `shown` is the network
/// as a window showed it to the person who chose to forget it.
pub fn forget(args: &NetworkForgetArgs, shown: Option<&WifiNetwork>) -> Result<NetworkSnapshot, ActionError> {
    forget_with(args, shown, &SystemNetwork::new())
}

/// Removes a saved network through `net`, in range or not. It is refused if
/// the network has come into use since it was `shown`, or gone out of it.
pub fn forget_with(
    args: &NetworkForgetArgs,
    shown: Option<&WifiNetwork>,
    net: &dyn NetworkPort,
) -> Result<NetworkSnapshot, ActionError> {
    named(&args.ssid)?;
    not_blank(args.adapter.as_deref(), args.security.as_ref())?;
    let reading = net.read();
    let saved = reading.saved.as_ref().map_err(Clone::clone)?;
    if shown.is_some() {
        powered(&reading, args.adapter.as_deref())?;
    } else if args.adapter.is_some() {
        station(&reading, args.adapter.as_deref())?;
    }
    let name = choose(saved, NetworkName::clone, &args.ssid, args.security.as_ref(), |ssid| {
        format!("{ssid} is not a saved network. Run 'crowbar network get' and choose again.")
    })?;
    if let Some(shown) = shown
        && shown.in_use() != reading.wifi.as_ref().is_ok_and(|now| now.uses(name))
    {
        return Err(ActionError::conflict(format!(
            "The connection to {name} has changed. Run 'crowbar network get' and choose again."
        )));
    }
    net.forget(name)?;
    settled(
        net,
        || ActionError::io(format!("iwd has not reported that it forgot {name}. {HOW_TO_CHECK}")),
        |reading| reading.saved.as_ref().is_ok_and(|saved| !saved.contains(name)),
    )
    .map(Into::into)
}
