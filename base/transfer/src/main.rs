// SPDX-License-Identifier: MIT
//! The person's LocalSend v2 service.

#![forbid(unsafe_code)]

mod browser;
mod desktop;
mod network;
mod state;

#[cfg(test)]
mod tests;

use crowbar_protocol::transfer::{
    Event, Reply, Request, TransferConfig, TransferItem, TransferRecord, read_request, socket_for_caller,
    verify_person_peer, write_event, write_reply,
};
use crowbar_transfer::{Announcement, Cancellation, ConfigStore, Identity, PORT, now_seconds, random_id, send};
use network::Network;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use state::{Shared, State, pin};
use std::fs;
use std::io::{self, BufReader};
use std::net::{Ipv4Addr, SocketAddr};
use std::os::fd::AsFd;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

struct Service {
    shared: Arc<Shared>,
    address: SocketAddr,
    network: Mutex<Option<Network>>,
}

impl Service {
    fn new(
        store: ConfigStore,
        state_dir: &Path,
        address: SocketAddr,
        desktop: SyncSender<desktop::Notice>,
        timeout: Duration,
    ) -> io::Result<Self> {
        let config = store.load().map_err(io::Error::other)?;
        let enabled = config.discoverable;
        let identity = Identity::load_or_generate(state_dir).map_err(io::Error::other)?;
        let shared = Arc::new(Shared {
            identity,
            store,
            timeout,
            state: Mutex::new(State::new(config, desktop)),
        });
        let network = if enabled {
            match Network::prepare(address, &shared).and_then(Network::activate) {
                Ok(listener) => Some(listener),
                Err(error) => {
                    eprintln!("Could not start LocalSend listeners: {error}");
                    shared.lock().config.discoverable = false;
                    None
                }
            }
        } else {
            None
        };
        Ok(Self {
            shared,
            address,
            network: Mutex::new(network),
        })
    }

    fn configure(&self, discoverable: Option<bool>, change: impl FnOnce(&mut TransferConfig)) -> io::Result<Reply> {
        let mut network = self
            .network
            .lock()
            .map_err(|_| io::Error::other("Listener unavailable"))?;
        let mut state = self.shared.lock();
        let mut prepared = None;
        let mut config = self
            .shared
            .store
            .update(|config| {
                change(config);
                if config.download_dir != state.config.download_dir {
                    crowbar_fs::refuse_symlink_ancestors(Path::new(&config.download_dir))?;
                }
                if let Some(enabled) = discoverable {
                    config.discoverable = enabled;
                    if enabled && network.is_none() {
                        prepared = Some(Network::prepare(self.address, &self.shared)?);
                    }
                }
                Ok(())
            })
            .map_err(io::Error::other)?;
        if let Some(listener) = prepared {
            *network = Some(listener.activate()?);
        }
        config.discoverable = discoverable.unwrap_or(network.is_some());
        state.configure(config.clone());
        drop(state);
        if !config.discoverable {
            *network = None;
        }
        Ok(Reply::Config { config })
    }

    fn handle(&self, request: Request) -> io::Result<Reply> {
        request.validate().map_err(io::Error::other)?;
        Ok(match request {
            Request::Status => Reply::Status {
                status: self.shared.lock().status(),
            },
            Request::Discoverability => Reply::Discoverability {
                discoverable: self.shared.lock().config.discoverable,
            },
            Request::Recent => Reply::Recent {
                items: self.shared.lock().recent(),
            },
            Request::Devices => Reply::Devices {
                devices: self.shared.lock().devices(),
            },
            Request::BrowserInterfaces => Reply::BrowserInterfaces {
                interfaces: browser::interfaces()?,
            },
            Request::BrowserStart { .. }
            | Request::BrowserStop
            | Request::BrowserStage { .. }
            | Request::BrowserUnstage { .. } => {
                return Err(io::Error::other("Use the connection that owns Browser Drop."));
            }
            Request::Set {
                discoverable,
                alias,
                download_dir,
                trust_peer,
                revoke_peer,
            } => self.configure(discoverable, |config| {
                if let Some(alias) = alias {
                    config.alias = alias;
                }
                if let Some(directory) = download_dir {
                    config.download_dir = directory;
                }
                if let Some(peer) = trust_peer {
                    pin(config, peer);
                }
                if let Some(fingerprint) = revoke_peer {
                    config
                        .trusted_peers
                        .retain(|peer| !peer.fingerprint.eq_ignore_ascii_case(&fingerprint));
                }
            })?,
            Request::Send { peer, items } => self.outgoing(&peer, items)?,
            Request::Accept { id, trust } => {
                self.shared.decide(&id, true, trust)?;
                Reply::Accepted { id }
            }
            Request::Decline { id } => {
                self.shared.decide(&id, false, false)?;
                Reply::Declined { id }
            }
            Request::Cancel { id } => {
                self.shared.lock().cancel(&id)?;
                Reply::Cancelled { id }
            }
            Request::Events => Reply::Subscribed,
        })
    }

