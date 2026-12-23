// SPDX-License-Identifier: MIT
//! A stand-in for iwd on a private socket, for tests. It speaks enough of the
//! bus for one client at a time to connect to it as if it were the system
//! bus, so no test opens the real one.

use super::WifiSecurity;
use crate::dbus_props::ManagedObjects;
use crate::iwd;
use std::collections::HashMap;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use zbus::blocking::{Connection, connection::Builder};
use zbus::message::{Header, Type};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const DEVICE_PATH: &str = "/net/connman/iwd/0/3";
const GUID: &str = "0123456789abcdef0123456789abcdef";
const RAW_DETAIL: &str = "raw detail from the bus";

/// A network of the stand-in.
#[derive(Debug, Clone)]
pub struct FakeNetwork {
    pub ssid: String,
    pub security: WifiSecurity,
    pub known: bool,
    /// What the network takes when it is not saved.
    pub passphrase: String,
}

const FAILED: &str = "net.connman.iwd.Failed";
const NO_AGENT: &str = "net.connman.iwd.NoAgent";
const NOT_CONNECTED: &str = "net.connman.iwd.NotConnected";
const ABORTED: &str = "net.connman.iwd.Aborted";
const UNKNOWN: &str = "org.freedesktop.DBus.Error.UnknownMethod";

/// What the stand-in holds and what was asked of it.
#[derive(Debug, Default)]
pub struct FakeState {
    pub powered: bool,
    pub networks: Vec<FakeNetwork>,
    pub connected: Option<usize>,
    /// The network the station is joining by itself.
    pub joining: Option<usize>,
    /// Whether the saved passphrases no longer fit. A join fails once, and
    /// then each needs an agent.
    pub stale: bool,
    /// Whether a join of a saved network has failed, so the next asks.
    pub asks: bool,
    /// Whether joining never ends until it is asked to stop.
    pub stuck: bool,
    /// The methods that are never answered.
    pub silent: Vec<&'static str>,
    /// Each request, in order, without a passphrase.
    pub requests: Vec<String>,
    /// Where the client serves its agent, once it has registered one.
    pub agent: Option<String>,
}

type Shared = Arc<Mutex<FakeState>>;

/// The running stand-in.
#[derive(Debug)]
pub struct FakeIwd {
    state: Shared,
    address: String,
}

fn hold(state: &Shared) -> MutexGuard<'_, FakeState> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl FakeIwd {
    /// Serves `state` on a socket at `path`.
    pub fn listen(path: &Path, state: FakeState) -> std::io::Result<Self> {
        let listener = UnixListener::bind(path)?;
        let state = Arc::new(Mutex::new(state));
        let shared = Arc::clone(&state);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let shared = Arc::clone(&shared);
                std::thread::spawn(move || serve(stream, &shared));
            }
        });
        Ok(Self {
            state,
            address: format!("unix:path={}", path.display()),
        })
    }

    /// The bus address a client connects to.
    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn state(&self) -> MutexGuard<'_, FakeState> {
        hold(&self.state)
    }
}

fn serve(stream: UnixStream, state: &Shared) -> zbus::Result<()> {
    let calls = Builder::async_io_unix_stream(stream)
        .server(GUID)?
        .p2p()
        .build_message_iterator()?;
    let connection = Connection::from(&calls);
    for call in calls {
        let call = call?;
        let header = call.header();
        if header.message_type() != Type::MethodCall {
            continue;
        }
        if let Err(refusal) = answer(&connection, &call, &header, state)? {
            let _ = connection.reply_error(&header, refusal, &format!("{RAW_DETAIL} {}", passphrases(state)));
        }
    }
    Ok(())
}

