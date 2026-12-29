use super::route::{self, Route};
use super::scan::{ProcessId, socket_inode};
use crate::sys;
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;

const MAX_CONNECTIONS: usize = 8;
const MAX_FILES: usize = 256;

pub(super) struct Connections {
    owner: ProcessId,
    files: HashMap<u64, PathBuf>,
    sockets: Vec<Connection>,
}

struct Connection {
    inode: u64,
    local: SocketAddr,
    peer: SocketAddr,
}

fn endpoint(field: &str) -> Option<SocketAddr> {
    let (address, port) = field.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let word = |s| u32::from_str_radix(s, 16).ok().map(u32::to_ne_bytes);
    let ip = match address.len() {
        8 => IpAddr::V4(Ipv4Addr::from(word(address)?)),
        32 if address.is_ascii() => {
            let mut bytes = [0u8; 16];
            for (index, chunk) in bytes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                *chunk = word(&address[index * 8..index * 8 + 8])?;
            }
            IpAddr::V6(Ipv6Addr::from(bytes)).to_canonical()
        }
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

fn same_network(pid: u32) -> Option<()> {
    (fs::read_link(format!("/proc/{pid}/ns/net")).ok()? == fs::read_link("/proc/self/ns/net").ok()?).then_some(())
}

fn socket_files(pid: u32) -> Option<HashMap<u64, PathBuf>> {
    let mut files = HashMap::new();
    for (index, entry) in fs::read_dir(format!("/proc/{pid}/fd")).ok()?.enumerate() {
        if index >= MAX_FILES {
            return None;
        }
        let file = entry.ok()?.path();
        let link = fs::read_link(&file).ok()?;
        if let Some(inode) = link.to_str().and_then(socket_inode) {
            files.insert(inode, file);
        }
    }
    Some(files)
}

impl Connection {
    fn from_row(row: &str, files: &HashMap<u64, PathBuf>) -> Option<Self> {
        let mut fields = row.split_ascii_whitespace();
        let local = fields.nth(1)?;
        let peer = fields.next()?;
        if fields.next()? != "01" {
            return None;
        }
        let inode = fields.nth(5)?.parse().ok()?;
        files.get(&inode)?;
        let peer = endpoint(peer)?;
        if peer.ip().is_loopback() {
            return None;
        }
        Some(Self {
            inode,
            local: endpoint(local)?,
            peer,
        })
    }
}

impl Connections {
    pub(super) fn capture(pid: u32) -> Option<Self> {
        let owner = ProcessId {
            pid,
            started: sys::start_time(pid)?,
        };
        same_network(pid)?;
        let files = socket_files(pid)?;
        if files.is_empty() {
            return None;
        }
        let mut sockets = Vec::new();
        for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
            for line in BufReader::new(fs::File::open(table).ok()?).lines() {
                if let Some(connection) = Connection::from_row(&line.ok()?, &files) {
                    if sockets.len() >= MAX_CONNECTIONS {
                        return None;
                    }
                    sockets.push(connection);
                }
            }
        }
        let first = sockets.first()?;
        for socket in &sockets {
            if socket.peer != first.peer
                || socket.local.ip() != first.local.ip()
                || route::lookup(socket.local, None) != Some(Route::Local)
                || !matches!(route::lookup(socket.peer, Some(socket.local)), Some(Route::Found(_)))
            {
                return None;
            }
        }
        Some(Self { owner, files, sockets })
    }

    fn same_connections(&self, live: &HashMap<u64, PathBuf>) -> bool {
        self.sockets.iter().all(|socket| live.contains_key(&socket.inode))
            && live.iter().all(|(inode, file)| self.files.get(inode) == Some(file))
    }

    fn routes_lost(&self, lookup: impl Fn(SocketAddr, Option<SocketAddr>) -> Option<Route>) -> bool {
        let Some(first) = self.sockets.first() else {
            return false;
        };
        let Some(Route::Found(Some(source))) = lookup(first.peer, None) else {
            return false;
        };
        if source == first.local.ip() {
            return false;
        }
        self.sockets
            .iter()
            .all(|socket| match lookup(socket.peer, Some(socket.local)) {
                Some(Route::Gone) => true,
                Some(Route::Found(Some(ip))) if ip == source => {
                    lookup(socket.local, None) == Some(Route::Found(Some(source)))
                }
                _ => false,
            })
    }

    pub(super) fn lost(&self, pid: u32, started: u64) -> bool {
        self.owner == ProcessId { pid, started }
            && self.routes_lost(route::lookup)
            && same_network(pid).is_some()
            && sys::start_time(pid) == Some(started)
            && socket_files(pid).is_some_and(|files| self.same_connections(&files))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn field(ip: IpAddr, port: u16) -> String {
        let bytes = match ip {
            IpAddr::V4(v4) => v4.octets().to_vec(),
            IpAddr::V6(v6) => v6.octets().to_vec(),
        };
        let ip: String = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| format!("{:08X}", u32::from_ne_bytes(*word)))
            .collect();
        format!("{ip}:{port:04X}")
    }

    proptest! {
        #[test]
        fn a_proc_address_preserves_each_word_and_port(ip in any::<IpAddr>(), port in any::<u16>()) {
            prop_assert_eq!(endpoint(&field(ip,port)), Some(SocketAddr::new(ip.to_canonical(), port)));
        }

        #[test]
        fn a_candidate_is_an_established_socket_of_this_process(
            inode in 1..u64::MAX, owned in any::<bool>(), state in 1..=12u8, loopback in any::<bool>(),
            mapped in any::<bool>()
        ) {
            let peer = if loopback { Ipv4Addr::LOCALHOST } else { Ipv4Addr::new(192, 0, 2, 1) };
            let peer = if mapped { IpAddr::V6(peer.to_ipv6_mapped()) } else { IpAddr::V4(peer) };
            let local = field(Ipv4Addr::new(192, 0, 2, 2).into(), 12345);
            let row = format!("0: {local} {} {state:02X} 0:0 0:0 0 1 0 {inode}", field(peer,443));
            let files = HashMap::from([(if owned { inode } else { inode + 1 }, PathBuf::from("fd"))]);
            let candidate = Connection::from_row(&row, &files);
            prop_assert_eq!(candidate.is_some(), owned && state == 1 && !loopback);
            if let Some(c) = candidate {
                prop_assert_eq!(c.inode, inode);
                prop_assert_eq!(c.peer, SocketAddr::new(peer.to_canonical(),443));
                prop_assert_eq!(c.local.port(),12345);
            }
        }
    }

    #[test]
    fn a_new_socket_or_a_reused_descriptor_invalidates_the_idle_snapshot() {
        let files = |entries: &[(u64, &str)]| {
            entries
                .iter()
                .map(|&(inode, file)| (inode, PathBuf::from(file)))
                .collect()
        };
        let pool = Connections {
            owner: ProcessId { pid: 1, started: 2 },
            files: files(&[(1, "fd/4"), (2, "fd/5")]),
            sockets: vec![Connection {
                inode: 1,
                local: "192.0.2.2:12345".parse().unwrap(),
                peer: "192.0.2.1:443".parse().unwrap(),
            }],
        };
        assert!(pool.same_connections(&pool.files));
        assert!(pool.same_connections(&files(&[(1, "fd/4")])));
        assert!(!pool.same_connections(&files(&[(2, "fd/5")])));
        assert!(!pool.same_connections(&files(&[(3, "fd/4")])));
        assert!(!pool.same_connections(&files(&[(1, "fd/6")])));
        assert!(!pool.same_connections(&files(&[(1, "fd/4"), (3, "fd/6")])));
    }

    #[test]
    fn every_old_path_must_be_lost_and_a_new_source_available() {
        let owner = ProcessId { pid: 1, started: 2 };
        let peer = "192.0.2.1:443".parse().unwrap();
        let old = Ipv4Addr::new(192, 0, 2, 2).into();
        let new = Ipv4Addr::new(198, 51, 100, 2).into();
        let sockets = (1..=2)
            .map(|port| Connection {
                inode: u64::from(port),
                local: SocketAddr::new(old, port),
                peer,
            })
            .collect();
        let pool = Connections {
            owner,
            files: HashMap::new(),
            sockets,
        };
        let possibilities = || {
            [
                None,
                Some(Route::Local),
                Some(Route::Gone),
                Some(Route::Found(None)),
                Some(Route::Found(Some(old))),
                Some(Route::Found(Some(new))),
            ]
        };
        for a in possibilities() {
            for b in possibilities() {
                for fresh in possibilities() {
                    let lost = pool.routes_lost(|destination, source| {
                        if destination != peer {
                            assert_eq!(destination.ip(), old);
                            return Some(Route::Local);
                        }
                        match source.map(|s| s.port()) {
                            None => fresh,
                            Some(1) => a,
                            Some(2) => b,
                            _ => unreachable!(),
                        }
                    });
                    assert_eq!(
                        lost,
                        a == Some(Route::Gone) && b == Some(Route::Gone) && fresh == Some(Route::Found(Some(new)))
                    );
                }
            }
        }
    }

    #[test]
    fn an_ipv6_route_can_still_send_after_the_return_address_ceases_to_be_local() {
        let local: SocketAddr = "[2001:db8:1::2]:12345".parse().unwrap();
        let peer: SocketAddr = "[2001:db8:3::1]:443".parse().unwrap();
        let new = "2001:db8:2::2".parse().unwrap();
        let changed = Some(Route::Found(Some(new)));
        let pool = Connections {
            owner: ProcessId { pid: 1, started: 2 },
            files: HashMap::new(),
            sockets: vec![Connection { inode: 1, local, peer }],
        };
        for inbound in [
            None,
            Some(Route::Local),
            Some(Route::Gone),
            Some(Route::Found(None)),
            Some(Route::Found(Some(local.ip()))),
            changed,
        ] {
            assert_eq!(
                pool.routes_lost(|destination, _| if destination == local { inbound } else { changed }),
                inbound == changed
            );
        }
    }
}
