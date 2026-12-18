// SPDX-License-Identifier: MIT
#![doc = include_str!("browser/README.md")]

mod http;
mod upload;

#[cfg(test)]
mod tests;

use crate::{Cancellation, SafeWriter, random_id, sanitize_relative_path};
use crowbar_protocol::transfer::MAX_ITEMS;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{CWD, Mode, OFlags, ResolveFlags, openat2};
use rustix::io::Errno;
use serde::Serialize;
use std::fs::File;
use std::io;
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub use upload::{BrowserDropCallbacks, TransferCompletion, TransferFailure, TransferProgress};

const MAX_CONNECTIONS: usize = 8;
const MAX_IDLE: Duration = Duration::from_secs(30 * 60);

#[derive(Clone)]
pub struct BrowserDropConfig {
    address: IpAddr,
    destination: PathBuf,
    pub idle_timeout: Duration,
    pub max_upload_bytes: u64,
    pub max_staged_files: usize,
    pub max_connections: usize,
}

impl BrowserDropConfig {
    pub fn new(address: IpAddr, destination: impl Into<PathBuf>) -> Self {
        Self {
            address,
            destination: destination.into(),
            idle_timeout: Duration::from_secs(5 * 60),
            max_upload_bytes: 4 * 1024 * 1024 * 1024,
            max_staged_files: MAX_ITEMS,
            max_connections: MAX_CONNECTIONS,
        }
    }

    fn validate(&self) -> io::Result<()> {
        if self.address.is_unspecified()
            || self.address.is_multicast()
            || matches!(self.address, IpAddr::V4(ip) if ip.is_broadcast())
            || matches!(self.address, IpAddr::V6(ip) if ip.to_ipv4_mapped().is_some() || ip.is_unicast_link_local())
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
        let link = || invalid("Choose a file whose path has no symbolic links.");
        if !path.is_absolute() {
            return Err(invalid("Choose a regular file to share."));
        }
        let kind = path.symlink_metadata()?.file_type();
        if kind.is_symlink() {
            return Err(link());
        }
        if !kind.is_file() {
            return Err(invalid("Choose a regular file to share."));
        }
        let name = path
            .file_name()
            .and_then(|part| part.to_str())
            .ok_or_else(|| invalid("Invalid file name."))?;
        sanitize_relative_path(Path::new(name)).map_err(io::Error::other)?;
        let file = File::from(
            openat2(
                CWD,
                path,
                OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOCTTY,
                Mode::empty(),
                ResolveFlags::NO_SYMLINKS,
            )
            .map_err(|error| match error {
                Errno::LOOP => link(),
                other => other.into(),
            })?,
        );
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
        }
        guard
    }

    fn touch(&self) -> io::Result<()> {
        let mut guard = self.live();
        let live = guard.as_mut().ok_or_else(stopped)?;
        live.last_activity = Instant::now();
        Ok(())
    }

    fn remaining(&self) -> Option<Duration> {
        let elapsed = self.live().as_ref()?.last_activity.elapsed();
        self.config.idle_timeout.checked_sub(elapsed)
    }

    fn files(&self) -> Vec<StagedFileInfo> {
        self.live().as_ref().map_or_else(Vec::new, |live| {
            live.staged.iter().map(|item| item.info.clone()).collect()
        })
    }

    fn file(&self, id: &str) -> Option<Arc<StagedFile>> {
        let guard = self.live();
        let live = guard.as_ref()?;
        Some(Arc::clone(&live.staged[live.index(id)?]))
    }
}

pub struct BrowserDropServer {
    session: Arc<Session>,
    url: String,
    wake: UnixStream,
    worker: Option<JoinHandle<()>>,
}

impl BrowserDropServer {
    pub fn start(config: BrowserDropConfig, callbacks: BrowserDropCallbacks) -> io::Result<Self> {
        config.validate()?;
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).map_err(|_| io::Error::other("Could not create a Browser Drop link."))?;
        let token: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let writer = SafeWriter::new(&config.destination).map_err(io::Error::other)?;
        let listener = TcpListener::bind(SocketAddr::new(config.address, 0))?;
        listener.set_nonblocking(true)?;
        let (wake, signal) = UnixStream::pair()?;
        let url = format!("http://{}/{token}", listener.local_addr()?);
        let session = Arc::new(Session {
            live: Mutex::new(Some(Live {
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
            .spawn(move || serve(serving, listener, signal))?;
        Ok(Self {
            session,
            url,
            wake,
            worker: Some(worker),
        })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn is_active(&self) -> bool {
        self.session.live().is_some()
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

    pub fn staged_count(&self) -> usize {
        self.session.live().as_ref().map_or(0, |live| live.staged.len())
    }

    pub fn stop(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.session.live().take();
            let _ = self.wake.shutdown(Shutdown::Both);
            self.session.connections.cancel();
            let _ = worker.join();
        }
    }
}

impl Drop for BrowserDropServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn serve(session: Arc<Session>, listener: TcpListener, signal: UnixStream) {
    let mut workers: Vec<JoinHandle<()>> = Vec::new();
    while let Some(timeout) = session.remaining().and_then(|idle| Timespec::try_from(idle).ok()) {
        let mut fds = [
            PollFd::new(&signal, PollFlags::IN),
            PollFd::new(&listener, PollFlags::IN),
        ];
        match poll(&mut fds, Some(&timeout)) {
            Ok(0) | Err(Errno::INTR) => continue,
            Err(_) => break,
            Ok(_) if !fds[0].revents().is_empty() || !fds[1].revents().contains(PollFlags::IN) => break,
            Ok(_) => {}
        }
        workers.retain(|worker| !worker.is_finished());
        match listener.accept() {
            Ok((stream, _)) if workers.len() >= session.config.max_connections => http::serve(stream, &session, true),
            Ok((stream, _)) => {
                let client = Arc::clone(&session);
                let worker = thread::Builder::new()
                    .name("browser-drop-client".into())
                    .spawn(move || http::serve(stream, &client, false));
                if let Ok(worker) = worker {
                    workers.push(worker);
                }
            }
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => continue,
            Err(_) => break,
        }
    }
    drop(listener);
    session.live().take();
    session.connections.cancel();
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
