// SPDX-License-Identifier: MIT

mod registration;

pub use registration::register;

use crowbar_protocol::transfer::{Peer, default_protocol, valid_alias, valid_fingerprint};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashMap;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const MULTICAST_ADDRESS: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 167);
pub const PORT: u16 = 53317;
pub const PEER_TTL: Duration = Duration::from_secs(30);
pub(crate) const REGISTER: &str = "/api/localsend/v2/register";
const MAX_ANNOUNCEMENT: usize = 8192;
const MAX_PEERS: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Announcement {
    pub alias: String,
    pub version: String,
    #[serde(default, deserialize_with = "nullable")]
    pub device_model: String,
    #[serde(default, deserialize_with = "nullable")]
    pub device_type: String,
    pub protocol: String,
    pub port: u16,
    pub fingerprint: String,
    #[serde(default, deserialize_with = "nullable")]
    pub announce: bool,
}

fn nullable<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(deserializer: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

impl Announcement {
    pub fn local(alias: &str, fingerprint: &str, port: u16) -> Self {
        Self {
            alias: alias.into(),
            version: "2.0".into(),
            device_model: "CrowbarOS".into(),
            device_type: "desktop".into(),
            protocol: default_protocol(),
            port,
            fingerprint: fingerprint.to_ascii_uppercase(),
            announce: false,
        }
    }

    pub fn validate(&self) -> Result<(), DiscoveryError> {
        if self.protocol != "https"
            || !self
                .version
                .strip_prefix("2.")
                .is_some_and(|minor| minor.parse::<u16>().is_ok())
            || self.port == 0
            || !valid_alias(&self.alias)
            || !valid_fingerprint(&self.fingerprint)
            || [&self.device_model, &self.device_type]
                .iter()
                .any(|s| !s.is_empty() && !valid_alias(s))
        {
            return Err(DiscoveryError::Invalid);
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum DiscoveryError {
    Io(io::Error),
    Json(serde_json::Error),
    Invalid,
    Registration(String),
}

impl std::fmt::Display for DiscoveryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "LocalSend discovery failed: {error}"),
            Self::Json(error) => write!(f, "Invalid LocalSend announcement: {error}"),
            Self::Invalid => f.write_str("Invalid LocalSend v2 device."),
            Self::Registration(message) => write!(f, "LocalSend registration failed: {message}"),
        }
    }
}

impl std::error::Error for DiscoveryError {}

impl From<io::Error> for DiscoveryError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for DiscoveryError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

fn unicast(ip: std::net::IpAddr) -> bool {
    !ip.is_unspecified() && !ip.is_multicast() && ip != Ipv4Addr::BROADCAST
}

pub(crate) fn peer_address(peer: &Peer) -> Result<SocketAddr, DiscoveryError> {
    let ip = peer.address.parse().map_err(|_| DiscoveryError::Invalid)?;
    if peer.protocol != "https" || peer.port == 0 || !unicast(ip) {
        return Err(DiscoveryError::Invalid);
    }
    Ok(SocketAddr::new(ip, peer.port))
}

#[derive(Default)]
pub struct Discovery {
    peers: HashMap<String, Peer>,
}

impl Discovery {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn announce(
        &mut self,
        source: SocketAddr,
        announcement: Announcement,
        now: u64,
    ) -> Result<Peer, DiscoveryError> {
        self.record(source, announcement, now, false)
    }

    pub fn record(
        &mut self,
        source: SocketAddr,
        announcement: Announcement,
        now: u64,
        verified: bool,
    ) -> Result<Peer, DiscoveryError> {
        announcement.validate()?;
        if !unicast(source.ip()) {
            return Err(DiscoveryError::Invalid);
        }
        let peer = Peer {
            fingerprint: announcement.fingerprint.to_ascii_uppercase(),
            alias: announcement.alias,
            model: announcement.device_model,
            device_type: announcement.device_type,
            address: source.ip().to_string(),
            port: announcement.port,
            protocol: announcement.protocol,
            expires_at: now.saturating_add(PEER_TTL.as_secs()),
            trusted: false,
        };
        if !verified
            && let Some(known) = self.peers.get(&peer.fingerprint)
            && known.expires_at > now
            && (known.address != peer.address || known.port != peer.port)
        {
            return Err(DiscoveryError::Invalid);
        }
        if self.peers.len() >= MAX_PEERS {
            self.expire(now);
            if self.peers.len() >= MAX_PEERS && !self.peers.contains_key(&peer.fingerprint) {
                return Err(DiscoveryError::Invalid);
            }
        }
        self.peers.insert(peer.fingerprint.clone(), peer.clone());
        Ok(peer)
    }

    pub fn expire(&mut self, now: u64) {
        self.peers.retain(|_, peer| peer.expires_at > now);
    }

    pub fn peers(&mut self, now: u64) -> Vec<Peer> {
        self.expire(now);
        let mut peers: Vec<_> = self.peers.values().cloned().collect();
        peers.sort_by(|a, b| (&a.alias, &a.fingerprint).cmp(&(&b.alias, &b.fingerprint)));
        peers
    }

    pub fn parse_and_add(&mut self, source: SocketAddr, bytes: &[u8], now: u64) -> Result<Peer, DiscoveryError> {
        if bytes.len() > MAX_ANNOUNCEMENT {
            return Err(DiscoveryError::Invalid);
        }
        self.announce(source, serde_json::from_slice(bytes)?, now)
    }
}

pub struct DiscoveryListener {
    socket: UdpSocket,
}

impl DiscoveryListener {
    pub fn bind() -> Result<Self, DiscoveryError> {
        Self::bind_at(SocketAddr::from((Ipv4Addr::UNSPECIFIED, PORT)))
    }

    pub fn bind_at(address: SocketAddr) -> Result<Self, DiscoveryError> {
        let socket = UdpSocket::bind(address)?;
        if address.ip().is_unspecified() {
            socket.set_multicast_ttl_v4(1)?;
        }
        socket.set_nonblocking(true)?;
        Ok(Self { socket })
    }

    pub fn socket(&self) -> &UdpSocket {
        &self.socket
    }

    pub fn send(&self, announcement: &Announcement) -> Result<(), DiscoveryError> {
        announcement.validate()?;
        if let Err(error) = self
            .socket
            .join_multicast_v4(&MULTICAST_ADDRESS, &Ipv4Addr::UNSPECIFIED)
            && error.kind() != io::ErrorKind::AddrInUse
        {
            return Err(error.into());
        }
        let bytes = announcement_bytes(announcement)?;
        self.socket.send_to(&bytes, (MULTICAST_ADDRESS, PORT))?;
        Ok(())
    }

    pub fn receive(&self, buf: &mut [u8]) -> io::Result<Option<(usize, SocketAddr)>> {
        match self.socket.recv_from(buf) {
            Ok((length, _)) if length > MAX_ANNOUNCEMENT || length == buf.len() => Ok(None),
            Ok(pair) => Ok(Some(pair)),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(error) => Err(error),
        }
    }
}

pub fn announcement_bytes(announcement: &Announcement) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(announcement)
}

pub fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests;
