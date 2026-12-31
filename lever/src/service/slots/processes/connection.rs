use super::route::{self, Route};
use super::scan::socket_inode;
use crate::service::command_process::ProcessId;
use crate::sys;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, BufRead, BufReader, Read};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const MAX_CONNECTIONS: usize = 8;
const MAX_FILES: usize = 256;
const MAX_TABLE_BYTES: u64 = 256 * 1024;
const SNAPSHOT_BUDGET: Duration = Duration::from_secs(1);
const RECHECK_BUDGET: Duration = Duration::from_millis(15);
const MAX_ADDRESS_BYTES: u64 = 16 * 1024;

pub(super) struct Connections {
    owner: ProcessId,
    files: HashMap<u64, PathBuf>,
    sockets: Vec<Connection>,
}

#[derive(Clone, Debug, PartialEq)]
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

fn ipv6_addresses(input: impl Read) -> Option<HashSet<Ipv6Addr>> {
    let mut text = String::new();
    let count = input.take(MAX_ADDRESS_BYTES + 1).read_to_string(&mut text).ok()?;
    if count > MAX_ADDRESS_BYTES as usize || !text.ends_with('\n') {
        return None;
    }
    text.lines()
        .map(|row| {
            let ip = row.split_ascii_whitespace().next()?;
            if ip.len() != 32 {
                return None;
            }
            Some(Ipv6Addr::from(u128::from_str_radix(ip, 16).ok()?))
        })
        .collect()
}

impl Connection {
    fn read_row(row: &str, files: &HashMap<u64, PathBuf>, sockets: &mut Vec<Self>) -> Option<()> {
        let mut fields = row.split_ascii_whitespace();
        let local = fields.nth(1)?;
        let peer = fields.next()?;
        let state = u8::from_str_radix(fields.next()?, 16).ok()?;
        if state != 1 {
            return (2..=12).contains(&state).then_some(());
        }
        let inode = fields.nth(5)?.parse().ok()?;
        if !files.contains_key(&inode) {
            return Some(());
        }
        let peer = endpoint(peer)?;
        if !peer.ip().is_loopback() {
            if sockets.len() >= MAX_CONNECTIONS {
                return None;
            }
            sockets.push(Self {
                inode,
                local: endpoint(local)?,
                peer,
            });
        }
        Some(())
    }

    fn read_table(
        input: impl Read,
        files: &HashMap<u64, PathBuf>,
        sockets: &mut Vec<Self>,
        deadline: Instant,
    ) -> Option<()> {
        let mut rows = BufReader::new(input.take(MAX_TABLE_BYTES + 1));
        let mut row = String::new();
        rows.read_line(&mut row).ok()?;
        if row.split_ascii_whitespace().nth(1)? != "local_address" {
            return None;
        }
        loop {
            row.clear();
            let read = rows.read_line(&mut row).ok()?;
            if rows.get_ref().limit() == 0 || Instant::now() >= deadline {
                return None;
            }
            if read == 0 {
                return Some(());
            }
            if !row.ends_with('\n') {
                return None;
            }
            Self::read_row(&row, files, sockets)?;
        }
    }

