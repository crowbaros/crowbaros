// SPDX-License-Identifier: MIT
//! The bounded local contract for the person's file-transfer service.

use crowbar_ipc::peer_uid;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, BufReader, Write};
use std::net::IpAddr;
use std::os::unix::net::UnixStream;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

mod browser;
pub use browser::{BrowserDropStatus, BrowserInterface, BrowserSession, BrowserUrl, StagedFile};

pub const SOCKET_ENV: &str = "CROWBAR_TRANSFER_SOCKET";
pub const SOCKET_NAME: &str = "crowbar-transfer/socket";
pub const MAX_FRAME: usize = 1024 * 1024;
pub const MAX_EVENT: usize = MAX_FRAME;
pub const MAX_ALIAS: usize = 128;
pub const MAX_PATH: usize = 4096;
pub const MAX_ITEMS: usize = 256;
pub const MAX_TEXT: usize = 32 * 1024;

pub fn socket_path(uid: u32) -> PathBuf {
    PathBuf::from(format!("/run/user/{uid}")).join(SOCKET_NAME)
}

pub fn socket_for_caller(uid: u32) -> PathBuf {
    std::env::var_os(SOCKET_ENV)
        .filter(|value| !value.is_empty())
        .map_or_else(|| socket_path(uid), PathBuf::from)
}

