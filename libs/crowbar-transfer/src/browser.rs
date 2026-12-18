// SPDX-License-Identifier: MIT
#![doc = include_str!("browser/README.md")]

mod http;
mod upload;

#[cfg(test)]
mod tests;

use crate::{Cancellation, SafeWriter, random_id, sanitize_relative_path};
use crowbar_protocol::transfer::MAX_ITEMS;
use rustix::fs::{CWD, Mode, OFlags, ResolveFlags, openat2};
use serde::Serialize;
use std::fs::File;
use std::io;
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub use upload::{BrowserDropCallbacks, TransferCompletion, TransferFailure, TransferProgress};

const MAX_CONNECTIONS: usize = 8;
const POLL_INTERVAL: Duration = Duration::from_millis(15);
const MAX_IDLE: Duration = Duration::from_secs(30 * 60);

#[derive(Clone)]
pub struct BrowserDropConfig {
    pub bind_addr: SocketAddr,
    pub public_host: IpAddr,
    pub destination: PathBuf,
    pub idle_timeout: Duration,
    pub max_upload_bytes: u64,
    pub max_staged_files: usize,
    pub max_connections: usize,
}

impl BrowserDropConfig {
    pub fn new(bind_addr: SocketAddr, public_host: IpAddr, destination: impl Into<PathBuf>) -> Self {
        Self {
            bind_addr,
            public_host,
            destination: destination.into(),
            idle_timeout: Duration::from_secs(5 * 60),
            max_upload_bytes: 4 * 1024 * 1024 * 1024,
            max_staged_files: MAX_ITEMS,
            max_connections: MAX_CONNECTIONS,
        }
    }

    pub fn loopback(destination: impl Into<PathBuf>) -> Self {
        let address = SocketAddr::from(([127, 0, 0, 1], 0));
        Self::new(address, address.ip(), destination)
    }

    fn validate(&self) -> io::Result<()> {
        if self.bind_addr.port() != 0
            || self.bind_addr.ip() != self.public_host
            || self.public_host.is_unspecified()
            || self.public_host.is_multicast()
            || matches!(self.public_host, IpAddr::V4(ip) if ip.is_broadcast())
            || matches!(self.public_host, IpAddr::V6(ip) if ip.to_ipv4_mapped().is_some() || ip.is_unicast_link_local())
        {
            return Err(invalid("Choose a single local address and an ephemeral port."));
        }
        if self.idle_timeout.is_zero()
            || self.idle_timeout > MAX_IDLE
            || self.max_upload_bytes == 0
            || !(1..=MAX_ITEMS).contains(&self.max_staged_files)
            || !(1..=MAX_CONNECTIONS).contains(&self.max_connections)
        {
            return Err(invalid("Invalid Browser Drop limits."));
        }
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct StagedFileInfo {
    pub id: String,
    pub name: String,
    pub length: u64,
}

struct StagedFile {
    info: StagedFileInfo,
    file: File,
    downloads: Cancellation,
}

impl StagedFile {
    fn open(path: &Path) -> io::Result<Self> {
        if !path.is_absolute() || !path.symlink_metadata()?.is_file() {
            return Err(invalid("Choose a regular file to share."));
        }
        let name = path
            .file_name()
            .and_then(|part| part.to_str())
            .ok_or_else(|| invalid("Invalid file name."))?;
        sanitize_relative_path(Path::new(name)).map_err(io::Error::other)?;
        let file = File::from(openat2(
            CWD,
            path,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOCTTY,
            Mode::empty(),
            ResolveFlags::NO_SYMLINKS,
        )?);
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(invalid("Choose a regular file to share."));
        }
        Ok(Self {
            info: StagedFileInfo {
                id: random_id()?,
                name: name.to_owned(),
                length: metadata.len(),
            },
            file,
            downloads: Cancellation::default(),
        })
    }
}

struct Live {
    listener: TcpListener,
    staged: Vec<Arc<StagedFile>>,
    last_activity: Instant,
}

impl Live {
    fn index(&self, id: &str) -> Option<usize> {
        self.staged.iter().position(|item| item.info.id == id)
    }
}

struct Session {
    live: Mutex<Option<Live>>,
    connections: Cancellation,
    config: BrowserDropConfig,
    writer: SafeWriter,
    callbacks: BrowserDropCallbacks,
    token: String,
}

impl Session {
    fn live(&self) -> MutexGuard<'_, Option<Live>> {
        let mut guard = self.live.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard
            .as_ref()
            .is_some_and(|live| live.last_activity.elapsed() >= self.config.idle_timeout)
        {
            guard.take();
            self.connections.cancel();
        }
        guard
    }

