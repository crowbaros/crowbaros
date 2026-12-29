// SPDX-License-Identifier: MIT

mod bridge;
mod control;
mod http;
mod project;
mod proof;
mod server;
mod store;
mod stream;
mod tailscale;
mod uploads;

pub use http::{Caller, Outcome, Request};

use async_channel::{Receiver, Sender};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use crowbar_protocol::remote::{
    Features, Machine, MachineId, Resume, Scope, Scopes, Secret,
    auth::{Confirmation, Device, DeviceList, ExchangeRequest, PairingGrant, Session, Ticket, TokenType},
    decode,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
    time::Instant,
};
use store::Store;
use uploads::Uploads;

const GRANT_LIFETIME: u64 = 5 * 60;
const IDLE_LIMIT: u64 = 30 * 24 * 60 * 60;
const TICKET_LIFETIME: u64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    BadRequest,
    Unauthorized,
    Forbidden,
    Storage,
    Random,
}

fn random() -> Result<String, Error> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| Error::Random)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn digest(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(bytes))
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    scopes: Scopes,
    expires_at: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    device: Device,
    jkt: String,
    #[serde(default, skip_serializing_if = "Features::is_empty")]
    features: Features,
    #[serde(skip)]
    sockets: Option<(Sender<()>, Receiver<()>)>,
}

impl Binding {
    fn expires_at(&self) -> u64 {
        self.device.last_used_at.saturating_add(IDLE_LIMIT)
    }

    fn session(&self, access_token: Secret) -> Session {
        Session {
            device_id: self.device.device_id.clone(),
            token_type: TokenType,
            access_token,
            cnf: Confirmation { jkt: self.jkt.clone() },
            scopes: self.device.scopes,
            expires_at: self.expires_at(),
        }
    }
}

#[derive(Clone)]
struct Upgrade {
    session: String,
    expires_at: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    id: MachineId,
    #[serde(default)]
    settings: control::Settings,
    grants: BTreeMap<String, Grant>,
    sessions: BTreeMap<String, Binding>,
    replay: BTreeMap<String, u64>,
    last_replay_expiry: u64,
    #[serde(skip)]
    tickets: BTreeMap<String, Upgrade>,
}

fn live(now: u64, expires_at: u64, lifetime: u64) -> bool {
    now < expires_at && expires_at - now <= lifetime
}

impl State {
    fn new() -> Result<Self, Error> {
        Ok(Self {
            id: MachineId::generate().map_err(|_| Error::Random)?,
            settings: control::Settings::default(),
            grants: BTreeMap::new(),
            sessions: BTreeMap::new(),
            replay: BTreeMap::new(),
            last_replay_expiry: 0,
            tickets: BTreeMap::new(),
        })
    }

    fn prune(&mut self, now: u64) -> bool {
        let count = self.grants.len() + self.sessions.len();
        self.grants
            .retain(|_, grant| live(now, grant.expires_at, GRANT_LIFETIME));
        self.sessions.retain(|_, binding| now < binding.expires_at());
        self.replay.retain(|_, end| {
            if now < *end {
                return true;
            }
            self.last_replay_expiry = self.last_replay_expiry.max(*end);
            false
        });
        self.tickets.retain(|_, ticket| {
            live(now, ticket.expires_at, TICKET_LIFETIME) && self.sessions.contains_key(&ticket.session)
        });
        count != self.grants.len() + self.sessions.len()
    }

    fn exchange(&mut self, request: ExchangeRequest, jkt: String, now: u64) -> Result<Session, Error> {
        let grant = self
            .grants
            .remove(&digest(request.grant.as_str().as_bytes()))
            .ok_or(Error::Unauthorized)?;
        let scopes = grant.scopes.narrow(request.scopes);
        if scopes.is_empty() {
            return Err(Error::Forbidden);
        }
        let name = request.device_name.trim();
        if name.is_empty()
            || name.len() > 128
            || name.chars().any(char::is_control)
            || name.contains(request.grant.as_str())
        {
            return Err(Error::BadRequest);
        }
        let binding = Binding {
            device: Device {
                device_id: random()?,
                device_name: name.to_owned(),
                scopes,
                created_at: now,
                last_used_at: now,
            },
            jkt,
            features: Features::default(),
            sockets: None,
        };
        let token = random()?;
        let hash = digest(token.as_bytes());
        let session = binding.session(token.into());
        self.sessions.insert(hash, binding);
        Ok(session)
    }

    fn devices(&self) -> DeviceList {
        DeviceList {
            devices: self.sessions.values().map(|binding| binding.device.clone()).collect(),
        }
    }

    fn revoke(&mut self, id: &str) -> bool {
        let count = self.sessions.len();
        self.sessions.retain(|_, binding| binding.device.device_id != id);
        self.tickets
            .retain(|_, ticket| self.sessions.contains_key(&ticket.session));
        count != self.sessions.len()
    }

