// SPDX-License-Identifier: MIT
//! Whether the machine has a way out to the internet, as its kernel's routes
//! say. Nothing is sent: a gateway that leads nowhere counts as a way out.

use crate::ActionError;
use crowbar_fs::dir_watcher::{ChangeSource, SnapshotWatcher, WatchHandle};
use rustix::io::Errno;
use rustix::net::netlink::SocketAddrNetlink;
use rustix::net::{AddressFamily, RecvFlags, SocketFlags, SocketType};
use std::io;
use std::net::UdpSocket;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

const FOR_DOCUMENTATION: [(&str, &str); 2] = [("0.0.0.0:0", "192.0.2.1:9"), ("[::]:0", "[2001:db8::1]:9")];
const LINKS: u32 = 0x1;
const V4_ROUTES: u32 = 0x40;
const V6_ROUTES: u32 = 0x400;
const BUFFER: usize = 64 * 1024;

/// Whether the kernel has a route to an address that is on no network of the
/// machine's own.
pub fn has_a_way_out() -> bool {
    FOR_DOCUMENTATION
        .iter()
        .any(|(from, to)| UdpSocket::bind(from).is_ok_and(|socket| socket.connect(to).is_ok()))
}

struct RouteChanges {
    socket: OwnedFd,
    buffer: Vec<u8>,
}

impl RouteChanges {
    fn open() -> io::Result<Self> {
        let flags = SocketFlags::CLOEXEC | SocketFlags::NONBLOCK;
        let socket = rustix::net::socket_with(AddressFamily::NETLINK, SocketType::DGRAM, flags, None)?;
        rustix::net::bind(&socket, &SocketAddrNetlink::new(0, LINKS | V4_ROUTES | V6_ROUTES))?;
        Ok(Self {
            socket,
            buffer: vec![0; BUFFER],
        })
    }
}

impl AsFd for RouteChanges {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.socket.as_fd()
    }
}

impl ChangeSource for RouteChanges {
    fn drain_changed(&mut self) -> io::Result<bool> {
        let mut changed = false;
        loop {
            match rustix::net::recv(&self.socket, &mut self.buffer, RecvFlags::empty()) {
                Ok(_) | Err(Errno::NOBUFS) => changed = true,
                Err(Errno::INTR) => {}
                Err(Errno::AGAIN) => return Ok(changed),
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn reconnect(&mut self) -> io::Result<bool> {
        *self = Self::open()?;
        Ok(true)
    }
}

/// Follows [`has_a_way_out`].
pub struct WayOutWatcher {
    routes: RouteChanges,
    look: fn() -> bool,
    last: bool,
}

impl SnapshotWatcher for WayOutWatcher {
    type Snapshot = bool;

    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        &mut self.routes
    }

    fn capture_if_changed(&mut self) -> Option<bool> {
        let next = (self.look)();
        (next != std::mem::replace(&mut self.last, next)).then_some(next)
    }
}

impl WayOutWatcher {
    /// Hands each later answer to `on_change` on a thread of its own, until
    /// that answers false or the handle is dropped.
    pub fn spawn(on_change: impl FnMut(bool) -> bool + Send + 'static) -> Result<WatchHandle, ActionError> {
        let watch = || {
            let routes = RouteChanges::open()?;
            let look = has_a_way_out;
            let last = look();
            Self { routes, look, last }.watch_in_thread("crowbar-way-out-watch", on_change)
        };
        watch().map_err(|error: io::Error| ActionError::io(format!("Could not follow the network: {error}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn only_another_answer_is_told() {
        static ANSWER: AtomicBool = AtomicBool::new(true);
        let mut watcher = WayOutWatcher {
            routes: RouteChanges::open().unwrap(),
            look: || ANSWER.load(Ordering::Relaxed),
            last: true,
        };
        assert_eq!(watcher.capture_if_changed(), None);
        ANSWER.store(false, Ordering::Relaxed);
        assert_eq!(watcher.capture_if_changed(), Some(false));
        assert_eq!(watcher.capture_if_changed(), None);
        ANSWER.store(true, Ordering::Relaxed);
        assert_eq!(watcher.capture_if_changed(), Some(true));
    }

    #[test]
    fn a_quiet_kernel_is_no_change_and_no_error() {
        let mut routes = RouteChanges::open().unwrap();
        routes.drain_changed().unwrap();
        assert!(routes.reconnect().unwrap());
    }
}