    fn lost(
        &self,
        lookup: &impl Fn(SocketAddr, Option<SocketAddr>) -> Option<Route>,
        addresses: &OnceCell<Option<HashSet<Ipv6Addr>>>,
    ) -> bool {
        let Some(Route::Found(Some(source))) = lookup(self.peer, None) else {
            return false;
        };
        if source == self.local.ip() {
            return false;
        }
        match lookup(self.peer, Some(self.local)) {
            Some(Route::Gone) => true,
            Some(Route::Found(Some(ip))) if ip == source => {
                let inbound = lookup(self.local, None);
                let (IpAddr::V6(old), IpAddr::V6(new)) = (self.local.ip(), source) else {
                    return inbound == Some(Route::Found(Some(source)));
                };
                let nonlocal = matches!(inbound, Some(Route::Gone))
                    || matches!(inbound, Some(Route::Found(Some(other))) if other != self.local.ip());
                nonlocal
                    && addresses
                        .get_or_init(|| ipv6_addresses(fs::File::open("/proc/net/if_inet6").ok()?))
                        .as_ref()
                        .is_some_and(|live| live.contains(&new) && !live.contains(&old))
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy)]
enum TableScan {
    Snapshot,
    BeforeSend,
}

impl TableScan {
    fn established(self, files: &HashMap<u64, PathBuf>) -> Option<Vec<Connection>> {
        self.read(files, Instant::now(), |path| fs::File::open(path))
    }

    fn read<R: Read>(
        self,
        files: &HashMap<u64, PathBuf>,
        started: Instant,
        open: impl Fn(&str) -> io::Result<R>,
    ) -> Option<Vec<Connection>> {
        let deadline = started
            + match self {
                Self::Snapshot => SNAPSHOT_BUDGET,
                Self::BeforeSend => RECHECK_BUDGET,
            };
        let mut sockets = Vec::new();
        Connection::read_table(open("/proc/net/tcp").ok()?, files, &mut sockets, deadline)?;
        match open("/proc/net/tcp6") {
            Ok(table) => Connection::read_table(table, files, &mut sockets, deadline)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let mut disabled = String::new();
                open("/sys/module/ipv6/parameters/disable")
                    .ok()?
                    .take(3)
                    .read_to_string(&mut disabled)
                    .ok()?;
                if disabled != "1\n" {
                    return None;
                }
            }
            Err(_) => return None,
        }
        (!sockets.is_empty() && Instant::now() < deadline).then_some(sockets)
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
        let sockets = TableScan::Snapshot.established(&files)?;
        for socket in &sockets {
            if route::lookup(socket.local, None) != Some(Route::Local)
                || !matches!(route::lookup(socket.peer, Some(socket.local)), Some(Route::Found(_)))
            {
                return None;
            }
        }
        Some(Self { owner, files, sockets })
    }

    fn same_connections(&self, files: &HashMap<u64, PathBuf>, sockets: &[Connection]) -> bool {
        !sockets.is_empty()
            && sockets
                .iter()
                .all(|socket| files.contains_key(&socket.inode) && self.sockets.contains(socket))
            && files.iter().all(|(inode, file)| self.files.get(inode) == Some(file))
    }

    fn routes_lost(
        &self,
        lookup: impl Fn(SocketAddr, Option<SocketAddr>) -> Option<Route>,
        live: impl FnOnce() -> Option<Vec<Connection>>,
    ) -> bool {
        let addresses = OnceCell::new();
        let lost: Vec<_> = self
            .sockets
            .iter()
            .filter(|socket| socket.lost(&lookup, &addresses))
            .collect();
        !lost.is_empty()
            && live().is_some_and(|sockets| !sockets.is_empty() && sockets.iter().all(|s| lost.contains(&s)))
    }

    pub(super) fn lost(&self, pid: u32, started: u64) -> bool {
        self.owner == ProcessId { pid, started }
            && self.routes_lost(route::lookup, || {
                let sockets = TableScan::BeforeSend.established(&self.files)?;
                let files = socket_files(pid)?;
                same_network(pid)?;
                (sys::start_time(pid) == Some(started) && self.same_connections(&files, &sockets)).then_some(sockets)
            })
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
            let mut sockets = Vec::new();
            Connection::read_row(&row, &files, &mut sockets).unwrap();
            prop_assert_eq!(sockets.len(), usize::from(owned && state == 1 && !loopback));
            if let Some(c) = sockets.first() {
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
        assert!(pool.same_connections(&pool.files, &pool.sockets));
        assert!(pool.same_connections(&files(&[(1, "fd/4")]), &pool.sockets));
        assert!(!pool.same_connections(&files(&[(2, "fd/5")]), &pool.sockets));
        assert!(!pool.same_connections(&files(&[(3, "fd/4")]), &pool.sockets));
        assert!(!pool.same_connections(&files(&[(1, "fd/6")]), &pool.sockets));
        assert!(!pool.same_connections(&files(&[(1, "fd/4"), (3, "fd/6")]), &pool.sockets));
        let mut live = pool.sockets.clone();
        live[0].peer.set_port(80);
        assert!(!pool.same_connections(&pool.files, &live));
        live[0].inode = 2;
        live.push(pool.sockets[0].clone());
        assert!(!pool.same_connections(&pool.files, &live));
        assert!(!pool.same_connections(&pool.files, &[]));
    }

    #[test]
    fn a_complete_table_is_required_even_after_an_established_socket_matches() {
        let files = HashMap::from([(1, PathBuf::from("fd"))]);
        let header = "sl local_address rem_address st\n";
        let local = field(Ipv4Addr::new(192, 0, 2, 2).into(), 12345);
        let peer = field(Ipv4Addr::new(192, 0, 2, 1).into(), 443);
        let row = format!("0: {local} {peer} 01 0:0 0:0 0 1 0 1\n");
        let read = |body: &str, deadline| {
            let mut sockets = Vec::new();
            Connection::read_table(body.as_bytes(), &files, &mut sockets, deadline)?;
            Some(sockets.len())
        };
        let later = Instant::now() + Duration::from_secs(10);
        let complete = format!("{header}{row}");
        assert_eq!(read(&complete, later), Some(1));
        assert_eq!(read(&complete, Instant::now()), None);
        assert_eq!(read(complete.trim_end(), later), None);
        assert_eq!(read(&row, later), None);
        assert_eq!(
            read(&format!("{complete}0: {local} bad 01 0:0 0:0 0 1 0 1\n"), later),
            None
        );
        assert_eq!(
            read(&format!("{complete}{}", " ".repeat(MAX_TABLE_BYTES as usize)), later),
            None
        );
        assert_eq!(
            read(&format!("{header}{}", row.repeat(MAX_CONNECTIONS + 1)), later),
            None
        );
    }

    const TCP: &[u8] = b"sl local_address rem_address st\n0: 020200C0:3039 010200C0:01BB 01 0:0 0:0 0 1 0 1\n";

    #[test]
    fn a_preempted_worker_can_finish_the_snapshot_without_extending_the_send_deadline() {
        let files = HashMap::from([(1, PathBuf::from("fd"))]);
        let open = |path: &str| match path {
            "/proc/net/tcp" => Ok(TCP),
            "/proc/net/tcp6" => Ok(b"sl local_address rem_address st\n".as_slice()),
            _ => panic!("unexpected file"),
        };
        let delayed = Instant::now().checked_sub(Duration::from_millis(20)).unwrap();
        assert!(TableScan::BeforeSend.read(&files, delayed, open).is_none());
        assert_eq!(
            TableScan::Snapshot.read(&files, delayed, open).map(|s| s.len()),
            Some(1)
        );
        let expired = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        assert!(TableScan::Snapshot.read(&files, expired, open).is_none());
    }

    #[test]
    fn a_missing_tcp6_table_requires_proof_that_ipv6_was_disabled_at_boot() {
        use io::ErrorKind::{NotFound, PermissionDenied};

        let files = HashMap::from([(1, PathBuf::from("fd"))]);
        for scan in [TableScan::Snapshot, TableScan::BeforeSend] {
            for (error, disable, accept) in [
                (NotFound, None, false),
                (NotFound, Some("0\n"), false),
                (NotFound, Some("1"), false),
                (NotFound, Some("1\n0\n"), false),
                (PermissionDenied, Some("1\n"), false),
                (NotFound, Some("1\n"), true),
            ] {
                let open = |path: &str| match path {
                    "/proc/net/tcp" => Ok(TCP),
                    "/proc/net/tcp6" => Err(io::Error::from(error)),
                    "/sys/module/ipv6/parameters/disable" => disable.map(str::as_bytes).ok_or_else(|| NotFound.into()),
                    _ => panic!("unexpected file"),
                };
                let start = Instant::now() + Duration::from_secs(10);
                assert_eq!(
                    scan.read(&files, start, open).is_some(),
                    accept,
                    "{error:?} {disable:?}"
                );
            }
        }
    }

    #[test]
    fn each_peer_needs_its_own_replacement_and_a_confirmed_loss() {
        let first = Connection {
            inode: 1,
            local: "192.0.2.2:12345".parse().unwrap(),
            peer: "203.0.113.1:443".parse().unwrap(),
        };
        let second = Connection {
            inode: 2,
            local: "192.0.2.3:12346".parse().unwrap(),
            peer: "203.0.113.2:80".parse().unwrap(),
        };
        let pool = Connections {
            owner: ProcessId { pid: 1, started: 2 },
            files: HashMap::new(),
            sockets: vec![first.clone(), second.clone()],
        };
        let next = Some(Route::Found(Some("198.51.100.2".parse().unwrap())));
        let other = Some(Route::Found(Some("198.51.100.3".parse().unwrap())));
        let gone = Some(Route::Gone);
        let check = |fresh, previous, live| {
            pool.routes_lost(
                |peer, source| match (peer, source) {
                    (p, None) if p == first.peer => next,
                    (p, Some(s)) if p == first.peer && s == first.local => gone,
                    (p, None) if p == second.peer => fresh,
                    (p, Some(s)) if p == second.peer && s == second.local => previous,
                    _ => None,
                },
                || live,
            )
        };
        let both = Some(pool.sockets.clone());
        assert!(check(other, gone, both.clone()));
        assert!(!check(None, gone, both.clone()));
        assert!(!check(gone, gone, both.clone()));
        let old = Some(Route::Found(Some(second.local.ip())));
        assert!(!check(old, gone, both.clone()));
        assert!(!check(other, old, both.clone()));
        assert!(!check(other, None, both));
        assert!(!check(other, gone, None));
        assert!(!check(other, gone, Some(vec![])));
        assert!(check(other, old, Some(vec![first.clone()])));
        assert!(!check(other, old, Some(vec![second.clone()])));
        assert!(!pool.routes_lost(|_, _| None, || panic!("no route loss to check")));
        let mut changed = first.clone();
        changed.local.set_port(54321);
        assert!(!check(other, gone, Some(vec![changed])));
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
                    let lost = pool.routes_lost(
                        |destination, source| {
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
                        },
                        || Some(pool.sockets.clone()),
                    );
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
        let old = "2001:db8:1::2".parse().unwrap();
        let new = "2001:db8:2::2".parse().unwrap();
        let changed = Some(Route::Found(Some(IpAddr::V6(new))));
        let socket = Connection { inode: 1, local, peer };
        for inbound in [
            None,
            Some(Route::Local),
            Some(Route::Gone),
            Some(Route::Found(None)),
            Some(Route::Found(Some(local.ip()))),
            Some(Route::Found(Some("2001:db8:1::3".parse().unwrap()))),
            changed,
        ] {
            let lookup = |destination, _| if destination == local { inbound } else { changed };
            for addresses in [None, Some(HashSet::new()), Some(HashSet::from([old, new]))] {
                assert!(!socket.lost(&lookup, &OnceCell::from(addresses)));
            }
            let replaced = ipv6_addresses(b"20010db8000200000000000000000002 02 40 00 80 path1\n".as_slice());
            assert_eq!(
                socket.lost(&lookup, &OnceCell::from(replaced)),
                matches!(inbound, Some(Route::Gone))
                    || matches!(inbound, Some(Route::Found(Some(ip))) if ip != local.ip())
            );
        }
        assert!(ipv6_addresses("invalid\n".as_bytes()).is_none());
        assert!(ipv6_addresses("20010db8000200000000000000000002".as_bytes()).is_none());
        assert!(ipv6_addresses("0".repeat(MAX_ADDRESS_BYTES as usize + 1).as_bytes()).is_none());
    }
}