    fn ticket(&mut self, session: String, jkt: String, now: u64) -> Result<Ticket, Error> {
        let token = random()?;
        let expires_at = now.saturating_add(TICKET_LIFETIME);
        self.tickets
            .insert(digest(token.as_bytes()), Upgrade { session, expires_at });
        Ok(Ticket {
            ticket: token.into(),
            cnf: Confirmation { jkt },
            expires_at,
        })
    }
}

/// A live subscription. Stop sending as soon as `closed` resolves.
pub struct Connection {
    session: String,
    close: Receiver<()>,
    features: Features,
}

impl Connection {
    pub fn is_closed(&self) -> bool {
        self.close.is_closed()
    }

    pub async fn closed(&self) {
        let _ = self.close.recv().await;
    }
}

/// One owner serializes access to the bridge's private state. All times are host Unix seconds.
pub struct Auth {
    store: Store,
    uploads: Arc<Uploads>,
    state: State,
    pending_save: bool,
    origin: Option<String>,
    name: String,
}

impl Auth {
    /// Use the public HTTPS origin configured for Tailscale Serve.
    pub fn open(directory: &Path, origin: &str, name: String) -> Result<Self, Error> {
        Self::load(directory, Some(http::origin(origin)?), name)
    }

    fn load(directory: &Path, origin: Option<String>, name: String) -> Result<Self, Error> {
        let (store, saved) = Store::open(directory)?;
        let state = match saved {
            Some(state) => state,
            None => {
                let state = State::new()?;
                store.save(&state)?;
                state
            }
        };
        let uploads = Uploads::open(directory, &store, Instant::now()).map_err(|_| Error::Storage)?;
        Ok(Self {
            store,
            uploads: Arc::new(uploads),
            state,
            pending_save: false,
            origin,
            name,
        })
    }

    pub fn machine(&self) -> Machine {
        Machine {
            id: self.state.id.clone(),
            name: self.state.settings.name.clone().unwrap_or_else(|| self.name.clone()),
        }
    }

    fn save_removals(&mut self) -> Result<(), Error> {
        self.pending_save = true;
        self.store.save(&self.state)?;
        self.pending_save = false;
        Ok(())
    }

    fn commit(&mut self, next: State) -> Result<(), Error> {
        self.store.save(&next)?;
        self.state = next;
        Ok(())
    }

    /// Issue a grant through the local person-only control path.
    pub fn pair(&mut self, scopes: Scopes, now: u64) -> Result<PairingGrant, Error> {
        let origin = self.origin.clone().ok_or(Error::Forbidden)?;
        if scopes.is_empty() || scopes != scopes.narrow(scopes) {
            return Err(Error::Forbidden);
        }
        let code = random()?;
        let expires_at = now.saturating_add(GRANT_LIFETIME);
        self.expire(now)?;
        let mut next = self.state.clone();
        next.grants
            .insert(digest(code.as_bytes()), Grant { scopes, expires_at });
        self.commit(next)?;
        Ok(PairingGrant {
            machine: self.machine(),
            origin,
            grant: code.into(),
            scopes,
            expires_at,
        })
    }

    /// Local person-only device listing. Remote callers must use `handle`.
    pub fn devices(&mut self, now: u64) -> Result<DeviceList, Error> {
        self.expire(now)?;
        Ok(self.state.devices())
    }

    /// Local person-only revocation. Remote callers must use `handle`.
    /// Returns whether a session was removed. A storage error leaves it
    /// disconnected and the removal pending until the next successful save.
    pub fn revoke(&mut self, id: &str) -> Result<bool, Error> {
        let removed = self.state.revoke(id);
        self.save_removals()?;
        Ok(removed)
    }

    /// Run on the service timer as well as on requests to close idle sockets.
    pub fn expire(&mut self, now: u64) -> Result<(), Error> {
        if self.state.prune(now) || self.pending_save {
            self.save_removals()?;
        }
        Ok(())
    }

    fn expire_uploads(&self) {
        let devices: BTreeSet<_> = self
            .state
            .sessions
            .values()
            .map(|binding| binding.device.device_id.as_str())
            .collect();
        self.uploads.expire(&devices, Instant::now());
    }

    /// Subscribe or resume on a live socket. V1 has no other client frames.
    pub fn subscribe(&mut self, connection: &Connection, body: &[u8], now: u64) -> Result<Resume, Error> {
        self.expire(now)?;
        let mut next = self.state.clone();
        let session = next.sessions.get_mut(&connection.session).ok_or(Error::Unauthorized)?;
        if connection.is_closed() || !session.device.scopes.contains(Scope::LeverRead) {
            return Err(Error::Unauthorized);
        }
        let resume = decode(body).map_err(|_| Error::BadRequest)?;
        session.device.last_used_at = session.device.last_used_at.max(now);
        self.commit(next)?;
        Ok(resume)
    }
}

/// Serve local person commands. Only an enabled host starts the loopback bridge.
pub fn run(home: &Path) -> std::io::Result<()> {
    control::run(home)
}

#[cfg(test)]
mod tests;