pub fn verify_person_peer(stream: &UnixStream, uid: u32) -> io::Result<()> {
    let actual = peer_uid(stream)?;
    if actual == uid {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "transfer socket is for the person's account",
        ))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedPeer {
    pub fingerprint: String,
    #[serde(default)]
    pub alias: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub trusted_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferConfig {
    pub schema: u32,
    #[serde(default)]
    pub discoverable: bool,
    #[serde(default)]
    pub alias: String,
    #[serde(default)]
    pub download_dir: String,
    #[serde(default)]
    pub trusted_peers: Vec<TrustedPeer>,
}

impl Default for TransferConfig {
    fn default() -> Self {
        Self::with_defaults("", "")
    }
}

impl TransferConfig {
    pub const SCHEMA: u32 = 1;

    pub fn with_defaults(alias: impl Into<String>, download_dir: impl Into<String>) -> Self {
        Self {
            schema: Self::SCHEMA,
            discoverable: false,
            alias: alias.into(),
            download_dir: download_dir.into(),
            trusted_peers: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peer {
    pub fingerprint: String,
    pub alias: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub device_type: String,
    pub address: String,
    pub port: u16,
    #[serde(default = "default_protocol")]
    pub protocol: String,
    #[serde(default)]
    pub expires_at: u64,
    #[serde(default)]
    pub trusted: bool,
}

pub fn default_protocol() -> String {
    "https".into()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TransferItem {
    File { path: String },
    Folder { path: String },
    Text { text: String },
    Url { url: String },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferRecord {
    pub id: String,
    pub sender: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub device_type: String,
    #[serde(default)]
    pub total_bytes: u64,
    #[serde(default)]
    pub verified: bool,
    pub fingerprint: String,
    pub timestamp: u64,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub accepted: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    pub id: String,
    pub received: u64,
    #[serde(default)]
    pub total: Option<u64>,
    #[serde(default)]
    pub sending: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum SendOutcome {
    Completed,
    Failed { message: String },
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendRecord {
    pub id: String,
    pub alias: String,
    pub fingerprint: String,
    pub timestamp: u64,
    #[serde(flatten)]
    pub outcome: SendOutcome,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferStatus {
    pub config: TransferConfig,
    #[serde(default)]
    pub browser_drop: BrowserDropStatus,
    #[serde(default)]
    pub active: Vec<Progress>,
    #[serde(default)]
    pub pending: Vec<TransferRecord>,
    #[serde(default)]
    pub recent: Vec<TransferRecord>,
    #[serde(default)]
    pub outgoing: Vec<SendRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Status,
    Discoverability,
    Set {
        #[serde(default)]
        discoverable: Option<bool>,
        #[serde(default)]
        alias: Option<String>,
        #[serde(default)]
        download_dir: Option<String>,
        #[serde(default)]
        trust_peer: Option<TrustedPeer>,
        #[serde(default)]
        revoke_peer: Option<String>,
    },
    Devices,
    Send {
        peer: String,
        items: Vec<TransferItem>,
    },
    Accept {
        id: String,
        #[serde(default)]
        trust: bool,
    },
    Decline {
        id: String,
    },
    Cancel {
        id: String,
    },
    Recent,
    Events,
    BrowserInterfaces,
    BrowserStart {
        address: IpAddr,
    },
    BrowserStage {
        path: String,
    },
    BrowserUnstage {
        id: String,
    },
    BrowserStop,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Reply {
    Status { status: TransferStatus },
    Discoverability { discoverable: bool },
    Config { config: TransferConfig },
    Devices { devices: Vec<Peer> },
    Sent { id: String },
    Accepted { id: String },
    Declined { id: String },
    Cancelled { id: String },
    Recent { items: Vec<TransferRecord> },
    Subscribed,
    BrowserInterfaces { interfaces: Vec<BrowserInterface> },
    BrowserStarted { url: BrowserUrl },
    BrowserStaged { file: StagedFile },
    BrowserUnstaged { id: String },
    BrowserStopped,
    Error { message: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    BrowserDropChanged {
        status: BrowserDropStatus,
    },
    BrowserProgress {
        id: String,
        name: String,
        received: u64,
        total: u64,
    },
    ConfigChanged {
        config: TransferConfig,
    },
    Discovered {
        peer: Peer,
    },
    TransferPending {
        transfer: TransferRecord,
    },
    TransferStarted {
        id: String,
        #[serde(default)]
        sending: bool,
    },
    TransferProgress {
        id: String,
        received: u64,
        total: Option<u64>,
    },
    TransferCompleted {
        transfer: TransferRecord,
    },
    TransferFailed {
        id: String,
        message: String,
    },
    TransferCancelled {
        id: String,
    },
}

pub fn valid_fingerprint(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub fn valid_alias(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= MAX_ALIAS && !name.chars().any(char::is_control)
}

fn valid_path(path: &str) -> bool {
    path.len() <= MAX_PATH
        && !path.chars().any(char::is_control)
        && Path::new(path).is_absolute()
        && !Path::new(path).components().any(|part| part == Component::ParentDir)
}

impl TrustedPeer {
    fn valid(&self) -> bool {
        valid_fingerprint(&self.fingerprint)
            && (self.alias.is_empty() || valid_alias(&self.alias))
            && (self.model.is_empty() || valid_alias(&self.model))
    }
}

impl TransferConfig {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema != Self::SCHEMA {
            return Err("Unsupported transfer configuration schema.");
        }
        if !valid_alias(&self.alias) {
            return Err("Provide a device name of up to 128 characters without control characters.");
        }
        if !valid_path(&self.download_dir) {
            return Err("Provide an absolute download folder without parent components.");
        }
        if self.trusted_peers.len() > MAX_ITEMS || !self.trusted_peers.iter().all(TrustedPeer::valid) {
            return Err("Invalid or oversized list of trusted devices.");
        }
        Ok(())
    }

    pub fn trusts(&self, fingerprint: &str) -> bool {
        valid_fingerprint(fingerprint)
            && self
                .trusted_peers
                .iter()
                .any(|pin| pin.fingerprint.eq_ignore_ascii_case(fingerprint))
    }
}

impl TransferItem {
    fn validate(&self) -> Result<(), &'static str> {
        match self {
            Self::File { path } | Self::Folder { path } if !valid_path(path) => {
                Err("Provide absolute paths without parent components or control characters.")
            }
            Self::Text { text } if text.is_empty() || text.len() > MAX_TEXT => {
                Err("Provide between 1 byte and 32 KiB of text.")
            }
            Self::Url { url }
                if url.len() > MAX_TEXT
                    || url.chars().any(|c| c.is_whitespace() || c.is_control())
                    || !url.split_once("://").is_some_and(|(scheme, host)| {
                        (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
                            && !host.starts_with(['/', '?', '#'])
                            && !host.is_empty()
                    }) =>
            {
                Err("Provide an HTTP or HTTPS URL up to 32 KiB long.")
            }
            _ => Ok(()),
        }
    }
}

impl Request {
    pub fn validate(&self) -> Result<(), &'static str> {
        match self {
            Self::Set {
                discoverable,
                alias,
                download_dir,
                trust_peer,
                revoke_peer,
            } => {
                if discoverable.is_none()
                    && alias.is_none()
                    && download_dir.is_none()
                    && trust_peer.is_none()
                    && revoke_peer.is_none()
                {
                    return Err("Provide a transfer setting to change.");
                }
                if alias.as_deref().is_some_and(|name| !valid_alias(name)) {
                    return Err("Provide a device name of up to 128 characters without control characters.");
                }
                if download_dir.as_deref().is_some_and(|path| !valid_path(path)) {
                    return Err("Provide an absolute download folder without parent components.");
                }
                if trust_peer.as_ref().is_some_and(|peer| !peer.valid())
                    || revoke_peer.as_deref().is_some_and(|pin| !valid_fingerprint(pin))
                {
                    return Err("Provide a valid device with a SHA-256 certificate fingerprint.");
                }
                if trust_peer.is_some() && revoke_peer.is_some() {
                    return Err("Trust or revoke one device at a time.");
                }
            }
            Self::Send { peer, items } => {
                if !valid_alias(peer) {
                    return Err("Provide a device fingerprint or alias.");
                }
                if !(1..=MAX_ITEMS).contains(&items.len()) {
                    return Err("Provide between 1 and 256 transfer items.");
                }
                for item in items {
                    item.validate()?;
                }
            }
            Self::BrowserStage { path } if !valid_path(path) => {
                return Err("Choose a file by its absolute path.");
            }
            Self::BrowserUnstage { id } | Self::Accept { id, .. } | Self::Decline { id } | Self::Cancel { id }
                if !valid_alias(id) =>
            {
                return Err("Provide a valid transfer ID.");
            }
            _ => {}
        }
        Ok(())
    }
}

fn invalid(message: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn read_frame<T: DeserializeOwned>(reader: &mut impl BufRead, limit: usize) -> io::Result<T> {
    let line = crowbar_ipc::line::read_buffered_bounded_bytes(reader, limit, false).map_err(|error| match error {
        crowbar_ipc::line::LineError::Io(error) => error,
        other => invalid(other),
    })?;
    serde_json::from_slice(&line).map_err(invalid)
}

fn encode(value: &impl Serialize, limit: usize) -> io::Result<Vec<u8>> {
    let mut line = serde_json::to_vec(value).map_err(invalid)?;
    if line.len() >= limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Transfer message exceeds the size limit.",
        ));
    }
    line.push(b'\n');
    Ok(line)
}

pub fn read_request(reader: &mut impl BufRead) -> io::Result<Request> {
    let request: Request = read_frame(reader, MAX_FRAME)?;
    request.validate().map_err(invalid)?;
    Ok(request)
}

pub fn write_reply(writer: &mut impl Write, reply: &Reply) -> io::Result<()> {
    writer.write_all(&encode(reply, MAX_FRAME)?)
}

pub fn write_event(writer: &mut impl Write, event: &Event) -> io::Result<()> {
    writer.write_all(&encode(event, MAX_EVENT)?)
}

fn connect(request: &Request) -> io::Result<BufReader<UnixStream>> {
    request
        .validate()
        .map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, message))?;
    let bytes = encode(request, MAX_FRAME)?;
    let uid = crowbar_ipc::current_euid();
    let mut stream = UnixStream::connect(socket_for_caller(uid))?;
    verify_person_peer(&stream, uid)?;
    let timeout = Some(if matches!(request, Request::Discoverability) {
        Duration::from_millis(250)
    } else {
        Duration::from_secs(10)
    });
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    stream.write_all(&bytes)?;
    Ok(BufReader::new(stream))
}

pub fn exchange(request: &Request) -> io::Result<Reply> {
    read_frame(&mut connect(request)?, MAX_FRAME)
}

pub fn subscribe() -> io::Result<impl Iterator<Item = io::Result<Event>>> {
    events(connect(&Request::Events)?)
}

fn events(mut reader: BufReader<UnixStream>) -> io::Result<impl Iterator<Item = io::Result<Event>>> {
    match read_frame(&mut reader, MAX_FRAME)? {
        Reply::Subscribed => {}
        Reply::Error { message } => return Err(io::Error::other(message)),
        _ => return Err(invalid("Expected transfer event subscription.")),
    }
    reader.get_mut().set_read_timeout(None)?;
    let mut closed = false;
    Ok(std::iter::from_fn(move || {
        if closed || reader.fill_buf().is_ok_and(<[u8]>::is_empty) {
            return None;
        }
        let next = read_frame(&mut reader, MAX_EVENT);
        closed = next.is_err();
        Some(next)
    }))
}

#[cfg(test)]
mod tests;