    fn outgoing(&self, selector: &str, items: Vec<TransferItem>) -> io::Result<Reply> {
        let id = random_id()?;
        let cancel = Cancellation::default();
        let (peer, local) = {
            let network = self
                .network
                .lock()
                .map_err(|_| io::Error::other("Listener unavailable"))?;
            let address = network
                .as_ref()
                .ok_or_else(|| io::Error::other("Turn on Transfer to send."))?
                .address;
            let mut state = self.shared.lock();
            let peer = state.select(selector)?;
            let local = Announcement::local(&state.config.alias, &self.shared.identity.fingerprint, address.port());
            state.outgoing(id.clone(), &peer, cancel.clone())?;
            (peer, local)
        };
        let shared = Arc::clone(&self.shared);
        let transfer = id.clone();
        let spawn = thread::Builder::new().name("localsend-send".into()).spawn(move || {
            let id = transfer;
            let mut total_bytes = 0;
            let result = send(&shared.identity, local, &peer, &items, &cancel, |received, total| {
                total_bytes = total;
                shared.lock().report(Event::TransferProgress {
                    id: id.clone(),
                    received,
                    total: Some(total),
                });
            });
            let event = match result {
                Ok(()) => Event::TransferCompleted {
                    transfer: TransferRecord {
                        id,
                        sender: peer.alias,
                        model: peer.model,
                        device_type: peer.device_type,
                        fingerprint: peer.fingerprint,
                        verified: true,
                        accepted: true,
                        timestamp: now_seconds(),
                        total_bytes,
                        ..TransferRecord::default()
                    },
                },
                Err(error) => Event::TransferFailed {
                    id,
                    message: error.to_string(),
                },
            };
            shared.lock().report(event);
        });
        if let Err(error) = spawn {
            let _ = self.shared.lock().cancel(&id);
            return Err(error);
        }
        Ok(Reply::Sent { id })
    }

    fn client(&self, mut stream: UnixStream, uid: u32) -> io::Result<()> {
        verify_person_peer(&stream, uid)?;
        let timeout = Some(Duration::from_secs(5));
        stream.set_read_timeout(timeout)?;
        stream.set_write_timeout(timeout)?;
        let mut reader = BufReader::new(&stream);
        let request = read_request(&mut reader);
        if let Ok(Request::BrowserStart { address }) = request {
            return browser::serve(&self.shared, reader, address);
        }
        if matches!(request, Ok(Request::Events)) {
            let Some(events) = self.shared.lock().subscribe(&stream) else {
                return write_reply(
                    &mut stream,
                    &Reply::Error {
                        message: "Too many transfer event subscribers.".into(),
                    },
                );
            };
            let result = publish(&mut stream, events);
            self.shared.lock().unsubscribe(&stream);
            return result;
        }
        let reply = request
            .and_then(|request| self.handle(request))
            .unwrap_or_else(|error| Reply::Error {
                message: error.to_string(),
            });
        write_reply(&mut stream, &reply)
    }
}

fn publish(stream: &mut UnixStream, events: std::sync::mpsc::Receiver<Arc<Event>>) -> io::Result<()> {
    write_reply(stream, &Reply::Subscribed)?;
    while !disconnected(stream) {
        match events.recv_timeout(Duration::from_secs(1)) {
            Ok(event) => write_event(stream, &event)?,
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    Ok(())
}

fn disconnected(socket: &impl AsFd) -> bool {
    let mut fds = [PollFd::new(socket, PollFlags::IN)];
    loop {
        match poll(&mut fds, Some(&Timespec::default())) {
            Err(Errno::INTR) => continue,
            Ok(0) => return false,
            _ => return true,
        }
    }
}

struct Workers {
    active: Arc<()>,
    limit: usize,
}

impl Workers {
    fn new(limit: usize) -> Self {
        Self {
            active: Arc::new(()),
            limit,
        }
    }

    fn spawn(&self, name: &str, run: impl FnOnce() + Send + 'static) -> io::Result<()> {
        if Arc::strong_count(&self.active) > self.limit {
            return Err(io::Error::other("All transfer workers are busy."));
        }
        let ticket = Arc::clone(&self.active);
        thread::Builder::new().name(name.into()).spawn(move || {
            let _ticket = ticket;
            run();
        })?;
        Ok(())
    }
}

fn bind(socket: &Path, uid: u32) -> io::Result<UnixListener> {
    let parent = socket
        .parent()
        .ok_or_else(|| io::Error::other("Missing socket directory"))?;
    fs::DirBuilder::new().recursive(true).mode(0o700).create(parent)?;
    let meta = parent.symlink_metadata()?;
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
        return Err(io::Error::other("Transfer needs a private socket directory."));
    }
    if let Ok(existing) = socket.symlink_metadata() {
        if !existing.file_type().is_socket() || existing.uid() != uid {
            return Err(io::Error::other("Transfer socket path is in use."));
        }
        match UnixStream::connect(socket) {
            Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => fs::remove_file(socket)?,
            _ => return Err(io::Error::other("Transfer is already running.")),
        }
    }
    let listener = UnixListener::bind(socket)?;
    fs::set_permissions(socket, fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let uid = crowbar_ipc::current_euid();
    let socket = socket_for_caller(uid);
    let listener = bind(&socket, uid)?;
    let store = ConfigStore::new(ConfigStore::default_path()?);
    let state_dir = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|home| home.is_absolute())
                .map(|home| home.join(".local/state"))
        })
        .ok_or_else(|| io::Error::other("Missing state directory"))?
        .join("crowbaros/transfer");
    let service = Arc::new(Service::new(
        store,
        &state_dir,
        (Ipv4Addr::UNSPECIFIED, PORT).into(),
        desktop::start(uid)?,
        Duration::from_secs(120),
    )?);
    let clients = Workers::new(32);
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let service = Arc::clone(&service);
        let _ = clients.spawn("transfer-client", move || {
            let _ = service.client(stream, uid);
        });
    }
    Ok(())
}
