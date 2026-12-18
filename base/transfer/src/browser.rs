// SPDX-License-Identifier: MIT

use crate::state::Shared;
use crowbar_protocol::transfer::{
    BrowserDropStatus, BrowserInterface, BrowserUrl, Reply, Request, StagedFile, TransferRecord, read_request,
    valid_alias, write_reply,
};
use crowbar_transfer::browser::{BrowserDropCallbacks, BrowserDropConfig, BrowserDropServer};
use crowbar_transfer::now_seconds;
use nix::ifaddrs::{InterfaceAddress, getifaddrs};
use nix::net::if_::InterfaceFlags;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use std::io::{self, BufReader};
use std::net::IpAddr;
use std::os::unix::net::UnixStream;
use std::sync::Arc;

fn eligible(address: IpAddr) -> bool {
    !address.is_unspecified()
        && !address.is_loopback()
        && !address.is_multicast()
        && match address {
            IpAddr::V4(ip) => !ip.is_broadcast(),
            IpAddr::V6(ip) => !ip.is_unicast_link_local() && ip.to_ipv4_mapped().is_none(),
        }
}

pub(super) fn interfaces() -> io::Result<Vec<BrowserInterface>> {
    Ok(connected_interfaces(getifaddrs()?))
}

pub(super) fn connected_interfaces(entries: impl IntoIterator<Item = InterfaceAddress>) -> Vec<BrowserInterface> {
    let mut interfaces = Vec::new();
    for interface in entries {
        if !interface
            .flags
            .contains(InterfaceFlags::IFF_UP | InterfaceFlags::IFF_RUNNING)
            || interface.flags.contains(InterfaceFlags::IFF_LOOPBACK)
            || !valid_alias(&interface.interface_name)
        {
            continue;
        }
        let Some(socket) = interface.address else {
            continue;
        };
        let address = socket
            .as_sockaddr_in()
            .map(|v4| IpAddr::V4(v4.ip()))
            .or_else(|| socket.as_sockaddr_in6().map(|v6| IpAddr::V6(v6.ip())));
        if let Some(address) = address.filter(|ip| eligible(*ip)) {
            interfaces.push(BrowserInterface {
                name: interface.interface_name,
                address,
            });
        }
    }
    interfaces.sort_by(|a, b| interface_key(a).cmp(&interface_key(b)));
    interfaces.dedup_by_key(|interface| interface.address);
    interfaces
}

fn interface_key(interface: &BrowserInterface) -> (bool, IpAddr, &str) {
    let local = match interface.address {
        IpAddr::V4(ip) => ip.is_private(),
        IpAddr::V6(ip) => ip.is_unique_local(),
    };
    (!local, interface.address, &interface.name)
}

fn callbacks(shared: &Arc<Shared>) -> BrowserDropCallbacks {
    let progress = Arc::clone(shared);
    let completed = Arc::clone(shared);
    let failed = Arc::clone(shared);
    BrowserDropCallbacks::new(
        move |item| {
            progress
                .lock()
                .browser_progress(item.id, item.name, item.received, item.total);
        },
        move |item| {
            completed.lock().browser_received(TransferRecord {
                id: item.id,
                sender: "Browser Drop".into(),
                device_type: "browser".into(),
                total_bytes: item.bytes,
                timestamp: now_seconds(),
                paths: item
                    .path
                    .into_iter()
                    .map(|path| path.to_string_lossy().into_owned())
                    .collect(),
                text: item.text,
                accepted: true,
                ..TransferRecord::default()
            });
        },
    )
    .with_failed(move |item| failed.lock().browser_failed(item.id, item.message))
}

struct Session<'a> {
    server: BrowserDropServer,
    shared: &'a Shared,
}

impl<'a> Session<'a> {
    fn start(shared: &'a Arc<Shared>, config: BrowserDropConfig) -> io::Result<Self> {
        let mut state = shared.lock();
        if state.browser_drop.active {
            return Err(io::Error::other(
                "Another window is already sharing through Browser Drop.",
            ));
        }
        let server = BrowserDropServer::start(config, callbacks(shared)).map_err(io::Error::other)?;
        state.browser_status(BrowserDropStatus {
            active: true,
            staged_count: 0,
        });
        Ok(Self { server, shared })
    }

    fn change(&self, request: Request) -> io::Result<Reply> {
        let reply = match request {
            Request::BrowserStage { path } => {
                let item = self.server.stage_file(path).map_err(io::Error::other)?;
                Reply::BrowserStaged {
                    file: StagedFile {
                        id: item.id,
                        name: item.name,
                        length: item.length,
                    },
                }
            }
            Request::BrowserUnstage { id } if self.server.unstage_file(&id) => Reply::BrowserUnstaged { id },
            Request::BrowserUnstage { .. } => return Err(io::Error::other("That file is no longer shared.")),
            _ => return Err(io::Error::other("Expected a Browser Drop command.")),
        };
        self.shared.lock().browser_status(BrowserDropStatus {
            active: true,
            staged_count: self.server.staged_count(),
        });
        Ok(reply)
    }

    fn run(self, mut reader: BufReader<&UnixStream>) -> io::Result<()> {
        let mut stream = *reader.get_ref();
        let reply = Reply::BrowserStarted {
            url: BrowserUrl(self.server.url().to_owned()),
        };
        write_reply(&mut stream, &reply)?;
        let timeout = Timespec {
            tv_sec: 0,
            tv_nsec: 100_000_000,
        };
        while self.server.is_active() {
            self.shared.lock().flush_browser_progress();
            if reader.buffer().is_empty() {
                let mut fds = [PollFd::new(stream, PollFlags::IN)];
                match poll(&mut fds, Some(&timeout)) {
                    Ok(0) | Err(Errno::INTR) => continue,
                    Err(error) => return Err(error.into()),
                    Ok(_) if fds[0].revents().intersects(PollFlags::HUP | PollFlags::ERR) => break,
                    Ok(_) => {}
                }
            }
            let request = read_request(&mut reader)?;
            if request == Request::BrowserStop {
                drop(self);
                return write_reply(&mut stream, &Reply::BrowserStopped);
            }
            let reply = self.change(request).unwrap_or_else(refusal);
            write_reply(&mut stream, &reply)?;
        }
        Ok(())
    }
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        self.server.stop();
        self.shared.lock().browser_status(BrowserDropStatus::default());
    }
}

fn refusal(error: io::Error) -> Reply {
    Reply::Error {
        message: error.to_string(),
    }
}

pub(super) fn serve(shared: &Arc<Shared>, reader: BufReader<&UnixStream>, address: IpAddr) -> io::Result<()> {
    let select = || {
        if !interfaces()?.iter().any(|interface| interface.address == address) {
            return Err(io::Error::other("Choose a connected network interface."));
        }
        let destination = shared.lock().config.download_dir.clone();
        Ok(BrowserDropConfig::new(address, destination))
    };
    serve_config(shared, reader, select())
}

pub(super) fn serve_config(
    shared: &Arc<Shared>,
    reader: BufReader<&UnixStream>,
    config: io::Result<BrowserDropConfig>,
) -> io::Result<()> {
    match config.and_then(|config| Session::start(shared, config)) {
        Ok(session) => session.run(reader),
        Err(error) => write_reply(&mut reader.into_inner(), &refusal(error)),
    }
}