    fn touch(&self) -> io::Result<()> {
        let mut guard = self.live();
        let live = guard.as_mut().ok_or_else(stopped)?;
        live.last_activity = Instant::now();
        Ok(())
    }

    fn stop(&self) {
        self.live().take();
        self.connections.cancel();
    }

    fn files(&self) -> Vec<StagedFileInfo> {
        self.live()
            .as_ref()
            .map(|live| live.staged.iter().map(|item| item.info.clone()).collect())
            .unwrap_or_default()
    }

    fn file(&self, id: &str) -> Option<Arc<StagedFile>> {
        let guard = self.live();
        let live = guard.as_ref()?;
        Some(Arc::clone(&live.staged[live.index(id)?]))
    }

    fn accept(&self) -> Option<io::Result<TcpStream>> {
        Some(self.live().as_ref()?.listener.accept().map(|(socket, _)| socket))
    }
}

pub struct BrowserDropServer {
    session: Arc<Session>,
    url: String,
    worker: Option<JoinHandle<()>>,
}

pub struct BrowserDropLease(Weak<Session>);

impl Drop for BrowserDropLease {
    fn drop(&mut self) {
        if let Some(session) = self.0.upgrade() {
            session.stop();
        }
    }
}

impl BrowserDropServer {
    pub fn start(config: BrowserDropConfig, callbacks: BrowserDropCallbacks) -> io::Result<Self> {
        config.validate()?;
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).map_err(|_| io::Error::other("Could not create a Browser Drop link."))?;
        let token: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let writer = SafeWriter::new(&config.destination).map_err(io::Error::other)?;
        let listener = TcpListener::bind(config.bind_addr)?;
        listener.set_nonblocking(true)?;
        let url = format!("http://{}/{token}", listener.local_addr()?);
        let session = Arc::new(Session {
            live: Mutex::new(Some(Live {
                listener,
                staged: Vec::new(),
                last_activity: Instant::now(),
            })),
            connections: Cancellation::default(),
            config,
            writer,
            callbacks,
            token,
        });
        let serving = Arc::clone(&session);
        let worker = thread::Builder::new()
            .name("browser-drop".into())
            .spawn(move || serve(serving))?;
        Ok(Self {
            session,
            url,
            worker: Some(worker),
        })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn is_active(&self) -> bool {
        self.session.live().is_some()
    }

    pub fn client_lease(&self) -> BrowserDropLease {
        BrowserDropLease(Arc::downgrade(&self.session))
    }

    pub fn stage_file(&self, path: impl AsRef<Path>) -> io::Result<StagedFileInfo> {
        let item = StagedFile::open(path.as_ref())?;
        let mut guard = self.session.live();
        let live = guard.as_mut().ok_or_else(stopped)?;
        if live.staged.len() >= self.session.config.max_staged_files {
            return Err(invalid("Remove a shared file before adding another."));
        }
        let info = item.info.clone();
        if live.index(&info.id).is_some() {
            return Err(io::Error::other("Could not allocate a unique file ID."));
        }
        live.staged.push(Arc::new(item));
        live.last_activity = Instant::now();
        Ok(info)
    }

    pub fn unstage_file(&self, id: &str) -> bool {
        let mut guard = self.session.live();
        let Some(live) = guard.as_mut() else { return false };
        let Some(index) = live.index(id) else { return false };
        live.staged.remove(index).downloads.cancel();
        live.last_activity = Instant::now();
        true
    }

    pub fn staged_files(&self) -> Vec<StagedFileInfo> {
        self.session.files()
    }

    pub fn stop(&mut self) {
        self.session.stop();
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

impl Drop for BrowserDropServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn serve(session: Arc<Session>) {
    let mut workers: Vec<JoinHandle<()>> = Vec::new();
    while let Some(result) = session.accept() {
        workers.retain(|worker| !worker.is_finished());
        match result {
            Ok(stream) if workers.len() >= session.config.max_connections => http::busy(&stream),
            Ok(stream) => {
                let client = Arc::clone(&session);
                let worker = thread::Builder::new()
                    .name("browser-drop-client".into())
                    .spawn(move || {
                        if let Ok(_watch) = client.connections.watch(&stream) {
                            let _ = http::serve(&stream, &client);
                            let _ = stream.shutdown(Shutdown::Write);
                        }
                    });
                if let Ok(worker) = worker {
                    workers.push(worker);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::park_timeout(POLL_INTERVAL),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    session.stop();
    for worker in workers {
        let _ = worker.join();
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn stopped() -> io::Error {
    io::Error::other("Browser Drop has stopped.")
}