fn passphrases(state: &Shared) -> String {
    hold(state)
        .networks
        .iter()
        .map(|net| net.passphrase.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

fn network_path(index: usize) -> String {
    format!("{DEVICE_PATH}/n{index}")
}

fn known_path(index: usize) -> String {
    format!("/net/connman/iwd/k{index}")
}

fn at(path: &str, of: fn(usize) -> String, state: &FakeState) -> usize {
    (0..state.networks.len()).find(|index| of(*index) == path).unwrap_or(0)
}

type Answered = zbus::Result<Result<(), &'static str>>;

fn answer(connection: &Connection, call: &zbus::Message, header: &Header<'_>, state: &Shared) -> Answered {
    let path = header.path().map_or_default(|path| path.as_str().to_owned());
    let mut held = hold(state);
    let member = header.member().map_or("", |member| member.as_str());
    if held.silent.contains(&member) {
        held.requests.push(format!("unanswered {member}"));
        return Ok(Ok(()));
    }
    match member {
        "Hello" => return connection.reply(header, &":1.583").map(Ok),
        "GetManagedObjects" => return connection.reply(header, &objects(&held)?).map(Ok),
        iwd::STATION_GET_ORDERED_NETWORKS => {
            let networks = (0..held.networks.len())
                .map(|index| Ok((OwnedObjectPath::try_from(network_path(index))?, -4000)))
                .collect::<zbus::Result<Vec<(OwnedObjectPath, i16)>>>()?;
            return connection.reply(header, &networks).map(Ok);
        }
        "AddMatch" | "RemoveMatch" => {}
        "Set" => {
            let (_, _, on): (String, String, OwnedValue) = call.body().deserialize()?;
            held.powered = bool::try_from(on)?;
            held.connected = None;
            let request = format!("powered {}", held.powered);
            held.requests.push(request);
        }
        iwd::STATION_SCAN => held.requests.push("scan".into()),
        iwd::STATION_DISCONNECT => {
            held.requests.push("disconnect".into());
            if held.connected.is_none() && held.joining.is_none() && !held.stuck {
                return Ok(Err(NOT_CONNECTED));
            }
            held.joining = None;
            held.connected = None;
            held.stuck = false;
        }
        iwd::KNOWN_NETWORK_FORGET => {
            let index = at(&path, known_path, &held);
            held.requests.push(format!("forget {index}"));
            held.networks[index].known = false;
            held.connected = held.connected.filter(|connected| *connected != index);
        }
        iwd::AGENT_MANAGER_REGISTER_AGENT => {
            held.requests.push("register".into());
            held.agent = Some(call.body().deserialize::<ObjectPath<'_>>()?.as_str().to_owned());
        }
        iwd::AGENT_MANAGER_UNREGISTER_AGENT => {
            held.requests.push("unregister".into());
            held.agent = None;
        }
        iwd::NETWORK_CONNECT => {
            let index = at(&path, network_path, &held);
            held.requests.push(format!("connect {index}"));
            drop(held);
            if let Err(refusal) = join(connection, index, state) {
                return Ok(Err(refusal));
            }
        }
        _ => return Ok(Err(UNKNOWN)),
    }
    connection.reply(header, &()).map(Ok)
}

fn join(connection: &Connection, index: usize, state: &Shared) -> Result<(), &'static str> {
    while hold(state).stuck {
        std::thread::sleep(Duration::from_millis(5));
        if !hold(state).stuck {
            return Err(ABORTED);
        }
    }
    let network = hold(state).networks[index].clone();
    if network.known && hold(state).stale {
        let mut held = hold(state);
        let asked = std::mem::replace(&mut held.asks, true);
        return Err(if asked { NO_AGENT } else { FAILED });
    }
    if !network.known && network.security != WifiSecurity::Open {
        let agent = hold(state).agent.clone().ok_or(FAILED)?;
        let ask = |path: &str| -> zbus::Result<String> {
            connection
                .call_method(
                    None::<&str>,
                    agent.as_str(),
                    Some(iwd::AGENT_INTERFACE),
                    "RequestPassphrase",
                    &(ObjectPath::try_from(path)?,),
                )?
                .body()
                .deserialize()
        };
        let other = ask("/net/connman/iwd/0/3/other").is_ok();
        let right = ask(&network_path(index)).is_ok_and(|given| given == network.passphrase);
        let again = ask(&network_path(index)).is_ok();
        hold(state)
            .requests
            .push(format!("answered other={other} right={right} again={again}"));
        if !right {
            return Err(FAILED);
        }
    }
    let mut held = hold(state);
    held.networks[index].known = true;
    held.connected = Some(index);
    Ok(())
}

fn props(values: Vec<(&str, Value<'_>)>) -> zbus::Result<HashMap<String, OwnedValue>> {
    values
        .into_iter()
        .map(|(name, value)| Ok((name.to_owned(), value.try_to_owned()?)))
        .collect()
}

fn objects(state: &FakeState) -> zbus::Result<ManagedObjects> {
    let mut objects = ManagedObjects::new();
    let mut device = HashMap::from([(
        iwd::DEVICE_INTERFACE.to_owned(),
        props(vec![
            (iwd::DEVICE_NAME, "wlan7".into()),
            (iwd::DEVICE_POWERED, state.powered.into()),
        ])?,
    )]);
    if state.powered {
        let joined = match (state.connected, state.joining) {
            (Some(_), _) => "connected",
            (None, Some(_)) => "connecting (auto)",
            (None, None) => "disconnected",
        };
        let mut station = vec![
            (iwd::STATION_SCANNING, false.into()),
            (iwd::STATION_STATE, joined.into()),
        ];
        if let Some(index) = state.connected.or(state.joining) {
            station.push((
                iwd::STATION_CONNECTED_NETWORK,
                ObjectPath::try_from(network_path(index))?.into(),
            ));
        }
        device.insert(iwd::STATION_INTERFACE.to_owned(), props(station)?);
    }
    objects.insert(OwnedObjectPath::try_from(DEVICE_PATH)?, device);
    for (index, network) in state.networks.iter().enumerate() {
        let mut named = vec![
            (iwd::NETWORK_NAME, network.ssid.as_str().into()),
            (iwd::NETWORK_TYPE, network.security.as_str().into()),
        ];
        if network.known {
            objects.insert(
                OwnedObjectPath::try_from(known_path(index))?,
                HashMap::from([(iwd::KNOWN_NETWORK_INTERFACE.to_owned(), props(named.clone())?)]),
            );
            named.push((
                iwd::NETWORK_KNOWN_NETWORK,
                ObjectPath::try_from(known_path(index))?.into(),
            ));
        }
        if state.powered {
            objects.insert(
                OwnedObjectPath::try_from(network_path(index))?,
                HashMap::from([(iwd::NETWORK_INTERFACE.to_owned(), props(named)?)]),
            );
        }
    }
    Ok(objects)
}
