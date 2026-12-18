// SPDX-License-Identifier: MIT

use crate::state::{Admission, Shared};
use crate::{Workers, disconnected};
use crowbar_protocol::transfer::{Event, Peer, TransferRecord};
use crowbar_transfer::{Announcement, Cancellation, DiscoveryListener, Inbox, Receiver, register};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub(super) struct Network {
    pub address: SocketAddr,
    wake: UnixStream,
    stop: Cancellation,
    worker: Option<JoinHandle<()>>,
}

impl Network {
    pub(super) fn prepare(address: SocketAddr, shared: &Arc<Shared>) -> io::Result<Self> {
        let tcp = TcpListener::bind(address)?;
        tcp.set_nonblocking(true)?;
        let address = tcp.local_addr()?;
        let udp = DiscoveryListener::bind_at(address).map_err(io::Error::other)?;
        let receiver = Arc::new(Receiver::new(&shared.identity)?);
        let (wake, mut signal) = UnixStream::pair()?;
        let stop = Cancellation::default();
        let link = Arc::new(Link {
            shared: Arc::clone(shared),
            stop: stop.clone(),
            address,
        });
        let worker = thread::Builder::new().name("localsend".into()).spawn(move || {
            if signal.read_exact(&mut [0]).is_ok() {
                serve(&link, &receiver, &signal, &tcp, &udp);
            }
        })?;
        Ok(Self {
            address,
            wake,
            stop,
            worker: Some(worker),
        })
    }

    pub(super) fn activate(mut self) -> io::Result<Self> {
        self.wake.write_all(&[1])?;
        Ok(self)
    }
}

impl Drop for Network {
    fn drop(&mut self) {
        self.stop.cancel();
        let _ = self.wake.shutdown(Shutdown::Both);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Link {
    shared: Arc<Shared>,
    stop: Cancellation,
    address: SocketAddr,
}

impl Link {
    fn remember(&self, source: SocketAddr, info: Announcement, verified: bool) -> Option<Peer> {
        if self.shared.identity.fingerprint.eq_ignore_ascii_case(&info.fingerprint) {
            return None;
        }
        let mut state = self.shared.lock();
        if self.stop.is_cancelled() {
            return None;
        }
        state.discover(source, info, verified)
    }
}

impl Inbox for Link {
    fn local(&self) -> Announcement {
        Announcement::local(
            &self.shared.lock().config.alias,
            &self.shared.identity.fingerprint,
            self.address.port(),
        )
    }

    fn register(&self, source: SocketAddr, peer: Announcement, verified: bool) {
        self.remember(source, peer, verified);
    }

    fn approve(&self, offer: &TransferRecord, cancel: &Cancellation, connection: &TcpStream) -> Option<PathBuf> {
        let admission = {
            let mut state = self.shared.lock();
            if self.stop.is_cancelled() {
                return None;
            }
            state.incoming(offer, connection.peer_addr().ok()?.ip(), cancel, self.shared.timeout)?
        };
        let pending = match admission {
            Admission::Ready(destination) => return Some(destination),
            Admission::Review(pending) => pending,
        };
        let started = Instant::now();
        while !cancel.is_cancelled() && !self.stop.is_cancelled() && !disconnected(connection) {
            let remaining = self.shared.timeout.saturating_sub(started.elapsed());
            match pending.recv_timeout(remaining.min(Duration::from_millis(150))) {
                Ok(path) => return Some(path),
                Err(RecvTimeoutError::Timeout) if !remaining.is_zero() => {}
                Err(_) => break,
            }
        }
        let _ = self.shared.lock().cancel(&offer.id);
        None
    }

    fn report(&self, event: Event) {
        self.shared.lock().report(event);
    }
}

fn serve(link: &Arc<Link>, receiver: &Arc<Receiver>, wake: &UnixStream, tcp: &TcpListener, udp: &DiscoveryListener) {
    let connections = Workers::new(24);
    let registrations = Workers::new(4);
    let (fallback, replies) = sync_channel(8);
    let multicast = link.address.ip().is_unspecified();
    let mut next_announcement = Instant::now();
    let mut last_cleanup = Instant::now();
    let timeout = Timespec { tv_sec: 1, tv_nsec: 0 };
    while !link.stop.is_cancelled() {
        if last_cleanup.elapsed() >= Duration::from_secs(1) {
            receiver.expire(link.as_ref());
            last_cleanup = Instant::now();
        }
        if multicast && Instant::now() >= next_announcement {
            let mut local = link.local();
            local.announce = true;
            let interval = if udp.send(&local).is_ok() { 15 } else { 1 };
            next_announcement = Instant::now() + Duration::from_secs(interval);
        }
        if replies.try_iter().count() > 0 && multicast {
            let _ = udp.send(&link.local());
        }
        let mut fds = [
            PollFd::new(wake, PollFlags::IN),
            PollFd::new(tcp, PollFlags::IN),
            PollFd::new(udp.socket(), PollFlags::IN),
        ];
        match poll(&mut fds, Some(&timeout)) {
            Err(Errno::INTR) | Ok(0) => continue,
            Err(_) => break,
            Ok(_) if !fds[0].revents().is_empty() => break,
            Ok(_) => {}
        }
        if fds[1].revents().contains(PollFlags::IN)
            && let Ok((socket, _)) = tcp.accept()
        {
            let link = Arc::clone(link);
            let receiver = Arc::clone(receiver);
            let _ = connections.spawn("localsend-peer", move || {
                if let Ok(_watch) = link.stop.watch(&socket) {
                    let _ = receiver.serve(socket, link.as_ref());
                }
            });
        }
        if fds[2].revents().contains(PollFlags::IN) {
            receive_announcement(udp, link, &registrations, &fallback);
        }
    }
}

fn receive_announcement(udp: &DiscoveryListener, link: &Arc<Link>, registrations: &Workers, fallback: &SyncSender<()>) {
    let mut bytes = [0; 8193];
    let Ok(Some((size, source))) = udp.receive(&mut bytes) else {
        return;
    };
    let Ok(info) = serde_json::from_slice::<Announcement>(&bytes[..size]) else {
        return;
    };
    let respond = info.announce;
    let Some(peer) = link.remember(source, info, false) else {
        return;
    };
    if respond {
        let link = Arc::clone(link);
        let fallback = fallback.clone();
        let _ = registrations.spawn("localsend-register", move || {
            if link.stop.is_cancelled() {
                return;
            }
            match register(&link.shared.identity, &peer, &link.local()) {
                Ok(remote) => link.register(source, remote, true),
                Err(_) => {
                    let _ = fallback.try_send(());
                }
            }
        });
    }
}
